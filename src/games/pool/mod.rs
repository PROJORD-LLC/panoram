//! Eight-ball pool against Pano, as a widget. You aim by dragging on the table, pull the cue back
//! from the cue ball and let go to shoot; the spin chooser is on the left rail. Every shot works
//! by voice too. Pano's turns are code (ai.rs), shown as it lines up, draws the cue back and
//! strikes.

pub mod ai;
pub mod draw;
pub mod physics;
pub mod rules;
pub mod voice;

use super::canvas::Canvas;
use super::rng::Rng;
use super::{palette, Ev, Game, Said, Sound};
use ai::{Level, Plan};
use physics::{pockets, Event, Shot, Table, MAX_SPEED, R};
use rules::{Foul, Outcome, Rules, WinWhy};

/// How long Pano lines up, draws back and strikes; the shortest it seems to think.
const AIM_FOR: f32 = 0.9;
const PLACE_FOR: f32 = 0.5;
const PULL_FOR: f32 = 0.45;
const STRIKE_FOR: f32 = 0.09;
const THINK_MIN: f32 = 0.5;
/// Shots Pano tries on its table copy each frame (each a few milliseconds at most).
const SEARCH_SLICE: usize = 2;
/// How far the cue draws back at full power (ball radii).
const MAX_PULL: f32 = 9.0;
/// A ball sinking into its pocket.
const SINK_FOR: f32 = 0.25;

/// The sounds in pool's pack (`<id>.wav`).
pub const SOUNDS: &[&str] = &["cue", "clack", "cushion", "pocket", "win", "lose"];
/// The most knocks one frame asks for (a break makes dozens at once); the loudest are kept.
const KNOCKS_A_FRAME: usize = 4;
/// Softer than this (metres a second) makes no sound.
const QUIETEST: f64 = 0.06;
/// A knock at this speed plays at full gain.
const LOUDEST: f64 = 4.0;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Hold {
    /// Aiming: the cue points where the pointer is.
    Aim,
    /// Drawing the cue back from the cue ball.
    Pull,
    /// Moving the cue ball (in hand).
    Place,
    Spin,
}

/// A chosen shot being lined up and played by animation: Pano's, or one asked for by voice.
#[derive(Clone, Debug)]
struct Scripted {
    plan: Plan,
    start: f32,
    from_angle: f32,
    from_place: Option<[f64; 2]>,
}

enum Phase {
    /// Someone's turn, the balls still.
    Ready,
    /// Pano choosing its shot, a slice each frame.
    Thinking { since: f32, search: Box<ai::Search> },
    Playing(Scripted),
    Rolling,
    Over,
}

pub struct Pool {
    table: Table,
    rules: Rules,
    level: Level,
    rng: Rng,
    breaker: usize,
    phase: Phase,
    acc: f32,
    t: f32,
    angle: f32,
    power: f32,
    follow: f32,
    side: f32,
    /// The pocket called for the 8 by a click or by voice (else the one the aim points at).
    called: Option<usize>,
    hold: Option<Hold>,
    /// Balls going down: (ball, pocket, when).
    sinking: Vec<(physics::Ball, usize, f32)>,
    lines: Vec<String>,
    sounds: Vec<Sound>,
    told_eight: bool,
    reduce: bool,
    /// What the shot being played called for the 8.
    shot_call: Option<usize>,
    // Drawing.
    geo: draw::Geo,
    scale: f32,
    base: Canvas,
    frame: Canvas,
    nums: Option<draw::Numbers>,
}

impl Pool {
    /// A new game from the host's `seed`; the person breaks.
    pub fn new(seed: u64, level: Level) -> Pool {
        let mut rng = Rng::new(seed);
        let table = Table::new(rules::rack(&mut rng));
        let mut p = Pool {
            table,
            rules: Rules::new(0),
            level,
            rng,
            breaker: 0,
            phase: Phase::Ready,
            acc: 0.0,
            t: 0.0,
            angle: 0.0,
            power: 0.0,
            follow: 0.0,
            side: 0.0,
            called: None,
            hold: None,
            sinking: Vec::new(),
            lines: Vec::new(),
            sounds: Vec::new(),
            told_eight: false,
            reduce: false,
            shot_call: None,
            geo: draw::Geo::new(560.0),
            scale: 0.0,
            base: Canvas::default(),
            frame: Canvas::default(),
            nums: None,
        };
        p.lines.push(format!("Let's play pool, on {}. You break.", level.word()));
        p
    }

    pub fn rules(&self) -> &Rules {
        &self.rules
    }
    pub fn table(&self) -> &Table {
        &self.table
    }
    pub fn level(&self) -> Level {
        self.level
    }
    pub fn set_level(&mut self, l: Level) {
        self.level = l;
    }

    /// The cue ball's middle in logical pixels (pictures and tests).
    pub fn cue_px(&self) -> (f32, f32) {
        self.cue_xy().unwrap_or((0.0, 0.0))
    }
    /// The person's shot, the balls still.
    pub fn my_shot(&self) -> bool {
        self.mine()
    }
    /// The phase and its timing, for checking pictures.
    pub fn debug_phase(&self) -> String {
        match &self.phase {
            Phase::Playing(s) => format!("playing from {:.2} at {:.2}, angle {:.2} power {:.2}", s.start, self.t, self.angle, self.power),
            Phase::Rolling => "rolling".into(),
            Phase::Thinking { .. } => "thinking".into(),
            Phase::Ready => "ready".into(),
            Phase::Over => "over".into(),
        }
    }
    /// Pano is lining up or drawing back its shot.
    pub fn pano_lining_up(&self) -> bool {
        self.rules.turn == 1 && matches!(self.phase, Phase::Playing(_))
    }

    fn new_game(&mut self) {
        // Whoever didn't break last time breaks.
        self.breaker = 1 - self.breaker;
        self.table = Table::new(rules::rack(&mut self.rng));
        self.rules = Rules::new(self.breaker);
        self.told_eight = false;
        self.sinking.clear();
        self.angle = 0.0;
        self.called = None;
        self.phase = Phase::Ready;
        self.lines.push(if self.breaker == 0 { "New rack. You break.".into() } else { "New rack. I'll break.".into() });
    }

    fn cue_xy(&self) -> Option<(f32, f32)> {
        self.table.ball(0).map(|b| self.geo.to_px(b.p))
    }

    /// The shot as aimed now.
    fn shot(&self) -> Shot {
        Shot { angle: self.angle as f64, speed: speed_of(self.power as f64), follow: self.follow as f64, side: self.side as f64 }
    }

    /// The person's shot, the balls still.
    fn mine(&self) -> bool {
        self.rules.turn == 0 && matches!(self.phase, Phase::Ready) && self.rules.winner.is_none()
    }

    /// The pocket the aim sends the 8 to, when the 8 is the first ball the aim meets.
    fn aimed_pocket(&self) -> Option<usize> {
        let cue = self.table.ball(0)?.p;
        let dir = [(self.angle as f64).cos(), (self.angle as f64).sin()];
        let (n, t) = self.table.first_on_line(cue, dir, &[0])?;
        if n != 8 {
            return None;
        }
        let ghost = [cue[0] + dir[0] * t, cue[1] + dir[1] * t];
        let o = self.table.ball(8)?.p;
        let go = [o[0] - ghost[0], o[1] - ghost[1]];
        let score = |k: usize| {
            let p = ai::pocket_aim(k);
            let d = [p[0] - o[0], p[1] - o[1]];
            (d[0] * go[0] + d[1] * go[1]) / d[0].hypot(d[1]).max(1e-9)
        };
        (0..6).max_by(|&a, &b| score(a).total_cmp(&score(b)))
    }

    fn strike(&mut self, shot: Shot, call: Option<usize>) {
        self.shot_call = call;
        self.rules.in_hand = false;
        self.table.strike(shot);
        // The tip on the cue ball: louder the harder the shot, never silent.
        self.sounds.push(Sound { id: "cue", gain: (shot.speed / MAX_SPEED).sqrt().clamp(0.2, 1.0) as f32 });
        self.phase = Phase::Rolling;
        self.acc = 0.0;
        self.power = 0.0;
    }

    /// The sounds of the knocks since event `from`: the loudest few, louder for harder knocks.
    fn knocks(&mut self, from: usize) {
        let mut new: Vec<Sound> = self.table.events[from..]
            .iter()
            .zip(&self.table.impact[from..])
            .filter(|(_, v)| **v >= QUIETEST)
            .map(|(e, v)| {
                let id = match e {
                    Event::Hit(..) => "clack",
                    Event::Rail(_) => "cushion",
                    Event::Pocket(..) => "pocket",
                };
                // Pockets swallow most of a ball's speed: a drop is never near silent.
                let gain = (v / LOUDEST).sqrt().min(1.0) as f32;
                Sound { id, gain: if id == "pocket" { gain.max(0.5) } else { gain } }
            })
            .collect();
        new.sort_by(|a, b| b.gain.total_cmp(&a.gain));
        new.truncate(KNOCKS_A_FRAME);
        self.sounds.extend(new);
    }

    /// The shot's over: judge it, say what happened, and start the next turn.
    fn settle(&mut self) {
        let shooter = self.rules.turn;
        let events = self.table.events.clone();
        let was_break = self.rules.breaking;
        let groups_before = self.rules.groups;
        let out = self.rules.judge(&events, &self.table.balls, self.shot_call);
        if was_break && events.iter().any(|e| matches!(e, Event::Pocket(8, _))) {
            Rules::respot(&mut self.table.balls);
        }
        // A cue ball gone down comes back for whoever has it in hand.
        if events.iter().any(|e| matches!(e, Event::Pocket(0, _))) {
            let spot = self.free_spot_near(rules::HEAD);
            if let Some(b) = self.table.ball_mut(0) {
                *b = physics::Ball::new(0, spot);
            }
        }
        self.called = None;
        self.shot_call = None;
        let mut say: Vec<String> = Vec::new();
        if groups_before.is_none() {
            if let Some(g) = self.rules.group(0) {
                say.push(format!("You're on {}.", g.word()));
            }
        }
        self.phase = Phase::Ready;
        match out {
            Outcome::Won { winner, why } => {
                self.phase = Phase::Over;
                self.sounds.push(Sound { id: if winner == 0 { "win" } else { "lose" }, gain: 1.0 });
                say.push(
                    match (winner, why) {
                        (0, WinWhy::Eight) => "You win! Good game.",
                        (0, WinWhy::TheyLostTheEight) => "I lost the 8, so you win. Good game.",
                        (_, WinWhy::Eight) => "I win. Good game.",
                        _ => "The 8 went down too soon, so I win. Good game.",
                    }
                    .into(),
                );
            }
            Outcome::Again => {}
            Outcome::Over { foul } => {
                if let Some(f) = foul {
                    let what = match f {
                        Foul::Scratch => "scratched",
                        Foul::NoHit => "missed every ball",
                        Foul::WrongBall => "hit the wrong ball first",
                        Foul::NoRail => "didn't reach a cushion",
                    };
                    say.push(if shooter == 0 { format!("You {what}. Ball in hand for me.") } else { format!("I {what}. Ball in hand.") });
                } else if self.rules.turn == 0 {
                    say.push("Your turn.".into());
                }
            }
        }
        if matches!(self.phase, Phase::Ready) && self.rules.turn == 0 && !self.told_eight && self.rules.on_eight(0, &self.table.balls) {
            self.told_eight = true;
            say.push("You're on the 8. Call your pocket.".into());
        }
        if !say.is_empty() {
            self.lines.push(say.join(" "));
        }
        if matches!(self.phase, Phase::Ready) && self.rules.turn == 0 {
            // Aim from wherever the cue ball is toward the nearest ball you may hit.
            let c = self.table.ball(0).map(|b| b.p);
            let t = self.rules.targets(0, &self.table.balls).iter().filter_map(|&n| self.table.ball(n)).map(|b| b.p).min_by(|a, b| {
                let d = |p: &[f64; 2]| c.map_or(0.0, |c| (p[0] - c[0]).hypot(p[1] - c[1]));
                d(a).total_cmp(&d(b))
            });
            if let (Some(c), Some(t)) = (c, t) {
                self.angle = ((t[1] - c[1]) as f32).atan2((t[0] - c[0]) as f32);
            }
        }
    }

    fn free_spot_near(&self, p: [f64; 2]) -> [f64; 2] {
        let mut q = p;
        for i in 0..400 {
            if self.table.free_spot(q) {
                return q;
            }
            let a = i as f64 * 2.4;
            let r = R * (1.0 + i as f64 * 0.15);
            q = [p[0] + a.cos() * r, p[1] + a.sin() * r];
        }
        p
    }

    fn play_scripted(&mut self, plan: Plan) {
        let from_place = plan.place.and(self.table.ball(0).map(|b| b.p));
        self.phase = Phase::Playing(Scripted { plan, start: self.t, from_angle: self.angle, from_place });
    }

    /// The shot someone asked for by voice, as a plan to play.
    fn voice_plan(&self, w: voice::ShotWords) -> Result<Plan, String> {
        let follow = w.follow.unwrap_or(self.follow as f64);
        let side = w.side.unwrap_or(self.side as f64);
        if self.rules.breaking {
            let cue = self.table.ball(0).map_or(rules::HEAD, |b| b.p);
            let head = self.table.balls.iter().filter(|b| b.on && b.n != 0).min_by(|a, b| a.p[0].total_cmp(&b.p[0])).map_or(rules::FOOT, |b| b.p);
            let a = (head[1] - cue[1]).atan2(head[0] - cue[0]);
            return Ok(Plan { place: None, shot: Shot { angle: a, speed: speed_of(w.power.unwrap_or(1.0)), follow, side }, target: None, pocket: None });
        }
        let balls: Vec<u8> = match w.ball {
            Some(n) if self.table.ball(n).is_none() => return Err(format!("The {n} is already down.")),
            Some(n) => vec![n],
            None => self.rules.targets(0, &self.table.balls),
        };
        let pockets_ok = |k: usize| w.pocket.is_none_or(|r| r.matches(k));
        // With the cue ball in hand, the spot that makes the pot easiest.
        let mut t = self.table.clone();
        let mut place = None;
        if self.rules.in_hand {
            let mut best = (f64::MIN, t.ball(0).map_or(rules::HEAD, |b| b.p));
            for i in 1..16 {
                for j in 1..8 {
                    let p = [physics::W * i as f64 / 16.0, physics::H * j as f64 / 8.0];
                    if !t.free_spot(p) {
                        continue;
                    }
                    if let Some(b) = t.ball_mut(0) {
                        b.p = p;
                        b.on = true;
                    }
                    let e = balls.iter().flat_map(|&n| (0..6).filter(|&k| pockets_ok(k)).filter_map(|k| ai::pot(&t, n, k)).collect::<Vec<_>>()).map(|p| p.ease).fold(-1.0, f64::max);
                    if e > best.0 {
                        best = (e, p);
                    }
                }
            }
            if let Some(b) = t.ball_mut(0) {
                b.p = best.1;
                b.on = true;
            }
            place = Some(best.1);
        }
        let pot = balls.iter().flat_map(|&n| (0..6).filter(|&k| pockets_ok(k)).filter_map(|k| ai::pot(&t, n, k)).collect::<Vec<_>>()).max_by(|a, b| a.ease.total_cmp(&b.ease));
        match (pot, w.ball) {
            (Some(p), _) => {
                let speed = w.power.map_or_else(|| (1.2 + 1.3 * p.dist).clamp(0.8, MAX_SPEED * 0.85), speed_of);
                Ok(Plan { place, shot: Shot { angle: p.angle, speed, follow, side }, target: Some(p.ball), pocket: Some(p.pocket) })
            }
            // No clear pot: straight at the ball named.
            (None, Some(n)) => {
                let (c, o) = (t.ball(0).map_or([0.0; 2], |b| b.p), t.ball(n).map_or([0.0; 2], |b| b.p));
                Ok(Plan { place, shot: Shot { angle: (o[1] - c[1]).atan2(o[0] - c[0]), speed: speed_of(w.power.unwrap_or(0.5)), follow, side }, target: Some(n), pocket: None })
            }
            // Nothing named but how: the shot as aimed.
            (None, None) if w.power.is_some() || w.follow.is_some() || w.side.is_some() => {
                Ok(Plan { place, shot: Shot { angle: self.angle as f64, speed: speed_of(w.power.unwrap_or(0.5)), follow, side }, target: None, pocket: self.aimed_pocket() })
            }
            (None, None) => Err("I don't see a clear pot. Name a ball, or aim it yourself.".into()),
        }
    }

    fn dirty_base(&self, scale: f32) -> bool {
        (self.scale - scale).abs() > 1e-4 || self.base.w != (self.geo.width * scale).ceil() as usize || self.nums.is_none()
    }
}

/// The cue ball's speed for a power from 0 to 1.
fn speed_of(power: f64) -> f64 {
    (0.35 + power.clamp(0.0, 1.0) * (MAX_SPEED - 0.35)).min(MAX_SPEED)
}

fn ease(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    if x < 0.5 {
        4.0 * x * x * x
    } else {
        1.0 - (-2.0 * x + 2.0).powi(3) / 2.0
    }
}

impl Game for Pool {
    fn name(&self) -> &'static str {
        "pool"
    }

    fn size(&mut self, max_w: f32) -> (f32, f32) {
        if (self.geo.width - max_w).abs() > 0.5 {
            self.geo = draw::Geo::new(max_w);
            self.scale = 0.0;
        }
        (self.geo.width, self.geo.height())
    }

    fn step(&mut self, dt: f32) {
        self.t += dt;
        let t = self.t;
        self.sinking.retain(|s| t < s.2 + SINK_FOR);
        match &mut self.phase {
            Phase::Rolling => {
                // Fixed physics steps; a slow frame catches up by at most a tenth of a second.
                self.acc = (self.acc + dt).min(0.1);
                let before = self.table.events.len();
                while self.acc >= physics::DT as f32 {
                    self.table.step();
                    self.acc -= physics::DT as f32;
                }
                self.knocks(before);
                for e in self.table.events[before..].to_vec() {
                    if let Event::Pocket(n, k) = e {
                        if let Some(mut b) = self.table.balls.iter().find(|b| b.n == n).cloned() {
                            b.on = true;
                            self.sinking.push((b, k, t));
                        }
                    }
                }
                if !self.table.moving() {
                    self.settle();
                }
            }
            Phase::Thinking { since, search } => {
                let since = *since;
                if let Some(plan) = search.run(SEARCH_SLICE) {
                    // It lines up once it has seemed to think a moment.
                    let think = if self.reduce { 0.0 } else { THINK_MIN };
                    self.play_scripted(plan);
                    if let Phase::Playing(s) = &mut self.phase {
                        s.start = s.start.max(since + think);
                    }
                }
            }
            Phase::Playing(s) => {
                let s = s.clone();
                let el = (t - s.start).max(0.0);
                let place_for = if s.plan.place.is_some() && !self.reduce { PLACE_FOR } else { 0.0 };
                let (aim_for, pull_for) = if self.reduce { (0.0, 0.25) } else { (AIM_FOR, PULL_FOR) };
                if let (Some(to), Some(from)) = (s.plan.place, s.from_place) {
                    let k = ease(if place_for > 0.0 { el / place_for } else { 1.0 }) as f64;
                    if let Some(b) = self.table.ball_mut(0) {
                        b.p = [from[0] + (to[0] - from[0]) * k, from[1] + (to[1] - from[1]) * k];
                        b.on = true;
                    }
                }
                let ka = ease(if aim_for > 0.0 { (el - place_for) / aim_for } else { 1.0 });
                let target = s.plan.shot.angle as f32;
                let mut d = target - s.from_angle;
                while d > std::f32::consts::PI {
                    d -= std::f32::consts::TAU;
                }
                while d < -std::f32::consts::PI {
                    d += std::f32::consts::TAU;
                }
                self.angle = s.from_angle + d * ka;
                let want = ((s.plan.shot.speed - 0.35) / (MAX_SPEED - 0.35)).clamp(0.05, 1.0) as f32;
                let pull_start = place_for + aim_for;
                let kp = ((el - pull_start) / pull_for).clamp(0.0, 1.0);
                let ks = ((el - pull_start - pull_for) / STRIKE_FOR).clamp(0.0, 1.0);
                self.power = want * ease(kp) * (1.0 - ks);
                if ks >= 1.0 {
                    self.angle = target;
                    let shooter = self.rules.turn;
                    let call = if self.rules.on_eight(shooter, &self.table.balls) { s.plan.pocket.or(self.called) } else { None };
                    self.strike(s.plan.shot, call);
                }
            }
            Phase::Ready => {
                if self.rules.turn == 1 && self.rules.winner.is_none() {
                    let search = Box::new(ai::Search::new(&self.table, &self.rules, self.level, self.rng.next_u64()));
                    self.phase = Phase::Thinking { since: t, search };
                }
            }
            Phase::Over => {}
        }
    }

    fn busy(&self) -> bool {
        !matches!(self.phase, Phase::Ready | Phase::Over) || !self.sinking.is_empty() || self.hold.is_some() || (self.mine() && self.rules.in_hand && !self.reduce) || (self.rules.turn == 1 && self.rules.winner.is_none())
    }

    fn wake_in(&self) -> Option<f32> {
        None
    }

    fn paint(&mut self, scale: f32) -> &Canvas {
        let g = self.geo;
        if self.dirty_base(scale) {
            self.base = draw::table(&g, scale);
            self.frame = Canvas::new(self.base.w, self.base.h);
            self.scale = scale;
            self.nums = Some(draw::Numbers::new((g.ball_r() * scale * 1.3).ceil().max(8.0) as usize));
        }
        let s = scale;
        let r = g.ball_r() * s;
        self.frame.copy_from(&self.base);
        let nums = self.nums.take().unwrap();
        let px = |p: [f64; 2]| {
            let (x, y) = g.to_px(p);
            (x * s, y * s)
        };
        for b in self.table.balls.iter().filter(|b| b.on) {
            let (x, y) = px(b.p);
            draw::ball_shadow(&mut self.frame, x, y, r, 0.38);
        }
        for b in self.table.balls.iter().filter(|b| b.on) {
            let (x, y) = px(b.p);
            draw::ball(&mut self.frame, b, x, y, r, &nums, 1.0);
        }
        // Balls going down shrink into their pocket.
        for (b, k, at) in &self.sinking {
            let f = ((self.t - at) / SINK_FOR).clamp(0.0, 1.0);
            let pc = pockets()[*k].c;
            let (x, y) = px([b.p[0] + (pc[0] - b.p[0]) * f as f64, b.p[1] + (pc[1] - b.p[1]) * f as f64]);
            draw::ball(&mut self.frame, b, x, y, r * (1.0 - 0.45 * f), &nums, 1.0 - f);
        }
        self.nums = Some(nums);
        let mine = self.mine();
        let cue = self.cue_xy().map(|(x, y)| (x * s, y * s));
        if let Some((cx, cy)) = cue {
            // The guide, while it's your shot.
            if mine && self.hold != Some(Hold::Place) {
                let cue_m = self.table.ball(0).map_or([0.0; 2], |b| b.p);
                let dir = [(self.angle as f64).cos(), (self.angle as f64).sin()];
                match self.table.first_on_line(cue_m, dir, &[0]) {
                    Some((n, t)) => {
                        let ghost = [cue_m[0] + dir[0] * t, cue_m[1] + dir[1] * t];
                        let o = self.table.ball(n).map_or(ghost, |b| b.p);
                        let nrm = [(o[0] - ghost[0]) / (2.0 * R), (o[1] - ghost[1]) / (2.0 * R)];
                        let dn = dir[0] * nrm[0] + dir[1] * nrm[1];
                        let tan = [dir[0] - dn * nrm[0], dir[1] - dn * nrm[1]];
                        let tl = tan[0].hypot(tan[1]);
                        let after = (tl > 0.05).then(|| ((tan[0] / tl * tl.sqrt()) as f32, (tan[1] / tl * tl.sqrt()) as f32));
                        draw::guide(&mut self.frame, (cx, cy), px(ghost), r, Some((px(o), (nrm[0] as f32, nrm[1] as f32))), after, s);
                    }
                    None => {
                        // To the cushion.
                        let (w, h) = (physics::W - R, physics::H - R);
                        let tx = if dir[0] > 0.0 { (w - cue_m[0]) / dir[0] } else if dir[0] < 0.0 { (R - cue_m[0]) / dir[0] } else { f64::MAX };
                        let ty = if dir[1] > 0.0 { (h - cue_m[1]) / dir[1] } else if dir[1] < 0.0 { (R - cue_m[1]) / dir[1] } else { f64::MAX };
                        let t = tx.min(ty).max(0.0);
                        draw::guide(&mut self.frame, (cx, cy), px([cue_m[0] + dir[0] * t, cue_m[1] + dir[1] * t]), r, None, None, s);
                    }
                }
            }
            if (mine || matches!(self.phase, Phase::Playing(_))) && self.hold != Some(Hold::Place) {
                let gap = r * 0.35 + self.power * MAX_PULL * r;
                draw::cue(&mut self.frame, cx, cy, r, self.angle, gap, g.width * s * 0.6, 1.0);
            }
            if mine && self.rules.in_hand {
                let pulse = if self.reduce { 0.6 } else { 0.45 + 0.25 * (self.t * 3.0).sin() };
                self.frame.ring(cx, cy, r * 1.6, 1.4 * s, palette::glow(), pulse);
            }
        }
        if mine {
            // The pocket called for the 8.
            if self.rules.on_eight(0, &self.table.balls) {
                if let Some(k) = self.called.or_else(|| self.aimed_pocket()) {
                    let p = pockets()[k];
                    let (x, y) = px(p.c);
                    self.frame.ring(x, y, (p.r as f32 + R as f32 * 0.9) * g.k * s, 2.2 * s, palette::glow(), 0.9);
                }
            }
            let (dx, dy, dr) = g.spin_disc();
            draw::spin_disc(&mut self.frame, dx * s, dy * s, dr * s, self.follow, self.side, 1.0);
        }
        &self.frame
    }

    fn pointer(&mut self, ev: Ev, x: f32, y: f32) -> bool {
        if !self.mine() {
            return false;
        }
        let g = self.geo;
        let r = g.ball_r();
        let Some((cx, cy)) = self.cue_xy() else { return false };
        match ev {
            Ev::Down => {
                let (dx, dy, dr) = g.spin_disc();
                let near_cue = (x - cx).hypot(y - cy);
                let pocket_near = |k: usize| {
                    let (px, py) = g.to_px(pockets()[k].c);
                    (x - px).hypot(y - py)
                };
                let on_eight = self.rules.on_eight(0, &self.table.balls);
                if (x - dx).hypot(y - dy) < dr * 1.3 {
                    self.hold = Some(Hold::Spin);
                } else if self.rules.in_hand && near_cue < r * 1.8 {
                    self.hold = Some(Hold::Place);
                } else if on_eight && (0..6).any(|k| pocket_near(k) < (pockets()[k].r as f32 + R as f32) * g.k) {
                    self.called = (0..6).min_by(|&a, &b| pocket_near(a).total_cmp(&pocket_near(b)));
                    return true;
                } else if near_cue < r * 2.6 {
                    self.hold = Some(Hold::Pull);
                } else if self.hit(x, y) {
                    self.hold = Some(Hold::Aim);
                } else {
                    return false;
                }
                self.pointer(Ev::Move, x, y);
                true
            }
            Ev::Move => {
                match self.hold {
                    Some(Hold::Aim) => {
                        if (x - cx).hypot(y - cy) > r {
                            self.angle = (y - cy).atan2(x - cx);
                        }
                    }
                    Some(Hold::Pull) => {
                        let d = (x - cx).hypot(y - cy);
                        if d > r * 1.2 {
                            // The cue points from the pointer through the cue ball.
                            self.angle = (cy - y).atan2(cx - x);
                        }
                        self.power = ((d - r * 1.5) / (MAX_PULL * r)).clamp(0.0, 1.0);
                    }
                    Some(Hold::Place) => {
                        let p = g.to_table(x, y);
                        let p = [p[0].clamp(R, physics::W - R), p[1].clamp(R, physics::H - R)];
                        if self.table.free_spot(p) {
                            if let Some(b) = self.table.ball_mut(0) {
                                b.p = p;
                            }
                        }
                    }
                    Some(Hold::Spin) => {
                        let (dx, dy, dr) = g.spin_disc();
                        let (mut sx, mut fy) = ((x - dx) / (dr * 0.62), -(y - dy) / (dr * 0.62));
                        let l = sx.hypot(fy);
                        if l > 1.0 {
                            sx /= l;
                            fy /= l;
                        }
                        self.side = sx;
                        self.follow = fy;
                    }
                    None => return false,
                }
                true
            }
            Ev::Up => {
                let hold = self.hold.take();
                if hold == Some(Hold::Pull) {
                    if self.power > 0.03 {
                        let call = self.called.or_else(|| self.aimed_pocket()).filter(|_| self.rules.on_eight(0, &self.table.balls));
                        let shot = self.shot();
                        self.strike(shot, call);
                    } else {
                        self.power = 0.0;
                    }
                }
                hold.is_some()
            }
        }
    }

    fn hit(&self, x: f32, y: f32) -> bool {
        x >= 0.0 && y >= 0.0 && x < self.geo.width && y < self.geo.height()
    }

    fn voice(&mut self, said: &str) -> Said {
        let Some(cmd) = voice::parse(said) else { return Said::NotMine };
        match cmd {
            voice::Cmd::NewGame => {
                self.new_game();
                Said::Done(None)
            }
            voice::Cmd::Level(l) => {
                self.level = l;
                Said::Done(Some(format!("I'll play {} from now on.", l.word())))
            }
            voice::Cmd::Shoot(w) => {
                if self.rules.winner.is_some() {
                    return Said::Done(Some("This game's over. A new rack is a word away.".into()));
                }
                if !self.mine() {
                    return Said::Done(Some("It's my shot.".into()));
                }
                match self.voice_plan(w) {
                    Ok(plan) => {
                        if self.rules.on_eight(0, &self.table.balls) {
                            self.called = plan.pocket;
                        }
                        self.play_scripted(plan);
                        Said::Done(None)
                    }
                    Err(line) => Said::Done(Some(line)),
                }
            }
        }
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
        matches!(self.phase, Phase::Over)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(p: &mut Pool, secs: f32) {
        let mut t = 0.0;
        while t < secs {
            p.step(1.0 / 60.0);
            t += 1.0 / 60.0;
        }
    }

    /// Plays whole games: the person by voice, Pano by its search, at each level.
    fn play_out(level: Level, seed: u64) -> (Vec<String>, usize) {
        let mut p = Pool::new(seed, level);
        p.size(560.0);
        p.set_reduce(true);
        assert_eq!(p.take_line().unwrap(), format!("Let's play pool, on {}. You break.", level.word()));
        let mut lines = Vec::new();
        assert_eq!(p.voice("break"), Said::Done(None));
        let mut turns = 0;
        let mut secs = 0.0;
        while !p.over() && secs < 1500.0 {
            run(&mut p, 0.25);
            secs += 0.25;
            lines.extend(std::iter::from_fn(|| p.take_line()));
            if p.mine() {
                turns += 1;
                if let Said::Done(Some(_)) = p.voice("shoot") {
                    let first = p.rules.targets(0, &p.table.balls)[0];
                    p.voice(&format!("hit the {first} firm"));
                }
            }
        }
        assert!(p.over(), "a {level:?} game ends: {turns} turns of mine, {lines:?}");
        lines.extend(std::iter::from_fn(|| p.take_line()));
        (lines, turns)
    }

    #[test]
    fn whole_games_end_at_every_level() {
        for (level, seed) in [(Level::Easy, 3), (Level::Medium, 4), (Level::Hard, 5)] {
            let (lines, _) = play_out(level, seed);
            assert!(lines.last().unwrap().contains("Good game"), "{lines:?}");
            assert!(lines.iter().any(|l| l.contains("You're on")), "groups are said: {lines:?}");
        }
    }

    /// Knocks sound louder the harder they are, a break asks for a few at most each frame, and
    /// the game ends on a win or a loss; every id is in the pack.
    #[test]
    fn knocks_and_the_end_sound() {
        let mut p = Pool::new(11, Level::Hard);
        p.size(560.0);
        p.set_reduce(true);
        p.voice("break");
        let mut heard: Vec<Sound> = Vec::new();
        let mut most = 0;
        let mut secs = 0.0;
        while !p.over() && secs < 1500.0 {
            p.step(1.0 / 60.0);
            secs += 1.0 / 60.0;
            let s = p.take_sounds();
            most = most.max(s.len());
            heard.extend(s);
            if p.mine() {
                if let Said::Done(Some(_)) = p.voice("shoot") {
                    let first = p.rules.targets(0, &p.table.balls)[0];
                    p.voice(&format!("hit the {first} firm"));
                }
            }
        }
        assert!(p.over());
        heard.extend(p.take_sounds());
        assert!(most <= KNOCKS_A_FRAME + 1, "{most} in one frame");
        for id in ["cue", "clack", "cushion", "pocket"] {
            assert!(heard.iter().any(|s| s.id == id), "{id} heard");
        }
        let cues: Vec<f32> = heard.iter().filter(|s| s.id == "cue").map(|s| s.gain).collect();
        assert!(cues.iter().any(|g| *g > 0.7), "a break plays loud: {cues:?}");
        assert!(matches!(heard.last().unwrap().id, "win" | "lose"));
        assert!(heard.iter().all(|s| SOUNDS.contains(&s.id) && (0.0..=1.0).contains(&s.gain)));
        let clacks: Vec<f32> = heard.iter().filter(|s| s.id == "clack").map(|s| s.gain).collect();
        assert!(clacks.iter().any(|g| *g > 0.6) && clacks.iter().any(|g| *g < 0.4), "loud and soft clacks: {clacks:?}");
    }

    #[test]
    fn the_same_seed_plays_the_same_game() {
        assert_eq!(play_out(Level::Medium, 9), play_out(Level::Medium, 9));
    }

    #[test]
    fn dragging_back_from_the_cue_ball_shoots() {
        let mut p = Pool::new(1, Level::Easy);
        p.size(560.0);
        let (cx, cy) = p.cue_xy().unwrap();
        assert!(p.pointer(Ev::Down, cx - 5.0, cy));
        p.pointer(Ev::Move, cx - 60.0, cy);
        assert!(p.power > 0.3, "{}", p.power);
        assert!(p.angle.abs() < 0.05, "aims away from the pull: {}", p.angle);
        p.pointer(Ev::Up, cx - 60.0, cy);
        assert!(matches!(p.phase, Phase::Rolling));
    }

    #[test]
    fn hit_testing_the_spin_disc_and_cue_ball_in_hand() {
        let mut p = Pool::new(1, Level::Easy);
        p.size(560.0);
        let (dx, dy, dr) = p.geo.spin_disc();
        p.pointer(Ev::Down, dx, dy - dr * 0.5);
        p.pointer(Ev::Up, dx, dy - dr * 0.5);
        assert!(p.follow > 0.5, "the disc's top is follow: {}", p.follow);
        p.rules.in_hand = true;
        let (cx, cy) = p.cue_xy().unwrap();
        p.pointer(Ev::Down, cx, cy);
        p.pointer(Ev::Move, cx + 20.0, cy + 30.0);
        p.pointer(Ev::Up, cx + 20.0, cy + 30.0);
        let (nx, ny) = p.cue_xy().unwrap();
        assert!((nx - cx - 20.0).abs() < 1.0 && (ny - cy - 30.0).abs() < 1.0);
        assert!(matches!(p.phase, Phase::Ready), "placing doesn't shoot");
        // Pressing outside the table isn't the game's.
        assert!(!p.hit(-3.0, 10.0));
    }

    #[test]
    fn idle_costs_nothing_and_it_paints() {
        let mut p = Pool::new(1, Level::Easy);
        p.size(560.0);
        run(&mut p, 0.5);
        assert!(!p.busy(), "waiting for your shot draws nothing new");
        let f = p.paint(1.0);
        assert!(f.w >= 559 && f.h > 250);
    }
}
