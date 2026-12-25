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
//! layer and three outputs, at half precision, with the bar it must clear. Its features must match
//! train.py's exactly.

use crate::neural::speech::from_half;
use std::sync::OnceLock;

static FILE: &[u8] = include_bytes!("../assets/local-router.bin");

const INTENTS: usize = 6;
const COMMAND: usize = 0;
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
        if file.get(..4)? != b"PLR1" {
            return None;
        }
        let (buckets, dim, hidden, intents) = (u32_at(file, 4)? as usize, u32_at(file, 8)? as usize, u32_at(file, 12)? as usize, u32_at(file, 16)? as usize);
        let bar = f32::from_le_bytes(file.get(20..24)?.try_into().ok()?);
        if intents != INTENTS {
            return None;
        }
        let mut at = 24;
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
        let kinds = softmax(&layer(&self.intent_w, &self.intent_b));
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

fn features(utterance: &str, recent: &[String], unfinished: &[String], busy: bool, last_task: bool) -> Vec<String> {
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
    out
}

/// A command this computer is sure of: whether it's quick, whether it starts a new topic, and how sure.
#[derive(Debug, Clone, Copy)]
pub struct Sure {
    pub quick: bool,
    pub new_topic: bool,
    pub chance: f32,
}

/// The command it's sure of, or None (the router decides). Only in English, with Pano idle and no
/// earlier pieces waiting: what it was trained and measured on.
pub fn sure_command(utterance: &str, recent: &[String], unfinished: &[String], busy: bool, last_task: bool) -> Option<Sure> {
    if busy || !unfinished.is_empty() || !crate::lang::is_english() {
        return None;
    }
    let m = model()?;
    let (kinds, complex, new_topic) = m.run(&features(utterance, recent, unfinished, busy, last_task));
    (kinds[COMMAND] >= m.bar).then_some(Sure { quick: complex < 0.5, new_topic: new_topic >= NEW_TOPIC_FROM, chance: kinds[COMMAND] })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// train.py's answers on a few made-up utterances (tests/local-router/reference.json).
    #[test]
    fn matches_train_py() {
        let m = model().expect("assets/local-router.bin didn't read");
        let r: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/local-router/reference.json")).unwrap()).unwrap();
        for item in r.as_array().unwrap() {
            let c = &item["case"];
            let strs = |v: &serde_json::Value| -> Vec<String> { v.as_array().map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect()).unwrap_or_default() };
            let (kinds, complex, new_topic) = m.run(&features(c["utterance"].as_str().unwrap(), &strs(&c["recent"]), &strs(&c["unfinished"]), !c["busy"].is_null(), !c["last_task"].is_null()));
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
        let f = features("Hi Pano", &[], &[], false, false);
        for want in ["w:hi", "c: hi", "c:hi ", "c: hi ", "w:pano", "b:<s> hi", "b:pano </s>", "n:2", "x:name", "x:no_recent"] {
            assert!(f.iter().any(|x| x == want), "{want} missing from {f:?}");
        }
        assert!(!f.iter().any(|x| x == "x:name_first"));
    }

    #[test]
    fn busy_or_waiting_pieces_go_to_the_router() {
        assert!(sure_command("open Spotify", &[], &[], true, false).is_none());
        assert!(sure_command("open Spotify", &[], &["Pano open".into()], false, false).is_none());
    }
}
