//! Calls and texts with the user's own phone number (calls-messages-plan.md section 4), as tools
//! for the main model: [`CALL_TOOL`] and [`TEXT_TOOL`]. Each one is a send, so it goes through
//! the door (door.rs): Pano asks by name and only the user's spoken yes places the call or sends
//! the text.
//!
//! | Computer | Call | Text |
//! |---|---|---|
//! | Mac | `tel:` to FaceTime, which calls through the iPhone after its own confirmation | Messages, relayed through the iPhone for phone numbers |
//! | Windows | `tel:` to Phone Link's dialer, talked on the computer | Not yet: passed to Panoram on the phone once it runs there |
//! | Linux | Not yet: passed to the phone | Not yet: passed to the phone |
//!
//! Calls over the internet showing the user's number (decision E) aren't here: they need
//! Projord's phone carrier account.

use crate::people::{self, Person};
use serde_json::{json, Value};

/// The tools' names. Their descriptions are the open model's (descriptions.rs), [`UNWRITTEN`]
/// until then.
pub const CALL_TOOL: &str = "call_place";
pub const TEXT_TOOL: &str = "text_send";
pub const UNWRITTEN: &str = "(description not written yet)";

pub fn call_schema() -> Value {
    json!({
        "type": "object",
        "properties": { "to": { "type": "string", "description": "A phone number, or the name of a person person_find found" } },
        "required": ["to"]
    })
}

pub fn text_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "to": { "type": "string", "description": "A phone number, or the name of a person person_find found" },
            "message": { "type": "string" }
        },
        "required": ["to", "message"]
    })
}

/// Who a call or text goes to: their name as Pano says it, and the number.
#[derive(Debug, PartialEq)]
struct Target {
    name: String,
    number: String,
}

/// `to` as a number, or the one person it names with a phone number. Several people, or none with
/// a number, is for the AI to settle with the user.
fn target(to: &str, find: &dyn Fn(&str) -> Vec<Person>) -> Result<Target, String> {
    let to = to.trim();
    if to.is_empty() {
        return Err("Say who to reach: a phone number or a person's name.".into());
    }
    if let Some(n) = people::norm_phone(to) {
        return Ok(Target { name: to.to_string(), number: n });
    }
    let found = find(to);
    match found.as_slice() {
        [] => Err(format!("No one called {to} with a phone number was found. Ask the user for the number, or look them up with person_find.")),
        [p] => match p.phones.first().and_then(|n| people::norm_phone(n)) {
            Some(number) if p.phones.len() == 1 => Ok(Target { name: p.name.clone(), number }),
            Some(_) => Err(format!("{} has {} numbers: {}. Ask which one, then pass it as `to`.", p.name, p.phones.len(), p.phones.join(", "))),
            None => Err(format!("{} has no phone number. Another channel may reach them: {}", p.name, people::for_model(to, &found))),
        },
        many => Err(format!("{} people fit {to}: {}. Ask which one.", many.len(), many.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", "))),
    }
}

/// The call_place tool: asks, then places the call.
pub fn place_call(input: &Value) -> Result<String, String> {
    if !people::allowed() {
        return Err(people::OFF.into());
    }
    let to = input.get("to").and_then(Value::as_str).unwrap_or_default();
    let t = target(to, &people::find)?;
    if !CAN_CALL {
        return Err(NO_CALL.into());
    }
    let question = if t.name == t.number || people::norm_phone(&t.name).is_some() {
        format!("Should I call {}?", t.number)
    } else {
        format!("Should I call {} at {}?", t.name, t.number)
    };
    crate::door::ask_for_call(&question, &format!("call {}", t.name)).map_err(|e| format!("{e:#}"))?;
    dial(&t.number)?;
    Ok(format!("The call to {} ({}) is starting. {}", t.name, t.number, AFTER_DIAL))
}

/// The text_send tool: asks with the message, then sends it.
pub fn send_text(input: &Value) -> Result<String, String> {
    if !people::allowed() {
        return Err(people::OFF.into());
    }
    let to = input.get("to").and_then(Value::as_str).unwrap_or_default();
    let message = input.get("message").and_then(Value::as_str).map(str::trim).filter(|m| !m.is_empty()).ok_or("text_send needs the message")?;
    let t = target(to, &people::find)?;
    if !CAN_TEXT {
        return Err(NO_TEXT.into());
    }
    crate::door::ask_for_call(&format!("Should I text {} saying {}?", t.name, message), &format!("text {}", t.name)).map_err(|e| format!("{e:#}"))?;
    text(&t.number, message)?;
    Ok(format!("Texted {} ({}).", t.name, t.number))
}

#[cfg(any(target_os = "macos", windows))]
const CAN_CALL: bool = true;
#[cfg(not(any(target_os = "macos", windows)))]
const CAN_CALL: bool = false;
const NO_CALL: &str = "This computer can't place phone calls: Linux has no link to the phone. Calls from here will go through Panoram on the user's phone once it runs there.";

#[cfg(target_os = "macos")]
const CAN_TEXT: bool = true;
#[cfg(not(target_os = "macos"))]
const CAN_TEXT: bool = false;
const NO_TEXT: &str = "This computer can't send texts yet: on Windows and Linux they'll go through Panoram on the user's phone once it runs there. Another channel (email, a chat service) may reach the person.";

#[cfg(target_os = "macos")]
const AFTER_DIAL: &str = "FaceTime shows its own Call button, which the user presses; the call goes through their iPhone.";
#[cfg(not(target_os = "macos"))]
const AFTER_DIAL: &str = "Phone Link's dialer opens with the number; the call goes through the user's phone and is talked on this computer.";

/// Hands `tel:` to the system: FaceTime on a Mac, Phone Link on Windows.
fn dial(number: &str) -> Result<(), String> {
    let url = format!("tel:{number}");
    #[cfg(target_os = "macos")]
    let opened = crate::child::command("open").arg(&url).status();
    #[cfg(windows)]
    let opened = crate::child::command("explorer").arg(&url).status();
    #[cfg(not(any(target_os = "macos", windows)))]
    let opened: std::io::Result<std::process::ExitStatus> = Err(std::io::Error::other(url));
    // Explorer's exit code is 1 even when it handed the address over; only starting it counts.
    opened.map(|_| ()).map_err(|e| format!("The call couldn't start: {e}"))
}

/// Sends through Messages: iMessage when the number has it, else a text relayed through the iPhone.
#[cfg(target_os = "macos")]
fn text(number: &str, message: &str) -> Result<(), String> {
    // The number and message are passed as arguments, never put into the script's text.
    const SCRIPT: &str = r#"on run argv
set n to item 1 of argv
set m to item 2 of argv
tell application "Messages"
try
send m to participant n of (1st account whose service type = iMessage)
on error
send m to participant n of (1st account whose service type = SMS)
end try
end tell
end run"#;
    let out = crate::child::command("osascript").arg("-e").arg(SCRIPT).arg(number).arg(message).output().map_err(|e| format!("Messages couldn't be reached: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!("Messages didn't send it: {}", String::from_utf8_lossy(&out.stderr).trim()))
    }
}

#[cfg(not(target_os = "macos"))]
fn text(_number: &str, _message: &str) -> Result<(), String> {
    Err(NO_TEXT.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn book(said: &str) -> Vec<Person> {
        let all = vec![
            Person { name: "Sara Lee".into(), phones: vec!["+1 555 123 4567".into()], ..Default::default() },
            Person { name: "Sara Jones".into(), phones: vec!["555 000 1111".into(), "555 000 2222".into()], ..Default::default() },
            Person { name: "Sam Ortiz".into(), emails: vec!["sam@example.com".into()], ..Default::default() },
        ];
        people::best(&all, said)
    }

    #[test]
    fn a_number_is_used_as_it_is() {
        assert_eq!(target("(555) 123-4567", &book).unwrap().number, "5551234567");
    }

    #[test]
    fn a_name_needs_one_person_with_one_number() {
        assert_eq!(target("Sara Lee", &book).unwrap(), Target { name: "Sara Lee".into(), number: "+15551234567".into() });
        assert!(target("Sara", &book).unwrap_err().contains("Ask which one"), "two Saras");
        assert!(target("Sara Jones", &book).unwrap_err().contains("2 numbers"));
        assert!(target("Sam", &book).unwrap_err().contains("no phone number"));
        assert!(target("Priya", &book).unwrap_err().contains("No one called Priya"));
    }
}
