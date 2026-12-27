//! What the recorder is doing, the clips waiting on this computer, and sending them.

use super::*;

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

pub(super) static LIVE: Mutex<Live> = Mutex::new(Live { recording: None, why_not: None, upload: None });

pub fn live() -> Live {
    LIVE.lock().map(|l| l.clone()).unwrap_or_default()
}

/// The last reason for not recording that went to the log, so each is logged once when it starts.
static LOGGED_WHY: Mutex<Option<String>> = Mutex::new(None);

pub(super) fn set_live(recording: Option<String>, why_not: Option<String>) {
    log_why(why_not.as_deref(), recording.is_some());
    if let Ok(mut l) = LIVE.lock() {
        l.recording = recording;
        l.why_not = why_not;
    }
}

/// Writes why recording stopped to the log when the reason changes. Recording again clears it, so
/// the next stop is logged too; except after "idle", which comes and goes with every still moment and
/// doesn't end a clip, so it's logged once until another reason comes.
fn log_why(why: Option<&str>, recording: bool) {
    let Ok(mut last) = LOGGED_WHY.lock() else { return };
    match why {
        Some(w) if last.as_deref() != Some(w) => {
            crate::logs::append("train", &format!("not recording: {w}"));
            *last = Some(w.to_string());
        }
        None if recording && last.as_deref().is_some_and(|w| w != IDLE_WHY) => *last = None,
        _ => {}
    }
}

/// The reason shown while nobody touches anything (record.rs).
pub(super) const IDLE_WHY: &str = "idle";

pub(super) fn set_upload(s: Option<String>) {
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

pub(super) static PENDING: Mutex<Option<(Instant, Vec<Pending>)>> = Mutex::new(None);

pub(super) fn now_s() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub(super) fn scan() -> Vec<Pending> {
    scan_in(&folder())
}

pub(super) fn scan_in(root: &std::path::Path) -> Vec<Pending> {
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

pub(super) fn forget_pending() {
    if let Ok(mut g) = PENDING.lock() {
        *g = None;
    }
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
pub(super) fn unsend(id: &str) -> Result<()> {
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
    let _ = std::thread::Builder::new().name("tester-record".into()).spawn(record::record_loop);
    let _ = std::thread::Builder::new().name("tester-upload".into()).spawn(upload_loop);
}

/// Lists the visible windows and whether each would be recorded: Panoram --tester-windows.
pub fn windows_report() -> Vec<String> {
    record::windows_report()
}

/// Times each part of the per-picture window check, for every visible window and for the
/// field with the keyboard: Panoram --check-bench.
pub fn check_bench() -> Vec<String> {
    #[cfg(windows)]
    return record::check_bench();
    #[cfg(not(windows))]
    vec![]
}

/// Records for secs seconds, only windows whose title contains 	itle, without joining or
/// uploading, then lists the clips made: Panoram --tester-dry <title> <secs>.
pub fn dry_run(title: &str, secs: u64) -> Vec<Pending> {
    if let Ok(mut t) = TEST_ONLY.lock() {
        *t = Some(title.to_lowercase());
    }
    let _ = std::thread::Builder::new().name("tester-record".into()).spawn(record::record_loop);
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
    let mut clip = crate::recorder::Clip::create(&dir, WIDTH, HEIGHT, VIDEO_QUALITY)?;
    for i in 0..120u32 {
        let rgb: Vec<u8> = (0..WIDTH * HEIGHT).flat_map(|p| [(i * 2) as u8, (p % 256) as u8, 90]).collect();
        clip.add(&rgb, &Default::default(), None)?;
    }
    clip.finish()?;
    let meta = serde_json::json!({ "program": "upload check", "seconds_recorded": 6.0, "finished_unix": 0 });
    std::fs::write(dir.join("meta.json"), meta.to_string())?;
    prepare(&dir, meta, None, &lock::To::projord()?)?;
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
pub(super) fn ascii_slug(s: &str) -> String {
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
pub(super) fn upload(p: &Pending, token: &str) -> std::result::Result<Option<String>, (u16, String)> {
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

/// Sends each finished clip as soon as it's ready (UPLOAD_NOW: a clip sealed, sentences kept,
/// the terms agreed to), and retries failed ones every half minute. Afterwards only its picture
/// and description stay here, for a week.
pub(super) fn upload_loop() {
    loop {
        let seen = UPLOAD_NOW.seen();
        let wait = upload_round();
        UPLOAD_NOW.wait_timeout(seen, wait);
    }
}

/// How long [`upload_loop`] waits for UPLOAD_NOW before trying again: after a failure or while
/// something holds uploads back, the retry time; with nothing to send, long enough only to
/// prune sent clips in time.
const RETRY: Duration = Duration::from_secs(30);
const IDLE: Duration = Duration::from_secs(30 * 60);

/// Sends what's due, once. Returns how long to wait before the next round.
fn upload_round() -> Duration {
    prune_sent();
    let Some((token, refused)) = with(false, |s| s.as_ref().map(|s| (s.token.clone(), s.refused.clone()))) else {
        set_upload(None);
        return IDLE;
    };
    // Nothing goes up under terms the member hasn't agreed to; it waits here until they do.
    // Nor without the token (the credential store can't be read this session).
    // Nor while the account is set to be deleted: it waits here until the account is kept.
    if refused.is_some() || !terms_current() || token.is_empty() || account_held() {
        return RETRY;
    }
    // Nor before Projord has confirmed the app's own agreement, which every request to Projord
    // waits for (gate.rs): its confirmation wakes this (agreement.rs `set_confirmed`). Uploads
    // were tried, and refused by the gate, every 30 seconds for 8 hours (Dec 22, 2026).
    if !crate::agreement::confirmed() {
        set_upload(None);
        return IDLE;
    }
    let due: Vec<Pending> = pending().into_iter().filter(|p| !p.sent).collect();
    if due.is_empty() {
        set_upload(None);
        return IDLE;
    }
    for p in due {
        set_upload(Some(format!("sending {}", p.program)));
        let dir = folder().join(&p.id);
        // A clip from before locking is sealed first, like a new one.
        if !sealed(&dir) {
            let plain = std::fs::read_to_string(dir.join("meta.json")).ok().and_then(|t| serde_json::from_str(&t).ok());
            let done = match plain {
                Some(meta) => lock::To::projord().and_then(|to| prepare(&dir, meta, None, &to)),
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
                        for f in FILES.into_iter().filter(|f| *f != "meta.json") {
                            let _ = std::fs::remove_file(dir.join(f));
                        }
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
    RETRY
}

/// Sent clips older than a week leave the list.
pub(super) fn prune_sent() {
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
