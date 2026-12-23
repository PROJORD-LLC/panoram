//! Reactive Metronome, one of Projord's own connectors (builtin.rs `OWN`): clicks at a tempo and a
//! time signature, played on the default speakers, connected and disconnected by voice like any
//! other connector. Nothing is recorded or sent anywhere: the clicks are made on this computer.
//!
//! **Timing.** The clicks are written into the audio stream itself: each click's first sample is
//! worked out from the stream's own count of frames ([`Clock`]), never from a timer or a sleeping
//! thread, so the beat stays where the sound card puts it and doesn't drift. A beat's place is
//! `origin + n × frames-per-beat`, kept as a fraction and rounded only to pick the sample, so the
//! rounding never adds up. A new tempo or bar length starts on the next beat.
//!
//! **Echo cancellation.** The clicks play on the default speakers, which is what playback.rs
//! records on every system (Windows' loopback of the default output, macOS' tap of every process,
//! Linux's "Monitor of …" input), so aec.rs takes them out of the microphone's sound like Pano's
//! voice: Pano doesn't hear its own clicks as someone talking.
//!
//! **Reactive, later** (owner, Dec 23, 2026: "it can react to the environment"). Queued in
//! docs/STATUS.md with "Hearing the computer's sound": the tempo and beats of what the computer is
//! playing, worked out on this computer from playback.rs `subscribe()` (an onset envelope, then the
//! tempo whose beat lines up with it best), so the metronome can match a song and stay on its beat
//! by moving its `origin`. Nothing would go to any AI. Not built yet: tempo detection that holds up
//! on real music (rubato, songs with few drums, tempo changes) is a project of its own.

use super::mcp::Tool;
use super::Out;
use crate::ui_state::UiHandle;
use anyhow::{anyhow, bail, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use crossbeam_channel::{Receiver, Sender};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

pub const ID: &str = "metronome";

/// The tempo range, in beats a minute: from the slowest largo practice to the fastest bebop.
/// Slower, beats are over three seconds apart and stop being heard as a pulse; faster, beats are
/// 150 ms apart, only five clicks long ([`CLICK_MS`]), and blur into a buzz.
pub const BPM: (f64, f64) = (20.0, 400.0);
/// Beats in a bar: one (no accent) to sixteen, past which the accent is too far apart to be heard
/// as the start of a bar.
pub const PER_BAR: (u32, u32) = (1, 16);

// ───────────────────────────── The clock ─────────────────────────────

/// Where the clicks fall, in frames of the output stream counted from its start.
#[derive(Debug, Clone, PartialEq)]
pub struct Clock {
    /// Frames per second, and per beat (a fraction).
    rate: f64,
    period: f64,
    /// The exact frame of beat `origin_beat` under the current tempo.
    origin: f64,
    origin_beat: u64,
    /// The next click's number, from 0.
    beat: u64,
    per_bar: u32,
    /// The beat the current bar length started on: beat one of a bar.
    bar_from: u64,
    /// No click from this beat on (the end of a count-in, or stopped).
    end: Option<u64>,
}

impl Clock {
    /// The first click at frame `first`; with `bars`, only that many bars (a count-in).
    pub fn new(rate: u32, bpm: f64, per_bar: u32, first: u64, bars: Option<u32>) -> Clock {
        Clock {
            rate: rate as f64,
            period: rate as f64 * 60.0 / bpm,
            origin: first as f64,
            origin_beat: 0,
            beat: 0,
            per_bar,
            bar_from: 0,
            end: bars.map(|b| b as u64 * per_bar as u64),
        }
    }

    fn exact(&self, beat: u64) -> f64 {
        self.origin + (beat - self.origin_beat) as f64 * self.period
    }

    /// The frame a beat's click starts on.
    pub fn frame_of(&self, beat: u64) -> u64 {
        self.exact(beat).round() as u64
    }

    pub fn ended(&self) -> bool {
        self.end.is_some_and(|e| self.beat >= e)
    }

    /// A click starting at `frame`: whether it's beat one of a bar. Frames are given in order.
    pub fn tick(&mut self, frame: u64) -> Option<bool> {
        if self.ended() || frame < self.frame_of(self.beat) {
            return None;
        }
        let accent = self.per_bar > 1 && (self.beat - self.bar_from) % self.per_bar as u64 == 0;
        self.beat += 1;
        Some(accent)
    }

    /// A new tempo from the next beat on: the next beat stays where it was due.
    pub fn set_bpm(&mut self, bpm: f64) {
        self.origin = self.exact(self.beat);
        self.origin_beat = self.beat;
        self.period = self.rate * 60.0 / bpm;
    }

    /// A new bar length: the next beat is beat one.
    pub fn set_per_bar(&mut self, per_bar: u32) {
        self.per_bar = per_bar;
        self.bar_from = self.beat;
    }

    /// No more clicks.
    pub fn stop(&mut self) {
        self.end = Some(self.beat);
    }
}

// ───────────────────────────── The click ─────────────────────────────

/// A click's length: under 50 ms a sound is heard as a tick rather than a note.
pub const CLICK_MS: f64 = 30.0;
/// The tick and the accent: D6 and the G6 above it, from G major like Pano's chimes (chime.rs), so
/// the clicks sit in tune with Pano's other sounds and beat one lands on the "home" note.
const TICK_HZ: f64 = 1174.66;
const ACCENT_HZ: f64 = 1567.98;
/// A millisecond's rise, so the click starts without the crackle of a sudden jump.
const RISE_MS: f64 = 1.0;
/// Fades to 1% (40 dB down) by its end, so cutting it there can't be heard.
const FADE_TO: f64 = 0.01;

/// One click at `rate`, at peak `level`.
pub fn click(rate: u32, hz: f64, level: f32) -> Vec<f32> {
    let n = (rate as f64 * CLICK_MS / 1000.0).round() as usize;
    let tau = (CLICK_MS / 1000.0) / -FADE_TO.ln();
    (0..n)
        .map(|i| {
            let t = i as f64 / rate as f64;
            let rise = (t * 1000.0 / RISE_MS).min(1.0);
            (level as f64 * rise * (-t / tau).exp() * (std::f64::consts::TAU * hz * t).sin()) as f32
        })
        .collect()
}

fn rms(s: &[f32]) -> f32 {
    if s.is_empty() {
        return 0.0;
    }
    (s.iter().map(|x| x * x).sum::<f32>() / s.len() as f32).sqrt()
}

/// The clicks' peak: as loud as Pano's shortest chime (the "stopped" one, chime.rs) over a click's
/// length, so a click is never louder than Pano's own sounds, though it repeats.
pub fn level(rate: u32) -> f32 {
    let target = crate::chime::loudest(crate::chime::Sound::Stopped, CLICK_MS);
    let unit = rms(&click(rate, TICK_HZ, 1.0));
    if unit > 0.0 { target / unit } else { 0.0 }
}

/// What the stream plays: the clock and the two clicks.
pub struct Synth {
    clock: Clock,
    tick: Vec<f32>,
    accent: Vec<f32>,
    frame: u64,
    /// The click sounding now (accent?) and how far into it.
    sounding: Option<(bool, usize)>,
}

impl Synth {
    pub fn new(rate: u32, clock: Clock) -> Synth {
        let l = level(rate);
        Synth { clock, tick: click(rate, TICK_HZ, l), accent: click(rate, ACCENT_HZ, l), frame: 0, sounding: None }
    }

    pub fn next_sample(&mut self) -> f32 {
        if let Some(accent) = self.clock.tick(self.frame) {
            self.sounding = Some((accent, 0));
        }
        self.frame += 1;
        let Some((accent, at)) = self.sounding else { return 0.0 };
        let wave = if accent { &self.accent } else { &self.tick };
        let v = wave.get(at).copied().unwrap_or(0.0);
        self.sounding = (at + 1 < wave.len()).then_some((accent, at + 1));
        v
    }

    /// Every click played and the last one over.
    pub fn done(&self) -> bool {
        self.clock.ended() && self.sounding.is_none()
    }

    fn apply(&mut self, c: Cmd) {
        match c {
            Cmd::Bpm(b) => self.clock.set_bpm(b),
            Cmd::PerBar(n) => self.clock.set_per_bar(n),
            Cmd::Stop => self.clock.stop(),
        }
    }
}

// ───────────────────────────── Playing ─────────────────────────────

/// Changes sent to the stream, applied at the start of its next buffer.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Cmd {
    Bpm(f64),
    PerBar(u32),
    Stop,
}

struct Playing {
    id: u64,
    tx: Sender<Cmd>,
    bpm: f64,
    per_bar: u32,
}

static NOW: Mutex<Option<Playing>> = Mutex::new(None);
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Stops it (the last click rings out). Returns whether it was playing. For "stop", Esc,
/// disconnecting and turning Panoram off.
pub fn stop() -> bool {
    let Some(p) = NOW.lock().ok().and_then(|mut n| n.take()) else { return false };
    let _ = p.tx.send(Cmd::Stop);
    true
}

/// Starts it, replacing one already playing. Returns once the speakers are open.
pub fn start(bpm: f64, per_bar: u32, bars: Option<u32>) -> Result<()> {
    stop();
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = crossbeam_channel::unbounded::<Cmd>();
    let (ready_tx, ready_rx) = crossbeam_channel::bounded::<Result<(), String>>(1);
    std::thread::Builder::new()
        .name("metronome".into())
        .spawn(move || {
            // The stream stays on this thread (it can't move between threads on every system),
            // open until the clicks are over or the device fails.
            let (done_tx, done_rx) = crossbeam_channel::bounded::<()>(1);
            match open(bpm, per_bar, bars, rx, done_tx) {
                Ok(stream) => {
                    let _ = ready_tx.send(Ok(()));
                    let _ = done_rx.recv();
                    drop(stream);
                }
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                }
            }
            if let Ok(mut n) = NOW.lock() {
                if n.as_ref().is_some_and(|p| p.id == id) {
                    *n = None;
                }
            }
        })?;
    // Recorded before the stream can end (a count-in), so its end clears it.
    if let Ok(mut n) = NOW.lock() {
        *n = Some(Playing { id, tx, bpm, per_bar });
    }
    match ready_rx.recv() {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => {
            stop();
            Err(anyhow!(e))
        }
        Err(_) => {
            stop();
            bail!("the metronome couldn't start")
        }
    }
}

/// A new tempo or bar length while it plays, from the next beat.
fn change(bpm: Option<f64>, per_bar: Option<u32>) -> Result<(f64, u32)> {
    let mut n = NOW.lock().map_err(|_| anyhow!("the metronome is busy"))?;
    let p = n.as_mut().ok_or_else(|| anyhow!("The metronome isn't playing."))?;
    if let Some(b) = bpm {
        let _ = p.tx.send(Cmd::Bpm(b));
        p.bpm = b;
    }
    if let Some(k) = per_bar {
        let _ = p.tx.send(Cmd::PerBar(k));
        p.per_bar = k;
    }
    Ok((p.bpm, p.per_bar))
}

fn open(bpm: f64, per_bar: u32, bars: Option<u32>, rx: Receiver<Cmd>, done: Sender<()>) -> Result<cpal::Stream, String> {
    let device = cpal::default_host().default_output_device().ok_or("there are no speakers to play on")?;
    let config = device.default_output_config().map_err(|e| format!("the speakers wouldn't open ({e})"))?;
    let format = config.sample_format();
    let config = config.config();
    let channels = (config.channels as usize).max(1);
    let rate = config.sample_rate;
    // The first click after the silence every chime starts with (chime.rs `LEAD_MS`), which
    // Bluetooth headphones need to wake up.
    let first = rate as u64 * crate::chime::LEAD_MS as u64 / 1000;
    let mut synth = Synth::new(rate, Clock::new(rate, bpm, per_bar, first, bars));
    let failed = done.clone();
    let mut fill = move |out: &mut dyn FnMut(usize, f32), len: usize| {
        while let Ok(c) = rx.try_recv() {
            synth.apply(c);
        }
        for f in 0..len / channels {
            let v = synth.next_sample();
            for c in 0..channels {
                out(f * channels + c, v);
            }
        }
        if synth.done() {
            let _ = done.try_send(());
        }
    };
    let on_error = move |e: cpal::Error| {
        crate::logs::append("metronome", &format!("speakers: {e}"));
        let _ = failed.try_send(());
    };
    // What goes to the speakers, for the echo canceller where they can't be recorded (playback.rs).
    let mut tap = crate::playback::own::Tap::new(rate as usize, channels);
    // Safe listening (safe_listening/guard.rs): every sample on its way out.
    let mut guard = crate::safe_listening::Guard::new(rate, channels);
    let stream = match format {
        cpal::SampleFormat::F32 => device.build_output_stream(
            config,
            move |d: &mut [f32], _: &_| {
                let len = d.len();
                fill(&mut |i, v| { let v = guard.next(v); d[i] = v; tap.sample(i, v) }, len);
                tap.send()
            },
            on_error,
            None,
        ),
        cpal::SampleFormat::I16 => device.build_output_stream(
            config,
            move |d: &mut [i16], _: &_| {
                let len = d.len();
                fill(&mut |i, v| d[i] = (guard.next(v).clamp(-1.0, 1.0) * 32767.0) as i16, len)
            },
            on_error,
            None,
        ),
        f => return Err(format!("the speakers use a sample format it can't play ({f:?})")),
    }
    .map_err(|e| format!("the speakers wouldn't open ({e})"))?;
    stream.play().map_err(|e| format!("the speakers wouldn't play ({e})"))?;
    Ok(stream)
}

// ───────────────────────────── As a connector ─────────────────────────────

/// What Pano says when it's connected, and disconnected.
pub const ON_LINE: &str = "Reactive Metronome is connected. Tell me a tempo whenever you want a click.";
pub const OFF_LINE: &str = "Okay, Reactive Metronome is disconnected.";

/// Connected or disconnected (connectors `MADE`): disconnecting stops the clicks.
pub fn set_enabled(on: bool) {
    if !on {
        stop();
    }
}

/// Until the open model's description is approved (projord-ai `training/describe`, kept in
/// descriptions/<tool>.json and read by descriptions.rs), a tool goes with this mark: descriptions
/// steer the model, so they aren't written here.
const UNWRITTEN: &str = "(description not written yet)";

pub fn tools() -> Vec<Tool> {
    let t = |name: &str, schema: Value| Tool {
        name: name.into(),
        description: crate::descriptions::get(name).unwrap_or_else(|| UNWRITTEN.into()),
        schema,
        read_only: Some(false),
        destructive: Some(false),
    };
    let bpm = json!({ "type": "number", "minimum": BPM.0, "maximum": BPM.1 });
    let per_bar = json!({ "type": "integer", "minimum": PER_BAR.0, "maximum": PER_BAR.1 });
    vec![
        t("metronome_start", json!({ "type": "object", "properties": {
            "bpm": bpm, "beats_per_bar": per_bar, "bars": { "type": "integer", "minimum": 1 }
        }, "required": ["bpm"] })),
        t("metronome_change", json!({ "type": "object", "properties": { "bpm": bpm, "beats_per_bar": per_bar } })),
        t("metronome_stop", json!({ "type": "object", "properties": {} })),
    ]
}

/// A start's inputs, checked.
#[derive(Debug, Clone, PartialEq)]
pub struct Start {
    pub bpm: f64,
    pub per_bar: u32,
    pub bars: Option<u32>,
}

fn bpm_of(v: &Value) -> Result<Option<f64>> {
    match &v["bpm"] {
        Value::Null => Ok(None),
        b => {
            let b = b.as_f64().or_else(|| b.as_str().and_then(|s| s.trim().parse().ok())).ok_or_else(|| anyhow!("bpm must be a number"))?;
            if !(BPM.0..=BPM.1).contains(&b) {
                bail!("bpm must be from {} to {}", BPM.0, BPM.1);
            }
            Ok(Some(b))
        }
    }
}

fn per_bar_of(v: &Value) -> Result<Option<u32>> {
    match &v["beats_per_bar"] {
        Value::Null => Ok(None),
        k => {
            let k = k.as_u64().or_else(|| k.as_str().and_then(|s| s.trim().parse().ok())).ok_or_else(|| anyhow!("beats_per_bar must be a whole number"))?;
            if !(PER_BAR.0 as u64..=PER_BAR.1 as u64).contains(&k) {
                bail!("beats_per_bar must be from {} to {}", PER_BAR.0, PER_BAR.1);
            }
            Ok(Some(k as u32))
        }
    }
}

pub fn start_args(v: &Value) -> Result<Start> {
    let bpm = bpm_of(v)?.ok_or_else(|| anyhow!("bpm is needed"))?;
    // Four to a bar unless said: the time signature most music is in.
    let per_bar = per_bar_of(v)?.unwrap_or(4);
    let bars = match &v["bars"] {
        Value::Null => None,
        b => Some(b.as_u64().filter(|b| *b >= 1 && *b <= u32::MAX as u64).ok_or_else(|| anyhow!("bars must be a whole number from 1"))? as u32),
    };
    Ok(Start { bpm, per_bar, bars })
}

fn tempo_line(bpm: f64, per_bar: u32) -> String {
    let bpm = if bpm.fract() == 0.0 { format!("{bpm}") } else { format!("{bpm:.1}") };
    format!("{bpm} beats a minute, {per_bar} beat{} a bar", if per_bar == 1 { "" } else { "s" })
}

pub fn call(tool: &str, args: &Value, ui: &UiHandle, _speak: &crate::voice::Speak) -> Result<Out> {
    let ok = |t: String| Ok(Out { text: t, is_error: false });
    match tool {
        "metronome_start" => {
            let s = start_args(args)?;
            start(s.bpm, s.per_bar, s.bars)?;
            ui.log(format!("Metronome: {}", tempo_line(s.bpm, s.per_bar)));
            ok(match s.bars {
                Some(b) => format!("The metronome is playing {b} bar{} at {}, then stops.", if b == 1 { "" } else { "s" }, tempo_line(s.bpm, s.per_bar)),
                None => format!("The metronome is playing at {}, until stopped.", tempo_line(s.bpm, s.per_bar)),
            })
        }
        "metronome_change" => {
            let (bpm, per_bar) = (bpm_of(args)?, per_bar_of(args)?);
            if bpm.is_none() && per_bar.is_none() {
                bail!("give bpm, beats_per_bar or both");
            }
            let (bpm, per_bar) = change(bpm, per_bar)?;
            ok(format!("From the next beat, the metronome plays at {}.", tempo_line(bpm, per_bar)))
        }
        "metronome_stop" => ok(if stop() { "The metronome stopped.".into() } else { "The metronome wasn't playing.".into() }),
        _ => bail!("Reactive Metronome has no tool called {tool}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The clicks sit at Pano's chimes' level: safe listening's guard leaves a minute of them at
    /// the fastest tempo unchanged.
    #[test]
    fn safe_listening_leaves_the_clicks_alone() {
        crate::safe_listening::set_for_test(true);
        let rate = 48_000;
        let mut synth = Synth::new(rate, Clock::new(rate, BPM.1, 4, 0, None));
        let mut g = crate::safe_listening::Guard::new(rate, 2);
        for _ in 0..rate * 60 {
            let v = synth.next_sample();
            g.next(v);
            g.next(v);
        }
        assert_eq!((g.stats.limited, g.stats.jumped), (0, 0), "{:?}", g.stats);
        assert_eq!(g.stats.lowest_steady_db, 0.0);
    }

    /// The frames a clock clicks on over `frames`, with whether each is an accent.
    fn clicks(c: &mut Clock, frames: u64) -> Vec<(u64, bool)> {
        (0..frames).filter_map(|f| c.tick(f).map(|a| (f, a))).collect()
    }

    #[test]
    fn clicks_land_on_the_beat_without_drift() {
        // 48 kHz at 120 bpm: a beat every 24,000 frames exactly.
        let mut c = Clock::new(48_000, 120.0, 4, 100, None);
        let got = clicks(&mut c, 100 + 24_000 * 8 + 1);
        assert_eq!(got.len(), 9);
        assert!(got.iter().enumerate().all(|(n, (f, _))| *f == 100 + 24_000 * n as u64));
        assert_eq!(got.iter().map(|(_, a)| *a).collect::<Vec<_>>(), [true, false, false, false, true, false, false, false, true]);
        // 44.1 kHz at 97 bpm: 27,278.35… frames a beat. After an hour's beats, still within half a
        // frame of the exact place (rounded once, never added up).
        let mut c = Clock::new(44_100, 97.0, 3, 0, None);
        let n = 97 * 60;
        let exact = n as f64 * 44_100.0 * 60.0 / 97.0;
        assert!((c.frame_of(n) as f64 - exact).abs() <= 0.5);
        let got = clicks(&mut c, 44_100 * 10);
        for w in got.windows(2) {
            let gap = w[1].0 - w[0].0;
            assert!(gap == 27_278 || gap == 27_279, "{gap}");
        }
    }

    #[test]
    fn a_new_tempo_starts_on_the_next_beat() {
        let mut c = Clock::new(48_000, 120.0, 4, 0, None);
        assert_eq!(c.tick(0), Some(true));
        // Halfway to beat 2, the tempo doubles: beat 2 stays at 24,000, then every 12,000.
        assert_eq!(clicks(&mut c, 12_000), vec![]);
        c.set_bpm(240.0);
        let got: Vec<u64> = (12_000..60_000).filter(|f| c.tick(*f).is_some()).collect();
        assert_eq!(got, vec![24_000, 36_000, 48_000]);
        // Three to a bar from the next beat: it's beat one.
        c.set_per_bar(3);
        let got: Vec<bool> = (60_000..100_000).filter_map(|f| c.tick(f)).collect();
        assert_eq!(got, vec![true, false, false, true]);
    }

    #[test]
    fn a_count_in_stops_by_itself_and_one_beat_has_no_accent() {
        let mut c = Clock::new(48_000, 60.0, 4, 0, Some(1));
        assert_eq!(clicks(&mut c, 48_000 * 10).len(), 4);
        assert!(c.ended());
        let mut c = Clock::new(48_000, 60.0, 1, 0, None);
        assert!(clicks(&mut c, 48_000 * 3).iter().all(|(_, a)| !a));
        c.stop();
        assert_eq!(c.tick(48_000 * 3), None);
    }

    #[test]
    fn the_synth_rings_out_and_ends() {
        let mut s = Synth::new(48_000, Clock::new(48_000, 120.0, 4, 0, Some(1)));
        let out: Vec<f32> = (0..48_000 * 3).map(|_| s.next_sample()).collect();
        assert!(s.done());
        // Each click starts on its beat and is silent between.
        let len = click(48_000, TICK_HZ, 1.0).len();
        assert!(out[1..len].iter().any(|v| v.abs() > 0.01));
        assert!(out[len..24_000].iter().all(|v| *v == 0.0));
        assert!(out[24_001..24_000 + len].iter().any(|v| v.abs() > 0.01));
        // Stopped mid-click, the click finishes first.
        let mut s = Synth::new(48_000, Clock::new(48_000, 120.0, 4, 0, None));
        for _ in 0..10 {
            s.next_sample();
        }
        s.apply(Cmd::Stop);
        assert!(!s.done());
        for _ in 0..len {
            s.next_sample();
        }
        assert!(s.done());
    }

    #[test]
    fn a_click_is_short_quiet_and_fades_out() {
        for rate in [44_100, 48_000, 96_000] {
            let c = click(rate, ACCENT_HZ, level(rate));
            assert_eq!(c.len(), (rate as f64 * CLICK_MS / 1000.0).round() as usize);
            let target = crate::chime::loudest(crate::chime::Sound::Stopped, CLICK_MS);
            let t = click(rate, TICK_HZ, level(rate));
            assert!((rms(&t) - target).abs() < target * 0.01, "{} vs {target}", rms(&t));
            // Never louder than the loudest chime's peak, and gone by the end.
            assert!(c.iter().all(|v| v.abs() < 0.35));
            assert!(c[c.len() - 1].abs() <= level(rate) * FADE_TO as f32 * 1.01);
            assert!(c[0] == 0.0);
        }
    }

    #[test]
    fn reads_its_inputs() {
        assert_eq!(start_args(&json!({ "bpm": 90 })).unwrap(), Start { bpm: 90.0, per_bar: 4, bars: None });
        assert_eq!(start_args(&json!({ "bpm": "72.5", "beats_per_bar": 3, "bars": 1 })).unwrap(), Start { bpm: 72.5, per_bar: 3, bars: Some(1) });
        assert!(start_args(&json!({})).is_err());
        assert!(start_args(&json!({ "bpm": 10 })).is_err());
        assert!(start_args(&json!({ "bpm": 500 })).is_err());
        assert!(start_args(&json!({ "bpm": 90, "beats_per_bar": 0 })).is_err());
        assert!(start_args(&json!({ "bpm": 90, "beats_per_bar": 17 })).is_err());
        assert!(start_args(&json!({ "bpm": 90, "bars": 0 })).is_err());
        assert_eq!(tempo_line(90.0, 4), "90 beats a minute, 4 beats a bar");
        assert_eq!(tempo_line(72.5, 1), "72.5 beats a minute, 1 beat a bar");
        let names: Vec<String> = tools().into_iter().map(|t| t.name).collect();
        assert_eq!(names, ["metronome_start", "metronome_change", "metronome_stop"]);
        assert!(change(Some(100.0), None).is_err(), "nothing playing to change");
    }
}
