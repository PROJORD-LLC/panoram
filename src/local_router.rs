//! The router on this computer: a small model that decides in about a millisecond whether an
//! utterance is a command for Pano, and for a command whether it's quick and starts a new topic.
//! The router's network call (router.rs) took 1.3 to 2.3 seconds of a timer's 2.4 to 3.4 (owner,
//! Dec 24, 2026). It only takes the fast path for a command it's sure of, while Pano is idle and
//! no earlier pieces wait, in English; everything else goes to the router as before, so it adds
//! one possible mistake, background speech taken as a command, held to at most half a percent of
//! the commands it's sure of on the router model's kept-back lines (projord-ai `training/local_router`).
//!
//! `assets/local-router.bin` is made by projord-ai `training/local_router/train.py` from the router model's
//! checked lines (the open model's, never an AI company's): a bag of hashed features, one hidden
//! layer and three outputs, at half precision, with its bars. Its features must match train.py's
//! exactly.
//!
//! Its answer is stepped (plan Z): a chance, made honest on kept-back lines (a temperature), that
//! the utterance is a command and that it's for Pano at all, and a bar for each step. Acting needs
//! the highest bar; a reply in words ([`Step::Light`]) less; showing the bubble is listening, with
//! nothing said ([`Step::Listen`]), less again. train.py picks each bar on lines it never trained
//! on, for the share of background speech that step may take.

use crate::neural::speech::from_half;
use std::sync::OnceLock;

static FILE: &[u8] = include_bytes!("../assets/local-router.bin");

const INTENTS: usize = 6;
const COMMAND: usize = 0;
const STOP: usize = 1;
const IGNORE: usize = 5;
const NAMES: [&str; 5] = ["pano", "piano", "pono", "panno", "panorama"];
const PANO_REPLIED: &str = "(Pano replied)";
/// From this chance a command starts a new topic; below it, the conversation carries on, which
/// only gives the main model more to read.
const NEW_TOPIC_FROM: f32 = 0.8;

struct Model {
    buckets: usize,
    dim: usize,
    hidden: usize,
    bar: f32,
    light: f32,
    listen: f32,
    temperature: f32,
    /// Trained on lines heard while one of Pano's timers or alarms rang (`s:ringing` features):
    /// only then are its chances for those lines worth acting on alone ([`Judged::sure`],
    /// [`Judged::answers_ring`]). Until then Projord's router decides them, with the ring in its
    /// request.
    rings: bool,
    emb: Vec<f32>,
    hid_w: Vec<f32>,
    hid_b: Vec<f32>,
    intent_w: Vec<f32>,
    intent_b: Vec<f32>,
    effort_w: Vec<f32>,
    effort_b: Vec<f32>,
    topic_w: Vec<f32>,
    topic_b: Vec<f32>,
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

impl Model {
    fn read(file: &[u8]) -> Option<Model> {
        // PLR1: the act bar only. PLR2: also the light and listen bars and the temperature.
        // PLR3: also whether it trained on lines heard while a ring sounded (1.0) or not (0.0).
        let floats = match file.get(..4)? {
            b"PLR1" => 1,
            b"PLR2" => 4,
            b"PLR3" => 5,
            _ => return None,
        };
        let (buckets, dim, hidden, intents) = (u32_at(file, 4)? as usize, u32_at(file, 8)? as usize, u32_at(file, 12)? as usize, u32_at(file, 16)? as usize);
        let f = |i: usize| -> Option<f32> { Some(f32::from_le_bytes(file.get(20 + 4 * i..24 + 4 * i)?.try_into().ok()?)) };
        let bar = f(0)?;
        // An old file has no lighter steps: their bars sit above every chance.
        let (light, listen, temperature) = if floats >= 4 { (f(1)?, f(2)?, f(3)?) } else { (2.0, 2.0, 1.0) };
        let rings = floats >= 5 && f(4)? >= 1.0;
        if intents != INTENTS || temperature <= 0.0 {
            return None;
        }
        let mut at = 20 + 4 * floats;
        let mut next = |len: usize| -> Option<Vec<f32>> {
            if u32_at(file, at)? as usize != len {
                return None;
            }
            let bytes = file.get(at + 4..at + 4 + len * 2)?;
            at += 4 + len * 2;
            Some(bytes.chunks_exact(2).map(|c| from_half(u16::from_le_bytes([c[0], c[1]]))).collect())
        };
        let m = Model {
            buckets,
            dim,
            hidden,
            bar,
            light,
            listen,
            temperature,
            rings,
            emb: next(buckets * dim)?,
            hid_w: next(hidden * dim)?,
            hid_b: next(hidden)?,
            intent_w: next(INTENTS * hidden)?,
            intent_b: next(INTENTS)?,
            effort_w: next(2 * hidden)?,
            effort_b: next(2)?,
            topic_w: next(2 * hidden)?,
            topic_b: next(2)?,
        };
        (at == file.len()).then_some(m)
    }

    /// The chances of each kind, of "complex" and of a new topic.
    fn run(&self, features: &[String]) -> ([f32; INTENTS], f32, f32) {
        let mut mean = vec![0.0f32; self.dim];
        for f in features {
            let row = fnv1a(f) as usize % self.buckets;
            for (m, e) in mean.iter_mut().zip(&self.emb[row * self.dim..(row + 1) * self.dim]) {
                *m += e;
            }
        }
        let n = features.len().max(1) as f32;
        mean.iter_mut().for_each(|m| *m /= n);
        let h: Vec<f32> = (0..self.hidden)
            .map(|j| (self.hid_b[j] + self.hid_w[j * self.dim..(j + 1) * self.dim].iter().zip(&mean).map(|(w, x)| w * x).sum::<f32>()).max(0.0))
            .collect();
        let layer = |w: &[f32], b: &[f32]| -> Vec<f32> { b.iter().enumerate().map(|(k, b)| b + w[k * self.hidden..(k + 1) * self.hidden].iter().zip(&h).map(|(w, x)| w * x).sum::<f32>()).collect() };
        let kinds: Vec<f32> = layer(&self.intent_w, &self.intent_b).iter().map(|v| v / self.temperature).collect();
        let kinds = softmax(&kinds);
        let effort = softmax(&layer(&self.effort_w, &self.effort_b));
        let topic = softmax(&layer(&self.topic_w, &self.topic_b));
        let mut out = [0.0; INTENTS];
        out.copy_from_slice(&kinds);
        (out, effort[1], topic[1])
    }
}

fn softmax(x: &[f32]) -> Vec<f32> {
    let m = x.iter().copied().fold(f32::MIN, f32::max);
    let e: Vec<f32> = x.iter().map(|v| (v - m).exp()).collect();
    let s: f32 = e.iter().sum();
    e.iter().map(|v| v / s).collect()
}

fn model() -> Option<&'static Model> {
    static M: OnceLock<Option<Model>> = OnceLock::new();
    M.get_or_init(|| Model::read(FILE)).as_ref()
}

fn fnv1a(s: &str) -> u32 {
    let mut h: u32 = 0x811C_9DC5;
    for b in s.bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

fn words(text: &str) -> Vec<String> {
    let t = text.to_lowercase().replace(['\u{2019}', '\u{2018}'], "'");
    t.split(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == '\''))
        .filter(|w| !w.trim_matches('\'').is_empty())
        .map(str::to_string)
        .collect()
}

fn text_features(prefix: &str, ws: &[String], letters: bool, out: &mut Vec<String>) {
    for w in ws {
        out.push(format!("{prefix}w:{w}"));
        if letters {
            let p: Vec<char> = format!(" {w} ").chars().collect();
            for n in [3, 4, 5] {
                for i in 0..(p.len() + 1).saturating_sub(n) {
                    out.push(format!("{prefix}c:{}", p[i..i + n].iter().collect::<String>()));
                }
            }
        }
    }
    let seq: Vec<&str> = std::iter::once("<s>").chain(ws.iter().map(String::as_str)).chain(std::iter::once("</s>")).collect();
    for pair in seq.windows(2) {
        out.push(format!("{prefix}b:{} {}", pair[0], pair[1]));
    }
}

fn overlap(a: &[String], b: &[String]) -> f32 {
    if a.is_empty() {
        return 0.0;
    }
    a.iter().filter(|w| b.contains(w)).count() as f32 / a.len() as f32
}

/// What Panoram knows about the sound beyond its words, worked out on this computer only and never
/// sent anywhere. None: not known (the voice print off, no recording of the speakers), which adds
/// no feature, so the lines the model trained on (written, with none of these) read as before.
/// The name said is a feature of the words already (`x:name`).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Signals {
    /// The voice print says it was the person's voice (voiceprint.rs).
    pub voice: Option<bool>,
    /// Someone else's voice was heard in the last minute.
    pub other_recent: bool,
    /// The computer was playing sound while it was said (playback.rs).
    pub computer_sound: Option<bool>,
    /// Seconds since Pano last spoke or acted.
    pub since_pano_s: Option<f32>,
    /// Louder or quieter than the person usually speaks to Pano: -1, 0 or 1.
    pub loudness: Option<i8>,
    /// One of Pano's timers or alarms was ringing (clock/mod.rs `ringing`). Kept in the local log
    /// with the rest, so labels from use carry it; not in the Training Program's recordings, whose
    /// Terms list the signals above.
    pub ring: Option<Ring>,
}

/// What was ringing, as the router reads it: "timer", "alarm" or "ring", and for how long.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ring {
    pub kind: &'static str,
    pub for_s: f32,
}

impl Ring {
    pub fn of(r: &crate::clock::Ringing) -> Ring {
        Ring { kind: r.kind(), for_s: r.for_s }
    }
}

impl Signals {
    /// One line for the log, so labels from real use (projord-ai `gate/mined.py`) can carry them.
    pub fn describe(&self) -> String {
        signal_features(self).join(" ")
    }
}

fn signal_features(s: &Signals) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(v) = s.voice {
        out.push(format!("s:voice:{}", if v { "yes" } else { "no" }));
    }
    if s.other_recent {
        out.push("s:other_recent".into());
    }
    if let Some(c) = s.computer_sound {
        out.push(format!("s:computer_sound:{}", if c { "yes" } else { "no" }));
    }
    if let Some(t) = s.since_pano_s {
        out.push(format!("s:since_pano:{}", since_step(t)));
    }
    if let Some(l) = s.loudness {
        out.push(format!("s:loud:{}", loud_step(l)));
    }
    if let Some(r) = s.ring {
        out.push(format!("s:ringing:{}", r.kind));
        out.push(format!("s:ringing_for:{}", since_step(r.for_s)));
    }
    out
}

/// Seconds since Pano last spoke or acted, in the steps the model reads: "5", "30", "300", "long".
/// The Training Program keeps the same steps (tester/said.rs), and projord-ai's
/// local_router/train.py and gate read them back as these features.
pub fn since_step(t: f32) -> &'static str {
    if t < 5.0 {
        "5"
    } else if t < 30.0 {
        "30"
    } else if t < 300.0 {
        "300"
    } else {
        "long"
    }
}

/// Loudness against the person's usual level, as the model reads it: "low", "mid" or "high".
pub fn loud_step(l: i8) -> &'static str {
    if l < 0 {
        "low"
    } else if l > 0 {
        "high"
    } else {
        "mid"
    }
}

/// -1, 0 or 1: how loud `audio` (16 kHz mono) is against `usual` (dB below full scale), 6 dB
/// either way counting as the same; and its own level, to keep `usual` up to date.
pub fn loudness(audio: &[f32], usual: Option<f32>) -> (Option<i8>, Option<f32>) {
    if audio.is_empty() {
        return (None, None);
    }
    let rms = (audio.iter().map(|x| x * x).sum::<f32>() / audio.len() as f32).sqrt();
    if rms <= 0.0 {
        return (None, None);
    }
    let db = 20.0 * rms.log10();
    let step = usual.map(|u| if db < u - 6.0 { -1 } else if db > u + 6.0 { 1 } else { 0 });
    (step, Some(db))
}

fn features(utterance: &str, recent: &[String], unfinished: &[String], busy: bool, last_task: bool, signals: &Signals) -> Vec<String> {
    let ws = words(utterance);
    let mut out = Vec::new();
    text_features("", &ws, true, &mut out);
    if ws.is_empty() {
        out.push("e:empty".into());
    }
    out.push(format!("n:{}", ws.len().min(12)));
    if ws.iter().any(|w| NAMES.contains(&w.as_str())) {
        out.push("x:name".into());
    }
    if ws.first().is_some_and(|w| NAMES.contains(&w.as_str())) {
        out.push("x:name_first".into());
    }
    match recent.last() {
        None => out.push("x:no_recent".into()),
        Some(last) => {
            if let Some(said) = last.strip_prefix(PANO_REPLIED) {
                out.push("x:pano_last".into());
                let w: Vec<String> = words(said).into_iter().take(24).collect();
                text_features("p", &w, false, &mut out);
            } else {
                let w: Vec<String> = words(last).into_iter().take(24).collect();
                text_features("r", &w, false, &mut out);
            }
            if recent.iter().rev().take(3).any(|r| r.starts_with(PANO_REPLIED)) {
                out.push("x:pano_recent".into());
            }
            if recent.iter().filter(|r| !r.starts_with(PANO_REPLIED)).any(|r| overlap(&ws, &words(r)) >= 0.6) {
                out.push("x:repeats".into());
            }
        }
    }
    if !unfinished.is_empty() {
        out.push("x:unfinished".into());
        if unfinished.iter().any(|u| overlap(&ws, &words(u)) >= 0.6) {
            out.push("x:repeats_unfinished".into());
        }
    }
    if busy {
        out.push("x:busy".into());
    }
    if last_task {
        out.push("x:last_task".into());
    }
    out.extend(signal_features(signals));
    out
}

/// A command this computer is sure of: whether it's quick, whether it starts a new topic, and how sure.
#[derive(Debug, Clone, Copy)]
pub struct Sure {
    pub quick: bool,
    pub new_topic: bool,
    pub chance: f32,
}

/// What the model made of an utterance: honest chances, and whether it may decide alone.
#[derive(Debug, Clone, Copy)]
pub struct Judged {
    /// The chance it's a command for Pano.
    pub command: f32,
    /// The chance it's for Pano at all (anything but background speech).
    pub for_pano: f32,
    pub quick: bool,
    pub new_topic: bool,
    /// Pano idle and no earlier pieces waiting: the steps apply only then.
    pub idle: bool,
    /// Said while one of Pano's timers or alarms rang.
    pub ringing: bool,
    /// The kind it finds likeliest, and its chance.
    pub best: (usize, f32),
}

/// The router's answer as this computer guesses it, for when Projord's router is slow
/// (engine.rs, [`crate::router::DEADLINE`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Guess {
    Command,
    Stop,
    Ignore,
}

/// What to do with an utterance, from most to least: carry it out, reply in words with no action,
/// show the bubble listening with nothing said, or nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Act,
    Light,
    Listen,
    Ignore,
}

/// The model's chances for an utterance, in English (what it was trained and measured on).
pub fn judge(utterance: &str, recent: &[String], unfinished: &[String], busy: bool, last_task: bool, signals: &Signals) -> Option<Judged> {
    if !crate::lang::is_english() {
        return None;
    }
    let m = model()?;
    let (kinds, complex, new_topic) = m.run(&features(utterance, recent, unfinished, busy, last_task, signals));
    let best = kinds.iter().copied().enumerate().fold((COMMAND, f32::MIN), |b, (i, p)| if p > b.1 { (i, p) } else { b });
    Some(Judged {
        best,
        command: kinds[COMMAND],
        for_pano: 1.0 - kinds[IGNORE],
        quick: complex < 0.5,
        new_topic: new_topic >= NEW_TOPIC_FROM,
        idle: !busy && unfinished.is_empty(),
        ringing: signals.ring.is_some(),
    })
}

impl Judged {
    /// Its likeliest kind as the router's answer: a stop, not for Pano, or else for Pano. The
    /// kinds the router fills something in for (a name, one of Pano's controls, training) go to
    /// the main model as a command, which has every tool.
    pub fn guess(&self) -> Option<Guess> {
        Some(guess_of(self.best.0))
    }

    /// A command it's sure enough of to act on without the router: only with Pano idle and no
    /// earlier pieces waiting.
    /// Said while a ring sounds, only once it has learned such lines: a reply to the ring heard as
    /// a request ("App timer." for "stop timer", Dec 26, 2026) started a task at 99% before.
    pub fn sure(&self) -> Option<Sure> {
        let m = model()?;
        (self.idle && (!self.ringing || m.rings) && self.command >= m.bar).then_some(Sure { quick: self.quick, new_topic: self.new_topic, chance: self.command })
    }
}

impl Judged {
    /// Heard while a ring sounds and likely enough said to Pano to take as a reply to it: at least
    /// a reply in words by the model's own bar, and only once it has learned lines heard while a
    /// ring sounded. Asleep (sleep.rs) this is the only gate, since nothing heard is sent.
    pub fn answers_ring(&self) -> bool {
        model().is_some_and(|m| self.ringing && m.rings && self.for_pano >= m.light)
    }
}

/// The command it's sure of, or None (the router decides). Only in English, with Pano idle and no
/// earlier pieces waiting: what it was trained and measured on.
pub fn sure_command(utterance: &str, recent: &[String], unfinished: &[String], busy: bool, last_task: bool) -> Option<Sure> {
    judge(utterance, recent, unfinished, busy, last_task, &Signals::default())?.sure()
}

/// The step for an utterance the router let go as not for Pano. The router's own word stands for
/// acting; the lighter steps take what this model still finds likely to be for Pano, by its bars.
/// Until the model has learned from the signals, a short utterance said alone (nothing running, no
/// other voice or computer sound with it, not another person's voice) shows the bubble listening:
/// the cheapest step, which says nothing and does nothing.
pub fn after_ignore(j: Option<&Judged>, words: usize, signals: &Signals) -> Step {
    let Some(j) = j else { return Step::Ignore };
    if !j.idle {
        return Step::Ignore;
    }
    let (light, listen) = model().map_or((2.0, 2.0), |m| (m.light, m.listen));
    step_for(j.for_pano, light, listen, alone(words, signals))
}

fn alone(words: usize, s: &Signals) -> bool {
    (1..=SHORT_WORDS).contains(&words) && s.voice != Some(false) && !s.other_recent && s.computer_sound != Some(true)
}

/// Up to this many words counts as short for [`after_ignore`]'s listening bubble.
const SHORT_WORDS: usize = 4;

fn step_for(for_pano: f32, light: f32, listen: f32, alone: bool) -> Step {
    if for_pano >= light {
        Step::Light
    } else if for_pano >= listen || alone {
        Step::Listen
    } else {
        Step::Ignore
    }
}

fn guess_of(kind: usize) -> Guess {
    match kind {
        STOP => Guess::Stop,
        IGNORE => Guess::Ignore,
        _ => Guess::Command,
    }
}

/// How many words, as the model counts them.
pub fn word_count(text: &str) -> usize {
    words(text).len()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// When Projord's router is late (router::DEADLINE), the likeliest kind stands in for its
    /// answer: the owner's "Can you speak Arabic?" (Dec 25, 2026) gets a guess, and a guess for
    /// every kind (a control or a name goes to the main model as a command).
    #[test]
    fn every_judgement_has_a_guess() {
        let j = judge("Can you speak Arabic?", &[], &[], false, false, &Signals::default()).expect("judged in English");
        assert!(j.guess().is_some());
        assert!(j.best.1 > 0.0 && j.best.1 <= 1.0);
        assert_eq!(guess_of(COMMAND), Guess::Command);
        assert_eq!(guess_of(STOP), Guess::Stop);
        assert_eq!(guess_of(IGNORE), Guess::Ignore);
        for other in 2..IGNORE {
            assert_eq!(guess_of(other), Guess::Command);
        }
    }

    /// train.py's answers on a few made-up utterances (tests/local-router/reference.json).
    #[test]
    fn matches_train_py() {
        let m = model().expect("assets/local-router.bin didn't read");
        let r: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/local-router/reference.json")).unwrap()).unwrap();
        for item in r.as_array().unwrap() {
            let c = &item["case"];
            let strs = |v: &serde_json::Value| -> Vec<String> { v.as_array().map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect()).unwrap_or_default() };
            let (kinds, complex, new_topic) = m.run(&features(c["utterance"].as_str().unwrap(), &strs(&c["recent"]), &strs(&c["unfinished"]), !c["busy"].is_null(), !c["last_task"].is_null(), &Signals::default()));
            let want: Vec<f32> = item["intent"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap() as f32).collect();
            for k in 0..INTENTS {
                assert!((kinds[k] - want[k]).abs() < 0.01, "{}: kind {k} {} against {}", c["utterance"], kinds[k], want[k]);
            }
            assert!((complex - item["complex"].as_f64().unwrap() as f32).abs() < 0.01);
            assert!((new_topic - item["new_topic"].as_f64().unwrap() as f32).abs() < 0.01);
        }
    }

    #[test]
    fn words_and_features_match_train_py() {
        assert_eq!(words("Pano, open Spotify’s app!!"), ["pano", "open", "spotify's", "app"]);
        let f = features("Hi Pano", &[], &[], false, false, &Signals::default());
        for want in ["w:hi", "c: hi", "c:hi ", "c: hi ", "w:pano", "b:<s> hi", "b:pano </s>", "n:2", "x:name", "x:no_recent"] {
            assert!(f.iter().any(|x| x == want), "{want} missing from {f:?}");
        }
        assert!(!f.iter().any(|x| x == "x:name_first"));
    }

    /// train.py's signal features, the same strings (training/local_router/train.py `signal_features`).
    #[test]
    fn signal_features_match_train_py() {
        assert!(signal_features(&Signals::default()).is_empty());
        let s = Signals { voice: Some(true), other_recent: true, computer_sound: Some(false), since_pano_s: Some(12.0), loudness: Some(-1), ring: None };
        assert_eq!(signal_features(&s), ["s:voice:yes", "s:other_recent", "s:computer_sound:no", "s:since_pano:30", "s:loud:low"]);
        let s = Signals { computer_sound: Some(true), ring: Some(Ring { kind: "timer", for_s: 11.0 }), ..Default::default() };
        assert_eq!(signal_features(&s), ["s:computer_sound:yes", "s:ringing:timer", "s:ringing_for:30"]);
        let s = Signals { since_pano_s: Some(400.0), loudness: Some(1), ..Default::default() };
        assert_eq!(signal_features(&s), ["s:since_pano:long", "s:loud:high"]);
    }

    #[test]
    fn the_file_has_step_bars_in_order() {
        let m = model().expect("assets/local-router.bin didn't read");
        assert!(m.bar > m.light && m.light > m.listen && m.listen > 0.0, "bars {} {} {}", m.bar, m.light, m.listen);
        assert!(m.temperature >= 1.0);
    }

    /// The steps by their bars: acting is left to the router (or the sure fast path); a reply in
    /// words needs more than the listening bubble.
    #[test]
    fn steps_follow_the_bars() {
        assert_eq!(step_for(0.95, 0.86, 0.32, false), Step::Light);
        assert_eq!(step_for(0.5, 0.86, 0.32, false), Step::Listen);
        assert_eq!(step_for(0.1, 0.86, 0.32, false), Step::Ignore);
        // Said alone and short: the listening bubble, whatever the chance.
        assert_eq!(step_for(0.0, 0.86, 0.32, true), Step::Listen);
        // A likely reply still wins over only listening.
        assert_eq!(step_for(0.9, 0.86, 0.32, true), Step::Light);
    }

    /// A lone "Hey." the router let go (owner's log, Dec 25, 2026): never just dropped when said
    /// alone; with someone else talking, or a video playing, it is.
    #[test]
    fn a_lone_hey_shows_pano_listening() {
        let j = judge("Hey.", &[], &[], false, false, &Signals::default()).expect("model");
        let step = after_ignore(Some(&j), word_count("Hey."), &Signals::default());
        assert!(matches!(step, Step::Light | Step::Listen), "{step:?} at {:.3}", j.for_pano);
        let others = Signals { other_recent: true, ..Default::default() };
        let j = judge("Hey.", &[], &[], false, false, &others).expect("model");
        if j.for_pano < model().unwrap().listen {
            assert_eq!(after_ignore(Some(&j), 1, &others), Step::Ignore);
        }
        let video = Signals { computer_sound: Some(true), ..Default::default() };
        let j = judge("Hey.", &[], &[], false, false, &video).expect("model");
        if j.for_pano < model().unwrap().listen {
            assert_eq!(after_ignore(Some(&j), 1, &video), Step::Ignore);
        }
        // While Pano works on something, the router's word stands.
        let j = judge("Hey.", &[], &[], true, false, &Signals::default()).expect("model");
        assert_eq!(after_ignore(Some(&j), 1, &Signals::default()), Step::Ignore);
    }

    #[test]
    fn loudness_against_the_usual() {
        let quiet = vec![0.01f32; 1600];
        let loud = vec![0.3f32; 1600];
        let (_, q) = loudness(&quiet, None);
        let q = q.unwrap();
        assert_eq!(loudness(&loud, Some(q)).0, Some(1));
        assert_eq!(loudness(&quiet, Some(q)).0, Some(0));
        assert_eq!(loudness(&quiet, Some(q + 20.0)).0, Some(-1));
        assert_eq!(loudness(&[], Some(q)), (None, None));
    }

    /// The owner's "App timer." (most likely "stop timer" heard over the ring, Dec 26, 2026) was
    /// decided here at 99% as a task. While a ring sounds, a model that hasn't learned such lines
    /// leaves it to Projord's router, which has the ring in its request.
    #[test]
    fn heard_over_a_ring_goes_to_the_router() {
        let ring = Signals { computer_sound: Some(true), since_pano_s: Some(100.0), loudness: Some(0), ring: Some(Ring { kind: "timer", for_s: 101.0 }), ..Default::default() };
        let j = judge("App timer.", &[], &[], false, false, &ring).expect("model");
        assert!(j.ringing);
        if !model().unwrap().rings {
            assert!(j.sure().is_none(), "decided here while it rang, at {:.2}", j.command);
            assert!(!j.answers_ring());
        }
        // Without a ring it may still decide alone, as before.
        let j = judge("App timer.", &[], &[], false, false, &Signals { ring: None, ..ring }).expect("model");
        assert!(!j.ringing);
    }

    #[test]
    fn busy_or_waiting_pieces_go_to_the_router() {
        assert!(sure_command("open Spotify", &[], &[], true, false).is_none());
        assert!(sure_command("open Spotify", &[], &["Pano open".into()], false, false).is_none());
    }
}
