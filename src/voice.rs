//! Spoken replies in Pano's own voice (Kokoro on Panoram's engine, voices.rs), on every
//! platform, a sentence at a time: the first is heard while the rest are still being made.
//!
//! The microphone stays on while Panoram speaks, so you can answer or interrupt without waiting.
//! The mic still hears Panoram's own voice, so [`Echo`] remembers what was said and removes it from
//! what gets transcribed.

use crossbeam_channel::{RecvTimeoutError, Sender};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What Panoram has said recently, to recognize its own voice coming back through the mic.
#[derive(Default)]
pub struct Echo {
    speaking: AtomicBool,
    hush: AtomicBool,
    /// Someone talked over Pano: it's finishing its syllable (interrupt.rs), and says no more.
    cut: AtomicBool,
    /// Talked over with words: what was waiting to be said after the reply goes too.
    drop_waiting: AtomicBool,
    said: Mutex<VecDeque<(Instant, String)>>,
    /// When Pano's recent lines began (a reply growing a sentence at a time keeps its start).
    lines_began: Mutex<VecDeque<Instant>>,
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

    pub(crate) fn record(&self, text: &str) {
        if let Ok(mut s) = self.said.lock() {
            // The same reply growing a sentence at a time replaces its shorter self.
            if s.back().is_some_and(|(at, t)| at.elapsed() < Duration::from_secs(120) && text.starts_with(t.as_str())) {
                s.pop_back();
            } else if let Ok(mut b) = self.lines_began.lock() {
                b.push_back(Instant::now());
                while b.len() > 6 {
                    b.pop_front();
                }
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

    /// Whether Pano began a line between `from` and `to`: what it said in reply to words that
    /// ended at `from`, heard before words starting at `to` (give_way.rs).
    pub fn began_line_between(&self, from: Instant, to: Instant) -> bool {
        self.lines_began.lock().is_ok_and(|b| b.iter().any(|&b| b >= from && b < to))
    }

    /// What Pano said within the echo window, oldest first.
    pub fn recently_said(&self) -> Vec<String> {
        self.said
            .lock()
            .map(|s| s.iter().filter(|(at, _)| at.elapsed() < ECHO_WINDOW).map(|(_, t)| t.clone()).collect())
            .unwrap_or_default()
    }

    /// Someone talked over Pano and the speakers already know where to stop: make no more of
    /// this reply, and say nothing that was waiting behind it (other tasks' replies and lines,
    /// the rest of a reply in pieces). Only lines that must be heard ([`ALWAYS`]: a question
    /// asked for a yes, the terms) still come. What Pano says next is the main model's answer to
    /// the words, with the whole conversation: it may pick up where it left off (Dec 26, 2026).
    pub fn cut(&self) {
        self.cut.store(true, Ordering::Relaxed);
        self.drop_waiting.store(true, Ordering::Relaxed);
        talked_over_turns();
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
        went_quiet();
        crate::moments::quiet();
    }

    /// How long since Panoram last spoke: zero while it speaks, None before it first has.
    pub fn quiet_for(&self) -> Option<Duration> {
        if self.speaking() {
            return Some(Duration::ZERO);
        }
        self.quiet_since.lock().ok().and_then(|q| *q).map(|q| q.elapsed())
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
                // Allow for room echo and audio latency just after it stopped. `started` is when
                // the words began (not the sound kept from before them), so this is only the
                // echo's tail: longer and quick answers were taken as Pano's own voice.
                .is_some_and(|q| q + Duration::from_millis(250) > started)
    }
}

fn norm(w: &str) -> String {
    w.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Least words for [`is_own_line`] to judge: shorter answers ("yes", "stop") stay the person's.
const OWN_LINE_WORDS: usize = 3;
/// Share of the heard words, in Pano's order, that must be its words for [`is_own_line`].
const OWN_LINE_HEARD: f32 = 0.8;
/// Share of Pano's line those words must cover: a person repeating a choice Pano offered says a
/// part of a longer line ("Switch to the American voice."); its echo brings most of it back.
const OWN_LINE_COVERS: f32 = 0.6;

/// Whether `heard` is one of Pano's own recent lines coming back, even slightly misheard: most of
/// the heard words are that line's, in its order, and they make up most of the line. Used where
/// the talk-over check took Pano's voice for someone's: its "I'm using your mouse and keyboard
/// now." stopped it and came back as "I'm using my mouse and keyboard." (Dec 23, 2026).
pub fn is_own_line(heard: &str, said: &[String]) -> bool {
    let words: Vec<String> = heard.split_whitespace().map(norm).filter(|w| !w.is_empty()).collect();
    if words.len() < OWN_LINE_WORDS {
        return false;
    }
    said.iter().any(|s| {
        let line: Vec<String> = s.split_whitespace().map(norm).filter(|w| !w.is_empty()).collect();
        let same = in_order(&words, &line);
        !line.is_empty()
            && same as f32 >= OWN_LINE_HEARD * words.len() as f32
            && same as f32 >= OWN_LINE_COVERS * line.len() as f32
    })
}

/// How many words `a` and `b` share in the same order (longest common subsequence).
fn in_order(a: &[String], b: &[String]) -> usize {
    let mut row = vec![0usize; b.len() + 1];
    for x in a {
        let mut diag = 0;
        for (j, y) in b.iter().enumerate() {
            let up = row[j + 1];
            row[j + 1] = if x == y { diag + 1 } else { up.max(row[j]) };
            diag = up;
        }
    }
    row[b.len()]
}

/// Whether every word of `heard` is a word of one thing Pano said: possibly its own voice coming
/// back ("Say stop to stop." heard as "Stop."). False when nothing was said.
pub fn only_said_words(heard: &str, said: &[String]) -> bool {
    let words: Vec<String> = heard.split_whitespace().map(norm).filter(|w| !w.is_empty()).collect();
    !words.is_empty()
        && said.iter().any(|s| {
            let s: Vec<String> = s.split_whitespace().map(norm).collect();
            words.iter().all(|w| s.contains(w))
        })
}

/// Short answers that stay the user's even when Pano's own words contain them ("Say yes or no.").
const ANSWER_WORDS: &[&str] = &["yes", "yeah", "yep", "no", "nope", "stop", "wait", "cancel", "pause", "okay", "ok", "sure", "pano"];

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
    // A word or two that Pano itself just said, in the same order ("Hello." from "Hello! What
    // can I help you with?"), is its own voice too: taken as the user's, Pano answered its own
    // greeting over and over (Dec 21, 2026). Words people answer or stop Pano with stay theirs.
    let spoken: Vec<&String> = words.iter().filter(|w| !w.is_empty()).collect();
    if (1..=2).contains(&spoken.len())
        && !spoken.iter().any(|w| ANSWER_WORDS.contains(&w.as_str()))
        && said_words.iter().any(|s| s.windows(spoken.len()).any(|run| run.iter().zip(&spoken).all(|(a, b)| a == *b)))
    {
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

/// The voice model, loaded once (it's large, and every voice uses it) and again only when a newer
/// version from Projord goes into use (updates.rs).
static MODEL: std::sync::Mutex<Option<Result<Arc<crate::voices::Model>, String>>> = std::sync::Mutex::new(None);

/// The model, downloading and loading it the first time (the progress widget shows the download).
///
/// Between replies, a newer version that's ready loads in the background and takes over once it's
/// loaded. A reply holds the model it started with to its end, so a reply never changes voice
/// part way, and nothing waits for the new one.
pub fn model() -> Result<Arc<crate::voices::Model>, String> {
    let loaded = MODEL.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|m| m.is_ok());
    if loaded && crate::updates::take(&crate::updates::VOICE) {
        let _ = std::thread::Builder::new().name("voice-update".into()).spawn(|| {
            if let Ok(m) = load_model() {
                *MODEL.lock().unwrap_or_else(|e| e.into_inner()) = Some(Ok(m));
            }
        });
    }
    let mut m = MODEL.lock().unwrap_or_else(|e| e.into_inner());
    if m.is_none() {
        *m = Some(load_model());
    }
    m.clone().unwrap_or_else(|| Err("Pano's voice isn't loaded".into()))
}

fn load_model() -> Result<Arc<crate::voices::Model>, String> {
    let dir = crate::voices::dir();
    crate::voices::ensure(&dir).map_err(|e| format!("couldn't download Pano's voice: {e:#}"))?;
    let lang = crate::lang::current();
    if lang.code != "en" {
        crate::voices::ensure_pack(lang.code).map_err(|e| format!("couldn't download Pano's {} voice: {e:#}", lang.english_name))?;
    }
    let t = Instant::now();
    // A newer version of the voice's weights from Projord, else the shipped one.
    let update = crate::updates::file(&crate::updates::VOICE, "kokoro.safetensors");
    let m = match update.map(|w| crate::voices::Model::load_with(&dir, &w)) {
        Some(Ok(m)) => m,
        Some(Err(e)) => {
            crate::updates::refuse(&crate::updates::VOICE, &e);
            crate::voices::Model::load(&dir).map_err(|e| format!("couldn't load Pano's voice: {e:#}"))?
        }
        None => crate::voices::Model::load(&dir).map_err(|e| format!("couldn't load Pano's voice: {e:#}"))?,
    };
    m.warm(&voice());
    crate::logs::append("voice", &format!("voice model loaded in {:.2} s", t.elapsed().as_secs_f32()));
    Ok(Arc::new(m))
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

/// `shape` is how this piece sounds: the sentence's end pitch on its last piece, level before.
fn make(model: &crate::voices::Model, voice: &str, sentence: &str, shape: &crate::intonation::Shape) -> Result<Said, String> {
    if old_computer() {
        let ps = model.phonemes("af_heart", sentence).map_err(|e| format!("{e:#}"))?;
        return Ok(Said::Old(crate::daisy::speak(&ps, shape.end)));
    }
    model.say_shaped(voice, sentence, 1.0, shape).map(Said::Voice).map_err(|e| format!("{e:#}"))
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

/// Put before a line's words (after [`ALWAYS`]), then the tone's letter: the tone Panoram
/// knows the line has ([`toned`]).
pub const TONE: char = '\u{10}';

/// A line of Panoram's own in the tone its kind calls for (intonation.rs `Tone`): a warning, a
/// question before something that can't be undone, a success, an error.
pub fn toned(tone: crate::intonation::Tone, text: &str) -> String {
    format!("{TONE}{}{text}", tone.letter())
}

/// A message's words without its tone mark, and the tone.
fn untone(text: &str) -> (&str, crate::intonation::Tone) {
    let mut chars = text.chars();
    if chars.next() == Some(TONE) {
        if let Some(t) = chars.next().and_then(crate::intonation::Tone::from_letter) {
            return (chars.as_str(), t);
        }
    }
    (text, crate::intonation::Tone::Plain)
}

/// Put first in the answer to something just asked ([`reply`]): whatever Pano is still saying,
/// or has waiting to say, from before is dropped, so only the newest answer is heard.
pub const REPLY: char = '\u{5}';

/// The answer to what the user just asked, for the voice thread: it replaces anything older.
pub fn reply(text: impl Into<String>) -> String {
    format!("{REPLY}{}", text.into())
}

/// Put last in a message, before the caption id it was shown as ([`Speak::send`], spoken.rs).
const CAPTION: char = '\u{6}';

/// Put first in a line from one of the tasks running side by side ([`Speak::for_lane`], plan AA):
/// it's never cut off or dropped for a newer answer, and lines queue in the order they come.
const LANE: char = '\u{e}';

/// Put after a line's words, before the turn it answers ([`Speak::for_lane`]: the lane's id), and
/// before its caption id.
const TURN: char = '\u{f}';

/// Every turn with a lower id was open when words talked over Pano ([`Echo::cut`]): what it still
/// has to say comes too late. Lane ids only grow (lanes.rs `next_id`), so the words' own turn,
/// opened after them, is never among them.
static TALKED_OVER_BELOW: AtomicU64 = AtomicU64::new(0);

/// Turns stopped or replaced by a newer request (engine.rs, once the lane has ended), newest last.
static CLOSED_TURNS: Mutex<VecDeque<u64>> = Mutex::new(VecDeque::new());

/// Tests that talk over Pano ([`Echo::cut`]) take turns, so one doesn't close another's new turn.
#[cfg(test)]
static TURNS_TEST: Mutex<()> = Mutex::new(());

/// Words talked over Pano: every turn open now is closed for speech.
fn talked_over_turns() {
    TALKED_OVER_BELOW.fetch_max(crate::lanes::next_id(), Ordering::Relaxed);
}

/// Turn `id` (a lane) was stopped or replaced: a line of it that hasn't played yet never does.
pub fn close_turn(id: u64) {
    if let Ok(mut c) = CLOSED_TURNS.lock() {
        c.push_back(id);
        while c.len() > 64 {
            c.pop_front();
        }
    }
}

/// Whether what turn `id` has to say is no longer wanted: words talked over Pano while it was open,
/// or it was stopped or replaced (its lane's stop switch, or [`close_turn`]). Its lines are dropped
/// whenever they arrive, except those that must be heard ([`ALWAYS`]).
pub fn turn_closed(id: u64) -> bool {
    id < TALKED_OVER_BELOW.load(Ordering::Relaxed)
        || CLOSED_TURNS.lock().is_ok_and(|c| c.contains(&id))
        || crate::lanes::cancel_of(id).is_some_and(|c| c.load(Ordering::Relaxed))
}

/// A line answering `turn` that comes once that turn is closed ([`turn_closed`]): never said. Lines
/// that must be heard ([`ALWAYS`]) and lines answering no turn always are.
fn too_late(turn: Option<u64>, always: bool) -> bool {
    !always && turn.is_some_and(turn_closed)
}

/// Ids for lines said without being shown, so the voice still reports what of them was heard
/// (spoken.rs, conversation.rs). Apart from the bar's caption ids, which count up from 1.
static VOICE_ONLY: AtomicU64 = AtomicU64::new(1 << 62);

/// What the rest of Panoram sends Pano's words through. A message just shown on screen by the
/// same thread, in the same words, is linked to its caption, so the bar shows it as it's heard.
#[derive(Clone)]
pub struct Speak {
    tx: Sender<String>,
    /// Lines from a task's lane queue behind the others and are never cut off ([`LANE`]).
    lane: bool,
    /// The turn its lines answer (the lane's id): dropped once that turn is closed ([`turn_closed`]).
    turn: Option<u64>,
}

impl Speak {
    /// The same voice for one of the tasks running side by side (plan AA): its lines wait their
    /// turn, none cutting off another, and an answer to something newer doesn't drop them.
    pub fn for_lane(&self, id: u64) -> Speak {
        Speak { tx: self.tx.clone(), lane: true, turn: Some(id) }
    }

    pub fn send(&self, text: String) -> Result<(), crossbeam_channel::SendError<String>> {
        let shown = crate::ui_state::take_shown_here();
        let speaks = will_speak(&text);
        let caption = link(shown, &text, speaks).or_else(|| {
            // Said without being shown: still written to the log and kept in the conversation,
            // like every line Pano shows (ui_state.rs `put_sources`), with an id of its own so
            // what's heard of it is kept, not what was sent. Pieces of a streamed AI reply are
            // left out: the engine keeps the whole answer.
            if text.starts_with([REPLY, PART]) || !speaks {
                return None;
            }
            let words = said_words(&text);
            if words.trim().is_empty() {
                return None;
            }
            let id = VOICE_ONLY.fetch_add(1, Ordering::Relaxed);
            crate::ui_state::log_said(&words);
            crate::conversation::shown_as(&words, id);
            Some(id)
        });
        if let Some(id) = caption {
            crate::spoken::queued(id);
        }
        let text = tagged(text, self.turn, caption);
        // A task's line never replaces another: its "newest answer" mark goes.
        let text = if self.lane { format!("{LANE}{}", text.strip_prefix(REPLY).unwrap_or(&text)) } else { text };
        self.tx.send(text)
    }

    /// A piece of a reply still being written ([`PART`]), spoken a sentence at a time as each is
    /// whole. The first piece goes like any line (its task's lane and turn, so a reply talked
    /// over is dropped); the rest follow it as they are, and [`Speak::end_parts`] ends it.
    pub fn part(&self, text: &str, first: bool) {
        let _ = if first { self.send(format!("{PART}{text}")) } else { self.tx.send(format!("{PART}{text}")) };
    }

    /// The end of a reply sent in [`Speak::part`]s: whatever's left of it is spoken.
    pub fn end_parts(&self) {
        let _ = self.tx.send(END.to_string());
    }
}

/// The caption a message to the voice is linked to: the one just shown, if it has the same words
/// and the voice will say them.
fn link(shown: Option<(u64, String)>, text: &str, will_speak: bool) -> Option<u64> {
    let (id, caption) = shown?;
    (will_speak && same_words(&key(&caption), &key(&said_words(text)))).then_some(id)
}

/// A voice channel for tests: what's sent comes out of the receiver.
#[cfg(test)]
pub fn test_channel() -> (Speak, crossbeam_channel::Receiver<String>) {
    let (tx, rx) = crossbeam_channel::unbounded();
    (Speak { tx, lane: false, turn: None }, rx)
}

/// Whether the voice will say this message (rather than skip it).
fn will_speak(text: &str) -> bool {
    let t = text.trim_start_matches([REPLY, PART]);
    live() && (enabled() || t.starts_with(ALWAYS))
}

/// The words of a message, without its markers (and, for lines in voices, without the voices).
fn said_words(text: &str) -> String {
    let t = untone(text.trim_start_matches([REPLY, PART, ALWAYS])).0;
    match t.strip_prefix(IN_VOICE) {
        Some(body) => body.lines().filter_map(|l| l.split_once('\u{1f}')).map(|(_, l)| l).collect::<Vec<_>>().join(" "),
        None => t.to_string(),
    }
}

/// A message to the voice with the turn it answers and the caption it was shown as after its words.
fn tagged(text: String, turn: Option<u64>, caption: Option<u64>) -> String {
    let text = match turn {
        Some(t) => format!("{text}{TURN}{t}"),
        None => text,
    };
    match caption {
        Some(id) => format!("{text}{CAPTION}{id}"),
        None => text,
    }
}

/// A message (its caption id already taken off) without the turn it answers, and the turn.
fn untag_turn(msg: &str) -> (String, Option<u64>) {
    match msg.rsplit_once(TURN) {
        Some((text, id)) => match id.parse() {
            Ok(id) => (text.to_string(), Some(id)),
            Err(_) => (msg.to_string(), None),
        },
        None => (msg.to_string(), None),
    }
}

/// A message without its caption id, and the id.
fn untag(msg: &str) -> (String, Option<u64>) {
    match msg.rsplit_once(CAPTION) {
        Some((text, id)) => match id.parse() {
            Ok(id) => (text.to_string(), Some(id)),
            Err(_) => (msg.to_string(), None),
        },
        None => (msg.to_string(), None),
    }
}

/// Whether a voice is playing replies: the bar then shows a reply's words as they're heard
/// (overlay.rs), not before.
static LIVE: AtomicBool = AtomicBool::new(false);

pub fn live() -> bool {
    LIVE.load(Ordering::Relaxed)
}

/// Pano's voice is making sound right now: the bar keeps its message up until it's done.
static SPEAKING_NOW: AtomicBool = AtomicBool::new(false);

pub fn speaking_now() -> bool {
    SPEAKING_NOW.load(Ordering::Relaxed)
}

/// Notified whenever Pano's voice starts or stops making sound, and when Pano is turned off, so
/// what waits for a line to be said wakes at once (chime.rs, engine/setup.rs, home/mod.rs).
pub static SPEECH: crate::waits::Signal = crate::waits::Signal::new();

/// When Pano's voice last went quiet: a question's wait for its answer counts from then.
static WENT_QUIET: Mutex<Option<Instant>> = Mutex::new(None);

/// Pano's voice stopped making sound.
fn went_quiet() {
    if let Ok(mut q) = WENT_QUIET.lock() {
        *q = Some(Instant::now());
    }
    SPEAKING_NOW.store(false, Ordering::Relaxed);
    SPEECH.notify();
}

/// When Pano's voice last went quiet; None if it hasn't spoken yet.
pub fn went_quiet_at() -> Option<Instant> {
    WENT_QUIET.lock().ok().and_then(|q| *q)
}

/// What's compared to tell that a caption and a spoken line are the same words.
fn key(text: &str) -> String {
    // A code shown in the bubble isn't spoken (overlay::code).
    crate::overlay::without_codes(text)
        .chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).take(48).collect()
}

fn same_words(a: &str, b: &str) -> bool {
    !a.is_empty() && !b.is_empty() && (a.starts_with(b) || b.starts_with(a))
}

/// Moves whatever is waiting on the channel into `queue`; true when an answer to something newer
/// ([`REPLY`]) is among it.
fn newer_waiting(rx: &crossbeam_channel::Receiver<String>, queue: &mut VecDeque<String>) -> bool {
    while let Ok(m) = rx.try_recv() {
        queue.push_back(m);
    }
    queue.iter().any(|m| m.starts_with(REPLY))
}

/// Drops what an answer to something newer replaces: everything before the last [`REPLY`]. Returns
/// how many were dropped.
fn drop_replaced(current: &mut String, queue: &mut VecDeque<String>) -> usize {
    let Some(last) = queue.iter().rposition(|m| m.starts_with(REPLY)) else { return 0 };
    // A task's lines (plan AA) stay, in their order, before the answer; the rest go, and their
    // captions are never heard, so they don't show (spoken.rs).
    let older: Vec<String> = std::iter::once(std::mem::take(current)).chain(queue.drain(..last)).collect();
    let mut dropped = 0;
    let mut kept = vec![];
    for m in older {
        if m.starts_with(LANE) {
            kept.push(m);
        } else {
            if let (_, Some(id)) = untag(&m) {
                crate::spoken::replaced(id);
            }
            dropped += 1;
        }
    }
    for m in kept.into_iter().rev() {
        queue.push_front(m);
    }
    *current = queue.pop_front().unwrap_or_default();
    dropped
}

/// A reply arriving in pieces. Whatever writes the reply (the AI's stream) calls [`Self::chunk`]
/// with each piece and [`Self::end`] when it's done; Pano starts speaking the first sentence
/// while the rest is still coming.
#[allow(dead_code)] // Fed by part H's streamed replies once that's merged.
pub trait ReplyStream {
    fn chunk(&mut self, text: &str);
    fn end(&mut self);
}

/// Drops every line waiting for the voice (on the channel and taken off it early), except those
/// that must be heard ([`ALWAYS`]): someone talked over Pano with words. Returns how many went.
fn drop_waiting(rx: &crossbeam_channel::Receiver<String>, queue: &mut VecDeque<String>) -> usize {
    newer_waiting(rx, queue);
    let before = queue.len();
    queue.retain(|m| {
        let (text, caption) = untag(m);
        let keep = text.trim_start_matches([LANE, REPLY, PART]).starts_with(ALWAYS);
        if !keep {
            if let Some(id) = caption {
                crate::spoken::replaced(id);
            }
        }
        keep
    });
    before - queue.len()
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
pub fn stream(tx: &Speak, always: bool) -> Streamed {
    Streamed { tx: tx.tx.clone(), always, ended: false }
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

pub fn spawn(running: Arc<AtomicBool>, echo: Arc<Echo>) -> Speak {
    let (tx, rx) = crossbeam_channel::unbounded::<String>();
    // Load the model now, beside everything else starting, so the first reply doesn't wait.
    std::thread::Builder::new()
        .name("voice-load".into())
        .spawn(|| {
            if let Err(e) = model() {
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
            crate::spoken::set_clock(speaker.as_ref().map(|s| s.ctl.clone()));
            LIVE.store(speaker.is_some(), Ordering::Relaxed);
            // Messages taken off the channel early, to see whether a newer answer is among them.
            let mut queue: VecDeque<String> = VecDeque::new();
            while running.load(Ordering::Relaxed) {
                let mut msg = match queue.pop_front().map(Ok).unwrap_or_else(|| rx.recv_timeout(Duration::from_millis(300))) {
                    Ok(t) => t,
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => break,
                };
                // An answer to something asked since replaces this, and anything else before it.
                if newer_waiting(&rx, &mut queue) {
                    let n = drop_replaced(&mut msg, &mut queue);
                    if n > 0 {
                        crate::logs::append("voice", &format!("skipped {n} older line{} for the newest answer", if n == 1 { "" } else { "s" }));
                    }
                }
                // A task's line plays to its end: a newer answer waits behind it (plan AA).
                let from_lane = msg.starts_with(LANE);
                let msg = msg.strip_prefix(LANE).unwrap_or(&msg);
                let msg = msg.strip_prefix(REPLY).unwrap_or(msg).to_string();
                // A stray end of a stream that was skipped.
                if msg.starts_with(END) {
                    continue;
                }
                // The caption it was shown as, if any: told what's heard of it (spoken.rs).
                let (msg, caption) = untag(&msg);
                // The turn it answers, if it's a task's.
                let (msg, turn) = untag_turn(&msg);
                let streamed = msg.starts_with(PART);
                let msg = msg.strip_prefix(PART).unwrap_or(&msg).to_string();
                // Spoken replies are off: the caption under the bubble still shows them.
                let (first_text, always) = match msg.strip_prefix(ALWAYS) {
                    Some(t) => (t.to_string(), true),
                    None => (msg, false),
                };
                // The tone the line's kind calls for, if the code that sent it knows one.
                let (first_text, tone) = {
                    let (t, tone) = untone(&first_text);
                    (t.to_string(), tone)
                };
                // Its turn was talked over, stopped or replaced, however late it comes: never
                // heard, and the conversation keeps it as not said (owner's log, Dec 26, 2026).
                // A question waiting for a spoken yes, or the terms, still comes.
                if let Some(t) = turn.filter(|_| too_late(turn, always)) {
                    if let Some(id) = caption {
                        crate::spoken::replaced(id);
                    }
                    crate::logs::append("voice", &format!("dropped a line of task {t}, which you talked over or was stopped"));
                    if streamed {
                        while let Ok(m) = queue.pop_front().map(Ok).unwrap_or_else(|| rx.recv_timeout(Duration::from_secs(120))) {
                            if m.starts_with(END) {
                                break;
                            }
                        }
                    }
                    continue;
                }
                let skip = (!enabled() && !always) || speaker.is_none();
                let model = if skip {
                    None
                } else {
                    match model() {
                        Ok(m) => Some(m),
                        Err(e) => {
                            crate::logs::append("voice", &e);
                            None
                        }
                    }
                };
                let (Some(sp), Some(model)) = (speaker.as_ref().filter(|_| !skip), model) else {
                    if let Some(id) = caption {
                        crate::spoken::silent(id);
                    }
                    // Not said aloud: a question in it is waiting for its answer now (answering.rs).
                    crate::answering::finished_speaking(&first_text);
                    // Still read the rest of a streamed reply, so its pieces aren't taken for
                    // new messages.
                    if streamed {
                        while let Ok(m) = queue.pop_front().map(Ok).unwrap_or_else(|| rx.recv_timeout(Duration::from_secs(120))) {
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
                echo.drop_waiting.store(false, Ordering::Relaxed);
                echo.speaking.store(true, Ordering::Relaxed);
                SPEAKING_NOW.store(true, Ordering::Relaxed);
                SPEECH.notify();
                let ctl = &sp.ctl;
                ctl.start();
                // Full loudness, in case the last reply ended while it was faded down.
                ctl.fade_to(1.0, 1.0);
                let stopping = || echo.hush.load(Ordering::Relaxed) || echo.cut.load(Ordering::Relaxed) || !running.load(Ordering::Relaxed);
                // A newer answer came: this one stops where it is, with the short fade.
                let mut replaced = false;
                let asked = Instant::now();
                let mut first = true;
                let mut said_all = String::new();
                // Lines in given voices (hearing the voices): said in order, then done.
                let mut voiced: Option<Vec<(String, String)>> = first_text.strip_prefix(IN_VOICE).map(|body| {
                    body.lines()
                        .filter_map(|l| l.split_once('\u{1f}'))
                        .map(|(v, t)| (v.to_string(), to_say(&crate::lang::tr(t))))
                        .collect()
                });
                // Pano's own lines in the current language (lang/mod.rs); a reply being streamed
                // is the AI's, already in it.
                let first_text = if streamed { first_text } else { crate::lang::tr(&first_text).into_owned() };
                let mut buf = if voiced.is_some() { String::new() } else { to_say(&first_text) };
                if let Some(id) = caption {
                    let words = match &voiced {
                        Some(lines) => lines.iter().map(|(_, t)| t.split_whitespace().count()).sum(),
                        None => buf.split_whitespace().count(),
                    };
                    crate::spoken::taken(id, words);
                }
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
                        if stopping() || replaced {
                            break;
                        }
                        // A streamed reply's tool output can span pieces: taken out once whole.
                        let sentence = if pause { sentence } else { crate::ui_state::no_raw_output(&sentence) };
                        if sentence.trim().is_empty() {
                            continue;
                        }
                        if !from_lane && newer_waiting(&rx, &mut queue) {
                            replaced = true;
                            ctl.stop();
                            break;
                        }
                        // Words the text marks with `*` are said with emphasis, without the marks.
                        let (sentence, stressed) = crate::intonation::emphasis(&sentence);
                        said_all.push_str(&sentence);
                        said_all.push(' ');
                        echo.record(&said_all);
                        let made = Instant::now();
                        // The first sentence of a reply starts with its first few words, made on
                        // their own so they play sooner; the rest is made while they play.
                        let split = if first && !pause && !old_computer() { crate::voices::first_piece(&sentence) } else { None };
                        let pieces: Vec<String> = match split {
                            Some((head, tail)) => vec![head, tail],
                            None => vec![sentence.clone()],
                        };
                        let last = pieces.len() - 1;
                        // How the sentence sounds (intonation.rs): its tone, emphasis and list
                        // rises on every piece, its end pitch on the last.
                        let mut whole = crate::intonation::shape(crate::intonation::lang_of_voice(&voice), &sentence, tone);
                        whole.emphasis = stressed;
                        let mut before = String::new();
                        for (n, piece) in pieces.iter().enumerate() {
                            if n > 0 && (stopping() || (!from_lane && newer_waiting(&rx, &mut queue))) {
                                break;
                            }
                            let shape = whole.piece(&before, piece, n == last);
                            before.push_str(piece);
                            before.push(' ');
                            let made_now = if pause { model.say_shaped(&voice, piece, 1.0, &shape).map(Said::Voice).map_err(|e| format!("{e:#}")) } else { make(&model, &voice, piece, &shape) };
                            match made_now {
                                Ok(Said::Voice(mut s)) => {
                                    // Pieces of one sentence join where the sound does, as the
                                    // model would have said them in one go.
                                    if n < last {
                                        s.trim_end();
                                    }
                                    // A reply starts with its first sound, not the model's third
                                    // of a second of quiet; a later piece carries straight on.
                                    if first || n > 0 {
                                        s.trim_start(crate::voices::KEEP_LEAD);
                                    }
                                    let base = ctl.end();
                                    let marks: Vec<u64> = s.marks.iter().map(|&m| base + m as u64).collect();
                                    // Stopped while this was being made: it's never heard.
                                    if !ctl.push(&s.samples, &marks) {
                                        break;
                                    }
                                    if let Some(id) = caption {
                                        crate::spoken::played(id, piece.split_whitespace().count(), base, base + s.samples.len() as u64);
                                    }
                                    if first && n == 0 {
                                        crate::logs::append(
                                            "voice",
                                            &format!(
                                                "first sound {:.0} ms after the reply started ({:.2} s of speech made in {:.0} ms{})",
                                                asked.elapsed().as_secs_f32() * 1000.0,
                                                s.samples.len() as f32 / 24_000.0,
                                                made.elapsed().as_secs_f32() * 1000.0,
                                                if last > 0 { ", the rest of the sentence made while it plays" } else { "" }
                                            ),
                                        );
                                    }
                                }
                                Ok(Said::Old(samples)) => {
                                    let base = ctl.end();
                                    if !ctl.push(&samples, &[]) {
                                        break;
                                    }
                                    if let Some(id) = caption {
                                        crate::spoken::played(id, piece.split_whitespace().count(), base, base + samples.len() as u64);
                                    }
                                }
                                Err(e) => crate::logs::append("voice", &format!("couldn't speak \"{piece}\": {e}")),
                            }
                            // From the end of what the person said to this first sound (latency.rs).
                            if first && n == 0 {
                                if let Some(line) = crate::latency::first_sound(asked) {
                                    crate::logs::append("trace", &line);
                                }
                            }
                        }
                        if pause {
                            // A short pause between voices; a stop during it ends at once.
                            let base = ctl.end();
                            let marks: Vec<u64> = (0..9_600).step_by(1_200).map(|m| base + m as u64).collect();
                            ctl.push(&vec![0.0; 9_600], &marks);
                        }
                        first = false;
                    }
                    if done || stopping() || replaced {
                        break;
                    }
                    // The next piece of the streamed reply.
                    match queue.pop_front().map(Ok).unwrap_or_else(|| rx.recv_timeout(Duration::from_secs(60))) {
                        Ok(m) if m.starts_with(END) => done = true,
                        // An answer to something newer: this reply ends here.
                        Ok(m) if m.starts_with(REPLY) => {
                            queue.push_front(m);
                            replaced = true;
                            ctl.stop();
                            done = true;
                        }
                        Ok(m) => {
                            let m = m.strip_prefix(PART).unwrap_or(&m);
                            // Tool output is taken out per sentence below, once whole.
                            let more = spoken_as(crate::profile::fill(m.strip_prefix(ALWAYS).unwrap_or(m)));
                            if let Some(id) = caption {
                                crate::spoken::more_words(id, more.split_whitespace().count());
                            }
                            buf.push_str(&more);
                        }
                        Err(_) => done = true,
                    }
                }
                // A streamed reply that was stopped: read its remaining pieces.
                if !done {
                    while let Ok(m) = queue.pop_front().map(Ok).unwrap_or_else(|| rx.recv_timeout(Duration::from_secs(60))) {
                        if m.starts_with(END) {
                            break;
                        }
                        if m.starts_with(REPLY) {
                            queue.push_front(m);
                            break;
                        }
                    }
                }
                // Until it's all been played, or it's stopped.
                let longest = Instant::now() + Duration::from_secs(300);
                while ctl.playing() && running.load(Ordering::Relaxed) && Instant::now() < longest {
                    if echo.hush.swap(false, Ordering::Relaxed) || (!replaced && !from_lane && newer_waiting(&rx, &mut queue)) {
                        replaced = true;
                        ctl.stop();
                    }
                    std::thread::sleep(Duration::from_millis(15));
                }
                if !running.load(Ordering::Relaxed) {
                    ctl.stop();
                }
                // Talked over with words: what waited behind this reply goes with it.
                if echo.drop_waiting.swap(false, Ordering::Relaxed) {
                    let n = drop_waiting(&rx, &mut queue);
                    if n > 0 {
                        crate::logs::append("voice", &format!("dropped {n} line{} waiting behind the reply you talked over", if n == 1 { "" } else { "s" }));
                    }
                }
                // Heard to here: all of it, or as far as it got before it was stopped.
                if let Some(id) = caption {
                    let stopped = replaced || echo.cut_or_hushed() || !running.load(Ordering::Relaxed);
                    crate::spoken::ended(id, stopped);
                }
                if let Ok(mut q) = echo.quiet_since.lock() {
                    *q = Some(Instant::now());
                }
                echo.speaking.store(false, Ordering::Relaxed);
                went_quiet();
                crate::moments::quiet();
                // The voice has said it (or stopped): a question in it is waiting for its answer.
                crate::answering::finished_speaking(&said_all);
            }
            LIVE.store(false, Ordering::Relaxed);
            if let Some(sp) = &speaker {
                sp.ctl.stop();
                std::thread::sleep(Duration::from_millis(30));
            }
            if let Ok(mut c) = echo.ctl.lock() {
                *c = None;
            }
        })
        .expect("spawn voice thread");
    Speak { tx, lane: false, turn: None }
}

/// Plays samples made elsewhere (the song) in Pano's place, with the echo check told the words.
pub fn play(echo: &Echo, samples: &[f32], words: &str) -> bool {
    let Some(ctl) = echo.control() else { return false };
    echo.record(words);
    echo.hush.store(false, Ordering::Relaxed);
    echo.cut.store(false, Ordering::Relaxed);
    echo.speaking.store(true, Ordering::Relaxed);
    SPEECH.notify();
    ctl.start();
    ctl.fade_to(1.0, 1.0);
    ctl.push(samples, &[])
}

#[cfg(test)]
mod tests {
    use super::strip_echo;

    /// The owner's log, Dec 23, 2026, 18:42:24: Pano's own line stopped it as talk-over and came
    /// back as the owner's words. A person repeating a choice Pano offered stays theirs (Dec 21).
    #[test]
    fn its_own_line_misheard_is_its_own_voice() {
        use crate::voice::is_own_line;
        let take = vec!["I'm using your mouse and keyboard now.".to_string()];
        assert!(is_own_line("I'm using my mouse and keyboard.", &take));
        assert!(is_own_line("I'm using your mouse and keyboard now.", &take));
        assert!(!is_own_line("Stop using my mouse and keyboard, I'm doing it myself.", &take));
        assert!(!is_own_line("Stop.", &take));
        assert!(!is_own_line("Mouse and keyboard.", &[]));
        let offer = vec!["I'm speaking in the British voice. Say switch to the American voice to change it.".to_string()];
        assert!(!is_own_line("Switch to the American voice.", &offer));
    }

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
    fn a_word_of_its_own_is_its_own_voice() {
        // Dec 21, 2026: "Hello." heard from Pano's own "Hello! What can I help you with?" was
        // answered, which made Pano say hello again, and again.
        let said = vec!["Hello! What can I help you with?".to_string()];
        assert_eq!(strip_echo("Hello.", &said), "");
        assert_eq!(strip_echo("help you", &said), "");
        // Not its words, or not in its order: the user's.
        assert_eq!(strip_echo("Goodbye.", &said), "Goodbye.");
        assert_eq!(strip_echo("you help", &said), "you help");
        // Answers stay the user's even when Pano said them.
        let asked = vec!["Delete 3 files? Say yes or no.".to_string()];
        assert_eq!(strip_echo("No.", &asked), "No.");
        assert_eq!(strip_echo("Yes.", &asked), "Yes.");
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

    /// The owner's log, Dec 26, 2026, 20:19:56: talked over while saying one task's reply, Pano
    /// stopped, then said another task's reply that had waited behind it ("You are playing
    /// Minecraft, but I cannot watch..."). Words over Pano drop what waited, from every task;
    /// a question waiting for a spoken yes (and the terms) still comes.
    #[test]
    fn talked_over_drops_what_waited_behind() {
        let _turns = super::TURNS_TEST.lock().unwrap_or_else(|e| e.into_inner());
        use super::{drop_waiting, reply, Echo, ALWAYS, LANE};
        use std::collections::VecDeque;
        use std::sync::atomic::Ordering;
        let (tx, rx) = crossbeam_channel::unbounded::<String>();
        let mut queue = VecDeque::new();
        queue.push_back(format!("{LANE}You are playing Minecraft, but I cannot watch exactly what you are doing."));
        tx.send(format!("{LANE}Opening Chrome.")).unwrap();
        tx.send(reply("An older answer.")).unwrap();
        let door = format!("{LANE}{ALWAYS}Send the email to Sam now?");
        tx.send(door.clone()).unwrap();
        assert_eq!(drop_waiting(&rx, &mut queue), 3);
        assert_eq!(Vec::from(queue), vec![door]);
        // Words over Pano are what asks for it.
        let echo = Echo::default();
        echo.cut();
        assert!(echo.drop_waiting.load(Ordering::Relaxed) && echo.cut_or_hushed());
    }

    /// The owner's log, Dec 26, 2026: a task's reply that came after words had talked over Pano (and
    /// dropped what waited) was still said. Each line carries the turn it answers; one whose turn was
    /// open when the words came is dropped whenever it arrives, as is one whose task was stopped. A
    /// question waiting for a spoken yes still comes, and the words' own answer plays.
    #[test]
    fn a_late_line_of_a_talked_over_turn_is_dropped() {
        let _turns = super::TURNS_TEST.lock().unwrap_or_else(|e| e.into_inner());
        use super::{close_turn, too_late, untag, untag_turn, Echo, ALWAYS, LANE};
        use std::sync::atomic::AtomicBool;
        use std::sync::Arc;
        let (speak, rx) = super::test_channel();
        let earlier = crate::lanes::open("what's on my screen", Arc::new(AtomicBool::new(false)));
        Echo::default().cut();
        let words = crate::lanes::open("I'm not asking how do I crash.", Arc::new(AtomicBool::new(false)));
        // What the voice makes of each line as it arrives.
        let arrives = |rx: &crossbeam_channel::Receiver<String>| {
            let m = rx.try_recv().expect("sent");
            let (m, _caption) = untag(m.strip_prefix(LANE).unwrap_or(&m));
            let (m, turn) = untag_turn(&m);
            let always = m.starts_with(ALWAYS);
            (m, turn, too_late(turn, always))
        };
        speak.for_lane(earlier).send("You are playing Minecraft, but I cannot watch exactly what you are doing.".into()).unwrap();
        let (m, turn, late) = arrives(&rx);
        assert_eq!((m.as_str(), turn), ("You are playing Minecraft, but I cannot watch exactly what you are doing.", Some(earlier)));
        assert!(late, "a reply to a turn that was talked over is said");
        speak.for_lane(earlier).send(format!("{ALWAYS}Send the email to Sam now?")).unwrap();
        assert!(!arrives(&rx).2, "a question waiting for a yes is dropped");
        speak.for_lane(words).send("You make a crafting table from four planks.".into()).unwrap();
        assert!(!arrives(&rx).2, "the answer to the words over Pano is dropped");
        // Not a task's: no turn, never dropped for one.
        speak.send("Okay.".into()).unwrap();
        assert_eq!(arrives(&rx), ("Okay.".to_string(), None, false));
        // A task stopped (or replaced by a newer request): its lines go too, while it runs and after.
        let stopped = crate::lanes::open("open Chrome", Arc::new(AtomicBool::new(false)));
        assert!(!too_late(Some(stopped), false));
        crate::lanes::stop(stopped);
        assert!(too_late(Some(stopped), false));
        crate::lanes::close(stopped);
        close_turn(stopped);
        assert!(too_late(Some(stopped), false));
        for id in [earlier, words] {
            crate::lanes::close(id);
        }
    }

    /// "How's it going?" asked twice while the first was still being answered: the second answer
    /// replaces the first, whether the first is waiting or already playing, so one is heard.
    #[test]
    fn a_newer_answer_replaces_the_older() {
        use super::{drop_replaced, newer_waiting, reply, REPLY};
        use std::collections::VecDeque;
        let (tx, rx) = crossbeam_channel::unbounded::<String>();
        let mut queue = VecDeque::new();
        // Lines that aren't answers to something new (a task's progress) don't replace anything.
        tx.send("Opening Chrome.".into()).unwrap();
        assert!(!newer_waiting(&rx, &mut queue));
        let mut current = queue.pop_front().unwrap();
        assert_eq!(drop_replaced(&mut current, &mut queue), 0);
        // The first answer is taken up; the second arrives before it's made.
        tx.send(reply("It's going well, thanks for asking.")).unwrap();
        tx.send(reply("Pretty good! What can I do for you?")).unwrap();
        let mut current = rx.recv().unwrap();
        assert!(newer_waiting(&rx, &mut queue));
        assert_eq!(drop_replaced(&mut current, &mut queue), 1);
        assert_eq!(current, format!("{REPLY}Pretty good! What can I do for you?"));
        assert!(queue.is_empty());
        // While an answer plays, a newer one waiting is seen (and stops it); a later line that
        // isn't an answer is kept to say after.
        tx.send(reply("Sure.")).unwrap();
        tx.send("Now, what would you like?".into()).unwrap();
        assert!(newer_waiting(&rx, &mut queue));
        let mut current = String::from("Older line.");
        assert_eq!(drop_replaced(&mut current, &mut queue), 1);
        assert_eq!(current, reply("Sure."));
        assert_eq!(queue.len(), 1);
    }

    /// Nothing the voice says keeps a placeholder or a tool's raw output (owner's log, Dec 26,
    /// 2026): the lines from that log, as the voice gets them.
    #[test]
    fn nothing_said_keeps_braces() {
        use super::to_say;
        let log = [
            crate::training_voice::RENEW,
            crate::training_voice::AGREED,
            "That explains the 35-degree forecast you were asking about, I see that represents the overnight high, while 28 degrees is the actual temperature you're experiencing right now.{\"Celsius\": 2.2222222222222223, \"Fahrenheit\": 28.0}",
            "Done, {Name}. [{\"tool\": \"weather\", \"place\": \"Oshkosh\"}]",
        ];
        for line in log {
            let said = to_say(line);
            assert!(!said.contains(['{', '}']), "{said:?}");
            assert!(!said.is_empty());
        }
        assert!(to_say(log[2]).ends_with("experiencing right now."), "{}", to_say(log[2]));
    }

    /// Tasks side by side (plan AA): lines from the tasks queue in the order they come, and an
    /// answer to something newer doesn't drop them; only older answers give way to it.
    #[test]
    fn task_lines_queue_and_nothing_cuts_them_off() {
        use super::{drop_replaced, newer_waiting, reply, test_channel, LANE};
        use std::collections::VecDeque;
        let (speak, rx) = test_channel();
        let game = speak.for_lane(1);
        game.send("I've started playing Minecraft.".into()).unwrap();
        game.send(reply("A newest-answer mark from a task is dropped.")).unwrap();
        let first = rx.recv().unwrap();
        assert!(first.starts_with(LANE), "{first:?}");
        let second = rx.recv().unwrap();
        assert!(second.starts_with(LANE) && !second.contains(super::REPLY), "{second:?}");
        // A question's answer arrives while the task's line is up and another waits.
        let (tx, rx) = crossbeam_channel::unbounded::<String>();
        let mut queue = VecDeque::new();
        tx.send(format!("{LANE}Found the recipe.")).unwrap();
        tx.send("An older answer.".into()).unwrap();
        tx.send(reply("A crafting table takes four planks.")).unwrap();
        let mut current = format!("{LANE}Playing Minecraft now.");
        assert!(newer_waiting(&rx, &mut queue));
        assert_eq!(drop_replaced(&mut current, &mut queue), 1, "only the older answer gives way");
        assert_eq!(current, format!("{LANE}Playing Minecraft now."));
        assert_eq!(queue.pop_front().unwrap(), format!("{LANE}Found the recipe."));
        assert_eq!(queue.pop_front().unwrap(), reply("A crafting table takes four planks."));
    }

    /// A reply sent just after it was shown, in the same words, is linked to its caption, so the
    /// bar shows it as it's heard (spoken.rs); other words, or a voice that won't say it, aren't.
    #[test]
    fn links_a_reply_to_the_caption_it_was_shown_as() {
        use super::{link, said_words, untag, ALWAYS, IN_VOICE, REPLY};
        let shown = Some((7, "Thanks, Jordan.\nIf you ever want to stop, just let me know.".to_string()));
        assert_eq!(link(shown.clone(), &format!("{REPLY}Thanks, Jordan. If you ever want to stop, just let me know."), true), Some(7));
        assert_eq!(link(shown.clone(), "Something else entirely.", true), None);
        assert_eq!(link(shown, "Thanks, Jordan.", false), None, "not said: not linked");
        assert_eq!(link(None, "Thanks, Jordan.", true), None);
        // Lines in voices: their words, not the voices'.
        assert_eq!(said_words(&format!("{ALWAYS}{IN_VOICE}af_heart\u{1f}Hello there.\nam_adam\u{1f}Hi.")), "Hello there. Hi.");
        assert_eq!(untag("Hello.\u{6}12"), ("Hello.".to_string(), Some(12)));
        assert_eq!(untag("Hello."), ("Hello.".to_string(), None));
    }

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

/// Pano's words with its new name (name.rs). The terms, read while nothing may stop them
/// (interrupt.rs `hold`), stay word for word.
fn spoken_as(text: String) -> String {
    text
}

/// A line as the voice says it: the user's name in (or left out, with no name: profile.rs), no
/// raw tool output (ui_state.rs `no_raw_output`), Pano's new name. Every line the voice model
/// gets passes here, so none is said with a placeholder or a tool's JSON in it.
pub(crate) fn to_say(text: &str) -> String {
    spoken_as(crate::ui_state::no_raw_output(&crate::profile::fill(text)))
}
