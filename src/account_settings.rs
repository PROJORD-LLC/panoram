//! Settings kept in the Projord account (owner, Dec 23, 2026: Projord is the central hub). A
//! setting changed by voice here, on another computer or on accounts.projord.com is the same
//! setting everywhere the person is signed in. The list of what moves and what stays on the
//! computer, and why: docs/settings-in-account.md.
//!
//! - **Panoram keeps its own copy** in config.json and profile.json, as before, so it works
//!   offline and signed out. This module only notices changes and keeps them in step.
//! - **Noticing changes** ([`step`]): the window hands over the current values about once a
//!   second. A value that differs from the last one seen is a change made here, with the time.
//! - **Keeping in step** ([`start`]): at start, on signing in, a few seconds after a change here
//!   and every 5 minutes, the changes made here go to the account (`PUT /api/settings/<key>`, with
//!   when each was made), then all of its values are read (`GET /api/settings`). The account
//!   keeps whichever change is newer, so the account wins unless a change made here, offline or
//!   signed out, came after it.
//! - **Signed out** nothing is sent. At the first sign-in on this computer (or another account
//!   signing in) every setting goes up once: those changed here with the time they changed, the
//!   rest as older than anything the account has, so the account's own values stay.
//! - `settings-in-account.json` keeps the account, the values last seen and the changes waiting
//!   to be sent.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Reads the account at once (a setting Pano changed there with its `change_setting` tool,
/// connectors/settings.rs), so the change takes effect here without waiting for the next check.
pub fn sync_soon() {
    SOON.store(true, Ordering::SeqCst);
    crate::account::SYNC.notify();
}

/// How often the account is read while Panoram runs.
const SYNC_EVERY: Duration = Duration::from_secs(300);

/// The settings kept in the account (pa-launch worker/settings.js `SETTINGS`, each `{ value }`).
/// Pano's learned tone is kept in the account too, but as one profile every computer adds to
/// (tone.rs `send`, `from_account`), with the same checks.
/// `ai` is which AI Pano uses (own_ai.rs `account_value`: projord, anthropic, openai, google,
/// openrouter or local); a key or a local model's address never leaves the computer.
pub const KEYS: &[&str] = &["speak_replies", "takeover", "language", "voice", "safe_listening", "pano_name", "home_place", "ai"];

/// Setting → value, as JSON.
pub type Values = BTreeMap<String, Value>;

/// A change made here, waiting to be sent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Pending {
    value: Value,
    /// When it was made, in milliseconds since 1970 (0: from before the account kept it).
    at: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Kept {
    /// The account last kept in step with ("" before the first sign-in).
    #[serde(default)]
    account: String,
    /// The values last seen here.
    #[serde(default)]
    seen: Values,
    /// Changes made here, not yet taken by the account.
    #[serde(default)]
    pending: BTreeMap<String, Pending>,
}

struct State {
    kept: Kept,
    /// Values from the account for the window to put into effect.
    incoming: Vec<(String, Value)>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
/// A change was made here: send it at the next check.
static SOON: AtomicBool = AtomicBool::new(false);

fn path() -> std::path::PathBuf {
    crate::config::app_dir().join("settings-in-account.json")
}

fn with<T>(f: impl FnOnce(&mut State) -> T) -> T {
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let state = guard.get_or_insert_with(|| State {
        kept: std::fs::read_to_string(path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default(),
        incoming: vec![],
    });
    f(state)
}

fn save(k: &Kept) {
    let _ = std::fs::create_dir_all(crate::config::app_dir());
    if let Ok(text) = serde_json::to_string_pretty(k) {
        let _ = std::fs::write(path(), text);
    }
}

/// This computer's current values of [`KEYS`].
pub fn local(cfg: &crate::config::Config) -> Values {
    let mut v = Values::new();
    v.insert("speak_replies".into(), json!(cfg.speak_replies));
    v.insert("takeover".into(), json!(!cfg.no_takeover));
    v.insert("language".into(), json!(cfg.language));
    v.insert("voice".into(), json!(cfg.voice));
    v.insert("safe_listening".into(), json!(crate::safe_listening::on()));
    v.insert("pano_name".into(), json!(crate::name::custom().unwrap_or_default()));
    v.insert("home_place".into(), json!(crate::profile::home_place().unwrap_or_default()));
    v.insert("ai".into(), json!(crate::own_ai::account_value(cfg)));
    v
}

/// Notes what changed here since the last look. The first look ever takes everything as from
/// before the account kept it (time 0). Settings in `skip` are about to change to the account's
/// value, so they aren't looked at. Returns whether anything changed.
fn observe(k: &mut Kept, local: &Values, skip: &[String], now: i64) -> bool {
    if k.seen.is_empty() {
        k.seen = local.clone();
        k.pending = local.iter().map(|(key, value)| (key.clone(), Pending { value: value.clone(), at: 0 })).collect();
        return true;
    }
    let mut changed = false;
    for (key, value) in local {
        if skip.contains(key) || k.seen.get(key) == Some(value) {
            continue;
        }
        k.seen.insert(key.clone(), value.clone());
        k.pending.insert(key.clone(), Pending { value: value.clone(), at: now });
        changed = true;
    }
    changed
}

/// For the window, about once a second: notes changes made here, and returns the account's
/// values to put into effect (already counted as seen, so putting them in isn't a change here).
/// Called every frame; does nothing until a second has passed since the last look.
pub fn step(local: impl FnOnce() -> Values) -> Vec<(String, Value)> {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
            return vec![];
        }
        *last = Some(Instant::now());
    }
    let local = local();
    with(|s| {
        let incoming = std::mem::take(&mut s.incoming);
        let skip: Vec<String> = incoming.iter().map(|(k, _)| k.clone()).collect();
        let before = s.kept.seen.clone();
        if observe(&mut s.kept, &local, &skip, crate::now::millis()) {
            save(&s.kept);
            if s.kept.seen.iter().any(|(k, v)| before.get(k) != Some(v)) {
                SOON.store(true, Ordering::SeqCst);
                crate::account::SYNC.notify();
            }
        }
        incoming
    })
}

/// Another account (or the first) signs in on this computer: every value seen here goes up once,
/// with no time unless it was changed here, so the account's own values win.
fn begin_account(k: &mut Kept, account: &str) {
    if k.account == account {
        return;
    }
    k.account = account.to_string();
    for (key, value) in &k.seen {
        k.pending.entry(key.clone()).or_insert_with(|| Pending { value: value.clone(), at: 0 });
    }
}

/// A value as the account holds it: `{ value, updated_at }` in `GET /api/settings`.
#[derive(Clone, Debug, PartialEq)]
struct Remote {
    value: Value,
    /// When it was changed, in milliseconds since 1970.
    at: i64,
}

/// The account's answer for one setting (`null`: never set, or back to where it starts).
fn remote_of(v: &Value) -> Option<Remote> {
    let value = v.get("value")?.clone();
    let at = v["updated_at"].as_str().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()).map_or(0, |t| t.timestamp_millis());
    Some(Remote { value, at })
}

/// `updated_at` for a change made at `at` (0 is 1970: older than anything the account has).
fn iso(at: i64) -> String {
    chrono::DateTime::from_timestamp_millis(at).unwrap_or_default().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// After the account answered: the changes it was sent are done (unless changed again
/// meanwhile), and its values that differ from what's seen here come in. A setting changed here
/// since the send waits for the next one.
fn merge(k: &mut Kept, sent: &BTreeMap<String, Pending>, remote: &BTreeMap<String, Remote>) -> Vec<(String, Value)> {
    for (key, p) in sent {
        if k.pending.get(key) == Some(p) {
            k.pending.remove(key);
        }
    }
    let mut incoming = vec![];
    for (key, r) in remote {
        if !KEYS.contains(&key.as_str()) || k.pending.contains_key(key) || k.seen.get(key) == Some(&r.value) {
            continue;
        }
        k.seen.insert(key.clone(), r.value.clone());
        incoming.push((key.clone(), r.value.clone()));
    }
    incoming
}

/// One call to the account's settings API (projord-accounts worker/settings.js). Ok(None) when
/// nobody is signed in.
fn call(method: crate::account::Method, path: &str, body: Option<Value>) -> anyhow::Result<Option<Value>> {
    use crate::account::{api, ApiError};
    api(method, path, body.as_ref())
        .unreachable(|e| anyhow::anyhow!("couldn't reach your Projord account ({e})"))
        .json()
        .map_err(|e| match e.downcast_ref::<ApiError>() {
            Some(a) => anyhow::anyhow!("{} ({})", a.code, a.status),
            None => e,
        })
}

/// Sends the changes made here, one setting at a time, and what Pano learned of its tone
/// (tone.rs), then reads all of the account's.
/// The account refused a setting it doesn't keep (worker/settings.js `key_unknown`).
fn not_kept(e: &anyhow::Error) -> bool {
    e.to_string().starts_with("key_unknown")
}

fn sync() -> anyhow::Result<()> {
    use crate::account::Method;
    let Some(user) = crate::account::signed_in() else { return Ok(()) };
    let pending = with(|s| {
        begin_account(&mut s.kept, &user.id);
        // A setting no longer on the list (the tone, kept by tone.rs since Dec 26, 2026) isn't sent.
        s.kept.pending.retain(|k, _| KEYS.contains(&k.as_str()));
        s.kept.seen.retain(|k, _| KEYS.contains(&k.as_str()));
        save(&s.kept);
        s.kept.pending.clone()
    });
    let mut sent = BTreeMap::new();
    for (key, p) in pending {
        match call(Method::Put, &format!("/api/settings/{key}"), Some(json!({ "value": p.value, "updated_at": iso(p.at) }))) {
            Ok(Some(_)) => {}
            Ok(None) => return Ok(()),
            // A setting the account doesn't keep yet stays on this computer, waiting to go up
            // once it does; the rest still keep in step.
            Err(e) if not_kept(&e) => continue,
            Err(e) => return Err(e),
        }
        sent.insert(key, p);
    }
    crate::tone::send(&user.id, &call)?;
    let Some(answer) = call(Method::Get, "/api/settings", None)? else { return Ok(()) };
    crate::tone::from_account(&user.id, &answer["settings"]["tone"]);
    let remote: BTreeMap<String, Remote> = answer["settings"]
        .as_object()
        .map(|m| m.iter().filter_map(|(k, v)| Some((k.clone(), remote_of(v)?))).collect())
        .unwrap_or_default();
    with(|s| {
        if s.kept.account != user.id {
            return;
        }
        let incoming = merge(&mut s.kept, &sent, &remote);
        if !incoming.is_empty() {
            crate::logs::append("settings", &format!("from the Projord account: {}", incoming.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>().join(", ")));
        }
        s.incoming.extend(incoming);
        save(&s.kept);
    });
    Ok(())
}

/// Starts keeping in step: now, on signing in, soon after a change here, and every 5 minutes.
pub fn start() {
    let _ = std::thread::Builder::new().name("settings-sync".into()).spawn(|| {
        let mut last: Option<Instant> = None;
        let mut was_in = false;
        loop {
            let seen = crate::account::SYNC.seen();
            let signed_in = crate::account::is_signed_in();
            let due = last.is_none_or(|t| t.elapsed() >= SYNC_EVERY) || (signed_in && !was_in) || SOON.swap(false, Ordering::SeqCst);
            if signed_in && due {
                if let Err(e) = sync() {
                    crate::logs::append("settings", &format!("keeping settings in step with the Projord account: {e:#}"));
                }
                last = Some(Instant::now());
            }
            was_in = signed_in;
            // Until the next sync is due, or someone signs in or out, or a change here should go up.
            let next = last.map_or(SYNC_EVERY, |t| SYNC_EVERY.saturating_sub(t.elapsed()));
            crate::account::SYNC.wait_timeout(seen, next);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vals(pairs: &[(&str, Value)]) -> Values {
        pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
    }

    fn remote(pairs: &[(&str, Value, i64)]) -> BTreeMap<String, Remote> {
        pairs.iter().map(|(k, v, at)| (k.to_string(), Remote { value: v.clone(), at: *at })).collect()
    }

    #[test]
    fn first_look_sends_everything_as_older_than_the_account() {
        let mut k = Kept::default();
        assert!(observe(&mut k, &vals(&[("speak_replies", json!(true))]), &[], 500));
        assert_eq!(k.pending["speak_replies"], Pending { value: json!(true), at: 0 });
        // Nothing changed: nothing new.
        assert!(!observe(&mut k, &vals(&[("speak_replies", json!(true))]), &[], 600));
    }

    #[test]
    fn a_change_here_waits_with_its_time() {
        let mut k = Kept { seen: vals(&[("takeover", json!(true))]), ..Kept::default() };
        assert!(observe(&mut k, &vals(&[("takeover", json!(false))]), &[], 700));
        assert_eq!(k.pending["takeover"], Pending { value: json!(false), at: 700 });
    }

    #[test]
    fn the_accounts_value_comes_in_and_isnt_sent_back() {
        let mut k = Kept { account: "a".into(), seen: vals(&[("language", json!("en"))]), ..Kept::default() };
        let incoming = merge(&mut k, &BTreeMap::new(), &remote(&[("language", json!("es"), 900)]));
        assert_eq!(incoming, vec![("language".to_string(), json!("es"))]);
        // The window hasn't put it in yet: the old value isn't taken for a change here.
        assert!(!observe(&mut k, &vals(&[("language", json!("en"))]), &["language".to_string()], 1000));
        // Once put in, nothing to send.
        assert!(!observe(&mut k, &vals(&[("language", json!("es"))]), &[], 1100));
        assert!(k.pending.is_empty());
    }

    #[test]
    fn a_change_made_during_the_send_waits_for_the_next() {
        let mut k = Kept { account: "a".into(), seen: vals(&[("voice", json!("af_heart"))]), ..Kept::default() };
        observe(&mut k, &vals(&[("voice", json!("bm_fable"))]), &[], 100);
        let sent = k.pending.clone();
        // Changed again before the answer came.
        observe(&mut k, &vals(&[("voice", json!("bf_isabella"))]), &[], 200);
        let incoming = merge(&mut k, &sent, &remote(&[("voice", json!("bm_fable"), 100)]));
        assert!(incoming.is_empty());
        assert_eq!(k.pending["voice"].value, json!("bf_isabella"));
    }

    #[test]
    fn signing_in_sends_every_value_once_without_overruling_the_account() {
        let mut k = Kept { seen: vals(&[("speak_replies", json!(false)), ("takeover", json!(true))]), ..Kept::default() };
        // Changed while signed out.
        k.pending.insert("speak_replies".into(), Pending { value: json!(false), at: 50 });
        begin_account(&mut k, "a");
        assert_eq!(k.pending["speak_replies"].at, 50, "a change made here keeps its time");
        assert_eq!(k.pending["takeover"].at, 0, "the rest is older than anything the account has");
        // The same account again: nothing more.
        k.pending.clear();
        begin_account(&mut k, "a");
        assert!(k.pending.is_empty());
    }

    #[test]
    fn reads_the_accounts_answer() {
        let r = remote_of(&json!({ "value": true, "updated_at": "2026-12-23T10:00:00.000Z" })).unwrap();
        assert_eq!(r.value, json!(true));
        assert_eq!(iso(r.at), "2026-12-23T10:00:00.000Z");
        assert!(remote_of(&Value::Null).is_none(), "never set");
        assert_eq!(iso(0), "1970-01-01T00:00:00.000Z");
    }

    #[test]
    fn unknown_settings_from_the_account_are_left_alone() {
        let mut k = Kept::default();
        assert!(merge(&mut k, &BTreeMap::new(), &remote(&[("something_else", json!(1), 5)])).is_empty());
    }
}
