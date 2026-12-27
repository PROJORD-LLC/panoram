//! Plans and usage asked by voice. Part of Projord's AI (mod.rs re-exports it).

#[allow(unused_imports)]
use super::*;

// --- By voice ------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    UsageLeft,
    Plans,
    /// A plan's price, by the name said.
    Price(String),
    Packs,
    ShowPlans,
}

fn phrase(text: &str) -> String {
    let lower = text.to_lowercase().replace('\u{2019}', "'");
    const FILLER: &[&str] = &[
        "hey", "pano", "panno", "panoram", "please", "can", "could", "would", "you", "now", "ok", "okay", "just", "so",
        "um", "uh", "tell", "me",
    ];
    lower
        .split(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '%'))
        .filter(|w| !w.is_empty() && !FILLER.contains(w))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Plan names heard without the word "plan" ("how much is Pro?"). Only for hearing the question:
/// the answer always comes from Projord's live list.
const PLAN_WORDS: &[&str] = &["free", "plus", "pro", "max", "enterprise"];

/// "How many credits do I have (left)?", "check my credit balance": the person's own credits. Every
/// word has to belong to the question, so half a sentence, a sum about credits or another service's
/// credits goes to the main model.
fn asks_own_credits(p: &str) -> bool {
    const WORDS: &[&str] = &[
        "how", "many", "much", "credit", "credits", "do", "does", "i", "i've", "have", "got", "still", "left", "remaining", "are",
        "is", "there", "what", "what's", "my", "balance", "check", "show", "see", "of", "the", "in", "account", "projord",
    ];
    let w: Vec<&str> = p.split(' ').collect();
    let has = |any: &[&str]| w.iter().any(|x| any.contains(x));
    w.iter().all(|x| WORDS.contains(x)) && has(&["credit", "credits"]) && has(&["i", "i've", "my", "left", "remaining", "balance"])
}

/// What was asked, if it's about usage or plans.
pub fn ask(text: &str) -> Option<Ask> {
    let p = phrase(text);
    let p = p.as_str();
    if matches!(
        p,
        "how much usage do i have left" | "how much usage have i got left" | "how much usage is left" | "how much usage left"
            | "how much usage do i have" | "how much usage have i got" | "usage left" | "my usage" | "what's my usage"
            | "what is my usage" | "check my usage" | "how much do i have left" | "how much have i got left"
            | "how much is left" | "how much usage i have left" | "what's left of my usage" | "is my usage running out"
            | "when does my usage reset" | "when does usage reset"
    ) || asks_own_credits(p)
    {
        return Some(Ask::UsageLeft);
    }
    if matches!(
        p,
        "show the plans" | "show plans" | "show my plan" | "show plan" | "open the plans" | "open plans" | "open the plans page"
            | "open plans page" | "show the plans page" | "see the plans" | "i want to see the plans"
    ) {
        return Some(Ask::ShowPlans);
    }
    if matches!(
        p,
        "what plans are there" | "what are the plans" | "what plans do you have" | "which plans are there" | "plans"
            | "the plans" | "what plans" | "what plans can i get" | "what plans does projord have" | "projord plans"
            | "what do the plans cost" | "how much are the plans" | "how much do the plans cost" | "plans and prices"
            | "what are your plans" | "about the plans"
    ) {
        return Some(Ask::Plans);
    }
    if matches!(
        p,
        "credit packs" | "how much are credit packs" | "how much are the credit packs" | "what credit packs are there"
            | "what are credit packs" | "how much do credit packs cost" | "credits" | "how much are credits"
    ) {
        return Some(Ask::Packs);
    }
    // "How much is (the) Pro (plan)?", "what does Max cost?", "price of the Plus plan".
    let w: Vec<&str> = p.split(' ').filter(|w| !matches!(*w, "the" | "a")).collect();
    let name = match w.as_slice() {
        ["how", "much", "is" | "does" | "for", n, "plan", ..] | ["what", "does", n, "plan", "cost"] | ["price" | "cost", "of", n, "plan"] => {
            Some(*n)
        }
        ["how", "much", "is" | "for", n] | ["what", "does", n, "cost"] | ["how", "much", "does", n, "cost"] | ["price" | "cost", "of", n]
            if PLAN_WORDS.contains(n) =>
        {
            Some(*n)
        }
        _ => None,
    };
    name.map(|n| Ask::Price(n.to_string()))
}
