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
//! From Training Terms version [`TURN_CLIPS_TERMS`], short sound clips at the pauses in what a
//! member says to Pano go too, each with whether they carried on or had finished, in "pause clips"
//! recordings of their own (turn_clips.rs), with this computer's pause counts (turn_wait.rs).
//!
//! A clip is thinned as it's recorded (thin.rs) and its files are locked as they're written, with a
//! key held only in memory. When the clip ends, every file is sealed for Projord (lock.rs): from then on nothing on this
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
use crate::recorder::{Quality, DETAIL_FILE, VIDEO_FILE};

pub(crate) mod censor;
mod events;
mod keyframes;
pub(crate) mod os;
mod procs;
pub mod said;
mod session;
pub mod turn_clips;
pub(crate) mod thin;
mod member;
mod record;
mod upload;
pub use member::*;
pub use upload::*;

#[cfg(not(feature = "local-servers"))]
pub const SERVICE: &str = "https://panoram-tester.jmiller-08c.workers.dev";
#[cfg(feature = "local-servers")]
pub const SERVICE: &str = crate::local_servers::TESTER_URL;
/// [`TERMS_VERSION`] as a literal, so the page address can carry it.
macro_rules! training_terms_version {
    () => {
        9
    };
}
/// Bump when the tester terms change: testers who joined earlier are asked again. Raise it in
/// `training_terms_version!` above.
pub const TERMS_VERSION: u32 = training_terms_version!();
/// This version's own page (see [`crate::config::legal_page`]).
pub const TERMS_URL: &str = crate::config::legal_page!("training-terms", training_terms_version!());
pub const WIDTH: u32 = 256;
pub const HEIGHT: u32 = 144;
/// How a clip's video is encoded: at the same quality as the 160 kb/s H.264 it replaced, or better,
/// in the same size or smaller (docs/optimization-plan.md, section 2). The cap counts 20 frames
/// a second, so a busy moment that keeps every frame may take more a second.
const VIDEO_QUALITY: Quality = Quality { crf: 40, max_kbps: 128 };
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
/// The squares' video, likewise against the 80 kb/s H.264 it replaced: they're under half the pixels.
const DETAIL_QUALITY: Quality = Quality { crf: 37, max_kbps: 64 };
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
    /// Pause clips kept today (turn_clips.rs).
    #[serde(default)]
    pause_clips: u32,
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
static UPLOAD_NOW: crate::waits::Signal = crate::waits::Signal::new();

/// Projord confirmed the app's agreement (agreement.rs): clips held back for it go up now.
pub fn agreement_confirmed() {
    UPLOAD_NOW.notify();
}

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
    // Clips still being sealed are done in a moment: their key is in memory only, so one not
    // sealed before Panoram closes is lost.
    while PREPARING.load(Ordering::Relaxed) > 0 && t.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Clips finished and waiting to be sealed, or being sealed.
static PREPARING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// A finished clip, its description and the key its files are locked with, to be sealed.
type Job = (PathBuf, serde_json::Value, [u8; 32]);

/// Hands a finished clip to the one thread that seals clips, one at a time.
fn queue_prepare(dir: PathBuf, meta: serde_json::Value, key: [u8; 32]) {
    static TX: Mutex<Option<crossbeam_channel::Sender<Job>>> = Mutex::new(None);
    let mut g = TX.lock().unwrap_or_else(|e| e.into_inner());
    let tx = g.get_or_insert_with(|| {
        let (tx, rx) = crossbeam_channel::unbounded::<Job>();
        let _ = std::thread::Builder::new().name("tester-seal".into()).spawn(move || {
            for (dir, meta, mut key) in rx {
                let id = dir.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
                let done = lock::To::projord().and_then(|to| prepare(&dir, meta, Some(&key), &to));
                key.fill(0);
                if let Err(e) = done {
                    crate::logs::append("train", &format!("couldn't seal {id}, so it's deleted: {e:#}"));
                    let _ = std::fs::remove_dir_all(&dir);
                }
                PREPARING.fetch_sub(1, Ordering::Relaxed);
                forget_pending();
                UPLOAD_NOW.notify();
            }
        });
        tx
    });
    PREPARING.fetch_add(1, Ordering::Relaxed);
    if tx.send((dir, meta, key)).is_err() {
        PREPARING.fetch_sub(1, Ordering::Relaxed);
    }
}

/// The names a clip's videos have had: AV1 now, H.264 in clips recorded before it. A clip has
/// one set; the files it doesn't have are skipped.
const VIDEOS: [&str; 4] = [VIDEO_FILE, DETAIL_FILE, "video.h264", "detail.h264"];

/// The files sent for a clip, in the order they're sent (meta.json last); ones a clip doesn't
/// have are skipped.
const FILES: [&str; 8] = [VIDEO_FILE, DETAIL_FILE, "video.h264", "detail.h264", keyframes::FILE, "frames.jsonl", turn_clips::FILE, "meta.json"];

/// Turns a finished clip into what's sent: every file sealed as `to` says (Projord's key),
/// meta.json last, then its description kept here. A clip is thinned as it's recorded, so its
/// files are sealed as they are. `key` opens the clip's files; None for a clip from before
/// locking, whose open files are overwritten once their sealed copies are in.
fn prepare(dir: &std::path::Path, meta: serde_json::Value, key: Option<&[u8; 32]>, to: &lock::To) -> Result<()> {
    if dir.join("meta.thin.json").exists() {
        return thin::finish(dir);
    }
    write_listing(dir, &meta);
    for f in VIDEOS.into_iter().chain(["frames.jsonl"]) {
        let from = dir.join(f);
        if from.exists() {
            let mut out = lock::FileOut::create(&dir.join(f.replace('.', ".thin.")), to)?;
            std::io::copy(&mut lock::open_file(&from, key)?, &mut out)?;
            out.finish()?;
        }
    }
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
    if !files.iter().any(|(f, _)| f == VIDEO_FILE || f == "video.h264") {
        bail!("its checkpoint has no video");
    }
    if !files.iter().any(|(f, _)| f == "frames.jsonl") {
        bail!("its checkpoint has no frames.jsonl");
    }
    for f in VIDEOS.into_iter().chain(["frames.jsonl", keyframes::FILE]) {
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
            let clip = crate::recorder::Clip::create_to(&dir, WIDTH, HEIGHT, VIDEO_QUALITY, lock::To::Local(key))
                .and_then(|c| c.with_detail(&dir, DETAIL_SIZE, DETAIL_QUALITY))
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

        /// A checkpoint, as the recorder makes one every CHECKPOINT. The frames it holds.
        fn checkpoint(&mut self, with: &[u8; 32]) -> u64 {
            let (files, keys) = checkpoint_files(&mut self.clip, &self.kf).unwrap();
            let mut meta = serde_json::json!({
                "tester": true, "program": "Notepad", "window_title": "notes.txt - Notepad", "started": "2026-12-23T12:00:00-05:00",
                "seconds_recorded": self.clip.seconds(), "frames": self.clip.written, "fps": 20,
            });
            if let Some(k) = keys {
                meta["keyframes"] = k;
            }
            write_resume(&self.dir, with, &Resume { key: self.key, meta, files }).unwrap();
            self.clip.written
        }
    }

    /// Pictures in a video: its whole packets.
    fn pictures(video: &[u8]) -> usize {
        panoram_av1::ivf::packets(video).map(|p| p.len()).unwrap_or(0)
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
        assert_eq!(pictures(&lock::read_file(&dir.join(VIDEO_FILE), Some(key)).unwrap()), frames, "video");
        assert_eq!(pictures(&lock::read_file(&dir.join(DETAIL_FILE), Some(key)).unwrap()), frames, "close-ups");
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
        let mut held = 0;
        for i in 1..=127 {
            f.frame();
            if i % 50 == 0 {
                // Encoding runs on its own threads: a moment for it to catch up, as between real
                // frames.
                std::thread::sleep(Duration::from_millis(300));
                held = f.checkpoint(&with);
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
        std::fs::write(none.join(VIDEO_FILE), b"x").unwrap();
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
        std::fs::write(sealing.join("video.thin.ivf"), b"sealed").unwrap();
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
        // Frames still in the encoder at a checkpoint aren't in it yet: it holds up to about 40
        // pictures before their packets come out.
        assert!(held > 50 && held <= 100, "{held}");
        assert_eq!(assert_whole(d, meta, k), held as usize, "cut to the last checkpoint");
        assert_eq!(meta["keyframes"]["count"], 1, "the keyframe from before the checkpoint");
        for gone in [&none, &short_dir, &other_dir] {
            assert!(!gone.exists(), "{} kept", gone.display());
        }
        assert!(sealing.join("meta.json").exists() && sealing.join(VIDEO_FILE).exists() && !sealing.join(RESUME).exists());
        assert!(done.join("meta.json").exists() && !done.join(RESUME).exists());
        assert!(root.join(said::STAGED).exists(), "what's said is left to said.rs");

        // Sealed as any clip is (to a key of the test's own here), then listed to send.
        let out = lock::new_key().unwrap();
        prepare(d, meta.clone(), Some(k), &lock::To::Local(out)).unwrap();
        let sealed: serde_json::Value = serde_json::from_slice(&lock::read_file(&d.join("meta.json"), Some(&out)).unwrap()).unwrap();
        assert_eq!(sealed["recovered"], true);
        let kept = pictures(&lock::read_file(&d.join(VIDEO_FILE), Some(&out)).unwrap());
        assert_eq!(rows(&lock::read_file(&d.join("frames.jsonl"), Some(&out)).unwrap()), kept, "still paired after sealing");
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
        let mut child = crate::child::command(std::env::current_exe().unwrap())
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
        assert!(frames > 20, "cut to a checkpoint: {frames} frames");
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

        prepare(d, meta.clone(), Some(k), &lock::To::projord().unwrap()).unwrap();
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
        said::reply(Some(a), "Opened it.", Some("pano:local:open-4b"));
        said::testing::keep("what's the weather", "question");
        said::testing::stage_to(&root, &lock::To::Key("t9".into(), public));
        loop {
            f.frame();
            if f.clip.frames % 20 == 0 {
                f.checkpoint(&with);
                if f.clip.frames == 100 {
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
        let mut clip = Clip::create(&dir, WIDTH, HEIGHT, VIDEO_QUALITY).unwrap().with_detail(&dir, DETAIL_SIZE, DETAIL_QUALITY).unwrap().thinned();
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
        let video = b"DKIF SECRET-PIXELS-not-really-av1".repeat(500);

        // Locked as recorded.
        let dir = temp("locked");
        let key = lock::new_key().unwrap();
        let local = lock::To::Local(key);
        lock::write_file(&dir.join(VIDEO_FILE), &local, &video).unwrap();
        lock::write_file(&dir.join(DETAIL_FILE), &local, &video).unwrap();
        lock::write_file(&dir.join("frames.jsonl"), &local, lines.as_bytes()).unwrap();
        lock::write_file(&dir.join(keyframes::FILE), &local, b"SECRET-KEYFRAME").unwrap();
        nothing_readable_before(&dir);
        prepare(&dir, meta(), Some(&key), &to).unwrap();
        nothing_readable(&dir, &["SECRET-KEYS", "SECRET-PIXELS", "SECRET-META", "SECRET-KEYFRAME"]);
        assert!(dir.join(keyframes::FILE).exists(), "the keyframes are sent too");
        let listing: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("list.json")).unwrap()).unwrap();
        assert_eq!(listing["program"], "Notes");
        assert!(listing.get("secret_field").is_none());

        // From before locking (and before AV1): open files, sealed and the open ones overwritten.
        let old = temp("old");
        std::fs::write(old.join("video.h264"), &video).unwrap();
        std::fs::write(old.join("frames.jsonl"), lines).unwrap();
        std::fs::write(old.join(keyframes::FILE), "SECRET-KEYFRAME").unwrap();
        std::fs::write(old.join("meta.json"), meta().to_string()).unwrap();
        prepare(&old, meta(), None, &to).unwrap();
        nothing_readable(&old, &["SECRET-KEYS", "SECRET-PIXELS", "SECRET-META", "SECRET-KEYFRAME"]);
        assert!(old.join("video.h264").exists() && !old.join("detail.h264").exists() && !old.join(VIDEO_FILE).exists());

        // The wrong key: nothing is sealed, and the caller deletes the clip.
        let wrong = temp("wrong");
        lock::write_file(&wrong.join(VIDEO_FILE), &local, &video).unwrap();
        lock::write_file(&wrong.join("frames.jsonl"), &local, lines.as_bytes()).unwrap();
        assert!(prepare(&wrong, meta(), Some(&lock::new_key().unwrap()), &to).is_err());
        assert!(!wrong.join("meta.json").exists(), "not ready to send");
        for d in [dir, old, wrong] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    /// While recording, the files are already locked: nothing in them reads as what was recorded.
    fn nothing_readable_before(dir: &std::path::Path) {
        for f in [VIDEO_FILE, DETAIL_FILE, "frames.jsonl"] {
            let bytes = std::fs::read(dir.join(f)).unwrap();
            assert!(lock::is_locked(&bytes));
            assert!(!bytes.windows(11).any(|w| w == b"SECRET-KEYS" || w == b"SECRET-PIXE"), "{f}");
        }
    }

    /// A real clip, recorded locked and thinned as it's recorded, then sealed: opened with the
    /// test's private key, as Projord's service would, its video, squares and lines still pair
    /// frame for frame, and meta.json says it was thinned.
    #[test]
    fn real_clip_thinned_and_sealed() {
        let (private, public) = lock::tests::recipient();
        let dir = temp("real");
        let key = lock::new_key().unwrap();
        let mut clip = crate::recorder::Clip::create_to(&dir, WIDTH, HEIGHT, VIDEO_QUALITY, lock::To::Local(key))
            .and_then(|c| c.with_detail(&dir, DETAIL_SIZE, DETAIL_QUALITY))
            .unwrap()
            .thinned()
            .with_thumb(dir.join("thumb.jpg"));
        for i in 0..200u32 {
            clip.clock = Some(i as u64 * 25);
            let rgb: Vec<u8> = (0..WIDTH * HEIGHT).flat_map(|p| [((p % 256 + i * 3) % 256) as u8, ((p / 256 + i) % 256) as u8, (i % 256) as u8]).collect();
            let sq: Vec<u8> = (0..DETAIL_SIZE * DETAIL_SIZE).flat_map(|p| [(p % 128) as u8, (i % 256) as u8, 200]).collect();
            clip.add_with(&rgb, Some((&sq, [0.5, 0.5])), &Default::default(), None).unwrap();
        }
        assert_eq!(clip.local_key(), Some(key));
        clip.flush().unwrap();
        let (captured, busy) = clip.thin_counts().unwrap();
        let frames = clip.written;
        clip.finish().unwrap();
        nothing_readable_before_real(&dir);
        // Video, squares and lines pair frame for frame (sealing copies them as they are).
        let mine = |f: &str| lock::read_file(&dir.join(f), Some(&key)).unwrap();
        assert_eq!(pictures(&mine(VIDEO_FILE)) as u64, frames, "video");
        assert_eq!(pictures(&mine(DETAIL_FILE)) as u64, frames, "squares");
        assert_eq!(rows(&mine("frames.jsonl")) as u64, frames, "lines");
        let meta = serde_json::json!({ "program": "Test", "seconds_recorded": 5.0, "fps": 40, "frames": frames,
            "thinned": { "captured_frames": captured, "captured_fps": 40, "busy_frames": busy } });
        prepare(&dir, meta, Some(&key), &lock::To::Key("t9".into(), public)).unwrap();
        nothing_readable(&dir, &["\"keys\""]);
        assert!(dir.join("thumb.jpg").exists(), "its picture was made while recording");
        let mut opened = vec![];
        use std::io::Read;
        lock::Opener::new(lock::Unlock::Private(private, public), std::fs::File::open(dir.join("meta.json")).unwrap()).unwrap().read_to_end(&mut opened).unwrap();
        let m: serde_json::Value = serde_json::from_slice(&opened).unwrap();
        assert_eq!(m["thinned"]["captured_frames"], 200, "{m}");
        assert!(frames > 80 && frames < 150, "calm: about half kept, {frames}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn nothing_readable_before_real(dir: &std::path::Path) {
        for f in [VIDEO_FILE, DETAIL_FILE, "frames.jsonl"] {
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
