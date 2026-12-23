//! A click's ripple: one ring that grows out from where Pano clicked and fades as it goes. The one
//! component for every click Pano shows: round the on-screen pointer's tip (pointer.rs), and
//! through the bubble from the mini bubble's side while Pano holds the mouse and keyboard
//! (overlay.rs, control.rs), with the same timing, easing, width and fade.
//!
//! A key's ripple is the same ring, smaller and twice as quick ([`life`], [`SMALL_REACH`]). With
//! reduced motion, the bubble's ripples are one brief fade each instead of a moving ring.

/// How long a ripple runs, in seconds.
pub const LIFE: f32 = 0.45;
/// Its radius at the start, in pixels at 100% scaling.
pub const START: f32 = 4.0;
/// How far it grows round the pointer's tip.
pub const POINTER_REACH: f32 = 26.0;
/// How far a key's or a scroll's small ripple grows, at 100%.
pub const SMALL_REACH: f32 = 14.0;
/// How far the ring reaches either side of its middle, at 100%.
const BAND: f32 = 2.0;
/// Its strength at the start, and the reduced-motion fade's.
const STRENGTH: f32 = 0.9;
const STILL_STRENGTH: f32 = 0.25;

/// Eased in and out (cubic): slow to start, quick through the middle, settling at the end.
pub fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

/// How long a ripple runs: a click's [`LIFE`], a key's half that.
pub fn life(small: bool) -> f32 {
    if small {
        LIFE / 2.0
    } else {
        LIFE
    }
}

/// How strongly a ripple `age` seconds old shows at `dist` pixels from where it started, growing
/// to `reach` pixels (at 100%) from [`START`] over `life` seconds. 0 before it starts and once
/// it's over.
pub fn at(age: f32, dist: f32, reach: f32, life: f32, dpi: f32, reduce: bool) -> f32 {
    let t = age / life;
    if !(0.0..1.0).contains(&t) {
        return 0.0;
    }
    if reduce {
        return if dist <= reach * dpi { STILL_STRENGTH * (1.0 - t) } else { 0.0 };
    }
    let r = (START + (reach - START) * ease(t)) * dpi;
    (1.0 - (dist - r).abs() / (BAND * dpi)).max(0.0) * (1.0 - t) * STRENGTH
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grows_and_fades_once() {
        // On its ring as it grows, nothing well inside it, and gone at the end.
        assert!(at(0.0, START, POINTER_REACH, LIFE, 1.0, false) > 0.8);
        let mid = START + (POINTER_REACH - START) * ease(0.5);
        assert!(at(LIFE / 2.0, mid, POINTER_REACH, LIFE, 1.0, false) > 0.4);
        assert_eq!(at(LIFE / 2.0, 1.0, POINTER_REACH, LIFE, 1.0, false), 0.0);
        assert_eq!(at(LIFE, POINTER_REACH, POINTER_REACH, LIFE, 1.0, false), 0.0);
        assert_eq!(at(-0.1, START, POINTER_REACH, LIFE, 1.0, false), 0.0);
        // Reduced motion: one soft fade over the whole area, no ring.
        let a = at(0.05, 1.0, POINTER_REACH, LIFE, 1.0, true);
        assert!(a > 0.0 && a == at(0.05, 20.0, POINTER_REACH, LIFE, 1.0, true));
        assert!(at(0.4, 1.0, POINTER_REACH, LIFE, 1.0, true) < a);
    }
}
