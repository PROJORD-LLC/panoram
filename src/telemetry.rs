//! What Panoram sends to its own Supabase project: the anonymous counts of copies and updates,
//! logs the user sends, and "Delete my data", which deletes what this install sent before.
//!
//! Usage data (what was said and how commands turned out) merged into the Training Program
//! (owner, Dec 22 and 23, 2026): members' conversation recordings keep it (tester/said.rs) under
//! the Training Terms, and nothing goes to `panoram_events` any more. "Delete my data" still
//! deletes the rows sent there before.
//!
//! Rows go through Supabase's REST API with the project's publishable key. Its tables are
//! insert-only for that key: nothing sent can be read back through it.

use serde_json::{json, Value};
use std::sync::Mutex;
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

/// Publishable (client-side) key: it can only insert rows, never read anything.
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

/// Counts one finished self-update, so new downloads can be told apart from updates in GitHub's
/// download counts. Sent whether or not usage sharing is on, once Projord has confirmed the
/// agreement to the Privacy Policy that describes it (gate.rs): it carries only the two version
/// numbers and the OS, nothing that identifies the person or install. Best effort.
pub fn count_update(from: &str, to: &str) {
    if crate::gate::check(UPDATES).is_err() {
        return;
    }
    let row = json!({ "from_version": from, "to_version": to, "os": std::env::consts::OS });
    let _ = insert(&agent(Duration::from_secs(15)), UPDATES, &row);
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
        let agent = agent(Duration::from_secs(15));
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
        insert(agent, STARTS, &row).is_ok_and(|r| r.status().is_success())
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
    let agent = agent(Duration::from_secs(30));
    crate::gate::check(LOGS)?;
    let post = |row: &Value| -> anyhow::Result<u16> { Ok(insert(&agent, LOGS, row)?.status().as_u16()) };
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
    let agent = agent(Duration::from_secs(30));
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

/// At most `max` characters, cut on a character boundary.
fn clip(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// A client that answers with the server's status rather than an error, and gives up after
/// `timeout`.
fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder().http_status_as_error(false).timeout_global(Some(timeout)).build().into()
}

/// Inserts `row` into the table at `url` with the publishable key, asking for nothing back.
fn insert(agent: &ureq::Agent, url: &str, row: &Value) -> Result<ureq::http::Response<ureq::Body>, ureq::Error> {
    agent.post(url).header("apikey", PUBLISHABLE_KEY).header("Prefer", "return=minimal").send_json(row)
}

#[cfg(test)]
mod tests {
    #[test]
    fn clips() {
        assert_eq!(super::clip("héllo", 2), "hé");
    }
}
