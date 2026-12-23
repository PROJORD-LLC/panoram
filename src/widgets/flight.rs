//! A flight (flights.rs), in a panel under Pano's answer: the flight's number and status on top,
//! then where it leaves from and where it lands, each with its local time and gate or belt, and the
//! track between them, filled as far as the flight has come with a dot where it is now. When a
//! lookup finds several flights, the first shows with "+N" for the others (Pano's answer covers
//! them all). It leaves with its message, like the list.

use super::{panel, text_px, At, Kind, Widget};
use crate::bar_style::{look, BLOCK_W, GAP, HALF, LINE, MIN_TEXT_W, PAD, TEXT_PX, TRACK};
use crate::flights::{End, Flight, Found, Status};
use crate::overlay::{layout, over, TextBlock};
use chrono::{DateTime, FixedOffset};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[cfg(not(test))]
static OFFERED: Mutex<Option<(Instant, Found)>> = Mutex::new(None);

// Tests run side by side, each offering and taking on its own thread.
#[cfg(test)]
thread_local! {
    static OFFERED: Mutex<Option<(Instant, Found)>> = const { Mutex::new(None) };
}

#[cfg(not(test))]
fn offered<R>(f: impl FnOnce(&mut Option<(Instant, Found)>) -> R) -> Option<R> {
    OFFERED.lock().ok().map(|mut o| f(&mut o))
}

#[cfg(test)]
fn offered<R>(f: impl FnOnce(&mut Option<(Instant, Found)>) -> R) -> Option<R> {
    OFFERED.with(|o| o.lock().ok().map(|mut o| f(&mut o)))
}

/// What a lookup found, to show with the next message Pano puts up (as the list's items).
pub fn offer(found: &Found) {
    if found.flights.is_empty() {
        return;
    }
    offered(|o| *o = Some((Instant::now(), found.clone())));
}

/// What was offered for the message going up now, once; one offered long ago is dropped.
pub fn take() -> Option<Found> {
    let (at, found) = offered(|o| o.take())??;
    (at.elapsed() < Duration::from_secs(5)).then_some(found)
}

/// "2:05 PM", in the airport's own time.
fn clock(t: DateTime<FixedOffset>) -> String {
    t.format("%-I:%M %p").to_string()
}

/// The top line: "UA1234, in the air, 12 minutes late", with "+2" for more flights.
fn title(f: &Flight, more: usize) -> String {
    let mut out = f.number.clone();
    out.push_str(&format!(", {}", f.status.words()));
    // The delay that matters now: the landing's once it's left, else the departure's.
    let end = if f.status.in_the_air() || f.status == Status::Arrived { f.arrival.as_ref() } else { f.departure.as_ref() };
    if f.status != Status::Cancelled {
        if let Some(m) = end.and_then(|e| e.delay_minutes).filter(|m| *m != 0) {
            out.push_str(&match m {
                1 => ", 1 minute late".to_string(),
                -1 => ", 1 minute early".to_string(),
                m if m > 0 => format!(", {m} minutes late"),
                m => format!(", {} minutes early", -m),
            });
        }
    }
    if more > 0 {
        out.push_str(&format!(" +{more}"));
    }
    out
}

/// One end's lines: the airport's code and city, its local time, and its gate (or belt).
fn end_lines(e: &End, leaves: bool) -> Vec<(String, bool)> {
    let place = if e.city.is_empty() { e.airport.clone() } else { format!("{} {}", e.airport, e.city) };
    let mut lines = vec![(place, false)];
    if let Some(t) = e.best() {
        lines.push((clock(t), false));
    }
    let mut at = Vec::new();
    if !e.terminal.is_empty() {
        at.push(format!("Terminal {}", e.terminal));
    }
    if !e.gate.is_empty() {
        at.push(format!("Gate {}", e.gate));
    }
    if !leaves && !e.baggage.is_empty() {
        at.push(format!("Belt {}", e.baggage));
    }
    if !at.is_empty() {
        lines.push((at.join(", "), true));
    }
    lines
}

fn block(lines: &[(String, bool)], w: f32, d: f32) -> TextBlock {
    let refs: Vec<(&str, bool, usize)> = lines.iter().map(|(t, dim)| (t.as_str(), *dim, 1)).collect();
    layout(&refs, TEXT_PX * d, LINE * d, w, &[])
}

pub struct FlightCard {
    dpi: f32,
    title: TextBlock,
    from: Option<TextBlock>,
    to: Option<TextBlock>,
    /// How far it has come (0 to 1), None when it hasn't left (or it's cancelled).
    progress: Option<f32>,
    /// Whether it's in the air now: the dot shows where.
    flying: bool,
    w: f32,
    h: f32,
}

impl FlightCard {
    /// The first flight found, laid out within `max_w` (the bubble's room), at `now`.
    pub fn new(found: &Found, dpi: f32, max_w: f32, now: DateTime<FixedOffset>) -> Option<FlightCard> {
        let f = found.flights.first()?;
        let d = dpi;
        let pad = PAD * d;
        let inner = (max_w - 2.0 * pad).max(MIN_TEXT_W * d);
        let title = block(&[(title(f, found.flights.len() - 1), false)], inner, d);
        // Each end gets up to half of what the track leaves, the track at least a GAP each side
        // of a picture's width.
        let col = ((inner - (crate::bar_style::PIC + 2.0 * GAP) * d) / 2.0).max(MIN_TEXT_W * d / 2.0);
        let from = f.departure.as_ref().map(|e| block(&end_lines(e, true), col, d));
        let to = f.arrival.as_ref().map(|e| block(&end_lines(e, false), col, d));
        let cols_w = from.as_ref().map_or(0.0, |b| b.w as f32) + to.as_ref().map_or(0.0, |b| b.w as f32) + (crate::bar_style::PIC + 2.0 * GAP) * d;
        let w = (title.w as f32).max(cols_w).max(BLOCK_W * d - 2.0 * pad).min(inner);
        let cols_h = from.as_ref().map_or(0.0, |b| b.h as f32).max(to.as_ref().map_or(0.0, |b| b.h as f32));
        let h = title.h as f32 + if cols_h > 0.0 { HALF * d + cols_h } else { 0.0 } + 2.0 * pad;
        let progress = if f.status == Status::Cancelled { None } else { f.progress(now).map(|p| p as f32) };
        Some(FlightCard { dpi, title, from, to, progress, flying: f.status.in_the_air(), w, h })
    }
}

impl Widget for FlightCard {
    fn kind(&self) -> Kind {
        Kind::Flight
    }

    fn size(&self) -> (f32, f32) {
        (self.w + 2.0 * PAD * self.dpi, self.h)
    }

    /// A pixel of the panel: the title, the two ends at either side, the track between them.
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
        let inner = w - 2.0 * pad;
        text_px(&self.title, x, y, c, a, k);
        let top = self.title.h as f32 + HALF * d;
        let y = y - top;
        if y < 0.0 {
            return;
        }
        let from_w = self.from.as_ref().map_or(0.0, |b| b.w as f32);
        let to_w = self.to.as_ref().map_or(0.0, |b| b.w as f32);
        if let Some(b) = &self.from {
            text_px(b, x, y, c, a, k);
        }
        // The landing end sits at the right edge, so the track spans the room between.
        if let Some(b) = &self.to {
            text_px(b, x - (inner - to_w), y, c, a, k);
        }
        // The track, on the first line's middle, GAP clear of each end.
        let (x0, x1) = (from_w + GAP * d, inner - to_w - GAP * d);
        if x1 - x0 < GAP * d {
            return;
        }
        let th = TRACK * d;
        let mid = LINE * d / 2.0;
        super::player::track_px(x - x0, y - (mid - th / 2.0), x1 - x0, th, self.progress, c, a, k);
        // Where it is now: a dot on the track, TRACK out from the line each side.
        if let (true, Some(p)) = (self.flying, self.progress) {
            let (cx, r) = (x0 + p * (x1 - x0), th * 1.5);
            let cover = (r + 0.5 - (x - cx).hypot(y - mid)).clamp(0.0, 1.0);
            if cover > 0.0 {
                over(c, a, look().text, cover * k);
            }
        }
    }

    /// Drawn once with its message: it shows where the flight was when Pano answered.
    fn moving(&self, _reduce: bool) -> bool {
        false
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A flight in the air from Chicago to Los Angeles, 37 minutes late, half way.
    pub(crate) fn sample() -> Found {
        let t = |s: &str| crate::flights::parse_time(s);
        let end = |airport: &str, city: &str, zone: &str, sched: &str, est: &str| End {
            airport: airport.into(),
            city: city.into(),
            time_zone: zone.into(),
            scheduled: t(sched),
            estimated: t(est),
            ..Default::default()
        };
        let mut dep = end("ORD", "Chicago", "America/Chicago", "2026-12-24T14:05-06:00", "2026-12-24T14:40-06:00");
        dep.actual = t("2026-12-24T14:42-06:00");
        dep.terminal = "1".into();
        dep.gate = "B12".into();
        dep.delay_minutes = Some(37);
        let mut arr = end("LAX", "Los Angeles", "America/Los_Angeles", "2026-12-24T16:30-08:00", "2026-12-24T17:07-08:00");
        arr.baggage = "5".into();
        arr.delay_minutes = Some(37);
        Found {
            flights: vec![Flight { number: "UA1234".into(), airline: "United Airlines".into(), status: Status::EnRoute, departure: Some(dep), arrival: Some(arr), position: None, live: true }],
            cached: false,
        }
    }

    /// [`sample`] half way through its flight now (for pictures): it left 90 minutes ago and lands
    /// in 90.
    pub(crate) fn sample_now() -> Found {
        let mut f = sample();
        let now = chrono::Utc::now();
        let at = |mins: i64, east_h: i32| Some((now + chrono::Duration::minutes(mins)).with_timezone(&FixedOffset::east_opt(east_h * 3600).unwrap()));
        let dep = f.flights[0].departure.as_mut().unwrap();
        dep.actual = at(-90, -6);
        dep.scheduled = at(-127, -6);
        let arr = f.flights[0].arrival.as_mut().unwrap();
        arr.estimated = at(90, -8);
        arr.scheduled = at(53, -8);
        f
    }

    #[test]
    fn offered_once_with_its_message() {
        offer(&Found { flights: vec![], cached: false });
        assert!(take().is_none(), "nothing found, no card");
        offer(&sample());
        assert!(take().is_some());
        assert!(take().is_none(), "taken once");
    }

    #[test]
    fn says_what_the_flight_is_doing() {
        let f = &sample().flights[0];
        assert_eq!(title(f, 0), "UA1234, in the air, 37 minutes late");
        assert_eq!(title(f, 2), "UA1234, in the air, 37 minutes late +2");
        let from: Vec<String> = end_lines(f.departure.as_ref().unwrap(), true).into_iter().map(|l| l.0).collect();
        assert_eq!(from, ["ORD Chicago", "2:42 PM", "Terminal 1, Gate B12"]);
        let to: Vec<String> = end_lines(f.arrival.as_ref().unwrap(), false).into_iter().map(|l| l.0).collect();
        assert_eq!(to, ["LAX Los Angeles", "5:07 PM", "Belt 5"], "local time at the airport it lands at");
    }

    #[test]
    fn the_track_shows_how_far_it_has_come() {
        let now = crate::flights::parse_time("2026-12-24T16:40-06:00").unwrap();
        let card = FlightCard::new(&sample(), 1.0, 560.0, now).unwrap();
        let p = card.progress.unwrap();
        assert!(p > 0.3 && p < 0.7, "about half way: {p}");
        assert!(card.flying);
        let mut cancelled = sample();
        cancelled.flights[0].status = Status::Cancelled;
        assert!(FlightCard::new(&cancelled, 1.0, 560.0, now).unwrap().progress.is_none());
    }
}
