//! Membership: the member's saved state, joining, leaving, renewing, pausing and blocked programs.

use super::*;

/// For checking the recorder without recording anything else: only windows whose title has this.
pub(super) static TEST_ONLY: Mutex<Option<String>> = Mutex::new(None);

pub(super) fn test_only() -> Option<String> {
    TEST_ONLY.lock().ok()?.clone()
}

/// Recording goes on: a tester who accepted the current terms, or a test run.
pub(super) fn active() -> bool {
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
pub(super) fn events_agreed() -> bool {
    test_only().is_some() || with(false, |s| s.as_ref().is_some_and(|s| s.terms >= EVENTS_TERMS))
}

/// The first Training Terms version that lists a sentence's signals (said.rs `Signals`): they're
/// kept only for members who agreed to it.
pub const SIGNALS_TERMS: u32 = 8;

/// The first Training Terms version that lists pause clips (turn_clips.rs): short sound clips at
/// the pauses in what a member says to Pano, and this computer's pause counts. Kept only for
/// members who agreed to it.
pub const TURN_CLIPS_TERMS: u32 = 8;

/// The member agreed to Training Terms that list pause clips.
pub(super) fn turn_clips_agreed() -> bool {
    with(false, |s| s.as_ref().is_some_and(|s| s.terms >= TURN_CLIPS_TERMS))
}

/// The member agreed to Training Terms that list the signals.
pub(super) fn signals_agreed() -> bool {
    with(false, |s| s.as_ref().is_some_and(|s| s.terms >= SIGNALS_TERMS))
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
        .send_json({
            let (account_token, account_proof) = account_fields();
            serde_json::json!({ "terms": TERMS_VERSION, "agreement": agreement, "account_token": account_token, "account_proof": account_proof })
        })
        .map_err(|e| anyhow!("couldn't reach the tester service: {e}"))?;
    answer(res).map_err(|(_, m)| anyhow!(m))?;
    with(true, |s| {
        if let Some(s) = s.as_mut() {
            s.terms = TERMS_VERSION;
        }
    });
    UPLOAD_NOW.notify();
    Ok(())
}

/// Under tests, in the tests' own folder (user_dirs.rs), never the real one.
pub(super) fn state_path() -> PathBuf {
    crate::config::app_dir().join("tester.json")
}

/// The credential store entry for the member's tester-service token.
pub(super) const TOKEN_ENTRY: &str = "tester-token";

/// The copy of the state written to tester.json: the token goes to the credential store and is
/// left out of the file, or stays in the file where the store can't take it. Copies written by
/// earlier versions, with the token in the file, move it the first time they're saved.
pub(super) fn for_file(s: &mut State) -> State {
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
pub(super) fn fill_token(s: &mut State) {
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

pub(super) fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// Reads or changes the tester state; `save` writes it to disk afterwards.
pub(super) fn with<R>(save: bool, f: impl FnOnce(&mut Option<State>) -> R) -> R {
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
            s.pause_clips = 0;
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
    drop(g);
    if save {
        CHANGED.notify();
    }
    r
}

/// Notified when the member's state changes (joined, terms, paused), and when Panoram sleeps,
/// wakes, or is turned on or off: what waits for recording to be possible wakes (events.rs).
pub(super) static CHANGED: crate::waits::Signal = crate::waits::Signal::new();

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

/// The version of the Training Terms the member agreed to, beside [`agreement_id`].
pub fn agreed_terms() -> Option<u32> {
    with(false, |s| s.as_ref().filter(|s| !s.agreement_id.is_empty()).map(|s| s.terms)).filter(|_| joined())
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
pub(super) static ASLEEP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_asleep(on: bool) {
    ASLEEP.store(on, std::sync::atomic::Ordering::Relaxed);
    CHANGED.notify();
}

/// Asleep, or not on at all: recording holds. The terms promise recording only while Panoram is
/// awake, and Escape turning it off (in a game, too) left it recording (Dec 22, 2026).
pub(super) fn asleep() -> bool {
    ASLEEP.load(std::sync::atomic::Ordering::Relaxed) || AWAKE.load(std::sync::atomic::Ordering::SeqCst) == 0
}

/// Engines running (normally one; two for a moment while one hands over to the next).
pub(super) static AWAKE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Panoram is on while this is held (engine.rs holds it while it runs).
pub struct Awake;

pub fn awake() -> Awake {
    AWAKE.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    CHANGED.notify();
    Awake
}

impl Drop for Awake {
    fn drop(&mut self) {
        AWAKE.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        CHANGED.notify();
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

pub(super) fn agent(timeout_s: u64) -> ureq::Agent {
    crate::net::builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(timeout_s)))
        .build()
        .into()
}

/// The service's answer: the JSON body, or its error message.
pub(super) fn answer(mut res: ureq::http::Response<ureq::Body>) -> std::result::Result<serde_json::Value, (u16, String)> {
    let status = res.status().as_u16();
    let body: serde_json::Value = res.body_mut().read_json().unwrap_or_default();
    if (200..300).contains(&status) {
        Ok(body)
    } else {
        let msg = body.get("error").and_then(|e| e.as_str()).unwrap_or("the tester service refused").to_string();
        Err((status, msg))
    }
}

/// The Projord account, sent when joining and agreeing: the access token (`account_token`), which
/// the service asks Projord's accounts service about (each account is one member), and, when the
/// session is bound to this run's session key (session_key.rs), that key's proof for the accounts
/// service's `GET /api/me` with it (`account_proof`), which the service sends on with the question,
/// so a copied token is refused there. The token is null when nobody is signed in, which the
/// service takes as a copy that sends no account; the proof is null for an unbound session.
fn account_fields() -> (Option<String>, Option<String>) {
    let token = crate::account::access_token().ok().flatten();
    let me = format!("{}/api/me", crate::account::ACCOUNTS_URL); // gate: only signed, never sent here
    let proof = token.as_deref().and_then(|t| crate::session_key::proof("GET", &me, b"", t));
    (token, proof)
}

/// Joins as a tester, with Projord's receipt for joining by voice (training_voice.rs) and the
/// Projord account (account_fields): the service requires the receipt, uses each receipt once,
/// checks the account with Projord and where the connection comes from.
pub fn join(agreement: &crate::agreement::Receipt) -> Result<()> {
    if let Some(why) = unsupported() {
        bail!("{why}");
    }
    let url = format!("{SERVICE}/v1/join");
    crate::gate::check(&url)?;
    let (account_token, account_proof) = account_fields();
    let res = agent(30)
        .post(url)
        .send_json(serde_json::json!({
            "terms": TERMS_VERSION,
            "app_version": env!("CARGO_PKG_VERSION"),
            "agreement": agreement,
            "account_token": account_token,
            "account_proof": account_proof,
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
pub(super) fn joined_state(before: Option<State>, tester: String, token: String) -> State {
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
