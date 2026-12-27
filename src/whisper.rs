//! Local speech-to-text: OpenAI's Whisper (base.en), on Panoram's engine on the graphics card (or candle on
//! the processor). The model (145 MB at half precision) is downloaded once from Hugging Face.

use crate::ui_state::UiHandle;
use anyhow::{anyhow, bail, Result};
use candle_core::{Device, IndexOp, Tensor};
use candle_nn::VarBuilder;
use candle_transformers::models::whisper::{self as m, audio, Config};

use std::path::{Path, PathBuf};
use tokenizers::Tokenizer;

/// The speech model's home: OpenAI's multilingual Whisper base, which hears all of Pano's
/// languages and names each sentence's (owner, Dec 23, 2026: it replaced the English-only
/// base.en in the first download). about.rs names the model from it.
pub const REPO: &str = "https://huggingface.co/openai/whisper-base/resolve/main";
/// OpenAI's original model.safetensors in [`REPO`] (the last resort when neither of Projord's
/// copies can be had), pinned like every other download: Hugging Face's own SHA-256 for that file.
const ORIGINAL_SHA256: &str = "07cadb9f25677c8d50df603e66a98fbd842cce45047139baeb16e6219a1e807b";
/// Projord's copy (MIT, like the original) with the matrices and the token table stored as
/// q8_0 (neural/quant.rs; chosen by measurement, docs/optimization-plan.md 1l), tried first. The
/// full build carries it (bundle.rs).
const OWN_REPO: &str = "https://builds.projord.com/models/whisper-base-q8_0";
/// Its SHA-256, so only that exact file is used.
const QUANT_SHA256: &str = "e3210ff1f63b2cd9e5a368fd23ea72535e4a9b400dd45b1c29c373d1e04ae733";
/// The same model at half precision on Projord's server (every value checked equal to OpenAI's):
/// next when the first can't be had.
const HALF_REPO: &str = "https://builds.projord.com/models/whisper-base-f16";
const HALF_SHA256: &str = "dd98897b7d211ba50bbe53a476f5bf8ff5f8cdc32b91641d341accb40d52f334";
const CONFIG_SHA256: &str = "a153c53883a6799b6f056b4a8d1a515c9926d03994682ba88a7616618d7da0c1";
const TOKENIZER_SHA256: &str = "27fc476bfe7f17299480be2273fc0608e4d5a99aba2ab5dec5374b4482d1a566";
const MAX_TOKENS: usize = 128;
/// Silence kept after the speech (400 frames = 4 s) so the model hears the sentence end.
/// With 1 s (and a 3 s minimum) short commands often stuttered ("Scroll scroll ...") and were
/// redone on the full 30 s window: 71 of 182 test clips, 71 word errors of 990. With 4 s and
/// 6 s: 6 redone, 38 word errors, and faster (Dec 19, 2026; docs/optimization-plan.md).
const TAIL_FRAMES: usize = 400;
/// Shortest encoder input when the full window is too slow here (10 s). The synthetic voices
/// above did as well at 6 s, but on the owner's own recordings (Dec 20, 2026; 86 clips, said
/// once each) 6 s doubled 4 short sentences ("Skip. Skip.") and misheard more: 73 understood;
/// 10 s: 76 and none doubled; the full 30 s: 78 and none doubled. Shorter windows make the
/// model unreliable.
const MIN_FRAMES: usize = 1000;
/// Whisper was trained on 30-second windows and hears best with one. It's used whenever it's
/// quick on this computer: a graphics card takes ~20–60 ms more a sentence than the trimmed
/// window. When transcriptions on it average more than this, the trimmed window is used instead.
const FULL_WINDOW_MAX_MS: f32 = 150.0;
/// "Previous text" shown to the decoder before each utterance. It biases recognition towards
/// computer commands and app names without being transcribed itself.
const PROMPT: &str = " Open Chrome. Click the search bar, type YouTube and press Enter. Scroll down. Stop. Switch to Spotify. A little more. Close this tab.";

/// The words the current step expects ("I agree. I don't agree."), given to the decoder in place
/// of PROMPT while Pano waits for that answer, so short answers are heard as those words rather
/// than something that merely sounds alike ("My unkey" for "My own key"). None: PROMPT.
/// The flag: the hint is English words to hear in English whatever language Pano speaks (the
/// legal "I agree", plan part I). Other English hints are left out in another language, where
/// they would only pull the words towards English.
static HINT: std::sync::Mutex<Option<(String, bool)>> = std::sync::Mutex::new(None);

/// Sets the hint until the returned guard is dropped (the step ends), then puts back what was
/// there before.
pub fn hint(words: impl Into<String>) -> HintGuard {
    let mut h = HINT.lock().unwrap_or_else(|e| e.into_inner());
    let before = h.replace((words.into(), false));
    HintGuard(before)
}

/// A hint heard in English in every language: the steps agreed to in English (the terms, the
/// Training Program, the voice print), whose "I agree" is the English phrase.
pub fn hint_english(words: impl Into<String>) -> HintGuard {
    let mut h = HINT.lock().unwrap_or_else(|e| e.into_inner());
    let before = h.replace((words.into(), true));
    HintGuard(before)
}

pub struct HintGuard(Option<(String, bool)>);

impl Drop for HintGuard {
    fn drop(&mut self) {
        *HINT.lock().unwrap_or_else(|e| e.into_inner()) = self.0.take();
    }
}

/// The step's hint, or else Pano's open question (answering.rs): the words just said before the
/// answer, so its choices are heard as themselves ("monthly", not "mentally").
fn current_hint() -> Option<(String, bool)> {
    HINT.lock().unwrap_or_else(|e| e.into_inner()).clone().or_else(|| crate::answering::hint().map(|q| (q, false)))
}

/// Runs the network: candle's Whisper on the processor, or Panoram's engine on the graphics card.
trait Backend {
    /// Encodes `frames` columns of the mel spectrogram (rows of `stride` numbers, one per band).
    fn encode(&mut self, mel: &[f32], stride: usize, frames: usize) -> Result<()>;
    /// Decodes `tokens[from..]` (from 0 starts a new sentence) and returns the scores of the last
    /// `rows` positions.
    fn step(&mut self, tokens: &[u32], from: usize, rows: usize) -> Result<Vec<Vec<f32>>>;
    /// The encoder's output for the last encoding, for comparisons.
    fn features(&mut self) -> Result<Vec<f32>>;
    /// Where it runs.
    fn place(&self) -> String;
    /// One new token: the next token's number, the highest score after `suppress` (the last
    /// one on a tie).
    fn next(&mut self, tokens: &[u32], from: usize, suppress: &[f32]) -> Result<u32> {
        let scores = self.step(tokens, from, 1)?;
        Ok(best_token(&scores[0], suppress))
    }
    /// A handle that keeps the graphics card awake while someone speaks (an idle card slows its
    /// clock). None for the processor runners.
    fn awake(&mut self) -> Option<crate::neural::awake::Awake> {
        None
    }
}

/// The highest score after `suppress` (0 or minus infinity per token); the last one on a tie.
fn best_token(scores: &[f32], suppress: &[f32]) -> u32 {
    scores
        .iter()
        .zip(suppress)
        .map(|(v, s)| v + s)
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i as u32)
        .unwrap_or(0)
}

struct Candle {
    model: m::model::Whisper,
    device: Device,
    features: Option<Tensor>,
}

impl Backend for Candle {
    fn encode(&mut self, mel: &[f32], stride: usize, frames: usize) -> Result<()> {
        let n_mels = mel.len() / stride;
        let t = Tensor::from_slice(mel, (1, n_mels, stride), &self.device)?.narrow(2, 0, frames)?;
        self.features = Some(self.model.encoder.forward(&t, true)?);
        Ok(())
    }

    fn step(&mut self, tokens: &[u32], from: usize, rows: usize) -> Result<Vec<Vec<f32>>> {
        let features = self.features.as_ref().ok_or_else(|| anyhow!("nothing encoded"))?;
        let input = Tensor::new(tokens, &self.device)?.unsqueeze(0)?;
        let ys = self.model.decoder.forward(&input, features, from == 0)?;
        let n = tokens.len();
        (n - rows..n)
            .map(|r| Ok(self.model.decoder.final_linear(&ys.i((..1, r..r + 1))?)?.i(0)?.i(0)?.to_vec1::<f32>()?))
            .collect()
    }

    fn features(&mut self) -> Result<Vec<f32>> {
        let f = self.features.as_ref().ok_or_else(|| anyhow!("nothing encoded"))?;
        Ok(f.flatten_all()?.to_vec1::<f32>()?)
    }

    fn place(&self) -> String {
        "the processor".into()
    }
}

/// Panoram's engine on the graphics card, moving to the processor for good when the card runs out
/// of memory (the platform rules: the processor is every card's fallback). The last encoding is
/// encoded again there, so the utterance being transcribed isn't lost.
struct Engine {
    card: Option<crate::neural::speech::Speech>,
    cpu: Option<EngineCpu>,
    weights: PathBuf,
    config: String,
    last_mel: Option<(Vec<f32>, usize, usize)>,
}

fn out_of_memory(e: &anyhow::Error) -> bool {
    format!("{e:#}").to_lowercase().contains("out of memory")
}

impl Engine {
    fn new(card: crate::neural::speech::Speech, weights: PathBuf, config: String) -> Engine {
        Engine { card: Some(card), cpu: None, weights, config, last_mel: None }
    }

    /// The card's result, or the processor from now on when the card ran out of memory.
    fn on_card<T>(&mut self, run: impl FnOnce(&mut crate::neural::speech::Speech) -> Result<T>) -> Result<Option<T>> {
        let Some(card) = self.card.as_mut() else { return Ok(None) };
        let out = run(card);
        let full = card.out_of_memory();
        match out {
            Ok(v) if !full => Ok(Some(v)),
            Err(e) if !full && !out_of_memory(&e) => Err(e),
            _ => {
                self.to_processor()?;
                Ok(None)
            }
        }
    }

    fn to_processor(&mut self) -> Result<()> {
        crate::logs::append("speech", "the graphics card ran out of memory: speech moves to the processor");
        self.card = None;
        let t = crate::neural::speech::Tensors::read(&self.weights)?;
        let shape = crate::neural::speech::Shape::from_config(&self.config)?;
        let tanh = std::env::var("PANORAM_SPEECH_GELU").as_deref() != Ok("erf");
        let mut cpu = EngineCpu(crate::neural::speech_cpu::SpeechCpu::new(&t, shape, tanh)?);
        if let Some((mel, stride, frames)) = &self.last_mel {
            cpu.encode(mel, *stride, *frames)?;
        }
        self.cpu = Some(cpu);
        crate::about::set_speech("the processor".to_string());
        Ok(())
    }

    fn cpu(&mut self) -> Result<&mut EngineCpu> {
        self.cpu.as_mut().ok_or_else(|| anyhow!("speech isn't loaded"))
    }
}

impl Backend for Engine {
    fn encode(&mut self, mel: &[f32], stride: usize, frames: usize) -> Result<()> {
        self.last_mel = Some((mel.to_vec(), stride, frames));
        match self.on_card(|c| c.encode(mel, stride, frames))? {
            Some(()) => Ok(()),
            // to_processor encoded it there already, when it moved now.
            None if self.cpu.as_ref().is_some() => self.cpu()?.encode(mel, stride, frames),
            None => Err(anyhow!("speech isn't loaded")),
        }
    }

    fn step(&mut self, tokens: &[u32], from: usize, rows: usize) -> Result<Vec<Vec<f32>>> {
        match self.on_card(|c| c.step(tokens, from, rows))? {
            Some(v) => Ok(v),
            None => self.cpu()?.step(tokens, from, rows),
        }
    }

    fn features(&mut self) -> Result<Vec<f32>> {
        match self.on_card(|c| c.features())? {
            Some(v) => Ok(v),
            None => self.cpu()?.features(),
        }
    }

    fn place(&self) -> String {
        match &self.card {
            Some(c) => c.adapter.clone(),
            None => "the processor".into(),
        }
    }

    fn next(&mut self, tokens: &[u32], from: usize, suppress: &[f32]) -> Result<u32> {
        if std::env::var_os("PANORAM_SPEECH_READ_SCORES").is_some() {
            let scores = self.step(tokens, from, 1)?;
            return Ok(best_token(&scores[0], suppress));
        }
        match self.on_card(|c| c.next(tokens, from, suppress))? {
            Some(t) => Ok(t),
            None => self.cpu()?.next(tokens, from, suppress),
        }
    }

    fn awake(&mut self) -> Option<crate::neural::awake::Awake> {
        self.card.as_mut().and_then(|c| c.awake())
    }
}

struct EngineCpu(crate::neural::speech_cpu::SpeechCpu);

impl Backend for EngineCpu {
    fn encode(&mut self, mel: &[f32], stride: usize, frames: usize) -> Result<()> {
        self.0.encode(mel, stride, frames)
    }

    fn step(&mut self, tokens: &[u32], from: usize, rows: usize) -> Result<Vec<Vec<f32>>> {
        self.0.step(tokens, from, rows)
    }

    fn features(&mut self) -> Result<Vec<f32>> {
        Ok(self.0.features())
    }

    fn place(&self) -> String {
        "the processor".into()
    }
}

/// Which network runs the speech model.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Runner {
    Candle,
    Engine,
    /// Panoram's engine on the processor.
    EngineCpu,
}

pub struct Stt {
    model: Box<dyn Backend>,
    pub runner: Runner,
    config: Config,
    tokenizer: Tokenizer,
    filters: Vec<f32>,
    suppress: Vec<f32>,
    sot: u32,
    eot: u32,
    no_timestamps: u32,
    /// `<|startofprev|>` plus the prompt tokens (empty with PANORAM_NO_PROMPT set).
    prompt: Vec<u32>,
    /// The last step hint and its tokens, so it's encoded once.
    hinted: Option<(String, Vec<u32>)>,
    /// `<|nospeech|>`: how likely Whisper thinks the audio has no speech at all.
    no_speech: Option<u32>,
    /// That likelihood for the last transcription (0 to 1).
    last_no_speech: f32,
    /// The first step's scores for the next token in the last transcription (for comparisons).
    pub last_first_scores: Vec<f32>,
    /// Whether the last transcription retried on the full 30-second window.
    pub last_full: bool,
    /// Whether to use the full window from the start (it's quick enough here), and how long it
    /// has taken on average (ms; 0 before the first one).
    use_full: bool,
    full_ms: f32,
    full_runs: u32,
    /// The trimmed window's text up to where it started repeating, when it did.
    pub last_cut: Vec<u32>,
    /// Transcribing with no "previous text" at all ([`Stt::transcribe_plain`]).
    plain: bool,
    /// The multilingual model only (plan part I): the language's token and `<|transcribe|>`,
    /// put after the start of the transcript; `<|en|>` for English hints. Empty for base.en.
    lang_tokens: Vec<u32>,
    english_tokens: Vec<u32>,
    /// The multilingual model only: each of Pano's languages' token and its "previous text" (its
    /// hint; [`PROMPT`] for English), in `lang::LANGUAGES` order. Empty for base.en.
    lang_ids: Vec<u32>,
    lang_prompts: Vec<Vec<u32>>,
    /// How likely Whisper found each of Pano's languages for the last sentence (in
    /// `lang::LANGUAGES` order, adding up to 1), when it was asked; empty when it wasn't.
    pub last_languages: Vec<f32>,
    /// The language the last sentence was heard in.
    pub last_language: &'static crate::lang::Language,
    /// Set by [`Stt::transcribe_in`]: the language to hear in, with no detection.
    force: Option<&'static crate::lang::Language>,
    /// Set by [`Stt::transcribe_in`]: each token's score is read, for [`Stt::clarity`].
    scoring: bool,
    /// The last scored transcript's average log-probability per token (its end included).
    last_clarity: f32,
}

/// The weights at half precision, which is Whisper's own precision: made from Hugging Face's
/// 32-bit file once, checked value by value to be exactly the same numbers.
const HALF_FILE: &str = "model-f16.safetensors";
/// The weights stored as whole numbers in blocks (neural/quant.rs), turned back into halves as
/// they're read: the smaller file the speech model downloads as.
pub const QUANT_FILE: &str = "model-q.safetensors";

/// The weights file to read: the stored-as-whole-numbers one when it's here, else the halves
/// (made from Hugging Face's 32-bit file once). candle reads only halves, so for it the halves
/// are written out from the smaller file the first time.
fn weights(dir: &Path, runner: Runner) -> Result<std::path::PathBuf> {
    let quant = dir.join(QUANT_FILE);
    let half = dir.join(HALF_FILE);
    if quant.exists() && runner != Runner::Candle {
        return Ok(quant);
    }
    if !half.exists() {
        let from = if quant.exists() { quant } else { dir.join("model.safetensors") };
        crate::neural::speech::Tensors::read(&from)?.write(&half)?;
    }
    Ok(half)
}

/// The speech model's folder under Panoram's models folder.
pub const DIR: &str = "whisper-base";
/// Where copies before Dec 23, 2026 kept the English-only base.en. It's heard with only until
/// [`DIR`] is on the computer and checked, then removed ([`ready`]).
pub const OLD_DIR: &str = "whisper-base.en";
/// Projord's copy. The full build carries it (bundle.rs).
pub const SOURCES: [&str; 1] = [OWN_REPO];

/// The files, in `dir`: the stored-as-whole-numbers weights are "model.safetensors" on the server.
pub fn files(dir: &Path) -> Vec<crate::fetch::File> {
    weights_files(dir, QUANT_FILE, QUANT_SHA256)
}

fn weights_files(dir: &Path, weights: &str, sha256: &str) -> Vec<crate::fetch::File> {
    use crate::fetch::File;
    vec![
        File::new("config.json", dir.join("config.json"), CONFIG_SHA256),
        File::new("tokenizer.json", dir.join("tokenizer.json"), TOKENIZER_SHA256),
        File::new("model.safetensors", dir.join(weights), sha256),
    ]
}

/// Whether the model is on this computer and checked: Projord's copy, or (from a download that
/// couldn't reach it, or an older Panoram) its half-precision copy or OpenAI's original.
fn on_disk(dir: &Path) -> bool {
    [files(dir), weights_files(dir, HALF_FILE, HALF_SHA256), weights_files(dir, "model.safetensors", ORIGINAL_SHA256)]
        .iter()
        .any(|set| set.iter().all(crate::fetch::is_checked))
}

/// The folder Pano hears with, as things stand: a newer version from Projord's signed model
/// updates once it's in use (model_update.rs); else the speech model when it's on the computer;
/// before that, an older copy's base.en while there is one. PANORAM_SPEECH_DIR picks another
/// folder (for measurements such as `--wake-check`).
pub fn hearing_dir() -> std::path::PathBuf {
    if let Some(dir) = std::env::var_os("PANORAM_SPEECH_DIR") {
        return dir.into();
    }
    if let Some(dir) = crate::model_update::active(&crate::model_update::HEARING) {
        return dir;
    }
    let models = crate::config::models_dir();
    let (dir, old) = (models.join(DIR), models.join(OLD_DIR));
    if !on_disk(&dir) && old.join("tokenizer.json").exists() {
        return old;
    }
    dir
}

/// Gets the speech model ready and returns the folder to hear with now. With nothing usable on the
/// computer it downloads first (copied from the full build when it carries it). An older copy
/// still on base.en (English as its default), or on the half-precision copy, hears with that now
/// while the download runs in the background, and changes over at the next start. base.en and the
/// half copy are removed only once what replaces them is on disk and checked ([`tidy`]). A newer
/// version from Projord in use (model_update.rs) is heard with as it is.
pub fn ready(ui: &UiHandle) -> Result<std::path::PathBuf> {
    if let Some(dir) = crate::model_update::active(&crate::model_update::HEARING) {
        return Ok(dir);
    }
    let dir = crate::config::models_dir().join(DIR);
    std::fs::create_dir_all(&dir)?;
    tidy(&dir);
    if files(&dir).iter().all(crate::fetch::is_checked) {
        return Ok(dir);
    }
    let now = hearing_dir();
    if on_disk(&dir) || (now != dir && crate::lang::default().code == "en") {
        let (ui, to) = (ui.clone(), dir.clone());
        std::thread::Builder::new().name("speech-update".into()).spawn(move || {
            if let Err(e) = ensure_model(&to, &ui) {
                crate::logs::append("speech", &format!("speech model update: {e:#}"));
            }
        })?;
        return Ok(now);
    }
    ensure_model(&dir, ui)?;
    tidy(&dir);
    Ok(dir)
}

/// Removes what the speech model on disk replaced: base.en, and the half-precision or original
/// weights once Projord's copy is checked. Nothing while the model isn't checked on disk.
fn tidy(dir: &Path) {
    if !on_disk(dir) {
        return;
    }
    let old = crate::config::models_dir().join(OLD_DIR);
    if old.exists() {
        match std::fs::remove_dir_all(&old) {
            Ok(()) => crate::logs::append("speech", "removed base.en: the multilingual speech model replaced it"),
            Err(e) => crate::logs::append("speech", &format!("base.en not removed yet: {e}")),
        }
    }
    if files(dir).iter().all(crate::fetch::is_checked) {
        for f in [HALF_FILE, "model.safetensors"] {
            if dir.join(f).exists() {
                if let Err(e) = std::fs::remove_file(dir.join(f)) {
                    crate::logs::append("speech", &format!("{f} not removed yet: {e}"));
                }
            }
        }
    }
}

/// Copies or downloads any missing model files into `dir` (fetch.rs): Projord's copy on
/// builds.projord.com; when it can't be had and no other copy is here, its half-precision copy
/// there, then OpenAI's original on Hugging Face. A cut-off or wrong file from one source moves on
/// to the next. A copy from the original is narrowed to half precision when it first loads.
pub fn ensure_model(dir: &Path, ui: &UiHandle) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let all = files(dir);
    if all.iter().all(crate::fetch::is_checked) {
        return Ok(());
    }
    let stop = std::sync::atomic::AtomicBool::new(false);
    let report = |p: &crate::fetch::Progress| {
        if let Some(n) = p.percent().filter(|n| n % 10 == 0) {
            ui.status(format!("Downloading speech model\u{2026} {n}%"));
        }
    };
    let had = on_disk(dir);
    if !had {
        ui.log("Getting the speech model ready (one time only)\u{2026}".to_string());
    }
    let e = match crate::fetch::get("the speech model", &SOURCES, &all, &stop, &report) {
        Ok(()) => return Ok(()),
        Err(e) => e,
    };
    if had {
        crate::logs::append("speech", &format!("Projord's copy of the speech model unavailable ({e:#}); keeping the one here"));
        return Ok(());
    }
    crate::logs::append("speech", &format!("Projord's copy of the speech model unavailable ({e:#}), trying the half-precision copy"));
    let half = weights_files(dir, HALF_FILE, HALF_SHA256);
    match crate::fetch::get("the speech model", &[HALF_REPO], &half, &stop, &report) { // gate: fetch::get checks each source
        Ok(()) => Ok(()),
        Err(e) => {
            crate::logs::append("speech", &format!("half-precision speech model unavailable ({e:#}), downloading the original"));
            let original = weights_files(dir, "model.safetensors", ORIGINAL_SHA256);
            crate::fetch::get("the speech model", &[REPO], &original, &stop, &report)
        }
    }
}

impl Stt {
    /// Loads the speech model on Panoram's engine (the graphics card), or on candle when there's
    /// no usable card or PANORAM_SPEECH=candle. Both give the same transcripts (checked with
    /// `Panoram --speech-compare`); candle stays as the fallback until the engine has its own
    /// processor path.
    pub fn load(dir: &Path) -> Result<Stt> {
        match std::env::var("PANORAM_SPEECH").as_deref() {
            Ok("candle") => return Stt::load_with(dir, Runner::Candle),
            Ok("engine-cpu") => return Stt::load_with(dir, Runner::EngineCpu),
            _ => {}
        }
        // The graphics card when it checks out and is faster; then the engine on the processor
        // (the same results); candle last, until the engine's processor path has been in use.
        let loaded = match Stt::load_with(dir, Runner::Engine) {
            Ok(s) => Ok(s),
            Err(e) => {
                crate::logs::append("speech", &format!("speech on the graphics card unavailable, using the processor: {e:#}"));
                Stt::load_with(dir, Runner::EngineCpu).or_else(|e| {
                    crate::logs::append("speech", &format!("speech on the processor through the engine unavailable: {e:#}"));
                    Stt::load_with(dir, Runner::Candle)
                })
            }
        };
        // Where speech runs, for Pano's facts about itself (about.rs).
        if let Ok(s) = &loaded {
            crate::about::set_speech(match s.runner {
                Runner::Engine => format!("the graphics card ({})", s.model.place()),
                _ => "the processor".to_string(),
            });
        }
        loaded
    }

    pub fn load_with(dir: &Path, runner: Runner) -> Result<Stt> {
        let device = Device::Cpu;
        let config_text = std::fs::read_to_string(dir.join("config.json"))?;
        let config: Config = serde_json::from_str(&config_text)?;
        let tokenizer =
            Tokenizer::from_file(dir.join("tokenizer.json")).map_err(|e| anyhow!("tokenizer: {e}"))?;
        let weights = weights(dir, runner)?;
        let model: Box<dyn Backend> = match runner {
            Runner::Candle => {
                // candle widens the halves back to 32-bit as it loads them: the same numbers.
                let vb = unsafe { VarBuilder::from_mmaped_safetensors(&[weights], m::DTYPE, &device)? };
                Box::new(Candle { model: m::model::Whisper::load(&vb, config.clone())?, device, features: None })
            }
            Runner::Engine => {
                let t = crate::neural::speech::Tensors::read(&weights)?;
                let shape = crate::neural::speech::Shape::from_config(&config_text)?;
                Box::new(Engine::new(crate::neural::speech::Speech::new(&t, shape)?, weights.clone(), config_text.clone()))
            }
            Runner::EngineCpu => {
                let t = crate::neural::speech::Tensors::read(&weights)?;
                let shape = crate::neural::speech::Shape::from_config(&config_text)?;
                let tanh = std::env::var("PANORAM_SPEECH_GELU").as_deref() != Ok("erf");
                Box::new(EngineCpu(crate::neural::speech_cpu::SpeechCpu::new(&t, shape, tanh)?))
            }
        };
        let tok = |s: &str| {
            tokenizer
                .token_to_id(s)
                .ok_or_else(|| anyhow!("token {s} missing from tokenizer"))
        };
        let sot = tok(m::SOT_TOKEN)?;
        let eot = tok(m::EOT_TOKEN)?;
        let no_timestamps = tok(m::NO_TIMESTAMPS_TOKEN)?;
        let prompt = if std::env::var_os("PANORAM_NO_PROMPT").is_some() {
            Vec::new()
        } else {
            let enc = tokenizer
                .encode(PROMPT, false)
                .map_err(|e| anyhow!("tokenizer: {e}"))?;
            std::iter::once(tok("<|startofprev|>")?)
                .chain(enc.get_ids().iter().copied())
                .collect()
        };

        // Only allow ordinary text tokens and end-of-text: suppress special/timestamp tokens and
        // whatever the model config lists.
        let suppress: Vec<f32> = (0..config.vocab_size as u32)
            .map(|i| {
                if i > eot || config.suppress_tokens.contains(&i) {
                    f32::NEG_INFINITY
                } else {
                    0.0
                }
            })
            .collect();
        let filters = mel_filters(config.num_mel_bins, m::N_FFT, m::SAMPLE_RATE);

        let no_speech = m::NO_SPEECH_TOKENS.iter().find_map(|t| tokenizer.token_to_id(t));
        Ok(Stt {
            model,
            runner,
            config,
            tokenizer,
            filters,
            suppress,
            sot,
            eot,
            no_timestamps,
            prompt,
            hinted: None,
            no_speech,
            last_no_speech: 0.0,
            last_first_scores: vec![],
            last_full: false,
            // The graphics card tries the full window; the processor starts trimmed.
            use_full: runner == Runner::Engine,
            full_ms: 0.0,
            full_runs: 0,
            last_cut: vec![],
            plain: false,
            lang_tokens: vec![],
            english_tokens: vec![],
            lang_ids: vec![],
            lang_prompts: vec![],
            last_languages: vec![],
            last_language: crate::lang::LANGUAGES[0],
            force: None,
            scoring: false,
            last_clarity: f32::NEG_INFINITY,
        })
    }

    /// Hears `lang` (the multilingual model only; base.en hears English and nothing else): its
    /// token after the start of the transcript, and its own hint as the "previous text". On the
    /// multilingual model it's the language heard when Pano doesn't follow the speaker's
    /// language (setup) or can't tell it (see [`Stt::decode`]).
    pub fn set_language(&mut self, lang: &'static crate::lang::Language) -> Result<()> {
        let tok = |s: &str| self.tokenizer.token_to_id(s).ok_or_else(|| anyhow!("token {s} missing from tokenizer"));
        if tok(&format!("<|{}|>", lang.whisper)).is_err() {
            if lang.code == "en" {
                return Ok(());
            }
            bail!("this speech model doesn't hear {}", lang.english_name);
        }
        let transcribe = tok("<|transcribe|>")?;
        if self.lang_ids.is_empty() {
            let english_prompt = self.prompt.clone();
            for l in crate::lang::LANGUAGES.iter() {
                self.lang_ids.push(tok(&format!("<|{}|>", l.whisper))?);
                let prompt = if english_prompt.is_empty() || l.hint.is_empty() {
                    english_prompt.clone()
                } else {
                    let enc = self.tokenizer.encode(l.hint, false).map_err(|e| anyhow!("tokenizer: {e}"))?;
                    std::iter::once(english_prompt[0]).chain(enc.get_ids().iter().copied()).collect()
                };
                self.lang_prompts.push(prompt);
            }
        }
        self.english_tokens = vec![tok("<|en|>")?, transcribe];
        MANY.store(true, std::sync::atomic::Ordering::Relaxed);
        self.hear_in(lang);
        Ok(())
    }

    /// The next sentence is heard in `lang` (the multilingual model).
    fn hear_in(&mut self, lang: &'static crate::lang::Language) {
        let Some(i) = crate::lang::LANGUAGES.iter().position(|l| std::ptr::eq(*l, lang)) else { return };
        if let (Some(&id), Some(prompt)) = (self.lang_ids.get(i), self.lang_prompts.get(i)) {
            self.lang_tokens = vec![id, self.english_tokens[1]];
            self.prompt = prompt.clone();
        }
        self.last_language = lang;
    }

    /// Whether this model hears more than English (the multilingual one).
    /// See [`hears_many`] for the one Pano listens with.
    pub fn multilingual(&self) -> bool {
        !self.lang_ids.is_empty()
    }

    /// How likely each of Pano's languages is for the audio just encoded, as Whisper judges it at
    /// the start of the transcript with nothing before it (its own language detection, limited to
    /// Pano's languages): `lang::LANGUAGES` order, adding up to 1. One decoder step of one token
    /// on the encoding the transcript uses anyway.
    fn detect(&mut self) -> Result<Vec<f32>> {
        let scores = self.model.step(&[self.sot], 0, 1)?;
        Ok(among(&scores[0], &self.lang_ids))
    }

    /// Hears `pcm` on the full or the trimmed window and returns only how likely each of Pano's
    /// languages is (lang/calibration.rs).
    #[cfg(test)]
    pub fn languages_on(&mut self, pcm: &[f32], full_window: bool) -> Result<Vec<f32>> {
        let n_mels = self.config.num_mel_bins;
        let mel = log_mel(pcm, &self.filters, n_mels);
        let frames = mel.len() / n_mels;
        let full = m::N_FRAMES.min(frames);
        let speech = pcm.len() / m::HOP_LENGTH;
        let trimmed = ((speech + TAIL_FRAMES).div_ceil(2) * 2).clamp(MIN_FRAMES, m::N_FRAMES).min(frames);
        self.model.encode(&mel, frames, if full_window { full } else { trimmed })?;
        self.detect()
    }

    /// How likely the last transcribed audio had no speech in it (0 to 1), as Whisper judges it.
    /// A tap on the mic or a thud can still come out as words (often the start of [`PROMPT`]).
    pub fn no_speech_prob(&self) -> f32 {
        self.last_no_speech
    }

    /// Transcribe mono 16 kHz audio (at most ~15 s).
    ///
    /// Fast path: encode only the spoken audio plus a short silent tail instead of Whisper's full
    /// 30 s window (pcm_to_mel pads with at least 30 s of silence); a 2 s command encodes several
    /// times faster. But Whisper was trained on full windows, and on a trimmed one it sometimes
    /// repeats what was said ("Make him prettier. Make him prettier. …" for one "make him
    /// prettier"). So the moment the text starts repeating itself, the trimmed attempt is dropped
    /// and the audio is transcribed again on the full window, which is trusted: if it still hears
    /// the phrase twice, it was said twice.
    pub fn transcribe(&mut self, pcm: &[f32]) -> Result<String> {
        let n_mels = self.config.num_mel_bins;
        let t0 = std::time::Instant::now();
        let mel = if std::env::var_os("PANORAM_CANDLE_MEL").is_some() {
            audio::pcm_to_mel(&self.config, pcm, &self.filters)
        } else {
            log_mel(pcm, &self.filters, n_mels)
        };
        if std::env::var_os("PANORAM_SPEECH_PROFILE").is_some() {
            eprintln!("mel of {} samples: {:.2} ms", pcm.len(), t0.elapsed().as_secs_f64() * 1000.0);
        }
        let frames = mel.len() / n_mels;
        let full = m::N_FRAMES.min(frames);
        let speech = pcm.len() / m::HOP_LENGTH;
        let env = |k: &str, d: usize| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
        let (tail, min) = (env("PANORAM_SPEECH_TAIL", TAIL_FRAMES), env("PANORAM_SPEECH_MIN", MIN_FRAMES));
        let trimmed = ((speech + tail).div_ceil(2) * 2).clamp(min, m::N_FRAMES).min(frames);
        let force_full = std::env::var_os("PANORAM_FULL_WINDOW").is_some();
        let force_trim = std::env::var_os("PANORAM_TRIMMED_WINDOW").is_some();

        self.last_full = false;
        if (self.use_full || force_full) && !force_trim || trimmed >= full {
            let started = std::time::Instant::now();
            let tokens = self.decode(pcm, &mel, frames, full, true)?.unwrap_or_default();
            self.note_full_window(started.elapsed().as_secs_f32() * 1000.0);
            return self.text(&tokens);
        }
        let tokens = match self.decode(pcm, &mel, frames, trimmed, false)? {
            // A sentence said twice on the trimmed window, though it was said once: the short
            // window's mistake, so it's heard again on the full one.
            Some(t) if !self.text(&t)?.is_empty() && has_doubled_sentence(&self.text(&t)?) => None,
            t => t,
        };
        let tokens = match tokens {
            Some(t) => t,
            // Repeating itself on the trimmed window: full window.
            None => {
                self.last_full = true;
                self.decode(pcm, &mel, frames, full, true)?.unwrap_or_default()
            }
        };
        self.text(&tokens)
    }

    /// [`Stt::transcribe`] in `lang`, with no language detection, reading each token's score:
    /// returns the text and its clarity, Whisper's average log-probability per token, end
    /// included (higher is clearer; 0 is certain). For hearing a sentence again in the language
    /// detection found next likeliest (ears.rs), and keeping the clearer. The detection already
    /// made ([`Stt::last_languages`]) stays as it was.
    pub fn transcribe_in(&mut self, pcm: &[f32], lang: &'static crate::lang::Language) -> Result<(String, f32)> {
        let detected = std::mem::take(&mut self.last_languages);
        self.force = Some(lang);
        self.scoring = true;
        self.last_clarity = f32::NEG_INFINITY;
        let text = self.transcribe(pcm);
        self.force = None;
        self.scoring = false;
        self.last_languages = detected;
        Ok((text?, self.last_clarity))
    }

    /// [`Stt::transcribe`] with no "previous text": what the sound is heard as without being
    /// nudged towards [`PROMPT`]'s words. A tap on the mic comes out as the start of the prompt
    /// ("Open Chrome.", "Click.") with a high "no speech" rating; so does a real "Open Chrome"
    /// said quickly. Heard again without the prompt, the tap is rated as no speech and the
    /// words aren't (ears.rs).
    pub fn transcribe_plain(&mut self, pcm: &[f32]) -> Result<String> {
        self.plain = true;
        let r = self.transcribe(pcm);
        self.plain = false;
        r
    }

    /// The decoder's "previous text": the current step's hint, or PROMPT, then the names this
    /// computer has learned it mishears (heard_fixes.rs).
    fn prompt_tokens(&mut self) -> Vec<u32> {
        if self.prompt.is_empty() || self.plain {
            return Vec::new();
        }
        let learned = format!("{}{}", crate::heard_fixes::hint_words(), crate::name::hint_word());
        // In another language (the multilingual model), an English hint only for the steps agreed
        // to in English; otherwise the language's own prompt.
        let other = !self.lang_tokens.is_empty() && self.last_language.code != "en";
        let hint = match current_hint() {
            Some((_, false)) if other => return self.prompt.clone(),
            Some((h, _)) => format!(" {}{learned}", h.trim()),
            None if learned.is_empty() || other => return self.prompt.clone(),
            None => format!("{PROMPT}{learned}"),
        };
        if self.hinted.as_ref().is_none_or(|(h, _)| *h != hint) {
            let ids = match self.tokenizer.encode(hint.as_str(), false) {
                Ok(enc) => std::iter::once(self.prompt[0]).chain(enc.get_ids().iter().copied()).collect(),
                Err(_) => self.prompt.clone(),
            };
            self.hinted = Some((hint, ids));
        }
        self.hinted.as_ref().map(|(_, t)| t.clone()).unwrap_or_default()
    }

    fn text(&self, tokens: &[u32]) -> Result<String> {
        let text = self.tokenizer.decode(tokens, true).map_err(|e| anyhow!("decode: {e}"))?;
        Ok(text.trim().to_string())
    }

    /// Times the full window here; once it averages too slow, the trimmed window is used.
    fn note_full_window(&mut self, ms: f32) {
        if std::env::var_os("PANORAM_SPEECH_PROFILE").is_some() {
            eprintln!("full window: {ms:.1} ms (average {:.1}, run {})", self.full_ms, self.full_runs + 1);
        }
        self.full_runs += 1;
        self.full_ms = if self.full_runs == 1 { ms } else { self.full_ms * 0.7 + ms * 0.3 };
        // The first one includes warming up; judge after three.
        if self.use_full && self.full_runs >= 3 && self.full_ms > FULL_WINDOW_MAX_MS {
            self.use_full = false;
            crate::logs::append(
                "speech",
                &format!("the full speech window takes {:.0} ms here, so the shorter one is used", self.full_ms),
            );
        }
    }

    /// A handle to poke while someone is speaking: keeps the graphics card awake so the
    /// transcription afterwards runs at full speed. None when speech runs on the processor.
    pub fn awake(&mut self) -> Option<crate::neural::awake::Awake> {
        self.model.awake()
    }

    /// Which network runs the model, and where.
    pub fn describe(&self) -> String {
        format!("{:?} on {}", self.runner, self.model.place())
    }

    /// The encoder's output for the last window transcribed (for comparisons).
    pub fn features(&mut self) -> Result<Vec<f32>> {
        self.model.features()
    }

    /// Greedy decoding of one encoder window (the first `window` of the mel's `stride` columns).
    /// Returns the text tokens, or None when `trusted` is false and the text started repeating
    /// itself (the caller retries on the full window). On a trusted window a runaway loop is cut
    /// back to its first copy, so it can never run on to the token limit.
    fn decode(&mut self, pcm: &[f32], mel: &[f32], stride: usize, window: usize, trusted: bool) -> Result<Option<Vec<u32>>> {
        self.model.encode(mel, stride, window)?;
        // The multilingual model: the language. English for the steps agreed to in English;
        // otherwise, once Pano follows the speaker's language, the one this sentence was said in
        // when Whisper is sure enough, else the conversation's (lang/mod.rs `hear_in`).
        let english = matches!(current_hint(), Some((_, true))) && !self.english_tokens.is_empty();
        if self.force.is_none() {
            self.last_languages.clear();
        }
        if self.multilingual() && !english {
            let to = if let Some(lang) = self.force {
                lang
            } else if crate::lang::following() {
                self.last_languages = self.detect()?;
                crate::lang::hear_in(&self.last_languages, &|| crate::ears::voiced_ms(pcm))
            } else {
                crate::lang::current()
            };
            self.hear_in(to);
        }
        // A short "previous text" of typical commands nudges the decoder towards command words.
        let mut tokens: Vec<u32> = self.prompt_tokens();
        let lang: Vec<u32> = if english { self.english_tokens.clone() } else { self.lang_tokens.clone() };
        let start = tokens.len() + 2 + lang.len();
        let sot_at = tokens.len();
        tokens.push(self.sot);
        tokens.extend(&lang);
        tokens.push(self.no_timestamps);
        let limit = MAX_TOKENS.min(self.config.max_target_positions.saturating_sub(4 + lang.len()));
        // Scoring: each chosen token's log-probability, for its average (Stt::clarity).
        let (mut logprob, mut scored) = (0.0f32, 0usize);
        for i in 0..limit {
            let next = if i == 0 && lang.is_empty() {
                let scores = self.model.step(&tokens, 0, 2)?;
                // At the start-of-transcript position Whisper also predicts "no speech here".
                self.last_no_speech = match self.no_speech {
                    Some(ns) => softmax_at(&scores[0], ns as usize),
                    None => 0.0,
                };
                self.last_first_scores = scores[1].clone();
                best_token(&scores[1], &self.suppress)
            } else if i == 0 {
                // The same, with the language between: the start of the transcript first (its
                // "no speech here"), then the rest from there.
                let at_sot = self.model.step(&tokens[..=sot_at], 0, 1)?;
                self.last_no_speech = match self.no_speech {
                    Some(ns) => softmax_at(&at_sot[0], ns as usize),
                    None => 0.0,
                };
                let scores = self.model.step(&tokens, sot_at + 1, 1)?;
                self.last_first_scores = scores[0].clone();
                best_token(&scores[0], &self.suppress)
            } else if self.scoring {
                let scores = self.model.step(&tokens, tokens.len() - 1, 1)?.remove(0);
                let t = best_token(&scores, &self.suppress);
                logprob += log_softmax_at(&scores, &self.suppress, t as usize);
                scored += 1;
                t
            } else {
                self.model.next(&tokens, tokens.len() - 1, &self.suppress)?
            };
            if self.scoring && i == 0 {
                logprob += log_softmax_at(&self.last_first_scores, &self.suppress, next as usize);
                scored += 1;
            }
            if next == self.eot {
                break;
            }
            tokens.push(next);
            let text = &tokens[start..];
            if !trusted {
                if let Some(n) = repeats(text, 2) {
                    // What it had heard before repeating itself (for comparisons).
                    let copies = if n <= 2 { 4 } else { 2 };
                    self.last_cut = text[..text.len() - (copies - 1) * n].to_vec();
                    return Ok(None);
                }
            }
            if let Some(n) = repeats(text, 3) {
                // A loop even on the full window: keep the first copy only.
                let copies = if n <= 2 { 4 } else { 3 };
                tokens.truncate(tokens.len() - (copies - 1) * n);
                break;
            }
        }
        if self.scoring && scored > 0 {
            self.last_clarity = logprob / scored as f32;
        }
        Ok(Some(tokens[start..].to_vec()))
    }
}

/// The speech model Pano listens with is the multilingual one (for Pano's facts, about.rs).
static MANY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn hears_many() -> bool {
    MANY.load(std::sync::atomic::Ordering::Relaxed)
}

/// Softmax over only the entries `ids` of `v`, in that order.
fn among(v: &[f32], ids: &[u32]) -> Vec<f32> {
    let picked: Vec<f32> = ids.iter().map(|&id| v[id as usize]).collect();
    let top = picked.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let e: Vec<f32> = picked.iter().map(|x| (x - top).exp()).collect();
    let sum: f32 = e.iter().sum();
    e.into_iter().map(|x| x / sum).collect()
}

/// The probability softmax gives entry `i`.
/// The log of the softmax of `v` plus `suppress` (0 or minus infinity per entry) at `i`.
fn log_softmax_at(v: &[f32], suppress: &[f32], i: usize) -> f32 {
    let shown = |k: usize| v[k] + suppress.get(k).copied().unwrap_or(0.0);
    let top = (0..v.len()).map(shown).fold(f32::NEG_INFINITY, f32::max);
    let sum: f32 = (0..v.len()).map(|k| (shown(k) - top).exp()).sum();
    shown(i) - top - sum.ln()
}

fn softmax_at(v: &[f32], i: usize) -> f32 {
    let top = v.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let sum: f32 = v.iter().map(|x| (x - top).exp()).sum();
    (v[i] - top).exp() / sum
}

/// If the text ends with a block of tokens repeated back to back `reps` times, the block's
/// length. Blocks of one or two tokens ("the the") need at least 4 repeats, since short words
/// legitimately double up ("very very", "no no").
fn repeats(t: &[u32], reps: usize) -> Option<usize> {
    (1..=24).find(|&n| {
        let reps = if n <= 2 { reps.max(4) } else { reps };
        t.len() >= n * reps && {
            let tail = &t[t.len() - n..];
            (2..=reps).all(|k| &t[t.len() - k * n..t.len() - (k - 1) * n] == tail)
        }
    })
}

/// Lower-case words without punctuation ("I'll" stays one word), with numbers in one form, as
/// standard speech scoring does: "thirty percent", "30%" and "30 percent" all become "30 percent",
/// "fifty dollars" and "$50" both "50 dollars". Writing a number as digits isn't a mistake.
fn norm_words(s: &str) -> Vec<String> {
    let s = s.to_lowercase().replace('%', " percent ");
    let mut out: Vec<String> = vec![];
    let mut dollars = false;
    for w in s.split(|c: char| c.is_whitespace() || (c.is_ascii_punctuation() && !matches!(c, '\'' | '$'))) {
        let w = w.trim_matches('\'');
        if w.is_empty() {
            continue;
        }
        let w = match w.strip_prefix('$') {
            Some(rest) => {
                dollars = true;
                rest
            }
            None => w,
        };
        if w.is_empty() {
            continue;
        }
        const ONES: [&str; 20] = [
            "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve",
            "thirteen", "fourteen", "fifteen", "sixteen", "seventeen", "eighteen", "nineteen",
        ];
        const TENS: [&str; 8] = ["twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety"];
        let number = if let Some(i) = ONES.iter().position(|x| *x == w) {
            Some(i as u32)
        } else {
            TENS.iter().position(|x| *x == w).map(|i| (i as u32 + 2) * 10)
        };
        match number {
            // "thirty five": add the ones onto the tens just written.
            Some(n) if n < 10 => match out.last().and_then(|l| l.parse::<u32>().ok()) {
                Some(t) if t >= 20 && t % 10 == 0 && t < 100 => *out.last_mut().unwrap() = (t + n).to_string(),
                _ => out.push(n.to_string()),
            },
            Some(n) => out.push(n.to_string()),
            None => out.push(w.to_string()),
        }
        if dollars && w.chars().all(|c| c.is_ascii_digit()) {
            out.push("dollars".into());
            dollars = false;
        }
    }
    out
}

/// Word-level edit distance (substitutions, insertions and deletions).
/// Words said, and word errors in what was heard (calibration).
#[cfg(test)]
pub fn word_errors(said: &str, heard: &str) -> (usize, usize) {
    let r = norm_words(said);
    (r.len(), edit_distance(&r, &norm_words(heard)))
}

fn edit_distance(a: &[String], b: &[String]) -> usize {
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut cur = vec![i + 1; b.len() + 1];
        for (j, y) in b.iter().enumerate() {
            cur[j + 1] = (prev[j] + usize::from(x != y)).min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        prev = cur;
    }
    prev[b.len()]
}

/// 16 kHz mono 16-bit PCM.
pub(crate) fn write_wav(path: &Path, pcm: &[f32]) -> Result<()> {
    std::fs::write(path, crate::wav::mono16(16_000, pcm))?;
    Ok(())
}

/// 16-bit mono WAV samples as numbers from -1 to 1 (the test clips are 16 kHz).
pub fn read_wav(path: &Path) -> Result<Vec<f32>> {
    let b = std::fs::read(path)?;
    match crate::wav::parse(&b) {
        Ok(w) => Ok(w.samples()),
        Err(_) => bail!("{}: no audio", path.display()),
    }
}

/// Panoram --speech-compare <folder of .wav clips>: transcribes every clip (clean, with noise,
/// and quiet) with candle and with Panoram's engine, and reports where they differ and how fast
/// each is. The gate for moving speech onto the engine: identical transcripts.
pub fn compare(clips: &str) -> Result<String> {
    use std::fmt::Write as _;
    use std::time::Instant;
    let dir = hearing_dir();
    let mut c = Stt::load_with(&dir, Runner::Candle)?;
    let mut e = Stt::load_with(&dir, if std::env::var("PANORAM_SPEECH").as_deref() == Ok("engine-cpu") { Runner::EngineCpu } else { Runner::Engine })?;
    let _ = c.set_language(crate::lang::default());
    let _ = e.set_language(crate::lang::default());
    let mut names: Vec<std::path::PathBuf> = std::fs::read_dir(clips)?
        .filter_map(|d| d.ok().map(|d| d.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "wav"))
        .collect();
    names.sort();
    let mut set: Vec<(String, Vec<f32>)> = vec![];
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut noise = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 40) as f32 / (1u64 << 24) as f32 * 2.0 - 1.0
    };
    // PANORAM_SPEECH_PLAIN: the folder's clips as they are (one written by PANORAM_SPEECH_DUMP),
    // for comparing with other programs on the same files.
    let plain = std::env::var_os("PANORAM_SPEECH_PLAIN").is_some();
    for p in names.iter().filter(|_| plain) {
        let name = p.file_stem().unwrap_or_default().to_string_lossy().replace('_', " ");
        set.push((name, read_wav(p)?));
    }
    for p in names.iter().filter(|_| !plain) {
        let pcm = read_wav(p)?;
        let name = p.file_stem().unwrap_or_default().to_string_lossy().to_string();
        let rms = (pcm.iter().map(|x| x * x).sum::<f32>() / pcm.len().max(1) as f32).sqrt();
        let noisy: Vec<f32> = pcm.iter().map(|x| x + rms * 0.3 * noise()).collect();
        let quiet: Vec<f32> = pcm.iter().map(|x| x * 0.08).collect();
        set.push((format!("{name} clean"), pcm));
        set.push((format!("{name} noisy"), noisy));
        set.push((format!("{name} quiet"), quiet));
    }
    if !plain {
        set.push(("silence".into(), vec![0.0; 32000]));
        set.push(("noise".into(), (0..32000).map(|_| 0.02 * noise()).collect()));
    }
    // PANORAM_SPEECH_DUMP=<folder>: write the set as 16 kHz 16-bit WAVs (and phrases.txt) for
    // other programs, then stop.
    if let Some(to) = std::env::var_os("PANORAM_SPEECH_DUMP") {
        let to = Path::new(&to);
        std::fs::create_dir_all(to)?;
        for (name, pcm) in &set {
            write_wav(&to.join(format!("{}.wav", name.replace(' ', "_"))), pcm)?;
        }
        let _ = std::fs::copy(Path::new(clips).join("phrases.txt"), to.join("phrases.txt"));
        return Ok(format!("wrote {} clips to {}", set.len(), to.display()));
    }
    // The sentences actually spoken (phrases.txt: clip name, tab, sentence), for word errors.
    let truth: std::collections::HashMap<String, String> = std::fs::read_to_string(Path::new(clips).join("phrases.txt"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once('\t').map(|(a, b)| (a.trim().to_string(), b.trim().to_string())))
        .collect();
    // PANORAM_SPEECH_SOLO=<ms>: time the engine alone, clips back to back, then again with <ms>
    // of idle before each clip (speech in real use comes after quiet, and an idle card slows its
    // clock). No candle in between.
    if let Some(idle) = std::env::var("PANORAM_SPEECH_SOLO").ok().and_then(|v| v.parse::<u64>().ok()) {
        e.transcribe(&set[0].1)?;
        let awake = e.awake();
        let mut out = String::new();
        // PANORAM_SPEECH_WARM=<ms>: after the idle, warm the card for <ms> (as while someone
        // speaks), poked every PANORAM_SPEECH_PULSE ms (30).
        let warm = std::env::var("PANORAM_SPEECH_WARM").ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        let pulse = std::env::var("PANORAM_SPEECH_PULSE").ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(30);
        for (label, pause) in [("back to back", 0), ("after idle", idle)] {
            let mut total = 0f64;
            for (_, pcm) in &set {
                if pause > 0 {
                    std::thread::sleep(std::time::Duration::from_millis(pause));
                    let t = Instant::now();
                    let cpu_only = std::env::var_os("PANORAM_SPEECH_WARM_CPU").is_some();
                    while t.elapsed().as_millis() < warm as u128 {
                        if cpu_only {
                            // Keep only the processor busy (no card work), to tell the two apart.
                            std::hint::black_box((0..10_000u64).sum::<u64>());
                            continue;
                        }
                        // Poked once a listening frame (30 ms), as the listener does.
                        if let Some(a) = &awake {
                            a.poke();
                        }
                        std::thread::sleep(std::time::Duration::from_millis(pulse));
                    }
                }
                let t = Instant::now();
                e.transcribe(pcm)?;
                total += t.elapsed().as_secs_f64();
            }
            let _ = writeln!(out, "{label} ({pause} ms idle, then {} ms warm-up): {:.1} ms a clip", if pause > 0 { warm } else { 0 }, total * 1000.0 / set.len() as f64);
        }
        return Ok(out);
    }
    let (mut words, mut err_c, mut err_e) = (0usize, 0usize, 0usize);
    // Warm both up once.
    c.transcribe(&set[0].1)?;
    e.transcribe(&set[0].1)?;
    let mut out = format!("{} against {}\n", e.describe(), c.describe());
    let (mut same, mut tc, mut te) = (0usize, 0f64, 0f64);
    let (mut worst_ns, mut worst_scores, mut worst_feat) = (0f32, 0f32, 0f32);
    for (name, pcm) in &set {
        let t = Instant::now();
        let a = c.transcribe(pcm)?;
        tc += t.elapsed().as_secs_f64();
        let t = Instant::now();
        let b = e.transcribe(pcm)?;
        te += t.elapsed().as_secs_f64();
        if std::env::var_os("PANORAM_SPEECH_RETRIES").is_some() && e.last_full {
            let cut = e.tokenizer.decode(&e.last_cut, true).unwrap_or_default();
            let cut = cut.trim();
            eprintln!("full-window retry: {}: {name}: full {b:?} / cut {cut:?}", if cut == b { "same" } else { "DIFFERENT" });
        }
        let ns = (c.no_speech_prob() - e.no_speech_prob()).abs();
        worst_ns = worst_ns.max(ns);
        let scale = c.last_first_scores.iter().fold(0f32, |m, x| m.max(x.abs())).max(1e-6);
        let sd = crate::neural::max_diff(&c.last_first_scores, &e.last_first_scores) / scale;
        worst_scores = worst_scores.max(sd);
        let (fa, fb) = (c.features()?, e.features()?);
        if fa.len() == fb.len() {
            let fs = fa.iter().fold(0f32, |m, x| m.max(x.abs())).max(1e-6);
            worst_feat = worst_feat.max(crate::neural::max_diff(&fa, &fb) / fs);
        }
        if let Some(t) = name.split(' ').next().and_then(|id| truth.get(id)) {
            let r = norm_words(t);
            words += r.len();
            err_c += edit_distance(&r, &norm_words(&a));
            let d = edit_distance(&r, &norm_words(&b));
            err_e += d;
            // PANORAM_SPEECH_ERRORS: list every clip the engine got wrong.
            if d > 0 && std::env::var_os("PANORAM_SPEECH_ERRORS").is_some() {
                eprintln!("{d} wrong: {name}: said {t:?}, heard {b:?}");
            }
        }
        if a == b {
            same += 1;
        } else {
            let _ = writeln!(out, "DIFFERENT {name}:\n  candle: {a:?}\n  engine: {b:?}");
        }
        if std::env::var_os("PANORAM_SPEECH_SHOW").is_some() {
            let _ = writeln!(out, "{name}: {a:?} (no speech {:.3} / {:.3})", c.no_speech_prob(), e.no_speech_prob());
        }
    }
    let n = set.len();
    let _ = writeln!(out, "{same} of {n} transcripts identical");
    let _ = writeln!(out, "largest differences: encoder output {worst_feat:.2e}, first scores {worst_scores:.2e} (of the largest score), no-speech probability {worst_ns:.2e}");
    if words > 0 {
        let _ = writeln!(
            out,
            "word errors against what was said: candle {err_c} ({:.2}%), engine {err_e} ({:.2}%) of {words} words",
            err_c as f64 * 100.0 / words as f64,
            err_e as f64 * 100.0 / words as f64
        );
    }
    let _ = writeln!(out, "average time per clip: candle {:.1} ms, engine {:.1} ms", tc * 1000.0 / n as f64, te * 1000.0 / n as f64);
    Ok(out)
}

#[cfg(test)]
mod tests {
    /// What taps on the mic came out as in the owner's logs, and words that aren't the prompt's.
    #[test]
    fn knows_the_prompts_words() {
        for t in ["Open Chrome.", "Click.", "Click the search bar.", "Scroll down", "Stop."] {
            assert!(super::from_prompt(t), "{t}");
        }
        for t in ["Open Spotify.", "I'm not sure.", "Thanks for watching.", "Click the button.", ""] {
            assert!(!super::from_prompt(t), "{t}");
        }
        // What background noise came out as on Dec 22, 2026.
        assert!(super::from_prompt("Click the search bar, type YouTube and press Enter."));
    }

    /// Long copies of the prompt are checked again; short commands and other words aren't.
    #[test]
    fn knows_copies_of_the_prompt() {
        for t in [
            "Click the search bar, type YouTube and press Enter.",
            "Click the search bar.",
            "Type YouTube and press Enter.",
        ] {
            assert!(super::repeats_prompt(t), "{t}");
        }
        for t in [
            "Stop.",
            "Open Chrome.",
            "Close this tab.",
            "Click the search bar and type cats.",
            "Type YouTube music and press Enter.",
            "",
        ] {
            assert!(!super::repeats_prompt(t), "{t}");
        }
    }

    #[test]
    fn finds_a_doubled_sentence() {
        let d = super::has_doubled_sentence;
        assert!(d("Skip. Skip."));
        assert!(d("Done. Done."));
        assert!(d("Jordan. jordan"));
        assert!(!d("Open Chrome. Then open Spotify."));
        assert!(!d("No, no, no."));
        assert!(!d("Stop learning from me."));
    }

    #[test]
    fn numbers_score_the_same_as_words_or_digits() {
        let n = |x: &str| super::norm_words(x).join(" ");
        assert_eq!(n("Turn the volume down to thirty percent."), n("Turn the volume down to 30%."));
        assert_eq!(n("under fifty dollars"), n("under $50."));
        assert_eq!(n("I'll be there at five."), "i'll be there at 5");
        assert_eq!(n("thirty five apples"), "35 apples");
        assert_ne!(n("Pause."), n("Pass."));
    }

    use super::repeats;

    /// A first start: the model comes from Projord's half-precision copy (only that file, 145 MB),
    /// and transcribes a spoken clip like the full model. Network and graphics card:
    /// `cargo test -- --ignored speech_first_start`; set PANORAM_TEST_CLIP to a 16 kHz WAV.
    #[test]
    #[ignore]
    fn speech_first_start_from_projords_copy() {
        let ui = crate::ui_state::UiHandle::new(eframe::egui::Context::default());
        let dir = std::env::temp_dir().join(format!("panoram-first-start-{}", std::process::id()));
        super::ensure_model(&dir, &ui).unwrap();
        assert!(super::files(&dir).iter().all(crate::fetch::is_checked), "Projord's copy not downloaded");
        assert!(!dir.join("model.safetensors").exists(), "the 32-bit file was downloaded too");
        assert!(!dir.join(super::HALF_FILE).exists(), "the half-precision file was downloaded too");
        let size = std::fs::metadata(dir.join(super::QUANT_FILE)).unwrap().len();
        assert!(size < 100_000_000, "{size} bytes");
        if let Ok(clip) = std::env::var("PANORAM_TEST_CLIP") {
            let mut stt = super::Stt::load(&dir).unwrap();
            stt.set_language(crate::lang::LANGUAGES[0]).unwrap();
            let text = stt.transcribe(&super::read_wav(std::path::Path::new(&clip)).unwrap()).unwrap();
            println!("{} heard: {text:?}", stt.describe());
            assert!(text.to_lowercase().contains("chrome"), "{text:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The spectrogram matches candle's, on silence, short and long sounds, and lengths on and
    /// off the frame grid: bit for bit on Windows, and within 0.000001 elsewhere, where the
    /// compiler may add the same numbers in another order (Linux differed by 0.0000001, December
    /// 22, 2026).
    #[test]
    fn spectrogram_matches_candle_exactly() {
        let filters = super::mel_filters(80, 400, 16000);
        let cfg: super::Config = serde_json::from_str(
            r#"{"num_mel_bins":80,"max_source_positions":1500,"d_model":512,"encoder_attention_heads":8,"encoder_layers":6,"vocab_size":51864,"max_target_positions":448,"decoder_attention_heads":8,"decoder_layers":6}"#,
        )
        .unwrap();
        for (len, seed) in [(0usize, 1u64), (1, 2), (159, 3), (400, 4), (16000, 5), (25_761, 6), (241_000, 7)] {
            let pcm: Vec<f32> = crate::neural::sample(len, seed, -0.5, 0.5).iter().enumerate().map(|(i, x)| x * (i as f32 * 0.001).sin()).collect();
            let a = super::audio::pcm_to_mel(&cfg, &pcm, &filters);
            let b = super::log_mel(&pcm, &filters, 80);
            assert_eq!(a.len(), b.len(), "length for {len} samples");
            let diff = crate::neural::max_diff(&a, &b);
            assert!(diff <= 1e-6, "{len} samples: largest difference {diff}");
            if cfg!(windows) {
                assert!(a.iter().zip(&b).all(|(x, y)| x.to_bits() == y.to_bits()), "{len} samples: largest difference {diff}");
            }
        }
    }

    #[test]
    fn spots_repetition() {
        // "Make him prettier." as 5 tokens, twice, then three times.
        let once = [1, 2, 3, 4, 5];
        let twice: Vec<u32> = once.iter().chain(once.iter()).copied().collect();
        assert_eq!(repeats(&once, 2), None);
        assert_eq!(repeats(&twice, 2), Some(5));
        assert_eq!(repeats(&twice, 3), None);
        let thrice: Vec<u32> = twice.iter().chain(once.iter()).copied().collect();
        assert_eq!(repeats(&thrice, 3), Some(5));
        // "very very" is fine; "the the the the" is a loop.
        assert_eq!(repeats(&[7, 9, 9], 2), None);
        assert_eq!(repeats(&[9, 9, 9, 9], 2), Some(1));
    }
}

/// The cosines and sines one size of candle's Fourier transform uses, computed with the same
/// expressions so every number matches.
struct Trig {
    /// For the radix-2 levels: (cos, -sin) of 2 pi k / n.
    twiddle: Vec<(f32, f32)>,
    /// For the odd-sized transform at the bottom: cos and sin of 2 pi k j / n, [k][j].
    dft: Vec<(f32, f32)>,
}

/// Whisper's log-mel spectrogram, number for number what candle's `pcm_to_mel` gives (its
/// arithmetic in the same order), but with the sines and cosines worked out once, the frames
/// that are only padding filled with their known value, and the frames split across threads.
pub fn log_mel(samples: &[f32], filters: &[f32], n_mel: usize) -> Vec<f32> {
    use rayon::prelude::*;
    const FFT: usize = 400;
    const STEP: usize = 160;
    let two_pi = std::f32::consts::PI + std::f32::consts::PI;
    let hann: Vec<f32> = (0..FFT).map(|i| 0.5 * (1.0 - ((two_pi * i as f32) / FFT as f32).cos())).collect();
    let pad = 100 * m::CHUNK_LENGTH / 2;
    let n_len = samples.len() / STEP;
    let n_len = if !n_len.is_multiple_of(pad) { (n_len / pad + 1) * pad } else { n_len };
    let n_len = n_len + pad;
    let n_freq = 1 + FFT / 2;

    let mut trig: std::collections::HashMap<usize, Trig> = std::collections::HashMap::new();
    let mut n = FFT;
    while n % 2 == 0 {
        let nt = n as f32;
        let twiddle = (0..n / 2).map(|k| {
            let theta = two_pi * k as f32 / nt;
            (theta.cos(), -theta.sin())
        });
        trig.insert(n, Trig { twiddle: twiddle.collect(), dft: vec![] });
        n /= 2;
    }
    let odd = n;
    let nt = odd as f32;
    let dft = (0..odd)
        .flat_map(|k| (0..odd).map(move |j| (k, j)))
        .map(|(k, j)| {
            let angle = two_pi * k as f32 * j as f32 / nt;
            (angle.cos(), angle.sin())
        })
        .collect();
    trig.insert(odd, Trig { twiddle: vec![], dft });

    // Each filter's span of non-zero weights, widened to candle's groups of four.
    let spans: Vec<(usize, usize)> = (0..n_mel)
        .map(|j| {
            let row = &filters[j * n_freq..(j + 1) * n_freq];
            let first = row.iter().position(|&w| w != 0.0).unwrap_or(n_freq);
            let last = row.iter().rposition(|&w| w != 0.0).map_or(0, |l| l + 1);
            (first, last)
        })
        .collect();
    let silent = f32::max(0.0, 1e-10).log10();
    let busy = samples.len().div_ceil(STEP).min(n_len);
    let frames: Vec<Vec<f32>> = (0..busy)
        .into_par_iter()
        .map(|i| {
            let offset = i * STEP;
            let mut x = [0f32; FFT];
            for j in 0..FFT.min(samples.len() - offset) {
                x[j] = hann[j] * samples[offset + j];
            }
            let mut f = fft(&x, &trig);
            for j in 0..FFT {
                f[j] = f[2 * j] * f[2 * j] + f[2 * j + 1] * f[2 * j + 1];
            }
            for j in 1..FFT / 2 {
                let v = f[FFT - j];
                f[j] += v;
            }
            spans
                .iter()
                .enumerate()
                .map(|(j, &(first, last))| {
                    let w = &filters[j * n_freq..];
                    let mut sum = 0f32;
                    let mut k = first / 4 * 4;
                    let unrolled = n_freq.saturating_sub(3);
                    while k < unrolled && k < last {
                        sum += f[k] * w[k] + f[k + 1] * w[k + 1] + f[k + 2] * w[k + 2] + f[k + 3] * w[k + 3];
                        k += 4;
                    }
                    let mut k = k.max(unrolled);
                    while k < n_freq {
                        sum += f[k] * w[k];
                        k += 1;
                    }
                    f32::max(sum, 1e-10).log10()
                })
                .collect()
        })
        .collect();
    let mut mel = vec![silent; n_len * n_mel];
    for (i, col) in frames.iter().enumerate() {
        for (j, v) in col.iter().enumerate() {
            mel[j * n_len + i] = *v;
        }
    }
    let mmax = mel.iter().copied().max_by(|u, v| u.partial_cmp(v).unwrap_or(std::cmp::Ordering::Greater)).unwrap_or(0.0) - 8.0;
    for v in mel.iter_mut() {
        *v = f32::max(*v, mmax) / 4.0 + 1.0;
    }
    mel
}

/// candle's recursive Fourier transform (from whisper.cpp), with its sines and cosines looked up.
/// Returns interleaved real and imaginary parts.
fn fft(inp: &[f32], trig: &std::collections::HashMap<usize, Trig>) -> Vec<f32> {
    let n = inp.len();
    if n == 1 {
        return vec![inp[0], 0.0];
    }
    let t = &trig[&n];
    if n % 2 == 1 {
        let mut out = Vec::with_capacity(2 * n);
        for k in 0..n {
            let (mut re, mut im) = (0f32, 0f32);
            for (j, &x) in inp.iter().enumerate() {
                let (c, s) = t.dft[k * n + j];
                re += x * c;
                im -= x * s;
            }
            out.push(re);
            out.push(im);
        }
        return out;
    }
    let even: Vec<f32> = inp.iter().step_by(2).copied().collect();
    let odd: Vec<f32> = inp.iter().skip(1).step_by(2).copied().collect();
    let e = fft(&even, trig);
    let o = fft(&odd, trig);
    let mut out = vec![0f32; n * 2];
    for k in 0..n / 2 {
        let (re, im) = t.twiddle[k];
        let (re_odd, im_odd) = (o[2 * k], o[2 * k + 1]);
        out[2 * k] = e[2 * k] + re * re_odd - im * im_odd;
        out[2 * k + 1] = e[2 * k + 1] + re * im_odd + im * re_odd;
        out[2 * (k + n / 2)] = e[2 * k] - re * re_odd + im * im_odd;
        out[2 * (k + n / 2) + 1] = e[2 * k + 1] - re * im_odd - im * re_odd;
    }
    out
}

/// Slaney-style mel filterbank, identical to `librosa.filters.mel(sr, n_fft, n_mels)` which
/// Whisper was trained with. Row-major [n_mels][n_fft/2 + 1].
pub fn mel_filters(n_mels: usize, n_fft: usize, sr: usize) -> Vec<f32> {
    let n_freqs = n_fft / 2 + 1;
    let f_sp = 200.0 / 3.0;
    let min_log_hz = 1000.0;
    let min_log_mel = min_log_hz / f_sp;
    let logstep = (6.4f64).ln() / 27.0;
    let hz_to_mel = |f: f64| {
        if f < min_log_hz {
            f / f_sp
        } else {
            min_log_mel + (f / min_log_hz).ln() / logstep
        }
    };
    let mel_to_hz = |m: f64| {
        if m < min_log_mel {
            f_sp * m
        } else {
            min_log_hz * (logstep * (m - min_log_mel)).exp()
        }
    };
    let fmax = sr as f64 / 2.0;
    let fft_freqs: Vec<f64> = (0..n_freqs).map(|i| i as f64 * fmax / (n_freqs - 1) as f64).collect();
    let (mmin, mmax) = (hz_to_mel(0.0), hz_to_mel(fmax));
    let mel_f: Vec<f64> = (0..n_mels + 2)
        .map(|i| mel_to_hz(mmin + (mmax - mmin) * i as f64 / (n_mels + 1) as f64))
        .collect();

    let mut w = vec![0f32; n_mels * n_freqs];
    for i in 0..n_mels {
        let (lo, ce, hi) = (mel_f[i], mel_f[i + 1], mel_f[i + 2]);
        let enorm = 2.0 / (hi - lo);
        for (k, &f) in fft_freqs.iter().enumerate() {
            let lower = (f - lo) / (ce - lo);
            let upper = (hi - f) / (hi - ce);
            let v = lower.min(upper).max(0.0) * enorm;
            w[i * n_freqs + k] = v as f32;
        }
    }
    w
}

/// Whether a sentence comes twice in a row ("Skip. Skip."): on a short clip, the trimmed window
/// sometimes makes Whisper write what was said once twice. Short words said twice inside one
/// sentence ("no, no") don't count.
pub fn has_doubled_sentence(text: &str) -> bool {
    let key = |s: &str| s.trim().trim_end_matches(['.', '!', '?', ',']).to_lowercase();
    let mut last: Option<String> = None;
    let mut rest = text.trim();
    while !rest.is_empty() {
        let end = rest.find(['.', '!', '?']).map(|i| i + 1).unwrap_or(rest.len());
        let (sentence, after) = rest.split_at(end);
        let k = key(sentence);
        if !k.is_empty() && last.as_deref() == Some(k.as_str()) {
            return true;
        }
        last = Some(k);
        rest = after.trim_start();
    }
    false
}

/// Whether `text` is only words from the start of a sentence of [`PROMPT`] or the current hint
/// ("Open Chrome.", "Click.", "Click the search bar."): what a tap on the mic tends to come out as.
pub fn from_prompt(text: &str) -> bool {
    let words = |t: &str| -> Vec<String> {
        t.to_lowercase()
            .split(|c: char| !(c.is_alphanumeric() || c == '\''))
            .filter(|w| !w.is_empty())
            .map(str::to_string)
            .collect()
    };
    let said = words(text);
    if said.is_empty() {
        return false;
    }
    let hint = current_hint().map(|(h, _)| h).unwrap_or_default();
    // Whole sentences as well as their parts: noise also comes out as a whole sentence
    // ("Click the search bar, type YouTube and press Enter.").
    PROMPT
        .split('.')
        .chain(PROMPT.split(['.', ',']))
        .chain(hint.split(['.', ',']))
        .any(|sentence| {
            let w = words(sentence);
            w.len() >= said.len() && w[..said.len()] == said[..]
        })
}

/// Fewest words copied from [`PROMPT`] that are checked again even when Whisper rated them as
/// speech. Shorter commands ("Stop.", "Open Chrome.") skip the second listen and its delay.
const PROMPT_COPY_WORDS: usize = 4;

/// Whether `text` is [`PROMPT_COPY_WORDS`] or more words in a row from one sentence of
/// [`PROMPT`] and nothing else. Whisper sometimes repeats its prompt for noise even when it
/// rates the sound as speech: background noise rated 0.47 came out as "Click the search bar,
/// type YouTube and press Enter." and was carried out (Dec 22, 2026).
pub fn repeats_prompt(text: &str) -> bool {
    let words = |t: &str| -> Vec<String> {
        t.to_lowercase()
            .split(|c: char| !(c.is_alphanumeric() || c == '\''))
            .filter(|w| !w.is_empty())
            .map(str::to_string)
            .collect()
    };
    let said = words(text);
    said.len() >= PROMPT_COPY_WORDS
        && PROMPT.split('.').any(|sentence| words(sentence).windows(said.len()).any(|w| w == said))
}

/// Short polite words people really say to Pano ("thanks", "okay") that Whisper also invents
/// from noise: taken as words only when the sound was clearly a voice (ears.rs `said_plainly`).
pub fn is_polite_word(text: &str) -> bool {
    let t = text.trim().to_lowercase();
    let t = t.trim_matches(|c: char| !c.is_alphanumeric());
    ["thank you", "thanks", "bye", "okay", "ok"].contains(&t)
}

/// Whisper invents these from noise; never treat them as speech.
pub fn is_hallucination(text: &str) -> bool {
    let t = text.trim().to_lowercase();
    let t = t.trim_matches(|c: char| !c.is_alphanumeric());
    if t.is_empty() || text.trim_start().starts_with('[') || text.trim_start().starts_with('(') {
        return true;
    }
    const JUNK: &[&str] = &[
        "you", "thank you", "thanks", "thanks for watching", "thank you for watching",
        "bye", "okay", "ok", "um", "uh", "hmm", "so", "oh", "ah", "the", "i", "blank_audio",
        "please subscribe", "subscribe",
    ];
    JUNK.contains(&t)
}
