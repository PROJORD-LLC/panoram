//! An answer to Pano's own question. When Pano's last words were a question ("Would you like Pro
//! billed monthly or yearly?"), what's said next is very likely the answer, so it isn't dropped:
//!
//! - **Heard as the choices.** Speech recognition is shown the question as the words before the
//!   answer (whisper.rs), so "monthly" is heard as "monthly", not "mentally". A word still heard
//!   a little differently from one of the choices the question offered is put right
//!   ([`correct`]: "Less do mentally" is "Less do monthly").
//! - **Kept for Pano.** If the router would drop it as not for Pano, it goes to Pano anyway when it
//!   names one of the choices, or when it's the first thing said soon after the question
//!   ([`keep`]). The main model, with the whole conversation, decides what it means.
//!
//! Only questions Pano asked in its own words count: a question Pano asked while it waits for a
//! spoken yes (screen_guard.rs) has its own listening.

use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long after Pano finished asking an answer naming one of its choices is still taken as the
/// answer.
const NAMED_WITHIN: Duration = Duration::from_secs(60);
/// How long after Pano finished asking the first thing said is taken as the answer, whatever it is.
const FIRST_WITHIN: Duration = Duration::from_secs(20);
/// Characters Pano says a second, about: a long question takes a while to say, and the time to
/// answer starts when it ends.
const CHARS_A_SECOND: f32 = 14.0;

/// Pano's open question and when it was asked: set when Pano's line ends in a question mark,
/// cleared by the next thing heard (conversation.rs).
static OPEN: Mutex<Option<(Instant, String)>> = Mutex::new(None);

/// Pano said `line` (a question opens; anything else closes the one before), or something was
/// heard (`line` None: the question has had its answer).
pub fn said(line: Option<&str>) {
    let open = line.map(str::trim).filter(|l| l.ends_with('?')).map(|l| (Instant::now(), l.to_string()));
    *OPEN.lock().unwrap_or_else(|e| e.into_inner()) = open;
}

/// Pano's open question, and how long ago Pano finished saying it (zero while it's still being
/// said), if that was in the last minute.
pub fn open() -> Option<(String, Duration)> {
    let (at, q) = OPEN.lock().unwrap_or_else(|e| e.into_inner()).clone()?;
    let ago = since_said(&q, at.elapsed());
    (ago < NAMED_WITHIN).then_some((q, ago))
}

/// How long ago a line was finished, `elapsed` after Pano started saying it.
fn since_said(line: &str, elapsed: Duration) -> Duration {
    elapsed.saturating_sub(Duration::from_secs_f32(line.chars().count() as f32 / CHARS_A_SECOND))
}

/// The words speech recognition is shown before the answer: the question itself, as it was
/// said just before (None when no question is open), its last 200 characters at most, in whole
/// words: the decoder's previous text is kept short.
pub fn hint() -> Option<String> {
    open().map(|(q, _)| {
        let n = q.chars().count();
        if n <= 200 {
            return q;
        }
        let tail: String = q.chars().skip(n - 200).collect();
        tail.split_once(' ').map(|(_, t)| t.to_string()).unwrap_or(tail)
    })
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

/// Whether an utterance the router dropped goes to Pano after all, as the answer to its question:
/// it names one of the choices, or it's the first thing said soon after the question.
pub fn keep(named: bool, asked_ago: Duration) -> bool {
    named || asked_ago < FIRST_WITHIN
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

    #[test]
    fn the_time_to_answer_starts_when_the_question_ends() {
        let long = "x".repeat(280);
        assert_eq!(since_said(&long, Duration::from_secs(10)), Duration::ZERO);
        assert_eq!(since_said(&long, Duration::from_secs(25)), Duration::from_secs(5));
    }

    #[test]
    fn keeps_answers_soon_after_or_naming_a_choice() {
        assert!(keep(true, Duration::from_secs(45)));
        assert!(keep(false, Duration::from_secs(5)));
        assert!(!keep(false, Duration::from_secs(30)));
    }
}
