//! The computer's own contact book, read for one name at the moment it's asked about. On a Mac
//! that's Contacts, asked through AppleScript (macOS asks the user once whether Panoram may
//! read it). Windows and Linux have no contact book an app can read without its own store
//! package; their people come from connected services, and from the phone once Panoram runs there.

use super::Person;

/// The people in the contact book whose name contains the longest word said.
pub fn look_up(said: &str) -> Vec<Person> {
    let Some(word) = said.split_whitespace().max_by_key(|w| w.chars().count()) else { return vec![] };
    read(word).map(|out| parse(&out)).unwrap_or_default()
}

/// Contacts' answer: one person a line, fields split by tabs: the name, then `e:` addresses and
/// `p:` numbers.
#[cfg(target_os = "macos")]
fn read(word: &str) -> Option<String> {
    // The word is passed as an argument, never put into the script's text.
    const SCRIPT: &str = r#"on run argv
set q to item 1 of argv
set out to ""
tell application "Contacts"
repeat with p in (every person whose name contains q)
set out to out & (name of p)
repeat with e in emails of p
set out to out & tab & "e:" & (value of e)
end repeat
repeat with ph in phones of p
set out to out & tab & "p:" & (value of ph)
end repeat
set out to out & linefeed
end repeat
end tell
return out
end run"#;
    let out = crate::child::command("osascript").arg("-e").arg(SCRIPT).arg(word).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(not(target_os = "macos"))]
fn read(_word: &str) -> Option<String> {
    None
}

fn parse(out: &str) -> Vec<Person> {
    out.lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            let name = fields.next()?.trim();
            if name.is_empty() || name == "missing value" {
                return None;
            }
            let mut p = Person { name: name.to_string(), from: vec!["contact book".into()], ..Default::default() };
            for f in fields {
                if let Some(e) = f.strip_prefix("e:") {
                    p.emails.push(e.trim().to_string());
                } else if let Some(n) = f.strip_prefix("p:") {
                    p.phones.push(n.trim().to_string());
                }
            }
            Some(p)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_contacts_answer() {
        let got = super::parse("Sara Lee\te:sara@example.com\tp:(555) 123-4567\nmissing value\n\nSam\n");
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].emails, vec!["sara@example.com"]);
        assert_eq!(got[0].phones, vec!["(555) 123-4567"]);
        assert_eq!(got[0].from, vec!["contact book"]);
    }
}
