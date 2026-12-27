//! Keyframes: a full-size picture of the recorded window at the moments that matter most for
//! learning which button was pressed. The clip's video is 256x144, too small to read a button's
//! label, so alongside it the Training Program keeps one JPEG at the window's own size:
//!
//! - at each mouse click,
//! - when scrolling starts (the wheel turns after a second without it),
//! - when typing starts (a key after a second without keys) and when it ends (a second without
//!   keys after two or more), not one per key.
//!
//! The picture is the frame shown just before the event (what the person or Pano was looking at
//! when deciding), except at the end of typing, where it's the frame after (what was typed). At
//! most two a second and MAX_PER_CLIP a clip, and the file stays under MAX_BYTES (the service
//! takes files up to 64 MB).
//!
//! None are taken while a game is being played (`Policy::playing`): a click there is a hit or a
//! shot, not a button with a label to read, and they'd be most of the recording's size.
//!
//! Only frames the recorder kept are used, so everything that leaves frames out leaves keyframes
//! out too: pausing, sleep, password fields and managers, private windows, blocked programs.
//! Steps by AI models whose makers don't allow training on their output (crate::actor) get none,
//! since training couldn't use them.
//!
//! Encoding runs on its own low-priority thread, with at most one picture waiting: if it falls
//! behind, the keyframe is dropped rather than slowing the recorder.
//!
//! The pictures are stored one after another in `keyframes.bin`, locked with the clip's key as
//! they're written and sealed for Projord with its other files (lock.rs); meta.json's "keyframes"
//! lists them (where each starts and how long it is, when it was, what happened, who did it).

use image::RgbaImage;
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const FILE: &str = "keyframes.bin";
/// JPEG quality: small UI text stays readable (measured in `keyframe_cost`).
pub const QUALITY: u8 = 80;
/// Typing or scrolling starts again after this long without it.
const PAUSE_MS: u64 = 1000;
/// At most two keyframes a second.
const MIN_GAP_MS: u64 = 500;
/// At most this many a clip (a clip is at most ten minutes).
pub const MAX_PER_CLIP: u32 = 400;
/// The file stops growing here, under the service's 64 MB a file.
pub const MAX_BYTES: u64 = 48 * 1024 * 1024;

/// A walking key held this long with the mouse moving is play: nobody types or uses a menu so.
const PLAY_MS: u64 = 500;
/// No keyframes until this long after the last play, so a game's own menus get none either, and a
/// browser that had a game in it gets them again.
const AFTER_PLAY_MS: u64 = 120_000;

pub const NOTE: &str = "keyframes.bin: full-size JPEG pictures of the window, one after another; keyframes.list says where each starts (offset, length), its size, when (t: the frames.jsonl line of the event; shown_t: when the picture was on screen; picture: before or after the event), what happened (click with buttons, scroll, type_start, type_end), who did it (actor, actors), and the pointer (cursor: 0-1 in the window; at: pixels in the picture).";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Click,
    Scroll,
    TypeStart,
    TypeEnd,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Click => "click",
            Kind::Scroll => "scroll",
            Kind::TypeStart => "type_start",
            Kind::TypeEnd => "type_end",
        }
    }

    /// The picture after the event (what was typed), not the one before.
    pub fn after(self) -> bool {
        self == Kind::TypeEnd
    }
}

/// Decides which steps get a keyframe. Times are ms on the clip's clock.
#[derive(Default)]
pub struct Policy {
    last_key: Option<u64>,
    /// Keys pressed in the current stretch of typing.
    burst: usize,
    last_wheel: Option<u64>,
    last_shot: Option<u64>,
    /// When the walking key held now went down, the frames since and how many of them the mouse
    /// moved in.
    walk: Option<(u64, u32, u32)>,
    last_play: Option<u64>,
    pub taken: u32,
}

impl Policy {
    /// Notes this step's play: `walking` a walking key is held, `moved` the mouse moved. Play is
    /// both for PLAY_MS, the mouse in at least half of its frames.
    pub fn playing(&mut self, now: u64, walking: bool, moved: bool) {
        if !walking {
            self.walk = None;
            return;
        }
        let (since, frames, moves) = self.walk.unwrap_or((now, 0, 0));
        let (frames, moves) = (frames + 1, moves + moved as u32);
        self.walk = Some((since, frames, moves));
        if now.saturating_sub(since) >= PLAY_MS && moves * 2 >= frames {
            self.last_play = Some(now);
        }
    }

    /// This step's keyframe, if it gets one: `clicked` a mouse button went down, `keys` key presses,
    /// `wheel` the wheel turned.
    pub fn decide(&mut self, now: u64, clicked: bool, keys: usize, wheel: bool) -> Option<Kind> {
        let mut kind = None;
        if keys == 0 && self.last_key.is_some_and(|k| now.saturating_sub(k) >= PAUSE_MS) {
            if self.burst >= 2 {
                kind = Some(Kind::TypeEnd);
            }
            self.burst = 0;
            self.last_key = None;
        }
        if keys > 0 {
            if self.last_key.is_none_or(|k| now.saturating_sub(k) >= PAUSE_MS) {
                self.burst = 0;
                kind = Some(Kind::TypeStart);
            }
            self.burst += keys;
            self.last_key = Some(now);
        }
        if wheel {
            if self.last_wheel.is_none_or(|w| now.saturating_sub(w) >= PAUSE_MS) {
                kind = kind.or(Some(Kind::Scroll));
            }
            self.last_wheel = Some(now);
        }
        if clicked {
            kind = Some(Kind::Click);
        }
        let kind = kind?;
        if self.last_play.is_some_and(|p| now.saturating_sub(p) < AFTER_PLAY_MS) {
            return None;
        }
        if self.taken >= MAX_PER_CLIP || self.last_shot.is_some_and(|s| now.saturating_sub(s) < MIN_GAP_MS) {
            return None;
        }
        self.last_shot = Some(now);
        self.taken += 1;
        Some(kind)
    }

    /// Something was left out (paused, excluded): typing and scrolling start over after it.
    pub fn gap(&mut self) {
        self.last_key = None;
        self.burst = 0;
        self.last_wheel = None;
        self.walk = None;
    }
}

/// An RGBA picture as JPEG.
pub fn encode(img: &RgbaImage, quality: u8) -> anyhow::Result<Vec<u8>> {
    let (w, h) = img.dimensions();
    let rgb: Vec<u8> = img.as_raw().chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
    let mut out = Vec::with_capacity(rgb.len() / 12);
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality).encode(&rgb, w, h, image::ExtendedColorType::Rgb8)?;
    Ok(out)
}

struct Job {
    img: Arc<RgbaImage>,
    entry: Value,
}

/// What a clip's keyframes came to.
#[derive(Default, Clone)]
pub struct Done {
    pub list: Vec<Value>,
    pub bytes: u64,
    /// Time spent encoding, in ms, over all of them.
    pub encode_ms: f64,
    /// Left out: the encoder was behind, or the file was full.
    pub dropped: u32,
}

impl Done {
    /// meta.json's "keyframes", or None when there are none.
    pub fn meta(&self) -> Option<Value> {
        if self.list.is_empty() {
            return None;
        }
        Some(json!({
            "file": FILE,
            "format": "jpeg",
            "quality": QUALITY,
            "count": self.list.len(),
            "bytes": self.bytes,
            "dropped": self.dropped,
            "encode_ms": (self.encode_ms / self.list.len() as f64 * 10.0).round() / 10.0,
            "list": self.list,
        }))
    }
}

/// The keyframes file's last checkpoint: its length there and meta.json's "keyframes" for what
/// it holds (None while there are none).
pub type Mark = Option<(u64, Value)>;

/// Asks the writing thread for a checkpoint, and holds the last one it made.
#[derive(Default)]
struct Marks {
    wanted: AtomicBool,
    last: Mutex<Mark>,
}

/// Writes one clip's keyframes on its own thread.
pub struct Writer {
    tx: Option<SyncSender<Job>>,
    handle: Option<std::thread::JoinHandle<Done>>,
    dropped: u32,
    marks: Arc<Marks>,
}

impl Writer {
    /// `key`: the clip's own (lock.rs); without one, nothing is written.
    pub fn new(dir: &Path, key: Option<[u8; 32]>) -> Writer {
        let (tx, rx) = sync_channel::<Job>(1);
        let path = dir.join(FILE);
        let marks = Arc::new(Marks::default());
        let m = marks.clone();
        let handle = key.and_then(|k| std::thread::Builder::new().name("tester-keyframes".into()).spawn(move || write_loop(rx, path, crate::lock::To::Local(k), m)).ok());
        Writer { tx: handle.as_ref().map(|_| tx), handle, dropped: 0, marks }
    }

    /// Asks for a checkpoint of what's written so far (made on the writing thread, between
    /// pictures), and returns the last one made: every picture in it is from a frame before now.
    pub fn checkpoint(&self) -> Mark {
        self.marks.wanted.store(true, Ordering::Relaxed);
        self.marks.last.lock().map(|m| m.clone()).unwrap_or_default()
    }

    /// Queues a keyframe; dropped (false) if the last one is still waiting.
    pub fn add(&mut self, img: Arc<RgbaImage>, entry: Value) -> bool {
        let Some(tx) = self.tx.as_ref() else { return false };
        match tx.try_send(Job { img, entry }) {
            Ok(()) => true,
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => {
                self.dropped += 1;
                false
            }
        }
    }

    /// Waits for the last keyframes to be written.
    pub fn finish(mut self) -> Done {
        self.tx = None;
        let mut done = self.handle.take().and_then(|h| h.join().ok()).unwrap_or_default();
        done.dropped += self.dropped;
        done
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.tx = None;
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn write_loop(rx: Receiver<Job>, path: PathBuf, to: crate::lock::To, marks: Arc<Marks>) -> Done {
    // Below the voice and the recorder, so encoding never delays them.
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
    let mut done = Done::default();
    let mut file: Option<std::io::BufWriter<crate::lock::FileOut>> = None;
    loop {
        let job = match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(job) => Some(job),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        if marks.wanted.swap(false, Ordering::Relaxed) {
            let mark: Option<Mark> = match file.as_mut() {
                Some(f) => f.flush().map_err(anyhow::Error::from).and_then(|_| f.get_mut().checkpoint()).ok().map(|at| done.meta().map(|v| (at, v))),
                None => Some(None),
            };
            // A checkpoint that failed keeps the one before.
            if let (Some(m), Ok(mut last)) = (mark, marks.last.lock()) {
                *last = m;
            }
        }
        let Some(job) = job else { continue };
        let t = Instant::now();
        let Ok(jpeg) = encode(&job.img, QUALITY) else {
            done.dropped += 1;
            continue;
        };
        done.encode_ms += t.elapsed().as_secs_f64() * 1000.0;
        if done.bytes + jpeg.len() as u64 > MAX_BYTES {
            done.dropped += 1;
            continue;
        }
        if file.is_none() {
            match crate::lock::FileOut::create(&path, &to) {
                Ok(f) => file = Some(std::io::BufWriter::new(f)),
                Err(_) => return done,
            }
        }
        let Some(f) = file.as_mut() else { continue };
        if f.write_all(&jpeg).is_err() {
            done.dropped += 1;
            continue;
        }
        let mut entry = job.entry;
        entry["offset"] = json!(done.bytes);
        entry["length"] = json!(jpeg.len());
        entry["width"] = json!(job.img.width());
        entry["height"] = json!(job.img.height());
        done.bytes += jpeg.len() as u64;
        done.list.push(entry);
    }
    if let Some(f) = file {
        // Unfinished, the locked file can't be read back: its keyframes are left out.
        if f.into_inner().map_err(|e| anyhow::anyhow!("{e}")).and_then(|f| f.finish()).is_err() {
            done.dropped += done.list.len() as u32;
            done.list.clear();
            done.bytes = 0;
            let _ = std::fs::remove_file(&path);
        }
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clicks_and_typing_bursts() {
        let mut p = Policy::default();
        assert_eq!(p.decide(0, true, 0, false), Some(Kind::Click));
        // Too soon after the last one.
        assert_eq!(p.decide(200, true, 0, false), None);
        // Typing starts; the keys after it get none.
        assert_eq!(p.decide(1000, false, 1, false), Some(Kind::TypeStart));
        for t in (1100..3000).step_by(100) {
            assert_eq!(p.decide(t, false, 1, false), None, "at {t}");
        }
        assert_eq!(p.decide(3500, false, 0, false), None, "half a second without keys");
        assert_eq!(p.decide(4000, false, 0, false), Some(Kind::TypeEnd));
        assert_eq!(p.decide(4100, false, 0, false), None);
        // A single key (Enter): a start, no end.
        assert_eq!(p.decide(6000, false, 1, false), Some(Kind::TypeStart));
        assert_eq!(p.decide(7500, false, 0, false), None);
        // Scrolling: once at the start.
        assert_eq!(p.decide(9000, false, 0, true), Some(Kind::Scroll));
        assert_eq!(p.decide(9600, false, 0, true), None);
        assert_eq!(p.decide(11000, false, 0, true), Some(Kind::Scroll));
    }

    #[test]
    fn none_while_a_game_is_played() {
        let mut p = Policy::default();
        assert_eq!(p.decide(0, true, 0, false), Some(Kind::Click), "the launcher's Play button");
        // Walking and looking around, then hitting something.
        for t in (1000..2000).step_by(25) {
            p.playing(t, true, t % 50 == 0);
        }
        p.playing(2000, false, false);
        assert_eq!(p.decide(2100, true, 0, false), None);
        assert_eq!(p.decide(60_000, true, 0, false), None, "a game's menu");
        assert_eq!(p.decide(125_000, true, 0, false), Some(Kind::Click), "two minutes without play");
    }

    #[test]
    fn typing_and_shortcuts_arent_play() {
        let mut p = Policy::default();
        // "was", typed with the mouse nudged: each key held a tenth of a second.
        for t in (0..1200).step_by(25) {
            p.playing(t, t % 200 < 100, true);
        }
        // A letter held down with the mouse still.
        for t in (2000..4000).step_by(25) {
            p.playing(t, true, false);
        }
        assert_eq!(p.decide(5000, true, 0, false), Some(Kind::Click));
    }

    #[test]
    fn capped_per_clip() {
        let mut p = Policy::default();
        let n = (0..1000u64).filter(|i| p.decide(i * 600, true, 0, false).is_some()).count();
        assert_eq!(n, MAX_PER_CLIP as usize);
    }

    #[test]
    fn gap_restarts_typing() {
        let mut p = Policy::default();
        assert_eq!(p.decide(0, false, 3, false), Some(Kind::TypeStart));
        p.gap();
        // No end for typing that went on while left out.
        assert_eq!(p.decide(2000, false, 0, false), None);
    }

    #[test]
    fn writes_and_lists() {
        let dir = std::env::temp_dir().join(format!("panoram-keyframes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let key = crate::lock::new_key().unwrap();
        let mut w = Writer::new(&dir, Some(key));
        let img = Arc::new(RgbaImage::from_fn(320, 200, |x, y| image::Rgba([(x % 256) as u8, (y % 256) as u8, 90, 255])));
        for i in 0..3 {
            while !w.add(img.clone(), json!({ "t": i })) {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        let done = w.finish();
        assert_eq!(done.list.len(), 3);
        // Locked on disk: only the clip's key reads it.
        assert!(image::load_from_memory(&std::fs::read(dir.join(FILE)).unwrap()).is_err());
        let bin = crate::lock::read_file(&dir.join(FILE), Some(&key)).unwrap();
        assert_eq!(bin.len() as u64, done.bytes);
        let last = &done.list[2];
        let (o, l) = (last["offset"].as_u64().unwrap() as usize, last["length"].as_u64().unwrap() as usize);
        let back = image::load_from_memory(&bin[o..o + l]).unwrap();
        assert_eq!((back.width(), back.height()), (320, 200));
        assert_eq!(done.meta().unwrap()["count"], 3);
        let _ = std::fs::remove_dir_all(&dir);
        // Without a key, nothing is written.
        let mut w = Writer::new(&dir, None);
        assert!(!w.add(img, json!({ "t": 0 })));
        assert!(w.finish().list.is_empty());
    }

    /// Size and encoding time of a keyframe of each monitor, as it is (1080p here) and at 4K (the
    /// screen tiled 2x2: four times the detail, the hard case; and scaled 2x: a 4K screen at 200%).
    /// `cargo test --profile quick keyframe_cost -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn keyframe_cost() {
        for m in xcap::Monitor::all().unwrap() {
            let img = m.capture_image().unwrap();
            let (w, h) = img.dimensions();
            let tiled = RgbaImage::from_fn(w * 2, h * 2, |x, y| *img.get_pixel(x % w, y % h));
            let scaled = image::imageops::resize(&img, w * 2, h * 2, image::imageops::FilterType::Triangle);
            for (name, pic) in [("as is", &img), ("4x detail", &tiled), ("scaled 2x", &scaled)] {
                for q in [70u8, 80, 90] {
                    let t = Instant::now();
                    let n = 5;
                    let mut size = 0;
                    for _ in 0..n {
                        size = encode(pic, q).unwrap().len();
                    }
                    let ms = t.elapsed().as_secs_f64() * 1000.0 / n as f64;
                    println!("{}x{} {name} q{q}: {} KB, {ms:.0} ms", pic.width(), pic.height(), size / 1024);
                }
            }
            let _ = encode(&img, QUALITY).map(|j| std::fs::write(std::env::temp_dir().join("panoram-keyframe-sample.jpg"), j));
        }
    }
}
