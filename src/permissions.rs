//! What a widget or connector may do, in plain words, and which items Projord approved for "Can
//! interrupt" (owner, Dec 23, 2026). A copy, word for word, of the one source: the projord repo's
//! `js/data/connectors.js` (`PERMISSIONS`, `PERMISSION_STATES`, `ITEM_PERMISSIONS`), which
//! Connections on accounts.projord.com and each connector's terms page use too. Change the words
//! there first; projord's `npm run check:permissions` fails while this copy differs.
//!
//! - `can-interrupt` is the only one that needs a yes (interruptions.rs). An item not in
//!   [`ITEM_PERMISSIONS`] can never have it: not one added by web address, not anything unreviewed,
//!   whatever the person says.
//! - The other four come from a downloaded widget's signed manifest (its outputs `say`, `sound`,
//!   `save`, its input `pointer`) and are part of installing it.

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
    Permission { id: "uses-pointer", name: "Uses the mouse", meaning: "Takes the mouse or touch while it's on screen." },
    Permission { id: "saves", name: "Saves progress", meaning: "Keeps its own saved progress on this computer." },
];

/// Can interrupt's states, by id, with their words.
pub const STATES: &[(&str, &str)] = &[("not-asked", "Not asked yet"), ("allowed", "Allowed"), ("turned-off", "Turned off")];

/// One alert type an item may raise: its id, its name, and (for an item not made by Projord) its
/// sound's file and SHA-256, reviewed with it.
pub struct Alert {
    pub id: &'static str,
    /// Its name as Connections and the guide show it.
    #[allow(dead_code)]
    pub name: &'static str,
    pub sound: &'static str,
    pub sha256: &'static str,
}

/// An item Projord reviewed and approved, with what it may do.
pub struct ItemPermission {
    /// Its id among the installed items (`connector:clock`, `widget:pool`).
    pub item: &'static str,
    pub name: &'static str,
    /// Made by Projord.
    pub own: bool,
    /// May send live events through Projord (needs a key).
    pub live: bool,
    pub permissions: &'static [&'static str],
    pub alerts: &'static [Alert],
}

pub const ITEM_PERMISSIONS: &[ItemPermission] = &[ItemPermission {
    item: "connector:clock",
    name: "Clock",
    own: true,
    live: false,
    permissions: &["can-interrupt"],
    alerts: &[Alert { id: "alarm", name: "Alarm", sound: "", sha256: "" }, Alert { id: "timer", name: "Timer", sound: "", sha256: "" }],
}];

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
pub fn approved(item: &str) -> Option<&'static ItemPermission> {
    ITEM_PERMISSIONS.iter().find(|i| i.item == item)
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

    /// The reviewed list is well formed: known permissions, alert ids in shape, at most eight, and
    /// an item not made by Projord carries each alert's sound and its SHA-256.
    #[test]
    fn the_reviewed_list_is_well_formed() {
        for i in ITEM_PERMISSIONS {
            assert!(i.permissions.iter().all(|p| get(p).is_some()), "{}", i.item);
            assert!(i.alerts.len() <= ALERTS_MAX && i.alerts.iter().all(|a| alert_id_ok(a.id)), "{}", i.item);
            if !i.own {
                assert!(i.alerts.iter().all(|a| !a.sound.is_empty() && a.sha256.len() == 64), "{}", i.item);
            }
        }
        assert!(alert_id_ok("arrival") && alert_id_ok("gate-change") && !alert_id_ok("Arrival") && !alert_id_ok("1x") && !alert_id_ok(&"a".repeat(33)));
    }

    #[test]
    fn widget_permissions_come_from_its_manifest() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(of_widget(&s(&["pointer", "saved"]), &s(&["draw", "say", "sound", "move", "save"])), vec!["speaks", "plays-sounds", "saves", "uses-pointer"]);
        assert!(of_widget(&[], &s(&["draw"])).is_empty());
    }
}
