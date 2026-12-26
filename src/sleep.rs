//! Asleep (plan part K): Panoram keeps running with nothing on screen and listens only for its
//! name. Nothing else runs: no bar, no screen watching, no AI, and nothing it hears is kept,
//! written to the log or sent anywhere. Saying "Pano" (or "Hey Pano") opens the bar; "Pano, open
//! Chrome" wakes it and does the task in one go. Only "Pano, go to sleep" (or the tray icon) puts
//! it back to sleep: it never falls asleep on its own.
//!
//! Hearing the name: the same energy-and-pitch detector as when awake (ears.rs) finds stretches of
//! speech; silence and noises without a voice's pitch cost nothing more. Each stretch of speech
//! has its first two seconds transcribed on the processor (never the graphics card), with the
//! name as the hint, and only a stretch that starts with the name wakes Pano. This is the first
//! detector, built so the asleep state could be used and measured; the plan's own small wake-word
//! model replaces it once that model passes its gate (`Panoram --wake-check`).

use crate::ears::{self, Heard};
use crate::meter::VoiceMeter;
use crate::overlay::Overlay;
use crate::whisper::{self, Runner, Stt};
use anyhow::{anyhow, bail, Result};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Only the start of each stretch of speech is checked for the name: "Hey Pano" takes about a
/// second, and the detector adds a little sound before it.
pub(crate) const HEAD_S: f32 = 2.0;
/// Pitched frames (about 120 ms) a stretch needs before it's checked at all: a door, a cough or a
/// tap on the microphone has no voice's pitch.
const TALKING_FRAMES: usize = 4;
/// The name check's hint for the speech model, in place of its usual one, so "Pano" comes out as
/// "Pano" rather than a word that sounds like it.
const HINT: &str = "Hey Pano, open Chrome.";

/// The hint while checking for the name. PANORAM_WAKE_HINT=none keeps the speech model's usual
/// hint, any other value replaces [`HINT`] (for `--wake-check`).
fn hint() -> Option<whisper::HintGuard> {
    match std::env::var("PANORAM_WAKE_HINT") {
        Ok(v) if v == "none" => None,
        Ok(v) => Some(whisper::hint(v)),
        Err(_) => Some(whisper::hint(match crate::name::custom() {
            Some(n) => format!("Hey {n}, open Chrome."),
            None => HINT.to_string(),
        })),
    }
}

/// The start of a stretch of speech, as the processor-run speech model heard it.
#[derive(Debug, PartialEq)]
pub enum Check {
    /// Not words, or words that don't start with Pano's name.
    Other,
    /// It starts with the name; `rest` is what came after it within the part that was checked.
    Name { rest: String },
}

/// The name detector, for the start of each stretch of speech: Pano's own wake-word model
/// (wake.rs) when there is one, Whisper on the processor as before, or the model then Whisper
/// (`wake::mode`).
pub struct Detector {
    /// Loaded at once, except with the model alone, where it's loaded when the name is first heard.
    stt: Option<Stt>,
    wake: Option<crate::wake::Model>,
    mode: crate::wake::Mode,
    /// What the last check heard, for `--wake-check` only (never logged while asleep).
    heard: String,
}

fn load_stt() -> Result<Stt> {
    let dir = whisper::hearing_dir();
    if !dir.join("tokenizer.json").exists() {
        bail!("the speech model isn't downloaded yet");
    }
    let mut stt = Stt::load_with(&dir, Runner::EngineCpu)?;
    // The multilingual model needs a language to hear in (base.en, on an older copy, only English).
    let _ = stt.set_language(crate::lang::default());
    Ok(stt)
}

impl Detector {
    pub fn load() -> Result<Detector> {
        Detector::with(crate::wake::load())
    }

    /// With this model (or none): the mode follows (`wake::mode`).
    pub fn with(wake: Option<crate::wake::Model>) -> Result<Detector> {
        let mode = crate::wake::mode(wake.is_some());
        Detector::with_mode(wake, mode)
    }

    /// With this model in this mode (one that needs a model falls back to Whisper without one).
    pub fn with_mode(wake: Option<crate::wake::Model>, mode: crate::wake::Mode) -> Result<Detector> {
        let mode = if wake.is_none() { crate::wake::Mode::Whisper } else { mode };
        let stt = if mode == crate::wake::Mode::Model {
            // Without the speech model to fall back on, Pano couldn't hear the request: make sure
            // it's downloaded, as for the other modes, without loading it yet.
            if !whisper::hearing_dir().join("tokenizer.json").exists() {
                bail!("the speech model isn't downloaded yet");
            }
            None
        } else {
            Some(load_stt()?)
        };
        Ok(Detector { stt, wake: if mode == crate::wake::Mode::Whisper { None } else { wake }, mode, heard: String::new() })
    }

    fn stt(&mut self) -> Result<&mut Stt> {
        if self.stt.is_none() {
            self.stt = Some(load_stt()?);
        }
        Ok(self.stt.as_mut().expect("just loaded"))
    }

    /// Checks the first [`HEAD_S`] seconds of `pcm16` (16 kHz mono) for the name.
    pub fn check(&mut self, pcm16: &[f32]) -> Check {
        let head = &pcm16[..pcm16.len().min((HEAD_S * 16_000.0) as usize)];
        if let Some(w) = &mut self.wake {
            if !w.hears_name(head) {
                self.heard.clear();
                return Check::Other;
            }
        }
        let text = {
            let _hint = hint();
            let Ok(stt) = self.stt() else { return Check::Other };
            match stt.transcribe(head) {
                Ok(t) => t,
                Err(_) => return Check::Other,
            }
        };
        self.heard.clone_from(&text);
        let words = self.stt.as_ref().is_some_and(|s| s.no_speech_prob() < ears::NO_SPEECH_MAX) && !whisper::is_hallucination(&text);
        match (after_name(&text).filter(|_| words), self.mode) {
            (Some(rest), _) => Check::Name { rest },
            // The model alone decides: the name was said, and whatever Whisper heard is the request
            // (it may have written the name as another word).
            (None, crate::wake::Mode::Model) => Check::Name { rest: if words { text } else { String::new() } },
            (None, _) => Check::Other,
        }
    }

    /// The whole of `pcm16`, with the speech model's usual hint: what was asked after the name.
    pub fn full(&mut self, pcm16: &[f32]) -> Result<String> {
        self.stt()?.transcribe(pcm16)
    }
}

/// Words said before the name that don't change it: "hey Pano", "okay Pano".
const BEFORE_NAME: &[&str] = &["hey", "hi", "hello", "ok", "okay", "oh", "um", "uh", "yo", "so"];
/// Whether `word` (lowercase) is Pano's name as the speech model writes it: "Pano", and the forms
/// it hears for it ("Panno", "Panos", "Panoe", "Pan-O"). "Panorama" and "piano" are real words,
/// so they never count; "panel" only after a greeting ("hey panel"), where it's what the model
/// often writes for "hey Pano".
fn is_name(word: &str, greeted: bool) -> bool {
    let w: String = word.chars().filter(|c| c.is_alphanumeric()).collect();
    if w.starts_with("panoram") {
        return w == "panoram";
    }
    matches!(w.as_str(), "panno" | "paano" | "panoh") || (w.starts_with("pano") && w.len() <= 6) || (greeted && w == "panel")
}

/// What follows Pano's name when `text` starts with it ("Hey Pano, open Chrome." gives "open
/// Chrome."; "Pano." gives ""). None when it doesn't start with the name.
pub fn after_name(text: &str) -> Option<String> {
    // Renamed (name.rs): the new name wakes it too.
    if let Some(rest) = crate::name::after_custom(text) {
        return Some(rest);
    }
    let mut rest = text.trim_start();
    let mut skipped = 0;
    loop {
        let end = rest.find(|c: char| !(c.is_alphanumeric() || "'\u{2019}-".contains(c))).unwrap_or(rest.len());
        if end == 0 {
            return None;
        }
        let word = rest[..end].to_lowercase();
        let after = rest[end..].trim_start_matches(|c: char| !c.is_alphanumeric());
        if is_name(&word, skipped > 0) {
            return Some(after.to_string());
        }
        if !BEFORE_NAME.contains(&word.as_str()) || skipped == 2 {
            return None;
        }
        skipped += 1;
        rest = after;
    }
}

/// "Pano, go to sleep": back to listening for the name only. Checked before turning off, which
/// otherwise shares these words. Other ways of saying it reach it through the router (router.rs `CONTROLS`).
pub fn asks_sleep(text: &str) -> bool {
    // Said in another of Pano's languages: the English phrase it means (lang/mod.rs).
    let text: &str = &crate::lang::canonical(text);
    let norm: String = text
        .to_lowercase()
        .replace('\u{2019}', "'")
        .chars()
        .map(|c| if c.is_alphanumeric() || c == ' ' || c == '\'' { c } else { ' ' })
        .collect();
    const FILLER: &[&str] = &[
        "hey", "pano", "panno", "panoram", "please", "can", "could", "would", "you", "now", "ok", "okay", "so", "and",
        "just", "alright", "all", "right", "thanks", "thank", "time", "to", "for", "a", "bit", "while",
    ];
    let words: Vec<&str> = norm.split_whitespace().filter(|w| !FILLER.contains(w)).collect();
    matches!(
        words.join(" ").as_str(),
        "go sleep" | "sleep" | "go back sleep" | "back sleep" | "nap" | "take nap" | "go nap" | "get some sleep"
    )
}

/// What ended the sleep.
pub enum Woke {
    /// The name was heard: the bar is already open, and `first` is what was asked with it, if
    /// anything.
    Name { bar: (Arc<Overlay>, Arc<VoiceMeter>), first: Option<Heard> },
    /// The microphone or the speech model failed: Panoram turns off and says why in the log.
    Failed(String),
}

/// Panoram asleep: the microphone open, listening for the name only.
pub struct Sleeper {
    running: Arc<AtomicBool>,
    woke: Arc<Mutex<Option<Woke>>>,
}

impl Sleeper {
    /// Starts listening for the name. `ctx` is woken when something ends the sleep.
    pub fn spawn(ui: crate::ui_state::UiHandle, ctx: eframe::egui::Context) -> Sleeper {
        let running = Arc::new(AtomicBool::new(true));
        let woke: Arc<Mutex<Option<Woke>>> = Arc::new(Mutex::new(None));
        let end = {
            let (woke, ctx) = (woke.clone(), ctx.clone());
            move |w: Woke| {
                // Woken by its name: Projord's model starts while the person goes on talking.
                if matches!(w, Woke::Name { .. }) {
                    crate::projord::warm_if_cold("woke to its name");
                }
                if let Ok(mut slot) = woke.lock() {
                    slot.get_or_insert(w);
                }
                ctx.request_repaint();
            }
        };
        {
            let running = running.clone();
            let _ = std::thread::Builder::new().name("asleep".into()).spawn(move || {
                if let Err(e) = listen(&running, &ui, &end) {
                    running.store(false, Ordering::Relaxed);
                    end(Woke::Failed(format!("{e:#}")));
                }
            });
        }
        crate::logs::append("event", "Asleep: listening only for Pano's name, on this computer.");
        Sleeper { running, woke }
    }

    /// What ended the sleep, once something has.
    pub fn take(&self) -> Option<Woke> {
        self.woke.lock().ok().and_then(|mut w| w.take())
    }

    /// Stops listening (waking from the tray icon, turning off, quitting).
    pub fn stop(&self) {
        self.running.store(false, Ordering::Relaxed);
    }
}

impl Drop for Sleeper {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The asleep listener: the microphone, the speech detector and the name check, until the name is
/// heard or `running` is cleared.
fn listen(running: &AtomicBool, ui: &crate::ui_state::UiHandle, end: &impl Fn(Woke)) -> Result<()> {
    let mut detector = Detector::load()?;
    // The same microphone path as when awake, echo cancellation included (ears.rs `open_mic`):
    // Pano's own voice, a video or music from the speakers stays out of what's checked.
    let ears::Mic { rx, rate, playback: _playback, held } = ears::open_mic()?;
    let meter = VoiceMeter::new();
    let mut waking = Waking::default();
    let pitched = std::cell::Cell::new(0usize);
    // An item allowed to interrupt (interruptions.rs): shown in the bar while Pano stays asleep,
    // listening only for stop, snooze and dismiss until it's answered or LISTENS passes.
    let showing: std::cell::RefCell<Option<(crate::interruptions::Shown, Arc<Overlay>, Instant)>> = Default::default();
    crate::interruptions::set_asleep(true);
    struct Awake;
    impl Drop for Awake {
        fn drop(&mut self) {
            crate::interruptions::set_asleep(false);
        }
    }
    let _awake_after = Awake;
    // The one duck (media.rs), asleep too: a ring goes down when a voice starts, and never on
    // its own echo. It ends with this listener.
    struct DuckEnds(Arc<AtomicBool>);
    impl Drop for DuckEnds {
        fn drop(&mut self) {
            self.0.store(false, Ordering::Relaxed);
        }
    }
    let duck = DuckEnds(Arc::new(AtomicBool::new(true)));
    {
        let (m, ring_m) = (meter.clone(), meter.clone());
        crate::media::duck_while_talking(duck.0.clone(), move || m.read().active, move || ring_m.voice_heard(), || false);
    }
    ears::vad_loop(
        &rx,
        rate,
        running,
        &meter,
        &mut crate::turn_wait::Judge::asleep(rate),
        |_| {},
        |_, _, has_pitch| {
            pitched.set(pitched.get() + has_pitch as usize);
            let mut sh = showing.borrow_mut();
            if sh.as_ref().is_some_and(|(_, _, at)| at.elapsed() >= crate::interruptions::LISTENS) {
                if let Some((s, _, _)) = sh.take() {
                    crate::interruptions::close_shown(&s);
                }
            }
            if sh.is_none() {
                if let Some(s) = crate::interruptions::take_for_sleep() {
                    let bar = Arc::new(Overlay::show(meter.clone(), ui.captions()));
                    // The item's own widget, in the bubble's widget slot, above Pano's line.
                    crate::interruptions::show_widget(&s);
                    ui.message(s.line.clone());
                    crate::interruptions::play_sound(&s);
                    crate::interruptions::say_alone(&s.line);
                    *sh = Some((s, bar, Instant::now()));
                }
            }
        },
        |_: &[f32]| {},
        |utterance, last_chance| {
            let voiced = pitched.replace(0);
            let pcm16 = ears::resample_to_16k(utterance, rate);
            // Heard once, for a ring or an interruption, whichever is up.
            let up = crate::chime::ringing() || showing.borrow().is_some();
            let heard = if up && voiced >= TALKING_FRAMES { detector.full(&pcm16).unwrap_or_default() } else { String::new() };
            // A timer or alarm ringing while asleep: a reply to it stops it or rings it again
            // later ([`ring_reply`]), and Pano stays asleep. Nothing else said is taken until the
            // name. Clock's interruption, if it's the one showing, ends with it.
            let end_clock = || {
                let mut sh = showing.borrow_mut();
                if sh.as_ref().is_some_and(|(s, _, _)| s.item == crate::clock::ITEM) {
                    if let Some((s, _, _)) = sh.take() {
                        crate::interruptions::close_shown(&s);
                    }
                }
            };
            if let Some(rang) = crate::clock::ringing() {
                match ring_reply(&heard, &rang) {
                    Some(crate::clock::RingControl::Stop) if crate::chime::stop_ring() => {
                        end_clock();
                        ui.log("Stopped the ring; still asleep.");
                        return true;
                    }
                    Some(crate::clock::RingControl::Snooze(after)) => {
                        if let Some(d) = crate::clock::snooze(after) {
                            end_clock();
                            ui.log(format!("Snoozed the ring for {} s; still asleep.", d.as_secs()));
                            return true;
                        }
                    }
                    _ => {}
                }
            }
            // While an interruption shows, only its answers are heard; nothing else, the name
            // included, does anything, and nothing heard is kept.
            if showing.borrow().is_some() {
                let mut sh = showing.borrow_mut();
                let asked = sh.as_ref().is_some_and(|(s, _, _)| s.ask_keep);
                if let Some(a) = crate::interruptions::answer::classify(&heard, asked) {
                    if let Some((s, _, _)) = sh.take() {
                        crate::interruptions::close_shown(&s);
                        if let Some(reply) = crate::interruptions::act(&s, a) {
                            crate::interruptions::say_alone(&reply);
                        }
                    }
                }
                return true;
            }
            match waking.next(&mut detector, &pcm16, voiced, last_chance) {
                Step::Ignore => true,
                Step::OpenBar => {
                    // The bar opens the moment the name is heard; the rest of the request may
                    // still be coming.
                    let bar = Arc::new(Overlay::show(meter.clone(), ui.captions()));
                    waking.bar = Some(bar);
                    // It opens as at start: the chime and the intro.
                    crate::overlay::opening();
                    false
                }
                Step::Wake(text) => {
                    let bar = waking.bar.take().unwrap_or_else(|| {
                        let bar = Arc::new(Overlay::show(meter.clone(), ui.captions()));
                        crate::overlay::opening();
                        bar
                    });
                    // Waking takes Pano's name, which any voice may use even with the voice print
                    // on (voiceprint.rs), so there's no voice to check here.
                    let first = text.map(|text| Heard { audio: pcm16, ..Heard::said_now(text) });
                    ui.log("Heard Pano's name: awake.");
                    running.store(false, Ordering::Relaxed);
                    end(Woke::Name { bar: (bar, meter.clone()), first });
                    true
                }
            }
        },
    );
    drop(held);
    Ok(())
}

/// What to do with a stretch of speech heard while asleep.
#[derive(Debug, PartialEq)]
enum Step {
    /// Not the name: forgotten at once.
    Ignore,
    /// The name alone: open the bar and wait a moment for the request that may follow.
    OpenBar,
    /// Wake, with the request if one was said.
    Wake(Option<String>),
}

/// Between hearing the name alone and the request after it.
#[derive(Default)]
struct Waking {
    /// The bar opened when the name was heard alone.
    bar: Option<Arc<Overlay>>,
    /// How much sound the name alone was, to tell "nothing more came" from a request.
    name_len: Option<usize>,
}

impl Waking {
    fn next(&mut self, detector: &mut Detector, pcm16: &[f32], pitched: usize, last_chance: bool) -> Step {
        // The name was heard alone, and this is it again with whatever followed.
        if let Some(len) = self.name_len {
            if pcm16.len() <= len + 1600 {
                return Step::Wake(None);
            }
            return match detector.full(pcm16) {
                Ok(t) if !t.trim().is_empty() && !whisper::is_hallucination(&t) => Step::Wake(Some(t.trim().to_string())),
                _ => Step::Wake(None),
            };
        }
        if pitched < TALKING_FRAMES {
            return Step::Ignore;
        }
        let Check::Name { rest } = detector.check(pcm16) else { return Step::Ignore };
        // Longer than the part checked: the whole request, heard with the usual hint.
        if pcm16.len() as f32 > HEAD_S * 16_000.0 {
            return match detector.full(pcm16) {
                Ok(t) if !t.trim().is_empty() => Step::Wake(Some(t.trim().to_string())),
                _ => Step::Wake(None),
            };
        }
        if rest.trim_matches(|c: char| !c.is_alphanumeric()).is_empty() {
            if last_chance {
                return Step::Wake(None);
            }
            self.name_len = Some(pcm16.len());
            return Step::OpenBar;
        }
        // The name and the request together, all within the part checked.
        let whole = match detector.full(pcm16) {
            Ok(t) if after_name(&t).is_some() => t,
            _ => format!("Pano, {rest}"),
        };
        Step::Wake(Some(whole.trim().to_string()))
    }
}

// ---------------------------------------------------------------------------------------------
// Checks, run by hand

/// A clip for the checks: what was said and the sound, 16 kHz mono.
struct Clip {
    label: String,
    should_wake: bool,
    pcm16: Vec<f32>,
}

/// Pano's own voices saying `text` at a few speeds, with a little room noise, as 16 kHz clips.
fn synthesize(model: &crate::voices::Model, text: &str, should_wake: bool, out: &mut Vec<Clip>) {
    let mut seed = 0x9e37_79b9u32;
    for v in crate::voices::VOICES {
        for speed in [0.85f32, 1.0, 1.2] {
            let Ok(spoken) = model.say(v.id, text, speed) else { continue };
            let at16 = ears::resample_to_16k(&spoken.samples, crate::neural::kokoro::RATE as usize);
            // A quiet room: a little noise, and the speech at a talking level.
            let mut pcm16 = vec![0.0f32; 4800];
            pcm16.extend(at16.iter().map(|s| s * 0.5));
            pcm16.extend(std::iter::repeat_n(0.0, 4800));
            for s in pcm16.iter_mut() {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                *s += (seed as f32 / u32::MAX as f32 - 0.5) * 0.004;
            }
            out.push(Clip { label: format!("{text} ({}, {speed})", v.name), should_wake, pcm16 });
        }
    }
}

/// Phrases that must wake Pano.
const WAKES: &[&str] = &[
    "Pano.",
    "Hey Pano.",
    "Pano, open Chrome.",
    "Hey Pano, what time is it?",
    "Okay Pano, scroll down.",
    "Pano, go to sleep.",
];
/// Phrases that must not: names that sound close, and ordinary talk.
const NEAR_MISSES: &[&str] = &[
    "Piano.",
    "I play the piano.",
    "Panorama.",
    "Take a panorama photo.",
    "Banana.",
    "I plan to go later.",
    "Pan out a little.",
    "Patio.",
    "Panel.",
    "Hello.",
    "Open Chrome.",
    "Hey, can you pass the salt?",
    "Piano lessons start at noon.",
    "The panda ate bamboo.",
    "Hang on a second.",
];

/// The clips `--wake-check` uses: Pano's own voices saying the name and near-misses (made once,
/// then kept in Panoram's folder), and any real recordings in `folder` (a file whose name starts
/// with "pano" says the name; the others don't).
fn check_clips(folder: &str) -> Result<Vec<Clip>> {
    // Pano's voices take minutes to say them all: kept in Panoram's folder after the first run.
    let cache = crate::config::app_dir().join("test-wake");
    let mut clips = Vec::new();
    if cache.is_dir() {
        let mut paths: Vec<_> = std::fs::read_dir(&cache)?.filter_map(|e| e.ok().map(|e| e.path())).collect();
        paths.sort();
        for path in paths {
            let name = path.file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            if let Some((kind, label)) = name.split_once("__") {
                clips.push(Clip { label: label.to_string(), should_wake: kind == "wake", pcm16: whisper::read_wav(&path)? });
            }
        }
    } else {
        let model = crate::voice::model(&|s| eprintln!("{s}")).map_err(|e| anyhow!(e))?;
        for p in WAKES {
            synthesize(&model, p, true, &mut clips);
        }
        for p in NEAR_MISSES {
            synthesize(&model, p, false, &mut clips);
        }
        std::fs::create_dir_all(&cache)?;
        for c in &clips {
            let safe: String = c.label.chars().map(|ch| if ch.is_alphanumeric() || " ,.()".contains(ch) { ch } else { '_' }).collect();
            write_wav16(&cache.join(format!("{}__{safe}.wav", if c.should_wake { "wake" } else { "miss" })), &c.pcm16)?;
        }
    }
    if !folder.is_empty() {
        for entry in std::fs::read_dir(folder)? {
            let path = entry?.path();
            if path.extension().is_some_and(|e| e == "wav") {
                let pcm16 = whisper::read_wav(&path)?;
                let label = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                clips.push(Clip { should_wake: label.to_lowercase().starts_with("pano"), label, pcm16 });
            }
        }
    }
    if clips.is_empty() {
        bail!("no clips to check");
    }
    Ok(clips)
}

/// The modes `--wake-check` and `--wake-bench` compare: each that can run here, the model's first
/// (on macOS memory is read as the most used so far, so the smallest goes first).
fn modes_to_compare() -> Vec<crate::wake::Mode> {
    use crate::wake::Mode;
    let have = crate::wake::load().is_some();
    match std::env::var("PANORAM_WAKE").as_deref() {
        Ok("whisper") => vec![Mode::Whisper],
        Ok("model") if have => vec![Mode::Model],
        Ok("both") if have => vec![Mode::Both],
        _ if have => vec![Mode::Model, Mode::Both, Mode::Whisper],
        _ => vec![Mode::Whisper],
    }
}

/// A detector in `mode`, and the memory the process held before loading it (bytes).
fn detector_for(mode: crate::wake::Mode) -> Result<(Detector, Option<u64>)> {
    let before = resident();
    let wake = if mode == crate::wake::Mode::Whisper { None } else { crate::wake::load() };
    Ok((Detector::with_mode(wake, mode)?, before))
}

fn grew(before: Option<u64>) -> Option<i64> {
    resident().zip(before).map(|(a, b)| a as i64 - b as i64)
}

fn mb(bytes: Option<i64>) -> String {
    match bytes {
        Some(b) => format!("{:.0} MB", b as f64 / 1e6),
        None => "not measured here".into(),
    }
}

/// `Panoram --wake-check [folder]`: the clips (`check_clips`) through each name detector that can
/// run (Whisper alone, and with Pano's own model: the model alone and the model then Whisper,
/// wake.rs). Says for each how often it woke when it should, for "Pano" and for "Hey Pano" (and
/// the other greetings) apart, how often it woke when it shouldn't, the processor time each check
/// took and the memory it holds.
///
/// PANORAM_WAKE_MODEL=<a trainer's wake.onnx> checks a model before it's published; PANORAM_WAKE
/// (whisper, model or both) checks one mode only.
pub fn wake_check(folder: &str) -> Result<String> {
    let clips = check_clips(folder)?;
    let mut out = String::new();
    use std::fmt::Write as _;
    let pct = |a: usize, b: usize| if b == 0 { 0.0 } else { a as f32 * 100.0 / b as f32 };
    for mode in modes_to_compare() {
        let (mut detector, before) = detector_for(mode)?;
        let loaded = grew(before);
        let _ = writeln!(out, "{}:", mode.name());
        // The first run warms up; it isn't counted.
        let _ = detector.check(&clips[0].pcm16);
        let (mut alone, mut alone_of, mut greeted, mut greeted_of, mut false_wakes, mut shouldnt) = (0, 0, 0, 0, 0, 0);
        // Processor time is counted over all the checks: the system's clock for it ticks every
        // 15.6 ms on Windows, too coarse for one check of the model.
        let mut times = Vec::new();
        let cpu = process_cpu();
        for (i, c) in clips.iter().enumerate() {
            if i % 50 == 0 {
                eprintln!("{}: clip {i} of {}", mode.name(), clips.len());
            }
            let t = Instant::now();
            let got = matches!(detector.check(&c.pcm16), Check::Name { .. });
            times.push(t.elapsed().as_secs_f32() * 1000.0);
            if c.should_wake {
                let with_greeting = !c.label.to_lowercase().starts_with("pano");
                if with_greeting {
                    greeted_of += 1;
                    greeted += got as usize;
                } else {
                    alone_of += 1;
                    alone += got as usize;
                }
            } else {
                shouldnt += 1;
                false_wakes += got as usize;
            }
            if got != c.should_wake {
                let _ = writeln!(out, "  WRONG  {}  (woke: {got}, heard {:?})", c.label, detector.heard);
            }
        }
        let cpu_each = process_cpu().saturating_sub(cpu).as_secs_f32() * 1000.0 / clips.len() as f32;
        times.sort_by(f32::total_cmp);
        let (woke, should) = (alone + greeted, alone_of + greeted_of);
        let _ = writeln!(out, "  Woke for the name: {woke}/{should} ({:.1}%): \"Pano\" first {alone}/{alone_of} ({:.1}%), after a greeting {greeted}/{greeted_of} ({:.1}%)",
            pct(woke, should), pct(alone, alone_of), pct(greeted, greeted_of));
        let _ = writeln!(out, "  Woke without it: {false_wakes}/{shouldnt} ({:.1}%)", pct(false_wakes, shouldnt));
        let _ = writeln!(
            out,
            "  Each check: {cpu_each:.1} ms of processor time on average; took median {:.1} ms, slowest tenth from {:.1} ms, slowest {:.1} ms",
            times[times.len() / 2],
            times[times.len() * 9 / 10],
            times[times.len() - 1]
        );
        if let Some(w) = &mut detector.wake {
            let cpu = process_cpu();
            let t = Instant::now();
            for c in &clips {
                let _ = w.score(&c.pcm16);
            }
            let n = clips.len() as f32;
            let _ = writeln!(out, "  The model by itself: {:.2} ms of processor time a check, {:.2} ms taken (average of {})",
                process_cpu().saturating_sub(cpu).as_secs_f32() * 1000.0 / n, t.elapsed().as_secs_f32() * 1000.0 / n, clips.len());
        }
        let _ = writeln!(out, "  Memory: {} more once loaded, {} more after the checks{}", mb(loaded), mb(grew(before)),
            if cfg!(target_os = "macos") { " (macOS: the most used so far)" } else { "" });
    }
    Ok(out)
}

/// `Panoram --wake-bench`: how much processor time listening for the name takes while people
/// talk nearby, for each name detector that can run (as `--wake-check`), and the echo canceller's
/// share. A two-minute stretch of ordinary talk (Pano's own voices, sentences with short
/// pauses between them, none starting with the name) goes through the same detector and checks as
/// while asleep, as fast as it can; the time taken over the sound's length is the share of one
/// processor core the talking would cost.
pub fn wake_bench() -> Result<String> {
    const TALK: &[&str] = &[
        "So I was thinking we could go to the beach this weekend.",
        "The weather report says it'll be sunny and warm.",
        "Did you remember to feed the cat this morning?",
        "I played the piano for an hour yesterday.",
        "Let's order pizza tonight, I'm too tired to cook.",
        "The meeting was moved to three o'clock.",
        "Have you seen my keys anywhere?",
        "That movie was much better than I expected.",
        "We need to buy milk, eggs and bread.",
        "My brother is visiting next month.",
        "Turn left at the next light, then keep going straight.",
        "I can't believe how fast this year went by.",
    ];
    let model = crate::voice::model(&|s| eprintln!("{s}")).map_err(|e| anyhow!(e))?;
    let mut sound: Vec<f32> = Vec::new();
    let mut seed = 7u32;
    'fill: loop {
        for (i, line) in TALK.iter().enumerate() {
            let v = &crate::voices::VOICES[i % crate::voices::VOICES.len()];
            let spoken = model.say(v.id, line, 1.0)?;
            sound.extend(ears::resample_to_16k(&spoken.samples, crate::neural::kokoro::RATE as usize).iter().map(|s| s * 0.5));
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            sound.extend(std::iter::repeat_n(0.0, 3200 + (seed >> 16) as usize % 9600));
            if sound.len() > 120 * 16_000 {
                break 'fill;
            }
        }
    }
    let seconds = sound.len() as f32 / 16_000.0;
    let mut out = String::new();
    use std::fmt::Write as _;
    for mode in modes_to_compare() {
        let (mut detector, _) = detector_for(mode)?;
        let _ = detector.check(&sound[..16_000]);
        let (tx, rx) = crossbeam_channel::unbounded::<Vec<f32>>();
        for chunk in sound.chunks(480) {
            let _ = tx.send(chunk.to_vec());
        }
        drop(tx);
        let running = AtomicBool::new(true);
        let meter = VoiceMeter::new();
        let (mut stretches, mut checked, mut wakes) = (0usize, 0usize, 0usize);
        let pitched = std::cell::Cell::new(0usize);
        let cpu = process_cpu();
        let t = Instant::now();
        ears::vad_loop(
            &rx,
            16_000,
            &running,
            &meter,
            &mut crate::turn_wait::Judge::asleep(16_000),
            |_| {},
            |_, _, p| pitched.set(pitched.get() + p as usize),
            |_: &[f32]| {},
            |utterance, _| {
                stretches += 1;
                if pitched.replace(0) >= TALKING_FRAMES {
                    checked += 1;
                    if matches!(detector.check(utterance), Check::Name { .. }) {
                        wakes += 1;
                    }
                }
                true
            },
        );
        let wall = t.elapsed().as_secs_f32();
        let cpu = process_cpu().saturating_sub(cpu).as_secs_f32();
        let _ = writeln!(
            out,
            "{}: {seconds:.0} s of talk, {stretches} stretches of speech, {checked} checked for the name, {wakes} false wakes.\n  \
             Processing took {wall:.1} s of time and {cpu:.1} s of processor time: {:.1}% of one core while people talk \
             ({:.2}% of this computer's {} threads).",
            mode.name(),
            cpu * 100.0 / seconds,
            cpu * 100.0 / seconds / threads() as f32,
            threads()
        );
    }
    // The echo canceller (aec.rs) runs on all of the microphone's sound while asleep, talk or
    // not: its cost a second of sound, at a usual microphone rate, with the speakers silent and
    // with them playing (the same talk, as from a video).
    for playing in [false, true] {
        const MIC_RATE: usize = 48_000;
        // The talk at the microphone's rate (each sample three times: the canceller's work
        // doesn't depend on what the sound is).
        let mic: Vec<f32> = sound.iter().flat_map(|&s| [s; 3]).collect();
        let mut c = crate::aec::Canceller::new(MIC_RATE, MIC_RATE);
        let base = Instant::now();
        let cpu = process_cpu();
        for (i, chunk) in mic.chunks(MIC_RATE / 100).enumerate() {
            let at = base + Duration::from_millis(10 * (i as u64 + 1));
            if playing {
                c.reference(at, chunk);
            }
            let _ = c.capture(at, chunk);
        }
        let cpu = process_cpu().saturating_sub(cpu).as_secs_f32();
        let _ = writeln!(
            out,
            "Echo canceller, speakers {}: {:.1}% of one core.",
            if playing { "playing" } else { "silent" },
            cpu * 100.0 / seconds
        );
    }
    Ok(out)
}

/// `Panoram --asleep-bench [seconds]`: Panoram's asleep listener on the real microphone for a
/// while (60 s unless given), with nothing else running, and the processor time it used. Its
/// memory is read from outside (Task Manager, or PowerShell's Get-Process) while it runs.
pub fn asleep_bench(seconds: u64) -> Result<String> {
    let ctx = eframe::egui::Context::default();
    let ui = crate::ui_state::UiHandle::new(ctx.clone());
    let started = Instant::now();
    let sleeper = Sleeper::spawn(ui, ctx);
    // Loading the detector isn't part of the steady cost: counted from 10 s in.
    std::thread::sleep(Duration::from_secs(10));
    let cpu = process_cpu();
    let t = Instant::now();
    eprintln!("listening from {:.1} s", started.elapsed().as_secs_f32());
    std::thread::sleep(Duration::from_secs(seconds));
    let used = process_cpu().saturating_sub(cpu).as_secs_f32();
    let wall = t.elapsed().as_secs_f32();
    let woke = match sleeper.take() {
        Some(Woke::Name { .. }) => "it heard the name",
        Some(Woke::Failed(_)) => "it failed",
        None => "nothing woke it",
    };
    Ok(format!(
        "Asleep for {wall:.0} s ({woke}): {used:.2} s of processor time, {:.2}% of one core ({:.3}% of all {} threads).",
        used * 100.0 / wall,
        used * 100.0 / wall / threads() as f32,
        threads()
    ))
}

/// A 16 kHz mono 16-bit WAV.
fn write_wav16(path: &std::path::Path, samples: &[f32]) -> std::io::Result<()> {
    std::fs::write(path, crate::wav::mono16(16_000, samples))
}

fn threads() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1)
}

/// The processor time this process has used so far (all threads).
pub fn process_cpu() -> Duration {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
        let z = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut a, mut b, mut k, mut u) = (z, z, z, z);
        // SAFETY: four FILETIMEs to fill in for this process.
        if unsafe { GetProcessTimes(GetCurrentProcess(), &mut a, &mut b, &mut k, &mut u) } == 0 {
            return Duration::ZERO;
        }
        let t = |f: FILETIME| ((f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64) * 100;
        Duration::from_nanos(t(k) + t(u))
    }
    #[cfg(unix)]
    {
        let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
        // SAFETY: fills in `ru` for this process.
        unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut ru) };
        let t = |v: libc::timeval| Duration::from_secs(v.tv_sec as u64) + Duration::from_micros(v.tv_usec as u64);
        t(ru.ru_utime) + t(ru.ru_stime)
    }
}

/// The memory this process holds (resident), for the checks: the working set on Windows, the
/// resident pages on Linux, and on macOS the most it has held so far (the one figure the standard
/// library reaches there without new code).
pub fn resident() -> Option<u64> {
    #[cfg(windows)]
    {
        #[repr(C)]
        struct Counters {
            cb: u32,
            page_faults: u32,
            peak_working_set: usize,
            working_set: usize,
            quota: [usize; 4],
            pagefile: usize,
            peak_pagefile: usize,
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn K32GetProcessMemoryInfo(process: windows_sys::Win32::Foundation::HANDLE, counters: *mut Counters, cb: u32) -> i32;
        }
        let mut c: Counters = unsafe { std::mem::zeroed() };
        c.cb = std::mem::size_of::<Counters>() as u32;
        // SAFETY: fills in `c`, whose size it's told, for this process.
        let ok = unsafe { K32GetProcessMemoryInfo(windows_sys::Win32::System::Threading::GetCurrentProcess(), &mut c, c.cb) };
        (ok != 0).then_some(c.working_set as u64)
    }
    #[cfg(target_os = "linux")]
    {
        let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
        let pages: u64 = statm.split_whitespace().nth(1)?.parse().ok()?;
        // SAFETY: a plain query with no arguments to check.
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        (page > 0).then(|| pages * page as u64)
    }
    #[cfg(target_os = "macos")]
    {
        let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
        // SAFETY: fills in `ru` for this process.
        unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut ru) };
        // In bytes on macOS (kilobytes on Linux).
        Some(ru.ru_maxrss as u64)
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        None
    }
}

// ---------------------------------------------------------------------------------------------
// Pano's lines (drafts for the owner)

/// The question that ends the line said when setup is done (agreement.rs `ready_line`).
const READY_QUESTION: &str = "What can I help with?";

/// Said once, at the end of first setup (or at the first start of a copy updated from before
/// this existed), before Panoram is set to start with the computer. Goes before the setup's last
/// question when `greeting` ends with it, so Pano ends on the question.
/// What a ringing timer or alarm takes from what's heard asleep, where nothing heard is sent
/// anywhere, so this computer is the only gate: a spoken stop (it stops everything, awake too),
/// the router's phrase for the ring said as it is, or, once this computer's router has learned
/// lines heard while a ring sounded, what it judges said to Pano with the ring sounding
/// (local_router.rs `answers_ring`). Such a reply that is only a length of time ("ten minutes",
/// by the exact parser) rings again after it; any other stops the ring. Clock's interruption,
/// while it shows, hears its own answers after this (interruptions/answer.rs).
pub(crate) fn ring_reply(heard: &str, rang: &crate::clock::Ringing) -> Option<crate::clock::RingControl> {
    use crate::clock::RingControl;
    if heard.trim().is_empty() {
        return None;
    }
    if crate::router::is_stop_phrase(heard) {
        return Some(RingControl::Stop);
    }
    if let Some(c) = crate::clock::ring_control(heard) {
        return Some(c);
    }
    let signals = crate::local_router::Signals { ring: Some(crate::local_router::Ring::of(rang)), ..Default::default() };
    let j = crate::local_router::judge(heard, &[], &[], false, false, &signals)?;
    if !j.answers_ring() {
        return None;
    }
    let time = heard.trim().trim_end_matches(['.', '!', '?']).to_lowercase();
    Some(match crate::exact::parse::duration(crate::lang::current().code, &time) {
        Some(s) => RingControl::Snooze(Some(Duration::from_secs(s))),
        None => RingControl::Stop,
    })
}

pub fn start_notice(greeting: Option<&str>) -> String {
    const LINE: &str = "From now on, I'll start when your computer does, and wait quietly until you say my name. \
         If you'd rather I didn't, just tell me, any time.";
    match greeting {
        Some(g) => match g.rfind(READY_QUESTION) {
            Some(at) => format!("{}One more thing. {LINE} {READY_QUESTION}", &g[..at]),
            None => format!("{g} {LINE}"),
        },
        None => format!("Just so you know: {}", LINE.replacen("From now on, I'll", "from now on, I'll", 1)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Measured by hand (it loads the voice and speech models): Pano's voice says a stop word at
    /// points through a timer's ring playing from the speakers; the echo canceller cleans the
    /// microphone's sound and the ears' voice detection runs on what's left (ears.rs `vad_loop`),
    /// as when asleep, and the speech model's words go through the stop check. The ring is turned
    /// down as the one duck does (media.rs `duck_while_talking`, chime.rs `RING_DUCKED`,
    /// `RING_RAMP_S`, back up after `BACK_AFTER`), driven by:
    /// - nothing (asleep before Dec 23: no duck);
    /// - confirmed talking (`active`, the ring's awake duck before Dec 23; clips and apps still);
    /// - the first voiced, pitched frame clear of the echo (`voice_heard`, the ring's duck now,
    ///   awake and asleep).
    /// Prints how often "stop" was heard each way at the ring's first (Normal) and full (Alert)
    /// level, how soon after the voice started the duck came, and any frame the ring's own echo
    /// turned it down before anyone spoke (it mustn't).
    #[test]
    #[ignore]
    fn stop_is_heard_over_the_ring() {
        use crate::meter::VoiceMeter;
        let model = crate::voice::model(&|s| eprintln!("{s}")).expect("Pano's voice");
        let mut stt = load_stt().expect("the speech model");
        let (ring, alert) = crate::chime::ring_for_test();
        let start = alert / 10f32.powf(crate::chime::ALERT_DB / 20.0);
        // The ring at 16 kHz (every third sample of a 3-sample average).
        let ring16: Vec<f32> = ring.chunks_exact(3).map(|c| (c[0] + c[1] + c[2]) / 3.0).collect();
        let phrases = ["Stop.", "Stop it.", "Okay, stop.", "Stop the alarm."];
        let mut voices = vec![];
        for p in phrases {
            for v in crate::voices::VOICES.iter().take(4) {
                let Ok(spoken) = model.say(v.id, p, 1.0) else { continue };
                voices.push((p, v.name, ears::resample_to_16k(&spoken.samples, crate::neural::kokoro::RATE as usize)));
            }
        }
        #[derive(Clone, Copy, PartialEq, Debug)]
        enum By {
            Nothing,
            Talking,
            FirstVoice,
        }
        let (frame, block) = (480usize, 160usize);
        let ramp = 1.0 / (crate::chime::RING_RAMP_S * 16_000.0);
        let back_frames = (crate::media::BACK_AFTER.as_millis() / 30) as usize;
        for (name, level) in [("first level", start), ("full level", alert)] {
            for by in [By::Nothing, By::Talking, By::FirstVoice] {
                let (mut heard, mut of, mut self_ducked) = (0, 0, 0);
                let mut late_ms: Vec<usize> = vec![];
                let mut missed = Vec::new();
                for (p, voice, near) in &voices {
                    // Said at four points through the ring's repeat: over the tone and in its quiet.
                    for offset_ms in [200usize, 600, 1000, 1400] {
                        let n = 16_000 * 6 / frame * frame;
                        let at = 16_000 * 2 + 16 * offset_ms;
                        // Where the voice itself begins, after the speech's own lead-in silence.
                        let onset = at + near.iter().position(|x| x.abs() > 0.02).unwrap_or(0);
                        let delay = 16 * 120;
                        let (mut far, mut mic) = (vec![0f32; n], vec![0f32; n]);
                        let mut seed = 0x1234_5678u32;
                        let mut c = crate::aec::Canceller::new(16_000, 16_000);
                        let base = std::time::Instant::now();
                        let mut out = Vec::with_capacity(n);
                        let (mut gain, mut ducked, mut quiet, mut first_duck) = (1.0f32, false, 0usize, None);
                        let meter = VoiceMeter::new();
                        let running = AtomicBool::new(true);
                        let (to_ears, from_mic) = crossbeam_channel::unbounded::<Vec<f32>>();
                        let (done, framed) = crossbeam_channel::unbounded::<()>();
                        std::thread::scope(|sc| {
                            let m = meter.clone();
                            let running = &running;
                            sc.spawn(move || {
                                ears::vad_loop(&from_mic, 16_000, running, &m, &mut crate::turn_wait::Judge::asleep(16_000), |_| {}, |_, _, _| done.send(()).unwrap_or(()), |_| {}, |_, _| true);
                            });
                            for f in 0..n / frame {
                                for k in (f * frame / block)..((f + 1) * frame / block) {
                                    for i in k * block..(k + 1) * block {
                                        let target = if ducked { crate::chime::RING_DUCKED } else { 1.0 };
                                        gain += (target - gain).clamp(-ramp, ramp);
                                        far[i] = ring16[i % ring16.len()] * level * gain;
                                        if let Some(j) = i.checked_sub(delay) {
                                            mic[i] += 0.5 * far[j] + 0.1 * j.checked_sub(16 * 7).map_or(0.0, |j| far[j]);
                                        }
                                        if i >= at && i - at < near.len() {
                                            mic[i] += 0.5 * near[i - at];
                                        }
                                        seed ^= seed << 13;
                                        seed ^= seed >> 17;
                                        seed ^= seed << 5;
                                        mic[i] += (seed as f32 / u32::MAX as f32 - 0.5) * 0.002;
                                    }
                                    let t = base + Duration::from_millis(10 * (k as u64 + 1));
                                    c.reference(t, &far[k * block..(k + 1) * block]);
                                    out.extend(c.capture(t, &mic[k * block..(k + 1) * block]));
                                }
                                to_ears.send(out[f * frame..(f + 1) * frame].to_vec()).unwrap();
                                framed.recv().unwrap();
                                let trigger = match by {
                                    By::Nothing => false,
                                    By::Talking => meter.read().active,
                                    By::FirstVoice => meter.voice_heard(),
                                };
                                // The duck looks every 40 ms; here every 30 ms frame, for the next one.
                                if trigger {
                                    if (f + 1) * frame <= at {
                                        self_ducked += 1;
                                    } else if first_duck.is_none() {
                                        first_duck = Some(((f + 1) * frame).saturating_sub(onset) / 16);
                                    }
                                    ducked = true;
                                    quiet = 0;
                                } else {
                                    quiet += 1;
                                    if quiet > back_frames {
                                        ducked = false;
                                    }
                                }
                            }
                            drop(to_ears);
                        });
                        late_ms.extend(first_duck);
                        // What the ears would hand on: the stretch with the words, a little either side.
                        let from = at.saturating_sub(4800);
                        let to = (at + near.len() + 4800).min(out.len());
                        let text = stt.transcribe(&out[from..to]).unwrap_or_default();
                        of += 1;
                        // Heard as it was said: the same words, case and punctuation aside.
                        let words = |t: &str| t.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_string).collect::<Vec<_>>();
                        if words(&text) == words(*p) {
                            heard += 1;
                        } else {
                            missed.push(format!("{p} ({voice}, {offset_ms} ms): {text:?}"));
                        }
                    }
                }
                late_ms.sort();
                let median = late_ms.get(late_ms.len() / 2).copied();
                println!("{name}, duck by {by:?}: stop heard {heard} of {of}; ducked {} times, median {median:?} ms after the voice began; the ring's own echo ducked it in {self_ducked} frames", late_ms.len());
                for m in &missed {
                    println!("  missed {m}");
                }
            }
        }
    }

    /// Asleep, only a reply to the ring is acted on, and only this computer judges it: a spoken
    /// stop and the router's own phrase always; anything else once this computer's router has
    /// learned lines heard while a ring sounded, and never what it doesn't take as said to Pano.
    #[test]
    fn asleep_only_a_reply_to_the_ring_acts() {
        use crate::clock::{RingControl, Ringing, What};
        let rang = Ringing { id: 1, what: Some(What::Timer(Duration::from_secs(900))), label: None, for_s: 11.0 };
        assert_eq!(ring_reply("Stop.", &rang), Some(RingControl::Stop));
        assert_eq!(ring_reply("snooze the ring for 5 minutes", &rang), Some(RingControl::Snooze(Some(Duration::from_secs(300)))));
        assert_eq!(ring_reply("", &rang), None);
        let sig = crate::local_router::Signals { ring: Some(crate::local_router::Ring::of(&rang)), ..Default::default() };
        // The owner's words (Dec 26, 2026), and speech to someone else: acted on exactly when this
        // computer's router takes them as a reply to the ring.
        for said in ["Okay.", "App timer.", "hey Sam, thanks for coming"] {
            let takes = crate::local_router::judge(said, &[], &[], false, false, &sig).is_some_and(|j| j.answers_ring());
            assert_eq!(ring_reply(said, &rang).is_some(), takes, "{said}");
        }
    }

    #[test]
    fn hears_the_name_at_the_start() {
        assert_eq!(after_name("Pano."), Some(String::new()));
        assert_eq!(after_name("Hey Pano."), Some(String::new()));
        assert_eq!(after_name("Pano, open Chrome."), Some("open Chrome.".into()));
        assert_eq!(after_name("Hey, Pano, what time is it?"), Some("what time is it?".into()));
        assert_eq!(after_name("Okay Pano scroll down"), Some("scroll down".into()));
        assert_eq!(after_name("Um, hey Pano."), Some(String::new()));
        assert_eq!(after_name("  panno open chrome"), Some("open chrome".into()));
        assert_eq!(after_name("Hey panel, what time is it?"), Some("what time is it?".into()));
        assert_eq!(after_name("Pan-O-E."), Some(String::new()));
        assert_eq!(after_name("Panos."), Some(String::new()));
        for not in [
            "Piano.", "I play the piano.", "Panorama.", "Banana.", "I plan to go.", "Open Chrome.", "Hey, can you pass the salt?",
            "I told Pano yesterday.", "", "...", "Hey hey hey Pano", "Panel.", "Panoramic view.", "Pancake.",
        ] {
            assert_eq!(after_name(not), None, "{not:?}");
        }
    }

    #[test]
    fn start_notice_ends_on_the_question() {
        let said = start_notice(Some(&crate::agreement::ready_line(None)));
        assert!(said.starts_with("Thanks! One more thing. From now on, I'll start"), "{said}");
        assert!(said.ends_with("just tell me, any time. What can I help with?"), "{said}");
        assert!(start_notice(None).starts_with("Just so you know: from now on, I'll start"));
    }

    #[test]
    fn hears_go_to_sleep() {
        for yes in ["Pano, go to sleep.", "Go to sleep", "Go back to sleep, please.", "Sleep.", "Pano, take a nap.", "Okay, go to sleep now."] {
            assert!(asks_sleep(yes), "{yes:?}");
        }
        for no in ["Turn off.", "Stop listening.", "I can't sleep.", "Open the sleep app", "Put the computer to sleep.", "How did you sleep?"] {
            assert!(!asks_sleep(no), "{no:?}");
        }
    }
}
