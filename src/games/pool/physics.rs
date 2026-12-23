//! Pool's physics, Projord's own: balls sliding and rolling on cloth, spin (follow, draw and
//! side), ball-to-ball and cushion collisions, and pockets with jaws.
//!
//! Units are metres and seconds. The table's playing area runs from (0, 0) to (W, H), x along
//! the long side, y down the screen. Time moves in fixed steps ([`DT`]) whatever the frame rate,
//! so the same shot from the same position always ends the same way (tested), and Pano's shot
//! search sees exactly what will happen.

/// A ball's radius (57.15 mm balls).
pub const R: f64 = 0.028575;
/// The playing area: a small bar-box table, so the balls read well in the bubble.
pub const W: f64 = 1.6;
pub const H: f64 = 0.8;
/// One physics step.
pub const DT: f64 = 1.0 / 480.0;
/// Cloth: sliding friction, rolling resistance (as deceleration factors of g), and how fast side
/// spin wears off.
const G: f64 = 9.81;
const MU_SLIDE: f64 = 0.2;
const MU_ROLL: f64 = 0.016;
const SPIN_DECAY: f64 = 1.4;
/// How much speed a collision keeps along its line: ball on ball, ball on cushion.
const E_BALL: f64 = 0.95;
const E_RAIL: f64 = 0.78;
/// Below this a ball has stopped.
const STOP: f64 = 0.004;
/// The fastest a cue can send the cue ball.
pub const MAX_SPEED: f64 = 6.0;

pub type V2 = [f64; 2];

#[inline]
fn sub(a: V2, b: V2) -> V2 {
    [a[0] - b[0], a[1] - b[1]]
}
#[inline]
fn dot(a: V2, b: V2) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}
#[inline]
fn len(a: V2) -> f64 {
    a[0].hypot(a[1])
}

#[derive(Clone, Debug, PartialEq)]
pub struct Ball {
    /// 0 is the cue ball, 1 to 15 the numbered balls.
    pub n: u8,
    pub p: V2,
    pub v: V2,
    /// The speed its spin would roll it at (spin times radius): equal to `v` once it rolls; a
    /// difference is sliding, which friction turns into rolling (follow, draw, stun).
    pub u: V2,
    /// Side spin, as the speed of its edge (m/s): bends a cushion's rebound.
    pub side: f64,
    /// Still on the table.
    pub on: bool,
    /// Which way it's turned, for drawing its number and stripe (rows of a rotation).
    pub rot: [[f64; 3]; 3],
}

impl Ball {
    pub fn new(n: u8, p: V2) -> Ball {
        Ball { n, p, v: [0.0; 2], u: [0.0; 2], side: 0.0, on: true, rot: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] }
    }
    pub fn moving(&self) -> bool {
        self.on && (len(self.v) > 0.0 || len(self.u) > 0.0 || self.side != 0.0)
    }
}

/// A pocket: the point it swallows balls at, and how close a ball's centre must come.
#[derive(Clone, Copy, Debug)]
pub struct Pocket {
    pub c: V2,
    pub r: f64,
    pub corner: bool,
}

/// The six pockets, in this order: top left, top middle, top right, bottom left, bottom middle,
/// bottom right.
pub fn pockets() -> [Pocket; 6] {
    let (cr, sr) = (0.062, 0.052);
    let o = 0.022;
    [
        Pocket { c: [-o, -o], r: cr, corner: true },
        Pocket { c: [W / 2.0, -0.045], r: sr, corner: false },
        Pocket { c: [W + o, -o], r: cr, corner: true },
        Pocket { c: [-o, H + o], r: cr, corner: true },
        Pocket { c: [W / 2.0, H + 0.045], r: sr, corner: false },
        Pocket { c: [W + o, H + o], r: cr, corner: true },
    ]
}

/// Where a corner pocket's mouth starts along each rail, and a side pocket's half-width.
pub const CORNER_MOUTH: f64 = 0.088;
pub const SIDE_MOUTH: f64 = 0.062;

/// The cushions as segments (the line a ball's surface meets), with the jaws angling into each
/// pocket.
pub fn cushions() -> Vec<[V2; 2]> {
    let (m, s) = (CORNER_MOUTH, SIDE_MOUTH);
    let j = 0.06;
    let mut out = Vec::new();
    for (y, out_y) in [(0.0, -1.0), (H, 1.0)] {
        // Two long rails each side of the middle pocket.
        out.push([[m, y], [W / 2.0 - s, y]]);
        out.push([[W / 2.0 + s, y], [W - m, y]]);
        // Jaws: corner ones at 45 degrees, side ones nearly straight back.
        out.push([[m, y], [m - j, y + out_y * j]]);
        out.push([[W - m, y], [W - m + j, y + out_y * j]]);
        out.push([[W / 2.0 - s, y], [W / 2.0 - s + 0.012, y + out_y * j]]);
        out.push([[W / 2.0 + s, y], [W / 2.0 + s - 0.012, y + out_y * j]]);
    }
    for (x, out_x) in [(0.0, -1.0), (W, 1.0)] {
        out.push([[x, m], [x, H - m]]);
        out.push([[x, m], [x + out_x * j, m - j]]);
        out.push([[x, H - m], [x + out_x * j, H - m + j]]);
    }
    out
}

/// What happened during a shot, in order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    /// Two balls touched (by number).
    Hit(u8, u8),
    /// A ball hit a cushion.
    Rail(u8),
    /// A ball went into a pocket (pocket index).
    Pocket(u8, usize),
}

#[derive(Clone, Debug)]
pub struct Table {
    pub balls: Vec<Ball>,
    pub events: Vec<Event>,
    /// How hard each event in `events` struck, in metres a second (the closing speed; a pocket's
    /// is the ball's speed as it dropped): for the game's sounds.
    pub impact: Vec<f64>,
    cushions: Vec<[V2; 2]>,
    pockets: [Pocket; 6],
}

/// A shot: the direction, the cue ball's speed, and where the tip meets the ball: `follow` from
/// -1 (draw, low) to 1 (follow, high), `side` from -1 (left) to 1 (right).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shot {
    pub angle: f64,
    pub speed: f64,
    pub follow: f64,
    pub side: f64,
}

impl Table {
    pub fn new(balls: Vec<Ball>) -> Table {
        Table { balls, events: Vec::new(), impact: Vec::new(), cushions: cushions(), pockets: pockets() }
    }

    pub fn ball(&self, n: u8) -> Option<&Ball> {
        self.balls.iter().find(|b| b.n == n && b.on)
    }

    pub fn ball_mut(&mut self, n: u8) -> Option<&mut Ball> {
        self.balls.iter_mut().find(|b| b.n == n)
    }

    pub fn moving(&self) -> bool {
        self.balls.iter().any(Ball::moving)
    }

    /// Strikes the cue ball.
    pub fn strike(&mut self, shot: Shot) {
        self.events.clear();
        self.impact.clear();
        let Some(b) = self.ball_mut(0) else { return };
        let speed = shot.speed.clamp(0.0, MAX_SPEED);
        let (s, c) = shot.angle.sin_cos();
        b.v = [c * speed, s * speed];
        // A tip half a radius above or below the centre: spin = 5 v h / 2R^2 (a solid ball).
        let h = shot.follow.clamp(-1.0, 1.0) * 0.5;
        let k = 2.5 * h;
        b.u = [c * speed * k, s * speed * k];
        b.side = shot.side.clamp(-1.0, 1.0) * 0.5 * 2.5 * speed * 0.5;
    }

    /// Runs one fixed step.
    pub fn step(&mut self) {
        let dt = DT;
        for b in self.balls.iter_mut().filter(|b| b.on) {
            // Cloth: sliding turns into rolling; rolling slows.
            let slip = sub(b.v, b.u);
            let sl = len(slip);
            if sl > 1e-6 {
                let dv = MU_SLIDE * G * dt;
                // Sliding friction acts against the slip on the ball (v) and speeds the spin the
                // other way (u, 5/2 as much for a solid ball) until they meet.
                let total = dv * 3.5;
                if total >= sl {
                    // They meet this step: the rolling speed (5/7 of v, 2/7 of u).
                    let roll = [b.v[0] * 5.0 / 7.0 + b.u[0] * 2.0 / 7.0, b.v[1] * 5.0 / 7.0 + b.u[1] * 2.0 / 7.0];
                    b.v = roll;
                    b.u = roll;
                } else {
                    let d = [slip[0] / sl, slip[1] / sl];
                    b.v = [b.v[0] - d[0] * dv, b.v[1] - d[1] * dv];
                    b.u = [b.u[0] + d[0] * dv * 2.5, b.u[1] + d[1] * dv * 2.5];
                }
            } else {
                let sp = len(b.v);
                if sp > 0.0 {
                    let ns = (sp - MU_ROLL * G * dt).max(0.0);
                    b.v = [b.v[0] / sp * ns, b.v[1] / sp * ns];
                    b.u = b.v;
                }
            }
            b.side *= (-SPIN_DECAY * dt).exp();
            if b.side.abs() < 0.01 {
                b.side = 0.0;
            }
            if len(b.v) < STOP && len(b.u) < STOP {
                b.v = [0.0; 2];
                b.u = [0.0; 2];
            }
            b.p = [b.p[0] + b.v[0] * dt, b.p[1] + b.v[1] * dt];
            turn(&mut b.rot, b.u, b.side, dt);
        }
        // Balls on balls.
        let n = self.balls.len();
        for i in 0..n {
            for j in i + 1..n {
                let (a, b) = (&self.balls[i], &self.balls[j]);
                if !a.on || !b.on {
                    continue;
                }
                let d = sub(b.p, a.p);
                let dist = len(d);
                if dist >= 2.0 * R || dist < 1e-9 {
                    continue;
                }
                let (ni, nj) = (a.n, b.n);
                // Back to the moment they touched within this step, so the line of centres (and
                // the angle the object ball leaves at) is exact whatever the step.
                let w = sub(b.v, a.v);
                let ww = dot(w, w);
                let dw = dot(d, w);
                let tau = if ww > 1e-12 && dw < 0.0 { ((-dw + (dw * dw - ww * (dist * dist - 4.0 * R * R)).max(0.0).sqrt()) / ww).min(dt) } else { 0.0 };
                let (left, right) = self.balls.split_at_mut(j);
                let (a, b) = (&mut left[i], &mut right[0]);
                a.p = [a.p[0] - a.v[0] * tau, a.p[1] - a.v[1] * tau];
                b.p = [b.p[0] - b.v[0] * tau, b.p[1] - b.v[1] * tau];
                let d = sub(b.p, a.p);
                let dist = len(d).max(1e-9);
                let nrm = [d[0] / dist, d[1] / dist];
                let push = ((2.0 * R - dist) / 2.0).max(0.0);
                a.p = [a.p[0] - nrm[0] * push, a.p[1] - nrm[1] * push];
                b.p = [b.p[0] + nrm[0] * push, b.p[1] + nrm[1] * push];
                let closing = dot(sub(a.v, b.v), nrm);
                if closing > 0.0 {
                    // Equal masses: the speed along the line of centres passes across.
                    let jimp = closing * (1.0 + E_BALL) / 2.0;
                    a.v = [a.v[0] - nrm[0] * jimp, a.v[1] - nrm[1] * jimp];
                    b.v = [b.v[0] + nrm[0] * jimp, b.v[1] + nrm[1] * jimp];
                    self.events.push(Event::Hit(ni, nj));
                    self.impact.push(closing);
                }
                // The rest of the step, at the new speeds.
                a.p = [a.p[0] + a.v[0] * tau, a.p[1] + a.v[1] * tau];
                b.p = [b.p[0] + b.v[0] * tau, b.p[1] + b.v[1] * tau];
            }
        }
        // Cushions and jaws.
        for b in self.balls.iter_mut().filter(|b| b.on) {
            for seg in &self.cushions {
                let (a, e) = (seg[0], seg[1]);
                let ab = sub(e, a);
                let t = (dot(sub(b.p, a), ab) / dot(ab, ab)).clamp(0.0, 1.0);
                let q = [a[0] + ab[0] * t, a[1] + ab[1] * t];
                let d = sub(b.p, q);
                let dist = len(d);
                if dist >= R || dist < 1e-9 {
                    continue;
                }
                let nrm = [d[0] / dist, d[1] / dist];
                b.p = [q[0] + nrm[0] * R, q[1] + nrm[1] * R];
                let vn = dot(b.v, nrm);
                if vn < 0.0 {
                    let tan = [-nrm[1], nrm[0]];
                    let vt = dot(b.v, tan);
                    // Side spin bends the rebound along the cushion, and is mostly used up.
                    let vt2 = vt + b.side * 0.45;
                    let vn2 = -vn * E_RAIL;
                    b.v = [nrm[0] * vn2 + tan[0] * vt2, nrm[1] * vn2 + tan[1] * vt2];
                    b.side *= 0.4;
                    // The cushion meets the ball above its middle: most of its roll is lost.
                    let un = dot(b.u, nrm);
                    let ut = dot(b.u, tan);
                    let un2 = -un * 0.3;
                    b.u = [nrm[0] * un2 + tan[0] * ut * 0.8, nrm[1] * un2 + tan[1] * ut * 0.8];
                    self.events.push(Event::Rail(b.n));
                    self.impact.push(-vn);
                }
            }
            // Pockets.
            for (k, p) in self.pockets.iter().enumerate() {
                if len(sub(b.p, p.c)) < p.r {
                    self.impact.push(len(b.v));
                    b.on = false;
                    b.v = [0.0; 2];
                    b.u = [0.0; 2];
                    b.side = 0.0;
                    self.events.push(Event::Pocket(b.n, k));
                    break;
                }
            }
            // A ball that somehow left the table (a hard jaw at speed) drops into the nearest
            // pocket rather than escaping.
            if b.on && (b.p[0] < -0.08 || b.p[0] > W + 0.08 || b.p[1] < -0.08 || b.p[1] > H + 0.08) {
                let k = (0..6).min_by(|&x, &y| len(sub(b.p, self.pockets[x].c)).total_cmp(&len(sub(b.p, self.pockets[y].c)))).unwrap();
                self.impact.push(len(b.v));
                b.on = false;
                b.v = [0.0; 2];
                b.u = [0.0; 2];
                self.events.push(Event::Pocket(b.n, k));
            }
        }
    }

    /// Runs the shot to its end (at most `max_secs`), for Pano's search and the tests.
    pub fn settle(&mut self, max_secs: f64) {
        let steps = (max_secs / DT) as usize;
        for _ in 0..steps {
            if !self.moving() {
                break;
            }
            self.step();
        }
        // Whatever is still crawling stops.
        for b in &mut self.balls {
            b.v = [0.0; 2];
            b.u = [0.0; 2];
            b.side = 0.0;
        }
    }

    /// Whether the cue ball could be placed at `p`: on the cloth and touching no ball.
    pub fn free_spot(&self, p: V2) -> bool {
        p[0] >= R && p[0] <= W - R && p[1] >= R && p[1] <= H - R && self.balls.iter().filter(|b| b.on && b.n != 0).all(|b| len(sub(b.p, p)) >= 2.0 * R + 1e-4)
    }

    /// The first ball a ball sent from `from` along `dir` (a unit vector) would touch, and how far
    /// it travels to touch it. Ignores `skip`.
    pub fn first_on_line(&self, from: V2, dir: V2, skip: &[u8]) -> Option<(u8, f64)> {
        let mut best: Option<(u8, f64)> = None;
        for b in self.balls.iter().filter(|b| b.on && !skip.contains(&b.n)) {
            let to = sub(b.p, from);
            let along = dot(to, dir);
            if along <= 0.0 {
                continue;
            }
            let off2 = dot(to, to) - along * along;
            let reach = 4.0 * R * R;
            if off2 >= reach {
                continue;
            }
            let t = along - (reach - off2).sqrt();
            if t >= 0.0 && best.is_none_or(|x| t < x.1) {
                best = Some((b.n, t));
            }
        }
        best
    }
}

/// Turns a ball's orientation by its roll (`u`) and side spin over `dt`: the angle is the distance
/// rolled over the radius, about the axis across its path.
fn turn(rot: &mut [[f64; 3]; 3], u: V2, side: f64, dt: f64) {
    let w = [-u[1] / R, u[0] / R, side / R];
    let a = (w[0] * w[0] + w[1] * w[1] + w[2] * w[2]).sqrt() * dt;
    if a < 1e-9 {
        return;
    }
    let k = [w[0] * dt / a, w[1] * dt / a, w[2] * dt / a];
    let (s, c) = a.sin_cos();
    // Rodrigues: rotate each row (a point on the ball in table space) about k.
    for r in rot.iter_mut() {
        let v = *r;
        let kv = k[0] * v[0] + k[1] * v[1] + k[2] * v[2];
        let cr = [k[1] * v[2] - k[2] * v[1], k[2] * v[0] - k[0] * v[2], k[0] * v[1] - k[1] * v[0]];
        for i in 0..3 {
            r[i] = v[i] * c + cr[i] * s + k[i] * kv * (1.0 - c);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shot(angle: f64, speed: f64) -> Shot {
        Shot { angle, speed, follow: 0.0, side: 0.0 }
    }

    #[test]
    fn the_same_shot_ends_the_same_way() {
        let rack = crate::games::pool::rules::rack(&mut crate::games::rng::Rng::new(4));
        let run = || {
            let mut t = Table::new(rack.clone());
            t.strike(Shot { angle: 0.02, speed: 5.5, follow: 0.3, side: -0.2 });
            t.settle(30.0);
            (t.balls.iter().map(|b| (b.n, b.p, b.on)).collect::<Vec<_>>(), t.events.clone())
        };
        let (a, b) = (run(), run());
        assert_eq!(a, b, "bit for bit");
        // And frame by frame, as the widget runs it, ends the same as all at once.
        let mut t = Table::new(rack.clone());
        t.strike(Shot { angle: 0.02, speed: 5.5, follow: 0.3, side: -0.2 });
        let mut steps = 0;
        while t.moving() && steps < (30.0 / DT) as usize {
            t.step();
            steps += 1;
        }
        t.settle(0.0);
        assert_eq!(t.balls.iter().map(|b| (b.n, b.p, b.on)).collect::<Vec<_>>(), a.0);
    }

    #[test]
    fn a_rolling_ball_slows_and_stops() {
        let mut t = Table::new(vec![Ball::new(0, [0.3, 0.4])]);
        t.strike(shot(0.0, 1.0));
        let mut secs = 0.0;
        while t.moving() {
            t.step();
            secs += DT;
            assert!(secs < 20.0);
        }
        let x = t.balls[0].p[0];
        assert!(x > 0.6 && x < W - R, "stopped at {x}");
        assert!(secs > 2.0, "{secs}");
    }

    #[test]
    fn a_straight_hit_passes_the_speed_on() {
        // Stun (no spin): the cue ball stops near where it hit; the object ball goes on.
        let mut t = Table::new(vec![Ball::new(0, [0.3, 0.4]), Ball::new(1, [0.6, 0.4])]);
        t.strike(shot(0.0, 2.0));
        // Still mostly sliding when it hits: almost all its speed passes on.
        for _ in 0..(0.6 / DT) as usize {
            t.step();
        }
        let (c, o) = (t.ball(0).unwrap().p, t.ball(1).unwrap().p);
        assert!(o[0] > 1.2, "object ball went on: {o:?}");
        assert!(c[0] < 0.75, "cue ball stopped soon after: {c:?}");
        assert!(t.events.contains(&Event::Hit(0, 1)));
        // Follow carries the cue ball on; draw brings it back.
        for (follow, want_more) in [(1.0, true), (-1.0, false)] {
            let mut t = Table::new(vec![Ball::new(0, [0.3, 0.4]), Ball::new(1, [0.5, 0.4])]);
            t.strike(Shot { angle: 0.0, speed: 2.0, follow, side: 0.0 });
            for _ in 0..(1.0 / DT) as usize {
                t.step();
            }
            let x = t.balls[0].p[0];
            if want_more {
                assert!(x > 0.6, "follow: {x}");
            } else {
                assert!(x < 0.42, "draw: {x}");
            }
        }
    }

    #[test]
    fn cushions_bounce_and_side_spin_bends_the_rebound() {
        let mut t = Table::new(vec![Ball::new(0, [0.4, 0.4])]);
        t.strike(shot(-std::f64::consts::FRAC_PI_2, 2.0));
        for _ in 0..200 {
            t.step();
        }
        assert!(t.balls[0].v[1] > 0.0, "came back off the top cushion");
        assert!(t.events.contains(&Event::Rail(0)));
        let run = |side: f64| {
            let mut t = Table::new(vec![Ball::new(0, [0.4, 0.4])]);
            t.strike(Shot { angle: -std::f64::consts::FRAC_PI_2, speed: 2.0, follow: 0.0, side });
            t.settle(20.0);
            t.balls[0].p[0]
        };
        let (left, none, right) = (run(-1.0), run(0.0), run(1.0));
        assert!((none - 0.4).abs() < 1e-6);
        assert!(left != none && right != none && (left - 0.4).signum() != (right - 0.4).signum(), "{left} {right}");
    }

    #[test]
    fn pockets_take_balls_and_jaws_turn_them_away() {
        // Straight into each corner and side.
        let cases = [([0.3, 0.3], 0usize), ([W / 2.0, 0.3], 1), ([W - 0.3, H - 0.3], 5), ([W / 2.0, H - 0.3], 4)];
        for (from, want) in cases {
            let p = pockets()[want].c;
            let mut t = Table::new(vec![Ball::new(0, from)]);
            t.strike(shot((p[1] - from[1]).atan2(p[0] - from[0]), 2.5));
            t.settle(20.0);
            assert!(t.events.contains(&Event::Pocket(0, want)), "{from:?} into {want}: {:?}", t.events);
        }
        // Along the top cushion into the corner.
        let mut t = Table::new(vec![Ball::new(0, [0.5, R + 0.002])]);
        t.strike(shot(std::f64::consts::PI, 2.0));
        t.settle(20.0);
        assert!(t.events.contains(&Event::Pocket(0, 0)), "{:?}", t.events);
        // Too steep into the side pocket: the jaw turns it away.
        let mut t = Table::new(vec![Ball::new(0, [W / 2.0 - 0.45, 0.25])]);
        t.strike(shot(-0.45, 2.0));
        t.settle(20.0);
        assert!(!t.events.iter().any(|e| matches!(e, Event::Pocket(0, 1))), "{:?}", t.events);
    }

    #[test]
    fn rolling_turns_the_ball() {
        let mut t = Table::new(vec![Ball::new(0, [0.3, 0.4])]);
        t.strike(Shot { angle: 0.0, speed: 1.0, follow: 0.4, side: 0.0 });
        for _ in 0..200 {
            t.step();
        }
        let r = t.balls[0].rot;
        assert!((r[0][0] - 1.0).abs() > 0.01, "{r:?}");
        let n = (r[0][0] * r[0][0] + r[0][1] * r[0][1] + r[0][2] * r[0][2]).sqrt();
        assert!((n - 1.0).abs() < 1e-6, "stays a rotation");
    }
}
