//! The game widgets' sounds, played by Panoram on a game's behalf (owner, Dec 23, 2026). A game
//! never plays anything itself: it hands back a sound id ([`crate::games::Sound`]), and this
//! decides. A sound plays only when:
//!
//! - its id is a file in that game's own pack, by this list ([`PACKS`]), not by what the game
//!   claims (the pack downloads the first time the game is played, widgets/parts.rs);
//! - the file is a plain short WAV (16-bit PCM, at most [`MAX_BYTES`]);
//! - the game is showing, and game sounds aren't muted ("mute the game", game_host.rs).
//!
//! They're plain game sounds (a card's snap, a ball's clack), not Pano's chorus pieces, so they
//! aren't in chime.rs. They play quietly ([`LEVEL`]) on the default speakers, mixed in one output
//! stream that opens with the first sound and closes after [`IDLE`] of silence or when the game
//! goes. What they play goes to the echo canceller like Pano's own sounds, so Pano doesn't hear
//! them as someone talking.

use cpal::traits::{DeviceTrait, StreamTrait};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Each game's pack: the sound files it holds, `<id>.wav`.
pub const PACKS: &[(&str, &[&str])] = &[
    ("solitaire", &["snap", "flip", "shuffle", "win"]),
    ("pool", &["clack", "cushion", "pocket", "win", "lose"]),
];

/// How loud game sounds play, against full scale (the files peak at -6 dB already).
const LEVEL: f32 = 0.5;
/// The largest sound file played; anything bigger isn't a short game sound.
const MAX_BYTES: u64 = 2_000_000;
/// The most sounds mixed at once; more are dropped.
const VOICES: usize = 8;
/// Silence before the output stream closes.
const IDLE: Duration = Duration::from_secs(20);

static MUTED: AtomicBool = AtomicBool::new(false);

/// One sound file read: its samples (-1 to 1) and rate.
#[derive(Clone)]
struct Clip {
    rate: u32,
    samples: Arc<[f32]>,
}

struct Voice {
    clip: Clip,
    /// Position in the clip's samples.
    at: f64,
    gain: f32,
}

#[derive(Default)]
struct Mixer {
    voices: Vec<Voice>,
    /// The output stream's thread runs (it ends itself after [`IDLE`]).
    open: bool,
    /// When the last sound was asked for.
    last: Option<Instant>,
}

static MIXER: Mutex<Option<Mixer>> = Mutex::new(None);
static CLIPS: Mutex<Option<HashMap<(String, String), Option<Clip>>>> = Mutex::new(None);

/// Where a game's pack is kept (the same folder widgets/parts.rs downloads it to).
pub fn pack_dir(game: &str) -> PathBuf {
    crate::config::app_dir().join("widgets").join(game)
}

/// Whether `id` is a file in `game`'s pack.
pub fn in_pack(game: &str, id: &str) -> bool {
    PACKS.iter().any(|(g, ids)| *g == game && ids.contains(&id))
}

pub fn set_muted(on: bool) {
    MUTED.store(on, Ordering::Relaxed);
    if on {
        stop();
    }
}

pub fn muted() -> bool {
    MUTED.load(Ordering::Relaxed)
}

/// Plays a sound a game asked for, if it may (see the module's notes). Returns whether it plays.
pub fn play(game: &str, sound: crate::games::Sound) -> bool {
    if muted() || !in_pack(game, sound.id) || !(sound.gain > 0.0) {
        return false;
    }
    let Some(clip) = clip(game, sound.id) else { return false };
    let Ok(mut m) = MIXER.lock() else { return false };
    let m = m.get_or_insert_with(Mixer::default);
    if m.voices.len() >= VOICES {
        return false;
    }
    m.voices.push(Voice { clip, at: 0.0, gain: sound.gain.min(1.0) * LEVEL });
    m.last = Some(Instant::now());
    if !m.open {
        m.open = true;
        if std::thread::Builder::new().name("game sound".into()).spawn(run).is_err() {
            m.open = false;
        }
    }
    true
}

/// Drops every sound playing and closes the output (the game went, or sounds were muted).
pub fn stop() {
    if let Ok(mut m) = MIXER.lock() {
        if let Some(m) = m.as_mut() {
            m.voices.clear();
            m.last = None;
        }
    }
}

/// The clip for `game`'s `id`, read once from its pack. None when the pack isn't here yet or the
/// file isn't a plain WAV.
fn clip(game: &str, id: &str) -> Option<Clip> {
    let mut c = CLIPS.lock().ok()?;
    let c = c.get_or_insert_with(HashMap::new);
    let key = (game.to_string(), id.to_string());
    if let Some(Some(clip)) = c.get(&key) {
        return Some(clip.clone());
    }
    let path = pack_dir(game).join(format!("{id}.wav"));
    let clip = std::fs::metadata(&path)
        .ok()
        .filter(|m| m.len() <= MAX_BYTES)
        .and_then(|_| std::fs::read(&path).ok())
        .and_then(|b| read_wav(&b));
    // A missing file is asked for again next time (the pack may be downloading); a bad one isn't.
    if clip.is_some() || path.exists() {
        c.insert(key, clip.clone());
    }
    clip
}

/// A 16-bit PCM WAV, mono or stereo (mixed to mono). Anything else is refused.
fn read_wav(b: &[u8]) -> Option<Clip> {
    if b.len() < 12 || &b[0..4] != b"RIFF" || &b[8..12] != b"WAVE" {
        return None;
    }
    let (mut fmt, mut data) = (None, None);
    let mut i = 12;
    while i + 8 <= b.len() {
        let id = &b[i..i + 4];
        let n = u32::from_le_bytes(b[i + 4..i + 8].try_into().ok()?) as usize;
        let body = b.get(i + 8..(i + 8).checked_add(n)?)?;
        match id {
            b"fmt " => fmt = Some(body),
            b"data" => data = Some(body),
            _ => {}
        }
        i += 8 + n + (n & 1);
    }
    let (fmt, data) = (fmt?, data?);
    if fmt.len() < 16 {
        return None;
    }
    let format = u16::from_le_bytes([fmt[0], fmt[1]]);
    let ch = u16::from_le_bytes([fmt[2], fmt[3]]) as usize;
    let rate = u32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]);
    let bits = u16::from_le_bytes([fmt[14], fmt[15]]);
    if format != 1 || bits != 16 || !(1..=2).contains(&ch) || !(8_000..=96_000).contains(&rate) {
        return None;
    }
    let samples: Vec<f32> = data
        .chunks_exact(2 * ch)
        .map(|f| f.chunks_exact(2).map(|s| i16::from_le_bytes([s[0], s[1]]) as f32 / 32768.0).sum::<f32>() / ch as f32)
        .collect();
    (!samples.is_empty()).then(|| Clip { rate, samples: samples.into() })
}

/// The next `frames` of the mix at `out_rate`, mono; finished voices are dropped.
fn mix(m: &mut Mixer, out_rate: u32, frames: usize, out: &mut Vec<f32>) {
    out.clear();
    out.resize(frames, 0.0);
    for v in m.voices.iter_mut() {
        let step = v.clip.rate as f64 / out_rate as f64;
        let s = &v.clip.samples;
        for o in out.iter_mut() {
            let k = v.at as usize;
            if k + 1 >= s.len() {
                v.at = s.len() as f64;
                break;
            }
            let f = (v.at - k as f64) as f32;
            *o += (s[k] + (s[k + 1] - s[k]) * f) * v.gain;
            v.at += step;
        }
    }
    m.voices.retain(|v| (v.at as usize) + 1 < v.clip.samples.len());
}

/// The output stream's thread: open while sounds come, closed after [`IDLE`] of silence.
fn run() {
    let _ = stream_until_idle();
    if let Ok(mut m) = MIXER.lock() {
        if let Some(m) = m.as_mut() {
            m.open = false;
            m.voices.clear();
        }
    }
}

/// Keeps the speakers in use open (moving to others when they're picked) until the sounds stop.
fn stream_until_idle() -> Option<()> {
    let _held = crate::audio_devices::hold("game sounds", crate::audio_devices::On::Speakers, open_stream).ok()?;
    loop {
        std::thread::sleep(Duration::from_millis(250));
        let idle = MIXER.lock().ok().and_then(|m| m.as_ref().map(|m| m.voices.is_empty() && m.last.map_or(true, |l| l.elapsed() > IDLE))).unwrap_or(true);
        if idle {
            return Some(());
        }
    }
}

/// One stream on the speakers in use, playing the mixer.
fn open_stream(lost: &crate::audio_devices::Lost) -> Result<cpal::Stream, String> {
    let device = crate::audio_devices::output().ok_or("no speakers")?;
    let config = device.default_output_config().map_err(|e| e.to_string())?;
    let format = config.sample_format();
    let config = config.config();
    let ch = (config.channels as usize).max(1);
    let rate = config.sample_rate;
    let mut buf = Vec::new();
    let mut tap = crate::playback::own::Tap::new(rate as usize, ch);
    // Safe listening (safe_listening/guard.rs): every sample on its way out.
    let mut guard = crate::safe_listening::Guard::new(rate, ch);
    let mut fill = move |len: usize, put: &mut dyn FnMut(usize, f32)| {
        let frames = len / ch;
        match MIXER.lock() {
            Ok(mut m) => match m.as_mut() {
                Some(m) => mix(m, rate, frames, &mut buf),
                None => buf.clear(),
            },
            Err(_) => buf.clear(),
        }
        buf.resize(frames, 0.0);
        for (n, v) in buf.iter().enumerate() {
            let v = v.clamp(-1.0, 1.0);
            // The first two channels; any more stay silent.
            for c in 0..ch {
                put(n * ch + c, if c < 2 { v } else { 0.0 });
            }
        }
    };
    let stream = match format {
        cpal::SampleFormat::F32 => device.build_output_stream(
            config,
            move |d: &mut [f32], _: &_| {
                let len = d.len();
                fill(len, &mut |i, v| {
                    let v = guard.next(v);
                    d[i] = v;
                    tap.sample(i, v)
                });
                tap.send()
            },
            crate::audio_devices::lost_on(lost, "game sounds"),
            None,
        ),
        cpal::SampleFormat::I16 => device.build_output_stream(
            config,
            move |d: &mut [i16], _: &_| {
                let len = d.len();
                fill(len, &mut |i, v| d[i] = (guard.next(v).clamp(-1.0, 1.0) * 32767.0) as i16)
            },
            crate::audio_devices::lost_on(lost, "game sounds"),
            None,
        ),
        f => return Err(format!("the speakers take {f:?} samples")),
    }
    .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::games::Sound;

    fn wav(rate: u32, ch: u16, samples: &[i16]) -> Vec<u8> {
        let data = (samples.len() * 2) as u32;
        let mut b = b"RIFF".to_vec();
        b.extend((36 + data).to_le_bytes());
        b.extend(b"WAVEfmt ");
        b.extend(16u32.to_le_bytes());
        b.extend(1u16.to_le_bytes());
        b.extend(ch.to_le_bytes());
        b.extend(rate.to_le_bytes());
        b.extend((rate * 2 * ch as u32).to_le_bytes());
        b.extend((2 * ch).to_le_bytes());
        b.extend(16u16.to_le_bytes());
        b.extend(b"data");
        b.extend(data.to_le_bytes());
        for s in samples {
            b.extend(s.to_le_bytes());
        }
        b
    }

    /// Only plain 16-bit WAVs are read; stereo is mixed to one channel.
    #[test]
    fn only_plain_wavs_are_read() {
        let c = read_wav(&wav(48_000, 1, &[16384, -16384])).unwrap();
        assert_eq!((c.rate, &c.samples[..]), (48_000, &[0.5, -0.5][..]));
        let c = read_wav(&wav(44_100, 2, &[16384, 0])).unwrap();
        assert_eq!(&c.samples[..], &[0.25]);
        let mut bad = wav(48_000, 1, &[1, 2]);
        bad[20] = 3; // float, not PCM
        assert!(read_wav(&bad).is_none());
        assert!(read_wav(b"RIFF....WAVEjunk").is_none());
        let mut cut = wav(48_000, 1, &[1, 2, 3]);
        cut.truncate(46);
        assert!(read_wav(&cut).is_none(), "a data chunk longer than the file");
    }

    /// A game gets only its own pack's sounds, and nothing while muted.
    #[test]
    fn a_game_plays_only_its_own_packs_sounds() {
        assert!(in_pack("pool", "clack"));
        assert!(!in_pack("solitaire", "clack"), "another game's sound");
        assert!(!in_pack("pool", "../../chime"), "not a file outside the pack");
        assert!(!play("pool", Sound { id: "start", gain: 1.0 }));
        set_muted(true);
        assert!(!play("pool", Sound { id: "clack", gain: 1.0 }));
        set_muted(false);
        // The packs' lists match what the games ask for.
        assert_eq!(PACKS.iter().find(|p| p.0 == "pool").unwrap().1, crate::games::pool::SOUNDS);
        assert_eq!(PACKS.iter().find(|p| p.0 == "solitaire").unwrap().1, crate::games::solitaire::SOUNDS);
    }

    /// Sounds mix, at the device's rate, and finished ones drop out.
    #[test]
    fn sounds_mix_and_finish() {
        let clip = Clip { rate: 24_000, samples: vec![0.5; 100].into() };
        let mut m = Mixer::default();
        m.voices.push(Voice { clip: clip.clone(), at: 0.0, gain: 1.0 });
        m.voices.push(Voice { clip, at: 0.0, gain: 0.5 });
        let mut out = Vec::new();
        mix(&mut m, 48_000, 64, &mut out);
        assert!((out[10] - 0.75).abs() < 1e-6);
        assert_eq!(m.voices.len(), 2);
        mix(&mut m, 48_000, 400, &mut out);
        assert!(m.voices.is_empty(), "both finished");
        assert_eq!(out[399], 0.0);
    }
}
