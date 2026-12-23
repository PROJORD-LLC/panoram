//! Pano's pool player: code, not an AI model. It lists the pots it could try (each legal ball
//! into each pocket, with a clear path both ways and a cut it can make), tries the best of them
//! on a copy of the table with the real physics, keeps the shot that leaves it best placed, and
//! then misses by a little, more at the easier levels.

use super::physics::{pockets, Shot, Table, V2, H, MAX_SPEED, R, W};
use super::rules::{Outcome, Rules, Who};
use crate::games::rng::Rng;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Easy,
    Medium,
    Hard,
}

impl Level {
    /// How far its aim strays (radians, one standard deviation) and its speed (fraction).
    fn noise(self) -> (f64, f64) {
        match self {
            Level::Easy => (0.03, 0.15),
            Level::Medium => (0.011, 0.07),
            Level::Hard => (0.0025, 0.02),
        }
    }
    /// How many pots it tries on the table copy, and the speeds and spins for each.
    fn search(self) -> (usize, &'static [f64], &'static [f64]) {
        match self {
            Level::Easy => (3, &[1.0], &[0.0]),
            Level::Medium => (6, &[0.8, 1.3], &[0.0, 0.35]),
            Level::Hard => (10, &[0.7, 1.0, 1.5], &[0.0, 0.4, -0.4]),
        }
    }
    pub fn word(self) -> &'static str {
        match self {
            Level::Easy => "easy",
            Level::Medium => "medium",
            Level::Hard => "hard",
        }
    }
}

/// What Pano will do: where to put the cue ball (with it in hand), the shot, and the pocket it
/// calls (for the 8).
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub place: Option<V2>,
    pub shot: Shot,
    pub target: Option<u8>,
    pub pocket: Option<usize>,
}

fn sub(a: V2, b: V2) -> V2 {
    [a[0] - b[0], a[1] - b[1]]
}
fn len(a: V2) -> f64 {
    a[0].hypot(a[1])
}
fn unit(a: V2) -> V2 {
    let l = len(a).max(1e-12);
    [a[0] / l, a[1] / l]
}

/// The point a ball aims at to go in a pocket: just inside its mouth.
pub fn pocket_aim(k: usize) -> V2 {
    let p = pockets()[k];
    if p.corner {
        [p.c[0].clamp(0.012, W - 0.012), p.c[1].clamp(0.012, H - 0.012)]
    } else {
        [p.c[0], p.c[1].clamp(0.0, H)]
    }
}

/// Whether the straight path of a ball from `a` to `b` touches no ball but `skip`.
fn clear(t: &Table, a: V2, b: V2, skip: &[u8]) -> bool {
    let d = sub(b, a);
    let l = len(d);
    if l < 1e-9 {
        return true;
    }
    let dir = [d[0] / l, d[1] / l];
    t.balls.iter().filter(|x| x.on && !skip.contains(&x.n)).all(|x| {
        let to = sub(x.p, a);
        let along = (to[0] * dir[0] + to[1] * dir[1]).clamp(0.0, l);
        len(sub(to, [dir[0] * along, dir[1] * along])) >= 2.0 * R - 1e-6
    })
}

/// A possible pot: the ball, the pocket, the cue ball's direction, and how easy it looks.
#[derive(Clone, Copy, Debug)]
pub struct Pot {
    pub ball: u8,
    pub pocket: usize,
    pub angle: f64,
    pub ease: f64,
    /// How far the cue ball and then the object ball travel.
    pub dist: f64,
}

/// Sinking `ball` in pocket `k` from where the cue ball is: the ghost-ball aim, if both paths are
/// clear and the cut is under 80 degrees.
pub fn pot(t: &Table, ball: u8, k: usize) -> Option<Pot> {
    let cue = t.ball(0)?.p;
    let ob = t.ball(ball)?.p;
    let aim = pocket_aim(k);
    let to_pocket = unit(sub(aim, ob));
    // A ball too close to a side pocket's mouth at a sharp angle can't go in.
    let p = pockets()[k];
    if !p.corner && to_pocket[1].abs() < 0.35 {
        return None;
    }
    let ghost = [ob[0] - to_pocket[0] * 2.0 * R, ob[1] - to_pocket[1] * 2.0 * R];
    let to_ghost = sub(ghost, cue);
    let cg = len(to_ghost);
    if cg < 1e-6 {
        return None;
    }
    let dir = [to_ghost[0] / cg, to_ghost[1] / cg];
    let cut = dir[0] * to_pocket[0] + dir[1] * to_pocket[1];
    if cut < 0.17 {
        return None;
    }
    if !clear(t, cue, ghost, &[0, ball]) || !clear(t, ob, aim, &[0, ball]) {
        return None;
    }
    let op = len(sub(aim, ob));
    let ease = cut * cut / (1.0 + 1.5 * cg + 2.0 * op);
    Some(Pot { ball, pocket: k, angle: dir[1].atan2(dir[0]), ease, dist: cg + op })
}

/// Every pot open to `who` now, easiest first.
pub fn pots(t: &Table, rules: &Rules, who: Who) -> Vec<Pot> {
    let mut out: Vec<Pot> = rules.targets(who, &t.balls).into_iter().flat_map(|b| (0..6).filter_map(move |k| pot(t, b, k))).collect();
    out.sort_by(|a, b| b.ease.total_cmp(&a.ease));
    out
}

/// A speed that carries the object ball to the pocket and a little past.
fn speed_for(p: &Pot, k: f64) -> f64 {
    ((1.2 + 1.3 * p.dist) * k).clamp(0.8, MAX_SPEED * 0.85)
}

/// Pano's plan for its turn, all at once (tests; the widget uses [`Search`] a slice at a time).
pub fn choose(t: &Table, rules: &Rules, level: Level, rng: &mut Rng) -> Plan {
    let mut s = Search::new(t, rules, level, rng.next_u64());
    loop {
        if let Some(p) = s.run(usize::MAX) {
            return p;
        }
    }
}

/// Pano choosing its shot: where to put the cue ball with it in hand (from a grid over the table,
/// at once: it's cheap), then each candidate shot tried on a copy of the table, a few each
/// [`Search::run`], then the miss its level adds.
pub struct Search {
    table: Table,
    rules: Rules,
    level: Level,
    rng: Rng,
    place: Option<V2>,
    tries: Vec<(Pot, Shot)>,
    next: usize,
    best: Option<(f64, Plan)>,
    done: Option<Plan>,
}

impl Search {
    pub fn new(t: &Table, rules: &Rules, level: Level, seed: u64) -> Search {
        let who = rules.turn;
        let mut table = t.clone();
        let mut place = None;
        if rules.in_hand {
            let mut best = (f64::MIN, [W * 0.25, H / 2.0]);
            for i in 1..16 {
                for j in 1..8 {
                    let p = [W * i as f64 / 16.0, H * j as f64 / 8.0];
                    if !table.free_spot(p) {
                        continue;
                    }
                    if let Some(b) = table.ball_mut(0) {
                        b.p = p;
                        b.on = true;
                    }
                    let score = pots(&table, rules, who).first().map_or(-1.0, |p| p.ease);
                    if score > best.0 {
                        best = (score, p);
                    }
                }
            }
            if let Some(b) = table.ball_mut(0) {
                b.p = best.1;
                b.on = true;
            }
            place = Some(best.1);
        }
        let mut s = Search { table, rules: rules.clone(), level, rng: Rng::new(seed), place, tries: Vec::new(), next: 0, best: None, done: None };
        if rules.breaking {
            // The break: full speed into the head of the rack.
            let cue = s.table.ball(0).map_or([0.0; 2], |b| b.p);
            let head = s.table.balls.iter().filter(|b| b.on && b.n != 0).min_by(|a, b| a.p[0].total_cmp(&b.p[0])).map_or([W * 0.72, H / 2.0], |b| b.p);
            let d = sub(head, cue);
            s.done = Some(Plan { place, shot: Shot { angle: d[1].atan2(d[0]), speed: MAX_SPEED * 0.95, follow: 0.1, side: 0.0 }, target: None, pocket: None });
        } else {
            let (n, speeds, spins) = level.search();
            for p in pots(&s.table, rules, who).into_iter().take(n) {
                for &k in speeds {
                    for &follow in spins {
                        s.tries.push((p, Shot { angle: p.angle, speed: speed_for(&p, k), follow, side: 0.0 }));
                    }
                }
            }
        }
        s
    }

    /// Tries up to `slice` shots on the table copy; the plan once chosen.
    pub fn run(&mut self, slice: usize) -> Option<Plan> {
        if self.done.is_none() {
            let who = self.rules.turn;
            let end = self.next.saturating_add(slice).min(self.tries.len());
            for &(p, shot) in &self.tries[self.next..end] {
                let score = if self.level == Level::Easy {
                    p.ease
                } else {
                    let mut copy = self.table.clone();
                    let mut r = self.rules.clone();
                    r.in_hand = false;
                    copy.strike(shot);
                    copy.settle(15.0);
                    match r.judge(&copy.events, &copy.balls, Some(p.pocket)) {
                        Outcome::Won { winner, .. } if winner == who => 1000.0,
                        Outcome::Won { .. } => -1000.0,
                        Outcome::Again => 10.0 + pots(&copy, &r, who).first().map_or(0.0, |q| q.ease * 20.0),
                        Outcome::Over { foul: None } => -2.0 + p.ease,
                        Outcome::Over { foul: Some(_) } => -10.0,
                    }
                };
                if self.best.as_ref().is_none_or(|b| score > b.0) {
                    self.best = Some((score, Plan { place: self.place, shot, target: Some(p.ball), pocket: Some(p.pocket) }));
                }
            }
            self.next = end;
            if self.next < self.tries.len() {
                return None;
            }
            self.done = Some(match self.best.take() {
                Some((_, plan)) => plan,
                None => safety(&self.table, &self.rules, self.place),
            });
        }
        // Then it misses by a little.
        let mut plan = self.done.take()?;
        let (sa, ss) = self.level.noise();
        plan.shot.angle += self.rng.normal() * sa;
        plan.shot.speed = (plan.shot.speed * (1.0 + self.rng.normal() * ss)).clamp(0.5, MAX_SPEED);
        Some(plan)
    }
}

/// Nothing to pot: a hit straight at the nearest ball it may hit, firm enough to reach a cushion.
fn safety(t: &Table, rules: &Rules, place: Option<V2>) -> Plan {
    let who = rules.turn;
    let cue = t.ball(0).map_or([0.0; 2], |b| b.p);
    let targets = rules.targets(who, &t.balls);
    let near = targets
        .iter()
        .filter_map(|&n| t.ball(n).map(|b| (n, b.p)))
        .filter(|&(n, p)| clear(t, cue, p, &[0, n]))
        .min_by(|a, b| len(sub(a.1, cue)).total_cmp(&len(sub(b.1, cue))))
        .or_else(|| targets.first().and_then(|&n| t.ball(n).map(|b| (n, b.p))));
    let (target, at) = near.unwrap_or((0, [W / 2.0, H / 2.0]));
    let d = sub(at, cue);
    Plan { place, shot: Shot { angle: d[1].atan2(d[0]), speed: 2.2, follow: 0.0, side: 0.0 }, target: (target != 0).then_some(target), pocket: None }
}

#[cfg(test)]
mod tests {
    use super::super::physics::Ball;
    use super::super::rules::Group;
    use super::*;

    /// A spread of simple positions: the cue ball and one of Pano's balls somewhere open.
    fn positions(seed: u64) -> Vec<Table> {
        let mut rng = Rng::new(seed);
        (0..24)
            .map(|_| {
                let c = [0.2 + rng.unit() * (W - 0.4), 0.15 + rng.unit() * (H - 0.3)];
                let mut o;
                loop {
                    o = [0.2 + rng.unit() * (W - 0.4), 0.15 + rng.unit() * (H - 0.3)];
                    if len(sub(o, c)) > 0.25 {
                        break;
                    }
                }
                Table::new(vec![Ball::new(0, c), Ball::new(9, o), Ball::new(8, [W - 0.1, H - 0.1]), Ball::new(1, [0.1, H - 0.1])])
            })
            .collect()
    }

    fn rules() -> Rules {
        let mut r = Rules::new(1);
        r.breaking = false;
        r.groups = Some([Group::Solids, Group::Stripes]);
        r
    }

    fn pot_rate(level: Level) -> f64 {
        let mut rng = Rng::new(3);
        let (mut potted, mut tries) = (0, 0);
        for t in positions(8) {
            if pots(&t, &rules(), 1).is_empty() {
                continue;
            }
            tries += 1;
            let plan = choose(&t, &rules(), level, &mut rng);
            let mut copy = t.clone();
            copy.strike(plan.shot);
            copy.settle(15.0);
            if copy.events.iter().any(|e| matches!(e, super::super::physics::Event::Pocket(9, _))) {
                potted += 1;
            }
        }
        assert!(tries >= 10, "{tries}");
        potted as f64 / tries as f64
    }

    #[test]
    fn harder_levels_pot_more() {
        let (easy, medium, hard) = (pot_rate(Level::Easy), pot_rate(Level::Medium), pot_rate(Level::Hard));
        assert!(hard >= 0.75, "hard pots {hard}");
        assert!(hard >= medium && medium >= easy, "easy {easy}, medium {medium}, hard {hard}");
        assert!(easy < hard, "easy {easy} misses more than hard {hard}");
    }

    #[test]
    fn its_plans_are_repeatable_and_hit_its_own_balls() {
        let t = &positions(9)[0];
        let a = choose(t, &rules(), Level::Medium, &mut Rng::new(1));
        let b = choose(t, &rules(), Level::Medium, &mut Rng::new(1));
        assert_eq!(a, b);
        if let Some(n) = a.target {
            assert_eq!(n, 9, "Pano is on stripes");
        }
    }

    #[test]
    fn with_ball_in_hand_it_places_the_cue_ball_on_free_cloth() {
        let mut r = rules();
        r.in_hand = true;
        let t = &positions(10)[0];
        let plan = choose(t, &r, Level::Hard, &mut Rng::new(2));
        let p = plan.place.expect("placed");
        assert!(t.free_spot(p));
    }

    #[test]
    fn it_breaks_hard() {
        let t = Table::new(super::super::rules::rack(&mut Rng::new(1)));
        let plan = choose(&t, &Rules::new(1), Level::Hard, &mut Rng::new(1));
        assert!(plan.shot.speed > MAX_SPEED * 0.8);
    }
}
