//! A formula, in a panel: maths set as it's printed (layout.rs), from the LaTeX the calculate
//! tool worked out, with its exact result ("… = 22"). It comes with the reply that explains it,
//! and leaves with that reply. A formula wider than the bubble is shrunk to fit.

pub mod layout;
pub mod speech;
pub mod tree;

use super::{panel, At, Kind, Widget};
use crate::bar_style::{look, PAD, TEXT_PX};
use crate::overlay::over;
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[cfg(not(test))]
static OFFERED: Mutex<Option<(Instant, String)>> = Mutex::new(None);

// Tests run side by side, each offering and taking on its own thread.
#[cfg(test)]
thread_local! {
    static OFFERED: Mutex<Option<(Instant, String)>> = const { Mutex::new(None) };
}

#[cfg(not(test))]
fn offered<R>(f: impl FnOnce(&mut Option<(Instant, String)>) -> R) -> Option<R> {
    OFFERED.lock().ok().map(|mut o| f(&mut o))
}

#[cfg(test)]
fn offered<R>(f: impl FnOnce(&mut Option<(Instant, String)>) -> R) -> Option<R> {
    OFFERED.with(|o| o.lock().ok().map(|mut o| f(&mut o)))
}

/// A formula worked out, as LaTeX, to show with the next message Pano puts up.
pub fn offer(latex: &str) {
    if latex.trim().is_empty() {
        return;
    }
    offered(|o| *o = Some((Instant::now(), latex.to_string())));
}

/// What was offered for the message going up now, once; one offered long ago is dropped.
pub fn take() -> Option<String> {
    let (at, latex) = offered(|o| o.take())??;
    (at.elapsed() < Duration::from_secs(5)).then_some(latex)
}

pub struct Maths {
    dpi: f32,
    ink: layout::Ink,
    latex: String,
}

/// A formula's ink at a scale, at most `max_w` across (downloaded widgets' `maths`, packs.rs).
pub fn ink(latex: &str, dpi: f32, max_w: f32) -> Option<layout::Ink> {
    layout::draw(&tree::read(latex), TEXT_PX * dpi, max_w.max(1.0))
}


impl Maths {
    /// The formula laid out in the room across the bubble; None without the font.
    pub fn new(latex: &str, dpi: f32, max_w: f32) -> Option<Maths> {
        let pad = PAD * dpi;
        let ink = layout::draw(&tree::read(latex), TEXT_PX * dpi, (max_w - 2.0 * pad).max(1.0))?;
        Some(Maths { dpi, ink, latex: latex.to_string() })
    }
}

impl Widget for Maths {
    fn kind(&self) -> Kind {
        Kind::Maths
    }

    fn size(&self) -> (f32, f32) {
        let pad = PAD * self.dpi;
        (self.ink.w as f32 + 2.0 * pad, self.ink.h as f32 + 2.0 * pad)
    }

    /// A pixel of the panel, the formula centred across it.
    fn paint(&self, x: f32, y: f32, at: &At, c: &mut [f32; 3], a: &mut f32, k: f32) {
        let (w, h) = self.size();
        let w = w.max(at.room);
        if panel(x, y, w, h, self.dpi, c, a, k) <= 0.0 {
            return;
        }
        let ix = x - (w - self.ink.w as f32) / 2.0;
        let iy = y - PAD * self.dpi;
        if ix < 0.0 || iy < 0.0 || ix as usize >= self.ink.w || iy as usize >= self.ink.h {
            return;
        }
        let m = self.ink.alpha[iy as usize * self.ink.w + ix as usize];
        if m > 0 {
            over(c, a, look().text, m as f32 / 255.0 * k);
        }
    }

    fn moving(&self, _reduce: bool) -> bool {
        false
    }

    /// The formula, as LaTeX (the pack lays it out with `maths`).
    fn pack_data(&self) -> Option<serde_json::Value> {
        Some(serde_json::json!({ "latex": self.latex }))
    }
}
