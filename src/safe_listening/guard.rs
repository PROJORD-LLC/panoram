//! The guard every one of Panoram's own sounds passes through on its way to the speakers (its
//! voice, chimes, clips, the metronome, and any widget or game sound). Three parts, in order:
//!
//! 1. **One steady gain.** A clip measured whole before it plays ([`super::measure_clip`]) gets
//!    one gain for all of it, so its own loud and quiet parts stay as they were. Sound with no
//!    known end is measured as it plays: gated loudness over the last 30 seconds, followed
//!    slowly (2 dB a second down, 1 dB a second up).
//! 2. **Sudden jumps.** When the sound leaps more than [`super::JUMP_RISE`] LU above the three
//!    seconds before it and past [`super::JUMP_FLOOR`] (a blast after quiet), it's held to that
//!    level and let back over the following seconds as the jump becomes the new level.
//! 3. **True-peak limiter** at [`super::CEILING_DBTP`]: only peaks that would otherwise clip.
//!
//! None of it raises anything: it only ever lowers. The sound is delayed 2 ms so a jump or a
//! peak is caught before it plays. Nothing is kept beyond the last 3.5 seconds of loudness
//! figures (numbers, not sound).

use super::meter::{self, KWeight, Steps, TruePeak, TP_DELAY};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;

/// How far ahead the guard sees: the delay it adds.
const LOOKAHEAD_MS: f64 = 2.0;
/// The fast loudness that catches jumps: power smoothed over this.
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
    /// The lowest steady gain used, dB.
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
    steady_db: f32,
    steady_to: f32,
    fast: f64,
    fast_a: f64,
    jump_db: f32,
    /// Frames until a big sample's neighbourhood has been checked by the oversampler.
    hot: usize,
    /// Limiter requirements not yet played: frames until they play, and the gain they need.
    pending: VecDeque<(usize, f32)>,
    lim: f32,
    rel: f32,
    /// dB per frame the steady gain and the jump guard move by.
    down_step: f32,
    up_step: f32,
    measured_step: f32,
    jump_release: f32,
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
        let per_frame = |db_per_s: f64| (db_per_s / rate_f) as f32;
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
            steady_db: 0.0,
            steady_to: 0.0,
            fast: 0.0,
            fast_a: 1.0 - (-1000.0 / (FAST_MS * rate_f)).exp(),
            jump_db: 0.0,
            hot: 0,
            pending: VecDeque::new(),
            lim: 1.0,
            rel: 1.0 - (-1000.0 / (RELEASE_MS * rate_f)).exp() as f32,
            down_step: per_frame(2.0),
            up_step: per_frame(1.0),
            measured_step: per_frame(3.0),
            jump_release: per_frame(6.0),
            out_gain: 1.0,
            sounding: false,
            stats: Stats::default(),
        }
    }

    /// Uses a gain measured over the whole sound once it's known ([`Steady::set`]); until then
    /// it measures as it plays.
    pub fn measured(mut self, steady: Steady) -> Guard {
        if let Some(db) = steady.get() {
            self.steady_db = db.min(0.0);
            self.steady_to = self.steady_db;
        }
        self.measured = Some(steady);
        self
    }

    /// The next interleaved sample in; the sample to play out (2 ms behind).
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
        let steady = db_to_gain(self.steady_db);
        self.fast += self.fast_a * (p * (steady * steady) as f64 - self.fast);
        if p > 1e-10 {
            self.sounding = true;
        }
        if let Some((step, _)) = self.steps.push(p) {
            self.step(step, on);
        }

        // The steady gain glides to where it should be.
        let before_total = self.steady_db + self.jump_db;
        let to = if on { self.steady_to } else { 0.0 };
        let rate = if self.measured.as_ref().and_then(|m| m.get()).is_some() {
            self.measured_step
        } else if to < self.steady_db {
            self.down_step
        } else {
            self.up_step
        };
        self.steady_db += (to - self.steady_db).clamp(-rate, rate);

        // Sudden jumps, judged on the sound after the steady gain.
        let need = if on { self.jump_need() } else { 0.0 };
        if need < self.jump_db {
            self.jump_db = need;
        } else {
            self.jump_db = (self.jump_db + self.jump_release).min(need);
            // While the steady gain is still coming down to meet a louder sound, the hold lets go
            // only as fast as it does: the sound never rises back between the two.
            if self.steady_to < self.steady_db - 0.05 {
                self.jump_db = self.jump_db.min(before_total - self.steady_db).min(0.0);
            }
        }
        if self.jump_db < -0.01 {
            self.stats.jumped += 1;
        }

        // Peaks that would clip, between samples too.
        let g = db_to_gain(self.steady_db + self.jump_db);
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
        self.stats.lowest_steady_db = self.stats.lowest_steady_db.min(self.steady_db);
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

    /// The jump guard's gain now, dB (0 when there's no jump).
    fn jump_need(&self) -> f32 {
        let fast = meter::lufs(self.fast);
        if fast <= super::JUMP_FLOOR {
            return 0.0;
        }
        let n = self.recent.len();
        let before: Vec<f64> = BEFORE.filter_map(|back| n.checked_sub(back + 1).map(|i| self.recent[i])).collect();
        let steady = db_to_gain(self.steady_db) as f64;
        let before = if before.is_empty() { f64::NEG_INFINITY } else { meter::lufs(before.iter().sum::<f64>() / before.len() as f64 * steady * steady) };
        let cap = (before + super::JUMP_RISE).max(super::JUMP_FLOOR);
        if fast > cap { (cap - fast) as f32 } else { 0.0 }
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
        // Let it settle at -10 dB first (it glides at 3 dB a second from 0).
        run(&mut g, &vec![0.0; rate as usize * 4 * 2]);
        let out = run(&mut g, &s);
        let la = g.la * 2;
        for (i, (o, x)) in out[la..].iter().zip(&s).enumerate() {
            assert!((o - x * db_to_gain(-10.0)).abs() < 1e-5, "sample {i}: {o} vs {x}");
        }
        assert_eq!(g.stats.limited, 0);
        assert_eq!(g.stats.jumped, 0);
    }

    #[test]
    fn a_blast_after_quiet_is_held_and_let_back() {
        super::super::set_for_test(true);
        let rate = 48_000;
        // 4 s at -40 dBFS, then a full-scale blast (the "earrape" clip).
        let mut s = sine(rate, 2, 1000.0, -40.0, 4.0, 0.0);
        let at = s.len();
        s.extend(sine(rate, 2, 1000.0, 0.0, 6.0, 0.0));
        let mut g = Guard::new(rate, 2);
        let out = run(&mut g, &s);
        let ms = |t: f64| at + (rate as f64 * t) as usize * 2;
        // 50 ms in: held near the jump cap, far below the blast's 0 LUFS.
        let early = rms_db(&out[ms(0.05)..ms(0.25)]);
        assert!(early < -6.0 && early > -14.0, "early {early:.1}");
        // Peaks never pass the ceiling (beyond the first frames the detector needs).
        let peak = out[ms(0.01)..].iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!(peak <= db_to_gain(super::super::CEILING_DBTP) + 1e-3, "peak {peak}");
        // Seconds on, the jump guard has let go and the slow estimate holds it down instead:
        // never louder than while held.
        let late = rms_db(&out[ms(5.5)..ms(6.0)]);
        assert!(late < early + 1.0 && late > -25.0, "late {late:.1} early {early:.1}");
        let profile: Vec<i32> = (0..60).map(|t| rms_db(&out[ms(t as f64 * 0.1)..ms(t as f64 * 0.1 + 0.1)]).round() as i32).collect();
        assert!(profile.iter().all(|p| (*p as f64) < early + 1.5), "early {early:.1}, by 100 ms: {profile:?}");
        assert!(g.stats.jumped > 0);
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
