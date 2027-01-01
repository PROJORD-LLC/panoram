//! What a widget or connector may do, in plain words, and which items Projord approved for "Can
//! interrupt" (owner, Dec 23, 2026). The words (`PERMISSIONS`, `STATES`) are a copy, word for word,
//! of the projord repo's `js/data/connectors.js`, which Connections on accounts.projord.com uses
//! too; projord's `npm run check:permissions` fails while they differ.
//!
//! The reviewed list ([`items`]) is data that changes without a Panoram release: the signed
//! `permissions` file in the data group (packs.rs), made from projord's `ITEM_PERMISSIONS` and
//! signed in projord's publish (plan AG3). The copy built into the app
//! (`assets/data/permissions.json`, refreshed from the live signed file by the release build,
//! scripts/data-builtin.mjs) is the fallback: offline, first start, a file refused.
//!
//! - `can-interrupt` is the only one that needs a yes (interruptions.rs). An item not in the
//!   reviewed list can never have it: not one added by web address, not anything unreviewed,
//!   whatever the person says.
//! - The other four come from a downloaded widget's signed manifest (its outputs `say`, `sound`,
//!   `save`, its input `pointer`) and are part of installing it.

use serde::Deserialize;
use std::sync::{Arc, Mutex};

/// One permission: its id, its name and what it means, as people read and hear them.
pub struct Permission {
    pub id: &'static str,
    pub name: &'static str,
    pub meaning: &'static str,
}

pub const PERMISSIONS: &[Permission] = &[
    Permission { id: "can-interrupt", name: "Can interrupt", meaning: "Can get your attention while Pano is asleep: Pano shows it, plays its alert sound and says its name." },
    Permission { id: "speaks", name: "Speaks", meaning: "Has Pano say its own lines." },
    Permission { id: "plays-sounds", name: "Plays sounds", meaning: "Plays sounds from its own files." },
    Permission { id: "uses-pointer", name: "Responds to clicks", meaning: "Reacts to your clicks and taps inside its own box." },
    Permission { id: "saves", name: "Saves progress", meaning: "Keeps its own saved progress on this computer." },
];

/// Can interrupt's states, by id, with their words.
pub const STATES: &[(&str, &str)] = &[("not-asked", "Not asked yet"), ("allowed", "Allowed"), ("turned-off", "Turned off")];

/// One alert type an item may raise: its id, its name, and (for an item not made by Projord) its
/// sound's file and SHA-256, reviewed with it.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Alert {
    pub id: String,
    /// Its name as Connections and the guide show it.
    #[allow(dead_code)]
    pub name: String,
    #[serde(default)]
    pub sound: String,
    #[serde(default)]
    pub sha256: String,
}

/// An item Projord reviewed and approved, with what it may do.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct ItemPermission {
    /// Its id among the installed items (`connector:clock`, `widget:sketch`).
    pub item: String,
    pub name: String,
    /// Made by Projord.
    #[serde(default)]
    pub own: bool,
    /// May send live events through Projord (needs a key).
    #[serde(default)]
    pub live: bool,
    #[serde(default)]
    pub permissions: Vec<String>,
    #[serde(default)]
    pub alerts: Vec<Alert>,
}

impl ItemPermission {
    pub fn has(&self, permission: &str) -> bool {
        self.permissions.iter().any(|p| p == permission)
    }
}

#[derive(Deserialize)]
struct List {
    items: Vec<ItemPermission>,
}

/// The reviewed list built into the app.
const BUILT_IN: &str = include_str!("../assets/data/permissions.json");

/// The reviewed list in `text`, when it reads and every entry is well formed; else None, and the
/// whole file is refused (never part of it).
fn parse(text: &str) -> Option<Vec<ItemPermission>> {
    let list: List = serde_json::from_str(text).ok()?;
    list.items.iter().all(well_formed).then_some(list.items)
}

/// Known permissions, an item id of the allowed shape, alert ids in shape and at most eight, and an
/// item not made by Projord carrying each alert's sound file and its SHA-256.
fn well_formed(i: &ItemPermission) -> bool {
    let id_ok = |s: &str| !s.is_empty() && s.split('-').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()));
    let item_ok = i.item.strip_prefix("connector:").or_else(|| i.item.strip_prefix("widget:")).is_some_and(id_ok);
    let sound_ok = |a: &Alert| !a.sound.is_empty() && !a.sound.contains(['/', '\\']) && !a.sound.starts_with('.') && a.sha256.len() == 64 && a.sha256.bytes().all(|b| b.is_ascii_hexdigit());
    item_ok
        && !i.name.trim().is_empty()
        && i.permissions.iter().all(|p| get(p).is_some())
        && i.alerts.len() <= ALERTS_MAX
        && i.alerts.iter().all(|a| alert_id_ok(&a.id))
        && (i.own || i.alerts.iter().all(sound_ok))
}

/// The reviewed list as read, with the update path's generation it was read at.
static READ: Mutex<Option<(u64, Arc<Vec<ItemPermission>>)>> = Mutex::new(None);

/// The reviewed list in use: the signed file from the update path when one is here and reads, else
/// the copy built into the app. Read again when the update path's generation moves.
pub fn items() -> Arc<Vec<ItemPermission>> {
    let generation = crate::updates::generation();
    let mut g = READ.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, list)) = g.as_ref() {
        if *at == generation {
            return list.clone();
        }
    }
    let list = Arc::new(crate::packs::permissions().and_then(|t| parse(&t)).unwrap_or_else(built_in));
    *g = Some((generation, list.clone()));
    list
}

fn built_in() -> Vec<ItemPermission> {
    parse(BUILT_IN).unwrap_or_default()
}

pub const CAN_INTERRUPT: &str = "can-interrupt";

/// A permission's words by id.
pub fn get(id: &str) -> Option<&'static Permission> {
    PERMISSIONS.iter().find(|p| p.id == id)
}

/// A state's words by id.
pub fn state_words(id: &str) -> &'static str {
    STATES.iter().find(|(s, _)| *s == id).map_or("Not asked yet", |(_, w)| w)
}

/// What Projord approved for this item, if anything.
pub fn approved(item: &str) -> Option<ItemPermission> {
    items().iter().find(|i| i.item == item).cloned()
}

/// Whether an alert id has the allowed shape: a lowercase letter, then up to 31 lowercase
/// letters, digits or dashes.
pub fn alert_id_ok(id: &str) -> bool {
    let mut c = id.chars();
    c.next().is_some_and(|f| f.is_ascii_lowercase()) && id.len() <= 32 && c.all(|x| x.is_ascii_lowercase() || x.is_ascii_digit() || x == '-')
}

/// The most alert types one item may declare.
pub const ALERTS_MAX: usize = 8;

/// The permissions a downloaded widget's manifest gives it, by permission id.
pub fn of_widget(inputs: &[String], outputs: &[String]) -> Vec<&'static str> {
    let mut out = vec![];
    for (from, id) in [("say", "speaks"), ("sound", "plays-sounds"), ("save", "saves")] {
        if outputs.iter().any(|o| o == from) {
            out.push(id);
        }
    }
    if inputs.iter().any(|i| i == "pointer") {
        out.push("uses-pointer");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The built-in reviewed list reads and is well formed, and Clock is in it (Pano's alarms and
    /// timers interrupt through it).
    #[test]
    fn the_built_in_list_is_well_formed() {
        let list = parse(BUILT_IN).expect("assets/data/permissions.json reads and is well formed");
        assert!(list.iter().any(|i| i.item == "connector:clock" && i.own && i.has(CAN_INTERRUPT)));
        assert!(alert_id_ok("arrival") && alert_id_ok("gate-change") && !alert_id_ok("Arrival") && !alert_id_ok("1x") && !alert_id_ok(&"a".repeat(33)));
    }

    /// A signed file with one bad entry is refused whole, so the built-in list stays in use.
    #[test]
    fn a_file_with_a_bad_entry_is_refused_whole() {
        let good = r#"{"item":"connector:clock","name":"Clock","own":true,"permissions":["can-interrupt"],"alerts":[{"id":"alarm","name":"Alarm"}]}"#;
        assert_eq!(parse(&format!(r#"{{"items":[{good}]}}"#)).map(|l| l.len()), Some(1));
        for bad in [
            r#"{"item":"connector:x","name":"X","permissions":["can-do-anything"]}"#,
            r#"{"item":"connector:x","name":"X","permissions":["can-interrupt"],"alerts":[{"id":"ring","name":"Ring"}]}"#,
            r#"{"item":"connector:x","name":"X","permissions":["can-interrupt"],"alerts":[{"id":"ring","name":"Ring","sound":"../ring.flac","sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}]}"#,
            r#"{"item":"program:x","name":"X"}"#,
            r#"{"item":"connector:x","name":"X","own":true,"alerts":[{"id":"A","name":"A"}]}"#,
        ] {
            assert_eq!(parse(&format!(r#"{{"items":[{good},{bad}]}}"#)), None, "{bad}");
        }
        assert_eq!(parse("not json"), None);
        let reviewed = r#"{"item":"connector:flights","name":"Flights","live":true,"permissions":["can-interrupt"],"alerts":[{"id":"gate-change","name":"Gate change","sound":"gate.flac","sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}]}"#;
        assert!(parse(&format!(r#"{{"items":[{good},{reviewed}]}}"#)).is_some());
    }

    #[test]
    fn widget_permissions_come_from_its_manifest() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(of_widget(&s(&["pointer", "saved"]), &s(&["draw", "say", "sound", "move", "save"])), vec!["speaks", "plays-sounds", "saves", "uses-pointer"]);
        assert!(of_widget(&[], &s(&["draw"])).is_empty());
    }
}
