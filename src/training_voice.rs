//! The Training Program by voice (plan part M), for members: how it's going, leaving it (after a
//! spoken yes), programs it must never record, and deleting the last recording. Pausing and
//! resuming are in recorder.rs.
//!
//! Joining is agreed by voice like Panoram's terms (agreement.rs): a short notice one step at a
//! time, then three questions, each with one short, strict answer: 18 or older, living outside
//! the EU, EEA, UK and Switzerland, and "I agree" to the Training Program Terms. The three
//! answers are recorded as one clip and sent to Projord, which checks them and signs a receipt;
//! only then does Panoram join, with the receipt.

use crate::tester;

fn phrase(text: &str) -> String {
    let lower = text.to_lowercase().replace('\u{2019}', "'");
    const FILLER: &[&str] = &[
        "hey", "pano", "panno", "panoram", "please", "can", "could", "would", "you", "now", "ok", "okay", "just",
        "so", "um", "uh", "the", "my", "me", "tell", "show", "a",
    ];
    lower
        .split(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '.'))
        .map(|w| w.trim_end_matches('.'))
        .filter(|w| !w.is_empty() && !FILLER.contains(w))
        .collect::<Vec<_>>()
        .join(" ")
}

impl Ask {
    /// Only for members: otherwise "delete the last recording" may be about another app.
    pub fn members_only(&self) -> bool {
        matches!(self, Ask::Block(_) | Ask::Unblock(_) | Ask::DeleteLast)
    }
}

/// What was asked about the Training Program.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Ask {
    Status,
    Leave,
    Join,
    /// Never record this program.
    Block(String),
    /// Record this program again.
    Unblock(String),
    DeleteLast,
}

const PROGRAM: &[&str] = &["training program", "tester program", "training programme"];

pub fn ask(text: &str) -> Option<Ask> {
    let p = phrase(text);
    let names_it = |s: &str| PROGRAM.iter().any(|n| s == *n);
    let after = |prefixes: &[&str]| prefixes.iter().find_map(|pre| p.strip_prefix(pre).map(str::trim).map(str::to_string));
    if names_it(&p)
        || after(&["how's ", "how is ", "status of ", "what's happening with ", "what about "]).is_some_and(|r| names_it(&r))
        || PROGRAM.iter().any(|n| p == format!("{n} status") || p == format!("how's {n} going") || p == format!("how is {n} going"))
    {
        return Some(Ask::Status);
    }
    if let Some(r) = after(&["leave ", "quit ", "exit ", "get out of "]) {
        if names_it(&r) {
            return Some(Ask::Leave);
        }
    }
    if let Some(r) = after(&["join ", "sign up for ", "sign me up for ", "enroll in "]) {
        if names_it(&r) {
            return Some(Ask::Join);
        }
    }
    if let Some(r) = after(&["don't record ", "dont record ", "never record "]) {
        let r = r.trim_end_matches(" from recording").trim_end_matches(" from being recorded");
        if !r.is_empty() && r != "it" && r != "that" && r != "this" {
            return Some(Ask::Block(r.to_string()));
        }
    }
    if let Some(r) = after(&["you can record ", "record ", "start recording "]) {
        if let Some(name) = r.strip_suffix(" again") {
            if !name.is_empty() {
                return Some(Ask::Unblock(name.to_string()));
            }
        }
        if p.starts_with("you can record ") {
            return Some(Ask::Unblock(r.to_string()));
        }
    }
    if matches!(
        p.as_str(),
        "delete last recording" | "delete that recording" | "delete recording" | "delete latest recording"
            | "delete last clip" | "delete that clip" | "don't send that recording" | "don't send last recording"
    ) {
        return Some(Ask::DeleteLast);
    }
    None
}

/// How the Training Program is going, for a member.
pub fn status() -> String {
    if !tester::joined() {
        return "You haven't joined the Training Program. Say \u{201c}join the Training Program\u{201d} to hear about it.".to_string();
    }
    let mut lines = Vec::new();
    let live = tester::live();
    lines.push(if !tester::terms_current() {
        "\u{2022} The Training Program Terms changed: nothing records until they're accepted.".to_string()
    } else if tester::paused() {
        "\u{2022} Recording is paused. Say \u{201c}resume recording\u{201d} to go on.".to_string()
    } else {
        match (&live.recording, &live.why_not) {
            (Some(p), _) => format!("\u{2022} Recording {p} now."),
            (None, Some(w)) => format!("\u{2022} Not recording: {w}"),
            (None, None) => "\u{2022} Starting.".to_string(),
        }
    });
    let (clips, bytes, refused) = tester::sent();
    lines.push(match refused {
        Some(r) => format!("\u{2022} Uploads stopped: {r}"),
        None => format!("\u{2022} Sent so far: {clips} recordings, {:.0} MB.", bytes as f64 / 1e6),
    });
    let waiting = tester::pending().iter().filter(|p| !p.sent).count();
    if waiting > 0 {
        lines.push(format!("\u{2022} Waiting to send: {waiting}."));
    }
    let blocked = tester::blocked();
    if !blocked.is_empty() {
        lines.push(format!("\u{2022} Never recorded: {}.", blocked.join(", ")));
    }
    lines.push("You can say \u{201c}don't record\u{201d} and a program's name, \u{201c}delete the last recording\u{201d}, or \u{201c}leave the Training Program\u{201d}.".to_string());
    format!("Training Program:\n{}", lines.join("\n"))
}

pub const LEAVE_QUESTION: &str = "Leaving stops recording and deletes everything you sent to the Training Program, and the recordings still waiting here. Leave? Say \u{201c}yes, leave\u{201d} or \u{201c}cancel\u{201d}.";
pub const LEAVE_CANCELLED: &str = "Okay, you're still in the Training Program.";
pub const NOT_JOINED: &str = "You haven't joined the Training Program.";

pub fn confirms_leave(text: &str) -> bool {
    matches!(
        phrase(text).as_str(),
        "yes leave" | "yes leave it" | "leave" | "yes i want to leave" | "yes leave training program" | "yes go ahead"
    )
}

/// Leaves the Training Program (talks to Projord; can take a while). What to say, and whether
/// it worked.
pub fn leave() -> (String, bool) {
    match tester::leave() {
        Ok(()) => ("You've left the Training Program. Everything you sent was deleted.".to_string(), true),
        Err(e) => (format!("I couldn't leave the Training Program: {e:#}. You're still in it; try again in a moment."), false),
    }
}

/// "google chrome" as "Google Chrome", for saying it back.
fn title(name: &str) -> String {
    name.split(' ')
        .map(|w| {
            let mut c = w.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn block(name: &str) -> String {
    let name = &title(name);
    tester::block(name);
    format!("I'll never record {name} for the Training Program.")
}

pub fn unblock(name: &str) -> String {
    let name = &title(name);
    let had = tester::blocked().iter().any(|b| b.eq_ignore_ascii_case(name));
    tester::unblock(name);
    if had {
        format!("{name} can be recorded for the Training Program again.")
    } else {
        format!("{name} wasn't blocked.")
    }
}

/// Deletes the newest recording (here, and from Projord if it was sent).
pub fn delete_last() -> String {
    let Some(last) = tester::pending().into_iter().last() else {
        return "There are no recordings to delete.".to_string();
    };
    match tester::delete(&last.id) {
        Ok(()) => format!("Deleted the last recording, of {}{}.", last.program, if last.sent { ", here and from Projord" } else { "" }),
        Err(e) => format!("I couldn't delete it: {e:#}"),
    }
}

/// Raise when the joining notice or questions change (with TRAINING_NOTICES in the agreement
/// service).
pub const NOTICE_VERSION: u32 = 2;

pub const LINKS: crate::ui_state::Links = &[("Training Program Terms", tester::TERMS_URL)];

/// The joining notice, one step at a time (before the questions).
pub fn steps() -> Vec<String> {
    vec![
        "The Training Program helps make Panoram better at your games and apps.".to_string(),
        "While you're in it, Panoram records the window in front, shrunk to a small picture, with your keys, mouse and scroll wheel, and the program's name and window title. Each recording is sent to Projord to train Panoram's models. When Panoram's own model plays a game for you, it also records what you asked for, and when you take back control.".to_string(),
        "Password fields, password managers, private browser windows and programs you block are never recorded. You can pause at any time, and leaving deletes everything you sent. The details are in the Training Program Terms.".to_string(),
    ]
}

/// The three questions, in order.
pub fn questions() -> [String; 3] {
    [
        "First: are you 18 or older? Say \u{201c}I'm 18 or older\u{201d}.".to_string(),
        "Do you live outside the European Union, the EEA, the UK and Switzerland? Say \u{201c}I live outside them\u{201d}.".to_string(),
        "Your three answers are recorded and sent to Projord as proof. Do you agree to the Training Program Terms? Say \u{201c}I agree\u{201d}.".to_string(),
    ]
}

/// Everything shown, as kept with the record.
pub fn notice() -> String {
    let mut all = steps();
    all.extend(questions());
    all.join("\n")
}

pub fn notice_fingerprint() -> String {
    use sha2::Digest;
    sha2::Sha256::digest(notice().as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// Words for comparing answers: lower case, no punctuation, "eighteen" as "18", fillers and a
/// leading "Pano" left out. The agreement service does the same.
fn answer_words(heard: &str) -> String {
    let lower = heard.to_lowercase().replace(['\u{2019}', '\u{2018}'], "'");
    let words: Vec<&str> = lower.split(|c: char| !(c.is_alphanumeric() || c == '\'')).filter(|w| !w.is_empty()).collect();
    let mut start = 0;
    while start < words.len() && matches!(words[start], "hey" | "pano" | "panno" | "panoram" | "panorama" | "um" | "uh" | "erm" | "er" | "hmm") {
        start += 1;
    }
    words[start..]
        .iter()
        .filter(|w| !matches!(**w, "um" | "uh" | "erm"))
        .map(|w| if *w == "eighteen" { "18" } else { *w })
        .collect::<Vec<_>>()
        .join(" ")
}

const AGE: &[&str] = &[
    "i'm 18 or older", "i am 18 or older", "yes i'm 18 or older", "yes i am 18 or older", "i'm 18 or over",
    "i am 18 or over", "i'm over 18", "i am over 18", "yes i'm over 18", "yes i am over 18",
];
const COUNTRY: &[&str] = &[
    "i live outside them", "yes i live outside them", "i live outside of them", "i live outside those places",
    "i live outside all of them", "i don't live in any of them", "i do not live in any of them", "i don't live there",
    "i do not live there",
];
const AGREE: &[&str] = &["i agree", "yes i agree", "i agree to the terms", "i agree to them", "i accept", "yes i accept"];

/// How an answer to question `n` (0, 1 or 2) went.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Answer {
    Yes,
    No,
    Unclear,
}

pub fn answer(n: usize, heard: &str) -> Answer {
    let w = answer_words(heard);
    let list = [AGE, COUNTRY, AGREE][n.min(2)];
    if list.contains(&w.as_str()) {
        return Answer::Yes;
    }
    let no = w == "no"
        || w.starts_with("no ")
        || match n {
            0 => w.contains("under 18") || w.contains("younger than 18") || w.starts_with("i'm not") || w.starts_with("i am not"),
            1 => w.starts_with("i live in ") || w.starts_with("i don't live outside") || w.starts_with("i'm in "),
            _ => w.contains("don't agree") || w.contains("do not agree") || w.contains("disagree"),
        };
    if no {
        Answer::No
    } else {
        Answer::Unclear
    }
}

/// The three answers, said one after another, as Projord checks them.
pub fn answers_clear(all: &str) -> bool {
    let w = answer_words(all);
    AGE.iter().any(|a| {
        w.strip_prefix(a).and_then(|r| r.strip_prefix(' ')).is_some_and(|r| {
            COUNTRY.iter().any(|c| r.strip_prefix(c).and_then(|r| r.strip_prefix(' ')).is_some_and(|r| AGREE.contains(&r)))
        })
    })
}

/// What's said after a "no", or an unclear answer, to question `n`.
pub fn refusal(n: usize) -> &'static str {
    match n {
        0 => "Sorry: you need to be 18 or older to join the Training Program.",
        1 => "Sorry: the Training Program isn't open in the EU, the EEA, the UK or Switzerland.",
        _ => "Okay, you haven't joined.",
    }
}

pub fn hint(n: usize) -> String {
    let say = ["I'm 18 or older", "I live outside them", "I agree"][n.min(2)];
    // Ends on the answer, so it comes after Pano stops talking.
    format!("I need a clear answer to join. To stop, say \u{201c}cancel\u{201d}. Otherwise, say \u{201c}{say}\u{201d}.")
}

pub const CANCELLED: &str = "Okay, you haven't joined the Training Program.";

pub fn is_cancel(heard: &str) -> bool {
    matches!(answer_words(heard).as_str(), "cancel" | "never mind" | "nevermind" | "stop" | "forget it" | "not now")
}

/// The record of the three answers: one clip (half a second of quiet between them) and their
/// transcripts, for Projord to check.
pub fn record(install_id: &str, answers: &[(String, Vec<f32>)]) -> crate::agreement::Record {
    let mut pcm: Vec<f32> = Vec::new();
    for (i, (_, audio)) in answers.iter().enumerate() {
        if i > 0 {
            pcm.extend(std::iter::repeat(0.0).take(8000));
        }
        pcm.extend_from_slice(audio);
    }
    let said = answers.iter().map(|(t, _)| t.trim()).collect::<Vec<_>>().join(" ");
    let mut rec = crate::agreement::Record::new(install_id, &said, &pcm);
    rec.kind = crate::agreement::TRAINING.to_string();
    rec.terms_version = tester::TERMS_VERSION;
    rec.notice_version = NOTICE_VERSION;
    rec.notice_text = notice();
    rec.notice_sha256 = notice_fingerprint();
    rec
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The whole joining path against the live services, without touching this computer's
    /// Training Program state: PANORAM_TEST_WAV is a 16 kHz mono WAV of the three answers. Sends a
    /// record (left in the bucket under training/<random id>/, to delete afterwards), joins with
    /// the receipt, checks a changed receipt is refused, then leaves (deleting the test member).
    #[test]
    #[ignore]
    fn live_join_round_trip() {
        let wav = std::fs::read(std::env::var("PANORAM_TEST_WAV").unwrap()).unwrap();
        let pcm: Vec<f32> = wav[44..].chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect();
        let id = uuid::Uuid::new_v4().to_string();
        let said = "I'm 18 or older. I live outside them. I agree.";
        let rec = record(&id, &[(said.to_string(), pcm)]);
        let out = crate::agreement::submit(&rec);
        println!("install {id}: {out:?}");
        let crate::agreement::Outcome::Confirmed(receipt) = out else { panic!("not confirmed") };
        assert!(receipt.valid_for_training(&id) && !receipt.valid_for(&id));

        let agent: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).build().into();
        let join = |agreement: &serde_json::Value| {
            let mut res = agent
                .post("https://panoram-tester.jmiller-08c.workers.dev/v1/join")
                .send_json(serde_json::json!({
                    "adult": true, "region_ok": true, "terms": tester::TERMS_VERSION,
                    "app_version": "live-join-test", "agreement": agreement,
                }))
                .unwrap();
            let status = res.status().as_u16();
            (status, res.body_mut().read_json::<serde_json::Value>().unwrap_or_default())
        };
        let mut bad = serde_json::to_value(&receipt).unwrap();
        bad["confirmed_at_ms"] = serde_json::json!(receipt.confirmed_at_ms + 1);
        let (status, body) = join(&bad);
        println!("changed receipt: {status} {body}");
        assert_eq!(status, 403);
        let (status, body) = join(&serde_json::to_value(&receipt).unwrap());
        println!("real receipt: {status} {}", body["tester"]);
        assert_eq!(status, 200);
        let token = body["token"].as_str().unwrap();
        let res = agent
            .delete("https://panoram-tester.jmiller-08c.workers.dev/v1/me")
            .header("Authorization", format!("Bearer {token}"))
            .call()
            .unwrap();
        println!("left: {}", res.status());
        assert!(res.status().is_success());
    }

    #[test]
    fn hears_the_training_program_asks() {
        assert_eq!(ask("How's the Training Program?"), Some(Ask::Status));
        assert_eq!(ask("Training Program."), Some(Ask::Status));
        assert_eq!(ask("Leave the Training Program."), Some(Ask::Leave));
        assert_eq!(ask("Join the Training Program"), Some(Ask::Join));
        assert_eq!(ask("Don't record Discord."), Some(Ask::Block("discord".into())));
        assert_eq!(ask("Record Discord again"), Some(Ask::Unblock("discord".into())));
        assert_eq!(ask("Delete the last recording."), Some(Ask::DeleteLast));
        assert_eq!(ask("Record me playing Minecraft"), None);
        assert_eq!(ask("Leave the meeting"), None);
        assert_eq!(ask("Block John on WhatsApp"), None);
        assert_eq!(ask("Unblock John"), None);
        assert!(confirms_leave("Yes, leave."));
        assert_eq!(answer(0, "I'm eighteen or older."), Answer::Yes);
        assert_eq!(answer(0, "Yes."), Answer::Unclear);
        assert_eq!(answer(0, "No, I'm 16."), Answer::No);
        assert_eq!(answer(1, "I live outside them."), Answer::Yes);
        assert_eq!(answer(1, "I live in France."), Answer::No);
        assert_eq!(answer(2, "I agree."), Answer::Yes);
        assert!(answers_clear("I'm 18 or older. I live outside them. I agree."));
        assert!(answers_clear("Pano, I'm eighteen or older, I live outside of them, yes I agree"));
        assert!(!answers_clear("I agree."));
        assert!(!answers_clear("I'm 18 or older. I agree."));
        println!("training notice fingerprint: {}", notice_fingerprint());
        assert!(!confirms_leave("No, stay."));
    }
}
