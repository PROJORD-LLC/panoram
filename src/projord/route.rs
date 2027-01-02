//! Projord's AI as Panoram reaches it: the one model name it asks for, what it tells Projord's
//! server about each request, and the relay that carries it. Part of Projord's AI (mod.rs
//! re-exports it).

#[allow(unused_imports)]
use super::*;

/// Projord's AI, as Panoram asks for it: open-weight vision models Projord hosts, through the
/// relay's `/api/ai/projord/` route (projord-accounts docs/PROJORD-MODEL.md), in the OpenAI Chat
/// Completions format. Asked for `projord-auto`, Projord's server decides which of its models
/// answers each request, from the request and the [`Hint`] sent with it. The reply names the one
/// that answered ([`answered`]). Every AI request Panoram makes goes here.
pub const OWN_MODEL: &str = "projord-auto";

/// The settings every request uses: Projord's AI through the relay.
pub fn settings() -> RunSettings {
    RunSettings { model: OWN_MODEL.to_string(), projord: true, own: None }
}

/// Which of Projord's models answered a reply from its route: the relay's `x-projord-model`
/// header (put in the reply's `model` by llm.rs `post_json`), else the reply's own `model`. None
/// when it names none, or only the name asked for.
pub fn answered(v: &Value) -> Option<String> {
    let m = v["model"].as_str()?.trim();
    (m.starts_with("projord-") && m != OWN_MODEL).then(|| m.to_string())
}

/// What Panoram tells Projord's server about a request, for the server's choice of which of its
/// models answers: sent as `"projord": {"effort", "stuck", "step"}` in the body (llm.rs
/// `projord_hint`). Everything but a task's steps is quick, step 0.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hint {
    /// The task is complex (what the router judged wasn't a quick command, or a quick one that
    /// got stuck); otherwise quick.
    pub complex: bool,
    /// How many steps in a row the task has failed or changed nothing on the screen.
    pub stuck: u32,
    /// The step this request decides, from 1; 0 outside a task.
    pub step: u32,
}

impl Hint {
    pub fn json(self) -> Value {
        serde_json::json!({ "effort": if self.complex { "complex" } else { "quick" }, "stuck": self.stuck, "step": self.step })
    }
}

thread_local! {
    static HINT: std::cell::Cell<Hint> = const { std::cell::Cell::new(Hint { complex: false, stuck: 0, step: 0 }) };
}

/// This thread's [`Hint`] for its next request.
pub fn hint() -> Hint {
    HINT.with(|h| h.get())
}

/// Where this thread's task is: the step its next request decides (from 1), and how many steps in
/// a row have failed or changed nothing.
pub fn set_task_progress(step: u32, stuck: u32) {
    HINT.with(|h| h.set(Hint { step, stuck, ..h.get() }));
}

/// Whether an error is worth asking again for: anything from Projord's server (down, slow, an
/// error) is; running out of usage, updated terms to agree to or being signed out aren't, as
/// asking again would get the same answer.
pub fn fails_over(e: &anyhow::Error) -> bool {
    !is_out(e) && !crate::account::is_agreement_needed(e) && !e.chain().any(|c| c.to_string().starts_with(NOT_SIGNED_IN))
}

pub(super) const NOT_SIGNED_IN: &str = "You're no longer signed in to your Projord account.";

/// How long a task step may take to start answering before it counts as hung and is asked again
/// from the screen as it is. Safe in a task: nothing is done on the computer until an answer is
/// back, and the hung one's answer is never used.
pub const STEP_DEADLINE_QUICK: Duration = Duration::from_secs(30);
pub const STEP_DEADLINE_COMPLEX: Duration = Duration::from_secs(60);

thread_local! {
    static STEP_DEADLINE: std::cell::Cell<Option<Duration>> = const { std::cell::Cell::new(None) };
}

/// Starts or ends this thread's task for the relay: `Some(complex)` sets the step deadline and
/// whether the [`Hint`] says complex; None ends both.
pub fn set_task(complex: Option<bool>) {
    let d = complex.map(|c| if c { STEP_DEADLINE_COMPLEX } else { STEP_DEADLINE_QUICK });
    STEP_DEADLINE.with(|c| c.set(d));
    HINT.with(|h| h.set(match complex { Some(c) => Hint { complex: c, ..h.get() }, None => Hint::default() }));
}

/// This thread's deadline for a relay request's answer to start, if any: longer while Projord's
/// model is starting from cold ([`cold_extra`]).
pub fn step_deadline() -> Option<Duration> {
    STEP_DEADLINE.with(|c| c.get()).map(|d| d + cold_extra())
}

/// How long Projord's model card stays up after its last request (projord-ai serve.py `IDLE`).
pub const CARD_IDLE: Duration = Duration::from_secs(120);
/// A warm-up goes when nothing has gone to Projord's AI for this long: by the time the request it
/// prepares for arrives, the card may have gone down.
pub const WARM_AFTER: Duration = Duration::from_secs(90);
/// How long a card takes to start from cold, at most (a snapshot restore and its first token:
/// 35 s in the owner's log of Dec 25, 2026; up to 3 minutes without the snapshot, COST.md).
/// While one may be starting, answers get this much longer to begin.
pub const COLD_START: Duration = Duration::from_secs(60);

/// When something last went to Projord's AI: a request through the relay or a warm-up.
static CONTACT: Mutex<Option<std::time::Instant>> = Mutex::new(None);
/// When a warm-up was sent with the card likely down, until an answer comes back.
static WARMING: Mutex<Option<std::time::Instant>> = Mutex::new(None);

/// A request is going to Projord's AI now.
pub fn note_contact() {
    if let Ok(mut c) = CONTACT.lock() {
        *c = Some(std::time::Instant::now());
    }
}

/// Projord's AI answered: its card is up.
pub fn note_answer() {
    if let Ok(mut w) = WARMING.lock() {
        *w = None;
    }
}

/// Extra time for an answer to begin while the card may still be starting: from a warm-up sent
/// with the card likely down, until an answer comes back or [`COLD_START`] has passed.
pub fn cold_extra() -> Duration {
    cold_extra_at(WARMING.lock().ok().and_then(|w| *w), std::time::Instant::now())
}

fn cold_extra_at(warming: Option<std::time::Instant>, now: std::time::Instant) -> Duration {
    match warming.map(|t| now.saturating_duration_since(t)) {
        Some(s) if s < COLD_START => COLD_START,
        _ => Duration::ZERO,
    }
}

/// Whether a warm-up is due: nothing has gone to Projord's AI for [`WARM_AFTER`] (or ever).
fn warm_due(last: Option<std::time::Instant>, now: std::time::Instant) -> bool {
    last.is_none_or(|t| now.saturating_duration_since(t) >= WARM_AFTER)
}

/// Wakes Projord's model ahead of a request when its card has likely gone down: someone started
/// talking, or Panoram started listening or woke. One cheap request to the relay's
/// `/api/ai/projord/warm`, which starts the card with no generation and counts nothing against
/// usage. At most once per [`WARM_AFTER`] since anything last went to Projord's AI; only signed
/// in; on its own thread. Nothing is ever kept warm on a schedule.
pub fn warm_if_cold(why: &'static str) {
    let now = std::time::Instant::now();
    {
        let Ok(mut c) = CONTACT.lock() else { return };
        if !warm_due(*c, now) {
            return;
        }
        *c = Some(now);
    }
    if !crate::account::is_signed_in() {
        return;
    }
    let _ = std::thread::Builder::new().name("warm".into()).spawn(move || {
        let url = format!("{ACCOUNTS_URL}/api/ai/projord/warm");
        if crate::gate::check(&url).is_err() {
            return;
        }
        let Ok(Some(token)) = crate::account::access_token() else { return };
        if let Ok(mut w) = WARMING.lock() {
            *w = Some(now);
        }
        let body = serde_json::json!({ "effort": "quick", "conversation": conversation() }).to_string();
        let proof = crate::session_key::proof("POST", &url, body.as_bytes(), &token).unwrap_or_default();
        let req = crate::llm::timed(crate::llm::agent().post(&url), Duration::from_secs(10))
            .header("authorization", &format!("Bearer {token}"))
            .header(crate::session_key::HEADER, &proof)
            .header("content-type", "application/json");
        match req.send(body.as_bytes()) {
            Ok(r) => crate::logs::append("trace", &format!("woke Projord's AI ahead ({why}): HTTP {}", r.status().as_u16())),
            Err(e) => crate::logs::append("trace", &format!("couldn't wake Projord's AI ahead ({why}): {e}")),
        }
    });
}

/// After this long with nothing sent to Projord's AI, the next request starts a new conversation
/// id: Panoram's conversation has started afresh by then (conversation.rs `QUIET_GAP`).
pub const CONVERSATION_GAP: Duration = crate::conversation::QUIET_GAP;

/// The open conversation as Projord's server knows it: a random id (32 hex digits) and when it was
/// last used. Nothing about the person or what was said goes with it.
static CONVERSATION: Mutex<Option<(String, std::time::Instant)>> = Mutex::new(None);

/// The open conversation's id, made now when none is open or the last one went quiet for
/// [`CONVERSATION_GAP`]. Projord's server keeps its model's card up while a conversation is open
/// and lets it sleep when the last one closes (projord-ai serve.py, conversations.py).
pub fn conversation() -> String {
    let now = std::time::Instant::now();
    let mut c = CONVERSATION.lock().unwrap_or_else(|e| e.into_inner());
    match c.as_mut() {
        Some((id, last)) if now.saturating_duration_since(*last) < CONVERSATION_GAP => {
            *last = now;
            id.clone()
        }
        _ => {
            let id = uuid::Uuid::new_v4().simple().to_string();
            *c = Some((id.clone(), now));
            id
        }
    }
}

/// A relay request's body with the open conversation in its hints (`"projord": {"conversation"}`),
/// so each request keeps the conversation open. Added as the request goes, so copies of the body
/// kept elsewhere (the task set's saved requests) never hold it. Other addresses are left as they are.
pub fn with_conversation(url: &str, body: &Value) -> Option<Value> {
    if !is_relay(url) || !body["projord"].is_object() {
        return None;
    }
    let mut out = body.clone();
    out["projord"]["conversation"] = Value::String(conversation());
    Some(out)
}

/// Ends the open conversation, if any (Pano went to sleep, was quit or turned off): Projord's
/// server is told, with only the id, so its card can sleep when no one else's conversation is open
/// (the relay's `POST /api/ai/projord/close`). The next warm-up goes at once rather than after
/// [`WARM_AFTER`], as the card may be stopping. Returns a receiver that gets a message when the
/// close was sent (or couldn't be), for quitting to wait on briefly; None when nothing was open.
pub fn end_conversation(why: &'static str) -> Option<std::sync::mpsc::Receiver<()>> {
    let id = CONVERSATION.lock().unwrap_or_else(|e| e.into_inner()).take()?.0;
    if let Ok(mut c) = CONTACT.lock() {
        *c = None;
    }
    if !crate::account::is_signed_in() {
        return None;
    }
    let (done, rx) = std::sync::mpsc::channel();
    let _ = std::thread::Builder::new().name("conversation-close".into()).spawn(move || {
        let url = format!("{ACCOUNTS_URL}/api/ai/projord/close");
        if crate::gate::check(&url).is_ok() {
            if let Ok(Some(token)) = crate::account::access_token() {
                let body = serde_json::json!({ "conversation": id }).to_string();
                let proof = crate::session_key::proof("POST", &url, body.as_bytes(), &token).unwrap_or_default();
                let req = crate::llm::timed(crate::llm::agent().post(&url), Duration::from_secs(5))
                    .header("authorization", &format!("Bearer {token}"))
                    .header(crate::session_key::HEADER, &proof)
                    .header("content-type", "application/json");
                match req.send(body.as_bytes()) {
                    Ok(r) => crate::logs::append("trace", &format!("told Projord's AI the conversation ended ({why}): HTTP {}", r.status().as_u16())),
                    Err(e) => crate::logs::append("trace", &format!("couldn't tell Projord's AI the conversation ended ({why}): {e}")),
                }
            }
        }
        let _ = done.send(());
    });
    Some(rx)
}

/// Ends the conversation when dropped: held by the part of Panoram that listens and acts while Pano
/// is awake (engine.rs `controller`), so going to sleep or being turned off closes it.
pub struct ConversationGuard {
    why: &'static str,
}

impl ConversationGuard {
    pub fn new(why: &'static str) -> Self {
        ConversationGuard { why }
    }
}

impl Drop for ConversationGuard {
    fn drop(&mut self) {
        end_conversation(self.why);
    }
}

/// The plans page, where paying happens.
pub const PLANS_PAGE: &str = "https://accounts.projord.com/plans";
/// Pages Panoram opens from Projord's plan list start with this.
pub(super) const ACCOUNTS_PAGES: &str = "https://accounts.projord.com/"; // gate: compares an address

/// The relay's one address Panoram uses: Projord's own models, in the Chat Completions format.
/// The relay's other routes (to AI companies) are for released versions before this one only.
pub fn relay_url() -> String {
    format!("{ACCOUNTS_URL}/api/ai/projord/v1/chat/completions")
}

/// The relay's address and headers, with the person's Projord sign-in.
pub fn relay() -> Result<(String, Vec<(String, String)>)> {
    let url = relay_url();
    crate::gate::check(&url)?;
    let token = crate::account::access_token()?.ok_or_else(|| anyhow!("{NOT_SIGNED_IN} Sign in again."))?;
    note_contact();
    let mut headers = vec![("authorization".into(), format!("Bearer {token}")), ("content-type".into(), "application/json".into())];
    if let Some(id) = task_id() {
        headers.push(("x-projord-task".into(), id));
    }
    Ok((url, headers))
}

thread_local! {
    /// The task running on this thread, if any ([`task_scope`]).
    static TASK: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// Marks this thread's relay calls as one task until the guard drops: each carries the same
/// `x-projord-task` id, so the relay lets a task that started with usage left finish its steps
/// after usage runs out. New requests still get the out-of-usage line.
pub fn task_scope() -> TaskScope {
    TASK.with(|t| *t.borrow_mut() = Some(uuid::Uuid::new_v4().to_string()));
    TaskScope(())
}

pub struct TaskScope(());

impl Drop for TaskScope {
    fn drop(&mut self) {
        TASK.with(|t| *t.borrow_mut() = None);
        set_task(None);
    }
}

pub(super) fn task_id() -> Option<String> {
    TASK.with(|t| t.borrow().clone())
}

/// This thread's relay context (the task id, the step deadline and the [`Hint`]), for a helper
/// thread that makes the task's request (agent.rs, so Stop needn't wait for it).
pub fn thread_context() -> (Option<String>, Option<Duration>, Hint) {
    (task_id(), step_deadline(), hint())
}

/// Takes on another thread's relay context ([`thread_context`]).
pub fn adopt(c: (Option<String>, Option<Duration>, Hint)) {
    TASK.with(|t| *t.borrow_mut() = c.0);
    STEP_DEADLINE.with(|d| d.set(c.1));
    HINT.with(|h| h.set(c.2));
}

/// Whether a request goes to Projord's relay (its answers carry usage, and 429 can mean out of
/// usage).
pub fn is_relay(url: &str) -> bool {
    url.starts_with(&format!("{ACCOUNTS_URL}/api/ai/"))
}

#[cfg(test)]
mod warm_tests {
    use super::*;
    use std::time::Instant;

    /// The owner's log, Dec 25, 2026: "Can you speak Arabic?" waited 35 s for the router, and
    /// after 5 quiet minutes a step hit its 30 s deadline, while Projord's model started from cold.
    /// A warm-up goes once nothing has gone to Projord's AI for WARM_AFTER, and not again sooner.
    #[test]
    fn warms_only_after_a_quiet_spell() {
        let now = Instant::now() + Duration::from_secs(1000);
        assert!(warm_due(None, now), "nothing sent yet");
        assert!(!warm_due(Some(now - Duration::from_secs(5)), now), "just used: the card is up");
        assert!(!warm_due(Some(now - WARM_AFTER + Duration::from_secs(1)), now));
        assert!(warm_due(Some(now - WARM_AFTER), now));
        assert!(WARM_AFTER < CARD_IDLE, "sent before the card goes down");
    }

    /// While a card may be starting, an answer gets COLD_START longer to begin; not before a
    /// warm-up, not once one answered (WARMING cleared), not after COLD_START.
    #[test]
    fn a_cold_card_gets_longer_to_answer() {
        let now = Instant::now() + Duration::from_secs(1000);
        assert_eq!(cold_extra_at(None, now), Duration::ZERO);
        assert_eq!(cold_extra_at(Some(now - Duration::from_secs(3)), now), COLD_START);
        assert_eq!(cold_extra_at(Some(now - COLD_START), now), Duration::ZERO);
        assert!(STEP_DEADLINE_QUICK + COLD_START > Duration::from_secs(35), "the owner's 35 s cold start fits");
    }
}

#[cfg(test)]
mod conversation_tests {
    use super::*;

    #[test]
    fn a_conversation_id_is_32_hex_digits_and_stays_while_in_use() {
        let a = conversation();
        assert_eq!(a.len(), 32);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()), "{a}");
        assert_eq!(conversation(), a, "the same conversation while it's in use");
    }

    #[test]
    fn only_relay_requests_with_hints_carry_the_conversation() {
        let body = serde_json::json!({ "model": OWN_MODEL, "messages": [], "projord": { "effort": "quick", "stuck": 0 } });
        let marked = with_conversation(&relay_url(), &body).expect("a relay request");
        assert_eq!(marked["projord"]["conversation"].as_str().map(str::len), Some(32));
        assert_eq!(marked["projord"]["effort"], "quick");
        assert!(body["projord"].get("conversation").is_none(), "the caller's copy stays as it was");
        assert!(with_conversation("https://example.com/v1/chat/completions", &body).is_none());
        assert!(with_conversation(&relay_url(), &serde_json::json!({ "model": OWN_MODEL })).is_none());
    }
}
