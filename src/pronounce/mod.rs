//! Turns English text into the phonemes Pano's voice (Kokoro) speaks.
//!
//! Forked from misaki-rs 0.12.0 (MIT, Copyright (c) 2026 Michele Yin), itself a port of
//! misaki 0.9.4 (Apache-2.0, hexgrad). Panoram's changes: only the gold dictionaries (the silver
//! ones and the espeak-ng fallback are GPL-derived, so they're gone), the dictionaries and the
//! tagger are read from the voice's folder instead of being built into the program, and unknown
//! words go to Panoram's own small model.

pub mod data;
pub mod fallback;
pub mod g2p;
pub mod guess;
pub mod language;
pub mod languages;
pub mod lexicon;
pub mod maths;
pub mod normalize;
pub mod other;
pub mod norms;
pub mod spacy_tagger;
pub mod spacy_tokenizer;
pub mod spacy_tokenizer_data;
pub mod symbols;
pub mod token;
pub mod unicode_numeric_data;

pub use g2p::G2P;
pub use language::Language;

/// Text in, Kokoro's phonemes out: [`normalize`] (what's written as it's said), then the gold
/// dictionaries and misaki's rules, then Panoram's unknown-word model for anything left.
pub struct Pronouncer {
    g2p: G2P,
}

impl Pronouncer {
    pub fn load(lang: Language) -> Result<Pronouncer, String> {
        // The unknown-word model loads beside the dictionary and the tagger. Without it, an
        // unknown word is skipped rather than said wrong.
        let (guess, g2p) = std::thread::scope(|s| {
            let guess = s.spawn(|| guess::Guess::load(lang.is_british()).ok());
            let g2p = G2P::new(lang);
            (guess.join().ok().flatten(), g2p)
        });
        let mut g2p = g2p?;
        g2p.set_fallback(guess.map(|g| Box::new(g) as Box<dyn fallback::Fallback>));
        // Kokoro has no symbol for "unknown": leave such a word out.
        g2p.unk = String::new();
        Ok(Pronouncer { g2p })
    }

    pub fn phonemes(&self, text: &str) -> String {
        let said = normalize::normalize(text);
        self.g2p.g2p(&said).map(|(ps, _)| ps).unwrap_or_default()
    }

    /// Whether the guide has to guess `word`: no dictionary or rule has it, so the unknown-word
    /// model says it (names and foreign words, where the guide goes wrong).
    pub fn guesses(&self, word: &str) -> bool {
        g2p::GUESSED.with(|g| g.set(0));
        let _ = self.phonemes(word);
        g2p::GUESSED.with(|g| g.get()) > 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn tells_a_guessed_word_from_a_known_one() {
        let Ok(p) = Pronouncer::load(Language::EnglishUS) else { return };
        assert!(!p.guesses("water") && !p.guesses("mother"), "in the dictionaries");
        assert!(p.guesses("Thivyanka"), "a name no dictionary has");
        assert!(!p.guesses("water"), "counted per word, not left over");
    }

    #[test]
    fn says_projords_names_as_the_owner_does() {
        let Ok(us) = G2P::new(Language::EnglishUS) else { return };
        let (ps, _) = us.g2p("Pano, Panoram's maker is Projord, and Panomus too.").unwrap();
        for want in ["pˈænO", "pˈænəɹˌæmz", "pɹˈOʤˌɔɹd", "pˈænəməs"] {
            assert!(ps.contains(want), "{want} missing from {ps}");
        }
    }

    /// Words spelled the same but said differently ("read" as reed or red) follow the sentence.
    #[test]
    fn heteronyms_follow_the_sentence() {
        let Ok(us) = G2P::new(Language::EnglishUS) else { return };
        let say = |t: &str| us.g2p(t).unwrap().0;
        let cases: &[(&str, &str)] = &[
            ("please agree to Panoram's Terms of Use and read its Privacy Policy.", "ɹˈid"),
            ("Before we get started, please agree to Panoram's Terms of Use and read its Privacy Policy, both updated December 21, 2026.", "ɹˈid"),
            ("I can read the terms again.", "ɹˈid"),
            ("Please read the terms.", "ɹˈid"),
            ("Have you read the Privacy Policy?", "ɹˈɛd"),
            ("I read it yesterday.", "ɹˈɛd"),
        ];
        let mut wrong = vec![];
        for (text, want) in cases {
            let ps = say(text);
            println!("{text}\n  {ps}");
            if !ps.contains(want) {
                wrong.push(format!("{text}: wanted {want} in {ps}"));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// Speed and output on a file of sentences, one per line:
    /// PANORAM_G2P_SENTENCES=path cargo test --release g2p_speed -- --ignored --nocapture
    /// With PANORAM_G2P_OUT, writes {"us": [...], "gb": [...]} for comparing with misaki.
    #[test]
    #[ignore]
    fn g2p_speed() {
        let Ok(path) = std::env::var("PANORAM_G2P_SENTENCES") else { return };
        let text = std::fs::read_to_string(path).unwrap();
        let sents: Vec<&str> = text.lines().collect();
        let mut out = serde_json::Map::new();
        for (name, lang) in [("us", Language::EnglishUS), ("gb", Language::EnglishGB)] {
            let t = Instant::now();
            let g = G2P::new(lang).unwrap();
            let load = t.elapsed();
            let t = Instant::now();
            let v: Vec<serde_json::Value> = sents.iter().map(|s| g.g2p(s).map(|r| r.0).unwrap_or_default().into()).collect();
            let run = t.elapsed();
            // The tagger alone, on each sentence's words.
            let t = Instant::now();
            for s in &sents {
                let _ = g.tag_only(s);
            }
            let tag = t.elapsed();
            println!("{name}: load {load:?}; {} sentences {run:?} ({:?} each); tagger alone {:?} each", sents.len(), run / sents.len() as u32, tag / sents.len() as u32);
            out.insert(name.into(), v.into());
        }
        // The whole step, with the text step and the unknown-word model.
        for (name, lang) in [("us", Language::EnglishUS), ("gb", Language::EnglishGB)] {
            let p = Pronouncer::load(lang).unwrap();
            let t = Instant::now();
            let v: Vec<serde_json::Value> = sents.iter().map(|s| p.phonemes(s).into()).collect();
            println!("{name} whole: {:?} each", t.elapsed() / sents.len() as u32);
            out.insert(format!("{name}_whole"), v.into());
        }
        if let Ok(p) = std::env::var("PANORAM_G2P_OUT") {
            std::fs::write(p, serde_json::to_string(&out).unwrap()).unwrap();
        }
    }
}
