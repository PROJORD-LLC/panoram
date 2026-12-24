//! Plays one clip at a time: saves it to a temporary file, decodes it (decode.rs) on its own
//! thread, plays the sound on the default speakers and keeps the latest picture for the bar.
//!
//! The sound sets the clock: a picture shows once the sound has reached its time (a clip with no
//! sound runs on the wall clock). While the person or Pano talks the clip is turned down to a
//! third, smoothly, and back up after. How loud it plays feeds the orb's ripples.

use super::decode::{self, Decoder, Packet};
use crate::widgets::Picture;
use cpal::traits::{DeviceTrait, StreamTrait};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Sound decoded ahead of the speakers.
const AHEAD: f64 = 1.5;
/// Pictures decoded ahead, at most.
const FRAMES_AHEAD: usize = 12;
/// How far the clip goes down while someone talks.
const DUCKED: f32 = 0.33;
/// A clip this big or bigger isn't played (a service handing over a film is out of scope).
pub const MAX_BYTES: usize = 64 * 1024 * 1024;

/// A clip to play.
#[derive(Debug, Clone)]
pub struct Clip {
    /// The file's bytes, or where to download them (https only).
    pub data: Data,
    /// What the service calls it ("Morning briefing"), shown as the title.
    pub title: String,
    /// The service it came from ("Notion"), shown under the title.
    pub by: String,
}

#[derive(Debug, Clone)]
pub enum Data {
    Bytes(Vec<u8>),
    Url(String),
    /// A file its caller keeps and checked (found_sounds.rs): played where it is, never deleted
    /// by the player.
    File(PathBuf),
}

/// What's playing, for the bar and for "what's playing?".
#[derive(Clone)]
pub struct State {
    pub title: String,
    pub by: String,
    pub playing: bool,
    pub position: f32,
    pub duration: f32,
    pub read_at: Instant,
    /// The picture's size, when it's a video.
    pub video: Option<(u32, u32)>,
}

struct Shared {
    state: Option<State>,
    frame: Option<(Arc<Picture>, u64)>,
    /// Asked for by voice, picked up by the clip's thread.
    seek_to: Option<f64>,
    paused: bool,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared { state: None, frame: None, seek_to: None, paused: false });
/// Bumped by every new clip: an older clip's thread sees it changed and ends.
static GENERATION: AtomicU64 = AtomicU64::new(0);
static FRAME_VERSION: AtomicU64 = AtomicU64::new(1);
static DUCK: AtomicBool = AtomicBool::new(false);
/// How loud the clip is right now, 0 to 1 (f32 bits), for the orb.
static LEVEL: AtomicU32 = AtomicU32::new(0);

/// What's playing (None when nothing is).
pub fn state() -> Option<State> {
    SHARED.lock().ok()?.state.clone()
}

/// The latest picture and a number that changes with each new one.
pub fn frame() -> Option<(Arc<Picture>, u64)> {
    SHARED.lock().ok()?.frame.clone()
}

/// Shows a clip and its picture without playing one (pictures of the bar).
#[cfg(test)]
pub(crate) fn set_for_test(state: Option<State>, frame: Option<Arc<Picture>>) {
    if let Ok(mut s) = SHARED.lock() {
        s.state = state;
        s.frame = frame.map(|f| (f, FRAME_VERSION.fetch_add(1, Ordering::Relaxed)));
    }
    crate::media::clip_changed();
}

/// How loud the clip is right now, 0 to 1 (0 when paused or nothing plays).
pub fn level() -> f32 {
    f32::from_bits(LEVEL.load(Ordering::Relaxed))
}

pub fn active() -> bool {
    state().is_some()
}

/// Turns the clip down while someone talks (true), or back up.
pub fn duck(on: bool) {
    DUCK.store(on, Ordering::Relaxed);
}

pub fn pause(on: bool) {
    if let Ok(mut s) = SHARED.lock() {
        s.paused = on;
        if let Some(st) = s.state.as_mut() {
            st.position = position_of(st);
            st.read_at = Instant::now();
            st.playing = !on;
        }
    }
    crate::overlay::wake();
}

/// Moves to this many seconds in.
pub fn seek(secs: f64) {
    if let Ok(mut s) = SHARED.lock() {
        s.seek_to = Some(secs.max(0.0));
    }
}

/// Stops the clip and takes it out of the bar.
pub fn stop() {
    GENERATION.fetch_add(1, Ordering::SeqCst);
    clear();
}

fn clear() {
    if let Ok(mut s) = SHARED.lock() {
        s.state = None;
        s.frame = None;
        s.seek_to = None;
        s.paused = false;
    }
    LEVEL.store(0, Ordering::Relaxed);
    crate::media::clip_changed();
}

fn position_of(st: &State) -> f32 {
    let p = if st.playing { st.position + st.read_at.elapsed().as_secs_f32() } else { st.position };
    if st.duration > 0.0 { p.min(st.duration) } else { p }
}

/// Starts playing a clip, stopping any other first (Pano's one player). Errors (a download that
/// fails, a format the system can't read) come back as a sentence for Pano to say.
pub fn play(clip: Clip) -> Result<(), String> {
    // What's playing stops first (another app's sound, or the clip before this one).
    crate::media::before_new_sound();
    let gen = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("clip".into())
        .spawn(move || run(clip, gen, tx))
        .map_err(|e| format!("Couldn't start the player: {e}"))?;
    // Wait for it to start (or fail) so Pano can say which.
    match rx.recv_timeout(Duration::from_secs(40)) {
        Ok(r) => r,
        Err(_) => Err("The clip took too long to load.".into()),
    }
}

fn current(gen: u64) -> bool {
    GENERATION.load(Ordering::SeqCst) == gen
}

/// The file on disk, downloaded when it's a link.
fn fetch(data: Data) -> Result<PathBuf, String> {
    let bytes = match data {
        Data::Bytes(b) => b,
        Data::Url(url) => download(&url)?,
        Data::File(p) => return Ok(p),
    };
    if bytes.len() > MAX_BYTES {
        return Err("That clip is too big to play here.".into());
    }
    let dir = std::env::temp_dir().join("panoram-clips");
    let _ = std::fs::create_dir_all(&dir);
    // Old clips from an earlier run go.
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            let _ = std::fs::remove_file(e.path());
        }
    }
    let path = dir.join(format!("clip-{}-{}", std::process::id(), GENERATION.load(Ordering::SeqCst)));
    std::fs::write(&path, &bytes).map_err(|e| format!("Couldn't save the clip: {e}"))?;
    Ok(path)
}

fn download(url: &str) -> Result<Vec<u8>, String> {
    if !url.starts_with("https://") {
        return Err("The service gave a link Panoram won't open (only https links are played).".into());
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .into();
    let mut res = agent.get(url).call().map_err(|_| "Couldn't download the clip.".to_string())?;
    if !res.status().is_success() {
        return Err(format!("The clip's link answered {}.", res.status().as_u16()));
    }
    res.body_mut()
        .with_config()
        .limit(MAX_BYTES as u64 + 1)
        .read_to_vec()
        .map_err(|_| "That clip is too big to play here, or its download broke off.".to_string())
}

/// The speakers, fed from a queue of samples at the device's rate and channel count. They move
/// to others when they're picked (audio_devices.rs `hold`), which may take another rate.
struct Out {
    queue: Arc<Mutex<VecDeque<f32>>>,
    /// Frames the speakers have played.
    played: Arc<AtomicU64>,
    fmt: Arc<Mutex<Fmt>>,
    _held: crate::audio_devices::Held,
}

/// The speakers' rate and channel count, and how many times they've opened: each opening is on
/// the speakers in use then.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Fmt {
    rate: u32,
    channels: usize,
    opened: u64,
}

impl Out {
    fn fmt(&self) -> Fmt {
        *self.fmt.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Opens the speakers, with safe listening's guard on the way out: `steady` is the clip's gain
/// once it's measured whole.
fn open_speakers(steady: crate::safe_listening::Steady) -> Option<Out> {
    let queue: Arc<Mutex<VecDeque<f32>>> = Arc::default();
    let played = Arc::new(AtomicU64::new(0));
    let fmt = Arc::new(Mutex::new(Fmt { rate: 0, channels: 0, opened: 0 }));
    let (q, p, f) = (queue.clone(), played.clone(), fmt.clone());
    let held = crate::audio_devices::hold("clip", crate::audio_devices::On::Speakers, move |lost| open_stream(&q, &p, &f, steady.clone(), lost)).ok()?;
    Some(Out { queue, played, fmt, _held: held })
}

/// One stream on the speakers in use, playing from `queue`. What's queued was made for the
/// speakers before, so it's dropped; the player makes it again for these ([`Fmt`]).
fn open_stream(queue: &Arc<Mutex<VecDeque<f32>>>, played: &Arc<AtomicU64>, fmt: &Mutex<Fmt>, steady: crate::safe_listening::Steady, lost: &crate::audio_devices::Lost) -> Result<cpal::Stream, String> {
    let device = crate::audio_devices::output().ok_or("no speakers")?;
    let config = device.default_output_config().map_err(|e| e.to_string())?;
    let format = config.sample_format();
    let config = config.config();
    let ch = config.channels as usize;
    if let Ok(mut q) = queue.lock() {
        q.clear();
    }
    let fill = {
        let (queue, played) = (queue.clone(), played.clone());
        // Down and up with the talk-over fade (crate::fade, Panoram's one fade).
        let mut gain = crate::fade::Fade::new(1.0);
        let rate = config.sample_rate as f32;
        move |out: &mut dyn FnMut(usize, f32), len: usize| {
            let paused = SHARED.lock().map(|s| s.paused).unwrap_or(false);
            let target = if DUCK.load(Ordering::Relaxed) { DUCKED } else { 1.0 };
            if target != gain.target() {
                gain.talk_over(target, rate);
            }
            let frames = len / ch.max(1);
            let mut sum = 0f32;
            let mut q = queue.lock().ok();
            let mut taken = 0u64;
            for n in 0..frames {
                let g = gain.next();
                for c in 0..ch {
                    let v = match (&mut q, paused) {
                        (Some(q), false) => match q.pop_front() {
                            Some(v) => {
                                if c == 0 {
                                    taken += 1;
                                }
                                v * g
                            }
                            None => 0.0,
                        },
                        _ => 0.0,
                    };
                    sum += v * v;
                    out(n * ch + c, v);
                }
            }
            played.fetch_add(taken, Ordering::Relaxed);
            let rms = (sum / len.max(1) as f32).sqrt();
            LEVEL.store(crate::orb::level_of(rms).to_bits(), Ordering::Relaxed);
        }
    };
    // What goes to the speakers, for the echo canceller where they can't be recorded (playback.rs).
    let mut tap = crate::playback::own::Tap::new(config.sample_rate as usize, ch);
    let mut guard = crate::safe_listening::Guard::new(config.sample_rate, ch).measured(steady);
    let stream = match format {
        cpal::SampleFormat::F32 => device.build_output_stream(
            config.clone(),
            {
                let mut fill = fill;
                move |d: &mut [f32], _: &_| {
                    let len = d.len();
                    fill(&mut |i, v| { let v = guard.next(v); d[i] = v; tap.sample(i, v) }, len);
                    tap.send()
                }
            },
            crate::audio_devices::lost_on(lost, "clip"),
            None,
        ),
        cpal::SampleFormat::I16 => device.build_output_stream(
            config.clone(),
            {
                let mut fill = fill;
                move |d: &mut [i16], _: &_| {
                    let len = d.len();
                    fill(&mut |i, v| d[i] = (guard.next(v).clamp(-1.0, 1.0) * 32767.0) as i16, len)
                }
            },
            crate::audio_devices::lost_on(lost, "clip"),
            None,
        ),
        cpal::SampleFormat::U16 => device.build_output_stream(
            config.clone(),
            {
                let mut fill = fill;
                move |d: &mut [u16], _: &_| {
                    let len = d.len();
                    fill(&mut |i, v| d[i] = ((guard.next(v).clamp(-1.0, 1.0) * 32767.0) as i32 + 32768) as u16, len)
                }
            },
            crate::audio_devices::lost_on(lost, "clip"),
            None,
        ),
        f => return Err(format!("the speakers take {f:?} samples")),
    }
    .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    if let Ok(mut f) = fmt.lock() {
        *f = Fmt { rate: config.sample_rate, channels: ch, opened: f.opened + 1 };
    }
    Ok(stream)
}

/// Turns decoded samples (`from_rate`, `from_ch` interleaved) into the speakers' rate and channel
/// count. Linear between samples: clips are speech and music heard through a laptop's speakers
/// as often as not, and the bar's player isn't a hi-fi.
pub struct Resampler {
    from_rate: u32,
    to_rate: u32,
    from_ch: usize,
    to_ch: usize,
    /// Position in input frames, carried between packets.
    pos: f64,
    last: Vec<f32>,
}

impl Resampler {
    pub fn new(from_rate: u32, from_ch: usize, to_rate: u32, to_ch: usize) -> Resampler {
        Resampler { from_rate, to_rate, from_ch: from_ch.max(1), to_ch: to_ch.max(1), pos: 0.0, last: vec![0.0; from_ch.max(1)] }
    }

    pub fn reset(&mut self) {
        self.pos = 0.0;
        self.last.iter_mut().for_each(|v| *v = 0.0);
    }

    fn channel(&self, frame: &[f32], c: usize) -> f32 {
        match (self.from_ch, self.to_ch) {
            (1, _) => frame[0],
            // Stereo and more onto one speaker: the average.
            (n, 1) => frame.iter().take(n).sum::<f32>() / n as f32,
            (n, _) => frame[c.min(n - 1)],
        }
    }

    pub fn push(&mut self, input: &[f32], out: &mut VecDeque<f32>) {
        let fc = self.from_ch;
        let frames = input.len() / fc;
        if frames == 0 {
            return;
        }
        let step = self.from_rate as f64 / self.to_rate as f64;
        let frame_at = |i: isize, last: &[f32]| -> Vec<f32> {
            if i < 0 { last.to_vec() } else { input[i as usize * fc..i as usize * fc + fc].to_vec() }
        };
        // `pos` counts from the frame before this packet's first (the carried `last`).
        while self.pos < frames as f64 {
            let i = self.pos.floor() as isize - 1;
            let t = (self.pos - self.pos.floor()) as f32;
            let a = frame_at(i, &self.last);
            let b = frame_at(i + 1, &self.last);
            for c in 0..self.to_ch {
                let (x, y) = (self.channel(&a, c), self.channel(&b, c));
                out.push_back(x + (y - x) * t);
            }
            self.pos += step;
        }
        self.pos -= frames as f64;
        self.last = input[(frames - 1) * fc..frames * fc].to_vec();
    }
}

fn run(clip: Clip, gen: u64, started: std::sync::mpsc::Sender<Result<(), String>>) {
    let fail = |e: String| {
        let _ = started.send(Err(e));
    };
    // A caller's own file stays; a copy the player made goes when it's done with it.
    let keep = matches!(clip.data, Data::File(_));
    let path = match fetch(clip.data) {
        Ok(p) => p,
        Err(e) => return fail(e),
    };
    let remove_file = |p: &std::path::Path| if keep { Ok(()) } else { std::fs::remove_file(p) };
    let mut dec: Box<dyn Decoder> = match decode::open(&path) {
        Ok(d) => d,
        Err(e) => {
            let _ = remove_file(&path);
            crate::logs::append("clip", &format!("can't decode: {e:#}"));
            return fail("Panoram can't play that kind of clip on this computer.".into());
        }
    };
    if !current(gen) {
        let _ = remove_file(&path);
        return fail(String::new());
    }
    let info = dec.info().clone();
    // Safe listening: the guard acts from the first sample (a fast estimate and the peak
    // limiter), so nothing waits. Sound alone is also measured whole meanwhile, on its own thread
    // with its own decoder: once that's known (in a second or so), the clip gets one steady gain
    // and its loud and quiet parts stay as they are. A video is measured as it plays.
    let steady = crate::safe_listening::Steady::new();
    if info.audio.is_some() && info.video.is_none() && crate::safe_listening::on() {
        let (p, s) = (path.clone(), steady.clone());
        let _ = std::thread::Builder::new().name("clip-loudness".into()).spawn(move || {
            if let Some(m) = crate::safe_listening::measure_clip(&p, Duration::from_secs(8)) {
                s.set(crate::safe_listening::cut_for(m.lufs) as f32);
            }
        });
    }
    let out = match info.audio {
        Some(_) => match open_speakers(steady) {
            Some(o) => Some(o),
            None => {
                let _ = remove_file(&path);
                return fail("There are no speakers to play it on.".into());
            }
        },
        None => None,
    };
    if info.audio.is_none() && info.video.is_none() {
        let _ = remove_file(&path);
        return fail("That clip has nothing to play.".into());
    }
    if let Ok(mut s) = SHARED.lock() {
        s.state = Some(State {
            title: clip.title,
            by: clip.by,
            playing: true,
            position: 0.0,
            duration: info.duration as f32,
            read_at: Instant::now(),
            video: info.video,
        });
        s.frame = None;
        s.paused = false;
        s.seek_to = None;
    }
    crate::media::clip_changed();
    let _ = started.send(Ok(()));

    // The speakers' format the queued sound is made for.
    let mut fmt = out.as_ref().map(|o| o.fmt());
    let mut rs = match (fmt, info.audio) {
        (Some(f), Some((rate, ch))) => Some(Resampler::new(rate, ch as usize, f.rate, f.channels)),
        _ => None,
    };
    // The clock: seconds in at `base_played` speaker frames (or at `wall`, with no sound).
    let mut base = 0.0f64;
    let mut base_played = out.as_ref().map_or(0, |o| o.played.load(Ordering::Relaxed));
    let mut wall = Instant::now();
    let mut wall_paused: Option<Instant> = None;
    // Seconds of sound queued, counted from `base`.
    let mut queued = 0.0f64;
    let mut frames: VecDeque<decode::Frame> = VecDeque::new();
    let mut ended = false;
    let mut last_publish = Instant::now();
    loop {
        if !current(gen) {
            break;
        }
        let (paused, mut seek_to) = match SHARED.lock() {
            Ok(mut s) => (s.paused, s.seek_to.take()),
            Err(_) => break,
        };
        // Where the clip is now.
        let now_secs = match (&out, fmt) {
            (Some(o), Some(f)) => base + o.played.load(Ordering::Relaxed).saturating_sub(base_played) as f64 / f.rate.max(1) as f64,
            _ => {
                match (paused, wall_paused) {
                    (true, None) => wall_paused = Some(Instant::now()),
                    (false, Some(p)) => {
                        wall += p.elapsed();
                        wall_paused = None;
                    }
                    _ => {}
                }
                base + wall_paused.unwrap_or_else(Instant::now).duration_since(wall).as_secs_f64()
            }
        };
        // Other speakers: the sound carries on from here, made for their rate.
        if let (Some(o), Some(f)) = (&out, fmt) {
            let now = o.fmt();
            if now.opened != f.opened {
                fmt = Some(now);
                if let (Some((rate, ch)), Some(r)) = (info.audio, rs.as_mut()) {
                    *r = Resampler::new(rate, ch as usize, now.rate, now.channels);
                }
                seek_to = seek_to.or(Some(now_secs));
            }
        }
        if let Some(to) = seek_to {
            let to = if info.duration > 0.0 { to.min(info.duration - 0.05).max(0.0) } else { to };
            if dec.seek(to).is_ok() {
                if let Some(o) = &out {
                    if let Ok(mut q) = o.queue.lock() {
                        q.clear();
                    }
                    base_played = o.played.load(Ordering::Relaxed);
                }
                if let Some(r) = rs.as_mut() {
                    r.reset();
                }
                base = to;
                wall = Instant::now();
                wall_paused = paused.then(Instant::now);
                queued = 0.0;
                frames.clear();
                ended = false;
                publish_position(to as f32);
                continue;
            }
        }
        // Decode until there's enough sound and pictures ahead.
        let mut worked = false;
        while !ended && (queued - (now_secs - base) < AHEAD || (rs.is_none() && frames.len() < 2)) && frames.len() < FRAMES_AHEAD {
            match dec.next() {
                Ok(Some(Packet::Audio { samples, .. })) => {
                    if let (Some(o), Some(r), Some((_, ch))) = (&out, rs.as_mut(), info.audio) {
                        if let Ok(mut q) = o.queue.lock() {
                            r.push(&samples, &mut q);
                        }
                        queued += samples.len() as f64 / ch.max(1) as f64 / info.audio.map_or(1, |a| a.0) as f64;
                    }
                }
                Ok(Some(Packet::Video(f))) => frames.push_back(f),
                Ok(None) => ended = true,
                Err(e) => {
                    crate::logs::append("clip", &format!("decoding stopped: {e:#}"));
                    ended = true;
                }
            }
            worked = true;
        }
        // The picture for now.
        let mut shown = None;
        while frames.front().is_some_and(|f| f.at <= now_secs + 0.01) {
            shown = frames.pop_front();
        }
        if let Some(f) = shown {
            if f.w > 0 && f.h > 0 && f.rgba.len() == f.w as usize * f.h as usize * 4 {
                let p = Arc::new(Picture { w: f.w as usize, h: f.h as usize, rgba: f.rgba });
                if let Ok(mut s) = SHARED.lock() {
                    s.frame = Some((p, FRAME_VERSION.fetch_add(1, Ordering::Relaxed)));
                }
                crate::overlay::wake();
            }
        }
        // The line moves on its own between reads; correct it now and then.
        if last_publish.elapsed() > Duration::from_millis(500) {
            publish_position(now_secs as f32);
            last_publish = Instant::now();
        }
        // The end: everything decoded and played.
        let sound_left = out.as_ref().and_then(|o| o.queue.lock().ok().map(|q| q.len())).unwrap_or(0);
        if ended && sound_left == 0 && frames.is_empty() && !paused {
            break;
        }
        if !worked {
            std::thread::sleep(Duration::from_millis(if rs.is_some() { 15 } else { 8 }));
        }
    }
    drop(out);
    let _ = remove_file(&path);
    if current(gen) {
        clear();
    }
}

fn publish_position(secs: f32) {
    if let Ok(mut s) = SHARED.lock() {
        let paused = s.paused;
        if let Some(st) = s.state.as_mut() {
            st.position = secs;
            st.read_at = Instant::now();
            st.playing = !paused;
        }
    }
    crate::media::clip_changed();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resamples_and_maps_channels() {
        // 2 frames of stereo at 8 kHz to mono at 16 kHz: about twice the frames, averaged.
        let mut r = Resampler::new(8000, 2, 16000, 1);
        let mut out = VecDeque::new();
        r.push(&[1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0], &mut out);
        assert_eq!(out.len(), 8);
        assert!(out.iter().skip(2).all(|v| (v - 0.5).abs() < 1e-6), "{out:?}");
        // Mono to stereo copies the one channel to both.
        let mut r = Resampler::new(48000, 1, 48000, 2);
        let mut out = VecDeque::new();
        r.push(&[0.25, 0.25, 0.25], &mut out);
        assert_eq!(out.len(), 6);
        assert!(out.iter().skip(2).all(|v| (v - 0.25).abs() < 1e-6));
        // Packet by packet gives the same count as all at once.
        let input: Vec<f32> = (0..4410).map(|i| (i as f32 * 0.01).sin()).collect();
        let mut whole = VecDeque::new();
        Resampler::new(44100, 1, 48000, 1).push(&input, &mut whole);
        let mut parts = VecDeque::new();
        let mut r = Resampler::new(44100, 1, 48000, 1);
        for c in input.chunks(441) {
            r.push(c, &mut parts);
        }
        assert!((whole.len() as i64 - parts.len() as i64).abs() <= 1, "{} vs {}", whole.len(), parts.len());
        assert!((whole.len() as i64 - 4800).abs() <= 2, "{}", whole.len());
    }
}
