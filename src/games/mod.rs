//! Game widgets: solitaire (Klondike) and eight-ball pool against Pano (owner, Dec 23, 2026).
//!
//! Everything here is pure Rust that builds both natively and for `wasm32-unknown-unknown`, so
//! the games can ship as signed, sandboxed modules downloaded on first play: no threads, clock,
//! files, network or OS calls. What they need from the host comes in through three doors:
//! a seed for each new game, the look ([`palette::set`]: Projord's colours and the bubble's
//! sizes) and the ink ([`canvas::set_ink`]: text in the bubble's font and Projord's icons). They
//! draw into a [`canvas::Canvas`] the host paints into the bubble, take pointer events and
//! spoken words, and hand back lines for Pano to say and sounds for the host to play. Long work
//! (Pano's shot search, finding a deal that can be won) runs a slice at a time in [`Game::step`]
//! instead of on a thread.
//!
//! A game is fully isolated (owner, Dec 23, 2026): it never calls Panoram. It only returns outputs
//! (a picture, lines, [`Sound`]s) that the host chooses to act on. A sound is an id from the game's
//! own first-use pack ([`Game::sound_ids`]); the host checks the id is in that game's pack, applies
//! the volume and the "mute the game" setting, and plays it, or drops it when the game isn't shown.
//! The game has no audio, file or network access of its own.
//!
//! `scripts/games-wasm-check.sh` builds this folder alone for wasm32 and fails if the module
//! imports anything: it can reach nothing but what's passed to it.

pub mod canvas;
pub mod palette;
pub mod pool;
pub mod rng;
pub mod solitaire;

/// A pointer (mouse or touch) event, at a point in the game's logical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ev {
    Down,
    Move,
    Up,
}

/// What a game made of words someone said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Said {
    /// Not a command for this game: the words go on to Pano as usual.
    NotMine,
    /// Done here; Pano says the line, if there is one.
    Done(Option<String>),
}

/// A sound the game asks for: an id from its own pack and how loud, 0 to 1 (the host scales it).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sound {
    pub id: &'static str,
    pub gain: f32,
}

/// A game widget, as the host drives it.
pub trait Game {
    /// "solitaire" or "pool".
    fn name(&self) -> &'static str;
    /// The size it takes at most `max_w` logical pixels wide: it scales to the width, never
    /// dropping anything.
    fn size(&mut self, max_w: f32) -> (f32, f32);
    /// Moves time on by `dt` seconds.
    fn step(&mut self, dt: f32);
    /// Something moves or works: the host should keep stepping and painting every frame. When
    /// false, nothing changes until an event or [`Game::wake_in`].
    fn busy(&self) -> bool;
    /// When idle, the seconds until it next changes by itself (a clock ticking), if ever.
    fn wake_in(&self) -> Option<f32>;
    /// Draws the game, `scale` device pixels per logical pixel.
    fn paint(&mut self, scale: f32) -> &canvas::Canvas;
    /// A pointer event; true when the game used it.
    fn pointer(&mut self, ev: Ev, x: f32, y: f32) -> bool;
    /// Whether a press at this point is the game's (else it's the bubble's: dragging it).
    fn hit(&self, x: f32, y: f32) -> bool;
    /// Spoken words while the game shows.
    fn voice(&mut self, said: &str) -> Said;
    /// The next line Pano should say about what the game shows.
    fn take_line(&mut self) -> Option<String>;
    /// The sounds it asked for since last asked, in order.
    fn take_sounds(&mut self) -> Vec<Sound>;
    /// Every sound id it can ask for: the files in its pack are `<id>.wav`.
    fn sound_ids(&self) -> &'static [&'static str];
    /// Reduce Motion: fades and jumps instead of slides.
    fn set_reduce(&mut self, on: bool);
    /// The game is over (won or lost).
    fn over(&self) -> bool;
}
