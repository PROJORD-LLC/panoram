//! Screenshot capture of the primary monitor, scaled for the vision model.

use anyhow::{anyhow, Result};
use base64::Engine as _;
use image::{imageops::FilterType, RgbaImage};
use std::io::Cursor;

/// Longest edge we send to the model. 1366x768 sits inside every provider's image limits and the
/// recommended computer-use resolutions, which keeps click accuracy high and token cost low.
pub(crate) const MAX_EDGE: f64 = 1366.0;
pub(crate) const MAX_PIXELS: f64 = 1_150_000.0;

/// How big a step to Projord's model is: the screenshot's size limits and how many screenshots
/// the conversation keeps (brain.rs prune_images). Projord's model trains on the same numbers
/// (projord-ai/training/projord_ai/prompt.py STEP_SHAPES, read from `--dump-request`), so a
/// shape is only switched on both sides at once. The model reads a picture in 32x32-pixel pieces,
/// one token each: 1366x768 is 1,032 tokens, 1120x630 is 700.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct StepShape {
    pub name: &'static str,
    pub max_edge: f64,
    pub max_pixels: f64,
    /// Once there are more than `prune_above` screenshots, all but the newest `keep_images`
    /// become a short note.
    pub keep_images: usize,
    pub prune_above: usize,
}

/// The shapes a quality test compares. "today" is what every provider gets, and Projord's model
/// too unless `PROJORD_AI_STEP_SHAPE` names another (testing only, until one is chosen).
pub(crate) const STEP_SHAPES: [StepShape; 4] = [
    StepShape { name: "today", max_edge: MAX_EDGE, max_pixels: MAX_PIXELS, keep_images: 3, prune_above: 8 },
    // A third fewer picture tokens; the same number of screenshots.
    StepShape { name: "small", max_edge: 1120.0, max_pixels: 773_000.0, keep_images: 3, prune_above: 8 },
    // Today's size; at most 5 screenshots, 2 kept after pruning.
    StepShape { name: "fewer", max_edge: MAX_EDGE, max_pixels: MAX_PIXELS, keep_images: 2, prune_above: 5 },
    // Both.
    StepShape { name: "lean", max_edge: 1120.0, max_pixels: 773_000.0, keep_images: 2, prune_above: 5 },
];

/// Projord's model's shape: `PROJORD_AI_STEP_SHAPE` (a name in STEP_SHAPES), else "today".
pub(crate) fn projord_shape() -> StepShape {
    let name = std::env::var("PROJORD_AI_STEP_SHAPE").unwrap_or_default();
    shape_named(name.trim())
}

pub(crate) fn shape_named(name: &str) -> StepShape {
    STEP_SHAPES.iter().copied().find(|s| s.name == name).unwrap_or(STEP_SHAPES[0])
}

/// The shape captures and the conversation use now (an index in STEP_SHAPES): Projord's while
/// Projord's model does the task, "today" otherwise. One task runs at a time.
static SHAPE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Sets the shape for the task from here on: Projord's when `projord`, else "today".
pub(crate) fn use_projord_shape(projord: bool) {
    let s = if projord { projord_shape() } else { STEP_SHAPES[0] };
    let i = STEP_SHAPES.iter().position(|x| *x == s).unwrap_or(0);
    SHAPE.store(i, std::sync::atomic::Ordering::Relaxed);
}

pub(crate) fn shape() -> StepShape {
    STEP_SHAPES[SHAPE.load(std::sync::atomic::Ordering::Relaxed).min(STEP_SHAPES.len() - 1)]
}

pub struct Shot {
    /// Full-resolution capture (physical pixels).
    pub full: RgbaImage,
    /// The capture at model size: what the model sees.
    pub small: RgbaImage,
    /// model-space = physical * scale
    pub scale: f64,
    pub width: u32,
    pub height: u32,
    pub png_b64: String,
}

pub fn primary_monitor() -> Result<xcap::Monitor> {
    let monitors = xcap::Monitor::all().map_err(|e| anyhow!("cannot list monitors: {e}"))?;
    let mut fallback = None;
    for m in monitors {
        if m.is_primary().unwrap_or(false) {
            return Ok(m);
        }
        if fallback.is_none() {
            fallback = Some(m);
        }
    }
    fallback.ok_or_else(|| anyhow!("no monitor found"))
}

pub fn capture_full() -> Result<RgbaImage> {
    // Linux: the pointer is hidden for the picture (pointer.rs).
    let _pointer = crate::pointer::hold_for_capture();
    let m = primary_monitor()?;
    let mut img = m.capture_image().map_err(|e| anyhow!("screen capture failed: {e}"))?;
    leave_out_bar(&mut img, m.x().unwrap_or(0), m.y().unwrap_or(0));
    Ok(img)
}

/// The screen as it is now, where it came from and how long it took. On Windows the picture comes
/// from the graphics card's own copy of the screen (desktop duplication, as the Training Program
/// records): the ordinary copy can hand back an old frame of a game that draws straight to the
/// screen. The ordinary copy is the fallback, and the only way on macOS and Linux.
fn capture_now() -> Result<(RgbaImage, &'static str, std::time::Duration)> {
    let began = std::time::Instant::now();
    #[cfg(windows)]
    if let Some(mut img) = stream_frame() {
        if let Ok(m) = primary_monitor() {
            leave_out_bar(&mut img, m.x().unwrap_or(0), m.y().unwrap_or(0));
        }
        return Ok((img, "graphics card", began.elapsed()));
    }
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut img = capture_full()?;
    // The Training Program's stream is running (only one fits): its next picture, of the window in
    // front, goes over the copy. Taken after the call began, so the bubble hidden in a game is gone.
    #[cfg(windows)]
    if let Some((frame, at)) = crate::recorder::latest::after(began, std::time::Duration::from_millis(250)) {
        if let Ok(m) = primary_monitor() {
            let (x, y) = (at.0 - m.x().unwrap_or(0), at.1 - m.y().unwrap_or(0));
            image::imageops::replace(&mut img, &*frame, x as i64, y as i64);
            return Ok((img, "ordinary copy with the recorder's picture of the window in front", began.elapsed()));
        }
    }
    Ok((img, "ordinary copy", began.elapsed()))
}

/// One frame of the primary monitor from a desktop-duplication stream started for it. None when the
/// stream can't start or sends nothing in half a second (some exclusive-fullscreen games).
#[cfg(windows)]
fn stream_frame() -> Option<RgbaImage> {
    let m = primary_monitor().ok()?;
    let options = xcap::VideoRecorderOptions::default().fps(60).captures_cursor(false).excludes_own_windows(true);
    let (recorder, frames) = m.video_recorder_with_options(options).ok()?;
    recorder.start().ok()?;
    let frame = frames.recv_timeout(std::time::Duration::from_millis(500));
    let _ = recorder.stop();
    let f = frame.ok()?;
    let img = RgbaImage::from_raw(f.width, f.height, f.raw)?;
    (img.dimensions() == (m.width().ok()?, m.height().ok()?)).then_some(img)
}

/// The last screenshot's fingerprint and when it was taken, to log a picture that didn't change.
static LAST_SHOT: std::sync::Mutex<Option<(u64, std::time::Instant)>> = std::sync::Mutex::new(None);

/// Logs where a screenshot came from and how long it took, and when it's exactly the picture from
/// more than 2 seconds before: a still screen, or a stale copy of one that moved.
fn note_shot(small: &RgbaImage, from: &str, took: std::time::Duration) {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    small.as_raw().hash(&mut h);
    let print = h.finish();
    let now = std::time::Instant::now();
    let same = LAST_SHOT.lock().ok().and_then(|mut last| {
        let was = last.filter(|(p, at)| *p == print && now.duration_since(*at).as_secs_f64() > 2.0).map(|(_, at)| now.duration_since(at));
        // The time kept is the first time this picture was seen.
        if last.is_none_or(|(p, _)| p != print) {
            *last = Some((print, now));
        }
        was
    });
    let same = same.map_or(String::new(), |d| format!("; the same picture as {:.0} s ago", d.as_secs_f64()));
    crate::logs::append("trace", &format!("screenshot from the {from} in {} ms{same}", took.as_millis()));
}

/// Linux: the island bar shows in screen pictures there (X11 can't leave a window out), so what
/// was behind it is put back. Windows and macOS leave it out of the picture themselves.
pub fn leave_out_bar(img: &mut RgbaImage, ox: i32, oy: i32) {
    #[cfg(all(unix, not(target_os = "macos")))]
    cover::leave_out(img, ox, oy);
    #[cfg(windows)]
    if !left_out::by_windows() {
        cover::leave_out(img, ox, oy);
    }
    #[cfg(target_os = "macos")]
    let _ = (img, ox, oy);
}

#[cfg(any(windows, all(unix, not(target_os = "macos"))))]
pub mod cover {
    /// Linux, and Windows in a Remote Desktop session: where the bar is on screen and what was behind
    /// it, so Panoram's own screen pictures can show what's behind instead (X11 can't leave a window
    /// out of them, and Windows doesn't draw a window it leaves out for a remote user at all).
    #[derive(Default)]
    struct Cover {
        shown: Option<(i32, i32, i32, i32)>,
        /// (x, y, w, h, BGRA pixels w * 4 a row).
        behind: Option<(i32, i32, usize, usize, Vec<u8>)>,
    }

    static COVER: std::sync::Mutex<Cover> = std::sync::Mutex::new(Cover { shown: None, behind: None });

    pub fn set_shown(rect: Option<(i32, i32, i32, i32)>) {
        if let Ok(mut c) = COVER.lock() {
            c.shown = rect;
        }
    }

    pub fn set_behind(x: i32, y: i32, w: usize, h: usize, bgra: &[u8]) {
        if let Ok(mut c) = COVER.lock() {
            c.behind = Some((x, y, w, h, bgra[..w * h * 4].to_vec()));
        }
    }

    /// Puts what was behind the bar back over it in a screen picture whose top left is at
    /// (`ox`, `oy`), so the AI and the screen-change check see the screen without the bar. Linux, and
    /// Windows in a Remote Desktop session; elsewhere the bar is never in the picture.
    pub fn leave_out(img: &mut image::RgbaImage, ox: i32, oy: i32) {
        let Ok(c) = COVER.lock() else { return };
        let (Some((sx, sy, sw, sh)), Some((bx, by, bw, bh, px))) = (c.shown, c.behind.as_ref()) else { return };
        let (iw, ih) = (img.width() as i32, img.height() as i32);
        for y in sy.max(*by)..(sy + sh).min(by + *bh as i32) {
            for x in sx.max(*bx)..(sx + sw).min(bx + *bw as i32) {
                let (ix, iy) = (x - ox, y - oy);
                if ix < 0 || iy < 0 || ix >= iw || iy >= ih {
                    continue;
                }
                let k = ((y - by) as usize * bw + (x - bx) as usize) * 4;
                img.put_pixel(ix as u32, iy as u32, image::Rgba([px[k + 2], px[k + 1], px[k], 255]));
            }
        }
    }

    /// Where the bar is shown now: x, y, width and height.
    pub fn shown() -> Option<(i32, i32, i32, i32)> {
        COVER.lock().ok()?.shown
    }
}

/// Windows: leaves Panoram's own windows (the bar, the pointer, the checkout) out of screen
/// pictures with `WDA_EXCLUDEFROMCAPTURE`, except in a Remote Desktop session. There Windows doesn't
/// draw such a window for the person at all, so the bar would be invisible; instead the windows
/// stay in the picture, and Panoram's own pictures leave the bar out themselves
/// ([`leave_out_bar`]) and blank the checkout (redact.rs). Applied again whenever the session is
/// connected locally or remotely (the bar's window hears it, overlay/windows.rs).
#[cfg(windows)]
pub mod left_out {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, IsWindow, SetWindowDisplayAffinity, SM_REMOTESESSION, WDA_EXCLUDEFROMCAPTURE, WDA_NONE,
    };

    static WINDOWS: Mutex<Vec<isize>> = Mutex::new(Vec::new());
    static REMOTE: AtomicBool = AtomicBool::new(false);

    /// Whether Windows leaves Panoram's windows out of screen pictures now.
    pub fn by_windows() -> bool {
        !REMOTE.load(Ordering::Relaxed)
    }

    fn remote_now() -> bool {
        unsafe { GetSystemMetrics(SM_REMOTESESSION) != 0 }
    }

    fn apply(hwnd: isize, remote: bool) {
        let affinity = if remote { WDA_NONE } else { WDA_EXCLUDEFROMCAPTURE };
        unsafe { SetWindowDisplayAffinity(hwnd as _, affinity) };
    }

    /// Leaves `hwnd` out of screen pictures, as the session allows, from now on.
    pub fn add(hwnd: isize) {
        let remote = remote_now();
        REMOTE.store(remote, Ordering::Relaxed);
        if let Ok(mut w) = WINDOWS.lock() {
            w.retain(|h| *h != hwnd && unsafe { IsWindow(*h as _) } != 0);
            w.push(hwnd);
        }
        apply(hwnd, remote);
    }

    /// The session was connected or disconnected, locally or remotely.
    pub fn session_changed() {
        let remote = remote_now();
        if REMOTE.swap(remote, Ordering::Relaxed) != remote {
            crate::logs::append(
                "overlay",
                if remote { "Remote Desktop: Panoram's windows stay in screen pictures, so the person sees them" } else { "local screen: Panoram's windows are left out of screen pictures again" },
            );
        }
        if let Ok(mut w) = WINDOWS.lock() {
            w.retain(|h| unsafe { IsWindow(*h as _) } != 0);
            for h in w.iter() {
                apply(*h, remote);
            }
        }
    }
}

/// The pixels of a small square around physical point (x, y) on the primary monitor, to tell
/// whether something there moved (a scroll took effect). None if it can't be captured.
pub fn patch_around(x: i32, y: i32, half: u32) -> Option<Vec<u8>> {
    let m = primary_monitor().ok()?;
    let (w, h) = (m.width().ok()?, m.height().ok()?);
    let (mx, my) = (m.x().ok()?, m.y().ok()?);
    let (px, py) = ((x - mx).max(0) as u32, (y - my).max(0) as u32);
    let left = px.saturating_sub(half).min(w.saturating_sub(1));
    let top = py.saturating_sub(half).min(h.saturating_sub(1));
    let (cw, ch) = ((half * 2).min(w - left), (half * 2).min(h - top));
    let mut img = m.capture_region(left, top, cw, ch).ok()?;
    leave_out_bar(&mut img, mx + left as i32, my + top as i32);
    Some(img.into_raw())
}

/// A box of the primary screen, [left, top, right, bottom] in screen pixels, cut to the screen.
pub fn region(r: [i32; 4]) -> Option<RgbaImage> {
    let _pointer = crate::pointer::hold_for_capture();
    let m = primary_monitor().ok()?;
    let (w, h) = (m.width().ok()? as i32, m.height().ok()? as i32);
    let (mx, my) = (m.x().ok()?, m.y().ok()?);
    let left = (r[0] - mx).clamp(0, w - 1);
    let top = (r[1] - my).clamp(0, h - 1);
    let right = (r[2] - mx).clamp(left + 1, w);
    let bottom = (r[3] - my).clamp(top + 1, h);
    let mut img = m.capture_region(left as u32, top as u32, (right - left) as u32, (bottom - top) as u32).ok()?;
    leave_out_bar(&mut img, mx + left, my + top);
    Some(img)
}

pub fn scale_for(w: u32, h: u32) -> f64 {
    scale_in(shape(), w, h)
}

fn scale_in(s: StepShape, w: u32, h: u32) -> f64 {
    let (w, h) = (w as f64, h as f64);
    (s.max_edge / w.max(h)).min((s.max_pixels / (w * h)).sqrt()).min(1.0)
}

pub fn capture() -> Result<Shot> {
    // The bubble drawn inside a full-screen game is hidden first: the AI never sees it.
    // The one redaction step (redact.rs): password managers' windows and fields that take a
    // secret are blanked before the AI or anything else gets the picture. Found beside the
    // capture, which takes about as long.
    let (full, boxes) = std::thread::scope(|s| {
        let boxes = s.spawn(crate::redact::secret_boxes);
        let full = crate::ingame::hidden(capture_now);
        (full, boxes.join().unwrap_or_default())
    });
    let (mut full, from, took) = full?;
    crate::playback::screen_allowed();
    let origin = primary_monitor().ok().map(|m| (m.x().unwrap_or(0), m.y().unwrap_or(0))).unwrap_or((0, 0));
    crate::redact::picture_with(&mut full, origin, 1.0, boxes);
    let scale = scale_for(full.width(), full.height());
    let width = ((full.width() as f64) * scale).round().max(1.0) as u32;
    let height = ((full.height() as f64) * scale).round().max(1.0) as u32;
    let small = if scale < 1.0 {
        image::imageops::resize(&full, width, height, FilterType::Triangle)
    } else {
        full.clone()
    };
    let png_b64 = encode_png(&small)?;
    note_shot(&small, from, took);
    Ok(Shot {
        full,
        small,
        scale,
        width,
        height,
        png_b64,
    })
}

pub fn encode_png(img: &RgbaImage) -> Result<String> {
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgba8(img.clone())
        .to_rgb8()
        .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)?;
    Ok(base64::engine::general_purpose::STANDARD.encode(bytes))
}

/// JPEG at the given quality (1-100): a fraction of a PNG's size for game and video frames, and
/// faster to encode. Every provider accepts it.
pub fn encode_jpeg(img: &RgbaImage, quality: u8) -> Result<String> {
    let mut bytes = Vec::new();
    let rgb = image::DynamicImage::ImageRgba8(img.clone()).to_rgb8();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut Cursor::new(&mut bytes), quality).encode_image(&rgb)?;
    Ok(base64::engine::general_purpose::STANDARD.encode(bytes))
}

/// The media type of a base64 image from its first bytes.
pub fn mime_of(b64: &str) -> &'static str {
    if b64.starts_with("/9j/") {
        "image/jpeg"
    } else {
        "image/png"
    }
}

/// Side of the squares the screen is split into to find what changed, in model pixels.
pub(crate) const TILE: u32 = 24;
/// A pixel counts as changed when a color channel moves by more than this; a tile counts as
/// changed when at least `TILE_MIN` of its pixels did (ignores dithering and noise).
pub(crate) const PIX_DELTA: i16 = 24;
pub(crate) const TILE_MIN: u32 = 4;
/// Above this share of the screen changed, sending the whole screen is simpler and about as cheap.
pub(crate) const MAX_CHANGED: f64 = 0.45;
/// At most this many separate areas; more than that and the whole screen goes.
pub(crate) const MAX_AREAS: usize = 4;

/// What changed between two model-size frames: `None` when the whole screen should be sent
/// (different size, or too much changed), otherwise the changed areas as [x0, y0, x1, y1] in
/// model pixels (empty when nothing changed). Nearby changes are joined into one area, with a
/// tile of margin around each so the model sees the context.
pub fn changed_areas(prev: &RgbaImage, cur: &RgbaImage) -> Option<Vec<[u32; 4]>> {
    if prev.dimensions() != cur.dimensions() {
        return None;
    }
    let (w, h) = cur.dimensions();
    let (tw, th) = (w.div_ceil(TILE), h.div_ceil(TILE));
    let mut hot = vec![false; (tw * th) as usize];
    let (a, b) = (prev.as_raw(), cur.as_raw());
    for ty in 0..th {
        for tx in 0..tw {
            let mut n = 0;
            'tile: for y in ty * TILE..((ty + 1) * TILE).min(h) {
                let row = (y * w) as usize * 4;
                for x in tx * TILE..((tx + 1) * TILE).min(w) {
                    let i = row + x as usize * 4;
                    let d = (0..3).map(|c| (a[i + c] as i16 - b[i + c] as i16).abs()).max().unwrap_or(0);
                    if d > PIX_DELTA {
                        n += 1;
                        if n >= TILE_MIN {
                            break 'tile;
                        }
                    }
                }
            }
            hot[(ty * tw + tx) as usize] = n >= TILE_MIN;
        }
    }
    // Grow each changed tile by one tile, then join touching tiles into boxes.
    let mut grown = vec![false; hot.len()];
    for ty in 0..th as i64 {
        for tx in 0..tw as i64 {
            if !hot[(ty * tw as i64 + tx) as usize] {
                continue;
            }
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let (x, y) = (tx + dx, ty + dy);
                    if x >= 0 && y >= 0 && x < tw as i64 && y < th as i64 {
                        grown[(y * tw as i64 + x) as usize] = true;
                    }
                }
            }
        }
    }
    let mut boxes: Vec<[u32; 4]> = vec![];
    let mut seen = vec![false; grown.len()];
    for start in 0..grown.len() {
        if !grown[start] || seen[start] {
            continue;
        }
        let mut b = [u32::MAX, u32::MAX, 0, 0];
        let mut stack = vec![start];
        seen[start] = true;
        while let Some(i) = stack.pop() {
            let (x, y) = (i as u32 % tw, i as u32 / tw);
            b = [b[0].min(x), b[1].min(y), b[2].max(x + 1), b[3].max(y + 1)];
            for (dx, dy) in [(-1i64, 0i64), (1, 0), (0, -1), (0, 1)] {
                let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                if nx >= 0 && ny >= 0 && nx < tw as i64 && ny < th as i64 {
                    let j = (ny * tw as i64 + nx) as usize;
                    if grown[j] && !seen[j] {
                        seen[j] = true;
                        stack.push(j);
                    }
                }
            }
        }
        boxes.push(b);
    }
    // Join boxes that overlap once they are boxes (an L-shaped change makes two).
    let overlap = |p: &[u32; 4], q: &[u32; 4]| p[0] < q[2] && q[0] < p[2] && p[1] < q[3] && q[1] < p[3];
    let mut joined = true;
    while joined {
        joined = false;
        'outer: for i in 0..boxes.len() {
            for j in i + 1..boxes.len() {
                if overlap(&boxes[i], &boxes[j]) {
                    let q = boxes.remove(j);
                    let p = &mut boxes[i];
                    *p = [p[0].min(q[0]), p[1].min(q[1]), p[2].max(q[2]), p[3].max(q[3])];
                    joined = true;
                    break 'outer;
                }
            }
        }
    }
    if boxes.len() > MAX_AREAS {
        return None;
    }
    let px: Vec<[u32; 4]> = boxes
        .iter()
        .map(|b| [b[0] * TILE, b[1] * TILE, (b[2] * TILE).min(w), (b[3] * TILE).min(h)])
        .collect();
    let area: u64 = px.iter().map(|b| ((b[2] - b[0]) * (b[3] - b[1])) as u64).sum();
    if area as f64 > MAX_CHANGED * (w as f64 * h as f64) {
        return None;
    }
    Some(px)
}

/// Crop a region given in model-space coordinates out of the full-res capture, and return it
/// scaled to fit the model limits (this is what the `zoom` action returns).
pub fn zoom(shot: &Shot, region: [i64; 4]) -> Result<String> {
    let to_phys = |v: i64| ((v as f64) / shot.scale).round().max(0.0) as u32;
    let (fw, fh) = (shot.full.width(), shot.full.height());
    let x0 = to_phys(region[0].min(region[2])).min(fw.saturating_sub(1));
    let y0 = to_phys(region[1].min(region[3])).min(fh.saturating_sub(1));
    let x1 = to_phys(region[0].max(region[2])).clamp(x0 + 1, fw);
    let y1 = to_phys(region[1].max(region[3])).clamp(y0 + 1, fh);
    let crop = image::imageops::crop_imm(&shot.full, x0, y0, x1 - x0, y1 - y0).to_image();
    let shape = shape();
    let s = (shape.max_edge / (crop.width().max(crop.height()) as f64))
        .min((shape.max_pixels / (crop.width() as f64 * crop.height() as f64)).sqrt());
    let out = if (s - 1.0).abs() > 0.01 {
        let w = ((crop.width() as f64) * s).round().max(1.0) as u32;
        let h = ((crop.height() as f64) * s).round().max(1.0) as u32;
        image::imageops::resize(&crop, w, h, FilterType::CatmullRom)
    } else {
        crop
    };
    encode_png(&out)
}

/// Mouse/keyboard coordinates per screenshot pixel. On a Mac the input system works in points
/// while captures come in Retina pixels (2 per point); elsewhere they are the same pixels.
pub fn input_per_pixel() -> f64 {
    #[cfg(target_os = "macos")]
    {
        if let Ok(s) = primary_monitor().and_then(|m| m.scale_factor().map_err(|e| anyhow!("{e}"))) {
            if s > 0.0 {
                return 1.0 / s as f64;
            }
        }
    }
    1.0
}

#[cfg(test)]
mod tests {
    use super::changed_areas;
    use image::{Rgba, RgbaImage};

    #[test]
    fn step_shapes_size_the_screenshot() {
        use super::{scale_in, shape_named, STEP_SHAPES};
        let size = |name: &str, w: u32, h: u32| {
            let s = scale_in(shape_named(name), w, h);
            (((w as f64) * s).round() as u32, ((h as f64) * s).round() as u32)
        };
        // projord-ai's prompt.model_size gives the same sizes (test_request_format).
        assert_eq!(size("today", 1920, 1080), (1366, 768));
        assert_eq!(size("today", 2560, 1600), (1356, 848));
        assert_eq!(size("small", 1920, 1080), (1120, 630));
        assert_eq!(size("small", 2560, 1600), (1112, 695));
        assert_eq!(size("lean", 1280, 720), (1120, 630));
        // An unknown name is today's shape, which is what every provider gets.
        assert_eq!(shape_named("nonsense"), STEP_SHAPES[0]);
        assert_eq!((STEP_SHAPES[0].keep_images, STEP_SHAPES[0].prune_above), (3, 8));
    }

    fn fill(img: &mut RgbaImage, b: [u32; 4], c: [u8; 3]) {
        for y in b[1]..b[3] {
            for x in b[0]..b[2] {
                img.put_pixel(x, y, Rgba([c[0], c[1], c[2], 255]));
            }
        }
    }

    #[test]
    fn finds_what_changed() {
        let base = RgbaImage::from_pixel(1366, 768, Rgba([240, 240, 240, 255]));
        // Nothing changed.
        assert_eq!(changed_areas(&base, &base), Some(vec![]));
        // A dialog appears: one area around it, with margin, at screenshot scale.
        let mut cur = base.clone();
        fill(&mut cur, [500, 300, 700, 400], [30, 30, 30]);
        let a = changed_areas(&base, &cur).unwrap();
        assert_eq!(a.len(), 1);
        let b = a[0];
        assert!(b[0] <= 500 && b[1] <= 300 && b[2] >= 700 && b[3] >= 400, "{b:?}");
        assert!(b[2] - b[0] < 300 && b[3] - b[1] < 200, "too much margin: {b:?}");
        // Two changes far apart stay two areas.
        fill(&mut cur, [20, 700, 60, 740], [200, 0, 0]);
        assert_eq!(changed_areas(&base, &cur).unwrap().len(), 2);
        // Faint noise doesn't count.
        let mut noisy = base.clone();
        fill(&mut noisy, [0, 0, 1366, 768], [236, 240, 244]);
        assert_eq!(changed_areas(&base, &noisy), Some(vec![]));
        // Most of the screen changed (scrolling, a new page): send it all.
        let mut page = base.clone();
        fill(&mut page, [0, 0, 1366, 600], [10, 10, 10]);
        assert_eq!(changed_areas(&base, &page), None);
        // A different size: send it all.
        assert_eq!(changed_areas(&base, &RgbaImage::new(800, 600)), None);
    }
}

#[cfg(all(test, windows))]
mod capture_tests {
    /// The graphics card's picture has the ordinary copy's size; beside the Training Program's
    /// stream (only one fits) the screenshot still comes, with the recorder's picture when the
    /// screen changed. Needs a real screen: run by hand,
    /// `cargo test --profile quick screen::capture_tests -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn the_card_gives_a_whole_picture_and_shares_the_recorders() {
        let t = std::time::Instant::now();
        let copy = super::capture_full().unwrap();
        let copy_ms = t.elapsed().as_millis();
        let t = std::time::Instant::now();
        let card = super::stream_frame().expect("no picture from the card");
        let card_ms = t.elapsed().as_millis();
        assert_eq!(card.dimensions(), copy.dimensions());
        let diff = copy.as_raw().iter().zip(card.as_raw()).filter(|(a, b)| a.abs_diff(**b) > 8).count() as f64 / copy.as_raw().len() as f64;
        println!("ordinary copy {copy_ms} ms; card {card_ms} ms; {:.2}% of values differ", diff * 100.0);

        let m = super::primary_monitor().unwrap();
        let rect = (m.x().unwrap(), m.y().unwrap(), m.width().unwrap(), m.height().unwrap());
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let s2 = stop.clone();
        let rec = std::thread::spawn(move || {
            let mut g = crate::recorder::Grabber::at(60);
            while !s2.load(std::sync::atomic::Ordering::Relaxed) {
                g.grab(rect, 256, 144);
                g.wait(std::time::Duration::from_millis(50));
            }
            g.streaming()
        });
        std::thread::sleep(std::time::Duration::from_millis(500));
        assert!(super::stream_frame().is_none(), "a second stream started beside the recorder's");
        for _ in 0..3 {
            let (img, from, took) = super::capture_now().unwrap();
            assert_eq!(img.dimensions(), copy.dimensions());
            println!("beside the recorder: from the {from} in {} ms", took.as_millis());
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(rec.join().unwrap(), "the recorder's stream didn't start");
    }
}
