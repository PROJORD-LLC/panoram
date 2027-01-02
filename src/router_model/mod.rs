//! Projord's router model on this computer, run in-process on the processor ([`layers`]).
//! During setup it reads what was said at the name step (plan X): Panoram scores each label the step
//! allows and takes the most likely, with its probability, and a name is read only from words that
//! were heard ([`Runner::read_name`]). It routes the same way ([`Runner::best_label`]). It never
//! writes what Pano says.
//!
//! Setup uses it only when a released version's SHA-256 is [`RELEASE`]'s, or when
//! `PANORAM_ROUTER_MODEL` names a file for evaluation ([`for_setup`]); otherwise setup runs as
//! before (setup_model.rs). The file comes from Projord's server with the first download and in the
//! full build (bundle.rs), so setup works offline.

pub mod layers;
#[cfg(test)]
mod pack;

use anyhow::{bail, Result};
use layers::{Model, State};
use std::path::Path;
use std::sync::{Mutex, OnceLock};

/// How each request is written: the model's chat form with thinking off.
pub const TEMPLATE: &str = "<|im_start|>system\n{system}<|im_end|>\n<|im_start|>user\n{user}<|im_end|>\n<|im_start|>assistant\n<think>\n\n</think>\n\n";
/// Setup's request at the name step: bare tags, no instructions.
pub const SYSTEM_NAME: &str = "setup\nstep: name";
/// Setup's request while a name is being checked.
pub const SYSTEM_NAME_CHECK: &str = "setup\nstep: name_check\nchecking: {name}";
/// What follows the `name` label before the name itself.
const NAME_MARK: &str = "name:";
const END: &str = "<|im_end|>";
const INTENT_MARK: &str = "{\"intent\": \"";  // how a routing answer opens (Gate's router target JSON)
/// Most tokens read for a name.
const NAME_TOKENS: usize = 16;

/// Setup's request for the step: checking a name, or asking for one.
pub fn setup_system(checking: Option<&str>) -> String {
    match checking {
        Some(n) => SYSTEM_NAME_CHECK.replace("{name}", n),
        None => SYSTEM_NAME.to_string(),
    }
}

fn chat(system: &str, user: &str) -> String {
    TEMPLATE.replace("{system}", system).replace("{user}", user.trim())
}

/// A released version: its name, the SHA-256 of its file, and the folder on Projord's server.
pub struct Release {
    pub version: &'static str,
    pub sha256: &'static str,
    pub source: &'static str,
}

/// The version setup uses; None while no version has beaten setup as it runs without it.
pub const RELEASE: Option<Release> = None;

/// The model's folder under Panoram's models folder.
pub const DIR: &str = "router-small";
const FILE: &str = "model.gguf";

/// The licence the model is used under, and Projord's notice of what it changed: served beside
/// model.gguf and downloaded with it, pinned to these texts, so the model never arrives without them.
pub const LICENSE: &[u8] = include_bytes!("LICENSE");
pub const NOTICE: &[u8] = include_bytes!("NOTICE");

/// The released files, in `models`: the model, then its licence and notice.
pub fn files(models: &Path) -> Vec<crate::fetch::File> {
    RELEASE.map(|r| release_files(&r, models)).unwrap_or_default()
}

/// A release's files: model.gguf and, beside it, LICENSE and NOTICE.
fn release_files(r: &Release, models: &Path) -> Vec<crate::fetch::File> {
    use sha2::{Digest, Sha256};
    let dir = models.join(DIR);
    let mut out = vec![crate::fetch::File::new(FILE, dir.join(FILE), r.sha256).locked()];
    for (name, text) in [("LICENSE", LICENSE), ("NOTICE", NOTICE)] {
        out.push(crate::fetch::File::new(name, dir.join(name), &crate::fetch::hex(&Sha256::digest(text))));
    }
    out
}

/// The sources of the released file: through the account first (own_models.rs).
pub fn sources() -> Vec<String> {
    RELEASE.map(|r| crate::own_models::sources(r.source)).unwrap_or_default()
}

/// Gets the released file onto this computer (copied from the full build when it carries it), with
/// the speech model's first download. Nothing happens without a release.
pub fn ready() -> Result<()> {
    let files = files(&crate::config::models_dir());
    if files.is_empty() || files.iter().all(crate::fetch::is_checked) {
        warm();
        return Ok(());
    }
    let stop = std::sync::atomic::AtomicBool::new(false);
    let sources = sources();
    let sources: Vec<&str> = sources.iter().map(String::as_str).collect();
    crate::fetch::get("Pano's setup model", &sources, &files, &stop, &|_| {})?;
    warm();
    Ok(())
}

/// Loads the model and reads one line in the background while the name step is still ahead, so the
/// first thing said there is read at full speed.
pub fn warm() {
    if crate::profile::name_asked() || !in_use() {
        return;
    }
    let _ = std::thread::Builder::new().name("router-model-warm".into()).spawn(|| {
        if let Some(r) = model() {
            let _ = r.setup(None, "Hello.", &["name", "nothing"]);
        }
    });
}

/// The file to use: `PANORAM_ROUTER_MODEL` for evaluation, else a newer version from Projord's
/// signed model updates (updates.rs), else the released file once it's on this computer and
/// checked. None otherwise.
fn path() -> Option<std::path::PathBuf> {
    if let Some(p) = std::env::var_os("PANORAM_ROUTER_MODEL") {
        return Some(p.into());
    }
    if let Some(p) = updated() {
        return Some(p);
    }
    released()
}

/// A newer version from Projord, with the licence and notice written beside it from this copy, so
/// the model is never there without them.
fn updated() -> Option<std::path::PathBuf> {
    let p = crate::updates::file(&crate::updates::ROUTER, FILE)?;
    let dir = p.parent()?;
    for (name, text) in [("LICENSE", LICENSE), ("NOTICE", NOTICE)] {
        if std::fs::read(dir.join(name)).ok().as_deref() != Some(text) && std::fs::write(dir.join(name), text).is_err() {
            return None;
        }
    }
    Some(p)
}

/// The released file once it's on this computer and checked.
fn released() -> Option<std::path::PathBuf> {
    let files = files(&crate::config::models_dir());
    let model = files.first()?.to.clone();
    // Used only with its licence and notice beside it, each checked.
    files.iter().all(crate::fetch::is_checked).then_some(model)
}

/// Whether setup reads speech with the router model.
pub fn in_use() -> bool {
    path().is_some()
}

/// The model for setup's name step: only once a version is released ([`RELEASE`]), or for
/// evaluation (`PANORAM_ROUTER_MODEL`). None otherwise, so setup runs as before and nothing loads.
pub fn for_setup() -> Option<&'static Runner> {
    if RELEASE.is_none() && std::env::var_os("PANORAM_ROUTER_MODEL").is_none() {
        return None;
    }
    model()
}

/// The model, loaded once. None without a file, or when it doesn't load (logged).
pub fn model() -> Option<&'static Runner> {
    static M: OnceLock<Option<Runner>> = OnceLock::new();
    M.get_or_init(|| {
        // Loaded once a run: a newer version from Projord goes into use here, at the start.
        crate::updates::take(&crate::updates::ROUTER);
        let p = path()?;
        // A newer version that doesn't load goes back to the released one.
        let loaded = Runner::load(&p).or_else(|e| match released().filter(|_| updated().as_ref() == Some(&p)) {
            Some(shipped) => {
                crate::updates::refuse(&crate::updates::ROUTER, &e);
                Runner::load(&shipped)
            }
            None => Err(e),
        });
        match loaded {
            Ok(r) => {
                crate::logs::append("router model", &format!("loaded version {}", r.model.version));
                Some(r)
            }
            Err(e) => {
                crate::logs::append("router model", &format!("couldn't load {}: {e:#}", p.display()));
                None
            }
        }
    })
    .as_ref()
}

/// The model with the states of request starts it has seen, so a step's fixed start is worked out
/// once.
pub struct Runner {
    pub model: Model,
    prefixes: Mutex<Vec<State>>,
}

/// What the model read at a setup step.
#[derive(Clone, Debug, PartialEq)]
pub struct SetupRead {
    pub label: String,
    pub p: f32,
    /// For `name`: words of what was heard.
    pub name: Option<String>,
}

const PREFIXES_KEPT: usize = 4;

impl Runner {
    pub fn load(path: &Path) -> Result<Runner> {
        Ok(Runner { model: Model::load(path)?, prefixes: Mutex::new(vec![]) })
    }

    /// The state after the whole request, reusing a kept state whose tokens start it.
    pub fn prompt(&self, system: &str, user: &str) -> Result<State> {
        let m = &self.model;
        let ids = m.encode(&chat(system, user))?;
        let start = format!("<|im_start|>system\n{system}<|im_end|>\n<|im_start|>user\n");
        let start_ids = m.encode(&start)?;
        let mut kept = self.prefixes.lock().unwrap_or_else(|e| e.into_inner());
        let mut st = match kept.iter().find(|s| s.ids == start_ids) {
            Some(s) if ids.starts_with(&start_ids) => s.clone(),
            _ => {
                let mut s = m.new_state();
                if ids.starts_with(&start_ids) {
                    m.feed(&mut s, &start_ids)?;
                    kept.insert(0, s.clone());
                    kept.truncate(PREFIXES_KEPT);
                }
                s
            }
        };
        drop(kept);
        let rest = ids[st.ids.len()..].to_vec();
        m.feed(&mut st, &rest)?;
        Ok(st)
    }

    /// Each label's probability after `st`, over `labels` only. A label's tokens are scored until
    /// it's the only candidate left, then it ends: `name` with its mark, the rest with the end of
    /// the answer.
    pub fn score_labels(&self, st: &State, labels: &[&str]) -> Result<Vec<(String, f32)>> {
        let m = &self.model;
        let mut items = vec![];
        for (i, l) in labels.iter().enumerate() {
            let text = if *l == "name" { NAME_MARK.to_string() } else { format!("{l}{END}") };
            items.push((i, m.encode(&text)?));
        }
        let mut out = vec![0f32; labels.len()];
        self.trie(st, &items, 0, 1.0, &mut out)?;
        Ok(labels.iter().map(|l| l.to_string()).zip(out).collect())
    }

    /// The most likely of `labels` and its probability, as [`Self::score_labels`] would give it,
    /// but a group of labels that share their first tokens is read further only while it could
    /// still hold the most likely one.
    pub fn best_label(&self, st: &State, labels: &[&str]) -> Result<(String, f32)> {
        let m = &self.model;
        let mut items = vec![];
        for (i, l) in labels.iter().enumerate() {
            let text = if *l == "name" { NAME_MARK.to_string() } else { format!("{l}{END}") };
            items.push((i, m.encode(&text)?));
        }
        let mut best = (usize::MAX, 0f32);
        self.bound(st, &items, 0, 1.0, &mut best)?;
        let label = labels.get(best.0).map(|l| l.to_string()).unwrap_or_default();
        Ok((label, best.1))
    }

    /// The most likely intent of a routing answer and its probability: a routing answer is JSON that
    /// starts `{"intent": "<intent>",`, so each of `labels` is read after that opening.
    pub fn best_intent(&self, st: &State, labels: &[&str]) -> Result<(String, f32)> {
        let m = &self.model;
        let mut st = st.clone();
        m.feed(&mut st, &m.encode(INTENT_MARK)?)?;
        let mut items = vec![];
        for (i, l) in labels.iter().enumerate() {
            items.push((i, m.encode(&format!("{l}\","))?));
        }
        let mut best = (usize::MAX, 0f32);
        self.bound(&st, &items, 0, 1.0, &mut best)?;
        let label = labels.get(best.0).map(|l| l.to_string()).unwrap_or_default();
        Ok((label, best.1))
    }

    fn bound(&self, st: &State, items: &[(usize, Vec<u32>)], depth: usize, mass: f32, best: &mut (usize, f32)) -> Result<()> {
        if let [(i, _)] = items {
            if mass > best.1 {
                *best = (*i, mass);
            }
            return Ok(());
        }
        let mut groups: Vec<(u32, Vec<(usize, Vec<u32>)>)> = vec![];
        for it in items {
            let Some(&t) = it.1.get(depth) else { bail!("two labels read the same") };
            match groups.iter_mut().find(|g| g.0 == t) {
                Some(g) => g.1.push(it.clone()),
                None => groups.push((t, vec![it.clone()])),
            }
        }
        let toks: Vec<u32> = groups.iter().map(|g| g.0).collect();
        let lg = self.model.logits(st, &toks)?;
        let mx = lg.iter().cloned().fold(f32::MIN, f32::max);
        let ex: Vec<f32> = lg.iter().map(|x| (x - mx).exp()).collect();
        let sum: f32 = ex.iter().sum();
        let mut order: Vec<(f32, &(u32, Vec<(usize, Vec<u32>)>))> = groups.iter().zip(ex).map(|(g, e)| (mass * e / sum, g)).collect();
        // Single labels first, so a group is read further only when it outweighs them.
        for (p, g) in &order {
            if g.1.len() == 1 && *p > best.1 {
                *best = (g.1[0].0, *p);
            }
        }
        order.sort_by(|a, b| b.0.total_cmp(&a.0));
        for (p, (t, its)) in order {
            if its.len() > 1 && p > best.1 {
                let mut next = st.clone();
                self.model.feed(&mut next, &[*t])?;
                self.bound(&next, its, depth + 1, p, best)?;
            }
        }
        Ok(())
    }

    fn trie(&self, st: &State, items: &[(usize, Vec<u32>)], depth: usize, mass: f32, out: &mut [f32]) -> Result<()> {
        if let [(i, _)] = items {
            out[*i] = mass;
            return Ok(());
        }
        let mut groups: Vec<(u32, Vec<(usize, Vec<u32>)>)> = vec![];
        for it in items {
            let Some(&t) = it.1.get(depth) else { bail!("two labels read the same") };
            match groups.iter_mut().find(|g| g.0 == t) {
                Some(g) => g.1.push(it.clone()),
                None => groups.push((t, vec![it.clone()])),
            }
        }
        let toks: Vec<u32> = groups.iter().map(|g| g.0).collect();
        let lg = self.model.logits(st, &toks)?;
        let mx = lg.iter().cloned().fold(f32::MIN, f32::max);
        let ex: Vec<f32> = lg.iter().map(|x| (x - mx).exp()).collect();
        let sum: f32 = ex.iter().sum();
        for ((t, its), e) in groups.iter().zip(ex) {
            let p = mass * e / sum;
            if its.len() == 1 {
                out[its[0].0] = p;
            } else {
                let mut next = st.clone();
                self.model.feed(&mut next, &[*t])?;
                self.trie(&next, its, depth + 1, p, out)?;
            }
        }
        Ok(())
    }

    /// The name after `name:`, read one token at a time where each token must continue a piece of
    /// `heard` that starts at a word, ending only at the end of a word. Returns those words as
    /// written in `heard`, or None when it stops before any.
    pub fn read_name(&self, st: &State, heard: &str) -> Result<Option<String>> {
        let m = &self.model;
        let mark = m.encode(NAME_MARK)?;
        let end = m.token(END);
        let mut st = st.clone();
        m.feed(&mut st, &mark)?;
        // Each place a word starts, with the tokens of the answer that names the rest of `heard`.
        let mut paths: Vec<(usize, Vec<u32>)> = vec![];
        for s in word_starts(heard) {
            let ids = m.encode(&format!("{NAME_MARK} {}", &heard[s..]))?;
            if ids.starts_with(&mark) {
                paths.push((s, ids[mark.len()..].to_vec()));
            }
        }
        let mut alive: Vec<usize> = (0..paths.len()).collect();
        let mut i = 0;
        while i < NAME_TOKENS && !alive.is_empty() {
            let ends_here: Vec<usize> = alive.iter().copied().filter(|&a| i > 0 && at_word_end(m, heard, &paths[a], i)).collect();
            let mut cands: Vec<u32> = vec![];
            for &a in &alive {
                if let Some(&t) = paths[a].1.get(i) {
                    if !cands.contains(&t) {
                        cands.push(t);
                    }
                }
            }
            let end_ok = !ends_here.is_empty() && end.is_some();
            if end_ok {
                cands.push(end.unwrap_or_default());
            }
            if cands.is_empty() {
                break;
            }
            let lg = m.logits(&st, &cands)?;
            let best = lg.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).map(|(j, _)| cands[j]).unwrap_or_default();
            if end_ok && Some(best) == end {
                let (s, ids) = &paths[ends_here[0]];
                let said = m.decode(&ids[..i]);
                let len = said.trim_start().len();
                return Ok(Some(heard[*s..*s + len].trim().to_string()));
            }
            alive.retain(|&a| paths[a].1.get(i) == Some(&best));
            m.feed(&mut st, &[best])?;
            i += 1;
        }
        Ok(None)
    }

    /// Setup's read of `heard`: the most likely of `labels`, and for `name` the name.
    pub fn setup(&self, checking: Option<&str>, heard: &str, labels: &[&str]) -> Result<SetupRead> {
        let st = self.prompt(&setup_system(checking), heard)?;
        let (label, p) = self.best_label(&st, labels)?;
        let name = if label == "name" { self.read_name(&st, heard)? } else { None };
        Ok(SetupRead { label, p, name })
    }
}

/// Byte offsets where a word starts in `text`.
fn word_starts(text: &str) -> Vec<usize> {
    let mut out = vec![];
    let mut prev_word = false;
    for (i, c) in text.char_indices() {
        let w = c.is_alphanumeric();
        if w && !prev_word {
            out.push(i);
        }
        prev_word = w || (prev_word && c == '\'');
    }
    out
}

/// Whether the first `i` tokens of `path` end at the end of a word of `heard`.
fn at_word_end(m: &Model, heard: &str, path: &(usize, Vec<u32>), i: usize) -> bool {
    let said = m.decode(&path.1[..i]);
    let len = said.trim_start().len();
    let at = path.0 + len;
    if len == 0 || at > heard.len() || !heard.is_char_boundary(at) {
        return false;
    }
    let last_word = heard[..at].chars().next_back().is_some_and(char::is_alphanumeric);
    last_word && heard[at..].chars().next().is_none_or(|c| !c.is_alphanumeric())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every release downloads the model with its Apache 2.0 licence and Projord's notice beside it,
    /// pinned to the texts here; the model is used only when all three are on the computer.
    #[test]
    fn download_has_licence_and_notice() {
        let r = Release { version: "x", sha256: "0", source: "https://builds.projord.com/models/router-small-x" };
        let dir = std::path::Path::new("models");
        let got = release_files(&r, dir);
        let names: Vec<&str> = got.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["model.gguf", "LICENSE", "NOTICE"], "the download must carry the licence and notice");
        let licence = String::from_utf8_lossy(LICENSE);
        assert!(licence.contains("Apache License") && licence.contains("Version 2.0, January 2004"));
        assert!(licence.contains("4. Redistribution."), "the whole licence text");
        assert!(String::from_utf8_lossy(NOTICE).contains("PROJORD LLC changed the files"));
        if let Some(r) = RELEASE {
            assert_eq!(files(dir).len(), release_files(&r, dir).len());
        }
    }

    /// The request strings, for projord-ai's training (one place for both).
    ///
    /// `cargo test --profile quick router_model::tests::print_prompt_contract -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn print_prompt_contract() {
        let v = serde_json::json!({
            "system_name": SYSTEM_NAME,
            "system_name_check": SYSTEM_NAME_CHECK,
            "template": TEMPLATE,
            "name_answer": "name: {name}",
        });
        println!("prompt contract: {v}");
    }

    #[test]
    fn words_start_and_end() {
        assert_eq!(word_starts("No, call me Muhammad."), vec![0, 4, 9, 12]);
        assert_eq!(word_starts("it's Sam"), vec![0, 5]);
        assert_eq!(chat(SYSTEM_NAME, " Jordan. "), "<|im_start|>system\nsetup\nstep: name<|im_end|>\n<|im_start|>user\nJordan.<|im_end|>\n<|im_start|>assistant\n<think>\n\n</think>\n\n");
        assert_eq!(setup_system(Some("Jordan")), "setup\nstep: name_check\nchecking: Jordan");
    }

    /// The router model named by `PANORAM_ROUTER_MODEL`, routing the rows in `PANORAM_GRADE_ROWS`
    /// (jsonl: set, system, user, want, the intent wanted): each row's most likely intent among
    /// every intent the rows want. Prints `grade json: {"<set>":{"n":..,"right":..}}`. Skipped when
    /// either is unset. Gate's router setup runs it (gate/router_setup.py `_grade_one`).
    ///
    /// `cargo test --profile quick router_model::tests::grade_routes -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn grade_routes() {
        let (Ok(model), Ok(rows)) = (std::env::var("PANORAM_ROUTER_MODEL"), std::env::var("PANORAM_GRADE_ROWS")) else { return };
        let rows: Vec<serde_json::Value> =
            std::fs::read_to_string(rows).unwrap().lines().filter(|l| !l.trim().is_empty()).map(|l| serde_json::from_str(l).unwrap()).collect();
        let want = |r: &serde_json::Value| r["want"].as_str().unwrap_or("").to_string();
        let mut labels: Vec<String> = rows.iter().map(want).filter(|w| !w.is_empty()).collect();
        labels.sort();
        labels.dedup();
        let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
        let r = Runner::load(Path::new(&model)).unwrap();
        let mut per: std::collections::BTreeMap<String, (u32, u32)> = Default::default();
        for row in &rows {
            let st = r.prompt(row["system"].as_str().unwrap_or(""), row["user"].as_str().unwrap_or("")).unwrap();
            let (got, _) = r.best_intent(&st, &labels).unwrap();
            let e = per.entry(row["set"].as_str().unwrap_or("dev").to_string()).or_default();
            e.0 += 1;
            e.1 += (got == want(row)) as u32;
        }
        let json: serde_json::Map<String, serde_json::Value> = per.into_iter().map(|(set, (n, right))| (set, serde_json::json!({ "n": n, "right": right }))).collect();
        println!("grade json: {}", serde_json::Value::Object(json));
    }

    /// Setup reads the router model only once a version is released (plan X, add then remove).
    #[test]
    fn setup_reads_it_only_with_a_release() {
        if RELEASE.is_none() && std::env::var_os("PANORAM_ROUTER_MODEL").is_none() {
            assert!(for_setup().is_none());
        }
    }

    /// Nothing is fetched or used without a release.
    #[test]
    fn nothing_without_a_release() {
        if RELEASE.is_none() {
            assert!(files(Path::new("x")).is_empty() && sources().is_empty());
        }
    }

    /// Packs a folder: `PANORAM_PACK_SRC=<folder> PANORAM_PACK_OUT=<file.gguf> PANORAM_PACK_TYPE=q4k
    /// [PANORAM_PACK_EMBED=q6k] [PANORAM_PACK_VERSION=name]`.
    ///
    /// `cargo test --profile quick router_model::tests::pack -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn pack() {
        let src = std::env::var("PANORAM_PACK_SRC").expect("PANORAM_PACK_SRC");
        let out = std::env::var("PANORAM_PACK_OUT").expect("PANORAM_PACK_OUT");
        let ty = super::pack::dtype(&std::env::var("PANORAM_PACK_TYPE").unwrap_or("q4k".into())).unwrap();
        let embed = super::pack::dtype(&std::env::var("PANORAM_PACK_EMBED").unwrap_or("q6k".into())).unwrap();
        let version = std::env::var("PANORAM_PACK_VERSION").unwrap_or_else(|_| Path::new(&out).file_stem().unwrap().to_string_lossy().into());
        let at = std::time::Instant::now();
        let n = super::pack::pack(Path::new(&src), Path::new(&out), ty, embed, &version).unwrap();
        println!("packed: {n} bytes");
        println!("in {:.1} s", at.elapsed().as_secs_f64());
    }

    fn load_env() -> Runner {
        let p = std::env::var("PANORAM_ROUTER_MODEL").expect("PANORAM_ROUTER_MODEL");
        Runner::load(Path::new(&p)).unwrap()
    }

    /// Matches transformers: `PANORAM_ROUTER_REF=<json>` ([{"text", "ids": [...], "logits": [...]}],
    /// the scores at the last position) and `PANORAM_ROUTER_MODEL=<file.gguf>`.
    #[test]
    #[ignore]
    fn matches_transformers() {
        let r = load_env();
        let rows: Vec<serde_json::Value> = serde_json::from_str(&std::fs::read_to_string(std::env::var("PANORAM_ROUTER_REF").unwrap()).unwrap()).unwrap();
        let mut worst = 0f32;
        let mut top_same = 0;
        for row in &rows {
            let text = row["text"].as_str().unwrap();
            let want_ids: Vec<u32> = row["prompt_ids"].as_array().unwrap().iter().map(|x| x.as_u64().unwrap() as u32).collect();
            let ids = r.model.encode(text).unwrap();
            assert_eq!(ids, want_ids, "tokens differ for {text:?}");
            let mut st = r.model.new_state();
            // In two parts, to check the state carries over.
            let cut = ids.len() / 2;
            r.model.feed(&mut st, &ids[..cut]).unwrap();
            r.model.feed(&mut st, &ids[cut..]).unwrap();
            let check: Vec<u32> = row["ids"].as_array().unwrap().iter().map(|x| x.as_u64().unwrap() as u32).collect();
            let want: Vec<f32> = row["logits"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap() as f32).collect();
            let got = r.model.logits(&st, &check).unwrap();
            let d = got.iter().zip(&want).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
            let arg = |v: &[f32]| v.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).unwrap().0;
            top_same += (arg(&got) == arg(&want)) as usize;
            println!("{text:?}: largest difference {d:.6} (scores around {:.2})", want.iter().map(|x| x.abs()).fold(0f32, f32::max));
            worst = worst.max(d);
        }
        println!("largest difference {worst:.6}; same top token {top_same} of {}", rows.len());
    }

    /// Time per setup utterance: `PANORAM_ROUTER_MODEL=<file.gguf>`; RAYON_NUM_THREADS sets threads.
    #[test]
    #[ignore]
    fn speed() {
        let at = std::time::Instant::now();
        let r = load_env();
        println!("loaded in {:.2} s", at.elapsed().as_secs_f64());
        let labels = crate::setup_ai::allowed(&crate::setup_ai::Step::Name(Some("Jordan".into())));
        let lines = ["No, call me Muhammad.", "I said call me Muhammad.", "Look at that", "Yes.", "It's pronounced Muhammad", "What does this cost?"];
        let mut times = vec![];
        for (i, l) in lines.iter().enumerate() {
            let at = std::time::Instant::now();
            let got = r.setup(Some("Jordan"), l, &labels).unwrap();
            let ms = at.elapsed().as_secs_f64() * 1000.0;
            if i > 0 {
                times.push(ms);
            }
            println!("{l:?}: {} {:.2} {:?} in {ms:.0} ms", got.label, got.p, got.name);
        }
        times.sort_by(f64::total_cmp);
        println!("speed: {:.0} ms average, {:.0} ms slowest (after the first)", times.iter().sum::<f64>() / times.len() as f64, times.last().unwrap());
    }

    /// The bounded read picks what scoring every label picks.
    #[test]
    #[ignore]
    fn best_label_matches_scores() {
        let r = load_env();
        let labels = crate::setup_ai::allowed(&crate::setup_ai::Step::Name(Some("Jordan".into())));
        for heard in ["What does it cost?", "turn off your voice", "Yes.", "Is my screen sent anywhere?"] {
            let st = r.prompt(&setup_system(Some("Jordan")), heard).unwrap();
            let all = r.score_labels(&st, &labels).unwrap();
            let sum: f32 = all.iter().map(|x| x.1).sum();
            assert!((sum - 1.0).abs() < 1e-3, "{sum}");
            let top = all.iter().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap().clone();
            let (l, p) = r.best_label(&st, &labels).unwrap();
            assert_eq!(l, top.0, "{heard}");
            assert!((p - top.1).abs() < 1e-4);
        }
    }

    /// The name is read only from words heard, with the base model too.
    #[test]
    #[ignore]
    fn names_are_words_heard() {
        let r = load_env();
        for heard in ["No, call me Muhammad.", "It's pronounced Muhammad", "My name is Sam Lee."] {
            let st = r.prompt(&setup_system(Some("Jordan")), heard).unwrap();
            let n = r.read_name(&st, heard).unwrap();
            println!("{heard:?} -> {n:?}");
            if let Some(n) = n {
                assert!(heard.contains(&n), "{n:?} isn't in {heard:?}");
            }
        }
    }
}
