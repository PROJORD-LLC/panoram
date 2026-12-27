//! Exact answers the computer already knows, given with no AI call (owner, Dec 23, 2026: the
//! exception to CLAUDE.md "One model decides"). After the router says an utterance is for Pano,
//! [`parse`] tries to read the WHOLE request as one of these: the time, the date or the day, the
//! time in a place, days until or since a day, a sum, a percentage or tip, a unit conversion, a
//! timer, or the battery. Only a full reading is answered here; anything partial, ambiguous or
//! with more in it ("what time is it and open Chrome") goes to the main model as it would
//! anyway. Facts that change (flights, currency rates, weather) are the AI's tools, not these.
//!
//! Each answer joins the conversation like any of Pano's replies, so the main model sees it, and
//! a follow-up such as "and in Tokyo?" is read here when it's complete with what was just
//! answered ([`Memory`]), or goes to the AI with the conversation.

pub mod algebra;
pub mod battery;
use crate::clock::timer;
pub mod dates;
pub mod math;
pub mod num;
pub mod parse;
pub mod say;
pub mod units;
pub mod zones;

use chrono::{DateTime, NaiveDate, NaiveDateTime, Offset, TimeZone, Utc};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// One exact request, read whole.
#[derive(Clone, Debug)]
pub enum Ask {
    Time,
    Date,
    Weekday,
    Year,
    Month,
    /// A zone, and the place as it's said back.
    TimeIn(zones::Zone, String),
    /// A day or time of day, and how it was said.
    Until(dates::Target, String),
    Since(dates::Target, String),
    Calc(f64),
    /// What percent one number is of another.
    Percent(f64),
    Tip { pct: f64, amount: f64, symbol: Option<&'static str> },
    Convert { n: f64, from: &'static units::Unit, to: &'static units::Unit },
    TimerSet(Duration),
    TimerLeft,
    TimerCancel,
    AlarmSet(crate::clock::parse::Said),
    /// The list of alarms and timers.
    AlarmList,
    AlarmCancel,
    Battery,
    Charging,
}

impl Ask {
    /// Its kind, for usage data and the log.
    pub fn kind(&self) -> &'static str {
        match self {
            Ask::Time => "time",
            Ask::Date => "date",
            Ask::Weekday => "weekday",
            Ask::Year => "year",
            Ask::Month => "month",
            Ask::TimeIn(..) => "time_in",
            Ask::Until(..) => "until",
            Ask::Since(..) => "since",
            Ask::Calc(_) => "calc",
            Ask::Percent(_) => "percent",
            Ask::Tip { .. } => "tip",
            Ask::Convert { .. } => "convert",
            Ask::TimerSet(_) => "timer_set",
            Ask::TimerLeft => "timer_left",
            Ask::TimerCancel => "timer_cancel",
            Ask::AlarmSet(_) => "alarm_set",
            Ask::AlarmList => "alarm_list",
            Ask::AlarmCancel => "alarm_cancel",
            Ask::Battery => "battery",
            Ask::Charging => "charging",
        }
    }
}

/// The time now, and the zone "here" is: the computer's own, or a set one (tests).
#[derive(Clone, Copy)]
pub struct Now {
    pub utc: DateTime<Utc>,
    pub here: Option<chrono_tz::Tz>,
}

impl Now {
    pub fn now() -> Now {
        Now { utc: Utc::now(), here: None }
    }

    /// The date and time here.
    pub fn local(&self) -> NaiveDateTime {
        match self.here {
            Some(tz) => self.utc.with_timezone(&tz).naive_local(),
            None => self.utc.with_timezone(&chrono::Local).naive_local(),
        }
    }

    /// The same moment, `utc`.
    pub fn at_utc(&self, utc: DateTime<Utc>) -> Now {
        Now { utc, here: self.here }
    }

    fn at(&self, z: zones::Zone) -> NaiveDateTime {
        match z {
            zones::Zone::Tz(tz) => self.utc.with_timezone(&tz).naive_local(),
            zones::Zone::Fixed(min) => self.utc.naive_utc() + chrono::Duration::minutes(min as i64),
        }
    }

    /// A local date and time here as UTC: the first of two at a clock change, and the first
    /// moment after a gap ("2:30 am" on the night the clocks go forward).
    pub(crate) fn to_utc(&self, local: NaiveDateTime) -> Option<DateTime<Utc>> {
        fn first<T: TimeZone>(tz: &T, l: NaiveDateTime) -> Option<DateTime<Utc>> {
            match tz.from_local_datetime(&l) {
                chrono::LocalResult::Single(t) => Some(t.with_timezone(&Utc)),
                chrono::LocalResult::Ambiguous(a, _) => Some(a.with_timezone(&Utc)),
                chrono::LocalResult::None => (1..=4).find_map(|k| tz.from_local_datetime(&(l + chrono::Duration::minutes(30 * k))).earliest()).map(|t| t.with_timezone(&Utc)),
            }
        }
        match self.here {
            Some(tz) => first(&tz, local),
            None => first(&chrono::Local, local),
        }
    }
}

/// What to do with an answer besides saying it: a timer to start.
#[derive(Debug, PartialEq)]
pub enum Then {
    Nothing,
    StartTimer(Duration),
}

/// An answer: what Pano says and shows, and anything to do after.
#[derive(Debug)]
pub struct Answer {
    pub text: String,
    pub then: Then,
}

/// The answer to `ask` in this language at `now`. Timers and the battery are read here; a
/// timer to start is returned in `then`, for the caller to start. None when it can't be said in
/// this language (the US kitchen units outside English).
pub fn answer(ask: &Ask, code: &str, now: Now) -> Option<Answer> {
    let local = now.local();
    let today = local.date();
    let text = match ask {
        Ask::Time => say::time(code, local.time()),
        Ask::Date => say::date(code, today),
        Ask::Weekday => say::weekday(code, today),
        Ask::Year => say::year(code, today),
        Ask::Month => say::month(code, today),
        Ask::TimeIn(z, place) => {
            let there = now.at(*z);
            let day = (there.date() - today).num_days();
            say::time_in(code, place, there.time(), there.date(), day)
        }
        Ask::Until(dates::Target::Clock(t), _) => {
            let mut at = today.and_time(*t);
            if at <= local {
                at += chrono::Duration::days(1);
            }
            let left = (now.to_utc(at)? - now.utc).to_std().ok()?;
            say::until_clock(code, left)
        }
        Ask::Until(t, said) => {
            let d = t.date(today, true)?;
            say::until(code, &said_back(code, t, said, d), (d - today).num_days())
        }
        Ask::Since(t, said) => {
            let d = t.date(today, false)?;
            say::since(code, &said_back(code, t, said, d), (today - d).num_days())
        }
        Ask::Calc(v) => say::calc(code, *v),
        Ask::Percent(v) => say::percent(code, *v),
        Ask::Tip { pct, amount, symbol } => say::tip(code, *pct, *amount, *symbol),
        Ask::Convert { n, from, to } => say::convert(code, *n, from, units::convert(*n, from, to), to)?,
        // Longer than a day, or more than the timers that can run: the AI says why it can't.
        Ask::TimerSet(d) if d.is_zero() || *d > timer::LONGEST || timer::count() >= timer::MOST => return None,
        Ask::TimerSet(d) => return Some(Answer { text: cap_first(say::timer_set(code, *d)), then: Then::StartTimer(*d) }),
        Ask::TimerLeft => say::timer_left(code, &timer::left()),
        // A ringing timer counts as one: cancelling stops the ring too.
        Ask::TimerCancel => {
            let rang = crate::chime::stop_ring();
            say::timer_cancelled(code, timer::cancel_all().max(usize::from(rang)))
        }
        Ask::AlarmSet(said) => crate::clock::set_said(said, crate::clock::lang_of(code), now),
        Ask::AlarmList => crate::clock::list_said(crate::clock::lang_of(code), now),
        Ask::AlarmCancel => {
            let rang = crate::chime::stop_ring();
            crate::clock::say::cancelled(code, crate::clock::alarm::cancel_all().max(usize::from(rang)))
        }
        Ask::Battery => say::battery(code, battery::read()),
        Ask::Charging => say::charging(code, battery::read()),
    };
    Some(Answer { text: cap_first(text), then: Then::Nothing })
}

/// How a day is said back: a holiday as it was said ("Christmas"), a date in this language's
/// words ("December 25", "el 25 de diciembre"), a weekday as its name.
fn said_back(code: &str, t: &dates::Target, said: &str, d: NaiveDate) -> String {
    match t {
        dates::Target::Weekday(_) if code == "es" => format!("el {}", say::weekday_name(code, d)),
        dates::Target::Weekday(_) => say::weekday_name(code, d).to_string(),
        dates::Target::Day { year, .. } => {
            if dates::is_holiday(code, said) {
                let s = said.trim();
                // An article before a holiday's name goes ("la navidad" is "Navidad").
                let s = ["el ", "la ", "le ", "il ", "o ", "a ", "the "].iter().find_map(|a| s.strip_prefix(a)).unwrap_or(s);
                return parse::title(s);
            }
            let dm = say::day_month(code, d);
            match (code, year) {
                ("en", Some(y)) => format!("{dm}, {y}"),
                ("en", None) => dm,
                ("es", y) => format!("el {dm}{}", y.map(|y| format!(" de {y}")).unwrap_or_default()),
                ("pt-BR", y) => format!("{dm}{}", y.map(|y| format!(" de {y}")).unwrap_or_default()),
                ("fr", y) => format!("le {dm}{}", y.map(|y| format!(" {y}")).unwrap_or_default()),
                ("it", y) => format!("il {dm}{}", y.map(|y| format!(" {y}")).unwrap_or_default()),
                ("hi", y) => format!("{dm}{}", y.map(|y| format!(" {y}")).unwrap_or_default()),
                (_, Some(y)) => format!("{y}年{dm}"),
                (_, None) => dm,
            }
        }
        dates::Target::Clock(_) => said.to_string(),
    }
}

/// The first letter in capitals (a line can start with a day's name: "el 31 de diciembre…").
pub(crate) fn cap_first(s: String) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) if f.is_lowercase() => f.to_uppercase().chain(c).collect(),
        _ => s,
    }
}

/// The last exact answer, for a follow-up: what was asked, in which language, and the line that
/// answered it (a follow-up counts only while that line is the last thing Pano said).
struct Memory {
    ask: Ask,
    code: &'static str,
    said: String,
    at: Instant,
}

static LAST: Mutex<Option<Memory>> = Mutex::new(None);

/// How long a follow-up can come after the answer.
const FOLLOW_UP: Duration = Duration::from_secs(120);

/// For the engine: the exact answer to what was said, when the whole of it is one. `pano_last`
/// is the last thing Pano said in this conversation, for a follow-up. The answer is remembered
/// for the next follow-up.
pub fn try_answer(said: &str, rewritten: Option<&str>, pano_last: Option<&str>) -> Option<(Ask, Answer)> {
    let lang = crate::lang::current();
    let code = lang.code;
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let prior = last.as_ref().filter(|m| m.code == code && m.at.elapsed() < FOLLOW_UP && pano_last.is_some_and(|p| p.trim() == m.said.trim())).map(|m| m.ask.clone());
    let cx = parse::Ctx { code, timer_running: timer::running(), last: prior.as_ref() };
    // What was said, then the router's own rewriting of it (which joins pieces said apart).
    let ask = parse::parse(said, &cx).or_else(|| rewritten.filter(|r| r.trim() != said.trim()).and_then(|r| parse::parse(r, &cx)))?;
    let a = answer(&ask, code, Now::now())?;
    *last = Some(Memory { ask: ask.clone(), code, said: a.text.clone(), at: Instant::now() });
    Some((ask, a))
}

/// The local date, time and time zone, for the AI with each request (it can't know the time
/// otherwise): "Wednesday, December 23, 2026, 12:34 PM, America/Chicago (UTC-06:00)".
pub fn now_for_ai() -> String {
    let now = chrono::Local::now();
    let off = now.offset().fix().local_minus_utc();
    let (sign, off) = if off < 0 { ('-', -off) } else { ('+', off) };
    let zone = zones::here_name().map(|n| format!("{n} ")).unwrap_or_default();
    format!("{}, {zone}(UTC{sign}{:02}:{:02})", now.format("%A, %B %-d, %Y, %-I:%M %p"), off / 3600, off / 60 % 60)
}

#[cfg(test)]
mod tests;
