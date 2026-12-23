//! Alarms: a time of day, once on a date or repeating (every day, on some days of the week, each
//! month, each year), with an optional label. They ring like a timer that ends (clock `rang`),
//! while Pano is asleep too, and are kept in clock.json (store.rs).
//!
//! - Times are the computer's own, in its time zone: a repeating alarm keeps its time of day
//!   when the clocks change. A time the clocks skip ("2:30 am" the night they go forward) rings
//!   at the first moment after; a time they pass twice rings the first time.
//! - The 29th, 30th or 31st of a month that has fewer days rings on its last day, so a monthly
//!   alarm on the 31st rings on April 30, and a yearly one on February 29 rings on February 28
//!   outside leap years.
//! - Panoram has to be running to ring. Where the system lets it, the next alarm also wakes the
//!   computer from sleep ([`super::wake`]).

use crate::exact::Now;
use chrono::{DateTime, Datelike, NaiveDate, NaiveTime, Utc, Weekday};
use std::sync::Mutex;
use std::time::Duration;

/// How many alarms can be set.
pub const MOST: usize = 50;
/// An alarm found this late (the computer was asleep or Panoram closed) doesn't ring.
pub const MISSED: Duration = Duration::from_secs(30 * 60);

/// Days of the week, Monday the lowest bit.
pub const WEEKDAYS: u8 = 0b001_1111;
pub const WEEKENDS: u8 = 0b110_0000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Repeat {
    Once(NaiveDate),
    Daily,
    /// These days of the week ([`WEEKDAYS`], [`WEEKENDS`], or any).
    Days(u8),
    /// This day of each month.
    Monthly(u32),
    /// This month and day of each year.
    Yearly(u32, u32),
}

fn last_day(year: i32, month: u32) -> u32 {
    (28..=31).rev().find(|d| NaiveDate::from_ymd_opt(year, month, *d).is_some()).unwrap_or(28)
}

impl Repeat {
    /// Whether it rings on this date.
    pub fn on(&self, d: NaiveDate) -> bool {
        match *self {
            Repeat::Once(date) => d == date,
            Repeat::Daily => true,
            Repeat::Days(mask) => mask & (1 << d.weekday().num_days_from_monday()) != 0,
            Repeat::Monthly(day) => d.day() == day.min(last_day(d.year(), d.month())),
            Repeat::Yearly(month, day) => d.month() == month && d.day() == day.min(last_day(d.year(), month)),
        }
    }
}

/// The bit for a weekday in [`Repeat::Days`].
pub fn day_bit(w: Weekday) -> u8 {
    1 << w.num_days_from_monday()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Alarm {
    pub id: u64,
    pub at: NaiveTime,
    pub repeat: Repeat,
    pub label: Option<String>,
    /// The language it was set in: it's said in it.
    pub lang: &'static str,
    /// When it rings next.
    pub next: DateTime<Utc>,
}

/// What to set: from the words said (parse.rs) or the main model's tool.
#[derive(Clone, Debug, PartialEq)]
pub struct Spec {
    pub at: NaiveTime,
    pub repeat: Repeat,
    pub label: Option<String>,
}

/// When an alarm at `at` rings next after `now`, in `now`'s zone.
pub fn next_ring(at: NaiveTime, repeat: &Repeat, now: Now) -> Option<DateTime<Utc>> {
    // From yesterday, in case the zone's date is behind; a yearly alarm comes within 366 days.
    let start = now.local().date() - chrono::Duration::days(1);
    (0..=368).map(|k| start + chrono::Duration::days(k)).filter(|d| repeat.on(*d)).filter_map(|d| now.to_utc(d.and_time(at))).find(|t| *t > now.utc)
}

static ALARMS: Mutex<Vec<Alarm>> = Mutex::new(Vec::new());

fn alarms() -> std::sync::MutexGuard<'static, Vec<Alarm>> {
    ALARMS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Every alarm, the soonest first.
pub fn all() -> Vec<Alarm> {
    let mut v = alarms().clone();
    v.sort_by_key(|a| a.next);
    v
}

/// The alarms kept from before a restart.
pub(super) fn restore(kept: Vec<Alarm>) {
    *alarms() = kept;
}

/// Why an alarm wasn't set.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NotSet {
    /// The date and time have passed.
    Past,
    TooMany,
}

/// Sets an alarm. Returns it, with when it rings first.
pub fn set(spec: Spec, lang: &'static str, now: Now) -> Result<Alarm, NotSet> {
    let label = spec.label.map(|l| l.trim().to_string()).filter(|l| !l.is_empty());
    let next = next_ring(spec.at, &spec.repeat, now).ok_or(NotSet::Past)?;
    let a = {
        let mut list = alarms();
        if list.len() >= MOST {
            return Err(NotSet::TooMany);
        }
        let id = list.iter().map(|a| a.id).max().unwrap_or(0) + 1;
        let a = Alarm { id, at: spec.at, repeat: spec.repeat, label, lang, next };
        list.push(a.clone());
        a
    };
    super::schedule("alarm", super::secs(a.next));
    changed();
    Ok(a)
}

/// Deletes one alarm. False when there's none with that number.
pub fn cancel(id: u64) -> bool {
    let gone: Vec<Alarm> = {
        let mut list = alarms();
        let (gone, kept) = std::mem::take(&mut *list).into_iter().partition(|a| a.id == id);
        *list = kept;
        gone
    };
    for a in &gone {
        super::unschedule("alarm", super::secs(a.next));
    }
    if !gone.is_empty() {
        changed();
    }
    !gone.is_empty()
}

/// Deletes every alarm. Returns how many there were.
pub fn cancel_all() -> usize {
    let gone = std::mem::take(&mut *alarms());
    for a in &gone {
        super::unschedule("alarm", super::secs(a.next));
    }
    if !gone.is_empty() {
        changed();
    }
    gone.len()
}

fn changed() {
    crate::overlay::wake();
    super::store::save();
    super::wake::at(all().first().map(|a| a.next));
}

/// The alarms due at `now` (the scheduler rang "alarm", [`super::fired`]): each moves to its
/// next time, held again by the scheduler; one set once is gone after. Returns those to say,
/// leaving out any found more than [`MISSED`] late.
pub(super) fn due(now: Now) -> Vec<Alarm> {
    move_on(now, Duration::ZERO)
}

/// At start: alarms whose time passed more than [`MISSED`] ago, while Panoram was closed, move
/// on without ringing. Those within it stay held, so the scheduler rings them now.
pub(super) fn skip_missed(now: Now) {
    move_on(now, MISSED);
}

/// Moves on every alarm due `after` or longer before `now`. Returns those within [`MISSED`].
fn move_on(now: Now, after: Duration) -> Vec<Alarm> {
    let mut rings = vec![];
    let mut moved = vec![];
    {
        let mut list = alarms();
        list.retain_mut(|a| {
            let late = (now.utc - a.next).to_std().unwrap_or_default();
            if a.next > now.utc || late < after {
                return true;
            }
            moved.push(a.next);
            if late <= MISSED {
                rings.push(a.clone());
            } else {
                crate::logs::append("clock", &format!("alarm {} passed while Panoram couldn't ring it", a.id));
            }
            match next_ring(a.at, &a.repeat, now) {
                Some(n) if !matches!(a.repeat, Repeat::Once(_)) => {
                    a.next = n;
                    super::schedule("alarm", super::secs(n));
                    true
                }
                _ => false,
            }
        });
    }
    for at in &moved {
        // Usually already taken by the scheduler when it rang; at start, still held.
        super::unschedule("alarm", super::secs(*at));
    }
    if !moved.is_empty() {
        changed();
    }
    rings
}

/// At start: each alarm still ahead is held by the scheduler exactly once, whatever it kept.
pub(super) fn hold_all(now: Now) {
    for a in all().into_iter().filter(|a| a.next > now.utc) {
        super::unschedule("alarm", super::secs(a.next));
        super::schedule("alarm", super::secs(a.next));
    }
    super::wake::at(all().first().map(|a| a.next));
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn ny(y: i32, m: u32, d: u32, h: u32, min: u32) -> Now {
        let tz = chrono_tz::America::New_York;
        Now { utc: tz.with_ymd_and_hms(y, m, d, h, min, 0).unwrap().with_timezone(&Utc), here: Some(tz) }
    }

    fn local(now: Now, t: DateTime<Utc>) -> String {
        t.with_timezone(&now.here.unwrap()).format("%a %Y-%m-%d %H:%M").to_string()
    }

    fn hm(h: u32, m: u32) -> NaiveTime {
        NaiveTime::from_hms_opt(h, m, 0).unwrap()
    }

    #[test]
    fn next_times() {
        // Wednesday, December 23, 2026, 10:00 in New York.
        let now = ny(2026, 12, 23, 10, 0);
        let next = |at, r| local(now, next_ring(at, &r, now).unwrap());
        assert_eq!(next(hm(7, 0), Repeat::Daily), "Thu 2026-12-24 07:00");
        assert_eq!(next(hm(11, 0), Repeat::Daily), "Wed 2026-12-23 11:00");
        // Weekdays from Wednesday evening: Thursday; weekends: Saturday.
        let eve = ny(2026, 12, 23, 20, 0);
        assert_eq!(local(eve, next_ring(hm(7, 0), &Repeat::Days(WEEKDAYS), eve).unwrap()), "Thu 2026-12-24 07:00");
        assert_eq!(next(hm(7, 0), Repeat::Days(WEEKENDS)), "Sat 2026-12-26 07:00");
        let fri = ny(2026, 12, 25, 8, 0);
        assert_eq!(local(fri, next_ring(hm(7, 0), &Repeat::Days(WEEKDAYS), fri).unwrap()), "Mon 2026-12-28 07:00");
        assert_eq!(next(hm(9, 0), Repeat::Once(NaiveDate::from_ymd_opt(2027, 3, 3).unwrap())), "Wed 2027-03-03 09:00");
        assert_eq!(next_ring(hm(9, 0), &Repeat::Once(NaiveDate::from_ymd_opt(2026, 12, 23).unwrap()), now), None);
        // The 31st each month: January 31, then February 28 (no 31st), then March 31.
        let mut t = now;
        let mut seen = vec![];
        for _ in 0..3 {
            let n = next_ring(hm(9, 0), &Repeat::Monthly(31), t).unwrap();
            seen.push(local(now, n));
            t = t.at_utc(n);
        }
        assert_eq!(seen, ["Thu 2026-12-31 09:00", "Sun 2027-01-31 09:00", "Sun 2027-02-28 09:00"]);
        // February 29 each year: the 28th in 2027, the 29th in 2028.
        let leap = Repeat::Yearly(2, 29);
        let first = next_ring(hm(8, 0), &leap, now).unwrap();
        assert_eq!(local(now, first), "Sun 2027-02-28 08:00");
        assert_eq!(local(now, next_ring(hm(8, 0), &leap, now.at_utc(first)).unwrap()), "Tue 2028-02-29 08:00");
        assert_eq!(next(hm(8, 0), Repeat::Yearly(6, 4)), "Fri 2027-06-04 08:00");
    }

    /// A repeating alarm keeps its time of day across the clock changes, and a time the clocks
    /// skip rings at the first moment after.
    #[test]
    fn daylight_saving() {
        // New York goes forward on March 14, 2027 (2:00 becomes 3:00) and back on November 7.
        let before = ny(2027, 3, 13, 12, 0);
        let mut t = before;
        let mut seen = vec![];
        for _ in 0..3 {
            let n = next_ring(hm(7, 0), &Repeat::Daily, t).unwrap();
            seen.push(local(before, n));
            t = t.at_utc(n);
        }
        assert_eq!(seen, ["Sun 2027-03-14 07:00", "Mon 2027-03-15 07:00", "Tue 2027-03-16 07:00"]);
        // 7:00 local is 12:00 UTC in winter and 11:00 UTC in summer.
        let first = next_ring(hm(7, 0), &Repeat::Daily, ny(2027, 3, 13, 12, 0)).unwrap();
        assert_eq!(first.format("%H:%M").to_string(), "11:00");
        // 2:30 doesn't exist on March 14: it rings at 3:00.
        let skipped = next_ring(hm(2, 30), &Repeat::Once(NaiveDate::from_ymd_opt(2027, 3, 14).unwrap()), before).unwrap();
        assert_eq!(local(before, skipped), "Sun 2027-03-14 03:00");
        // 1:30 happens twice on November 7: it rings the first time (still on summer time).
        let fall = ny(2027, 11, 6, 12, 0);
        let twice = next_ring(hm(1, 30), &Repeat::Daily, fall).unwrap();
        assert_eq!(twice.format("%H:%M").to_string(), "05:30");
    }

    /// Several alarms, rung when due, then moved to their next time; one set once is gone, and
    /// one found long after its time doesn't ring.
    /// At start: an alarm found less than MISSED late stays, for the scheduler to ring now; one
    /// found later moves on without ringing.
    #[test]
    fn missed_while_closed() {
        let _one = crate::clock::TIMERS_IN_USE.lock().unwrap_or_else(|e| e.into_inner());
        cancel_all();
        let now = ny(2026, 12, 23, 6, 0);
        let daily = set(Spec { at: hm(7, 0), repeat: Repeat::Daily, label: None }, "en", now).unwrap();
        skip_missed(ny(2026, 12, 23, 7, 20));
        assert_eq!(all()[0].next, daily.next, "within MISSED: kept to ring");
        skip_missed(ny(2026, 12, 23, 8, 0));
        assert_eq!(local(now, all()[0].next), "Thu 2026-12-24 07:00");
        cancel_all();
    }

    #[test]
    fn several_ring_when_due() {
        let _one = crate::clock::TIMERS_IN_USE.lock().unwrap_or_else(|e| e.into_inner());
        cancel_all();
        let now = ny(2026, 12, 23, 6, 0);
        let once = set(Spec { at: hm(6, 45), repeat: Repeat::Once(NaiveDate::from_ymd_opt(2026, 12, 23).unwrap()), label: Some(" pills ".into()) }, "en", now).unwrap();
        let daily = set(Spec { at: hm(7, 0), repeat: Repeat::Daily, label: None }, "es", now).unwrap();
        let later = set(Spec { at: hm(9, 0), repeat: Repeat::Days(WEEKDAYS), label: None }, "en", now).unwrap();
        assert_eq!(once.label.as_deref(), Some("pills"));
        assert_eq!(set(Spec { at: hm(5, 0), repeat: Repeat::Once(NaiveDate::from_ymd_opt(2026, 12, 23).unwrap()), label: None }, "en", now), Err(NotSet::Past));
        assert_eq!(all().iter().map(|a| a.id).collect::<Vec<_>>(), [once.id, daily.id, later.id]);
        // 7:00:30: both rang, in one pass; the one set once is gone, the daily one moved a day on.
        let rang = due(ny(2026, 12, 23, 7, 0).at_utc(ny(2026, 12, 23, 7, 0).utc + chrono::Duration::seconds(30)));
        assert_eq!(rang.iter().map(|a| a.id).collect::<Vec<_>>(), [once.id, daily.id]);
        let left = all();
        assert_eq!(left.len(), 2);
        assert_eq!(local(now, left.iter().find(|a| a.id == daily.id).unwrap().next), "Thu 2026-12-24 07:00");
        assert!(due(ny(2026, 12, 23, 8, 0)).is_empty());
        // Found three hours late (the computer was off): passed over, but kept for next time.
        assert!(due(ny(2026, 12, 23, 12, 0)).is_empty());
        assert_eq!(local(now, all().iter().find(|a| a.id == later.id).unwrap().next), "Thu 2026-12-24 09:00");
        assert!(cancel(later.id) && !cancel(later.id));
        assert_eq!(cancel_all(), 1);
        for _ in 0..MOST {
            set(Spec { at: hm(7, 0), repeat: Repeat::Daily, label: None }, "en", now).unwrap();
        }
        assert_eq!(set(Spec { at: hm(7, 0), repeat: Repeat::Daily, label: None }, "en", now), Err(NotSet::TooMany));
        cancel_all();
    }
}
