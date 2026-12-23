//! Panoram's sounds, each a piece of the "Daisy Bell" chorus (Harry Dacre, 1892), in G major: the
//! intro the first time it ever starts, the start chime every other time and on waking, the quit
//! chime when it closes normally, and five short ones for moments Pano doesn't put into words
//! (sleeping, stopping, not understanding an answer, waiting for a yes, finishing a long task),
//! and two that mark Pano taking the mouse and keyboard and handing them back (control.rs).
//! A timer's end rings "I'm half cra-", mixed from two of those ([`ring`]).
//! Built into Panoram (assets/sounds: 48 kHz, 16-bit stereo) and played on the default speakers.
//! The owner's WAV files are the source; Panoram carries a FLAC copy of each (the same samples at
//! about a sixth of the size), made by scripts/sounds-to-flac.sh. A test fails while any FLAC
//! copy doesn't give back its WAV's samples exactly, so a new WAV needs that script run once.
//!
//! A sound that can't play (no speakers, a device that refuses, Panoram being ended) is skipped
//! quietly: nothing here can stop Panoram starting or closing.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::atomic::{AtomicUsize, Ordering};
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

/// The sound's level over its loudest stretch of `window_ms` (root mean square of both channels),
/// for sounds made on the fly to match Pano's chimes (the metronome's clicks).
pub fn loudest(sound: Sound, window_ms: f64) -> f32 {
    let s: Vec<f32> = sound.samples().chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect();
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
        let _ = play_bytes(&wav[44..]);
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
    play_bytes(sound.samples())
}

/// The timer's ring: "I'm half cra-" (A, then D B), the chorus line after "give me your answer,
/// do", made from the Stopped chime's A and the start chime's "Dai-sy" a beat later, rung twice.
/// Plays without waiting.
pub fn ring() {
    if cfg!(test) {
        return;
    }
    let _ = std::thread::Builder::new().name("chime".into()).spawn(|| {
        let _ = play_bytes(ring_samples());
    });
}

/// The ring's samples, mixed once.
fn ring_samples() -> &'static [u8] {
    static RING: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    RING.get_or_init(|| {
        let pcm = |s: Sound| -> Vec<i16> { s.samples().chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect() };
        let (a, daisy) = (pcm(Sound::Stopped), pcm(Sound::Start));
        // Offsets in frames (stereo pairs).
        let beat = RATE * RING_BEAT_MS / 1000;
        let again = RATE * RING_AGAIN_MS / 1000;
        let phrase = (a.len() / CHANNELS).max(beat + daisy.len() / CHANNELS);
        let total = again + phrase;
        let mut mix = vec![0f32; total * CHANNELS];
        let mut add = |src: &[i16], at: usize| {
            for (i, v) in src.iter().enumerate() {
                if let Some(m) = mix.get_mut(at * CHANNELS + i) {
                    *m += *v as f32;
                }
            }
        };
        for start in [0, again] {
            add(&a, start);
            add(&daisy, start + beat);
        }
        // Back to 16 bits, no louder than the chimes themselves.
        let peak = mix.iter().fold(0f32, |m, v| m.max(v.abs()));
        let own = a.iter().chain(&daisy).fold(0f32, |m, v| m.max((*v as f32).abs()));
        let k = if peak > own && peak > 0.0 { own / peak } else { 1.0 };
        mix.iter().flat_map(|v| ((v * k).round().clamp(-32768.0, 32767.0) as i16).to_le_bytes()).collect()
    })
}

/// The ring's beat between the A and "Dai-sy", and when it rings the second time.
const RING_BEAT_MS: usize = 220;
const RING_AGAIN_MS: usize = 1500;

/// Plays 16-bit stereo samples at [`RATE`] on this thread until they end.
fn play_bytes(samples: &[u8]) -> Option<()> {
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
                (Some(a), Some(b)) => [a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f],
                (Some(a), None) => *a,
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
    /// unchanged (the 2 ms delay aside), one after another as they'd play.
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

    /// The timer's ring is the A and "Dai-sy" twice, as loud as the chimes and no longer than
    /// three seconds.
    #[test]
    fn ring_is_two_short_phrases() {
        let r = ring_samples();
        assert_eq!(r.len() % (2 * CHANNELS), 0);
        let secs = r.len() as f64 / (2 * CHANNELS * RATE) as f64;
        assert!((2.5..3.5).contains(&secs), "{secs}");
        let peak = r.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]).unsigned_abs()).max().unwrap();
        assert!(peak > 3000, "{peak}");
    }
}
