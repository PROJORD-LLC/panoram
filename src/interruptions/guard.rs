//! The guard on interruptions, instead of a daily cap (owner, Dec 23, 2026), and the local log it
//! reads.
//!
//! - **Far more than its usual**: today's count above the median of the item's own daily counts
//!   over the last 30 days plus three times their median absolute deviation, and at least
//!   [`FLOOR`]. Its own history, not a fixed number.
//! - **Several close together**: [`BURST`] within [`BURST_WINDOW`].
//!
//! Either collapses the rest into one interruption that asks "<item> keeps waking me. Keep
//! allowing it?"; until that's answered (or [`ASK_QUIET`] passes) more from it are logged and
//! dropped. The person's own alarms (Clock) never pass through here.
//!
//! The log, `logs/interruptions.jsonl`: one line per interruption with the item, the time, the
//! kind and the alert's id. Nothing an item sent beyond that id exists. Kept [`KEPT_DAYS`] days.

use super::Kind;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const FLOOR: usize = 4;
pub const BURST: usize = 3;
pub const BURST_WINDOW: u64 = 5 * 60;
/// After asking, more from the same item are collapsed for this long.
pub const ASK_QUIET: u64 = 10 * 60;
pub const KEPT_DAYS: u64 = 90;
const DAY: u64 = 24 * 3600;
const HISTORY_DAYS: u64 = 30;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub item: String,
    /// Seconds since 1970.
    pub at: u64,
    pub kind: Kind,
    pub alert: String,
}

#[derive(Debug, PartialEq)]
pub enum Verdict {
    /// As usual: show it.
    Show,
    /// Far more than usual, or several close together: show one that asks.
    AskKeep,
    /// Already asked about recently: dropped.
    Collapse,
}

static LOCK: Mutex<()> = Mutex::new(());
/// When each item was last asked about.
static ASKED: Mutex<Vec<(String, u64)>> = Mutex::new(Vec::new());

fn file() -> PathBuf {
    crate::logs::dir().join("interruptions.jsonl")
}

pub fn read_in(f: &Path) -> Vec<Entry> {
    std::fs::read_to_string(f).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

fn append_in(f: &Path, e: &Entry) {
    use std::io::Write;
    let _held = LOCK.lock();
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let (Ok(mut w), Ok(line)) = (std::fs::OpenOptions::new().create(true).append(true).open(f), serde_json::to_string(e)) {
        let _ = writeln!(w, "{line}");
    }
}

/// Writes one interruption to the local log.
pub fn record(item: &str, at: u64, kind: Kind, alert: &str) {
    append_in(&file(), &Entry { item: item.into(), at, kind, alert: alert.into() });
}

/// Drops log lines older than [`KEPT_DAYS`].
pub fn prune(now: u64) {
    prune_in(&file(), now)
}

pub fn prune_in(f: &Path, now: u64) {
    let _held = LOCK.lock();
    let all = read_in(f);
    let keep: Vec<&Entry> = all.iter().filter(|e| e.at + KEPT_DAYS * DAY > now).collect();
    if keep.len() != all.len() {
        let text: String = keep.iter().filter_map(|e| serde_json::to_string(e).ok()).map(|l| l + "\n").collect();
        let _ = std::fs::write(f, text);
    }
}

fn median(v: &mut [f64]) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = v.len();
    if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    }
}

/// The most interruptions a day that's still usual for this item: median plus three times the
/// median absolute deviation of its daily counts over the last 30 days before today (days since
/// its first interruption, quiet days counted as zero), never below [`FLOOR`].
pub fn usual_max(log: &[Entry], item: &str, now: u64) -> usize {
    let today = now / DAY;
    let mine: Vec<u64> = log.iter().filter(|e| e.item == item).map(|e| e.at / DAY).collect();
    let Some(first) = mine.iter().min().copied() else { return FLOOR };
    let from = first.max(today.saturating_sub(HISTORY_DAYS));
    let mut counts: Vec<f64> = (from..today).map(|d| mine.iter().filter(|x| **x == d).count() as f64).collect();
    if counts.is_empty() {
        return FLOOR;
    }
    let m = median(&mut counts.clone());
    let mut dev: Vec<f64> = counts.iter_mut().map(|c| (*c - m).abs()).collect();
    let mad = median(&mut dev);
    ((m + 3.0 * mad).ceil() as usize).max(FLOOR)
}

/// The verdict for one more interruption from `item` at `now`, given the log so far.
pub fn judge(log: &[Entry], item: &str, now: u64, asked_at: Option<u64>) -> Verdict {
    if asked_at.is_some_and(|a| now < a + ASK_QUIET) {
        return Verdict::Collapse;
    }
    let today = log.iter().filter(|e| e.item == item && e.at / DAY == now / DAY).count() + 1;
    let close = log.iter().filter(|e| e.item == item && e.at + BURST_WINDOW > now).count() + 1;
    if close >= BURST || today > usual_max(log, item, now) {
        Verdict::AskKeep
    } else {
        Verdict::Show
    }
}

/// [`judge`] on the real log; remembers when it asks.
pub fn check(item: &str, now: u64) -> Verdict {
    let asked_at = ASKED.lock().ok().and_then(|a| a.iter().find(|(i, _)| i == item).map(|(_, t)| *t));
    let v = judge(&read_in(&file()), item, now, asked_at);
    if v == Verdict::AskKeep {
        if let Ok(mut a) = ASKED.lock() {
            a.retain(|(i, _)| i != item);
            a.push((item.into(), now));
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(item: &str, at: u64) -> Entry {
        Entry { item: item.into(), at, kind: Kind::Live, alert: "a".into() }
    }

    const NOW: u64 = 1_900_000_000 / DAY * DAY + 12 * 3600;

    /// Several within a few minutes asks, whatever the usual.
    #[test]
    fn several_close_together_ask() {
        let log = vec![e("x", NOW - 200), e("x", NOW - 100)];
        assert_eq!(judge(&log, "x", NOW, None), Verdict::AskKeep);
        assert_eq!(judge(&log[..1], "x", NOW, None), Verdict::Show);
        assert_eq!(judge(&log, "y", NOW, None), Verdict::Show, "another item's don't count");
    }

    /// The limit is the item's own usual: a busy item may interrupt often, a quiet one asks early.
    #[test]
    fn far_more_than_its_own_usual_asks() {
        // Ten a day, spread out, for 20 days: ten more today is usual; the 11th is not.
        let mut busy = vec![];
        for d in 1..=20u64 {
            for k in 0..10u64 {
                busy.push(e("busy", NOW - d * DAY + k * 3600));
            }
        }
        assert_eq!(usual_max(&busy, "busy", NOW), 10);
        let mut today = busy.clone();
        for k in 0..10u64 {
            today.push(e("busy", NOW - 11 * 3600 + k * 3600));
        }
        assert_eq!(judge(&today, "busy", NOW + 3600, None), Verdict::AskKeep, "the 11th today");
        today.pop();
        assert_eq!(judge(&today, "busy", NOW + 3600, None), Verdict::Show, "the 10th today");
        // One a day: the floor of 4 holds.
        let quiet: Vec<Entry> = (1..=20u64).map(|d| e("quiet", NOW - d * DAY)).collect();
        assert_eq!(usual_max(&quiet, "quiet", NOW), FLOOR);
    }

    #[test]
    fn once_asked_the_rest_collapse_for_a_while() {
        assert_eq!(judge(&[], "x", NOW, Some(NOW - 60)), Verdict::Collapse);
        assert_eq!(judge(&[], "x", NOW, Some(NOW - ASK_QUIET)), Verdict::Show);
    }

    /// The log holds the item, the time, the kind and the alert id, and nothing older than 90 days.
    #[test]
    fn the_log_keeps_only_what_it_says_for_90_days() {
        let f = crate::fetch::tests::temp().join("interruptions.jsonl");
        append_in(&f, &e("x", NOW - (KEPT_DAYS + 1) * DAY));
        append_in(&f, &Entry { item: "connector:clock".into(), at: NOW, kind: Kind::Scheduled, alert: "alarm".into() });
        prune_in(&f, NOW);
        let text = std::fs::read_to_string(&f).unwrap();
        assert_eq!(text.trim(), r#"{"item":"connector:clock","at":"#.to_string() + &NOW.to_string() + r#","kind":"scheduled","alert":"alarm"}"#);
    }
}
