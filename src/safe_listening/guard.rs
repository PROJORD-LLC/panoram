//! The guard every one of Panoram's own sounds passes through on its way to the speakers (its
//! voice, chimes, clips, the metronome, and any widget or game sound). Three parts, in order:
//!
//! 1. **One steady gain.** Sound is measured as it plays: gated loudness over the last 30
//!    seconds. A clip measured whole ([`super::measure_clip`], on its own thread while it starts
//!    playing) then gets one gain for all of it, so its own loud and quiet parts stay as they
//!    were. The gain moves with the talk-over fade (crate::fade), the same one Pano's voice uses
//!    when someone talks over it: a sound that grows too loud comes down over 60 ms.
//! 2. **New and sudden sounds**, from the first sample. A fast estimate reads the 5 ms about to
//!    play. When it's past [`super::JUMP_FLOOR`] and more than [`super::JUMP_RISE`] LU above the
//!    three seconds before (a new sound out of quiet, or a blast), the gain goes down at once,
//!    before that sound plays, and comes back with the talk-over fade as the steady gain takes
//!    over.
//! 3. **True-peak limiter** at [`super::CEILING_DBTP`]: only peaks that would otherwise clip.
//!
//! None of it raises anything: it only ever lowers. The sound is delayed 5 ms ([`LOOKAHEAD_MS`])
//! so a new sound or a peak is caught before it plays. Nothing is kept beyond the last 3.5
//! seconds of loudness figures (numbers, not sound).

use super::meter::{self, KWeight, Steps, TruePeak, TP_DELAY};
use crate::fade::Fade;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;

/// How far ahead the guard sees: the delay it adds, and the span of the fast estimate.
pub const LOOKAHEAD_MS: f64 = 5.0;
/// The fast estimate falls over this once the sound ahead gets quieter.
const FAST_MS: f64 = 20.0;
/// The limiter's recovery after a peak (as Spotify's limiter: 100 ms).
const RELEASE_MS: f64 = 100.0;
/// Steps (100 ms) of loudness kept: 30 s for the slow estimate.
const LONG_STEPS: usize = 300;
/// The "before" a jump is measured against: 3 s, ending 0.5 s ago.
const BEFORE: std::ops::Range<usize> = 5..35;

/// When any of Panoram's own sound last went out (milliseconds since start), so the measuring of
/// other apps leaves it out (apps.rs).
pub(super) static OWN_SOUND_AT: AtomicU64 = AtomicU64::new(0);

/// A steady gain set from outside, in dB (f32 bits); NaN until it's known.
#[derive(Clone)]
pub struct Steady(Arc<AtomicU32>);

impl Steady {
    pub fn new() -> Steady {
        Steady(Arc::new(AtomicU32::new(f32::NAN.to_bits())))
    }

    pub fn set(&self, db: f32) {
        self.0.store(db.to_bits(), Ordering::Relaxed);
    }

    fn get(&self) -> Option<f32> {
        Some(f32::from_bits(self.0.load(Ordering::Relaxed))).filter(|v| v.is_finite())
    }
}

impl Default for Steady {
    fn default() -> Self {
        Steady::new()
    }
}

/// What the guard did, for tests and the null test.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Stats {
    pub frames: u64,
    /// Frames the limiter turned down.
    pub limited: u64,
    /// Frames the jump guard turned down.
    pub jumped: u64,
    /// The lowest steady gain aimed for, dB.
    pub lowest_steady_db: f32,
}

pub struct Guard {
    ch: usize,
    k: KWeight,
    steps: Steps,
    /// Recent steps' K-weighted power, before any gain, newest last.
    recent: VecDeque<f64>,
    tp: TruePeak,
    /// Frames of delay, and the delay line (interleaved).
    la: usize,
    line: Vec<f32>,
    pos: usize,
    /// The frame being collected.
    frame: Vec<f32>,
    /// Index within the frame.
    c: usize,
    measured: Option<Steady>,
    /// How far above the target this sound may sit, dB (an alert's level class, chime.rs).
    above: f64,
    rate: f32,
    /// The steady gain it's aiming for, dB.
    steady_to: f32,
    /// The gain, moving with the talk-over fade.
    fade: Fade,
    /// Power of each frame in the lookahead, their sum, and where the next goes.
    ahead: Vec<f64>,
    ahead_sum: f64,
    ahead_at: usize,
    /// The fast estimate (power): the lookahead's, held as it falls.
    fast: f64,
    fast_fall: f64,
    /// Frames until a big sample's neighbourhood has been checked by the oversampler.
    hot: usize,
    /// Limiter requirements not yet played: frames until they play, and the gain they need.
    pending: VecDeque<(usize, f32)>,
    lim: f32,
    rel: f32,
    /// The gain on the way out (linear), recomputed once per frame.
    out_gain: f32,
    sounding: bool,
    pub stats: Stats,
}

fn db_to_gain(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

impl Guard {
    /// A guard for a stream at `rate` with `ch` interleaved channels, measuring as it plays.
    pub fn new(rate: u32, ch: usize) -> Guard {
        let ch = ch.max(1);
        let rate_f = rate.max(1) as f64;
        let la = ((rate_f * LOOKAHEAD_MS / 1000.0) as usize).max(TP_DELAY + 2);
        Guard {
            ch,
            k: KWeight::new(rate, ch),
            steps: Steps::new(rate),
            recent: VecDeque::with_capacity(LONG_STEPS + 1),
            tp: TruePeak::new(ch),
            la,
            line: vec![0.0; la * ch],
            pos: 0,
            frame: vec![0.0; ch],
            c: 0,
            measured: None,
            above: 0.0,
            rate: rate_f as f32,
            steady_to: 0.0,
            fade: Fade::new(1.0),
            ahead: vec![0.0; la],
            ahead_sum: 0.0,
            ahead_at: 0,
            fast: 0.0,
            fast_fall: (-1000.0 / (FAST_MS * rate_f)).exp(),
            hot: 0,
            pending: VecDeque::new(),
            lim: 1.0,
            rel: 1.0 - (-1000.0 / (RELEASE_MS * rate_f)).exp() as f32,
            out_gain: 1.0,
            sounding: false,
            stats: Stats::default(),
        }
    }

    /// Uses a gain measured over the whole sound once it's known ([`Steady::set`]); until then
    /// it measures as it plays.
    pub fn measured(mut self, steady: Steady) -> Guard {
        if let Some(db) = steady.get() {
            self.steady_to = db.min(0.0);
            self.fade.set(db_to_gain(self.steady_to));
        }
        self.measured = Some(steady);
        self
    }

    /// The next interleaved sample in; the sample to play out (5 ms behind).
    #[inline]
    pub fn next(&mut self, v: f32) -> f32 {
        let i = self.pos * self.ch + self.c;
        let out = self.line[i] * self.out_gain;
        self.line[i] = v;
        self.frame[self.c] = v;
        self.c += 1;
        if self.c == self.ch {
            self.c = 0;
            self.pos = (self.pos + 1) % self.la;
            self.analyse();
        }
        out
    }

    /// Lets this sound sit `db` above the target before its steady gain lowers it: for a level
    /// class meant to be louder than the rest (an alert, chime.rs), so the classes keep their
    /// difference. The jump hold and the limiter stay as they are: an alert is still kept under
    /// them.
    #[allow(dead_code)] // for the alert class (chime.rs), landing separately
    pub fn allow_louder(mut self, db: f64) -> Guard {
        self.above = db.clamp(0.0, super::ALERT_HEADROOM);
        self
    }

    /// The delay it adds, in frames.
    pub fn delay(&self) -> usize {
        self.la
    }

    /// A whole interleaved buffer, in place.
    pub fn process(&mut self, buf: &mut [f32]) {
        for v in buf.iter_mut() {
            *v = self.next(*v);
        }
    }

    fn analyse(&mut self) {
        let on = super::on();
        self.stats.frames += 1;
        let p = self.k.frame(&self.frame);
        // The fast estimate: the mean power of the frames between what plays now and the newest,
        // so a new sound is fully read before its first sample plays. It falls over FAST_MS.
        self.ahead_sum += p - self.ahead[self.ahead_at];
        self.ahead[self.ahead_at] = p;
        self.ahead_at = (self.ahead_at + 1) % self.ahead.len();
        if self.ahead_at == 0 {
            // Summed afresh once per lap, so rounding never builds up.
            self.ahead_sum = self.ahead.iter().sum();
        }
        self.fast = (self.ahead_sum / self.ahead.len() as f64).max(0.0).max(self.fast * self.fast_fall);
        if p > 1e-10 {
            self.sounding = true;
        }
        if let Some((step, _)) = self.steps.push(p) {
            self.step(step, on);
        }

        // Where the gain should be: the steady gain, or lower for a new or sudden sound.
        let steady = if on { self.steady_to } else { 0.0 };
        let allowed = if on { self.allowed() } else { 0.0 };
        let target = db_to_gain(steady.min(allowed));
        if allowed < steady - 0.01 {
            self.stats.jumped += 1;
            if target < self.fade.gain() {
                // Down at once, before the sound plays.
                self.fade.set(target);
            }
        }
        // Everything else moves with the talk-over fade: down over 60 ms, up over 150 ms.
        if (target - self.fade.target()).abs() > target * 0.005 {
            self.fade.talk_over(target, self.rate);
        }
        let g = self.fade.next();

        // Peaks that would clip, between samples too.
        let ceiling = db_to_gain(super::CEILING_DBTP);
        if self.frame.iter().any(|x| x.abs() * g * self.tp.gain_bound >= ceiling) {
            self.hot = meter::TAPS;
        }
        if self.hot > 0 && on {
            self.hot -= 1;
            let tp = self.tp.push(&self.frame) * g;
            if tp > ceiling {
                // Plays once it's through the oversampler's delay and the line.
                self.pending.push_back((self.la.saturating_sub(TP_DELAY + 2), ceiling / tp));
            }
        } else {
            self.tp.skip(&self.frame);
        }
        let mut lim = self.lim + (1.0 - self.lim) * self.rel;
        let span = self.la.saturating_sub(TP_DELAY + 2).max(1) as f32;
        self.pending.retain_mut(|(left, need)| {
            // A straight ramp down to what the peak needs, reached as it plays.
            lim = lim.min(*need + (1.0 - *need) * (*left as f32 / span));
            if *left == 0 {
                return false;
            }
            *left -= 1;
            true
        });
        self.lim = lim;
        if lim < 0.9999 {
            self.stats.limited += 1;
        }
        self.out_gain = g * lim;
        self.stats.lowest_steady_db = self.stats.lowest_steady_db.min(steady);
    }

    /// Every 100 ms: the slow estimate, and the "before" for jumps.
    fn step(&mut self, step: f64, on: bool) {
        if self.recent.len() == LONG_STEPS {
            self.recent.pop_front();
        }
        self.recent.push_back(step);
        if std::mem::take(&mut self.sounding) {
            OWN_SOUND_AT.store(super::now_ms(), Ordering::Relaxed);
        }
        if !on {
            return;
        }
        if let Some(db) = self.measured.as_ref().and_then(|m| m.get()) {
            self.steady_to = (db + self.above as f32).min(0.0);
            return;
        }
        // Gated loudness over the last 30 s, from 400 ms blocks every 100 ms.
        let n = self.recent.len();
        if n >= 4 {
            let blocks = (3..n).map(|i| (self.recent[i] + self.recent[i - 1] + self.recent[i - 2] + self.recent[i - 3]) / 4.0);
            if let Some(l) = meter::gated(blocks) {
                self.steady_to = super::cut_for(l - self.above) as f32;
            }
        }
    }

    /// The most gain a new or sudden sound allows, dB (0 when there's none): what keeps it at
    /// [`super::JUMP_RISE`] above the three seconds before, and never under
    /// [`super::JUMP_FLOOR`].
    fn allowed(&self) -> f32 {
        let fast = meter::lufs(self.fast);
        if fast <= super::JUMP_FLOOR {
            return 0.0;
        }
        let n = self.recent.len();
        let before: Vec<f64> = BEFORE.filter_map(|back| n.checked_sub(back + 1).map(|i| self.recent[i])).collect();
        let before = if before.is_empty() { f64::NEG_INFINITY } else { meter::lufs(before.iter().sum::<f64>() / before.len() as f64) };
        let cap = (before + self.steady_to as f64 + super::JUMP_RISE).max(super::JUMP_FLOOR);
        (cap - fast).min(0.0) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::super::meter::tests::sine;
    use super::*;

    fn run(g: &mut Guard, s: &[f32]) -> Vec<f32> {
        let mut out = s.to_vec();
        for part in out.chunks_mut(480) {
            g.process(part);
        }
        out
    }

    fn rms_db(s: &[f32]) -> f64 {
        10.0 * (s.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / s.len().max(1) as f64).log10()
    }

    #[test]
    fn a_measured_gain_is_one_steady_gain() {
        super::super::set_for_test(true);
        let rate = 48_000;
        // Loud, then quiet, then loud: the same gain all through once it's measured.
        let mut s = sine(rate, 2, 440.0, -3.0, 2.0, 0.0);
        s.extend(sine(rate, 2, 440.0, -30.0, 2.0, 0.0));
        s.extend(sine(rate, 2, 440.0, -3.0, 2.0, 0.0));
        let steady = Steady::new();
        steady.set(-10.0);
        let mut g = Guard::new(rate, 2).measured(steady);
        // A few seconds of silence first.
        run(&mut g, &vec![0.0; rate as usize * 4 * 2]);
        let out = run(&mut g, &s);
        let la = g.la * 2;
        for (i, (o, x)) in out[la..].iter().zip(&s).enumerate() {
            assert!((o - x * db_to_gain(-10.0)).abs() < 1e-5, "sample {i}: {o} vs {x}");
        }
        assert_eq!(g.stats.limited, 0);
        assert_eq!(g.stats.jumped, 0);
    }

    /// The guard's output from `at` (an index into its input) on, `t` seconds in: past its delay.
    fn at_s(g: &Guard, rate: u32, ch: usize, at: usize) -> impl Fn(f64) -> usize {
        let start = at + g.la * ch;
        move |t: f64| start + (rate as f64 * t) as usize * ch
    }

    #[test]
    fn a_blast_after_quiet_is_held_from_its_first_sample() {
        super::super::set_for_test(true);
        let rate = 48_000;
        // 4 s at -40 dBFS, then a full-scale blast (the "earrape" clip): about 0 LUFS.
        let mut s = sine(rate, 2, 1000.0, -40.0, 4.0, 0.0);
        let at = s.len();
        s.extend(sine(rate, 2, 1000.0, 0.0, 6.0, 0.0));
        let mut g = Guard::new(rate, 2);
        let out = run(&mut g, &s);
        let ms = at_s(&g, rate, 2, at);
        // Its first 5 ms already play at the jump floor (-5 LUFS, -8 dB RMS), not the blast's
        // 0 LUFS (-3 dB RMS).
        let first = rms_db(&out[ms(0.0)..ms(0.005)]);
        assert!(first < -7.5, "first 5 ms {first:.1}");
        // Peaks never pass the ceiling.
        let peak = out[ms(0.0)..].iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!(peak <= db_to_gain(super::super::CEILING_DBTP) + 1e-3, "peak {peak}");
        // Then down to the target with the talk-over fade, and never back up: each 100 ms is no
        // louder than the one before.
        let profile: Vec<f64> = (0..59).map(|t| rms_db(&out[ms(t as f64 * 0.1)..ms(t as f64 * 0.1 + 0.1)])).collect();
        assert!(profile[0] < -7.5 && profile.windows(2).all(|w| w[1] <= w[0] + 0.1), "by 100 ms: {profile:.1?}");
        let late = rms_db(&out[ms(5.4)..ms(5.9)]);
        assert!((late - (super::super::TARGET - 3.0)).abs() < 1.0, "late {late:.1}");
        assert!(g.stats.jumped > 0);
    }

    #[test]
    fn a_loud_start_is_held_from_its_first_sample() {
        super::super::set_for_test(true);
        // A new sound out of nothing, at full scale from its first sample.
        let rate = 44_100;
        let s = sine(rate, 2, 300.0, 0.0, 1.0, 0.0);
        let mut g = Guard::new(rate, 2);
        let out = run(&mut g, &s);
        let ms = at_s(&g, rate, 2, 0);
        let first = rms_db(&out[ms(0.0)..ms(0.005)]);
        assert!(first < -7.5, "first 5 ms {first:.1}");
        let peak = out.iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!(peak <= db_to_gain(super::super::CEILING_DBTP) + 1e-3, "peak {peak}");
    }

    #[test]
    fn a_gradual_rise_comes_down_with_the_fade() {
        super::super::set_for_test(true);
        // A tone growing 1 dB a second from -30 to 0 dBFS: never a jump, only the steady gain
        // (moving with the talk-over fade), and by the end it's well under what came in.
        let rate = 48_000;
        let secs = 30.0;
        let n = (rate as f64 * secs) as usize;
        let s: Vec<f32> = (0..n)
            .flat_map(|i| {
                let t = i as f64 / rate as f64;
                let v = (db_to_gain((-30.0 + t) as f32) as f64 * (2.0 * std::f64::consts::PI * 440.0 * t).sin()) as f32;
                [v, v]
            })
            .collect();
        let mut g = Guard::new(rate, 2);
        let out = run(&mut g, &s);
        assert_eq!(g.stats.jumped, 0);
        let end = (n - rate as usize) * 2;
        let (o, x) = (rms_db(&out[end..]), rms_db(&s[end - g.la * 2..s.len() - g.la * 2]));
        assert!(o < x - 5.0, "out {o:.1}, in {x:.1}");
    }

    #[test]
    fn music_level_sound_passes_untouched() {
        super::super::set_for_test(true);
        // A steady tone near -20 LUFS, then 6 dB louder for a second: no jump, no limiting, no
        // gain (the 30 s estimate stays under the target).
        let rate = 44_100;
        let mut s = sine(rate, 2, 220.0, -20.0, 5.0, 0.0);
        s.extend(sine(rate, 2, 220.0, -14.0, 1.0, 0.0));
        let mut g = Guard::new(rate, 2);
        let out = run(&mut g, &s);
        assert_eq!(g.stats.jumped, 0);
        assert_eq!(g.stats.limited, 0);
        let la = g.la * 2;
        assert!(out[la..].iter().zip(&s).all(|(o, x)| (o - x).abs() < 1e-6));
    }

    #[test]
    fn off_passes_everything() {
        super::super::set_for_test(false);
        // (Per thread: other tests keep it on.)
        let rate = 48_000;
        let s = sine(rate, 1, 1000.0, 0.0, 3.0, 0.0);
        let mut g = Guard::new(rate, 1);
        let out = run(&mut g, &s);
        assert!(out[g.la..].iter().zip(&s).all(|(o, x)| (o - x).abs() < 1e-6));
        super::super::set_for_test(true);
    }
}
