//! Hearing the sounds of a word, not only its spelling: a phone recognizer that turns a short
//! clip of the user's voice into the sounds they said (IPA). When the user corrects how Pano says
//! their name, it hears the name in their own voice, and Pano says it that way from then on
//! (own_words.rs). Whisper gives only the spelling, which can't tell an Arabic "Muhammad" from an
//! English one.
//!
//! The recognizer is ZIPA-CR small (Zhu et al., ACL 2025, "ZIPA: A family of efficient models for
//! multilingual phone recognition"; the 500k-step checkpoint, CC BY 4.0, anyspeech on Hugging
//! Face): a 64-million-weight Zipformer trained on 17,000 hours of speech in 88 languages, here as
//! its 8-bit ONNX file with the position tables' fallback branches taken out (they're only for
//! clips over 20 s) and its constant parts worked out ahead (`scripts/zipa-prepare.py`). It runs
//! on the processor (run.rs), on this computer only: the audio goes nowhere.

pub mod align;
pub mod map;
mod run;

use anyhow::{anyhow, bail, Result};
use candle_core::{Device, Tensor};
use std::path::{Path, PathBuf};

/// The recognizer's folder under Panoram's models folder.
pub const DIR: &str = "phones";
pub const FILE: &str = "zipa-small.onnx";
/// Projord's download server. The full build carries it (bundle.rs), so it works offline.
pub const REPO: &str = "https://builds.projord.com/models/zipa-small-crctc-500k-panoram";
pub const SOURCES: [&str; 1] = [REPO];
/// Its SHA-256, so only that exact file is used.
pub const SHA256: &str = "b04f219ac22ba108d6fbaea16917d6b188e96780415fd6a3c356559519f3d03b";

/// Longest clip it hears: its position tables cover 20 s.
pub const MAX_SAMPLES: usize = 15 * 16_000;

/// The recognizer's sounds, by number (its tokens.txt). 0 is "nothing new here" (CTC's blank),
/// 3 the start of a word.
pub const TOKENS: [&str; 127] = [
    "<blk>", "<sos/eos>", "<unk>", "\u{2581}", "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q", "r", "s",
    "t", "u", "v", "w", "x", "y", "z", "\u{e6}", "\u{e7}", "\u{f0}", "\u{f8}", "\u{127}", "\u{14b}", "\u{153}", "\u{1c0}", "\u{1c1}", "\u{1c2}",
    "\u{1c3}", "\u{250}", "\u{251}", "\u{252}", "\u{253}", "\u{254}", "\u{255}", "\u{256}", "\u{257}", "\u{258}", "\u{259}", "\u{25b}",
    "\u{25c}", "\u{25e}", "\u{25f}", "\u{260}", "\u{262}", "\u{263}", "\u{264}", "\u{265}", "\u{266}", "\u{267}", "\u{268}", "\u{26a}",
    "\u{26c}", "\u{26d}", "\u{26e}", "\u{26f}", "\u{270}", "\u{271}", "\u{272}", "\u{273}", "\u{274}", "\u{275}", "\u{276}", "\u{278}",
    "\u{279}", "\u{27a}", "\u{27b}", "\u{27d}", "\u{27e}", "\u{280}", "\u{281}", "\u{282}", "\u{283}", "\u{284}", "\u{288}", "\u{289}",
    "\u{28a}", "\u{28b}", "\u{28c}", "\u{28d}", "\u{28e}", "\u{28f}", "\u{290}", "\u{291}", "\u{292}", "\u{294}", "\u{295}", "\u{298}",
    "\u{299}", "\u{29b}", "\u{29c}", "\u{29d}", "\u{29f}", "\u{2a1}", "\u{2a2}", "\u{2b0}", "\u{2b2}", "\u{2b7}", "\u{2bc}", "\u{2d0}",
    "\u{2de}", "\u{2e0}", "\u{2e4}", "\u{303}", "\u{31a}", "\u{325}", "\u{329}", "\u{32a}", "\u{334}", "\u{33a}", "\u{3b2}", "\u{3b8}",
    "\u{3c7}", "\u{1d91}", "\u{2c71}",
];

pub fn dir() -> PathBuf {
    crate::config::models_dir().join(DIR)
}

pub fn files(dir: &Path) -> Vec<crate::fetch::File> {
    vec![crate::fetch::File::new(FILE, dir.join(FILE), SHA256)]
}

/// Copies it out of the full build, or downloads it, when it's missing or changed.
pub fn ensure(dir: &Path) -> Result<()> {
    crate::fetch::get("Pano's ear for names", &SOURCES, &files(dir), &std::sync::atomic::AtomicBool::new(false), &|_| {})
}

pub struct Recognizer {
    net: run::Net,
    banks: Vec<f32>,
    fft: crate::voiceprint::Fft,
}

impl Recognizer {
    pub fn load(path: &Path) -> Result<Recognizer> {
        // A newer version from Projord is locked on disk (own_models.rs); the shipped one is plain.
        let bytes = crate::own_models::read(path).map_err(|e| anyhow!("couldn't read {}: {e}", path.display()))?;
        Ok(Recognizer { net: run::Net::load(&bytes)?, banks: mel_banks(), fft: crate::voiceprint::Fft::new(FFT) })
    }

    /// The sounds in `pcm16` (16 kHz), in order, each a token of [`TOKENS`] (word starts left out).
    pub fn phones(&self, pcm16: &[f32]) -> Result<Vec<&'static str>> {
        let pcm = &pcm16[..pcm16.len().min(MAX_SAMPLES)];
        let feats = fbank(pcm, &self.banks, &self.fft);
        let t = feats.len() / MELS;
        if t < 10 {
            bail!("too short to hear");
        }
        let x = Tensor::from_vec(feats, (1, t, MELS), &Device::Cpu)?;
        let lens = Tensor::new(&[t as i64], &Device::Cpu)?;
        let out = self.net.run(vec![x, lens])?;
        let lp = out.first().ok_or_else(|| anyhow!("no output"))?.squeeze(0)?.argmax(1)?.to_vec1::<u32>()?;
        Ok(decode(&lp))
    }
}

/// CTC's greedy reading: a token repeated in a row counts once, and blanks and word starts go.
pub fn decode(best: &[u32]) -> Vec<&'static str> {
    let mut out = vec![];
    let mut prev = u32::MAX;
    for &b in best {
        if b != prev && b > 3 && (b as usize) < TOKENS.len() {
            out.push(TOKENS[b as usize]);
        }
        prev = b;
    }
    out
}

/// The recognizer, loaded for one correction and let go after (most people correct their name
/// once, so it isn't kept in memory).
pub fn recognizer() -> Result<Recognizer> {
    // Not loaded between uses: a newer version from Projord (updates.rs) goes into use here.
    crate::updates::take(&crate::updates::NAME_SOUNDS);
    if let Some(p) = crate::updates::file(&crate::updates::NAME_SOUNDS, FILE) {
        match Recognizer::load(&p) {
            Ok(r) => return Ok(r),
            Err(e) => crate::updates::refuse(&crate::updates::NAME_SOUNDS, &e),
        }
    }
    let d = dir();
    ensure(&d)?;
    Recognizer::load(&d.join(FILE))
}

/// How the user says `name` in `pcm16` (what they said; `text`, as the speech model heard it, has
/// the name in it): the voice's phonemes for it, with stress where English puts it. None when the
/// name can't be found in what was heard.
pub fn learn(pcm16: &[f32], text: &str, name: &str) -> Result<Option<String>> {
    let heard = recognizer()?.phones(pcm16)?;
    let model = crate::voice::model().map_err(|e| anyhow!(e))?;
    let voice = crate::voice::voice();
    let guide = |w: &str| model.phonemes(&voice, w).unwrap_or_default();
    Ok(sounds_from(&heard, text, name, &guide))
}

/// [`learn`] once the sounds are heard: the name's part, as the voice's phonemes.
pub fn sounds_from(heard: &[&str], text: &str, name: &str, guide: &dyn Fn(&str) -> String) -> Option<String> {
    let found = align::name_sounds(heard, text, name, guide)?;
    let sounds = map::to_voice(&found);
    if !sounds.chars().any(crate::voices::is_vowel) {
        return None;
    }
    Some(map::with_stress(&sounds, &guide(name)))
}

/// Sounds the guide and the recognizer write differently for the same speech, made one before
/// comparing (as Gate's pronunciation card does, projord-ai `gate/pronunciation.py` SAME): the
/// flap is heard as t or d, and weak vowels as any of several.
fn plain(sound: &str) -> &str {
    match sound {
        "ɾ" | "d" => "t",
        "ɪ" | "ə" | "ʌ" | "ɐ" | "ᵻ" | "ɨ" | "ɜ" | "ᵊ" => "ə",
        "ɹ" | "r" | "˞" => "ɹ",
        "ɡ" => "g",
        s => s,
    }
}

/// Sounds apart, on plain sounds ([`plain`]).
fn apart(a: &[&str], b: &[String]) -> usize {
    let a: Vec<&str> = a.iter().map(|s| plain(s)).collect();
    let b: Vec<&str> = b.iter().map(|s| plain(s)).collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut prev = row[0];
        row[0] = i;
        for j in 1..=b.len() {
            let cur = row[j];
            row[j] = (prev + usize::from(a[i - 1] != b[j - 1])).min(row[j] + 1).min(row[j - 1] + 1);
            prev = cur;
        }
    }
    row[b.len()]
}

/// How far a word's heard sounds must be from the guide's to count as said another way: one sound
/// apart is the recognizer's noise as often as the person's (Gate's pronunciation card, MIN_APART).
const MIN_APART: usize = 2;

/// Each word of `text` as heard in `heard`: (word, the voice's phonemes without stress, or None when
/// it was said like the guide, the guide's phonemes). Words nothing was heard for, and words that
/// aren't letters, are left out.
pub fn words_heard(heard: &[&str], text: &str, guide: &dyn Fn(&str) -> String) -> Vec<(String, Option<String>, String)> {
    let words: Vec<String> = text
        .split_whitespace()
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'').to_lowercase())
        .filter(|w| !w.is_empty())
        .collect();
    let found = align::word_sounds(heard, &words, guide);
    words
        .into_iter()
        .zip(found)
        .filter(|(w, _)| w.chars().all(|c| c.is_alphabetic() || c == '\''))
        .filter_map(|(w, f)| {
            let f = f?;
            let g = guide(&w);
            let expected = align::to_heard(&g);
            if expected.is_empty() {
                return None;
            }
            let sounds = (apart(&f, &expected) >= MIN_APART).then(|| map::to_voice(&f)).filter(|s| s.chars().any(crate::voices::is_vowel));
            Some((w, sounds, g))
        })
        .collect()
}

/// Learns from one sentence the person said (plan Y, step 1), when the guide has to guess a word in
/// it (a name, a foreign word: where it goes wrong; owner, Jan 1, 2027): hears it with the
/// recognizer on a thread of its own and gives each guessed word to own_words.rs. A sentence of
/// words the dictionaries know is never heard. One sentence at a time: one said while another is
/// being heard is let go. The recognizer stays loaded while sentences keep coming and is let go
/// when none waits. English only, as the guide is.
pub fn learn_from(pcm16: Vec<f32>, text: String) {
    use std::sync::mpsc::{sync_channel, SyncSender, TrySendError};
    use std::sync::OnceLock;
    static TO: OnceLock<Option<SyncSender<(Vec<f32>, String)>>> = OnceLock::new();
    let to = TO.get_or_init(|| {
        let (tx, rx) = sync_channel::<(Vec<f32>, String)>(1);
        std::thread::Builder::new()
            .name("own-words".into())
            .spawn(move || {
                let mut rec: Option<Recognizer> = None;
                while let Ok((pcm, text)) = rx.recv() {
                    let mut next = Some((pcm, text));
                    while let Some((pcm, text)) = next.take() {
                        hear_sentence(&mut rec, &pcm, &text);
                        next = rx.try_recv().ok();
                    }
                    // None waits: let the recognizer go until the next sentence.
                    rec = None;
                }
            })
            .ok()
            .map(|_| tx)
    });
    if let Some(tx) = to {
        if let Err(TrySendError::Disconnected(_)) = tx.try_send((pcm16, text)) {
            crate::logs::append("words", "the listener stopped");
        }
    }
}

/// Whether the recognizer is already on this computer.
fn on_this_computer() -> bool {
    crate::updates::file(&crate::updates::NAME_SOUNDS, FILE).is_some() || dir().join(FILE).exists()
}

/// The words of `text` the guide has to guess, lower-case.
fn guessed_words(text: &str, guesses: &dyn Fn(&str) -> bool) -> Vec<String> {
    text.split_whitespace()
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'').to_lowercase())
        .filter(|w| !w.is_empty() && w.chars().all(|c| c.is_alphabetic() || c == '\'') && guesses(w))
        .collect()
}

/// Hears one sentence, loading the recognizer only when a word in it is guessed.
fn hear_sentence(rec: &mut Option<Recognizer>, pcm16: &[f32], text: &str) {
    let Ok(model) = crate::voice::model() else { return };
    let guessed = guessed_words(text, &|w| model.guide_guesses(w).unwrap_or(false));
    if guessed.is_empty() {
        return;
    }
    // Never downloaded for this: only a copy already here (the full build's, or one fetched for
    // the name) is used.
    if rec.is_none() && on_this_computer() {
        *rec = recognizer().map_err(|e| crate::logs::append("words", &format!("the recognizer didn't load ({e:#})"))).ok();
    }
    let Some(rec) = rec.as_ref() else { return };
    let Ok(heard) = rec.phones(pcm16) else { return };
    let guide = |w: &str| model.guide_phonemes(w).unwrap_or_default();
    for (word, sounds, g) in words_heard(&heard, text, &guide).into_iter().filter(|(w, _, _)| guessed.contains(w)) {
        if let Some(said) = crate::own_words::heard(&word, sounds.as_deref(), &g) {
            crate::logs::append("words", &format!("learned how you say a word ({} sounds)", said.chars().count()));
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Kaldi filterbank features as lhotse computes them for ZIPA (FbankConfig(num_filters=80,
// dither=0.0, snip_edges=False)): 25 ms Povey windows every 10 ms, the ends mirrored, 80 mel bands
// from 20 Hz to 7.6 kHz, natural log, nothing taken off.

const MELS: usize = 80;
const FRAME: usize = 400;
const HOP: usize = 160;
const FFT: usize = 512;

fn mel(f: f64) -> f64 {
    1127.0 * (1.0 + f / 700.0).ln()
}

fn mel_banks() -> Vec<f32> {
    let (lo, hi) = (mel(20.0), mel(8000.0 - 400.0));
    let delta = (hi - lo) / (MELS + 1) as f64;
    let bins = FFT / 2 + 1;
    let mut b = vec![0f32; MELS * bins];
    for m in 0..MELS {
        let (left, center, right) = (lo + m as f64 * delta, lo + (m + 1) as f64 * delta, lo + (m + 2) as f64 * delta);
        for i in 0..FFT / 2 {
            let f = mel(i as f64 * 16000.0 / FFT as f64);
            let up = (f - left) / (center - left);
            let down = (right - f) / (right - center);
            b[m * bins + i] = up.min(down).max(0.0) as f32;
        }
    }
    b
}

/// Frames × 80 log mel energies.
fn fbank(pcm16: &[f32], banks: &[f32], fft: &crate::voiceprint::Fft) -> Vec<f32> {
    let n = pcm16.len();
    let frames = (n + HOP / 2) / HOP;
    if frames == 0 || n < FRAME {
        return vec![];
    }
    // Mirrored at both ends, so frames depend only on the step.
    let left = (FRAME - HOP) / 2;
    let right = ((frames - 1) * HOP + FRAME) as i64 - n as i64 - left as i64;
    let mut x: Vec<f64> = Vec::with_capacity(n + FRAME);
    x.extend(pcm16[..left].iter().rev().map(|&v| v as f64));
    x.extend(pcm16.iter().map(|&v| v as f64));
    if right > 0 {
        x.extend(pcm16[n - right as usize..].iter().rev().map(|&v| v as f64));
    }
    let window: Vec<f64> = (0..FRAME).map(|i| (0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / (FRAME - 1) as f64).cos()).powf(0.85)).collect();
    let bins = FFT / 2 + 1;
    let mut out = vec![0f32; frames * MELS];
    let (mut re, mut im) = (vec![0f64; FFT], vec![0f64; FFT]);
    let mut frame = vec![0f64; FRAME];
    let mut power = vec![0f64; bins];
    for t in 0..frames {
        let s = &x[t * HOP..t * HOP + FRAME];
        let dc = s.iter().sum::<f64>() / FRAME as f64;
        for (f, v) in frame.iter_mut().zip(s) {
            *f = v - dc;
        }
        for i in 0..FFT {
            im[i] = 0.0;
            re[i] = if i < FRAME {
                let prev = if i == 0 { frame[0] } else { frame[i - 1] };
                (frame[i] - 0.97 * prev) * window[i]
            } else {
                0.0
            };
        }
        fft.run(&mut re, &mut im);
        for k in 0..bins {
            power[k] = re[k] * re[k] + im[k] * im[k];
        }
        for m in 0..MELS {
            let e: f64 = banks[m * bins..(m + 1) * bins].iter().zip(&power).map(|(w, p)| *w as f64 * p).sum();
            out[t * MELS + m] = e.max(f32::EPSILON as f64).ln() as f32;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_ctc() {
        // blank, m, m, blank, m, u: "m m u" (a repeat across a blank is a second sound).
        assert_eq!(decode(&[0, 16, 16, 0, 16, 24, 3]), vec!["m", "m", "u"]);
    }

    #[test]
    fn frames_like_lhotse() {
        let banks = mel_banks();
        let fft = crate::voiceprint::Fft::new(FFT);
        // lhotse gives (n + 80) / 160 frames: 1 s is 100.
        let tone: Vec<f32> = (0..16_100).map(|i| (i as f32 * 0.05).sin() * 0.1).collect();
        assert_eq!(fbank(&tone[..16_000], &banks, &fft).len() / MELS, 100);
        assert_eq!(fbank(&tone[..16_100], &banks, &fft).len() / MELS, 101);
    }

    /// The recognizer on Pano's own voice saying a name with set sounds: it hears those sounds
    /// back (needs the voice and the recognizer in the models folder; skipped without them).
    /// cargo test --profile quick hears_a_name_said_with_set_sounds -- --nocapture
    #[test]
    fn hears_a_name_said_with_set_sounds() {
        let (vdir, pdir) = (crate::voices::dir(), dir());
        if !vdir.join("kokoro.safetensors").exists() || !pdir.join(FILE).exists() {
            eprintln!("skipped: no voice or recognizer in {}", crate::config::models_dir().display());
            return;
        }
        let voice = crate::voices::Model::load(&vdir).unwrap();
        let rec = Recognizer::load(&pdir.join(FILE)).unwrap();
        for (said, name, want) in [
            ("It's pronounced [Jordan](/ʤˈɔɹdən/).", "Jordan", "ʤɔɹdən"),
            ("No, it's [Muhammad](/muhˈæmmæd/).", "Muhammad", "muhæmmæd"),
        ] {
            let ps = voice.phonemes("af_heart", said).unwrap();
            let spoken = voice.say_phonemes("af_heart", &ps, 1.0).unwrap();
            let pcm = crate::ears::resample_to_16k(&spoken.samples, crate::neural::kokoro::RATE as usize);
            let t = std::time::Instant::now();
            let heard = rec.phones(&pcm).unwrap_or_else(|e| panic!("{e:#}"));
            let ms = t.elapsed().as_millis();
            let found = align::name_sounds(&heard, &plain_words(said), name, &|w| voice.phonemes("af_heart", w).unwrap_or_default());
            let got = found.map(|f| map::to_voice(&f)).unwrap_or_default();
            println!("{said} -> heard {} in {ms} ms ({} s of audio); name: {got}", heard.join(" "), pcm.len() as f32 / 16000.0);
            assert!(align::distance(&map::bare(&got), want) <= 2, "{got} isn't close to {want}");
        }
    }

    #[test]
    fn only_words_the_guide_guesses_are_heard() {
        let guesses = |w: &str| w == "nguyen";
        assert_eq!(guessed_words("Call Nguyen, please.", &guesses), ["nguyen"]);
        assert!(guessed_words("Call my mother, please.", &guesses).is_empty(), "known words: never heard");
        assert!(guessed_words("Room 12", &|_| true).iter().all(|w| w == "room"));
    }

    #[test]
    fn words_said_unlike_the_guide_are_found() {
        let guide = |w: &str| match w {
            "i" => "I".to_string(),
            "like" => "lˈIk".to_string(),
            "tomatoes" => "təmˈAɾOz".to_string(),
            _ => String::new(),
        };
        // "I like tomatoes" with a British "tomatoes": the a is heard as ɑ and the t as t.
        let heard = ["a", "ɪ", "l", "a", "ɪ", "k", "t", "ə", "m", "ɑ", "t", "o", "ʊ", "z"];
        let got = words_heard(&heard, "I like tomatoes.", &guide);
        assert_eq!(got.len(), 3, "{got:?}");
        assert_eq!(got[0].1, None, "said as the guide says it");
        assert_eq!(got[1].1, None);
        assert_eq!(got[2].0, "tomatoes");
        assert_eq!(got[2].1.as_deref(), Some("təmɑtOz"), "{got:?}");
        // A flap heard as a t, one sound: the recognizer's noise, not another way of saying it.
        let heard = ["t", "ə", "m", "e", "ɪ", "t", "o", "ʊ", "z"];
        assert_eq!(words_heard(&heard, "tomatoes", &guide)[0].1, None);
        // Numbers and words the guide has nothing for are left out.
        assert!(words_heard(&["w", "ʌ", "n"], "1", &guide).is_empty());
    }

    /// "It's pronounced [Jordan](/.../)." as the words Whisper would give.
    fn plain_words(marked: &str) -> String {
        let mut out = String::new();
        let mut rest = marked;
        while let Some(i) = rest.find('[') {
            out.push_str(&rest[..i]);
            let close = rest[i..].find(']').unwrap() + i;
            out.push_str(&rest[i + 1..close]);
            let end = rest[close..].find(')').unwrap() + close;
            rest = &rest[end + 1..];
        }
        out.push_str(rest);
        out
    }
}
