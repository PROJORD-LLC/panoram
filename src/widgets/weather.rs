//! A forecast (weather.rs), in a panel under Pano's answer. Pano's line says the weather; the
//! card carries the rest at a glance: the sky now, drawn, beside the temperature (twice the text
//! size, as the timer's clock) over the place and the sky in words, then the coming days, each its
//! name, its sky and its high and low (the low dim), as many as fit across, and MET Norway's credit.
//! Temperatures are in this computer's units. It leaves with its message, like the list.

use super::{panel, text_px, At, Kind, Widget};
use crate::bar_style::{look, BLOCK_W, CLOCK_LINE, CLOCK_PX, CLOCK_RING, GAP, HALF, ICON, LINE, MIN_TEXT_W, PAD, TEXT_PX};
use crate::overlay::{layout, over, TextBlock};
use crate::weather::{degrees, Forecast, Sky};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[cfg(not(test))]
static OFFERED: Mutex<Option<(Instant, Forecast)>> = Mutex::new(None);

// Tests run side by side, each offering and taking on its own thread.
#[cfg(test)]
thread_local! {
    static OFFERED: Mutex<Option<(Instant, Forecast)>> = const { Mutex::new(None) };
}

#[cfg(not(test))]
fn offered<R>(f: impl FnOnce(&mut Option<(Instant, Forecast)>) -> R) -> Option<R> {
    OFFERED.lock().ok().map(|mut o| f(&mut o))
}

#[cfg(test)]
fn offered<R>(f: impl FnOnce(&mut Option<(Instant, Forecast)>) -> R) -> Option<R> {
    OFFERED.with(|o| o.lock().ok().map(|mut o| f(&mut o)))
}

/// A forecast, to show with the next message Pano puts up (as the list's items).
pub fn offer(w: &Forecast) {
    offered(|o| *o = Some((Instant::now(), w.clone())));
}

/// What was offered for the message going up now, once; one offered long ago is dropped.
pub fn take() -> Option<Forecast> {
    let (at, w) = offered(|o| o.take())??;
    (at.elapsed() < Duration::from_secs(5)).then_some(w)
}

fn line(text: &str, dim: bool, w: f32, d: f32) -> TextBlock {
    layout(&[(text, dim, 1)], TEXT_PX * d, LINE * d, w, &[])
}

/// "Partly cloudy".
fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// One coming day: its name, its sky (drawn) and its high, with its low dim beside it.
struct DayCol {
    name: TextBlock,
    sky: Sky,
    high: TextBlock,
    low: TextBlock,
}

impl DayCol {
    fn w(&self) -> f32 {
        (self.name.w as f32).max(self.high.w as f32 + HALF + self.low.w as f32).max(ICON)
    }
}

pub struct WeatherCard {
    dpi: f32,
    sky: Sky,
    night: bool,
    temp: TextBlock,
    /// "Chicago · Partly cloudy".
    place: TextBlock,
    days: Vec<DayCol>,
    credit: TextBlock,
    /// The credit sits at the right of the place's line when both fit, else on a line of its own.
    credit_own_line: bool,
    /// The inside's width and height (the panel's padding not included).
    w: f32,
    h: f32,
    /// What a pack drawing it is handed.
    pack: serde_json::Value,
}

impl WeatherCard {
    /// A forecast laid out within `max_w` (the bubble's room), in °F when `fahrenheit`.
    pub fn new(fc: &Forecast, dpi: f32, max_w: f32, fahrenheit: bool) -> WeatherCard {
        let d = dpi;
        let pad = PAD * d;
        let inner = (max_w - 2.0 * pad).max(MIN_TEXT_W * d);
        let lead = (CLOCK_RING + GAP) * d;
        let text_w = (inner - lead).max(MIN_TEXT_W * d);
        let temp = layout(&[(degrees(fc.now.temp_c, fahrenheit).as_str(), false, 1)], CLOCK_PX * d, CLOCK_LINE * d, text_w, &[]);
        let words = capital(&fc.now.words);
        let place_text = match (fc.place.name.is_empty(), words.is_empty()) {
            (false, false) => format!("{} · {words}", fc.place.name),
            (false, true) => fc.place.name.clone(),
            _ => words,
        };
        let credit = line(&fc.credit, true, inner, d);
        let place = line(&place_text, false, text_w, d);
        let credit_own_line = lead + place.w as f32 + GAP * d + credit.w as f32 > inner;
        // The coming days: as many as fit across at their own widths with a gap between, up to 5.
        let mut days = Vec::new();
        let mut used = 0.0;
        for (i, day) in fc.days.iter().take(5).enumerate() {
            let name = if i == 0 { "Today".to_string() } else { day.date.format("%a").to_string() };
            let col = DayCol {
                name: line(&name, false, inner, d),
                sky: day.sky,
                high: line(&degrees(day.high_c, fahrenheit), false, inner, d),
                low: line(&degrees(day.low_c, fahrenheit), true, inner, d),
            };
            let need = col.w() + if days.is_empty() { 0.0 } else { GAP * d };
            if used + need > inner {
                break;
            }
            used += need;
            days.push(col);
        }
        let top_w = lead + (temp.w as f32).max(place.w as f32) + if credit_own_line { 0.0 } else { GAP * d + credit.w as f32 };
        let w = top_w.max(used).max(credit.w as f32).max(BLOCK_W * d - 2.0 * pad).min(inner);
        let top_h = ((temp.h + place.h) as f32).max(CLOCK_RING * d);
        let days_h = if days.is_empty() { 0.0 } else { GAP * d + 2.0 * LINE * d + ICON * d };
        let h = top_h + days_h + if credit_own_line { HALF * d + LINE * d } else { 0.0 };
        let pack = serde_json::json!({
            "temp": degrees(fc.now.temp_c, fahrenheit),
            "place": place_text,
            "credit": fc.credit,
            "sky": fc.now.sky.index(),
            "night": fc.now.night,
            "days": fc.days.iter().take(5).enumerate().map(|(i, day)| serde_json::json!({
                "name": if i == 0 { "Today".to_string() } else { day.date.format("%a").to_string() },
                "sky": day.sky.index(),
                "high": degrees(day.high_c, fahrenheit),
                "low": degrees(day.low_c, fahrenheit),
            })).collect::<Vec<_>>(),
        });
        WeatherCard { dpi, sky: fc.now.sky, night: fc.now.night, temp, place, days, credit, credit_own_line, w, h, pack }
    }

    fn top_h(&self) -> f32 {
        ((self.temp.h + self.place.h) as f32).max(CLOCK_RING * self.dpi)
    }
}

/// Coverage of a signed distance (negative inside), soft over one pixel.
fn cover(dist: f32) -> f32 {
    (0.5 - dist).clamp(0.0, 1.0)
}

/// Distance from (x, y) to the segment a to b.
fn seg(x: f32, y: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let (dx, dy) = (bx - ax, by - ay);
    let t = (((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy).max(1e-6)).clamp(0.0, 1.0);
    (x - ax - t * dx).hypot(y - ay - t * dy)
}

/// A pixel of a sky picture in a square of side `s`, (x, y) from its top left. The sun or moon,
/// a cloud over it, and under the cloud what falls: rain in the link blue, snow in the words'
/// colour, a bolt in amber; fog is three soft lines. Colours from the style set.
pub(crate) fn sky_px(sky: Sky, night: bool, x: f32, y: f32, s: f32, c: &mut [f32; 3], a: &mut f32, k: f32) {
    let (u, v) = (x / s, y / s);
    if !(0.0..1.0).contains(&u) || !(0.0..1.0).contains(&v) {
        return;
    }
    let px = 1.0 / s;
    let l = look();
    // The sun (a disc and its rays) or the moon (a disc with a bite out of it), at (cx, cy), radius r.
    let body = |cx: f32, cy: f32, r: f32, c: &mut [f32; 3], a: &mut f32| {
        let dist = (u - cx).hypot(v - cy);
        if night {
            let bite = (u - cx - r * 0.55).hypot(v - cy + r * 0.35);
            let d = (dist - r).max(r * 0.85 - bite);
            over(c, a, l.text, cover(d / px) * k);
        } else {
            over(c, a, l.amber, cover((dist - r) / px) * k);
            let ang = (v - cy).atan2(u - cx);
            let spoke = (ang * 4.0 / std::f32::consts::PI).round() * std::f32::consts::PI / 4.0;
            let (sx, sy) = (spoke.cos(), spoke.sin());
            let ray = seg(u, v, cx + sx * r * 1.35, cy + sy * r * 1.35, cx + sx * r * 1.75, cy + sy * r * 1.75) - r * 0.12;
            over(c, a, l.amber, cover(ray / px) * k);
        }
    };
    // A cloud: three round tops on a flat, rounded base, at an offset (ox, oy) and scale (z).
    let cloud = |ox: f32, oy: f32, z: f32, c: &mut [f32; 3], a: &mut f32| {
        let (cu, cv) = ((u - ox) / z, (v - oy) / z);
        let tops = [(0.34, 0.56, 0.16), (0.52, 0.44, 0.22), (0.70, 0.56, 0.15)];
        let mut d = tops.iter().map(|(x, y, r)| (cu - x).hypot(cv - y) - r).fold(f32::MAX, f32::min);
        let base = super::rounded(cu - 0.18, cv - 0.48, 0.67, 0.24, 0.12);
        d = d.min(-base);
        over(c, a, l.text, cover(d * z / px) * k);
    };
    match sky {
        Sky::Clear => body(0.5, 0.5, 0.22, c, a),
        Sky::PartlyCloudy => {
            body(0.36, 0.36, 0.17, c, a);
            cloud(0.1, 0.16, 0.85, c, a);
        }
        Sky::Cloudy => cloud(0.0, 0.05, 1.0, c, a),
        Sky::Fog => {
            for (i, row) in [0.38, 0.52, 0.66].iter().enumerate() {
                let inset = if i == 1 { 0.12 } else { 0.2 };
                let d = seg(u, v, inset, *row, 1.0 - inset, *row) - 0.035;
                over(c, a, l.text, cover(d / px) * l.dim * k);
            }
        }
        Sky::Rain | Sky::Sleet | Sky::Snow | Sky::Thunder => {
            cloud(0.0, -0.1, 1.0, c, a);
            let fall = [0.36, 0.52, 0.68];
            match sky {
                Sky::Thunder => {
                    let bolt = [(0.56, 0.62), (0.44, 0.78), (0.54, 0.78), (0.46, 0.94)];
                    let d = bolt.windows(2).map(|p| seg(u, v, p[0].0, p[0].1, p[1].0, p[1].1)).fold(f32::MAX, f32::min) - 0.035;
                    over(c, a, l.amber, cover(d / px) * k);
                }
                _ => {
                    for (i, fx) in fall.iter().enumerate() {
                        let snow = sky == Sky::Snow || (sky == Sky::Sleet && i == 1);
                        if snow {
                            let d = (u - fx).hypot(v - 0.8) - 0.05;
                            over(c, a, l.text, cover(d / px) * k);
                        } else {
                            let d = seg(u, v, fx + 0.04, 0.7, fx - 0.04, 0.88) - 0.03;
                            over(c, a, l.link, cover(d / px) * k);
                        }
                    }
                }
            }
        }
    }
}

impl Widget for WeatherCard {
    fn kind(&self) -> Kind {
        Kind::Weather
    }

    fn pack_data(&self) -> Option<serde_json::Value> {
        Some(self.pack.clone())
    }

    fn size(&self) -> (f32, f32) {
        let pad = PAD * self.dpi;
        (self.w + 2.0 * pad, self.h + 2.0 * pad)
    }

    /// A pixel of the panel: the sky and the temperature over the place, then the days across.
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
        let top_h = self.top_h();
        if y < top_h {
            let size = CLOCK_RING * d;
            if x < size {
                sky_px(self.sky, self.night, x, y - (top_h - size) / 2.0, size, c, a, k);
                return;
            }
            let tx = x - (CLOCK_RING + GAP) * d;
            let top = (top_h - (self.temp.h + self.place.h) as f32) / 2.0;
            text_px(&self.temp, tx, y - top, c, a, k);
            let py = y - top - self.temp.h as f32;
            text_px(&self.place, tx, py, c, a, k);
            if !self.credit_own_line {
                text_px(&self.credit, x - (inner - self.credit.w as f32), py, c, a, k);
            }
            return;
        }
        let mut y = y - top_h;
        if !self.days.is_empty() {
            y -= GAP * d;
            if y < 0.0 {
                return;
            }
            // Columns spread evenly across the panel, each centred in its share.
            let share = inner / self.days.len() as f32;
            let i = ((x / share) as usize).min(self.days.len() - 1);
            let col = &self.days[i];
            let mid = share * (i as f32 + 0.5);
            let centred = |bw: f32| x - (mid - bw / 2.0);
            let (row1, row2) = (LINE * d, LINE * d + ICON * d);
            if y < row1 {
                text_px(&col.name, centred(col.name.w as f32), y, c, a, k);
            } else if y < row2 {
                let s = ICON * d;
                sky_px(col.sky, false, centred(s), y - row1, s, c, a, k);
            } else if y < row2 + LINE * d {
                let both = col.high.w as f32 + HALF * d + col.low.w as f32;
                let left = mid - both / 2.0;
                text_px(&col.high, x - left, y - row2, c, a, k);
                text_px(&col.low, x - left - col.high.w as f32 - HALF * d, y - row2, c, a, k);
            }
            y -= row2 + LINE * d;
        }
        if self.credit_own_line {
            text_px(&self.credit, x - (inner - self.credit.w as f32), y - HALF * d, c, a, k);
        }
    }

    /// Drawn once with its message.
    fn moving(&self, _reduce: bool) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::weather::tests::sample;

    #[test]
    fn offered_once_with_its_message() {
        offer(&sample());
        assert!(take().is_some());
        assert!(take().is_none(), "taken once");
    }

    #[test]
    fn as_many_days_as_fit_and_the_credit_always_shows() {
        let wide = WeatherCard::new(&sample(), 1.0, 560.0, true);
        assert_eq!(wide.days.len(), 5);
        assert_eq!(wide.temp.w > 0, true);
        let narrow = WeatherCard::new(&sample(), 1.0, 200.0, false);
        assert!(narrow.days.len() < 5, "{}", narrow.days.len());
        assert!(narrow.credit_own_line, "no room beside the place");
        for dpi in [1.0, 1.5, 2.0] {
            for room in [200.0, 360.0, 560.0, 900.0] {
                let card = WeatherCard::new(&sample(), dpi, room * dpi, false);
                assert!(card.size().0 <= (room * dpi).max(MIN_TEXT_W * dpi + 2.0 * PAD * dpi) + 0.5, "{dpi} {room}: {:?}", card.size());
                assert!(card.credit.w > 0);
            }
        }
    }

    #[test]
    fn every_sky_draws_something_in_its_square() {
        for sky in [Sky::Clear, Sky::PartlyCloudy, Sky::Cloudy, Sky::Fog, Sky::Rain, Sky::Sleet, Sky::Snow, Sky::Thunder] {
            for night in [false, true] {
                let mut lit = 0;
                for j in 0..40 {
                    for i in 0..40 {
                        let (mut c, mut a) = ([0.0; 3], 0.0);
                        sky_px(sky, night, i as f32, j as f32, 40.0, &mut c, &mut a, 1.0);
                        if a > 0.5 {
                            lit += 1;
                        }
                    }
                }
                assert!(lit > 40, "{sky:?} night {night}: {lit} pixels");
            }
        }
    }
}
