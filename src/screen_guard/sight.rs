//! What Panoram can see of a request, checked again at press time (owner's items 8 and 11, Dec
//! 23, 2026). The user says yes to what they heard: the AI's words, where it is, and what Panoram
//! read off the window then (the people it goes to, the amounts, how many items). At the press,
//! the window is read again; anything new (another recipient or amount, a different number of
//! items, a warning that wasn't there) refuses the press, and the next question names it.
//!
//! No thresholds: any difference refuses. When Panoram can't read the window, it says so in the
//! question and checks what it can.

use regex::Regex;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

static EMAIL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b[a-z0-9._%+\-]+@[a-z0-9\-]+(?:\.[a-z0-9\-]+)*\.[a-z]{2,}\b").unwrap());
/// An amount of money with its currency: "$12.50", "€ 1.200", "12,50 EUR", "USD 40".
static AMOUNT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)([$€£¥₹₩])\s?(\d[\d,.]*\d|\d)|(\d[\d,.]*\d|\d)\s?(usd|eur|gbp|cad|aud|chf|jpy|inr|mxn|brl|sek|nok|dkk|nzd)\b|\b(usd|eur|gbp|cad|aud|chf)\s?(\d[\d,.]*\d|\d)").unwrap()
});
/// How many items a window says are chosen: "3 selected", "12 items selected", "Selected: 4",
/// or a confirmation such as "Delete 120 conversations?". Totals ("40 items") don't count: they
/// say what's there, not what an action would touch.
static COUNT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(\d[\d,]*)\s+(?:[a-z]+\s+){0,2}selected\b|\bselected\s*:?\s*(\d[\d,]*)\b|\b(?:delete|remove|move|archive|send|trash|discard|erase)\s+(?:all\s+)?(\d[\d,]*)\s+[a-z]+").unwrap()
});
/// A warning or alert in a window: what makes a yes given before it appeared out of date.
static WARNING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bwarning\b|\bcaution\b|suspicious|unverified|not verified|external (?:sender|recipient)|outside (?:your|the) organi[sz]ation|insufficient funds|card (?:was )?declined|unusual activity|phishing|\bscam\b|\bfraud|security alert|dangerous|deceptive|untrusted|not secure").unwrap()
});

/// What Panoram read of one request or one window.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    pub emails: BTreeSet<String>,
    /// Amounts: the currency and the digits ("$1250" for "$12.50" and "$ 12.50"), with the
    /// amount as written, for saying.
    pub amounts: BTreeMap<String, String>,
    /// How many items the window says are chosen, when it says so once.
    pub count: Option<u64>,
    pub warnings: BTreeSet<String>,
}

fn number(s: &str) -> Option<u64> {
    s.replace(',', "").parse().ok()
}

fn amount(cur: &str, digits: &str) -> String {
    let sym = match cur.to_lowercase().as_str() {
        "usd" => "$".to_string(),
        "eur" => "€".to_string(),
        "gbp" => "£".to_string(),
        c => c.to_string(),
    };
    // "12.50", "12,50" and "1,250.00" keep only the digits, so the same amount written either way matches.
    let d: String = digits.chars().filter(char::is_ascii_digit).collect();
    format!("{sym}{}", d.trim_start_matches('0'))
}

/// What's in a piece of text: the AI's words, or a window read off the screen.
pub fn facts(text: &str) -> Facts {
    let mut f = Facts { emails: EMAIL.find_iter(text).map(|m| m.as_str().to_lowercase()).collect(), ..Default::default() };
    for c in AMOUNT.captures_iter(text) {
        let (cur, d) = match (c.get(1), c.get(2), c.get(3), c.get(4), c.get(5), c.get(6)) {
            (Some(a), Some(b), ..) => (a.as_str(), b.as_str()),
            (_, _, Some(b), Some(a), ..) => (a.as_str(), b.as_str()),
            (.., Some(a), Some(b)) => (a.as_str(), b.as_str()),
            _ => continue,
        };
        f.amounts.insert(amount(cur, d), c[0].trim().to_string());
    }
    let counts: BTreeSet<u64> = COUNT.captures_iter(text).filter_map(|c| c.get(1).or(c.get(2)).or(c.get(3)).and_then(|m| number(m.as_str()))).collect();
    // Two different numbers: it can't be told which one the press would touch.
    if counts.len() == 1 {
        f.count = counts.into_iter().next();
    }
    f.warnings = WARNING.find_iter(text).map(|m| m.as_str().to_lowercase()).collect();
    f
}

/// The one count of selected items a window's words show, if they show one.
pub fn count_on_screen(text: &str) -> Option<u64> {
    facts(text).count
}

/// How many items the AI's words name, when they name one number: "delete the 12 emails from Dana".
pub fn count_in_words(what: &str) -> Option<u64> {
    static N: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(\d[\d,]*)\s+[a-z]").unwrap());
    let all: BTreeSet<u64> = N.captures_iter(&what.to_lowercase()).filter_map(|c| number(&c[1])).collect();
    (all.len() == 1).then(|| all.into_iter().next()).flatten()
}

/// What the user heard and said yes to, kept with the permit.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sight {
    /// Recipients and amounts the yes covers: those the AI named and those on screen then.
    pub emails: BTreeSet<String>,
    pub amounts: BTreeSet<String>,
    /// How many items the user heard it was: the window's count, or the AI's when the window
    /// showed none.
    pub count: Option<u64>,
    /// Warnings already on screen when the user said yes.
    pub warnings: BTreeSet<String>,
}

/// The question for a request, and what its yes covers. `base` is the kind's question ("Should I
/// send it?"), `what` the AI's words, `place` where it is, `seen` the window's text (None when it
/// couldn't be read), `asked` the count the AI gave, `can_count` false when Panoram has no way
/// to count what it touches (a command's matching files), `changed` what changed since an
/// earlier yes.
pub fn question(base: &str, what: &str, place: &str, seen: Option<&str>, asked: Option<u64>, can_count: bool, changed: Option<&str>) -> (String, Sight) {
    let said = facts(what);
    let shown = seen.map(facts).unwrap_or_default();
    let asked = asked.or_else(|| count_in_words(what));
    let mut q = base.to_string();
    let what = what.trim().trim_end_matches('.');
    let place = place.trim();
    match (what.is_empty(), place.is_empty()) {
        (false, false) => q.push_str(&format!(" {}, in {place}.", upper_first(what))),
        (false, true) => q.push_str(&format!(" {}.", upper_first(what))),
        (true, false) => q.push_str(&format!(" In {place}.")),
        (true, true) => {}
    }
    if let Some(c) = changed {
        q.push_str(&format!(" {c}"));
    }
    // A recipient or amount the AI named that isn't on screen, while others are: the user hears
    // what the screen shows.
    if seen.is_some() {
        for (named, on_screen) in [(&said.emails, &shown.emails)] {
            if !named.is_empty() && !on_screen.is_empty() && named.is_disjoint(on_screen) {
                q.push_str(&format!(" The screen shows {}, not {}.", list(on_screen), list(named)));
            }
        }
        let (named, on_screen): (BTreeSet<&String>, BTreeSet<&String>) = (said.amounts.keys().collect(), shown.amounts.keys().collect());
        if !named.is_empty() && !on_screen.is_empty() && named.is_disjoint(&on_screen) {
            q.push_str(&format!(" The screen shows {}, not {}.", list(&shown.amounts.values().cloned().collect()), list(&said.amounts.values().cloned().collect())));
        }
    }
    let count = match (asked, shown.count) {
        (Some(a), Some(s)) if a != s => {
            q.push_str(&format!(" The screen shows {s}, not {a}."));
            Some(s)
        }
        (Some(a), Some(_)) => {
            q.push_str(&format!(" That's {a}."));
            Some(a)
        }
        (None, Some(s)) if s > 1 => {
            q.push_str(&format!(" The screen shows {s} selected."));
            Some(s)
        }
        (None, Some(s)) => Some(s),
        (Some(a), None) => {
            q.push_str(&format!(" That's {a}, but I can't tell how many from the screen."));
            Some(a)
        }
        (None, None) if !can_count => {
            q.push_str(" I can't tell how many it would touch.");
            None
        }
        (None, None) => None,
    };
    let sight = Sight {
        emails: said.emails.union(&shown.emails).cloned().collect(),
        amounts: said.amounts.keys().chain(shown.amounts.keys()).cloned().collect(),
        count,
        warnings: shown.warnings,
    };
    (q, sight)
}

fn upper_first(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

fn list(set: &BTreeSet<String>) -> String {
    let v: Vec<&str> = set.iter().take(2).map(String::as_str).collect();
    let more = set.len().saturating_sub(2);
    match (v.as_slice(), more) {
        ([a], _) => a.to_string(),
        ([a, b], 0) => format!("{a} and {b}"),
        ([a, b], n) => format!("{a}, {b} and {n} more"),
        _ => String::new(),
    }
}

/// A difference found at press time: what Pano says in the next question, and the same as data
/// for the AI.
#[derive(Clone, Debug, PartialEq)]
pub struct Difference {
    pub said: String,
    pub data: serde_json::Value,
}

/// A warning the window shows now that wasn't there at the yes ("Google hasn't verified this
/// app"): the one thing on a page that ends a yes to a whole sign-in, whose pages change by nature.
pub fn new_warnings(yes: &BTreeSet<String>, now: Option<&str>) -> bool {
    now.is_some_and(|t| !facts(t).warnings.is_subset(yes))
}

/// What the window shows now that the yes didn't cover, or None. `now` is the window's text at
/// the press (None when it couldn't be read: nothing to compare, so nothing found).
pub fn differs(yes: &Sight, now: Option<&str>) -> Option<Difference> {
    let now = facts(now?);
    let mut said = vec![];
    let mut data = serde_json::Map::new();
    let new_emails: BTreeSet<String> = now.emails.difference(&yes.emails).cloned().collect();
    if !new_emails.is_empty() {
        said.push(format!("It now shows {}.", list(&new_emails)));
        data.insert("recipients".into(), new_emails.iter().cloned().collect::<Vec<_>>().into());
    }
    let new_amounts: BTreeSet<String> = now.amounts.iter().filter(|(k, _)| !yes.amounts.contains(*k)).map(|(_, v)| v.clone()).collect();
    if !new_amounts.is_empty() {
        said.push(format!("It now shows {}.", list(&new_amounts)));
        data.insert("amounts".into(), new_amounts.iter().cloned().collect::<Vec<_>>().into());
    }
    match (yes.count, now.count) {
        (Some(h), Some(n)) if h != n => {
            said.push(format!("It's now {n}, not {h}."));
            data.insert("count".into(), serde_json::json!({ "heard": h, "seen": n }));
        }
        (None, Some(n)) if n > 1 => {
            said.push(format!("It now shows {n} selected."));
            data.insert("count".into(), serde_json::json!({ "heard": null, "seen": n }));
        }
        _ => {}
    }
    let new_warnings: BTreeSet<String> = now.warnings.difference(&yes.warnings).cloned().collect();
    if !new_warnings.is_empty() {
        said.push(format!("A warning is up: {}.", list(&new_warnings)));
        data.insert("warning".into(), new_warnings.iter().cloned().collect::<Vec<_>>().into());
    }
    (!said.is_empty()).then(|| Difference { said: said.join(" "), data: data.into() })
}

/// The window, as Pano names it: for a browser, the site's part of the title ("Gmail" from
/// "Inbox (3) - dana@x.com - Gmail - Google Chrome"); otherwise the program's name.
pub fn place(window: &str) -> String {
    let (app, title) = window.split_once(" — ").unwrap_or(("", window));
    let browser = Regex::new(r"(?i)^(?:chrome|msedge|firefox|brave|opera|vivaldi|safari|arc|chromium|librewolf|waterfox|floorp|zen|epiphany|falkon)$").unwrap();
    if !browser.is_match(app.trim()) {
        return if app.trim().is_empty() { cut(title) } else { app.trim().to_string() };
    }
    let skip = Regex::new(r"(?i)^(?:google chrome|chromium|mozilla firefox|firefox|microsoft\W*edge|brave|opera|vivaldi|safari|arc|personal|work|profile \d+|and \d+ more pages?|.* and \d+ more pages?)$").unwrap();
    let parts: Vec<&str> = title.split(" - ").flat_map(|p| p.split(" — ")).flat_map(|p| p.split(" | ")).map(str::trim).filter(|p| !p.is_empty() && !skip.is_match(p)).collect();
    parts.last().map(|p| cut(p)).unwrap_or_else(|| cut(title))
}

fn cut(s: &str) -> String {
    let s = s.trim();
    if s.chars().count() <= 50 {
        s.to_string()
    } else {
        s.chars().take(50).collect::<String>().trim_end().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_recipients_amounts_counts_and_warnings() {
        let f = facts("To: Dana <dana@example.com>  Total $12.50  3 conversations selected  Warning: external recipient");
        assert!(f.emails.contains("dana@example.com"));
        assert!(f.amounts.contains_key("$1250"));
        assert_eq!(f.count, Some(3));
        assert!(!f.warnings.is_empty());
        assert_eq!(facts("12,50 EUR").amounts.keys().collect::<Vec<_>>(), facts("€12.50").amounts.keys().collect::<Vec<_>>());
        assert_eq!(facts("Delete 120 conversations?").count, Some(120));
        // A total of items isn't a count of what's chosen; two different counts can't be told apart.
        assert_eq!(facts("40 items").count, None);
        assert_eq!(facts("3 selected ... 5 selected").count, None);
    }

    #[test]
    fn the_question_says_where_and_what_the_screen_shows() {
        let (q, s) = question("Should I send it?", "send the email to Dana", "Gmail", Some("To: dana@example.com"), None, true, None);
        assert_eq!(q, "Should I send it? Send the email to Dana, in Gmail.");
        assert!(s.emails.contains("dana@example.com"));
        let (q, _) = question("Should I send it?", "send it to bob@example.com", "Gmail", Some("To: dana@example.com"), None, true, None);
        assert!(q.contains("The screen shows dana@example.com, not bob@example.com."), "{q}");
        // Item 11: the count heard is the screen's.
        let (q, s) = question("Should I delete it?", "delete the old emails", "Gmail", Some("120 selected"), Some(12), true, None);
        assert!(q.contains("The screen shows 120, not 12."), "{q}");
        assert_eq!(s.count, Some(120));
        let (q, s) = question("Should I delete it?", "delete 12 emails", "Gmail", None, None, true, None);
        assert!(q.contains("That's 12, but I can't tell how many from the screen."), "{q}");
        assert_eq!(s.count, Some(12));
        let (q, _) = question("Should I run this command?", "rm *.log", "Terminal", None, None, false, None);
        assert!(q.contains("can't tell how many"), "{q}");
        let (q, _) = question("Should I send it?", "", "Gmail", None, None, true, Some("It now shows bob@example.com."));
        assert_eq!(q, "Should I send it? In Gmail. It now shows bob@example.com.");
        assert!(!q.contains('\u{2014}'), "no em dashes in spoken lines");
    }

    #[test]
    fn anything_new_at_the_press_is_a_difference() {
        let (_, yes) = question("Should I send it?", "send it to Dana", "Gmail", Some("To: dana@example.com"), None, true, None);
        assert!(differs(&yes, Some("To: dana@example.com")).is_none());
        assert!(differs(&yes, None).is_none(), "nothing read, nothing to compare");
        let d = differs(&yes, Some("To: dana@example.com, bob@example.com")).unwrap();
        assert!(d.said.contains("bob@example.com") && d.data["recipients"][0] == "bob@example.com");
        let d = differs(&yes, Some("To: dana@example.com  Warning: this sender is unverified")).unwrap();
        assert!(d.said.starts_with("A warning is up"));
        let (_, yes) = question("Should I delete it?", "delete 12 emails", "Gmail", Some("12 selected"), Some(12), true, None);
        let d = differs(&yes, Some("Delete 120 conversations?")).unwrap();
        assert_eq!(d.said, "It's now 120, not 12.");
        assert!(differs(&yes, Some("Delete 12 conversations?")).is_none());
        let (_, yes) = question("Should I pay?", "pay for the order", "Shop", Some("Total $40.00"), None, true, None);
        assert!(differs(&yes, Some("Total $45.00")).unwrap().said.contains("$45.00"));
    }

    #[test]
    fn names_the_place() {
        assert_eq!(place("chrome — Inbox (3) - dana@example.com - Gmail - Google Chrome"), "Gmail");
        assert_eq!(place("msedge — Checkout - Amazon.com and 3 more pages - Personal - Microsoft\u{200b} Edge"), "Checkout");
        assert_eq!(place("slack — general (Channel) - Acme - Slack"), "slack");
    }
}
