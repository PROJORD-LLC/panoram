//! Every look the bar can show (the orb's colours and shapes, and what appears in the bubble), so
//! Pano can explain each one when asked, the way it can explain its sounds (owner's standing rule,
//! Dec 23, 2026).
//!
//! [`LOOKS`] is the one list: each look's name and the code that draws or triggers it. Pano's
//! sentence about each look is written by the open model from that code (projord-ai
//! `python -m steer write look`), never by Claude, and kept in `assets/looks/facts.json` with the
//! fingerprint of the code it was written from, as the sounds' are in `assets/sounds/facts.json`.
//! A sentence is used only once the owner approved it and while it was written for the code in
//! this build (descriptions.rs `fresh`); releases never wait on the writing (owner, Dec 28, 2026).
//! Pano's fact sheet (about.rs) uses the looks' sentences once every look has one like that, and
//! each sound's that has one.

use serde_json::Value;

/// One look: its name, and where its code starts, as (file, first line's text) pairs read like a
/// tool's sources (descriptions.rs `code_of`). projord-ai's steer/looks.py reads this list, so
/// keep each entry on one line in this form.
pub struct Look {
    pub name: &'static str,
    pub sources: &'static [(&'static str, &'static str)],
}

pub const LOOKS: &[Look] = &[
    Look { name: "Calm", sources: &[("src/ui_state.rs", "pub enum Tone {"), ("src/overlay/bar.rs", "fn want_colours(")] },
    Look { name: "Warning", sources: &[("src/ui_state.rs", "pub enum Tone {"), ("src/overlay/bar.rs", "fn want_colours("), ("src/orb.rs", "pub fn wants_orange(")] },
    Look { name: "Asking", sources: &[("src/ui_state.rs", "pub enum Tone {"), ("src/overlay/bar.rs", "fn want_colours(")] },
    Look { name: "Done", sources: &[("src/overlay/bar.rs", "if shown.tone == Tone::Success {"), ("src/orb.rs", "pub fn pop(")] },
    Look { name: "Transfer", sources: &[("src/orb.rs", "pub fn transfer()")] },
    Look { name: "Searching", sources: &[("src/orb.rs", "pub fn searching()")] },
    Look { name: "UsageRing", sources: &[("src/orb.rs", "pub fn usage_left()"), ("src/orb.rs", "pub(crate) fn usage_colour(")] },
    Look { name: "Speaking", sources: &[("src/orb.rs", "pub fn speaking(")] },
    Look { name: "StepDone", sources: &[("src/overlay/bar.rs", "if self.steps.last().map(String::as_str) != Some(text) {"), ("src/orb.rs", "pub fn step_done(")] },
    Look { name: "Retrying", sources: &[("src/orb.rs", "pub fn retrying()")] },
    Look { name: "Unclear", sources: &[("src/orb.rs", "pub fn unclear()")] },
    Look { name: "Offline", sources: &[("src/orb.rs", "pub fn online(")] },
    Look { name: "SourceIcons", sources: &[("src/icons.rs", "pub fn site_key("), ("src/icons.rs", "pub fn get(")] },
    // The widgets (widgets/, docs/WIDGETS.md): each named <Name>Widget, as widgets::Kind::look says.
    Look { name: "WalletCardWidget", sources: &[("src/widgets/wallet_card.rs", "pub fn offer("), ("src/widgets/wallet_card.rs", "pub fn frame(")] },
    Look { name: "ListWidget", sources: &[("src/widgets/list.rs", "pub fn offer("), ("src/widgets/list.rs", "fn moving(")] },
    Look { name: "FlightWidget", sources: &[("src/widgets/flight.rs", "pub fn new("), ("src/widgets/flight.rs", "fn paint(")] },
    Look { name: "WeatherWidget", sources: &[("src/widgets/weather.rs", "pub fn new("), ("src/widgets/weather.rs", "fn sky_px("), ("src/widgets/weather.rs", "fn paint(")] },
    Look { name: "PlayerWidget", sources: &[("src/media.rs", "pub fn shown()"), ("src/media.rs", "pub fn show_when_anything_plays(")] },
    Look { name: "TimerWidget", sources: &[("src/widgets/timer.rs", "pub fn sync("), ("src/clock/timer.rs", "pub fn sign(")] },
    Look { name: "MathsWidget", sources: &[("src/widgets/maths/mod.rs", "pub fn new("), ("src/widgets/maths/layout.rs", "pub fn draw(")] },
    Look { name: "ProgressWidget", sources: &[("src/widgets/progress.rs", "pub fn sync("), ("src/transfers.rs", "pub fn shown(")] },
    Look { name: "AddOnWidget", sources: &[("src/widgets/addon/mod.rs", "pub fn step("), ("src/widgets/addon/mod.rs", "fn paint(")] },
    Look { name: "CheckoutWidget", sources: &[("src/widgets/checkout.rs", "pub struct Room {"), ("src/bar_media.rs", "pub fn checkout_room(")] },
];

static LOOK_FACTS: &str = include_str!(concat!(env!("OUT_DIR"), "/looks-facts.json"));
static SOUND_FACTS: &str = include_str!(concat!(env!("OUT_DIR"), "/sounds-facts.json"));

/// A record's sentence once the owner approved it and hasn't rejected it.
fn approved(r: &Value) -> Option<String> {
    let fact = r["fact"].as_str()?.trim();
    (r["approved"] == true && r["rejected"] != true && !fact.is_empty()).then(|| fact.to_string())
}

/// A record's sentence once the owner approved it, while it was written for the code in this build.
fn usable(r: &Value) -> Option<String> {
    approved(r).filter(|_| crate::descriptions::fresh(&crate::descriptions::sources_in(r), r["code_sha256"].as_str()))
}

/// A look's sentence, when it's [`usable`] and was written for the code [`LOOKS`] names for it.
fn look_fact(all: &Value, l: &Look) -> Option<String> {
    let r = &all[l.name];
    let named: Vec<(String, String)> = l.sources.iter().map(|(f, s)| (f.to_string(), s.to_string())).collect();
    (crate::descriptions::sources_in(r) == named).then(|| usable(r)).flatten()
}

/// Pano's sentences about every look, in [`LOOKS`] order, once each one is usable; None while
/// any look has none (about.rs then keeps its built-in paragraph).
pub fn look_facts() -> Option<Vec<String>> {
    let all: Value = serde_json::from_str(LOOK_FACTS).ok()?;
    LOOKS.iter().map(|l| look_fact(&all, l)).collect()
}

/// Pano's usable sentences about its chimes (chime.rs `ALL`), in that order, and the names of the
/// chimes that have none.
pub fn sound_facts() -> (Vec<String>, Vec<String>) {
    let all: Value = serde_json::from_str(SOUND_FACTS).unwrap_or_default();
    let (mut facts, mut none) = (Vec::new(), Vec::new());
    for s in crate::chime::ALL {
        let name = format!("{s:?}");
        match usable(&all[name.as_str()]) {
            Some(f) => facts.push(f),
            None => none.push(name),
        }
    }
    (facts, none)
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

    /// Whether a record was written for its code as it is in this checkout, read from the files.
    fn written_for_code_here(r: &Value) -> bool {
        let src = record_sources(r);
        !src.is_empty() && code_sha(&src).is_some_and(|h| Some(h.as_str()) == r["code_sha256"].as_str())
    }

    /// Nothing written for other code reaches users: the looks' sentences are used only when every
    /// look's was written for its code as it is now, and a sound's only when its own was. The rest
    /// are left out until the open model writes new ones, so releases never wait on the writing.
    #[test]
    fn only_sentences_written_for_this_code_are_used() {
        let looks: Value = serde_json::from_str(LOOK_FACTS).unwrap();
        let all_fresh = LOOKS.iter().all(|l| {
            let r = &looks[l.name];
            approved(r).is_some() && record_sources(r) == sources_of(l) && written_for_code_here(r)
        });
        assert!(all_fresh || look_facts().is_none(), "a look's sentence written for other code would be used");

        let sounds: Value = serde_json::from_str(SOUND_FACTS).unwrap();
        let (used, none) = sound_facts();
        for s in crate::chime::ALL {
            let name = format!("{s:?}");
            let r = &sounds[name.as_str()];
            if let Some(f) = approved(r).filter(|_| !written_for_code_here(r)) {
                assert!(!used.contains(&f), "{name}: its sentence was written for other code");
                assert!(none.contains(&name), "{name}: not named among the sounds with no sentence");
            }
        }
        assert_eq!(used.len() + none.len(), crate::chime::ALL.len());
    }

    /// Every chime Panoram plays is in chime.rs `ALL`, so each one's sentence is used or named
    /// as missing.
    #[test]
    fn every_chime_is_listed() {
        let text = std::fs::read_to_string(root().join("src/chime.rs")).unwrap();
        let body = crate::descriptions::code_of(&text, "let wav = match self {").unwrap();
        let sounds: Vec<&str> = body.lines().filter_map(|l| l.trim().strip_prefix("Sound::")?.split(' ').next()).collect();
        assert!(!sounds.is_empty());
        let listed: Vec<String> = crate::chime::ALL.iter().map(|s| format!("{s:?}")).collect();
        for s in sounds {
            assert!(listed.iter().any(|l| l == s), "chime.rs: Sound::{s} isn't in ALL");
        }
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
        let helpers = ["level_of", "read"];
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

    #[test]
    fn only_approved_sentences_are_used() {
        let r = |approved: bool, rejected: bool| serde_json::json!({ "fact": " A sentence. ", "approved": approved, "rejected": rejected });
        assert_eq!(approved(&r(true, false)).as_deref(), Some("A sentence."));
        assert_eq!(approved(&r(false, false)), None);
        assert_eq!(approved(&r(true, true)), None);
    }
}
