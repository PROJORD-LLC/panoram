//! The languages Pano speaks (plan part I). Each language is one table in its own file: what it's
//! called, how Whisper and Kokoro handle it, Pano's voices in it, the short phrases checked on this
//! computer before the router (stop, turn off, sleep, quiet, clear, move, yes and no), and Pano's
//! lines in it (`text/<code>.tsv`). Adding a language is adding a file here and its line table;
//! nothing else names a language.
//!
//! English is the language the code is written in: its phrases are the matchers' own lists
//! (router.rs and the rest), and its lines are the strings in the code. Another language's phrases
//! say which English phrase they mean ([`canonical`]), and its lines are looked up by the English
//! line when they're shown or spoken ([`tr`]). With English chosen, neither does anything.
//!
//! Pano answers each sentence in the language it was said in (owner, Dec 23, 2026). Whisper
//! names the language of each sentence and how sure it is (whisper.rs `detect`); [`hear_in`]
//! picks the language to hear it and answer in: the one said when Whisper is at least
//! [`SWITCH_AT`] sure and the sentence has at least [`SWITCH_VOICED_MS`] of voice (short words
//! like "okay" or "Chrome" are the same in every language), else the conversation's, else the
//! default (the language picked in the
//! settings or by "speak Spanish": the computer's own at first, or English). That language is
//! [`current`], so the reply, the bar's text, the spoken lines and Pano's voice all follow it.
//! Setup, before an AI is connected, stays in the default ([`follow`] is off until then): its
//! small model knows set phrases only.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

mod en;
mod es;
mod fr;
mod hi;
mod it;
mod ja;
mod pt;
mod zh;

#[cfg(test)]
pub(crate) mod check;
#[cfg(test)]
mod calibration;

/// A move of Pano's bar, word by word: the English word each of these words stands for, so the
/// English matcher (router.rs `bar_command`) reads the sentence.
pub type Gloss = &'static [(&'static str, &'static str)];

pub struct Language {
    /// Its code, as saved in the settings: "en", "es", "pt-BR".
    pub code: &'static str,
    /// Whisper's language token, without the brackets: "pt" for Brazilian Portuguese.
    pub whisper: &'static str,
    /// Its name in English and in itself.
    pub english_name: &'static str,
    pub own_name: &'static str,
    /// Words people use for it, in any of Pano's languages, lower-case ("spanish", "español",
    /// "espagnol", "スペイン語"). Picking a language by voice looks for these.
    pub names: &'static [&'static str],
    /// The computer's language settings it matches ("es" matches "es-MX"; "pt-BR" only Brazil).
    pub locales: &'static [&'static str],
    /// Words are written with spaces between them (false for Japanese and Mandarin).
    pub spaced: bool,
    /// Pano's voices in it (voices.rs ids), the first the default.
    pub voices: &'static [&'static str],
    /// What Whisper is shown as "previous text" in this language: a few typical commands, which
    /// bias it towards command words. Empty: none.
    pub hint: &'static str,
    /// Words said around a short phrase that don't change it ("hey Pano, …, please").
    pub filler: &'static [&'static str],
    /// Short phrases, each with the English phrase it means (one the English matchers know).
    pub phrases: &'static [(&'static str, &'static str)],
    /// Any of these words in an answer makes it a no (the guard's question).
    pub no_words: &'static [&'static str],
    /// Words that ask to switch language ("speak", "habla", "parle", "话"): with a language's
    /// name, the request is a switch.
    pub switch_words: &'static [&'static str],
    /// The bar's move words (see [`Gloss`]).
    pub moves: Gloss,
    /// First words of an obvious command ("abre", "cierra"): sent straight to the AI, as English's
    /// list in router.rs `obvious_command` is. Japanese: the endings ("を開いて").
    pub verbs: &'static [&'static str],
    /// The verb comes last in a command (Hindi: "क्रोम खोलो").
    pub verbs_last: bool,
    /// Pano's lines: "English line\tline in this language", one a line.
    pub text: &'static str,
}

/// Every language, English first. The order is the order they're listed in.
pub static LANGUAGES: [&Language; 8] = [&en::LANG, &es::LANG, &fr::LANG, &it::LANG, &pt::LANG, &hi::LANG, &ja::LANG, &zh::LANG];

/// The language Pano speaks now: the conversation's.
static CURRENT: AtomicUsize = AtomicUsize::new(0);
/// The default: the language when nothing has been said yet, or Whisper can't tell.
static DEFAULT: AtomicUsize = AtomicUsize::new(0);
/// Whether Pano follows the language each sentence is said in (after setup).
static FOLLOW: AtomicBool = AtomicBool::new(false);
/// When the conversation last heard something in [`CURRENT`].
static LAST: Mutex<Option<Instant>> = Mutex::new(None);
/// This conversation has been in another language than the default.
static MOVED: AtomicBool = AtomicBool::new(false);

/// How sure Whisper must be of a sentence's language (its probability among Pano's languages)
/// for Pano to change to it, and how long the sentence's voiced sound must be (ms, ears.rs
/// `voiced_ms`). Measured, not picked: the values at which none of the labelled clips in
/// tests/language/calibration.tsv (English in thirteen accented voices, each language's
/// sentences, and words like "okay" and "Chrome" in every voice) would change to a language it
/// wasn't said in. `calibration::cut_off_is_measured` checks them against the file, and
/// `calibration::measure` remakes it (lang/calibration.rs says how).
pub const SWITCH_AT: f32 = 0.966;
pub const SWITCH_VOICED_MS: usize = 690;

/// Below this probability for the language a sentence was heard in, language detection counts
/// as unsure, and a sentence long enough to judge ([`SWITCH_VOICED_MS`]) is heard again in the
/// next likeliest of Pano's languages, keeping the clearer transcript (ears.rs). Measured on
/// tests/language/calibration.tsv: no English sentence said in English is below it, and 44 of the
/// 52 sentences said in another language that detection got wrong are (26 of 364 it got right).
/// The owner's "tu hablo espanol" (Dec 25, 2026) was heard as English at 0.64.
pub const UNSURE_BELOW: f32 = 0.8;

/// The language to hear a sentence again in, when detection was unsure of the one it was heard
/// in (`used`): the likeliest other one of Pano's languages. None when detection was sure, wasn't
/// asked (`likely` empty), or the sentence is too short to judge.
pub fn second_try(likely: &[f32], used: &'static Language, voiced_ms: &dyn Fn() -> usize) -> Option<&'static Language> {
    let p_used = likely.get(index(used)).copied()?;
    if p_used >= UNSURE_BELOW {
        return None;
    }
    let other = likely.iter().copied().enumerate().filter(|&(i, _)| i != index(used) && i < LANGUAGES.len()).max_by(|a, b| a.1.total_cmp(&b.1))?;
    (voiced_ms() >= SWITCH_VOICED_MS).then(|| LANGUAGES[other.0])
}

/// The language Pano speaks now.
pub fn current() -> &'static Language {
    LANGUAGES[CURRENT.load(Ordering::Relaxed).min(LANGUAGES.len() - 1)]
}

/// The default language (the settings' language).
pub fn default() -> &'static Language {
    LANGUAGES[DEFAULT.load(Ordering::Relaxed).min(LANGUAGES.len() - 1)]
}

pub fn is_english() -> bool {
    CURRENT.load(Ordering::Relaxed) == 0
}

fn index(lang: &Language) -> usize {
    LANGUAGES.iter().position(|l| std::ptr::eq(*l, lang) || l.code == lang.code).unwrap_or(0)
}

/// Sets the default language and speaks it now (from the settings at start, and by voice). An
/// unknown code is English.
pub fn set(code: &str) {
    let i = LANGUAGES.iter().position(|l| l.code.eq_ignore_ascii_case(code)).unwrap_or(0);
    DEFAULT.store(i, Ordering::Relaxed);
    CURRENT.store(i, Ordering::Relaxed);
}

/// Pano follows the language of each sentence from now on (`true`, once setup is done), or
/// stays in the default (`false`).
pub fn follow(on: bool) {
    FOLLOW.store(on, Ordering::Relaxed);
}

pub fn following() -> bool {
    FOLLOW.load(Ordering::Relaxed)
}

/// The conversation's language, while there is one (something heard within
/// conversation.rs `QUIET_GAP`).
pub fn conversation() -> Option<&'static Language> {
    let last = *LAST.lock().unwrap_or_else(|e| e.into_inner());
    last.filter(|t| t.elapsed() < crate::conversation::QUIET_GAP).map(|_| current())
}

/// The language to hear this sentence in and answer in, from how likely Whisper found each of
/// Pano's languages (`LANGUAGES` order) and its voiced length (worked out only when needed).
pub fn hear_in(likely: &[f32], voiced_ms: &dyn Fn() -> usize) -> &'static Language {
    choose(likely, voiced_ms, conversation(), default())
}

/// The rule: the language said, when Whisper is at least [`SWITCH_AT`] sure of it and the
/// sentence has at least [`SWITCH_VOICED_MS`] of voice; otherwise the conversation's language;
/// with no conversation, the default.
pub fn choose(likely: &[f32], voiced_ms: &dyn Fn() -> usize, conversation: Option<&'static Language>, default: &'static Language) -> &'static Language {
    let fallback = conversation.unwrap_or(default);
    let top = likely.iter().copied().enumerate().max_by(|a, b| a.1.total_cmp(&b.1));
    match top {
        Some((i, p)) if i < LANGUAGES.len() && p >= SWITCH_AT && (std::ptr::eq(LANGUAGES[i], fallback) || voiced_ms() >= SWITCH_VOICED_MS) => LANGUAGES[i],
        _ => fallback,
    }
}

/// A sentence was taken in `lang`: Pano answers in it, and it's the conversation's language now.
pub fn heard(lang: &'static Language) {
    if lang.code != default().code {
        MOVED.store(true, Ordering::Relaxed);
    }
    CURRENT.store(index(lang), Ordering::Relaxed);
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
}

/// The conversation ended (sleep, turned off): the next one starts in the default.
pub fn end_conversation() {
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = None;
    MOVED.store(false, Ordering::Relaxed);
    CURRENT.store(DEFAULT.load(Ordering::Relaxed), Ordering::Relaxed);
}

pub fn by_code(code: &str) -> Option<&'static Language> {
    LANGUAGES.iter().copied().find(|l| l.code.eq_ignore_ascii_case(code))
}

/// The language this computer is set to ("es-MX", "pt_BR.UTF-8", "zh-Hans-CN"), if Pano speaks
/// it. Portuguese from Portugal isn't offered: Pano's Portuguese is Brazil's.
pub fn from_locale(locale: &str) -> Option<&'static Language> {
    let l = locale.split(['.', '@']).next().unwrap_or("").replace('_', "-").to_lowercase();
    LANGUAGES.iter().copied().find(|lang| {
        lang.locales.iter().any(|want| {
            let want = want.to_lowercase();
            l == want || l.starts_with(&format!("{want}-"))
        })
    })
}

/// The computer's own language, when Pano speaks it and it isn't English: offered at setup.
pub fn computer() -> Option<&'static Language> {
    crate::device::locale().as_deref().and_then(from_locale).filter(|l| l.code != "en")
}

/// Lower case, punctuation gone (accents, vowel signs and apostrophes kept), one space between
/// words; with no spaces at all for languages written without them.
pub fn norm(text: &str, spaced: bool) -> String {
    let lower = text.to_lowercase().replace(['\u{2019}', '`'], "'");
    let kept: String = lower
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '\'' || is_mark(c) { c } else { ' ' })
        .collect();
    let words: Vec<&str> = kept.split_whitespace().collect();
    if spaced {
        words.join(" ")
    } else {
        words.concat()
    }
}

/// Combining marks (Devanagari's vowel signs and virama, Japanese sound marks): part of the word.
fn is_mark(c: char) -> bool {
    matches!(c as u32, 0x0300..=0x036F | 0x0900..=0x0903 | 0x093A..=0x094F | 0x0951..=0x0957 | 0x0962..=0x0963 | 0x3099..=0x309C)
}

#[cfg(test)]
pub(crate) fn is_mark_pub(c: char) -> bool {
    is_mark(c)
}

/// `text` without the language's filler words (or, without spaces, filler at either end).
fn strip(lang: &Language, text: &str) -> String {
    let n = norm(text, lang.spaced);
    if lang.spaced {
        return n.split(' ').filter(|w| !lang.filler.contains(w)).collect::<Vec<_>>().join(" ");
    }
    let mut s = n.as_str();
    let mut changed = true;
    while changed {
        changed = false;
        for f in lang.filler {
            if let Some(r) = s.strip_prefix(f).or_else(|| s.strip_suffix(f)) {
                if !r.is_empty() {
                    s = r;
                    changed = true;
                }
            }
        }
    }
    s.to_string()
}

/// A short phrase in any of Pano's languages, as the English phrase it means ("para" is
/// "stop"), so the English matchers handle it; English phrases are theirs already. The current
/// language comes first, with its rule that a short answer with a no in it is a no. Then every
/// other language's phrases, said exactly: so "para" stops Pano whichever language it speaks. A
/// phrase that means different things in two of the others ([`elsewhere`]) is taken from none of
/// them. Anything else comes back as it was said.
pub fn canonical(text: &str) -> Cow<'_, str> {
    canonical_from(current(), text)
}

/// [`canonical`] while speaking `here`.
fn canonical_from<'a>(here: &Language, text: &'a str) -> Cow<'a, str> {
    if here.code != "en" {
        if let Some(en) = canonical_in(here, text) {
            return Cow::Borrowed(en);
        }
    }
    elsewhere(here, text).map(Cow::Borrowed).unwrap_or(Cow::Borrowed(text))
}

/// Each language's phrases without their filler words, made once.
fn stripped() -> &'static Vec<Vec<String>> {
    static S: OnceLock<Vec<Vec<String>>> = OnceLock::new();
    S.get_or_init(|| LANGUAGES.iter().map(|l| l.phrases.iter().map(|(p, _)| strip(l, p)).collect()).collect())
}

/// `text` as an exact phrase of a language other than `here` and English, when every such
/// language that has it means the same English phrase by it.
fn elsewhere(here: &Language, text: &str) -> Option<&'static str> {
    let all = stripped();
    let mut found: Option<&'static str> = None;
    for (i, lang) in LANGUAGES.iter().enumerate().skip(1) {
        if lang.code == here.code {
            continue;
        }
        let said = strip(lang, text);
        if said.is_empty() {
            continue;
        }
        if let Some(j) = all[i].iter().position(|p| *p == said) {
            let en = lang.phrases[j].1;
            if found.is_some_and(|f| f != en) {
                return None;
            }
            found = Some(en);
        }
    }
    found
}

fn canonical_in(lang: &Language, text: &str) -> Option<&'static str> {
    let said = strip(lang, text);
    if said.is_empty() {
        return None;
    }
    let found = lang.phrases.iter().find(|(p, _)| strip(lang, p) == said).map(|(_, en)| *en);
    found.or_else(|| {
        // An answer with a no in it is a no ("no, espera").
        let words: Vec<&str> = if lang.spaced { said.split(' ').collect() } else { vec![] };
        let no = if lang.spaced {
            words.iter().any(|w| lang.no_words.contains(w))
        } else {
            lang.no_words.iter().any(|w| said.contains(w))
        };
        (no && said.chars().count() <= 40).then_some("no")
    })
}

/// A move of the bar in the current language, as English words ("muévete a la izquierda" is
/// "move left"), or None when a word isn't one of the move words.
pub fn moves_in_english(text: &str) -> Option<String> {
    moves_from(current(), text)
}

/// [`moves_in_english`] while speaking `here`.
fn moves_from(here: &Language, text: &str) -> Option<String> {
    // The current language first; then the others, only with one of their move verbs said, so
    // a word alone ("alto" is "stop" in Spanish and "top" in Italian) isn't taken as a move from
    // another language. English's own words are the matcher's.
    if here.code != "en" {
        if let Some(m) = moves_in(here, text) {
            return Some(m);
        }
    }
    LANGUAGES
        .iter()
        .filter(|l| l.code != "en" && l.code != here.code)
        .filter_map(|l| moves_in(l, text))
        .find(|m| m.split(' ').any(|w| w == "move" || w == "back"))
}

fn moves_in(lang: &Language, text: &str) -> Option<String> {
    let said = strip(lang, text);
    if said.is_empty() || lang.moves.is_empty() {
        return None;
    }
    let mut out: Vec<&str> = vec![];
    if lang.spaced {
        // Longest first, so "un poco" is one gloss.
        let words: Vec<&str> = said.split(' ').collect();
        let mut i = 0;
        'next: while i < words.len() {
            for n in (1..=3).rev() {
                if i + n > words.len() {
                    continue;
                }
                let piece = words[i..i + n].join(" ");
                if let Some((_, en)) = lang.moves.iter().find(|(w, _)| *w == piece) {
                    if !en.is_empty() {
                        out.push(en);
                    }
                    i += n;
                    continue 'next;
                }
            }
            return None;
        }
    } else {
        let mut rest = said.as_str();
        'more: while !rest.is_empty() {
            let mut best: Option<&(&str, &str)> = None;
            for m in lang.moves {
                if rest.starts_with(m.0) && best.is_none_or(|b| m.0.len() > b.0.len()) {
                    best = Some(m);
                }
            }
            let Some((w, en)) = best else { return None };
            if !en.is_empty() {
                out.push(en);
            }
            rest = &rest[w.len()..];
            continue 'more;
        }
    }
    (!out.is_empty()).then(|| out.join(" "))
}

/// The first word of an obvious command in the current language ("abre Chrome"): such a request
/// goes straight to the AI, as English's do.
pub fn is_obvious_command(text: &str) -> bool {
    if is_english() {
        return false;
    }
    let lang = current();
    let n = norm(text, lang.spaced);
    if lang.spaced {
        let words: Vec<&str> = n.split(' ').filter(|w| !lang.filler.contains(w)).collect();
        let verb = if lang.verbs_last { words.last() } else { words.first() };
        (2..=25).contains(&words.len()) && verb.is_some_and(|v| lang.verbs.contains(v))
    } else {
        let n = strip(lang, text);
        n.chars().count() >= 3 && lang.verbs.iter().any(|v| n.starts_with(v) || n.ends_with(v))
    }
}

/// "Speak Spanish", "habla en inglés", "日本語で話して", in any of Pano's languages: the language
/// asked for. A language named alone counts only when it's all that was said.
pub fn asks_switch(text: &str) -> Option<&'static Language> {
    let spaced = norm(text, true);
    let solid = norm(text, false);
    if spaced.is_empty() || spaced.split(' ').count() > 12 {
        return None;
    }
    let mut found: Option<&'static Language> = None;
    let mut name_len = 0;
    for lang in LANGUAGES.iter().copied() {
        for name in lang.names {
            let hit = if name.is_ascii() || name.contains(' ') {
                format!(" {spaced} ").contains(&format!(" {name} "))
            } else {
                solid.contains(&name.replace(' ', ""))
            };
            if hit && name.chars().count() > name_len {
                found = Some(lang);
                name_len = name.chars().count();
            }
        }
    }
    let lang = found?;
    let asks = LANGUAGES.iter().any(|l| {
        l.switch_words.iter().any(|w| {
            if l.spaced {
                format!(" {spaced} ").contains(&format!(" {w} "))
            } else {
                solid.contains(w)
            }
        })
    });
    // The name alone ("Spanish", "en español"), or with words that ask to speak it.
    let alone = LANGUAGES.iter().any(|l| {
        let s = strip(l, text);
        lang.names.iter().any(|n| s == *n || s == n.replace(' ', "") || ["in ", "en ", "em ", "in"].iter().any(|p| s == format!("{p}{n}")))
    });
    (asks || alone).then_some(lang)
}

/// A wish to use English, said after Pano starts in the computer's language: asking to switch
/// to English, or English's name in any of Pano's languages ("English, please", "inglés").
pub fn wants_english(heard: &str) -> bool {
    if asks_switch(heard).is_some_and(|l| l.code == "en") {
        return true;
    }
    let en = LANGUAGES[0];
    LANGUAGES.iter().any(|l| {
        let t = norm(heard, l.spaced);
        en.names.iter().any(|n| if l.spaced { format!(" {t} ").contains(&format!(" {n} ")) } else { t.contains(n) })
    })
}

/// A line in a given language, whichever Pano speaks now (the setup's offer).
pub fn tr_in(lang: &'static Language, text: &str) -> String {
    if let Some(t) = pack_table(lang).and_then(|t| t.find(text)) {
        return t;
    }
    if lang.code == "en" {
        return text.to_string();
    }
    table(lang).find(text).unwrap_or_else(|| text.to_string())
}

/// The lines of a language's text pack (packs.rs), when one is in use: read once per version.
fn pack_table(lang: &'static Language) -> Option<&'static Table> {
    static PACKS: std::sync::Mutex<Vec<(usize, &'static Table)>> = std::sync::Mutex::new(Vec::new());
    let text = crate::packs::text(lang.code)?;
    let key = text.as_ptr() as usize;
    let mut g = PACKS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, t)) = g.iter().find(|(k, _)| *k == key) {
        return Some(t);
    }
    let t: &'static Table = Box::leak(Box::new(Table::parse(text)));
    g.push((key, t));
    Some(t)
}

/// Pano's line in the current language: the line written for it, or the English one when there
/// isn't one. Lines with values in them ("Downloading Pano's voice… 40%") are found by their
/// fixed words, and each value is itself looked up, in case it's a line too.
pub fn tr(text: &str) -> Cow<'_, str> {
    if text.trim().is_empty() {
        return Cow::Borrowed(text);
    }
    // A line changed by a text pack, English included.
    if let Some(t) = pack_table(current()).and_then(|t| t.find(text)) {
        return Cow::Owned(t);
    }
    if is_english() {
        return Cow::Borrowed(text);
    }
    let lang = current();
    match table(lang).find(text).or_else(|| by_sentence(table(lang), text, lang.spaced)) {
        Some(t) => Cow::Owned(t),
        None => Cow::Borrowed(text),
    }
}

/// A line made of several sentences that isn't in the table whole (a question put together from
/// parts, like the door's): each sentence found on its own, the rest left as they are. None when
/// no sentence is found.
fn by_sentence(table: &Table, text: &str, spaced: bool) -> Option<String> {
    let mut sentences = vec![];
    let mut start = 0;
    let b = text.as_bytes();
    for (i, c) in text.char_indices() {
        if matches!(c, '.' | '?' | '!') && b.get(i + 1) == Some(&b' ') {
            sentences.push(&text[start..=i]);
            start = i + 2;
        }
    }
    sentences.push(&text[start..]);
    if sentences.len() < 2 {
        return None;
    }
    let mut found = false;
    let out: Vec<String> = sentences
        .iter()
        .filter(|s| !s.is_empty())
        .map(|s| match table.find(s) {
            Some(t) => {
                found = true;
                t
            }
            None => s.to_string(),
        })
        .collect();
    found.then(|| out.join(if spaced { " " } else { "" }))
}

/// One language's lines, read once.
struct Table {
    exact: HashMap<&'static str, &'static str>,
    /// Lines with values: the English line's fixed pieces, its value markers, and the line.
    shaped: Vec<(Vec<&'static str>, Vec<&'static str>, &'static str)>,
}

fn table(lang: &'static Language) -> &'static Table {
    static TABLES: OnceLock<Vec<OnceLock<Table>>> = OnceLock::new();
    let all = TABLES.get_or_init(|| LANGUAGES.iter().map(|_| OnceLock::new()).collect());
    let i = LANGUAGES.iter().position(|l| std::ptr::eq(*l, lang)).unwrap_or(0);
    all[i].get_or_init(|| Table::parse(lang.text))
}

/// Splits a line at its value markers (`{}`, `{name}`, `{:.0}`): the fixed pieces and the markers.
fn pieces(line: &'static str) -> (Vec<&'static str>, Vec<&'static str>) {
    let (mut fixed, mut marks) = (vec![], vec![]);
    let mut rest = line;
    while let Some(open) = rest.find('{') {
        let Some(close) = rest[open..].find('}') else { break };
        fixed.push(&rest[..open]);
        marks.push(&rest[open..open + close + 1]);
        rest = &rest[open + close + 1..];
    }
    fixed.push(rest);
    (fixed, marks)
}

impl Table {
    fn parse(text: &'static str) -> Table {
        let mut exact = HashMap::new();
        let mut shaped = vec![];
        for line in text.lines() {
            let Some((en, to)) = line.split_once('\t') else { continue };
            if en.is_empty() || to.is_empty() || en.starts_with('#') {
                continue;
            }
            if en.contains('{') {
                let (fixed, marks) = pieces(en);
                shaped.push((fixed, marks, to));
            } else {
                exact.insert(en, to);
            }
        }
        // The most specific first: more fixed words.
        shaped.sort_by_key(|(f, _, _)| std::cmp::Reverse(f.iter().map(|p| p.len()).sum::<usize>()));
        Table { exact, shaped }
    }

    fn find(&self, text: &str) -> Option<String> {
        if let Some(t) = self.exact.get(text) {
            return Some(t.replace("\\n", "\n"));
        }
        for (fixed, marks, to) in &self.shaped {
            if let Some(values) = fill_in(fixed, text) {
                return Some(place(marks, &values, to, self));
            }
        }
        None
    }
}

/// The values in `text` between the fixed pieces, or None when it isn't this line.
fn fill_in<'a>(fixed: &[&str], text: &'a str) -> Option<Vec<&'a str>> {
    let mut rest = text.strip_prefix(fixed[0])?;
    let mut values = vec![];
    for (i, piece) in fixed[1..].iter().enumerate() {
        let last = i == fixed.len() - 2;
        let at = if last {
            if piece.is_empty() {
                rest.len()
            } else {
                rest.strip_suffix(piece).map(|r| r.len())?
            }
        } else if piece.is_empty() {
            return None;
        } else {
            rest.find(piece)?
        };
        values.push(&rest[..at]);
        rest = &rest[at + piece.len()..];
        if last && !rest.is_empty() {
            return None;
        }
    }
    Some(values)
}

/// The line in the other language with the values put in: a named marker by its name, `{}` in
/// the English order.
fn place(marks: &[&str], values: &[&str], to: &str, table: &Table) -> String {
    let value = |i: usize| -> String {
        let v = values.get(i).copied().unwrap_or("");
        table.exact.get(v).map(|t| t.to_string()).unwrap_or_else(|| v.to_string())
    };
    let mut out = String::new();
    let mut rest = to;
    let mut unnamed = marks.iter().enumerate().filter(|(_, m)| !is_named(m)).map(|(i, _)| i);
    while let Some(open) = rest.find('{') {
        let Some(close) = rest[open..].find('}') else { break };
        out.push_str(&rest[..open]);
        let mark = &rest[open..open + close + 1];
        let i = if is_named(mark) { marks.iter().position(|m| *m == mark) } else { unnamed.next() };
        out.push_str(&i.map(value).unwrap_or_default());
        rest = &rest[open + close + 1..];
    }
    out.push_str(rest);
    out.replace("\\n", "\n")
}

fn is_named(mark: &str) -> bool {
    mark[1..].chars().next().is_some_and(|c| c.is_alphabetic() || c == '_')
}

/// Whether the AI is told the language: always, except in English when the default is English and
/// the conversation hasn't been in another language, so English prompts are exactly as before.
/// Back in English after another language, it's told, or it would carry on in the other.
fn tell_language() -> bool {
    !is_english() || default().code != "en" || MOVED.load(Ordering::Relaxed)
}

/// What the AI is told about the language, after its other instructions (see [`tell_language`]).
pub fn ai_line() -> String {
    if !tell_language() {
        return String::new();
    }
    let l = current();
    format!(
        "\n\nThe user speaks {} ({}), and speech recognition hears them in it. Write everything they will see or hear in {}: replies, questions, confirmations and summaries, in the same plain, spoken style. Keep names of apps, websites, products and people as they are written. Type into apps in whatever language the user asks for (their own, unless they say otherwise).",
        l.english_name, l.own_name, l.english_name
    )
}

/// The router's line: requests stay in the user's language, Pano's controls stay the English
/// phrases from its list.
pub fn router_line() -> String {
    if !tell_language() {
        return String::new();
    }
    let l = current();
    format!(
        "\n\nThe user speaks {name} ({own}); utterances arrive in {name}, and may include English words. Judge them the same way. For \"command\" and \"question\", write \"request\" in {name}, as the user would say it. For \"chat\", write \"reply\" in {name}. For \"pano\", \"request\" is always the exact English phrase from the list, whatever language the user spoke. Asking Pano to speak another language (\"speak LANGUAGE\") is \"pano\" too.",
        name = l.english_name,
        own = l.own_name
    )
}

#[cfg(test)]
mod tests {
    /// Writing rule for every Projord product (no em dashes in text people see): Pano's lines,
    /// English and every translation, use commas, colons or parentheses instead.
    #[test]
    fn no_em_dashes_in_panos_lines() {
        for lang in super::LANGUAGES {
            for (n, line) in lang.text.lines().enumerate() {
                assert!(!line.contains('\u{2014}'), "{} line {}: an em dash in text people see: {line}", lang.code, n + 1);
            }
        }
    }

    /// The owner's "tu hablo espanol" said over Pano (Dec 25, 2026): heard as English at 0.64 and
    /// written as "To our blow, I spin you." Detection that unsure, on a sentence long enough to
    /// judge, hears it again in the next likeliest language; sure detection or a short word doesn't.
    #[test]
    fn unsure_detection_tries_the_next_language() {
        use super::{by_code, second_try, LANGUAGES, SWITCH_VOICED_MS, UNSURE_BELOW};
        let (en, es) = (by_code("en").unwrap(), by_code("es").unwrap());
        let mut likely = vec![0.0f32; LANGUAGES.len()];
        likely[0] = 0.64;
        likely[1] = 0.30;
        likely[2] = 0.06;
        assert_eq!(LANGUAGES[1].code, "es");
        let long = || SWITCH_VOICED_MS + 300;
        assert!(second_try(&likely, en, &long).is_some_and(|l| std::ptr::eq(l, es)));
        assert!(second_try(&likely, en, &|| SWITCH_VOICED_MS - 30).is_none(), "too short to judge");
        likely[0] = UNSURE_BELOW;
        assert!(second_try(&likely, en, &long).is_none(), "sure enough");
        assert!(second_try(&[], en, &long).is_none(), "detection not asked");
    }
    use super::*;

    /// Each language's table is complete and its English targets are phrases the English
    /// matchers know.
    #[test]
    fn tables_are_whole() {
        let mut codes = std::collections::HashSet::new();
        for l in LANGUAGES {
            assert!(codes.insert(l.code), "{} twice", l.code);
            assert!(!l.voices.is_empty(), "{} has no voice", l.code);
            for v in l.voices {
                assert_eq!(crate::voices::info(v).id, *v, "{}: voice {v} isn't in voices.rs", l.code);
                assert_eq!(crate::voices::info(v).lang, l.code, "{}: voice {v}'s language", l.code);
            }
            if l.code == "en" {
                continue;
            }
            assert!(!l.names.is_empty() && !l.phrases.is_empty() && !l.no_words.is_empty(), "{}", l.code);
            for (p, en) in l.phrases {
                assert!(known_english(en), "{}: \"{p}\" means \"{en}\", which no English matcher takes", l.code);
                // Agreeing stays the exact English phrase: no phrase in another language means it.
                assert!(!en.contains("agree"), "{}: {p}", l.code);
            }
            for (w, en) in l.moves {
                assert!(en.is_empty() || en.split(' ').all(|e| crate::router::bar_command(&format!("move {e}"), true).is_some() || ["move", "a", "little", "bit", "to", "the", "back"].contains(&e)), "{}: move word {w} = {en}", l.code);
            }
        }
    }

    fn known_english(en: &str) -> bool {
        crate::router::is_stop_phrase(en)
            || crate::router::is_turn_off(en)
            || crate::sleep::asks_sleep(en)
            || crate::router::voice_toggle(en).is_some()
            || crate::router::bar_command(en, true).is_some()
            || crate::screen_guard::answer(en).is_some()
    }

    /// Every language's lines have the same value markers as the English line, and no line
    /// tells people the exact words to say (only "I agree" may be quoted, and it isn't here).
    #[test]
    fn lines_keep_their_values() {
        for l in LANGUAGES.iter().skip(1) {
            let mut n = 0;
            for line in l.text.lines() {
                let Some((en, to)) = line.split_once('\t') else { continue };
                n += 1;
                let (_, mut a) = pieces(Box::leak(en.to_string().into_boxed_str()));
                let (_, mut b) = pieces(Box::leak(to.to_string().into_boxed_str()));
                a.sort();
                b.sort();
                assert_eq!(a, b, "{}: {to}", l.code);
                // Quotes only around a value (「{why}」), or the English "I agree".
                let mut bare = to.to_string();
                for m in b.iter() {
                    for (o, c) in [('\u{201c}', '\u{201d}'), ('«', '»'), ('「', '」'), ('"', '"')] {
                        bare = bare.replace(&format!("{o}{m}{c}"), "").replace(&format!("{o} {m} {c}"), "");
                    }
                }
                for q in ['\u{201c}', '\u{201d}', '«', '»', '「', '」', '„'] {
                    assert!(!bare.contains(q) || en.contains('\u{201c}'), "{}: quotes in {to}", l.code);
                }
            }
            assert!(n > 0, "{} has no lines", l.code);
        }
    }

    #[test]
    fn finds_each_sentence_of_a_line_put_together() {
        let es = by_code("es").unwrap();
        let t = table(es);
        let q = "Emptying the Recycle Bin deletes 14 items (3.2 GB) for good. The biggest is setup.iso (2.1 GB). They can't be brought back. Should I empty it? Something not in the table.";
        let out = t.find(q).or_else(|| by_sentence(t, q, es.spaced)).expect("translated");
        assert!(out.contains("14") && out.contains("setup.iso") && out.ends_with("Something not in the table."), "{out}");
        assert!(!out.starts_with("Emptying"), "{out}");
        assert_eq!(by_sentence(t, "Not a line at all.", true), None);
    }

    #[test]
    fn finds_lines_with_values() {
        let t = Table::parse("Hello.\tHola.\nDownloading Pano's voice\u{2026} {n}%\tDescargando la voz de Pano\u{2026} {n} %\n{} is on.\t{} está activado.\nspoken replies\trespuestas habladas\nFrom {a} to {b}.\tA {b} desde {a}.");
        assert_eq!(t.find("Hello.").as_deref(), Some("Hola."));
        assert_eq!(t.find("Downloading Pano's voice\u{2026} 40%").as_deref(), Some("Descargando la voz de Pano\u{2026} 40 %"));
        assert_eq!(t.find("spoken replies is on.").as_deref(), Some("respuestas habladas está activado."));
        assert_eq!(t.find("From X to Y.").as_deref(), Some("A Y desde X."));
        assert_eq!(t.find("Something else."), None);
    }

    #[test]
    fn hears_languages_asked_for() {
        let want = |t: &str, code: &str| assert_eq!(asks_switch(t).map(|l| l.code), Some(code), "{t}");
        want("speak Spanish", "es");
        want("Pano, can you talk to me in French from now on?", "fr");
        want("habla en inglés", "en");
        want("en español por favor", "es");
        want("parle-moi en français", "fr");
        want("parla italiano", "it");
        want("fala português", "pt-BR");
        want("हिंदी में बात करो", "hi");
        want("日本語で話して", "ja");
        want("说中文", "zh");
        want("Japanese", "ja");
        for t in ["translate this into Spanish", "open the Spanish dictionary website", "what's French for cat"] {
            assert_eq!(asks_switch(t).map(|l| l.code), None, "{t}");
        }
    }

    #[test]
    fn hears_a_wish_for_english() {
        for t in ["English, please", "Inglés", "En inglés, por favor", "speak English", "英語で", "अंग्रेज़ी में बोलो"] {
            assert!(wants_english(t), "{t}");
        }
        for t in ["Sí", "Vale", "What?", "Open Chrome", "Español"] {
            assert!(!wants_english(t), "{t}");
        }
    }

    #[test]
    fn reads_the_computers_language() {
        assert_eq!(from_locale("es-MX").map(|l| l.code), Some("es"));
        assert_eq!(from_locale("pt_BR.UTF-8").map(|l| l.code), Some("pt-BR"));
        assert_eq!(from_locale("pt-PT").map(|l| l.code), None);
        assert_eq!(from_locale("zh-Hans-CN").map(|l| l.code), Some("zh"));
        assert_eq!(from_locale("ja-JP").map(|l| l.code), Some("ja"));
        assert_eq!(from_locale("de-DE").map(|l| l.code), None);
        assert_eq!(from_locale("en-GB").map(|l| l.code), Some("en"));
    }

    #[test]
    fn short_phrases_mean_english_ones() {
        let es = by_code("es").unwrap();
        assert_eq!(canonical_in(es, "¡Para!"), Some("stop"));
        assert_eq!(canonical_in(es, "Pano, cállate"), Some("turn off voice"));
        assert_eq!(canonical_in(es, "sí, adelante"), Some("yes"));
        assert_eq!(canonical_in(es, "no, espera"), Some("no"));
        assert_eq!(canonical_in(es, "abre Chrome"), None);
        let zh = by_code("zh").unwrap();
        assert_eq!(canonical_in(zh, "停！"), Some("stop"));
        let ja = by_code("ja").unwrap();
        assert_eq!(canonical_in(ja, "止めて"), Some("stop"));
        let hi = by_code("hi").unwrap();
        assert_eq!(canonical_in(hi, "रुको"), Some("stop"));
    }

    fn likely(code: &str, p: f32) -> Vec<f32> {
        let i = LANGUAGES.iter().position(|l| l.code == code).unwrap();
        let rest = (1.0 - p) / (LANGUAGES.len() - 1) as f32;
        (0..LANGUAGES.len()).map(|j| if j == i { p } else { rest }).collect()
    }

    /// Each sentence in the language it was said in, when Whisper is sure; a sentence it isn't
    /// sure of ("okay", "Chrome") stays in the conversation's; with no conversation, the default.
    #[test]
    fn answers_each_sentence_in_its_language() {
        let (en, es, fr) = (by_code("en").unwrap(), by_code("es").unwrap(), by_code("fr").unwrap());
        let sure = SWITCH_AT + (1.0 - SWITCH_AT) / 2.0;
        let unsure = SWITCH_AT * 0.9;
        let long = || SWITCH_VOICED_MS + 600;
        let short = || SWITCH_VOICED_MS.saturating_sub(30);
        // A conversation in English, then Spanish, then French, then English again.
        assert_eq!(choose(&likely("es", sure), &long, Some(en), en).code, "es");
        assert_eq!(choose(&likely("fr", sure), &long, Some(es), en).code, "fr");
        assert_eq!(choose(&likely("en", sure), &long, Some(fr), en).code, "en");
        // Replies Whisper isn't sure of keep the conversation's language, whatever it guessed.
        assert_eq!(choose(&likely("it", unsure), &long, Some(fr), en).code, "fr");
        // So do short ones ("okay", "Chrome"), however sure it is.
        assert_eq!(choose(&likely("en", sure), &short, Some(es), en).code, "es");
        assert_eq!(choose(&likely("es", sure), &short, Some(es), en).code, "es");
        // With no conversation yet: the default.
        assert_eq!(choose(&likely("it", unsure), &long, None, es).code, "es");
        assert_eq!(choose(&likely("en", sure), &short, None, fr).code, "fr");
        assert_eq!(choose(&[], &long, None, fr).code, "fr");
        assert_eq!(choose(&likely("ja", sure), &long, None, es).code, "ja");
    }

    /// Stop, sleep, quiet, yes and no work in every language at once, whichever Pano speaks.
    #[test]
    fn commands_work_in_every_language() {
        let all = |t: &str, want: &str| {
            for l in LANGUAGES.iter() {
                assert_eq!(canonical_from(l, t), want, "{t} while speaking {}", l.code);
            }
        };
        all("para", "stop");
        all("停！", "stop");
        all("止めて", "stop");
        all("रुको", "stop");
        all("Pano, cállate", "turn off voice");
        // English is the English matchers' own, in every language.
        all("stop", "stop");
        all("open Chrome", "open Chrome");
        // The bar moves too, with another language's move verb.
        for l in LANGUAGES.iter() {
            assert_eq!(moves_from(l, "muévete a la izquierda").as_deref(), Some("move left"), "while speaking {}", l.code);
        }
    }

    /// A phrase in one language is an ordinary word in another. The current language's meaning
    /// wins; among the others, a phrase meaning different things is taken from none.
    #[test]
    fn collisions_between_languages() {
        // Every phrase said the same in two languages with different meanings.
        let mut seen: HashMap<String, (&str, &str)> = HashMap::new();
        let mut clashes = vec![];
        for l in LANGUAGES.iter().skip(1) {
            for (p, en) in l.phrases {
                let k = norm(p, l.spaced);
                if let Some((code, other)) = seen.get(&k) {
                    if other != en && *code != l.code {
                        clashes.push(format!("{k}: {code} {other} / {} {en}", l.code));
                    }
                }
                seen.entry(k).or_insert((l.code, en));
            }
        }
        println!("{} phrases said alike with different meanings: {clashes:?}", clashes.len());
        // Each of them: the current language's meaning, or nothing from the others.
        for c in &clashes {
            let word = c.split(':').next().unwrap();
            let en = by_code("en").unwrap();
            let elsewhere_meaning = canonical_from(en, word).into_owned();
            let meanings: Vec<&str> = LANGUAGES.iter().skip(1).filter_map(|l| canonical_in(l, word)).collect();
            assert!(elsewhere_meaning == word || meanings.iter().all(|m| *m == elsewhere_meaning), "{c}");
        }
        // "alto": stop in Spanish, "top" (a move word) in Italian. Speaking Spanish it stops; in
        // English it's no move (Italian's moves need their verb).
        let (en, es) = (by_code("en").unwrap(), by_code("es").unwrap());
        assert_eq!(canonical_from(es, "alto"), "stop");
        assert_eq!(moves_from(en, "alto"), None);
        // Another language's "an answer with a no in it is a no" doesn't reach English sentences.
        assert_eq!(canonical_from(en, "is there no way to do that"), "is there no way to do that");
        assert_eq!(canonical_from(en, "non-stop flights to Rome"), "non-stop flights to Rome");
    }
}
