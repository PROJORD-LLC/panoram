//! Pano's languages other than English (plan part I): each language's own pronunciation step
//! (languages/*.rs), and for Hindi, Japanese and Mandarin, English words in Latin letters sent to
//! the English step, as misaki does with its English fallback.

use super::languages::{french, hindi, italian, japanese, mandarin, portuguese, spanish};
use std::path::Path;

pub enum Other {
    Spanish,
    French,
    Italian,
    Portuguese,
    Hindi,
    Japanese(japanese::Japanese),
    Mandarin(mandarin::Mandarin),
}

impl Other {
    /// The step for a language code (lang/*.rs), with its files (if it has any) read from `dir`.
    pub fn load(code: &str, dir: &Path) -> Result<Other, String> {
        Ok(match code {
            "es" => Other::Spanish,
            "fr" => Other::French,
            "it" => Other::Italian,
            "pt-BR" => Other::Portuguese,
            "hi" => Other::Hindi,
            "ja" => Other::Japanese(japanese::Japanese::load(dir)?),
            "zh" => Other::Mandarin(mandarin::Mandarin::load(dir)?),
            _ => return Err(format!("no pronunciation for {code}")),
        })
    }

    /// Whether Latin-letter words go to the English step.
    fn latin_is_english(&self) -> bool {
        matches!(self, Other::Hindi | Other::Japanese(_) | Other::Mandarin(_))
    }

    fn native(&self, text: &str) -> String {
        match self {
            Other::Spanish => spanish::phonemes(text),
            Other::French => french::phonemes(text),
            Other::Italian => italian::phonemes(text),
            Other::Portuguese => portuguese::phonemes(text),
            Other::Hindi => hindi::phonemes(text),
            Other::Japanese(j) => j.phonemes(text),
            Other::Mandarin(m) => m.phonemes(text),
        }
    }

    /// A sentence's phonemes. `english` says an English run (for the languages that mix them in).
    pub fn phonemes(&self, text: &str, english: &dyn Fn(&str) -> String) -> String {
        if !self.latin_is_english() {
            return self.native(text);
        }
        let mut out: Vec<String> = vec![];
        for (latin, run) in runs(text) {
            let ps = if latin { english(run) } else { self.native(run) };
            let ps = ps.trim();
            if !ps.is_empty() {
                out.push(ps.to_string());
            }
        }
        out.join(" ")
    }
}

/// The text cut into runs of Latin-letter words (with the spaces, apostrophes and hyphens
/// between them) and everything else. Digits and punctuation stay with the language's own run.
pub fn runs(text: &str) -> Vec<(bool, &str)> {
    let mut out = vec![];
    let mut start = 0;
    let mut cur: Option<bool> = None;
    let latin = |c: char| c.is_ascii_alphabetic() || ('\u{C0}'..='\u{24F}').contains(&c);
    for (i, c) in text.char_indices() {
        let kind = if latin(c) {
            Some(true)
        } else if c == ' ' || c == '\'' || c == '-' {
            None
        } else {
            Some(false)
        };
        let Some(k) = kind else { continue };
        match cur {
            Some(was) if was != k => {
                // The run ends at the last character of its own kind.
                let end = if was { text[..i].trim_end().len() } else { i };
                out.push((was, &text[start..end]));
                start = end;
                cur = Some(k);
            }
            None => cur = Some(k),
            _ => {}
        }
    }
    if let Some(k) = cur {
        out.push((k, &text[start..]));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_english_words_out() {
        let r = runs("我打开了Google Chrome，有25个标签页。");
        assert_eq!(r, vec![(false, "我打开了"), (true, "Google Chrome"), (false, "，有25个标签页。")]);
        let r = runs("मैंने Chrome खोला");
        assert_eq!(r.iter().map(|(l, s)| (*l, s.trim())).collect::<Vec<_>>(), vec![(false, "मैंने"), (true, "Chrome"), (false, "खोला")]);
    }

    #[test]
    fn rule_languages_speak() {
        for code in ["es", "fr", "it", "pt-BR", "hi"] {
            let o = Other::load(code, Path::new(".")).unwrap();
            let ps = o.phonemes(match code { "hi" => "नमस्ते", "fr" => "Bonjour.", "it" => "Ciao.", _ => "Hola." }, &|_| String::new());
            assert!(!ps.trim().is_empty(), "{code}");
        }
    }
}
