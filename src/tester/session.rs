#![cfg_attr(not(windows), allow(dead_code))]

//! One stretch of someone using the computer, across programs: from when recording starts until
//! it's paused, Panoram sleeps or closes, or nothing could be recorded for `GAP`. Each kept clip
//! says which session it's part of and where, and lists every program used in the session so far
//! (names and times only, stretches too short to keep included), so training sees "a browser,
//! then a spreadsheet, then mail" as one piece of work. The whole list goes with every clip: a
//! clip Projord's service drops (too short, too still) loses nothing from the next one.

use std::time::{Duration, Instant};

/// Nothing recordable in front for this long: the next clip starts a new session.
pub const GAP: Duration = Duration::from_secs(15 * 60);
/// Most program stretches kept for a session; older ones are dropped first.
const MAX_STRETCHES: usize = 200;

/// A program in front from one time to another (ms since 1970). `program` is None while what
/// was in front wasn't recorded (a blocked program, a private window, Panoram itself): its name
/// isn't kept.
#[derive(Debug, Clone, PartialEq)]
pub struct Stretch {
    pub program: Option<String>,
    pub from_ms: i64,
    pub to_ms: i64,
}

#[derive(Debug)]
pub struct Session {
    pub id: String,
    /// Kept clips so far.
    part: u32,
    /// Finished stretches so far.
    stretches: Vec<Stretch>,
    /// What's in front now, and since when.
    current: Option<(Option<String>, i64)>,
    /// When a recordable program was last in front.
    last_recordable: Instant,
}

impl Session {
    pub fn new() -> Session {
        Session {
            id: uuid::Uuid::new_v4().to_string(),
            part: 0,
            stretches: Vec::new(),
            current: None,
            last_recordable: Instant::now(),
        }
    }

    /// What's in front at `now_ms`: a recordable program's name, or None.
    pub fn see(&mut self, program: Option<&str>, now_ms: i64) {
        if program.is_some() {
            self.last_recordable = Instant::now();
        }
        match &self.current {
            Some((p, _)) if p.as_deref() == program => {}
            _ => {
                if let Some((p, from)) = self.current.take() {
                    self.push(Stretch { program: p, from_ms: from, to_ms: now_ms });
                }
                self.current = Some((program.map(str::to_string), now_ms));
            }
        }
    }

    /// Whether nothing recordable has been in front for `GAP`.
    pub fn stale(&self) -> bool {
        self.last_recordable.elapsed() > GAP
    }

    fn push(&mut self, s: Stretch) {
        if s.to_ms <= s.from_ms {
            return;
        }
        // Two stretches of the same thing in a row become one.
        if let Some(last) = self.stretches.last_mut() {
            if last.program == s.program && last.to_ms == s.from_ms {
                last.to_ms = s.to_ms;
                return;
            }
        }
        self.stretches.push(s);
        if self.stretches.len() > MAX_STRETCHES {
            self.stretches.remove(0);
        }
    }

    /// For a kept clip's meta.json: the session, the clip's place in it (from 1), and the
    /// programs used in the session up to `now_ms`.
    pub fn for_clip(&mut self, now_ms: i64) -> serde_json::Value {
        self.part += 1;
        self.peek(now_ms)
    }

    /// The session as the last clip counted saw it, up to `now_ms`, without counting another.
    fn peek(&self, now_ms: i64) -> serde_json::Value {
        let mut list = self.stretches.clone();
        if let Some((p, from)) = &self.current {
            if now_ms > *from {
                list.push(Stretch { program: p.clone(), from_ms: *from, to_ms: now_ms });
            }
        }
        serde_json::json!({
            "id": self.id,
            "part": self.part,
            "programs": list.iter().map(|s| serde_json::json!({
                "program": s.program,
                "from_unix_ms": s.from_ms,
                "to_unix_ms": s.to_ms,
            })).collect::<Vec<_>>(),
        })
    }
}

/// The session being recorded, if any.
static NOW: std::sync::Mutex<Option<Session>> = std::sync::Mutex::new(None);

fn now_ms() -> i64 {
    chrono::Local::now().timestamp_millis()
}

/// What's in front now (a recordable program's name, or None). Starts a session if there's
/// none, or a new one when nothing recordable was in front for `GAP`.
pub fn see(program: Option<&str>) {
    let Ok(mut now) = NOW.lock() else { return };
    if program.is_some() && now.as_ref().is_none_or(Session::stale) {
        *now = Some(Session::new());
    }
    if let Some(s) = now.as_mut() {
        s.see(program, now_ms());
    }
}

/// Recording paused, stopped or Panoram asleep: the session ends.
pub fn end() {
    if let Ok(mut now) = NOW.lock() {
        *now = None;
    }
}

/// The session part for a kept clip's meta.json, if a session is going.
pub fn for_clip() -> Option<serde_json::Value> {
    NOW.lock().ok()?.as_mut().map(|s| s.for_clip(now_ms()))
}

/// What [`for_clip`] would give for the clip being recorded if it ended now, without counting it:
/// for its checkpoints.
pub fn for_clip_so_far() -> Option<serde_json::Value> {
    let now = NOW.lock().ok()?;
    let s = now.as_ref()?;
    let mut v = s.peek(now_ms());
    v["part"] = serde_json::json!(s.part + 1);
    Some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_clip_lists_the_session_so_far() {
        let mut s = Session::new();
        s.see(Some("Chrome"), 1000);
        s.see(Some("Excel"), 3000);
        s.see(None, 3500);
        s.see(Some("Excel"), 3600);
        s.see(Some("Excel"), 4000);
        let a = s.for_clip(5000);
        assert_eq!(a["part"], 1);
        let p = a["programs"].as_array().unwrap();
        let names: Vec<_> = p.iter().map(|x| x["program"].as_str().map(str::to_string)).collect();
        assert_eq!(names, vec![Some("Chrome".into()), Some("Excel".into()), None, Some("Excel".into())]);
        assert_eq!(p[3]["to_unix_ms"], 5000);
        // The next clip, in the same session, lists the whole session again.
        s.see(Some("Outlook"), 6000);
        let b = s.for_clip(7000);
        assert_eq!(b["id"], a["id"]);
        assert_eq!(b["part"], 2);
        let p = b["programs"].as_array().unwrap();
        assert_eq!(p.len(), 5);
        assert_eq!((p[3]["program"].as_str(), p[3]["to_unix_ms"].as_i64()), (Some("Excel"), Some(6000)));
        assert_eq!(p[4]["program"], "Outlook");
    }

    #[test]
    fn the_list_is_capped() {
        let mut s = Session::new();
        for i in 0..(MAX_STRETCHES as i64 + 50) {
            s.see(Some(if i % 2 == 0 { "a" } else { "b" }), i * 10);
        }
        let v = s.for_clip(1_000_000);
        assert!(v["programs"].as_array().unwrap().len() <= MAX_STRETCHES + 1);
    }
}
