//! Words the speech model keeps getting wrong, learned from what happened next.
//!
//! When Pano acts on a name that's close to, but not, what was heard ("antheropic" heard,
//! Anthropic chosen), the pair is held. If the result stands (the next thing said isn't a "no",
//! and the request wasn't stopped or undone), it's counted. Once counted, the right name is given
//! to the speech model as a hint; counted twice, what was heard is rewritten before anything else
//! reads it. A "no" right after a rewrite takes that pair back out.
//!
//! Only the person's own outcomes, Panoram's rules and Projord's or the computer's own models
//! teach it: steps chosen by Anthropic's, OpenAI's or Google's models are left out
//! (`actor::restricted`). The pairs stay on this computer, in the store of corrections
//! (corrections.rs, kind `heard`).

use serde::{Deserialize, Serialize};
use std::sync::Mutex;

/// Pairs kept at most (the least used go first).
const MAX_FIXES: usize = 200;
/// Names given to the speech model at most.
const MAX_HINTS: usize = 12;
/// Times a pair must have stood before what was heard is rewritten.
const REWRITE_AFTER: u32 = 2;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fix {
    /// What was heard, lower case, words split by single spaces ("anthero pic").
    pub heard: String,
    /// What it turned out to be ("Anthropic").
    pub meant: String,
    /// How many times it stood.
    pub times: u32,
}

/// Pairs noticed during the last request, until it's clear whether they stood.
static PENDING: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
/// Pairs rewritten in the last thing said, taken back if the person says no.
static REWROTE: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

/// The learned pairs, read from the store of corrections.
fn fixes() -> Vec<Fix> {
    crate::corrections::read(|e| {
        e.iter()
            .filter_map(|x| match x {
                crate::corrections::Entry::Heard(f) => Some(f.clone()),
                _ => None,
            })
            .collect()
    })
}

/// Changes the learned pairs; the store keeps them after the lessons, most used first.
fn change_fixes(f: impl FnOnce(&mut Vec<Fix>)) {
    crate::corrections::update(|e| {
        let mut list: Vec<Fix> = e
            .iter()
            .filter_map(|x| match x {
                crate::corrections::Entry::Heard(f) => Some(f.clone()),
                _ => None,
            })
            .collect();
        let before = list.clone();
        f(&mut list);
        if list != before {
            e.retain(|x| !matches!(x, crate::corrections::Entry::Heard(_)));
            e.extend(list.into_iter().map(crate::corrections::Entry::Heard));
        }
    });
}

/// Lower-case letters and digits only.
fn squash(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// The words of a text with their byte ranges.
fn word_spans(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in text.char_indices() {
        match (c.is_alphanumeric() || c == '\'', start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                out.push((s, i));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        out.push((s, text.len()));
    }
    out
}

fn edit_distance(a: &[char], b: &[char]) -> usize {
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1; b.len() + 1];
        for (j, cb) in b.iter().enumerate() {
            cur[j + 1] = (prev[j] + usize::from(ca != cb)).min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        prev = cur;
    }
    prev[b.len()]
}

/// The words in `heard` that look like a mishearing of `meant`, if any: one to three words that
/// together spell nearly the same (a letter or two off for each four), starting with the same
/// letter. None when `meant` was heard right, is too short to tell, or nothing is close.
pub fn misheard(heard: &str, meant: &str) -> Option<String> {
    let target: Vec<char> = squash(meant).chars().collect();
    if target.len() < 5 {
        return None;
    }
    let spans = word_spans(heard);
    let words: Vec<String> = spans.iter().map(|&(s, e)| heard[s..e].to_lowercase()).collect();
    let allowed = (target.len() / 4).max(1);
    let mut best: Option<(usize, String)> = None;
    for n in 1..=3 {
        for w in words.windows(n) {
            let joined: Vec<char> = squash(&w.concat()).chars().collect();
            if joined == target {
                return None;
            }
            if joined.first() != target.first() {
                continue;
            }
            let d = edit_distance(&joined, &target);
            if d <= allowed && best.as_ref().is_none_or(|(bd, _)| d < *bd) {
                best = Some((d, w.join(" ")));
            }
        }
    }
    best.map(|(_, w)| w)
}

/// Pano acted on `meant` for what was heard as `heard`: if it looks misheard, the pair is held
/// until it's clear whether the result stood.
pub fn noticed(heard: &str, meant: &str) {
    let Some(words) = misheard(heard, meant) else { return };
    let mut p = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    if !p.iter().any(|(h, m)| *h == words && m == meant) {
        p.push((words, meant.trim().to_string()));
    }
}

/// [`noticed`] for each name among a model's action arguments, when the model is one that may
/// teach (Projord's or this computer's, never Anthropic's, OpenAI's or Google's).
pub fn noticed_in_action(heard: &str, actor: &str, input: &serde_json::Value) {
    if crate::actor::restricted(actor) {
        return;
    }
    let Some(map) = input.as_object() else { return };
    for v in map.values().filter_map(|v| v.as_str()) {
        if v.len() > 60 {
            continue;
        }
        // Names: the whole value when it's short, and each capitalised word in it.
        if v.split_whitespace().count() <= 3 {
            noticed(heard, v);
        }
        for w in v.split_whitespace().filter(|w| w.chars().next().is_some_and(char::is_uppercase)) {
            noticed(heard, w.trim_matches(|c: char| !c.is_alphanumeric()));
        }
    }
}

/// Whether what was said takes back what Pano just did.
pub(crate) fn is_no(text: &str) -> bool {
    let t = format!(" {} ", squash_words(text));
    [" no ", " nope ", " not that ", " wrong ", " i said ", " that's not ", " thats not ", " undo ", " go back ", " i meant "]
        .iter()
        .any(|p| t.starts_with(p) || (p.len() > 5 && t.contains(p)))
}

fn squash_words(text: &str) -> String {
    let lower = text.to_lowercase();
    lower
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The pairs held so far stood (true) or were taken back (false).
pub fn settle(stood: bool) {
    let pending = std::mem::take(&mut *PENDING.lock().unwrap_or_else(|e| e.into_inner()));
    let rewrote = std::mem::take(&mut *REWROTE.lock().unwrap_or_else(|e| e.into_inner()));
    if pending.is_empty() && (stood || rewrote.is_empty()) {
        return;
    }
    change_fixes(|list| {
        if stood {
            for (heard, meant) in pending {
                match list.iter_mut().find(|f| f.heard == heard && f.meant == meant) {
                    Some(f) => f.times += 1,
                    None => list.push(Fix { heard, meant, times: 1 }),
                }
            }
            list.sort_by(|a, b| b.times.cmp(&a.times));
            list.truncate(MAX_FIXES);
        } else {
            list.retain(|f| !rewrote.iter().any(|(h, m)| *h == f.heard && *m == f.meant));
        }
    });
}

/// Called with each new thing said, before anything acts on it: settles what the last request
/// held, then rewrites what's been learned. Returns the text to use.
pub fn next_said(text: &str) -> String {
    let stood = !is_no(text) && crate::actor::correcting().is_none();
    settle(stood);
    rewrite(text)
}

/// `text` with every learned mishearing (counted at least [`REWRITE_AFTER`] times) replaced.
pub fn rewrite(text: &str) -> String {
    let fixes: Vec<Fix> = fixes().into_iter().filter(|f| f.times >= REWRITE_AFTER).collect();
    let (out, used) = rewrite_with(text, &fixes);
    if !used.is_empty() {
        *REWROTE.lock().unwrap_or_else(|e| e.into_inner()) = used;
    }
    out
}

fn rewrite_with(text: &str, fixes: &[Fix]) -> (String, Vec<(String, String)>) {
    let mut used = Vec::new();
    let mut out = text.to_string();
    for f in fixes {
        let n = f.heard.split(' ').count();
        loop {
            let spans = word_spans(&out);
            let words: Vec<String> = spans.iter().map(|&(s, e)| out[s..e].to_lowercase()).collect();
            let Some(i) = (0..words.len().saturating_sub(n - 1)).find(|&i| words[i..i + n].join(" ") == f.heard) else { break };
            out.replace_range(spans[i].0..spans[i + n - 1].1, &f.meant);
            if !used.iter().any(|(h, _): &(String, String)| *h == f.heard) {
                used.push((f.heard.clone(), f.meant.clone()));
            }
        }
    }
    (out, used)
}

/// The learned names, for the speech model's hint (" Anthropic. OpenRouter."), or "".
pub fn hint_words() -> String {
    let l = fixes();
    let mut names: Vec<&str> = Vec::new();
    for f in l.iter() {
        if !names.contains(&f.meant.as_str()) && names.len() < MAX_HINTS {
            names.push(&f.meant);
        }
    }
    names.iter().map(|n| format!(" {n}.")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spots_a_misheard_name() {
        assert_eq!(misheard("Can we actually do antheropic?", "Anthropic").as_deref(), Some("antheropic"));
        assert_eq!(misheard("Anthro pick, please.", "Anthropic").as_deref(), Some("anthro pick"));
        assert_eq!(misheard("Open router.", "OpenRouter"), None, "heard right, only spaced");
        assert_eq!(misheard("Let's use Claude.", "Anthropic"), None, "a different word");
        assert_eq!(misheard("Open Spotify", "Spotify"), None);
        assert_eq!(misheard("Open spottify", "Spotify").as_deref(), Some("spottify"));
        assert_eq!(misheard("open the pad", "Note"), None, "too short to tell");
    }

    #[test]
    fn rewrites_whole_words_only() {
        let fixes = vec![Fix { heard: "anthero pick".into(), meant: "Anthropic".into(), times: 2 }];
        let (out, used) = rewrite_with("Let's do Anthero pick, please.", &fixes);
        assert_eq!(out, "Let's do Anthropic, please.");
        assert_eq!(used.len(), 1);
        let fixes = vec![Fix { heard: "spottify".into(), meant: "Spotify".into(), times: 2 }];
        assert_eq!(rewrite_with("open spottifyx", &fixes).0, "open spottifyx");
    }

    #[test]
    fn a_no_takes_it_back() {
        assert!(is_no("No, OpenRouter."));
        assert!(is_no("That's not what I said"));
        assert!(is_no("I meant Gemini"));
        assert!(!is_no("Nothing else, thanks"));
        assert!(!is_no("Open Notepad"));
    }

    #[test]
    fn only_models_that_may_teach() {
        noticed_in_action("open spottify", "pano:anthropic:claude-opus-5-5", &serde_json::json!({"app": "Spotify"}));
        assert!(PENDING.lock().unwrap().is_empty());
        noticed_in_action("open spottify", "pano:projord:projord-standard", &serde_json::json!({"app": "Spotify"}));
        assert_eq!(PENDING.lock().unwrap().as_slice(), &[("spottify".to_string(), "Spotify".to_string())]);
        PENDING.lock().unwrap().clear();
    }
}
