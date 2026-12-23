//! A game (solitaire, pool: src/games, hosted by game_host.rs) in the bubble. The game draws its
//! own picture at the bubble's scale into a canvas; this places it, at the game's size for the
//! room there is, and hands the mouse and touch on it to the game. Its sounds are a pack each,
//! downloaded the first time the game is played ([`PACKS`]); the game plays without them until
//! they're here.

use super::parts::{self, Part};
use super::{At, Kind, Widget};
use crate::games::canvas::Canvas;
use crate::overlay::over;
use std::time::Instant;

/// Each game's sound pack on Projord's download server (`widgets/<game>/<id>.wav`), with its
/// SHA-256: made by `games-wasm/examples/sounds.rs` (the same bytes each run).
pub const PACKS: &[(&str, &[Part])] = &[
    (
        "solitaire",
        &[
            Part { name: "snap.wav", sha256: "fae69b093dd4951dd859131ef34e36f5ee1258a57b49a186a8573176e42bf6fc" },
            Part { name: "flip.wav", sha256: "f66784ea2fa935a9e9a78db663018eb390eecc018856f536619dac10e126fbf6" },
            Part { name: "shuffle.wav", sha256: "add8962079ccbe9056fa29e7992b503999a2520b0381d9d8005197fd127cbbf6" },
            Part { name: "win.wav", sha256: "949a4b5a8de46ba44d1da854cf2227282a1302f345c9fd2de6109ccf5490947d" },
        ],
    ),
    (
        "pool",
        &[
            Part { name: "clack.wav", sha256: "40139b07cd23bc46309f40641b2d91be1628617148c8d59f497a4aeb64511e53" },
            Part { name: "cushion.wav", sha256: "bf52541d66be7b93e9302405e337257dfab2151ac126a891ebaf0f8740b03466" },
            Part { name: "pocket.wav", sha256: "192de645328fdfd0256236dc12a6d939912d16a668bb5c6cceeb919e6478862e" },
            Part { name: "win.wav", sha256: "949a4b5a8de46ba44d1da854cf2227282a1302f345c9fd2de6109ccf5490947d" },
            Part { name: "lose.wav", sha256: "70d333c2e3e0772eb5cb9d1b2e8d7c417ecfbc5aee9ce14e10b4dbe41e93ddbc" },
        ],
    ),
];

/// The game showing, as the bubble draws it.
pub struct Game {
    name: &'static str,
    dpi: f32,
    canvas: Canvas,
    /// Its size in pixels.
    w: f32,
    h: f32,
    busy: bool,
    last: Instant,
}

impl Game {
    /// The game showing now, stepped and painted for this frame; None when none shows. Returns it
    /// and whether its size may have changed.
    pub fn sync(old: Option<Game>, dpi: f32, max_w: f32, reduce: bool) -> (Option<Game>, bool) {
        let Some(name) = crate::game_host::showing() else {
            if old.is_some() {
                crate::game_host::hidden();
            }
            return (None, old.is_some());
        };
        let mut g = match old.filter(|g| g.name == name) {
            Some(g) => g,
            None => {
                // Its sounds, the first time it's played (it plays without them meanwhile).
                if let Some((_, pack)) = PACKS.iter().find(|(n, _)| *n == name) {
                    let _ = parts::ready_named(name, pack);
                }
                Game { name, dpi, canvas: Canvas::default(), w: 0.0, h: 0.0, busy: true, last: Instant::now() }
            }
        };
        let dt = g.last.elapsed().as_secs_f32().min(0.1);
        g.last = Instant::now();
        g.busy = crate::game_host::step(dt, reduce);
        let Some((w, h)) = crate::game_host::paint_into(&mut g.canvas, max_w / dpi, dpi) else { return (None, true) };
        let resized = g.dpi != dpi || (g.w - w * dpi).abs() > 0.5 || (g.h - h * dpi).abs() > 0.5;
        g.dpi = dpi;
        (g.w, g.h) = (w * dpi, h * dpi);
        (Some(g), resized)
    }

    /// A pointer event at (x, y) from its block's top left, in pixels. True when the game used it.
    pub fn pointer(&self, ev: crate::games::Ev, x: f32, y: f32) -> bool {
        crate::game_host::pointer(ev, x / self.dpi, y / self.dpi)
    }

    /// Whether a press at (x, y), from its block's top left, is the game's (else the bubble's).
    pub fn hit(&self, x: f32, y: f32) -> bool {
        crate::game_host::with(|g| g.hit(x / self.dpi, y / self.dpi)).unwrap_or(false)
    }
}

impl Widget for Game {
    fn kind(&self) -> Kind {
        Kind::Game
    }

    fn size(&self) -> (f32, f32) {
        (self.w, self.h)
    }

    /// A pixel of the game's own picture.
    fn paint(&self, x: f32, y: f32, _at: &At, c: &mut [f32; 3], a: &mut f32, k: f32) {
        if let Some((rgb, alpha)) = self.canvas.sample(x, y) {
            over(c, a, rgb, alpha * k);
        }
    }

    /// It moves while the game works (a card sliding, balls rolling, Pano thinking).
    fn moving(&self, _reduce: bool) -> bool {
        self.busy
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each game's pack holds exactly the sounds game_sound.rs lets it play, as `<id>.wav`.
    #[test]
    fn each_pack_is_its_games_sounds() {
        for (game, ids) in crate::game_sound::PACKS {
            let (_, pack) = PACKS.iter().find(|(g, _)| g == game).expect(game);
            let mut want: Vec<String> = ids.iter().map(|i| format!("{i}.wav")).collect();
            let mut have: Vec<String> = pack.iter().map(|p| p.name.to_string()).collect();
            want.sort();
            have.sort();
            assert_eq!(have, want, "{game}");
            assert!(pack.iter().all(|p| p.sha256.len() == 64), "{game}");
        }
    }
}
