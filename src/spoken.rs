//! What Pano says and when it's heard: one record per spoken reply, tying the caption it was
//! shown with (ui_state.rs) to the stretch of sound the speakers play for each of its sentences
//! (speaker.rs counts in samples). The bar (overlay.rs) asks [`show`] how much of a reply to
//! show: nothing before its first sound, each sentence as it starts, all of it once it's done,
//! and only what was heard when the voice is cut. So the words on screen are always the words
//! being said, whatever interrupts them.
//!
//! The link is made where a reply is sent to the voice (voice.rs `Speak::send`), from the caption
//! the same thread just put up with the same words; a caption with no spoken twin isn't linked.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    /// Sent to the voice, which hasn't taken it up yet (it's finishing something before it).
    Waiting,
    /// The voice took it up: its sentences are being made and played.
    Speaking,
    /// All of it was played.
    Finished,
    /// Stopped part-way (talked over, hushed, or replaced while playing): heard up to `cut_at`.
    Cut,
    /// Never started: a newer answer replaced it first.
    Replaced,
    /// Not spoken at all (spoken replies off, no speakers, or the voice couldn't be made).
    Silent,
}

/// A stretch of the reply's sound: how many spoken words, from and to which sample.
#[derive(Clone, Copy, Debug)]
struct Piece {
    words: usize,
    from: u64,
    to: u64,
}

#[derive(Debug)]
struct Reply {
    caption: u64,
    state: State,
    /// When the voice took it up.
    taken: Option<Instant>,
    /// Spoken words in the whole reply, as far as known.
    words: usize,
    pieces: Vec<Piece>,
    cut_at: Option<u64>,
}

/// The latest replies; older ones have long left the screen.
static REPLIES: Mutex<VecDeque<Reply>> = Mutex::new(VecDeque::new());
const KEEP: usize = 16;

/// The speakers' clock (samples played), set while the voice can speak.
static CLOCK: Mutex<Option<crate::speaker::Control>> = Mutex::new(None);

pub fn set_clock(ctl: Option<crate::speaker::Control>) {
    if let Ok(mut c) = CLOCK.lock() {
        *c = ctl;
    }
}

/// The sample the speakers are playing now (0 with no speakers).
fn position() -> u64 {
    #[cfg(test)]
    if let Some(p) = TEST_POSITION.lock().ok().and_then(|p| *p) {
        return p;
    }
    CLOCK.lock().ok().and_then(|c| c.as_ref().map(|c| c.position())).unwrap_or(0)
}

/// The speakers' clock in tests that have no speakers (the bar's).
#[cfg(test)]
static TEST_POSITION: Mutex<Option<u64>> = Mutex::new(None);

#[cfg(test)]
pub fn set_test_position(pos: u64) {
    if let Ok(mut p) = TEST_POSITION.lock() {
        *p = Some(pos);
    }
}

fn with(caption: u64, f: impl FnOnce(&mut Reply)) {
    if let Ok(mut r) = REPLIES.lock() {
        if let Some(r) = r.iter_mut().rev().find(|r| r.caption == caption) {
            f(r);
        }
    }
}

/// The caption `caption` is to be spoken: it waits for the voice.
pub fn queued(caption: u64) {
    if let Ok(mut r) = REPLIES.lock() {
        r.retain(|r| r.caption != caption);
        r.push_back(Reply { caption, state: State::Waiting, taken: None, words: 0, pieces: Vec::new(), cut_at: None });
        while r.len() > KEEP {
            r.pop_front();
        }
    }
}

/// The voice took it up, with `words` spoken words in it so far.
pub fn taken(caption: u64, words: usize) {
    with(caption, |r| {
        r.state = State::Speaking;
        r.taken = Some(Instant::now());
        r.words = words;
    });
}

/// More of a reply still being written came in.
pub fn more_words(caption: u64, words: usize) {
    with(caption, |r| r.words += words);
}

/// `words` spoken words were queued on the speakers, from sample `from` to `to`.
pub fn played(caption: u64, words: usize, from: u64, to: u64) {
    with(caption, |r| r.pieces.push(Piece { words, from, to }));
}

/// Never started: a newer answer replaced it, or words talked over Pano first. The conversation
/// keeps it as not said.
pub fn replaced(caption: u64) {
    with(caption, |r| r.state = State::Replaced);
    crate::conversation::heard(caption, crate::conversation::Heard::Nothing);
}

/// Not spoken (spoken replies off, no speakers, no voice).
pub fn silent(caption: u64) {
    with(caption, |r| r.state = State::Silent);
}

/// The voice is done with it: all played, or `stopped` part-way, at the speakers' position now.
/// Stopped part-way, the conversation keeps only what was heard of it.
pub fn ended(caption: u64, stopped: bool) {
    let at = position();
    let mut heard = None;
    with(caption, |r| {
        end(r, stopped, at);
        if r.state == State::Cut {
            heard = Some(heard_of(r));
        }
    });
    if let Some(h) = heard {
        crate::conversation::heard(caption, h);
    }
}

/// How much of a reply that was cut was heard, for the conversation.
fn heard_of(r: &Reply) -> crate::conversation::Heard {
    match heard_words(r) {
        w if w <= 0.0 => crate::conversation::Heard::Nothing,
        w => crate::conversation::Heard::Share(w / spoken_words(r) as f32),
    }
}

/// Spoken words in the whole reply, as far as known (at least 1).
fn spoken_words(r: &Reply) -> usize {
    r.words.max(r.pieces.iter().map(|p| p.words).sum()).max(1)
}

/// Spoken words heard before it was cut at `cut_at`, counting a piece cut part-way by its share.
fn heard_words(r: &Reply) -> f32 {
    let at = r.cut_at.unwrap_or(0);
    r.pieces
        .iter()
        .map(|p| {
            if at >= p.to {
                p.words as f32
            } else if at <= p.from {
                0.0
            } else {
                p.words as f32 * (at - p.from) as f32 / (p.to - p.from).max(1) as f32
            }
        })
        .sum()
}

fn end(r: &mut Reply, stopped: bool, at: u64) {
    let last = r.pieces.last().map_or(0, |p| p.to);
    if r.pieces.is_empty() {
        // Nothing was played: cut before a sound, or nothing could be made (then shown whole).
        r.state = if stopped { State::Cut } else { State::Silent };
        r.cut_at = Some(0);
    } else if stopped && at < last {
        r.state = State::Cut;
        r.cut_at = Some(at);
    } else {
        r.state = State::Finished;
    }
}

/// How much of a caption to show.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Show {
    /// Not linked to anything the voice says: shown as any message is.
    Unlinked,
    /// Nothing heard yet; `taken_for` is how long the voice has been on it (seconds), if it has.
    Wait { taken_for: Option<f32> },
    /// Its first `upto` words (whitespace-separated, as the bar lays them out). `done`: the voice
    /// has finished with it; `cut`: it stopped part-way, after these words.
    Words { upto: usize, done: bool, cut: bool },
    /// Superseded before a word was heard: not shown.
    Drop,
}

/// How much of `text`, shown as caption `caption`, has been heard.
pub fn show(caption: u64, text: &str) -> Show {
    let Ok(r) = REPLIES.lock() else { return Show::Unlinked };
    let Some(r) = r.iter().rev().find(|r| r.caption == caption) else { return Show::Unlinked };
    show_at(r, text, position())
}

fn show_at(r: &Reply, text: &str, pos: u64) -> Show {
    let words: Vec<&str> = text.split_whitespace().collect();
    let n = words.len();
    let spoken = spoken_words(r);
    // Spoken words to the caption's: the caption can show a little the voice doesn't say (a code
    // in its box), so they're matched by share.
    let share = |heard: f32| (heard / spoken as f32) * n as f32;
    let scale = |heard: f32| share(heard).ceil().min(n as f32) as usize;
    match r.state {
        State::Waiting => Show::Wait { taken_for: None },
        State::Replaced => Show::Drop,
        State::Silent => Show::Words { upto: n, done: true, cut: false },
        State::Finished => Show::Words { upto: n, done: true, cut: false },
        State::Speaking => {
            // Each piece shows as it starts: the sentence being heard is on screen in full.
            let started: usize = r.pieces.iter().filter(|p| p.from <= pos).map(|p| p.words).sum();
            if started == 0 {
                return Show::Wait { taken_for: r.taken.map(|t| t.elapsed().as_secs_f32()) };
            }
            // Rounded down, then on to the end of that sentence: a word more or less between
            // caption and voice never shows the next sentence early.
            let upto = (share(started as f32).floor() as usize).clamp(1, n.max(1));
            Show::Words { upto: sentence_end(text, upto), done: false, cut: false }
        }
        State::Cut => {
            match scale(heard_words(r)) {
                0 => Show::Drop,
                upto => Show::Words { upto, done: true, cut: upto < n },
            }
        }
    }
}

/// The first sentence end in `text` at or after its `upto`th word, in words.
fn sentence_end(text: &str, upto: usize) -> usize {
    if upto == 0 {
        return 0;
    }
    let mut i = 0;
    for line in text.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        for (k, w) in words.iter().enumerate() {
            i += 1;
            let w = w.trim_end_matches(['"', '\'', ')', ']', '\u{201d}', '\u{2019}']);
            let ends = k + 1 == words.len() || w.ends_with(['.', '!', '?', '\u{2026}', ':']);
            if i >= upto && ends {
                return i;
            }
        }
    }
    i
}

/// The first `upto` words of `text`, its lines kept, ending in "…" when it was cut short.
pub fn first_words(text: &str, upto: usize) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut left = upto;
    for line in text.lines() {
        if left == 0 {
            break;
        }
        let words: Vec<&str> = line.split_whitespace().collect();
        if words.is_empty() {
            continue;
        }
        let take = words.len().min(left);
        left -= take;
        let mut l = words[..take].join(" ");
        if take < words.len() {
            l = format!("{}\u{2026}", l.trim_end_matches([',', ';', ':', '.', '\u{2014}', '-']));
        }
        out.push(l);
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(state: State, words: usize, pieces: &[(usize, u64, u64)]) -> Reply {
        Reply {
            caption: 1,
            state,
            taken: Some(Instant::now()),
            words,
            pieces: pieces.iter().map(|&(words, from, to)| Piece { words, from, to }).collect(),
            cut_at: None,
        }
    }

    const TEXT: &str = "It's sunny today. Tomorrow brings rain in the afternoon. Take an umbrella.";

    #[test]
    fn nothing_shows_before_its_first_sound() {
        let r = reply(State::Speaking, 12, &[(3, 1000, 2000)]);
        assert!(matches!(show_at(&r, TEXT, 900), Show::Wait { taken_for: Some(_) }));
        let r = reply(State::Waiting, 0, &[]);
        assert_eq!(show_at(&r, TEXT, 0), Show::Wait { taken_for: None });
    }

    #[test]
    fn each_sentence_shows_as_it_starts() {
        let r = reply(State::Speaking, 12, &[(3, 0, 100), (6, 100, 300), (3, 300, 400)]);
        assert_eq!(show_at(&r, TEXT, 50), Show::Words { upto: 3, done: false, cut: false });
        assert_eq!(show_at(&r, TEXT, 150), Show::Words { upto: 9, done: false, cut: false });
        assert_eq!(show_at(&r, TEXT, 350), Show::Words { upto: 12, done: false, cut: false });
    }

    #[test]
    fn a_cut_shows_only_what_was_heard() {
        let mut r = reply(State::Speaking, 12, &[(3, 0, 100), (6, 100, 300), (3, 300, 400)]);
        // Stopped a third of the way into "Tomorrow brings rain in the afternoon."
        end(&mut r, true, 166);
        assert_eq!(r.state, State::Cut);
        assert_eq!(show_at(&r, TEXT, 9999), Show::Words { upto: 5, done: true, cut: true });
        assert_eq!(first_words(TEXT, 5), "It's sunny today. Tomorrow brings\u{2026}");
    }

    /// What the conversation is told of a cut reply: the share of its spoken words heard, as the
    /// bar shows it; nothing at all when it stopped before its first sound.
    #[test]
    fn a_cut_tells_the_conversation_what_was_heard() {
        use crate::conversation::Heard;
        let mut r = reply(State::Speaking, 12, &[(3, 0, 100), (6, 100, 300), (3, 300, 400)]);
        end(&mut r, true, 166);
        match heard_of(&r) {
            Heard::Share(s) => assert!((s - 5.0 / 12.0).abs() < 0.01, "{s}"),
            h => panic!("{h:?}"),
        }
        let mut r = reply(State::Speaking, 12, &[(3, 500, 600)]);
        end(&mut r, true, 400);
        assert_eq!(heard_of(&r), Heard::Nothing);
    }

    #[test]
    fn cut_before_a_sound_shows_nothing() {
        let mut r = reply(State::Speaking, 12, &[]);
        end(&mut r, true, 0);
        assert_eq!(show_at(&r, TEXT, 0), Show::Drop);
        let mut r = reply(State::Speaking, 12, &[(3, 500, 600)]);
        end(&mut r, true, 400);
        assert_eq!(show_at(&r, TEXT, 400), Show::Drop);
    }

    #[test]
    fn a_stop_after_the_last_sound_is_finished() {
        let mut r = reply(State::Speaking, 12, &[(3, 0, 100), (9, 100, 400)]);
        end(&mut r, true, 400);
        assert_eq!(show_at(&r, TEXT, 400), Show::Words { upto: 12, done: true, cut: false });
    }

    #[test]
    fn unspoken_and_replaced() {
        let mut r = reply(State::Speaking, 12, &[]);
        end(&mut r, false, 0);
        assert_eq!(show_at(&r, TEXT, 0), Show::Words { upto: 12, done: true, cut: false });
        assert_eq!(show_at(&reply(State::Replaced, 12, &[]), TEXT, 0), Show::Drop);
    }

    #[test]
    fn a_code_shown_but_not_said_still_shows_whole() {
        // The voice says 4 words; the caption has a fifth, the code in its box.
        let text = "Enter this code: \u{e000}AB12\u{e001} now.";
        let r = reply(State::Speaking, 4, &[(4, 0, 100)]);
        assert_eq!(show_at(&r, text, 10), Show::Words { upto: 5, done: false, cut: false });
    }

    #[test]
    fn lines_and_bullets_end_sentences() {
        let text = "Say one:\n\u{2022} Chrome\n\u{2022} Firefox";
        assert_eq!(sentence_end(text, 1), 2);
        assert_eq!(sentence_end(text, 3), 4);
        assert_eq!(first_words(text, 4), "Say one:\n\u{2022} Chrome");
    }
}
