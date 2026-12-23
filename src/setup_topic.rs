//! What someone asked for during setup, named back in their own words (owner, Dec 23, 2026).
//!
//! Before an AI is connected, Pano does nothing but setup (setup_ai.rs `may_act`), so a request
//! gets a short line and setup's next line. When the request names something cleanly ("open
//! Spotify", "what's the weather"), the line names it too: "Happy to help with the weather once an
//! AI is connected." The topic is words the person said, cut out of what was heard ([`span`]):
//! nothing is generated, and Pano's line around it is Projord's ([`LINE`], one per language in
//! lang/text). When no clean topic is found, or it might be personal (a number, an address, a
//! name, a person), rude or long, the line is the plain one (setup_ai.rs `OFF_TOPIC`).
//!
//! Before the terms, nothing said leaves the computer and nothing is kept: this module only reads
//! the words it's given and returns a line. It writes no file, log or setting and makes no
//! request; `tests::nothing_leaves_or_is_kept` checks its code for any way to.
//!
//! The extractor is a set of word lists per language (lang/*.rs `topic_stops` and `rude`, the
//! command verbs `verbs`), measured against the topics the open model marks in its own off-topic
//! setup lines (projord-ai training/setup/topic_spans.py, run by Gate's scheduler):
//! `cargo test --profile quick setup_topic::tests::eval -- --ignored --nocapture` with
//! `PANORAM_TOPIC_SPANS` set to that file.

use crate::lang::Language;

/// Pano's line with their topic in it. `{}` is the topic, as they said it.
pub const LINE: &str = "Happy to help with {} once an AI is connected.";

/// Most words in a topic, and most characters (twice as many in a script without spaces, where a
/// character is about a word).
const MOST_WORDS: usize = 4;
const MOST_CHARS: usize = 32;
const MOST_CHARS_UNSPACED: usize = 8;

/// Their topic in [`LINE`], in the current language; None when there's no clean, safe topic.
pub fn line(heard: &str) -> Option<String> {
    let topic = span(heard)?;
    Some(crate::lang::tr(&LINE.replace("{}", &topic)).into_owned())
}

/// The topic: words of `heard`, in order, as heard; None when there's no clean, safe one.
pub fn span(heard: &str) -> Option<String> {
    span_in(crate::lang::current(), heard)
}

pub(crate) fn span_in(lang: &Language, heard: &str) -> Option<String> {
    let t = if lang.code == "en" {
        english(heard)?
    } else if lang.spaced {
        spaced(lang, heard)?
    } else {
        unspaced(lang, heard)?
    };
    safe(lang, &t).then_some(t)
}

// --- English: the language the code is written in, so its lists are here -----------------------

/// Words said before the request that don't change it.
const LEAD: &[&str] = &[
    "pano", "piano", "panno", "panoram", "hey", "hi", "hello", "okay", "ok", "so", "um", "uh", "er", "erm", "hmm", "oh", "well", "please",
    "can", "could", "would", "will", "you", "just", "now", "quickly", "i", "i'd", "need", "want", "wanna", "like", "to", "and", "then",
    "also", "actually", "alright", "right", "yeah", "first", "go", "ahead",
];

/// What the request's verb says about its object: a program, page or thing that may be named
/// (Spotify), a subject that's a common word (the weather), or a person (no topic).
#[derive(Clone, Copy, PartialEq)]
enum Object {
    Named,
    Common,
    Person,
}

/// Request verbs, longest first within each, with what follows them.
const VERBS: &[(&str, Object)] = &[
    ("go to", Object::Named), ("switch to", Object::Named), ("listen to", Object::Named), ("open up", Object::Named),
    ("open", Object::Named), ("launch", Object::Named), ("start", Object::Named), ("close", Object::Named), ("play", Object::Named),
    ("watch", Object::Named), ("install", Object::Named), ("uninstall", Object::Named), ("download", Object::Named),
    ("pause", Object::Named), ("minimise", Object::Named), ("minimize", Object::Named), ("maximise", Object::Named),
    ("maximize", Object::Named), ("browse", Object::Named), ("show me", Object::Common), ("show", Object::Common),
    ("search for", Object::Common), ("search up", Object::Common), ("search", Object::Common), ("google", Object::Common),
    ("look up", Object::Common), ("find me", Object::Common), ("find", Object::Common), ("tell me about", Object::Common),
    ("what's", Object::Common), ("whats", Object::Common), ("what is", Object::Common), ("what are", Object::Common),
    ("explain", Object::Common), ("translate", Object::Common), ("summarise", Object::Common), ("summarize", Object::Common),
    ("check", Object::Common), ("write", Object::Common), ("draft", Object::Common), ("compose", Object::Common),
    ("book", Object::Common), ("order", Object::Common), ("buy", Object::Common), ("read", Object::Common),
    ("call", Object::Person), ("ring", Object::Person), ("phone", Object::Person), ("text", Object::Person),
    ("message", Object::Person), ("email", Object::Person), ("reply", Object::Person), ("send", Object::Person),
    ("remind", Object::Person), ("tell", Object::Person), ("who", Object::Person), ("invite", Object::Person), ("meet", Object::Person),
];

/// Words that end the topic: what comes after them is about where, when, who or how.
const STOPS: &[&str] = &[
    "to", "for", "with", "at", "from", "on", "in", "into", "by", "about", "and", "then", "please", "now", "today", "tonight",
    "tomorrow", "later", "like", "so", "because", "but", "or", "if", "when", "while", "right", "real", "quick", "quickly", "again",
    "thanks", "thank", "is", "are", "was", "will", "would", "should", "near", "around", "this", "that", "there", "here", "up",
];

/// Words that make a topic about someone (themselves included): never named back.
const PERSONAL: &[&str] = &[
    "my", "me", "mine", "our", "ours", "your", "yours", "i", "we", "us", "his", "her", "their", "him", "them", "mum", "mom", "mother",
    "dad", "father", "wife", "husband", "boss", "girlfriend", "boyfriend", "partner", "friend", "friends", "sister", "brother", "son",
    "daughter", "grandma", "grandpa", "aunt", "uncle", "cousin", "password", "address", "account", "bank", "card", "phone", "number",
];

/// Rude words, by their start (so endings count too).
const RUDE: &[&str] = &[
    "fuck", "shit", "bitch", "cunt", "dick", "cock", "pussy", "asshole", "arse", "bastard", "crap", "piss", "slut", "whore", "fag",
    "nigg", "retard", "porn", "sex", "nude", "naked", "boob", "tits", "penis", "vagina", "rape", "wank", "twat", "bollock", "damn",
    "kill", "suicide", "nazi", "drug", "cocaine", "weed", "meth",
];

/// A word as said, without the punctuation around it.
fn bare(w: &str) -> &str {
    w.trim_matches(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '\u{2019}'))
}

fn english(heard: &str) -> Option<String> {
    let words: Vec<&str> = heard.split_whitespace().map(bare).filter(|w| !w.is_empty()).collect();
    let lower: Vec<String> = words.iter().map(|w| w.to_lowercase().replace('\u{2019}', "'")).collect();
    let mut at = 0;
    while at < lower.len() && LEAD.contains(&lower[at].as_str()) && !(lower[at] == "go" && lower.get(at + 1).is_some_and(|w| w == "to")) {
        at += 1;
    }
    let rest = lower[at..].join(" ");
    let (verb, object) = VERBS.iter().find(|(v, _)| rest == *v || rest.starts_with(&format!("{v} ")))?;
    if *object == Object::Person {
        return None;
    }
    at += verb.split(' ').count();
    // "Show me the news", "search for flights": the little words between the verb and the topic.
    while at < lower.len() && matches!(lower[at].as_str(), "me" | "for" | "up" | "about" | "out") {
        at += 1;
    }
    let end = (at..lower.len()).find(|&i| STOPS.contains(&lower[i].as_str())).unwrap_or(lower.len());
    let topic = &words[at..end];
    // A topic that's only a little word ("the", "it", "some") names nothing.
    if topic.is_empty() || (topic.len() == 1 && matches!(lower[at].as_str(), "the" | "a" | "an" | "it" | "some" | "something" | "anything" | "stuff" | "things")) {
        return None;
    }
    // A capital in a subject (not a program or page) may be someone's name.
    if *object == Object::Common && topic.iter().any(|w| w.chars().next().is_some_and(char::is_uppercase)) {
        return None;
    }
    let t = topic.join(" ");
    (!t.split(' ').any(|w| PERSONAL.contains(&w.to_lowercase().as_str()))).then_some(t)
}

// --- Pano's other languages: their own lists (lang/*.rs) ----------------------------------------

/// A language written with spaces: the request's verb (first, or last where the verb comes last),
/// then the words up to (or after) one of its `topic_stops`. Only words without capitals: one
/// may be a name.
fn spaced(lang: &Language, heard: &str) -> Option<String> {
    let words: Vec<&str> = heard.split_whitespace().map(bare).filter(|w| !w.is_empty()).collect();
    let lower: Vec<String> = words.iter().map(|w| w.to_lowercase()).collect();
    let keep: Vec<usize> = (0..lower.len()).filter(|&i| !lang.filler.contains(&lower[i].as_str())).collect();
    let topic: Vec<usize> = if lang.verbs_last {
        let (&last, before) = keep.split_last()?;
        if !lang.verbs.contains(&lower[last].as_str()) {
            return None;
        }
        let from = before.iter().rposition(|&i| lang.topic_stops.contains(&lower[i].as_str())).map_or(0, |p| p + 1);
        before[from..].to_vec()
    } else {
        let (&first, after) = keep.split_first()?;
        if !lang.verbs.contains(&lower[first].as_str()) {
            return None;
        }
        let to = after.iter().position(|&i| lang.topic_stops.contains(&lower[i].as_str())).unwrap_or(after.len());
        after[..to].to_vec()
    };
    if topic.is_empty() || topic.iter().any(|&i| words[i].chars().any(char::is_uppercase)) {
        return None;
    }
    Some(topic.iter().map(|&i| words[i]).collect::<Vec<_>>().join(" "))
}

/// A language written without spaces (Japanese, Mandarin): the text without its fillers, the verb
/// at its start or end taken off, and what's after the last of its `topic_stops` (Japanese, verb
/// last: "YouTubeで音楽を再生して" is 音楽) or before the first (Mandarin, verb first).
fn unspaced(lang: &Language, heard: &str) -> Option<String> {
    let s = crate::lang::strip_fillers(lang, heard);
    let s = s.trim_matches(|c: char| !c.is_alphanumeric());
    let rest = if lang.verbs_last {
        lang.verbs.iter().filter(|v| s.ends_with(*v)).max_by_key(|v| v.len()).map(|v| &s[..s.len() - v.len()])?
    } else {
        lang.verbs.iter().filter(|v| s.starts_with(*v)).max_by_key(|v| v.len()).map(|v| &s[v.len()..])?
    };
    let cut = if lang.verbs_last {
        let rest = lang.topic_stops.iter().fold(rest, |r, p| r.strip_suffix(p).unwrap_or(r));
        let from = lang.topic_stops.iter().filter_map(|p| rest.rfind(p).map(|i| i + p.len())).max().unwrap_or(0);
        &rest[from..]
    } else {
        let to = lang.topic_stops.iter().filter_map(|p| rest.find(p)).min().unwrap_or(rest.len());
        &rest[..to]
    };
    let cut = cut.trim_matches(|c: char| !c.is_alphanumeric());
    // In these scripts a name can't be told from a word by its capitals, so only a topic all in
    // one script, short, and with no capital in Latin letters (a program's name is fine; one with
    // capitals may be a person's) is named back.
    let latin = cut.chars().all(|c| c.is_ascii_alphanumeric() || c == ' ');
    let ok = !cut.is_empty() && (latin || cut.chars().all(|c| !c.is_ascii()));
    ok.then(|| cut.to_string())
}

// --- What's never named back --------------------------------------------------------------------

/// Short, nothing personal (no digit, address or anything the log redaction would hide), nothing
/// rude, nothing setup itself names (that's an answer, not a request).
fn safe(lang: &Language, t: &str) -> bool {
    let n_words = t.split_whitespace().count();
    let chars = t.chars().count();
    let short = if lang.spaced { n_words <= MOST_WORDS && chars <= MOST_CHARS } else { chars <= MOST_CHARS_UNSPACED };
    let lower = t.to_lowercase();
    let rude = |list: &[&str]| lower.split_whitespace().any(|w| list.iter().any(|r| w.starts_with(r))) || (!lang.spaced && list.iter().any(|r| lower.contains(r)));
    short
        && chars > 1
        && !t.chars().any(|c| c.is_numeric() || matches!(c, '@' | '/' | ':' | '.' | '#' | '$' | '%' | '&' | '+' | '=' | '_' | '\\'))
        && crate::redact::text(t) == t
        && !rude(RUDE)
        && !rude(lang.rude)
        && !crate::setup_ai::names_setup(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Before the terms nothing leaves the computer and nothing is kept: this module's code has no
    /// way to send, write, log or keep anything. It reads the words it's given and returns a line.
    #[test]
    fn nothing_leaves_or_is_kept() {
        let src = include_str!("setup_topic.rs");
        let code = &src[..src.find("#[cfg(test)]").unwrap()];
        for never in [
            "std::fs", "File::", "OpenOptions", "reqwest", "ureq", "http", "TcpStream", "UdpSocket", "logs::", "telemetry", "save(", "config::",
            "static mut", "Mutex", "OnceLock", "AtomicBool", "AtomicUsize", "RefCell", "thread_local", "env::set_var", "println", "eprintln",
            "write!", "writeln!", "recorder", "tester", "usage", "corrections", "memory",
        ] {
            assert!(!code.contains(never), "setup_topic.rs mentions {never:?}: before the terms nothing leaves or is kept");
        }
        // What it calls outside itself: the language tables, the redaction check, setup's own words.
        for call in code.match_indices("crate::").map(|(i, _)| &code[i..i + code[i..].find(['(', ';', ' ']).unwrap_or(10)]) {
            assert!(
                ["crate::lang::tr", "crate::lang::current", "crate::lang::Language", "crate::lang::strip_fillers", "crate::redact::text", "crate::setup_ai::names_setup"]
                    .iter()
                    .any(|ok| call.starts_with(ok)),
                "setup_topic.rs calls {call}: check it keeps and sends nothing, then add it here"
            );
        }
    }

    /// The template: spoken, one short line, the topic in it once, no words for the person to
    /// say, in every language.
    #[test]
    fn the_line_has_one_slot_in_every_language() {
        assert_eq!(LINE.matches("{}").count(), 1);
        assert!(!LINE.contains('"') && !LINE.contains('\u{201c}') && LINE.split_whitespace().count() <= 12);
        for lang in crate::lang::LANGUAGES.iter().filter(|l| l.code != "en") {
            let filled = crate::lang::tr_in(lang, &LINE.replace("{}", "zz"));
            assert!(filled.contains("zz") && filled != LINE.replace("{}", "zz"), "{}: no line for the topic", lang.code);
            let plain = crate::lang::tr_in(lang, crate::setup_ai::OFF_TOPIC);
            assert_ne!(plain, crate::setup_ai::OFF_TOPIC, "{}: no plain line", lang.code);
        }
    }

    /// What's never named back, by its form: digits, addresses, the redaction's patterns, long
    /// topics, setup's own words. Made-up tokens, not sentences.
    #[test]
    fn unsafe_topics_fall_back() {
        let en = crate::lang::by_code("en").unwrap();
        for t in ["qx 42", "qx@zz.com", "zz.com", "qx/zz", "qa qb qc qd qe", "a", "qx key", "qx projord", "sk-ant-api03-qqqqqqqqqqqqqqqqqqqq"] {
            assert!(!safe(en, t), "{t}");
        }
        assert!(safe(en, "qx zz"));
        for lang in crate::lang::LANGUAGES.iter() {
            for r in lang.rude.iter().chain(RUDE) {
                assert!(!safe(lang, r), "{}: {r}", lang.code);
            }
        }
    }

    /// The extractor on structure alone (verb, words, stop), with made-up words: a topic after a
    /// verb up to a stop; none after a verb about a person, or with a word about someone.
    #[test]
    fn a_topic_is_the_words_after_the_verb() {
        assert_eq!(english("Pano, open Qxzy."), Some("Qxzy".into()));
        assert_eq!(english("um can you search for qx zz in qy"), Some("qx zz".into()));
        assert_eq!(english("search for Qxzy"), None, "a capital in a subject may be a name");
        assert_eq!(english("call qx"), None);
        assert_eq!(english("open my qx"), None);
        assert_eq!(english("qx zz"), None, "no verb, no topic");
        assert_eq!(english("open the"), None);
        for lang in crate::lang::LANGUAGES.iter().filter(|l| l.code != "en") {
            let verb = lang.verbs[0];
            let said = if lang.spaced {
                if lang.verbs_last { format!("qx {verb}") } else { format!("{verb} qx") }
            } else if lang.verbs_last {
                format!("qx{verb}")
            } else {
                format!("{verb}qx")
            };
            assert_eq!(span_in(lang, &said), Some("qx".into()), "{}: {said}", lang.code);
        }
    }

    /// The topic extractor against the open model's marks on its own off-topic setup lines
    /// (projord-ai training/setup/topic_spans.py), the "test" share only: how often it names
    /// exactly the marked words, names words that weren't marked, or falls back. Wrong words are
    /// worse than none (the plain line is always fine).
    ///
    /// `PANORAM_TOPIC_SPANS=<topic_spans.jsonl> cargo test --profile quick setup_topic::tests::eval -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn eval() {
        let path = std::env::var("PANORAM_TOPIC_SPANS").unwrap_or_else(|_| "tests/models/setup/topic_spans.jsonl".into());
        let Ok(text) = std::fs::read_to_string(&path) else {
            println!("topic spans: no marks yet at {path}");
            return;
        };
        let show = std::env::var_os("PANORAM_EVAL_SHOW").is_some();
        let mut by: std::collections::BTreeMap<String, [u32; 5]> = Default::default();
        let norm = |s: &str| s.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
        for l in text.lines().filter(|l| !l.trim().is_empty()) {
            let r: serde_json::Value = serde_json::from_str(l).unwrap();
            if r["split"] != "test" {
                continue;
            }
            let code = r["language"].as_str().unwrap_or("en");
            let Some(lang) = crate::lang::by_code(code) else { continue };
            let (said, want) = (r["text"].as_str().unwrap(), r["topic"].as_str().unwrap_or(""));
            let got = span_in(lang, said);
            let e = by.entry(code.to_string()).or_default();
            e[0] += 1;
            match &got {
                None => e[3] += 1,
                Some(g) if !want.is_empty() && norm(g) == norm(want) => e[1] += 1,
                Some(g) if !want.is_empty() && (norm(want).contains(&norm(g)) || norm(g).contains(&norm(want))) => e[2] += 1,
                Some(_) => e[4] += 1,
            }
            if show {
                println!("  [{code}] {said:?}: marked {want:?}, named {got:?}");
            }
        }
        for (code, [n, exact, part, none, wrong]) in by {
            let pc = |x: u32| 100.0 * x as f64 / n.max(1) as f64;
            println!(
                "topic {code}: {n} lines; named the marked words {:.1}%, part of them {:.1}%, plain line {:.1}%, other words {:.1}% ({wrong})",
                pc(exact),
                pc(part),
                pc(none),
                pc(wrong)
            );
        }
    }

    /// The extractor on the open model's own off-topic lines in the setup dev set
    /// (tests/models/setup/dev.jsonl, unmarked): how often a topic is named, and the lines it
    /// makes, as data for review. Nothing here checks them.
    ///
    /// `cargo test --profile quick setup_topic::tests::sample -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn sample() {
        let text = std::fs::read_to_string("tests/models/setup/dev.jsonl").unwrap();
        let en = crate::lang::by_code("en").unwrap();
        let (mut n, mut named) = (0, 0);
        let mut seen = 0;
        for l in text.lines().filter(|l| !l.trim().is_empty()) {
            let r: serde_json::Value = serde_json::from_str(l).unwrap();
            if r["label"] != "off_topic" {
                continue;
            }
            let said = r["text"].as_str().unwrap();
            n += 1;
            let got = span_in(en, said);
            named += got.is_some() as u32;
            if seen < 40 {
                seen += 1;
                let line = got.map(|t| LINE.replace("{}", &t)).unwrap_or_else(|| crate::setup_ai::OFF_TOPIC.into());
                println!("  {said:?} -> {line:?}");
            }
        }
        println!("topic named in {named} of {n} off-topic dev lines ({:.1}%)", 100.0 * named as f64 / n.max(1) as f64);
    }
}
