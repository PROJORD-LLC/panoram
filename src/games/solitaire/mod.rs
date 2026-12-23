//! Solitaire (Klondike) as a widget: the table, dragging and clicking cards, the same moves by
//! voice, undo, hints, playing the rest up once every card is open, deals that can be won, a
//! timer and a move count, and the cards laid out by suit when it's won.

pub mod draw;
pub mod rules;
pub mod voice;

use super::canvas::Canvas;
use super::rng::Rng;
use super::{palette, Ev, Game, Said, Sound};
use rules::{Card, Klondike, Move, Pile};
use voice::{CardRef, Cmd, Target};

/// How long a card takes to slide to its place, and to turn over.
const SLIDE: f32 = 0.22;
const FLIP: f32 = 0.24;
/// The time between cards while playing the rest up, and between cards laid out at the win.
const FINISH_EVERY: f32 = 0.09;
const WIN_STAGGER: f32 = 0.025;
const WIN_SLIDE: f32 = 0.6;
/// How long a hint's glow stays.
const HINT_FOR: f32 = 2.2;
/// Positions the deal finder looks at each frame (about a millisecond).
const SOLVE_SLICE: usize = 1500;
/// A press that moves less than this (logical pixels) is a click.
const CLICK_SLOP: f32 = 5.0;

/// The sounds in solitaire's pack (`<id>.wav`).
pub const SOUNDS: &[&str] = &["snap", "flip", "shuffle", "win"];

#[derive(Clone, Copy)]
struct Anim {
    from: (f32, f32),
    to: (f32, f32),
    start: f32,
    dur: f32,
    /// Face up at the end, and when it turned (for the flip).
    up: bool,
    flipped_at: f32,
}

struct Drag {
    from: Pile,
    n: usize,
    cards: Vec<Card>,
    /// The press, and the grabbed card's top left relative to it.
    down: (f32, f32),
    at: (f32, f32),
    grab: (f32, f32),
    moved: bool,
}

/// One card's place in the layout (logical pixels), its pile and depth from the pile's top.
#[derive(Clone, Copy)]
struct Place {
    card: Card,
    x: f32,
    y: f32,
    up: bool,
    pile: Pile,
    depth: usize,
}

pub struct Solitaire {
    game: Klondike,
    history: Vec<(Klondike, u32)>,
    moves: u32,
    elapsed: f32,
    started: bool,
    draw3: bool,
    winnable: bool,
    t: f32,
    anims: [Option<Anim>; 52],
    drag: Option<Drag>,
    hint: Option<(Move, f32)>,
    finishing: Option<f32>,
    won_at: Option<f32>,
    reduce: bool,
    lines: Vec<String>,
    /// Sounds waiting for their moment (a card's snap when it lands), and those due.
    pending: Vec<(f32, Sound)>,
    sounds: Vec<Sound>,
    /// Looking for a deal that can be won, a slice each frame.
    dealing: Option<rules::Dealer>,
    rng: Rng,
    // Drawing.
    width: f32,
    scale: f32,
    deck: Option<draw::Deck>,
    base: Canvas,
    frame: Canvas,
    base_key: u64,
    dirty: bool,
}

impl Solitaire {
    /// A new game from the host's `seed`.
    pub fn new(seed: u64, draw3: bool, winnable: bool) -> Solitaire {
        let mut rng = Rng::new(seed);
        let mut s = Solitaire {
            game: Klondike::deal(rng.next_u64(), draw3),
            history: Vec::new(),
            moves: 0,
            elapsed: 0.0,
            started: false,
            draw3,
            winnable,
            t: 0.0,
            anims: [None; 52],
            drag: None,
            hint: None,
            finishing: None,
            won_at: None,
            reduce: false,
            lines: Vec::new(),
            pending: Vec::new(),
            sounds: Vec::new(),
            dealing: None,
            rng,
            width: 0.0,
            scale: 0.0,
            deck: None,
            base: Canvas::default(),
            frame: Canvas::default(),
            base_key: 0,
            dirty: true,
        };
        s.new_game(true);
        s
    }

    /// A deal from a known seed (tests and screenshots).
    pub fn with_seed(seed: u64, draw3: bool) -> Solitaire {
        let mut s = Solitaire::new(seed, draw3, false);
        s.lines.clear();
        s.pending.clear();
        s.game = Klondike::deal(seed, draw3);
        s.place_all();
        s
    }

    pub fn state(&self) -> &Klondike {
        &self.game
    }

    /// Plays the hint's move (pictures and tests).
    pub fn play_hint(&mut self) -> bool {
        self.game.hint().is_some_and(|m| self.play(m))
    }

    /// Every card on its foundation but the last king, which is then played: the win as it
    /// comes (pictures and tests).
    pub fn force_win(&mut self) {
        let mut k = Klondike { tab: Default::default(), stock: vec![], waste: vec![], found: Default::default(), draw3: self.draw3 };
        for suit in 0..4u8 {
            k.found[suit as usize] = (0..13).map(|r| Card::new(suit, r)).collect();
        }
        let king = k.found[0].pop().unwrap();
        k.tab[3].push((king, true));
        self.game = k;
        self.follow_layout();
        self.play(Move::Shift { from: Pile::Tab(3), n: 1, to: Pile::Found(0) });
    }

    fn new_game(&mut self, first: bool) {
        self.history.clear();
        self.moves = 0;
        self.elapsed = 0.0;
        self.started = false;
        self.hint = None;
        self.finishing = None;
        self.won_at = None;
        self.drag = None;
        let draw3 = self.draw3;
        if self.winnable {
            // The solver takes a moment: a slice each frame.
            self.dealing = Some(rules::Dealer::new(self.rng.next_u64(), draw3, 40));
        } else {
            self.game = Klondike::deal(self.rng.next_u64(), draw3);
            // Cards come in from the stock.
            self.deal_from_stock();
        }
        let mode = if draw3 { "draw three" } else { "draw one" };
        self.lines.push(if first { format!("Here's solitaire, {mode}.") } else { format!("New game, {mode}.") });
        self.dirty = true;
    }

    fn deal_from_stock(&mut self) {
        let from = self.pile_xy(Pile::Stock);
        let places = self.layout();
        self.pending.push((self.t, Sound { id: "shuffle", gain: 0.8 }));
        for (k, p) in places.iter().enumerate() {
            let delay = if self.reduce { 0.0 } else { k as f32 * 0.012 };
            self.anims[p.card.0 as usize] = Some(Anim { from, to: (p.x, p.y), start: self.t + delay, dur: if self.reduce { 0.0 } else { SLIDE * 1.4 }, up: p.up, flipped_at: -1.0 });
        }
    }

    // --- Layout -----------------------------------------------------------------------------------

    fn card_w(&self) -> f32 {
        ((self.width.max(200.0) - 6.0 * st().half) / 7.0).floor()
    }
    fn card_h(&self) -> f32 {
        (self.card_w() * 1.4).round()
    }
    fn col_x(&self, i: usize) -> f32 {
        i as f32 * (self.card_w() + st().half)
    }
    fn tab_top(&self) -> f32 {
        self.card_h() + st().gap
    }
    /// Room for the columns, then the line with the time and moves.
    fn tab_room(&self) -> f32 {
        self.card_h() * 3.3
    }
    fn height(&self) -> f32 {
        self.tab_top() + self.tab_room() + st().half + st().line_h
    }

    fn pile_xy(&self, p: Pile) -> (f32, f32) {
        match p {
            Pile::Stock => (self.col_x(0), 0.0),
            Pile::Waste => (self.col_x(1), 0.0),
            Pile::Found(s) => (self.col_x(3 + s as usize), 0.0),
            Pile::Tab(c) => (self.col_x(c as usize), self.tab_top()),
        }
    }

    /// Where every card goes now.
    fn layout(&self) -> Vec<Place> {
        let mut out = Vec::with_capacity(52);
        let (cw, ch) = (self.card_w(), self.card_h());
        let (sx, sy) = self.pile_xy(Pile::Stock);
        for (k, &c) in self.game.stock.iter().enumerate() {
            out.push(Place { card: c, x: sx, y: sy, up: false, pile: Pile::Stock, depth: self.game.stock.len() - k });
        }
        let (wx, wy) = self.pile_xy(Pile::Waste);
        let n = self.game.waste.len();
        let fan = if self.draw3 { cw * 0.3 } else { 0.0 };
        for (k, &c) in self.game.waste.iter().enumerate() {
            let shown = (n - k).min(3);
            let off = if n - k <= 3 { (3usize.min(n) - shown) as f32 * fan } else { 0.0 };
            out.push(Place { card: c, x: wx + off, y: wy, up: true, pile: Pile::Waste, depth: n - k });
        }
        for s in 0..4u8 {
            let (fx, fy) = self.pile_xy(Pile::Found(s));
            let f = &self.game.found[s as usize];
            for (k, &c) in f.iter().enumerate() {
                out.push(Place { card: c, x: fx, y: fy, up: true, pile: Pile::Found(s), depth: f.len() - k });
            }
        }
        for col in 0..7 {
            let (x, y0) = self.pile_xy(Pile::Tab(col as u8));
            let cards = &self.game.tab[col];
            let (mut down, mut up) = (ch * 0.11, ch * 0.27);
            // Squeezed to fit the room, never dropped.
            let need: f32 = cards.iter().take(cards.len().saturating_sub(1)).map(|x| if x.1 { up } else { down }).sum::<f32>() + ch;
            if need > self.tab_room() {
                let k = (self.tab_room() - ch) / (need - ch);
                down *= k;
                up *= k;
            }
            let mut y = y0;
            for (k, &(c, u)) in cards.iter().enumerate() {
                out.push(Place { card: c, x, y, up: u, pile: Pile::Tab(col as u8), depth: cards.len() - k });
                y += if u { up } else { down };
            }
        }
        if let Some(w) = self.won_at {
            // Won: the deck laid out by suit, ace to king, a row each.
            let _ = w;
            let row_h = ch * 0.62;
            let step = (self.width - cw) / 12.0;
            let top = ((self.height() - st().line_h - 3.0 * row_h - ch) / 2.0).max(0.0);
            for p in &mut out {
                p.x = p.card.rank() as f32 * step;
                p.y = top + p.card.suit() as f32 * row_h;
                p.up = true;
            }
        }
        out
    }

    /// Where a card is drawn now (logical), and how far through turning over (1 = done).
    fn drawn_at(&self, p: &Place) -> ((f32, f32), bool, f32) {
        match &self.anims[p.card.0 as usize] {
            Some(a) => {
                let k = if a.dur <= 0.0 { 1.0 } else { ((self.t - a.start) / a.dur).clamp(0.0, 1.0) };
                let e = ease(k);
                let pos = (a.from.0 + (a.to.0 - a.from.0) * e, a.from.1 + (a.to.1 - a.from.1) * e);
                let flip = if a.flipped_at < 0.0 || self.reduce { 1.0 } else { ((self.t - a.flipped_at) / FLIP).clamp(0.0, 1.0) };
                (pos, a.up, flip)
            }
            None => ((p.x, p.y), p.up, 1.0),
        }
    }

    fn moving(&self, card: Card) -> bool {
        self.anims[card.0 as usize].is_some_and(|a| self.t < a.start + a.dur || (a.flipped_at >= 0.0 && !self.reduce && self.t < a.flipped_at + FLIP))
            || self.drag.as_ref().is_some_and(|d| d.cards.contains(&card))
    }

    /// Every card at its place now, with no slide (a new size jumps rather than slides).
    fn place_all(&mut self) {
        for p in self.layout() {
            let at = (p.x, p.y);
            self.anims[p.card.0 as usize] = Some(Anim { from: at, to: at, start: self.t, dur: 0.0, up: p.up, flipped_at: -1.0 });
        }
    }

    /// Starts a slide for every card whose place changed.
    fn follow_layout(&mut self) {
        let places = self.layout();
        let (mut turned, mut lands) = (false, None::<f32>);
        for (k, p) in places.iter().enumerate() {
            let i = p.card.0 as usize;
            let (cur, was_up, _) = self.drawn_at(p);
            let target = (p.x, p.y);
            let changed = self.anims[i].map_or(true, |a| a.to != target || a.up != p.up);
            if changed {
                let flipped_at = if was_up != p.up { self.t } else { self.anims[i].map_or(-1.0, |a| a.flipped_at) };
                let (start, dur) = match self.won_at {
                    Some(_) if !self.reduce => (self.t + k as f32 * WIN_STAGGER, WIN_SLIDE),
                    _ if self.reduce => (self.t, 0.0),
                    _ => (self.t, SLIDE),
                };
                turned |= was_up != p.up;
                if (cur.0 - target.0).abs() + (cur.1 - target.1).abs() > 1.0 {
                    lands = Some(lands.unwrap_or(0.0).max(start + dur));
                }
                self.anims[i] = Some(Anim { from: cur, to: target, start, dur, up: p.up, flipped_at });
            }
        }
        // One flip as cards turn and one snap as they land; the win has its own sound instead.
        if self.won_at.is_none() {
            if turned {
                self.pending.push((self.t, Sound { id: "flip", gain: 0.7 }));
            }
            if let Some(at) = lands {
                self.pending.push((at, Sound { id: "snap", gain: 0.8 }));
            }
        }
        self.dirty = true;
    }

    // --- Playing ----------------------------------------------------------------------------------

    fn play(&mut self, m: Move) -> bool {
        let before = self.game.clone();
        if !self.game.apply(m) {
            return false;
        }
        self.history.push((before, self.moves));
        self.moves += 1;
        self.started = true;
        self.hint = None;
        if self.game.won() && self.won_at.is_none() {
            self.won_at = Some(self.t);
            self.finishing = None;
            self.pending.push((self.t + SLIDE, Sound { id: "win", gain: 1.0 }));
            let secs = self.elapsed.round() as u32;
            self.lines.push(format!("You won, in {} with {} moves.", say_time(secs), self.moves));
        } else if self.finishing.is_none() && self.game.all_open() && self.game.stock.is_empty() && self.game.waste.is_empty() {
            // Nothing left to think about: play the rest up.
            self.finishing = Some(self.t + FINISH_EVERY);
        }
        self.follow_layout();
        true
    }

    fn undo(&mut self) -> bool {
        match self.history.pop() {
            Some((g, m)) => {
                self.game = g;
                self.moves = m;
                self.finishing = None;
                self.won_at = None;
                self.hint = None;
                self.follow_layout();
                true
            }
            None => false,
        }
    }

    fn draw_or_recycle(&mut self) -> bool {
        self.play(Move::Draw) || self.play(Move::Recycle)
    }

    /// The best place for these cards: a foundation for one card, else a column with cards,
    /// else an empty column.
    fn best_move(&self, from: Pile, n: usize) -> Option<Move> {
        let card = self.game.lift(from, n)?;
        let mut tries = Vec::new();
        if n == 1 && !matches!(from, Pile::Found(_)) {
            tries.push(Pile::Found(card.suit()));
        }
        let cols: Vec<u8> = (0..7).collect();
        tries.extend(cols.iter().filter(|&&c| !self.game.tab[c as usize].is_empty()).map(|&c| Pile::Tab(c)));
        // A king from the bottom of a column gains nothing from another empty column.
        let whole = matches!(from, Pile::Tab(c) if self.game.tab[c as usize].len() == n);
        if !whole {
            tries.extend(cols.iter().filter(|&&c| self.game.tab[c as usize].is_empty()).map(|&c| Pile::Tab(c)));
        }
        tries.into_iter().map(|to| Move::Shift { from, n, to }).find(|&m| self.game.legal(m))
    }

    /// The cards people could mean by `r`, that can be picked up now: (pile, how many with it).
    fn liftable(&self, r: CardRef) -> Vec<(Card, Pile, usize)> {
        let mut out = Vec::new();
        for c in (0..52).map(Card).filter(|&c| r.matches(c)) {
            if let Some((pile, n, up)) = self.game.find(c) {
                if up && pile != Pile::Stock && self.game.lift(pile, n) == Some(c) {
                    out.push((c, pile, n));
                }
            }
        }
        out
    }

    fn targets(&self, t: Target) -> Vec<Pile> {
        match t {
            Target::Foundation => (0..4).map(Pile::Found).collect(),
            Target::Column(c) => vec![Pile::Tab(c.min(6))],
            Target::EmptyColumn => (0..7u8).filter(|&c| self.game.tab[c as usize].is_empty()).map(Pile::Tab).collect(),
            Target::Card(r) => (0..7u8).filter(|&c| self.game.top(Pile::Tab(c)).is_some_and(|x| r.matches(x))).map(Pile::Tab).collect(),
        }
    }

    /// Plays what was said; the line to say, if any.
    fn spoken_move(&mut self, from: Vec<(Card, Pile, usize)>, to: Option<Target>, what: String) -> Option<String> {
        if from.is_empty() {
            return Some(format!("I don't see {what} you can move."));
        }
        let mut options = Vec::new();
        for &(_, pile, n) in &from {
            match to {
                Some(t) => {
                    for dest in self.targets(t) {
                        let n = if matches!(dest, Pile::Found(_)) { 1 } else { n };
                        let m = Move::Shift { from: pile, n, to: dest };
                        if self.game.legal(m) {
                            options.push(m);
                        }
                    }
                }
                None => options.extend(self.best_move(pile, n)),
            }
        }
        match options.first() {
            Some(&m) => {
                self.play(m);
                None
            }
            None => Some(format!("{} can't go there.", capitalize(&what))),
        }
    }

    fn hint_line(&self, m: Move) -> String {
        match m {
            Move::Draw => "Draw a card.".into(),
            Move::Recycle => "Turn the waste back over.".into(),
            Move::Shift { from, n, to } => {
                let card = self.game.lift(from, n).map(|c| c.short()).unwrap_or_default();
                match to {
                    Pile::Found(_) => format!("Move {card} up."),
                    Pile::Tab(c) => match self.game.top(Pile::Tab(c)) {
                        Some(top) => format!("Move {card} onto {}.", top.short()),
                        None => format!("Move {card} to the empty column."),
                    },
                    _ => String::new(),
                }
            }
        }
    }

    // --- Pointer ----------------------------------------------------------------------------------

    /// The top card under a point (logical), with its pile and depth.
    fn card_at(&self, x: f32, y: f32) -> Option<Place> {
        let (cw, ch) = (self.card_w(), self.card_h());
        let places = self.layout();
        // Later in the layout is drawn on top: search from the end.
        places.into_iter().rev().find(|p| {
            let ((px, py), _, _) = self.drawn_at(p);
            x >= px && x < px + cw && y >= py && y < py + ch && (p.pile != Pile::Waste || p.depth == 1)
        })
    }

    fn pile_at(&self, x: f32, y: f32) -> Option<Pile> {
        let (cw, ch) = (self.card_w(), self.card_h());
        let col = ((x + st().half / 2.0) / (cw + st().half)).floor();
        if !(0.0..7.0).contains(&col) {
            return None;
        }
        let col = col as u8;
        if y < self.tab_top() - st().half {
            return match col {
                0 => Some(Pile::Stock),
                1 | 2 => Some(Pile::Waste),
                c => Some(Pile::Found(c - 3)),
            };
        }
        let _ = ch;
        Some(Pile::Tab(col))
    }

    fn down(&mut self, x: f32, y: f32) {
        if self.won_at.is_some() {
            return;
        }
        let Some(p) = self.card_at(x, y) else {
            if self.pile_at(x, y) == Some(Pile::Stock) {
                self.drag = Some(Drag { from: Pile::Stock, n: 0, cards: vec![], down: (x, y), at: (x, y), grab: (0.0, 0.0), moved: false });
            }
            return;
        };
        if p.pile == Pile::Stock || !p.up {
            self.drag = Some(Drag { from: Pile::Stock, n: 0, cards: vec![], down: (x, y), at: (x, y), grab: (0.0, 0.0), moved: false });
            return;
        }
        let ((cx, cy), _, _) = self.drawn_at(&p);
        let cards: Vec<Card> = match p.pile {
            Pile::Tab(c) => {
                let col = &self.game.tab[c as usize];
                col[col.len() - p.depth..].iter().map(|x| x.0).collect()
            }
            _ => vec![p.card],
        };
        self.drag = Some(Drag { from: p.pile, n: p.depth, cards, down: (x, y), at: (x, y), grab: (cx - x, cy - y), moved: false });
    }

    fn up(&mut self) {
        let Some(d) = self.drag.take() else { return };
        if !d.moved {
            // A click: the stock draws, a card goes where it best fits.
            if d.from == Pile::Stock && d.cards.is_empty() {
                if self.pile_at(d.down.0, d.down.1) == Some(Pile::Stock) {
                    self.draw_or_recycle();
                }
            } else if let Some(m) = self.best_move(d.from, d.n) {
                self.play(m);
            }
            self.dirty = true;
            return;
        }
        // Dropped: onto the pile under the middle of the card held.
        let (cw, ch) = (self.card_w(), self.card_h());
        let (mx, my) = (d.at.0 + d.grab.0 + cw / 2.0, d.at.1 + d.grab.1 + ch * 0.3);
        let dropped = self.pile_at(mx, my).and_then(|to| {
            let to = if let Pile::Found(_) = to { d.cards.first().map(|c| Pile::Found(c.suit()))? } else { to };
            let m = Move::Shift { from: d.from, n: d.n, to };
            self.game.legal(m).then_some(m)
        });
        // Where they were let go, so they slide from there to wherever they end up.
        for (k, c) in d.cards.iter().enumerate() {
            let i = c.0 as usize;
            let at = (d.at.0 + d.grab.0, d.at.1 + d.grab.1 + k as f32 * ch * 0.27);
            let up = self.anims[i].map_or(true, |a| a.up);
            self.anims[i] = Some(Anim { from: at, to: at, start: self.t, dur: 0.0, up, flipped_at: -1.0 });
        }
        match dropped {
            Some(m) => {
                self.play(m);
            }
            None => self.follow_layout(),
        }
    }
}

fn st() -> &'static palette::Style {
    palette::style()
}

fn ease(x: f32) -> f32 {
    // Eased in and out.
    let x = x.clamp(0.0, 1.0);
    if x < 0.5 {
        4.0 * x * x * x
    } else {
        1.0 - (-2.0 * x + 2.0).powi(3) / 2.0
    }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// "4 minutes and 12 seconds", for Pano to say.
fn say_time(secs: u32) -> String {
    let (m, s) = (secs / 60, secs % 60);
    let unit = |n: u32, w: &str| format!("{n} {w}{}", if n == 1 { "" } else { "s" });
    match (m, s) {
        (0, s) => unit(s, "second"),
        (m, 0) => unit(m, "minute"),
        (m, s) => format!("{} and {}", unit(m, "minute"), unit(s, "second")),
    }
}

/// "4:12", shown.
fn clock(secs: u32) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

impl Game for Solitaire {
    fn name(&self) -> &'static str {
        "solitaire"
    }

    fn size(&mut self, max_w: f32) -> (f32, f32) {
        if (self.width - max_w).abs() > 0.5 {
            self.width = max_w;
            self.place_all();
            self.dirty = true;
        }
        (self.width, self.height())
    }

    fn step(&mut self, dt: f32) {
        self.t += dt;
        if self.started && self.won_at.is_none() {
            let before = self.elapsed as u32;
            self.elapsed += dt;
            if self.elapsed as u32 != before {
                self.dirty = true;
            }
        }
        if let Some(d) = self.dealing.as_mut() {
            if let Some(g) = d.run(SOLVE_SLICE) {
                self.game = g;
                self.dealing = None;
                self.deal_from_stock();
                self.dirty = true;
            }
        }
        if let Some(at) = self.finishing {
            if self.t >= at {
                match self.game.finishing_move() {
                    Some(m) => {
                        self.play(m);
                        if self.won_at.is_none() {
                            self.finishing = Some(self.t + if self.reduce { 0.0 } else { FINISH_EVERY });
                        }
                    }
                    None => self.finishing = None,
                }
            }
        }
        if self.hint.is_some_and(|(_, at)| self.t > at + HINT_FOR) {
            self.hint = None;
            self.dirty = true;
        }
        let t = self.t;
        let (due, wait): (Vec<_>, Vec<_>) = self.pending.drain(..).partition(|(at, _)| *at <= t);
        self.pending = wait;
        self.sounds.extend(due.into_iter().map(|(_, s)| s));
    }

    fn busy(&self) -> bool {
        self.drag.as_ref().is_some_and(|d| d.moved)
            || self.finishing.is_some()
            || self.dealing.is_some()
            || self.hint.is_some()
            || !self.pending.is_empty()
            || (0..52).any(|i| self.anims[i].is_some_and(|a| self.t < a.start + a.dur || (a.flipped_at >= 0.0 && !self.reduce && self.t < a.flipped_at + FLIP)))
    }

    fn wake_in(&self) -> Option<f32> {
        // The clock ticks once a second.
        (self.started && self.won_at.is_none()).then(|| 1.0 - self.elapsed.fract())
    }

    fn paint(&mut self, scale: f32) -> &Canvas {
        let (cw, ch) = (self.card_w(), self.card_h());
        let (pw, ph) = (((cw * scale).round() as usize).max(4), ((ch * scale).round() as usize).max(4));
        if self.deck.as_ref().is_none_or(|d| d.w != pw || d.h != ph) {
            self.deck = Some(draw::Deck::new(pw, ph));
            self.dirty = true;
        }
        if (self.scale - scale).abs() > 1e-4 {
            self.scale = scale;
            self.dirty = true;
        }
        let (w, h) = ((self.width * scale).ceil() as usize, (self.height() * scale).ceil() as usize);
        if self.base.w != w || self.base.h != h {
            self.base = Canvas::new(w, h);
            self.frame = Canvas::new(w, h);
            self.dirty = true;
        }
        let places = self.layout();
        // The still cards go in the base, drawn again only when something settles.
        let moving: Vec<bool> = places.iter().map(|p| self.moving(p.card)).collect();
        let key = {
            use std::hash::{Hash, Hasher};
            let mut hs = std::collections::hash_map::DefaultHasher::new();
            self.game.hash(&mut hs);
            moving.hash(&mut hs);
            self.won_at.is_some().hash(&mut hs);
            hs.finish()
        };
        let deck = self.deck.take().unwrap();
        let px = |v: f32| (v * scale).round() as i64;
        if self.dirty || key != self.base_key {
            self.base.clear();
            // The empty places.
            if self.won_at.is_none() {
                for p in [Pile::Stock, Pile::Waste].into_iter().chain((0..7).map(Pile::Tab)) {
                    let (x, y) = self.pile_xy(p);
                    self.base.blit(&deck.slot, px(x), px(y), 1.0);
                }
                for s in 0..4u8 {
                    let (x, y) = self.pile_xy(Pile::Found(s));
                    self.base.blit(&deck.found[s as usize], px(x), px(y), 1.0);
                }
            }
            for (p, &m) in places.iter().zip(&moving) {
                if m {
                    continue;
                }
                let ((x, y), up, _) = self.drawn_at(p);
                // Only the top three of a pile under the top show; the rest are covered.
                if matches!(p.pile, Pile::Stock | Pile::Found(_)) && p.depth > 2 && self.won_at.is_none() {
                    continue;
                }
                let img = if up { &deck.faces[p.card.0 as usize] } else { &deck.back };
                self.base.shadow(x * scale, y * scale + scale, cw * scale, ch * scale, draw::radius(cw * scale), 2.0 * scale, 0.18);
                self.base.blit(img, px(x), px(y), 1.0);
            }
            self.base_key = key;
        }
        self.frame.copy_from(&self.base);
        // Moving cards over the still ones, the ones held last.
        let mut order: Vec<usize> = (0..places.len()).filter(|&k| moving[k]).collect();
        let held = |c: Card| self.drag.as_ref().is_some_and(|d| d.cards.contains(&c));
        order.sort_by_key(|&k| (held(places[k].card), self.anims[places[k].card.0 as usize].map_or(0.0, |a| a.start) as i64));
        for k in order {
            let p = &places[k];
            let (mut pos, up, flip) = self.drawn_at(p);
            if let Some(d) = self.drag.as_ref().filter(|d| d.moved) {
                if let Some(i) = d.cards.iter().position(|&c| c == p.card) {
                    pos = (d.at.0 + d.grab.0, d.at.1 + d.grab.1 + i as f32 * ch * 0.27);
                }
            }
            let lifted = held(p.card);
            let (x, y) = (pos.0 * scale, pos.1 * scale);
            self.frame.shadow(x, y + if lifted { 4.0 } else { 1.5 } * scale, cw * scale, ch * scale, draw::radius(cw * scale), if lifted { 7.0 } else { 3.0 } * scale, if lifted { 0.3 } else { 0.2 });
            // Turning over: narrow to its middle, then widen showing the other side.
            if flip < 1.0 {
                let half = (flip - 0.5).abs() * 2.0;
                let showing_up = if flip < 0.5 { !up } else { up };
                let img = if showing_up { &deck.faces[p.card.0 as usize] } else { &deck.back };
                let sw = (img.w as f32 * half).max(1.0) as usize;
                let mut squeezed = Canvas::new(sw, img.h);
                for j in 0..img.h {
                    for i in 0..sw {
                        let si = ((i as f32 + 0.5) / sw as f32 * img.w as f32) as usize;
                        squeezed.px[j * sw + i] = img.px[j * img.w + si.min(img.w - 1)];
                    }
                }
                self.frame.blit(&squeezed, (x + (img.w - sw) as f32 / 2.0).round() as i64, y.round() as i64, 1.0);
            } else {
                let img = if up { &deck.faces[p.card.0 as usize] } else { &deck.back };
                self.frame.blit(img, x.round() as i64, y.round() as i64, 1.0);
            }
        }
        // A hint: Pano's blue round the card to move and where it goes.
        if let Some((m, at)) = self.hint {
            let k = ((self.t - at) / 0.45).clamp(0.0, 1.0) * (1.0 - ((self.t - at - HINT_FOR + 0.6) / 0.6).clamp(0.0, 1.0));
            // (x, y, height) of each glowing box.
            let mut boxes: Vec<(f32, f32, f32)> = Vec::new();
            match m {
                Move::Draw | Move::Recycle => {
                    let (x, y) = self.pile_xy(Pile::Stock);
                    boxes.push((x, y, ch));
                }
                Move::Shift { from, n, to } => {
                    if let Some(c) = self.game.lift(from, n) {
                        if let Some(p) = places.iter().find(|p| p.card == c) {
                            let ((x, y), _, _) = self.drawn_at(p);
                            let bottom = places.iter().filter(|q| q.pile == p.pile).map(|q| q.y).fold(y, f32::max);
                            boxes.push((x, y, bottom - y + ch));
                        }
                    }
                    let (x, y) = match to {
                        Pile::Tab(c) => places.iter().filter(|q| q.pile == Pile::Tab(c)).last().map_or(self.pile_xy(to), |q| (q.x, q.y)),
                        _ => self.pile_xy(to),
                    };
                    boxes.push((x, y, ch));
                }
            }
            for (x, y, hgt) in boxes {
                self.frame.round_rect_line((x - 2.0) * scale, (y - 2.0) * scale, (cw + 4.0) * scale, (hgt + 4.0) * scale, draw::radius(cw * scale) + 2.0 * scale, 2.5 * scale, palette::glow(), k);
            }
        }
        // The time and moves, in the one text style.
        let line = format!("{}   {} {}", clock(self.elapsed as u32), self.moves, if self.moves == 1 { "move" } else { "moves" });
        let base = (self.height() - st().line_h + (st().line_h - st().text_px) / 2.0 + st().text_px * 0.8) * scale;
        self.frame.text(&line, 0.0, base, st().text_px * scale, palette::text(), palette::dim_alpha());
        self.deck = Some(deck);
        self.dirty = false;
        &self.frame
    }

    fn pointer(&mut self, ev: Ev, x: f32, y: f32) -> bool {
        match ev {
            Ev::Down => {
                self.down(x, y);
                self.drag.is_some()
            }
            Ev::Move => {
                let Some(d) = self.drag.as_mut() else { return false };
                d.at = (x, y);
                if !d.moved && (x - d.down.0).hypot(y - d.down.1) > CLICK_SLOP && !d.cards.is_empty() {
                    d.moved = true;
                    self.dirty = true;
                }
                true
            }
            Ev::Up => {
                let had = self.drag.is_some();
                if let Some(d) = self.drag.as_mut() {
                    d.at = (x, y);
                }
                self.up();
                had
            }
        }
    }

    fn hit(&self, x: f32, y: f32) -> bool {
        x >= 0.0 && y >= 0.0 && x < self.width && y < self.height() - st().line_h
    }

    fn voice(&mut self, said: &str) -> Said {
        let Some(cmd) = voice::parse(said) else { return Said::NotMine };
        let line = match cmd {
            Cmd::NewGame => {
                self.new_game(false);
                None
            }
            Cmd::Undo => (!self.undo()).then(|| "Nothing to undo.".to_string()),
            Cmd::Hint => match self.game.hint() {
                Some(m) => {
                    self.hint = Some((m, self.t));
                    self.dirty = true;
                    Some(self.hint_line(m))
                }
                None => Some("There are no moves left. You can undo, or start a new game.".into()),
            },
            Cmd::Draw => (!self.draw_or_recycle()).then(|| "The stock is empty.".to_string()),
            Cmd::Finish => {
                if self.game.all_open() {
                    self.finishing = Some(self.t);
                    None
                } else {
                    Some("Some cards are still face down.".into())
                }
            }
            Cmd::DrawThree(on) => {
                self.draw3 = on;
                self.new_game(false);
                None
            }
            Cmd::Winnable(on) => {
                self.winnable = on;
                Some(if on { "From the next deal, every game can be won." } else { "From the next deal, any shuffle." }.into())
            }
            Cmd::Move { card, to } => {
                let what = describe(card);
                let from = self.liftable(card);
                self.spoken_move(from, to, what)
            }
            Cmd::MoveColumn { from, to } => {
                let col = &self.game.tab[from.min(6) as usize];
                let n = col.iter().rev().take_while(|x| x.1).count();
                // The whole open run, or the part of it that fits.
                let options: Vec<(Card, Pile, usize)> = (1..=n).rev().filter_map(|k| self.game.lift(Pile::Tab(from), k).map(|c| (c, Pile::Tab(from), k))).collect();
                self.spoken_move(options, to, format!("column {}", from + 1))
            }
        };
        Said::Done(line)
    }

    fn take_line(&mut self) -> Option<String> {
        (!self.lines.is_empty()).then(|| self.lines.remove(0))
    }

    fn take_sounds(&mut self) -> Vec<Sound> {
        std::mem::take(&mut self.sounds)
    }

    fn sound_ids(&self) -> &'static [&'static str] {
        SOUNDS
    }

    fn set_reduce(&mut self, on: bool) {
        self.reduce = on;
    }

    fn over(&self) -> bool {
        self.won_at.is_some()
    }
}

/// How Pano names a card someone asked about.
fn describe(r: CardRef) -> String {
    let rank = r.rank.map(|x| rules::RANKS[x as usize]);
    match (r.red, rank, r.suit) {
        (_, Some(rk), Some(s)) => format!("the {rk} of {}", rules::SUITS[s as usize]),
        (Some(red), Some(rk), None) => format!("the {} {rk}", if red { "red" } else { "black" }),
        (_, Some(rk), None) => format!("a {rk}"),
        (_, None, Some(s)) => format!("a card of {}", rules::SUITS[s as usize]),
        _ => "that card".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game() -> Solitaire {
        let mut s = Solitaire::with_seed(42, false);
        s.size(560.0);
        s.set_reduce(true);
        s
    }

    fn run(s: &mut Solitaire, secs: f32) {
        let mut t = 0.0;
        while t < secs {
            s.step(1.0 / 60.0);
            t += 1.0 / 60.0;
        }
    }

    #[test]
    fn clicking_the_stock_draws_and_undo_takes_it_back() {
        let mut s = game();
        let (x, y) = s.pile_xy(Pile::Stock);
        s.pointer(Ev::Down, x + 10.0, y + 10.0);
        s.pointer(Ev::Up, x + 10.0, y + 10.0);
        assert_eq!(s.state().waste.len(), 1);
        assert_eq!(s.moves, 1);
        assert_eq!(s.voice("undo"), Said::Done(None));
        assert_eq!(s.state().waste.len(), 0);
    }

    #[test]
    fn hit_testing_finds_the_top_card_of_each_column() {
        let s = game();
        for c in 0..7u8 {
            let top = s.state().tab[c as usize].last().unwrap().0;
            let p = s.layout().into_iter().find(|p| p.card == top).unwrap();
            let got = s.card_at(p.x + 5.0, p.y + s.card_h() - 5.0).unwrap();
            assert_eq!(got.card, top, "column {c}");
            assert_eq!(s.pile_at(p.x + 5.0, p.y + 5.0), Some(Pile::Tab(c)));
        }
        let (fx, fy) = s.pile_xy(Pile::Found(2));
        assert_eq!(s.pile_at(fx + 3.0, fy + 3.0), Some(Pile::Found(2)));
        assert!(s.card_at(-5.0, -5.0).is_none());
    }

    #[test]
    fn dragging_a_card_to_where_it_fits_moves_it() {
        // Find any legal column-to-column move in some deal and play it by dragging.
        for seed in 0..200 {
            let mut s = Solitaire::with_seed(seed, false);
            s.size(560.0);
            s.set_reduce(true);
            let Some(Move::Shift { from: Pile::Tab(a), n: 1, to: Pile::Tab(b) }) = s.state().moves().into_iter().find(|m| matches!(m, Move::Shift { from: Pile::Tab(_), n: 1, to: Pile::Tab(_) })) else { continue };
            let card = s.state().top(Pile::Tab(a)).unwrap();
            let p = s.layout().into_iter().find(|p| p.card == card).unwrap();
            let q = s.layout().into_iter().filter(|p| p.pile == Pile::Tab(b)).last().unwrap();
            s.pointer(Ev::Down, p.x + 10.0, p.y + 10.0);
            s.pointer(Ev::Move, p.x + 30.0, p.y + 40.0);
            s.pointer(Ev::Move, q.x + 10.0, q.y + 30.0);
            s.pointer(Ev::Up, q.x + 10.0, q.y + 30.0);
            assert_eq!(s.state().top(Pile::Tab(b)), Some(card), "seed {seed}");
            // And a drop where it doesn't fit puts it back.
            let before = s.state().clone();
            s.pointer(Ev::Down, q.x + 10.0, q.y + 40.0);
            s.pointer(Ev::Move, 2.0, 2.0);
            s.pointer(Ev::Up, 2.0, 2.0);
            assert_eq!(*s.state(), before);
            return;
        }
        panic!("no deal had a column move");
    }

    #[test]
    fn spoken_moves_find_the_card_meant() {
        for seed in 0..300 {
            let mut s = Solitaire::with_seed(seed, false);
            s.size(560.0);
            let Some(Move::Shift { from: Pile::Tab(a), n: 1, to: Pile::Tab(b) }) = s.state().moves().into_iter().find(|m| matches!(m, Move::Shift { from: Pile::Tab(_), n: 1, to: Pile::Tab(_) })) else { continue };
            let card = s.state().top(Pile::Tab(a)).unwrap();
            let onto = s.state().top(Pile::Tab(b)).unwrap();
            let said = format!("move {} onto {}", card.short(), onto.short());
            assert_eq!(s.voice(&said), Said::Done(None), "{said}");
            assert_eq!(s.state().top(Pile::Tab(b)), Some(card));
            // A card that isn't there.
            assert!(matches!(s.voice("move the ten of hearts onto the jack of hearts"), Said::Done(Some(_))));
            assert_eq!(s.voice("what's the weather like"), Said::NotMine);
            return;
        }
        panic!("no deal had a column move");
    }

    #[test]
    fn hints_glow_and_say_the_move() {
        let mut s = game();
        let Said::Done(Some(line)) = s.voice("hint") else { panic!() };
        assert!(line.starts_with("Move") || line.starts_with("Draw"), "{line}");
        assert!(s.busy(), "the glow shows");
        run(&mut s, HINT_FOR + 0.5);
        assert!(!s.busy(), "and goes");
    }

    #[test]
    fn a_nearly_won_game_plays_itself_out_and_is_won() {
        let mut s = game();
        let mut k = Klondike { tab: Default::default(), stock: vec![], waste: vec![], found: Default::default(), draw3: false };
        for suit in 0..4u8 {
            k.found[suit as usize] = (0..12).map(|r| Card::new(suit, r)).collect();
            k.tab[suit as usize] = vec![(Card::new(suit, 12), true)];
        }
        // One move by hand, then the rest plays itself.
        s.game = k;
        let king = Card::new(0, 12);
        assert!(s.play(Move::Shift { from: Pile::Tab(0), n: 1, to: Pile::Found(king.suit()) }));
        run(&mut s, 2.0);
        assert!(s.state().won());
        assert!(s.over());
        let lines: Vec<String> = std::iter::from_fn(|| s.take_line()).collect();
        assert!(lines.iter().any(|l| l.starts_with("You won")), "{lines:?}");
    }

    /// A new deal shuffles, a move snaps when its card lands (not before), a turned card flips,
    /// and the win plays its own sound; every id is in the pack.
    #[test]
    fn sounds_come_when_the_cards_do() {
        let mut s = Solitaire::new(7, false, false);
        s.size(560.0);
        run(&mut s, 1.0);
        let ids = |s: &mut Solitaire| s.take_sounds().iter().map(|x| x.id).collect::<Vec<_>>();
        assert_eq!(ids(&mut s), ["shuffle"]);
        let (x, y) = s.pile_xy(Pile::Stock);
        s.pointer(Ev::Down, x + 10.0, y + 10.0);
        s.pointer(Ev::Up, x + 10.0, y + 10.0);
        s.step(0.01);
        assert_eq!(ids(&mut s), ["flip"], "the snap waits for the card to land");
        run(&mut s, SLIDE + 0.05);
        assert_eq!(ids(&mut s), ["snap"]);
        // (Setting up the nearly won table moves cards too.)
        s.force_win();
        run(&mut s, 3.0);
        let won = ids(&mut s);
        assert_eq!(won.iter().filter(|i| **i == "win").count(), 1, "{won:?}");
        assert_eq!(won.last(), Some(&"win"), "the cards laid out at the win don't snap: {won:?}");
        assert!(!s.busy());
        for id in won.iter().chain(["shuffle", "flip", "snap"].iter()) {
            assert!(SOUNDS.contains(id));
        }
    }

    #[test]
    fn idle_costs_nothing_and_paints_once() {
        let mut s = game();
        run(&mut s, 1.0);
        assert!(!s.busy(), "a dealt, untouched table doesn't animate");
        assert_eq!(s.wake_in(), None, "and the clock hasn't started");
        let f = s.paint(1.0);
        assert!(f.w >= 550 && f.h > 300);
    }

    #[test]
    fn times_are_said_and_shown() {
        assert_eq!(say_time(252), "4 minutes and 12 seconds");
        assert_eq!(say_time(60), "1 minute");
        assert_eq!(clock(252), "4:12");
    }
}
