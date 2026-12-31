//! Helping train Pano, by voice (plan part M): letting Pano learn from recordings of how you use
//! your apps and games (the tester service, tester.rs). Asked once, the first time another
//! program is in front after setup (engine.rs), and again only when the user brings it up.
//! Stopping (after a yes), programs never to record, deleting the last recording and how it's
//! going are here too. Pausing and resuming are in recorder.rs.
//!
//! Agreeing works like Panoram's terms (agreement.rs): one question that says what's recorded,
//! that you must be 18 or older, and links the Training Terms, answered with exactly "I agree".
//! Any clear no is enough to decline. The answer is sent to Projord, which checks it and signs a
//! receipt; only then does training start, with the receipt. A computer set to the EU, the EEA,
//! the UK or Switzerland isn't asked.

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

/// What was asked about training.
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

/// How a wish or a question about doing something starts, once `phrase` has left out "can",
/// "could", "would", "please" and "me": "I want to", "I'd like to", "I would like to" ("i like
/// to"), "can I" ("i"), "let me" ("let").
const WISH: &[&str] = &["i want to ", "i wanna ", "i'd like to ", "i like to ", "i'd love to ", "i love to ", "let ", "i "];

/// What it's called. The old name still works.
const PROGRAM: &[&str] = &["training", "training program", "tester program", "training programme"];

/// The plain phrases, heard without the AI. Anything else said about it goes through the router
/// (router.rs, "training"), so any words work.
pub fn ask(text: &str) -> Option<Ask> {
    let p = phrase(text);
    let names_it = |s: &str| PROGRAM.iter().any(|n| s == *n);
    let after = |prefixes: &[&str]| prefixes.iter().find_map(|pre| p.strip_prefix(pre).map(str::trim).map(str::to_string));
    if names_it(&p)
        || after(&["how's ", "how is ", "status of ", "what's happening with ", "what about "]).is_some_and(|r| names_it(&r))
        || PROGRAM.iter().any(|n| p == format!("{n} status") || p == format!("how's {n} going") || p == format!("how is {n} going"))
        || matches!(p.as_str(), "am i helping train" | "is training on" | "am i training")
    {
        return Some(Ask::Status);
    }
    if let Some(r) = after(&["leave ", "quit ", "exit ", "get out of ", "stop "]) {
        if names_it(&r) {
            return Some(Ask::Leave);
        }
    }
    if matches!(
        p.as_str(),
        // Said with "me" and "you" left out (see `phrase`): "stop learning from me".
        "stop helping train" | "stop learning from" | "stop training on" | "don't train on" | "dont train on"
            | "i don't want to help train anymore" | "stop sharing recordings"
    ) {
        return Some(Ask::Leave);
    }
    // Asked for in a wish or a question ("I want to join the Training Program", "can I join
    // it?", with "can" and "would" left out by `phrase`): the same as asking outright.
    let wished = WISH.iter().find_map(|w| p.strip_prefix(w)).unwrap_or(&p);
    for pre in ["join ", "sign up for ", "sign me up for ", "enroll in ", "start "] {
        if wished.strip_prefix(pre).is_some_and(names_it) {
            return Some(Ask::Join);
        }
    }
    if matches!(
        p.as_str(),
        "i want to help train" | "help train" | "i'd like to help train" | "learn from" | "train on games"
            | "share recordings"
    ) {
        return Some(Ask::Join);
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

/// The main model's way to start joining (brain.rs): when the person says they want to join in
/// any words ("yes, I would" after Pano mentioned it), it calls this. Panoram then shows and says
/// the notice itself, as when it's asked outright, once Pano's reply has been said (engine.rs
/// [`take_join_request`]). The agreement stays the exact spoken "I agree" to that notice.
pub const TOOL: &str = "join_training";

/// The main model's way to answer "am I in the Training Program, how much is recorded": the
/// read-only facts [`status`] gives, from the tester's own state (brain.rs).
pub const STATUS_TOOL: &str = "training_status";

/// Descriptions steer the model, so they aren't written here.
pub const UNWRITTEN: &str = "(description not written yet)";

/// The tool's input: nothing.
pub fn schema() -> serde_json::Value {
    serde_json::json!({ "type": "object", "properties": {} })
}

static JOIN_REQUESTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The tool, called: what Panoram does about it, in words.
pub fn call() -> String {
    if tester::joined() && tester::terms_current() {
        return ALREADY.to_string();
    }
    if let Some(why) = tester::unsupported() {
        return why.to_string();
    }
    if !open_here() {
        return NOT_HERE.to_string();
    }
    JOIN_REQUESTED.store(true, std::sync::atomic::Ordering::SeqCst);
    "Panoram shows and says the Training Program notice after this reply.".to_string()
}

/// A request from the tool to show the notice, taken once.
pub fn take_join_request() -> bool {
    JOIN_REQUESTED.swap(false, std::sync::atomic::Ordering::SeqCst)
}

/// Said to a member with current terms who asks to join.
pub const ALREADY: &str = "You're already helping train me. Thank you!";

/// How training is going, for a member.
pub fn status() -> String {
    if !tester::joined() {
        return NOT_JOINED.to_string();
    }
    let mut lines = Vec::new();
    let live = tester::live();
    lines.push(if !tester::terms_current() {
        "\u{2022} The Training Terms changed: nothing records until you agree to them. Ask me to start training to hear what changed.".to_string()
    } else if tester::account_held() {
        "\u{2022} Recording paused: account set to be deleted.".to_string()
    } else if tester::paused() {
        "\u{2022} Recording is paused until you tell me to go on.".to_string()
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
    lines.push("You can tell me not to record a program, to delete the last recording, or to stop.".to_string());
    format!("You're helping train me:\n{}", lines.join("\n"))
}

pub const LEAVE_QUESTION: &str = "Leave the Training Program and delete all your recordings?";
pub const LEAVE_CANCELLED: &str = "Okay, I'll keep learning.";
pub const NOT_JOINED: &str = "You're not helping train me right now. If you'd like to, just let me know.";

/// A yes to "Should I stop?". Anything else keeps training on.
pub fn confirms_leave(text: &str) -> bool {
    matches!(
        phrase(text).as_str(),
        "yes" | "yeah" | "yep" | "yes stop" | "stop" | "yes please" | "please do" | "do it" | "yes leave" | "yes leave it"
            | "leave" | "yes i want to leave" | "yes leave training program" | "yes go ahead" | "go ahead" | "yes stop training"
            | "yes delete them" | "yes i'm sure" | "i'm sure"
    )
}

/// Stops training (talks to Projord; can take a while). What to say, and whether it worked.
pub fn leave() -> (String, bool) {
    match tester::leave() {
        Ok(()) => ("Done. I've stopped, and everything you sent is deleted.".to_string(), true),
        Err(e) => (format!("I couldn't stop just now: {e:#}. Nothing changed, so try again in a moment."), false),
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
    format!("Okay, I'll never record {name}.")
}

pub fn unblock(name: &str) -> String {
    let name = &title(name);
    let had = tester::blocked().iter().any(|b| b.eq_ignore_ascii_case(name));
    tester::unblock(name);
    if had {
        format!("Okay, I can record {name} again.")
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

/// Raised when what the question says changes (its fingerprint goes on TRAINING_NOTICES in the
/// agreement service whenever its words change). The offer, joining and renewal notices change
/// together, so they share one version.
pub const NOTICE_VERSION: u32 = 7;

pub const LINKS: crate::ui_state::Links = &[("Training Terms", tester::TERMS_URL)];

/// Where the app in front goes in the question.
const APP: &str = "{app}";

/// The question, asked once by itself (the first time another program is in front). {name} and
/// {app} are filled in for the bar and the voice; the record keeps them as they are here, so every
/// copy sends the same notice. Like the terms' notice (agreement.rs `steps`), it says what joining
/// means in a few words, who may join, that the answer is recorded, and how to answer; the linked
/// Training Terms say the rest (owner, Dec 24, 2026).
pub const QUESTION: &str = "{name}, want to help train me by letting me record how you use {app} and your other apps? You need to be 18 or older and agree to the Training Terms. I'll save a recording of your answer as your agreement. If you do, say \u{201c}I agree\u{201d}. If not, just tell me.";

/// The same notice for someone who just asked to join: they've said they want to, so it isn't
/// asked as a question (owner, Dec 23, 2026). The same 18+, link, recording and "I agree".
pub const JOINING: &str = "Great, {name}. I'll learn by recording how you use {app} and your other apps. You need to be 18 or older and agree to the Training Terms. I'll save a recording of your answer as your agreement. If you do, say \u{201c}I agree\u{201d}.";

/// Which notice was shown and said: the record keeps that one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Notice {
    /// Asked by itself.
    Offer,
    /// The person asked to join.
    Joining,
    /// A member, about the changed Training Terms.
    Renew,
}

impl Notice {
    /// Its words as the record keeps them ({name} and {app} not filled in).
    pub fn text(self) -> &'static str {
        match self {
            Notice::Offer => QUESTION,
            Notice::Joining => JOINING,
            Notice::Renew => RENEW,
        }
    }

    /// Its words for the app in front ("your apps" when none is).
    pub fn for_app(self, app: Option<&str>) -> String {
        let text = self.text();
        match app {
            Some(a) => text.replace(APP, a),
            None => text.replace(&format!("{APP} and your other apps"), "your apps"),
        }
    }
}

/// The question for the app in front ("your apps" when none is).
pub fn question(app: Option<&str>) -> String {
    Notice::Offer.for_app(app)
}

pub fn notice() -> String {
    QUESTION.to_string()
}

#[cfg(test)]
pub fn notice_fingerprint() -> String {
    fingerprint(&notice())
}

fn fingerprint(text: &str) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// Asked once to a member when the Training Terms change (tester::TERMS_VERSION rose since they
/// agreed), or when they ask to go on. Their recordings aren't trained on until they agree; a no
/// stops training and deletes what they sent. The agreement service checks its fingerprint too.
pub const RENEW: &str = "{name}, the Training Terms have changed. I'll save a recording of your answer as your agreement. If you agree to the new Training Terms, say \u{201c}I agree\u{201d}. If not, tell me, and I'll stop and delete everything you've sent.";
pub const RENEW_HINT: &str = "To keep helping train me, say \u{201c}I agree\u{201d}. If you'd rather not, tell me, and I'll stop and delete what you've sent.";

pub const RENEW_LATER: &str = "Okay. I won't record until you agree, and I'll ask again next time Panoram starts.";

/// Said when a member asks for something else while the new Training Terms wait: the question is
/// answered first (owner, Dec 30, 2026), and waiting is an answer too.
pub const RENEW_FIRST: &str = "Let's sort out the new Training Terms first. To keep helping, say \u{201c}I agree\u{201d}. If you want to wait, I'll pause recording and ask next time. If you'd rather stop, I'll delete what you've sent.";

/// A no that only means "not yet" ("not now", "maybe later"): to the new terms, it doesn't
/// delete anything.
pub fn is_later(heard: &str) -> bool {
    let w = answer_words(heard);
    ["not now", "not right now", "maybe later", "later"].iter().any(|p| w.starts_with(p))
}

#[cfg(test)]
pub fn renew_fingerprint() -> String {
    fingerprint(RENEW)
}

pub const AGREED: &str = "Thanks, {name}. If you ever want to stop, just let me know.";
pub const DECLINED: &str = "No problem. If you change your mind, just let me know.";
/// What the speech model is told to expect while Pano waits for the answer (whisper::hint).
pub const HEAR: &str = "I agree. Yes, I agree. No. No thanks. Not now.";

/// Said to a question about training before answering.
pub const ABOUT: &str = "I'd learn from recordings of the app in front: the screen, your keys and your mouse. I'm built to avoid passwords and private windows and to black out mail, chat, bank and card details, you can pause me anytime, and if you stop, I delete what you've sent. The Training Terms linked here have the details. To help, say \u{201c}I agree\u{201d}. If you'd rather not, that's fine too.";
pub const HINT: &str = "To help train me, say \u{201c}I agree\u{201d}. If you'd rather not, that's fine too.";
pub const NOT_HERE: &str = "Sorry, training isn't open where you live yet.";

/// Words for comparing answers: lower case, no punctuation, fillers and a leading "Pano" left
/// out. The agreement service does the same.
fn answer_words(heard: &str) -> String {
    let lower = heard.to_lowercase().replace(['\u{2019}', '\u{2018}'], "'");
    let words: Vec<&str> = lower.split(|c: char| !(c.is_alphanumeric() || c == '\'')).filter(|w| !w.is_empty()).collect();
    let mut start = 0;
    while start < words.len() && matches!(words[start], "hey" | "pano" | "panno" | "panoram" | "panorama" | "um" | "uh" | "erm" | "er" | "hmm") {
        start += 1;
    }
    words[start..].iter().filter(|w| !matches!(**w, "um" | "uh" | "erm")).copied().collect::<Vec<_>>().join(" ")
}

/// Only the words the question asks for count as agreeing.
const AGREE: &[&str] = &["i agree", "yes i agree"];

/// How an answer to the question went.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Answer {
    Yes,
    No,
    Unclear,
}

pub fn answer(heard: &str) -> Answer {
    let w = answer_words(heard);
    if AGREE.contains(&w.as_str()) {
        return Answer::Yes;
    }
    let first = w.split(' ').next().unwrap_or("");
    let no = matches!(first, "no" | "nope" | "nah" | "pass")
        || w.contains("don't agree")
        || w.contains("do not agree")
        || w.contains("disagree")
        || w.starts_with("not now")
        || w.starts_with("not right now")
        || w.starts_with("maybe later")
        || w.starts_with("i'd rather not")
        || w.starts_with("no thanks")
        || w == "skip"
        || w == "cancel"
        || w == "never mind";
    if no {
        Answer::No
    } else {
        Answer::Unclear
    }
}

/// The same check Projord makes on the answer.
pub fn is_clear_agreement(transcript: &str) -> bool {
    AGREE.contains(&answer_words(transcript).as_str())
}

/// Countries training isn't open in (EU, EEA, UK, Switzerland), by ISO code.
const NOT_OPEN: &[&str] = &[
    "AT", "BE", "BG", "HR", "CY", "CZ", "DK", "EE", "FI", "FR", "DE", "GR", "HU", "IE", "IT", "LV", "LT", "LU", "MT",
    "NL", "PL", "PT", "RO", "SK", "SI", "ES", "SE", "IS", "LI", "NO", "GB", "UK", "CH", "GG", "JE", "IM", "GI",
];

/// The country this computer is set to, as a two-letter code, if it can be told.
pub fn region() -> Option<String> {
    static REGION: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    REGION.get_or_init(read_region).clone()
}

fn read_region() -> Option<String> {
    #[cfg(windows)]
    {
        // Settings > Time & language > Region > Country or region.
        let out = std::process::Command::new("reg")
            .args(["query", r"HKCU\Control Panel\International\Geo", "/v", "Name"])
            .creation_flags_hidden()
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        let code = text.lines().find(|l| l.contains("Name"))?.split_whitespace().last()?.to_uppercase();
        return (code.len() == 2).then_some(code);
    }
    #[cfg(not(windows))]
    {
        let country = |locale: &str| locale.split('.').next()?.split(['_', '-']).nth(1).map(str::to_uppercase).filter(|c| c.len() == 2);
        let from_env = std::env::var("LC_ALL").or_else(|_| std::env::var("LANG")).ok().and_then(|l| country(&l));
        // Programs opened from the Finder have no LANG: System Settings' region is AppleLocale.
        #[cfg(target_os = "macos")]
        if from_env.is_none() {
            let out = std::process::Command::new("defaults").args(["read", "-g", "AppleLocale"]).output().ok()?;
            let locale = String::from_utf8_lossy(&out.stdout).trim().to_string();
            // "en_US@rg=gbzzzz": the region was set apart from the language.
            if let Some(rg) = locale.split("@rg=").nth(1).and_then(|r| r.get(..2)) {
                return Some(rg.to_uppercase());
            }
            return country(&locale);
        }
        from_env
    }
}

/// Whether training may be offered here. A computer set to the EU, the EEA, the UK or Switzerland
/// isn't asked; the Training Terms say the same.
pub fn open_here() -> bool {
    region().is_none_or(|c| !NOT_OPEN.contains(&c.as_str()))
}

/// Hides the console window a command would flash on Windows.
trait Hidden {
    fn creation_flags_hidden(&mut self) -> &mut Self;
}
impl Hidden for std::process::Command {
    #[cfg(windows)]
    fn creation_flags_hidden(&mut self) -> &mut Self {
        use std::os::windows::process::CommandExt;
        self.creation_flags(0x0800_0000)
    }
    #[cfg(not(windows))]
    fn creation_flags_hidden(&mut self) -> &mut Self {
        self
    }
}

/// The record of the answer, for Projord to check, with the notice it answered: to joining, or
/// a member's answer to the changed terms.
pub fn record(install_id: &str, said: &str, audio: &[f32], notice: Notice) -> crate::agreement::Record {
    let mut rec = crate::agreement::Record::new(install_id, said.trim(), audio);
    rec.kind = crate::agreement::TRAINING.to_string();
    rec.terms_version = tester::TERMS_VERSION;
    rec.notice_version = NOTICE_VERSION;
    rec.notice_text = notice.text().to_string();
    rec.notice_sha256 = fingerprint(&rec.notice_text);
    // Sealed again as it now is (agreement::Record::new sealed the terms version of it).
    rec.seal();
    rec
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The whole joining path against the live services, without touching this computer's
    /// Training Program state: PANORAM_TEST_WAV is a 16 kHz mono WAV of "I agree". Sends a
    /// record (left in the bucket under training/<random id>/, to delete afterwards), joins with
    /// the receipt, checks a changed receipt is refused, then leaves (deleting the test member).
    #[test]
    #[ignore]
    fn live_join_round_trip() {
        let wav = std::fs::read(std::env::var("PANORAM_TEST_WAV").unwrap()).unwrap();
        let pcm: Vec<f32> = wav[44..].chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect();
        let id = uuid::Uuid::new_v4().to_string();
        let said = "I agree.";
        let rec = record(&id, said, &pcm, Notice::Offer);
        let out = crate::agreement::submit(&rec);
        println!("install {id}: {out:?}");
        let crate::agreement::Outcome::Confirmed(receipt) = out else { panic!("not confirmed") };
        assert!(receipt.valid_for_training(&id) && !receipt.valid_for(&id));

        let agent: ureq::Agent = crate::net::builder().http_status_as_error(false).build().into();
        let join = |agreement: &serde_json::Value| {
            let mut res = agent
                .post("https://panoram-tester.jmiller-08c.workers.dev/v1/join")
                .send_json(serde_json::json!({
                    "terms": tester::TERMS_VERSION,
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
        let (status, _) = join(&serde_json::to_value(&receipt).unwrap());
        println!("same receipt again: {status}");
        assert_eq!(status, 409, "a receipt joins once");
        let res = agent
            .delete("https://panoram-tester.jmiller-08c.workers.dev/v1/me")
            .header("Authorization", format!("Bearer {token}"))
            .call()
            .unwrap();
        println!("left: {}", res.status());
        assert!(res.status().is_success());
    }

    /// The owner's words, Dec 23, 2026: asking to join in a wish or a question is asking to join.
    /// Said with no program named, it's left to the main model, which has the conversation.
    #[test]
    fn hears_asking_to_join() {
        for said in [
            "Can I join the training program?",
            "I want to join the training program.",
            "I would like to join the training program.",
            "I'd like to join the Training Program",
            "Could I sign up for the training program?",
            "Let me join the training program.",
        ] {
            assert_eq!(ask(said), Some(Ask::Join), "{said}");
        }
        for said in ["can i join", "I want to join.", "Yes, I would.", "I would like to.", "I want to join the meeting.", "Can I start Chrome?"] {
            assert_eq!(ask(said), None, "{said}");
        }
    }

    /// Someone who asked to join hears it said, not asked; the facts, 18+, the link and the
    /// legal "I agree" are the same, and the agreement service knows every wording.
    #[test]
    fn the_joining_notice_says_what_the_question_does() {
        let j = Notice::Joining.for_app(Some("Visual Studio Code"));
        assert!(j.contains("recording how you use Visual Studio Code and your other apps") && !j.contains('?'), "{j}");
        assert!(Notice::Joining.for_app(None).contains("recording how you use your apps."));
        for must in ["record", "18 or older", "Training Terms", "recording of your answer", "\u{201c}I agree\u{201d}"] {
            assert!(QUESTION.contains(must) && JOINING.contains(must), "{must}");
        }
        for must in ["Training Terms have changed", "recording of your answer", "\u{201c}I agree\u{201d}", "delete everything you've sent"] {
            assert!(RENEW.contains(must), "{must}");
        }
        assert!(!JOINING.contains('\u{2014}') && !JOINING.contains('\u{2013}'), "no dashes");
        let vars = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/cloud/agreement/wrangler.jsonc")).unwrap();
        for n in [Notice::Offer, Notice::Joining, Notice::Renew] {
            let f = fingerprint(n.text());
            assert!(vars.contains(&f), "add {f} ({n:?}) to TRAINING_NOTICES in cloud/agreement/wrangler.jsonc");
            let rec = record("00000000-0000-4000-8000-000000000001", "I agree.", &[0.0; 16], n);
            assert_eq!((rec.notice_text.as_str(), rec.notice_sha256.as_str()), (n.text(), f.as_str()));
        }
    }

    #[test]
    fn not_now_is_only_later() {
        assert!(is_later("Not now."));
        assert!(is_later("Maybe later"));
        assert!(!is_later("No."));
        assert!(!is_later("I don't agree"));
        assert_eq!(answer("Not now"), Answer::No);
        assert_ne!(renew_fingerprint(), notice_fingerprint());
    }

    #[test]
    fn hears_the_training_asks() {
        assert_eq!(ask("How's the Training Program?"), Some(Ask::Status));
        assert_eq!(ask("Training."), Some(Ask::Status));
        assert_eq!(ask("Leave the Training Program."), Some(Ask::Leave));
        assert_eq!(ask("Stop training."), Some(Ask::Leave));
        assert_eq!(ask("Stop learning from me."), Some(Ask::Leave));
        assert_eq!(ask("Join the Training Program"), Some(Ask::Join));
        assert_eq!(ask("I want to help train you."), Some(Ask::Join));
        assert_eq!(ask("Don't record Discord."), Some(Ask::Block("discord".into())));
        assert_eq!(ask("Record Discord again"), Some(Ask::Unblock("discord".into())));
        assert_eq!(ask("Delete the last recording."), Some(Ask::DeleteLast));
        assert_eq!(ask("Record me playing Minecraft"), None);
        assert_eq!(ask("Leave the meeting"), None);
        assert_eq!(ask("Block John on WhatsApp"), None);
        assert!(confirms_leave("Yes."));
        assert!(!confirms_leave("No, keep going."));
        assert_eq!(answer("I agree."), Answer::Yes);
        assert_eq!(answer("Pano, yes, I agree."), Answer::Yes);
        assert_eq!(answer("Sure."), Answer::Unclear);
        assert_eq!(answer("I accept."), Answer::Unclear);
        assert_eq!(answer("No."), Answer::No);
        assert_eq!(answer("Nah, not now."), Answer::No);
        assert_eq!(answer("I don't agree."), Answer::No);
        assert!(is_clear_agreement("I agree."));
        assert!(!is_clear_agreement("I agree to nothing"));
        let q = question(Some("Terraria"));
        assert!(q.contains("how you use Terraria and your other apps?") && q.contains("Training Terms"));
        assert!(question(None).contains("how you use your apps?"));
        // Only the legal "I agree" is quoted, and no other answer is scripted.
        for line in [QUESTION, JOINING, RENEW, RENEW_HINT, RENEW_FIRST] {
            assert_eq!(line.matches('\u{201c}').count(), line.matches("\u{201c}I agree\u{201d}").count(), "{line}");
            assert!(!line.contains("say no"), "{line}");
        }
        println!("training notice fingerprint: {}", notice_fingerprint());
        println!("renewal notice fingerprint: {}", renew_fingerprint());
        println!("region: {:?}, open here: {}", region(), open_here());
    }
}
