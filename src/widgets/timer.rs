//! A timer (exact/timer.rs), in a panel: the time left as a clock over its label, or "Timer"
//! without one (with "+2" when two more run), and the track under them, full when it starts and
//! emptying as it runs. Only the next to end shows; it stays up while any runs.

use super::{panel, text_px, At, Kind, Widget};
use crate::bar_style::{BLOCK_W, HALF, LINE, MIN_TEXT_W, PAD, TEXT_PX, TRACK};
use crate::overlay::{layout, TextBlock};
use std::time::{Duration, Instant};

/// How long the bar keeps drawing after a timer's clock changes: a frame or two.
const TICK_DRAW: Duration = Duration::from_millis(120);

/// What the words say (the clock, how many more, the language, the label).
pub type Key = (String, usize, &'static str, Option<String>);

pub struct Timer {
    dpi: f32,
    text: TextBlock,
    /// The words' and track's width, the panel's height, and the track's top within its inside.
    w: f32,
    h: f32,
    track_y: f32,
    ends: Instant,
    total: Duration,
    key: Key,
    /// When its words last changed: drawn again then (once a second while it runs).
    ticked: Instant,
}

impl Timer {
    /// The next timer to end, laid out again only when its words change; None when none runs.
    /// Returns it and whether its size may have changed.
    pub fn sync(old: Option<Timer>, dpi: f32, max_w: f32) -> (Option<Timer>, bool) {
        let Some(sign) = crate::clock::timer::sign() else { return (None, old.is_some()) };
        let key: Key = (crate::clock::timer::clock(sign.left), sign.more, sign.lang, sign.label.clone());
        let ends = Instant::now() + sign.left;
        if let Some(mut t) = old.filter(|t| t.key == key && t.dpi == dpi) {
            t.ends = ends;
            return (Some(t), false);
        }
        (Some(Timer::lay_out(sign, key, ends, dpi, max_w)), true)
    }

    /// Lays out the words for a timer's sign.
    pub fn lay_out(sign: crate::clock::timer::Sign, key: Key, ends: Instant, dpi: f32, max_w: f32) -> Timer {
        let d = dpi;
        let pad = PAD * d;
        // What it's for when it was set with a label ("Call mom"), else "Timer".
        let label = sign.label.as_deref().map(|l| l.trim().to_string()).unwrap_or_else(|| crate::exact::say::timer_label(sign.lang).to_string());
        let label = if sign.more > 0 { format!("{label} +{}", sign.more) } else { label };
        let lines: Vec<(&str, bool, usize)> = vec![(key.0.as_str(), false, 1), (label.as_str(), false, 1)];
        let text_w = (max_w - 2.0 * pad).max(MIN_TEXT_W * d);
        let text = layout(&lines, TEXT_PX * d, LINE * d, text_w, &[]);
        // At least a block wide, panel included, so it keeps its size as the clock counts down.
        let w = (text.w as f32).max(BLOCK_W * d - 2.0 * pad).min(text_w);
        let track_y = text.h as f32 + HALF * d;
        let h = track_y + TRACK * d + 2.0 * pad;
        Timer { dpi, text, w, h, track_y, ends, total: sign.total, key, ticked: Instant::now() }
    }
}

impl Widget for Timer {
    fn kind(&self) -> Kind {
        Kind::Timer
    }

    fn size(&self) -> (f32, f32) {
        (self.w + 2.0 * PAD * self.dpi, self.h)
    }

    /// A pixel of the panel: the clock and its label, and the track emptying under them.
    fn paint(&self, x: f32, y: f32, at: &At, c: &mut [f32; 3], a: &mut f32, k: f32) {
        let d = self.dpi;
        let (w, h) = self.size();
        let w = w.max(at.room);
        if panel(x, y, w, h, d, c, a, k) <= 0.0 {
            return;
        }
        let pad = PAD * d;
        let (x, y) = (x - pad, y - pad);
        if x < 0.0 || y < 0.0 {
            return;
        }
        text_px(&self.text, x, y, c, a, k);
        let left = self.ends.saturating_duration_since(Instant::now()).as_secs_f32();
        let frac = (left / self.total.as_secs_f32().max(0.001)).clamp(0.0, 1.0);
        super::player::track_px(x, y - self.track_y, w - 2.0 * pad, TRACK * d, Some(frac), c, a, k);
    }

    /// Its clock: drawn for a moment each time it changes (a second), not every frame.
    fn moving(&self, _reduce: bool) -> bool {
        self.ticked.elapsed() < TICK_DRAW
    }
}
