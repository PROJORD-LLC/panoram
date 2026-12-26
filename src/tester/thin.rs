//! Thinning a clip as it's recorded. The Training Program captures every new picture the screen
//! shows, up to the monitor's refresh rate (meta.json's "fps"); what's kept is every frame around
//! busy moments and about 20 a second elsewhere.
//!
//! A moment is busy when the keys or mouse buttons held change, something is pressed, or the mouse
//! moves fast. Every frame from half a second before it to a quarter second after is kept, so the
//! trainer sees what led up to it. Inputs of the frames left out (mouse movement, the wheel, what
//! was pressed) go to the next frame kept, so nothing the player did is lost, and so do who made
//! them ("actor") and whether the person was correcting Pano ("correction").
//!
//! Frames wait here half a second, until what comes after them is known, and only the kept ones
//! are encoded (recorder.rs `Clip::thinned`): the video is made once, at the quality it's sent at,
//! and pictures left out cost nothing. A clip's detail squares are kept or left out with their
//! frames. The decisions are the same as thinning the whole clip afterwards (`keep_mask`; the test
//! `streaming_matches_the_whole_clip`).

use serde_json::{json, Value};
use std::collections::VecDeque;
use std::path::Path;

/// The calm rate: a frame is kept when this long has passed since the last kept one.
const CALM_MS: f64 = 45.0;
/// Around a busy moment, every frame from this long before to this long after is kept.
const BEFORE_MS: f64 = 500.0;
const AFTER_MS: f64 = 250.0;
/// Mouse movement this fast (counts per 50 ms, the trainer's unit) makes a moment busy.
const FAST_MOUSE: f64 = 24.0;

fn t_of(r: &Value) -> f64 {
    r["t"].as_f64().unwrap_or(0.0)
}

/// Keys and buttons held, told apart (the arrow key and the mouse button are both "left").
fn held(r: &Value) -> Vec<String> {
    let mut v: Vec<String> = ["keys", "buttons"]
        .iter()
        .flat_map(|k| r[*k].as_array().cloned().unwrap_or_default().into_iter().map(move |x| (k, x)))
        .filter_map(|(k, x)| x.as_str().map(|s| format!("{k}:{s}")))
        .collect();
    v.sort();
    v
}

/// Whether frame `r` at `now`, holding `h`, is a busy moment after the frame before (`prev`).
fn busy_step(prev: &(f64, Vec<String>), r: &Value, now: f64, h: &[String]) -> bool {
    let dt = (now - prev.0).clamp(10.0, 500.0);
    let speed = r["dx"].as_f64().unwrap_or(0.0).abs().max(r["dy"].as_f64().unwrap_or(0.0).abs()) * 50.0 / dt;
    let pressed = r["pressed"].as_array().is_some_and(|p| !p.is_empty());
    h != prev.1.as_slice() || pressed || speed >= FAST_MOUSE
}

/// Which rows of a whole clip to keep (gap lines are None), and how many kept were busy: what
/// [`Thinner`] decides frame by frame.
#[cfg(test)]
fn keep_mask(rows: &[Option<Value>]) -> (Vec<bool>, u64) {
    let frames: Vec<(usize, &Value)> = rows.iter().enumerate().filter_map(|(i, r)| r.as_ref().map(|r| (i, r))).collect();
    // Busy moments, and where each segment (between gaps) starts.
    let mut busy_t = vec![];
    let mut starts = vec![false; rows.len()];
    let mut prev: Option<(f64, Vec<String>)> = None;
    let mut after_gap = true;
    for (i, row) in rows.iter().enumerate() {
        let Some(r) = row else {
            after_gap = true;
            continue;
        };
        starts[i] = after_gap;
        let (now, h) = (t_of(r), held(r));
        if !after_gap {
            let p = prev.clone().unwrap_or((now, h.clone()));
            if busy_step(&p, r, now, &h) {
                busy_t.push(now);
            }
        }
        prev = Some((now, h));
        after_gap = false;
    }
    let mut keep = vec![false; rows.len()];
    let (mut last_kept, mut b, mut busy_kept) = (f64::NEG_INFINITY, 0usize, 0u64);
    for &(i, r) in &frames {
        let now = t_of(r);
        while b < busy_t.len() && busy_t[b] + AFTER_MS < now {
            b += 1;
        }
        let busy = b < busy_t.len() && busy_t[b] - BEFORE_MS <= now;
        if starts[i] {
            last_kept = f64::NEG_INFINITY;
        }
        if busy || starts[i] || now - last_kept >= CALM_MS {
            keep[i] = true;
            last_kept = now;
            busy_kept += busy as u64;
        }
    }
    (keep, busy_kept)
}

/// Who acted in a frame (crate::actor): its "actors" when there were several, else its "actor".
fn actors_of(r: &Value) -> Vec<String> {
    match r["actors"].as_array() {
        Some(a) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
        None => r["actor"].as_str().map(|a| vec![a.to_string()]).unwrap_or_default(),
    }
}

fn set_actors(out: &mut Value, who: &[String]) {
    if let [one] = who {
        out["actor"] = json!(one);
        if let Some(o) = out.as_object_mut() {
            o.remove("actors");
        }
    } else {
        out["actor"] = json!("mixed");
        out["actors"] = json!(who);
    }
}

/// A frame on its way to the video: its line (frames.jsonl), its picture and its detail square,
/// and whether something was left out just before it (a gap: the line before it says so, and the
/// video starts a key frame there).
pub struct Frame {
    pub line: Value,
    pub rgb: Vec<u8>,
    pub square: Option<Vec<u8>>,
    pub gap_before: bool,
}

struct Waiting {
    frame: Frame,
    /// First frame of the clip or after a gap: always kept.
    start: bool,
}

/// Inputs of frames left out, waiting for the next frame kept.
#[derive(Default)]
struct Folded {
    dx: i64,
    dy: i64,
    wheel: i64,
    pressed: Vec<Value>,
    actors: Vec<String>,
    correction: Value,
}

/// Decides frame by frame which frames to keep, half a second after each (see the top).
pub struct Thinner {
    waiting: VecDeque<Waiting>,
    /// Busy moments not yet behind every waiting frame, oldest first.
    busy: VecDeque<f64>,
    prev: Option<(f64, Vec<String>)>,
    after_gap: bool,
    last_kept: f64,
    folded: Folded,
    /// A gap line is due before the next frame kept.
    gap_due: bool,
    written: u64,
    /// Frames kept for being near a busy moment.
    pub busy_kept: u64,
}

impl Default for Thinner {
    fn default() -> Thinner {
        Thinner {
            waiting: VecDeque::new(),
            busy: VecDeque::new(),
            prev: None,
            after_gap: true,
            last_kept: f64::NEG_INFINITY,
            folded: Folded::default(),
            gap_due: false,
            written: 0,
            busy_kept: 0,
        }
    }
}

impl Thinner {
    /// Takes the next frame (its line's "t" in ms, never earlier than the last one's). Returns
    /// the frames now decided and kept, in order, with "i" numbering them in the video and the
    /// inputs of frames left out folded in.
    pub fn push(&mut self, frame: Frame) -> Vec<Frame> {
        let (now, h) = (t_of(&frame.line), held(&frame.line));
        let start = self.after_gap || frame.gap_before;
        if !start {
            let p = self.prev.clone().unwrap_or((now, h.clone()));
            if busy_step(&p, &frame.line, now, &h) {
                self.busy.push_back(now);
            }
        }
        self.prev = Some((now, h));
        self.after_gap = false;
        self.waiting.push_back(Waiting { frame, start });
        self.decide(Some(now))
    }

    /// The clip ends: every frame still waiting is decided.
    pub fn finish(&mut self) -> Vec<Frame> {
        self.decide(None)
    }

    /// Decides the waiting frames no busy moment can still reach: more than BEFORE_MS before
    /// `now` (all of them when the clip ends).
    fn decide(&mut self, now: Option<f64>) -> Vec<Frame> {
        let mut out = vec![];
        while let Some(w) = self.waiting.front() {
            if now.is_some_and(|n| n <= t_of(&w.frame.line) + BEFORE_MS) {
                break;
            }
            let w = self.waiting.pop_front().expect("a waiting frame");
            if let Some(f) = self.one(w) {
                out.push(f);
            }
        }
        out
    }

    fn one(&mut self, w: Waiting) -> Option<Frame> {
        let Waiting { mut frame, start } = w;
        let t = t_of(&frame.line);
        while self.busy.front().is_some_and(|b| b + AFTER_MS < t) {
            self.busy.pop_front();
        }
        let busy = self.busy.front().is_some_and(|b| b - BEFORE_MS <= t);
        if start {
            self.last_kept = f64::NEG_INFINITY;
        }
        let keep = busy || start || t - self.last_kept >= CALM_MS;
        if keep {
            self.last_kept = t;
            self.busy_kept += busy as u64;
        }
        let r = &frame.line;
        if frame.gap_before {
            // What was left out before a gap belongs to frames before it.
            self.folded = Folded::default();
            self.gap_due = true;
        }
        let rdx = r["dx"].as_i64().unwrap_or(0);
        let rdy = r["dy"].as_i64().unwrap_or(0);
        let rwheel = r["wheel"].as_i64().unwrap_or(0);
        let rpressed = r["pressed"].as_array().cloned().unwrap_or_default();
        let f = &mut self.folded;
        if !keep {
            if rdx != 0 || rdy != 0 || rwheel != 0 || !rpressed.is_empty() {
                for a in actors_of(r) {
                    if !f.actors.contains(&a) {
                        f.actors.push(a);
                    }
                }
                if f.correction.is_null() {
                    f.correction = r["correction"].clone();
                }
            }
            f.dx += rdx;
            f.dy += rdy;
            f.wheel += rwheel;
            for p in rpressed {
                if !f.pressed.contains(&p) {
                    f.pressed.push(p);
                }
            }
            return None;
        }
        // A gap line only between frames kept, not before the first.
        frame.gap_before = std::mem::take(&mut self.gap_due) && self.written > 0;
        let mut out = frame.line.clone();
        out["i"] = json!(self.written);
        out["dx"] = json!(f.dx + rdx);
        out["dy"] = json!(f.dy + rdy);
        out["wheel"] = json!(f.wheel + rwheel);
        for p in rpressed {
            if !f.pressed.contains(&p) {
                f.pressed.push(p);
            }
        }
        out["pressed"] = Value::Array(std::mem::take(&mut f.pressed));
        if !f.actors.is_empty() && r.get("actor").is_some() {
            let mut who = actors_of(r);
            for a in f.actors.drain(..) {
                if !who.contains(&a) {
                    who.push(a);
                }
            }
            set_actors(&mut out, &who);
        }
        if out.get("correction").is_none() && !f.correction.is_null() {
            out["correction"] = std::mem::take(&mut f.correction);
        }
        *f = Folded::default();
        self.written += 1;
        frame.line = out;
        Some(frame)
    }
}

/// Swaps the sealed files in (tester.rs `prepare` writes them as `*.thin.*`), meta.json last.
pub fn finish(dir: &Path) -> anyhow::Result<()> {
    for (from, to) in [
        ("video.thin.ivf", crate::recorder::VIDEO_FILE),
        ("detail.thin.ivf", crate::recorder::DETAIL_FILE),
        ("video.thin.h264", "video.h264"),
        ("detail.thin.h264", "detail.h264"),
        ("frames.thin.jsonl", "frames.jsonl"),
        ("keyframes.thin.bin", "keyframes.bin"),
        ("meta.thin.json", "meta.json"),
    ] {
        if dir.join(from).exists() {
            std::fs::rename(dir.join(from), dir.join(to))?;
        }
    }
    Ok(())
}

/// Pictures in a video as ffprobe counts them by decoding it; None when ffprobe isn't installed.
#[cfg(test)]
pub fn ffmpeg_count(path: &Path) -> Option<usize> {
    let mut candidates = vec![std::path::PathBuf::from("ffprobe")];
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        candidates.push(
            std::path::PathBuf::from(local)
                .join(r"Microsoft\WinGet\Packages\Gyan.FFmpeg_Microsoft.Winget.Source_8wekyb3d8bbwe\ffmpeg-9.1-full_build\bin\ffprobe.exe"),
        );
    }
    for probe in candidates {
        let mut c = std::process::Command::new(&probe);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(0x0800_0000);
        }
        let args = ["-v", "error", "-count_frames", "-select_streams", "v:0", "-show_entries", "stream=nb_read_frames", "-of", "csv=p=0"];
        if let Ok(o) = c.args(args).arg(path).stdin(std::process::Stdio::null()).output() {
            if o.status.success() {
                return String::from_utf8_lossy(&o.stdout).trim().parse().ok();
            }
        }
    }
    eprintln!("skipped decoding: ffprobe isn't installed");
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(t: f64, keys: &[&str], dx: i64) -> Option<Value> {
        Some(json!({ "t": t, "keys": keys, "buttons": [], "pressed": [], "dx": dx, "dy": 0, "wheel": 0 }))
    }

    #[test]
    fn calm_is_halved_and_busy_kept() {
        // 40 a second (a 40 Hz monitor), calm for 2 s, a key goes down at 2 s, calm again.
        let mut rows = vec![];
        for i in 0..160 {
            let t = i as f64 * 25.0;
            rows.push(row(t, if (2000.0..2100.0).contains(&t) { &["a"] } else { &[] }, 0));
        }
        let (keep, _) = keep_mask(&rows);
        let kept_at = |a: f64, b: f64| (0..160).filter(|&i| keep[i] && (a..b).contains(&(i as f64 * 25.0))).count();
        assert_eq!(kept_at(0.0, 1000.0), 20, "calm: about 20 a second");
        assert_eq!(kept_at(1500.0, 2350.0), 34, "around the press: every frame");
    }

    #[test]
    fn gap_starts_are_kept() {
        let rows = vec![row(0.0, &[], 0), row(25.0, &[], 0), None, row(5000.0, &[], 0), row(5025.0, &[], 0)];
        let (keep, _) = keep_mask(&rows);
        assert_eq!(keep, vec![true, false, false, true, false]);
    }

    /// The old way, for comparison: the whole clip's rows thinned at once (`keep_mask`), with the
    /// inputs of frames left out folded into the next kept, and a gap line before the first
    /// frame kept after a gap.
    fn thin_whole(rows: &[Option<Value>]) -> Vec<Value> {
        let (keep, _) = keep_mask(rows);
        let mut out = vec![];
        let (mut dx, mut dy, mut wheel, mut pressed) = (0i64, 0i64, 0i64, Vec::<Value>::new());
        let (mut folded, mut correction) = (Vec::<String>::new(), Value::Null);
        let mut gap_before = false;
        let mut pending_gap: Option<Value> = None;
        let mut written = 0u64;
        for (i, row) in rows.iter().enumerate() {
            let Some(r) = row else {
                gap_before = true;
                continue;
            };
            if std::mem::take(&mut gap_before) {
                (dx, dy, wheel) = (0, 0, 0);
                pressed.clear();
                folded.clear();
                correction = Value::Null;
                pending_gap = Some(json!({ "gap": true, "t": r["t"] }));
            }
            let (rdx, rdy, rwheel) = (r["dx"].as_i64().unwrap_or(0), r["dy"].as_i64().unwrap_or(0), r["wheel"].as_i64().unwrap_or(0));
            let rpressed = r["pressed"].as_array().cloned().unwrap_or_default();
            if let Some(gap) = pending_gap.as_ref().filter(|_| keep[i]) {
                if written > 0 {
                    out.push(gap.clone());
                }
                pending_gap = None;
            }
            if !keep[i] {
                if rdx != 0 || rdy != 0 || rwheel != 0 || !rpressed.is_empty() {
                    for a in actors_of(r) {
                        if !folded.contains(&a) {
                            folded.push(a);
                        }
                    }
                    if correction.is_null() {
                        correction = r["correction"].clone();
                    }
                }
                dx += rdx;
                dy += rdy;
                wheel += rwheel;
                for p in rpressed {
                    if !pressed.contains(&p) {
                        pressed.push(p);
                    }
                }
                continue;
            }
            let mut o = r.clone();
            o["i"] = json!(written);
            o["dx"] = json!(dx + rdx);
            o["dy"] = json!(dy + rdy);
            o["wheel"] = json!(wheel + rwheel);
            for p in rpressed {
                if !pressed.contains(&p) {
                    pressed.push(p);
                }
            }
            o["pressed"] = Value::Array(std::mem::take(&mut pressed));
            if !folded.is_empty() && r.get("actor").is_some() {
                let mut who = actors_of(r);
                for a in folded.drain(..) {
                    if !who.contains(&a) {
                        who.push(a);
                    }
                }
                set_actors(&mut o, &who);
            }
            folded.clear();
            if o.get("correction").is_none() && !correction.is_null() {
                o["correction"] = std::mem::take(&mut correction);
            }
            correction = Value::Null;
            (dx, dy, wheel) = (0, 0, 0);
            out.push(o);
            written += 1;
        }
        out
    }

    /// The rows streamed through the Thinner: the lines it writes, gap lines included.
    fn thin_streaming(rows: &[Option<Value>]) -> (Vec<Value>, Vec<usize>) {
        let mut t = Thinner::default();
        let (mut out, mut kept_pictures) = (vec![], vec![]);
        let mut gap = false;
        let mut take = |frames: Vec<Frame>, out: &mut Vec<Value>| {
            for f in frames {
                if f.gap_before {
                    out.push(json!({ "gap": true, "t": f.line["t"] }));
                }
                kept_pictures.push(f.rgb[0] as usize + 256 * f.rgb[1] as usize);
                out.push(f.line);
            }
        };
        for (i, row) in rows.iter().enumerate() {
            let Some(r) = row else {
                gap = true;
                continue;
            };
            // The picture carries the row's number, to check each kept line has its own.
            let rgb = vec![(i % 256) as u8, (i / 256) as u8];
            let f = Frame { line: r.clone(), rgb, square: None, gap_before: std::mem::take(&mut gap) };
            take(t.push(f), &mut out);
        }
        take(t.finish(), &mut out);
        (out, kept_pictures)
    }

    /// Random rows like a recording's: frames 3 to 60 ms apart, keys held and let go, taps, mouse
    /// movement now and then fast, the wheel, gaps, and who acted.
    fn random_rows(seed: u64, n: usize) -> Vec<Option<Value>> {
        let mut x = seed;
        let mut next = move |m: u64| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x % m
        };
        let (mut rows, mut t, mut keys) = (vec![], 0.0, Vec::<&str>::new());
        for _ in 0..n {
            if next(200) == 0 {
                rows.push(None);
                t += 2000.0;
            }
            t += 3.0 + next(58) as f64;
            if next(40) == 0 {
                if keys.is_empty() { keys.push("w") } else { keys.clear() }
            }
            let pressed: Vec<&str> = if next(60) == 0 { vec!["space"] } else { vec![] };
            let dx = match next(10) { 0 => 40, 1..=4 => next(5) as i64 - 2, _ => 0 };
            let mut r = json!({ "t": t, "keys": keys, "buttons": [], "pressed": pressed, "dx": dx, "dy": 0,
                "wheel": if next(80) == 0 { 120 } else { 0 }, "actor": if next(30) == 0 { "pano" } else { "person" } });
            if next(100) == 0 {
                r["correction"] = json!("task-1");
            }
            rows.push(Some(r));
        }
        rows
    }

    #[test]
    fn streaming_matches_the_whole_clip() {
        for seed in 1..40u64 {
            let rows = random_rows(seed * 7919, 1500);
            let (streamed, pictures) = thin_streaming(&rows);
            assert_eq!(streamed, thin_whole(&rows), "seed {seed}");
            // Each kept line went with its own picture.
            let (keep, _) = keep_mask(&rows);
            let kept: Vec<usize> = (0..rows.len()).filter(|&i| keep[i]).collect();
            assert_eq!(pictures, kept, "seed {seed}");
        }
    }

    #[test]
    fn frames_wait_half_a_second_then_go() {
        let mut t = Thinner::default();
        let frame = |ms: f64| Frame { line: row(ms, &[], 0).unwrap(), rgb: vec![], square: None, gap_before: false };
        assert_eq!(t.push(frame(0.0)).len(), 0, "the first frame waits");
        assert_eq!(t.push(frame(500.0)).len(), 0, "a busy moment at 500 ms could still reach it");
        let out = t.push(frame(501.0));
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].line["i"], 0);
        assert_eq!(t.finish().len(), 1, "500 and 501 ms: one kept, one within the calm rate");
    }

    #[test]
    fn fast_mouse_is_busy() {
        let rows: Vec<_> = (0..40).map(|i| row(i as f64 * 25.0, &[], if i == 20 { 30 } else { 0 })).collect();
        let (keep, busy) = keep_mask(&rows);
        assert!(busy > 0);
        assert!(keep[19] && keep[20] && keep[21]);
    }
}
