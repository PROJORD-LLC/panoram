//! Terms for the connections Projord makes (owner, Dec 23, 2026): one page on projord.com,
//! /panoram/connections, with a section for each of [`MADE`](super::MADE) that has one, each
//! section with its own version ([`SECTIONS`]).
//!
//! The first time one is connected, by voice or from the Projord account, Pano says in one line
//! what it does, links its section, and waits for a clear "I agree" (agreement.rs
//! `is_clear_agreement`, the same strict phrase as Panoram's own terms). Only then is it turned on.
//! The version agreed to is kept on this computer (`connection-terms.json`) and, when signed in to
//! Projord, with the connection in the account (in_account.rs), so another computer doesn't ask
//! again. When a section's version rises, a connection that's on keeps working and Pano asks again
//! once Panoram is idle; "I don't agree" turns it off.
//!
//! Projord's always-on connectors (Projord's plans, Home) have no section: nothing to agree to.

use crate::ui_state::{Links, Tone, UiHandle};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The connections page's version, as a literal for its address. Raise it whenever any section's
/// text changes (scripts/check-legal-pages.mjs reads it to check the page is live).
macro_rules! connections_version {
    () => {
        1
    };
}

/// The page this copy links to.
pub const PAGE_URL: &str = crate::config::legal_page!("connections", connections_version!());

/// One connection's section of the page.
pub struct Section {
    /// The connection's id among the connectors.
    pub id: &'static str,
    /// The section's own version. Raise it when its text changes in a way people would want to
    /// know before agreeing: everyone who connected it is asked again.
    pub version: u32,
    /// The link shown while Pano asks: the page's version, at the section.
    pub links: Links,
    /// What it does, in one short spoken line.
    pub line: &'static str,
}

pub const SECTIONS: &[Section] = &[
    Section {
        id: crate::skip_ads::ID,
        version: 1,
        links: &[("Connection Terms", concat!(crate::config::legal_page!("connections", connections_version!()), "#ad-skipper"))],
        line: "Ad Skipper presses the Skip button on video ads for you, by itself, until you disconnect it.",
    },
    Section {
        id: super::metronome::ID,
        version: 1,
        links: &[("Connection Terms", concat!(crate::config::legal_page!("connections", connections_version!()), "#reactive-metronome"))],
        line: "Reactive Metronome plays a metronome's clicks on this computer whenever you ask.",
    },
];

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

/// The connection Pano asked about and when.
static ASKED: Mutex<Option<(Instant, &'static str)>> = Mutex::new(None);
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
            "{n}'s part of the Connection Terms has changed, and it's linked here. {line} Say \u{201c}I agree\u{201d} to keep it on, or \u{201c}I don't agree\u{201d} to turn it off."
        );
    }
    format!("{line} Its part of the Connection Terms is linked here. Say \u{201c}I agree\u{201d} to connect it, or \u{201c}I don't agree\u{201d} to leave it off.")
}

/// Asks about `id` now: returns the question for the caller to show and say.
pub fn ask(s: &'static Section) -> String {
    if let Ok(mut a) = ASKED.lock() {
        *a = Some((Instant::now(), s.id));
    }
    crate::logs::append("connectors", &format!("asked to agree to the Connection Terms for {} (section version {})", name(s.id), s.version));
    question(s)
}

/// The link for "Connection Terms" in a message (legal_links.rs): the section asked about, or
/// the page.
pub fn link() -> &'static str {
    asked().and_then(section).and_then(|s| s.links.first()).map_or(PAGE_URL, |(_, url)| url)
}

/// Whether Pano is waiting for an answer to a connection's terms (engine.rs asks nothing else
/// meanwhile, so "I agree" can only mean this).
pub fn is_open() -> bool {
    asked().is_some()
}

fn asked() -> Option<&'static str> {
    ASKED.lock().ok()?.filter(|(at, _)| at.elapsed() < OPEN_FOR).map(|(_, id)| id)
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
        take();
        keep_agreed(id, s.version);
        set_waiting(id, false);
        crate::logs::append("connectors", &format!("agreed to the Connection Terms for {n} (section version {})", s.version));
        super::in_account::note_agreed(id);
        return Some(match super::made(id) {
            Some(_) if is_on(id) => format!("Thanks. {n} stays on."),
            Some(m) => super::set_made(m, true),
            None => format!("Thanks. {n} is connected."),
        });
    }
    if crate::agreement::is_clear_decline(text) {
        take();
        set_waiting(id, false);
        crate::logs::append("connectors", &format!("didn't agree to the Connection Terms for {n}"));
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

/// Where Pano speaks outside a request (engine.rs, once at start), and the queue's asker: every few
/// seconds, once the terms are agreed and nothing is happening, it asks about the next one.
pub fn set_voice(ui: &UiHandle, speak: &crate::voice::Speak) {
    if let Ok(mut v) = VOICE.lock() {
        *v = Some((ui.clone(), speak.clone()));
    }
    queue_changed();
    let _ = std::thread::Builder::new().name("connection-terms".into()).spawn(|| loop {
        std::thread::sleep(Duration::from_secs(5));
        if !crate::agreement::accepted() || asked().is_some() || crate::voice::speaking_now() {
            continue;
        }
        let Some((ui, speak)) = VOICE.lock().ok().and_then(|v| v.clone()) else { continue };
        // Not over another question (the Training Program's, a yes before something destructive),
        // whose answer this one's "I agree" could be taken for.
        let shown = ui.captions().get_full();
        if ui.captions().is_busy() || shown.pinned || shown.tone == Tone::Confirm {
            continue;
        }
        let next = QUEUE.lock().ok().and_then(|mut q| (!q.is_empty()).then(|| q.remove(0)));
        let Some(s) = next.and_then(needs) else { continue };
        let line = ask(s);
        ui.notice(line.clone(), Tone::Normal, s.links);
        let _ = speak.send(line);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_section_is_a_made_connection_with_its_link() {
        for s in SECTIONS {
            assert!(super::super::made(s.id).is_some(), "{} isn't one of MADE", s.id);
            assert!(s.version >= 1);
            let (words, url) = s.links[0];
            assert_eq!(words, "Connection Terms");
            assert!(url.starts_with(PAGE_URL) && url.contains('#'), "{url}");
        }
        assert_eq!(PAGE_URL, "https://www.projord.com/panoram/connections/v1");
        // Always-on connectors have nothing to agree to.
        assert!(section("projord").is_none() && section(crate::home::ID).is_none());
    }

    #[test]
    fn the_question_links_and_quotes_both_answers() {
        for s in SECTIONS {
            let q = question(s);
            assert!(q.contains(s.line), "{q}");
            assert!(q.contains("Connection Terms"));
            assert_eq!(q.matches("\u{201c}I agree\u{201d}").count(), 1);
            assert_eq!(q.matches("\u{201c}I don't agree\u{201d}").count(), 1);
            // Links on its name in a message (legal_links.rs) as well as in the notice.
            assert!(!crate::legal_links::panoram(&q).is_empty());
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
