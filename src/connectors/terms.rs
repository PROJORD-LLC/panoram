//! Terms for the connectors Projord makes (owner, Dec 23, 2026): each of [`MADE`](super::MADE)
//! that has terms has its own page on projord.com, /connectors/<slug>/terms, with its own versions,
//! each at /connectors/<slug>/terms/v<N> ([`SECTIONS`]).
//!
//! The first time one is connected, by voice or from the Projord account, Pano says in one line
//! what it does, links its terms' version, and waits for a clear "I agree" (agreement.rs
//! `is_clear_agreement`, the same strict phrase as Panoram's own terms). The answer is recorded and
//! sent to Projord as proof the same way as Panoram's own terms (agreement.rs: the recording locked
//! to Projord's key, the record sealed, kind "connector:<slug>"), and the connector is turned on
//! only once Projord's signed receipt comes back. Until then the record is kept on this computer
//! (`connector-terms/<slug>.json`) and sent again in the background, across restarts.
//! The version agreed to is kept on this computer (`connection-terms.json`) and, when signed in to
//! Projord, with the connection in the account (in_account.rs), so another computer doesn't ask
//! again. When a section's version rises, a connection that's on keeps working and Pano asks again
//! once Panoram is idle; "I don't agree" turns it off.
//!
//! Projord's always-on connectors (Projord's plans, Home) have no section: nothing to agree to.

use crate::ui_state::{Tone, UiHandle};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// A connector's own terms page, version `v`: projord.com/connectors/<slug>/terms/v<N> (projord
/// repo, js/data/connectors.js). scripts/check-legal-pages.mjs reads the slugs and versions in
/// [`SECTIONS`] to check each page is live.
macro_rules! terms_page {
    ($slug:literal, $v:literal) => {
        concat!("https://www.projord.com/connectors/", $slug, "/terms/v", $v)
    };
}

/// One [`Section`]: the connector's id, its slug and name on projord.com, its terms' version, and
/// what it does in one spoken line.
macro_rules! section {
    ($id:expr, $slug:literal, $name:literal, $v:literal, $line:literal) => {
        Section { id: $id, slug: $slug, version: $v, words: concat!($name, " Terms"), url: terms_page!($slug, $v), line: $line }
    };
}

/// One connector's terms, as this copy asks people to agree to them.
pub struct Section {
    /// The connector's id among the connectors.
    pub id: &'static str,
    /// Its address on projord.com (/connectors/<slug>/terms).
    pub slug: &'static str,
    /// The version of its terms. Raise it (and publish that version's page first) when they change
    /// in a way people would want to know before agreeing: everyone who connected it is asked again.
    pub version: u32,
    /// The words that link its terms in what Pano shows ("Ad Skipper Terms"), and the address.
    pub words: &'static str,
    pub url: &'static str,
    /// What it does, in one short spoken line.
    pub line: &'static str,
}

pub const SECTIONS: &[Section] = &[
    section!(crate::skip_ads::ID, "ad-skipper", "Ad Skipper", 1, "Ad Skipper presses the Skip button on video ads for you, by itself, until you disconnect it."),
    section!(super::metronome::ID, "reactive-metronome", "Reactive Metronome", 1, "Reactive Metronome plays a metronome's clicks on this computer whenever you ask."),
];

/// The connectors' terms a message names ("the Ad Skipper Terms"), as (words, address), for
/// legal_links.rs.
pub fn links_in(text: &str) -> Vec<(&'static str, &'static str)> {
    let t = text.to_lowercase();
    SECTIONS.iter().filter(|s| t.contains(&s.words.to_lowercase())).map(|s| (s.words, s.url)).collect()
}

pub fn section(id: &str) -> Option<&'static Section> {
    SECTIONS.iter().find(|s| s.id == id)
}

// ───────────────────────────── What was agreed ─────────────────────────────

#[derive(Serialize, Deserialize, Default, Debug, Clone, PartialEq)]
struct Kept {
    /// Connection id → the section version agreed to.
    #[serde(default)]
    agreed: BTreeMap<String, u32>,
    /// Connected from the Projord account and waiting for the person's "I agree" here: not on yet,
    /// but still connected in the account.
    #[serde(default)]
    waiting: Vec<String>,
    /// Connection id → Projord's receipt for the agreement (agreement.rs).
    #[serde(default)]
    receipts: BTreeMap<String, crate::agreement::Receipt>,
}

fn path() -> std::path::PathBuf {
    crate::config::app_dir().join("connection-terms.json")
}

fn load() -> Kept {
    std::fs::read_to_string(path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save(k: &Kept) {
    if let Ok(t) = serde_json::to_string(k) {
        let _ = std::fs::write(path(), t);
    }
}

/// The section version agreed to for this connection (0: none).
pub fn agreed(id: &str) -> u32 {
    load().agreed.get(id).copied().unwrap_or(0)
}

/// Keeps an agreement to `version` (never lowers one already kept).
pub fn keep_agreed(id: &str, version: u32) {
    let mut k = load();
    let v = k.agreed.entry(id.to_string()).or_insert(0);
    if version > *v {
        *v = version;
        save(&k);
    }
}

/// Its section, when it has one the person hasn't agreed to in this version.
pub fn needs(id: &str) -> Option<&'static Section> {
    section(id).filter(|s| agreed(id) < s.version)
}

/// Connections from the account waiting for the person's "I agree" here.
pub fn waiting() -> Vec<String> {
    load().waiting
}

pub(super) fn set_waiting(id: &str, on: bool) {
    let mut k = load();
    let was = k.waiting.iter().any(|i| i == id);
    if was != on {
        k.waiting.retain(|i| i != id);
        if on {
            k.waiting.push(id.to_string());
        }
        save(&k);
    }
}

// ───────────────────────────── Asking ─────────────────────────────

/// How long a question stays open for its answer.
const OPEN_FOR: Duration = Duration::from_secs(600);

/// The connection Pano asked about, when, and the question's words (the record's notice).
static ASKED: Mutex<Option<(Instant, &'static str, String)>> = Mutex::new(None);
/// The sound of the last thing heard while a question is open (engine.rs, [`heard`]).
static HEARD: Mutex<Option<Vec<f32>>> = Mutex::new(None);
/// Raised when the question's wording changes: the record says which wording was heard.
const NOTICE_VERSION: u32 = 1;
/// Connections to ask about once Panoram is idle (from the account, or a section that changed).
static QUEUE: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
/// Where Pano speaks from outside a request.
static VOICE: Mutex<Option<(UiHandle, crate::voice::Speak)>> = Mutex::new(None);

fn name(id: &str) -> &str {
    super::known(id).map_or(id, |k| k.name)
}

fn is_on(id: &str) -> bool {
    super::made_is_on(id)
}

/// The question, said and shown with the section's link.
pub fn question(s: &Section) -> String {
    let line = s.line;
    if agreed(s.id) > 0 || is_on(s.id) {
        let n = name(s.id);
        return format!(
            "The {n} Terms have changed, and they're linked here. {line} Say \u{201c}I agree\u{201d} to keep it on, or \u{201c}I don't agree\u{201d} to turn it off."
        );
    }
    format!("{line} The {} Terms are linked here. Say \u{201c}I agree\u{201d} to connect it, or \u{201c}I don't agree\u{201d} to leave it off.", name(s.id))
}

/// Asks about `id` now: returns the question for the caller to show and say. While an agreement
/// already waits for Projord's answer, says so instead.
pub fn ask(s: &'static Section) -> String {
    if pending(s).is_some() {
        return format!("I'm still waiting for Projord to confirm your agreement to the {} Terms. I'll connect it as soon as it does.", name(s.id));
    }
    let q = question(s);
    if let Ok(mut a) = ASKED.lock() {
        *a = Some((Instant::now(), s.id, q.clone()));
    }
    crate::logs::append("connectors", &format!("asked to agree to the {} Terms (version {})", name(s.id), s.version));
    q
}

/// Whether Pano is waiting for an answer to a connector's terms (engine.rs asks nothing else
/// meanwhile, so "I agree" can only mean this).
pub fn is_open() -> bool {
    asked().is_some()
}

/// Open for [`OPEN_FOR`] after asking, and after that for as long as its notice is still up: a
/// notice on screen always takes its "I agree" (owner, Dec 23, 2026: an answer to a notice still
/// showing was dropped). Once it's gone and the time is up, the question is closed.
fn asked() -> Option<&'static str> {
    let (at, id, q) = ASKED.lock().ok()?.clone()?;
    if at.elapsed() < OPEN_FOR || showing(&q) {
        return Some(id);
    }
    None
}

/// Whether the question's notice is still up, waiting for its answer.
fn showing(q: &str) -> bool {
    VOICE.lock().ok().and_then(|v| v.as_ref().map(|(ui, _)| ui.captions().shows_notice(q))).unwrap_or(false)
}

/// The sound of what was just heard (engine.rs, for every utterance): kept only while a question
/// is open, for the record of a clear "I agree".
pub fn heard(audio: &[f32]) {
    if is_open() {
        if let Ok(mut h) = HEARD.lock() {
            *h = Some(audio.to_vec());
        }
    }
}

// ───────────────────────────── The record, kept until Projord confirms ─────────────────────────────

fn pending_path(s: &Section) -> std::path::PathBuf {
    crate::config::app_dir().join("connector-terms").join(format!("{}.json", s.slug))
}

/// The record of `said` (heard as `audio`) agreeing to `s`'s terms after hearing `notice`.
fn record(s: &Section, said: &str, audio: &[f32], notice: &str) -> crate::agreement::Record {
    let install_id = crate::config::Config::load().install_id;
    let mut rec = crate::agreement::Record::new(&install_id, said.trim(), audio);
    rec.kind = format!("{}{}", crate::agreement::CONNECTOR, s.slug);
    rec.terms_version = s.version;
    rec.notice_version = NOTICE_VERSION;
    rec.notice_text = notice.to_string();
    rec.notice_sha256 = crate::agreement::fingerprint_of(notice);
    // Sealed again as it now is.
    rec.seal();
    rec
}

/// The kept record for `s`, if it checks out (sealed by this copy, for this connector and version);
/// one that doesn't is deleted.
fn pending(s: &Section) -> Option<crate::agreement::Record> {
    let path = pending_path(s);
    let key = crate::sign::existing_key().map(|k| crate::sign::public_b64(&k));
    let kind = format!("{}{}", crate::agreement::CONNECTOR, s.slug);
    match crate::agreement::read_record(&path, key.as_deref()) {
        Ok(Some(rec)) if rec.kind == kind && rec.terms_version == s.version && crate::agreement::is_clear_agreement(&rec.transcript) => Some(rec),
        Ok(None) => None,
        Ok(Some(_)) | Err(_) => {
            crate::logs::append("connectors", &format!("dropped the kept agreement to the {} Terms", name(s.id)));
            let _ = std::fs::remove_file(&path);
            None
        }
    }
}

/// Says a line outside a request.
fn say(line: &str, success: bool) {
    if let Some((ui, speak)) = VOICE.lock().ok().and_then(|v| v.clone()) {
        if success {
            ui.success(line.to_string());
        } else {
            ui.message(line.to_string());
        }
        let _ = speak.send(line.to_string());
    }
}

/// Sends the kept record for `s` until Projord answers (once a minute at most when it can't be
/// reached), then acts on the answer. One sender per connector.
fn send_in_background(s: &'static Section) {
    static SENDING: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    {
        let Ok(mut sending) = SENDING.lock() else { return };
        if sending.contains(&s.id) {
            return;
        }
        sending.push(s.id);
    }
    let _ = std::thread::Builder::new().name("connector-terms-send".into()).spawn(move || {
        use crate::agreement::Outcome;
        let n = name(s.id).to_string();
        let mut attempt = 0;
        while let Some(rec) = pending(s) {
            let outcome = crate::agreement::submit(&rec);
            crate::logs::append("connectors", &format!("the agreement to the {n} Terms, sent to Projord: {outcome:?}"));
            match outcome {
                Outcome::Confirmed(receipt) => {
                    let _ = std::fs::remove_file(pending_path(s));
                    confirmed(s, receipt);
                    break;
                }
                Outcome::Offline | Outcome::ProjordDown | Outcome::NotReady => {
                    if attempt == 0 {
                        let why = if outcome == Outcome::Offline { "this computer is offline" } else { "Projord's servers aren't answering" };
                        say(&format!("I heard you agree, but {why}. I'll connect {n} as soon as Projord confirms it."), false);
                    }
                    std::thread::sleep(crate::agreement::retry_delay(attempt));
                    attempt += 1;
                }
                Outcome::Rejected | Outcome::Outdated | Outcome::KeyChanged => {
                    let _ = std::fs::remove_file(pending_path(s));
                    say(&format!("Projord couldn't confirm your agreement to the {n} Terms, so I'll ask again in a moment."), false);
                    queue(s.id);
                    break;
                }
            }
        }
        if let Ok(mut sending) = SENDING.lock() {
            sending.retain(|i| *i != s.id);
        }
    });
}

/// Projord confirmed the agreement: kept, with its receipt, and the connector turned on.
fn confirmed(s: &Section, receipt: crate::agreement::Receipt) {
    keep_agreed(s.id, s.version);
    let mut k = load();
    k.receipts.insert(s.id.to_string(), receipt);
    k.waiting.retain(|i| i != s.id);
    save(&k);
    super::in_account::note_agreed(s.id);
    let n = name(s.id);
    crate::logs::append("connectors", &format!("Projord confirmed the agreement to the {n} Terms (version {})", s.version));
    let line = match super::made(s.id) {
        Some(_) if is_on(s.id) => format!("Projord confirmed your agreement. {n} stays on."),
        Some(m) => super::set_made(m, true),
        None => format!("{n} is connected."),
    };
    say(&line, true);
}

/// An answer to the question, if one is open. Only the exact "I agree" counts; a plain "yes" is
/// told what's needed. Anything else leaves the question open and goes on as usual (None).
pub fn hear(text: &str) -> Option<String> {
    let id = asked()?;
    let s = section(id)?;
    let n = name(id).to_string();
    let take = || {
        if let Ok(mut a) = ASKED.lock() {
            *a = None;
        }
    };
    if crate::agreement::is_clear_agreement(text) {
        let notice = ASKED.lock().ok().and_then(|a| a.as_ref().map(|(.., q)| q.clone())).unwrap_or_else(|| question(s));
        take();
        let audio = HEARD.lock().ok().and_then(|mut h| h.take()).unwrap_or_default();
        let rec = record(s, text, &audio, &notice);
        if let Err(e) = crate::agreement::save_pending_to(&pending_path(s), &rec) {
            crate::logs::append("connectors", &format!("couldn't keep the agreement to the {n} Terms: {e:#}"));
            return Some(format!("I couldn't record your answer, so {n} isn't connected. Ask me to connect it again whenever you like."));
        }
        crate::logs::append("connectors", &format!("agreed to the {n} Terms (version {}); sending it to Projord", s.version));
        send_in_background(s);
        return Some(format!("Thanks. I'll connect {n} as soon as Projord confirms your agreement."));
    }
    if crate::agreement::is_clear_decline(text) {
        take();
        set_waiting(id, false);
        crate::logs::append("connectors", &format!("didn't agree to the {n} Terms"));
        return Some(match super::made(id) {
            Some(m) if is_on(id) => super::set_made(m, false),
            _ => format!("Okay, {n} isn't connected."),
        });
    }
    if crate::agreement::wants_notice_again(text) {
        return Some(question(s));
    }
    if crate::screen_guard::answer(text) == Some(true) {
        return Some(format!("To connect {n}, say \u{201c}I agree\u{201d}, or \u{201c}I don't agree\u{201d} to leave it off."));
    }
    None
}

/// Connected from the Projord account: turned on when agreed already (here, or in the account at
/// `in_account` version), otherwise kept waiting and asked about once Panoram is idle.
/// Returns whether it may be turned on now.
pub fn from_account(id: &'static str, in_account: u32) -> bool {
    let Some(s) = section(id) else { return true };
    if in_account > 0 {
        keep_agreed(id, in_account);
    }
    if agreed(id) >= s.version {
        set_waiting(id, false);
        return true;
    }
    set_waiting(id, true);
    queue(id);
    false
}

/// Asks about `id` once Panoram is idle.
pub fn queue(id: &'static str) {
    if let Ok(mut q) = QUEUE.lock() {
        if !q.contains(&id) {
            q.push(id);
        }
    }
    // Asked now if Panoram is already quiet.
    crate::moments::quiet();
}

/// At start: connections that are on (or waiting) whose section changed since they were agreed
/// to are asked about once Panoram is idle. They keep working meanwhile.
pub fn queue_changed() {
    let k = load();
    for s in SECTIONS {
        let on = is_on(s.id) || k.waiting.iter().any(|i| i == s.id);
        if on && k.agreed.get(s.id).copied().unwrap_or(0) < s.version {
            queue(s.id);
        }
    }
}

/// Where Pano speaks outside a request (engine.rs, at start), and the queue's asker: at each quiet
/// moment (moments.rs), once the terms are agreed and nothing is happening, it asks about the next
/// one.
pub fn set_voice(ui: &UiHandle, speak: &crate::voice::Speak) {
    if let Ok(mut v) = VOICE.lock() {
        *v = Some((ui.clone(), speak.clone()));
    }
    queue_changed();
    // Agreements kept from before, still waiting for Projord.
    for s in SECTIONS {
        if pending(s).is_some() {
            send_in_background(s);
        }
    }
    crate::moments::on_quiet(ask_next);
}

/// At a quiet moment (moments.rs): asks about the next connection waiting, once the terms are
/// agreed and nothing else is going on.
fn ask_next() {
    if !crate::agreement::accepted() || asked().is_some() || crate::voice::speaking_now() {
        return;
    }
    let Some((ui, speak)) = VOICE.lock().ok().and_then(|v| v.clone()) else { return };
    // Not over another question (the Training Program's, a yes before something destructive),
    // whose answer this one's "I agree" could be taken for.
    let shown = ui.captions().get_full();
    if ui.captions().is_busy() || shown.pinned || shown.tone == Tone::Confirm {
        return;
    }
    let next = QUEUE.lock().ok().and_then(|mut q| (!q.is_empty()).then(|| q.remove(0)));
    let Some(s) = next.and_then(needs) else { return };
    if pending(s).is_some() {
        return;
    }
    let line = ask(s);
    ui.notice(line.clone(), Tone::Normal, crate::legal_links::panoram(&line));
    let _ = speak.send(line);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_section_is_a_made_connection_with_its_link() {
        for s in SECTIONS {
            assert!(super::super::made(s.id).is_some(), "{} isn't one of MADE", s.id);
            assert!(s.version >= 1);
            assert_eq!(s.url, format!("https://www.projord.com/connectors/{}/terms/v{}", s.slug, s.version));
            assert_eq!(s.words, format!("{} Terms", super::super::known(s.id).unwrap().name));
        }
        // Always-on connectors have nothing to agree to.
        assert!(section("projord").is_none() && section(crate::home::ID).is_none());
    }

    #[test]
    fn the_question_links_and_quotes_both_answers() {
        for s in SECTIONS {
            let q = question(s);
            assert!(q.contains(s.line), "{q}");
            assert!(q.contains(s.words), "{q}");
            assert_eq!(q.matches("\u{201c}I agree\u{201d}").count(), 1);
            assert_eq!(q.matches("\u{201c}I don't agree\u{201d}").count(), 1);
            // Links on its name in a message (legal_links.rs) as well as in the notice.
            assert_eq!(crate::legal_links::panoram(&q), &[(s.words, s.url)]);
        }
    }

    #[test]
    fn kept_reads_old_and_partial_files() {
        let k: Kept = serde_json::from_str("{}").unwrap();
        assert!(k.agreed.is_empty() && k.waiting.is_empty());
        let k: Kept = serde_json::from_str(r#"{"agreed":{"ad_skipper":1}}"#).unwrap();
        assert_eq!(k.agreed.get("ad_skipper"), Some(&1));
    }
}
