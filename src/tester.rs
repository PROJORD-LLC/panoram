//! Tester mode: people who opt in let Panoram record what they do on their computer, and the
//! recordings go to Projord to train Panoram's models.
//!
//! While a tester has Panoram open, the window in front is recorded the same way as the training
//! recorder does it (frames and the keys, mouse and wheel that go with them), only smaller:
//! 256x144, about 60 MB an hour while something is happening. Each program gets its own clips of
//! up to ten minutes. At each click, and where scrolling or typing starts and typing ends, a
//! full-size picture of the window goes with it (keyframes.rs), so the trainer can read what was
//! clicked.
//!
//! Never recorded: password fields (keys and picture), password managers, private and incognito
//! windows, Windows sign-in and security prompts, Panoram itself, programs the tester blocks, and
//! anything while paused (Ctrl+Alt+P, or saying "pause recording").
//!
//! Blacked out before anything is written (censor.rs): in mail, messaging and money programs and
//! on webmail, messaging and banking sites, everything but the program's own controls, with typing there recorded as
//! "typed"; in any window, text that looks like a card, account, ID or phone number, an email
//! address or a one-time code, and typing into a field that asks for one. A mail, chat or bank window
//! isn't recorded at all while it can't be read, or until it's read again after it changes.
//!
//! Each program is recorded for at most two hours a day: more of the same teaches little.
//!
//! What a member says to Pano is kept too, as text with what came of it, in "conversation"
//! recordings of its own (said.rs), under the same rules: never while paused or asleep, with a
//! password field, password manager, private window or blocked program in front; without the words
//! in front of a mail, messaging or money window.
//!
//! A clip's files are locked as they're written, with a key held only in memory. When the clip
//! ends, it's thinned and every file is sealed for Projord (lock.rs): from then on nothing on this
//! computer can read it, only Projord's tester service, which opens each file as it arrives. Only
//! a small picture and the clip's description (program, window title, time) stay readable here,
//! for listing and deleting it.
//!
//! While a clip is recorded, a checkpoint every [`CHECKPOINT`] makes its files whole on the disk so
//! far and keeps, in `resume.lock`, its description and its key, locked with a key in this
//! computer's credential store (vault.rs; none where there's no store). When Panoram ends
//! suddenly (a crash, a power cut, the process killed), the next start cuts the clip back to its
//! last checkpoint, where its video and inputs pair frame for frame, and seals and sends it like
//! any other; a clip that can't be cut so is deleted. What members say is written to the disk as
//! it's said, sealed for Projord (said.rs), and sent on the next start the same way.
//!
//! Each clip uploads as soon as it's finished, with numbers measured while recording (how much of
//! it had keys or mouse in use, how much of the picture changed) that the service uses to drop
//! junk. Sent clips stay listed here for a week (their picture and description only), and deleting
//! one deletes it from Projord's storage too. The service (cloud/tester) only accepts members
//! outside the EU, UK and Switzerland; leaving deletes every recording the member sent.

use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::lock;

pub(crate) mod censor;
mod events;
mod keyframes;
mod os;
mod procs;
pub mod said;
mod session;
mod thin;

#[cfg(not(feature = "local-servers"))]
pub const SERVICE: &str = "https://panoram-tester.jmiller-08c.workers.dev";
#[cfg(feature = "local-servers")]
pub const SERVICE: &str = crate::local_servers::TESTER_URL;
/// [`TERMS_VERSION`] as a literal, so the page address can carry it.
macro_rules! training_terms_version {
    () => {
        7
    };
}
/// Bump when the tester terms change: testers who joined earlier are asked again. Raise it in
/// `training_terms_version!` above.
pub const TERMS_VERSION: u32 = training_terms_version!();
/// This version's own page (see [`crate::config::legal_page`]).
pub const TERMS_URL: &str = crate::config::legal_page!("training-terms", training_terms_version!());
pub const WIDTH: u32 = 256;
pub const HEIGHT: u32 = 144;
/// Video bitrate of a clip as sent, at about 20 frames a second (more when more frames are kept).
const BITRATE: u32 = 160_000;
/// The Training Program takes every new picture the screen shows, as often as the monitor
/// refreshes, up to this many a second; when nothing changes, a frame at least every FLOOR, so
/// what's pressed keeps being written down. Before a clip is sent, calm stretches are thinned to
/// about 20 a second and busy ones keep every frame (thin.rs).
pub const MAX_CAPTURE_FPS: u32 = 240;
const FLOOR: Duration = Duration::from_millis(50);
/// The detail square recorded with each frame: this many pixels a side, covering this share of
/// the window's height (about full sharpness at 1080p), around the pointer, or the middle of the
/// window when there's none. The trainer's data.DETAIL and DETAIL_SHARE.
pub const DETAIL_SIZE: u32 = 128;
pub const DETAIL_SHARE: f64 = 0.15;
/// The squares' video bitrate, as sent at about 20 a second: they're under half the pixels.
const DETAIL_BITRATE: u32 = 80_000;
/// A clip ends after this long, so uploads come in small pieces.
const CLIP_MAX: Duration = Duration::from_secs(10 * 60);
/// Clips shorter than this (a quick glance at a window) are dropped.
const CLIP_MIN_S: f64 = 5.0;
/// How often a clip being recorded is made whole on the disk: a sudden end loses at most this
/// much of it.
pub const CHECKPOINT: Duration = Duration::from_secs(10);
/// A clip's last checkpoint: its key, description and file lengths, locked with [`RESUME_KEY`].
const RESUME: &str = "resume.lock";
/// The credential store entry for the key that locks checkpoints (vault.rs).
const RESUME_KEY: &str = "tester-resume-key";
/// Sent clips stay listed (picture and description only) this long, so they can still be deleted.
const SENT_KEPT: Duration = Duration::from_secs(7 * 24 * 3600);
/// After someone takes control back from the learned model, frames are marked "after_takeover"
/// for this long: what they did then is what the model should have done.
const TAKEOVER_WINDOW: Duration = Duration::from_secs(10);
/// Seconds of any one program recorded a day.
pub const PER_PROGRAM_DAY_S: f64 = 2.0 * 3600.0;

#[derive(Clone, Default, Serialize, Deserialize)]
struct State {
    tester: String,
    /// The member's sign-in for the tester service. In memory only: tester.json leaves it empty
    /// when the credential store holds it (`token_stored`), see [`for_file`].
    token: String,
    /// The token is in this computer's credential store (vault.rs, [`TOKEN_ENTRY`]), not in
    /// tester.json. False where there's no store (some Linux setups): then the file keeps it.
    #[serde(default)]
    token_stored: bool,
    joined: String,
    #[serde(default)]
    terms: u32,
    #[serde(default)]
    paused: bool,
    #[serde(default)]
    blocked: Vec<String>,
    /// Seconds recorded today, per program (reset each day).
    #[serde(default)]
    day: String,
    #[serde(default)]
    seconds: HashMap<String, f64>,
    /// Sentences kept today (said.rs).
    #[serde(default)]
    said: u32,
    #[serde(default)]
    sent_bytes: u64,
    #[serde(default)]
    sent_clips: u64,
    /// The service refused uploads (left, or not accepted from here): why.
    #[serde(default)]
    refused: Option<String>,
    /// The training agreement's id (its receipt's `record_id`), sent with the Projord account so
    /// the account holds it (account.rs).
    #[serde(default)]
    agreement_id: String,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static STARTED: AtomicBool = AtomicBool::new(false);
/// Set when the tester leaves: the clip being recorded is deleted, not kept.
static LEFT: AtomicBool = AtomicBool::new(false);
/// Panoram is closing: finish the clip being recorded (SHUT_DONE once it has).
static SHUTDOWN: AtomicBool = AtomicBool::new(false);
static SHUT_DONE: AtomicBool = AtomicBool::new(false);
/// A clip was just finished: upload it now.
static UPLOAD_NOW: AtomicBool = AtomicBool::new(false);

/// Called as Panoram closes: waits (up to two seconds) for the clip being recorded to be finished.
pub fn shutdown() {
    if !STARTED.load(Ordering::Relaxed) {
        return;
    }
    SHUTDOWN.store(true, Ordering::Relaxed);
    let t = Instant::now();
    while !SHUT_DONE.load(Ordering::Relaxed) && t.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(20));
    }
    // Clips still being sealed skip thinning, so they're done in a moment: their key is in memory
    // only, so one not sealed before Panoram closes is lost.
    CLOSING.store(true, Ordering::Relaxed);
    while PREPARING.load(Ordering::Relaxed) > 0 && t.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Panoram is closing: clips being sealed skip thinning.
static CLOSING: AtomicBool = AtomicBool::new(false);
/// Clips finished and waiting to be sealed, or being sealed.
static PREPARING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// A finished clip, its description and the key its files are locked with, to be sealed.
type Job = (PathBuf, serde_json::Value, [u8; 32]);

/// Hands a finished clip to the one thread that thins and seals clips, one at a time.
fn queue_prepare(dir: PathBuf, meta: serde_json::Value, key: [u8; 32]) {
    static TX: Mutex<Option<crossbeam_channel::Sender<Job>>> = Mutex::new(None);
    let mut g = TX.lock().unwrap_or_else(|e| e.into_inner());
    let tx = g.get_or_insert_with(|| {
        let (tx, rx) = crossbeam_channel::unbounded::<Job>();
        let _ = std::thread::Builder::new().name("tester-seal".into()).spawn(move || {
            for (dir, meta, mut key) in rx {
                let id = dir.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
                let done = lock::To::projord().and_then(|to| prepare(&dir, meta, Some(&key), &to, &CLOSING));
                key.fill(0);
                if let Err(e) = done {
                    crate::logs::append("train", &format!("couldn't seal {id}, so it's deleted: {e:#}"));
                    let _ = std::fs::remove_dir_all(&dir);
                }
                PREPARING.fetch_sub(1, Ordering::Relaxed);
                forget_pending();
                UPLOAD_NOW.store(true, Ordering::Relaxed);
            }
        });
        tx
    });
    PREPARING.fetch_add(1, Ordering::Relaxed);
    if tx.send((dir, meta, key)).is_err() {
        PREPARING.fetch_sub(1, Ordering::Relaxed);
    }
}

/// The files sent for a clip, in the order they're sent (meta.json last).
const FILES: [&str; 5] = ["video.h264", "detail.h264", keyframes::FILE, "frames.jsonl", "meta.json"];

/// Turns a finished clip into what's sent: thinned (unless Panoram is closing), every file sealed
/// as `to` says (Projord's key), meta.json last, then its picture and description kept here.
/// `key` opens the clip's files; None for a clip from before locking, whose open files are
/// overwritten once their sealed copies are in.
fn prepare(dir: &std::path::Path, meta: serde_json::Value, key: Option<&[u8; 32]>, to: &lock::To, stop: &AtomicBool) -> Result<()> {
    if dir.join("meta.thin.json").exists() {
        return thin::finish(dir);
    }
    // What's listed here, and its picture, while the video can still be read.
    write_listing(dir, &meta);
    if !dir.join("thumb.jpg").exists() {
        if let Some(img) = lock::read_file(&dir.join("video.h264"), key).ok().and_then(|v| picture(&v)) {
            let _ = img.save(dir.join("thumb.jpg"));
        }
    }
    let thinned = if meta.get("thinned").is_none() && !stop.load(Ordering::Relaxed) {
        thin::thin_to(dir, &meta, BITRATE, DETAIL_BITRATE, key, to, stop)
    } else {
        Err(anyhow!("not thinned"))
    };
    let meta = match thinned {
        Ok((m, before, after)) => {
            crate::logs::append("train", &format!("thinned {}: {before} frames to {after}", dir.display()));
            m
        }
        Err(e) => {
            // Sealed as it is: more frames than needed, but nothing lost.
            if meta.get("thinned").is_none() {
                crate::logs::append("train", &format!("sending {} unthinned: {e:#}", dir.display()));
            }
            for f in ["video.h264", "detail.h264", "frames.jsonl"] {
                let from = dir.join(f);
                if from.exists() {
                    let mut out = lock::FileOut::create(&dir.join(f.replace('.', ".thin.")), to)?;
                    std::io::copy(&mut lock::open_file(&from, key)?, &mut out)?;
                    out.finish()?;
                }
            }
            meta
        }
    };
    // The full-size keyframes aren't thinned: sealed as they are.
    let from = dir.join(keyframes::FILE);
    if from.exists() {
        let mut out = lock::FileOut::create(&dir.join(keyframes::FILE.replace('.', ".thin.")), to)?;
        std::io::copy(&mut lock::open_file(&from, key)?, &mut out)?;
        out.finish()?;
    }
    // Whole before it's named: a meta.thin.json says every sealed file is ready to swap in.
    lock::write_file(&dir.join("meta.part"), to, serde_json::to_string_pretty(&meta)?.as_bytes())?;
    std::fs::rename(dir.join("meta.part"), dir.join("meta.thin.json"))?;
    if key.is_none() {
        // From before locking: the open originals are overwritten, not just replaced.
        for f in FILES {
            lock::shred(&dir.join(f));
        }
    }
    thin::finish(dir)?;
    // Sealed: its checkpoint (and the key in it) is no longer needed.
    let _ = std::fs::remove_file(dir.join(RESUME));
    Ok(())
}

/// What stays readable about a clip, for listing it here: no picture, keys or inputs.
fn write_listing(dir: &std::path::Path, meta: &serde_json::Value) {
    let listing = serde_json::json!({
        "program": meta["program"],
        "window_title": meta["window_title"],
        "started": meta["started"],
        "seconds_recorded": meta["seconds_recorded"],
    });
    let _ = std::fs::write(dir.join("list.json"), listing.to_string());
}

/// Whether a clip's meta.json is sealed: it's ready to send.
fn sealed(dir: &std::path::Path) -> bool {
    lock::sealed_for_projord(&dir.join("meta.json"))
}

/// The key checkpoints are locked with, from this computer's credential store (made the first
/// time). None where there's no store: then a clip ended suddenly is lost, as before checkpoints.
fn resume_key() -> Option<[u8; 32]> {
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD;
    if let Ok(Some(k)) = crate::vault::get(RESUME_KEY) {
        if let Ok(k) = b64.decode(k).map_err(|_| ()).and_then(|v| <[u8; 32]>::try_from(v).map_err(|_| ())) {
            return Some(k);
        }
    }
    let k = lock::new_key().ok()?;
    crate::vault::set(RESUME_KEY, &b64.encode(k)).ok()?;
    Some(k)
}

/// Makes a clip's files whole on the disk up to its last frame: each file's length there, and
/// meta.json's "keyframes" for the keyframes kept up to there (keyframes.rs).
fn checkpoint_files(clip: &mut crate::recorder::Clip, kf: &keyframes::Writer) -> Result<(Vec<(String, u64)>, Option<serde_json::Value>)> {
    let mut files: Vec<(String, u64)> = clip.checkpoint()?.into_iter().map(|(f, n)| (f.to_string(), n)).collect();
    let keys = kf.checkpoint().map(|(at, meta)| {
        files.push((keyframes::FILE.to_string(), at));
        meta
    });
    Ok((files, keys))
}

/// A clip's checkpoint, as kept in its `resume.lock`.
struct Resume {
    key: [u8; 32],
    meta: serde_json::Value,
    /// Each file's length at the checkpoint; a file not named is left out of the clip.
    files: Vec<(String, u64)>,
}

/// Keeps a clip's checkpoint, whole or not at all (written aside, then named).
fn write_resume(dir: &std::path::Path, with: &[u8; 32], r: &Resume) -> Result<()> {
    use base64::Engine;
    let v = serde_json::json!({
        "key": base64::engine::general_purpose::STANDARD.encode(r.key),
        "meta": r.meta,
        "files": r.files.iter().map(|(f, n)| (f.clone(), serde_json::json!(n))).collect::<serde_json::Map<_, _>>(),
    });
    let locked = lock::lock_bytes(with, v.to_string().as_bytes())?;
    let part = dir.join("resume.part");
    {
        use std::io::Write;
        let mut f = std::fs::File::create(&part)?;
        f.write_all(&locked)?;
        f.sync_data()?;
    }
    std::fs::rename(part, dir.join(RESUME))?;
    Ok(())
}

fn read_resume(dir: &std::path::Path, with: &[u8; 32]) -> Result<Resume> {
    use base64::Engine;
    let v: serde_json::Value = serde_json::from_slice(&lock::unlock_bytes(with, &std::fs::read(dir.join(RESUME))?)?)?;
    let key = base64::engine::general_purpose::STANDARD.decode(v["key"].as_str().unwrap_or_default())?;
    let files = v["files"].as_object().map(|m| m.iter().filter_map(|(f, n)| Some((f.clone(), n.as_u64()?))).collect()).unwrap_or_default();
    Ok(Resume { key: key.try_into().map_err(|_| anyhow!("bad key"))?, meta: v["meta"].clone(), files })
}

/// Cuts a clip back to its checkpoint: each file to its length there, files it didn't have yet
/// removed, and what an unfinished seal left removed.
fn cut_to(dir: &std::path::Path, files: &[(String, u64)]) -> Result<()> {
    for need in ["video.h264", "frames.jsonl"] {
        if !files.iter().any(|(f, _)| f == need) {
            bail!("its checkpoint has no {need}");
        }
    }
    for f in ["video.h264", "detail.h264", "frames.jsonl", keyframes::FILE] {
        let path = dir.join(f);
        match files.iter().find(|(n, _)| n == f) {
            Some((_, len)) => {
                let file = std::fs::OpenOptions::new().write(true).open(&path)?;
                if file.metadata()?.len() < *len {
                    bail!("{f} is shorter than at its checkpoint");
                }
                file.set_len(*len)?;
            }
            None => {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
    for e in std::fs::read_dir(dir)?.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.contains(".thin.") || name == "meta.part" || name == "resume.part" {
            let _ = std::fs::remove_file(e.path());
        }
    }
    Ok(())
}

/// After Panoram ended suddenly, each clip in `root` without a meta.json: one whose sealed files
/// were all written is finished; one with a checkpoint is cut back to it and returned (its
/// folder, description and key) to be sealed and sent; any other is removed, since its video and
/// inputs can't be trusted to line up. `with`: the key checkpoints are locked with.
fn recover_in(root: &std::path::Path, with: Option<&[u8; 32]>) -> Vec<(PathBuf, serde_json::Value, [u8; 32])> {
    let mut out = vec![];
    let Ok(list) = std::fs::read_dir(root) else { return out };
    for e in list.flatten() {
        let dir = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        // What's said waiting to go in a recording (said.rs) has a folder of its own.
        if !dir.is_dir() || name.contains('.') {
            continue;
        }
        if dir.join("meta.json").exists() {
            let _ = std::fs::remove_file(dir.join(RESUME));
            continue;
        }
        if dir.join("meta.thin.json").exists() && thin::finish(&dir).is_ok() {
            let _ = std::fs::remove_file(dir.join(RESUME));
            crate::logs::append("train", &format!("finished sealing {name} after Panoram ended suddenly"));
            continue;
        }
        let kept = with.ok_or_else(|| anyhow!("no checkpoint key")).and_then(|k| read_resume(&dir, k)).and_then(|mut r| {
            cut_to(&dir, &r.files)?;
            r.meta["recovered"] = serde_json::json!(true);
            Ok(r)
        });
        match kept {
            Ok(r) => {
                crate::logs::append("train", &format!("kept {name} up to its last checkpoint after Panoram ended suddenly"));
                out.push((dir, r.meta, r.key));
            }
            Err(e) => {
                crate::logs::append("train", &format!("removed {name}, left unfinished: {e:#}"));
                let _ = std::fs::remove_dir_all(&dir);
            }
        }
    }
    out
}

/// On start: clips Panoram was recording or sealing when it ended suddenly are kept up to their
/// last checkpoint and sealed, or removed (see [`recover_in`]); sentences said then go in a
/// conversation recording (said.rs).
fn recover_unfinished() {
    let root = folder();
    let key = std::fs::read_dir(&root).is_ok().then(resume_key).flatten();
    for (dir, meta, key) in recover_in(&root, key.as_ref()) {
        queue_prepare(dir, meta, key);
    }
    said::recover(&root);
}
/// For checking the recorder without recording anything else: only windows whose title has this.
static TEST_ONLY: Mutex<Option<String>> = Mutex::new(None);

fn test_only() -> Option<String> {
    TEST_ONLY.lock().ok()?.clone()
}

/// Recording goes on: a tester who accepted the current terms, or a test run.
fn active() -> bool {
    test_only().is_some() || (joined() && terms_current())
}

/// The tester accepted the current tester terms (asked again when they change).
pub fn terms_current() -> bool {
    with(false, |s| s.as_ref().is_some_and(|s| s.terms >= TERMS_VERSION))
}

/// The first Training Terms version that lists launch events (events.rs): they're recorded only
/// for members who agreed to it, and from it on.
pub const EVENTS_TERMS: u32 = 6;

/// The member agreed to Training Terms that list launch events.
fn events_agreed() -> bool {
    test_only().is_some() || with(false, |s| s.as_ref().is_some_and(|s| s.terms >= EVENTS_TERMS))
}

/// A member agrees to the current Training Terms (they changed since joining). The service is
/// told first: until it knows, the member's recordings aren't trained on, and from version 4 they
/// are deleted if the member doesn't agree in time (cloud/tester). `agreement` is Projord's
/// receipt for the member's spoken agreement, which the service requires.
pub fn renew(agreement: &crate::agreement::Receipt) -> Result<()> {
    let token = with(false, |s| s.as_ref().map(|s| s.token.clone()).unwrap_or_default());
    if token.is_empty() {
        bail!("you're not in the Training Program");
    }
    let url = format!("{SERVICE}/v1/terms");
    crate::gate::check(&url)?;
    let res = agent(30)
        .post(url)
        .header("Authorization", format!("Bearer {token}"))
        .send_json(serde_json::json!({ "terms": TERMS_VERSION, "agreement": agreement }))
        .map_err(|e| anyhow!("couldn't reach the tester service: {e}"))?;
    answer(res).map_err(|(_, m)| anyhow!(m))?;
    with(true, |s| {
        if let Some(s) = s.as_mut() {
            s.terms = TERMS_VERSION;
        }
    });
    UPLOAD_NOW.store(true, Ordering::Relaxed);
    Ok(())
}

/// Under tests, in the tests' own folder (user_dirs.rs), never the real one.
fn state_path() -> PathBuf {
    crate::config::app_dir().join("tester.json")
}

/// The credential store entry for the member's tester-service token.
const TOKEN_ENTRY: &str = "tester-token";

/// The copy of the state written to tester.json: the token goes to the credential store and is
/// left out of the file, or stays in the file where the store can't take it. Copies written by
/// earlier versions, with the token in the file, move it the first time they're saved.
fn for_file(s: &mut State) -> State {
    let mut file = s.clone();
    if !s.token.is_empty() {
        s.token_stored = crate::vault::set(TOKEN_ENTRY, &s.token).is_ok();
        file.token_stored = s.token_stored;
        if s.token_stored {
            file.token.clear();
        }
    }
    file
}

/// Right after tester.json is read: the token from the credential store. When the store can't be
/// reached this session the token stays empty and `token_stored` stays set, so the member is
/// still joined, nothing uploads and leaving says it can't go ahead yet. When the entry is gone
/// (deleted outside Panoram), the membership is gone too, as when tester.json is deleted.
fn fill_token(s: &mut State) {
    if !s.token.is_empty() || !s.token_stored {
        return;
    }
    match crate::vault::get(TOKEN_ENTRY) {
        Ok(Some(t)) => s.token = t,
        Ok(None) => s.token_stored = false,
        Err(_) => {}
    }
}

/// Where clips wait to upload.
pub fn folder() -> PathBuf {
    crate::recorder::root().join("tester")
}

fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// Reads or changes the tester state; `save` writes it to disk afterwards.
fn with<R>(save: bool, f: impl FnOnce(&mut Option<State>) -> R) -> R {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let mut save = save;
    if g.is_none() {
        *g = std::fs::read_to_string(state_path()).ok().and_then(|s| serde_json::from_str(&s).ok());
        if let Some(s) = g.as_mut() {
            fill_token(s);
            // Written by an earlier version, with the token in the file: move it to the store.
            save |= !s.token.is_empty() && !s.token_stored;
        }
    }
    if let Some(s) = g.as_mut() {
        if s.day != today() {
            s.day = today();
            s.seconds.clear();
            s.said = 0;
        }
    }
    let r = f(&mut g);
    if save {
        match g.as_mut() {
            Some(s) => {
                if let Ok(text) = serde_json::to_string_pretty(&for_file(s)) {
                    let path = state_path();
                    if let Some(dir) = path.parent() {
                        let _ = std::fs::create_dir_all(dir);
                    }
                    let _ = std::fs::write(path, text);
                }
            }
            None => {
                let _ = std::fs::remove_file(state_path());
                let _ = crate::vault::delete(TOKEN_ENTRY);
            }
        }
    }
    r
}

pub fn joined() -> bool {
    with(false, |s| s.as_ref().is_some_and(|s| !s.token.is_empty() || s.token_stored))
}

/// tester.json names a member, but the token is gone from the credential store (deleted outside
/// Panoram): not joined here. Projord still has the membership, and agreeing again gets the token
/// back (the tester service gives it to the same copy again for a new receipt).
pub fn token_lost() -> bool {
    with(false, |s| s.as_ref().is_some_and(|s| !s.tester.is_empty() && s.token.is_empty() && !s.token_stored))
}

/// The training agreement's id while joined: sent when the Projord account is made or signed in to.
pub fn agreement_id() -> Option<String> {
    with(false, |s| s.as_ref().filter(|s| !s.agreement_id.is_empty()).map(|s| s.agreement_id.clone())).filter(|_| joined())
}

pub fn paused() -> bool {
    with(false, |s| s.as_ref().is_some_and(|s| s.paused))
}

/// The member's Projord account is set to be deleted (account.rs `deletion_pending`): nothing is
/// recorded and nothing goes up, and what's waiting stays on this computer. Membership, the
/// agreement and the person's own pause are left as they are, so keeping the account picks up
/// exactly where it was, with nothing to agree to again (owner, Dec 25, 2026).
pub fn account_held() -> bool {
    crate::account::deletion_pending()
}

/// Panoram is asleep (part K): recording holds until it wakes, so nothing is recorded while the
/// bar is hidden (owner, Dec 21, 2026). Separate from the person's own pause, which waking
/// doesn't undo.
static ASLEEP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_asleep(on: bool) {
    ASLEEP.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Asleep, or not on at all: recording holds. The terms promise recording only while Panoram is
/// awake, and Escape turning it off (in a game, too) left it recording (Dec 22, 2026).
fn asleep() -> bool {
    ASLEEP.load(std::sync::atomic::Ordering::Relaxed) || AWAKE.load(std::sync::atomic::Ordering::SeqCst) == 0
}

/// Engines running (normally one; two for a moment while one hands over to the next).
static AWAKE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Panoram is on while this is held (engine.rs holds it while it runs).
pub struct Awake;

pub fn awake() -> Awake {
    AWAKE.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    Awake
}

impl Drop for Awake {
    fn drop(&mut self) {
        AWAKE.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

pub fn set_paused(on: bool) {
    with(true, |s| {
        if let Some(s) = s.as_mut() {
            s.paused = on;
        }
    });
}

pub fn blocked() -> Vec<String> {
    with(false, |s| s.as_ref().map(|s| s.blocked.clone()).unwrap_or_default())
}

pub fn block(name: &str) {
    let name = name.trim().to_string();
    if name.is_empty() {
        return;
    }
    with(true, |s| {
        if let Some(s) = s.as_mut() {
            if !s.blocked.iter().any(|b| b.eq_ignore_ascii_case(&name)) {
                s.blocked.push(name);
            }
        }
    });
}

pub fn unblock(name: &str) {
    with(true, |s| {
        if let Some(s) = s.as_mut() {
            s.blocked.retain(|b| !b.eq_ignore_ascii_case(name));
        }
    });
}

/// What has been sent so far, and why uploads stopped if they did.
pub fn sent() -> (u64, u64, Option<String>) {
    with(false, |s| s.as_ref().map(|s| (s.sent_clips, s.sent_bytes, s.refused.clone())).unwrap_or_default())
}

fn agent(timeout_s: u64) -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(timeout_s)))
        .build()
        .into()
}

/// The service's answer: the JSON body, or its error message.
fn answer(mut res: ureq::http::Response<ureq::Body>) -> std::result::Result<serde_json::Value, (u16, String)> {
    let status = res.status().as_u16();
    let body: serde_json::Value = res.body_mut().read_json().unwrap_or_default();
    if (200..300).contains(&status) {
        Ok(body)
    } else {
        let msg = body.get("error").and_then(|e| e.as_str()).unwrap_or("the tester service refused").to_string();
        Err((status, msg))
    }
}

/// Joins as a tester, with Projord's receipt for joining by voice (training_voice.rs): the
/// service requires it, uses each receipt once, and checks where the connection comes from.
pub fn join(agreement: &crate::agreement::Receipt) -> Result<()> {
    if let Some(why) = unsupported() {
        bail!("{why}");
    }
    let url = format!("{SERVICE}/v1/join");
    crate::gate::check(&url)?;
    let res = agent(30)
        .post(url)
        .send_json(serde_json::json!({
            "terms": TERMS_VERSION,
            "app_version": env!("CARGO_PKG_VERSION"),
            "agreement": agreement,
        }))
        .map_err(|e| anyhow!("couldn't reach the tester service: {e}"))?;
    let body = answer(res).map_err(|(_, m)| anyhow!(m))?;
    let tester = body.get("tester").and_then(|v| v.as_str()).unwrap_or_default().to_string();
    let token = body.get("token").and_then(|v| v.as_str()).unwrap_or_default().to_string();
    if token.is_empty() {
        bail!("the tester service gave no token");
    }
    with(true, |s| {
        LEFT.store(false, Ordering::Relaxed);
        let mut st = joined_state(s.take(), tester, token);
        st.agreement_id = agreement.record_id.clone();
        *s = Some(st);
    });
    start();
    // The Projord account holds the training agreement too.
    std::thread::spawn(crate::account::note_agreements);
    Ok(())
}

/// The state after joining. The same member given back to this copy (its token was lost) keeps
/// what it had here: when it joined, its pause and the programs never recorded.
fn joined_state(before: Option<State>, tester: String, token: String) -> State {
    let fresh = State { tester: tester.clone(), token: token.clone(), joined: chrono::Local::now().to_rfc3339(), terms: TERMS_VERSION, day: today(), ..Default::default() };
    match before {
        Some(old) if !old.tester.is_empty() && old.tester == tester => State { token, token_stored: false, terms: TERMS_VERSION, ..old },
        _ => fresh,
    }
}

/// Leaves: everything already sent is deleted on Projord's side, and everything waiting here too.
pub fn leave() -> Result<()> {
    let (token, stored) = with(false, |s| s.as_ref().map(|s| (s.token.clone(), s.token_stored)).unwrap_or_default());
    // Without the token Projord's copies can't be deleted: don't forget the membership here.
    if token.is_empty() && stored {
        bail!("this computer's credential store can't be read right now, so nothing was deleted yet. Restart Panoram and try again");
    }
    if !token.is_empty() {
        let url = format!("{SERVICE}/v1/me");
        crate::gate::check(&url)?;
        let res = agent(120)
            .delete(url)
            .header("Authorization", format!("Bearer {token}"))
            .call()
            .map_err(|e| anyhow!("couldn't reach the tester service: {e}"))?;
        match answer(res) {
            // 401: already gone.
            Ok(_) | Err((401, _)) => {}
            Err((_, m)) => bail!(m),
        }
    }
    LEFT.store(true, Ordering::Relaxed);
    said::clear();
    with(true, |s| *s = None);
    let _ = crate::vault::delete(RESUME_KEY);
    // The recorder lets go of the clip it was writing first.
    std::thread::sleep(Duration::from_millis(800));
    let _ = std::fs::remove_dir_all(folder());
    forget_pending();
    Ok(())
}

/// What the tester recorder is doing right now.
#[derive(Clone, Default)]
pub struct Live {
    /// The program being recorded this moment.
    pub recording: Option<String>,
    /// Why nothing is being recorded, when it isn't.
    pub why_not: Option<String>,
    /// Upload progress or why uploads wait.
    pub upload: Option<String>,
}

static LIVE: Mutex<Live> = Mutex::new(Live { recording: None, why_not: None, upload: None });

pub fn live() -> Live {
    LIVE.lock().map(|l| l.clone()).unwrap_or_default()
}

fn set_live(recording: Option<String>, why_not: Option<String>) {
    if let Ok(mut l) = LIVE.lock() {
        l.recording = recording;
        l.why_not = why_not;
    }
}

fn set_upload(s: Option<String>) {
    if let Ok(mut l) = LIVE.lock() {
        l.upload = s;
    }
}

/// A finished clip: waiting to upload, or sent (listed for a week so it can still be deleted).
#[derive(Clone)]
pub struct Pending {
    pub id: String,
    pub program: String,
    pub window: String,
    pub seconds: f64,
    pub bytes: u64,
    /// Uploaded: only its picture and description are still here.
    pub sent: bool,
}

static PENDING: Mutex<Option<(Instant, Vec<Pending>)>> = Mutex::new(None);

fn now_s() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn scan() -> Vec<Pending> {
    scan_in(&folder())
}

fn scan_in(root: &std::path::Path) -> Vec<Pending> {
    let mut out = vec![];
    let Ok(dir) = std::fs::read_dir(root) else { return out };
    for e in dir.flatten() {
        let path = e.path();
        // No meta.json yet: still being recorded or sealed. A name with a dot isn't a recording
        // (what's said waiting to go in one, said.rs).
        if !path.join("meta.json").exists() || e.file_name().to_string_lossy().contains('.') {
            continue;
        }
        // Its description (list.json; meta.json itself for clips from before locking).
        let meta: serde_json::Value = ["list.json", "meta.json"]
            .iter()
            .find_map(|f| std::fs::read_to_string(path.join(f)).ok().and_then(|t| serde_json::from_str(&t).ok()))
            .unwrap_or_default();
        // Sent: the marker says how big it was.
        let sent: Option<serde_json::Value> = std::fs::read_to_string(path.join("sent.json")).ok().and_then(|s| serde_json::from_str(&s).ok());
        let bytes = match &sent {
            Some(s) => s["bytes"].as_u64().unwrap_or(0),
            None => FILES
                .iter()
                .filter_map(|f| std::fs::metadata(path.join(f)).ok())
                .map(|m| m.len())
                .sum(),
        };
        out.push(Pending {
            id: e.file_name().to_string_lossy().to_string(),
            program: meta["program"].as_str().unwrap_or_default().to_string(),
            window: meta["window_title"].as_str().unwrap_or_default().to_string(),
            seconds: meta["seconds_recorded"].as_f64().unwrap_or(0.0),
            bytes,
            sent: sent.is_some(),
        });
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

/// Finished clips, waiting or sent, oldest first (looked up again at most every two seconds).
pub fn pending() -> Vec<Pending> {
    let mut g = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, list)) = g.as_ref() {
        if at.elapsed() < Duration::from_secs(2) {
            return list.clone();
        }
    }
    let list = scan();
    *g = Some((Instant::now(), list.clone()));
    list
}

fn forget_pending() {
    if let Ok(mut g) = PENDING.lock() {
        *g = None;
    }
}

/// A picture from about five seconds into a video.
fn picture(video: &[u8]) -> Option<image::RgbImage> {
    let mut dec = openh264::decoder::Decoder::new().ok()?;
    let mut picked: Option<image::RgbImage> = None;
    let mut n = 0;
    for nal in openh264::nal_units(video) {
        if let Ok(Some(pic)) = dec.decode(nal) {
            use openh264::formats::YUVSource;
            let (w, h) = pic.dimensions();
            let mut rgb = vec![0u8; w * h * 3];
            pic.write_rgb8(&mut rgb);
            picked = image::RgbImage::from_raw(w as u32, h as u32, rgb);
            n += 1;
            if n >= 100 {
                break;
            }
        }
    }
    picked
}

/// Deletes a clip: here, and from Projord's storage if it was sent. A clip that is uploading right
/// now is deleted on the service once its upload finishes (see upload_loop).
pub fn delete(id: &str) -> Result<()> {
    if id.is_empty() || id.contains(['/', '\\', '.']) {
        bail!("no such recording");
    }
    let dir = folder().join(id);
    if dir.join("sent.json").exists() {
        unsend(id)?;
    }
    let _ = std::fs::remove_dir_all(&dir);
    forget_pending();
    Ok(())
}

/// Deletes a sent clip from Projord's storage.
fn unsend(id: &str) -> Result<()> {
    let token = with(false, |s| s.as_ref().map(|s| s.token.clone()).unwrap_or_default());
    if token.is_empty() {
        bail!("this computer's credential store can't be read right now");
    }
    let url = format!("{SERVICE}/v1/recording/{id}");
    crate::gate::check(&url)?;
    let res = agent(60)
        .delete(url)
        .header("Authorization", format!("Bearer {token}"))
        .call()
        .map_err(|e| anyhow!("couldn't reach Projord to delete it: {e}"))?;
    answer(res).map(|_| ()).map_err(|(_, m)| anyhow!(m))
}

/// Why this computer can't join the Training Program at all, if it can't: it records on
/// Windows, macOS and Linux (os.rs says what each records).
pub fn unsupported() -> Option<&'static str> {
    (!cfg!(any(windows, unix))).then_some("Training works on Windows, macOS and Linux only.")
}

/// What a member needs to allow before the screen and keys can be recorded, said after joining:
/// macOS asks for Screen Recording and Input Monitoring (the system's own windows open for
/// them). None when nothing is missing.
pub fn permissions() -> Option<String> {
    os::ask_permissions()
}

/// Starts recording and uploading, if this copy is a tester. Safe to call more than once.
pub fn start() {
    if unsupported().is_some() || !joined() || STARTED.swap(true, Ordering::Relaxed) {
        return;
    }
    let _ = std::thread::Builder::new().name("tester-record".into()).spawn(imp::record_loop);
    let _ = std::thread::Builder::new().name("tester-upload".into()).spawn(upload_loop);
}

/// Lists the visible windows and whether each would be recorded: Panoram --tester-windows.
pub fn windows_report() -> Vec<String> {
    imp::windows_report()
}

/// Times each part of the per-picture window check, for every visible window and for the
/// field with the keyboard: Panoram --check-bench.
pub fn check_bench() -> Vec<String> {
    #[cfg(windows)]
    return imp::check_bench();
    #[cfg(not(windows))]
    vec![]
}

/// Records for secs seconds, only windows whose title contains 	itle, without joining or
/// uploading, then lists the clips made: Panoram --tester-dry <title> <secs>.
pub fn dry_run(title: &str, secs: u64) -> Vec<Pending> {
    if let Ok(mut t) = TEST_ONLY.lock() {
        *t = Some(title.to_lowercase());
    }
    let _ = std::thread::Builder::new().name("tester-record".into()).spawn(imp::record_loop);
    std::thread::sleep(Duration::from_secs(secs));
    if let Ok(mut t) = TEST_ONLY.lock() {
        *t = None;
    }
    std::thread::sleep(Duration::from_millis(1500));
    let t = Instant::now();
    while PREPARING.load(Ordering::Relaxed) > 0 && t.elapsed() < Duration::from_secs(120) {
        std::thread::sleep(Duration::from_millis(100));
    }
    forget_pending();
    pending()
}

/// Checks the whole upload path with a made-up clip (plain colored frames, nothing from the
/// screen), using this copy's membership (joining needs a spoken agreement): uploads it, then
/// deletes that one recording again. `Panoram --tester-upload-check` (Windows' command line).
#[cfg_attr(not(windows), allow(dead_code))]
pub fn upload_check() -> Result<String> {
    let token = with(false, |s| s.as_ref().map(|s| s.token.clone()).unwrap_or_default());
    if token.is_empty() {
        bail!("join the Training Program first (by voice): the check uploads as this copy's membership");
    }
    let id = "20000101-000000-upload-check".to_string();
    let dir = folder().join(&id);
    let mut clip = crate::recorder::Clip::create(&dir, WIDTH, HEIGHT, BITRATE)?;
    for i in 0..120u32 {
        let rgb: Vec<u8> = (0..WIDTH * HEIGHT).flat_map(|p| [(i * 2) as u8, (p % 256) as u8, 90]).collect();
        clip.add(&rgb, &Default::default(), None)?;
    }
    clip.finish()?;
    let meta = serde_json::json!({ "program": "upload check", "seconds_recorded": 6.0, "finished_unix": 0 });
    std::fs::write(dir.join("meta.json"), meta.to_string())?;
    prepare(&dir, meta, None, &lock::To::projord()?, &AtomicBool::new(false))?;
    let p = scan().into_iter().find(|p| p.id == id).ok_or_else(|| anyhow!("clip not found"))?;
    let up = upload(&p, &token);
    let _ = std::fs::remove_dir_all(&dir);
    let url = format!("{SERVICE}/v1/recording/{id}");
    crate::gate::check(&url)?;
    let gone = agent(60).delete(url).header("Authorization", format!("Bearer {token}")).call()?;
    let deleted = answer(gone).map_err(|(s, m)| anyhow!("delete: {s} {m}"))?;
    let kept = up.map_err(|(s, m)| anyhow!("upload: {s} {m}"))?;
    Ok(format!("uploaded {} bytes in 3 files (not kept: {kept:?}), then deleted it: {deleted}", p.bytes))
}

/// A folder- and URL-safe name: ASCII letters, digits and dashes.
fn ascii_slug(s: &str) -> String {
    let t: String = s.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let t = t.split('-').filter(|w| !w.is_empty()).collect::<Vec<_>>().join("-");
    let t: String = t.chars().take(40).collect();
    let t = t.trim_end_matches('-').to_string();
    if t.is_empty() {
        "app".into()
    } else {
        t
    }
}

/// Uploads one clip: its video, its inputs, then its description (last, so a clip on the server
/// with a meta.json is complete).
/// Returns why the service didn't keep it, if it didn't (it can't teach anything).
fn upload(p: &Pending, token: &str) -> std::result::Result<Option<String>, (u16, String)> {
    let dir = folder().join(&p.id);
    for file in FILES {
        // Clips recorded before detail squares have none, a clip without clicks or typing has no
        // keyframes, and a conversation recording (said.rs) is its meta.json alone.
        if file != "meta.json" && !dir.join(file).exists() {
            continue;
        }
        let url = format!("{SERVICE}/v1/upload/{}/{file}", p.id);
        crate::gate::check(&url).map_err(|e| (0, format!("{e}")))?;
        let data = std::fs::read(dir.join(file)).map_err(|e| (0, format!("{e}")))?;
        let res = agent(600)
            .put(url)
            .header("Authorization", format!("Bearer {token}"))
            .send(&data[..])
            .map_err(|e| (0, format!("{e}")))?;
        let body = match answer(res) {
            // A service from before keyframes doesn't take the file: the clip goes without it.
            Err((400, m)) if file == keyframes::FILE => {
                crate::logs::append("train", &format!("keyframes of {} not taken: {m}", p.id));
                continue;
            }
            r => r?,
        };
        if file == "meta.json" && body["kept"] == false {
            return Ok(Some(body["reason"].as_str().unwrap_or("not useful").to_string()));
        }
    }
    Ok(None)
}

/// Sends each finished clip as soon as it's ready (and retries failed ones every half minute).
/// Afterwards only its picture and description stay here, for a week.
fn upload_loop() {
    let mut wait = Duration::ZERO;
    loop {
        let t = Instant::now();
        while t.elapsed() < wait && !UPLOAD_NOW.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(500));
        }
        UPLOAD_NOW.store(false, Ordering::Relaxed);
        wait = Duration::from_secs(30);
        prune_sent();
        let Some((token, refused)) = with(false, |s| s.as_ref().map(|s| (s.token.clone(), s.refused.clone()))) else {
            set_upload(None);
            continue;
        };
        // Nothing goes up under terms the member hasn't agreed to; it waits here until they do.
        // Nor without the token (the credential store can't be read this session).
        // Nor while the account is set to be deleted: it waits here until the account is kept.
        if refused.is_some() || !terms_current() || token.is_empty() || account_held() {
            continue;
        }
        let due: Vec<Pending> = pending().into_iter().filter(|p| !p.sent).collect();
        if due.is_empty() {
            set_upload(None);
            continue;
        }
        for p in due {
            set_upload(Some(format!("sending {}", p.program)));
            let dir = folder().join(&p.id);
            // A clip from before locking is thinned and sealed first, like a new one.
            if !sealed(&dir) {
                let plain = std::fs::read_to_string(dir.join("meta.json")).ok().and_then(|t| serde_json::from_str(&t).ok());
                let done = match plain {
                    Some(meta) => lock::To::projord().and_then(|to| prepare(&dir, meta, None, &to, &CLOSING)),
                    None => Err(anyhow!("its description can't be read")),
                };
                forget_pending();
                if let Err(e) = done {
                    crate::logs::append("train", &format!("couldn't seal {}: {e:#}", p.id));
                    continue;
                }
            }
            let p = pending().into_iter().find(|q| q.id == p.id).unwrap_or(p);
            match upload(&p, &token) {
                Ok(kept) => {
                    forget_pending();
                    if !dir.exists() {
                        // Deleted while it was uploading: delete it from the service too.
                        if let Err(e) = unsend(&p.id) {
                            crate::logs::append("train", &format!("couldn't delete {} after its upload: {e:#}", p.id));
                        }
                        continue;
                    }
                    match kept {
                        Some(reason) => {
                            // Couldn't teach anything: the service didn't keep it.
                            let _ = std::fs::remove_dir_all(&dir);
                            crate::logs::append("train", &format!("{} wasn't kept: {reason}", p.id));
                        }
                        None => {
                            let _ = std::fs::remove_file(dir.join("video.h264"));
                            let _ = std::fs::remove_file(dir.join("detail.h264"));
                            let _ = std::fs::remove_file(dir.join(keyframes::FILE));
                            let _ = std::fs::remove_file(dir.join("frames.jsonl"));
                            let marker = serde_json::json!({ "bytes": p.bytes, "sent_unix": now_s() });
                            let _ = std::fs::write(dir.join("sent.json"), marker.to_string());
                            with(true, |s| {
                                if let Some(s) = s.as_mut() {
                                    s.sent_bytes += p.bytes;
                                    s.sent_clips += 1;
                                }
                            });
                            crate::logs::append("train", &format!("sent {} ({} bytes)", p.id, p.bytes));
                        }
                    }
                    forget_pending();
                }
                Err((status, msg)) => {
                    crate::logs::append("train", &format!("upload of {} failed: {status} {msg}", p.id));
                    match status {
                        // Not a member any more, or not accepted from where the computer is now.
                        401 | 451 => {
                            with(true, |s| {
                                if let Some(s) = s.as_mut() {
                                    s.refused = Some(msg.clone());
                                }
                            });
                        }
                        // Today's limit: try again later.
                        429 => set_upload(Some(msg)),
                        _ => set_upload(Some(format!("sending failed, trying again soon ({msg})"))),
                    }
                    break;
                }
            }
        }
        if live().upload.as_deref().is_some_and(|u| u.starts_with("sending ")) {
            set_upload(None);
        }
    }
}

/// Sent clips older than a week leave the list.
fn prune_sent() {
    for p in pending().into_iter().filter(|p| p.sent) {
        let dir = folder().join(&p.id);
        let at = std::fs::read_to_string(dir.join("sent.json"))
            .ok()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            .and_then(|v| v["sent_unix"].as_u64())
            .unwrap_or(0);
        if now_s().saturating_sub(at) > SENT_KEPT.as_secs() {
            let _ = std::fs::remove_dir_all(dir);
            forget_pending();
        }
    }
}

/// For the shared redaction step (redact.rs): every password manager's window on screen, as boxes
/// in the coordinates os.rs gives windows (pixels on Windows and Linux, points on a Mac). A few
/// milliseconds.
pub(crate) fn password_manager_boxes() -> Vec<[i32; 4]> {
    let mut out = vec![];
    for w in os::visible() {
        let exe = os::exe_path(w);
        let title = os::title(w);
        if crate::redact::password_manager(&os::stem(exe.as_deref()), &os::app_name(exe.as_deref(), &title)) {
            out.extend(os::client_rect(w).map(|r| [r.0, r.1, r.0 + r.2 as i32, r.1 + r.3 as i32]));
        }
    }
    out
}

/// For the shared redaction step: the window in front (its id, title and inside), and every
/// field in it that takes a secret or shows a card number, in the same coordinates. Reads the
/// whole window through the accessibility interface, which can take half a second.
pub(crate) fn front_secret_fields() -> Option<(String, Vec<[i32; 4]>)> {
    let front = os::front();
    let r = (front != 0).then(|| os::client_rect(front)).flatten()?;
    let title = os::title(front);
    let key = format!("{front} {title} {r:?}");
    let elements = censor::live::elements(front, os::pid(front), &title, r)?;
    let (w, h) = (r.2 as f32, r.3 as f32);
    let boxes = elements
        .into_iter()
        .filter(|e| {
            let field = matches!(e.kind, censor::Kind::Edit) && crate::redact::secret_field(&e.name, e.password);
            e.password || field || crate::redact::card_number(&e.value) || crate::redact::card_number(&e.name)
        })
        .map(|e| [r.0 + (e.rect[0] * w).floor() as i32, r.1 + (e.rect[1] * h).floor() as i32, r.0 + (e.rect[2] * w).ceil() as i32, r.1 + (e.rect[3] * h).ceil() as i32])
        .collect();
    Some((key, boxes))
}

/// The window in front's key, as [`front_secret_fields`] gives it, and its title, cheaply.
pub(crate) fn front_key() -> (String, String) {
    let front = os::front();
    let title = os::title(front);
    let r = os::client_rect(front);
    (format!("{front} {title} {:?}", r.unwrap_or_default()), title)
}

/// A private browsing window, told by its title (Edge, Firefox).
fn private_title(title: &str) -> bool {
    let t = title.to_lowercase();
    t.contains("inprivate") || t.contains("private browsing") || t.contains("incognito")
}

/// The recorder, the same on every platform: what differs (the window in front, the keyboard and
/// mouse, password fields) is in os.rs.
mod imp {
    use super::os::{self, Wid};
    use super::*;
    use crate::recorder::{change, refresh_hz, shrink, take_inputs, touched, Clip, Grabber, INPUTS_NOTE, INPUT_OWNER, MANUAL_WANTS};

    /// No input for this long and nothing moving: frames are left out.
    const IDLE_AFTER: Duration = Duration::from_secs(5);

    /// A window seen before: what it is, looked up once.
    #[derive(Clone)]
    pub struct Seen {
        stem: String,
        exe: Option<PathBuf>,
        title: String,
        program: String,
        /// A private/incognito browser window.
        private: bool,
        pid: u32,
    }

    /// The clip being recorded.
    struct Open {
        id: String,
        clip: Clip,
        hwnd: isize,
        program: String,
        exe: Option<PathBuf>,
        window_title: String,
        started: chrono::DateTime<chrono::Local>,
        opened: Instant,
        capture_size: (u32, u32),
        idle_skipped: u64,
        excluded_s: f64,
        /// Frames with keys or mouse in use, and frames whose picture changed.
        input_frames: u64,
        changing_frames: u64,
        timing: Timing,
        /// Most frames a second it's captured at: the monitor's refresh rate.
        hz: u32,
        /// While the learned model played (frames marked "autoplay": its own presses, which the
        /// trainer never learns from) and just after someone took over ("after_takeover"), and
        /// what the model had been asked to do.
        autoplay_frames: u64,
        takeover_frames: u64,
        goals: Vec<String>,
        /// Full-size pictures at clicks and typing (keyframes.rs).
        keyframes: keyframes::Writer,
        policy: keyframes::Policy,
        /// Programs started by a click or key (events.rs), and whether they were watched for the
        /// whole clip (the member agreed to the terms that list them).
        events: Vec<serde_json::Value>,
        events_watched: bool,
        /// What censoring did (censor.rs).
        censor: CensorCount,
        /// The key its checkpoints are locked with (None: no credential store, no checkpoints),
        /// and when the last one was made.
        resume: Option<[u8; 32]>,
        marked: Instant,
    }

    /// Frames censored, held back and with typing hidden, and the kinds of private windows seen.
    #[derive(Default)]
    struct CensorCount {
        masked: u64,
        held_back: u64,
        typing_hidden: u64,
        places: Vec<&'static str>,
    }

    /// Where a clip's time goes, per frame: checking the window, grabbing it, censoring it and
    /// encoding it.
    #[derive(Default)]
    struct Timing {
        frames: u64,
        streamed: u64,
        /// Frames that were a new picture (the rest repeat the last one: nothing new was shown).
        new: u64,
        check_ms: f64,
        grab_ms: f64,
        censor_ms: f64,
        encode_ms: f64,
        worst_ms: f64,
        /// The same since the last line in the log.
        since: Option<Instant>,
        since_frames: u64,
    }

    impl Timing {
        fn add(&mut self, check: f64, grab: f64, censor: f64, encode: f64, streamed: bool, new: bool) {
            self.frames += 1;
            self.new += new as u64;
            self.since_frames += 1;
            self.streamed += streamed as u64;
            self.check_ms += check;
            self.grab_ms += grab;
            self.censor_ms += censor;
            self.encode_ms += encode;
            self.worst_ms = self.worst_ms.max(check + grab + censor + encode);
        }

        fn avg(&self, total: f64) -> f64 {
            (total / self.frames.max(1) as f64 * 10.0).round() / 10.0
        }

        fn json(&self) -> serde_json::Value {
            serde_json::json!({
                "check_ms": self.avg(self.check_ms),
                "grab_ms": self.avg(self.grab_ms),
                "censor_ms": self.avg(self.censor_ms),
                "encode_ms": self.avg(self.encode_ms),
                "worst_ms": self.worst_ms.round(),
                "streamed_share": share(self.streamed, self.frames),
                "new_picture_share": share(self.new, self.frames),
            })
        }

        /// Every ten seconds, a line in the log saying how fast frames come and where time goes.
        fn report(&mut self, program: &str) {
            let since = *self.since.get_or_insert_with(Instant::now);
            let s = since.elapsed().as_secs_f64();
            if s < 10.0 {
                return;
            }
            crate::logs::append(
                "train",
                &format!("recording {program}: {:.1} frames a second; per frame {}", self.since_frames as f64 / s, self.json()),
            );
            self.since = Some(Instant::now());
            self.since_frames = 0;
        }
    }

    fn share(n: u64, of: u64) -> f64 {
        if of == 0 {
            0.0
        } else {
            (n as f64 / of as f64 * 1000.0).round() / 1000.0
        }
    }

    /// A clip's description as it stands: what close() keeps in meta.json, and each checkpoint
    /// keeps in case Panoram ends before then. `session`: the session part (session.rs).
    fn clip_meta(o: &Open, session: Option<serde_json::Value>, keys: Option<serde_json::Value>) -> serde_json::Value {
        let frames = o.clip.frames;
        let (seconds, real_fps) = (o.clip.seconds(), o.clip.real_fps());
        // Who did each step, and the requests made meanwhile (crate::actor).
        let actors = o.clip.actor_meta(o.started.timestamp_millis(), chrono::Local::now().timestamp_millis());
        let meta = serde_json::json!({
            "tester": true,
            "program": o.program,
            "program_file": o.exe.as_ref().and_then(|p| p.file_name()).map(|f| f.to_string_lossy().to_string()),
            "window_title": o.window_title,
            "started": o.started.to_rfc3339(),
            "started_unix_ms": o.started.timestamp_millis(),
            "finished_unix": now_s(),
            "seconds_recorded": seconds,
            "fps_kept": real_fps,
            "seconds_left_out": o.excluded_s.round(),
            "idle_frames_left_out": o.idle_skipped,
            // Shares of the frames kept: the service drops clips that can't teach anything.
            "quality": {
                "input_share": share(o.input_frames, frames),
                "changing_share": share(o.changing_frames, frames),
            },
            "frames": frames,
            "fps": o.hz,
            "timing": o.timing.json(),
            // Frames blacked out in part, moments left out until the window was read, frames
            // whose typing was recorded as "typed", and the private windows seen (censor.rs).
            "censored": {
                "masked_frames": o.censor.masked,
                "held_back_frames": o.censor.held_back,
                "typing_hidden_frames": o.censor.typing_hidden,
                "places": o.censor.places,
            },
            "video": { "file": "video.h264", "codec": "h264", "width": WIDTH, "height": HEIGHT },
            "detail": { "file": "detail.h264", "codec": "h264", "size": DETAIL_SIZE, "share": DETAIL_SHARE },
            "captured_size": [o.capture_size.0, o.capture_size.1],
            "inputs": INPUTS_NOTE,
            "os": std::env::consts::OS,
            "panoram_version": env!("CARGO_PKG_VERSION"),
        });
        let mut meta = meta;
        // Which session of work across programs it's part of, and the programs used since the
        // session's last kept clip (session.rs).
        if let Some(v) = session {
            meta["session"] = v;
        }
        if let (Some(m), Some(a)) = (meta.as_object_mut(), actors.as_object()) {
            m.extend(a.clone());
        }
        if let Some(k) = keys {
            meta["keyframes"] = k;
            meta["keyframes_note"] = serde_json::json!(keyframes::NOTE);
        }
        // There whenever events were watched: empty means none happened, missing means not known.
        if o.events_watched {
            meta["events"] = serde_json::json!(o.events);
            meta["events_note"] = serde_json::json!(events::NOTE);
        }
        if o.autoplay_frames + o.takeover_frames > 0 {
            meta["autoplay"] = serde_json::json!({
                "goals": o.goals,
                "frames": o.autoplay_frames,
                "after_takeover_frames": o.takeover_frames,
            });
        }
        meta
    }

    /// A checkpoint of the clip being recorded, after a frame: its files made whole on the disk
    /// up to here, and its description and key kept beside them (`resume.lock`), so a sudden
    /// end keeps the clip up to this point. Every [`CHECKPOINT`]; nothing without a key.
    fn checkpoint(o: &mut Open) {
        let Some(locked_with) = o.resume else { return };
        if o.marked.elapsed() < CHECKPOINT {
            return;
        }
        o.marked = Instant::now();
        let Some(key) = o.clip.local_key() else { return };
        let done = checkpoint_files(&mut o.clip, &o.keyframes).and_then(|(files, keys)| {
            let meta = clip_meta(o, session::for_clip_so_far(), keys);
            write_resume(&folder().join(&o.id), &locked_with, &Resume { key, meta, files })
        });
        if let Err(e) = done {
            crate::logs::append("train", &format!("checkpoint of {} failed: {e:#}", o.id));
        }
        // Today's time per program, on disk as of this checkpoint too.
        with(true, |_| {});
    }

    fn close(open: Option<Open>) {
        let Some(o) = open else { return };
        let seconds = o.clip.seconds();
        let dir = folder().join(&o.id);
        let key = o.clip.local_key();
        let mut meta = clip_meta(&o, None, None);
        let resume = o.resume;
        let Open { clip, keyframes: kf, .. } = o;
        let keys = kf.finish();
        if clip.finish().is_err() || seconds < CLIP_MIN_S {
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        if let Some(v) = session::for_clip() {
            meta["session"] = v;
        }
        if let Some(k) = keys.meta() {
            meta["keyframes"] = k;
            meta["keyframes_note"] = serde_json::json!(keyframes::NOTE);
        }
        // Thinned and sealed for Projord on its own thread; meta.json is written last.
        match key {
            Some(k) => {
                // Finished: its last checkpoint is all of it, in case Panoram ends while it's sealed.
                if let Some(locked_with) = resume {
                    let files = ["video.h264", "detail.h264", "frames.jsonl", keyframes::FILE]
                        .iter()
                        .filter_map(|f| Some((f.to_string(), std::fs::metadata(dir.join(f)).ok()?.len())))
                        .collect();
                    if let Err(e) = write_resume(&dir, &locked_with, &Resume { key: k, meta: meta.clone(), files }) {
                        crate::logs::append("train", &format!("checkpoint of {} failed: {e:#}", dir.display()));
                    }
                }
                queue_prepare(dir, meta, k)
            }
            None => {
                let _ = std::fs::remove_dir_all(&dir);
            }
        }
        // Today's time for this program is kept on disk at the end of each clip.
        with(true, |_| {});
        forget_pending();
    }

    /// Tells what a window is and whether it may be recorded.
    pub struct Watch {
        /// Password fields and private windows (os.rs).
        guard: os::Guard,
        own_pid: u32,
        seen: HashMap<isize, Seen>,
        /// The last check's window: (program, file name, title), when there was one, and whether
        /// nothing said may be kept while it's in front (said.rs): a password field or manager, a
        /// sign-in prompt, a private window, a blocked program or a test run.
        pub last: Option<(String, String, String)>,
        pub never: bool,
    }

    impl Watch {
        pub fn new() -> Watch {
            Watch { guard: os::Guard::new(), own_pid: std::process::id(), seen: HashMap::new(), last: None, never: false }
        }

        /// The window, if it may be recorded; else why not. `in_front`: also check the field
        /// that has the keyboard (only the window in front has one).
        pub fn check(&mut self, w: Wid, in_front: bool) -> std::result::Result<Seen, String> {
            self.last = None;
            self.never = false;
            let r = self.check_window(w, in_front);
            // Refusals for these windows: everything but Panoram in front and today's limit.
            self.never = r.is_err() && self.last.is_some() && !matches!(&r, Err(why) if why.starts_with("today's "));
            r
        }

        fn check_window(&mut self, w: Wid, in_front: bool) -> std::result::Result<Seen, String> {
            if w == 0 {
                return Err("nothing is in front".into());
            }
            let key = w;
            let pid = os::pid(w);
            if pid == self.own_pid {
                return Err("Panoram is in front".into());
            }
            let t = os::title(w);
            if self.seen.get(&key).is_none_or(|s| s.title != t) {
                let exe = os::exe_path(w);
                let stem = os::stem(exe.as_deref());
                // Whether a browser window is private doesn't change, so it's looked up once.
                let private = match self.seen.get(&key) {
                    Some(s) => s.private,
                    None => self.guard.private(w, pid, &stem),
                };
                let program = os::app_name(exe.as_deref(), &t);
                self.seen.insert(key, Seen { stem, exe, title: t, program, private, pid });
            }
            let s = self.seen[&key].clone();
            self.last = Some((s.program.clone(), s.stem.clone(), s.title.clone()));
            if let Some(f) = test_only() {
                if !s.title.to_lowercase().contains(&f) {
                    return Err("not the test window".into());
                }
            }
            if crate::redact::password_manager(&s.stem, &s.program) {
                return Err("a password manager is in front".into());
            }
            if os::SECURITY.contains(&s.stem.as_str()) {
                return Err(os::SECURITY_PROMPT.into());
            }
            if s.private || private_title(&s.title) {
                return Err("a private browsing window is in front".into());
            }
            if blocked().iter().any(|b| b.eq_ignore_ascii_case(&s.program) || b.eq_ignore_ascii_case(&s.stem)) {
                return Err(format!("you blocked {}", s.program));
            }
            if in_front {
                match self.guard.password(w, pid) {
                    Some(false) => {}
                    Some(true) => return Err("a password field is selected".into()),
                    // Not known yet for this window: nothing until it is.
                    None => return Err("checking whether a password field is selected".into()),
                }
            }
            let done = with(false, |st| st.as_ref().and_then(|st| st.seconds.get(&s.program).copied()).unwrap_or(0.0));
            if done >= PER_PROGRAM_DAY_S {
                return Err(format!("today's {} hours of {} are recorded", PER_PROGRAM_DAY_S / 3600.0, s.program));
            }
            Ok(s)
        }
    }

    /// Every visible window, and whether it would be recorded (for checking the rules).
    pub fn windows_report() -> Vec<String> {
        let fg = os::front();
        let mut watch = Watch::new();
        watch.guard.start();
        os::visible()
            .into_iter()
            .map(|w| {
                let verdict = match watch.check(w, w == fg) {
                    Ok(s) => format!("RECORD  {} [{}]", s.program, s.stem),
                    Err(why) => format!("skip    ({why})"),
                };
                let t: String = os::title(w).chars().take(60).collect();
                format!("{verdict}  \u{2014} {t}")
            })
            .collect()
    }

    #[cfg(windows)]
    pub fn check_bench() -> Vec<String> {
        use crate::recorder::{app_name, client_rect, exe_path, title};
        use os::{chromium_private, classic_password_focused, password_focused, watch_focus};
        use windows_sys::Win32::Foundation::HWND;
        fn ms<R>(n: u32, mut f: impl FnMut() -> R) -> f64 {
            let t = Instant::now();
            for _ in 0..n {
                std::hint::black_box(f());
            }
            t.elapsed().as_secs_f64() * 1000.0 / n as f64
        }
        let hwnds = os::visible();
        let uia = uiautomation::UIAutomation::new().ok();
        let mut out = vec![];
        if let Some(u) = uia.as_ref() {
            out.push(format!("uia focused+is_password: {:.2} ms", ms(50, || password_focused(u))));
        }
        watch_focus();
        std::thread::sleep(Duration::from_millis(200));
        let mut watch = Watch::new();
        for h in hwnds {
            let hwnd = h as HWND;
            let t: String = title(hwnd).chars().take(40).collect();
            let stem = exe_path(hwnd).and_then(|p| p.file_stem().map(|s| s.to_string_lossy().to_lowercase())).unwrap_or_default();
            let private = uia.as_ref().map(|u| ms(3, || chromium_private(u, h, &stem))).unwrap_or(0.0);
            out.push(format!(
                "title {:.3}  exe {:.3}  classic_pw {:.3}  private {:.2}  check {:.3} ms  \u{2014} {t}",
                ms(50, || title(hwnd)),
                ms(20, || exe_path(hwnd)),
                ms(50, || classic_password_focused(hwnd)),
                private,
                ms(50, || watch.check(h, true).is_ok()),
            ));
            // What censoring would read in it, and how long that takes (censor.rs).
            if let Some(rect) = client_rect(hwnd) {
                let full_title = title(hwnd);
                let program = app_name(exe_path(hwnd).as_deref(), &full_title);
                out.push(format!("    censor {}", censor::live::bench(h, &full_title, rect, &stem, &program)));
            }
        }
        out
    }

    pub fn record_loop() {
        os::dpi_aware();
        recover_unfinished();
        events::start();
        let mut watch = Watch::new();
        watch.guard.start();
        // While nothing is being recorded, the window in front is checked this often.
        let looking = Duration::from_millis(25);
        let mut input: Option<(os::Input, std::sync::MutexGuard<'static, ()>)> = None;
        let mut open: Option<Open> = None;
        let mut hz = 60;
        let mut grab = Grabber::at(hz);
        let mut hotkey_was = false;
        // When the last turn of the loop started, and how long ago that was (the time it stands for).
        let mut last = Instant::now();
        let mut last_input = Instant::now();
        let mut last_kept: Vec<u8> = vec![];
        // The last full-size picture that passed the checks, and when (ms on the clip's clock):
        // a keyframe shows it, the screen just before the event.
        let mut shown: Option<(std::sync::Arc<image::RgbaImage>, u64)> = None;
        // Reads the window in front for what to black out (censor.rs), on its own thread.
        let reader = censor::live::Censor::start();
        // The last picture as grabbed, before censoring, and when it last changed.
        let mut last_raw: Vec<u8> = vec![];
        let mut changed_at = Instant::now();
        // The last mask applied and the small picture it made, reused while nothing changes.
        let mut censored: Option<(censor::Mask, Vec<u8>)> = None;

        loop {
            if SHUTDOWN.load(Ordering::Relaxed) {
                close(open.take());
                said::flush(true);
                SHUT_DONE.store(true, Ordering::Relaxed);
                return;
            }
            // Not a tester any more (left), or a recording you started needs the keyboard and mouse.
            if !active() || MANUAL_WANTS.load(Ordering::Relaxed) || !lock::ready() {
                match open.take() {
                    // Left: what was being recorded is deleted, not kept.
                    Some(o) if LEFT.load(Ordering::Relaxed) => {
                        let id = o.id.clone();
                        drop(o);
                        let _ = std::fs::remove_dir_all(folder().join(id));
                    }
                    o => close(o),
                }
                input = None;
                session::end();
                said::set_front(said::Front::Never);
                if LEFT.load(Ordering::Relaxed) {
                    said::clear();
                }
                let why = if !lock::ready() {
                    "this copy of Panoram can't lock recordings yet"
                } else if active() {
                    "your own recording is running"
                } else if joined() {
                    "the new terms haven't been accepted"
                } else {
                    "not a tester"
                };
                set_live(None, Some(why.to_string()));
                std::thread::sleep(Duration::from_millis(300));
                last = Instant::now();
                continue;
            }
            if input.is_none() {
                let Ok(guard) = INPUT_OWNER.try_lock() else {
                    std::thread::sleep(Duration::from_millis(300));
                    continue;
                };
                match os::Input::start() {
                    Ok(raw) => input = Some((raw, guard)),
                    Err(e) => {
                        set_live(None, Some(format!("can't watch the keyboard and mouse: {e}")));
                        std::thread::sleep(Duration::from_secs(5));
                        continue;
                    }
                }
            }

            // Recording: the next new picture, but no sooner than the monitor shows one and no
            // later than FLOOR. Otherwise: a look at what's in front every `looking`.
            let soonest = if open.is_some() { Duration::from_secs_f64(1.0 / hz as f64) } else { looking };
            if last.elapsed() < soonest {
                std::thread::sleep(soonest - last.elapsed());
            }
            if open.is_some() {
                // Without a stream (copied pictures) this returns at once: a copy every turn.
                grab.wait(FLOOR.saturating_sub(last.elapsed()));
            }
            let step = last.elapsed().min(FLOOR * 10);
            last = Instant::now();

            let mut inputs = take_inputs();
            // Ctrl+Alt+P (Control+Option+P on a Mac) pauses and resumes.
            let hotkey = os::pause_keys(&inputs);
            if hotkey && !hotkey_was {
                set_paused(!paused());
            }
            hotkey_was = hotkey;

            let fg = os::front();
            let key = fg;
            let sleeping = asleep() && test_only().is_none();
            let held = account_held();
            let paused_now = (paused() || sleeping || held) && test_only().is_none();
            if paused_now && open.is_some() {
                // Pausing finishes the clip, so it shows up right away to look at or delete.
                close(open.take());
            }
            if paused_now {
                session::end();
                said::set_front(said::Front::Paused);
            }
            said::tick(paused_now);
            let t_check = Instant::now();
            let s = match if paused_now { Err(if held && !paused() { "paused while the Projord account is set to be deleted".to_string() } else if sleeping && !paused() { "paused while Panoram is asleep or off".to_string() } else { format!("paused ({}, or ask Pano to go on)", os::PAUSE_KEYS) }) } else { watch.check(fg, true) } {
                Ok(s) => s,
                Err(why) => {
                    shown = None;
                    if !paused_now {
                        session::see(None);
                    }
                    if let Some(o) = open.as_mut() {
                        o.clip.gap();
                        o.policy.gap();
                        o.excluded_s += step.as_secs_f64();
                    }
                    if !paused_now {
                        said::set_front(match &watch.last {
                            _ if watch.never => said::Front::Never,
                            // Today's limit for this program: what's said is still kept.
                            Some((program, stem, title)) => said::Front::Program {
                                program: program.clone(),
                                clip: None,
                                place: censor::place_of_program(stem, program).or_else(|| censor::place_of_title(title)).map(censor::Place::name),
                            },
                            // Panoram in front, or nothing.
                            None => said::Front::Panoram,
                        });
                    }
                    set_live(None, Some(why));
                    continue;
                }
            };
            session::see(Some(&s.program));
            // A different window or program (a browser tab), or a long clip: start a new one.
            if open.as_ref().is_some_and(|o| o.hwnd != key || o.program != s.program || o.opened.elapsed() > CLIP_MAX) {
                close(open.take());
                shown = None;
            }
            let check_ms = t_check.elapsed().as_secs_f64() * 1000.0;
            // Where the screen can't be recorded (Wayland, or a Mac that hasn't allowed it yet),
            // what's said is still kept under the program's name, with the same rules.
            let Some(rect) = os::screen_why_not().map_or_else(|| os::client_rect(fg), |why| {
                said::set_front(said::Front::Program {
                    program: s.program.clone(),
                    clip: None,
                    place: censor::place_of_program(&s.stem, &s.program).or_else(|| censor::place_of_title(&s.title)).map(censor::Place::name),
                });
                if let Some(o) = open.as_mut() {
                    o.clip.gap();
                }
                set_live(None, Some(why));
                None
            }) else {
                continue;
            };
            if open.is_none() {
                // As often as this window's monitor shows a new picture.
                hz = refresh_hz(rect).min(MAX_CAPTURE_FPS);
                grab.set_fps(hz);
            }
            let t_grab = Instant::now();
            let pointer = os::cursor_in(rect);
            let Some((rgb, (square, square_at), size)) = grab.grab_detail(rect, WIDTH, HEIGHT, pointer.unwrap_or([0.5, 0.5]), DETAIL_SHARE, DETAIL_SIZE)
            else {
                continue;
            };
            let grab_ms = t_grab.elapsed().as_secs_f64() * 1000.0;

            // What's private is blacked out of the full-size picture before anything is kept, and
            // the small picture and close-up are made again from it (censor.rs). A mail, chat or bank
            // window that hasn't been read since it last changed isn't recorded at all.
            let t_censor = Instant::now();
            if rgb != last_raw || inputs.key_presses() > 0 || !inputs.clicked().is_empty() || inputs.wheel() != 0 {
                changed_at = t_grab;
                last_raw.clone_from(&rgb);
            }
            let front = censor::Front {
                hwnd: key,
                pid: s.pid,
                title: &s.title,
                rect,
                hint: censor::place_of_program(&s.stem, &s.program).or_else(|| censor::place_of_title(&s.title)),
                browser: censor::is_browser(&s.stem),
                changed_at,
            };
            let (mask, hide_typing, place, host) = match reader.decide(&front) {
                censor::Decision::Record { mask, hide_typing, place, host } => {
                    // A program in front: what's said goes with its name (no words in a mail,
                    // messaging or money window).
                    said::set_front(said::Front::Program {
                        program: s.program.clone(),
                        clip: open.as_ref().map(|o| o.id.clone()),
                        place: place.or(front.hint).map(censor::Place::name),
                    });
                    (mask, hide_typing, place, host)
                }
                censor::Decision::Wait(why) => {
                    said::set_front(said::Front::Program {
                        program: s.program.clone(),
                        clip: None,
                        place: Some(front.hint.map(censor::Place::name).unwrap_or("private")),
                    });
                    shown = None;
                    if let Some(o) = open.as_mut() {
                        o.clip.gap();
                        o.policy.gap();
                        o.excluded_s += step.as_secs_f64();
                        o.censor.held_back += 1;
                    }
                    set_live(None, Some(why.to_string()));
                    continue;
                }
            };
            let masked = mask.is_some();
            let (rgb, square, square_at) = match mask {
                None => {
                    censored = None;
                    (rgb, square, square_at)
                }
                Some(m) => {
                    // A picture already blacked out with this mask needn't be again.
                    if grab.fresh() || censored.as_ref().is_none_or(|(last, _)| *last != m) {
                        let Some(img) = grab.edit_full(|img| {
                            let (w, h) = img.dimensions();
                            censor::apply(img, w, h, 4, &m);
                        }) else {
                            continue;
                        };
                        censored = Some((m, shrink(img, WIDTH, HEIGHT)));
                    }
                    let (Some(img), Some((_, small))) = (grab.full(), censored.as_ref()) else { continue };
                    let (sq, at) = crate::recorder::square(img, pointer.unwrap_or([0.5, 0.5]), DETAIL_SHARE, DETAIL_SIZE);
                    (small.clone(), sq, at)
                }
            };
            if hide_typing {
                inputs.hide_typing();
            }
            let censor_ms = t_censor.elapsed().as_secs_f64() * 1000.0;

            let active = touched(&inputs);
            if active {
                last_input = Instant::now();
            }
            let moved = change(&rgb, &last_kept) >= 1.5;
            if !active && last_input.elapsed() > IDLE_AFTER && !moved {
                if let Some(o) = open.as_mut() {
                    o.clip.gap();
                    o.idle_skipped += 1;
                    // Left out of the video only for being still: the picture passed the checks.
                    shown = grab.full_shared().map(|f| (f, o.clip.now_ms()));
                }
                set_live(None, Some("idle".into()));
                continue;
            }
            if open.is_none() {
                // A picture from before this clip never shows in its keyframes.
                shown = None;
                let started = chrono::Local::now();
                let id = format!("{}-{}", started.format("%Y%m%d-%H%M%S"), ascii_slug(&s.program));
                // The bitrate grows with the frame rate (it's sent at about 20 a second), so
                // thinning starts from pictures as good as it sends.
                let dir = folder().join(&id);
                let k = hz as f64 / 20.0;
                let (video_bps, detail_bps) = ((BITRATE as f64 * k) as u32, (DETAIL_BITRATE as f64 * k) as u32);
                // Locked as it's written, with a key held only in memory until it's sealed.
                let made = lock::new_key().and_then(|k| Clip::create_to(&dir, WIDTH, HEIGHT, video_bps, hz as f64, lock::To::Local(k)));
                match made.and_then(|c| c.with_detail(&dir, DETAIL_SIZE, detail_bps)) {
                    Ok(clip) => {
                        // Locked with the clip's key, like its other files.
                        let keyframes = keyframes::Writer::new(&dir, clip.local_key());
                        open = Some(Open {
                            id,
                            clip,
                            hwnd: key,
                            program: s.program.clone(),
                            exe: s.exe.clone(),
                            // On a mail, chat or bank page, only the kind of page and its site.
                            window_title: censor::title_for_record(&s.title, place, host.as_deref()),
                            started,
                            opened: Instant::now(),
                            capture_size: size,
                            idle_skipped: 0,
                            excluded_s: 0.0,
                            input_frames: 0,
                            changing_frames: 0,
                            timing: Timing::default(),
                            hz,
                            autoplay_frames: 0,
                            takeover_frames: 0,
                            goals: Vec::new(),
                            keyframes,
                            policy: keyframes::Policy::default(),
                            events: vec![],
                            events_watched: events_agreed(),
                            censor: CensorCount::default(),
                            resume: resume_key(),
                            marked: Instant::now(),
                        });
                    }
                    Err(e) => {
                        set_live(None, Some(format!("can't record: {e}")));
                        std::thread::sleep(Duration::from_secs(5));
                        continue;
                    }
                }
            }
            let Some(o) = open.as_mut() else { continue };
            o.capture_size = size;
            o.censor.masked += masked as u64;
            o.censor.typing_hidden += (hide_typing && inputs.key_presses() > 0) as u64;
            if let Some(p) = place.map(censor::Place::name).filter(|p| !o.censor.places.contains(p)) {
                o.censor.places.push(p);
            }
            let t_encode = Instant::now();
            let auto = crate::skill::playing();
            let goal = match &auto {
                Some(g) => {
                    o.clip.marks.push("autoplay");
                    o.autoplay_frames += 1;
                    Some(g.clone())
                }
                None => crate::skill::taken_over(TAKEOVER_WINDOW).inspect(|_| {
                    o.clip.marks.push("after_takeover");
                    o.takeover_frames += 1;
                }),
            };
            if let Some(g) = goal.filter(|g| !o.goals.contains(g)) {
                o.goals.push(g);
            }
            let clicked = inputs.clicked();
            let keyframe = o.policy.decide(o.clip.now_ms(), !clicked.is_empty(), inputs.key_presses(), inputs.wheel() != 0);
            if let Err(e) = o.clip.add_with(&rgb, Some((&square, square_at)), &inputs, pointer) {
                crate::logs::append("train", &format!("recording failed: {e:#}"));
                let id = o.id.clone();
                open = None;
                let _ = std::fs::remove_dir_all(folder().join(id));
                continue;
            }
            let line_t = o.clip.last_line_t;
            // A click or key: a program starting just after came from it (events.rs).
            if !clicked.is_empty() || inputs.key_presses() > 0 {
                events::input(events::Input {
                    at: Instant::now(),
                    actors: inputs.step_actors(crate::actor::current()),
                    careful: place.is_some(),
                    clip: o.id.clone(),
                    program: o.program.clone(),
                });
            }
            for f in events::take() {
                if o.events_watched && o.events.len() < events::MAX_PER_CLIP {
                    let ago = f.at.elapsed().as_millis() as i64;
                    let mut e = f.event;
                    e["t"] = serde_json::json!(o.clip.now_ms() as i64 - ago);
                    e["unix_ms"] = serde_json::json!(chrono::Local::now().timestamp_millis() - ago);
                    o.events.push(e);
                }
            }
            let now_full = grab.full_shared();
            if let Some(kind) = keyframe {
                // Training can't use steps by models whose makers don't allow it: no keyframe.
                let who = inputs.step_actors(crate::actor::current());
                let picture = if kind.after() { None } else { shown.clone() };
                let picture = picture.or_else(|| now_full.clone().map(|f| (f, line_t)));
                if let Some((img, shown_t)) = picture.filter(|_| !who.iter().any(|a| crate::actor::restricted(a))) {
                    let mut entry = serde_json::json!({
                        "t": line_t,
                        "shown_t": shown_t,
                        "picture": if shown_t < line_t { "before" } else { "after" },
                        "kind": kind.name(),
                        "cursor": pointer,
                        "at": pointer.map(|p| [(p[0] * img.width() as f64).round(), (p[1] * img.height() as f64).round()]),
                    });
                    if kind == keyframes::Kind::Click {
                        entry["buttons"] = serde_json::json!(clicked);
                    }
                    if let [one] = who.as_slice() {
                        entry["actor"] = serde_json::json!(one);
                    } else {
                        entry["actor"] = serde_json::json!("mixed");
                        entry["actors"] = serde_json::json!(who);
                    }
                    if let Some(t) = crate::actor::running_task() {
                        entry["task"] = serde_json::json!(t);
                    }
                    o.keyframes.add(img, entry);
                }
            }
            shown = now_full.map(|f| (f, line_t));
            o.timing.add(check_ms, grab_ms, censor_ms, t_encode.elapsed().as_secs_f64() * 1000.0, grab.streaming(), grab.fresh());
            o.timing.report(&o.program);
            // Pano's own presses (its learned model's, or an AI's) aren't someone using the program.
            let persons = inputs.step_actors(crate::actor::current()) == [crate::actor::PERSON];
            o.input_frames += (active && auto.is_none() && persons) as u64;
            o.changing_frames += moved as u64;
            last_kept = rgb;
            let program = o.program.clone();
            with(false, |st| {
                if let Some(st) = st.as_mut() {
                    *st.seconds.entry(program.clone()).or_insert(0.0) += step.as_secs_f64();
                }
            });
            checkpoint(o);
            set_live(Some(program), None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up clip for the sudden-end tests: plain changing pictures, no screen or inputs.
    struct Fake {
        dir: PathBuf,
        key: [u8; 32],
        clip: crate::recorder::Clip,
        kf: keyframes::Writer,
    }

    impl Fake {
        fn new(dir: PathBuf) -> Fake {
            let key = lock::new_key().unwrap();
            let clip = crate::recorder::Clip::create_to(&dir, WIDTH, HEIGHT, BITRATE, 20.0, lock::To::Local(key))
                .and_then(|c| c.with_detail(&dir, DETAIL_SIZE, DETAIL_BITRATE))
                .unwrap();
            let kf = keyframes::Writer::new(&dir, Some(key));
            Fake { dir, key, clip, kf }
        }

        fn frame(&mut self) {
            let i = self.clip.frames as u32;
            let rgb: Vec<u8> = (0..WIDTH * HEIGHT).flat_map(|p| [(i * 3) as u8, (p % 251) as u8, (p / 256 + i) as u8]).collect();
            let sq: Vec<u8> = (0..DETAIL_SIZE * DETAIL_SIZE).flat_map(|p| [(p % 7) as u8 * 30, (i * 5) as u8, 60]).collect();
            self.clip.add_with(&rgb, Some((&sq, [0.5, 0.5])), &Default::default(), None).unwrap();
            if i == 5 {
                self.kf.add(std::sync::Arc::new(image::RgbaImage::from_pixel(64, 48, image::Rgba([i as u8, 90, 200, 255]))), serde_json::json!({ "t": i, "kind": "click" }));
            }
        }

        /// A checkpoint, as the recorder makes one every CHECKPOINT.
        fn checkpoint(&mut self, with: &[u8; 32]) {
            let (files, keys) = checkpoint_files(&mut self.clip, &self.kf).unwrap();
            let mut meta = serde_json::json!({
                "tester": true, "program": "Notepad", "window_title": "notes.txt - Notepad", "started": "2026-12-23T12:00:00-05:00",
                "seconds_recorded": self.clip.seconds(), "frames": self.clip.frames, "fps": 20,
            });
            if let Some(k) = keys {
                meta["keyframes"] = k;
            }
            write_resume(&self.dir, with, &Resume { key: self.key, meta, files }).unwrap();
        }
    }

    /// Pictures in a video, as thinning counts them.
    fn pictures(video: &[u8]) -> usize {
        let mut dec = openh264::decoder::Decoder::new().unwrap();
        let mut n = 0;
        for nal in openh264::nal_units(video) {
            if let Ok(Some(_)) = dec.decode(nal) {
                n += 1;
            }
        }
        n
    }

    /// Frame lines in frames.jsonl (gaps aren't frames).
    fn rows(lines: &[u8]) -> usize {
        String::from_utf8_lossy(lines).lines().filter(|l| !l.trim().is_empty() && !l.contains("\"gap\":true")).count()
    }

    /// A recovered clip: its video, close-ups and inputs pair frame for frame, as many as its
    /// description says; its keyframes are those its description lists.
    fn assert_whole(dir: &std::path::Path, meta: &serde_json::Value, key: &[u8; 32]) -> usize {
        let frames = meta["frames"].as_u64().unwrap() as usize;
        assert_eq!(meta["recovered"], true);
        assert_eq!(pictures(&lock::read_file(&dir.join("video.h264"), Some(key)).unwrap()), frames, "video");
        assert_eq!(pictures(&lock::read_file(&dir.join("detail.h264"), Some(key)).unwrap()), frames, "close-ups");
        assert_eq!(rows(&lock::read_file(&dir.join("frames.jsonl"), Some(key)).unwrap()), frames, "inputs");
        match meta.get("keyframes") {
            Some(k) => assert_eq!(lock::read_file(&dir.join(keyframes::FILE), Some(key)).unwrap().len() as u64, k["bytes"].as_u64().unwrap()),
            None => assert!(!dir.join(keyframes::FILE).exists()),
        }
        frames
    }

    /// Panoram ended suddenly mid-clip: the clip is cut back to its last checkpoint, whole, then
    /// sealed and listed to send. Clips that can't be cut so are removed; one whose sealed files
    /// were all written is finished.
    #[test]
    fn a_clip_cut_short_is_kept_to_its_checkpoint() {
        let root = crate::user_dirs::fresh("tester-recover");
        let with = lock::new_key().unwrap();
        let mut f = Fake::new(root.join("20261223-120000-notepad"));
        for i in 1..=47 {
            f.frame();
            if i % 20 == 0 {
                f.checkpoint(&with);
                // The keyframes' own checkpoint is made on their thread, between pictures.
                std::thread::sleep(Duration::from_millis(700));
            }
        }
        let Fake { dir, key, clip, kf } = f;
        // Ended here: what was written after the checkpoint is on the disk in part, unfinished.
        drop(clip);
        drop(kf);
        // Others: no checkpoint, a checkpoint whose files are shorter, a checkpoint locked with
        // another computer's key, sealed files all written, a finished clip, what's said waiting.
        let none = root.join("20261223-110000-paint");
        std::fs::create_dir_all(&none).unwrap();
        std::fs::write(none.join("video.h264"), b"x").unwrap();
        let mut short = Fake::new(root.join("20261223-110500-word"));
        short.frame();
        short.checkpoint(&with);
        let short_dir = short.dir.clone();
        drop(short);
        std::fs::write(short_dir.join("frames.jsonl"), b"").unwrap();
        let mut other = Fake::new(root.join("20261223-111000-excel"));
        other.frame();
        other.checkpoint(&lock::new_key().unwrap());
        let other_dir = other.dir.clone();
        drop(other);
        let sealing = root.join("20261223-111500-mail");
        std::fs::create_dir_all(&sealing).unwrap();
        std::fs::write(sealing.join("video.thin.h264"), b"sealed").unwrap();
        std::fs::write(sealing.join("meta.thin.json"), b"sealed").unwrap();
        std::fs::write(sealing.join(RESUME), b"old").unwrap();
        let done = root.join("20261223-100000-chrome");
        std::fs::create_dir_all(&done).unwrap();
        std::fs::write(done.join("meta.json"), b"{}").unwrap();
        std::fs::write(done.join(RESUME), b"old").unwrap();
        std::fs::create_dir_all(root.join(said::STAGED)).unwrap();

        let jobs = recover_in(&root, Some(&with));
        assert_eq!(jobs.len(), 1, "{:?}", jobs.iter().map(|j| j.0.clone()).collect::<Vec<_>>());
        let (d, meta, k) = &jobs[0];
        assert_eq!((d, k), (&dir, &key));
        assert_eq!(assert_whole(d, meta, k), 40, "cut to the last checkpoint");
        assert_eq!(meta["keyframes"]["count"], 1, "the keyframe from before the checkpoint");
        for gone in [&none, &short_dir, &other_dir] {
            assert!(!gone.exists(), "{} kept", gone.display());
        }
        assert!(sealing.join("meta.json").exists() && sealing.join("video.h264").exists() && !sealing.join(RESUME).exists());
        assert!(done.join("meta.json").exists() && !done.join(RESUME).exists());
        assert!(root.join(said::STAGED).exists(), "what's said is left to said.rs");

        // Sealed as any clip is (to a key of the test's own here), then listed to send.
        let out = lock::new_key().unwrap();
        prepare(d, meta.clone(), Some(k), &lock::To::Local(out), &AtomicBool::new(false)).unwrap();
        let sealed: serde_json::Value = serde_json::from_slice(&lock::read_file(&d.join("meta.json"), Some(&out)).unwrap()).unwrap();
        assert_eq!(sealed["recovered"], true);
        let kept = pictures(&lock::read_file(&d.join("video.h264"), Some(&out)).unwrap());
        assert_eq!(rows(&lock::read_file(&d.join("frames.jsonl"), Some(&out)).unwrap()), kept, "still paired after thinning");
        assert!(!d.join(RESUME).exists(), "the checkpoint goes once it's sealed");
        let listed = scan_in(&root);
        assert!(listed.iter().any(|p| p.id == "20261223-120000-notepad" && !p.sent && p.program == "Notepad"));
        assert!(listed.iter().all(|p| !p.id.contains('.')), "what's said waiting isn't a recording");
    }

    /// The real thing: a separate process records a clip with checkpoints and keeps two sentences
    /// (one still settling), and is killed mid-clip as `taskkill /F` does. The next start keeps
    /// the clip cut to its last checkpoint and both sentences as a conversation recording, sealed
    /// for Projord, and lists both to send.
    #[test]
    fn killed_mid_clip_and_mid_sentence() {
        use base64::Engine;
        use std::io::{BufRead, Read};
        let b64 = base64::engine::general_purpose::STANDARD;
        let root = crate::user_dirs::fresh("tester-killed");
        let with = lock::new_key().unwrap();
        let (private, public) = lock::tests::recipient();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["tester::tests::killed_child", "--exact", "--ignored", "--nocapture", "--test-threads=1"])
            .env("PANORAM_KILL_DIR", &root)
            .env("PANORAM_KILL_WITH", b64.encode(with))
            .env("PANORAM_KILL_PUB", b64.encode(public))
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let mut out = std::io::BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        // The test harness has written "test ... " on the same line before it.
        while out.read_line(&mut line).unwrap() > 0 && !line.trim_end().ends_with("READY") {
            line.clear();
        }
        assert!(line.trim_end().ends_with("READY"), "the recording process didn't start");
        // Mid-clip: frames go on past the last checkpoint, then it's killed.
        std::thread::sleep(Duration::from_millis(400));
        child.kill().unwrap();
        let status = child.wait().unwrap();
        assert!(!status.success(), "it was killed, not closed");

        let jobs = recover_in(&root, Some(&with));
        assert_eq!(jobs.len(), 1);
        let (d, meta, k) = &jobs[0];
        let frames = assert_whole(d, meta, k);
        assert!(frames >= 40 && frames % 20 == 0, "cut to a checkpoint: {frames} frames");
        let id = said::testing::recover(&root).expect("the sentences were kept");
        let conv = root.join(&id);
        assert!(lock::sealed_for_projord(&conv.join("meta.json")));
        let mut said_meta = vec![];
        lock::Opener::new(lock::Unlock::Private(private, public), std::fs::File::open(conv.join("meta.json")).unwrap())
            .unwrap()
            .read_to_end(&mut said_meta)
            .unwrap();
        let said_meta: serde_json::Value = serde_json::from_slice(&said_meta).unwrap();
        let said = said_meta["said"].as_array().unwrap();
        assert_eq!(said.len(), 2);
        assert_eq!((said[0]["text"].as_str(), said[0]["reply"].as_str()), (Some("open the downloads folder"), Some("Opened it.")));
        // Still settling when killed: kept as far as it was known.
        assert_eq!((said[1]["text"].as_str(), said[1]["replied"].as_bool(), said[1].get("outcome")), (Some("what's the weather"), Some(false), None));

        prepare(d, meta.clone(), Some(k), &lock::To::projord().unwrap(), &AtomicBool::new(false)).unwrap();
        assert!(sealed(d));
        let listed = scan_in(&root);
        let ids: Vec<(&str, bool)> = listed.iter().map(|p| (p.id.as_str(), p.sent)).collect();
        assert_eq!(listed.len(), 2, "{ids:?}");
        assert!(listed.iter().all(|p| !p.sent), "both wait to be sent: {ids:?}");
        println!("kept after the kill: {frames} frames; {ids:?}");
    }

    /// The process `killed_mid_clip_and_mid_sentence` kills (runs only when it starts it).
    #[test]
    #[ignore]
    fn killed_child() {
        use base64::Engine;
        use std::io::Write;
        let Ok(root) = std::env::var("PANORAM_KILL_DIR") else { return };
        let b64 = base64::engine::general_purpose::STANDARD;
        let key32 = |v: &str| -> [u8; 32] { b64.decode(std::env::var(v).unwrap()).unwrap().try_into().unwrap() };
        let (with, public) = (key32("PANORAM_KILL_WITH"), key32("PANORAM_KILL_PUB"));
        let root = PathBuf::from(root);
        let mut f = Fake::new(root.join("20261223-120000-notepad"));
        let a = said::testing::keep("open the downloads folder", "command");
        said::reply(Some(a), "Opened it.", Some("pano:local:open-model-4b"));
        said::testing::keep("what's the weather", "question");
        said::testing::stage_to(&root, &lock::To::Key("t9".into(), public));
        loop {
            f.frame();
            if f.clip.frames % 20 == 0 {
                f.checkpoint(&with);
                if f.clip.frames == 40 {
                    println!("READY");
                    let _ = std::io::stdout().flush();
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn token_kept_in_the_credential_store() {
        crate::vault::store::set_available(true);
        let mut s = State { tester: "t".into(), token: "secret-token".into(), ..Default::default() };
        let file = for_file(&mut s);
        assert!(file.token.is_empty() && file.token_stored, "the file keeps no token");
        assert_eq!(s.token, "secret-token", "memory keeps it");
        assert_eq!(crate::vault::store::peek(TOKEN_ENTRY).as_deref(), Some("secret-token"));
        let text = serde_json::to_string(&file).unwrap();
        assert!(!text.contains("secret-token"));

        // The next session reads it back from the store.
        crate::vault::reset_session();
        let mut read: State = serde_json::from_str(&text).unwrap();
        fill_token(&mut read);
        assert_eq!(read.token, "secret-token");
    }

    #[test]
    fn token_stays_in_the_file_without_a_store() {
        crate::vault::store::set_available(false);
        let mut s = State { token: "secret-token".into(), ..Default::default() };
        let file = for_file(&mut s);
        assert_eq!(file.token, "secret-token");
        assert!(!file.token_stored);
        crate::vault::store::set_available(true);
    }

    /// The owner's membership, Dec 23, 2026: the token gone from the store, tester.json kept.
    /// Not joined here, the loss is told apart, and joining again as the same member keeps what
    /// the copy had.
    #[test]
    fn a_lost_token_joins_again_as_the_same_member() {
        crate::vault::store::set_available(true);
        let kept = State { tester: "m1".into(), token: String::new(), token_stored: false, joined: "2026-12-21".into(), terms: 5, blocked: vec!["Discord".into()], ..Default::default() };
        let again = joined_state(Some(kept.clone()), "m1".into(), "m1.sig".into());
        assert_eq!((again.joined.as_str(), again.blocked.clone(), again.token.as_str()), ("2026-12-21", vec!["Discord".to_string()], "m1.sig"));
        let other = joined_state(Some(kept), "m2".into(), "m2.sig".into());
        assert!(other.blocked.is_empty() && other.joined != "2026-12-21");
        // Tests never read or write the real tester.json.
        assert!(state_path().starts_with(crate::user_dirs::test_root()));
    }

    #[test]
    fn store_away_keeps_the_membership() {
        crate::vault::store::set_available(true);
        let mut s = State { token: "secret-token".into(), ..Default::default() };
        let text = serde_json::to_string(&for_file(&mut s)).unwrap();
        // Unreachable next session: still joined, no token.
        crate::vault::store::set_available(false);
        let mut read: State = serde_json::from_str(&text).unwrap();
        fill_token(&mut read);
        assert!(read.token.is_empty() && read.token_stored);
        // Entry deleted outside Panoram: the membership is gone.
        crate::vault::store::set_available(true);
        crate::vault::delete(TOKEN_ENTRY).unwrap();
        crate::vault::reset_session();
        let mut read: State = serde_json::from_str(&text).unwrap();
        fill_token(&mut read);
        assert!(read.token.is_empty() && !read.token_stored);
    }

    /// Records the primary monitor for a few seconds the way the Training Program does (a new
    /// picture when the screen shows one, at most its refresh rate, at least every FLOOR) and
    /// prints the frame rate it got, then what a frame costs when taken as fast as possible.
    /// `cargo test --release capture_follows_the_screen -- --ignored --nocapture`
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn capture_follows_the_screen() {
        use crate::recorder::{refresh_hz, Clip, Grabber};
        let m = xcap::Monitor::from_point(0, 0).unwrap();
        let rect = (m.x().unwrap(), m.y().unwrap(), m.width().unwrap(), m.height().unwrap());
        let hz = refresh_hz(rect).min(MAX_CAPTURE_FPS);
        let dir = std::env::temp_dir().join(format!("panoram-capture-test-{}", std::process::id()));
        let mut clip = Clip::create_at(&dir, WIDTH, HEIGHT, BITRATE * hz / 20, hz as f64).unwrap().with_detail(&dir, DETAIL_SIZE, DETAIL_BITRATE * hz / 20).unwrap();
        let mut g = Grabber::at(hz);
        let inputs = Default::default();
        let mut run = |seconds: f64, paced: bool| {
            let (started, mut last) = (Instant::now(), Instant::now());
            let (mut frames, mut new, mut work) = (0u32, 0u32, 0.0f64);
            while started.elapsed().as_secs_f64() < seconds {
                if paced {
                    let soonest = Duration::from_secs_f64(1.0 / hz as f64);
                    if last.elapsed() < soonest {
                        std::thread::sleep(soonest - last.elapsed());
                    }
                    g.wait(FLOOR.saturating_sub(last.elapsed()));
                }
                last = Instant::now();
                let Some((rgb, (sq, at), _)) = g.grab_detail(rect, WIDTH, HEIGHT, [0.5, 0.5], DETAIL_SHARE, DETAIL_SIZE) else { continue };
                clip.add_with(&rgb, Some((&sq, at)), &inputs, None).unwrap();
                work += last.elapsed().as_secs_f64() * 1000.0;
                frames += 1;
                new += g.fresh() as u32;
            }
            (frames as f64 / seconds, new as f64 / frames.max(1) as f64, work / frames.max(1) as f64)
        };
        let _ = run(1.0, true); // the stream starts
        let (fps, new, ms) = run(4.0, true);
        drop(run);
        // What a frame costs when every one is a new picture (a moving game): shrinking it,
        // cutting its square and encoding both, on full-screen pictures that all differ.
        let pictures: Vec<image::RgbaImage> = (0..8u32)
            .map(|k| image::RgbaImage::from_fn(rect.2, rect.3, |x, y| image::Rgba([((x + k * 37) % 256) as u8, ((y * 3 + k * 11) % 256) as u8, ((x ^ y) % 256) as u8, 255])))
            .collect();
        let t = Instant::now();
        let n = 240;
        for i in 0..n {
            let img = &pictures[i % pictures.len()];
            let rgb = crate::recorder::shrink(img, WIDTH, HEIGHT);
            let (sq, at) = crate::recorder::square(img, [0.3 + (i % 7) as f64 * 0.05, 0.5], DETAIL_SHARE, DETAIL_SIZE);
            clip.add_with(&rgb, Some((&sq, at)), &inputs, None).unwrap();
        }
        let fast_ms = t.elapsed().as_secs_f64() * 1000.0 / n as f64;
        let fast = 1000.0 / fast_ms;
        println!("monitor {}x{} at {hz} Hz, streamed: {}", rect.2, rect.3, g.streaming());
        println!("as a recording: {fps:.1} frames a second, {:.0}% new pictures, {ms:.1} ms of work a frame", new * 100.0);
        println!("as fast as possible: {fast:.1} frames a second, {fast_ms:.1} ms a frame");
        drop(clip);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(fps > 0.0);
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("panoram-seal-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Everything in the folder: no file holds any of `secrets`, no `.thin.` or `.part` file is
    /// left, and every file sent is sealed for Projord.
    fn nothing_readable(dir: &std::path::Path, secrets: &[&str]) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            assert!(!name.contains(".thin.") && !name.ends_with(".part"), "{name} left behind");
            let bytes = std::fs::read(e.path()).unwrap();
            for s in secrets {
                assert!(!bytes.windows(s.len()).any(|w| w == s.as_bytes()), "{s} readable in {name}");
            }
        }
        for f in FILES {
            if dir.join(f).exists() {
                assert!(lock::sealed_for_projord(&dir.join(f)), "{f} isn't sealed");
            }
        }
        assert!(sealed(dir));
    }

    fn meta() -> serde_json::Value {
        serde_json::json!({ "program": "Notes", "window_title": "Shopping list", "started": "2026-12-21T12:00:00-06:00",
            "seconds_recorded": 30.0, "fps": 40.0, "frames": 3, "secret_field": "SECRET-META" })
    }

    /// A clip locked with its key in memory, and one from before locking in the open: both end up
    /// sealed for Projord with nothing readable left but the listing.
    #[test]
    fn prepare_leaves_nothing_readable() {
        let (_, public) = lock::tests::recipient();
        let to = lock::To::Key("t9".into(), public);
        let lines = "{\"t\":0,\"keys\":[\"SECRET-KEYS\"]}\n{\"t\":25}\n{\"t\":50}\n";
        let video = b"\0\0\0\x01SECRET-PIXELS-not-really-h264".repeat(500);

        // Locked as recorded.
        let dir = temp("locked");
        let key = lock::new_key().unwrap();
        let local = lock::To::Local(key);
        lock::write_file(&dir.join("video.h264"), &local, &video).unwrap();
        lock::write_file(&dir.join("detail.h264"), &local, &video).unwrap();
        lock::write_file(&dir.join("frames.jsonl"), &local, lines.as_bytes()).unwrap();
        lock::write_file(&dir.join(keyframes::FILE), &local, b"SECRET-KEYFRAME").unwrap();
        nothing_readable_before(&dir);
        prepare(&dir, meta(), Some(&key), &to, &AtomicBool::new(false)).unwrap();
        nothing_readable(&dir, &["SECRET-KEYS", "SECRET-PIXELS", "SECRET-META", "SECRET-KEYFRAME"]);
        assert!(dir.join(keyframes::FILE).exists(), "the keyframes are sent too");
        let listing: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("list.json")).unwrap()).unwrap();
        assert_eq!(listing["program"], "Notes");
        assert!(listing.get("secret_field").is_none());

        // From before locking: open files, sealed and the open ones overwritten.
        let old = temp("old");
        std::fs::write(old.join("video.h264"), &video).unwrap();
        std::fs::write(old.join("frames.jsonl"), lines).unwrap();
        std::fs::write(old.join(keyframes::FILE), "SECRET-KEYFRAME").unwrap();
        std::fs::write(old.join("meta.json"), meta().to_string()).unwrap();
        prepare(&old, meta(), None, &to, &AtomicBool::new(true)).unwrap();
        nothing_readable(&old, &["SECRET-KEYS", "SECRET-PIXELS", "SECRET-META", "SECRET-KEYFRAME"]);
        assert!(!old.join("detail.h264").exists());

        // The wrong key: nothing is sealed, and the caller deletes the clip.
        let wrong = temp("wrong");
        lock::write_file(&wrong.join("video.h264"), &local, &video).unwrap();
        lock::write_file(&wrong.join("frames.jsonl"), &local, lines.as_bytes()).unwrap();
        assert!(prepare(&wrong, meta(), Some(&lock::new_key().unwrap()), &to, &AtomicBool::new(true)).is_err());
        assert!(!wrong.join("meta.json").exists(), "not ready to send");
        for d in [dir, old, wrong] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    /// While recording, the files are already locked: nothing in them reads as what was recorded.
    fn nothing_readable_before(dir: &std::path::Path) {
        for f in ["video.h264", "detail.h264", "frames.jsonl"] {
            let bytes = std::fs::read(dir.join(f)).unwrap();
            assert!(lock::is_locked(&bytes));
            assert!(!bytes.windows(11).any(|w| w == b"SECRET-KEYS" || w == b"SECRET-PIXE"), "{f}");
        }
    }

    /// A real clip, recorded locked, then thinned and sealed: meta.json (opened with the test's
    /// private key, as Projord's service would) says it was thinned.
    #[test]
    fn real_clip_thinned_and_sealed() {
        let (private, public) = lock::tests::recipient();
        let dir = temp("real");
        let key = lock::new_key().unwrap();
        let mut clip = crate::recorder::Clip::create_to(&dir, 256, 144, 320_000, 40.0, lock::To::Local(key)).unwrap().with_detail(&dir, 128, 160_000).unwrap();
        for i in 0..200u32 {
            let rgb: Vec<u8> = (0..256 * 144u32).flat_map(|p| [((p % 256 + i * 3) % 256) as u8, ((p / 256 + i) % 256) as u8, (i % 256) as u8]).collect();
            let sq: Vec<u8> = (0..128 * 128u32).flat_map(|p| [(p % 128) as u8, (i % 256) as u8, 200]).collect();
            clip.add_with(&rgb, Some((&sq, [0.5, 0.5])), &Default::default(), None).unwrap();
        }
        assert_eq!(clip.local_key(), Some(key));
        clip.finish().unwrap();
        nothing_readable_before_real(&dir);
        let meta = serde_json::json!({ "program": "Test", "seconds_recorded": 5.0, "fps": 40.0, "frames": 200 });
        prepare(&dir, meta, Some(&key), &lock::To::Key("t9".into(), public), &AtomicBool::new(false)).unwrap();
        nothing_readable(&dir, &["\"keys\""]);
        assert!(dir.join("thumb.jpg").exists(), "its picture was made before sealing");
        let mut opened = String::new();
        use std::io::Read;
        lock::Opener::new(lock::Unlock::Private(private, public), std::fs::File::open(dir.join("meta.json")).unwrap())
            .unwrap()
            .read_to_string(&mut opened)
            .unwrap();
        let m: serde_json::Value = serde_json::from_str(&opened).unwrap();
        assert_eq!(m["thinned"]["captured_frames"], 200, "{m}");
        assert!(m["frames"].as_u64().unwrap() > 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn nothing_readable_before_real(dir: &std::path::Path) {
        for f in ["video.h264", "detail.h264", "frames.jsonl"] {
            let bytes = std::fs::read(dir.join(f)).unwrap();
            assert!(lock::is_locked(&bytes), "{f} written in the open");
            assert!(!bytes.windows(4).any(|w| w == b"\"dx\""), "{f}");
        }
    }

    #[test]
    fn names_are_safe() {
        assert_eq!(ascii_slug("Microsoft Excel"), "microsoft-excel");
        assert_eq!(ascii_slug("Café ☕ Game"), "caf-game");
        assert_eq!(ascii_slug("—"), "app");
        assert!(ascii_slug(&"a".repeat(100)).len() <= 40);
    }

    #[test]
    fn private_windows() {
        assert!(private_title("New InPrivate tab - [InPrivate] - Microsoft Edge"));
        assert!(private_title("Mozilla Firefox Private Browsing"));
        assert!(!private_title("Privacy settings - Google Chrome"));
    }
}
