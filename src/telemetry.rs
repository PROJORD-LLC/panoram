//! Opt-in usage data: what was said, how it was routed, and how each command turned out, sent to
//! PROJORD's Supabase so we can see where commands fail or frustrate people. Off unless the user
//! ticks "Share usage data" in the window. Never sends screenshots, audio or API keys.
//!
//! Rows go to `public.panoram_events` through Supabase's REST API with the project's publishable
//! key. The table is insert-only for that key: nothing sent can be read back through it.

use crate::config::RunSettings;
use crossbeam_channel::{Receiver, Sender};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// Panoram's own Supabase project, `panoram` in Projord's paid org (schema: supabase/migrations).
/// Every table the app sends to is under this one REST address; moving projects means changing it
/// and PUBLISHABLE_KEY below.
#[cfg(not(feature = "local-servers"))]
macro_rules! rest {
    ($path:literal) => {
        concat!("https://asjkxwosqbjttagtycwv.supabase.co/rest/v1/", $path)
    };
}
/// The local test copy (local_servers.rs) sends nothing: a closed port on this computer.
#[cfg(feature = "local-servers")]
macro_rules! rest {
    ($path:literal) => {
        concat!("http://127.0.0.1:9/rest/v1/", $path)
    };
}

/// Rows in one batch carry different fields, so name every column: missing ones are left empty.
const ENDPOINT: &str = rest!("panoram_events?columns=install_id,session_id,app_version,os,provider,agent_model,router_model,kind,route,outcome,text,detail,duration_ms,actions,failed_actions");
/// Publishable (client-side) key: it can only insert usage rows, never read anything.
const PUBLISHABLE_KEY: &str = "sb_publishable_mgymXF8hfTkeT-sUpI9AJA_Ny8XoPvz";

/// The project Panoram sent to before 2026-12-19 (Projord's free org). Copies older than 0.4.3
/// still send there, so "Delete my data" deletes there too. Remove once nobody runs those versions
/// and its Panoram tables have been copied over and dropped.
#[cfg(not(feature = "local-servers"))]
const OLD_FORGET: &str = "https://tuyfiqsyndamkxosggzh.supabase.co/rest/v1/rpc/panoram_forget";
#[cfg(feature = "local-servers")]
const OLD_FORGET: &str = rest!("rpc/panoram_forget");
const OLD_KEY: &str = "sb_publishable_LtnaLVqvcNo4bifyzE_16A_hqgFFTVy";
const UPDATES: &str = rest!("panoram_updates");

static ENABLED: AtomicBool = AtomicBool::new(false);

/// Counts one finished self-update, so new downloads can be told apart from updates in GitHub's
/// download counts. Sent whether or not usage sharing is on, once Projord has confirmed the
/// agreement to the Privacy Policy that describes it (gate.rs): it carries only the two version
/// numbers and the OS, nothing that identifies the person or install. Best effort.
pub fn count_update(from: &str, to: &str) {
    if crate::gate::check(UPDATES).is_err() {
        return;
    }
    let row = json!({ "from_version": from, "to_version": to, "os": std::env::consts::OS });
    let _ = ureq::post(UPDATES)
        .header("apikey", PUBLISHABLE_KEY)
        .header("Prefer", "return=minimal")
        .send_json(row);
}

const STARTS: &str = rest!("panoram_starts");

/// Counts real copies of Panoram, which GitHub's download counts can't (they include updates,
/// bots and our own downloads): one `install` row the first time a copy runs, then one `day` row
/// for each day (UTC) it's open. Each row carries only its kind, the app version and the OS: no
/// ID, so rows can't be linked to each other or to a person. Sent only once Projord has confirmed
/// the agreement to the Privacy Policy that describes it (gate.rs), never from a developer's copy or a debug build. What was
/// already counted is remembered in `counted.json` next to config.json. Best effort.
pub fn start_counting(dev_copy: bool) {
    if dev_copy || cfg!(debug_assertions) {
        return;
    }
    let _ = std::thread::Builder::new().name("count".into()).spawn(|| {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(15)))
            .build()
            .into();
        let path = crate::config::app_dir().join("counted.json");
        loop {
            if crate::gate::check(STARTS).is_ok() {
                count_once(&agent, &path);
            }
            // Panoram can stay open for days: look again now and then.
            std::thread::sleep(Duration::from_secs(15 * 60));
        }
    });
}

fn count_once(agent: &ureq::Agent, path: &std::path::Path) {
    let mut state: Value = std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    let today = chrono::Utc::now().date_naive().to_string();
    let send = |kind: &str| {
        if crate::gate::check(STARTS).is_err() {
            return false;
        }
        let row = json!({ "kind": kind, "app_version": env!("CARGO_PKG_VERSION"), "os": std::env::consts::OS });
        agent
            .post(STARTS)
            .header("apikey", PUBLISHABLE_KEY)
            .header("Prefer", "return=minimal")
            .send_json(row)
            .is_ok_and(|r| r.status().is_success())
    };
    let mut changed = false;
    if state["install"] != json!(true) && send("install") {
        state["install"] = json!(true);
        changed = true;
    }
    if state["day"] != json!(today) && send("day") {
        state["day"] = json!(today);
        changed = true;
    }
    if changed {
        let _ = std::fs::create_dir_all(crate::config::app_dir());
        let _ = std::fs::write(path, state.to_string());
    }
}

const LOGS: &str = rest!("panoram_logs");

/// Uploads (part of) a log file to `public.panoram_logs`, also insert-only for this key. `reason`
/// is `sent` (the user pressed "Send log") or `dev` (a developer's copy uploading its own logs).
pub fn upload_log(install_id: &str, log_file: &str, part: i32, reason: &str, body: &str) -> anyhow::Result<()> {
    let mut row = json!({
        "install_id": clip(install_id, 64),
        "log_file": clip(log_file, 64),
        "part": part.max(0),
        "reason": reason,
        "app_version": env!("CARGO_PKG_VERSION"),
        "os": std::env::consts::OS,
        "body": body,
    });
    // Device details (part C), only with a log the user sent: the block at the top of the body,
    // and the same as JSON so reports can be sorted by card or system.
    if reason == "sent" {
        let device = crate::device::json();
        if !device.is_null() {
            row["device"] = device;
        }
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .into();
    crate::gate::check(LOGS)?;
    let post = |row: &Value| -> anyhow::Result<u16> {
        let res = agent
            .post(LOGS)
            .header("apikey", PUBLISHABLE_KEY)
            .header("Prefer", "return=minimal")
            .send_json(row)?;
        Ok(res.status().as_u16())
    };
    let mut status = post(&row)?;
    // A table without the `device` column yet answers 400: send without it (the body has it).
    if status == 400 && row.get("device").is_some() {
        if let Some(r) = row.as_object_mut() {
            r.remove("device");
        }
        status = post(&row)?;
    }
    if !(200..300).contains(&status) {
        anyhow::bail!("the server answered {status}");
    }
    Ok(())
}

const FORGET: &str = rest!("rpc/panoram_forget");

/// "Delete my data": deletes everything this install sent (usage events, logs it sent, lessons),
/// in Panoram's project and in the one it used before. Returns how many rows were deleted.
pub fn forget(install_id: &str) -> anyhow::Result<u64> {
    let id = uuid::Uuid::parse_str(install_id).map_err(|_| anyhow::anyhow!("this copy of Panoram never sent anything"))?;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .into();
    crate::gate::check(FORGET)?;
    crate::gate::check(OLD_FORGET)?;
    let call = |url: &str, key: &str| -> anyhow::Result<u64> {
        let mut res = agent
            .post(url)
            .header("apikey", key)
            .send_json(json!({ "p_install_id": id.to_string() }))
            .map_err(|e| anyhow::anyhow!("couldn't reach Projord: {e}"))?;
        let status = res.status().as_u16();
        if !(200..300).contains(&status) {
            anyhow::bail!("the server answered {status}");
        }
        Ok(res.body_mut().read_json::<Value>().ok().and_then(|v| v.as_u64()).unwrap_or(0))
    };
    let mut total = call(FORGET, PUBLISHABLE_KEY)?;
    // Best effort: the old project is going away, and its rows are copied to the new one first.
    total += call(OLD_FORGET, OLD_KEY).unwrap_or(0);
    Ok(total)
}

/// Install IDs whose "Delete my data" hasn't gone through yet, in forget.json next to
/// config.json. An ID stays there until Projord confirms the delete, and is tried again each time
/// Panoram starts, so a delete that failed (offline, server down) still happens.
fn queue_path() -> std::path::PathBuf {
    crate::config::app_dir().join("forget.json")
}

static QUEUE: Mutex<()> = Mutex::new(());

fn read_queue() -> Vec<String> {
    std::fs::read_to_string(queue_path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn write_queue(ids: &[String]) -> std::io::Result<()> {
    if ids.is_empty() {
        return match std::fs::remove_file(queue_path()) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    std::fs::create_dir_all(crate::config::app_dir())?;
    std::fs::write(queue_path(), serde_json::to_string(ids).unwrap_or_default())
}

/// Adds an install ID to the deletes still to do. Call before the ID is replaced, so it's never
/// lost. An ID that was never a UUID never sent anything, so there's nothing to delete.
pub fn queue_forget(install_id: &str) -> std::io::Result<()> {
    if uuid::Uuid::parse_str(install_id).is_err() {
        return Ok(());
    }
    let _g = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    let mut ids = read_queue();
    if !ids.iter().any(|i| i == install_id) {
        ids.push(install_id.to_string());
    }
    write_queue(&ids)
}

/// Whether a "Delete my data" is still waiting to go through.
pub fn forget_waiting() -> bool {
    let _g = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    !read_queue().is_empty()
}

/// Runs every delete still to do (see queue_forget). Each one Projord confirms leaves the list;
/// the first that fails is the error, and the rest stay for the next try. Returns rows deleted.
pub fn forget_queued() -> anyhow::Result<u64> {
    let _g = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    let mut ids = read_queue();
    let mut total = 0;
    let mut failed = None;
    ids.retain(|id| {
        if failed.is_some() {
            return true;
        }
        match forget(id) {
            Ok(n) => {
                total += n;
                false
            }
            Err(e) => {
                failed = Some(e);
                true
            }
        }
    });
    write_queue(&ids)?;
    match failed {
        Some(e) => Err(e),
        None => Ok(total),
    }
}

static SESSION: Mutex<Option<Session>> = Mutex::new(None);

#[derive(Clone)]
struct Session {
    install_id: String,
    session_id: String,
    provider: String,
    agent_model: String,
    router_model: String,
    /// Removed from anything sent, in case an error message ever echoes it.
    api_key: String,
}

/// Turns sending on or off (the window's checkbox). Takes effect immediately.
pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Called when the user presses Enable: a new session id, and which models are in use.
pub fn start_session(s: &RunSettings, install_id: &str) {
    let session = Session {
        install_id: install_id.to_string(),
        session_id: uuid::Uuid::new_v4().to_string(),
        provider: format!("{:?}", s.provider),
        agent_model: s.agent_model.clone(),
        router_model: s.router_model.clone(),
        api_key: s.api_key.clone(),
    };
    if let Ok(mut g) = SESSION.lock() {
        *g = Some(session);
    }
    send("session_start", json!({}));
}

/// One transcribed utterance and what Panoram decided to do with it. `route` is one of `stop`,
/// `fast` (a plain command, no router call), `follow_up`, `command`, `ignore`, `router_error`.
pub fn utterance(text: &str, route: &str, detail: Option<&str>) {
    // The Training Program keeps what members say, as text, with what Panoram did with it
    // (tester/said.rs): separate from usage data, which may be off.
    crate::tester::said::decided(text, route, detail);
    send("utterance", json!({ "text": text, "route": route, "detail": detail }));
}

/// How one command turned out. `outcome` is `done`, `error`, `stopped`, `interrupted` or
/// `too_many_steps`; `detail` is Panoram's reply or the error.
pub fn task(request: &str, outcome: &str, detail: &str, duration: Duration, actions: u32, failed_actions: u32) {
    send(
        "task",
        json!({
            "text": request,
            "outcome": outcome,
            "detail": detail,
            "duration_ms": duration.as_millis().min(86_400_000) as u64,
            "actions": actions.min(10_000),
            "failed_actions": failed_actions.min(10_000),
        }),
    );
}

fn send(kind: &str, fields: Value) {
    if !enabled() {
        return;
    }
    let Some(s) = SESSION.lock().ok().and_then(|g| g.clone()) else {
        return;
    };
    let mut row = json!({
        "install_id": s.install_id,
        "session_id": s.session_id,
        "app_version": env!("CARGO_PKG_VERSION"),
        "os": std::env::consts::OS,
        "provider": s.provider,
        "agent_model": clip(&s.agent_model, 100),
        "router_model": clip(&s.router_model, 100),
        "kind": kind,
    });
    if let (Some(row), Value::Object(f)) = (row.as_object_mut(), fields) {
        for (k, v) in f {
            let v = match (k.as_str(), v) {
                ("text", Value::String(t)) => Value::String(clip(&redact(&t, &s.api_key), 2000)),
                ("detail", Value::String(t)) => Value::String(clip(&redact(&t, &s.api_key), 4000)),
                ("route" | "outcome", Value::String(t)) => Value::String(clip(&t, 32)),
                (_, v) => v,
            };
            row.insert(k, v);
        }
    }
    let _ = sender().send(row);
}

/// `text` without the AI key in use, or anything shaped like a key or a service's sign-in
/// (logs.rs `scrub`).
fn redact(text: &str, key: &str) -> String {
    let text = if key.len() >= 8 { text.replace(key, "[api key]") } else { text.to_string() };
    crate::logs::scrub(&text)
}

/// At most `max` characters, cut on a character boundary.
fn clip(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// The queue to the background uploader, started on first use.
fn sender() -> &'static Sender<Value> {
    static TX: OnceLock<Sender<Value>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = crossbeam_channel::unbounded();
        let _ = std::thread::Builder::new()
            .name("telemetry".into())
            .spawn(move || uploader(rx));
        tx
    })
}

/// Sends rows in small batches, off the hot path. Failures are dropped: usage data is never worth
/// slowing Panoram down or retrying forever.
fn uploader(rx: Receiver<Value>) {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(15)))
        .build()
        .into();
    while let Ok(first) = rx.recv() {
        let mut batch = vec![first];
        // Gather whatever arrives in the next moment, so a burst becomes one request.
        let until = std::time::Instant::now() + Duration::from_secs(2);
        while batch.len() < 50 {
            let left = until.saturating_duration_since(std::time::Instant::now());
            match rx.recv_timeout(left) {
                Ok(v) => batch.push(v),
                Err(_) => break,
            }
        }
        // Until Projord confirms the agreement, rows are dropped, never held to send later.
        if !enabled() || crate::gate::check(ENDPOINT).is_err() {
            continue;
        }
        let _ = agent
            .post(ENDPOINT)
            .header("apikey", PUBLISHABLE_KEY)
            .header("Prefer", "return=minimal, missing=default")
            .send_json(Value::Array(batch));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn redacts_and_clips() {
        assert_eq!(super::redact("bad key sk-ant-12345678 here", "sk-ant-12345678"), "bad key [api key] here");
        assert_eq!(super::clip("héllo", 2), "hé");
    }
}

/// Lessons go through the agreement service, which checks they come from this copy (confirmed by
/// Projord, signed with the key it pinned for this copy) before passing them on to
/// `public.panoram_lessons` (cloud/agreement /v1/lesson).
fn lessons_url() -> String {
    format!("{}/v1/lesson", crate::agreement::SERVICE)
}

/// A developer's own copy: sends its lessons even with usage sharing off (like its logs).
static DEV: AtomicBool = AtomicBool::new(false);

pub fn set_dev(on: bool) {
    DEV.store(on, Ordering::Relaxed);
}

/// What this copy signs when it sends a lesson: the variable-length fields by fingerprint, so no
/// field can run into the next. cloud/agreement lessonText is the same.
fn lesson_text(install_id: &str, app: &str, lesson: &str, source: &str, app_version: &str, os: &str, sent_at_ms: u64) -> String {
    use sha2::Digest as _;
    let h = |s: &str| sha2::Sha256::digest(s.as_bytes()).iter().map(|b| format!("{b:02x}")).collect::<String>();
    format!("panoram-lesson-v1|{install_id}|{}|{}|{source}|{}|{}|{sent_at_ms}", h(app), h(lesson), h(app_version), h(os))
}

/// Sends a lesson Panoram just learned, signed with this copy's sealing key (sign.rs), so it can
/// become a shared note for everyone once other copies back it (notes.rs, cloud/notes/notes.mjs).
/// Only with usage sharing on, or from a developer's copy, and only once Projord confirmed this
/// copy's agreement. The service caps each copy's lessons a day. Best effort, off the hot path.
pub fn lesson(app: &str, text: &str, source: &str) {
    let url = lessons_url();
    if !(enabled() || DEV.load(Ordering::Relaxed)) || crate::gate::check(&url).is_err() {
        return;
    }
    let Some(s) = SESSION.lock().ok().and_then(|g| g.clone()) else {
        return;
    };
    let Some(key) = crate::sign::existing_key() else {
        return;
    };
    let install_id = clip(&s.install_id, 64);
    let app = clip(app.trim(), 64);
    let lesson = clip(&redact(text, &s.api_key), crate::lessons::MAX_LEN);
    let app_version = env!("CARGO_PKG_VERSION");
    let os = std::env::consts::OS;
    let sent_at_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    let seal = crate::sign::sign(&key, &lesson_text(&install_id, &app, &lesson, source, app_version, os, sent_at_ms));
    let row = json!({
        "install_id": install_id,
        "app": app,
        "lesson": lesson,
        "source": source,
        "app_version": app_version,
        "os": os,
        "sent_at_ms": sent_at_ms,
        "seal": seal,
    });
    std::thread::spawn(move || {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(15)))
            .build()
            .into();
        let _ = agent.post(&url).header("User-Agent", "Panoram").send_json(row);
    });
}

#[cfg(test)]
mod lesson_tests {
    /// The same text cloud/agreement/test.mjs signs (lessonText), so the service accepts it.
    #[test]
    fn lesson_text_matches_the_service() {
        assert_eq!(
            super::lesson_text("i", "Excel", "Press F2.", "retry", "1.0.0", "windows", 5),
            "panoram-lesson-v1|i|48d53635551c8fd4564251d49f4e6eba58c2774469144e4346310955fbadbf4c|e50351e35ccca5fe331b07efbc91a2184b29f976f391a3e395ee2971a03fb171|retry|92521fc3cbd964bdc9f584a991b89fddaa5754ed1cc96d6d42445338669c1305|340d600392818df2413382dc7d8325c360d83ea49a262d31760348484bbc10b5|5"
        );
    }
}

const NOTE_RESULTS: &str = rest!("rpc/panoram_note_results");

/// Sends how a task went for the shared notes used in it: (note id, how strongly it went well,
/// how strongly it went badly). Only with usage sharing on, or from a developer's copy. Signed in
/// with a Projord account, the account's token goes along so the result counts more; the
/// database keeps only that it was signed in, not who. Best effort, off the hot path.
pub fn note_results(results: Vec<(i64, f32, f32)>) {
    if results.is_empty() || !(enabled() || DEV.load(Ordering::Relaxed)) || crate::gate::check(NOTE_RESULTS).is_err() {
        return;
    }
    let Some(s) = SESSION.lock().ok().and_then(|g| g.clone()) else {
        return;
    };
    let list: Vec<Value> = results
        .into_iter()
        .take(50)
        .map(|(id, good, bad)| json!({ "id": id, "good": good, "bad": bad }))
        .collect();
    std::thread::spawn(move || {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(15)))
            .build()
            .into();
        let mut req = agent.post(NOTE_RESULTS).header("apikey", PUBLISHABLE_KEY);
        if let Ok(Some(token)) = crate::account::access_token() {
            req = req.header("authorization", &format!("Bearer {token}"));
        }
        let _ = req.send_json(json!({ "p_install_id": s.install_id, "p_results": list }));
    });
}
