//! Spoken replies in Pano's own voice (Kokoro on Panoram's engine, voices.rs), on every
//! platform, a sentence at a time: the first is heard while the rest are still being made.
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
    /// Someone talked over Pano: it's finishing its syllable (interrupt.rs), and says no more.
    cut: AtomicBool,
    said: Mutex<VecDeque<(Instant, String)>>,
    /// When Panoram last stopped speaking.
    quiet_since: Mutex<Option<Instant>>,
    /// The speakers Pano's voice plays on, while it can speak.
    ctl: Mutex<Option<crate::speaker::Control>>,
}

/// Whether replies are spoken aloud. On by default; set from the settings or by voice.
static ENABLED: AtomicBool = AtomicBool::new(true);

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
            if let Some(c) = self.control() {
                c.stop();
            }
        }
    }

    fn record(&self, text: &str) {
        if let Ok(mut s) = self.said.lock() {
            // The same reply growing a sentence at a time replaces its shorter self.
            if s.back().is_some_and(|(at, t)| at.elapsed() < Duration::from_secs(120) && text.starts_with(t.as_str())) {
                s.pop_back();
            }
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

    /// Someone talked over Pano and the speakers already know where to stop: make no more of
    /// this reply.
    pub fn cut(&self) {
        self.cut.store(true, Ordering::Relaxed);
    }

    /// Whether what's playing was stopped (interrupted or hushed).
    pub fn cut_or_hushed(&self) -> bool {
        self.cut.load(Ordering::Relaxed) || self.hush.load(Ordering::Relaxed)
    }

    /// Something played with [`play`] has finished.
    pub fn done_playing(&self) {
        if let Ok(mut q) = self.quiet_since.lock() {
            *q = Some(Instant::now());
        }
        self.speaking.store(false, Ordering::Relaxed);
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

/// The voice Pano speaks in (one of [`crate::voices::VOICES`]), set from the settings at start
/// and by voice.
static VOICE: Mutex<String> = Mutex::new(String::new());

pub fn set_voice(id: &str) {
    if let Ok(mut v) = VOICE.lock() {
        *v = crate::voices::info(id).id.to_string();
    }
}

pub fn voice() -> String {
    let chosen = VOICE.lock().ok().filter(|v| !v.is_empty()).map(|v| v.clone()).unwrap_or_else(|| crate::voices::DEFAULT_VOICE.to_string());
    // One of the current language's voices (plan part I).
    crate::voices::for_language(&chosen).to_string()
}

/// "Talk like an old computer": every reply in the old formant voice (daisy.rs) until the
/// conversation ends. Never saved.
static OLD_COMPUTER: AtomicBool = AtomicBool::new(false);

pub fn set_old_computer(on: bool) {
    OLD_COMPUTER.store(on, Ordering::Relaxed);
}

pub fn old_computer() -> bool {
    OLD_COMPUTER.load(Ordering::Relaxed)
}

/// The voice model, loaded once for the whole run (it's large, and every voice uses it).
static MODEL: std::sync::OnceLock<Result<Arc<crate::voices::Model>, String>> = std::sync::OnceLock::new();

/// The model, downloading and loading it the first time. `status` hears progress.
pub fn model(status: &dyn Fn(String)) -> Result<Arc<crate::voices::Model>, String> {
    MODEL
        .get_or_init(|| {
            let dir = crate::voices::dir();
            crate::voices::ensure(&dir, status).map_err(|e| format!("couldn't download Pano's voice: {e:#}"))?;
            let lang = crate::lang::current();
            if lang.code != "en" {
                crate::voices::ensure_pack(lang.code, status).map_err(|e| format!("couldn't download Pano's {} voice: {e:#}", lang.english_name))?;
            }
            let t = Instant::now();
            let m = crate::voices::Model::load(&dir).map_err(|e| format!("couldn't load Pano's voice: {e:#}"))?;
            m.warm(&voice());
            crate::logs::append("voice", &format!("voice model loaded in {:.2} s", t.elapsed().as_secs_f32()));
            Ok(Arc::new(m))
        })
        .clone()
}

impl Echo {
    /// The speakers, while Pano can speak: for fading and stopping it when it's interrupted.
    pub fn control(&self) -> Option<crate::speaker::Control> {
        self.ctl.lock().ok().and_then(|c| c.clone())
    }
}

/// What Pano says something as: its own voice in the chosen voice, or the old computer voice.
enum Said {
    Voice(crate::voices::Spoken),
    Old(Vec<f32>),
}

fn make(model: &crate::voices::Model, voice: &str, sentence: &str) -> Result<Said, String> {
    if old_computer() {
        let ps = model.phonemes("af_heart", sentence).map_err(|e| format!("{e:#}"))?;
        return Ok(Said::Old(crate::daisy::speak(&ps)));
    }
    model.say(voice, sentence, 1.0).map(Said::Voice).map_err(|e| format!("{e:#}"))
}

/// Put first in a message that's a piece of a reply still being written (a stream of the AI's
/// text, part H): spoken a sentence at a time as each sentence is complete.
pub const PART: char = '\u{2}';
/// Put first in a message whose lines are each said in a given voice, with a short pause between
/// them: "voice id", '\u{1f}', the line ([`in_voices`]). For hearing the voices.
pub const IN_VOICE: char = '\u{4}';

/// A message that says each line in its own voice (spoken even with spoken replies off).
pub fn in_voices(lines: &[(&str, String)]) -> String {
    let body: Vec<String> = lines.iter().map(|(v, l)| format!("{v}\u{1f}{}", l.replace('\n', " "))).collect();
    format!("{ALWAYS}{IN_VOICE}{}", body.join("\n"))
}

/// The end of a streamed reply: whatever's left is spoken.
pub const END: char = '\u{3}';

/// A reply arriving in pieces. Whatever writes the reply (the AI's stream) calls [`Self::chunk`]
/// with each piece and [`Self::end`] when it's done; Pano starts speaking the first sentence
/// while the rest is still coming.
#[allow(dead_code)] // Fed by part H's streamed replies once that's merged.
pub trait ReplyStream {
    fn chunk(&mut self, text: &str);
    fn end(&mut self);
}

/// A [`ReplyStream`] into the voice thread.
#[allow(dead_code)]
pub struct Streamed {
    tx: Sender<String>,
    always: bool,
    ended: bool,
}

/// Starts a streamed reply on the voice thread `tx` (from [`spawn`]). `always` speaks it even with
/// spoken replies off.
#[allow(dead_code)]
pub fn stream(tx: &Sender<String>, always: bool) -> Streamed {
    Streamed { tx: tx.clone(), always, ended: false }
}

impl ReplyStream for Streamed {
    fn chunk(&mut self, text: &str) {
        let a = if self.always { ALWAYS.to_string() } else { String::new() };
        let _ = self.tx.send(format!("{PART}{a}{text}"));
    }

    fn end(&mut self) {
        if !self.ended {
            self.ended = true;
            let _ = self.tx.send(END.to_string());
        }
    }
}

impl Drop for Streamed {
    fn drop(&mut self) {
        self.end();
    }
}

/// Takes complete sentences off the front of `buf`, leaving a sentence still being written.
fn complete_sentences(buf: &mut String, all: bool) -> Vec<String> {
    let mut found = crate::voices::sentences(buf);
    if all {
        buf.clear();
        return found;
    }
    // The last piece counts as complete only when what follows it has started (a line break or a
    // space after its full stop).
    let ends_clean = buf.ends_with('\n') || (buf.ends_with(' ') && buf.trim_end().ends_with(['.', '!', '?', ':', '\u{2026}']));
    if !ends_clean {
        if let Some(last) = found.pop() {
            // Keep the unfinished sentence (and what comes after it) in the buffer.
            if let Some(at) = buf.rfind(last.as_str()) {
                *buf = buf[at..].to_string();
            }
            return found;
        }
    }
    buf.clear();
    found
}

pub fn spawn(running: Arc<AtomicBool>, echo: Arc<Echo>) -> Sender<String> {
    let (tx, rx) = crossbeam_channel::unbounded::<String>();
    // Load the model now, beside everything else starting, so the first reply doesn't wait.
    std::thread::Builder::new()
        .name("voice-load".into())
        .spawn(|| {
            if let Err(e) = model(&|_| {}) {
                crate::logs::append("voice", &e);
            }
        })
        .ok();
    std::thread::Builder::new()
        .name("voice".into())
        .spawn(move || {
            let speaker = crate::speaker::Speaker::open();
            if speaker.is_none() {
                crate::logs::append("voice", "no speakers to play Pano's voice on; replies show as text");
            }
            if let (Some(s), Ok(mut c)) = (&speaker, echo.ctl.lock()) {
                *c = Some(s.ctl.clone());
            }
            while running.load(Ordering::Relaxed) {
                let msg = match rx.recv_timeout(Duration::from_millis(300)) {
                    Ok(t) => t,
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => break,
                };
                // A stray end of a stream that was skipped.
                if msg.starts_with(END) {
                    continue;
                }
                let streamed = msg.starts_with(PART);
                let msg = msg.strip_prefix(PART).unwrap_or(&msg).to_string();
                // Spoken replies are off: the caption under the bubble still shows them.
                let (first_text, always) = match msg.strip_prefix(ALWAYS) {
                    Some(t) => (t.to_string(), true),
                    None => (msg, false),
                };
                let skip = (!enabled() && !always) || speaker.is_none();
                let model = if skip {
                    None
                } else {
                    match model(&|s| crate::logs::append("voice", &s)) {
                        Ok(m) => Some(m),
                        Err(e) => {
                            crate::logs::append("voice", &e);
                            None
                        }
                    }
                };
                let (Some(sp), Some(model)) = (speaker.as_ref().filter(|_| !skip), model) else {
                    // Still read the rest of a streamed reply, so its pieces aren't taken for
                    // new messages.
                    if streamed {
                        while let Ok(m) = rx.recv_timeout(Duration::from_secs(120)) {
                            if m.starts_with(END) {
                                break;
                            }
                        }
                    }
                    continue;
                };
                let voice = voice();
                echo.hush.store(false, Ordering::Relaxed);
                echo.cut.store(false, Ordering::Relaxed);
                echo.speaking.store(true, Ordering::Relaxed);
                let ctl = &sp.ctl;
                // Full loudness, in case the last reply ended while it was faded down.
                ctl.fade_to(1.0, 1);
                let stopping = || echo.hush.load(Ordering::Relaxed) || echo.cut.load(Ordering::Relaxed) || !running.load(Ordering::Relaxed);
                let asked = Instant::now();
                let mut first = true;
                let mut said_all = String::new();
                // Lines in given voices (hearing the voices): said in order, then done.
                let mut voiced: Option<Vec<(String, String)>> = first_text.strip_prefix(IN_VOICE).map(|body| {
                    body.lines()
                        .filter_map(|l| l.split_once('\u{1f}'))
                        .map(|(v, t)| (v.to_string(), crate::lang::tr(t).into_owned()))
                        .collect()
                });
                // Pano's own lines in the current language (lang/mod.rs); a reply being streamed
                // is the AI's, already in it.
                let first_text = if streamed { first_text } else { crate::lang::tr(&first_text).into_owned() };
                let mut buf = if voiced.is_some() { String::new() } else { crate::profile::fill(&first_text) };
                let mut done = !streamed;
                // One sentence at a time: the first plays while the next is made (and, for a
                // streamed reply, while the rest is still being written).
                loop {
                    let pause = voiced.is_some();
                    let ready: Vec<(String, String)> = match voiced.take() {
                        Some(lines) => lines,
                        None => complete_sentences(&mut buf, done).into_iter().map(|t| (voice.clone(), t)).collect(),
                    };
                    for (voice, sentence) in ready {
                        if stopping() {
                            break;
                        }
                        said_all.push_str(&sentence);
                        said_all.push(' ');
                        echo.record(&said_all);
                        let made = Instant::now();
                        let made_now = if pause { model.say(&voice, &sentence, 1.0).map(Said::Voice).map_err(|e| format!("{e:#}")) } else { make(&model, &voice, &sentence) };
                        match made_now {
                            Ok(Said::Voice(s)) => {
                                let base = ctl.end();
                                let marks: Vec<u64> = s.marks.iter().map(|&m| base + m as u64).collect();
                                ctl.push(&s.samples, &marks);
                                if first {
                                    crate::logs::append(
                                        "voice",
                                        &format!(
                                            "first sound {:.0} ms after the reply started ({:.2} s of speech made in {:.0} ms)",
                                            asked.elapsed().as_secs_f32() * 1000.0,
                                            s.samples.len() as f32 / 24_000.0,
                                            made.elapsed().as_secs_f32() * 1000.0
                                        ),
                                    );
                                }
                            }
                            Ok(Said::Old(samples)) => ctl.push(&samples, &[]),
                            Err(e) => crate::logs::append("voice", &format!("couldn't speak \"{sentence}\": {e}")),
                        }
                        if pause {
                            // A short pause between voices; a stop during it ends at once.
                            let base = ctl.end();
                            let marks: Vec<u64> = (0..9_600).step_by(1_200).map(|m| base + m as u64).collect();
                            ctl.push(&vec![0.0; 9_600], &marks);
                        }
                        first = false;
                    }
                    if done || stopping() {
                        break;
                    }
                    // The next piece of the streamed reply.
                    match rx.recv_timeout(Duration::from_secs(60)) {
                        Ok(m) if m.starts_with(END) => done = true,
                        Ok(m) => {
                            let m = m.strip_prefix(PART).unwrap_or(&m);
                            buf.push_str(&crate::profile::fill(m.strip_prefix(ALWAYS).unwrap_or(m)));
                        }
                        Err(_) => done = true,
                    }
                }
                // A streamed reply that was stopped: read its remaining pieces.
                if !done {
                    while let Ok(m) = rx.recv_timeout(Duration::from_secs(60)) {
                        if m.starts_with(END) {
                            break;
                        }
                    }
                }
                // Until it's all been played, or it's stopped.
                let longest = Instant::now() + Duration::from_secs(300);
                while ctl.playing() && running.load(Ordering::Relaxed) && Instant::now() < longest {
                    if echo.hush.swap(false, Ordering::Relaxed) {
                        ctl.stop();
                    }
                    std::thread::sleep(Duration::from_millis(15));
                }
                if !running.load(Ordering::Relaxed) {
                    ctl.stop();
                }
                if let Ok(mut q) = echo.quiet_since.lock() {
                    *q = Some(Instant::now());
                }
                echo.speaking.store(false, Ordering::Relaxed);
            }
            if let Some(sp) = &speaker {
                sp.ctl.stop();
                std::thread::sleep(Duration::from_millis(30));
            }
            if let Ok(mut c) = echo.ctl.lock() {
                *c = None;
            }
        })
        .expect("spawn voice thread");
    tx
}

/// Plays samples made elsewhere (the song) in Pano's place, with the echo check told the words.
pub fn play(echo: &Echo, samples: &[f32], words: &str) -> bool {
    let Some(ctl) = echo.control() else { return false };
    echo.record(words);
    echo.hush.store(false, Ordering::Relaxed);
    echo.cut.store(false, Ordering::Relaxed);
    echo.speaking.store(true, Ordering::Relaxed);
    ctl.fade_to(1.0, 1);
    ctl.push(samples, &[]);
    true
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

#[cfg(test)]
mod stream_tests {
    use super::complete_sentences;

    #[test]
    fn speaks_sentences_as_they_complete() {
        let mut buf = String::from("Sure, I opened");
        assert!(complete_sentences(&mut buf, false).is_empty());
        buf.push_str(" it. Now I'm che");
        assert_eq!(complete_sentences(&mut buf, false), vec!["Sure, I opened it."]);
        assert_eq!(buf, "Now I'm che");
        buf.push_str("cking the file. ");
        assert_eq!(complete_sentences(&mut buf, false), vec!["Now I'm checking the file."]);
        buf.push_str("Done");
        assert_eq!(complete_sentences(&mut buf, true), vec!["Done"]);
        assert!(buf.is_empty());
    }
}
