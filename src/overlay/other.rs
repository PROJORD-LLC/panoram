//! macOS and Linux: the same bar, drawn by the same code, in the window [`crate::bar_window`]
//! makes there. This loop is Windows' loop (windows.rs) with the window's calls swapped for that
//! one's; Windows keeps its own, driven by its window messages.

use super::{spot_path, Bar};
use crate::bar_window::{Mouse, Window};
use crate::meter::VoiceMeter;
use crate::ui_state::Captions;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Set by [`wake`]; the loop sleeps on it while nothing changes.
static WOKEN: Mutex<bool> = Mutex::new(false);
static WAKER: Condvar = Condvar::new();

pub fn wake() {
    if let Ok(mut w) = WOKEN.lock() {
        *w = true;
        WAKER.notify_all();
    }
}

/// Sleeps for `d`, or less if something wakes the bar.
fn sleep(d: Duration) {
    let Ok(w) = WOKEN.lock() else { return };
    if let Ok((mut w, _)) = WAKER.wait_timeout_while(w, d, |w| !*w) {
        *w = false;
    }
}

/// When a program comes to the front, the bar goes back on top then, and again shortly after
/// (as on Windows: a game often goes full screen a moment after it's in front).
const RAISE_AFTER: [Duration; 3] = [Duration::ZERO, Duration::from_millis(300), Duration::from_millis(1500)];

pub struct Overlay {
    closed: Arc<AtomicBool>,
}

impl Overlay {
    /// Starts the bar, driven by `voice` and `captions`. Returns at once; the bar lives on its
    /// own thread until [`Overlay::hide`].
    pub fn show(voice: Arc<VoiceMeter>, captions: Arc<Captions>) -> Overlay {
        let closed = Arc::new(AtomicBool::new(false));
        let c = closed.clone();
        let _ = std::thread::Builder::new().name("overlay".into()).spawn(move || run(&voice, &captions, &c));
        Overlay { closed }
    }

    pub fn hide(&self) {
        self.closed.store(true, Ordering::SeqCst);
        wake();
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        self.hide();
    }
}

/// `--bar-check`: opens the bar's window, shows a real frame of the bar in it, and checks
/// the window is where it should be, on top, click-through, and (macOS) left out of
/// Panoram's own screen pictures. Returns what was checked.
pub fn check() -> Result<String, String> {
    use crate::meter::Reading;
    use crate::ui_state::{Shown, Tone};
    let mut win = Window::open().map_err(|e| e.to_string())?;
    let dpi = win.scale();
    let area = win.area();
    let mut bar = Bar::new(dpi, area);
    let talk = Reading { level: 0.6, pitch: 0.5, active: true };
    let quiet = Reading { level: 0.0, pitch: 0.4, active: false };
    let ask = Shown { id: 1, text: "Delete 3 files?".into(), message: true, tone: Tone::Confirm, pinned: true, ..Default::default() };
    for i in 0..160 {
        if i < 36 {
            bar.step(1.0 / 60.0, talk, false, &Shown::default());
        } else {
            bar.step(1.0 / 60.0, quiet, false, &ask);
        }
    }
    let (x, y, w, h) = bar.frame_rect().ok_or("the bar didn't open")?;
    let (w, h) = (w as usize, h as usize);
    let mut frame = vec![0u8; w * h * 4];
    bar.render(&mut frame, w, h, x as f32, y as f32);
    // Linux: what's behind, read before the bar shows, to put back in screen pictures.
    let mut behind = Vec::new();
    let read = (!win.reads_behind_itself()).then(|| win.read_behind(x, y, w, h, &mut behind)).flatten();
    win.show(&frame, w, h, x, y);
    win.take_mouse(None, false);
    let mut notes = vec![format!("scale {dpi}, work area {:?}, the bar at {x},{y} {w}x{h}", (area.l, area.t, area.r, area.b))];
    let mut result = win.verify(&frame, w, h, x, y, &mut notes);
    if result.is_ok() && read.is_some() {
        // Panoram's own screen picture shows what's behind the bar, not the bar.
        match crate::screen::capture_full() {
            Ok(img) => {
                let mut shot = vec![0u8; w * h * 4];
                for j in 0..h {
                    for i in 0..w {
                        if let Some(p) = img.get_pixel_checked((x + i as i32) as u32, (y + j as i32) as u32) {
                            shot[(j * w + i) * 4..][..4].copy_from_slice(&[p.0[2], p.0[1], p.0[0], 255]);
                        }
                    }
                }
                let solid: Vec<u8> = behind.chunks(4).flat_map(|p| [p[0], p[1], p[2], 255]).collect();
                let to_behind = crate::bar_window::distance(&solid, w, h, &shot, w * 4).unwrap_or(255.0);
                let to_bar = crate::bar_window::distance(&frame, w, h, &shot, w * 4).unwrap_or(0.0);
                notes.push(format!("Panoram's screen picture vs what's behind the bar: {to_behind:.1}, vs the bar: {to_bar:.1}"));
                if to_behind > 2.0 {
                    result = Err("the bar shows in Panoram's own screen picture".into());
                } else {
                    notes.push("left out of Panoram's screen pictures (what's behind it is put back)".into());
                }
            }
            Err(e) => notes.push(format!("couldn't take a screen picture: {e}")),
        }
    }
    win.close();
    crate::bar_window::pump(0.3);
    let fail = |e: String, notes: &[String]| format!("{}\n{e}", notes.join("\n"));
    result.map_err(|e| fail(e, &notes))?;
    // The real loop: a status line opens the bar, as when Pano starts on a request.
    let captions = Arc::new(Captions::default());
    let overlay = Overlay::show(VoiceMeter::new(), captions.clone());
    crate::bar_window::pump(0.5);
    captions.set("Opening Chrome".into());
    wake();
    crate::bar_window::pump(1.5);
    let seen = crate::bar_window::shown_now();
    overlay.hide();
    crate::bar_window::pump(0.3);
    match seen {
        Some(at) => notes.push(format!("Panoram's own bar loop showed \"Opening Chrome\" at {at}")),
        None => return Err(fail("Panoram's own bar loop didn't show the bar for a status line".into(), &notes)),
    }
    Ok(notes.join("\n"))
}

fn run(voice: &VoiceMeter, captions: &Captions, closed: &AtomicBool) {
    let mut win = match Window::open() {
        Ok(w) => w,
        Err(e) => {
            crate::logs::append("overlay", &format!("no window for the bar: {e}"));
            return;
        }
    };
    let dpi = win.scale();
    let mut area = win.area();
    let mut bar = Bar::new(dpi, area);
    if let Ok(s) = std::fs::read_to_string(spot_path()) {
        bar.restore_spot(&s);
    }
    bar.reduce = win.reduce_motion();
    let (max_w, max_h) = Bar::max_frame(dpi, area);
    let (grab_w, grab_h) = Bar::max_backdrop(dpi, area);
    // What's behind the bar, for its frosted background. It stays in this buffer: it's never
    // saved or sent anywhere.
    let mut behind: Vec<u8> = Vec::new();
    let mut next_grab = Instant::now();
    let mut grabs_logged = 0;
    let mut frame: Vec<u8> = Vec::new();
    let mut last = Instant::now();
    let mut on_screen = false;
    let mut drawn: Option<(i32, i32, i32, i32)> = None;
    let mut was_down = false;
    let mut hot = false;
    let mut taking: Option<(i32, i32, i32, i32)> = None;
    let mut raise_at: Vec<Instant> = Vec::new();

    while !closed.load(Ordering::SeqCst) {
        let now = Instant::now();
        let dt = now.duration_since(last).as_secs_f32().min(0.1);
        last = now;
        let busy = captions.is_busy();

        // The pointer, and the left button pressed or let go on the bar.
        let (mx, my, down) = win.pointer();
        if down && !was_down && hot {
            bar.press(mx, my);
        }
        was_down = down;
        if bar.dragging() {
            bar.drag_to(mx, my);
        }
        if !down && bar.dragging() && bar.release() {
            if let Some(url) = bar.take_link() {
                crate::connect::open_page(url);
            }
        }
        hot = super::tick(&mut bar, dt, (mx, my), busy, voice, captions, &mut area, || (win.area(), win.reduce_motion()));
        // Where the window takes the mouse. A window that learns where the pointer is only
        // while it's over the window (Linux) takes it over the whole bar whenever Panoram
        // isn't acting; the others only once the pointer is there, as on Windows.
        let take = match win.mouse() {
            Mouse::WhenOver if hot => bar.frame_rect(),
            Mouse::OverBar if bar.dragging() || (!crate::actor::sent_recently() && bar.clickable()) => {
                let (x, y, w, h) = bar.outline();
                Some((x.floor() as i32, y.floor() as i32, w.ceil() as i32, h.ceil() as i32))
            }
            _ => None,
        };
        if take != taking {
            win.take_mouse(take, hot);
            taking = take;
        }
        if win.front_changed() {
            crate::media::front_changed();
            raise_at = RAISE_AFTER.iter().map(|d| now + *d).collect();
        }

        // The frosted background: read what's behind the bar now and then while it's up, and
        // redraw only if it changed. A window that can't leave itself out of the read (X11)
        // reads once, just before it shows, around where the bar can grow.
        let rect = bar.frame_rect();
        if bar.shown() && now >= next_grab {
            next_grab = now + super::BLUR_EVERY;
            let region = if win.reads_behind_itself() {
                bar.backdrop_region()
            } else if !on_screen {
                // Centred on the bar, as much as fits in the work area.
                rect.map(|(x, y, w, h)| {
                    let (gw, gh) = ((grab_w as f32).min(area.r - area.l), (grab_h as f32).min(area.b - area.t));
                    let gx = (x as f32 + w as f32 / 2.0 - gw / 2.0).clamp(area.l, area.r - gw);
                    let gy = (y as f32 + h as f32 / 2.0 - gh / 2.0).clamp(area.t, area.b - gh);
                    (gx as i32, gy as i32, gw as i32, gh as i32)
                })
            } else {
                None
            };
            if let Some((gx, gy, gw, gh)) = region {
                let (gw, gh) = ((gw.max(1) as usize).min(grab_w), (gh.max(1) as usize).min(grab_h));
                let read_at = Instant::now();
                if let Some(stride) = win.read_behind(gx, gy, gw, gh, &mut behind) {
                    if grabs_logged < 3 {
                        grabs_logged += 1;
                        crate::logs::append("overlay", &format!("read {gw}x{gh} behind the bar in {:.2} ms", read_at.elapsed().as_secs_f64() * 1000.0));
                    }
                    if bar.set_backdrop(&behind, stride, gx, gy, gw, gh) {
                        drawn = None;
                    }
                }
            }
        }
        let animating = bar.animating();
        match rect {
            Some(rect) => {
                if raise_at.first().is_some_and(|t| *t <= now) {
                    raise_at.remove(0);
                    win.raise();
                }
                // Draw only when something changed.
                if animating || drawn != Some(rect) || !on_screen {
                    let (fx, fy) = (rect.0, rect.1);
                    let (fw, fh) = super::frame_size(rect, max_w, max_h);
                    frame.clear();
                    frame.resize(fw * fh * 4, 0);
                    bar.render(&mut frame, fw, fh, fx as f32, fy as f32);
                    win.show(&frame, fw, fh, fx, fy);
                    on_screen = true;
                    drawn = Some(rect);
                }
            }
            None => {
                if on_screen {
                    win.hide();
                    on_screen = false;
                    drawn = None;
                }
            }
        }

        // Sleep until the next frame, the next check, or a change.
        // Over the bar, every frame: the pointer is read, so a quick click isn't missed between looks.
        let wait = super::next_wait(&bar, now, animating, hot, on_screen, raise_at.iter());
        if !wait.is_zero() {
            sleep(wait);
        }
    }
    win.close();
}
