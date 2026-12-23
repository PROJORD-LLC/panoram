//! Pool by voice: "shoot the 3 into the corner pocket, medium power", "the five in the top
//! left, soft, with draw", "break", "easy", "new game". Handled on the computer, no AI call.

use super::ai::Level;

/// A pocket as people name it. Rows: top or bottom (None: either); columns: left, middle, right
/// (None: either corner).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PocketRef {
    pub top: Option<bool>,
    /// 0 left, 1 middle, 2 right.
    pub col: Option<u8>,
    pub corner: Option<bool>,
}

impl PocketRef {
    /// Whether pocket `k` (physics.rs order) is one these words could mean.
    pub fn matches(self, k: usize) -> bool {
        let (top, col) = (k < 3, (k % 3) as u8);
        self.top.is_none_or(|t| t == top) && self.col.is_none_or(|c| c == col) && self.corner.is_none_or(|c| c == (col != 1))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ShotWords {
    pub ball: Option<u8>,
    pub pocket: Option<PocketRef>,
    /// 0 to 1.
    pub power: Option<f64>,
    pub follow: Option<f64>,
    pub side: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cmd {
    Shoot(ShotWords),
    NewGame,
    Level(Level),
}

fn words(said: &str) -> Vec<String> {
    said.to_lowercase().replace(['.', ',', '!', '?', '\'', '"', '%'], " ").replace('-', " ").split_whitespace().map(str::to_string).collect()
}

fn ball(w: &str) -> Option<u8> {
    Some(match w {
        "one" | "1" => 1,
        "two" | "2" => 2,
        "three" | "3" => 3,
        "four" | "4" => 4,
        "five" | "5" => 5,
        "six" | "6" => 6,
        "seven" | "7" => 7,
        "eight" | "8" | "eightball" => 8,
        "nine" | "9" => 9,
        "ten" | "10" => 10,
        "eleven" | "11" => 11,
        "twelve" | "12" => 12,
        "thirteen" | "13" => 13,
        "fourteen" | "14" => 14,
        "fifteen" | "15" => 15,
        _ => return None,
    })
}

pub fn parse(said: &str) -> Option<Cmd> {
    let ws = words(said);
    let s = format!(" {} ", ws.join(" "));
    let has = |k: &str| s.contains(&format!(" {k} "));
    if has("new game") || has("rack them") || has("rack em") || has("rerack") || has("start over") || has("play again") || has("restart") {
        return Some(Cmd::NewGame);
    }
    let shot_words = ["shoot", "hit", "sink", "pot", "put", "take", "go for", "play", "break", "pocket", "ball", "corner", "side"];
    let is_shot = shot_words.iter().any(|k| has(k)) || ws.iter().any(|w| ball(w).is_some());
    // A level said on its own (not a shot's power).
    if !is_shot || has("level") || has("mode") || has("difficulty") {
        for (k, l) in [("easy", Level::Easy), ("medium", Level::Medium), ("normal", Level::Medium), ("hard", Level::Hard), ("harder", Level::Hard), ("easier", Level::Easy)] {
            if has(k) {
                return Some(Cmd::Level(l));
            }
        }
    }
    if !is_shot {
        return None;
    }
    let mut w = ShotWords::default();
    if has("break") {
        w.power = Some(1.0);
    }
    // The ball: a number, skipping one that's a percent or part of "power".
    for (i, x) in ws.iter().enumerate() {
        let next = ws.get(i + 1).map(String::as_str);
        if matches!(next, Some("percent" | "power")) {
            continue;
        }
        if let Some(n) = ball(x) {
            w.ball = Some(n);
            break;
        }
    }
    // The pocket.
    let mut p = PocketRef::default();
    let mut any = false;
    if has("top") || has("upper") || has("far") {
        p.top = Some(true);
        any = true;
    }
    if has("bottom") || has("lower") || has("near") {
        p.top = Some(false);
        any = true;
    }
    if has("left") && !has("left english") && !has("left spin") {
        p.col = Some(0);
        any = true;
    }
    if has("right") && !has("right english") && !has("right spin") {
        p.col = Some(2);
        any = true;
    }
    if has("side") || has("middle") || has("center") {
        p.col = Some(1);
        p.corner = Some(false);
        any = true;
    }
    if has("corner") {
        p.corner = Some(true);
        any = true;
    }
    if any {
        w.pocket = Some(p);
    }
    // Power: words, or a percent.
    for (k, v) in [("softly", 0.25), ("soft", 0.25), ("gently", 0.25), ("gentle", 0.25), ("lightly", 0.25), ("light", 0.25), ("easy", 0.3), ("medium", 0.5), ("firm", 0.7), ("firmly", 0.7), ("hard", 0.85), ("full", 1.0), ("max", 1.0), ("maximum", 1.0)] {
        if has(k) {
            w.power = Some(v);
        }
    }
    if let Some(i) = ws.iter().position(|x| x == "percent") {
        if let Some(n) = i.checked_sub(1).and_then(|k| ws[k].parse::<f64>().ok()) {
            w.power = Some((n / 100.0).clamp(0.05, 1.0));
        }
    }
    // Spin.
    if has("follow") || has("top spin") || has("topspin") {
        w.follow = Some(0.6);
    }
    if has("draw") || has("back spin") || has("backspin") || has("screw") {
        w.follow = Some(-0.6);
    }
    if has("stun") {
        w.follow = Some(0.0);
    }
    if has("left english") || has("left spin") {
        w.side = Some(-0.6);
    }
    if has("right english") || has("right spin") {
        w.side = Some(0.6);
    }
    Some(Cmd::Shoot(w))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shots_people_say() {
        let Some(Cmd::Shoot(w)) = parse("Shoot the 3 into the corner pocket, medium power") else { panic!() };
        assert_eq!(w.ball, Some(3));
        assert_eq!(w.power, Some(0.5));
        assert_eq!(w.pocket, Some(PocketRef { top: None, col: None, corner: Some(true) }));
        let Some(Cmd::Shoot(w)) = parse("the five in the top left, soft, with draw") else { panic!() };
        assert_eq!((w.ball, w.power, w.follow), (Some(5), Some(0.25), Some(-0.6)));
        assert!(w.pocket.unwrap().matches(0) && !w.pocket.unwrap().matches(3));
        let Some(Cmd::Shoot(w)) = parse("sink the eleven in the bottom side pocket at 80 percent") else { panic!() };
        assert_eq!((w.ball, w.power), (Some(11), Some(0.8)));
        assert!(w.pocket.unwrap().matches(4) && !w.pocket.unwrap().matches(1));
        let Some(Cmd::Shoot(w)) = parse("8 ball, right corner, hard, left english") else { panic!() };
        assert_eq!((w.ball, w.power, w.side), (Some(8), Some(0.85), Some(-0.6)));
        let p = w.pocket.unwrap();
        assert!(p.matches(2) && p.matches(5) && !p.matches(0));
        assert_eq!(parse("break"), Some(Cmd::Shoot(ShotWords { power: Some(1.0), ..Default::default() })));
    }

    #[test]
    fn levels_and_games() {
        assert_eq!(parse("easy"), Some(Cmd::Level(Level::Easy)));
        assert_eq!(parse("make it hard"), Some(Cmd::Level(Level::Hard)));
        assert_eq!(parse("medium difficulty"), Some(Cmd::Level(Level::Medium)));
        assert_eq!(parse("new game"), Some(Cmd::NewGame));
        assert_eq!(parse("rack them up"), Some(Cmd::NewGame));
        assert_eq!(parse("what time is it"), None);
    }
}
