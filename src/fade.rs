//! Panoram's one fade for its own sound: a gain that moves to a new level in a straight line, a
//! sample at a time. Everything that turns Pano's sound down or up smoothly uses it (the rule,
//! Dec 23, 2026): Pano's voice when someone talks over it (speaker.rs, interrupt.rs), a clip
//! turned down while people talk (clip/player.rs), and safe listening bringing a sound that grew
//! too loud back down (safe_listening/guard.rs). New code that fades sound uses this; it doesn't
//! write its own.

/// Talking over Pano: how long the way down takes, and the way back up (ms).
pub const DOWN_MS: f32 = 60.0;
pub const UP_MS: f32 = 150.0;

/// A gain (1 is full) on its way to a target.
#[derive(Debug, Clone, Copy)]
pub struct Fade {
    gain: f32,
    target: f32,
    /// Change per sample.
    step: f32,
}

impl Fade {
    pub const fn new(gain: f32) -> Fade {
        Fade { gain, target: gain, step: 0.0 }
    }

    /// Fades from where it is to `target` over `ms`, at `rate` samples a second.
    pub fn to(&mut self, target: f32, ms: f32, rate: f32) {
        self.target = target;
        self.step = (self.gain - target).abs().max(1e-3) / (rate * ms.max(1.0) / 1000.0);
    }

    /// The talk-over fade to `target`: down over [`DOWN_MS`], up over [`UP_MS`].
    pub fn talk_over(&mut self, target: f32, rate: f32) {
        let ms = if target < self.gain { DOWN_MS } else { UP_MS };
        self.to(target, ms, rate);
    }

    /// Goes to `gain` at once.
    pub fn set(&mut self, gain: f32) {
        *self = Fade::new(gain);
    }

    pub fn gain(&self) -> f32 {
        self.gain
    }

    pub fn target(&self) -> f32 {
        self.target
    }

    /// One sample on: the gain for it.
    #[inline]
    pub fn next(&mut self) -> f32 {
        if self.gain != self.target {
            self.gain = if self.gain < self.target { (self.gain + self.step).min(self.target) } else { (self.gain - self.step).max(self.target) };
        }
        self.gain
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reaches_the_target_in_a_straight_line_on_time() {
        let rate = 48_000.0;
        let mut f = Fade::new(1.0);
        f.talk_over(0.33, rate);
        let n = (rate * DOWN_MS / 1000.0) as usize;
        let g: Vec<f32> = (0..n).map(|_| f.next()).collect();
        assert!((g[n - 1] - 0.33).abs() < 1e-3, "{}", g[n - 1]);
        assert!((g[n / 2] - (1.0 + 0.33) / 2.0).abs() < 1e-2);
        f.talk_over(1.0, rate);
        let n = (rate * UP_MS / 1000.0) as usize;
        for _ in 0..n {
            f.next();
        }
        assert!((f.gain() - 1.0).abs() < 1e-3);
    }
}
