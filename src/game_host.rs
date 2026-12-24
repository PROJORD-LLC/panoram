//! Panoram's side of the game widgets (src/games): it gives them Projord's look and the bubble's
//! font, a seed for each game, Reduce Motion, the pointer and the words people say, and speaks
//! and shows the lines they hand back. The games themselves touch nothing outside their folder
//! (they build for sandboxed WebAssembly too); everything they need from the computer is here.
//!
//! One game shows at a time. The main model starts and ends it with the `start_game` and
//! `quit_game` tools; while it shows, moves said aloud are matched here on the computer
//! ([`voice`], called by engine.rs before the router), with no AI call.
//!
//! A game never acts on the computer itself: it hands back outputs and this decides what to do
//! with them. Its sounds go through game_sound.rs, which plays only the ids in that game's own
//! pack, quietly, while it shows, and not at all after "mute the game".

use crate::games::canvas::{set_ink, Canvas, Ink};
use crate::games::palette::{self, Style};
use crate::games::pool::ai::Level;
use crate::games::{pool, solitaire, Ev, Game, Said};
use std::sync::Mutex;

struct Hosted {
    game: Box<dyn Game + Send>,
    /// Tests run side by side: a game shows only to the test that started it.
    #[cfg(test)]
    by: std::thread::ThreadId,
}

static GAME: Mutex<Option<Hosted>> = Mutex::new(None);
/// Where lines go: the chat and Pano's voice (engine.rs gives them at start).
static VOICE: Mutex<Option<(crate::ui_state::UiHandle, crate::voice::Speak)>> = Mutex::new(None);
/// The player's choices, kept for the next game while Panoram runs.
static CHOICES: Mutex<Choices> = Mutex::new(Choices { draw3: false, winnable: false, level: Level::Medium });

#[derive(Clone, Copy)]
struct Choices {
    draw3: bool,
    winnable: bool,
    level: Level,
}

/// The bubble's font and Projord's icons, for the games' text and court cards.
struct BubbleInk;

impl Ink for BubbleInk {
    fn text(&self, s: &str, x: f32, y: f32, px: f32, put: &mut dyn FnMut(i64, i64, f32)) {
        use ab_glyph::{point, Font, PxScale, ScaleFont};
        let Some(font) = crate::overlay::font() else { return };
        let sf = font.as_scaled(PxScale::from(px));
        let mut pen = x;
        let mut prev = None;
        for ch in s.chars() {
            let id = font.glyph_id(ch);
            if let Some(p) = prev {
                pen += sf.kern(p, id);
            }
            if let Some(o) = font.outline_glyph(id.with_scale_and_position(PxScale::from(px), point(pen, y))) {
                let b = o.px_bounds();
                o.draw(|gx, gy, c| put(b.min.x as i64 + gx as i64, b.min.y as i64 + gy as i64, c));
            }
            pen += sf.h_advance(id);
            prev = Some(id);
        }
    }

    fn width(&self, s: &str, px: f32) -> f32 {
        use ab_glyph::{Font, PxScale, ScaleFont};
        let Some(font) = crate::overlay::font() else { return 0.0 };
        let sf = font.as_scaled(PxScale::from(px));
        let mut x = 0.0;
        let mut prev = None;
        for ch in s.chars() {
            let id = font.glyph_id(ch);
            if let Some(p) = prev {
                x += sf.kern(p, id);
            }
            x += sf.h_advance(id);
            prev = Some(id);
        }
        x
    }

    fn glyph(&self, name: &str, size: usize) -> Option<Vec<f32>> {
        crate::bar_style::glyph(name, size).map(|g| g.alpha)
    }
}

/// Projord's look and the bubble's sizes, from the one style set.
fn style() -> Style {
    use crate::bar_style as b;
    let l = b::look();
    Style {
        text: l.text,
        fill: l.fill,
        light: b::LIGHT,
        link: l.link,
        panel: l.panel,
        line: l.line,
        dim: l.dim,
        pro: l.orb("pro"),
        plus: l.orb("plus"),
        max: l.orb("max"),
        enterprise: l.orb("enterprise"),
        warning: l.orb("warning"),
        stop: l.orb("stop"),
        token: l.orb("token"),
        text_px: b::TEXT_PX,
        line_h: b::LINE,
        gap: b::GAP,
        half: b::HALF,
        corner: b::CORNER,
    }
}

/// Gives the games the look and ink, once.
pub fn init() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        palette::set(style());
        set_ink(Box::new(BubbleInk));
    });
}

/// Where the games' lines go (engine.rs, once its voice is up).
pub fn connect(ui: crate::ui_state::UiHandle, speak: crate::voice::Speak) {
    if let Ok(mut v) = VOICE.lock() {
        *v = Some((ui, speak));
    }
}

fn seed() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1) ^ std::process::id() as u64
}

/// Which game, by the names people and the model use.
pub fn kind(name: &str) -> Option<&'static str> {
    let n = name.to_lowercase();
    if n.contains("solitaire") || n.contains("klondike") || n.contains("patience") || n.contains("cards") {
        Some("solitaire")
    } else if n.contains("pool") || n.contains("billiards") || n.contains("8 ball") || n.contains("eight ball") || n.contains("8-ball") {
        Some("pool")
    } else {
        None
    }
}

pub fn level(word: &str) -> Option<Level> {
    match word.trim().to_lowercase().as_str() {
        "easy" | "easier" | "beginner" => Some(Level::Easy),
        "medium" | "normal" => Some(Level::Medium),
        "hard" | "harder" | "expert" => Some(Level::Hard),
        _ => None,
    }
}

/// Starts a game in the bubble (the `start_game` tool): the line Pano says, or why not.
pub fn start(name: &str, level_word: Option<&str>, draw: Option<u64>) -> Result<String, String> {
    init();
    let which = kind(name).ok_or_else(|| format!("There's no game called {name}. The games are solitaire and pool."))?;
    let mut c = CHOICES.lock().map(|c| *c).unwrap_or(Choices { draw3: false, winnable: false, level: Level::Medium });
    if let Some(l) = level_word.and_then(level) {
        c.level = l;
    }
    if let Some(d) = draw {
        c.draw3 = d == 3;
    }
    if let Ok(mut s) = CHOICES.lock() {
        *s = c;
    }
    let mut game: Box<dyn Game + Send> = match which {
        "solitaire" => Box::new(solitaire::Solitaire::new(seed(), c.draw3, c.winnable)),
        _ => Box::new(pool::Pool::new(seed(), c.level)),
    };
    let line = game.take_line().unwrap_or_default();
    if let Ok(mut g) = GAME.lock() {
        *g = Some(Hosted {
            game,
            #[cfg(test)]
            by: std::thread::current().id(),
        });
    }
    crate::overlay::wake();
    Ok(line)
}

/// Starts a game and says its first line: what the AI is told, or why not. The one way the AI's
/// tools show a game (`start_game`, and a game asked for as a connector).
pub fn show(name: &str, level_word: Option<&str>, draw: Option<u64>) -> Result<String, String> {
    let line = start(name, level_word, draw)?;
    say(line.clone());
    Ok(format!("The game is showing in the bubble. Pano already said: \"{line}\""))
}

/// Takes the game down (the `quit_game` tool). False when none showed.
pub fn quit() -> bool {
    crate::game_sound::stop();
    let had = GAME.lock().ok().and_then(|mut g| g.take()).is_some();
    crate::overlay::wake();
    had
}

/// Which game is showing, if any.
pub fn showing() -> Option<&'static str> {
    let g = GAME.lock().ok()?;
    let h = g.as_ref()?;
    #[cfg(test)]
    if h.by != std::thread::current().id() {
        return None;
    }
    Some(h.game.name())
}

/// Words said while a game shows: handled here when they're a move or a control of the game
/// (Some, with the line Pano says, if any). None: not the game's, on to the router.
pub fn voice(said: &str) -> Option<Option<String>> {
    let mut g = GAME.lock().ok()?;
    let h = g.as_mut()?;
    if let Some(on) = mute_words(said) {
        crate::game_sound::set_muted(on);
        return Some(Some(if on { "Game sounds off." } else { "Game sounds on." }.into()));
    }
    match h.game.voice(said) {
        Said::NotMine => None,
        Said::Done(line) => {
            crate::overlay::wake();
            Some(line)
        }
    }
}

/// "mute the game" (Some(true)) or "unmute the game" (Some(false)), said while a game shows.
fn mute_words(said: &str) -> Option<bool> {
    let w: String = said.to_lowercase().chars().filter(|c| c.is_alphanumeric() || c.is_whitespace()).collect();
    let w = w.split_whitespace().collect::<Vec<_>>().join(" ");
    let about = w.contains("game") || w.contains("sound") || matches!(w.as_str(), "mute" | "unmute");
    if !about || w.split(' ').count() > 7 {
        return None;
    }
    let has = |k: &str| w.split(' ').any(|x| x == k);
    if has("unmute") || w.contains("sound on") || w.contains("sounds on") || w.contains("sounds back on") || w.contains("sound back on") || w.contains("turn on the sound") {
        Some(false)
    } else if has("mute") || w.contains("sound off") || w.contains("sounds off") || w.contains("turn off the sound") || w.contains("no sound") {
        Some(true)
    } else {
        None
    }
}

/// The game stopped showing (the bubble hid): its sounds stop with it.
pub fn hidden() {
    crate::game_sound::stop();
}

/// Runs `f` on the game showing, if any (the bar: stepping, drawing, the pointer).
pub fn with<R>(f: impl FnOnce(&mut dyn Game) -> R) -> Option<R> {
    let mut g = GAME.lock().ok()?;
    let h = g.as_mut()?;
    Some(f(h.game.as_mut()))
}

/// Steps the game showing by `dt` and says any line it has for Pano. Returns whether it wants
/// the next frame.
pub fn step(dt: f32, reduce: bool) -> bool {
    let (busy, lines, sounds, name) = match with(|g| {
        g.set_reduce(reduce);
        g.step(dt);
        let lines: Vec<String> = std::iter::from_fn(|| g.take_line()).collect();
        (g.busy(), lines, g.take_sounds(), g.name())
    }) {
        Some(x) => x,
        None => return false,
    };
    for l in lines {
        say(l);
    }
    for s in sounds {
        crate::game_sound::play(name, s);
    }
    busy
}

/// Shows and speaks a line from the game.
pub fn say(line: String) {
    if line.is_empty() {
        return;
    }
    if let Ok(v) = VOICE.lock() {
        if let Some((ui, speak)) = v.as_ref() {
            ui.message(line.clone());
            let _ = speak.send(line);
        }
    }
}

/// A pointer event on the game, at a point in its logical pixels.
pub fn pointer(ev: Ev, x: f32, y: f32) -> bool {
    with(|g| g.pointer(ev, x, y)).unwrap_or(false)
}

/// The game painted at `scale`, for the bar to sample (a copy only when asked: the bar keeps
/// it until the next frame).
pub fn paint_into(out: &mut Canvas, max_w: f32, scale: f32) -> Option<(f32, f32)> {
    with(|g| {
        let size = g.size(max_w);
        out.copy_from(g.paint(scale));
        size
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The tests share the one game slot (bar_media's too).
    pub(crate) static SLOT: Mutex<()> = Mutex::new(());

    #[test]
    fn games_start_by_name_and_take_their_moves() {
        let _one = SLOT.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(kind("Solitaire"), Some("solitaire"));
        assert_eq!(kind("8 ball"), Some("pool"));
        assert_eq!(kind("chess"), None);
        assert!(start("chess", None, None).is_err());
        let line = start("solitaire", None, Some(3)).unwrap();
        assert_eq!(line, "Here's solitaire, draw three.");
        assert_eq!(showing(), Some("solitaire"));
        assert!(voice("what's the weather").is_none(), "not the game's: on to the router");
        assert!(voice("draw").is_some());
        let line = start("pool", Some("hard"), None).unwrap();
        assert_eq!(line, "Let's play pool, on hard. You break.");
        assert!(voice("break").is_some());
        assert!(quit());
        assert_eq!(showing(), None);
        assert!(voice("draw").is_none());
    }

    #[test]
    fn mute_the_game_by_voice() {
        for (said, want) in [
            ("mute the game", Some(true)),
            ("Mute.", Some(true)),
            ("turn the game sounds off", Some(true)),
            ("unmute the game", Some(false)),
            ("game sounds back on", Some(false)),
            ("mute spotify", None),
            ("what's the weather", None),
        ] {
            assert_eq!(mute_words(said), want, "{said}");
        }
    }

    #[test]
    fn the_games_draw_with_projords_look() {
        let _one = SLOT.lock().unwrap_or_else(|e| e.into_inner());
        init();
        assert_eq!(palette::style().text, crate::bar_style::look().text);
        let mut c = Canvas::default();
        start("solitaire", None, Some(1)).unwrap();
        let (w, h) = paint_into(&mut c, 560.0, 1.0).unwrap();
        assert!(w > 500.0 && h > 300.0 && c.w >= 500);
        // Text and the court cards' icons come through.
        assert!(Canvas::text_width("10", 20.0) > 10.0);
        quit();
    }
}
