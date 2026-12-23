//! Panoram's sounds, each a piece of the "Daisy Bell" chorus (Harry Dacre, 1892), in G major: the
//! intro the first time it ever starts, the start chime every other time and on waking, the quit
//! chime when it closes normally, and five short ones for moments Pano doesn't put into words
//! (sleeping, stopping, not understanding an answer, waiting for a yes, finishing a long task),
//! and two that mark Pano taking the mouse and keyboard and handing them back (control.rs).
//! A timer's end rings with the owner's own sound (assets/sounds/timer_ring.wav, carried as FLAC like the rest), over and over
//! until it's stopped ([`ring`]).
//! Built into Panoram (assets/sounds: 48 kHz, 16-bit stereo) and played on the default speakers.
//! The owner's WAV files are the source; Panoram carries a FLAC copy of each (the same samples at
//! about a sixth of the size), made by scripts/sounds-to-flac.sh. A test fails while any FLAC
//! copy doesn't give back its WAV's samples exactly, so a new WAV needs that script run once.
//!
//! A sound that can't play (no speakers, a device that refuses, Panoram being ended) is skipped
//! quietly: nothing here can stop Panoram starting or closing.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

static INTRO: &[u8] = include_bytes!("../assets/sounds/intro.flac");
static START: &[u8] = include_bytes!("../assets/sounds/start.flac");
static QUIT: &[u8] = include_bytes!("../assets/sounds/quit.flac");
static SLEEP: &[u8] = include_bytes!("../assets/sounds/sleep.flac");
static STOPPED: &[u8] = include_bytes!("../assets/sounds/stopped.flac");
static HEARD_NOTHING: &[u8] = include_bytes!("../assets/sounds/heard_nothing.flac");
static WAITING: &[u8] = include_bytes!("../assets/sounds/waiting.flac");
static TASK_FINISHED: &[u8] = include_bytes!("../assets/sounds/task_finished.flac");
// PLACEHOLDERS until the owner's recordings arrive: plain tones of the same notes, synthesized
// in the other sounds' octave and format (48 kHz, 16-bit stereo, 44-byte header). The owner's
// WAV files replace these two under the same names (then scripts/sounds-to-flac.sh).
static TAKE_CONTROL: &[u8] = include_bytes!("../assets/sounds/take_control.flac");
static HAND_BACK: &[u8] = include_bytes!("../assets/sounds/hand_back.flac");
// The owner's timer ring. Its whole length, the silence at its end included, is how often it
// rings: it repeats back to back with no gap.
static TIMER_RING: &[u8] = include_bytes!("../assets/sounds/timer_ring.flac");

#[derive(Clone, Copy, Debug)]
pub enum Sound {
    /// D B G D: "Dai-sy, Dai-sy".
    Intro,
    /// D B: the first "Dai-sy".
    Start,
    /// G D: the second "Dai-sy".
    Quit,
    /// D alone, the end of the quit chime: a pause, not a goodbye.
    Sleep,
    /// A, short: the accented "sweet" / "seat".
    Stopped,
    /// E F#: "Give me…", left unfinished.
    HeardNothing,
    /// E G D: "an-swer, do", ending on a question.
    Waiting,
    /// A D G: "built for two", home.
    TaskFinished,
    /// D4 G4 B4 A4: "u-pon the seat". Pano starts using the mouse and keyboard (control.rs).
    /// Placeholder file until the owner's: assets/sounds/take_control.wav.
    TakeControl,
    /// A4 B4 G4 D4: "u-pon the seat" backwards. Pano hands the mouse and keyboard back (control.rs).
    /// Placeholder file until the owner's: assets/sounds/hand_back.wav.
    HandBack,
}

/// The sounds' sample rate and channels (checked in a test).
const RATE: usize = 48_000;
const CHANNELS: usize = 2;

impl Sound {
    /// The built-in FLAC copy of the sound.
    fn flac(self) -> &'static [u8] {
        let wav = match self {
            Sound::Intro => INTRO,
            Sound::Start => START,
            Sound::Quit => QUIT,
            Sound::Sleep => SLEEP,
            Sound::Stopped => STOPPED,
            Sound::HeardNothing => HEARD_NOTHING,
            Sound::Waiting => WAITING,
            Sound::TaskFinished => TASK_FINISHED,
            Sound::TakeControl => TAKE_CONTROL,
            Sound::HandBack => HAND_BACK,
        };
        wav
    }

    /// The 16-bit samples (little-endian, left and right in turn, as in the WAV files), decoded
    /// once, on first use.
    fn samples(self) -> &'static [u8] {
        static DECODED: [OnceLock<Vec<u8>>; 10] = [const { OnceLock::new() }; 10];
        DECODED[self as usize].get_or_init(|| decode(self.flac()))
    }

    /// How long it plays, from the FLAC header (nothing is decoded).
    pub fn length(self) -> Duration {
        Duration::from_secs_f64(stream_info(self.flac()).3 as f64 / RATE as f64)
    }
}

/// From a FLAC file's first block (STREAMINFO): sample rate, channels, bits per sample and frames.
fn stream_info(flac: &[u8]) -> (usize, usize, u32, u64) {
    let v = u64::from_be_bytes(flac[18..26].try_into().unwrap_or_default());
    ((v >> 44) as usize, ((v >> 41) & 7) as usize + 1, ((v >> 36) & 31) as u32 + 1, v & ((1 << 36) - 1))
}

/// A built-in FLAC file's 16-bit samples, interleaved, little-endian. Empty if it can't be read,
/// which a test rules out for every sound.
fn decode(flac: &'static [u8]) -> Vec<u8> {
    use symphonia::core::audio::SampleBuffer;
    use symphonia::core::codecs::DecoderOptions;
    use symphonia::core::formats::FormatOptions;
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::MetadataOptions;
    use symphonia::core::probe::Hint;
    let mut out = Vec::with_capacity(stream_info(flac).3 as usize * CHANNELS * 2);
    let mss = MediaSourceStream::new(Box::new(std::io::Cursor::new(flac)), Default::default());
    let mut hint = Hint::new();
    hint.with_extension("flac");
    let Ok(probed) = symphonia::default::get_probe().format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default()) else {
        return out;
    };
    let mut format = probed.format;
    let Some(track) = format.default_track() else { return out };
    let Ok(mut decoder) = symphonia::default::get_codecs().make(&track.codec_params, &DecoderOptions::default()) else {
        return out;
    };
    while let Ok(packet) = format.next_packet() {
        let Ok(buf) = decoder.decode(&packet) else { break };
        let mut s = SampleBuffer::<i16>::new(buf.capacity() as u64, *buf.spec());
        s.copy_interleaved_ref(buf);
        out.extend(s.samples().iter().flat_map(|v| v.to_le_bytes()));
    }
    out
}

/// What Panoram plays from its own files: a chime, or a timer's ring.
#[derive(Clone, Copy, Debug)]
pub enum Played {
    Chime(Sound),
    TimerRing,
}

/// How loud a sound plays. Set here in code, never by changing its file, so a quieter or louder
/// recording lands at its class's level all the same.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Level {
    /// The chimes, as their files are.
    Normal,
    /// What must be heard across a room (a timer's ring): it starts at the loudest Normal
    /// sound's level and rises, eased, over [`ALERT_RISE_S`] to [`ALERT_DB`] above it, then holds
    /// there, never clipping. Each time it starts it starts soft again.
    Alert,
}

/// Every sound's level class, in one table: a new sound has to be given one.
pub fn level(p: Played) -> Level {
    match p {
        Played::TimerRing => Level::Alert,
        Played::Chime(
            Sound::Intro
            | Sound::Start
            | Sound::Quit
            | Sound::Sleep
            | Sound::Stopped
            | Sound::HeardNothing
            | Sound::Waiting
            | Sound::TaskFinished
            | Sound::TakeControl
            | Sound::HandBack,
        ) => Level::Normal,
    }
}

/// How far above the loudest Normal sound an Alert plays (each over its loudest [`LEVEL_WINDOW_MS`]).
pub const ALERT_DB: f32 = 6.0;
/// How long an Alert takes to rise from the Normal level to its own.
pub const ALERT_RISE_S: f32 = 30.0;
/// The stretch loudness is compared over: about a syllable or a note, as loudness meters' "momentary" reading.
const LEVEL_WINDOW_MS: f64 = 400.0;
/// The highest peak a raised sound may reach (-1 dBFS), so raising never clips.
const PEAK_LIMIT: f32 = 0.891;

/// The 16-bit samples a played sound comes from.
fn samples_of(p: Played) -> &'static [u8] {
    match p {
        Played::Chime(s) => s.samples(),
        Played::TimerRing => {
            static RING: OnceLock<Vec<u8>> = OnceLock::new();
            RING.get_or_init(|| decode(TIMER_RING))
        }
    }
}

/// The gain a sound plays at: 1 for Normal; for Alert, what puts it [`ALERT_DB`] above the
/// loudest Normal sound, lowered if that would take its peak past [`PEAK_LIMIT`]. Worked out
/// from the files once.
pub fn gain(p: Played) -> f32 {
    if level(p) == Level::Normal {
        return 1.0;
    }
    static NORMAL: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    let normal = *NORMAL.get_or_init(|| {
        ALL.iter().filter(|s| level(Played::Chime(**s)) == Level::Normal).map(|s| loudest_of(s.samples(), LEVEL_WINDOW_MS)).fold(0.0, f32::max)
    });
    let own = samples_of(p);
    let (loud, peak) = (loudest_of(own, LEVEL_WINDOW_MS), peak_of(own));
    if loud <= 0.0 || peak <= 0.0 {
        return 1.0;
    }
    (normal * 10f32.powf(ALERT_DB / 20.0) / loud).min(PEAK_LIMIT / peak)
}

/// The gain `secs` after a sound started: an Alert rises from the Normal level to [`gain`]'s,
/// eased in and out (smoothstep) over [`ALERT_RISE_S`], continuous to the sample; anything else
/// stays at [`gain`]. Never above the peak cap, since the end level is already under it.
#[cfg(test)]
pub fn gain_at(p: Played, secs: f32) -> f32 {
    let end = gain(p);
    if level(p) != Level::Alert {
        return end;
    }
    rise(end, secs)
}

/// An Alert's gain `secs` into its rise to `end` (see [`gain_at`]): cheap enough for every sample.
fn rise(end: f32, secs: f32) -> f32 {
    let start = end / 10f32.powf(ALERT_DB / 20.0);
    let t = (secs / ALERT_RISE_S).clamp(0.0, 1.0);
    start + (end - start) * t * t * (3.0 - 2.0 * t)
}

/// Every chime, for comparing levels.
const ALL: [Sound; 10] = [
    Sound::Intro,
    Sound::Start,
    Sound::Quit,
    Sound::Sleep,
    Sound::Stopped,
    Sound::HeardNothing,
    Sound::Waiting,
    Sound::TaskFinished,
    Sound::TakeControl,
    Sound::HandBack,
];

/// The ring's left channel as -1 to 1, and its Alert level's gain, for the echo canceller's test.
#[cfg(test)]
pub fn ring_for_test() -> (Vec<f32>, f32) {
    let s = samples_of(Played::TimerRing).chunks_exact(4).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect();
    (s, gain(Played::TimerRing))
}

/// The highest sample, 0 to 1.
fn peak_of(samples: &[u8]) -> f32 {
    samples.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]).unsigned_abs()).max().unwrap_or(0) as f32 / 32768.0
}

/// The sound's level over its loudest stretch of `window_ms` (root mean square of both channels),
/// for sounds made on the fly to match Pano's chimes (the metronome's clicks).
pub fn loudest(sound: Sound, window_ms: f64) -> f32 {
    loudest_of(sound.samples(), window_ms)
}

/// [`loudest`] for any 16-bit stereo samples.
fn loudest_of(samples: &[u8], window_ms: f64) -> f32 {
    let s: Vec<f32> = samples.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect();
    let w = ((RATE as f64 * window_ms / 1000.0) as usize * CHANNELS).max(1);
    if s.len() < w {
        return (s.iter().map(|x| x * x).sum::<f32>() / s.len().max(1) as f32).sqrt();
    }
    // A running sum over every window, one sample further each time.
    let mut sum: f64 = s[..w].iter().map(|x| (*x as f64).powi(2)).sum();
    let mut best = sum;
    for i in w..s.len() {
        sum += (s[i] as f64).powi(2) - (s[i - w] as f64).powi(2);
        best = best.max(sum);
    }
    (best.max(0.0) / w as f64).sqrt() as f32
}

/// Plays a sound without waiting. Returns how long it lasts.
pub fn play(sound: Sound) -> Duration {
    let _ = std::thread::Builder::new().name("chime".into()).spawn(move || {
        let _ = play_now(sound);
    });
    sound.length()
}

/// Whether `wav` is a clip Panoram plays: a WAV in its sounds' own format (48 kHz, 16-bit stereo,
/// samples right after a 44-byte header), at most 10 seconds.
pub fn clip_ok(wav: &[u8]) -> bool {
    wav.len() > 44
        && &wav[0..4] == b"RIFF"
        && &wav[8..12] == b"WAVE"
        && &wav[36..40] == b"data"
        && u16::from_le_bytes([wav[20], wav[21]]) == 1
        && u16::from_le_bytes([wav[22], wav[23]]) as usize == CHANNELS
        && u32::from_le_bytes([wav[24], wav[25], wav[26], wav[27]]) as usize == RATE
        && u16::from_le_bytes([wav[34], wav[35]]) == 16
        && wav.len() - 44 <= 10 * 2 * CHANNELS * RATE
}

/// Plays a clip without waiting (a downloaded widget's own game sound, chosen by Panoram). Returns
/// false, playing nothing, when it isn't in the sounds' format ([`clip_ok`]).
pub fn play_clip(wav: Arc<Vec<u8>>) -> bool {
    if !clip_ok(&wav) {
        return false;
    }
    if cfg!(test) {
        return true;
    }
    let _ = std::thread::Builder::new().name("chime".into()).spawn(move || {
        let _ = play_bytes(&wav[44..], 1.0);
    });
    true
}

/// Plays a sound, and returns once its notes are over, so words said next follow it rather than
/// talk over it. For "didn't catch that" before Pano asks again.
pub fn play_before_words(sound: Sound) {
    if cfg!(test) {
        return;
    }
    // The silence played before every sound (LEAD_MS) counts too.
    std::thread::sleep(play(sound) + Duration::from_millis(LEAD_MS as u64));
}

/// Plays a sound once Pano has finished saying what it's saying (or straight away when it won't
/// be saying anything): the "your turn" after a question, the "done" after a long task's reply.
/// `expect_speech`: words were just sent to the voice, so wait for them to start first.
pub fn after_speech(sound: Sound, expect_speech: bool) {
    if cfg!(test) {
        return;
    }
    let _ = std::thread::Builder::new().name("chime-after".into()).spawn(move || {
        let speaking = crate::voice::speaking_now;
        if expect_speech && crate::voice::live() {
            // The first sentence is made before it's heard.
            let until = std::time::Instant::now() + SPEECH_START;
            while !speaking() && std::time::Instant::now() < until {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        // Quiet for a moment, not just a gap between two lines.
        let until = std::time::Instant::now() + SPEECH_MAX;
        let mut quiet = std::time::Instant::now();
        while std::time::Instant::now() < until {
            if speaking() {
                quiet = std::time::Instant::now();
            } else if quiet.elapsed() >= QUIET {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = play_now(sound);
    });
}

/// How long [`after_speech`] waits for words to start, then for them to end, and how long it
/// must be quiet.
const SPEECH_START: Duration = Duration::from_secs(5);
const SPEECH_MAX: Duration = Duration::from_secs(60);
const QUIET: Duration = Duration::from_millis(300);

/// Plays a sound and waits for it to finish (at most its length and a little more), for the quit
/// chime before Panoram exits.
pub fn play_and_wait(sound: Sound) {
    let (tx, rx) = std::sync::mpsc::channel();
    let _ = std::thread::Builder::new().name("chime".into()).spawn(move || {
        let _ = play_now(sound);
        let _ = tx.send(());
    });
    let _ = rx.recv_timeout(sound.length() + Duration::from_millis(500));
}

/// Plays on this thread until the sound ends. None when there's no way to play it.
fn play_now(sound: Sound) -> Option<()> {
    play_bytes(sound.samples(), gain(Played::Chime(sound)))
}

/// Whether a timer's ring is sounding (or starting), and whether it's turned down while someone
/// talks (media.rs `duck_while_talking`).
static RINGING: AtomicBool = AtomicBool::new(false);
static RING_DUCK: AtomicBool = AtomicBool::new(false);

/// Starts the timer's ring: the owner's sound over and over, back to back, until [`stop_ring`]
/// (a stop word, Esc, cancelling the timer, sleep or quitting). Several timers ending ring as one.
pub fn ring() {
    if RINGING.swap(true, Ordering::SeqCst) || cfg!(test) {
        return;
    }
    // Esc stops it too, whatever is in front (the key is only watched, never taken).
    crate::hotkey::watch_escape_while(ringing, || {
        stop_ring();
    });
    let _ = std::thread::Builder::new().name("timer-ring".into()).spawn(|| {
        if ring_loop(samples_of(Played::TimerRing)).is_none() {
            // No speakers: nothing sounds, and nothing is left ringing.
            RINGING.store(false, Ordering::SeqCst);
        }
    });
}

/// Stops the timer's ring. True when it was ringing.
pub fn stop_ring() -> bool {
    RINGING.swap(false, Ordering::SeqCst)
}

pub fn ringing() -> bool {
    RINGING.load(Ordering::SeqCst)
}

/// Turns the ring down while someone talks (true), or back up, as a clip Pano plays is.
pub fn duck_ring(on: bool) {
    RING_DUCK.store(on, Ordering::Relaxed);
}

/// How far the ring goes down while someone talks, as a clip does (clip/player.rs), and how
/// quickly it goes down or up, and out when stopped.
pub(crate) const RING_DUCKED: f32 = 0.33;
pub(crate) const RING_RAMP_S: f32 = 0.2;
const RING_OUT_S: f32 = 0.02;

/// Where in the ring a device frame `i` falls, counted from after the lead silence, as a
/// position in the ring's own frames: it wraps at the ring's exact length, so the period holds
/// to the sample whatever the device's rate.
fn ring_pos(i: usize, step: f64, n: usize) -> (usize, usize, f32) {
    let pos = (i as f64 * step) % n as f64;
    let k = pos as usize % n;
    (k, (k + 1) % n, (pos - k as f64) as f32)
}

/// Plays the ring on this thread, looped, until [`RINGING`] goes false, then fades it out over
/// a moment. None when there's no way to play it.
fn ring_loop(samples: &[u8]) -> Option<()> {
    let device = cpal::default_host().default_output_device()?;
    let config = device.default_output_config().ok()?;
    let format = config.sample_format();
    let config = config.config();
    let out_ch = config.channels as usize;
    let out_rate = config.sample_rate as usize;
    let src: Arc<Vec<[f32; 2]>> = Arc::new(
        samples
            .chunks_exact(4)
            .map(|c| [i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0, i16::from_le_bytes([c[2], c[3]]) as f32 / 32768.0])
            .collect(),
    );
    if src.is_empty() {
        return None;
    }
    let step = RATE as f64 / out_rate as f64;
    let lead = out_rate * LEAD_MS / 1000;
    let (ramp, out_step) = (1.0 / (RING_RAMP_S * out_rate as f32), 1.0 / (RING_OUT_S * out_rate as f32));
    let at = Arc::new(AtomicUsize::new(0));
    // Its class's level, reached by the rise (an Alert's), worked out once.
    let end = gain(Played::TimerRing);
    let alert = level(Played::TimerRing) == Level::Alert;
    let fill = {
        let (at, src) = (at.clone(), src.clone());
        let mut gain = 1.0f32;
        move |out: &mut dyn FnMut(usize, f32), len: usize| {
            let frames = len / out_ch.max(1);
            let start = at.fetch_add(frames, Ordering::Relaxed);
            let (on, target) = (RINGING.load(Ordering::Relaxed), if RING_DUCK.load(Ordering::Relaxed) { RING_DUCKED } else { 1.0 });
            for n in 0..frames {
                gain = if on { gain + (target - gain).clamp(-ramp, ramp) } else { (gain - out_step).max(0.0) };
                let [l, r] = match (start + n).checked_sub(lead) {
                    None => [0.0, 0.0],
                    Some(i) => {
                        let (k, k1, f) = ring_pos(i, step, src.len());
                        let (a, b) = (src[k], src[k1]);
                        // The Alert's rise, from when the ring's first sample sounds.
                        let g = gain * if alert { rise(end, i as f32 / out_rate as f32) } else { end };
                        [(a[0] + (b[0] - a[0]) * f) * g, (a[1] + (b[1] - a[1]) * f) * g]
                    }
                };
                for c in 0..out_ch {
                    let v = match (out_ch, c) {
                        (1, _) => 0.5 * (l + r),
                        (_, 0) => l,
                        (_, 1) => r,
                        _ => 0.0,
                    };
                    out(n * out_ch + c, v);
                }
            }
        }
    };
    // What goes to the speakers, for the echo canceller where they can't be recorded
    // (playback.rs), so a stop word is heard over the ring.
    let mut tap = crate::playback::own::Tap::new(out_rate, out_ch);
    // Safe listening (safe_listening/guard.rs) holds over the Alert level too.
    let mut guard = crate::safe_listening::Guard::new(out_rate as u32, out_ch);
    let mut fill = fill;
    let stream = match format {
        cpal::SampleFormat::F32 => device.build_output_stream(
            config,
            move |d: &mut [f32], _: &_| {
                let len = d.len();
                fill(&mut |i, v| { let v = guard.next(v); d[i] = v; tap.sample(i, v) }, len);
                tap.send()
            },
            |_| {},
            None,
        ),
        cpal::SampleFormat::I16 => device.build_output_stream(
            config,
            move |d: &mut [i16], _: &_| {
                let len = d.len();
                fill(&mut |i, v| { let v = guard.next(v); d[i] = (v.clamp(-1.0, 1.0) * 32767.0) as i16; tap.sample(i, v) }, len);
                tap.send()
            },
            |_| {},
            None,
        ),
        _ => return None,
    }
    .ok()?;
    stream.play().ok()?;
    while RINGING.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(20));
    }
    // The fade out, then the device's own delay (Bluetooth plays behind what's handed over).
    std::thread::sleep(Duration::from_millis((RING_OUT_S * 1000.0) as u64 + 100));
    Some(())
}

/// Plays 16-bit stereo samples at [`RATE`] on this thread until they end, at `gain` (its level
/// class's, [`gain`]).
fn play_bytes(samples: &[u8], gain: f32) -> Option<()> {
    let length = Duration::from_secs_f64(samples.len() as f64 / (2 * CHANNELS * RATE) as f64);
    let device = cpal::default_host().default_output_device()?;
    let config = device.default_output_config().ok()?;
    let format = config.sample_format();
    let config = config.config();
    let out_ch = config.channels as usize;
    let out_rate = config.sample_rate as usize;
    // Resampled to the device's rate by straight lines between samples: fine for short chimes.
    let src: Vec<[f32; 2]> = samples
        .chunks_exact(4)
        .map(|c| [i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0, i16::from_le_bytes([c[2], c[3]]) as f32 / 32768.0])
        .collect();
    let step = RATE as f64 / out_rate as f64;
    // Silence first: Bluetooth headphones (AirPods and the like) wake their link when sound
    // starts and drop the first moment of it, which cut the chime's start.
    let lead = out_rate * LEAD_MS / 1000;
    let frames = lead + (src.len() as f64 / step) as usize;
    let at = Arc::new(AtomicUsize::new(0));
    let frame_of = {
        let src = Arc::new(src);
        move |i: usize| -> [f32; 2] {
            let Some(i) = i.checked_sub(lead) else { return [0.0, 0.0] };
            let pos = i as f64 * step;
            let k = pos as usize;
            let f = (pos - k as f64) as f32;
            match (src.get(k), src.get(k + 1)) {
                (Some(a), Some(b)) => [(a[0] + (b[0] - a[0]) * f) * gain, (a[1] + (b[1] - a[1]) * f) * gain],
                (Some(a), None) => [a[0] * gain, a[1] * gain],
                _ => [0.0, 0.0],
            }
        }
    };
    // Stereo to the device's channels: the first two get left and right, any more stay silent;
    // a mono device gets both mixed.
    let fill = {
        let at = at.clone();
        move |out: &mut dyn FnMut(usize, f32), len: usize| {
            let start = at.fetch_add(len / out_ch.max(1), Ordering::Relaxed);
            for n in 0..len / out_ch.max(1) {
                let [l, r] = frame_of(start + n);
                for c in 0..out_ch {
                    let v = match (out_ch, c) {
                        (1, _) => 0.5 * (l + r),
                        (_, 0) => l,
                        (_, 1) => r,
                        _ => 0.0,
                    };
                    out(n * out_ch + c, v);
                }
            }
        }
    };
    // What goes to the speakers, for the echo canceller where they can't be recorded (playback.rs).
    let mut tap = crate::playback::own::Tap::new(out_rate, out_ch);
    // Safe listening (safe_listening/guard.rs): every sample on its way out.
    let mut guard = crate::safe_listening::Guard::new(out_rate as u32, out_ch);
    let stream = match format {
        cpal::SampleFormat::F32 => device.build_output_stream(
            config,
            move |d: &mut [f32], _: &_| {
                let len = d.len();
                fill(&mut |i, v| { let v = guard.next(v); d[i] = v; tap.sample(i, v) }, len);
                tap.send()
            },
            |_| {},
            None,
        ),
        cpal::SampleFormat::I16 => device.build_output_stream(
            config,
            move |d: &mut [i16], _: &_| {
                let len = d.len();
                fill(&mut |i, v| d[i] = (guard.next(v).clamp(-1.0, 1.0) * 32767.0) as i16, len)
            },
            |_| {},
            None,
        ),
        _ => return None,
    }
    .ok()?;
    stream.play().ok()?;
    // Until every frame has been handed over, then a moment for the device to play the last.
    let until = std::time::Instant::now() + length + Duration::from_millis(LEAD_MS as u64 + 400);
    while at.load(Ordering::Relaxed) < frames && std::time::Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    // Bluetooth plays a few hundred milliseconds behind what's handed over: closing sooner cut
    // the chime's end.
    std::thread::sleep(Duration::from_millis(TAIL_MS));
    Some(())
}

/// Silence before a chime, and how long the device is kept open after its last sample.
pub(crate) const LEAD_MS: usize = 200;
const TAIL_MS: u64 = 450;

#[cfg(test)]
mod tests {
    use super::*;

    /// Pano's sounds already sit at a safe level: safe listening's guard passes every one
    /// unchanged (the 5 ms delay aside), one after another as they'd play.
    #[test]
    fn safe_listening_leaves_the_chimes_alone() {
        crate::safe_listening::set_for_test(true);
        let all = [Sound::Intro, Sound::Start, Sound::Quit, Sound::Sleep, Sound::Stopped, Sound::HeardNothing, Sound::Waiting, Sound::TaskFinished, Sound::TakeControl, Sound::HandBack];
        let mut g = crate::safe_listening::Guard::new(RATE as u32, CHANNELS);
        for s in all {
            let x: Vec<f32> = s.samples().chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect();
            let mut m = crate::safe_listening::meter::Measure::new(RATE as u32, CHANNELS);
            m.push(&x);
            if let Some(m) = m.finish() {
                println!("{s:?}: {:.1} LUFS, {:.1} dBTP", m.lufs, 20.0 * m.true_peak.log10());
            }
            for v in x.iter().chain(&[0.0; RATE / 2 * CHANNELS]) {
                g.next(*v);
            }
        }
        assert_eq!((g.stats.limited, g.stats.jumped), (0, 0), "{:?}", g.stats);
        assert_eq!(g.stats.lowest_steady_db, 0.0);
    }

    /// The owner's WAV files, the source of the built-in FLAC copies.
    const WAVS: [(Sound, &[u8]); 10] = [
        (Sound::Intro, include_bytes!("../assets/sounds/intro.wav")),
        (Sound::Start, include_bytes!("../assets/sounds/start.wav")),
        (Sound::Quit, include_bytes!("../assets/sounds/quit.wav")),
        (Sound::Sleep, include_bytes!("../assets/sounds/sleep.wav")),
        (Sound::Stopped, include_bytes!("../assets/sounds/stopped.wav")),
        (Sound::HeardNothing, include_bytes!("../assets/sounds/heard_nothing.wav")),
        (Sound::Waiting, include_bytes!("../assets/sounds/waiting.wav")),
        (Sound::TaskFinished, include_bytes!("../assets/sounds/task_finished.wav")),
        (Sound::TakeControl, include_bytes!("../assets/sounds/take_control.wav")),
        (Sound::HandBack, include_bytes!("../assets/sounds/hand_back.wav")),
    ];

    /// Each built-in FLAC copy gives back its WAV's samples exactly. When this fails after a WAV
    /// was replaced, run scripts/sounds-to-flac.sh.
    #[test]
    fn flac_copies_match_the_wav_files() {
        for (s, wav) in WAVS {
            let t = std::time::Instant::now();
            assert!(s.samples() == &wav[44..], "{s:?}: its FLAC copy is out of date: run scripts/sounds-to-flac.sh");
            assert_eq!(stream_info(s.flac()).3 as usize, (wav.len() - 44) / (2 * CHANNELS), "{s:?}: frames");
            println!("{s:?}: decoded in {:?}", t.elapsed());
        }
    }

    #[test]
    fn sounds_are_48k_16_bit_stereo() {
        for (s, wav) in WAVS {
            assert_eq!(&wav[0..4], b"RIFF", "{s:?}");
            assert_eq!(&wav[36..40], b"data", "{s:?}: the samples start right after a 44-byte header");
            assert_eq!(u16::from_le_bytes([wav[22], wav[23]]) as usize, CHANNELS, "{s:?}");
            assert_eq!(u32::from_le_bytes([wav[24], wav[25], wav[26], wav[27]]) as usize, RATE, "{s:?}");
            assert_eq!(u16::from_le_bytes([wav[34], wav[35]]), 16, "{s:?}");
            let flac = s.flac();
            assert_eq!(&flac[0..4], b"fLaC", "{s:?}");
            assert_eq!(flac[4] & 0x7f, 0, "{s:?}: STREAMINFO comes first");
            let (rate, channels, bits, _) = stream_info(flac);
            assert_eq!((rate, channels, bits), (RATE, CHANNELS, 16), "{s:?}");
        }
        assert!((Sound::Intro.length().as_secs_f32() - 3.0).abs() < 0.01);
        assert!((Sound::Start.length().as_secs_f32() - 1.714).abs() < 0.01);
        // The short ones stay short.
        for s in [Sound::Sleep, Sound::Stopped, Sound::HeardNothing, Sound::Waiting, Sound::TaskFinished] {
            assert!(s.length() < Duration::from_millis(1300), "{s:?} is {:?}", s.length());
        }
        assert!(Sound::Stopped.length() < Duration::from_millis(600));
        // Taking control comes before Pano's first click and waits for it, and handing back
        // comes before its reply: both stay under 2 s.
        for s in [Sound::TakeControl, Sound::HandBack] {
            assert!(s.length() > Duration::from_millis(300) && s.length() < Duration::from_secs(2), "{s:?} is {:?}", s.length());
        }
    }

    /// The owner's timer ring: the sounds' format, and the length it repeats at.
    #[test]
    fn timer_ring_is_the_owners_file() {
        let wav: &[u8] = include_bytes!("../assets/sounds/timer_ring.wav");
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(u16::from_le_bytes([wav[22], wav[23]]) as usize, CHANNELS);
        assert_eq!(u32::from_le_bytes([wav[24], wav[25], wav[26], wav[27]]) as usize, RATE);
        assert_eq!(u16::from_le_bytes([wav[34], wav[35]]), 16);
        assert_eq!(u32::from_le_bytes([wav[40], wav[41], wav[42], wav[43]]) as usize, wav.len() - 44);
        assert_eq!((stream_info(TIMER_RING).0, stream_info(TIMER_RING).1), (RATE, CHANNELS));
        assert!(samples_of(Played::TimerRing) == &wav[44..], "the ring's FLAC copy is out of date: run scripts/sounds-to-flac.sh");
        let frames = (wav.len() - 44) / (2 * CHANNELS);
        assert!(frames > RATE / 2, "{frames} frames");
    }

    /// The loop repeats at the ring's exact length, at any device rate: no gap, no overlap.
    #[test]
    fn the_ring_repeats_at_its_exact_length() {
        let n = samples_of(Played::TimerRing).len() / (2 * CHANNELS);
        // At the file's own rate, frame n is the start again, and frame n - 1 the last.
        assert_eq!(ring_pos(n, 1.0, n).0, 0);
        assert_eq!(ring_pos(n - 1, 1.0, n), (n - 1, 0, 0.0));
        assert_eq!(ring_pos(5 * n + 7, 1.0, n).0, 7);
        // At 44.1 kHz the ring's start comes round every n * 44100 / 48000 device frames: after
        // an hour of ringing, still within a sample of where it should be.
        let step = 48_000.0 / 44_100.0;
        let hour = 44_100 * 3600;
        let (k, _, f) = ring_pos(hour, step, n);
        let want = (hour as f64 * step) % n as f64;
        assert!(((k as f64 + f as f64) - want).abs() < 1e-3);
    }

    /// Alert plays ALERT_DB above the loudest Normal sound, set by gain alone, and never clips;
    /// Normal plays as its file is.
    #[test]
    fn alert_is_louder_by_its_margin_and_never_clips() {
        assert_eq!(level(Played::TimerRing), Level::Alert);
        for s in ALL {
            assert_eq!(level(Played::Chime(s)), Level::Normal);
            assert_eq!(gain(Played::Chime(s)), 1.0);
        }
        let normal = ALL.iter().map(|s| loudest(*s, LEVEL_WINDOW_MS)).fold(0.0, f32::max);
        let ring = samples_of(Played::TimerRing);
        let g = gain(Played::TimerRing);
        let loud = loudest_of(ring, LEVEL_WINDOW_MS) * g;
        let above = 20.0 * (loud / normal).log10();
        let peak = peak_of(ring) * g;
        println!("ring gain {:+.1} dB: {above:+.1} dB above the loudest chime, peak {:.1} dBFS", 20.0 * g.log10(), 20.0 * peak.log10());
        assert!((above - ALERT_DB).abs() < 0.1, "ring is {above:.2} dB above the chimes");
        assert!(peak <= PEAK_LIMIT + 1e-4, "ring peaks at {peak}");
    }

    /// An Alert starts at the loudest Normal sound's level, rises smoothly to its own over
    /// ALERT_RISE_S and holds; it never clips on the way.
    #[test]
    fn alert_rises_from_normal_over_its_time() {
        let p = Played::TimerRing;
        let normal = ALL.iter().map(|s| loudest(*s, LEVEL_WINDOW_MS)).fold(0.0, f32::max);
        let loud = loudest_of(samples_of(p), LEVEL_WINDOW_MS);
        let db = |g: f32| 20.0 * (loud * g / normal).log10();
        assert!(db(gain_at(p, 0.0)).abs() < 0.1, "starts {:.2} dB from the chimes", db(gain_at(p, 0.0)));
        assert!((db(gain_at(p, ALERT_RISE_S)) - ALERT_DB).abs() < 0.1);
        assert_eq!(gain_at(p, ALERT_RISE_S), gain(p));
        assert_eq!(gain_at(p, ALERT_RISE_S * 10.0), gain(p));
        // Still below its level just before the time, and rising all the way, in small steps:
        // at most 0.01 dB between samples at 48 kHz anywhere on the way.
        assert!(gain_at(p, ALERT_RISE_S * 0.9) < gain(p));
        let (peak, end) = (peak_of(samples_of(p)), gain(p));
        let mut last = rise(end, 0.0);
        for i in 1..(ALERT_RISE_S * 48_000.0) as usize + 10 {
            let g = rise(end, i as f32 / 48_000.0);
            assert!(g >= last * (1.0 - 1e-6) && 20.0 * (g / last).log10() < 0.01, "jump at {i}");
            assert!(peak * g <= PEAK_LIMIT + 1e-4);
            last = g;
        }
        // Normal sounds don't rise.
        assert_eq!(gain_at(Played::Chime(Sound::Start), 0.0), 1.0);
    }

    /// Ringing is one loop however many timers end, and stopping says whether it rang. A new
    /// ring counts its rise from its own start (the loop's frames start at 0 each time).
    #[test]
    fn one_ring_and_its_stop() {
        let _one = crate::clock::TIMERS_IN_USE.lock().unwrap_or_else(|e| e.into_inner());
        stop_ring();
        ring();
        ring();
        assert!(ringing());
        assert!(stop_ring());
        assert!(!ringing() && !stop_ring());
    }
}
