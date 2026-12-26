//! The pronunciation dictionaries, read from the voice's folder rather than built into the program.
//! Only misaki's gold dictionaries are used: the silver ones were made with espeak-ng (GPL).

use crate::pronounce::lexicon::PhonemeEntry;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

static DIR: OnceLock<PathBuf> = OnceLock::new();

/// Where the dictionaries and the tagger live. Set once, before the first [`crate::pronounce::G2P`].
pub fn set_dir(dir: &Path) {
    let _ = DIR.set(dir.to_path_buf());
}

/// The voice's folder (voices.rs sets it); earlier versions kept a copy in `models/pronounce`,
/// removed at start once the voice's folder has the same files (items.rs).
pub fn dir() -> PathBuf {
    DIR.get().cloned().unwrap_or_else(crate::voices::dir)
}

pub fn read(name: &str) -> Result<Vec<u8>, String> {
    read_in(&dir(), name)
}

/// A data file in `dir`: its gzipped copy (`<name>.gz`, what's downloaded now) when that's
/// there, else the file as earlier versions downloaded it.
pub fn read_in(dir: &Path, name: &str) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let gz = dir.join(format!("{name}.gz"));
    if let Ok(f) = std::fs::File::open(&gz) {
        let mut out = Vec::with_capacity(f.metadata().map_or(0, |m| m.len() as usize * 4));
        flate2::read::GzDecoder::new(std::io::BufReader::new(f)).read_to_end(&mut out).map_err(|e| format!("{}: {e}", gz.display()))?;
        return Ok(out);
    }
    let path = dir.join(name);
    std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))
}

fn load(name: &str) -> Result<HashMap<String, PhonemeEntry>, String> {
    serde_json::from_slice(&read(name)?).map_err(|e| format!("{name}: {e}"))
}

/// Projord's own names, as the owner says them (picked by ear, Dec 20, 2026): word, American,
/// British. "Panoram" is PAN-uh-ram; "Projord" is PRO-jord.
pub const OWN_WORDS: &[(&str, &str, &str)] = &[
    ("Panoram", "pˈænəɹˌæm", "pˈanəɹˌam"),
    ("Pano", "pˈænO", "pˈanQ"),
    ("Projord", "pɹˈOʤˌɔɹd", "pɹˈQʤˌɔːd"),
    ("Panomus", "pˈænəməs", "pˈanəməs"),
];

pub fn load_gold(british: bool) -> Result<HashMap<String, PhonemeEntry>, String> {
    let mut gold = load(if british { "gb_gold.json" } else { "us_gold.json" })?;
    for (word, us, gb) in OWN_WORDS {
        gold.insert(word.to_string(), PhonemeEntry::Simple(if british { gb } else { us }.to_string()));
    }
    Ok(gold)
}
