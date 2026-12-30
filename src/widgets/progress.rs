//! A download in progress (transfers.rs), in a panel: a ring with how far it is inside, as the
//! timer's ring is drawn, beside what's downloading over how much has come ("84 of 210 MB").
//! The ring is blue while it runs, green when done and red when it failed; with no size known
//! a short arc turns on it. The words are set once and change only when their numbers do; the
//! ring eases to each new percent. Only one download shows, with "+1" when another runs too:
//! a failed one first, else the latest running, else the latest done.

use super::{arc_px, panel, text_px, At, Kind, Widget};
use crate::bar_style::{look, BLOCK_W, CLOCK_RING as RING_SQUARE, GAP, LINE, MIN_TEXT_W, PAD, PIC, RING_R, TEXT_PX, TRACK};
use crate::overlay::{layout, TextBlock};
use crate::transfers::{Seen, State};
use std::time::Instant;

/// How long the ring takes to ease to a new percent, in seconds.
const EASE_S: f32 = 0.4;
/// How long the turning arc is, and how many turns it makes a second, with no size known.
const ARC: f32 = 0.25;
const TURNS_PER_S: f32 = 0.5;

/// What the words say (both lines and the percent) and the state, at a scale.
pub type Key = (String, Option<String>, Option<String>, State, u32);

pub struct Progress {
    dpi: f32,
    key: Key,
    first: TextBlock,
    second: Option<TextBlock>,
    percent: Option<TextBlock>,
    /// The inside's width and height (the panel's padding not included).
    w: f32,
    h: f32,
    /// How far, 0 to 1 (None with no size known), and the ease to it.
    to: Option<f32>,
    from: f32,
    since: Instant,
    state: State,
    /// When it came: the turning arc's clock.
    born: Instant,
}

/// The download to show, and how many others are in the list.
fn pick(all: &[Seen]) -> Option<(&Seen, usize)> {
    let rank = |s: &Seen| match s.state {
        State::Failed => 2,
        State::Running => 1,
        State::Done => 0,
    };
    // The latest of the highest rank (the list is oldest first).
    let one = all.iter().enumerate().max_by_key(|(i, s)| (rank(s), *i)).map(|(_, s)| s)?;
    Some((one, all.len() - 1))
}

/// An amount in the unit `total` is best read in: GB with one decimal, MB or KB whole. What's
/// come is rounded down, so it reads the whole size only once it's all there.
fn amount(bytes: u64, unit: u64, decimals: bool, comma: bool) -> String {
    let s = if decimals { format!("{:.1}", (bytes / (unit / 10)) as f64 / 10.0) } else { (bytes / unit).to_string() };
    if comma {
        s.replace('.', ",")
    } else {
        s
    }
}

/// How much has come, in English: "84 of 210 MB", "1.1 of 1.8 GB", "12 MB so far". Languages
/// that write a decimal comma get one.
pub fn size_line(done: u64, total: u64, comma: bool) -> String {
    let biggest = total.max(done);
    let (unit, name, decimals) = if biggest >= 1_000_000_000 {
        (1_000_000_000, "GB", true)
    } else if biggest >= 1_000_000 {
        (1_000_000, "MB", false)
    } else {
        (1_000, "KB", false)
    };
    let n = |b| amount(b, unit, decimals, comma);
    if total > 0 {
        // The size itself is rounded to nearest, as it's written on a download page.
        let whole = if decimals { format!("{:.1}", total as f64 / unit as f64) } else { (total as f64 / unit as f64).round().to_string() };
        let whole = if comma { whole.replace('.', ",") } else { whole };
        format!("{} of {whole} {name}", n(done.min(total)))
    } else {
        format!("{} {name} so far", n(done))
    }
}

/// The words for a download, in English (lang::tr turns them into Pano's language).
pub fn words(s: &Seen, more: usize, comma: bool) -> (String, Option<String>) {
    let first = match s.state {
        State::Running => format!("Downloading {}", s.what),
        State::Done => format!("Downloaded {}", s.what),
        State::Failed => format!("Couldn't download {}", s.what),
    };
    let first = if more > 0 { format!("{first} +{more}") } else { first };
    let second = (s.state == State::Running).then(|| size_line(s.done, s.total, comma));
    (first, second)
}

fn decimal_comma() -> bool {
    matches!(crate::lang::current().code, "es" | "fr" | "it" | "pt-BR")
}

fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl Progress {
    /// The download to show, laid out again only when its words change; None when the list is
    /// empty. Returns it and whether its size may have changed.
    pub fn sync(old: Option<Progress>, dpi: f32, max_w: f32, reduce: bool) -> (Option<Progress>, bool) {
        let all = crate::transfers::for_bar();
        let Some((s, more)) = pick(&all) else { return (None, old.is_some()) };
        let (first, second) = words(s, more, decimal_comma());
        let (first, second) = (crate::lang::tr(&first).into_owned(), second.map(|l| crate::lang::tr(&l).into_owned()));
        let to = s.fraction();
        let percent = to.map(|f| format!("{}%", (f * 100.0).floor() as u32));
        let key: Key = (first, second, percent, s.state.clone(), dpi.to_bits());
        let (mut p, resized) = match old {
            Some(p) if p.key == key => (p, false),
            old => {
                // New words: laid out again, the ring carrying on from where it was.
                let mut p = Progress::lay_out(key, dpi, max_w);
                match &old {
                    Some(o) => {
                        (p.from, p.born) = (o.shown(), o.born);
                        p.to = o.to.map(|_| p.from);
                    }
                    // A new one comes in where it is, with the bubble's own motion.
                    None => (p.from, p.to) = (to.unwrap_or(0.0), to),
                }
                let resized = old.as_ref().is_none_or(|o| o.size() != p.size());
                (p, resized)
            }
        };
        p.ease_to(to, reduce);
        (Some(p), resized)
    }

    /// Lays out the words.
    pub fn lay_out(key: Key, dpi: f32, max_w: f32) -> Progress {
        let d = dpi;
        let pad = PAD * d;
        // The words start a gap past the ring's square, as the timer's do.
        let lead = (RING_SQUARE + GAP) * d;
        let text_w = (max_w - 2.0 * pad - lead).max(MIN_TEXT_W * d);
        let first = layout(&[(key.0.as_str(), false, 1)], TEXT_PX * d, LINE * d, text_w, &[]);
        let second = key.1.as_deref().map(|l| layout(&[(l, true, 1)], TEXT_PX * d, LINE * d, text_w, &[]));
        let percent = key.2.as_deref().map(|l| layout(&[(l, false, 1)], TEXT_PX * d, LINE * d, RING_SQUARE * d, &[]));
        let words_w = (first.w.max(second.as_ref().map_or(0, |b| b.w)) as f32).min(text_w);
        // At least a block wide, panel included, so it keeps its size as the numbers move.
        let w = (lead + words_w).max(BLOCK_W * d - 2.0 * pad);
        let h = (first.h + second.as_ref().map_or(0, |b| b.h)) as f32;
        let state = key.3.clone();
        Progress { dpi, key, first, second, percent, w, h: h.max(RING_SQUARE * d), to: None, from: 0.0, since: Instant::now(), state, born: Instant::now() }
    }

    /// How far the ring shows now, mid-ease.
    fn shown(&self) -> f32 {
        let Some(to) = self.to else { return 0.0 };
        self.from + (to - self.from) * ease(self.since.elapsed().as_secs_f32() / EASE_S)
    }

    fn ease_to(&mut self, to: Option<f32>, reduce: bool) {
        if to == self.to {
            return;
        }
        self.from = if reduce { to.unwrap_or(0.0) } else { self.shown() };
        self.to = to;
        self.since = Instant::now();
    }

    fn colour(&self) -> [f32; 3] {
        match self.state {
            State::Running => look().link,
            State::Done => look().green,
            State::Failed => look().red,
        }
    }

    fn spinning(&self) -> bool {
        self.to.is_none() && self.state == State::Running
    }
}

impl Widget for Progress {
    fn kind(&self) -> Kind {
        Kind::Progress
    }

    fn size(&self) -> (f32, f32) {
        let pad = PAD * self.dpi;
        (self.w + 2.0 * pad, self.h + 2.0 * pad)
    }

    /// A pixel of the panel: the ring with the percent inside, centred on the row's middle, and
    /// the two lines beside it, together centred too.
    fn paint(&self, x: f32, y: f32, at: &At, c: &mut [f32; 3], a: &mut f32, k: f32) {
        let d = self.dpi;
        let (w, h) = self.size();
        let w = w.max(at.room);
        if panel(x, y, w, h, d, c, a, k) <= 0.0 {
            return;
        }
        let pad = PAD * d;
        let (x, y) = (x - pad, y - pad);
        if x < 0.0 || y < 0.0 {
            return;
        }
        let mid = self.h / 2.0;
        let size = RING_SQUARE * d;
        if x < size {
            // The timer's ring, in the download's colour.
            let s = RING_SQUARE / PIC * d;
            let (from, len) = if self.spinning() {
                if at.reduce {
                    (0.0, 0.0)
                } else {
                    (self.born.elapsed().as_secs_f32() * TURNS_PER_S, ARC)
                }
            } else if self.state == State::Done {
                (0.0, 1.0)
            } else {
                (0.0, self.shown())
            };
            arc_px(x - size / 2.0, y - mid, RING_R * s, TRACK / 2.0 * s, from, len, self.colour(), c, a, k);
            if let Some(p) = &self.percent {
                text_px(p, x - (size - p.w as f32) / 2.0, y - (mid - p.h as f32 / 2.0), c, a, k);
            }
            return;
        }
        let tx = x - (RING_SQUARE + GAP) * d;
        let second_h = self.second.as_ref().map_or(0, |b| b.h) as f32;
        let top = mid - (self.first.h as f32 + second_h) / 2.0;
        text_px(&self.first, tx, y - top, c, a, k);
        if let Some(b) = &self.second {
            text_px(b, tx, y - top - self.first.h as f32, c, a, k);
        }
    }

    /// The words, how far (0 to 1, null while the size isn't known) and the state.
    fn pack_data(&self) -> Option<serde_json::Value> {
        let state = match self.state {
            State::Running => "running",
            State::Done => "done",
            State::Failed => "failed",
        };
        Some(serde_json::json!({ "first": self.key.0, "second": self.key.1, "percent": self.key.2, "fraction": self.to, "state": state }))
    }

    /// While the ring eases to a new percent, and while the arc turns (never with Reduce Motion).
    fn moving(&self, reduce: bool) -> bool {
        let easing = self.since.elapsed().as_secs_f32() < EASE_S && self.to.is_some_and(|to| (to - self.from).abs() > f32::EPSILON);
        (easing && !reduce) || (self.spinning() && !reduce)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A download's words for pictures and layout tests: `what` downloading, two fifths done.
    pub(crate) fn key(what: &str) -> Key {
        (format!("Downloading {what}"), Some("84 of 210 MB".into()), Some("40%".into()), State::Running, 1.0f32.to_bits())
    }

    fn seen(what: &str, done: u64, total: u64, state: State) -> Seen {
        Seen { id: 0, what: what.into(), done, total, state }
    }

    #[test]
    fn sizes_read_as_a_download_page_writes_them() {
        assert_eq!(size_line(84_400_000, 210_000_000, false), "84 of 210 MB");
        assert_eq!(size_line(1_190_000_000, 1_800_000_000, false), "1.1 of 1.8 GB");
        assert_eq!(size_line(1_190_000_000, 1_800_000_000, true), "1,1 of 1,8 GB");
        assert_eq!(size_line(12_300_000, 0, false), "12 MB so far");
        assert_eq!(size_line(500_000, 900_000, false), "500 of 900 KB");
        // Rounded down: it reads the whole size only once it's all there.
        assert_eq!(size_line(209_999_999, 210_000_000, false), "209 of 210 MB");
    }

    #[test]
    fn words_say_what_and_how_far_once() {
        assert_eq!(words(&seen("Pano's voice", 84_000_000, 210_000_000, State::Running), 0, false), ("Downloading Pano's voice".into(), Some("84 of 210 MB".into())));
        assert_eq!(words(&seen("Pano's voice", 1, 1, State::Done), 0, false), ("Downloaded Pano's voice".into(), None));
        assert_eq!(words(&seen("the speech model", 5, 9, State::Failed), 1, false), ("Couldn't download the speech model +1".into(), None));
    }

    #[test]
    fn a_failure_shows_first_then_the_latest_running() {
        let all = [seen("a", 0, 0, State::Done), seen("b", 0, 0, State::Running), seen("c", 0, 0, State::Running)];
        assert_eq!(pick(&all).map(|(s, n)| (s.what.as_str(), n)), Some(("c", 2)));
        let all = [seen("a", 0, 0, State::Failed), seen("b", 0, 0, State::Running)];
        assert_eq!(pick(&all).map(|(s, _)| s.what.as_str()), Some("a"));
        assert!(pick(&[]).is_none());
    }

    /// Progress is shown in the widget and nowhere else: no status line, caption or log line
    /// counts a download's percent, and no status line trails off with "…".
    #[test]
    fn progress_has_one_place_and_no_status_line_trails_off() {
        let mut found = vec![];
        let mut files = vec![std::path::PathBuf::from("src")];
        while let Some(p) = files.pop() {
            if p.is_dir() {
                files.extend(std::fs::read_dir(&p).unwrap().flatten().map(|e| e.path()));
                continue;
            }
            if p.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            let text = std::fs::read_to_string(&p).unwrap();
            for (i, line) in text.lines().enumerate() {
                if line.starts_with("#[cfg(test)]") {
                    break;
                }
                let shows = [".status(", ".caption(", ".log(", "say(format!(\"Downloading"].iter().any(|c| line.contains(c));
                let trails = line.contains('\u{2026}') || line.contains("\\u{2026}");
                let percent = line.contains("%\"") && line.to_lowercase().contains("download");
                if shows && (trails || percent) {
                    found.push(format!("{}:{}: {}", p.display(), i + 1, line.trim()));
                }
            }
        }
        assert!(found.is_empty(), "status text with \"…\" or a download's percent (the progress widget shows it):\n{}", found.join("\n"));
    }
}
