//! A click's ripple: one ring that grows out from where Pano clicked and fades as it goes, round
//! the on-screen pointer's tip (pointer.rs).

/// How long a ripple runs, in seconds.
pub const LIFE: f32 = 0.45;
/// Its radius at the start, in pixels at 100% scaling.
pub const START: f32 = 4.0;
/// How far it grows round the pointer's tip.
pub const POINTER_REACH: f32 = 26.0;
/// How far the ring reaches either side of its middle, at 100%.
const BAND: f32 = 2.0;
/// Its strength at the start.
const STRENGTH: f32 = 0.9;

/// Eased in and out (cubic): slow to start, quick through the middle, settling at the end.
pub fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

/// How strongly a ripple `age` seconds old shows at `dist` pixels from where it started, growing
/// to `reach` pixels (at 100%) from [`START`] over [`LIFE`] seconds. 0 before it starts and once
/// it's over.
pub fn at(age: f32, dist: f32, reach: f32, dpi: f32) -> f32 {
    let t = age / LIFE;
    if !(0.0..1.0).contains(&t) {
        return 0.0;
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
        assert!(at(0.0, START, POINTER_REACH, 1.0) > 0.8);
        let mid = START + (POINTER_REACH - START) * ease(0.5);
        assert!(at(LIFE / 2.0, mid, POINTER_REACH, 1.0) > 0.4);
        assert_eq!(at(LIFE / 2.0, 1.0, POINTER_REACH, 1.0), 0.0);
        assert_eq!(at(LIFE, POINTER_REACH, POINTER_REACH, 1.0), 0.0);
        assert_eq!(at(-0.1, START, POINTER_REACH, 1.0), 0.0);
    }
}
