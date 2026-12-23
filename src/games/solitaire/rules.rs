//! Klondike's rules: the deal, legal moves, drawing one or three, the foundations, and a win.
//! Pure state, no drawing: the widget (mod.rs) keeps the history for undo.

use crate::games::rng::Rng;

/// A card: suit * 13 + rank, rank 0 (ace) to 12 (king).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Card(pub u8);

/// Suits in order: spades, hearts, diamonds, clubs.
pub const SUITS: [&str; 4] = ["spades", "hearts", "diamonds", "clubs"];
pub const RANKS: [&str; 13] = ["ace", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "jack", "queen", "king"];
/// The rank as printed on the card.
pub const INDEX: [&str; 13] = ["A", "2", "3", "4", "5", "6", "7", "8", "9", "10", "J", "Q", "K"];

impl Card {
    pub fn new(suit: u8, rank: u8) -> Card {
        Card(suit * 13 + rank)
    }
    pub fn suit(self) -> u8 {
        self.0 / 13
    }
    pub fn rank(self) -> u8 {
        self.0 % 13
    }
    pub fn red(self) -> bool {
        matches!(self.suit(), 1 | 2)
    }
    /// "the seven of hearts".
    pub fn name(self) -> String {
        format!("the {} of {}", RANKS[self.rank() as usize], SUITS[self.suit() as usize])
    }
    /// "the red seven", how people say it at the table.
    pub fn short(self) -> String {
        format!("the {} {}", if self.red() { "red" } else { "black" }, RANKS[self.rank() as usize])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Pile {
    Stock,
    Waste,
    /// A foundation, by suit.
    Found(u8),
    /// A tableau column, 0 to 6.
    Tab(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Move {
    /// Turn the next one or three cards from the stock onto the waste.
    Draw,
    /// The waste back onto the stock, once the stock is empty.
    Recycle,
    /// `n` cards from the top of `from` onto `to`.
    Shift { from: Pile, n: usize, to: Pile },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Klondike {
    /// Each column bottom to top, with whether each card is face up.
    pub tab: [Vec<(Card, bool)>; 7],
    /// Face down, the top is the last.
    pub stock: Vec<Card>,
    /// Face up, the top is the last.
    pub waste: Vec<Card>,
    /// By suit, ace first.
    pub found: [Vec<Card>; 4],
    pub draw3: bool,
}

impl Klondike {
    /// A deal from `seed`: 28 cards into the columns, one face up on each, the rest in the stock.
    pub fn deal(seed: u64, draw3: bool) -> Klondike {
        let mut deck: Vec<Card> = (0..52).map(Card).collect();
        Rng::new(seed).shuffle(&mut deck);
        let mut tab: [Vec<(Card, bool)>; 7] = Default::default();
        for (i, col) in tab.iter_mut().enumerate() {
            for k in 0..=i {
                col.push((deck.pop().unwrap(), k == i));
            }
        }
        Klondike { tab, stock: deck, waste: Vec::new(), found: Default::default(), draw3 }
    }

    pub fn won(&self) -> bool {
        self.found.iter().all(|f| f.len() == 13)
    }

    /// No face-down card left in the columns: the rest can be played up without thinking.
    pub fn all_open(&self) -> bool {
        self.tab.iter().all(|c| c.iter().all(|(_, up)| *up))
    }

    pub fn top(&self, p: Pile) -> Option<Card> {
        match p {
            Pile::Stock => self.stock.last().copied(),
            Pile::Waste => self.waste.last().copied(),
            Pile::Found(s) => self.found[s as usize].last().copied(),
            Pile::Tab(c) => self.tab[c as usize].last().map(|x| x.0),
        }
    }

    /// The card `n` from the top of `p` (n = 1 is the top), if it's face up and can be picked up
    /// with the cards over it.
    pub fn lift(&self, p: Pile, n: usize) -> Option<Card> {
        match p {
            Pile::Waste | Pile::Found(_) => (n == 1).then(|| self.top(p)).flatten(),
            Pile::Tab(c) => {
                let col = &self.tab[c as usize];
                let (card, up) = *col.get(col.len().checked_sub(n)?)?;
                up.then_some(card)
            }
            Pile::Stock => None,
        }
    }

    /// Whether `card` may go on top of `to` (as the bottom of what moves).
    pub fn fits(&self, card: Card, to: Pile) -> bool {
        match to {
            Pile::Found(s) => card.suit() == s && self.found[s as usize].len() as u8 == card.rank(),
            Pile::Tab(c) => match self.tab[c as usize].last() {
                None => card.rank() == 12,
                Some(&(t, up)) => up && t.red() != card.red() && t.rank() == card.rank() + 1,
            },
            _ => false,
        }
    }

    pub fn legal(&self, m: Move) -> bool {
        match m {
            Move::Draw => !self.stock.is_empty(),
            Move::Recycle => self.stock.is_empty() && !self.waste.is_empty(),
            Move::Shift { from, n, to } => {
                if from == to || n == 0 {
                    return false;
                }
                if matches!(to, Pile::Found(_)) && n != 1 {
                    return false;
                }
                let Some(card) = self.lift(from, n) else { return false };
                self.fits(card, to)
            }
        }
    }

    /// Plays `m` if it's legal. A column's new top card turns face up.
    pub fn apply(&mut self, m: Move) -> bool {
        if !self.legal(m) {
            return false;
        }
        match m {
            Move::Draw => {
                let k = if self.draw3 { 3 } else { 1 }.min(self.stock.len());
                for _ in 0..k {
                    let c = self.stock.pop().unwrap();
                    self.waste.push(c);
                }
            }
            Move::Recycle => {
                while let Some(c) = self.waste.pop() {
                    self.stock.push(c);
                }
            }
            Move::Shift { from, n, to } => {
                let cards: Vec<Card> = match from {
                    Pile::Waste => vec![self.waste.pop().unwrap()],
                    Pile::Found(s) => vec![self.found[s as usize].pop().unwrap()],
                    Pile::Tab(c) => {
                        let col = &mut self.tab[c as usize];
                        let at = col.len() - n;
                        let moved = col.split_off(at).into_iter().map(|x| x.0).collect();
                        if let Some(last) = col.last_mut() {
                            last.1 = true;
                        }
                        moved
                    }
                    Pile::Stock => unreachable!(),
                };
                match to {
                    Pile::Found(s) => self.found[s as usize].extend(cards),
                    Pile::Tab(c) => self.tab[c as usize].extend(cards.into_iter().map(|c| (c, true))),
                    _ => unreachable!(),
                }
            }
        }
        true
    }

    /// Where a card is now: its pile and how far from the top (1 = the top).
    pub fn find(&self, card: Card) -> Option<(Pile, usize, bool)> {
        for (i, col) in self.tab.iter().enumerate() {
            if let Some(k) = col.iter().position(|x| x.0 == card) {
                return Some((Pile::Tab(i as u8), col.len() - k, col[k].1));
            }
        }
        if let Some(k) = self.waste.iter().position(|&c| c == card) {
            return Some((Pile::Waste, self.waste.len() - k, true));
        }
        if let Some(k) = self.stock.iter().position(|&c| c == card) {
            return Some((Pile::Stock, self.stock.len() - k, false));
        }
        let s = card.suit() as usize;
        self.found[s].iter().position(|&c| c == card).map(|k| (Pile::Found(s as u8), self.found[s].len() - k, true))
    }

    /// Every legal move that changes something worth changing: no king (or run under one) moved
    /// from the bottom of a column to an empty column, and no run moved between columns unless
    /// it shows a card or empties a column for a king.
    pub fn moves(&self) -> Vec<Move> {
        let mut out = Vec::new();
        let tabs = (0..7u8).map(Pile::Tab);
        // To the foundations.
        for from in std::iter::once(Pile::Waste).chain(tabs.clone()) {
            if let Some(c) = self.lift(from, 1) {
                let to = Pile::Found(c.suit());
                if self.fits(c, to) {
                    out.push(Move::Shift { from, n: 1, to });
                }
            }
        }
        // Between columns.
        for from in 0..7u8 {
            let col = &self.tab[from as usize];
            for n in 1..=col.len() {
                let (card, up) = col[col.len() - n];
                if !up {
                    break;
                }
                let whole = n == col.len();
                for to in 0..7u8 {
                    if to == from || !self.fits(card, Pile::Tab(to)) {
                        continue;
                    }
                    if whole && self.tab[to as usize].is_empty() {
                        continue;
                    }
                    out.push(Move::Shift { from: Pile::Tab(from), n, to: Pile::Tab(to) });
                }
            }
        }
        // From the waste and back from the foundations.
        for to in 0..7u8 {
            if let Some(c) = self.top(Pile::Waste) {
                if self.fits(c, Pile::Tab(to)) {
                    out.push(Move::Shift { from: Pile::Waste, n: 1, to: Pile::Tab(to) });
                }
            }
            for s in 0..4u8 {
                if let Some(c) = self.top(Pile::Found(s)) {
                    if self.fits(c, Pile::Tab(to)) {
                        out.push(Move::Shift { from: Pile::Found(s), n: 1, to: Pile::Tab(to) });
                    }
                }
            }
        }
        if self.legal(Move::Draw) {
            out.push(Move::Draw);
        }
        if self.legal(Move::Recycle) {
            out.push(Move::Recycle);
        }
        out
    }

    /// The face-down cards a move would turn over (0 or 1).
    pub fn reveals(&self, m: Move) -> bool {
        match m {
            Move::Shift { from: Pile::Tab(c), n, .. } => {
                let col = &self.tab[c as usize];
                col.len() > n && !col[col.len() - n - 1].1
            }
            _ => false,
        }
    }

    /// A good next move, for a hint: up to a foundation, one that turns a card over, from the
    /// waste, one that empties a column, then drawing.
    pub fn hint(&self) -> Option<Move> {
        let moves = self.moves();
        let score = |m: &Move| -> i32 {
            match *m {
                Move::Shift { to: Pile::Found(_), from: Pile::Tab(_), .. } if self.reveals(*m) => 100,
                Move::Shift { from: Pile::Tab(_), to: Pile::Tab(_), .. } if self.reveals(*m) => 90,
                Move::Shift { to: Pile::Found(_), .. } => 80,
                Move::Shift { from: Pile::Waste, .. } => 70,
                Move::Shift { from: Pile::Tab(c), n, to: Pile::Tab(_) } if n == self.tab[c as usize].len() => 40,
                Move::Shift { from: Pile::Found(_), .. } => -1,
                Move::Shift { .. } => -1,
                Move::Draw => 10,
                Move::Recycle => 5,
            }
        };
        moves.into_iter().filter(|m| score(m) >= 0).max_by_key(score)
    }

    /// The next move of playing everything up once every card is open: a card to its
    /// foundation, else a draw. None when stuck or won.
    pub fn finishing_move(&self) -> Option<Move> {
        for from in std::iter::once(Pile::Waste).chain((0..7u8).map(Pile::Tab)) {
            if let Some(c) = self.lift(from, 1) {
                let m = Move::Shift { from, n: 1, to: Pile::Found(c.suit()) };
                if self.legal(m) {
                    return Some(m);
                }
            }
        }
        [Move::Draw, Move::Recycle].into_iter().find(|&m| self.legal(m))
    }

    /// A compact key for the solver: the columns in order of their content, the stock and
    /// waste, and the foundations' heights.
    fn key(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut cols: Vec<&Vec<(Card, bool)>> = self.tab.iter().collect();
        cols.sort();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        cols.hash(&mut h);
        self.stock.hash(&mut h);
        self.waste.hash(&mut h);
        for f in &self.found {
            f.len().hash(&mut h);
        }
        h.finish()
    }

    /// Whether this deal can be won, searched up to `budget` positions. None: not known within
    /// the budget.
    pub fn solvable(&self, budget: usize) -> Option<bool> {
        let mut s = Solver::new(self, budget);
        loop {
            if let Some(r) = s.run(usize::MAX) {
                return r;
            }
        }
    }

    /// Plays every card up that can never be needed lower down: aces and twos, and any card
    /// whose rank is at most one above both foundations of the other colour.
    fn play_safe(&mut self) {
        loop {
            let mut done = true;
            for from in std::iter::once(Pile::Waste).chain((0..7u8).map(Pile::Tab)) {
                let Some(c) = self.lift(from, 1) else { continue };
                let low = |s: u8| self.found[s as usize].len() as u8;
                let others = if c.red() { low(0).min(low(3)) } else { low(1).min(low(2)) };
                if (c.rank() <= 1 || c.rank() <= others + 1) && self.apply(Move::Shift { from, n: 1, to: Pile::Found(c.suit()) }) {
                    done = false;
                }
            }
            if done {
                return;
            }
        }
    }
}

/// A depth-first search for a win, run a slice at a time ([`Solver::run`]) so a game can look
/// for a winnable deal between frames.
pub struct Solver {
    stack: Vec<Klondike>,
    seen: std::collections::HashSet<u64>,
    nodes: usize,
    budget: usize,
}

impl Solver {
    pub fn new(k: &Klondike, budget: usize) -> Solver {
        Solver { stack: vec![k.clone()], seen: std::collections::HashSet::new(), nodes: 0, budget }
    }

    /// Looks at up to `slice` more positions. Some(Some(won)) when it knows, Some(None) when
    /// it ran out of budget, None to be called again.
    pub fn run(&mut self, slice: usize) -> Option<Option<bool>> {
        let mut n = 0;
        while let Some(mut s) = self.stack.pop() {
            s.play_safe();
            if s.won() {
                return Some(Some(true));
            }
            if !self.seen.insert(s.key()) {
                continue;
            }
            self.nodes += 1;
            if self.nodes > self.budget {
                return Some(None);
            }
            let mut moves = s.moves();
            // Explore the most promising last (popped first).
            let rank = |m: &Move| -> i32 {
                match *m {
                    Move::Shift { to: Pile::Found(_), .. } => 6,
                    _ if s.reveals(*m) => 5,
                    Move::Shift { from: Pile::Waste, .. } => 4,
                    Move::Shift { from: Pile::Tab(c), n, .. } if n == s.tab[c as usize].len() => 3,
                    Move::Draw | Move::Recycle => 2,
                    Move::Shift { from: Pile::Found(_), .. } => 0,
                    _ => 1,
                }
            };
            // A run moved between columns that shows nothing and empties nothing only shuffles.
            moves.retain(|m| match *m {
                Move::Shift { from: Pile::Tab(c), n, to: Pile::Tab(_) } => s.reveals(*m) || n == s.tab[c as usize].len() || s.lift(Pile::Tab(c), n + 1).is_some(),
                _ => true,
            });
            moves.sort_by_key(rank);
            for m in moves {
                let mut next = s.clone();
                next.apply(m);
                self.stack.push(next);
            }
            n += 1;
            if n >= slice {
                return None;
            }
        }
        Some(Some(false))
    }
}

/// Positions the solver looks at for one deal before trying the next.
pub const DEAL_BUDGET: usize = 60_000;

/// Finds a deal that's known to be winnable, a slice at a time: the first seed from its
/// generator whose deal the solver wins, trying up to `tries`; the last deal tried otherwise.
pub struct Dealer {
    rng: Rng,
    draw3: bool,
    tries: usize,
    current: Option<(Klondike, Solver)>,
}

impl Dealer {
    pub fn new(seed: u64, draw3: bool, tries: usize) -> Dealer {
        Dealer { rng: Rng::new(seed), draw3, tries: tries.max(1), current: None }
    }

    /// Works through up to `slice` positions; the deal once found.
    pub fn run(&mut self, slice: usize) -> Option<Klondike> {
        let mut left = slice;
        loop {
            if self.current.is_none() {
                let k = Klondike::deal(self.rng.next_u64(), self.draw3);
                let s = Solver::new(&k, DEAL_BUDGET);
                self.current = Some((k, s));
                self.tries -= 1;
            }
            let (k, s) = self.current.as_mut().unwrap();
            let before = s.nodes;
            let out = s.run(left);
            left = left.saturating_sub(s.nodes - before + 1);
            match out {
                Some(Some(true)) => return self.current.take().map(|c| c.0),
                Some(_) if self.tries == 0 => return Some(k.clone()),
                Some(_) => self.current = None,
                None => {}
            }
            if left == 0 {
                return None;
            }
        }
    }
}

/// A deal that's known to be winnable, all at once (tests).
pub fn winnable_deal(seed: u64, draw3: bool, tries: usize) -> Klondike {
    let mut d = Dealer::new(seed, draw3, tries);
    loop {
        if let Some(k) = d.run(usize::MAX) {
            return k;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count(k: &Klondike) -> usize {
        k.tab.iter().map(Vec::len).sum::<usize>() + k.stock.len() + k.waste.len() + k.found.iter().map(Vec::len).sum::<usize>()
    }

    #[test]
    fn the_deal_is_klondikes() {
        let k = Klondike::deal(7, false);
        for (i, col) in k.tab.iter().enumerate() {
            assert_eq!(col.len(), i + 1);
            assert!(col.last().unwrap().1, "top face up");
            assert!(col[..i].iter().all(|x| !x.1), "the rest face down");
        }
        assert_eq!(k.stock.len(), 24);
        let mut all: Vec<u8> = k.tab.iter().flatten().map(|x| x.0 .0).chain(k.stock.iter().map(|c| c.0)).collect();
        all.sort();
        assert_eq!(all, (0..52).collect::<Vec<_>>());
        assert_eq!(Klondike::deal(7, false), k, "a seed always deals the same");
    }

    fn empty() -> Klondike {
        Klondike { tab: Default::default(), stock: vec![], waste: vec![], found: Default::default(), draw3: false }
    }

    #[test]
    fn legal_moves_alternate_colour_and_step_down() {
        let mut k = empty();
        let (r7, b8, r8, b7) = (Card::new(1, 6), Card::new(0, 7), Card::new(2, 7), Card::new(3, 6));
        k.tab[0] = vec![(b8, true)];
        k.tab[1] = vec![(Card::new(0, 2), false), (r7, true)];
        k.tab[2] = vec![(r8, true)];
        k.waste = vec![b7];
        assert!(k.legal(Move::Shift { from: Pile::Tab(1), n: 1, to: Pile::Tab(0) }), "red 7 on black 8");
        assert!(!k.legal(Move::Shift { from: Pile::Tab(1), n: 1, to: Pile::Tab(2) }), "red 7 on red 8");
        assert!(k.legal(Move::Shift { from: Pile::Waste, n: 1, to: Pile::Tab(2) }), "black 7 on red 8");
        assert!(!k.legal(Move::Shift { from: Pile::Tab(1), n: 2, to: Pile::Tab(0) }), "face-down cards don't lift");
        assert!(!k.legal(Move::Shift { from: Pile::Tab(0), n: 1, to: Pile::Tab(3) }), "only a king to an empty column");
        assert!(k.apply(Move::Shift { from: Pile::Tab(1), n: 1, to: Pile::Tab(0) }));
        assert!(k.tab[1][0].1, "the card under turns face up");
        // Foundations take the suit in order from the ace.
        let ace = Card::new(1, 0);
        k.tab[4] = vec![(ace, true)];
        assert!(!k.legal(Move::Shift { from: Pile::Tab(4), n: 1, to: Pile::Found(0) }));
        assert!(k.apply(Move::Shift { from: Pile::Tab(4), n: 1, to: Pile::Found(1) }));
        assert!(!k.legal(Move::Shift { from: Pile::Tab(0), n: 2, to: Pile::Found(1) }), "one card at a time");
    }

    #[test]
    fn drawing_one_or_three_and_recycling() {
        let mut k = Klondike::deal(3, true);
        assert!(k.apply(Move::Draw));
        assert_eq!((k.stock.len(), k.waste.len()), (21, 3));
        while k.apply(Move::Draw) {}
        assert_eq!(k.waste.len(), 24);
        let order = k.waste.clone();
        assert!(k.apply(Move::Recycle));
        assert_eq!(k.stock.len(), 24);
        while k.apply(Move::Draw) {}
        assert_eq!(k.waste, order, "the same order the second time through");
        let mut one = Klondike::deal(3, false);
        one.apply(Move::Draw);
        assert_eq!(one.waste.len(), 1);
    }

    #[test]
    fn a_won_game_is_won() {
        let mut k = empty();
        for s in 0..4u8 {
            k.found[s as usize] = (0..13).map(|r| Card::new(s, r)).collect();
        }
        assert!(k.won());
        k.found[2].pop();
        assert!(!k.won());
    }

    #[test]
    fn hints_and_finishing() {
        // Everything open: playing it up wins.
        let mut k = empty();
        for s in 0..4u8 {
            for r in (0..13u8).rev() {
                k.tab[s as usize].push((Card::new(s, r), true));
            }
        }
        assert!(k.all_open());
        assert!(matches!(k.hint(), Some(Move::Shift { to: Pile::Found(_), .. })));
        let mut n = 0;
        while let Some(m) = k.finishing_move() {
            assert!(k.apply(m));
            n += 1;
            assert!(n < 500);
        }
        assert!(k.won());
    }

    #[test]
    fn the_solver_wins_winnable_deals_and_moves_keep_every_card() {
        let k = winnable_deal(11, false, 30);
        assert_eq!(k.solvable(DEAL_BUDGET), Some(true));
        // A slice at a time finds the same deal.
        let mut d = Dealer::new(11, false, 30);
        let mut slices = 0;
        let sliced = loop {
            slices += 1;
            if let Some(k) = d.run(2_000) {
                break k;
            }
        };
        assert_eq!(sliced, k);
        assert!(slices >= 1);
        // Random legal play never loses or makes a card.
        let mut k = Klondike::deal(99, true);
        let mut r = Rng::new(5);
        for _ in 0..400 {
            let ms = k.moves();
            if ms.is_empty() {
                break;
            }
            let m = ms[r.below(ms.len())];
            assert!(k.apply(m));
            assert_eq!(count(&k), 52);
        }
    }
}
