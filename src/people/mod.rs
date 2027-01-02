//! People, put together from every place the user already has them (calls-messages-plan.md
//! section 2): the computer's contact book (book.rs) and the people connected services named in
//! their answers this session. The same email address or phone number, or the same full name,
//! joins two records into one person. Pano works with a person, and the channel (a call, a text,
//! an email, a meeting, a chat) is chosen by the main model.
//!
//! - **Only the named person reaches the AI.** [`find`] gives the people whose name fits what the
//!   user said, never the whole list.
//! - **Nothing from a service is kept.** People a connected service named live only in memory
//!   while Panoram runs, so no service's contact data is stored beyond its own answer.
//! - The contact book is read for the name asked about, at the moment it's asked.

mod book;

use serde_json::Value;
use std::sync::Mutex;

/// The person_find tool: the people whose name fits, with every way to reach each. Its
/// description is the open model's (descriptions.rs), [`UNWRITTEN`] until then.
pub const TOOL: &str = "person_find";
pub const UNWRITTEN: &str = "(description not written yet)";

pub fn schema() -> Value {
    serde_json::json!({
        "type": "object",
        "properties": { "name": { "type": "string", "description": "The person's name as the user said it" } },
        "required": ["name"]
    })
}

/// One person and every way to reach them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Person {
    pub name: String,
    pub emails: Vec<String>,
    pub phones: Vec<String>,
    /// (service, their name or address there): "Slack", "@sara".
    pub accounts: Vec<(String, String)>,
    /// Where this came from: "contact book", or a connected service's name.
    pub from: Vec<String>,
}

/// An email address, compared without case or spaces.
pub fn norm_email(e: &str) -> String {
    e.trim().trim_start_matches("mailto:").to_lowercase()
}

/// A phone number's digits, with its leading + kept, so "(555) 123-4567" and "555.123.4567" are
/// one number. Under 3 digits isn't a number.
pub fn norm_phone(p: &str) -> Option<String> {
    let p = p.trim().trim_start_matches("tel:");
    let digits: String = p.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() < 3 || p.chars().any(|c| c.is_alphabetic()) {
        return None;
    }
    Some(if p.starts_with('+') { format!("+{digits}") } else { digits })
}

/// Two numbers are one when they match in full, or in their last 10 digits (a number written with
/// and without its country code).
fn same_phone(a: &str, b: &str) -> bool {
    let (Some(a), Some(b)) = (norm_phone(a), norm_phone(b)) else { return false };
    if a == b {
        return true;
    }
    let tail = |s: &str| s.trim_start_matches('+').chars().rev().take(10).collect::<String>();
    let (ta, tb) = (tail(&a), tail(&b));
    ta.len() == 10 && ta == tb
}

fn same_name(a: &str, b: &str) -> bool {
    let words = |s: &str| s.split_whitespace().map(str::to_lowercase).collect::<Vec<_>>();
    let (wa, wb) = (words(a), words(b));
    wa.len() >= 2 && wa == wb
}

fn joins(a: &Person, b: &Person) -> bool {
    a.emails.iter().any(|e| b.emails.iter().any(|f| norm_email(e) == norm_email(f)))
        || a.phones.iter().any(|p| b.phones.iter().any(|q| same_phone(p, q)))
        || same_name(&a.name, &b.name)
}

fn add_unique(to: &mut Vec<String>, v: &str, same: impl Fn(&str, &str) -> bool) {
    if !v.trim().is_empty() && !to.iter().any(|x| same(x, v)) {
        to.push(v.trim().to_string());
    }
}

/// Adds `p` to `list`, joined with every record it shares an address, number or full name with.
pub fn merge(list: &mut Vec<Person>, p: Person) {
    let mut joined = p;
    let mut i = 0;
    while i < list.len() {
        if joins(&list[i], &joined) {
            let old = list.remove(i);
            let mut into = old;
            // The longer name is usually the fuller one ("Sara Lee" over "Sara").
            if joined.name.chars().count() > into.name.chars().count() {
                into.name = joined.name.clone();
            }
            for e in &joined.emails {
                add_unique(&mut into.emails, e, |a, b| norm_email(a) == norm_email(b));
            }
            for ph in &joined.phones {
                add_unique(&mut into.phones, ph, same_phone);
            }
            for a in &joined.accounts {
                if !into.accounts.contains(a) {
                    into.accounts.push(a.clone());
                }
            }
            for f in &joined.from {
                add_unique(&mut into.from, f, |a, b| a == b);
            }
            joined = into;
            i = 0;
        } else {
            i += 1;
        }
    }
    list.push(joined);
}

/// How well a person's record fits what was said: 0 doesn't. The full name beats every word of
/// it, which beats one word ("Sara" for "Sara Lee"), which beats an address starting with it.
pub fn fit(p: &Person, said: &str) -> u8 {
    let said: Vec<String> = said.split_whitespace().map(|w| w.to_lowercase().trim_matches(|c: char| !c.is_alphanumeric()).to_string()).filter(|w| !w.is_empty()).collect();
    if said.is_empty() {
        return 0;
    }
    let name: Vec<String> = p.name.split_whitespace().map(str::to_lowercase).collect();
    if name == said {
        return 4;
    }
    if said.iter().all(|w| name.iter().any(|n| n == w)) {
        return 3;
    }
    if said.iter().all(|w| name.iter().any(|n| n.starts_with(w.as_str()))) {
        return 2;
    }
    let first = &said[0];
    if said.len() == 1 && p.emails.iter().any(|e| norm_email(e).starts_with(first.as_str())) {
        return 1;
    }
    0
}

/// The people whose record fits `said` best, best first (at most 5). Several with the same fit
/// means the user has to say which.
pub fn best(list: &[Person], said: &str) -> Vec<Person> {
    let mut scored: Vec<(u8, &Person)> = list.iter().map(|p| (fit(p, said), p)).filter(|(s, _)| *s > 0).collect();
    let Some(top) = scored.iter().map(|(s, _)| *s).max() else { return vec![] };
    scored.retain(|(s, _)| *s == top);
    scored.into_iter().take(5).map(|(_, p)| p.clone()).collect()
}

/// Whether the `people_and_phone` setting (the Projord account, on by default) lets Pano look
/// people up, call and text.
pub fn allowed() -> bool {
    !crate::config::Config::load().people_off
}

/// Said to the AI when the setting is off.
pub const OFF: &str = "The user turned off contacts, calls and texts. They can turn it back on at accounts.projord.com, or ask you to change the setting.";

/// People connected services named this session, in memory only.
static SEEN: Mutex<Vec<Person>> = Mutex::new(Vec::new());
/// At most this many are kept; the oldest go first.
const SEEN_MAX: usize = 500;

/// A connected service's answer: every person in it (an object with a name and an email address
/// or phone number) is remembered for this session, from that service.
pub fn note_from(service: &str, answer: &Value) {
    if !allowed() {
        return;
    }
    let mut found = vec![];
    people_in(answer, service, &mut found, 0);
    if found.is_empty() {
        return;
    }
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    for p in found {
        merge(&mut seen, p);
    }
    let over = seen.len().saturating_sub(SEEN_MAX);
    seen.drain(..over);
}

fn text_of(v: &Value) -> Option<&str> {
    v.as_str().map(str::trim).filter(|s| !s.is_empty())
}

/// The first of these keys with text in it.
fn field<'a>(o: &'a serde_json::Map<String, Value>, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| o.iter().find(|(n, _)| n.eq_ignore_ascii_case(k)).and_then(|(_, v)| text_of(v)))
}

fn people_in(v: &Value, service: &str, out: &mut Vec<Person>, depth: usize) {
    if depth > 8 || out.len() > 200 {
        return;
    }
    match v {
        Value::Array(a) => a.iter().for_each(|x| people_in(x, service, out, depth + 1)),
        Value::Object(o) => {
            let name = field(o, &["name", "displayName", "display_name", "fullName", "full_name", "real_name"]).map(str::to_string).or_else(|| {
                let (f, l) = (field(o, &["firstName", "first_name", "givenName", "given_name"]), field(o, &["lastName", "last_name", "familyName", "family_name", "surname"]));
                f.map(|f| l.map_or(f.to_string(), |l| format!("{f} {l}")))
            });
            let email = field(o, &["email", "emailAddress", "email_address", "mail", "address"]).filter(|e| e.contains('@') && !e.contains(' '));
            let phone = field(o, &["phone", "phoneNumber", "phone_number", "mobile", "mobilePhone", "number"]).filter(|p| norm_phone(p).is_some());
            match name {
                Some(name) if email.is_some() || phone.is_some() => out.push(Person {
                    name,
                    emails: email.map(|e| vec![e.to_string()]).unwrap_or_default(),
                    phones: phone.map(|p| vec![p.to_string()]).unwrap_or_default(),
                    accounts: vec![],
                    from: vec![service.to_string()],
                }),
                _ => {}
            }
            for x in o.values() {
                people_in(x, service, out, depth + 1);
            }
        }
        _ => {}
    }
}

/// The people whose name fits `said`: from the contact book and from what services named this
/// session, joined.
pub fn find(said: &str) -> Vec<Person> {
    let mut all = SEEN.lock().unwrap_or_else(|e| e.into_inner()).clone();
    for p in book::look_up(said) {
        merge(&mut all, p);
    }
    best(&all, said)
}

/// What the AI reads: each person with every way to reach them, or that there's no one by that name.
pub fn for_model(said: &str, found: &[Person]) -> String {
    if found.is_empty() {
        return format!("No one called {said} in the contact book or in what connected services said this session. A connected service's own people search may find them.");
    }
    let mut out = String::new();
    if found.len() > 1 {
        out.push_str(&format!("{} people fit {said}; ask which one.\n", found.len()));
    }
    for p in found {
        out.push_str(&format!("- {}", p.name));
        if !p.phones.is_empty() {
            out.push_str(&format!("; phone {}", p.phones.join(", ")));
        }
        if !p.emails.is_empty() {
            out.push_str(&format!("; email {}", p.emails.join(", ")));
        }
        for (svc, at) in &p.accounts {
            out.push_str(&format!("; {svc} {at}"));
        }
        out.push_str(&format!(" (from {})\n", p.from.join(", ")));
    }
    out
}

/// The person_find tool.
pub fn run(input: &Value) -> Result<String, String> {
    if !allowed() {
        return Err(OFF.into());
    }
    let said = input.get("name").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).ok_or("person_find needs the person's name")?;
    Ok(for_model(said, &find(said)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn p(name: &str, emails: &[&str], phones: &[&str], from: &str) -> Person {
        Person { name: name.into(), emails: emails.iter().map(|s| s.to_string()).collect(), phones: phones.iter().map(|s| s.to_string()).collect(), accounts: vec![], from: vec![from.into()] }
    }

    #[test]
    fn numbers_are_compared_by_their_digits() {
        assert_eq!(norm_phone("(555) 123-4567").as_deref(), Some("5551234567"));
        assert_eq!(norm_phone("+1 555 123 4567").as_deref(), Some("+15551234567"));
        assert_eq!(norm_phone("Sara"), None);
        assert!(same_phone("+1 (555) 123-4567", "555.123.4567"), "with and without the country code");
        assert!(!same_phone("555 123 4567", "555 123 4568"));
    }

    #[test]
    fn the_same_address_number_or_full_name_joins_records() {
        let mut list = vec![];
        merge(&mut list, p("Sara", &["Sara@Example.com"], &[], "contact book"));
        merge(&mut list, p("Sara Lee", &["sara@example.com"], &["555 123 4567"], "Slack"));
        merge(&mut list, p("S. Lee", &[], &["+1 555-123-4567"], "Teams"));
        merge(&mut list, p("Sara Jones", &["sj@example.com"], &[], "Gmail"));
        assert_eq!(list.len(), 2, "{list:?}");
        let lee = list.iter().find(|x| x.name == "Sara Lee").expect("the fuller name is kept");
        assert_eq!(lee.emails.len(), 1, "one address, whatever its case");
        assert_eq!(lee.phones.len(), 1, "one number, however it's written");
        assert_eq!(lee.from.len(), 3, "every place it came from: {:?}", lee.from);
        // One first name alone never joins two people.
        merge(&mut list, p("Sara", &[], &[], "contact book"));
        assert_eq!(list.len(), 3);
    }

    #[test]
    fn only_the_people_who_fit_come_back() {
        let list = vec![p("Sara Lee", &[], &["1"], "a"), p("Sara Jones", &[], &[], "a"), p("Sam Ortiz", &["sam@x.com"], &[], "a")];
        assert_eq!(best(&list, "Sara Lee").len(), 1);
        assert_eq!(best(&list, "sara").len(), 2, "two Saras: the user says which");
        assert_eq!(best(&list, "Sam")[0].name, "Sam Ortiz");
        assert!(best(&list, "Priya").is_empty());
        assert!(for_model("Sara", &best(&list, "Sara")).contains("ask which one"));
    }

    #[test]
    fn people_in_a_service_answer_are_read_from_any_shape() {
        let answer = json!({ "members": [
            { "real_name": "Sara Lee", "profile": { "email": "sara@example.com" } },
            { "displayName": "Sam Ortiz", "emailAddress": "sam@example.com" },
            { "givenName": "Priya", "familyName": "Shah", "phoneNumber": "+44 20 7946 0000" },
            { "name": "General", "topic": "no address" }
        ]});
        let mut out = vec![];
        people_in(&answer, "Slack", &mut out, 0);
        let names: Vec<&str> = out.iter().map(|p| p.name.as_str()).collect();
        assert!(names.contains(&"Sam Ortiz") && names.contains(&"Priya Shah"), "{names:?}");
        assert!(!names.contains(&"General"), "a name with no way to reach it isn't a person");
        assert!(out.iter().all(|p| p.from == vec!["Slack".to_string()]));
    }
}
