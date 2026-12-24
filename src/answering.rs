//! An answer to Pano's own question. When Pano's last words were a question ("Would you like Pro
//! billed monthly or yearly?"), what's said next is very likely the answer, so it isn't dropped:
//!
//! - **Heard as the choices.** Speech recognition is shown the question as the words before the
//!   answer (whisper.rs), so "monthly" is heard as "monthly", not "mentally". A word still heard
//!   a little differently from one of the choices the question offered is put right
//!   ([`correct`]: "Less do mentally" is "Less do monthly").
//! - **Kept for Pano.** While the question is open, the first thing said goes to the main model
//!   even if the router would drop it as not for Pano: very likely the answer, and the main model,
//!   with the whole conversation, decides what it means.
//!
//! The question opens when Pano's voice finishes saying it (the end of its playback, voice.rs),
//! or, with spoken replies off, when the voice passes over it. It closes when Pano says anything
//! else, when a task starts, or once the person has said one thing. Only questions Pano asked in its
//! own words count: a question Pano asks while it waits for a spoken yes (screen_guard.rs) has its
//! own listening.

#[cfg(not(test))]
use std::sync::Mutex;

#[derive(Clone, Debug, PartialEq)]
enum State {
    /// Pano is still saying it.
    Saying(String),
    Open(String),
}

/// The question, and the end of the line Pano's voice last finished ([`ending`]): a short line can
/// finish before it's added to the conversation.
#[derive(Default)]
struct Shared {
    state: Option<State>,
    finished: String,
}

#[cfg(not(test))]
static SHARED: Mutex<Shared> = Mutex::new(Shared { state: None, finished: String::new() });

#[cfg(not(test))]
fn with<T>(f: impl FnOnce(&mut Shared) -> T) -> T {
    f(&mut SHARED.lock().unwrap_or_else(|e| e.into_inner()))
}

// Each test thread has its own, so tests that add to a conversation don't move another's question.
#[cfg(test)]
thread_local! {
    static SHARED: std::cell::RefCell<Shared> = std::cell::RefCell::new(Shared::default());
}

#[cfg(test)]
fn with<T>(f: impl FnOnce(&mut Shared) -> T) -> T {
    SHARED.with(|s| f(&mut s.borrow_mut()))
}

/// A line's last sentence: the question, when the line ends in one.
fn last_sentence(text: &str) -> &str {
    let t = text.trim().trim_end_matches(['.', '!', '?', ' ']);
    let from = t.rfind(['.', '!', '?']).map_or(0, |i| i + 1);
    text.trim()[from..].trim()
}

/// A line's last sentence, letters and digits only, to tell the line said from the line shown
/// (the voice's copy can differ in punctuation and spacing). The person's name and Pano's own go
/// in first, as the voice says them: "Want to join, {name}?" is said "Want to join, Jordan?".
fn ending(text: &str) -> String {
    let said = crate::name::said(&crate::profile::fill(text));
    last_sentence(&said).chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Pano is still saying a question (for the log: something heard then isn't taken as its answer).
pub fn saying() -> Option<String> {
    match get()? {
        State::Saying(q) => Some(q),
        State::Open(_) => None,
    }
}

fn set(s: Option<State>) {
    with(|x| x.state = s);
}

fn get() -> Option<State> {
    with(|x| x.state.clone())
}

/// Pano said or showed `line`: a question waits to be heard out (open at once if the voice has
/// already finished it); anything else closes the one before.
pub fn said(line: &str) {
    let line = line.trim();
    let done = !line.is_empty() && with(|x| x.finished == ending(line));
    set(line.ends_with('?').then(|| if done { State::Open(line.to_string()) } else { State::Saying(line.to_string()) }));
}

/// Pano's voice finished `line` (or passed over it, with spoken replies off): if it's the question
/// being said, the question is open.
pub fn finished_speaking(line: &str) {
    let end = ending(line);
    with(|x| {
        if let Some(State::Saying(q)) = x.state.clone() {
            if ending(&q) == end {
                #[cfg(not(test))]
                crate::logs::append("answering", &format!("waiting for the answer to \"{}\"", last_sentence(&q)));
                x.state = Some(State::Open(q));
            }
        }
        x.finished = end;
    });
}

/// The person said something, or a task started: the question has had its turn.
pub fn close() {
    set(None);
}

/// Pano's open question, if one is waiting for its answer.
pub fn open() -> Option<String> {
    match get()? {
        State::Open(q) => Some(q),
        State::Saying(_) => None,
    }
}

/// The words speech recognition is shown before the answer: the question's own sentence, while
/// Pano says it and after (None when there's none). Only the question: a long line before it
/// would crowd Whisper's short previous text.
pub fn hint() -> Option<String> {
    match get()? {
        State::Saying(q) | State::Open(q) => Some(last_sentence(&q).to_string()),
    }
}

/// The choices a question offers, lower case: the words either side of each "or", and the list
/// before it ("Plus, Pro, or Max"), plus yes and no.
pub fn options(question: &str) -> Vec<String> {
    let words: Vec<(String, bool)> = question
        .split_whitespace()
        .map(|w| {
            let listed = w.ends_with(',');
            (w.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'' && c != '$' && c != '.').trim_end_matches('.').to_lowercase(), listed)
        })
        .filter(|(w, _)| !w.is_empty())
        .collect();
    let mut out: Vec<String> = vec!["yes".into(), "no".into()];
    // Words that only lead into a list ("would you like, Plus, Pro, or Max").
    const LEAD: &[&str] = &["like", "want", "prefer", "is", "be", "it", "to", "the", "a", "an", "do", "you", "either"];
    let mut add = |w: &str| {
        if !LEAD.contains(&w) && !out.iter().any(|o| o == w) {
            out.push(w.to_string());
        }
    };
    for (i, (w, _)) in words.iter().enumerate() {
        if w != "or" {
            continue;
        }
        if let Some((after, _)) = words.get(i + 1) {
            add(after);
        }
        // Back through the list: "Plus, Pro, or Max".
        let mut j = i;
        while j > 0 {
            j -= 1;
            add(&words[j].0);
            if j == 0 || !words[j - 1].1 {
                break;
            }
        }
    }
    out
}

/// How alike two words are, 0 to 1 (1: the same): the share of letters that match after the
/// fewest changes.
fn alike(a: &str, b: &str) -> f32 {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            cur.push((prev[j] + usize::from(ca != cb)).min(prev[j + 1] + 1).min(cur[j] + 1));
        }
        prev = cur;
    }
    1.0 - prev[b.len()] as f32 / a.len().max(b.len()).max(1) as f32
}

/// The utterance with any word heard a little differently from one of `options` put right, and
/// whether it names one of them. Only words of three letters or more change, each to the one
/// choice it's closest to.
pub fn correct(utterance: &str, options: &[String]) -> (String, bool) {
    let mut named = false;
    let fixed: Vec<String> = utterance
        .split(' ')
        .map(|raw| {
            let start = raw.find(|c: char| c.is_alphanumeric()).unwrap_or(raw.len());
            let end = raw.rfind(|c: char| c.is_alphanumeric()).map_or(start, |e| e + 1);
            let word = raw[start..end.max(start)].to_lowercase();
            if word.is_empty() {
                return raw.to_string();
            }
            if options.contains(&word) {
                named = true;
                return raw.to_string();
            }
            if word.chars().count() < 3 {
                return raw.to_string();
            }
            let mut best: Option<(&String, f32)> = None;
            let mut tie = false;
            for o in options.iter().filter(|o| o.chars().count() >= 3) {
                let s = alike(&word, o);
                match best {
                    Some((_, b)) if (s - b).abs() < 1e-6 => tie = true,
                    Some((_, b)) if s < b => {}
                    _ => {
                        best = Some((o, s));
                        tie = false;
                    }
                }
            }
            match best {
                Some((o, s)) if s >= 0.6 && !tie => {
                    named = true;
                    format!("{}{o}{}", &raw[..start], &raw[end.max(start)..])
                }
                _ => raw.to_string(),
            }
        })
        .collect();
    (fixed.join(" "), named)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PERIOD: &str = "Would you like Pro billed monthly or yearly?";
    const PLAN: &str = "Which plan would you like, Plus, Pro, or Max, and should it be billed monthly or yearly?";

    #[test]
    fn finds_the_choices_a_question_offers() {
        let o = options(PERIOD);
        assert!(o.contains(&"monthly".into()) && o.contains(&"yearly".into()), "{o:?}");
        let o = options(PLAN);
        for w in ["plus", "pro", "max", "monthly", "yearly"] {
            assert!(o.contains(&w.to_string()), "{w}: {o:?}");
        }
        // A question without "or" offers yes and no.
        assert_eq!(options("Should I open the checkout for Pro by the month?"), vec!["yes", "no"]);
    }

    /// Owner's report, Dec 23, 2026: "Let's do monthly" heard as "Less do mentally" was dropped.
    #[test]
    fn puts_misheard_choices_right() {
        let o = options(PERIOD);
        assert_eq!(correct("Less do mentally.", &o), ("Less do monthly.".to_string(), true));
        assert_eq!(correct("early please", &o), ("yearly please".to_string(), true));
        assert_eq!(correct("Let's do yearly.", &o), ("Let's do yearly.".to_string(), true));
        let o = options(PLAN);
        assert_eq!(correct("Let's do Pro.", &o), ("Let's do Pro.".to_string(), true));
        assert_eq!(correct("max, monthly", &o).1, true);
        // Words that aren't near any choice stay as they were, and don't count as an answer.
        assert_eq!(correct("what's the weather in Paris", &o), ("what's the weather in Paris".to_string(), false));
        assert_eq!(correct("Open Spotify", &options(PERIOD)).1, false);
    }

    /// Every test here moves the one question state: run as one test so they don't race.
    #[test]
    fn a_question_opens_when_said_and_closes_on_each_event() {
        // Opens only when the voice finishes saying it.
        said(PERIOD);
        assert_eq!(open(), None);
        assert_eq!(hint().as_deref(), Some(PERIOD), "heard as its choices while it's being said");
        finished_speaking("Something else.");
        assert_eq!(open(), None, "another line ending isn't this one");
        finished_speaking("Pro is $20 a month. Would you like Pro billed monthly or yearly");
        assert_eq!(open().as_deref(), Some(PERIOD));
        // Pano says anything else: closed.
        said("Okay, the checkout is open.");
        assert_eq!(open(), None);
        assert_eq!(hint(), None);
        // A short line the voice finished before it reached the conversation opens at once.
        finished_speaking(PLAN);
        said(PLAN);
        assert_eq!(open().as_deref(), Some(PLAN));
        // A task starting closes it.
        close();
        assert_eq!(open(), None);
        // Something heard closes it (conversation.rs closes it for every line heard), and Pano's
        // line through the conversation is a question waiting to be said.
        let talk = crate::conversation::Recent::default();
        talk.pano(PERIOD);
        finished_speaking(PERIOD);
        assert_eq!(open().as_deref(), Some(PERIOD));
        talk.push("Less do mentally.".into());
        assert_eq!(open(), None);
        // Only the question's own sentence is the hint.
        said("Pro is $20 a month, or $200 a year. Would you like it monthly or yearly?");
        assert_eq!(hint().as_deref(), Some("Would you like it monthly or yearly?"));
        close();
        // The end of speech with no question waiting opens nothing.
        finished_speaking("Hello.");
        assert_eq!(open(), None);
        // A question with the person's name in it opens when the voice has said it with the name.
        let named = "The Training Program lets me learn from how you use your apps. Want to join, {name}?";
        said(named);
        assert_eq!(saying().as_deref(), Some(named));
        finished_speaking(&crate::profile::fill(named));
        assert_eq!(open().as_deref(), Some(named));
        // The owner's answer, Dec 23, 2026: "Yes, I would." is the first thing said after it, so
        // it goes to the main model (engine.rs), which has the join_training tool.
        talk.push("Yes, I would.".into());
        assert_eq!(open(), None, "one answer per question");
    }
}
