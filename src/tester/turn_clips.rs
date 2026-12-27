//! Pause clips for the Training Program (owner, Dec 26, 2026): at each pause Panoram judges in
//! what a member says to Pano (turn_wait.rs), a short sound clip and what really came next, so
//! Projord's shared end-of-turn model (turn_end.rs) learns from real people pausing, trailing off
//! and starting again, with the true answer as its label. Only for members who agreed to Training
//! Terms version [`super::TURN_CLIPS_TERMS`] or later.
//!
//! Each clip ([`Clip`]) is up to [`BEFORE_S`] seconds of speech before the silence (the model's
//! whole input) and up to [`MAX_SILENCE_MS`] of the silence, 16 kHz, 16-bit, with:
//! - whether the person carried on or had finished, and how that was known ([`How`]): they spoke
//!   again within the silence, Panoram held the turn and they carried on, Pano gave way and joined
//!   their words (give_way.rs), the next thing said was a new request over the answer or something
//!   of its own, or nothing more was said;
//! - the words of the utterance, as the Training Program keeps them (said.rs) and that sentence's id;
//! - the model's chance at the moment it was last asked in that silence, and when that was;
//! - turn_wait.rs's situation cell, and the program in front.
//!
//! Mid-thought silences count from [`MIN_PAUSE_MS`] (turn_wait.rs's starting point counts pauses
//! from there too: shorter ones are stop consonants); every end of a turn counts.
//!
//! **What's kept follows what's said** (said.rs): a clip is kept only when its sentence is kept
//! with its words, so never while paused, asleep or off, with a password field, password manager,
//! sign-in prompt, private window or blocked program in front, nor with a mail, messaging or money
//! window in front (checked as the clip is cut, and again through the sentence), nor about the
//! member's or Pano's name or the voice print. Also never for what the router ignored as not
//! meant for Pano, nor a voice the voice print says isn't the member's. At most [`MAX_DAY`] a day.
//!
//! Clips wait in memory only, for their words and outcome (up to [`SETTLE`]), then go into "pause
//! clips" recordings of their own: program "Panoram", the sound in [`FILE`] and a meta.json listing
//! the clips with this computer's pause counts (turn_wait.rs `counts`, numbers only), both sealed
//! for Projord as they're written (lock.rs), at most every [`EVERY`]. They upload, list and delete
//! like any recording, and leaving deletes them with the rest. A sudden end loses the clips waiting.

use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::lock;

/// Version of the `pauses` fields.
pub const VERSION: u32 = 1;
/// The clips' sample rate: turn_end.rs's.
pub const RATE: usize = 16_000;
/// Speech kept before the silence: the end-of-turn model's input (turn_end.rs, 8 s).
pub const BEFORE_S: usize = 8;
/// The most of the silence kept.
pub const MAX_SILENCE_MS: usize = 3000;
/// Mid-thought silences shorter than this aren't kept (turn_wait.rs `HE_PAUSE_MIN_MS`).
pub const MIN_PAUSE_MS: usize = 180;
/// Clips kept a day.
pub const MAX_DAY: u32 = 200;
/// Most clips in one recording.
pub const MAX_EACH: usize = 100;
/// A recording is made at least this often while clips are ready.
pub const EVERY: Duration = Duration::from_secs(10 * 60);
/// A turn waits at most this long for its words and what came after it; with its words and no
/// sign of being carried on by then, it had finished ([`How::Quiet`]). turn_wait.rs counts words
/// as carrying a turn on only within 20 s of it.
pub const SETTLE: Duration = Duration::from_secs(60);
/// The recording's sound: every clip's 16-bit samples, one after another.
pub const FILE: &str = "pauses.pcm";

/// How a pause's outcome was known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    /// They spoke again within the silence: a mid-thought pause.
    Resumed,
    /// Panoram held the turn as unfinished and they carried on.
    Held,
    /// Pano had started on it and gave way: their next words joined it.
    GiveWay,
    /// The next thing said was a new request, said over the answer.
    NewRequest,
    /// The next thing said was something of its own.
    NextOwn,
    /// Nothing more was said.
    Quiet,
}

impl How {
    pub fn tag(self) -> &'static str {
        match self {
            How::Resumed => "resumed",
            How::Held => "held",
            How::GiveWay => "give_way",
            How::NewRequest => "new_request",
            How::NextOwn => "next_own",
            How::Quiet => "quiet",
        }
    }

    pub fn carried_on(self) -> bool {
        matches!(self, How::Resumed | How::Held | How::GiveWay)
    }
}

/// One pause: its sound and what's known of it.
#[derive(Clone, Debug)]
pub struct Clip {
    pub t_unix_ms: i64,
    /// 16 kHz samples: speech, then from `pause_at` the silence.
    pub pcm: Vec<i16>,
    pub pause_at: usize,
    pub silence_ms: u32,
    pub kept_silence_ms: u32,
    /// When in the silence the model was last asked, and its chance then.
    pub asked_ms: Option<u32>,
    pub chance: Option<f32>,
    pub cell: &'static str,
    pub program: String,
    pub how: Option<How>,
}

/// A turn turn_wait.rs closed, waiting for its words and outcome.
struct Turn {
    spoke_until: Instant,
    closed: Instant,
    /// Its mid-thought pauses, then its end.
    clips: Vec<Clip>,
    /// Its sentence was handled: kept with these words and id, or not kept (None).
    words: Option<Option<(u64, String)>>,
    held: bool,
}

struct Ready {
    clip: Clip,
    said: u64,
    words: String,
    at: Instant,
}

/// The utterance under way: its pauses so far.
static CURRENT: Mutex<Vec<Clip>> = Mutex::new(Vec::new());
static WAITING: Mutex<Vec<Turn>> = Mutex::new(Vec::new());
static READY: Mutex<Vec<Ready>> = Mutex::new(Vec::new());
/// The utterance being handled now (engine.rs): its last word's time and the voice print's verdict.
static HANDLING: Mutex<Option<(Instant, Option<bool>)>> = Mutex::new(None);
/// Set while `--turn-clips-check` cuts a file's clips: the program they're kept under.
static CHECKING: Mutex<Option<String>> = Mutex::new(None);
/// Clips taken so far today that aren't counted in the state yet.
static TAKEN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The program in front if a clip may be cut now; None when nothing is kept.
pub(crate) fn wanted() -> Option<String> {
    use super::said::Front;
    if cfg!(test) {
        return test_hooks::wanted();
    }
    if super::test_only().is_some()
        || !super::joined()
        || !super::terms_current()
        || !super::turn_clips_agreed()
        || super::paused()
        || super::account_held()
        || super::asleep()
        || !lock::ready()
    {
        return None;
    }
    let today = super::with(false, |s| s.as_ref().filter(|s| s.refused.is_none()).map(|s| s.pause_clips));
    if today? + TAKEN.load(std::sync::atomic::Ordering::Relaxed) >= MAX_DAY {
        return None;
    }
    // `--turn-clips-check`: the file stands for what was said, with Panoram in front.
    if let Some(p) = lock(&CHECKING).clone() {
        return Some(p);
    }
    match super::said::front_now() {
        // The words could be what's typed there: nothing is kept.
        Front::Program { place: Some(_), .. } | Front::Never | Front::Paused => None,
        Front::Program { program, .. } => Some(program),
        Front::Panoram => Some("Panoram".to_string()),
    }
}

/// The clip for a silence from `start` to `end` in `speech` (at `rate`): up to [`BEFORE_S`] before
/// it and [`MAX_SILENCE_MS`] of it, at 16 kHz, with where the silence starts in it.
pub(crate) fn cut(speech: &[f32], rate: usize, start: usize, end: usize) -> (Vec<i16>, usize) {
    let rate = rate.max(1);
    let end = end.min(speech.len());
    let start = start.min(end);
    let from = start.saturating_sub(rate * BEFORE_S);
    let to = end.min(start + rate * MAX_SILENCE_MS / 1000);
    let pcm = crate::ears::resample_to_16k(&speech[from..to], rate);
    let pause_at = ((start - from) as u64 * RATE as u64 / rate as u64) as usize;
    let pcm: Vec<i16> = pcm.iter().map(|x| (x.clamp(-1.0, 32767.0 / 32768.0) * 32768.0).round() as i16).collect();
    let pause_at = pause_at.min(pcm.len());
    (pcm, pause_at)
}

/// A mid-thought pause in the utterance under way: they spoke again.
pub(crate) fn pause(mut clip: Clip) {
    clip.how = Some(How::Resumed);
    TAKEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    lock(&CURRENT).push(clip);
}

/// The utterance ended at a silence (its end clip, if one was cut): it waits for its words and
/// what comes next.
pub(crate) fn closed(end: Option<Clip>, spoke_until: Instant) {
    let mut clips = std::mem::take(&mut *lock(&CURRENT));
    if let Some(c) = end {
        TAKEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        clips.push(c);
    }
    if clips.is_empty() {
        return;
    }
    lock(&WAITING).push(Turn { spoke_until, closed: Instant::now(), clips, words: None, held: false });
}

/// The turn just closed is held for its rest (ears.rs).
pub(crate) fn held() {
    if let Some(t) = lock(&WAITING).last_mut() {
        t.held = true;
    }
}

/// Nothing more came for the held turn: it goes on as a closed turn.
pub(crate) fn held_ended() {
    if let Some(t) = lock(&WAITING).last_mut() {
        t.held = false;
    }
}

/// They carried the held turn on: its end was a mid-thought pause, and its clips belong to the
/// utterance under way again.
pub(crate) fn held_resumed() {
    let mut w = lock(&WAITING);
    let Some(i) = w.iter().rposition(|t| t.held && t.words.is_none()) else { return };
    let mut t = w.remove(i);
    drop(w);
    if let Some(end) = t.clips.last_mut().filter(|c| c.how.is_none()) {
        end.how = Some(How::Held);
    }
    let mut cur = lock(&CURRENT);
    t.clips.append(&mut cur);
    *cur = t.clips;
}

/// Sets how the end of the turn whose last word ended at `spoke_until` came out; an outcome
/// already known is replaced only to say the next request was said over the answer.
fn settle(spoke_until: Instant, how: How) {
    let mut w = lock(&WAITING);
    if let Some(t) = w.iter_mut().find(|t| t.spoke_until == spoke_until) {
        if let Some(end) = t.clips.last_mut().filter(|c| c.how.is_none() || (how == How::NewRequest && c.how == Some(How::NextOwn))) {
            end.how = Some(how);
        }
    }
}

/// Pano gave way: the words after that turn carried it on (give_way.rs).
pub(crate) fn continued(spoke_until: Instant) {
    settle(spoke_until, How::GiveWay);
}

/// A new request was said over that turn's answer (give_way.rs).
pub(crate) fn new_over_reply(spoke_until: Instant) {
    settle(spoke_until, How::NewRequest);
}

/// The utterance whose last word ended at `spoke_until` is being handled (engine.rs).
pub fn heard(spoke_until: Instant, mine: Option<bool>) {
    *lock(&HANDLING) = Some((spoke_until, mine));
}

/// The utterance being handled was decided (said.rs `decided`): `kept` is its sentence's id and
/// words when the Training Program keeps it with its words, and `route` what Panoram did. Turns
/// before it that weren't carried on had finished.
pub(crate) fn decided(kept: Option<(u64, &str)>, route: &str) {
    let Some((spoke_until, mine)) = lock(&HANDLING).take() else { return };
    let keep = kept.filter(|_| route != "ignore" && mine != Some(false)).map(|(id, w)| (id, w.to_string()));
    let mut w = lock(&WAITING);
    for t in w.iter_mut() {
        if t.spoke_until == spoke_until {
            if t.words.is_none() {
                t.words = Some(keep.clone());
            }
        } else if t.spoke_until < spoke_until {
            if let Some(end) = t.clips.last_mut().filter(|c| c.how.is_none()) {
                end.how = Some(How::NextOwn);
            }
        }
    }
    drop(w);
    move_ready(false);
}

/// Moves turns whose words and outcomes are known to the clips ready to keep, drops what can't be
/// kept, and with `all` settles every turn whose words are known (Panoram is closing or pausing).
fn move_ready(all: bool) {
    let mut out = vec![];
    {
        let mut w = lock(&WAITING);
        let mut i = 0;
        while i < w.len() {
            let old = w[i].closed.elapsed() >= SETTLE;
            let words = w[i].words.clone();
            let end_known = w[i].clips.last().is_some_and(|c| c.how.is_some());
            match words {
                // Not kept with its words, or never handled (nothing said is kept with it).
                Some(None) => {
                    w.remove(i);
                }
                None if old || all => {
                    w.remove(i);
                }
                None => i += 1,
                Some(Some((id, words))) if end_known || old || all => {
                    let mut t = w.remove(i);
                    if let Some(end) = t.clips.last_mut().filter(|c| c.how.is_none()) {
                        // Closing or pausing with the outcome unknown: not kept.
                        if all && !old {
                            t.clips.pop();
                        } else {
                            end.how = Some(How::Quiet);
                        }
                    }
                    for clip in t.clips {
                        out.push(Ready { clip, said: id, words: words.clone(), at: Instant::now() });
                    }
                }
                Some(Some(_)) => i += 1,
            }
        }
    }
    if !out.is_empty() {
        lock(&READY).append(&mut out);
    }
}

/// Called with said.rs's tick (the recorder's turn): makes a recording when one is due.
pub(crate) fn tick(paused: bool) {
    move_ready(false);
    // An utterance never closed (Panoram stopped listening part-way): its pauses go.
    {
        let mut cur = lock(&CURRENT);
        let now = chrono::Utc::now().timestamp_millis();
        cur.retain(|c| now - c.t_unix_ms < 60_000);
    }
    let due = {
        let r = lock(&READY);
        let Some(first) = r.first() else { return };
        paused || r.len() >= MAX_EACH || first.at.elapsed() >= EVERY
    };
    if due {
        flush(paused);
    }
}

/// Writes the clips ready (with `all`, every turn whose words are known first) into pause clips
/// recordings.
pub(crate) fn flush(all: bool) {
    move_ready(all);
    let take: Vec<Ready> = std::mem::take(&mut *lock(&READY));
    if take.is_empty() {
        return;
    }
    if cfg!(test) {
        test_hooks::wrote(take);
        return;
    }
    write_all(take);
}

fn write_all(take: Vec<Ready>) {
    // Not kept any more (left, or the terms changed): nothing is written.
    if !super::joined() || !super::terms_current() || !super::turn_clips_agreed() {
        return;
    }
    let to = match lock::To::projord() {
        Ok(to) => to,
        Err(e) => {
            crate::logs::append("train", &format!("couldn't keep {} pause clips: {e:#}", take.len()));
            return;
        }
    };
    let counts = crate::turn_wait::counts();
    let n = take.len() as u32;
    for part in take.chunks(MAX_EACH) {
        if let Err(e) = write(&super::folder(), part, &counts, &to) {
            crate::logs::append("train", &format!("couldn't keep {} pause clips: {e:#}", part.len()));
        }
    }
    TAKEN.fetch_sub(n.min(TAKEN.load(std::sync::atomic::Ordering::Relaxed)), std::sync::atomic::Ordering::Relaxed);
    super::with(true, |st| {
        if let Some(st) = st.as_mut() {
            st.pause_clips += n;
        }
    });
    super::forget_pending();
    super::UPLOAD_NOW.notify();
}

/// Forgets every clip not yet in a recording (the member left).
pub(crate) fn clear() {
    lock(&CURRENT).clear();
    lock(&WAITING).clear();
    lock(&READY).clear();
    *lock(&HANDLING) = None;
    TAKEN.store(0, std::sync::atomic::Ordering::Relaxed);
}

/// A pause clips recording's description, its clips' sound laid out one after another.
fn meta(clips: &[Ready], counts: &Value) -> (Value, Vec<u8>) {
    let mut pcm: Vec<u8> = Vec::new();
    let mut list = vec![];
    let mut at = 0usize;
    let mut seconds = 0.0;
    for (i, r) in clips.iter().enumerate() {
        let c = &r.clip;
        for s in &c.pcm {
            pcm.extend_from_slice(&s.to_le_bytes());
        }
        let how = c.how.unwrap_or(How::Quiet);
        list.push(json!({
            "id": i + 1,
            "t_unix_ms": c.t_unix_ms,
            "at": at,
            "n": c.pcm.len(),
            "pause_at": c.pause_at,
            "silence_ms": c.silence_ms,
            "kept_silence_ms": c.kept_silence_ms,
            "asked_ms": c.asked_ms,
            "chance": c.chance.map(|p| (p * 10_000.0).round() / 10_000.0),
            "cell": c.cell,
            "carried_on": how.carried_on(),
            "how": how.tag(),
            "words": r.words.chars().take(1000).collect::<String>(),
            "said": r.said,
            "program": c.program,
        }));
        at += c.pcm.len();
        seconds += c.pcm.len() as f64 / RATE as f64;
    }
    let first = clips.first().map(|r| r.clip.t_unix_ms).unwrap_or(0);
    let started = chrono::DateTime::from_timestamp_millis(first).map(|t| t.with_timezone(&chrono::Local)).unwrap_or_else(chrono::Local::now);
    let meta = json!({
        "tester": true,
        "kind": "pauses",
        "program": "Panoram",
        "window_title": "",
        "started": started.to_rfc3339(),
        "started_unix_ms": first,
        "finished_unix": super::now_s(),
        "seconds_recorded": (seconds * 10.0).round() / 10.0,
        "pauses_version": VERSION,
        "rate": RATE,
        "audio": FILE,
        "pauses": list,
        "pause_counts": counts,
        "os": std::env::consts::OS,
        "panoram_version": env!("CARGO_PKG_VERSION"),
    });
    (meta, pcm)
}

/// Writes one pause clips recording into `root`: its listing, its sealed sound, then its sealed
/// meta.json (named last, so a folder with a meta.json is complete).
fn write(root: &std::path::Path, clips: &[Ready], counts: &Value, to: &lock::To) -> anyhow::Result<std::path::PathBuf> {
    let (meta, pcm) = meta(clips, counts);
    let dir = root.join(new_id(root, clips.first().map(|r| r.clip.t_unix_ms).unwrap_or(0)));
    std::fs::create_dir_all(&dir)?;
    super::write_listing(&dir, &meta);
    lock::write_file(&dir.join(FILE), to, &pcm)?;
    lock::write_file(&dir.join("meta.part"), to, serde_json::to_string(&meta)?.as_bytes())?;
    std::fs::rename(dir.join("meta.part"), dir.join("meta.json"))?;
    Ok(dir)
}

fn new_id(root: &std::path::Path, started_ms: i64) -> String {
    let started = chrono::DateTime::from_timestamp_millis(started_ms).map(|t| t.with_timezone(&chrono::Local)).unwrap_or_else(chrono::Local::now);
    let base = format!("{}-panoram-pauses", started.format("%Y%m%d-%H%M%S"));
    let mut id = base.clone();
    let mut n = 2;
    while root.join(&id).exists() {
        id = format!("{base}-{n}");
        n += 1;
    }
    id
}

/// Writes a pause clips recording from a WAV file's pauses into the Training Program's folder,
/// as if the member had said it to Pano, for checking the path end to end:
/// `Panoram --turn-clips-check <file.wav>` (Windows' command line). The words are the file's name.
/// Only for a member who agreed to Training Terms that list pause clips.
pub fn check_file(path: &std::path::Path) -> anyhow::Result<String> {
    use anyhow::{anyhow, bail};
    if !super::joined() || !super::terms_current() || !super::turn_clips_agreed() {
        bail!("only a member who agreed to Training Terms version {} or later keeps pause clips", super::TURN_CLIPS_TERMS);
    }
    let bytes = std::fs::read(path)?;
    let wav = crate::wav::parse(&bytes).map_err(|e| anyhow!("{}: {e}", path.display()))?;
    let mono = wav.mono();
    let rate = wav.rate as usize;
    *lock(&CHECKING) = Some("Panoram".to_string());
    // The real judge, learning nothing, cuts the clips.
    let mut judge = crate::turn_wait::Judge::new(false, rate, crate::turn_wait::finished_chance, || crate::turn_wait::Kind::Talk);
    judge.keep_clips = true;
    let (tx, rx) = crossbeam_channel::unbounded();
    let frame = rate * crate::ears::FRAME_MS / 1000;
    for c in mono.chunks(frame) {
        let _ = tx.send(c.to_vec());
    }
    // Two seconds of quiet so the last turn ends.
    for _ in 0..(2000 / crate::ears::FRAME_MS) {
        let _ = tx.send(vec![0.0; frame]);
    }
    drop(tx);
    let running = std::sync::atomic::AtomicBool::new(true);
    let meter = crate::meter::VoiceMeter::new();
    let mut turns = 0;
    crate::ears::vad_loop(&rx, rate, &running, &meter, &mut judge, |_| {}, |_, _, _, _| {}, |_| {}, |_, _| {
        turns += 1;
        true
    });
    *lock(&CHECKING) = None;
    let words = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let waiting: Vec<Instant> = lock(&WAITING).iter().map(|t| t.spoke_until).collect();
    for (i, s) in waiting.iter().enumerate() {
        heard(*s, None);
        decided(Some((i as u64 + 1, &words)), "check");
    }
    move_ready(true);
    let n = lock(&READY).len();
    if n == 0 {
        return Err(anyhow!("no pauses found in {turns} turns"));
    }
    flush(false);
    Ok(format!("{turns} turns, {n} pause clips kept in a pause clips recording; it uploads like any recording"))
}

/// What tests stand in for: the member's state and writing a recording.
#[cfg(not(test))]
mod test_hooks {
    pub(super) fn wanted() -> Option<String> {
        None
    }
    pub(super) fn wrote(_: Vec<super::Ready>) {}
}
#[cfg(test)]
use testing as test_hooks;

#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    thread_local! {
        static WANT: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
        static WROTE: std::cell::RefCell<Vec<(Clip, u64, String)>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    /// One test at a time uses the clips waiting (they're shared).
    static ONE: Mutex<()> = Mutex::new(());

    #[must_use]
    pub fn want(program: Option<&str>) -> std::sync::MutexGuard<'static, ()> {
        let g = ONE.lock().unwrap_or_else(|e| e.into_inner());
        WANT.with(|w| *w.borrow_mut() = program.map(str::to_string));
        clear();
        WROTE.with(|w| w.borrow_mut().clear());
        g
    }

    pub(super) fn wanted() -> Option<String> {
        WANT.with(|w| w.borrow().clone())
    }

    pub(super) fn wrote(r: Vec<Ready>) {
        WROTE.with(|w| w.borrow_mut().extend(r.into_iter().map(|r| (r.clip, r.said, r.words))));
    }

    pub fn written() -> Vec<(Clip, u64, String)> {
        flush(true);
        WROTE.with(|w| w.borrow().clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(n: usize) -> Clip {
        Clip {
            t_unix_ms: chrono::Utc::now().timestamp_millis(),
            pcm: vec![1; n],
            pause_at: n / 2,
            silence_ms: 400,
            kept_silence_ms: 400,
            asked_ms: Some(300),
            chance: Some(0.2),
            cell: "talk-long",
            program: "Panoram".into(),
            how: None,
        }
    }

    /// The statics are shared between tests: one test walks every outcome in turn.
    #[test]
    fn outcomes_come_from_what_happened_next() {
        let _one = testing::want(Some("Panoram"));
        let t0 = Instant::now();
        let (a, b, c) = (t0 + Duration::from_millis(1), t0 + Duration::from_millis(2), t0 + Duration::from_millis(3));
        // A: a mid-thought pause, then its end; then B gives way to A's continuation.
        pause(clip(10));
        closed(Some(clip(10)), a);
        heard(a, None);
        decided(Some((1, "open the")), "command");
        continued(a);
        // B: decided; C comes after it as something of its own.
        closed(Some(clip(10)), b);
        heard(b, None);
        decided(Some((2, "and play music")), "command");
        // C: ignored by the router, so never kept; B had finished.
        closed(Some(clip(10)), c);
        heard(c, None);
        decided(Some((3, "talking to someone else")), "ignore");
        let w = testing::written();
        let hows: Vec<(&str, u64)> = w.iter().map(|(c, id, _)| (c.how.unwrap().tag(), *id)).collect();
        assert_eq!(hows, vec![("resumed", 1), ("give_way", 1), ("next_own", 2)], "{hows:?}");
    }

    #[test]
    fn nothing_kept_without_words_or_for_another_voice() {
        let _one = testing::want(Some("Panoram"));
        let t = Instant::now();
        closed(Some(clip(10)), t);
        heard(t, Some(false));
        decided(Some((1, "hello")), "command");
        let u = t + Duration::from_millis(5);
        closed(Some(clip(10)), u);
        heard(u, None);
        decided(None, "command");
        assert!(testing::written().is_empty());
    }

    #[test]
    fn a_held_turn_carried_on_joins_the_next() {
        let _one = testing::want(Some("Panoram"));
        let t = Instant::now();
        closed(Some(clip(10)), t);
        held();
        held_resumed();
        let u = t + Duration::from_millis(5);
        closed(Some(clip(10)), u);
        heard(u, None);
        decided(Some((4, "set a timer for ten minutes")), "command");
        // Closing settles nothing whose outcome is unknown: only the held pause is kept.
        let w = testing::written();
        assert_eq!(w.iter().map(|(c, _, _)| c.how.unwrap().tag()).collect::<Vec<_>>(), vec!["held"]);
    }

    /// The judge cuts a clip at a mid-thought pause and at the end, with the silence after the speech.
    #[test]
    fn the_judge_cuts_clips_where_it_decides() {
        let _one = testing::want(Some("Notepad"));
        crate::turn_wait::reset_for_test();
        let mut j = crate::turn_wait::Judge::new(false, 16_000, |_| Some(0.4), || crate::turn_wait::Kind::Talk);
        j.keep_clips = true;
        let frame = 16_000 * crate::ears::FRAME_MS / 1000;
        // 10 s of speech, 10 quiet frames, a voiced frame: a 300 ms pause.
        let mut speech = vec![0.2f32; 16_000 * 10];
        speech.extend(vec![0.0; frame * 10]);
        speech.extend(vec![0.2; frame]);
        j.resumed(10, &speech);
        // A 150 ms dip is too short to keep.
        j.resumed(5, &speech);
        speech.extend(vec![0.0; frame * 20]);
        let t = Instant::now();
        j.closed(20, &speech, t);
        heard(t, None);
        decided(Some((5, "open notepad")), "command");
        settle(t, How::Quiet);
        move_ready(false);
        let w = testing::written();
        assert_eq!(w.len(), 2, "{:?}", w.iter().map(|c| c.0.silence_ms).collect::<Vec<_>>());
        let (first, end) = (&w[0].0, &w[1].0);
        assert_eq!((first.how, first.silence_ms, first.pause_at), (Some(How::Resumed), 300, RATE * BEFORE_S));
        assert_eq!(first.pcm.len() - first.pause_at, frame * 10);
        assert_eq!((end.how, end.silence_ms, end.program.as_str(), end.cell), (Some(How::Quiet), 600, "Notepad", "talk-long"));
        assert_eq!(w[1].2, "open notepad");
    }

    #[test]
    fn the_clip_holds_the_models_input_and_the_silence() {
        let rate = 48_000;
        let speech = vec![0.1f32; rate * 12];
        let (pcm, at) = cut(&speech, rate, rate * 10, rate * 12);
        assert_eq!(at, RATE * BEFORE_S);
        assert_eq!(pcm.len(), RATE * BEFORE_S + RATE * 2);
        let (pcm, at) = cut(&speech, rate, rate, rate * 6);
        assert_eq!(at, RATE);
        assert_eq!(pcm.len(), RATE + RATE * MAX_SILENCE_MS / 1000);
    }

    #[test]
    fn the_recording_lays_clips_out_in_order() {
        let r = |n: usize| Ready { clip: Clip { how: Some(How::Quiet), ..clip(n) }, said: 9, words: "hi".into(), at: Instant::now() };
        let (meta, pcm) = meta(&[r(4), r(6)], &json!({"cells": []}));
        assert_eq!(pcm.len(), 20);
        assert_eq!(meta["kind"], "pauses");
        assert_eq!(meta["pauses"][1]["at"], 4);
        assert_eq!(meta["pauses"][1]["carried_on"], false);
        assert_eq!(meta["pauses"][0]["how"], "quiet");
    }
}
