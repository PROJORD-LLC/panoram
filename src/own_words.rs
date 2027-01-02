//! How this user says words, so Pano says them the same way: a list of words, each with the
//! sounds Pano's voice makes for it (Kokoro's phonemes), heard from the user's own voice
//! (phones/). The first entry is their name, learned when they correct how Pano says it ("It's
//! pronounced Muhammad"); the spelling stays as it was. Pano's voice looks every word up here
//! before its pronunciation guide (voices.rs `phonemes`), wherever the word comes up.
//!
//! Kept on this computer only, never sent anywhere: own_words.json, locked with a key kept in the
//! system's credential store (lock.rs, vault.rs). Without the credential store it's kept in memory
//! until Panoram closes. "Forget my name" removes the name's entry; a new name replaces it.
//!
//! Beyond the name it learns from every sentence the person says to Pano (plan Y, step 1): a word
//! they say unlike the guide, heard the same way [`LEARN_AFTER`] times and most times it's heard,
//! gets their sounds ([`heard`]). What was heard meanwhile is kept in the same locked file, at most
//! [`HEARD_WORDS`] words.

use crate::lock;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The credential store entry for the file's key.
const KEY_ENTRY: &str = "own-words-key";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Word {
    /// As written ("Muhammad").
    pub word: String,
    /// The voice's phonemes, with stress ("muhˈammad").
    pub sounds: String,
    /// The user's name (or a part of it).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub name: bool,
}

/// How one word was heard said unlike the guide, before it's learned.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
struct Heard {
    word: String,
    /// Each way it was heard (the voice's phonemes, no stress), with how many times.
    ways: Vec<(String, u32)>,
    /// Times it was heard said like the guide.
    #[serde(default)]
    as_guide: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
struct List {
    words: Vec<Word>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    heard: Vec<Heard>,
}

/// Times a word must be heard the same way before Pano says it that way.
pub const LEARN_AFTER: u32 = 3;
/// The share of the times it's heard that way must reach, so one odd hearing never decides.
const LEARN_SHARE: f32 = 0.6;
/// Words kept while they're being heard; the longest unheard goes first.
pub const HEARD_WORDS: usize = 500;

#[derive(Serialize, Deserialize)]
struct OnDisk {
    locked: String,
}

pub fn path() -> PathBuf {
    crate::config::app_dir().join("own_words.json")
}

static CACHE: Mutex<Option<List>> = Mutex::new(None);
/// Sounds being tried out while Pano checks them with the user, before they're kept.
static TRIAL: Mutex<Option<Word>> = Mutex::new(None);

fn b64() -> base64::engine::GeneralPurpose {
    base64::engine::general_purpose::STANDARD
}

fn key(make: bool) -> Option<[u8; 32]> {
    let have = crate::vault::get(KEY_ENTRY).ok()?.and_then(|k| b64().decode(k.trim()).ok()?.try_into().ok());
    match have {
        Some(k) => Some(k),
        None if make => {
            let k = lock::new_key().ok()?;
            crate::vault::set(KEY_ENTRY, &b64().encode(k)).ok()?;
            Some(k)
        }
        None => None,
    }
}

fn read(at: &Path) -> List {
    let Ok(bytes) = std::fs::read(at) else { return List::default() };
    let Some(k) = key(false) else { return List::default() };
    serde_json::from_slice::<OnDisk>(&bytes)
        .ok()
        .and_then(|d| b64().decode(d.locked).ok())
        .and_then(|l| lock::unlock_bytes(&k, &l).ok())
        .and_then(|p| serde_json::from_slice(&p).ok())
        .unwrap_or_default()
}

fn write(at: &Path, list: &List) {
    if list.words.is_empty() && list.heard.is_empty() {
        forget_file(at);
        return;
    }
    let Some(k) = key(true) else { return };
    let Ok(plain) = serde_json::to_vec(list) else { return };
    let Ok(locked) = lock::lock_bytes(&k, &plain) else { return };
    let Ok(text) = serde_json::to_vec(&OnDisk { locked: b64().encode(locked) }) else { return };
    if let Some(d) = at.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let tmp = at.with_extension("part");
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(&tmp, at);
    }
}

fn forget_file(at: &Path) {
    lock::shred(at);
    lock::shred(&at.with_extension("part"));
    let _ = crate::vault::delete(KEY_ENTRY);
}

fn with<T>(f: impl FnOnce(&mut List) -> T, save: bool) -> T {
    if cfg!(test) {
        // Tests keep their list per thread, never in a file.
        return TEST_LIST.with(|l| f(&mut l.borrow_mut()));
    }
    let mut g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let list = g.get_or_insert_with(|| read(&path()));
    let out = f(list);
    if save {
        write(&path(), list);
    }
    out
}

thread_local! {
    static TEST_LIST: std::cell::RefCell<List> = std::cell::RefCell::new(List::default());
}

/// Forgets every pronunciation kept and the file's key ("Delete my data").
pub fn forget_all() {
    end_trial();
    if cfg!(test) {
        TEST_LIST.with(|l| *l.borrow_mut() = List::default());
        return;
    }
    let mut g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    *g = Some(List::default());
    forget_file(&path());
}

/// Keeps how a word is said, replacing what was kept for it.
pub fn set(word: &str, sounds: &str, name: bool) {
    let w = Word { word: word.to_string(), sounds: sounds.to_string(), name };
    with(
        |l| {
            l.words.retain(|x| !x.word.eq_ignore_ascii_case(word));
            // The name goes first.
            if name {
                l.words.insert(0, w);
            } else {
                l.words.push(w);
            }
        },
        true,
    );
}

/// One word of a sentence the person said, as heard: `sounds` the voice's phonemes without stress
/// (None: said like the guide), `guide` the guide's phonemes for it. Once it's been heard the same
/// way [`LEARN_AFTER`] times, and that way is most of the times it was heard, Pano says it so.
/// Returns the sounds when this hearing taught them.
pub fn heard(word: &str, sounds: Option<&str>, guide: &str) -> Option<String> {
    let word = word.to_lowercase();
    with(
        |l| {
            // The name is learned when it's corrected, and never changed from here.
            if l.words.iter().any(|w| w.name && w.word.eq_ignore_ascii_case(&word)) {
                return None;
            }
            let at = match l.heard.iter().position(|h| h.word == word) {
                Some(i) => i,
                None if sounds.is_none() => return None,
                None => {
                    if l.heard.len() >= HEARD_WORDS {
                        l.heard.remove(0);
                    }
                    l.heard.push(Heard { word: word.clone(), ..Default::default() });
                    l.heard.len() - 1
                }
            };
            // The most recently heard goes last, so the longest unheard goes first.
            let mut h = l.heard.remove(at);
            match sounds {
                None => h.as_guide += 1,
                Some(s) => match h.ways.iter_mut().find(|(w, _)| w == s) {
                    Some((_, n)) => *n += 1,
                    None => h.ways.push((s.to_string(), 1)),
                },
            }
            let all = h.as_guide + h.ways.iter().map(|(_, n)| n).sum::<u32>();
            let top = h.ways.iter().max_by_key(|(_, n)| *n).cloned();
            l.heard.push(h);
            let (s, n) = top?;
            if n < LEARN_AFTER || (n as f32) < LEARN_SHARE * all as f32 || Some(s.as_str()) != sounds {
                return None;
            }
            let said = crate::phones::map::with_stress(&s, guide);
            if l.words.iter().any(|w| w.word.eq_ignore_ascii_case(&word) && w.sounds == said) {
                return None;
            }
            l.words.retain(|w| !w.word.eq_ignore_ascii_case(&word));
            l.words.push(Word { word: word.clone(), sounds: said.clone(), name: false });
            Some(said)
        },
        true,
    )
}

/// Forgets the name's sounds ("forget my name").
pub fn forget_name() {
    with(|l| l.words.retain(|w| !w.name), true);
}

/// Keeps the name's sounds only for `name` (a new name: the old one's sounds no longer apply).
pub fn keep_name(name: &str) {
    with(|l| l.words.retain(|w| !w.name || crate::profile::same_name(&w.word, name)), true);
}

/// Tries sounds for a word until [`end_trial`]: Pano says it that way while checking with the user.
pub fn trial(word: &str, sounds: &str) {
    *TRIAL.lock().unwrap_or_else(|e| e.into_inner()) = Some(Word { word: word.to_string(), sounds: sounds.to_string(), name: true });
}

pub fn end_trial() {
    *TRIAL.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// The sounds for `word`, if they were learned or are being tried.
pub fn sounds_of(word: &str) -> Option<String> {
    if let Some(t) = TRIAL.lock().ok().and_then(|t| t.clone()).filter(|t| t.word.eq_ignore_ascii_case(word)) {
        return Some(t.sounds);
    }
    with(|l| l.words.iter().find(|w| w.word.eq_ignore_ascii_case(word)).map(|w| w.sounds.clone()), false)
}

/// A piece of text to speak: words as written, or a word's learned sounds.
#[derive(Debug, PartialEq, Clone)]
pub enum Piece {
    Text(String),
    Sounds { word: String, sounds: String },
}

/// `text` with every word that has learned sounds taken out as [`Piece::Sounds`], whole words only
/// ("Muhammad's" is the name's sounds and a z).
pub fn split(text: &str) -> Vec<Piece> {
    if with(|l| l.words.is_empty(), false) && TRIAL.lock().map(|t| t.is_none()).unwrap_or(true) {
        return vec![Piece::Text(text.to_string())];
    }
    let mut out = vec![];
    let mut plain = String::new();
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut i = 0;
    while i < chars.len() {
        let (start, c) = chars[i];
        if !c.is_alphabetic() || (i > 0 && chars[i - 1].1.is_alphanumeric()) {
            plain.push(c);
            i += 1;
            continue;
        }
        // A name of more than one word ("Mary Kate"), said whole.
        if let Some((word, sounds)) = longer_at(&text[start..]) {
            if !plain.is_empty() {
                out.push(Piece::Text(std::mem::take(&mut plain)));
            }
            let end = start + word.len();
            out.push(Piece::Sounds { word, sounds });
            while i < chars.len() && chars[i].0 < end {
                i += 1;
            }
            continue;
        }
        // A word: letters, and hyphens or apostrophes between letters.
        let mut j = i;
        while j < chars.len() && (chars[j].1.is_alphabetic() || ((chars[j].1 == '-' || chars[j].1 == '\'' || chars[j].1 == '\u{2019}') && chars.get(j + 1).is_some_and(|n| n.1.is_alphabetic()))) {
            j += 1;
        }
        let end = chars.get(j).map(|c| c.0).unwrap_or(text.len());
        let word = &text[start..end];
        let (stem, tail) = match word.strip_suffix("'s").or_else(|| word.strip_suffix("\u{2019}s")) {
            Some(s) => (s, true),
            None => (word, false),
        };
        match sounds_of(word).map(|s| (s, false)).or_else(|| if tail { sounds_of(stem).map(|s| (s, true)) } else { None }) {
            Some((sounds, possessive)) => {
                if !plain.is_empty() {
                    out.push(Piece::Text(std::mem::take(&mut plain)));
                }
                let sounds = if possessive { format!("{sounds}{}", possessive_ending(&sounds)) } else { sounds };
                out.push(Piece::Sounds { word: word.to_string(), sounds });
            }
            None => plain.push_str(word),
        }
        i = j;
    }
    if !plain.is_empty() {
        out.push(Piece::Text(plain));
    }
    out
}

/// A learned entry of more than one word that `rest` starts with, as written there.
fn longer_at(rest: &str) -> Option<(String, String)> {
    let mut all: Vec<Word> = with(|l| l.words.iter().filter(|w| w.word.contains(' ')).cloned().collect(), false);
    all.extend(TRIAL.lock().ok().and_then(|t| t.clone()).filter(|t| t.word.contains(' ')));
    all.into_iter().find_map(|w| {
        let n = w.word.len();
        let head = rest.get(..n)?;
        let after = rest[n..].chars().next();
        (head.eq_ignore_ascii_case(&w.word) && !after.is_some_and(char::is_alphanumeric)).then(|| (head.to_string(), w.sounds))
    })
}

/// The 's ending after these sounds: "ɪz" after a hiss, "s" after a breathed sound, else "z".
fn possessive_ending(sounds: &str) -> &'static str {
    match sounds.chars().last() {
        Some('s' | 'z' | 'ʃ' | 'ʒ' | 'ʧ' | 'ʤ') => "ɪz",
        Some('p' | 't' | 'k' | 'f' | 'θ') => "s",
        _ => "z",
    }
}

/// `text` for English pronunciation, with each learned word as a marker the guide says exactly
/// ("[Muhammad](/muhˈammad/)", pronounce/g2p.rs). None when no word in it has learned sounds.
pub fn marked(text: &str) -> Option<String> {
    let pieces = split(text);
    if !pieces.iter().any(|p| matches!(p, Piece::Sounds { .. })) {
        return None;
    }
    Some(
        pieces
            .into_iter()
            .map(|p| match p {
                Piece::Text(t) => t,
                Piece::Sounds { word, sounds } => format!("[{word}](/{sounds}/)"),
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn learned_words_are_said_their_way() {
        TEST_LIST.with(|l| *l.borrow_mut() = List::default());
        assert_eq!(split("Hi Muhammad."), vec![Piece::Text("Hi Muhammad.".into())]);
        assert_eq!(marked("Hi Muhammad."), None);
        set("Muhammad", "muhˈammad", true);
        assert_eq!(marked("Nice to meet you, Muhammad.").as_deref(), Some("Nice to meet you, [Muhammad](/muhˈammad/)."));
        assert_eq!(marked("muhammad's files").as_deref(), Some("[muhammad's](/muhˈammadz/) files"));
        // Whole words only.
        assert_eq!(marked("Muhammadan"), None);
        // A new name forgets the old one's sounds.
        set("Priya", "pɹˈija", false);
        keep_name("Muhammad");
        assert!(sounds_of("Muhammad").is_some());
        keep_name("Omar");
        assert_eq!(sounds_of("Muhammad"), None);
        assert_eq!(sounds_of("priya").as_deref(), Some("pɹˈija"));
        // "Delete my data" forgets every word.
        forget_all();
        assert_eq!(sounds_of("priya"), None);
        set("Priya", "pɹˈija", false);
        // The name goes first.
        set("Omar", "ʔˈumar", true);
        assert_eq!(TEST_LIST.with(|l| l.borrow().words[0].word.clone()), "Omar");
        // Tried out before it's kept.
        trial("Jordan", "ʤˈordan");
        assert_eq!(sounds_of("Jordan").as_deref(), Some("ʤˈordan"));
        end_trial();
        assert_eq!(sounds_of("Jordan"), None);
        set("Mary Kate", "mˈɛɹi kAt", true);
        assert_eq!(marked("Hi Mary Kate!").as_deref(), Some("Hi [Mary Kate](/mˈɛɹi kAt/)!"));
    }

    #[test]
    fn a_word_said_the_same_way_often_is_learned() {
        TEST_LIST.with(|l| *l.borrow_mut() = List::default());
        let guide = "tˈəmAɾO";
        assert_eq!(heard("tomato", Some("təmɑtO"), guide), None);
        assert_eq!(heard("Tomato", Some("təmɑtO"), guide), None);
        assert_eq!(heard("tomato", Some("təmɑtO"), guide).as_deref(), Some("tˈəmɑtO"), "the third time");
        assert_eq!(sounds_of("tomato").as_deref(), Some("tˈəmɑtO"));
        // Heard like the guide more often than not: not learned.
        heard("water", Some("wɔtə"), "wˈɔɾəɹ");
        for _ in 0..3 {
            heard("water", None, "wˈɔɾəɹ");
        }
        heard("water", Some("wɔtə"), "wˈɔɾəɹ");
        assert_eq!(heard("water", Some("wɔtə"), "wˈɔɾəɹ"), None, "3 of 6 times is not most");
        // The name stays as it was corrected.
        set("Priya", "pɹˈija", true);
        for _ in 0..4 {
            assert_eq!(heard("priya", Some("pɹaɪə"), "pɹˈija"), None);
        }
        assert_eq!(sounds_of("priya").as_deref(), Some("pɹˈija"));
        // At most HEARD_WORDS words wait; the longest unheard goes first.
        for i in 0..HEARD_WORDS {
            heard(&format!("w{i}"), Some("x"), "y");
        }
        assert_eq!(TEST_LIST.with(|l| l.borrow().heard.len()), HEARD_WORDS);
        assert!(TEST_LIST.with(|l| !l.borrow().heard.iter().any(|h| h.word == "water")));
        forget_all();
        assert!(TEST_LIST.with(|l| l.borrow().heard.is_empty()));
    }

    #[test]
    fn kept_locked_on_disk() {
        let dir = std::env::temp_dir().join(format!("own-words-{}", std::process::id()));
        let at = dir.join("own_words.json");
        let list = List { words: vec![Word { word: "Muhammad".into(), sounds: "muhˈammad".into(), name: true }], heard: vec![] };
        write(&at, &list);
        let text = std::fs::read_to_string(&at).unwrap();
        assert!(!text.contains("Muhammad") && !text.contains("muh"), "{text}");
        assert_eq!(read(&at), list);
        // Emptied: the file and its key go.
        write(&at, &List::default());
        assert!(!at.exists());
        assert!(crate::vault::get(KEY_ENTRY).unwrap().is_none());
        let _ = std::fs::remove_dir_all(dir);
    }
}
