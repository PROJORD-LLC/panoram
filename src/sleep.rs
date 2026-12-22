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
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Only the start of each stretch of speech is checked for the name: "Hey Pano" takes about a
/// second, and the detector adds a little sound before it.
const HEAD_S: f32 = 2.0;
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

/// The name detector: Whisper on the processor, for the start of each stretch of speech.
pub struct Detector {
    stt: Stt,
    /// What the last check heard, for `--wake-check` only (never logged while asleep).
    heard: String,
}

impl Detector {
    pub fn load() -> Result<Detector> {
        let dir = crate::config::models_dir().join("whisper-base.en");
        if !dir.join("tokenizer.json").exists() {
            bail!("the speech model isn't downloaded yet");
        }
        Ok(Detector { stt: Stt::load_with(&dir, Runner::EngineCpu)?, heard: String::new() })
    }

    /// Checks the first [`HEAD_S`] seconds of `pcm16` (16 kHz mono) for the name.
    pub fn check(&mut self, pcm16: &[f32]) -> Check {
        let head = &pcm16[..pcm16.len().min((HEAD_S * 16_000.0) as usize)];
        let text = {
            let _hint = hint();
            match self.stt.transcribe(head) {
                Ok(t) => t,
                Err(_) => return Check::Other,
            }
        };
        self.heard.clone_from(&text);
        if self.stt.no_speech_prob() >= ears::NO_SPEECH_MAX || whisper::is_hallucination(&text) {
            return Check::Other;
        }
        match after_name(&text) {
            Some(rest) => Check::Name { rest },
            None => Check::Other,
        }
    }

    /// The whole of `pcm16`, with the speech model's usual hint: what was asked after the name.
    pub fn full(&mut self, pcm16: &[f32]) -> Result<String> {
        self.stt.transcribe(pcm16)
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
    /// Escape was pressed: Panoram turns off.
    Escape,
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
                if let Ok(mut slot) = woke.lock() {
                    slot.get_or_insert(w);
                }
                ctx.request_repaint();
            }
        };
        // Escape turns Panoram off here too, as everywhere.
        {
            let (running, end) = (running.clone(), end.clone());
            crate::hotkey::watch_escape(running.clone(), move || {
                running.store(false, Ordering::Relaxed);
                end(Woke::Escape);
            });
        }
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
    let device = cpal::default_host().default_input_device().ok_or_else(|| anyhow!("no microphone found"))?;
    let supported = device.default_input_config()?;
    let format = supported.sample_format();
    let config = supported.config();
    let channels = config.channels as usize;
    let rate = config.sample_rate as usize;
    let (tx, rx) = crossbeam_channel::unbounded::<Vec<f32>>();
    let stream = match format {
        cpal::SampleFormat::F32 => device.build_input_stream(
            config.clone(),
            move |d: &[f32], _: &_| {
                let _ = tx.send(ears::to_mono(d.iter().copied(), channels));
            },
            |e| eprintln!("audio stream error: {e}"),
            None,
        )?,
        cpal::SampleFormat::I16 => device.build_input_stream(
            config.clone(),
            move |d: &[i16], _: &_| {
                let _ = tx.send(ears::to_mono(d.iter().map(|&s| s as f32 / 32768.0), channels));
            },
            |e| eprintln!("audio stream error: {e}"),
            None,
        )?,
        cpal::SampleFormat::U16 => device.build_input_stream(
            config.clone(),
            move |d: &[u16], _: &_| {
                let _ = tx.send(ears::to_mono(d.iter().map(|&s| (s as f32 - 32768.0) / 32768.0), channels));
            },
            |e| eprintln!("audio stream error: {e}"),
            None,
        )?,
        other => bail!("unsupported microphone sample format {other:?}"),
    };
    stream.play()?;
    let meter = VoiceMeter::new();
    let mut waking = Waking::default();
    let pitched = std::cell::Cell::new(0usize);
    ears::vad_loop(
        &rx,
        rate,
        running,
        &meter,
        |_| {},
        |_, _, has_pitch| pitched.set(pitched.get() + has_pitch as usize),
        |_: &[f32]| {},
        |utterance, last_chance| {
            let voiced = pitched.replace(0);
            let pcm16 = ears::resample_to_16k(utterance, rate);
            match waking.next(&mut detector, &pcm16, voiced, last_chance) {
                Step::Ignore => true,
                Step::OpenBar => {
                    // The bar opens the moment the name is heard; the rest of the request may
                    // still be coming.
                    let bar = Arc::new(Overlay::show(meter.clone(), ui.captions()));
                    waking.bar = Some(bar);
                    crate::chime::play(crate::chime::Sound::Start);
                    false
                }
                Step::Wake(text) => {
                    let bar = waking.bar.take().unwrap_or_else(|| Arc::new(Overlay::show(meter.clone(), ui.captions())));
                    // Waking takes Pano's name, which any voice may use even with the voice print
                    // on (voiceprint.rs), so there's no voice to check here.
                    let first = text.map(|text| Heard { text, audio: pcm16, over_pano: false, talked_over: false, doubtful: false, mine: None });
                    ui.log("Heard Pano's name: awake.");
                    running.store(false, Ordering::Relaxed);
                    end(Woke::Name { bar: (bar, meter.clone()), first });
                    true
                }
            }
        },
    );
    drop(stream);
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

/// `Panoram --wake-check [folder]`: Pano's own voices saying the name and near-misses, and any
/// real recordings in `folder` (none of which say the name), through the name detector. Says how
/// often it woke when it should and when it shouldn't, and how long each check took.
pub fn wake_check(folder: &str) -> Result<String> {
    // Pano's voices take minutes to say them all: kept in Panoram's folder after the first run.
    let cache = crate::config::app_dir().join("test-wake");
    let mut clips = Vec::new();
    if cache.is_dir() {
        for entry in std::fs::read_dir(&cache)? {
            let path = entry?.path();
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
    let mut detector = Detector::load()?;
    // The first run warms up; it isn't counted.
    let _ = detector.check(&clips[0].pcm16);
    let (mut woke, mut should, mut false_wakes, mut shouldnt) = (0, 0, 0, 0);
    let mut times = Vec::new();
    let mut out = String::new();
    use std::fmt::Write as _;
    for (i, c) in clips.iter().enumerate() {
        if i % 25 == 0 {
            eprintln!("checking clip {i}");
        }
        let t = Instant::now();
        let got = matches!(detector.check(&c.pcm16), Check::Name { .. });
        times.push(t.elapsed().as_secs_f32() * 1000.0);
        if c.should_wake {
            should += 1;
            woke += got as usize;
        } else {
            shouldnt += 1;
            false_wakes += got as usize;
        }
        if got != c.should_wake {
            let _ = writeln!(out, "WRONG  {}  (woke: {got}, heard {:?})", c.label, detector.heard);
        }
    }
    times.sort_by(f32::total_cmp);
    let pct = |a: usize, b: usize| if b == 0 { 0.0 } else { a as f32 * 100.0 / b as f32 };
    let _ = writeln!(out, "Woke for the name: {woke}/{should} ({:.1}%)", pct(woke, should));
    let _ = writeln!(out, "Woke without it: {false_wakes}/{shouldnt} ({:.1}%)", pct(false_wakes, shouldnt));
    let _ = writeln!(
        out,
        "Each check: median {:.0} ms, slowest tenth from {:.0} ms, slowest {:.0} ms (processor)",
        times[times.len() / 2],
        times[times.len() * 9 / 10],
        times[times.len() - 1]
    );
    Ok(out)
}

/// `Panoram --wake-bench`: how much processor time listening for the name takes while people
/// talk nearby. A two-minute stretch of ordinary talk (Pano's own voices, sentences with short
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
    let mut detector = Detector::load()?;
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
    Ok(format!(
        "{seconds:.0} s of talk: {stretches} stretches of speech, {checked} checked for the name, {wakes} false wakes.\n\
         Processing took {wall:.1} s of time and {cpu:.1} s of processor time: {:.1}% of one core while people talk \
         ({:.1}% of this computer's {} threads).",
        cpu * 100.0 / seconds,
        cpu * 100.0 / seconds / threads() as f32,
        threads()
    ))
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
        Some(Woke::Escape) => "Escape ended it",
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
    let data = (samples.len() * 2) as u32;
    let mut b = Vec::with_capacity(44 + data as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    for v in [16u32.to_le_bytes(), [1, 0, 1, 0], 16_000u32.to_le_bytes(), 32_000u32.to_le_bytes(), [2, 0, 16, 0]] {
        b.extend_from_slice(&v);
    }
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data.to_le_bytes());
    for &s in samples {
        b.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes());
    }
    std::fs::write(path, b)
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

// ---------------------------------------------------------------------------------------------
// Pano's lines (drafts for the owner)

/// The question that ends the line said when setup is done (agreement.rs `ready_line`).
const READY_QUESTION: &str = "So, what should we start with?";

/// Said once, at the end of first setup (or at the first start of a copy updated from before
/// this existed), before Panoram is set to start with the computer. Goes before the setup's last
/// question when `greeting` ends with it, so Pano ends on the question.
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
        assert!(said.ends_with("just tell me, any time. So, what should we start with?"), "{said}");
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
