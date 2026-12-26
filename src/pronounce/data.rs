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
    parse_gold(&read(name)?).map_err(|e| format!("{name}: {e}"))
}

/// A gold dictionary's JSON, read straight into its entries: a word's value is its phonemes, or
/// its phonemes by part of speech. Gives what serde's untagged `PhonemeEntry` gives, without
/// buffering every value first (about a third less time).
fn parse_gold(bytes: &[u8]) -> Result<HashMap<String, PhonemeEntry>, serde_json::Error> {
    use serde::de::{DeserializeSeed, Deserializer, MapAccess, Visitor};
    use std::fmt;
    struct Entry;
    impl<'de> Visitor<'de> for Entry {
        type Value = PhonemeEntry;
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("phonemes, or phonemes by part of speech")
        }
        fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<PhonemeEntry, E> {
            Ok(PhonemeEntry::Simple(v.to_string()))
        }
        fn visit_string<E: serde::de::Error>(self, v: String) -> Result<PhonemeEntry, E> {
            Ok(PhonemeEntry::Simple(v))
        }
        fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<PhonemeEntry, A::Error> {
            let mut tags = HashMap::with_capacity(m.size_hint().unwrap_or(4));
            while let Some((k, v)) = m.next_entry::<String, Option<String>>()? {
                tags.insert(k, v);
            }
            Ok(PhonemeEntry::Tagged(tags))
        }
    }
    impl<'de> DeserializeSeed<'de> for Entry {
        type Value = PhonemeEntry;
        fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<PhonemeEntry, D::Error> {
            d.deserialize_any(Entry)
        }
    }
    struct Gold;
    impl<'de> Visitor<'de> for Gold {
        type Value = HashMap<String, PhonemeEntry>;
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("a gold dictionary")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<Self::Value, A::Error> {
            let mut out = HashMap::with_capacity(m.size_hint().unwrap_or(100_000));
            while let Some(k) = m.next_key::<String>()? {
                let v = m.next_value_seed(Entry)?;
                out.insert(k, v);
            }
            Ok(out)
        }
    }
    serde_json::Deserializer::from_slice(bytes).deserialize_map(Gold)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn same(a: &PhonemeEntry, b: &PhonemeEntry) -> bool {
        match (a, b) {
            (PhonemeEntry::Simple(x), PhonemeEntry::Simple(y)) => x == y,
            (PhonemeEntry::Tagged(x), PhonemeEntry::Tagged(y)) => x == y,
            _ => false,
        }
    }

    /// The direct reader gives what serde's untagged reading gives, on a small dictionary and, when
    /// the voice's files are here, on both gold dictionaries (with the time each takes).
    #[test]
    fn gold_reads_as_serde_would() {
        let small = br#"{"a": "\u0250", "read": {"VBD": "\u0279\u02c8\u025bd", "DEFAULT": "\u0279\u02c8id", "NOUN": null}, "x": "\u02c8\u025bks"}"#;
        let want: HashMap<String, PhonemeEntry> = serde_json::from_slice(small).unwrap();
        let got = parse_gold(small).unwrap();
        assert!(want.len() == got.len() && want.iter().all(|(k, v)| same(v, &got[k])));
        assert!(parse_gold(b"[1]").is_err() && parse_gold(br#"{"a": 1}"#).is_err());
        for name in ["us_gold.json", "gb_gold.json"] {
            let Ok(bytes) = read(name) else { continue };
            let t = std::time::Instant::now();
            let want: HashMap<String, PhonemeEntry> = serde_json::from_slice(&bytes).unwrap();
            let serde_ms = t.elapsed().as_secs_f32() * 1000.0;
            let t = std::time::Instant::now();
            let got = parse_gold(&bytes).unwrap();
            let direct_ms = t.elapsed().as_secs_f32() * 1000.0;
            assert!(want.len() == got.len() && want.iter().all(|(k, v)| same(v, &got[k])), "{name}");
            println!("{name}: {} words; serde untagged {serde_ms:.0} ms, direct {direct_ms:.0} ms", got.len());
        }
    }
}
