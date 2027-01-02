//! Tier 2 "Ears" (audio half): an always-on microphone listener. A simple energy-based voice
//! activity detector cuts speech into utterances, and local Whisper transcribes each one. Silence
//! costs nothing; only finished utterances move on to the router.

use crate::meter::{self, VoiceMeter};
use crate::voice::Echo;
use crate::ui_state::UiHandle;
use crate::whisper::{self, Stt};
use anyhow::{anyhow, Result};
use cpal::traits::{DeviceTrait, StreamTrait};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub(crate) const FRAME_MS: usize = 30;
const START_FRAMES: usize = 3; // ~90 ms of voice to open an utterance
/// How far over the room's noise a frame's loudness must be to open an utterance, and to keep
/// one going. Copied in projord-ai training/wake/audio.py.
const START_OVER_NOISE: f32 = 3.0;
const KEEP_OVER_NOISE: f32 = 1.8;
/// Frames with a voice's steady pitch (about 120 ms) before the bubble shows: a tap on the mic, a
/// door or a cough is loud but has no pitch, so it doesn't raise the bubble.
const TALKING_FRAMES: usize = 4;
/// How far above the speakers' leftover sound (aec.rs `echo_left`) a frame must be to count as
/// a voice starting.
const ECHO_MARGIN: f32 = 2.0;
/// Above this "no speech" likelihood from Whisper, a transcript is a sound, not words. Real
/// speech rates about 0.00 to 0.01; taps on the mic rated 0.70 to 0.93 in testing.
pub(crate) const NO_SPEECH_MAX: f32 = 0.5;
/// Up to this, a sound may still be quiet or short words: a real "What was that?" rated 0.62.
/// Such sounds are passed on only while [`take_doubtful`] is on, marked [`Heard::doubtful`].
const DOUBTFUL_MAX: f32 = 0.85;

/// Whether sounds Whisper isn't sure are words are passed on (marked doubtful) rather than dropped.
static TAKE_DOUBTFUL: AtomicBool = AtomicBool::new(false);

/// Turned on only while the terms are being asked, where a doubtful sound can at most repeat them.
pub fn take_doubtful(on: bool) {
    TAKE_DOUBTFUL.store(on, Ordering::Relaxed);
}
// When an utterance ends is decided by turn_wait.rs (plan AC): from the chance the person has
// finished, their own pauses and what's going on, with no fixed silence.
const PREROLL_MS: usize = 300;
thread_local! {
    /// When the person last spoke, as of the utterance being handed over (latency.rs).
    static SPOKE_UNTIL: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) };
}

/// When the utterance being handled ended: its last voiced frame.
fn spoke_until() -> std::time::Instant {
    SPOKE_UNTIL.with(|c| c.get()).unwrap_or_else(std::time::Instant::now)
}
/// Quiet frames (1.2 s) after which Pano, held for a sound that was never written out (too
/// short), carries on.
const HELD_QUIET_FRAMES: usize = 40;

/// Pano went quiet for a sound over it (interrupt.rs) and waits to know whether it was words.
/// It carries on by itself only after a sound that never became something to write out: too short
/// to open an utterance, or dropped as too short. While an utterance is still open (the person
/// paused mid-sentence and the turn hasn't ended), the quiet doesn't count: its transcript decides
/// (`settle`). Counting that quiet made Pano carry on with its sentence over the owner's words
/// (Dec 26, 2026, 20:20:13).
#[derive(Default)]
struct HeldWait {
    quiet: usize,
}

impl HeldWait {
    /// One frame while held: true when Pano should carry on.
    fn frame(&mut self, voiced: bool, under_way: bool) -> bool {
        if voiced || under_way {
            self.quiet = 0;
            return false;
        }
        self.quiet += 1;
        self.quiet >= HELD_QUIET_FRAMES
    }

    fn reset(&mut self) {
        self.quiet = 0;
    }
}
const MIN_UTTERANCE_MS: usize = 400;
pub(crate) const MAX_UTTERANCE_S: usize = 20;
/// With the voice print on, whose voice it is is worked out from the first this-much of a longer
/// stretch of speech while it's still being said, so it's done before the transcription starts
/// and doesn't share the graphics card with it (voiceprint.rs). Shorter ones are checked at the end.
const EARLY_CHECK_MS: usize = 2300;
/// Where the end-of-turn model's chance (turn_end.rs) best splits finished from unfinished turns,
/// on its held-out test set in Panoram's eight languages (3,174 clips, about half finished and half
/// broken off, 1,161 of them people and the rest speech synthesis; projord-ai
/// training/turn_end/export.py measure): of thresholds 0.1 to 0.9, the fewest wrong calls on every
/// clip (5.2%) and on people only (3.5%). Only a starting point: turn_wait.rs reads a chance here
/// as even odds before it knows the person, and their own outcomes move it from there.
pub const FINISHED_FROM: f32 = 0.65;

/// A sound rated as no speech that came out as the start of Whisper's prompt is still taken as
/// words when at least this much of it has a voice's pitch (a tap or a thud has almost none).
const PROMPT_WORDS_VOICED_MS: usize = 200;
/// From this "no speech" rating, words from the start of Whisper's prompt ("Click.", "Open.")
/// are checked as a possible sound too. The owner's mouse clicks came out as "Click." rated 0.26
/// to 0.49 and started tasks; real "Stop." and "Click." rated 0.00 to 0.11 (Dec 22-23, 2026).
const PROMPT_WORDS_NO_SPEECH: f32 = 0.2;

/// Whether these are words from the start of Whisper's prompt with a rating doubtful enough to
/// be a click or a tap ([`PROMPT_WORDS_NO_SPEECH`]). Never a stop: a noise heard as "Stop."
/// can only stop something, and a real one must never wait or be dropped.
fn doubtful_prompt_words(heard: &str, no_speech: f32) -> bool {
    no_speech >= PROMPT_WORDS_NO_SPEECH
        && !crate::router::is_stop_phrase(heard)
        && whisper::from_prompt(&crate::router::collapse_repeats(heard))
}

/// Whether a transcript is checked as a possible sound ([`is_sound`]) before it's taken as words.
/// `rated_sound`: Whisper rated it as no speech, and doubtful sounds aren't being passed on.
pub(crate) fn check_as_sound(heard: &str, no_speech: f32, rated_sound: bool) -> bool {
    !heard.trim().is_empty() && (rated_sound || whisper::repeats_prompt(heard) || (no_speech < NO_SPEECH_MAX && doubtful_prompt_words(heard, no_speech)))
}

/// How much of a sound (16 kHz) has a voice's pitch, in ms, by 30 ms frames.
pub(crate) fn voiced_ms(pcm16: &[f32]) -> usize {
    const FRAME: usize = 480;
    pcm16
        .chunks_exact(FRAME)
        .filter(|f| {
            let rms = (f.iter().map(|s| s * s).sum::<f32>() / FRAME as f32).sqrt();
            rms > 0.003 && meter::estimate_pitch(f, 16_000).is_some()
        })
        .count()
        * 30
}

/// How long a stretch of a spoken word stays loud, at the least: a syllable's vowel holds near
/// its loudest for well over this, while a click or a tap is loud for a frame or two and then
/// falls away.
const SUSTAINED_MS: usize = 60;

/// The longest stretch of the sound that stays loud, in ms, by 10 ms frames: near its loudest
/// frame (within 12 dB, as a vowel holds; a room's ringing after a click falls further) and
/// clearly over the quiet around it (twice the quietest tenth's level).
/// Measured on the sound itself, whatever words it came out as: mouse clicks heard as "Click."
/// and taps heard as "Touch." passed every check on the words and their pitch (a click's ringing
/// measured "voiced 300 ms"; Dec 23 and 27, 2026).
pub(crate) fn sustained_ms(pcm16: &[f32]) -> usize {
    const FRAME: usize = 160;
    let rms: Vec<f32> = pcm16.chunks_exact(FRAME).map(|f| (f.iter().map(|s| s * s).sum::<f32>() / FRAME as f32).sqrt()).collect();
    if rms.is_empty() {
        return 0;
    }
    let peak = rms.iter().copied().fold(0.0f32, f32::max);
    let mut sorted = rms.clone();
    sorted.sort_by(f32::total_cmp);
    let floor = sorted[sorted.len() / 10];
    let loud = (peak * 0.25).max(floor * 2.0).max(0.002);
    let (mut run, mut best) = (0usize, 0usize);
    for r in rms {
        run = if r >= loud { run + 1 } else { 0 };
        best = best.max(run);
    }
    best * 10
}

/// A sound with no stretch that stays loud as a spoken word's does ([`SUSTAINED_MS`]): a click,
/// a tap or a thud, whatever words it came out as. Never a stop: a noise heard as "Stop." can only
/// stop something, and a real one must never be dropped.
pub(crate) fn impulsive(pcm16: &[f32], heard: &str) -> bool {
    !crate::router::is_stop_phrase(heard) && sustained_ms(pcm16) < SUSTAINED_MS
}

/// Whether what Whisper heard is a sound rather than words. Its "no speech" rating decides,
/// except when the words are the start of its prompt ("Open Chrome.", "Click."): a tap on the mic
/// comes out as those with a high rating, and so, now and then, may someone really saying them
/// (rated 0.72 to 0.96 in the owner's logs). Those count as words only when the sound has a
/// voice's pitch for long enough and, heard again without the prompt, still starts with the same
/// word; a tap or a rustle comes out as something else ("So", "Pfft") or as nothing.
/// A longer copy of the prompt ([`whisper::repeats_prompt`]) is heard again that way even when
/// rated as speech, since noise rated 0.47 once came out as a whole sentence of it.
pub(crate) fn is_sound(stt: &mut Stt, pcm16: &[f32], heard: &str, no_speech: f32) -> bool {
    if impulsive(pcm16, heard) {
        return true;
    }
    if no_speech < NO_SPEECH_MAX && !doubtful_prompt_words(heard, no_speech) {
        return whisper::repeats_prompt(heard) && !heard_again_same(stt, pcm16, heard);
    }
    if !whisper::from_prompt(&crate::router::collapse_repeats(heard)) || voiced_ms(pcm16) < PROMPT_WORDS_VOICED_MS {
        return true;
    }
    !heard_again_same(stt, pcm16, heard)
}

/// How long a short polite word ("thanks") must have a voice's pitch to be taken as said.
const POLITE_VOICED_MS: usize = 250;

/// A short word Whisper also invents from noise ("Thanks.", "Okay."), taken as said when Whisper
/// rated the sound as speech and either it's a polite word with a voice's pitch long enough (a
/// "thanks" to Pano was dropped as noise every time, Dec 22, 2026), or one of Pano's timers or
/// alarms is ringing (`ringing`). A ring waits for the person to speak to Pano, and the routers
/// judge whether they did with the ring in their requests: the owner's "Okay." to a ringing timer, rated 0.16, was
/// dropped here and the ring kept going (Dec 26, 2026). A sound Whisper rated as no speech, or
/// wrote as a note ("[Music]"), stays out either way.
fn said_plainly(heard: &str, pcm16: &[f32], no_speech: f32, ringing: bool) -> bool {
    let t = heard.trim_start();
    let note = t.is_empty() || t.starts_with('[') || t.starts_with('(');
    no_speech < NO_SPEECH_MAX && !note && (ringing || (whisper::is_polite_word(heard) && voiced_ms(pcm16) >= POLITE_VOICED_MS))
}

/// Whether words heard over Pano's voice are a stop the person said: a stop phrase
/// (router.rs `is_stop_phrase`) that isn't only words Pano itself just said.
pub(crate) fn stop_over_pano(heard: &str, pano_said: &[String]) -> bool {
    crate::router::is_stop_phrase(heard) && !crate::voice::only_said_words(heard, pano_said)
}

/// Said over Pano, but the person's own words: with Pano's words taken out, at least two words are
/// left that Pano didn't say. Its own voice coming back is only its words; "No, call me Muhammad"
/// said over "Should I call you Jordan?" was dropped as Pano's voice (Dec 25, 2026).
pub(crate) fn own_words_over_pano(heard: &str, pano_said: &[String]) -> bool {
    let left = crate::voice::strip_echo(heard, pano_said);
    let words = left.split_whitespace().filter(|w| w.chars().any(char::is_alphanumeric)).count();
    words >= 2 && !crate::voice::only_said_words(&left, pano_said)
}

/// Whether the sound, heard again without Whisper's prompt, starts with the same word.
fn heard_again_same(stt: &mut Stt, pcm16: &[f32], heard: &str) -> bool {
    let first = |t: &str| {
        t.split_whitespace()
            .next()
            .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase())
            .unwrap_or_default()
    };
    match stt.transcribe_plain(pcm16) {
        Ok(plain) => !whisper::is_hallucination(&plain) && first(&plain) == first(heard),
        Err(_) => false,
    }
}

/// What was heard: the words, and the sound they came from.
pub struct Heard {
    pub text: String,
    /// The sound, 16 kHz mono (kept for the terms agreement's record, agreement.rs).
    pub audio: Vec<f32>,
    /// It started while Panoram was speaking (or just after), so Panoram's own voice may be in it.
    pub over_pano: bool,
    /// Over Pano, but the person stopped it by talking over it (interrupt.rs): their words, with
    /// Pano's own taken out. Agreeing to anything still never counts over Pano.
    pub talked_over: bool,
    /// Whisper wasn't sure it was words at all (see [`take_doubtful`]). Never an answer that
    /// changes anything.
    pub doubtful: bool,
    /// With the voice print on (voiceprint.rs): whether this was the person's voice. None when
    /// it's off or couldn't be told.
    pub mine: Option<bool>,
    /// The computer was playing sound while it was said (playback.rs). None when the speakers
    /// can't be recorded here. A signal for the router on this computer (local_router.rs).
    pub computer_sound: Option<bool>,
    /// The language it was heard in, once Pano follows the language each sentence is said in
    /// (lang/mod.rs `hear_in`). None: the conversation's, as before.
    pub lang: Option<&'static crate::lang::Language>,
    /// Language detection was unsure which language it was said in (lang/mod.rs `second_try`),
    /// and hearing it again in the next likeliest didn't settle it ([`settled`]).
    pub unsure_lang: bool,
    /// When it was heard: something not handled within [`STALE`] is dropped (engine.rs).
    pub at: std::time::Instant,
    /// When the person stopped talking, the utterance closed and its words were ready, for the
    /// answer's timing (latency.rs).
    pub timing: crate::latency::Timing,
}

/// Heard again in two languages ([`crate::whisper::Stt::transcribe_in`]), whether the clearer
/// transcript settles what was said: both give the same words (a name, "YouTube"), or the clearer
/// is clear enough itself and clearer than the other by a margin. Clarity is Whisper's average
/// log-probability per token (0 is certain).
pub fn settled(a: &str, clear_a: f32, b: &str, clear_b: f32) -> bool {
    let words = |t: &str| t.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    if !words(a).is_empty() && words(a) == words(b) {
        return true;
    }
    let (best, other) = if clear_a >= clear_b { (clear_a, clear_b) } else { (clear_b, clear_a) };
    best >= CLEAR_ENOUGH && best - other >= CLEAR_MARGIN
}

/// Whether what was heard is too doubtful to act on, so Pano asks again (engine.rs): its language
/// still unsure after hearing it in two ([`settled`]), or Whisper unsure it was words at all
/// ([`Heard::doubtful`]) while it was said over Pano's voice. Said over Pano alone isn't: that's
/// how people stop Pano or change what they asked.
pub fn too_doubtful(unsure_lang: bool, over_pano: bool, no_speech_doubt: bool) -> bool {
    unsure_lang || (no_speech_doubt && over_pano)
}

/// See [`settled`]. Measured on 550 spoken clips in Pano's 8 languages (Dec 26, 2026,
/// `lang::calibration::second_try_measure`): 76 were heard again; English said with an accent
/// settled right in 21 of 23 and wrong in none; sentences in the other languages that Whisper
/// mostly hears as English settled wrong in 1 of 44 (6 at -0.6 and 0.2), and the rest are asked again.
const CLEAR_ENOUGH: f32 = -0.5;
const CLEAR_MARGIN: f32 = 0.3;

/// Something heard and not handled within this long is dropped rather than acted on late: an
/// utterance handed back from a question, or one queued while Pano was busy.
pub const STALE: Duration = Duration::from_secs(30);

impl Heard {
    /// What the router's phrase for one of Pano's controls, or a wake word's request, is heard as.
    pub fn said_now(text: String) -> Self {
        Heard { text, audio: Vec::new(), over_pano: false, talked_over: false, doubtful: false, mine: None, computer_sound: None, lang: None, unsure_lang: false, at: std::time::Instant::now(), timing: crate::latency::Timing::now() }
    }

    /// Heard longer ago than [`STALE`].
    pub fn stale(&self) -> bool {
        self.at.elapsed() > STALE
    }
}

/// Told once, when the ears start, whether the computer's own sound can be recorded (engine.rs:
/// where it can't, Pano says so once).
pub static HEARS_COMPUTER: std::sync::Mutex<Option<std::sync::mpsc::Sender<bool>>> = std::sync::Mutex::new(None);

/// What Pano says, once on a computer, where other apps' sound can't be taken out of what it hears.
pub const OWN_SOUND_ONLY: &str = "On this computer I can only filter my own sounds out of what I hear, not other apps', so a video or call playing out loud may reach me.";

pub fn spawn(
    running: Arc<AtomicBool>,
    echo: Arc<Echo>,
    out: Sender<Heard>,
    ui: UiHandle,
    voice: Arc<VoiceMeter>,
) {
    std::thread::Builder::new()
        .name("ears".into())
        .spawn(move || {
            if let Err(e) = run(&running, &echo, &out, &ui, &voice) {
                ui.error(format!("Microphone stopped: {e:#}"));
                ui.status("Microphone/speech error: see log");
            }
        })
        .expect("spawn ears thread");
}

/// The microphone as Panoram listens to it, awake (here) or asleep (sleep.rs): mono chunks on
/// `rx` at `rate`, with what the speakers play taken out first (aec.rs) where it can be recorded.
/// It moves to another microphone or speakers when they're picked (audio_devices.rs `hold`),
/// and `rx` carries on from the new ones.
pub(crate) struct Mic {
    pub rx: Receiver<Vec<f32>>,
    pub rate: usize,
    /// What the speakers play, when it can be recorded: the canceller's reference, and what
    /// transcriptions are checked against.
    pub playback: Option<crate::playback::Playback>,
    /// Closing it (dropping) stops the microphone.
    pub held: crate::audio_devices::Held,
}

/// Opens the default microphone and starts it.
pub(crate) fn open_mic() -> Result<Mic> {
    let (tx, rx) = crossbeam_channel::unbounded::<Vec<f32>>();
    // Also record what the speakers play: the echo canceller takes it out of the microphone's
    // sound (aec.rs), and what's left is checked against it again after transcription.
    let pb = crate::playback::Playback::unopened();
    let first_heard: Arc<Mutex<Option<bool>>> = Arc::default();
    let heard = first_heard.clone();
    let p = pb.clone();
    let held = crate::audio_devices::hold("microphone", crate::audio_devices::On::Both, move |lost| {
        let playback = p.open(lost).ok();
        let first = {
            let mut h = heard.lock().unwrap_or_else(|e| e.into_inner());
            let first = h.is_none();
            h.get_or_insert(playback.is_some());
            first
        };
        if first {
            if let Some(tell) = HEARS_COMPUTER.lock().ok().and_then(|mut t| t.take()) {
                let _ = tell.send(playback.is_some());
            }
        }
        let mic = mic_stream(&p, playback.is_some(), &tx, lost)?;
        Ok((playback, mic))
    })
    .map_err(|e| anyhow!(e))?;
    let heard = first_heard.lock().unwrap_or_else(|e| e.into_inner()).unwrap_or(false);
    if heard {
        crate::playback::share(&pb);
    }
    Ok(Mic { rx, rate: crate::aec::OUT_RATE, playback: heard.then_some(pb), held })
}

/// One stream on the microphone in use, its sound cleaned by a canceller of its own and sent on
/// `tx`: against what `pb` records of the speakers when `hears` them, or Panoram's own sound.
fn mic_stream(pb: &crate::playback::Playback, hears: bool, tx: &Sender<Vec<f32>>, lost: &crate::audio_devices::Lost) -> Result<cpal::Stream, String> {
    let device = crate::audio_devices::input().ok_or("no microphone found")?;
    let supported = device.default_input_config().map_err(|e| e.to_string())?;
    let format = supported.sample_format();
    let config = supported.config();
    let channels = config.channels as usize;
    let mic_rate = config.sample_rate as usize;
    // The microphone's chunks go to the canceller stamped, and the cleaned sound comes out at its
    // rate. It ends with this stream.
    let (raw_tx, raw_rx) = crossbeam_channel::unbounded::<(std::time::Instant, Vec<f32>)>();
    // Where the speakers can't be recorded, Panoram's own sound is the reference instead
    // (playback.rs `own`): at least its voice, chimes and clips are taken out.
    let (reference, ref_rate) = if hears { (pb.subscribe(), pb.rate()) } else { (crate::playback::own::subscribe(), crate::playback::own::RATE) };
    crate::aec::spawn(raw_rx, mic_rate, reference, ref_rate, tx.clone());
    let deliver = move |mono: Vec<f32>| {
        let _ = raw_tx.send((std::time::Instant::now(), mono));
    };

    let stream = match format {
        cpal::SampleFormat::F32 => {
            let deliver = deliver.clone();
            device.build_input_stream(
                config.clone(),
                move |d: &[f32], _: &_| deliver(to_mono(d.iter().copied(), channels)),
                crate::audio_devices::lost_on(lost, "microphone"),
                None,
            )
        }
        cpal::SampleFormat::I16 => {
            let deliver = deliver.clone();
            device.build_input_stream(
                config.clone(),
                move |d: &[i16], _: &_| deliver(to_mono(d.iter().map(|&s| s as f32 / 32768.0), channels)),
                crate::audio_devices::lost_on(lost, "microphone"),
                None,
            )
        }
        cpal::SampleFormat::U16 => device.build_input_stream(
            config.clone(),
            move |d: &[u16], _: &_| deliver(to_mono(d.iter().map(|&s| (s as f32 - 32768.0) / 32768.0), channels)),
            crate::audio_devices::lost_on(lost, "microphone"),
            None,
        ),
        other => return Err(format!("unsupported microphone sample format {other:?}")),
    }
    .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}

fn run(
    running: &AtomicBool,
    echo: &Echo,
    out: &Sender<Heard>,
    ui: &UiHandle,
    voice: &VoiceMeter,
) -> Result<()> {
    // The multilingual model, which also names each sentence's language (lang/mod.rs), heard
    // first in the default language; see whisper.rs `hearing_dir`.
    let lang = crate::lang::default();
    // Nothing is heard yet: a newer hearing version from Projord goes into use (updates.rs).
    crate::updates::take(&crate::updates::HEARING);
    let dir = whisper::ready()?;
    // Pano's setup model, with the speech model's download (nothing without a release).
    if let Err(e) = crate::router_model::ready() {
        crate::logs::append("router model", &format!("not downloaded: {e:#}"));
    }
    if !running.load(Ordering::Relaxed) {
        return Ok(());
    }
    ui.status("Loading speech model");
    let mut stt = match Stt::load(&dir) {
        Ok(s) => s,
        // A newer version that doesn't load: back to the shipped one.
        Err(e) if crate::updates::active(&crate::updates::HEARING).is_some() => {
            crate::updates::refuse(&crate::updates::HEARING, &e);
            Stt::load(&whisper::ready()?)?
        }
        Err(e) => return Err(e),
    };
    stt.set_language(lang)?;

    let Mic { rx, rate, playback, held } = open_mic()?;
    if playback.is_some() {
        ui.log("Also listening to this computer's own sound, to take it out of what the microphone hears.");
    } else {
        ui.log("Can't hear this computer's own sound here, so a voice in a video could be taken for a command.");
    }
    ui.log("Listening. Speech is transcribed on this computer.");
    ui.status("Listening");

    // Keeps the graphics card at full speed while someone talks, so their words are transcribed
    // without waiting for it to wake (neural/awake.rs). None when speech runs on the processor.
    // Not while a game is using the card: it keeps the card awake already, so pulses would only
    // cost it frames. Checked once as each stretch of speech starts.
    let awake = stt.awake();
    let game = std::cell::Cell::new(false);
    let wake = |starting: bool| {
        let Some(a) = &awake else { return };
        if starting {
            game.set(card_busy_with_game());
        }
        if !game.get() {
            a.poke();
        }
    };
    // Stopping Pano when someone talks over it (interrupt.rs).
    let mut watch = crate::interrupt::Watch::default();
    // When someone last talked over Pano and stopped it: what they said is theirs, not its echo.
    let talked_over_at: std::cell::Cell<Option<std::time::Instant>> = std::cell::Cell::new(None);
    // Pano went quiet for a sound and holds the rest of what it was saying until the sound is
    // written out: words drop it, a laugh or any other sound lets it carry on (interrupt.rs).
    // A wheezing laugh stopped it for good (Dec 21, 2026).
    let carried_on = std::cell::Cell::new(false);
    let settle = |words: bool, what: &str| {
        let Some(ctl) = echo.control() else { return };
        if !ctl.held() {
            return;
        }
        if words {
            echo.cut();
            ctl.drop_held();
        } else {
            ctl.carry_on();
            carried_on.set(true);
            ui.log(format!("Not words ({what}): Pano carries on"));
        }
    };
    let mut held_wait = HeldWait::default();
    let on_frame = |rms: f32, voiced: bool, pitched: bool, under_way: bool| {
        if !echo.speaking() {
            // Faded down for a sound when a piece of speech ended: the next one plays at full
            // volume, not at the faded level (it sounded as if Pano stopped).
            if watch.ducked() {
                if let Some(ctl) = echo.control() {
                    ctl.fade_to(1.0, 0.0);
                }
            }
            watch.reset();
            return;
        }
        let Some(ctl) = echo.control() else { return };
        // Held for a sound too short to be written out: once it's quiet, Pano carries on.
        if ctl.held() && held_wait.frame(voiced, under_way) {
            settle(false, "a short sound");
        }
        if carried_on.take() {
            watch.reset();
            held_wait.reset();
        }
        let now = std::time::Instant::now();
        let played = ctl.played_around(now - Duration::from_millis(330), Duration::from_millis(330));
        match watch.frame(rms, voiced, pitched, &played, Some(&ctl)) {
            crate::interrupt::Act::Duck => ui.trace("Someone's talking: Pano fades down"),
            crate::interrupt::Act::Resume => ui.trace("Only a noise: Pano carries on"),
            crate::interrupt::Act::Stop(left) => {
                // Held, the rest is kept until the sound is written out (settle).
                if !ctl.held() {
                    echo.cut();
                }
                held_wait.reset();
                talked_over_at.set(Some(now));
                let from = watch.onset.map(|o| o.elapsed() + left).unwrap_or(left);
                ui.log(format!("Interrupted: Pano stops ({:.0} ms from your first sound to silence)", from.as_secs_f32() * 1000.0));
            }
            crate::interrupt::Act::None => {}
        }
    };
    // The voice print's check started while someone is still talking (EARLY_CHECK_MS).
    let early: std::cell::RefCell<Option<crate::voiceprint::Pending>> = std::cell::RefCell::new(None);
    let on_early = |so_far: &[f32]| {
        if crate::voiceprint::on() {
            *early.borrow_mut() = Some(crate::voiceprint::check(&resample_to_16k(so_far, rate)));
        }
    };
    // When each utterance ends (turn_wait.rs): learned from this person's pauses, kept locked on
    // this computer.
    let mut judge = crate::turn_wait::Judge::new(true, rate, crate::turn_wait::finished_chance, || {
        if crate::answering::open().is_some() {
            crate::turn_wait::Kind::Answer
        } else if crate::lanes::count() > 0 || echo.speaking() {
            crate::turn_wait::Kind::Busy
        } else {
            crate::turn_wait::Kind::Talk
        }
    });
    vad_loop(&rx, rate, running, voice, &mut judge, wake, on_frame, on_early, |utterance, _| {
        let closed = std::time::Instant::now();
        let early_check = early.borrow_mut().take();
        // When the words began (the audio ended just now and opens with PREROLL_MS kept from
        // before them), to tell whether Panoram was talking over them. Counting from the
        // pre-roll meant an answer given right after Pano finished was taken as its echo.
        let started = std::time::Instant::now()
            - std::time::Duration::from_secs_f32(utterance.len() as f32 / rate as f32)
            + std::time::Duration::from_millis(PREROLL_MS as u64);
        let pcm16 = resample_to_16k(utterance, rate);
        // Whose voice it is: already under way for a longer stretch, else worked out beside the
        // transcription (nothing when it's off).
        let voice_check = early_check.unwrap_or_else(|| crate::voiceprint::check(&pcm16));
        let began = std::time::Instant::now();
        let mut heard = stt.transcribe(&pcm16);
        let no_speech = stt.no_speech_prob();
        // The language it was heard in, before anything else heard again changes it.
        let mut said_in = (!stt.last_languages.is_empty()).then_some(stt.last_language);
        if let Some(l) = said_in {
            let p = crate::lang::LANGUAGES.iter().position(|x| x.code == l.code).and_then(|i| stt.last_languages.get(i)).copied().unwrap_or(0.0);
            ui.trace(format!("heard in {} ({:.0}% likely)", l.english_name, p * 100.0));
        }
        // Unsure of the language: heard again in the next likeliest of Pano's languages, and the
        // clearer transcript kept (Whisper's own average log-probability per token).
        let mut unsure_lang = false;
        let second = match (&heard, said_in) {
            (Ok(_), Some(l)) => crate::lang::second_try(&stt.last_languages, l, &|| voiced_ms(&pcm16)).map(|o| (l, o)),
            _ => None,
        };
        if let Some((used, other)) = second {
            let again = std::time::Instant::now();
            match (stt.transcribe_in(&pcm16, used), stt.transcribe_in(&pcm16, other)) {
                (Ok((a, clear_a)), Ok((b, clear_b))) => {
                    let take_other = !b.trim().is_empty() && clear_b > clear_a;
                    unsure_lang = !settled(&a, clear_a, &b, clear_b);
                    ui.trace(format!(
                        "unsure of the language: heard again in {} (\"{}\", clarity {clear_a:.2}) and {} (\"{}\", clarity {clear_b:.2}) in {:.2}s; kept {}{}",
                        used.english_name,
                        a.trim(),
                        other.english_name,
                        b.trim(),
                        again.elapsed().as_secs_f32(),
                        if take_other { other.english_name } else { used.english_name },
                        if unsure_lang { ", still unsure" } else { "" }
                    ));
                    if take_other {
                        heard = Ok(b);
                        said_in = Some(other);
                    }
                }
                (Err(e), _) | (_, Err(e)) => ui.trace(format!("couldn't hear it again in another language: {e:#}")),
            }
        }
        ui.trace(format!(
            "transcribed {:.1}s of sound in {:.2}s (no speech {:.2})",
            pcm16.len() as f32 / 16_000.0,
            began.elapsed().as_secs_f32(),
            no_speech
        ));
        // A tap on the mic or a thud comes out as words too, often the start of Whisper's
        // prompt ("Open Chrome."), but Whisper itself rates it as most likely not speech.
        let doubtful = no_speech >= NO_SPEECH_MAX
            && no_speech < DOUBTFUL_MAX
            && TAKE_DOUBTFUL.load(Ordering::Relaxed);
        if let Ok(raw) = &heard {
            let rated_sound = no_speech >= NO_SPEECH_MAX && !doubtful;
            if !raw.trim().is_empty() && impulsive(&pcm16, raw) {
                settle(false, "not speech");
                ui.log(format!(
                    "Ignored a sound that wasn't speech (it came out as \"{}\"; loud for {} ms at most)",
                    raw.trim(),
                    sustained_ms(&pcm16)
                ));
                return true;
            }
            if check_as_sound(raw, no_speech, rated_sound) {
                // Only how long it had a voice's pitch, to tell a tap from quick words later.
                let voiced = voiced_ms(&pcm16);
                if is_sound(&mut stt, &pcm16, raw, no_speech) {
                    settle(false, "not speech");
                    ui.log(format!("Ignored a sound that wasn't speech (it came out as \"{}\"; voiced {voiced} ms)", raw.trim()));
                    return true;
                }
                if rated_sound || doubtful_prompt_words(raw, no_speech) {
                    ui.trace(format!("\"{}\" was rated as no speech, but it had a voice and was heard again the same: taken as words", raw.trim()));
                } else {
                    ui.trace(format!("\"{}\" copies Whisper's prompt, but was heard again the same: taken as words", raw.trim()));
                }
            }
        }
        // It was speech: Panoram is working on it until this utterance is handled.
        let _busy = ui.busy();
        ui.thinking();
        let done = match heard {
            Ok(raw) if !whisper::is_hallucination(&raw) || said_plainly(&raw, &pcm16, no_speech, crate::chime::ringing()) => {
                // Take out anything Panoram itself said that the mic picked up. Not from words
                // that stopped Pano: the talk-over check already told them from its voice, and
                // repeating its own words back ("Switch to the American voice.") was dropped as
                // its echo (Dec 21, 2026).
                // Still, a near copy of one of Pano's own lines is its voice, whatever stopped it:
                // the talk-over check can take Pano's voice for someone's (Dec 23, 2026).
                let stopped_pano = talked_over_at.get().is_some_and(|t| t + Duration::from_millis(PREROLL_MS as u64) >= started);
                let text = if !stopped_pano {
                    echo.strip(&raw, started)
                } else if crate::voice::is_own_line(&raw, &echo.recently_said()) {
                    talked_over_at.set(None);
                    String::new()
                } else {
                    raw.clone()
                };
                // And anything the computer played meanwhile (a video, an ad, a game).
                let text = match &playback {
                    Some(pb) => without_playback(&mut stt, pb, &text, started, ui),
                    None => text,
                };
                if text.trim().is_empty() {
                    settle(false, "this computer's own sound");
                    ui.log(format!("Ignored: \"{}\" came from this computer, not you", raw.trim()));
                    ui.clear_caption();
                    ui.status("Listening");
                    return true;
                }
                if text.trim() != raw.trim() {
                    ui.log(format!("Heard (without my own voice): \"{}\"", text.trim()));
                }
                let text = text.trim().to_string();
                if crate::interrupt::only_sounds(&text) && echo.control().is_some_and(|c| c.held()) {
                    settle(false, &text);
                    ui.clear_caption();
                    return true;
                }
                settle(true, "");
                // Whether they'd finished was weighed while the silence grew, from the chance their
                // voice sounded finished (turn_end.rs), made true for them, and their own pauses
                // (turn_wait.rs): what was said is acted on.
                {
                    let over_pano = echo.overlapped(started);
                    // They stopped Pano by talking over it during these words.
                    let talked_over = over_pano
                        && talked_over_at.get().is_some_and(|t| t + Duration::from_millis(PREROLL_MS as u64) >= started);
                    // A stop said over Pano is always taken, unless it's Pano's own words coming
                    // back: two "Stop."s over "I'm using your mouse and keyboard now." were
                    // dropped while it clicked on (Dec 23, 2026).
                    let talked_over = talked_over || (over_pano && stop_over_pano(&text, &echo.recently_said()));
                    if talked_over && !talked_over_at.get().is_some_and(|t| t + Duration::from_millis(PREROLL_MS as u64) >= started) {
                        ui.log(format!("Taken over Pano's voice: \"{text}\" is a stop"));
                    }
                    let own = over_pano && !talked_over && own_words_over_pano(&text, &echo.recently_said());
                    if own {
                        ui.log(format!("Taken over Pano's voice: \"{text}\" has words Pano didn't say"));
                    }
                    let talked_over = talked_over || own;
                    if over_pano && !talked_over {
                        // Dropped by every step as Pano's own voice: in the log, to tell when it wasn't.
                        ui.log(format!("Heard while Pano was speaking (not taken): \"{text}\""));
                    }
                    // What this computer has learned it mishears, fixed before anything reads it.
                    let text = if over_pano && !talked_over {
                        text
                    } else {
                        let fixed = crate::heard_fixes::next_said(&text);
                        if fixed != text {
                            ui.log(format!("Heard \"{text}\", taken as \"{fixed}\" (learned from before)"));
                            crate::tester::said::heard_as(&text, &fixed);
                        }
                        fixed
                    };
                    let (mine, waited) = voice_check.verdict();
                    if mine.is_some() {
                        // Only how long it held things up: never the score or anything of the voice.
                        ui.trace(format!("voice print checked; waited {:.0} ms after the words", waited.as_secs_f32() * 1000.0));
                    }
                    let timing = crate::latency::Timing { spoke_until: spoke_until(), closed, heard: std::time::Instant::now() };
                    let computer_sound = playback
                        .as_ref()
                        .map(|pb| crate::playback::audible(&pb.between(started - Duration::from_millis(500), std::time::Instant::now())));
                    let _ = out.send(Heard { text, audio: pcm16, over_pano, talked_over, doubtful, mine, computer_sound, lang: said_in, unsure_lang, at: std::time::Instant::now(), timing });
                    true
                }
            }
            Ok(text) => {
                settle(false, "noise");
                if !text.trim().is_empty() {
                    ui.log(format!("Ignored as noise: \"{}\"", text.trim()));
                }
                ui.clear_caption();
                true
            }
            Err(e) => {
                settle(true, "");
                ui.error(format!("Transcription error: {e:#}"));
                ui.clear_caption();
                true
            }
        };
        ui.status("Listening");
        // Between utterances: this one is written out and the next hasn't started, so a newer
        // hearing version that's ready goes into use now (updates.rs). Never during a game.
        if crate::updates::take(&crate::updates::HEARING) {
            match Stt::load(&whisper::hearing_dir()).and_then(|mut s| s.set_language(lang).map(|_| s)) {
                Ok(s) => {
                    stt = s;
                    ui.log("Hearing with a newer speech model from Projord.");
                }
                Err(e) => crate::updates::refuse(&crate::updates::HEARING, &e),
            }
        }
        done
    });
    drop(held);
    Ok(())
}

/// A game is using the graphics card: Panoram is playing one, or the window in front fills the
/// screen.
fn card_busy_with_game() -> bool {
    crate::neural::awake::playing() || crate::desktop::fullscreen_in_front()
}

/// Removes from `heard` the words the computer itself played while it was being said. Transcribes
/// the speakers' audio from the same moment (only if something audible played) and takes out
/// every run of two or more words that also appears there; the user's own words stay.
fn without_playback(
    stt: &mut Stt,
    pb: &crate::playback::Playback,
    heard: &str,
    started: std::time::Instant,
    ui: &UiHandle,
) -> String {
    // A little earlier too: the mic hears the speakers a moment after they play.
    let played = pb.between(started - Duration::from_millis(500), std::time::Instant::now());
    if !crate::playback::audible(&played) {
        return heard.to_string();
    }
    let played_text = match stt.transcribe(&resample_to_16k(&played, pb.rate())) {
        Ok(t) if !t.trim().is_empty() && !whisper::is_hallucination(&t) => t,
        _ => return heard.to_string(),
    };
    let kept = crate::voice::strip_echo(heard, &[played_text.clone()]);
    if kept.trim() != heard.trim() {
        ui.log(format!("Took out sound from this computer: \"{}\"", played_text.trim()));
    }
    kept
}

pub(crate) fn to_mono(samples: impl Iterator<Item = f32>, channels: usize) -> Vec<f32> {
    if channels <= 1 {
        return samples.collect();
    }
    let all: Vec<f32> = samples.collect();
    all.chunks(channels)
        .map(|c| c.iter().sum::<f32>() / c.len() as f32)
        .collect()
}

/// Voice activity detection: a frame is voice when it's louder than the room's noise floor (which
/// adapts) and the speech detector (speaking.rs) hears speech in it, so game sounds, music, taps
/// and thumps don't open an utterance or the bubble, however loud or pitched they are. At a rate
/// other than the detector's, loudness alone decides.
pub(crate) fn vad_loop(
    rx: &Receiver<Vec<f32>>,
    rate: usize,
    running: &AtomicBool,
    voice: &VoiceMeter,
    judge: &mut crate::turn_wait::Judge,
    wake: impl Fn(bool),
    mut on_frame: impl FnMut(f32, bool, bool, bool),
    mut on_early: impl FnMut(&[f32]),
    mut on_utterance: impl FnMut(&[f32], bool) -> bool,
) {
    let early_len = rate * EARLY_CHECK_MS / 1000;
    // Whether this utterance's early part has been handed over yet.
    let mut early_sent = false;
    let frame_len = rate * FRAME_MS / 1000;
    let preroll_len = rate * PREROLL_MS / 1000;
    let mut pending: Vec<f32> = Vec::new();
    let mut preroll: VecDeque<f32> = VecDeque::with_capacity(preroll_len + frame_len);
    let mut speech: Vec<f32> = Vec::new();
    let mut in_speech = false;
    let mut voiced_run = 0usize;
    let mut silent_run = 0usize;
    let mut noise = 0.004f32;
    // Speech kept after an unfinished-sounding sentence, waiting for more.
    let mut held = false;
    let mut pitch = 0.4f32;
    // Pitched frames in the sound so far: enough of them means someone is talking.
    let mut pitched = 0usize;
    let mut detector = if rate == crate::speaking::RATE { crate::speaking::Detector::new() } else { None };
    // When the last frame with a voice in it came (latency.rs).
    let mut last_voiced = std::time::Instant::now();

    while running.load(Ordering::Relaxed) {
        let chunk = match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(c) => c,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        // Locked: nothing heard is kept, and a sentence in progress is dropped (screen_lock.rs).
        if crate::screen_lock::locked() {
            pending.clear();
            preroll.clear();
            speech.clear();
            (in_speech, held, early_sent, voiced_run, silent_run) = (false, false, false, 0, 0);
            continue;
        }
        // A song lookup is listening (song_find/listen.rs): the sound is the tune, not words.
        if crate::song_find::listen::take_mic(&chunk) {
            pending.clear();
            preroll.clear();
            speech.clear();
            (in_speech, held, early_sent, voiced_run, silent_run) = (false, false, false, 0, 0);
            continue;
        }
        pending.extend_from_slice(&chunk);
        while pending.len() >= frame_len {
            let frame: Vec<f32> = pending.drain(..frame_len).collect();
            let rms = (frame.iter().map(|s| s * s).sum::<f32>() / frame_len as f32).sqrt();
            // Hysteresis: it takes clearly raised sound to start an utterance, but quieter sound
            // (trailing consonants, soft word endings) is enough to keep one going. Measured
            // against the room's own noise alone, with no fixed minimum: in a quiet room a voice
            // from across it is well over the noise yet quieter than any fixed bar near the
            // microphone's level for speech close by.
            let threshold = noise * if in_speech { KEEP_OVER_NOISE } else { START_OVER_NOISE };
            let loud = rms > threshold;
            // Speech to the detector: a higher bar to start than to keep going, as for loudness.
            let says = detector.as_mut().is_none_or(|d| {
                d.hear(&frame) >= if in_speech { crate::speaking::KEEP } else { crate::speaking::START }
            });
            let voiced = loud && says;
            let mut has_pitch = false;
            if voiced {
                if let Some(hz) = meter::estimate_pitch(&frame, rate) {
                    pitch = pitch * 0.6 + meter::pitch_norm(hz) * 0.4;
                    pitched += 1;
                    has_pitch = true;
                }
            } else if !in_speech && !held {
                pitched = 0;
            }
            let talking = pitched >= TALKING_FRAMES;
            // Speech under way, or a sentence held for its end: it will be transcribed soon.
            if in_speech || held {
                wake(false);
            }
            // A voice's first sign: loud and pitched, and well above what's left of the speakers'
            // sound (a ring's echo is pitched too, and mustn't count).
            let clear = rms > ECHO_MARGIN * crate::aec::echo_left();
            voice.set(meter::level_from_rms(rms, noise), pitch, talking && (voiced || in_speech), voiced && has_pitch && clear);
            // The last argument: an utterance is open (being said, or waiting for its turn to end).
            on_frame(rms, voiced, has_pitch, in_speech || held);

            if !in_speech {
                // By loudness alone: a loud game that isn't speech mustn't raise the floor a
                // voice has to clear.
                if !loud {
                    noise = (noise * 0.95 + rms * 0.05).clamp(0.0005, 0.05);
                }
                preroll.extend(frame.iter().copied());
                while preroll.len() > preroll_len {
                    preroll.pop_front();
                }
                voiced_run = if voiced { voiced_run + 1 } else { 0 };
                if voiced {
                    last_voiced = std::time::Instant::now();
                }
                if voiced_run >= START_FRAMES {
                    in_speech = true;
                    judge.started(voiced_run);
                    crate::llm::warm_up();
                    crate::projord::warm_if_cold("someone started talking");
                    wake(true);
                    silent_run = 0;
                    if !held {
                        speech.clear();
                        early_sent = false;
                    }
                    // When continuing a held sentence, the new speech is appended to it.
                    held = false;
                    speech.extend(preroll.drain(..));
                } else {
                    judge.quiet_frame();
                    if held && judge.quiet_since_close().is_some_and(|quiet| judge.ended(quiet, &speech)) {
                        // Nothing more came: act on what was said.
                        held = false;
                        judge.held_ended();
                        SPOKE_UNTIL.with(|c| c.set(Some(last_voiced)));
                        on_utterance(&speech, true);
                        speech.clear();
                    }
                }
            } else {
                speech.extend_from_slice(&frame);
                if !early_sent && speech.len() >= early_len {
                    early_sent = true;
                    on_early(&speech);
                }
                if voiced {
                    // Voice back after a pause: a mid-thought one (turn_wait.rs learns it).
                    if silent_run > 0 {
                        judge.resumed(silent_run, &speech);
                    }
                    silent_run = 0;
                    last_voiced = std::time::Instant::now();
                } else {
                    silent_run += 1;
                }
                let too_long = speech.len() >= rate * MAX_UTTERANCE_S;
                if too_long || (silent_run > 0 && judge.ended(silent_run, &speech)) {
                    in_speech = false;
                    voiced_run = 0;
                    pitched = 0;
                    if speech.len() >= rate * MIN_UTTERANCE_MS / 1000 {
                        let last_chance = speech.len() >= rate * MAX_UTTERANCE_S;
                        SPOKE_UNTIL.with(|c| c.set(Some(last_voiced)));
                        judge.closed(silent_run, &speech, last_voiced);
                        if on_utterance(&speech, last_chance) {
                            speech.clear();
                        } else {
                            held = true;
                            judge.held();
                            preroll.clear();
                        }
                    } else {
                        speech.clear();
                    }
                }
            }
        }
    }
}

pub(crate) fn resample_to_16k(input: &[f32], rate: usize) -> Vec<f32> {
    if rate == 16_000 || input.is_empty() {
        return input.to_vec();
    }
    let ratio = rate as f64 / 16_000.0;
    let out_len = (input.len() as f64 / ratio) as usize;
    (0..out_len)
        .map(|i| {
            if ratio > 1.0 {
                // Downsampling: average each output sample's input window (a cheap low-pass
                // that avoids aliasing).
                let start = (i as f64 * ratio) as usize;
                let end = (((i + 1) as f64 * ratio) as usize).clamp(start + 1, input.len());
                let w = &input[start.min(input.len() - 1)..end];
                w.iter().sum::<f32>() / w.len() as f32
            } else {
                let pos = i as f64 * ratio;
                let idx = pos as usize;
                let frac = (pos - idx as f64) as f32;
                let a = input[idx.min(input.len() - 1)];
                let b = input[(idx + 1).min(input.len() - 1)];
                a + (b - a) * frac
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The owner's "Okay." to a ringing timer (Dec 26, 2026: 0.7 s, rated 0.16 no speech) was
    /// dropped as noise. While something rings it goes on to the routers, which judge it with the
    /// ring; a sound rated as no speech, or a note such as "[Music]", still doesn't. With nothing
    /// ringing, a short word needs a voice's pitch long enough, as before.
    #[test]
    fn a_short_word_reaches_the_gate_while_it_rings() {
        let quiet = vec![0.0f32; 16_000 * 7 / 10];
        assert!(whisper::is_hallucination("Okay."));
        assert!(said_plainly("Okay.", &quiet, 0.16, true));
        assert!(!said_plainly("Okay.", &quiet, 0.16, false));
        assert!(!said_plainly("Okay.", &quiet, NO_SPEECH_MAX, true), "rated as no speech");
        assert!(!said_plainly("[Music]", &quiet, 0.0, true));
        assert!(!said_plainly("", &quiet, 0.0, true));
    }

    /// Heard again in two languages: settled only when the clearer is clear enough and clearer
    /// by a margin.
    #[test]
    fn two_hearings_settle_only_when_one_is_clearly_clearer() {
        assert!(settled("a", -0.2, "b", -0.2 - CLEAR_MARGIN - 0.05));
        assert!(settled("a", -0.2 - CLEAR_MARGIN - 0.05, "b", -0.2), "either way round");
        assert!(!settled("a", -0.2, "b", -0.25), "too close");
        assert!(!settled("a", CLEAR_ENOUGH - 0.1, "b", CLEAR_ENOUGH - 2.0), "neither clear enough");
        assert!(settled("YouTube.", -0.9, "YouTube", -0.9), "the same words either way");
        assert!(!settled("", -0.9, "", -0.9), "nothing heard settles nothing");
    }

    /// The owner's "To our blow, I spin you." (Dec 25, 2026), its language still unsure: asked
    /// again. Said over Pano alone is how people stop it or change what they asked: taken.
    #[test]
    fn doubtful_hearing_is_asked_again() {
        assert!(too_doubtful(true, true, false));
        assert!(too_doubtful(true, false, false));
        assert!(too_doubtful(false, true, true));
        assert!(!too_doubtful(false, true, false), "said over Pano alone");
        assert!(!too_doubtful(false, false, true), "Whisper unsure it was words, not over Pano: as before");
        assert!(!too_doubtful(false, false, false));
    }

    #[test]
    fn own_words_said_over_pano_are_taken_and_its_own_voice_is_not() {
        let said = vec!["Should I call you Jordan?".to_string()];
        assert!(own_words_over_pano("No, call me Muhammad.", &said));
        assert!(!own_words_over_pano("Should I call you Jordan?", &said));
        assert!(!own_words_over_pano("call you Jordan", &said));
        assert!(!own_words_over_pano("Muhammad.", &said)); // one word: could be a mishearing
    }

    /// What the voice detection makes of `pcm` (16 kHz): the stretches it opened, and whether
    /// the bubble was ever told someone is talking.
    fn heard(pcm: &[f32]) -> (usize, bool) {
        let (tx, rx) = crossbeam_channel::unbounded();
        for f in pcm.chunks(480) {
            tx.send(f.to_vec()).unwrap();
        }
        // A second of quiet to close the last stretch.
        tx.send(vec![0.0; 16_000]).unwrap();
        drop(tx);
        let meter = crate::meter::VoiceMeter::new();
        let talking = std::cell::Cell::new(false);
        let mut opened = 0;
        let running = std::sync::atomic::AtomicBool::new(true);
        let mut judge = crate::turn_wait::Judge::new(false, 16_000, |_| None, || crate::turn_wait::Kind::Talk);
        super::vad_loop(&rx, 16_000, &running, &meter, &mut judge, |_| {}, |_, _, _, _| talking.set(talking.get() || meter.read().active), |_| {}, |_, _| {
            opened += 1;
            true
        });
        (opened, talking.get())
    }

    /// Bass thumps (a game's chopping through a speaker) are loud and pitched, but not speech: they
    /// open nothing, while Pano's voice saying "Pano, open Chrome." opens one stretch and the
    /// bubble (tests/speaking/reference.bin: hiss, the speech, then thumps).
    #[test]
    fn thumps_open_nothing_and_speech_does() {
        if crate::speaking::not_built_in() || crate::turn_end::not_built_in() {
            return;
        }
        let r = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/speaking/reference.bin")).unwrap();
        let n = u32::from_le_bytes(r[..4].try_into().unwrap()) as usize;
        let pcm: Vec<f32> = r[8..8 + n * 2].chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect();
        let (speech, thumps) = pcm.split_at(n - 16_000);
        // Louder than the voice, three times over.
        let loud: Vec<f32> = thumps.repeat(3).iter().map(|s| (s * 2.0).clamp(-1.0, 1.0)).collect();
        assert_eq!(heard(&loud), (0, false), "thumps opened a stretch or the bubble");
        assert_eq!(heard(speech), (1, true));
    }

    /// How many utterances the voice detection closes in `pcm` (16 kHz, then a second of quiet),
    /// with `chance` as the sound's chance that the speaker finished.
    fn closes_with(pcm: &[f32], chance: impl FnMut(&[f32]) -> Option<f32>) -> usize {
        let (tx, rx) = crossbeam_channel::unbounded();
        for f in pcm.chunks(480) {
            tx.send(f.to_vec()).unwrap();
        }
        tx.send(vec![0.0; 16_000]).unwrap();
        drop(tx);
        let meter = crate::meter::VoiceMeter::new();
        let running = std::sync::atomic::AtomicBool::new(true);
        let mut judge = crate::turn_wait::Judge::new(false, 16_000, chance, || crate::turn_wait::Kind::Talk);
        let mut closed = 0;
        super::vad_loop(&rx, 16_000, &running, &meter, &mut judge, |_| {}, |_, _, _, _| {}, |_| {}, |_, _| {
            closed += 1;
            true
        });
        closed
    }

    /// "Pano, open Chrome." twice with 600 ms between (tests/speaking/reference.bin): with nothing
    /// known about the sound, the starting point's wait (about 300 ms) ends a turn in the pause;
    /// when the sound says they haven't finished there, the pause is waited out and it's one turn.
    /// No fixed silence decides either way (plan AC).
    #[test]
    fn the_wait_comes_from_the_chance_not_a_fixed_silence() {
        if crate::speaking::not_built_in() || crate::turn_end::not_built_in() {
            return;
        }
        crate::turn_wait::reset_for_test();
        let r = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/speaking/reference.bin")).unwrap();
        let n = u32::from_le_bytes(r[..4].try_into().unwrap()) as usize;
        let pcm: Vec<f32> = r[8..8 + n * 2].chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect();
        let speech = &pcm[..n - 16_000];
        let mut twice = speech.to_vec();
        twice.extend(std::iter::repeat_n(0.0, 16 * 600));
        twice.extend_from_slice(speech);
        assert_eq!(closes_with(&twice, |_| None), 2);
        // Unfinished while only the first is in, finished once both are.
        let first = speech.len();
        assert_eq!(closes_with(&twice, move |s: &[f32]| Some(if s.len() < first + 16 * 700 { 0.05 } else { 0.99 })), 1);
    }

    /// The owner's log, Dec 26, 2026, 20:20:13: talked over, Pano went quiet, and 2.1 s later
    /// "Not words (a short sound): Pano carries on" while the owner's words were still an open
    /// turn (no transcript yet). Here: "Pano, open Chrome.", then a pause the turn judge waits out
    /// (the sound says they haven't finished). Counting all quiet, Pano would have carried on
    /// before the words were handed over; counting only quiet with no utterance open, it waits
    /// for their transcript.
    #[test]
    fn held_waits_for_the_words_of_an_open_turn() {
        crate::turn_wait::reset_for_test();
        let r = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/speaking/reference.bin")).unwrap();
        let n = u32::from_le_bytes(r[..4].try_into().unwrap()) as usize;
        let pcm: Vec<f32> = r[8..8 + n * 2].chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect();
        let speech = pcm[..n - 16_000].to_vec();
        let (tx, rx) = crossbeam_channel::unbounded();
        for f in speech.chunks(480) {
            tx.send(f.to_vec()).unwrap();
        }
        // Ten seconds of quiet after the words: the judge closes the turn somewhere in it.
        tx.send(vec![0.0; 160_000]).unwrap();
        drop(tx);
        let meter = crate::meter::VoiceMeter::new();
        let running = std::sync::atomic::AtomicBool::new(true);
        let said = speech.len();
        let mut judge = crate::turn_wait::Judge::new(false, 16_000, move |s: &[f32]| Some(if s.len() < said + 16 * 1_800 { 0.0 } else { 0.99 }), || crate::turn_wait::Kind::Busy);
        let handed = std::cell::Cell::new(false);
        let (old_early, new_early) = (std::cell::Cell::new(false), std::cell::Cell::new(false));
        let (mut old, mut new) = (super::HeldWait::default(), super::HeldWait::default());
        super::vad_loop(
            &rx,
            16_000,
            &running,
            &meter,
            &mut judge,
            |_| {},
            |_, voiced, _, under_way| {
                if handed.get() {
                    return;
                }
                old_early.set(old.frame(voiced, false) || old_early.get());
                new_early.set(new.frame(voiced, under_way) || new_early.get());
            },
            |_| {},
            |_, _| {
                handed.set(true);
                true
            },
        );
        assert!(handed.get(), "the words were handed over");
        assert!(old_early.get(), "the pause was too short to show it: counting all quiet didn't carry on early");
        assert!(!new_early.get(), "carried on over words still being heard");
    }

    /// A voice has a pitch for most of a word; hiss and a sharp click don't.
    #[test]
    fn measures_how_long_a_sound_has_a_voice() {
        let r = 16_000.0;
        let voice: Vec<f32> = (0..8000).map(|i| 0.2 * (2.0 * std::f32::consts::PI * 180.0 * i as f32 / r).sin()).collect();
        assert!(super::voiced_ms(&voice) >= 400, "{}", super::voiced_ms(&voice));
        let mut seed = 12345u32;
        let hiss: Vec<f32> = (0..8000)
            .map(|_| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                (seed >> 16) as f32 / 32768.0 - 1.0
            })
            .map(|x| x * 0.2)
            .collect();
        assert_eq!(super::voiced_ms(&hiss), 0);
        let mut click = vec![0.0f32; 8000];
        click[100..140].iter_mut().for_each(|x| *x = 0.9);
        assert!(super::voiced_ms(&click) < super::PROMPT_WORDS_VOICED_MS);
    }

    /// A click, a double click and a tap with a room's ringing after them are sounds; a short word
    /// ("No.", a vowel held 120 ms between quiet), a word under a steady hum and longer speech
    /// aren't, and a stop is never dropped.
    #[test]
    fn a_click_is_told_from_a_word_by_its_sound() {
        let r = 16_000.0;
        let mut seed = 777u32;
        let mut noise = move || {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 16) as f32 / 32768.0 - 1.0
        };
        let quiet = |n: usize, noise: &mut dyn FnMut() -> f32| (0..n).map(|_| 0.001 * noise()).collect::<Vec<f32>>();
        // A click: a sharp burst falling away fast, with a faint ringing (a room) after it.
        let click_at = |pcm: &mut Vec<f32>, at: usize, noise: &mut dyn FnMut() -> f32| {
            for i in 0..4000.min(pcm.len() - at) {
                let t = i as f32 / r;
                pcm[at + i] += 0.6 * (-t / 0.003).exp() * noise() + 0.03 * (-t / 0.08).exp() * (2.0 * std::f32::consts::PI * 900.0 * t).sin();
            }
        };
        let mut click = quiet(9600, &mut noise);
        click_at(&mut click, 3000, &mut noise);
        assert!(impulsive(&click, "Click."), "a click: {} ms", sustained_ms(&click));
        let mut double = quiet(9600, &mut noise);
        click_at(&mut double, 3000, &mut noise);
        click_at(&mut double, 4600, &mut noise);
        assert!(impulsive(&double, "Touch."), "a double click: {} ms", sustained_ms(&double));
        // A short word: a voiced vowel rising and falling over 120 ms.
        let word = |pcm: &mut Vec<f32>, at: usize, ms: usize, level: f32| {
            let n = 16 * ms;
            for i in 0..n {
                let t = i as f32 / r;
                let env = (std::f32::consts::PI * i as f32 / n as f32).sin().powf(0.5);
                pcm[at + i] += level * env * ((2.0 * std::f32::consts::PI * 140.0 * t).sin() + 0.5 * (2.0 * std::f32::consts::PI * 280.0 * t).sin());
            }
        };
        let mut no = quiet(9600, &mut noise);
        word(&mut no, 3000, 120, 0.1);
        assert!(!impulsive(&no, "No."), "a short word: {} ms", sustained_ms(&no));
        let mut hum: Vec<f32> = (0..9600).map(|i| 0.02 * (2.0 * std::f32::consts::PI * 60.0 * i as f32 / r).sin()).collect();
        word(&mut hum, 3000, 150, 0.15);
        assert!(!impulsive(&hum, "Yes."), "a word under a hum: {} ms", sustained_ms(&hum));
        let mut said = quiet(16000, &mut noise);
        word(&mut said, 2000, 300, 0.1);
        word(&mut said, 7000, 250, 0.08);
        click_at(&mut said, 12000, &mut noise);
        assert!(!impulsive(&said, "Click the plot."), "words and a click: {} ms", sustained_ms(&said));
        assert!(!impulsive(&click, "Stop."), "a stop is never dropped as a sound");
    }

    /// The owner's logs, Dec 23, 2026: mouse clicks heard as "Click.", "Open.", "Switch." with
    /// these ratings started tasks; they're checked as sounds now. Real ones are taken at once.
    #[test]
    fn clicks_heard_as_words_are_checked_as_sounds() {
        for (heard, ns) in [("Click.", 0.43), ("Click.", 0.32), ("Click.", 0.26), ("Open.", 0.26), ("Switch.", 0.43), ("Click. Click. Click.", 0.34), ("Click.", 0.49)] {
            assert!(super::check_as_sound(heard, ns, false), "{heard} {ns}");
        }
        for (heard, ns) in [("Stop.", 0.00), ("Stop.", 0.11), ("Stop.", 0.40), ("Click.", 0.02), ("Close it.", 0.01), ("Now.", 0.30), ("Open Spotify.", 0.30), ("", 0.4)] {
            assert!(!super::check_as_sound(heard, ns, false), "{heard} {ns}");
        }
    }

    /// The owner's log, Dec 23, 2026, 19:11:53: "Stop." twice over "I'm using your mouse and
    /// keyboard now." was dropped as Pano's voice while it clicked. A stop is always taken,
    /// unless it's only Pano's own words.
    #[test]
    fn a_stop_over_pano_is_taken() {
        let take = vec!["I'm using your mouse and keyboard now.".to_string()];
        for heard in ["Stop.", "Stop, stop, stop.", "Stop it.", "Cancel."] {
            assert!(super::stop_over_pano(heard, &take), "{heard}");
            assert!(super::stop_over_pano(heard, &[]), "{heard}");
        }
        assert!(!super::stop_over_pano("Start.", &take));
        assert!(!super::stop_over_pano("I'm using my mouse and keyboard.", &take));
        // Pano's own "stop" coming back isn't the person's.
        assert!(!super::stop_over_pano("Stop.", &["Say stop to stop me.".to_string()]));
    }
}
