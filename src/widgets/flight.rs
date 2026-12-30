//! A flight (flights.rs), in a panel under Pano's answer. Pano's line says what's happening; the
//! card carries what the line doesn't: a status chip in the site's status colours, where it leaves
//! from and lands, the track across the card's width filled as far as the flight has come (a dot
//! where it is now), and each end's local time, its scheduled time when that differs, and its gate
//! or belt. When a lookup finds several flights, the first shows; the chip says "+N" for the others
//! (Pano's answer covers them). It leaves with its message, like the list.

use super::{panel, text_in, text_px, At, Kind, Widget};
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

/// The chip's colour.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Tone {
    Good,
    Late,
    Off,
    Plain,
}

impl Tone {
    fn colour(self) -> [f32; 3] {
        match self {
            Tone::Good => look().green,
            Tone::Late => look().amber,
            Tone::Off => look().red,
            Tone::Plain => look().text,
        }
    }
}

/// The chip: a few words for where the flight stands, and its colour; "+N" for more flights.
fn chip(f: &Flight, more: usize) -> (String, Tone) {
    // The delay that matters now: the landing's once it has left, else the departure's.
    let end = if f.status.in_the_air() || f.status == Status::Arrived { f.arrival.as_ref() } else { f.departure.as_ref() };
    let delay = end.and_then(|e| e.delay_minutes).unwrap_or(0);
    let (words, tone) = match f.status {
        Status::Cancelled => ("Cancelled".to_string(), Tone::Off),
        Status::Diverted => ("Diverted".to_string(), Tone::Off),
        Status::Unknown => ("Status unknown".to_string(), Tone::Plain),
        _ if delay > 0 => (format!("{delay} min late"), Tone::Late),
        _ if delay < 0 => (format!("{} min early", -delay), Tone::Good),
        Status::Arrived => ("Landed".to_string(), Tone::Good),
        _ if !f.live => ("Scheduled".to_string(), Tone::Plain),
        _ => ("On time".to_string(), Tone::Good),
    };
    (if more > 0 { format!("{words} +{more}") } else { words }, tone)
}

/// One end's place: the airport's code and city.
fn place(e: &End) -> String {
    if e.city.is_empty() {
        e.airport.clone()
    } else {
        format!("{} {}", e.airport, e.city)
    }
}

/// One end's details: its local time, its scheduled time when that differs, its gate (or belt).
fn details(e: &End, leaves: bool) -> Vec<(String, bool)> {
    let mut lines = Vec::new();
    if let Some(t) = e.best() {
        lines.push((clock(t), false));
        if let Some(s) = e.scheduled.filter(|s| clock(*s) != clock(t)) {
            lines.push((format!("Scheduled {}", clock(s)), true));
        }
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

fn line(text: &str, dim: bool, w: f32, d: f32) -> TextBlock {
    layout(&[(text, dim, 1)], TEXT_PX * d, LINE * d, w, &[])
}

/// One end: its place, then its details, a line each (so the landing end's lines can sit right).
struct EndLines {
    place: TextBlock,
    details: Vec<TextBlock>,
}

impl EndLines {
    fn new(e: &End, leaves: bool, w: f32, d: f32) -> EndLines {
        EndLines { place: line(&place(e), false, w, d), details: details(e, leaves).iter().map(|(t, dim)| line(t, *dim, w, d)).collect() }
    }

    fn w(&self) -> f32 {
        self.details.iter().map(|b| b.w as f32).fold(self.place.w as f32, f32::max)
    }
}

pub struct FlightCard {
    dpi: f32,
    chip: TextBlock,
    tone: Tone,
    from: Option<EndLines>,
    to: Option<EndLines>,
    /// How far it has come (0 to 1), None when it hasn't left (or it's cancelled).
    progress: Option<f32>,
    /// Whether it's in the air now: the dot shows where.
    flying: bool,
    w: f32,
    h: f32,
    /// What a pack drawing it is handed.
    pack: serde_json::Value,
}

impl FlightCard {
    /// The first flight found, laid out within `max_w` (the bubble's room), at `now`.
    pub fn new(found: &Found, dpi: f32, max_w: f32, now: DateTime<FixedOffset>) -> Option<FlightCard> {
        let f = found.flights.first()?;
        let d = dpi;
        let pad = PAD * d;
        let inner = (max_w - 2.0 * pad).max(MIN_TEXT_W * d);
        let (words, tone) = chip(f, found.flights.len() - 1);
        let chip = line(&words, false, inner - 2.0 * pad, d);
        let col = ((inner - GAP * d) / 2.0).max(MIN_TEXT_W * d / 2.0);
        let from = f.departure.as_ref().map(|e| EndLines::new(e, true, col, d));
        let to = f.arrival.as_ref().map(|e| EndLines::new(e, false, col, d));
        let cols_w = from.as_ref().map_or(0.0, EndLines::w) + to.as_ref().map_or(0.0, EndLines::w) + GAP * d;
        let w = cols_w.max(chip.w as f32 + 2.0 * pad).max(BLOCK_W * d - 2.0 * pad).min(inner);
        let rows = from.as_ref().map_or(0, |e| e.details.len()).max(to.as_ref().map_or(0, |e| e.details.len()));
        let h = Self::details_y(d) + rows as f32 * LINE * d + 2.0 * pad;
        let progress = if f.status == Status::Cancelled { None } else { f.progress(now).map(|p| p as f32) };
        let tone_n = match tone {
            Tone::Good => 28,
            Tone::Late => 31,
            Tone::Off => 29,
            Tone::Plain => 0,
        };
        let end = |e: &End, leaves: bool| serde_json::json!({ "place": place(e), "details": details(e, leaves).into_iter().map(|(t, dim)| serde_json::json!({ "text": t, "dim": dim })).collect::<Vec<_>>() });
        let pack = serde_json::json!({
            "chip": words,
            "tone": tone_n,
            "from": f.departure.as_ref().map(|e| end(e, true)),
            "to": f.arrival.as_ref().map(|e| end(e, false)),
            "progress": progress,
            "flying": f.status.in_the_air(),
        });
        Some(FlightCard { dpi, chip, tone, from, to, progress, flying: f.status.in_the_air(), w, h, pack })
    }

    /// The rows, from the panel's inside top: the chip, the places, the track, the details.
    fn places_y(d: f32) -> f32 {
        LINE * d + HALF * d
    }
    fn track_mid(d: f32) -> f32 {
        Self::places_y(d) + LINE * d + GAP * d / 2.0
    }
    fn details_y(d: f32) -> f32 {
        Self::places_y(d) + LINE * d + GAP * d
    }
}

impl Widget for FlightCard {
    fn kind(&self) -> Kind {
        Kind::Flight
    }

    fn size(&self) -> (f32, f32) {
        (self.w + 2.0 * PAD * self.dpi, self.h)
    }

    fn pack_data(&self) -> Option<serde_json::Value> {
        Some(self.pack.clone())
    }

    /// A pixel of the panel: the chip, the two ends at either side, the track across between.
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
        // The chip: a pill of its colour, faint, with its words in the colour.
        let (cw, lh) = (self.chip.w as f32 + 2.0 * pad, LINE * d);
        if y < lh {
            if x < cw {
                let cover = (super::rounded(x, y, cw, lh, lh / 2.0) + 0.5).clamp(0.0, 1.0);
                if cover > 0.0 {
                    over(c, a, self.tone.colour(), look().panel * 2.0 * cover * k);
                    text_in(&self.chip, x - pad, y, self.tone.colour(), c, a, k);
                }
            }
            return;
        }
        // Each end: the leaving one at the left, the landing one's lines each at the right.
        let mut draw = |e: &EndLines, right: bool| {
            let at_x = |b: &TextBlock| if right { inner - b.w as f32 } else { 0.0 };
            text_px(&e.place, x - at_x(&e.place), y - Self::places_y(d), c, a, k);
            for (i, b) in e.details.iter().enumerate() {
                text_px(b, x - at_x(b), y - Self::details_y(d) - i as f32 * LINE * d, c, a, k);
            }
        };
        if let Some(e) = &self.from {
            draw(e, false);
        }
        if let Some(e) = &self.to {
            draw(e, true);
        }
        // The track across the card, and where it is now: a dot, TRACK out each side of the line.
        let (th, mid) = (TRACK * d, Self::track_mid(d));
        super::player::track_px(x, y - (mid - th / 2.0), inner, th, self.progress, c, a, k);
        if let (true, Some(p)) = (self.flying, self.progress) {
            let r = th * 1.5;
            let cx = r + p * (inner - 2.0 * r);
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
    fn the_card_carries_what_the_line_doesnt() {
        let f = &sample().flights[0];
        assert_eq!(chip(f, 0), ("37 min late".to_string(), Tone::Late));
        assert_eq!(chip(f, 2).0, "37 min late +2");
        let from = f.departure.as_ref().unwrap();
        assert_eq!(place(from), "ORD Chicago");
        let d: Vec<String> = details(from, true).into_iter().map(|l| l.0).collect();
        assert_eq!(d, ["2:42 PM", "Scheduled 2:05 PM", "Terminal 1, Gate B12"]);
        let d: Vec<String> = details(f.arrival.as_ref().unwrap(), false).into_iter().map(|l| l.0).collect();
        assert_eq!(d, ["5:07 PM", "Scheduled 4:30 PM", "Belt 5"], "local time at the airport it lands at");
        let mut cancelled = f.clone();
        cancelled.status = Status::Cancelled;
        assert_eq!(chip(&cancelled, 0).1, Tone::Off);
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
