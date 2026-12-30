//! A timer (exact/timer.rs), in a panel: a ring like the usage ring, full when it starts and
//! emptying clockwise as it runs, beside the time left as a large clock over its label, or
//! "Timer" without one (with "+2" when two more run). Only the next to end shows; it stays up
//! while any runs.

use super::{panel, ring_px, text_px, At, Kind, Widget};
use crate::bar_style::{BLOCK_W, CLOCK_LINE, CLOCK_PX, CLOCK_RING as RING_SQUARE, GAP, LINE, MIN_TEXT_W, PAD, PIC, RING_R, TEXT_PX, TRACK};
use crate::overlay::{layout, TextBlock};
use std::time::{Duration, Instant};

/// How long the bar keeps drawing after a timer's clock changes: a frame or two.
const TICK_DRAW: Duration = Duration::from_millis(120);

/// What the words say (the clock, how many more, the language, the label).
pub type Key = (String, usize, &'static str, Option<String>);

pub struct Timer {
    dpi: f32,
    /// The clock, large, and the label under it.
    clock: TextBlock,
    label: TextBlock,
    /// The label's words.
    words: String,
    /// The inside's width and height (the panel's padding not included).
    w: f32,
    h: f32,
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
        // The words start a gap past the ring's square, as a list row's do past its picture.
        let lead = (RING_SQUARE + GAP) * d;
        let text_w = (max_w - 2.0 * pad - lead).max(MIN_TEXT_W * d);
        let clock = layout(&[(key.0.as_str(), false, 1)], CLOCK_PX * d, CLOCK_LINE * d, text_w, &[]);
        let words = label.clone();
        let label = layout(&[(label.as_str(), false, 1)], TEXT_PX * d, LINE * d, text_w, &[]);
        let words_w = (clock.w.max(label.w) as f32).min(text_w);
        // At least a block wide, panel included, so it keeps its size as the clock counts down.
        let w = (lead + words_w).max(BLOCK_W * d - 2.0 * pad);
        let h = (clock.h + label.h) as f32;
        Timer { dpi, clock, label, words, w, h: h.max(RING_SQUARE * d), ends, total: sign.total, key, ticked: Instant::now() }
    }

    /// How much of the timer is left, 0 to 1.
    fn left(&self) -> f32 {
        let left = self.ends.saturating_duration_since(Instant::now()).as_secs_f32();
        (left / self.total.as_secs_f32().max(0.001)).clamp(0.0, 1.0)
    }
}

impl Widget for Timer {
    fn kind(&self) -> Kind {
        Kind::Timer
    }

    fn size(&self) -> (f32, f32) {
        let pad = PAD * self.dpi;
        (self.w + 2.0 * pad, self.h + 2.0 * pad)
    }

    /// A pixel of the panel: the ring, centred on the row's middle, and the clock over its label
    /// beside it, together centred too.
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
        let mid = self.h / 2.0;
        let size = RING_SQUARE * d;
        if x < size {
            // The usage ring's shape, scaled from a picture's square to this one.
            let s = RING_SQUARE / PIC * d;
            ring_px(x - size / 2.0, y - mid, RING_R * s, TRACK / 2.0 * s, self.left(), c, a, k);
            return;
        }
        let tx = x - (RING_SQUARE + GAP) * d;
        let top = mid - (self.clock.h + self.label.h) as f32 / 2.0;
        text_px(&self.clock, tx, y - top, c, a, k);
        text_px(&self.label, tx, y - top - self.clock.h as f32, c, a, k);
    }

    /// The clock and label, and how much is left (0 to 1).
    fn pack_data(&self) -> Option<serde_json::Value> {
        Some(serde_json::json!({ "clock": self.key.0, "label": self.words, "left": self.left() }))
    }

    /// Its clock: drawn for a moment each time it changes (a second), not every frame.
    fn moving(&self, _reduce: bool) -> bool {
        self.ticked.elapsed() < TICK_DRAW
    }
}
