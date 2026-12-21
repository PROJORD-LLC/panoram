//! Pano's voices: the four Kokoro voices the owner picked, the voice model's files (downloaded
//! once), and turning a sentence into sound with the places it may stop (ends of syllables and
//! words, for interrupting, interrupt.rs).

use crate::neural::kokoro::{Kokoro, Trace, Weights, FRAME, MAX_IDS};
use crate::pronounce::{Language, Pronouncer};
use anyhow::{anyhow, bail, Context, Result};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The voice Pano uses until you pick another (chosen by the owner, Dec 20, 2026).
pub const DEFAULT_VOICE: &str = "af_heart";

#[derive(Debug, PartialEq)]
pub struct VoiceInfo {
    pub id: &'static str,
    pub name: &'static str,
    /// How it's described when listing them.
    pub who: &'static str,
    pub british: bool,
    pub man: bool,
}

pub const VOICES: &[VoiceInfo] = &[
    VoiceInfo { id: "af_heart", name: "Heart", who: "an American woman", british: false, man: false },
    VoiceInfo { id: "am_fenrir", name: "Fenrir", who: "an American man", british: false, man: true },
    VoiceInfo { id: "bf_isabella", name: "Isabella", who: "a British woman", british: true, man: false },
    VoiceInfo { id: "bm_fable", name: "Fable", who: "a British man", british: true, man: true },
];

pub fn info(id: &str) -> &'static VoiceInfo {
    VOICES.iter().find(|v| v.id == id).unwrap_or(&VOICES[0])
}

/// The model's phoneme symbols and their ids (Kokoro v1.0's config.json).
const VOCAB: &[(char, usize)] = &[('\u{3b}', 1), ('\u{3a}', 2), ('\u{2c}', 3), ('\u{2e}', 4), ('\u{21}', 5), ('\u{3f}', 6), ('\u{2014}', 9), ('\u{2026}', 10), ('\u{22}', 11), ('\u{28}', 12), ('\u{29}', 13), ('\u{201c}', 14), ('\u{201d}', 15), ('\u{20}', 16), ('\u{303}', 17), ('\u{2a3}', 18), ('\u{2a5}', 19), ('\u{2a6}', 20), ('\u{2a8}', 21), ('\u{1d5d}', 22), ('\u{ab67}', 23), ('\u{41}', 24), ('\u{49}', 25), ('\u{4f}', 31), ('\u{51}', 33), ('\u{53}', 35), ('\u{54}', 36), ('\u{57}', 39), ('\u{59}', 41), ('\u{1d4a}', 42), ('\u{61}', 43), ('\u{62}', 44), ('\u{63}', 45), ('\u{64}', 46), ('\u{65}', 47), ('\u{66}', 48), ('\u{68}', 50), ('\u{69}', 51), ('\u{6a}', 52), ('\u{6b}', 53), ('\u{6c}', 54), ('\u{6d}', 55), ('\u{6e}', 56), ('\u{6f}', 57), ('\u{70}', 58), ('\u{71}', 59), ('\u{72}', 60), ('\u{73}', 61), ('\u{74}', 62), ('\u{75}', 63), ('\u{76}', 64), ('\u{77}', 65), ('\u{78}', 66), ('\u{79}', 67), ('\u{7a}', 68), ('\u{251}', 69), ('\u{250}', 70), ('\u{252}', 71), ('\u{e6}', 72), ('\u{3b2}', 75), ('\u{254}', 76), ('\u{255}', 77), ('\u{e7}', 78), ('\u{256}', 80), ('\u{f0}', 81), ('\u{2a4}', 82), ('\u{259}', 83), ('\u{25a}', 85), ('\u{25b}', 86), ('\u{25c}', 87), ('\u{25f}', 90), ('\u{261}', 92), ('\u{265}', 99), ('\u{268}', 101), ('\u{26a}', 102), ('\u{29d}', 103), ('\u{26f}', 110), ('\u{270}', 111), ('\u{14b}', 112), ('\u{273}', 113), ('\u{272}', 114), ('\u{274}', 115), ('\u{f8}', 116), ('\u{278}', 118), ('\u{3b8}', 119), ('\u{153}', 120), ('\u{279}', 123), ('\u{27e}', 125), ('\u{27b}', 126), ('\u{281}', 128), ('\u{27d}', 129), ('\u{282}', 130), ('\u{283}', 131), ('\u{288}', 132), ('\u{2a7}', 133), ('\u{28a}', 135), ('\u{28b}', 136), ('\u{28c}', 138), ('\u{263}', 139), ('\u{264}', 140), ('\u{3c7}', 142), ('\u{28e}', 143), ('\u{292}', 147), ('\u{294}', 148), ('\u{2c8}', 156), ('\u{2cc}', 157), ('\u{2d0}', 158), ('\u{2b0}', 162), ('\u{2b2}', 164), ('\u{2193}', 169), ('\u{2192}', 171), ('\u{2197}', 172), ('\u{2198}', 173), ('\u{1d7b}', 177)];

fn id_of(c: char) -> Option<usize> {
    VOCAB.iter().find(|(v, _)| *v == c).map(|(_, i)| *i)
}

/// Vowel symbols: each is the centre of one syllable (diphthongs are one symbol in misaki).
fn is_vowel(c: char) -> bool {
    "AIOQWYaeiouæɑɐɒɔəɚɛɜɝɪʊʌᵊɨɯøœɤ".contains(c)
}

fn is_mark(c: char) -> bool {
    matches!(c, 'ˈ' | 'ˌ' | 'ː')
}

fn is_letter(c: char) -> bool {
    !(c == ' ' || ";:,.!?—…\"()“”".contains(c))
}

/// Where it may stop, as sample offsets: the end of every word, and inside a word where its
/// next syllable would begin. `chars` are the phoneme symbols spoken, each with its length in
/// samples.
pub fn stop_marks(chars: &[(char, usize)]) -> Vec<usize> {
    let mut ends = vec![0usize; chars.len()];
    let mut t = 0;
    for (i, (_, n)) in chars.iter().enumerate() {
        t += n;
        ends[i] = t;
    }
    let mut marks = vec![];
    let mut i = 0;
    while i < chars.len() {
        if !is_letter(chars[i].0) {
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && is_letter(chars[i].0) {
            i += 1;
        }
        let word = start..i;
        let nuclei: Vec<usize> = word.clone().filter(|&j| is_vowel(chars[j].0)).collect();
        for w in nuclei.windows(2) {
            let (a, b) = (w[0], w[1]);
            let cons: Vec<usize> = (a + 1..b).filter(|&j| !is_mark(chars[j].0) && !is_vowel(chars[j].0)).collect();
            // One consonant between two vowels starts the next syllable; of two or more, the
            // first closes this one ("is" ends with its "z"; "pick-er", "sent-ence").
            let last = if cons.len() <= 1 {
                // Keep a length mark with its vowel.
                let mut k = a;
                while k + 1 < b && chars[k + 1].0 == 'ː' {
                    k += 1;
                }
                k
            } else {
                cons[0]
            };
            marks.push(ends[last]);
        }
        marks.push(ends[i - 1]);
    }
    marks
}

/// The model and the voices, loaded once.
pub struct Model {
    kokoro: Kokoro,
    styles: HashMap<String, Vec<f32>>,
    us: OnceLock<Result<Pronouncer, String>>,
    gb: OnceLock<Result<Pronouncer, String>>,
}

/// A sentence turned into sound.
pub struct Spoken {
    pub samples: Vec<f32>,
    /// Sample offsets it may stop at (see [`stop_marks`]).
    pub marks: Vec<usize>,
    /// The quiet the model puts before the first sound and after the last, in samples.
    pub lead: usize,
    pub trail: usize,
}

/// The fade at a join between two pieces of one sentence: 4 ms, too short to hear, long enough
/// not to click.
const JOIN_FADE: usize = 96;
/// Quiet kept before the first sound of a reply, and at a join: 50 ms, so a sound that starts
/// softly (a breath, an "h") isn't cut.
pub const KEEP_LEAD: usize = 1_200;

impl Spoken {
    /// Ends where the last sound does: the piece that follows carries on the same sentence.
    pub fn trim_end(&mut self) {
        let keep = self.samples.len().saturating_sub(self.trail);
        self.samples.truncate(keep);
        let n = JOIN_FADE.min(keep);
        for (i, v) in self.samples[keep - n..].iter_mut().enumerate() {
            *v *= 1.0 - (i + 1) as f32 / n as f32;
        }
        self.marks.retain(|&m| m <= keep);
        self.trail = 0;
    }

    /// Starts just before the first sound (`keep` samples of the quiet left): the model puts a
    /// third of a second or more of quiet before every sentence, which is only right between
    /// sentences.
    pub fn trim_start(&mut self, keep: usize) {
        let cut = self.lead.saturating_sub(keep).min(self.samples.len());
        self.samples.drain(..cut);
        let n = JOIN_FADE.min(self.samples.len());
        for (i, v) in self.samples[..n].iter_mut().enumerate() {
            *v *= i as f32 / n as f32;
        }
        self.marks = self.marks.iter().filter(|&&m| m > cut).map(|&m| m - cut).collect();
        self.lead -= cut;
    }
}

/// Words that start a new part of a sentence, where a short pause sounds natural ("I opened it,
/// but it's empty").
const TURNS: &[&str] = &["but", "so", "because", "although", "though", "since", "unless", "which", "while", "whereas"];

/// The first few words of a long sentence, to say on their own so Pano starts talking sooner,
/// and the rest, made while they play. Breaks only where the sentence already pauses: a comma,
/// colon, semicolon or dash among its first eight words ("Jordan," on its own is fine), or before "but", "so", "because" and
/// the like (given a comma there). A question breaks only at its own punctuation, so its
/// rise stays with its last words. None when the sentence is short enough to start at once.
pub fn first_piece(sentence: &str) -> Option<(String, String)> {
    let words: Vec<&str> = sentence.split_whitespace().collect();
    if words.len() < 5 {
        return None;
    }
    let question = sentence.trim_end().ends_with('?');
    let room = |head: usize| head >= 1 && words.len() - head >= 3;
    let join = |a: &[&str]| a.join(" ");
    for i in 0..words.len().min(8) {
        let w = words[i];
        let head = i + 1;
        if w.ends_with([',', ';', ':', '\u{2014}']) && room(head) {
            return Some((join(&words[..head]), join(&words[head..])));
        }
        // A dash standing between words: "Done \u{2014} it's open".
        if matches!(w, "\u{2014}" | "-" | "\u{2013}") && room(i) {
            return Some((format!("{} \u{2014}", join(&words[..i])), join(&words[head..])));
        }
    }
    if question {
        return None;
    }
    (3..words.len().min(9))
        .find(|&i| {
            let w = words[i].to_lowercase();
            let prev = words[i - 1];
            TURNS.contains(&w.as_str()) && !prev.ends_with([',', ';', ':', '.']) && words.len() - i >= 3
        })
        .map(|i| (format!("{},", join(&words[..i])), join(&words[i..])))
}

/// The voice's folder under Panoram's models folder.
pub const DIR: &str = "voice";

pub fn dir() -> PathBuf {
    crate::config::models_dir().join(DIR)
}

/// Where the files come from: Projord's download server (Kokoro-82M's weights with weight norm
/// folded in, the four voices, and the pronunciation files; the weights in 256 MB parts), with
/// the same files on Hugging Face when it can't be reached. The full build carries them
/// (bundle.rs). Each file is checked against its SHA-256 wherever it came from (fetch.rs).
pub const REPO: &str = "https://builds.projord.com/models/kokoro-82m-panoram";
pub const BACKUP: &str = "https://huggingface.co/projord/kokoro-82m-panoram/resolve/main";
pub const SOURCES: [&str; 2] = [REPO, BACKUP];

/// Each file and its SHA-256. The weights are 32-bit until the owner picks 16-bit or 32-bit; to
/// swap them, upload the other file under the same name (scripts/upload-parts.py) and change its
/// SHA-256 here. Everyone already set up downloads it once, as the SHA-256 changed.
pub const FILES: &[(&str, &str)] = &[
    ("kokoro.safetensors", "2ebf36596bc48b5ac3595baccf81fc1bad53951e32a3397c44d77323bcb6f6c4"),
    ("voices.safetensors", "59f431c8ea0e78a8d6c8807d482860d4098e5c80803f27dd1c828431d55441cf"),
    ("us_gold.json", "dc414872a49a28ae6c141463d502fd945f3b2fde040484fdc47d00cc4612686f"),
    ("gb_gold.json", "29e62f4b60261c88f7f3c2c7811ca3825978948090b72d2b27d565b729282f71"),
    ("tagger.bin", "0f884fe5841b110c7457a3dd46c78236ad91dc6d028d4ebc37bb9f4c93c22bf3"),
    ("tagger_labels.txt", "b79457e307ea2d9264fb6dd79c83f75af636cb51bf05b513541536bcd16acea8"),
    ("guess_us.bin", "0b2f3fd62bce78b4e89fcab4a91161c607460b5d32d374001afc64a1cee65642"),
    ("guess_gb.bin", "334188b56eb05159d7359990ae919a8f6200bf5b538f3ab3c1231471a1f2f09c"),
];

/// The files, in `dir`.
pub fn files(dir: &Path) -> Vec<crate::fetch::File> {
    FILES.iter().map(|(f, sha)| crate::fetch::File::new(f, dir.join(f), sha)).collect()
}

/// Copies or downloads whatever's missing or changed. `say` gets progress for the status line.
pub fn ensure(dir: &Path, say: &dyn Fn(String)) -> Result<()> {
    let stop = std::sync::atomic::AtomicBool::new(false);
    crate::fetch::get("Pano's voice", &SOURCES, &files(dir), &stop, &|p| {
        if let Some(n) = p.percent().filter(|n| n % 10 == 0 && p.total > 1_000_000) {
            say(format!("Downloading Pano's voice\u{2026} {n}%"));
        }
    })
}

impl Model {
    pub fn load(dir: &Path) -> Result<Model> {
        crate::pronounce::data::set_dir(dir);
        let kokoro = Kokoro::load(Weights::read(&dir.join("kokoro.safetensors"))?)?;
        let v = Weights::read(&dir.join("voices.safetensors"))?;
        let mut styles = HashMap::new();
        for info in VOICES {
            let (shape, s) = v.get(info.id).with_context(|| format!("voice {}", info.id))?;
            if shape.iter().product::<usize>() != 510 * 256 {
                bail!("voice {} has the wrong size", info.id);
            }
            styles.insert(info.id.to_string(), s.clone());
        }
        Ok(Model { kokoro, styles, us: OnceLock::new(), gb: OnceLock::new() })
    }

    fn pronouncer(&self, british: bool) -> Result<&Pronouncer> {
        let cell = if british { &self.gb } else { &self.us };
        cell.get_or_init(|| Pronouncer::load(if british { Language::EnglishGB } else { Language::EnglishUS }))
            .as_ref()
            .map_err(|e| anyhow!("pronunciation: {e}"))
    }

    /// Loads the pronunciation for this voice now, so the first sentence doesn't wait for it.
    pub fn warm(&self, voice: &str) {
        let _ = self.pronouncer(info(voice).british);
    }

    pub fn phonemes(&self, voice: &str, text: &str) -> Result<String> {
        Ok(self.pronouncer(info(voice).british)?.phonemes(text))
    }

    /// One sentence in a voice. Longer than the model takes in one pass, it's split at spaces.
    pub fn say(&self, voice: &str, text: &str, speed: f32) -> Result<Spoken> {
        let ps = self.phonemes(voice, text)?;
        self.say_phonemes(voice, &ps, speed)
    }

    pub fn say_phonemes(&self, voice: &str, ps: &str, speed: f32) -> Result<Spoken> {
        let style_pack = self.styles.get(info(voice).id).ok_or_else(|| anyhow!("no voice {voice}"))?;
        let chars: Vec<char> = ps.chars().filter(|&c| id_of(c).is_some()).collect();
        let mut out = Spoken { samples: vec![], marks: vec![], lead: 0, trail: 0 };
        let pieces = split_ids(&chars, MAX_IDS - 2);
        let last = pieces.len().saturating_sub(1);
        for (n, piece) in pieces.into_iter().enumerate() {
            let ids: Vec<usize> = piece.iter().filter_map(|&c| id_of(c)).collect();
            if ids.is_empty() {
                continue;
            }
            let row = (ids.len() - 1).min(509);
            let style = &style_pack[row * 256..(row + 1) * 256];
            let (samples, durs) = self.kokoro.speak(&ids, style, speed, &mut Trace::default())?;
            // durs has the two ends; the phonemes are in between.
            let timed: Vec<(char, usize)> = piece.iter().zip(&durs[1..]).map(|(&c, &d)| (c, d * FRAME)).collect();
            let base = out.samples.len() + durs[0] * FRAME;
            out.marks.extend(stop_marks(&timed).into_iter().map(|m| m + base));
            if n == 0 {
                out.lead = durs[0] * FRAME;
            }
            if n == last {
                out.trail = durs.last().map_or(0, |d| d * FRAME).min(samples.len());
            }
            out.samples.extend(samples);
        }
        Ok(out)
    }
}

/// Splits phonemes into pieces the model takes in one pass, at spaces.
fn split_ids(chars: &[char], max: usize) -> Vec<&[char]> {
    let mut out = vec![];
    let mut rest = chars;
    while rest.len() > max {
        let cut = rest[..max].iter().rposition(|&c| c == ' ').filter(|&p| p > 0).unwrap_or(max);
        out.push(&rest[..cut]);
        rest = &rest[cut..];
        while rest.first() == Some(&' ') {
            rest = &rest[1..];
        }
    }
    if !rest.is_empty() {
        out.push(rest);
    }
    out
}

/// A reply split into sentences, each spoken as it's ready: bullet points and lines are their own
/// sentences.
pub fn sentences(text: &str) -> Vec<String> {
    let mut out = vec![];
    for line in text.lines() {
        let line = line.trim().trim_start_matches(['•', '-', '*']).trim();
        if line.is_empty() {
            continue;
        }
        let mut cur = String::new();
        let chars: Vec<char> = line.chars().collect();
        for (i, &c) in chars.iter().enumerate() {
            cur.push(c);
            let end = matches!(c, '.' | '!' | '?' | '…') && chars.get(i + 1).is_none_or(|n| n.is_whitespace());
            // "e.g." and "Dr." aren't ends: a lower-case letter follows.
            let next_lower = chars.get(i + 2).is_some_and(|n| n.is_lowercase());
            if end && !next_lower && cur.trim().chars().filter(|c| c.is_alphanumeric()).count() > 1 {
                out.push(cur.trim().to_string());
                cur.clear();
            }
        }
        if !cur.trim().is_empty() {
            out.push(cur.trim().to_string());
        }
    }
    out
}

/// "What voices are there?"
pub fn asks_list(text: &str) -> bool {
    let t = norm(text);
    const ASKS: &[&str] = &[
        "what voices are there", "what voices do you have", "which voices are there", "which voices do you have",
        "list voices", "list the voices", "list your voices", "what voices can you use", "what voices can i pick",
        "what voices can i choose", "show me the voices", "what are the voices", "what are your voices", "voices",
        "what other voices are there", "what other voices do you have", "change your voice", "change voice",
        "what voices can i hear", "let me hear the voices", "let me hear your voices", "can i hear the voices",
    ];
    ASKS.iter().any(|a| norm(a) == t)
}

/// What Pano says for "what voices are there?": each voice introduces itself in its own voice,
/// between a line before and after in the current one. Draft lines, for the owner to refine.
pub fn list_lines(current: &str) -> Vec<(&'static str, String)> {
    let me = info(current).id;
    let mut out = vec![(me, "Here they are.".to_string())];
    out.extend(VOICES.iter().map(|v| (v.id, format!("Hi, I'm {}.", v.name))));
    out.push((me, "Which one would you like?".to_string()));
    out
}

/// What a voice says when you ask to hear it, without switching to it. A draft line.
pub fn sample_line(v: &VoiceInfo) -> String {
    format!("Hi, I'm {}. This is how I'd sound reading your replies.", v.name)
}

/// The voice described by these (normalised) words: a name, or "British", "American", "man",
/// "woman" in any mix.
fn described(words: &[&str]) -> Option<&'static VoiceInfo> {
    if let Some(v) = VOICES.iter().find(|v| words.contains(&v.name.to_lowercase().as_str())) {
        return Some(v);
    }
    let british = ["british", "english", "uk"].iter().any(|w| words.contains(w));
    let american = ["american", "us", "usa"].iter().any(|w| words.contains(w));
    let man = ["man", "man's", "mans", "male", "guy", "guy's", "men"].iter().any(|w| words.contains(w));
    let woman = ["woman", "woman's", "womans", "female", "lady", "lady's", "women", "girl"].iter().any(|w| words.contains(w));
    if !(british || american || man || woman) {
        return None;
    }
    VOICES.iter().find(|v| (!british || v.british) && (!american || !v.british) && (!man || v.man) && (!woman || !v.man))
}

/// "Switch to the British man's voice", "use Fenrir", "talk like an American woman": the voice
/// asked for, to switch to.
pub fn asks_switch(text: &str) -> Option<&'static VoiceInfo> {
    let t = norm(text);
    let words: Vec<&str> = t.split_whitespace().collect();
    const VERBS: &[&str] = &["switch", "change", "use", "pick", "choose", "set", "give", "talk", "speak", "sound", "go"];
    if asks_try(text).is_some() || (!words.first().is_some_and(|w| VERBS.contains(w)) && !t.contains("voice")) {
        return None;
    }
    let by_name = VOICES.iter().any(|v| words.contains(&v.name.to_lowercase().as_str()));
    if !by_name && !t.contains("voice") && !t.contains("accent") && !matches!(words.first(), Some(&"talk") | Some(&"speak") | Some(&"sound")) {
        return None;
    }
    described(&words)
}

/// "Let me hear Fenrir", "try Isabella", "what does the British man sound like?": the voice to
/// play a sample in, without switching to it.
pub fn asks_try(text: &str) -> Option<&'static VoiceInfo> {
    let t = norm(text);
    let words: Vec<&str> = t.split_whitespace().collect();
    let asks = t.starts_with("let hear")
        || t.starts_with("let try")
        || t.starts_with("try")
        || t.starts_with("hear")
        || t.starts_with("play")
        || t.starts_with("sample")
        || t.starts_with("i want hear")
        || t.starts_with("i'd like hear")
        || (t.starts_with("what does") && t.ends_with("sound like"))
        || (t.starts_with("how does") && t.ends_with("sound"));
    if !asks {
        return None;
    }
    let by_name = VOICES.iter().any(|v| words.contains(&v.name.to_lowercase().as_str()));
    if !by_name && !t.contains("voice") && !t.contains("accent") && !t.contains("sound") {
        return None;
    }
    described(&words)
}

/// Just a voice's name ("Fenrir", "Fenrir please"), as an answer right after the list.
pub fn named(text: &str) -> Option<&'static VoiceInfo> {
    let t = norm(text);
    let t = t.trim_end_matches(" voice").trim_end_matches(" one");
    VOICES.iter().find(|v| t == v.name.to_lowercase())
}

fn norm(text: &str) -> String {
    let t: String = text
        .to_lowercase()
        .replace('\u{2019}', "'")
        .chars()
        .map(|c| if c.is_alphanumeric() || c == ' ' || c == '\'' { c } else { ' ' })
        .collect();
    const FILLER: &[&str] = &["hey", "pano", "panoram", "please", "can", "could", "you", "now", "ok", "okay", "the", "a", "to", "your", "me", "of", "instead"];
    t.split_whitespace().map(|w| w.trim_end_matches("'s").trim_matches('\'')).filter(|w| !w.is_empty() && !FILLER.contains(w)).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The whole path on this computer (the files in the models folder): text → phonemes → sound,
    /// in every voice, timed; plus the song, the old computer voice and the ways of stopping, as
    /// WAVs in PANORAM_VOICE_OUT for listening.
    /// cargo test --profile quick voice_end_to_end -- --ignored --nocapture
    #[test]
    #[ignore]
    fn voice_end_to_end() {
        let Ok(out) = std::env::var("PANORAM_VOICE_OUT") else { return };
        let out = PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        let t = std::time::Instant::now();
        let m = Model::load(&dir()).unwrap();
        println!("load {:?}", t.elapsed());
        let t = std::time::Instant::now();
        m.warm("af_heart");
        m.warm("bf_isabella");
        println!("pronunciation load {:?}", t.elapsed());
        for v in ["af_heart", "bm_fable"] {
            for s in ["Sure, I opened Spotify.", "Done.", "Which profile should I use?"] {
                let t = std::time::Instant::now();
                let ps = m.phonemes(v, s).unwrap();
                let tp = t.elapsed();
                let sp = m.say_phonemes(v, &ps, 1.0).unwrap();
                println!("{v} {s:?}: phonemes {tp:?}, sound {:?} for {:.2} s", t.elapsed() - tp, sp.samples.len() as f32 / 24000.0);
            }
        }
        let reply = "Sure, I opened Spotify. It's playing your Discover Weekly playlist now, and the volume is at half.";
        for v in VOICES {
            let mut first = None;
            let mut all = vec![];
            let t = std::time::Instant::now();
            for s in sentences(reply) {
                let sp = m.say(v.id, &s, 1.0).unwrap();
                first.get_or_insert(t.elapsed());
                all.extend(sp.samples);
            }
            println!("{}: first sound after {:?}; {:.2} s of speech in {:?}", v.id, first.unwrap(), all.len() as f32 / 24000.0, t.elapsed());
            crate::neural::kokoro::write_wav(&out.join(format!("voice-{}.wav", v.id)), &all).unwrap();
        }
        let mut listed = vec![];
        for (v, line) in list_lines(DEFAULT_VOICE) {
            listed.extend(m.say(v, &line, 1.0).unwrap().samples);
            listed.extend(std::iter::repeat_n(0.0, 9_600));
        }
        crate::neural::kokoro::write_wav(&out.join("voices-list.wav"), &listed).unwrap();
        let (song, _) = crate::daisy::sing();
        crate::neural::kokoro::write_wav(&out.join("daisy-bell.wav"), &song).unwrap();
        let ps = m.phonemes("af_heart", "Hello. I am talking like an old computer until we are done.").unwrap();
        crate::neural::kokoro::write_wav(&out.join("old-computer-voice.wav"), &crate::daisy::speak(&ps)).unwrap();
        // Stopping: the same reply cut 1.3 s in, plain stop, fade then stop, fade then finish the
        // syllable.
        let sp = m.say("af_heart", "Chrome is open and showing its profile picker. Which profile should I use?", 1.0).unwrap();
        let at = (1.3 * 24000.0) as usize;
        let fade = |x: &mut [f32], from: usize, len: usize, to: f32| {
            for (i, v) in x[from..].iter_mut().enumerate() {
                let g = if i < len { 1.0 + (to - 1.0) * i as f32 / len as f32 } else { to };
                *v *= g;
            }
        };
        let cut = |x: &mut Vec<f32>, stop: usize| {
            let f = 288.min(x.len() - stop);
            for i in 0..f {
                x[stop + i] *= 1.0 - i as f32 / f as f32;
            }
            x.truncate(stop + f);
            x.extend(std::iter::repeat_n(0.0, 12000));
        };
        // Detection: 60 ms to fade down, ~120 ms more to be sure it's a voice.
        let duck = at + 1440;
        let sure = at + 1440 + 2880;
        let mut plain = sp.samples.clone();
        cut(&mut plain, duck);
        let mut faded = sp.samples.clone();
        fade(&mut faded, duck, 1440, 0.18);
        cut(&mut faded, sure);
        let mut syl = sp.samples.clone();
        fade(&mut syl, duck, 1440, 0.18);
        let mark = sp.marks.iter().copied().find(|&m| m >= sure + 288).unwrap_or(syl.len());
        cut(&mut syl, mark);
        println!("stop after the first sound: plain {} ms, fade {} ms, syllable {} ms", (duck + 288 - at) / 24, (sure + 288 - at) / 24, (mark.max(sure) + 288 - at) / 24);
        for (name, x) in [("stop-plain", plain), ("stop-fade", faded), ("stop-syllable", syl)] {
            crate::neural::kokoro::write_wav(&out.join(format!("{name}.wav")), &x).unwrap();
        }
    }

    /// How soon the first sound is ready: each line made whole, then as a short first piece
    /// and the rest, with the pause at the join; both as WAVs in PANORAM_VOICE_OUT to compare by
    /// ear. Also the pitch at the end of a statement, a question and an exclamation.
    /// PANORAM_VOICE_OUT=dir cargo test --profile quick first_sound_timing -- --ignored --nocapture
    #[test]
    #[ignore]
    fn first_sound_timing() {
        let Ok(out) = std::env::var("PANORAM_VOICE_OUT") else { return };
        let out = PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        let m = Model::load(&dir()).unwrap();
        m.warm("af_heart");
        let _ = m.say("af_heart", "Warming up.", 1.0);
        let lines = [
            "Jordan, want me to get better at Chrome and your other apps?",
            "I'd learn from recordings of how you use them.",
            "Thanks, Jordan. If you ever want to stop, just let me know.",
            "Done! I've moved the Claude Code window to the top-right corner out of the way of Visual Studio Code.",
            "I tried to undo a fill, but there is no fill to undo.",
            "Before we start, please read the terms and privacy notice on screen.",
            "It's going well, thanks for asking. What can I help you with?",
            "Sure, I opened Spotify.",
        ];
        // The quickest of five tries: other programs on the computer slow single runs down.
        let timed = |text: &str| -> (Spoken, f32) {
            let mut best = f32::MAX;
            let mut out = None;
            for _ in 0..5 {
                let t = std::time::Instant::now();
                let s = m.say("af_heart", text, 1.0).unwrap();
                best = best.min(t.elapsed().as_secs_f32() * 1000.0);
                out = Some(s);
            }
            (out.unwrap(), best)
        };
        for (n, line) in lines.iter().enumerate() {
            let first = sentences(line).remove(0);
            let (whole, whole_ms) = timed(&first);
            let (joined, summary) = match first_piece(&first) {
                Some((head, tail)) => {
                    let (mut h, head_ms) = timed(&head);
                    let (mut r, tail_ms) = timed(&tail);
                    let (trail, lead) = (h.trail, r.lead);
                    h.trim_start(KEEP_LEAD);
                    h.trim_end();
                    r.trim_start(KEEP_LEAD);
                    let plays = h.samples.len() as f32 / 24.0;
                    let mut joined = h.samples.clone();
                    joined.extend(&r.samples);
                    let summary = format!(
                        "pieced: heard after {:.0} ms ({:?} made in {head_ms:.0} ms, plays {plays:.0} ms), rest made in {tail_ms:.0} ms{}; trimmed {} + {} ms at the join",
                        head_ms + 50.0,
                        head,
                        if tail_ms > plays { " (late)" } else { "" },
                        trail / 24,
                        lead / 24
                    );
                    (joined, summary)
                }
                None => {
                    let (mut w, _) = (m.say("af_heart", &first, 1.0).unwrap(), 0);
                    w.trim_start(KEEP_LEAD);
                    (w.samples, format!("not split: heard after {:.0} ms with the quiet before it trimmed", whole_ms + 50.0))
                }
            };
            let rms = |x: &[f32]| (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt();
            // Where the sound really starts: the first 10 ms loud enough to hear.
            let heard = whole.samples.chunks(240).position(|c| rms(c) > 0.01).unwrap_or(0) * 10;
            println!(
                "{first:?}\n  before: heard after {:.0} ms (made in {whole_ms:.0} ms, {:.2} s of speech; quiet {} ms before, {} ms after; sound from {heard} ms, quiet part rms {:.4})\n  now: {summary}",
                whole_ms + heard as f32,
                whole.samples.len() as f32 / 24000.0,
                whole.lead / 24,
                whole.trail / 24,
                rms(&whole.samples[..whole.lead.min(whole.samples.len())])
            );
            crate::neural::kokoro::write_wav(&out.join(format!("line{n}-whole.wav")), &whole.samples).unwrap();
            crate::neural::kokoro::write_wav(&out.join(format!("line{n}-pieced.wav")), &joined).unwrap();
        }
        let style = &m.styles["af_heart"];
        // Inflection: the model's pitch over the last word, for the same words ending three ways.
        for text in ["It's on.", "It's on?", "It's on!", "Is it on?", "You want the British voice.", "You want the British voice?", "Do you want the British voice?", "That's amazing.", "That's amazing!"] {
            let ps = m.phonemes("af_heart", text).unwrap();
            let ids: Vec<usize> = ps.chars().filter_map(id_of).collect();
            let row = (ids.len() - 1).min(509);
            let mut tr = Trace { keep: true, ..Default::default() };
            let (_, durs) = m.kokoro.speak(&ids, &style[row * 256..(row + 1) * 256], 1.0, &mut tr).unwrap();
            let f0 = &tr.stages.iter().find(|(n, _)| n == "f0").unwrap().1;
            // f0 is at twice the frame rate; the end token is left out.
            let end = 2 * (durs.iter().sum::<usize>() - durs.last().unwrap());
            let voiced: Vec<f32> = f0[..end].iter().copied().filter(|&v| v > 50.0).collect();
            let k = voiced.len() / 5;
            let avg = |s: &[f32]| s.iter().sum::<f32>() / s.len().max(1) as f32;
            let tail: Vec<String> = voiced[voiced.len().saturating_sub(12)..].iter().map(|v| format!("{v:.0}")).collect();
            println!("{text:?} {ps:?}: pitch mid {:.0} Hz, last fifth {:.0} Hz; last 12: {}", avg(&voiced[k * 2..k * 3]), avg(&voiced[voiced.len() - k..]), tail.join(" "));
        }
    }

    #[test]
    fn hears_voice_requests() {
        assert!(asks_list("What voices are there?"));
        assert!(asks_list("Pano, what voices do you have?"));
        assert!(!asks_list("Open the voices folder"));
        let id = |t: &str| asks_switch(t).map(|v| v.id);
        assert_eq!(id("Switch to the British man's voice."), Some("bm_fable"));
        assert_eq!(id("Use the American woman's voice"), Some("af_heart"));
        assert_eq!(id("Change your voice to a British woman"), Some("bf_isabella"));
        assert_eq!(id("Use Fenrir's voice"), Some("am_fenrir"));
        assert_eq!(id("Use Fenrir"), Some("am_fenrir"));
        assert_eq!(id("Switch to a man's voice"), Some("am_fenrir"));
        assert_eq!(id("Talk with a British accent"), Some("bf_isabella"));
        assert_eq!(id("Open the British Museum website"), None);
        assert_eq!(id("Use Chrome"), None);
        // Trying a voice isn't switching to it.
        assert_eq!(id("Let me hear Fenrir"), None);
        assert_eq!(id("Try Isabella"), None);
        assert!(asks_list("Change your voice"));
        let tried = |t: &str| asks_try(t).map(|v| v.id);
        assert_eq!(tried("Let me hear Fenrir"), Some("am_fenrir"));
        assert_eq!(tried("Try Isabella."), Some("bf_isabella"));
        assert_eq!(tried("What does the British man sound like?"), Some("bm_fable"));
        assert_eq!(tried("Let me hear the American woman's voice"), Some("af_heart"));
        assert_eq!(tried("Use Fenrir"), None);
        assert_eq!(tried("Try again"), None);
        assert_eq!(tried("Play some music"), None);
        assert_eq!(named("Fable."), Some(info("bm_fable")));
        assert_eq!(named("Fenrir please"), Some(info("am_fenrir")));
        assert_eq!(named("Fable the British man"), None);
    }

    #[test]
    fn lists_each_voice_in_its_own_voice() {
        let lines = list_lines("bm_fable");
        assert_eq!(lines.first().map(|l| l.0), Some("bm_fable"));
        assert_eq!(lines.last().map(|l| l.0), Some("bm_fable"));
        for v in VOICES {
            assert!(lines.iter().any(|(id, line)| *id == v.id && line.contains(v.name)), "{} doesn't introduce itself", v.name);
        }
        assert!(sample_line(info("am_fenrir")).contains("Fenrir"));
    }

    #[test]
    fn starts_long_sentences_with_a_short_piece() {
        let piece = |s: &str| first_piece(s).map(|(a, b)| (a, b));
        let p = |a: &str, b: &str| Some((a.to_string(), b.to_string()));
        // Short: said whole.
        assert_eq!(piece("Sure, I opened Spotify."), None);
        assert_eq!(piece("It's going well, thanks for asking."), p("It's going well,", "thanks for asking."));
        // At the sentence's own pause.
        assert_eq!(piece("Thanks for asking, it's going well and I'm ready to help."), p("Thanks for asking,", "it's going well and I'm ready to help."));
        assert_eq!(piece("I tried to undo a fill, but there is no fill to undo."), p("I tried to undo a fill,", "but there is no fill to undo."));
        // Before "but", "so", "because": given the comma it would have there.
        assert_eq!(piece("The file is open now so you can start editing it."), p("The file is open now,", "so you can start editing it."));
        // A question keeps its rise: split only at its own punctuation.
        assert_eq!(piece("Do you want me to open it now so you can read the whole thing?"), None);
        assert_eq!(piece("Jordan, want me to get better at Chrome and your other apps?").map(|(a, _)| a), Some("Jordan,".to_string()));
        // Nowhere natural to break: said whole.
        assert_eq!(piece("I moved the Claude Code window to the top right corner of the screen."), None);
    }

    #[test]
    fn splits_sentences() {
        assert_eq!(sentences("Hi. I opened it, e.g. the file. Done!"), vec!["Hi.", "I opened it, e.g. the file.", "Done!"]);
        assert_eq!(sentences("I have four voices:\n\u{2022} Heart\n\u{2022} Fable"), vec!["I have four voices:", "Heart", "Fable"]);
    }

    #[test]
    fn stops_where_syllables_end() {
        // "ɪz" (is): one syllable, finished whole, z included.
        let t = |s: &str| -> Vec<(char, usize)> { s.chars().map(|c| (c, 1)).collect() };
        assert_eq!(stop_marks(&t("ɪz")), vec![2]);
        // "pˈɪkəɹ" (picker): pi | kəɹ — the k starts the second syllable.
        assert_eq!(stop_marks(&t("pˈɪkəɹ")), vec![3, 6]);
        // "sˈɛntəns": sen | təns (the stress mark counts as a sound here).
        assert_eq!(stop_marks(&t("sˈɛntəns")), vec![4, 8]);
        // Two words: each end counts.
        assert_eq!(stop_marks(&t("hˈI ðˈɛɹ.")), vec![3, 8]);
    }
}
