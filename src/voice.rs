//! Spoken replies through the OS text-to-speech engine.
//!
//! The microphone stays on while Panoram speaks, so you can answer or interrupt without waiting.
//! The mic still hears Panoram's own voice, so [`Echo`] remembers what was said and removes it from
//! what gets transcribed.

use crossbeam_channel::{RecvTimeoutError, Sender};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What Panoram has said recently, to recognize its own voice coming back through the mic.
#[derive(Default)]
pub struct Echo {
    speaking: AtomicBool,
    hush: AtomicBool,
    said: Mutex<VecDeque<(Instant, String)>>,
    /// When Panoram last stopped speaking.
    quiet_since: Mutex<Option<Instant>>,
}

/// Whether replies are spoken aloud. Off by default; set from the settings checkbox or by voice.
static ENABLED: AtomicBool = AtomicBool::new(false);

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Put first in a message to speak it even with spoken replies off: the terms notice, which is
/// read aloud to everyone (agreement.rs).
pub const ALWAYS: char = '\u{1}';

/// How long after speaking its words can still turn up in a transcript.
const ECHO_WINDOW: Duration = Duration::from_secs(30);

impl Echo {
    /// Stops what Panoram is saying right now (the user started a new command over it).
    pub fn hush(&self) {
        if self.speaking.load(Ordering::Relaxed) {
            self.hush.store(true, Ordering::Relaxed);
        }
    }

    fn record(&self, text: &str) {
        if let Ok(mut s) = self.said.lock() {
            s.push_back((Instant::now(), text.to_string()));
            while s.len() > 6 {
                s.pop_front();
            }
        }
    }

    /// Removes Panoram's own words from a transcript of audio that started at `started`. Only
    /// audio that overlapped Panoram speaking can contain its voice; anything said after it
    /// finished is returned unchanged. Otherwise every run of two or more words that also appears,
    /// in order, in something it said recently is removed, and the user's own words are kept.
    pub fn strip(&self, heard: &str, started: Instant) -> String {
        if !self.overlapped(started) {
            return heard.to_string();
        }
        let said: Vec<String> = match self.said.lock() {
            Ok(s) => s
                .iter()
                .filter(|(at, _)| at.elapsed() < ECHO_WINDOW)
                .map(|(_, t)| t.clone())
                .collect(),
            Err(_) => return heard.to_string(),
        };
        strip_echo(heard, &said)
    }

    /// Whether Panoram is speaking right now.
    pub fn speaking(&self) -> bool {
        self.speaking.load(Ordering::Relaxed)
    }

    /// Whether audio that started at `started` overlapped Panoram speaking (or just after).
    pub fn overlapped(&self, started: Instant) -> bool {
        self.speaking.load(Ordering::Relaxed)
            || self
                .quiet_since
                .lock()
                .ok()
                .and_then(|q| *q)
                // Allow for room echo and audio latency just after it stopped.
                .is_some_and(|q| q + Duration::from_millis(400) > started)
    }
}

fn norm(w: &str) -> String {
    w.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

pub fn strip_echo(heard: &str, said: &[String]) -> String {
    let tokens: Vec<&str> = heard.split_whitespace().collect();
    let words: Vec<String> = tokens.iter().map(|t| norm(t)).collect();
    let said_words: Vec<Vec<String>> = said
        .iter()
        .map(|s| s.split_whitespace().map(norm).filter(|w| !w.is_empty()).collect())
        .collect();
    if said_words.iter().all(|s| s.is_empty()) {
        return heard.to_string();
    }
    let mut echo = vec![false; tokens.len()];
    for i in 0..words.len() {
        for s in &said_words {
            for j in 0..s.len() {
                let mut k = 0;
                while i + k < words.len() && j + k < s.len() && !words[i + k].is_empty() && words[i + k] == s[j + k] {
                    k += 1;
                }
                if k >= 2 {
                    echo[i..i + k].iter_mut().for_each(|e| *e = true);
                }
            }
        }
    }
    // A whole sentence (3+ words) made only of its words is its own voice.
    let all_said = words.iter().filter(|w| !w.is_empty()).count() >= 3
        && words
        .iter()
        .filter(|w| !w.is_empty())
        .all(|w| said_words.iter().any(|s| s.contains(w)));
    if all_said {
        return String::new();
    }
    tokens
        .iter()
        .zip(&echo)
        .filter(|(_, e)| !**e)
        .map(|(t, _)| *t)
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn spawn(running: Arc<AtomicBool>, echo: Arc<Echo>) -> Sender<String> {
    let (tx, rx) = crossbeam_channel::unbounded::<String>();
    std::thread::Builder::new()
        .name("voice".into())
        .spawn(move || {
            let mut tts = tts::Tts::default().ok();
            while running.load(Ordering::Relaxed) {
                let text = match rx.recv_timeout(Duration::from_millis(300)) {
                    Ok(t) => t,
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => break,
                };
                // Spoken replies are off: the caption under the bubble still shows them.
                let (text, always) = match text.strip_prefix(ALWAYS) {
                    Some(t) => (t.to_string(), true),
                    None => (text, false),
                };
                if !enabled() && !always {
                    continue;
                }
                // The user's name, where the AI wrote {name} (profile.rs).
                let text = crate::profile::fill(&text);
                // Long enough for the whole text at a slow pace.
                let longest = Duration::from_secs(30) + Duration::from_millis(500) * text.split_whitespace().count() as u32;
                let Some(engine) = tts.as_mut() else { continue };
                echo.record(&text);
                echo.hush.store(false, Ordering::Relaxed);
                echo.speaking.store(true, Ordering::Relaxed);
                // Whether this engine can say when it's speaking (Windows and macOS can).
                let can_tell = engine.supported_features().is_speaking;
                if engine.speak(text, true).is_ok() {
                    let start = Instant::now();
                    // A long line takes a moment to prepare before it's heard: wait for it to
                    // start, or the line would count as finished before a word was said, and the
                    // bar would move on while it's still being read.
                    if can_tell {
                        while !engine.is_speaking().unwrap_or(false)
                            && start.elapsed() < Duration::from_secs(5)
                            && running.load(Ordering::Relaxed)
                            && !echo.hush.load(Ordering::Relaxed)
                        {
                            std::thread::sleep(Duration::from_millis(30));
                        }
                    } else {
                        std::thread::sleep(Duration::from_millis(250));
                    }
                    while engine.is_speaking().unwrap_or(false)
                        && start.elapsed() < longest
                        && running.load(Ordering::Relaxed)
                    {
                        if echo.hush.swap(false, Ordering::Relaxed) {
                            let _ = engine.stop();
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(100));
                    }
                }
                if let Ok(mut q) = echo.quiet_since.lock() {
                    *q = Some(Instant::now());
                }
                echo.speaking.store(false, Ordering::Relaxed);
            }
            if let Some(engine) = tts.as_mut() {
                let _ = engine.stop();
            }
        })
        .expect("spawn voice thread");
    tx
}

#[cfg(test)]
mod tests {
    use super::strip_echo;

    #[test]
    fn removes_own_voice_keeps_users() {
        let said = vec!["Chrome is open and showing its profile picker. Which profile should I use: doob, Jordan Miller, or another one?".to_string()];
        assert_eq!(
            strip_echo("Which profile should I use? Doob, Jordan Miller. No, my existing Chrome.", &said),
            "No, my existing Chrome."
        );
        assert_eq!(strip_echo("Chrome is open and showing its profile picker.", &said), "");
        assert_eq!(strip_echo("Open Chrome.", &said), "Open Chrome.");
    }

    #[test]
    fn answers_after_speaking_are_never_filtered() {
        use super::Echo;
        use std::time::{Duration, Instant};
        let echo = Echo::default();
        echo.record("Which profile should I use: doob or Jordan Miller?");
        *echo.quiet_since.lock().unwrap() = Some(Instant::now() - Duration::from_secs(2));
        // Started after Panoram finished talking: kept exactly, even though it repeats its words.
        assert_eq!(echo.strip("Use Jordan Miller.", Instant::now()), "Use Jordan Miller.");
        // Started while it was still talking: its own words are taken out.
        let early = Instant::now() - Duration::from_secs(4);
        assert_eq!(echo.strip("Which profile should I use? Doob or Jordan Miller. The second one.", early), "The second one.");
    }
}
