//! The system's own decoder for clips on Windows (see decode.rs): Media Foundation's Source
//! Reader. Windows' licence covers the AAC, H.264 and HEVC decoders it uses, so Panoram ships
//! none of its own. HEVC works only when the HEVC Video Extensions are installed from the
//! Microsoft Store; without them the error says so.
//!
//! Threading: Media Foundation's objects are free-threaded (they live in COM's multithreaded
//! apartment and need no marshalling), so the decoder can be created on one thread and used on
//! another. Every call that touches Media Foundation first joins the multithreaded apartment on
//! the calling thread (once per thread, see `com`), which makes the move between threads safe and
//! is why `MfDecoder` can promise `Send` even though the `windows` crate's interface wrappers
//! don't. The decoder is never shared between threads at the same time (`&mut self` for reads).

use super::decode::{scaled, Decoder, Frame, Info, Packet};
use anyhow::{anyhow, bail, Context, Result};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows::core::{Interface, GUID, PCWSTR};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
use windows::Win32::System::Variant::{VT_I8, VT_UI8};

const AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const SOURCE: u32 = MF_SOURCE_READER_MEDIASOURCE.0 as u32;
/// Media Foundation counts time in 100-nanosecond units.
const TICKS: f64 = 10_000_000.0;
const HEVC_NEEDED: &str = "this video is in HEVC, which Windows plays only with the HEVC Video Extensions from the Microsoft Store";

/// Joins COM's multithreaded apartment on this thread, once, and leaves it when the thread ends.
/// A thread already in a single-threaded apartment stays there: Media Foundation's objects work
/// from either.
struct Com(bool);
impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}
thread_local!(static COM: Com = Com(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok()));
fn com() {
    COM.with(|_| {});
}

/// Media Foundation stays started while any decoder is open (MFStartup and MFShutdown count).
struct Started;
impl Started {
    fn new() -> Result<Self> {
        com();
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) }.context("Windows' media decoder didn't start")?;
        Ok(Started)
    }
}
impl Drop for Started {
    fn drop(&mut self) {
        com();
        unsafe {
            let _ = MFShutdown();
        }
    }
}

/// The pictures as the video processor hands them over.
#[derive(Default)]
struct Picture {
    /// The frame's full size, and the part of it that shows (H.264 pads 1080 rows to 1088).
    w: u32,
    h: u32,
    show: (u32, u32, u32, u32),
    /// Bytes from one row to the next, negative when the image is stored bottom row first.
    stride: i32,
}

pub struct MfDecoder {
    // Released before `_mf` shuts Media Foundation down (fields drop in this order).
    reader: IMFSourceReader,
    info: Info,
    audio: bool,
    video: bool,
    /// How far each stream has got, in seconds, and whether it has ended: the one behind is read
    /// next, so sound and pictures come out in time order.
    audio_t: f64,
    video_t: f64,
    audio_done: bool,
    video_done: bool,
    pic: Picture,
    /// For each column of the scaled picture, the source column it comes from (reused).
    xmap: Vec<usize>,
    /// After a seek, packets that end before this are dropped (the reader starts at the key
    /// frame before the spot, which can be seconds earlier).
    skip_until: f64,
    _mf: Started,
}

// See the comment at the top: the objects are free-threaded and every use joins the MTA first.
unsafe impl Send for MfDecoder {}

pub fn open(path: &Path, max_w: u32) -> Result<Box<dyn Decoder>> {
    let mf = Started::new()?;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    unsafe {
        let mut attrs: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attrs, 1)?;
        let attrs = attrs.ok_or_else(|| anyhow!("Windows' media decoder didn't start"))?;
        // Advanced processing converts to RGB and also resizes, so big videos arrive small.
        attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
        let reader = MFCreateSourceReaderFromURL(PCWSTR(wide.as_ptr()), &attrs).context("Windows can't read this file")?;
        let _ = reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false);

        let mut info = Info::default();
        let audio = reader.GetNativeMediaType(AUDIO, 0).is_ok() && {
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
            reader.SetStreamSelection(AUDIO, true).is_ok() && reader.SetCurrentMediaType(AUDIO, None, &t).is_ok()
        };
        if audio {
            let cur = reader.GetCurrentMediaType(AUDIO)?;
            let rate = cur.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?;
            let channels = cur.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)?.clamp(1, u16::MAX as u32) as u16;
            info.audio = Some((rate, channels));
        } else {
            let _ = reader.SetStreamSelection(AUDIO, false);
        }

        let mut video = false;
        if let Ok(native) = reader.GetNativeMediaType(VIDEO, 0) {
            let hevc = native.GetGUID(&MF_MT_SUBTYPE).map_or(false, |g| g == MFVideoFormat_HEVC || g == MFVideoFormat_HEVC_ES);
            let (w, h) = frame_size(&native);
            let (_, _, sw, sh) = shown(&native, w, h);
            let (tw, th) = scaled(sw, sh, max_w);
            let rgb = |size: bool| -> windows::core::Result<IMFMediaType> {
                let t = MFCreateMediaType()?;
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
                if size && tw > 0 {
                    t.SetUINT64(&MF_MT_FRAME_SIZE, (tw as u64) << 32 | th as u64)?;
                }
                Ok(t)
            };
            let _ = reader.SetStreamSelection(VIDEO, true);
            // Ask for the small size first; if the processor won't resize, take the full size
            // and scale here.
            video = reader.SetCurrentMediaType(VIDEO, None, &rgb(true)?).is_ok() || reader.SetCurrentMediaType(VIDEO, None, &rgb(false)?).is_ok();
            if !video {
                let _ = reader.SetStreamSelection(VIDEO, false);
                if hevc {
                    bail!(HEVC_NEEDED);
                }
                if !audio {
                    bail!("Windows has no decoder for this video's format");
                }
                // A picture format Windows can't decode, beside sound it can: play the sound.
            } else if tw > 0 {
                info.video = Some((tw, th));
            }
        }
        if !audio && !video {
            bail!("no sound or pictures Windows can play in this file");
        }

        info.duration = duration(&reader);
        let video = video && info.video.is_some();
        let mut d = MfDecoder {
            reader,
            info,
            audio,
            video,
            audio_t: 0.0,
            video_t: 0.0,
            audio_done: !audio,
            video_done: !video,
            pic: Picture::default(),
            xmap: Vec::new(),
            skip_until: f64::NEG_INFINITY,
            _mf: mf,
        };
        if d.video {
            d.read_picture_type()?;
        }
        Ok(Box::new(d))
    }
}

/// Width and height from a media type (packed into one number: width high, height low).
fn frame_size(t: &IMFMediaType) -> (u32, u32) {
    match unsafe { t.GetUINT64(&MF_MT_FRAME_SIZE) } {
        Ok(v) => ((v >> 32) as u32, v as u32),
        Err(_) => (0, 0),
    }
}

/// The part of a `w` x `h` frame that shows: x, y, width, height.
fn shown(t: &IMFMediaType, w: u32, h: u32) -> (u32, u32, u32, u32) {
    let mut area = MFVideoArea::default();
    let bytes = unsafe { std::slice::from_raw_parts_mut(&mut area as *mut MFVideoArea as *mut u8, std::mem::size_of::<MFVideoArea>()) };
    if unsafe { t.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, bytes, None) }.is_ok() {
        let (x, y) = (area.OffsetX.value.max(0) as u32, area.OffsetY.value.max(0) as u32);
        let (aw, ah) = (area.Area.cx.max(0) as u32, area.Area.cy.max(0) as u32);
        if aw > 0 && ah > 0 && x + aw <= w && y + ah <= h {
            return (x, y, aw, ah);
        }
    }
    (0, 0, w, h)
}

fn duration(reader: &IMFSourceReader) -> f64 {
    match unsafe { reader.GetPresentationAttribute(SOURCE, &MF_PD_DURATION) } {
        Ok(v) => unsafe {
            let inner = &v.Anonymous.Anonymous;
            if inner.vt == VT_UI8 {
                inner.Anonymous.uhVal as f64 / TICKS
            } else {
                0.0
            }
        },
        Err(_) => 0.0,
    }
}

impl MfDecoder {
    /// The size and row layout of the pictures the reader now hands out (asked again when the
    /// reader says they changed).
    fn read_picture_type(&mut self) -> Result<()> {
        let cur = unsafe { self.reader.GetCurrentMediaType(VIDEO) }?;
        let (w, h) = frame_size(&cur);
        if w == 0 || h == 0 {
            bail!("the video has no picture size");
        }
        let stride = unsafe { cur.GetUINT32(&MF_MT_DEFAULT_STRIDE) }.map(|s| s as i32).unwrap_or((w * 4) as i32);
        self.pic = Picture { w, h, show: shown(&cur, w, h), stride };
        let (tw, _) = self.info.video.unwrap_or((w, h));
        let (sx, _, sw, _) = self.pic.show;
        self.xmap.clear();
        self.xmap.extend((0..tw as usize).map(|x| (sx as usize + x * sw as usize / tw as usize) * 4));
        Ok(())
    }

    /// Reads one sample from `stream`. None when it gave nothing this time (a gap, a type change
    /// or the end).
    fn read(&mut self, stream: u32) -> Result<Option<Packet>> {
        let (mut flags, mut ts) = (0u32, 0i64);
        let mut sample: Option<IMFSample> = None;
        com();
        let res = unsafe { self.reader.ReadSample(stream, 0, None, Some(&mut flags), Some(&mut ts), Some(&mut sample)) };
        let is_video = stream == VIDEO;
        if let Err(e) = res {
            return Err(self.decode_error(is_video, e));
        }
        let flags = flags as i32;
        if flags & MF_SOURCE_READERF_ERROR.0 != 0 {
            return Err(self.decode_error(is_video, windows::core::Error::from_hresult(windows::core::HRESULT(0x80004005u32 as i32))));
        }
        let at = ts as f64 / TICKS;
        if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 != 0 {
            if is_video {
                self.video_done = true;
            } else {
                self.audio_done = true;
            }
        }
        if is_video && flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 != 0 {
            self.read_picture_type()?;
        }
        let Some(sample) = sample else {
            // A gap in the stream (a tick) still moves its time on.
            if flags & MF_SOURCE_READERF_STREAMTICK.0 != 0 {
                if is_video {
                    self.video_t = self.video_t.max(at);
                } else {
                    self.audio_t = self.audio_t.max(at);
                }
            }
            return Ok(None);
        };
        let dur = unsafe { sample.GetSampleDuration() }.unwrap_or(0) as f64 / TICKS;
        if is_video {
            self.video_t = at + dur.max(0.001);
            if at + dur <= self.skip_until {
                return Ok(None);
            }
            Ok(Some(Packet::Video(self.picture(&sample, at)?)))
        } else {
            let samples = audio_samples(&sample)?;
            let (rate, ch) = self.info.audio.unwrap_or((48_000, 1));
            let frames = samples.len() / ch as usize;
            let end = at + frames as f64 / rate as f64;
            self.audio_t = end;
            if end <= self.skip_until || frames == 0 {
                return Ok(None);
            }
            if at < self.skip_until {
                // Starts before the spot asked for: keep only the part from the spot on.
                let cut = (((self.skip_until - at) * rate as f64) as usize).min(frames) * ch as usize;
                return Ok(Some(Packet::Audio { at: self.skip_until, samples: samples[cut..].to_vec() }));
            }
            Ok(Some(Packet::Audio { at, samples }))
        }
    }

    fn decode_error(&self, video: bool, e: windows::core::Error) -> anyhow::Error {
        if video {
            let hevc = unsafe { self.reader.GetNativeMediaType(VIDEO, 0) }
                .and_then(|t| unsafe { t.GetGUID(&MF_MT_SUBTYPE) })
                .map_or(false, |g| g == MFVideoFormat_HEVC || g == MFVideoFormat_HEVC_ES);
            if hevc {
                return anyhow!(HEVC_NEEDED);
            }
            anyhow!(e).context("Windows couldn't decode the video")
        } else {
            anyhow!(e).context("Windows couldn't decode the sound")
        }
    }

    /// One picture as RGBA at the size in `Info::video`: in one pass, top row first, blue and red
    /// swapped back, scaled here when the video processor didn't do it.
    fn picture(&self, sample: &IMFSample, at: f64) -> Result<Frame> {
        let (tw, th) = self.info.video.ok_or_else(|| anyhow!("no video"))?;
        let buffer = unsafe { sample.ConvertToContiguousBuffer() }.context("Windows couldn't hand over the picture")?;
        let Picture { w, h, show: (_, sy, _, sh), stride } = self.pic;
        let mut rgba = vec![0u8; tw as usize * th as usize * 4];
        // A 2D buffer knows its own row layout (and whether it's upside down); otherwise the
        // media type's stride says it.
        let two_d = buffer.cast::<IMF2DBuffer>().ok();
        let (base, pitch, locked_len) = unsafe {
            let mut p: *mut u8 = std::ptr::null_mut();
            let mut pitch = 0i32;
            if two_d.as_ref().is_some_and(|b| b.Lock2D(&mut p, &mut pitch).is_ok()) {
                (p as *const u8, pitch as isize, None)
            } else {
                let mut len = 0u32;
                buffer.Lock(&mut p, None, Some(&mut len))?;
                let pitch = stride as isize;
                // Bottom-up: the top row is the last one in memory.
                let top = if pitch < 0 { p.offset(-pitch * (h as isize - 1)) } else { p };
                (top as *const u8, pitch, Some(len as usize))
            }
        };
        let row_bytes = (w as usize) * 4;
        let fits = match locked_len {
            Some(len) => !base.is_null() && pitch.unsigned_abs() >= row_bytes && pitch.unsigned_abs() * h as usize <= len,
            None => !base.is_null() && pitch.unsigned_abs() >= row_bytes,
        };
        if fits {
            for (y, out) in rgba.chunks_exact_mut(tw as usize * 4).enumerate() {
                let src_y = (sy as usize + y * sh as usize / th as usize).min(h as usize - 1);
                let row = unsafe { std::slice::from_raw_parts(base.offset(pitch * src_y as isize), row_bytes) };
                for (px, &x) in out.chunks_exact_mut(4).zip(&self.xmap) {
                    if let Some(s) = row.get(x..x + 4) {
                        px.copy_from_slice(&[s[2], s[1], s[0], 255]);
                    }
                }
            }
        }
        unsafe {
            match &two_d {
                Some(b) if locked_len.is_none() => {
                    let _ = b.Unlock2D();
                }
                _ => {
                    let _ = buffer.Unlock();
                }
            }
        }
        if !fits {
            bail!("the picture Windows handed over is the wrong size");
        }
        Ok(Frame { w: tw, h: th, rgba, at })
    }
}

/// A sound sample's interleaved f32 values.
fn audio_samples(sample: &IMFSample) -> Result<Vec<f32>> {
    unsafe {
        let buffer = sample.ConvertToContiguousBuffer().context("Windows couldn't hand over the sound")?;
        let mut p: *mut u8 = std::ptr::null_mut();
        let mut len = 0u32;
        buffer.Lock(&mut p, None, Some(&mut len))?;
        let out = if p.is_null() {
            Vec::new()
        } else {
            std::slice::from_raw_parts(p, len as usize).chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect()
        };
        let _ = buffer.Unlock();
        Ok(out)
    }
}

impl Decoder for MfDecoder {
    fn info(&self) -> &Info {
        &self.info
    }

    fn next(&mut self) -> Result<Option<Packet>> {
        loop {
            let stream = match (self.audio_done, self.video_done) {
                (true, true) => return Ok(None),
                (false, true) => AUDIO,
                (true, false) => VIDEO,
                (false, false) if self.audio_t <= self.video_t => AUDIO,
                _ => VIDEO,
            };
            if let Some(p) = self.read(stream)? {
                return Ok(Some(p));
            }
        }
    }

    fn seek(&mut self, secs: f64) -> Result<()> {
        com();
        let secs = secs.max(0.0);
        let mut pos = PROPVARIANT::default();
        unsafe {
            let inner = &mut *pos.Anonymous.Anonymous;
            inner.vt = VT_I8;
            inner.Anonymous.hVal = (secs * TICKS) as i64;
            self.reader.SetCurrentPosition(&GUID::zeroed(), &pos).context("Windows couldn't move to that spot in the clip")?;
        }
        self.audio_done = !self.audio;
        self.video_done = !self.video;
        self.audio_t = secs;
        self.video_t = secs;
        self.skip_until = secs;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::process::Command;

    /// ffmpeg on PATH, or where winget puts it on the owner's machine; None skips the test.
    fn ffmpeg() -> Option<PathBuf> {
        if Command::new("ffmpeg").arg("-version").output().map_or(false, |o| o.status.success()) {
            return Some("ffmpeg".into());
        }
        let local = std::env::var_os("LOCALAPPDATA")?;
        let p = PathBuf::from(local)
            .join(r"Microsoft\WinGet\Packages\Gyan.FFmpeg_Microsoft.Winget.Source_8wekyb3d8bbwe\ffmpeg-9.1-full_build\bin\ffmpeg.exe");
        p.exists().then_some(p)
    }

    /// Makes `name` with ffmpeg from these arguments; None (with a note) when ffmpeg is missing
    /// or can't make that format.
    fn make(name: &str, args: &[&str]) -> Option<PathBuf> {
        let Some(ff) = ffmpeg() else {
            eprintln!("skipped: ffmpeg isn't installed");
            return None;
        };
        let dir = std::env::temp_dir().join(format!("panoram-clip-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).ok()?;
        let out = dir.join(name);
        let ok = Command::new(ff).args(["-y", "-loglevel", "error"]).args(args).arg(&out).status().map_or(false, |s| s.success());
        if !ok {
            eprintln!("skipped: ffmpeg couldn't make {name}");
            return None;
        }
        Some(out)
    }

    const BARS: [&str; 6] = ["-f", "lavfi", "-i", "smptebars=size=1280x720:rate=30", "-f", "lavfi"];

    fn av(name: &str, vcodec: &[&str], acodec: &[&str]) -> Option<PathBuf> {
        let mut args: Vec<&str> = BARS.to_vec();
        args.extend(["-i", "sine=frequency=440:sample_rate=44100", "-t", "2"]);
        args.extend(vcodec);
        args.extend(acodec);
        make(name, &args)
    }

    const H264: [&str; 4] = ["-c:v", "libx264", "-pix_fmt", "yuv420p"];
    const AAC: [&str; 2] = ["-c:a", "aac"];

    struct Read {
        samples: usize,
        frames: Vec<Frame>,
    }

    fn read_all(d: &mut dyn Decoder) -> Read {
        let mut r = Read { samples: 0, frames: Vec::new() };
        while let Some(p) = d.next().expect("decodes") {
            match p {
                Packet::Audio { samples, .. } => r.samples += samples.len(),
                Packet::Video(f) => r.frames.push(f),
            }
        }
        r
    }

    fn pixel(f: &Frame, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * f.w + x) * 4) as usize;
        [f.rgba[i], f.rgba[i + 1], f.rgba[i + 2], f.rgba[i + 3]]
    }

    fn check_video_and_sound(path: &Path) {
        let mut d = open(path, 640).expect("opens");
        let info = d.info().clone();
        println!("{}: {:?}", path.display(), info);
        assert_eq!(info.video, Some((640, 360)));
        let (rate, ch) = info.audio.expect("has sound");
        assert!((info.duration - 2.0).abs() < 0.15, "duration {}", info.duration);
        let r = read_all(d.as_mut());
        let want = rate as f64 * 2.0 * ch as f64;
        assert!((r.samples as f64 - want).abs() / want < 0.06, "{} samples, want about {want}", r.samples);
        assert!((55..=62).contains(&r.frames.len()), "{} frames", r.frames.len());
        assert!(r.frames.windows(2).all(|w| w[1].at > w[0].at), "frame times go up");
        let f = &r.frames[r.frames.len() / 2];
        assert_eq!((f.w, f.h, f.rgba.len()), (640, 360, 640 * 360 * 4));
        // smptebars: the second bar of the top part is yellow (red and green, no blue). If red
        // and blue were swapped it would be cyan; upside down it would be the white block below.
        let [r_, g, b, a] = pixel(f, 640 * 3 / 14, 360 / 4);
        assert!(r_ > 140 && g > 140 && b < 80 && a == 255, "yellow bar is {:?}", [r_, g, b, a]);
        // Fourth bar is green, sixth is red.
        let [r_, g, b, _] = pixel(f, 640 * 7 / 14, 360 / 4);
        assert!(g > 120 && r_ < 80 && b < 80, "green bar is {:?}", [r_, g, b]);
        let [r_, g, b, _] = pixel(f, 640 * 11 / 14, 360 / 4);
        assert!(r_ > 120 && g < 80 && b < 80, "red bar is {:?}", [r_, g, b]);
    }

    #[test]
    fn mp4_h264_aac() {
        let Some(p) = av("a.mp4", &H264, &AAC) else { return };
        check_video_and_sound(&p);
    }

    #[test]
    fn mov_h264_aac() {
        let Some(p) = av("a.mov", &H264, &AAC) else { return };
        check_video_and_sound(&p);
    }

    #[test]
    fn m4v_h264_aac() {
        let mut v = H264.to_vec();
        v.extend(["-f", "mp4"]);
        let Some(p) = av("a.m4v", &v, &AAC) else { return };
        check_video_and_sound(&p);
    }

    fn check_sound_only(path: &Path) {
        let mut d = open(path, 640).expect("opens");
        let info = d.info().clone();
        println!("{}: {:?}", path.display(), info);
        assert_eq!(info.video, None);
        let (rate, ch) = info.audio.expect("has sound");
        assert!((info.duration - 2.0).abs() < 0.15, "duration {}", info.duration);
        let r = read_all(d.as_mut());
        let want = rate as f64 * 2.0 * ch as f64;
        assert!((r.samples as f64 - want).abs() / want < 0.06, "{} samples, want about {want}", r.samples);
    }

    #[test]
    fn m4a_aac() {
        let Some(p) = make("a.m4a", &["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=44100", "-t", "2", "-c:a", "aac"]) else { return };
        check_sound_only(&p);
    }

    #[test]
    fn mp3_through_windows() {
        let Some(p) = make("a.mp3", &["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=44100", "-t", "2", "-c:a", "libmp3lame"]) else { return };
        check_sound_only(&p);
    }

    #[test]
    fn video_without_sound() {
        let Some(p) = make("red.mp4", &["-f", "lavfi", "-i", "color=c=red:size=320x240:rate=25", "-t", "2", "-c:v", "libx264", "-pix_fmt", "yuv420p"]) else { return };
        let mut d = open(&p, 640).expect("opens");
        let info = d.info().clone();
        println!("{}: {:?}", p.display(), info);
        assert_eq!((info.audio, info.video), (None, Some((320, 240))));
        let r = read_all(d.as_mut());
        assert!((48..=52).contains(&r.frames.len()), "{} frames", r.frames.len());
        let [r_, g, b, _] = pixel(&r.frames[10], 160, 120);
        assert!(r_ > 200 && g < 60 && b < 60, "red is {:?}", [r_, g, b]);
    }

    #[test]
    fn seeks() {
        let Some(p) = av("seek.mp4", &H264, &AAC) else { return };
        let mut d = open(&p, 640).expect("opens");
        d.next().unwrap();
        d.seek(1.0).expect("seeks");
        let (mut audio, mut video) = (None, None);
        while audio.is_none() || video.is_none() {
            match d.next().unwrap().expect("more after the seek") {
                Packet::Audio { at, .. } => {
                    audio.get_or_insert(at);
                }
                Packet::Video(f) => {
                    video.get_or_insert(f.at);
                }
            }
        }
        let (a, v) = (audio.unwrap(), video.unwrap());
        println!("after seek(1.0): sound at {a:.3}, picture at {v:.3}");
        assert!((a - 1.0).abs() < 0.05, "sound starts at {a}");
        assert!((0.95..1.05).contains(&v), "picture starts at {v}");
    }

    #[test]
    fn hevc_plays_or_says_what_it_needs() {
        let v = ["-c:v", "libx265", "-pix_fmt", "yuv420p", "-tag:v", "hvc1", "-x265-params", "log-level=error"];
        let Some(p) = av("hevc.mp4", &v, &AAC) else { return };
        match open(&p, 640).and_then(|mut d| {
            let r = read_all(d.as_mut());
            if r.frames.is_empty() {
                bail!("no pictures")
            }
            Ok(r.frames.len())
        }) {
            Ok(n) => println!("HEVC plays here ({n} frames)"),
            Err(e) => {
                println!("HEVC: {e:#}");
                assert!(format!("{e:#}").contains("HEVC Video Extensions"), "{e:#}");
            }
        }
    }

    #[test]
    fn wmv() {
        let Some(p) = av("a.wmv", &["-c:v", "wmv2"], &["-c:a", "wmav2"]) else { return };
        let mut d = open(&p, 640).expect("opens");
        println!("{}: {:?}", p.display(), d.info());
        let r = read_all(d.as_mut());
        println!("wmv: {} samples, {} frames", r.samples, r.frames.len());
        assert!(r.samples > 0 && !r.frames.is_empty());
    }
}
