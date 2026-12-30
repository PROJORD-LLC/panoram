//! Widgets: Panoram's custom, complex visual blocks in the bubble, under Pano's words. "Widget" is
//! the official term, and the one Pano uses for them (owner, Dec 23, 2026). A plain line of words,
//! a message or a source icon isn't a widget.
//!
//! The widgets today, in the order the bubble stacks them ([`ALL`]):
//! - **Projord Wallet's card** ([`wallet_card`]): the payment card Pano will use, tilting slowly.
//! - **The list** ([`list`]): pictures beside a few lines each (Projord's plans with their orbs,
//!   the usage orb, credit packs' tokens, a service's products or covers).
//! - **A flight** ([`flight`]): a flight's number and status, where it leaves from and lands, with
//!   local times, and the track between them filled as far as it has come.
//! - **The audio player** ([`player`]): the cover, the title, who it's by and the track; a video
//!   clip's picture above them.
//! - **Downloaded widgets** ([`addon`]): installed the first time they're used, signed by Projord
//!   and run in a sandbox.
//! - **The checkout** ([`checkout`]): a room left clear for the service's own checkout page.
//!
//! Every widget follows one standard (docs/WIDGETS.md):
//! - it implements [`Widget`] (its size within the room it's given, its drawing, whether it moves);
//! - its [`Kind`] says how it leaves, where Pano's line about it comes from, what it takes besides
//!   voice, and the parts it downloads the first time it's used ([`Kind::parts`]);
//! - it has a look in looks.rs named [`Kind::look`], so Pano can explain it;
//! - it draws only from the bubble's one style set (bar_style.rs), with the helpers here.
//!
//! The bar places them (bar_media.rs), GAP apart, and asks each for its pixels.

pub mod addon;
pub mod checkout;
pub mod flight;
pub mod list;
pub mod maths;
pub mod parts;
pub mod picture;
pub mod player;
pub mod packed;
pub mod progress;
pub mod timer;
pub mod wallet_card;
pub mod weather;

pub use picture::{Fitted, Picture};

use crate::bar_style::{corner_for, look, CORNER};
use crate::overlay::{over, TextBlock};

/// Which widget.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    WalletCard,
    List,
    /// A flight found by flight_status (flights.rs): its status, both ends and how far it has come.
    Flight,
    /// A forecast from the weather tool (weather.rs): the sky and temperature now, the coming days.
    Weather,
    /// A formula the calculate tool worked out (exact/algebra), set as maths, with its result.
    Maths,
    Player,
    /// The next timer to end (exact/timer.rs): its clock, label and track.
    Timer,
    /// What's downloading (transfers.rs): how far, and what it is.
    Progress,
    /// A downloaded widget (addon/): its code and parts install on first use, signed and sandboxed.
    AddOn,
    Checkout,
}

/// Every widget, in the order the bubble stacks them, top to bottom.
pub const ALL: &[Kind] = &[Kind::WalletCard, Kind::List, Kind::Flight, Kind::Weather, Kind::Maths, Kind::Player, Kind::Timer, Kind::Progress, Kind::AddOn, Kind::Checkout];

/// How a widget leaves the bubble.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Leaves {
    /// With the message it came up with (the next message, or the bubble closing, takes it down).
    WithMessage,
    /// When what it shows is over: the sound ends or stops, or the person closes it. The bubble
    /// stays open meanwhile.
    WhenOver,
}

/// Where Pano's line about what a widget shows comes from (Pano says what it shows).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Says {
    /// The message it's offered with, put up and spoken just after it's offered; the message
    /// names what the widget shows.
    ItsMessage,
    /// What's playing, when the person asks or asked Pano to play it ("what's playing?").
    WhenAsked,
    /// The message that opened it, and a line when it ends (paid, or closed with nothing bought).
    ItsMessageAndTheEnd,
    /// The message that opened it, and the lines it hands Pano (`say`, sandbox.rs); Pano says
    /// when it stops by itself.
    ItsOwnLines,
    /// Nothing: a status, like the bubble's status line, shown and never spoken (what's
    /// downloading and how far).
    Status,
}

/// What a widget takes besides voice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    /// Voice only: nothing on it is clicked.
    Voice,
    /// A service's own page that takes clicks and typing, because a card number can't safely be
    /// said aloud (owner, Dec 21, 2026). The bubble leaves its room clear.
    Page,
    /// Voice, and the mouse or touch while it's focused: downloaded widgets only (owner, Dec 23, 2026).
    VoiceAndPointer,
}

impl Kind {
    /// Its look's name in looks.rs `LOOKS` (each widget's ends in "Widget").
    pub const fn look(self) -> &'static str {
        match self {
            Kind::WalletCard => "WalletCardWidget",
            Kind::List => "ListWidget",
            Kind::Flight => "FlightWidget",
            Kind::Weather => "WeatherWidget",
            Kind::Maths => "MathsWidget",
            Kind::Player => "PlayerWidget",
            Kind::Timer => "TimerWidget",
            Kind::Progress => "ProgressWidget",
            Kind::AddOn => "AddOnWidget",
            Kind::Checkout => "CheckoutWidget",
        }
    }

    /// Its folder name for downloaded parts, and its name in logs.
    pub const fn name(self) -> &'static str {
        match self {
            Kind::WalletCard => "wallet-card",
            Kind::List => "list",
            Kind::Flight => "flight",
            Kind::Weather => "weather",
            Kind::Maths => "maths",
            Kind::Player => "player",
            Kind::Timer => "timer",
            Kind::Progress => "progress",
            Kind::AddOn => "add-on",
            Kind::Checkout => "checkout",
        }
    }

    pub const fn leaves(self) -> Leaves {
        match self {
            Kind::WalletCard | Kind::List | Kind::Flight | Kind::Weather | Kind::Maths => Leaves::WithMessage,
            Kind::Player | Kind::Timer | Kind::Progress | Kind::AddOn | Kind::Checkout => Leaves::WhenOver,
        }
    }

    // Read by the standard's tests and docs/WIDGETS.md; each widget's code follows it.
    #[cfg_attr(not(test), allow(dead_code))]
    pub const fn says(self) -> Says {
        match self {
            Kind::WalletCard | Kind::List | Kind::Flight | Kind::Weather | Kind::Maths => Says::ItsMessage,
            Kind::Player => Says::WhenAsked,
            // Pano says the timer is set, and says its label when it rings.
            Kind::Timer => Says::ItsMessageAndTheEnd,
            Kind::Checkout => Says::ItsMessageAndTheEnd,
            Kind::AddOn => Says::ItsOwnLines,
            Kind::Progress => Says::Status,
        }
    }

    pub const fn input(self) -> Input {
        match self {
            Kind::Checkout => Input::Page,
            Kind::AddOn => Input::VoiceAndPointer,
            _ => Input::Voice,
        }
    }

    /// Whether it's drawn in a panel stretched across the bubble (else at its own width).
    pub const fn panel(self) -> bool {
        matches!(self, Kind::List | Kind::Flight | Kind::Weather | Kind::Maths | Kind::Player | Kind::Timer | Kind::Progress)
    }

    /// The heavy parts (textures, pictures, sounds, large data) a built-in widget downloads the
    /// first time it's used ([`parts`]). None for today's: they're small, drawn by code, and
    /// needed offline or for core flows (buying a plan, paying with the Wallet). A downloaded
    /// widget's parts come in its own signed pack (addon/).
    pub const fn parts(self) -> &'static [parts::Part] {
        match self {
            Kind::WalletCard | Kind::List | Kind::Flight | Kind::Weather | Kind::Maths | Kind::Player | Kind::Timer | Kind::Progress | Kind::AddOn | Kind::Checkout => &[],
        }
    }

    /// Whether its code ships in the app (else it's downloaded, signed and sandboxed: addon/).
    #[cfg_attr(not(test), allow(dead_code))]
    pub const fn built_in(self) -> bool {
        !matches!(self, Kind::AddOn)
    }
}

/// What every widget is asked for each frame.
pub struct At {
    /// The bar's clock, in seconds.
    pub t: f32,
    /// The room across the bubble inside its padding: a panel stretches to it; a widget with its
    /// own width centres in it.
    pub room: f32,
    /// Reduce Motion is on.
    pub reduce: bool,
}

/// One widget in the bubble, laid out at the bar's scale.
pub trait Widget {
    fn kind(&self) -> Kind;
    /// Its block's size in pixels: laid out within the room it was given when it came (the
    /// bubble's width at most), from the style set's sizes.
    fn size(&self) -> (f32, f32);
    /// How far above and below its block it draws (the Wallet card's tilt and shadow, under the
    /// gap); nothing for most. What's in the next block is drawn over it.
    fn reach(&self) -> (f32, f32) {
        (0.0, 0.0)
    }
    /// Draws the pixel (x, y), from its block's top left, over `c`/`a` at opacity `k`.
    fn paint(&self, x: f32, y: f32, at: &At, c: &mut [f32; 3], a: &mut f32, k: f32);
    /// Whether the next frame looks different. With Reduce Motion on, a widget changes only to
    /// show something that changed (a track playing on), never moves for its own sake.
    fn moving(&self, reduce: bool) -> bool;
    /// What a pack drawing it instead is handed (packed.rs), in Pano's language; None for a
    /// widget no pack draws.
    fn pack_data(&self) -> Option<serde_json::Value> {
        None
    }
}

// --- Drawing helpers every widget shares ------------------------------------------------------

/// A text block's pixel, in the text colour.
pub(crate) fn text_px(b: &TextBlock, x: f32, y: f32, c: &mut [f32; 3], a: &mut f32, k: f32) {
    if x < 0.0 || y < 0.0 || x as usize >= b.w || y as usize >= b.h {
        return;
    }
    let m = b.alpha[y as usize * b.w + x as usize];
    if m > 0 {
        over(c, a, look().text, m as f32 / 255.0 * k);
    }
}

/// A text block's pixel, in `col` (a status chip's words).
pub(crate) fn text_in(b: &TextBlock, x: f32, y: f32, col: [f32; 3], c: &mut [f32; 3], a: &mut f32, k: f32) {
    if x < 0.0 || y < 0.0 || x as usize >= b.w || y as usize >= b.h {
        return;
    }
    let m = b.alpha[y as usize * b.w + x as usize];
    if m > 0 {
        over(c, a, col, m as f32 / 255.0 * k);
    }
}

/// How far inside a rounded box of `w` x `h` with corner `r` a point is (positive inside).
pub(crate) fn rounded(x: f32, y: f32, w: f32, h: f32, r: f32) -> f32 {
    let qx = (x - w / 2.0).abs() - (w / 2.0 - r);
    let qy = (y - h / 2.0).abs() - (h / 2.0 - r);
    -(qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r)
}

/// The panel: the bubble lit a little, with the one corner. Returns its edge's coverage.
pub(crate) fn panel(x: f32, y: f32, w: f32, h: f32, d: f32, c: &mut [f32; 3], a: &mut f32, k: f32) -> f32 {
    let edge = (rounded(x, y, w, h, CORNER * d) + 0.5).clamp(0.0, 1.0);
    if edge > 0.0 {
        over(c, a, look().text, look().panel * edge * k);
    }
    edge
}

/// What's left of the usage, as a ring round the orb: a faint full track, and an arc from the top,
/// clockwise, in the usage ring's colour, its ends round, as the bubble's own orb draws it
/// (orb.rs). The timer draws its time left the same way.
pub(crate) fn ring_px(dx: f32, dy: f32, r: f32, half: f32, f: f32, c: &mut [f32; 3], a: &mut f32, k: f32) {
    arc_px(dx, dy, r, half, 0.0, f, crate::orb::usage_colour(f), c, a, k);
}

/// A ring's faint track, and an arc on it in `col`, starting `from` turns clockwise from the top
/// and `len` turns long, its ends round (the progress widget's).
#[allow(clippy::too_many_arguments)]
pub(crate) fn arc_px(dx: f32, dy: f32, r: f32, half: f32, from: f32, len: f32, col: [f32; 3], c: &mut [f32; 3], a: &mut f32, k: f32) {
    use std::f32::consts::TAU;
    let od = dx.hypot(dy);
    let on = (half + 0.5 - (od - r).abs()).clamp(0.0, 1.0);
    if on <= 0.0 {
        return;
    }
    over(c, a, look().text, on * look().line * k);
    if len <= 0.0 {
        return;
    }
    let start = from.rem_euclid(1.0) * TAU;
    let end = len.min(1.0) * TAU;
    let ang = (dx.atan2(-dy) - start).rem_euclid(TAU);
    // On the arc, how far from its line; past it, how far from the round end at either side.
    let cap = |t: f32| (dx - r * t.sin()).hypot(dy + r * t.cos());
    let dist = if ang <= end { (od - r).abs() } else { cap(start).min(cap(start + end)) };
    let arc = (half + 0.5 - dist).clamp(0.0, 1.0);
    if arc > 0.0 {
        over(c, a, col, arc * k);
    }
}

/// A picture, centred in the square, uncropped, with rounded corners.
pub(crate) fn image_px(f: &Fitted, x: f32, y: f32, size: f32, d: f32, c: &mut [f32; 3], a: &mut f32, k: f32) {
    let (ox, oy) = ((size - f.w as f32) / 2.0, (size - f.h as f32) / 2.0);
    let (ix, iy) = (x - ox, y - oy);
    if ix < 0.0 || iy < 0.0 || ix as usize >= f.w || iy as usize >= f.h {
        return;
    }
    let edge = (rounded(ix, iy, f.w as f32, f.h as f32, corner_for(size / d) * d) + 0.5).clamp(0.0, 1.0);
    let p = f.px[iy as usize * f.w + ix as usize];
    if p[3] > 0.0 {
        let col = [p[0] / p[3], p[1] / p[3], p[2] / p[3]];
        over(c, a, col, p[3] * edge * k);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every widget has its look in looks.rs, named by the one rule, and the looks.rs entries
    /// that end in "Widget" are exactly the widgets.
    #[test]
    fn every_widget_has_a_look() {
        let looks: Vec<&str> = crate::looks::LOOKS.iter().map(|l| l.name).collect();
        for k in ALL {
            assert!(k.look().ends_with("Widget"), "{k:?}: a widget's look is named <Name>Widget");
            assert!(looks.contains(&k.look()), "{k:?} has no look in looks.rs named {}", k.look());
        }
        for l in looks.iter().filter(|l| l.ends_with("Widget")) {
            assert!(ALL.iter().any(|k| k.look() == *l), "looks.rs has {l}, which isn't a widget in widgets::ALL");
        }
    }

    /// The subject Pano's sentence about widgets is written for (what a widget is, which there
    /// are) points at this list and the standard, so it's written again when either changes.
    #[test]
    fn widgets_have_a_fact_slot() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let src = std::fs::read_to_string(root.join("src/widgets/mod.rs")).unwrap();
        for start in SUBJECT_SOURCES {
            assert!(crate::descriptions::code_of(&src, start).is_some(), "the widgets subject's start line {start:?} isn't in src/widgets/mod.rs");
        }
        assert_eq!(SUBJECT, "widgets");
        // Until the open model has written it, Pano says nothing of its own about widgets.
        let _ = crate::descriptions::subject_fact(SUBJECT);
    }

    /// The standard holds for each widget: a panel only when voice-only, a page only with its
    /// own clear room, and only widgets that leave with their message speak through it.
    #[test]
    fn every_widget_follows_the_standard() {
        let mut names = std::collections::HashSet::new();
        for k in ALL {
            assert!(names.insert(k.name()), "{k:?}: its name is taken");
            assert!(k.name().chars().all(|c| c.is_ascii_lowercase() || c == '-'), "{k:?}: a folder name");
            if k.input() == Input::Page {
                assert!(!k.panel(), "{k:?}: a page sits in a clear room, not a panel");
            }
            match k.leaves() {
                Leaves::WithMessage => assert_eq!(k.says(), Says::ItsMessage, "{k:?}"),
                Leaves::WhenOver => assert_ne!(k.says(), Says::ItsMessage, "{k:?}: it outlasts its message, so Pano speaks about it another way"),
            }
            // Today's widgets download no separate parts (the built-in ones are needed offline
            // and for core flows; a downloaded one's parts are in its signed pack).
            assert!(k.parts().is_empty(), "{k:?}");
            // Only downloaded widgets take the pointer (owner, Dec 23).
            if k.input() == Input::VoiceAndPointer {
                assert!(matches!(k, Kind::AddOn), "{k:?}");
                assert_eq!(k.says(), Says::ItsOwnLines, "{k:?}");
            }
            if !k.built_in() {
                assert_eq!(k.says(), Says::ItsOwnLines, "{k:?}");
            }
        }
    }
}

/// The subject of Pano's sentence about widgets in general (projord-ai `python -m steer write
/// subject widgets`, kept in descriptions/subjects/widgets.json): written by the open model from
/// the code below, never by hand.
pub const SUBJECT: &str = "widgets";
/// Where that subject's code starts in this file (projord-ai's SUBJECTS entry lists the same).
pub const SUBJECT_SOURCES: &[&str] = &["pub enum Kind {", "pub const ALL:", "impl Kind {", "pub trait Widget {"];
