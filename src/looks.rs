//! Every look the bar can show (the orb's colours and shapes, and what appears in the bubble), so
//! Pano can explain each one when asked, the way it can explain its sounds (owner's standing rule,
//! Dec 23, 2026).
//!
//! [`LOOKS`] is the one list: each look's name and the code that draws or triggers it. Pano's
//! sentence about each look is written by the open model from that code (projord-ai
//! `python -m steer write look`), never by Claude, and kept in `assets/looks/facts.json` with the
//! fingerprint of the code it was written from, as the sounds' are in `assets/sounds/facts.json`.
//! A test fails when a look has no sentence written for its current code, and the same for the
//! sounds ([`tests`]). Pano's fact sheet (about.rs) uses the sentences once the owner approved
//! every look's.

use serde_json::Value;

/// One look: its name, and where its code starts, as (file, first line's text) pairs read like a
/// tool's sources (descriptions.rs `code_of`). projord-ai's steer/looks.py reads this list, so
/// keep each entry on one line in this form.
pub struct Look {
    pub name: &'static str,
    pub sources: &'static [(&'static str, &'static str)],
}

pub const LOOKS: &[Look] = &[
    Look { name: "Calm", sources: &[("src/ui_state.rs", "pub enum Tone {"), ("src/overlay.rs", "fn want_colours(")] },
    Look { name: "Warning", sources: &[("src/ui_state.rs", "pub enum Tone {"), ("src/overlay.rs", "fn want_colours("), ("src/orb.rs", "pub fn wants_orange(")] },
    Look { name: "Asking", sources: &[("src/ui_state.rs", "pub enum Tone {"), ("src/overlay.rs", "fn want_colours(")] },
    Look { name: "Done", sources: &[("src/overlay.rs", "if shown.tone == Tone::Success {"), ("src/orb.rs", "pub fn pop(")] },
    Look { name: "Transfer", sources: &[("src/orb.rs", "pub fn transfer()")] },
    Look { name: "Searching", sources: &[("src/orb.rs", "pub fn searching()")] },
    Look { name: "UsageRing", sources: &[("src/orb.rs", "pub fn key_usage("), ("src/orb.rs", "pub fn usage_left()"), ("src/orb.rs", "pub(crate) fn usage_colour(")] },
    Look { name: "Speaking", sources: &[("src/orb.rs", "pub fn speaking(")] },
    Look { name: "StepDone", sources: &[("src/overlay.rs", "if self.steps.last().map(String::as_str) != Some(text) {"), ("src/orb.rs", "pub fn step_done(")] },
    Look { name: "Retrying", sources: &[("src/orb.rs", "pub fn retrying()")] },
    Look { name: "Unclear", sources: &[("src/orb.rs", "pub fn unclear()")] },
    Look { name: "Offline", sources: &[("src/orb.rs", "pub fn online(")] },
    Look { name: "SourceIcons", sources: &[("src/icons.rs", "pub fn site_key("), ("src/icons.rs", "pub fn get(")] },
    // The widgets (widgets/, docs/WIDGETS.md): each named <Name>Widget, as widgets::Kind::look says.
    Look { name: "WalletCardWidget", sources: &[("src/widgets/wallet_card.rs", "pub fn offer("), ("src/widgets/wallet_card.rs", "pub fn frame(")] },
    Look { name: "ListWidget", sources: &[("src/widgets/list.rs", "pub fn offer("), ("src/widgets/list.rs", "fn moving(")] },
    Look { name: "FlightWidget", sources: &[("src/widgets/flight.rs", "pub fn new("), ("src/widgets/flight.rs", "fn paint(")] },
    Look { name: "PlayerWidget", sources: &[("src/media.rs", "pub fn shown()"), ("src/media.rs", "pub fn show_when_anything_plays(")] },
    Look { name: "TimerWidget", sources: &[("src/widgets/timer.rs", "pub fn sync("), ("src/clock/timer.rs", "pub fn sign(")] },
    Look { name: "GameWidget", sources: &[("src/widgets/game.rs", "pub fn sync("), ("src/game_host.rs", "pub fn paint_into(")] },
    Look { name: "AddOnWidget", sources: &[("src/widgets/addon/mod.rs", "pub fn step("), ("src/widgets/addon/mod.rs", "fn paint(")] },
    Look { name: "CheckoutWidget", sources: &[("src/widgets/checkout.rs", "pub struct Room {"), ("src/bar_media.rs", "pub fn checkout_room(")] },
    Look { name: "InControl", sources: &[("src/orb.rs", "pub fn in_control("), ("src/orb.rs", "pub fn hand("), ("src/orb.rs", "pub(crate) fn feed("), ("src/ripple.rs", "pub fn at(")] },
];

static LOOK_FACTS: &str = include_str!(concat!(env!("OUT_DIR"), "/looks-facts.json"));
static SOUND_FACTS: &str = include_str!(concat!(env!("OUT_DIR"), "/sounds-facts.json"));

/// A record's sentence once the owner approved it and hasn't rejected it.
fn approved(r: &Value) -> Option<String> {
    let fact = r["fact"].as_str()?.trim();
    (r["approved"] == true && r["rejected"] != true && !fact.is_empty()).then(|| fact.to_string())
}

/// Pano's sentences about every look, in [`LOOKS`] order, once the owner approved each one;
/// None while any look has none (about.rs then keeps its built-in paragraph).
pub fn look_facts() -> Option<Vec<String>> {
    let all: Value = serde_json::from_str(LOOK_FACTS).ok()?;
    LOOKS.iter().map(|l| approved(&all[l.name])).collect()
}

/// Pano's approved sentences about its sounds, in the order the file keeps them.
pub fn sound_facts() -> Vec<String> {
    let all: Value = serde_json::from_str(SOUND_FACTS).unwrap_or_default();
    all.as_object().map(|m| m.values().filter_map(approved).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> &'static std::path::Path {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
    }

    fn sources_of(l: &Look) -> Vec<(String, String)> {
        l.sources.iter().map(|(f, s)| (f.to_string(), s.to_string())).collect()
    }

    fn code_sha(sources: &[(String, String)]) -> Option<String> {
        crate::descriptions::code_sha256(sources, |f| std::fs::read_to_string(root().join(f)).ok())
    }

    fn record_sources(r: &Value) -> Vec<(String, String)> {
        r["sources"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| Some((s["file"].as_str()?.to_string(), s["start"].as_str()?.to_string())))
            .collect()
    }

    /// Every look has a sentence written from its code as it is now. A new look, or a look whose
    /// code changed, needs one written by the open model before this passes.
    #[test]
    fn every_look_has_a_fact_for_its_code() {
        let all: Value = serde_json::from_str(LOOK_FACTS).unwrap();
        let mut missing = Vec::new();
        for l in LOOKS {
            let r = &all[l.name];
            let ok = r["fact"].as_str().is_some_and(|f| !f.trim().is_empty())
                && record_sources(r) == sources_of(l)
                && code_sha(&sources_of(l)).is_some_and(|h| Some(h.as_str()) == r["code_sha256"].as_str());
            if !ok {
                missing.push(l.name);
            }
        }
        assert!(
            missing.is_empty(),
            "\nThese looks have no sentence for their code as it is now: {missing:?}.\n\
             Have the open model write them (projord-ai): cd training && .venv\\Scripts\\python.exe -m steer write look --changed\n"
        );
    }

    /// Every look's code is found, and no name is listed twice.
    #[test]
    fn looks_point_at_real_code() {
        let mut names = std::collections::HashSet::new();
        for l in LOOKS {
            assert!(names.insert(l.name), "{} is listed twice", l.name);
            assert!(code_sha(&sources_of(l)).is_some(), "{}: a start line isn't in its file", l.name);
        }
    }

    /// Everything the rest of Panoram can tell the orb (orb.rs, "What the rest of Panoram tells
    /// the orb") is the code of some look, so a new orb state can't go without a sentence.
    #[test]
    fn every_orb_state_is_a_look() {
        let text = std::fs::read_to_string(root().join("src/orb.rs")).unwrap();
        let section = text.split("// --- What the rest of Panoram tells the orb").nth(1).unwrap();
        let section = section.split("// --- Motion").next().unwrap();
        // Helpers that read or convert, and show nothing themselves.
        let helpers = ["level_of", "rate_limit_left", "read_rate_limits", "read"];
        let starts: Vec<&str> = LOOKS.iter().flat_map(|l| l.sources.iter().map(|(_, s)| *s)).collect();
        for line in section.lines() {
            let Some(rest) = line.strip_prefix("pub fn ") else { continue };
            let name = rest.split(['(', '<']).next().unwrap();
            if helpers.contains(&name) {
                continue;
            }
            assert!(starts.iter().any(|s| s.starts_with(&format!("pub fn {name}("))), "orb::{name} shows something but no look in LOOKS points at it");
        }
    }

    /// Every sound Panoram plays has a sentence written from its code as it is now.
    #[test]
    fn every_sound_has_a_fact_for_its_code() {
        let all: Value = serde_json::from_str(SOUND_FACTS).unwrap();
        let text = std::fs::read_to_string(root().join("src/chime.rs")).unwrap();
        let body = crate::descriptions::code_of(&text, "let wav = match self {").unwrap();
        let sounds: Vec<&str> = body.lines().filter_map(|l| l.trim().strip_prefix("Sound::")?.split(' ').next()).collect();
        assert!(!sounds.is_empty());
        let mut missing = Vec::new();
        for s in &sounds {
            let r = &all[*s];
            let src = record_sources(r);
            let ok = r["fact"].as_str().is_some_and(|f| !f.trim().is_empty())
                && !src.is_empty()
                && code_sha(&src).is_some_and(|h| Some(h.as_str()) == r["code_sha256"].as_str());
            if !ok {
                missing.push(*s);
            }
        }
        assert!(
            missing.is_empty(),
            "\nThese sounds have no sentence for their code as it is now: {missing:?}.\n\
             Have the open model write them (projord-ai): cd training && .venv\\Scripts\\python.exe -m steer write sound <names>\n"
        );
    }

    #[test]
    fn only_approved_sentences_are_used() {
        let r = |approved: bool, rejected: bool| serde_json::json!({ "fact": " A sentence. ", "approved": approved, "rejected": rejected });
        assert_eq!(approved(&r(true, false)).as_deref(), Some("A sentence."));
        assert_eq!(approved(&r(false, false)), None);
        assert_eq!(approved(&r(true, true)), None);
    }
}
