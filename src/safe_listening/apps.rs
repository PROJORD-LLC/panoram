//! Other apps' sound. The speakers' own sound, the same capture the echo canceller uses
//! (playback.rs), is measured as it plays: BS.1770 loudness in 100 ms steps, numbers only, in
//! memory. Nothing is recorded, kept or sent.
//!
//! When that sound jumps suddenly (more than [`JUMP_RISE`] LU over the three seconds before, past
//! [`JUMP_FLOOR`]), the apps playing have their own volume sliders lowered at once by the excess.
//! When it stays more than [`TOLERANCE`] LU over the [`TARGET`] (30 s of gated loudness), they're
//! lowered gently, 1 dB at a time, to the target. As the sound gets quieter, or the app stops
//! playing for 30 s, the slider is raised again to where the person left it.
//!
//! The person decides in the end: a slider they turn back up is left alone for the rest of that
//! app's session; one they turn down becomes their new level. Panoram never touches its own
//! sound here, nor any app while it turns apps down for speech (media.rs).
//!
//! Which slider, by system:
//! - **Windows**: each app's slider in the volume mixer (WASAPI sessions); with several apps
//!   playing, those whose peak meter is within 6 dB of the loudest.
//! - **Linux**: each playing stream's volume through PulseAudio or PipeWire (`pactl`).
//! - **macOS**: there are no per-app sliders, so only Music's and Spotify's own volume, through
//!   their scripting. Other apps' sound is measured (macOS 14.6 and later) but not lowered.

use super::meter::{self, KWeight, Steps};
use super::{on, JUMP_FLOOR, JUMP_RISE, MAX_CUT, TARGET, TOLERANCE};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Steps of 100 ms kept: 30 s.
const LONG_STEPS: usize = 300;
/// The "before" a jump is measured against: 3 s, ending 0.5 s ago.
const BEFORE: std::ops::Range<usize> = 5..35;
/// How long the sound must have played before a sustained level counts.
const SETTLED: Duration = Duration::from_secs(10);
/// Sustained loudness is brought down this many dB a tick at most, and back up this many.
const DOWN_STEP: f64 = 1.0;
const UP_STEP: f64 = 0.5;
const TICK: Duration = Duration::from_millis(500);
/// An app that stopped playing this long gets its slider back.
const IDLE_RESTORE: Duration = Duration::from_secs(30);
/// Panoram's own sound this recent: decisions wait (it's in the speakers' sound too).
const OWN_QUIET: u64 = 1500;

/// The speakers' sound, measured.
struct Mix {
    rate: u32,
    ch: usize,
    k: KWeight,
    steps: Steps,
    recent: VecDeque<f64>,
    part: Vec<f32>,
    /// When sound (above the absolute gate) started, and when a step last came in.
    since: Option<Instant>,
    last: Instant,
}

static MIX: Mutex<Option<Mix>> = Mutex::new(None);
/// A jump was heard: the watcher acts on it now rather than at its next tick.
static JUMP: Mutex<Option<crossbeam_channel::Sender<()>>> = Mutex::new(None);

/// The speakers' sound as it plays (interleaved, `ch` channels at `rate`), from the capture's
/// own thread. Cheap: K-weighting and a sum; the samples aren't kept.
pub fn feed(samples: impl Iterator<Item = f32>, ch: usize, rate: u32) {
    let Ok(mut g) = MIX.try_lock() else { return };
    if !on() {
        *g = None;
        return;
    }
    let ch = ch.max(1);
    let m = match &mut *g {
        Some(m) if m.rate == rate && m.ch == ch => m,
        slot => slot.insert(Mix {
            rate,
            ch,
            k: KWeight::new(rate, ch),
            steps: Steps::new(rate),
            recent: VecDeque::with_capacity(LONG_STEPS + 1),
            part: Vec::with_capacity(ch),
            since: None,
            last: Instant::now(),
        }),
    };
    let mut jumped = false;
    for v in samples {
        m.part.push(v);
        if m.part.len() < ch {
            continue;
        }
        let p = m.k.frame(&m.part);
        m.part.clear();
        if let Some((step, _)) = m.steps.push(p) {
            if m.recent.len() == LONG_STEPS {
                m.recent.pop_front();
            }
            m.recent.push_back(step);
            m.last = Instant::now();
            if meter::lufs(step) > meter::ABS_GATE {
                m.since.get_or_insert_with(Instant::now);
            } else if m.recent.iter().rev().take(50).all(|s| meter::lufs(*s) <= meter::ABS_GATE) {
                // Five seconds of silence: whatever plays next starts afresh.
                m.since = None;
            }
            jumped |= jump_db(&m.recent).is_some();
        }
    }
    if jumped && !own_sound_recent() {
        if let Ok(tx) = JUMP.lock() {
            if let Some(tx) = tx.as_ref() {
                let _ = tx.try_send(());
            }
        }
    }
}

/// How far a sudden jump in the last step goes over what's allowed, dB (negative), if it's one.
fn jump_db(recent: &VecDeque<f64>) -> Option<f64> {
    let n = recent.len();
    let now = meter::lufs(*recent.back()?);
    if now <= JUMP_FLOOR {
        return None;
    }
    let before: Vec<f64> = BEFORE.filter_map(|b| n.checked_sub(b + 1).map(|i| recent[i])).collect();
    let before = if before.is_empty() { f64::NEG_INFINITY } else { meter::lufs(before.iter().sum::<f64>() / before.len() as f64) };
    let cap = (before + JUMP_RISE).max(JUMP_FLOOR);
    (now > cap).then_some(cap - now)
}

/// What the measuring says now.
struct Reading {
    jump: Option<f64>,
    /// Gated loudness of the last 30 s, once sound has played [`SETTLED`].
    long: Option<f64>,
    /// No sound at all in the last 30 s.
    silent: bool,
}

fn read() -> Option<Reading> {
    let g = MIX.lock().ok()?;
    let m = g.as_ref()?;
    // The capture stopped (another device, or it couldn't start): nothing to go on.
    if m.last.elapsed() > Duration::from_secs(2) {
        return None;
    }
    let n = m.recent.len();
    let blocks = (3..n).map(|i| (m.recent[i] + m.recent[i - 1] + m.recent[i - 2] + m.recent[i - 3]) / 4.0);
    let gated = meter::gated(blocks);
    Some(Reading {
        jump: jump_db(&m.recent),
        long: gated.filter(|_| m.since.is_some_and(|s| s.elapsed() >= SETTLED)),
        silent: gated.is_none(),
    })
}

/// After a slider moves by `db`, the loudness already measured is moved with it, so the next
/// decision doesn't count the old level again.
fn shift_history(db: f64) {
    if let Ok(mut g) = MIX.lock() {
        if let Some(m) = g.as_mut() {
            let k = 10f64.powf(db / 10.0);
            m.recent.iter_mut().for_each(|p| *p *= k);
        }
    }
}

fn own_sound_recent() -> bool {
    super::now_ms().saturating_sub(super::guard::OWN_SOUND_AT.load(Ordering::Relaxed)) < OWN_QUIET
}

/// One app's sound, as the system has it.
#[derive(Debug, Clone)]
pub(crate) struct Session {
    /// Process id (Windows), stream number (Linux), app (macOS).
    pub key: u64,
    /// The app's name as the system gives it ("Spotify.exe", "Firefox"): how a slider is found
    /// again after Panoram restarts, when the process or stream may be a new one.
    pub name: String,
    /// Its slider, as a linear gain (1 is as loud as the app plays).
    pub volume: f32,
    /// Its peak meter, 0 to 1, where the system has one (1 elsewhere).
    pub peak: f32,
    pub playing: bool,
    /// Per-channel volumes, where the system keeps them (Linux), as linear gains.
    #[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
    pub channels: Vec<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Hold {
    /// Lowered by Panoram: from `original`, now at `set`.
    Lowered { original: f32, set: f32 },
    /// The person turned it back up: left alone for this session.
    Respected,
}

struct Held {
    hold: Hold,
    last_playing: Instant,
    /// The app's name, for the record on disk.
    name: String,
}

static HELD: Mutex<Option<HashMap<u64, Held>>> = Mutex::new(None);

fn with_held<T>(f: impl FnOnce(&mut HashMap<u64, Held>) -> T) -> T {
    let mut g = HELD.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(HashMap::new))
}

/// Moved by a person, not by Panoram: more than 2% (about 0.2 dB) away from what Panoram set.
fn moved(set: f32, now: f32) -> bool {
    (now - set).abs() > 0.02 * set.max(0.05)
}

/// Puts every slider Panoram lowered back where the person left it (turning safe listening off,
/// or quitting).
pub fn restore_all() {
    let held: Vec<(u64, Hold)> = with_held(|h| h.drain().map(|(k, v)| (k, v.hold)).collect());
    if held.iter().all(|(_, h)| *h == Hold::Respected) {
        return;
    }
    // Put back below, or the person's own since: either way nothing's left to remember.
    save();
    let sessions = sys::sessions();
    for (key, hold) in held {
        if let (Hold::Lowered { original, set }, Some(s)) = (hold, sessions.iter().find(|s| s.key == key)) {
            // Only if it's still where Panoram put it: a change since is the person's.
            if !moved(set, s.volume) {
                sys::set(s, original);
            }
        }
    }
}

/// Watches the speakers' sound and the apps' sliders until `running` goes false, then puts back
/// what it lowered.
pub fn watch(running: Arc<AtomicBool>) {
    let (tx, rx) = crossbeam_channel::bounded::<()>(1);
    if let Ok(mut j) = JUMP.lock() {
        *j = Some(tx);
    }
    let _ = std::thread::Builder::new().name("safe-listening".into()).spawn(move || {
        sys::init();
        // Read once here, so the sound threads never read the setting from disk.
        let _ = on();
        // Sliders lowered before Panoram last stopped without putting them back (a crash).
        restore_after_crash();
        while running.load(Ordering::Relaxed) {
            let _ = rx.recv_timeout(TICK);
            if on() {
                tick();
            }
        }
        restore_all();
    });
}

fn tick() {
    // Panoram's own sound is guarded already, and while apps are turned down for speech their
    // sliders are media.rs's.
    if own_sound_recent() || crate::media::ducking() {
        return;
    }
    let reading = read();
    let holding = with_held(|h| !h.is_empty()) || PENDING.lock().is_ok_and(|p| !p.is_empty());
    let need = match &reading {
        Some(r) => match (r.jump, r.long) {
            (Some(j), _) => j,
            (None, Some(l)) if l > TARGET + TOLERANCE => (TARGET - l).max(-DOWN_STEP),
            _ => 0.0,
        },
        None => 0.0,
    };
    if need >= 0.0 && !holding {
        // Nothing to do: the sliders aren't even read.
        return;
    }
    if sys::muted() {
        return;
    }
    let sessions = sys::sessions();
    // Sliders from before a crash whose app is back now.
    restore_pending(&sessions);
    let now = Instant::now();
    // What the person did since: their changes stand.
    with_held(|held| {
        held.retain(|key, h| {
            let Some(s) = sessions.iter().find(|s| s.key == *key) else { return false };
            if s.playing {
                h.last_playing = now;
            }
            match h.hold {
                Hold::Lowered { set, .. } if moved(set, s.volume) => {
                    if s.volume > set {
                        h.hold = Hold::Respected;
                        true
                    } else {
                        false
                    }
                }
                _ => true,
            }
        })
    });
    if need < 0.0 {
        lower(&sessions, need);
        save();
        return;
    }
    // Quieter now, or stopped: back up towards where the person left it.
    let room = match &reading {
        Some(Reading { long: Some(l), .. }) => TARGET - l,
        Some(Reading { silent: true, .. }) => f64::INFINITY,
        _ => 0.0,
    };
    let mut raised = 0.0f64;
    for s in &sessions {
        let Some((original, set, idle)) = with_held(|h| match h.get(&s.key) {
            Some(Held { hold: Hold::Lowered { original, set }, last_playing, .. }) => Some((*original, *set, last_playing.elapsed() >= IDLE_RESTORE)),
            _ => None,
        }) else {
            continue;
        };
        let up = if idle { f64::INFINITY } else if room > UP_STEP { UP_STEP } else { continue };
        let to = (set as f64 * 10f64.powf(up / 20.0)).min(original as f64) as f32;
        if sys::set(s, to) {
            raised = raised.max(20.0 * (to as f64 / set as f64).log10());
            with_held(|h| {
                if to >= original - 1e-4 {
                    h.remove(&s.key);
                } else if let Some(e) = h.get_mut(&s.key) {
                    e.hold = Hold::Lowered { original, set: to };
                }
            });
        }
    }
    if raised > 0.0 {
        shift_history(raised);
    }
    save();
}

/// Lowers the apps playing by `db` (negative): those within 6 dB of the loudest, never more than
/// [`MAX_CUT`] below where the person left them.
fn lower(sessions: &[Session], db: f64) {
    let me = std::process::id() as u64;
    let candidates: Vec<&Session> = sessions
        .iter()
        .filter(|s| s.playing && s.key != me && s.volume > 0.0)
        .filter(|s| with_held(|h| !matches!(h.get(&s.key), Some(Held { hold: Hold::Respected, .. }))))
        .collect();
    let loudest = candidates.iter().map(|s| s.peak).fold(0f32, f32::max);
    let mut moved_db = 0.0f64;
    for s in candidates.into_iter().filter(|s| s.peak >= loudest * 0.5) {
        let original = with_held(|h| match h.get(&s.key) {
            Some(Held { hold: Hold::Lowered { original, .. }, .. }) => *original,
            _ => s.volume,
        });
        let floor = original * 10f32.powf(-MAX_CUT as f32 / 20.0);
        let to = (s.volume * 10f32.powf(db as f32 / 20.0)).max(floor);
        if to >= s.volume - 1e-4 || !sys::set(s, to) {
            continue;
        }
        moved_db = moved_db.min(20.0 * (to as f64 / s.volume as f64).log10());
        crate::logs::append("safe_listening", &format!("lowered an app's volume {:.1} dB ({:.1} dB below where it was left)", 20.0 * (to / s.volume).log10(), 20.0 * (to / original).log10()));
        with_held(|h| {
            h.insert(s.key, Held { hold: Hold::Lowered { original, set: to }, last_playing: Instant::now(), name: s.name.clone() });
        });
    }
    if moved_db < 0.0 {
        shift_history(moved_db);
    }
}

// ───────────────────────────── Remembered on disk ─────────────────────────────

/// A slider Panoram lowered, remembered in Panoram's own folder (`safe-listening.json`) until
/// it's put back, so a crash doesn't leave an app turned down.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct Saved {
    key: u64,
    name: String,
    original: f32,
    set: f32,
    /// When it was lowered, seconds since 1970.
    at: u64,
}

/// A record this old is dropped: the app's slider is long the person's again.
const SAVED_FOR: u64 = 30 * 24 * 3600;

/// Records from before a crash whose app wasn't playing at the start: put back when it shows up.
static PENDING: Mutex<Vec<Saved>> = Mutex::new(Vec::new());
/// What was last written, so an unchanged record isn't written again.
static WRITTEN: Mutex<Option<Vec<Saved>>> = Mutex::new(None);

fn record_path() -> std::path::PathBuf {
    crate::config::app_dir().join("safe-listening.json")
}

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn read_records(path: &std::path::Path) -> Vec<Saved> {
    let now = unix_now();
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str::<Vec<Saved>>(&t).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|r| now.saturating_sub(r.at) < SAVED_FOR)
        .collect()
}

/// Writes the records, or removes the file when there are none.
fn write_records(path: &std::path::Path, records: &[Saved]) {
    if records.is_empty() {
        let _ = std::fs::remove_file(path);
    } else if let Ok(text) = serde_json::to_string(records) {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, text);
    }
}

/// Every slider lowered now, and any from before a crash still waiting for their app.
fn records_now() -> Vec<Saved> {
    let at = unix_now();
    let mut out: Vec<Saved> = with_held(|h| {
        h.iter()
            .filter_map(|(key, e)| match e.hold {
                Hold::Lowered { original, set } => Some(Saved { key: *key, name: e.name.clone(), original, set, at }),
                Hold::Respected => None,
            })
            .collect()
    });
    out.sort_by_key(|r| r.key);
    if let Ok(p) = PENDING.lock() {
        out.extend(p.iter().cloned());
    }
    out
}

fn save() {
    let now = records_now();
    let mut w = WRITTEN.lock().unwrap_or_else(|e| e.into_inner());
    // The time aside, unchanged: not written again.
    let same = w.as_ref().is_some_and(|old| old.len() == now.len() && old.iter().zip(&now).all(|(a, b)| a.key == b.key && a.name == b.name && a.original == b.original && a.set == b.set));
    if !same {
        write_records(&record_path(), &now);
        *w = Some(now);
    }
}

/// Which remembered sliders to put back, and to what: the app's still there (the same process
/// or stream, else one by the same name) and its slider is still where Panoram set it. Returns
/// the ones to put back and the ones whose app isn't there yet.
fn to_restore(saved: Vec<Saved>, sessions: &[Session]) -> (Vec<(Session, f32)>, Vec<Saved>) {
    let (mut back, mut waiting) = (vec![], vec![]);
    for r in saved {
        let found = sessions
            .iter()
            .find(|s| s.key == r.key && s.name == r.name)
            .or_else(|| sessions.iter().find(|s| !r.name.is_empty() && s.name == r.name));
        match found {
            Some(s) if !moved(r.set, s.volume) => back.push((s.clone(), r.original)),
            // Changed since: the person's.
            Some(_) => {}
            None => waiting.push(r),
        }
    }
    (back, waiting)
}

/// At the start: puts back the sliders Panoram lowered before it last stopped without doing so.
fn restore_after_crash() {
    let saved = read_records(&record_path());
    if saved.is_empty() {
        return;
    }
    let (back, waiting) = to_restore(saved, &sys::sessions());
    for (s, original) in back {
        if sys::set(&s, original) {
            crate::logs::append("safe_listening", "put back an app's volume lowered before Panoram last stopped");
        }
    }
    if let Ok(mut p) = PENDING.lock() {
        *p = waiting;
    }
    save();
}

/// The same, for apps from before a crash that started playing since.
fn restore_pending(sessions: &[Session]) {
    let saved = match PENDING.lock() {
        Ok(mut p) if !p.is_empty() => std::mem::take(&mut *p),
        _ => return,
    };
    let (back, waiting) = to_restore(saved, sessions);
    for (s, original) in back {
        sys::set(&s, original);
    }
    if let Ok(mut p) = PENDING.lock() {
        *p = waiting;
    }
}

// ───────────────────────────── Windows: the volume mixer ─────────────────────────────

#[cfg(windows)]
mod sys {
    use super::Session;
    use windows::core::Interface;
    use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioMeterInformation};
    use windows::Win32::Media::Audio::{eMultimedia, eRender, AudioSessionStateActive, IAudioSessionControl2, IAudioSessionManager2, IMMDevice, IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator};
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED};

    pub fn init() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
    }

    fn device() -> Option<IMMDevice> {
        if !crate::other_apps::reachable() {
            return None;
        }
        unsafe {
            init();
            let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
            devices.GetDefaultAudioEndpoint(eRender, eMultimedia).ok()
        }
    }

    /// The system's own volume is muted: nothing plays, whatever the capture holds.
    pub fn muted() -> bool {
        unsafe {
            device()
                .and_then(|d| d.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None).ok())
                .and_then(|v| v.GetMute().ok())
                .is_some_and(|m| m.as_bool())
        }
    }

    /// Each process's sound on the default speakers (several sessions of one process count as one).
    pub fn sessions() -> Vec<Session> {
        let mut out: Vec<Session> = vec![];
        unsafe {
            let Some(device) = device() else { return out };
            let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { return out };
            let Ok(list) = manager.GetSessionEnumerator() else { return out };
            for i in 0..list.GetCount().unwrap_or(0) {
                let Ok(control) = list.GetSession(i) else { continue };
                let Ok(c2) = control.cast::<IAudioSessionControl2>() else { continue };
                let Ok(pid) = c2.GetProcessId() else { continue };
                // System sounds (process 0) are the system's.
                if pid == 0 {
                    continue;
                }
                let Ok(vol) = control.cast::<ISimpleAudioVolume>() else { continue };
                let Ok(volume) = vol.GetMasterVolume() else { continue };
                let playing = control.GetState().is_ok_and(|s| s == AudioSessionStateActive);
                let peak = control.cast::<IAudioMeterInformation>().ok().and_then(|m| m.GetPeakValue().ok()).unwrap_or(0.0);
                match out.iter_mut().find(|s| s.key == pid as u64) {
                    Some(s) => {
                        s.playing |= playing;
                        s.peak = s.peak.max(peak);
                        s.volume = s.volume.max(volume);
                    }
                    None => out.push(Session { key: pid as u64, name: crate::media::process_name(pid), volume, peak, playing, channels: vec![] }),
                }
            }
        }
        out
    }

    /// Sets every session of the process to `volume`.
    pub fn set(s: &Session, volume: f32) -> bool {
        if !crate::other_apps::reachable() {
            return false;
        }
        let mut done = false;
        unsafe {
            let Some(device) = device() else { return false };
            let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { return false };
            let Ok(list) = manager.GetSessionEnumerator() else { return false };
            for i in 0..list.GetCount().unwrap_or(0) {
                let Ok(control) = list.GetSession(i) else { continue };
                let Ok(c2) = control.cast::<IAudioSessionControl2>() else { continue };
                if c2.GetProcessId().ok() != Some(s.key as u32) {
                    continue;
                }
                if let Ok(vol) = control.cast::<ISimpleAudioVolume>() {
                    done |= vol.SetMasterVolume(volume.clamp(0.0, 1.0), std::ptr::null()).is_ok();
                }
            }
        }
        done
    }
}

// ───────────────────────────── Linux: PulseAudio or PipeWire streams ─────────────────────────────

#[cfg(all(unix, not(target_os = "macos")))]
mod sys {
    use super::Session;
    use std::process::Command;

    pub fn init() {}

    fn pactl(args: &[&str]) -> Option<String> {
        if !crate::other_apps::reachable() {
            return None;
        }
        // In English whatever the system's language, so the output can be read.
        let out = Command::new("pactl").args(args).env("LC_ALL", "C").output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    }

    pub fn muted() -> bool {
        pactl(&["get-sink-mute", "@DEFAULT_SINK@"]).is_some_and(|s| s.trim().ends_with("yes"))
    }

    /// Each playing stream ("sink input"), from `pactl list sink-inputs`.
    pub fn sessions() -> Vec<Session> {
        parse(&pactl(&["list", "sink-inputs"]).unwrap_or_default())
    }

    pub(super) fn parse(text: &str) -> Vec<Session> {
        let mut out = vec![];
        let mut cur: Option<(Session, Option<u32>)> = None;
        let me = std::process::id();
        let finish = |c: Option<(Session, Option<u32>)>, out: &mut Vec<Session>| {
            if let Some((s, pid)) = c {
                if pid != Some(me) && !s.channels.is_empty() {
                    out.push(s);
                }
            }
        };
        for line in text.lines() {
            let l = line.trim();
            if let Some(n) = l.strip_prefix("Sink Input #") {
                finish(cur.take(), &mut out);
                if let Ok(key) = n.trim().parse::<u64>() {
                    cur = Some((Session { key, name: String::new(), volume: 0.0, peak: 1.0, playing: true, channels: vec![] }, None));
                }
            } else if let Some((s, pid)) = cur.as_mut() {
                if let Some(v) = l.strip_prefix("Corked:") {
                    s.playing = v.trim() == "no";
                } else if let Some(v) = l.strip_prefix("Volume:") {
                    // "front-left: 52429 /  80% / -5.81 dB,   front-right: 52429 / ..."
                    s.channels = v
                        .split(',')
                        .filter_map(|c| c.split(':').nth(1)?.split('/').next()?.trim().parse::<f64>().ok())
                        // PulseAudio's volumes are cubic: the gain is (raw / 65536)³.
                        .map(|raw| (raw / 65536.0).powi(3) as f32)
                        .collect();
                    s.volume = s.channels.iter().copied().fold(0.0, f32::max);
                } else if let Some(v) = l.strip_prefix("application.name = ") {
                    s.name = v.trim_matches('"').to_string();
                } else if let Some(v) = l.strip_prefix("application.process.id = ") {
                    *pid = v.trim_matches('"').parse().ok();
                }
            }
        }
        finish(cur.take(), &mut out);
        out
    }

    /// Sets the stream to `volume` (its loudest channel), keeping its balance.
    pub fn set(s: &Session, volume: f32) -> bool {
        if s.volume <= 0.0 {
            return false;
        }
        let k = volume / s.volume;
        let key = s.key.to_string();
        let vols: Vec<String> = s.channels.iter().map(|c| format!("{:.6}", (c * k).max(0.0))).collect();
        let mut args = vec!["set-sink-input-volume", key.as_str()];
        args.extend(vols.iter().map(String::as_str));
        pactl(&args).is_some()
    }
}

// ───────────────────────────── macOS: Music and Spotify ─────────────────────────────

#[cfg(target_os = "macos")]
mod sys {
    use super::Session;
    use std::process::Command;

    /// The apps whose own volume can be set, by key.
    const APPS: [(u64, &str); 2] = [(1, "Spotify"), (2, "Music")];

    pub fn init() {}

    fn osa(script: &str) -> Option<String> {
        if !crate::other_apps::reachable() {
            return None;
        }
        let out = Command::new("osascript").args(["-e", script]).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    pub fn muted() -> bool {
        osa("output muted of (get volume settings)").as_deref() == Some("true")
    }

    pub fn sessions() -> Vec<Session> {
        let mut out = vec![];
        for (key, app) in APPS {
            if osa(&format!("application \"{app}\" is running")).as_deref() != Some("true") {
                continue;
            }
            let Some(line) = osa(&format!("tell application \"{app}\" to (player state as string) & \",\" & (sound volume as string)")) else { continue };
            let mut f = line.split(',');
            let playing = f.next() == Some("playing");
            let Some(v) = f.next().and_then(|v| v.trim().parse::<f32>().ok()) else { continue };
            out.push(Session { key, name: app.to_string(), volume: v / 100.0, peak: 1.0, playing, channels: vec![] });
        }
        out
    }

    pub fn set(s: &Session, volume: f32) -> bool {
        let Some((_, app)) = APPS.iter().find(|(k, _)| *k == s.key) else { return false };
        osa(&format!("tell application \"{app}\" to set sound volume to {}", (volume * 100.0).round().clamp(0.0, 100.0) as i32)).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn steps(levels: &[(f64, usize)]) -> VecDeque<f64> {
        levels.iter().flat_map(|(l, n)| std::iter::repeat_n(meter::power(*l), *n)).collect()
    }

    #[test]
    fn hears_a_jump_not_a_chorus() {
        // Quiet talk, then a blast: a jump, by how far it's over.
        let j = jump_db(&steps(&[(-35.0, 40), (-3.0, 1)])).unwrap();
        assert!((j - (-2.0)).abs() < 1e-6, "{j}");
        // A loud chorus after a verse: no jump.
        assert!(jump_db(&steps(&[(-14.0, 40), (-7.0, 1)])).is_none());
        // Loud all along: not a jump (the slow rule handles it).
        assert!(jump_db(&steps(&[(-4.0, 40), (-3.0, 1)])).is_none());
    }

    fn session(key: u64, name: &str, volume: f32) -> Session {
        Session { key, name: name.into(), volume, peak: 1.0, playing: true, channels: vec![] }
    }

    /// A crash with three apps turned down: the next start puts back the one still where Panoram
    /// set it, leaves the one the person changed, waits for the one that isn't running, and finds
    /// an app again by name when its process is new.
    #[test]
    fn sliders_come_back_after_a_crash() {
        let dir = std::env::temp_dir().join(format!("panoram-safe-listening-test-{}", std::process::id()));
        let path = dir.join("safe-listening.json");
        let at = unix_now();
        let lowered = vec![
            Saved { key: 10, name: "Spotify.exe".into(), original: 0.8, set: 0.4, at },
            Saved { key: 11, name: "chrome.exe".into(), original: 1.0, set: 0.5, at },
            Saved { key: 12, name: "vlc.exe".into(), original: 0.9, set: 0.3, at },
            Saved { key: 13, name: "game.exe".into(), original: 1.0, set: 0.6, at },
            // Too old: dropped.
            Saved { key: 14, name: "old.exe".into(), original: 1.0, set: 0.2, at: at - SAVED_FOR - 1 },
        ];
        write_records(&path, &lowered);
        // The crash: nothing in memory; the next start reads the file.
        let saved = read_records(&path);
        assert_eq!(saved.len(), 4);
        let sessions = [
            session(10, "Spotify.exe", 0.4),
            // Turned up by the person since.
            session(11, "chrome.exe", 0.9),
            // game.exe restarted: a new process, its slider kept by the system.
            session(99, "game.exe", 0.6),
        ];
        let (back, waiting) = to_restore(saved, &sessions);
        let back: Vec<(u64, f32)> = back.iter().map(|(s, v)| (s.key, *v)).collect();
        assert_eq!(back, [(10, 0.8), (99, 1.0)]);
        assert_eq!(waiting.iter().map(|r| r.key).collect::<Vec<_>>(), [12]);
        // vlc starts later, still turned down: put back then.
        let (back, waiting) = to_restore(waiting, &[session(55, "vlc.exe", 0.3)]);
        assert_eq!(back.len(), 1);
        assert!(waiting.is_empty());
        // Nothing left to remember: the file goes.
        write_records(&path, &waiting);
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_person_turning_it_up_is_respected() {
        assert!(!moved(0.5, 0.505));
        assert!(moved(0.5, 0.6));
        assert!(moved(0.5, 0.4));
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn reads_pactl() {
        let text = "Sink Input #42\n\tDriver: protocol-native.c\n\tCorked: no\n\tVolume: front-left: 52429 /  80% / -5.81 dB,   front-right: 65536 / 100% / 0.00 dB\n\tProperties:\n\t\tapplication.name = \"Firefox\"\n\t\tapplication.process.id = \"1234\"\nSink Input #43\n\tCorked: yes\n\tVolume: mono: 65536 / 100% / 0.00 dB\n";
        let s = sys::parse(text);
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].key, 42);
        assert!(s[0].playing && !s[1].playing);
        assert!((s[0].volume - 1.0).abs() < 1e-6);
        assert!((s[0].channels[0] - 0.512).abs() < 1e-3);
    }
}
