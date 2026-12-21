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

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;

mod en;
mod es;
mod fr;
mod hi;
mod it;
mod ja;
mod pt;
mod zh;

#[cfg(test)]
mod check;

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
    /// How the English speech model writes a yes in this language ("sí" as "See"): the setup's
    /// offer of the computer's language is heard before this language's model is downloaded.
    pub offer_yes: &'static [&'static str],
    /// The verb comes last in a command (Hindi: "क्रोम खोलो").
    pub verbs_last: bool,
    /// Pano's lines: "English line\tline in this language", one a line.
    pub text: &'static str,
}

/// Every language, English first. The order is the order they're listed in.
pub static LANGUAGES: [&Language; 8] = [&en::LANG, &es::LANG, &fr::LANG, &it::LANG, &pt::LANG, &hi::LANG, &ja::LANG, &zh::LANG];

static CURRENT: AtomicUsize = AtomicUsize::new(0);

/// The language Pano speaks now.
pub fn current() -> &'static Language {
    LANGUAGES[CURRENT.load(Ordering::Relaxed).min(LANGUAGES.len() - 1)]
}

pub fn is_english() -> bool {
    CURRENT.load(Ordering::Relaxed) == 0
}

/// Sets the language (from the settings at start, and by voice). An unknown code is English.
pub fn set(code: &str) {
    let i = LANGUAGES.iter().position(|l| l.code.eq_ignore_ascii_case(code)).unwrap_or(0);
    CURRENT.store(i, Ordering::Relaxed);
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

/// A short phrase in the current language, as the English phrase it means ("para" is "stop"),
/// so the English matchers handle it. Anything else comes back as it was said.
pub fn canonical(text: &str) -> Cow<'_, str> {
    if is_english() {
        return Cow::Borrowed(text);
    }
    canonical_in(current(), text).map(Cow::Borrowed).unwrap_or(Cow::Borrowed(text))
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
    if is_english() {
        return None;
    }
    let lang = current();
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

/// A yes to "shall we carry on in Spanish?", heard by the English model: a yes in English, the
/// language's own yes as the English model writes it, or the language's name.
pub fn is_offer_yes(lang: &Language, heard: &str) -> bool {
    let t = norm(heard, true);
    let words: Vec<&str> = t.split(' ').collect();
    if words.iter().any(|w| ["no", "nope", "english", "non", "nah"].contains(w)) {
        return false;
    }
    let t = t.trim_start_matches("pano ").to_string();
    let english_yes = ["yes", "yeah", "yep", "sure", "ok", "okay", "please", "yes please", "sure thing", "let's do it", "go ahead"];
    english_yes.iter().any(|y| t == *y || t.starts_with(&format!("{y} ")))
        || lang.offer_yes.iter().any(|y| t == *y || t.starts_with(&format!("{y} ")))
        || lang.names.iter().any(|n| t.contains(n))
        || asks_switch(heard).is_some_and(|l| l.code == lang.code)
        || matches!(canonical_in(lang, heard), Some("yes" | "go ahead"))
}

/// A line in a given language, whichever Pano speaks now (the setup's offer).
pub fn tr_in(lang: &'static Language, text: &str) -> String {
    if lang.code == "en" {
        return text.to_string();
    }
    table(lang).find(text).unwrap_or_else(|| text.to_string())
}

/// Pano's line in the current language: the line written for it, or the English one when there
/// isn't one. Lines with values in them ("Downloading Pano's voice… 40%") are found by their
/// fixed words, and each value is itself looked up, in case it's a line too.
pub fn tr(text: &str) -> Cow<'_, str> {
    if is_english() || text.trim().is_empty() {
        return Cow::Borrowed(text);
    }
    match table(current()).find(text) {
        Some(t) => Cow::Owned(t),
        None => Cow::Borrowed(text),
    }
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

/// What the AI is told about the language, after its other instructions. Nothing for English, so
/// English prompts are exactly as before.
pub fn ai_line() -> String {
    if is_english() {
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
    if is_english() {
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
    fn hears_a_yes_to_the_offer() {
        let es = by_code("es").unwrap();
        for t in ["See.", "Sí, por favor", "Yes", "Español", "Yeah, Spanish please"] {
            assert!(is_offer_yes(es, t), "{t}");
        }
        for t in ["No.", "English, please", "What?", "Open Chrome"] {
            assert!(!is_offer_yes(es, t), "{t}");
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
}
