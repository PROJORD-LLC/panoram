//! The games' look, given by the host: Projord's colours and the bubble's sizes (in Panoram,
//! `crate::game_host` fills it from bar_style.rs and assets/projord-look.json). The games keep no
//! colour of their own, only mixes of these: card faces are the bubble's text colour, the inks
//! its background and the red orb, the card back Pano's blue orb; the pool balls are the plans'
//! orb colours (gold, blue, red, purple, orange, green), the cloth Pano's blue deep in the dark.
//!
//! Pure data, so the games build for WebAssembly as well as natively.

use crate::games::canvas::{mix, scale, Rgb};
use std::sync::OnceLock;

/// An orb's colours: highlight, body, rim.
pub type Orb = [Rgb; 3];

#[derive(Clone, Debug)]
pub struct Style {
    pub text: Rgb,
    pub fill: Rgb,
    pub light: Rgb,
    pub link: Rgb,
    /// Opacities of `text` over `fill`: a panel, a hairline, secondary words.
    pub panel: f32,
    pub line: f32,
    pub dim: f32,
    /// The orbs, by Projord's names.
    pub pro: Orb,
    pub plus: Orb,
    pub max: Orb,
    pub enterprise: Orb,
    pub warning: Orb,
    pub stop: Orb,
    pub token: Orb,
    /// The bubble's sizes (logical pixels): the one text size, a line, the gap and half-gap,
    /// the panel corner.
    pub text_px: f32,
    pub line_h: f32,
    pub gap: f32,
    pub half: f32,
    pub corner: f32,
}

impl Style {
    /// Greys, for a host that hasn't given its look (tests of the games alone).
    pub fn plain() -> Style {
        let g = |v: f32| [v, v, v];
        let o = |v: f32| [g(v + 60.0), g(v), g(v + 30.0)];
        Style {
            text: g(240.0),
            fill: g(12.0),
            light: g(255.0),
            link: g(180.0),
            panel: 0.06,
            line: 0.14,
            dim: 0.62,
            pro: o(100.0),
            plus: o(110.0),
            max: o(90.0),
            enterprise: o(150.0),
            warning: o(130.0),
            stop: o(80.0),
            token: o(160.0),
            text_px: 20.0,
            line_h: 28.0,
            gap: 14.0,
            half: 7.0,
            corner: 14.0,
        }
    }
}

static STYLE: OnceLock<Style> = OnceLock::new();

/// The host gives its look once, before any game is drawn.
pub fn set(style: Style) {
    let _ = STYLE.set(style);
}

pub fn style() -> &'static Style {
    STYLE.get_or_init(Style::plain)
}

pub fn text() -> Rgb {
    style().text
}
pub fn fill() -> Rgb {
    style().fill
}
pub fn light() -> Rgb {
    style().light
}
pub fn panel_alpha() -> f32 {
    style().panel
}
pub fn line_alpha() -> f32 {
    style().line
}
pub fn dim_alpha() -> f32 {
    style().dim
}

pub fn card_face() -> Rgb {
    style().text
}
pub fn card_black() -> Rgb {
    style().fill
}
pub fn card_red() -> Rgb {
    style().stop[1]
}
pub fn card_edge() -> Rgb {
    mix(style().text, style().fill, 0.35)
}
/// The card back: Pano's orb.
pub fn back() -> Orb {
    style().pro
}
/// A hint's glow, the cue ball in hand and a called pocket: Pano's blue.
pub fn glow() -> Rgb {
    style().pro[0]
}

/// The cloth: Pano's blue, deep in the bubble's dark.
pub fn cloth() -> Rgb {
    mix(style().fill, style().pro[1], 0.42)
}
/// The rails: the bubble's dark warmed by the gold orb, like dark wood.
pub fn rail() -> Rgb {
    mix(style().fill, style().enterprise[1], 0.13)
}
pub fn pocket() -> Rgb {
    scale(style().fill, 0.5)
}

/// A pool ball's colours by number. Solids and stripes share a colour: 1 and 9 gold, 2 and 10
/// blue, 3 and 11 red, 4 and 12 purple, 5 and 13 orange, 6 and 14 green, 7 and 15 deep red; the
/// 8 is the bubble's dark, the cue ball its light.
pub fn ball(n: u8) -> Orb {
    let s = style();
    match n {
        0 => [s.light, s.text, mix(s.text, s.token[1], 0.3)],
        8 => [mix(s.fill, s.light, 0.25), mix(s.fill, s.light, 0.06), s.fill],
        _ => {
            let o = [s.enterprise, s.pro, s.stop, s.max, s.warning, s.plus, s.stop][((n - 1) % 8) as usize];
            if n % 8 == 7 {
                [scale(o[0], 0.75), scale(o[1], 0.62), scale(o[2], 0.6)]
            } else {
                o
            }
        }
    }
}

pub fn ball_white() -> Rgb {
    style().text
}
pub fn ball_ink() -> Rgb {
    style().fill
}
/// The cue: pale wood for the shaft, the bubble's dark for the butt.
pub fn cue_shaft() -> Rgb {
    mix(style().text, style().enterprise[0], 0.35)
}
pub fn cue_butt() -> Rgb {
    mix(style().fill, style().light, 0.08)
}
