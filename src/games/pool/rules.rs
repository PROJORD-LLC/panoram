//! Eight-ball's rules: the rack, groups (solids 1 to 7, stripes 9 to 15), fouls, ball in hand,
//! and calling the 8's pocket.
//!
//! Fouls: the cue ball pocketed, hitting nothing, hitting first a ball that isn't yours (on an
//! open table, the 8), and no ball reaching a cushion or a pocket after the hit. A foul gives the
//! other player the cue ball anywhere. The 8 wins when it's your last ball and goes in the pocket
//! called, without a foul; it loses otherwise. Potted on the break, it comes back to its spot.

use super::physics::{Ball, Event, H, R, W};
use crate::games::rng::Rng;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Solids,
    Stripes,
}

impl Group {
    pub fn has(self, n: u8) -> bool {
        match self {
            Group::Solids => (1..=7).contains(&n),
            Group::Stripes => (9..=15).contains(&n),
        }
    }
    pub fn other(self) -> Group {
        match self {
            Group::Solids => Group::Stripes,
            Group::Stripes => Group::Solids,
        }
    }
    pub fn of(n: u8) -> Option<Group> {
        match n {
            1..=7 => Some(Group::Solids),
            9..=15 => Some(Group::Stripes),
            _ => None,
        }
    }
    pub fn word(self) -> &'static str {
        match self {
            Group::Solids => "solids",
            Group::Stripes => "stripes",
        }
    }
}

/// Where the head of the rack sits, and where the cue ball starts.
pub const FOOT: [f64; 2] = [W * 0.72, H / 2.0];
pub const HEAD: [f64; 2] = [W * 0.25, H / 2.0];

/// The 15 balls racked in a triangle at the foot spot, the 8 in the middle, a solid and a stripe
/// in the back corners, the rest shuffled; and the cue ball at the head.
pub fn rack(rng: &mut Rng) -> Vec<Ball> {
    let mut rest: Vec<u8> = (1..=15).filter(|&n| n != 8).collect();
    rng.shuffle(&mut rest);
    // Back corners: one of each group.
    let s = rest.iter().position(|&n| n < 8).unwrap();
    let solid = rest.remove(s);
    let t = rest.iter().position(|&n| n > 8).unwrap();
    let stripe = rest.remove(t);
    let (left, right) = if rng.below(2) == 0 { (solid, stripe) } else { (stripe, solid) };
    let gap = 2.0 * R + 0.0004;
    let row = gap * 3f64.sqrt() / 2.0;
    let mut balls = vec![Ball::new(0, HEAD)];
    let mut it = rest.into_iter();
    for r in 0..5 {
        for k in 0..=r {
            let p = [FOOT[0] + r as f64 * row, FOOT[1] + (k as f64 - r as f64 / 2.0) * gap];
            let n = match (r, k) {
                (2, 1) => 8,
                (4, 0) => left,
                (4, 4) => right,
                _ => it.next().unwrap(),
            };
            balls.push(Ball::new(n, p));
        }
    }
    balls
}

/// Who: 0 is the person playing, 1 is Pano.
pub type Who = usize;

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// The same player shoots again.
    Again,
    /// The other player's turn; with the cue ball in hand after a foul.
    Over { foul: Option<Foul> },
    /// The game's over.
    Won { winner: Who, why: WinWhy },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Foul {
    Scratch,
    NoHit,
    WrongBall,
    NoRail,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WinWhy {
    /// The 8 went in the called pocket.
    Eight,
    /// The other player sank the 8 too early, in the wrong pocket, or fouled on it.
    TheyLostTheEight,
}

#[derive(Clone, Debug)]
pub struct Rules {
    pub turn: Who,
    /// Each player's group, once the table isn't open.
    pub groups: Option<[Group; 2]>,
    /// The cue ball may be placed anywhere before the next shot.
    pub in_hand: bool,
    pub breaking: bool,
    pub winner: Option<Who>,
}

impl Rules {
    pub fn new(breaker: Who) -> Rules {
        Rules { turn: breaker, groups: None, in_hand: false, breaking: true, winner: None }
    }

    pub fn group(&self, who: Who) -> Option<Group> {
        self.groups.map(|g| g[who])
    }

    /// Whether `who` is on the 8: their group is all down.
    pub fn on_eight(&self, who: Who, balls: &[Ball]) -> bool {
        match self.group(who) {
            Some(g) => !balls.iter().any(|b| b.on && g.has(b.n)),
            None => false,
        }
    }

    /// The balls `who` may hit first.
    pub fn targets(&self, who: Who, balls: &[Ball]) -> Vec<u8> {
        if self.on_eight(who, balls) {
            return vec![8];
        }
        balls
            .iter()
            .filter(|b| b.on && b.n != 0 && b.n != 8 && self.group(who).is_none_or(|g| g.has(b.n)))
            .map(|b| b.n)
            .collect()
    }

    /// Judges a finished shot from what happened (`events`) and where the balls are now
    /// (`balls`), with the pocket called for the 8. Updates whose turn it is, groups, ball in hand
    /// and the winner. The 8 potted on the break is put back by the caller ([`Rules::respot`]).
    pub fn judge(&mut self, events: &[Event], balls: &[Ball], called: Option<usize>) -> Outcome {
        let me = self.turn;
        let was_breaking = std::mem::replace(&mut self.breaking, false);
        let was_on_eight = {
            // On the 8 before this shot: none of my group was potted just now and none is left.
            let potted_now: Vec<u8> = events.iter().filter_map(|e| if let Event::Pocket(n, _) = e { Some(*n) } else { None }).collect();
            match self.group(me) {
                Some(g) => !balls.iter().any(|b| b.on && g.has(b.n)) && !potted_now.iter().any(|&n| g.has(n)),
                None => false,
            }
        };
        let first = events.iter().find_map(|e| match *e {
            Event::Hit(0, n) | Event::Hit(n, 0) => Some(n),
            _ => None,
        });
        let potted: Vec<(u8, usize)> = events.iter().filter_map(|e| if let Event::Pocket(n, k) = *e { Some((n, k)) } else { None }).collect();
        let scratch = potted.iter().any(|&(n, _)| n == 0);
        let after_hit = first.map(|_| {
            let at = events.iter().position(|e| matches!(e, Event::Hit(0, _) | Event::Hit(_, 0))).unwrap();
            events[at..].iter().any(|e| matches!(e, Event::Rail(_) | Event::Pocket(..)))
        });
        let foul = if scratch {
            Some(Foul::Scratch)
        } else if first.is_none() {
            Some(Foul::NoHit)
        } else if !self.legal_first(me, first.unwrap(), was_on_eight) {
            Some(Foul::WrongBall)
        } else if after_hit == Some(false) {
            Some(Foul::NoRail)
        } else {
            None
        };
        // The 8.
        if let Some(&(_, pocket)) = potted.iter().find(|&&(n, _)| n == 8) {
            if was_breaking {
                // Back on its spot; a scratch still fouls.
                return self.pass(foul);
            }
            let win = was_on_eight && foul.is_none() && called == Some(pocket);
            let winner = if win { me } else { 1 - me };
            self.winner = Some(winner);
            return Outcome::Won { winner, why: if win { WinWhy::Eight } else { WinWhy::TheyLostTheEight } };
        }
        if foul.is_some() {
            return self.pass(foul);
        }
        let mine: Vec<u8> = potted.iter().map(|p| p.0).filter(|&n| n != 0).collect();
        match self.groups {
            None => {
                // An open table: the first legal pot (not on the break with both kinds) decides.
                let solids = mine.iter().any(|&n| Group::Solids.has(n));
                let stripes = mine.iter().any(|&n| Group::Stripes.has(n));
                let take = match (solids, stripes) {
                    (true, false) => Some(Group::Solids),
                    (false, true) => Some(Group::Stripes),
                    (true, true) if !was_breaking => Group::of(mine[0]),
                    _ => None,
                };
                if let Some(g) = take {
                    let mut gs = [g, g.other()];
                    if me == 1 {
                        gs.swap(0, 1);
                    }
                    self.groups = Some(gs);
                }
                if solids || stripes {
                    Outcome::Again
                } else {
                    self.pass(None)
                }
            }
            Some(g) => {
                if mine.iter().any(|&n| g[me].has(n)) {
                    Outcome::Again
                } else {
                    self.pass(None)
                }
            }
        }
    }

    fn legal_first(&self, who: Who, first: u8, on_eight: bool) -> bool {
        if on_eight {
            return first == 8;
        }
        match self.group(who) {
            Some(g) => g.has(first),
            // Open table: anything but the 8 (the break may hit anything).
            None => first != 8 || self.breaking,
        }
    }

    fn pass(&mut self, foul: Option<Foul>) -> Outcome {
        self.turn = 1 - self.turn;
        self.in_hand = foul.is_some();
        Outcome::Over { foul }
    }

    /// After the 8 is potted on the break: the place to put it back, the foot spot or the nearest
    /// free place behind it.
    pub fn respot(balls: &mut [Ball]) {
        let mut p = FOOT;
        while balls.iter().any(|b| b.on && b.n != 8 && (b.p[0] - p[0]).hypot(b.p[1] - p[1]) < 2.0 * R + 1e-4) {
            p[0] += R * 0.5;
            if p[0] > W - R {
                p = [W * 0.5, H / 2.0];
                break;
            }
        }
        if let Some(b) = balls.iter_mut().find(|b| b.n == 8) {
            *b = Ball::new(8, p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn balls_with(on: &[u8]) -> Vec<Ball> {
        let mut v: Vec<Ball> = (0..=15u8).map(|n| Ball::new(n, [0.1 + n as f64 * 0.08, 0.4])).collect();
        for b in &mut v {
            b.on = b.n == 0 || on.contains(&b.n);
        }
        v
    }

    #[test]
    fn the_rack_is_a_triangle_with_the_8_in_the_middle() {
        let r = rack(&mut Rng::new(1));
        assert_eq!(r.len(), 16);
        let eight = r.iter().find(|b| b.n == 8).unwrap();
        assert!((eight.p[0] - (FOOT[0] + 2.0 * (2.0 * R + 0.0004) * 3f64.sqrt() / 2.0)).abs() < 1e-9);
        for a in &r {
            for b in &r {
                if a.n < b.n {
                    assert!((a.p[0] - b.p[0]).hypot(a.p[1] - b.p[1]) >= 2.0 * R, "{} {}", a.n, b.n);
                }
            }
        }
        let corners: Vec<u8> = r.iter().filter(|b| (b.p[0] - r.iter().map(|b| b.p[0]).fold(0.0, f64::max)).abs() < 1e-9).map(|b| b.n).collect();
        let (c0, c4) = (corners[0], corners[4]);
        assert_ne!(Group::of(c0), Group::of(c4), "a solid and a stripe in the back corners");
    }

    #[test]
    fn a_legal_pot_on_an_open_table_picks_groups_and_keeps_the_turn() {
        let mut r = Rules::new(0);
        r.breaking = false;
        let balls = balls_with(&[1, 2, 8, 9, 10]);
        let out = r.judge(&[Event::Hit(0, 3), Event::Pocket(3, 0)], &balls, None);
        assert_eq!(out, Outcome::Again);
        assert_eq!(r.groups, Some([Group::Solids, Group::Stripes]));
        // Pano taking stripes gives the person solids.
        let mut r = Rules::new(1);
        r.breaking = false;
        r.judge(&[Event::Hit(0, 11), Event::Pocket(11, 2)], &balls, None);
        assert_eq!(r.groups, Some([Group::Solids, Group::Stripes]));
    }

    #[test]
    fn fouls_pass_the_turn_with_ball_in_hand() {
        let balls = balls_with(&[1, 2, 8, 9, 10]);
        let cases: [(&[Event], Foul); 4] = [
            (&[Event::Hit(0, 1), Event::Rail(1), Event::Pocket(0, 3)], Foul::Scratch),
            (&[Event::Rail(0)], Foul::NoHit),
            (&[Event::Hit(0, 9), Event::Rail(9)], Foul::WrongBall),
            (&[Event::Hit(0, 1)], Foul::NoRail),
        ];
        for (ev, want) in cases {
            let mut r = Rules::new(0);
            r.breaking = false;
            r.groups = Some([Group::Solids, Group::Stripes]);
            assert_eq!(r.judge(ev, &balls, None), Outcome::Over { foul: Some(want) }, "{ev:?}");
            assert_eq!(r.turn, 1);
            assert!(r.in_hand);
        }
        // Missing without a foul just passes the turn.
        let mut r = Rules::new(0);
        r.breaking = false;
        r.groups = Some([Group::Solids, Group::Stripes]);
        assert_eq!(r.judge(&[Event::Hit(0, 1), Event::Rail(1)], &balls, None), Outcome::Over { foul: None });
        assert!(!r.in_hand);
        // Hitting the 8 first on an open table is a foul.
        let mut r = Rules::new(0);
        r.breaking = false;
        assert_eq!(r.judge(&[Event::Hit(0, 8), Event::Rail(8)], &balls, None), Outcome::Over { foul: Some(Foul::WrongBall) });
    }

    #[test]
    fn the_8_wins_only_called_and_last() {
        // Solids all down: on the 8.
        let balls = balls_with(&[8, 9]);
        let mut r = Rules::new(0);
        r.breaking = false;
        r.groups = Some([Group::Solids, Group::Stripes]);
        assert!(r.on_eight(0, &balls));
        assert_eq!(r.targets(0, &balls), vec![8]);
        let mut win = r.clone();
        assert_eq!(win.judge(&[Event::Hit(0, 8), Event::Pocket(8, 2)], &balls, Some(2)), Outcome::Won { winner: 0, why: WinWhy::Eight });
        let mut wrong_pocket = r.clone();
        assert_eq!(wrong_pocket.judge(&[Event::Hit(0, 8), Event::Pocket(8, 2)], &balls, Some(5)), Outcome::Won { winner: 1, why: WinWhy::TheyLostTheEight });
        let mut scratch = r.clone();
        assert_eq!(
            scratch.judge(&[Event::Hit(0, 8), Event::Pocket(8, 2), Event::Pocket(0, 1)], &balls, Some(2)),
            Outcome::Won { winner: 1, why: WinWhy::TheyLostTheEight }
        );
        // Too early: stripes still has the 9 and 10 left for Pano, and the person still has 1.
        let early = balls_with(&[1, 8, 9]);
        let mut r2 = r.clone();
        assert_eq!(r2.judge(&[Event::Hit(0, 1), Event::Hit(1, 8), Event::Pocket(8, 0)], &early, Some(0)), Outcome::Won { winner: 1, why: WinWhy::TheyLostTheEight });
    }

    #[test]
    fn the_8_on_the_break_comes_back() {
        let mut balls = rack(&mut Rng::new(2));
        let mut r = Rules::new(0);
        let out = r.judge(&[Event::Hit(0, 1), Event::Rail(4), Event::Pocket(8, 0)], &balls, None);
        assert!(matches!(out, Outcome::Over { foul: None }));
        assert!(r.winner.is_none());
        balls.iter_mut().find(|b| b.n == 8).unwrap().on = false;
        Rules::respot(&mut balls);
        assert!(balls.iter().find(|b| b.n == 8).unwrap().on);
    }
}
