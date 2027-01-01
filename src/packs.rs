//! Panoram's own packs: what it shows, says and plays, changed without a release (plan AH). Each
//! is a signed item on the one update path (updates.rs), fetched on its events without being asked
//! for, and in use at once; what's built into the app is the fallback (offline, first start, a
//! pack refused or withdrawn).
//!
//! - `text-<language>`: Pano's lines in that language (`lines.tsv`, as `src/lang/<code>.tsv`), in
//!   the data group. English's table holds only lines changed from the code's own words.
//! - `looks`: the style set's colours and opacities (`looks.json`, as `assets/projord-look.json`),
//!   in the data group. Sizes stay built in: the widget packs get them with their data.
//! - `sounds`: chimes (`<sound>.flac`), in the data group.
//! - `permissions`: the reviewed list of what connectors and widgets may do (`permissions.json`,
//!   permissions.rs), in the data group; made and signed in projord's publish, not here.
//! - `pano-<widget>`: a widget drawn by a signed sandboxed module instead of its built-in code
//!   (widgets/packed.rs), in the widgets group.
//!
//! The sources of all but `permissions` are in this repo; CI on main signs a pack whose files
//! changed and publishes it (.github/workflows/packs-publish.yml), after the tests that check them
//! pass.

use crate::updates::{self, Group, DATA, WIDGETS};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// The data packs besides each language's lines.
pub const LOOKS: &str = "looks";
pub const SOUNDS: &str = "sounds";
pub const PERMISSIONS: &str = "permissions";

/// Every pack Panoram fetches: its group and name.
pub fn all() -> Vec<(&'static Group, String)> {
    let mut v: Vec<(&'static Group, String)> = crate::lang::LANGUAGES.iter().map(|l| (&DATA, text_pack(l.code))).collect();
    v.push((&DATA, LOOKS.into()));
    v.push((&DATA, SOUNDS.into()));
    v.push((&DATA, PERMISSIONS.into()));
    v.extend(crate::widgets::packed::NAMES.iter().map(|n| (&WIDGETS, n.to_string())));
    v
}

/// The text pack's name for a language code: "text-en", "text-pt-br".
pub fn text_pack(code: &str) -> String {
    format!("text-{}", code.to_lowercase())
}

/// What was read from packs, with the update path's generation it was read at.
struct Cache {
    generation: u64,
    text: HashMap<String, Option<&'static str>>,
    sounds: HashMap<String, Option<Arc<Vec<u8>>>>,
    looks: Option<Option<Arc<String>>>,
}

static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

/// Each language's lines as last read, kept for the run: read again on a new version, and the same
/// text is the same place in memory, so what's built from it is built once.
static LINES: Mutex<Vec<(String, &'static str)>> = Mutex::new(Vec::new());

fn with<T>(f: impl FnOnce(&mut Cache) -> T) -> T {
    let mut g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let generation = updates::generation();
    if g.as_ref().is_none_or(|c| c.generation != generation) {
        *g = Some(Cache { generation, text: HashMap::new(), sounds: HashMap::new(), looks: None });
    }
    f(g.as_mut().expect("set above"))
}

/// The lines pack for a language, when one is in use: "English line\tline" a line. Read once per
/// version (kept for the run, as the built-in tables are).
pub fn text(code: &str) -> Option<&'static str> {
    with(|c| {
        *c.text.entry(code.to_string()).or_insert_with(|| {
            let bytes = updates::pack_file(&DATA, &text_pack(code), "lines.tsv")?;
            let s = String::from_utf8(bytes).ok()?;
            let mut kept = LINES.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(k) = kept.iter().find(|k| k.0 == code && k.1 == s) {
                return Some(k.1);
            }
            let leaked: &'static str = Box::leak(s.into_boxed_str());
            kept.retain(|k| k.0 != code);
            kept.push((code.to_string(), leaked));
            Some(leaked)
        })
    })
}

/// A chime from the sounds pack, when it has one: `<name>.flac`.
pub fn sound(name: &str) -> Option<Arc<Vec<u8>>> {
    with(|c| c.sounds.entry(name.to_string()).or_insert_with(|| updates::pack_file(&DATA, SOUNDS, &format!("{name}.flac")).map(Arc::new)).clone())
}

/// The looks pack's file (as assets/projord-look.json), when one is in use.
pub fn looks() -> Option<Arc<String>> {
    with(|c| c.looks.get_or_insert_with(|| updates::pack_file(&DATA, LOOKS, "looks.json").and_then(|b| String::from_utf8(b).ok()).map(Arc::new)).clone())
}

/// The permissions file (as assets/data/permissions.json), when one is in use. Read by
/// permissions.rs, which keeps what it read per generation.
pub fn permissions() -> Option<String> {
    updates::pack_file(&DATA, PERMISSIONS, "permissions.json").and_then(|b| String::from_utf8(b).ok())
}
