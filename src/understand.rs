//! Understanding setup without an AI service (plan part Q). Before an AI is connected, Pano knows
//! set phrases (connect.rs, profile.rs, agreement.rs, training_voice.rs); when they miss, this small
//! model picks what was meant from the step's few options, or nothing. It runs on this computer and
//! sends nothing anywhere.
//!
//! It knows English only: in Pano's other languages (lang/), a short answer is first turned into
//! the English phrase it means, and anything longer is left to the set phrases. Doing better
//! needs training lines in each language for the same model (train.py's features are ASCII words
//! and letters, so they would also need to take other scripts).
//!
//! It never decides that someone agreed: the terms and the training question have no "agree"
//! option here, and agreeing stays the exact phrase.
//!
//! The model (projord-ai/training/understand, about 2 MB) is a bag of hashed word, word-pair, letter and
//! last-clause features, one hidden layer and one small output per step. Its features must match
//! projord-ai/training/understand/train.py exactly.

use std::sync::OnceLock;

/// The model, built into Panoram.
static MODEL_BYTES: &[u8] = include_bytes!("../assets/understand.bin");

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Step {
    /// Choosing an AI service, and waiting for a key or a model program (connect.rs).
    Connect,
    /// "Should I call you Jordan?" (profile.rs).
    NameCheck,
    /// The terms question (agreement.rs): only "read it again" and questions.
    Terms,
    /// The training question (training_voice.rs): only declining and questions.
    Training,
}

impl Step {
    fn name(self) -> &'static str {
        match self {
            Step::Connect => "connect",
            Step::NameCheck => "name_check",
            Step::Terms => "terms",
            Step::Training => "training",
        }
    }
}

/// How sure the model must be before its pick is used.
const SURE: f32 = 0.6;

/// The sorter's kind of model; Pano's setup model (setup_model.rs) is one too, with more heads.
pub(crate) struct Model {
    /// Version 2 features ("PQU2", the setup model): the last clause's letters too.
    v2: bool,
    buckets: usize,
    dim: usize,
    hidden: usize,
    emb: Vec<f32>,
    hid_w: Vec<f32>,
    hid_b: Vec<f32>,
    /// Per step: its name, its labels, and the head's weight and bias.
    heads: Vec<(String, Vec<String>, Vec<f32>, Vec<f32>)>,
}

fn f16_to_f32(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exp = ((h >> 10) & 0x1f) as i32;
    let frac = (h & 0x3ff) as f32;
    sign * match exp {
        0 => frac * 2f32.powi(-24),
        31 => if frac == 0.0 { f32::INFINITY } else { f32::NAN },
        e => (1.0 + frac / 1024.0) * 2f32.powi(e - 15),
    }
}

impl Model {
    pub(crate) fn parse(b: &[u8]) -> Option<Model> {
        let v2 = match b.get(..4)? {
            b"PQU1" => false,
            b"PQU2" => true,
            _ => return None,
        };
        let mut at = 4usize;
        let rd_u32 = |at: &mut usize| -> Option<usize> {
            let s = b.get(*at..*at + 4)?;
            *at += 4;
            Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]) as usize)
        };
        let (buckets, dim, hidden, steps) = (rd_u32(&mut at)?, rd_u32(&mut at)?, rd_u32(&mut at)?, rd_u32(&mut at)?);
        let mut names = Vec::new();
        for _ in 0..steps {
            let n = rd_u32(&mut at)?;
            let mut list = Vec::new();
            for _ in 0..n {
                let len = rd_u32(&mut at)?;
                list.push(String::from_utf8(b.get(at..at + len)?.to_vec()).ok()?);
                at += len;
            }
            names.push(list);
        }
        let floats = |n: usize, at: &mut usize| -> Option<Vec<f32>> {
            let s = b.get(*at..*at + n * 2)?;
            *at += n * 2;
            Some(s.chunks_exact(2).map(|c| f16_to_f32(u16::from_le_bytes([c[0], c[1]]))).collect())
        };
        let emb = floats(buckets * dim, &mut at)?;
        let hid_w = floats(hidden * dim, &mut at)?;
        let hid_b = floats(hidden, &mut at)?;
        let mut heads = Vec::new();
        for mut list in names {
            let step = list.remove(0);
            let w = floats(list.len() * hidden, &mut at)?;
            let bias = floats(list.len(), &mut at)?;
            heads.push((step, list, w, bias));
        }
        (at == b.len()).then_some(Model { v2, buckets, dim, hidden, emb, hid_w, hid_b, heads })
    }

    /// Each label of the step with its probability.
    fn scores(&self, step: Step, text: &str) -> Vec<(String, f32)> {
        self.head_scores(step.name(), text, None)
    }

    /// Each label of `head` with its probability, among `allowed` only when given (the others
    /// get 0), as projord-ai/training/setup/train.py masks them.
    pub(crate) fn head_scores(&self, head: &str, text: &str, allowed: Option<&[&str]>) -> Vec<(String, f32)> {
        let Some((_, labels, w, bias)) = self.heads.iter().find(|h| h.0 == head) else { return Vec::new() };
        let feats = features(text, self.v2);
        let mut mean = vec![0f32; self.dim];
        for f in &feats {
            let row = (fnv1a(f) as usize % self.buckets) * self.dim;
            for (m, e) in mean.iter_mut().zip(&self.emb[row..row + self.dim]) {
                *m += e;
            }
        }
        let n = feats.len().max(1) as f32;
        mean.iter_mut().for_each(|m| *m /= n);
        let h: Vec<f32> = (0..self.hidden)
            .map(|i| (self.hid_b[i] + self.hid_w[i * self.dim..(i + 1) * self.dim].iter().zip(&mean).map(|(a, b)| a * b).sum::<f32>()).max(0.0))
            .collect();
        let logits: Vec<f32> = (0..labels.len())
            .map(|j| match allowed {
                Some(ok) if !ok.contains(&labels[j].as_str()) => f32::MIN,
                _ => bias[j] + w[j * self.hidden..(j + 1) * self.hidden].iter().zip(&h).map(|(a, b)| a * b).sum::<f32>(),
            })
            .collect();
        let top = logits.iter().cloned().fold(f32::MIN, f32::max);
        let exp: Vec<f32> = logits.iter().map(|l| if *l == f32::MIN { 0.0 } else { (l - top).exp() }).collect();
        let sum: f32 = exp.iter().sum();
        labels.iter().cloned().zip(exp.iter().map(|e| e / sum)).collect()
    }

    /// The likeliest of `allowed` labels of `head` and its probability.
    pub(crate) fn best(&self, head: &str, text: &str, allowed: &[&str]) -> Option<(String, f32)> {
        self.head_scores(head, text, Some(allowed)).into_iter().filter(|(l, _)| allowed.contains(&l.as_str())).max_by(|a, b| a.1.total_cmp(&b.1))
    }

    /// The labels of `head`, in order.
    #[cfg(test)]
    pub(crate) fn labels(&self, head: &str) -> Option<&[String]> {
        self.heads.iter().find(|h| h.0 == head).map(|h| h.1.as_slice())
    }
}

fn model() -> Option<&'static Model> {
    static MODEL: OnceLock<Option<Model>> = OnceLock::new();
    MODEL.get_or_init(|| Model::parse(MODEL_BYTES)).as_ref()
}

/// The model's likeliest label at this step and how sure it is, "none" included.
pub fn model_scores(step: Step, text: &str) -> Option<(String, f32)> {
    model()?.scores(step, text).into_iter().max_by(|a, b| a.1.total_cmp(&b.1))
}

/// What was meant at this step: the model's pick when it's sure it's one of the step's options,
/// otherwise what the set phrases found (`rules`). The model goes first because the phrases'
/// keywords are greedy ("is the key free?" has "key"); projord-ai/training/understand/README.md has the
/// scores. Agreeing is never decided here: callers check it first.
pub fn meant(step: Step, text: &str, rules: Option<&'static str>) -> Option<&'static str> {
    // The model learned English only. In another of Pano's languages it sees the English phrase a
    // short answer means (lang/mod.rs), and anything else is left to the set phrases.
    let english = crate::lang::canonical(text);
    if !crate::lang::is_english() && english == text {
        return rules.filter(|l| *l != "none");
    }
    match model_scores(step, &english) {
        Some((label, p)) if p >= SURE && label != "none" => LABELS.iter().copied().find(|l| *l == label),
        _ => rules.filter(|l| *l != "none"),
    }
}

const LABELS: &[&str] = &[
    "sign_in", "local", "own_ai", "anthropic", "openai", "gemini", "openrouter", "other", "copied", "done", "cancel", "ask_key", "ask_local",
    "yes", "no", "correction", "skip", "repeat", "ask", "decline",
];

// --- Features: keep in step with projord-ai/training/understand/train.py ----------------------------------

const TURN: &[&str] = &["actually", "wait", "no", "instead", "sorry", "rather", "hmm", "nope", "or"];

fn words(text: &str) -> Vec<String> {
    let t = text.to_lowercase().replace(['\u{2019}', '\u{2018}'], "'");
    t.split(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == '\''))
        .filter(|w| !w.trim_matches('\'').is_empty())
        .map(str::to_string)
        .collect()
}

fn fnv1a(s: &str) -> u32 {
    let mut h: u32 = 0x811C9DC5;
    for b in s.bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(0x01000193);
    }
    h
}

/// `v2`: also the letters of the last clause after a change of mind (projord-ai/training/setup/train.py).
fn features(text: &str, v2: bool) -> Vec<String> {
    let ws = words(text);
    let mut out = Vec::new();
    for w in &ws {
        out.push(format!("w:{w}"));
        let p: Vec<char> = format!(" {w} ").chars().collect();
        for n in [3, 4, 5] {
            for i in 0..(p.len() + 1).saturating_sub(n) {
                out.push(format!("c:{}", p[i..i + n].iter().collect::<String>()));
            }
        }
    }
    let mut seq = vec!["<s>".to_string()];
    seq.extend(ws.iter().cloned());
    seq.push("</s>".to_string());
    for pair in seq.windows(2) {
        out.push(format!("b:{} {}", pair[0], pair[1]));
    }
    let mut last = 0;
    for (i, w) in ws.iter().enumerate() {
        if TURN.contains(&w.as_str()) && i + 1 < ws.len() {
            last = i + 1;
        }
    }
    for w in &ws[last..] {
        out.push(format!("t:{w}"));
    }
    if v2 && last > 0 {
        for w in &ws[last..] {
            let p: Vec<char> = format!(" {w} ").chars().collect();
            for n in [3, 4, 5] {
                for i in 0..(p.len() + 1).saturating_sub(n) {
                    out.push(format!("tc:{}", p[i..i + n].iter().collect::<String>()));
                }
            }
        }
    }
    if ws.is_empty() {
        out.push("e:empty".to_string());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn features_match_python() {
        // From train.py: features("Uh, Claude... no, OpenAI.")
        let f = features("Uh, Claude... no, OpenAI.", false);
        assert!(f.contains(&"w:claude".to_string()));
        assert!(f.contains(&"b:no openai".to_string()));
        assert!(f.contains(&"t:openai".to_string()) && !f.contains(&"t:claude".to_string()));
        assert!(f.contains(&"c: op".to_string()));
        assert!(!f.iter().any(|x| x.starts_with("tc:")));
        // Version 2 (projord-ai/training/setup/train.py): the last clause's letters too, in the same order.
        let f2 = features("Uh, Claude... no, OpenAI.", true);
        assert_eq!(&f2[..f.len()], &f[..]);
        assert!(f2.contains(&"tc: op".to_string()) && !f2.contains(&"tc: cl".to_string()));
        assert!(!features("Anthropic.", true).iter().any(|x| x.starts_with("tc:")));
        // FNV-1a's published value for "a".
        assert_eq!(fnv1a("a"), 0xe40c292c);
    }

    #[test]
    fn loads_and_picks() {
        assert!(model().is_some(), "assets/understand.bin didn't load");
        assert_eq!(meant(Step::Connect, "Let's go with Claude.", None), Some("anthropic"));
        assert_eq!(meant(Step::Connect, "Is the key free?", Some("own_ai")), Some("ask_key"));
        // The two setup steps, in natural words.
        assert_eq!(meant(Step::Connect, "I'll just log in.", None), Some("sign_in"));
        assert_eq!(meant(Step::Connect, "I've got my own ChatGPT key.", crate::connect::rules_label("I've got my own ChatGPT key.")), Some("openai"));
        assert_eq!(crate::connect::meant("The free one on my laptop."), Some("local"));
        // Its likeliest pick, though under the bar: Pano asks again rather than guess.
        assert_eq!(model_scores(Step::Connect, "I don't want to make an account.").map(|s| s.0).as_deref(), Some("own_ai"));
        assert_eq!(meant(Step::Connect, "Use mine.", crate::connect::rules_label("Use mine.")), Some("own_ai"));
        // Never an agreement: agreeing words are nothing here.
        assert_eq!(meant(Step::Terms, "Yeah sure, fine.", None), None);
        assert_eq!(meant(Step::Training, "Sure, why not.", None), None);
    }

    /// The sorter can never accept the terms or join the Training Program: those questions' heads
    /// have no agreeing label, so whatever it hears there, it gives "read it again", a question,
    /// "no" (training only) or nothing. Agreeing is the exact phrase, checked before it
    /// (agreement.rs `is_clear_agreement`, training_voice.rs `answer`). Checked on every terms and
    /// training line in the training data's dev set and the gate.
    #[test]
    fn never_an_agreement() {
        let m = model().unwrap();
        assert_eq!(m.labels("terms").unwrap(), ["repeat", "ask", "none"]);
        assert_eq!(m.labels("training").unwrap(), ["decline", "ask", "none"]);
        let mut lines = 0;
        for file in ["tests/models/understand/dev.jsonl", "tests/models/understand/gate.jsonl"] {
            let Ok(text) = std::fs::read_to_string(file) else { continue };
            for r in text.lines().filter(|l| !l.trim().is_empty()).map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap()) {
                let t = r["text"].as_str().unwrap();
                match r["step"].as_str().unwrap() {
                    "terms" => assert!(matches!(meant(Step::Terms, t, None), None | Some("repeat") | Some("ask")), "{t:?}"),
                    "training" => assert!(matches!(meant(Step::Training, t, None), None | Some("decline") | Some("ask")), "{t:?}"),
                    _ => continue,
                }
                lines += 1;
            }
        }
        assert!(lines > 100, "only {lines} terms and training lines checked");
        // Agreeing in other words isn't an agreement: the exact phrase is the only way in.
        for t in ["Sure.", "Yeah, fine.", "Okay, sounds good.", "I agree.", "Yes, I accept.", "Go ahead."] {
            assert!(matches!(meant(Step::Terms, t, None), None | Some("repeat") | Some("ask")), "{t:?}");
            assert!(matches!(meant(Step::Training, t, None), None | Some("decline") | Some("ask")), "{t:?}");
        }
    }

    /// What Panoram does with a gate line: its set phrases first, then the model.
    fn system(step: Step, text: &str, model_on: bool) -> &'static str {
        let rules: Option<&'static str> = match step {
            Step::Connect => crate::connect::rules_label(text),
            Step::NameCheck => match crate::profile::confirm(text, "Jordan") {
                crate::profile::Confirm::Yes => Some("yes"),
                crate::profile::Confirm::No => Some("no"),
                crate::profile::Confirm::Instead(_) => Some("correction"),
                crate::profile::Confirm::Unclear if crate::profile::is_skip(text) => Some("skip"),
                crate::profile::Confirm::Unclear => None,
            },
            Step::Terms => {
                if crate::agreement::is_clear_agreement(text) || crate::agreement::is_clear_decline(text) {
                    Some("none")
                } else if crate::agreement::wants_notice_again(text) {
                    Some("repeat")
                } else {
                    None
                }
            }
            Step::Training => match crate::training_voice::answer(text) {
                crate::training_voice::Answer::Yes => Some("none"),
                crate::training_voice::Answer::No => Some("decline"),
                crate::training_voice::Answer::Unclear => None,
            },
        };
        if !model_on {
            return rules.unwrap_or("none");
        }
        // Agreeing and declining the terms, and agreeing to training, stay exact phrases.
        if rules == Some("none") {
            return "none";
        }
        meant(step, text, rules).unwrap_or("none")
    }

    /// The gate (projord-ai/training/understand/data/gate.jsonl, or the file PANORAM_UNDERSTAND_GATE names,
    /// such as data/dev.jsonl) scored as Panoram uses it: set phrases alone, then with the model
    /// behind them.
    #[test]
    #[ignore]
    fn gate() {
        let path = std::env::var("PANORAM_UNDERSTAND_GATE").unwrap_or_else(|_| "tests/models/understand/gate.jsonl".into());
        let text = std::fs::read_to_string(path).unwrap();
        let rows: Vec<serde_json::Value> = text.lines().filter(|l| !l.trim().is_empty()).map(|l| serde_json::from_str(l).unwrap()).collect();
        for model_on in [false, true] {
            let mut right = 0;
            // Wrong picks that act: a service or step chosen while connecting, a name kept, a no to training.
            let mut acted = 0;
            let mut per: std::collections::BTreeMap<&str, (u32, u32)> = Default::default();
            for r in &rows {
                let step_name = r["step"].as_str().unwrap();
                let step = match step_name {
                    "connect" => Step::Connect,
                    "name_check" => Step::NameCheck,
                    "terms" => Step::Terms,
                    _ => Step::Training,
                };
                let got = system(step, r["text"].as_str().unwrap(), model_on);
                let ok = got == r["label"].as_str().unwrap();
                right += ok as u32;
                acted += (!ok && matches!((step_name, got), ("training", "decline") | ("name_check", "yes"))
                    || !ok && step_name == "connect" && !matches!(got, "none" | "ask_key" | "ask_local")) as u32;
                let e = per.entry(step_name).or_default();
                e.0 += ok as u32;
                e.1 += 1;
                if model_on && !ok && std::env::var_os("PANORAM_GATE_SHOW").is_some() {
                    println!("  MISS {step_name:<10} {:?}: wanted {}, got {got}", r["text"].as_str().unwrap(), r["label"]);
                }
            }
            println!("{}: {:.1}% ({right} of {}), {acted} wrong picks that act", if model_on { "phrases + model" } else { "phrases only" }, 100.0 * right as f64 / rows.len() as f64, rows.len());
            for (s, (a, n)) in per {
                println!("  {s}: {:.1}% of {n}", 100.0 * a as f64 / n as f64);
            }
        }
    }

    /// The Rust copy gives PyTorch's probabilities: PANORAM_UNDERSTAND_REF=<ref.json from
    /// projord-ai/training/understand/ref.py>.
    #[test]
    #[ignore]
    fn matches_pytorch() {
        let path = std::env::var("PANORAM_UNDERSTAND_REF").unwrap();
        let rows: Vec<serde_json::Value> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let m = model().unwrap();
        let mut worst = 0f32;
        for r in &rows {
            let step = match r["step"].as_str().unwrap() {
                "connect" => Step::Connect,
                "name_check" => Step::NameCheck,
                "terms" => Step::Terms,
                _ => Step::Training,
            };
            let ours = m.scores(step, r["text"].as_str().unwrap());
            for (i, (_, p)) in ours.iter().enumerate() {
                worst = worst.max((p - r["probs"][i].as_f64().unwrap() as f32).abs());
            }
        }
        println!("{} lines, largest difference {worst}", rows.len());
        assert!(worst < 2e-3);
    }
}
