//! Agreeing to the terms by voice (plan part M).
//!
//! Panoram shows the notice in the bar and reads it out, then waits for a clear "I agree". The
//! answer's audio, its transcript and the versions shown are sent to Projord at once. Projord
//! transcribes the clip itself, checks it, keeps the record and sends back a receipt it signs.
//! Only a receipt that checks out with Projord's public key (below) counts as accepted.
//!
//! Until then Panoram does nothing else: [`require`] is checked by the voice loop, every request
//! to an AI service, every mouse and keyboard action, the task runner and Claude Code, so no one
//! path can give the service before the terms are agreed.
//!
//! The audio is never used to identify the speaker (no voice matching: that would make a
//! voiceprint, which biometric privacy laws treat strictly).

use crate::config::{self, app_dir};
use crate::ui_state::Links;
use anyhow::{anyhow, bail, Result};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Projord's agreement service.
#[cfg(not(feature = "local-servers"))]
pub const SERVICE: &str = "https://panoram-agreement.jmiller-08c.workers.dev";
#[cfg(feature = "local-servers")]
pub const SERVICE: &str = crate::local_servers::AGREEMENT_URL;

/// Raised whenever [`notice`]'s words change, so the record says which words were shown.
pub const NOTICE_VERSION: u32 = 4;

/// The "Updated" date on the terms and privacy pages for [`config::TERMS_VERSION`]. Keep in step
/// with the pages.
pub const TERMS_DATE: &str = "December 19, 2026";

/// Projord's public key for receipts (Ed25519). The private half is a secret of the agreement
/// service only.
#[cfg(not(feature = "local-servers"))]
const RECEIPT_KEY: &str = "NSsL6SPxyCwkUMBT1kejihaYdAoRSTgkTgHzXsYaiwE=";
#[cfg(feature = "local-servers")]
const RECEIPT_KEY: &str = crate::local_servers::RECEIPT_KEY;

/// The only clickable words in the bar.
pub const LINKS: Links = &[("Terms of Use", config::TERMS_URL), ("Privacy Policy", config::PRIVACY_URL)];

/// Whether the terms are agreed and confirmed. Set at start from config and when a receipt
/// arrives.
static ACCEPTED: AtomicBool = AtomicBool::new(false);

pub fn set_accepted(on: bool) {
    ACCEPTED.store(on, Ordering::SeqCst);
}

pub fn accepted() -> bool {
    ACCEPTED.load(Ordering::SeqCst)
}

/// The safeguard: an error unless the terms are agreed and confirmed. Every path that gives the
/// service (AI requests, mouse and keyboard, tasks, Claude Code) calls this first.
pub fn require() -> Result<()> {
    if accepted() {
        Ok(())
    } else {
        bail!("the terms haven't been agreed to yet")
    }
}

/// Pano's hello, shown and said just before the notice.
pub const GREETING: &str = "Hi, I'm Pano. I'll help you get things done on your computer, just by asking.";

/// The notice, one short line at a time: each is shown while Pano says it, so the bar never
/// fills with text. The last, the question, stays up until answered. All of them together are
/// the notice that's recorded (see [`notice`]).
pub fn steps() -> Vec<String> {
    vec![
        GREETING.to_string(),
        format!("Before we get started, please agree to Panoram's Terms of Use and read its Privacy Policy, both updated {TERMS_DATE}."),
        "What you say becomes text on this computer. That text and pictures of your screen go to the AI service you pick.".to_string(),
        "Panoram moves your mouse and types for you, and it can make mistakes. You're responsible for what it does while it's on.".to_string(),
        "Panoram also has a Training Program, which records your screen, keys and mouse to help train Panoram's own AI. You're only in it if you ask to join.".to_string(),
        "Panoram comes as is, with no warranty, and Projord's liability is limited as the terms say.".to_string(),
        question(),
    ]
}

/// The notice without Pano's hello: what "read it again" repeats.
pub fn terms_steps() -> Vec<String> {
    steps().into_iter().filter(|s| s != GREETING).collect()
}

/// The last step, left up while waiting: the recording warning comes before the question.
/// What the speech model is told to expect while Pano waits for the answer (whisper::hint).
pub const HEAR: &str = "I agree. I don't agree. Can you repeat that?";

pub fn question() -> String {
    "If you agree, your answer is recorded and sent to Projord as proof. Do you agree to the Terms of Use, and have you read the Privacy Policy? Say \u{201c}I agree\u{201d}, or \u{201c}I don't agree\u{201d} to close Panoram.".to_string()
}

/// Everything shown and said before asking, in order: what the record's fingerprint covers.
pub fn notice() -> String {
    steps().join("\n")
}

/// The notice's fingerprint, sent with the record so Projord can match it to its stored copy.
pub fn notice_fingerprint() -> String {
    hex(&Sha256::digest(notice().as_bytes()))
}

/// Said to a question about the terms before agreeing: no AI is connected yet to answer it.
pub const ABOUT_TERMS: &str = "Good question. The Terms of Use and Privacy Policy are linked right here, and they explain it in full. When you're ready, say \u{201c}I agree\u{201d}. If you don't agree, I'll close Panoram.";

/// What's said when the answer wasn't a clear "I agree".
/// Short, and ending on what to say, so the answer comes after Pano stops talking: words said
/// over Pano's voice that match its own are taken for its echo.
pub const UNCLEAR: &str = "Nothing is accepted yet. I can read the terms again, or close Panoram if you don't agree. If you do, say \u{201c}I agree\u{201d}.";

fn normalize(heard: &str) -> String {
    let lower = heard.to_lowercase().replace(['\u{2019}', '\u{2018}'], "'");
    let words: Vec<String> = lower
        .split(|c: char| !(c.is_alphanumeric() || c == '\''))
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect();
    // Calling Pano first, and fillers, don't change the answer.
    let mut start = 0;
    while start < words.len() && matches!(words[start].as_str(), "hey" | "pano" | "panno" | "panoram" | "panorama" | "um" | "uh" | "erm" | "er" | "hmm") {
        start += 1;
    }
    words[start..].iter().filter(|w| !matches!(w.as_str(), "um" | "uh" | "erm")).cloned().collect::<Vec<_>>().join(" ")
}

/// Whether what was heard is a clear agreement. Strict on purpose: only these phrases count, not
/// "yes", "yeah", "sure" or "OK", which are the kind of vague answers that get challenged.
pub fn is_clear_agreement(heard: &str) -> bool {
    const PHRASES: &[&str] = &[
        "i agree",
        "yes i agree",
        "i agree to the terms",
        "i agree to them",
        "i agree to both",
        "i agree to the terms of use and privacy policy",
        "i agree to the terms of use and the privacy policy",
        "i accept",
        "yes i accept",
        "i accept the terms",
        "i accept them",
    ];
    PHRASES.contains(&normalize(heard).as_str())
}

/// Whether what was heard is a clear no. As strict as [`is_clear_agreement`]: a no closes
/// Panoram, with nothing more said.
pub fn is_clear_decline(heard: &str) -> bool {
    const PHRASES: &[&str] = &[
        "i don't agree", "i do not agree", "no i don't agree", "no i do not agree", "i disagree", "no i disagree",
        "no", "no i don't", "nope", "no thanks", "no thank you", "i decline", "i don't accept", "i do not accept",
        "no i don't accept", "i refuse", "i don't agree to the terms", "i don't agree to them", "i'd rather not",
        "no i'd rather not", "i don't want to", "no i don't want to", "no i don't want to agree",
    ];
    PHRASES.contains(&normalize(heard).as_str())
}

/// Anything asking to hear the terms again: "read it again", "what was that?", "huh?", "sorry,
/// I missed that". Broad on purpose: at worst the terms are read once more. Not a yes or a no.
pub fn wants_notice_again(heard: &str) -> bool {
    if is_clear_agreement(heard) || is_clear_decline(heard) {
        return false;
    }
    let n = normalize(heard);
    const WORDS: &[&str] = &[
        "again", "repeat", "reread", "pardon", "huh", "what", "sorry", "read", "hear", "heard", "catch",
        "caught", "missed", "miss", "terms", "slower", "louder", "excuse",
    ];
    const PHRASES: &[&str] = &["come again", "say that", "say it", "one more time", "start over", "from the start", "go over"];
    n.split(' ').any(|w| WORDS.contains(&w)) || PHRASES.iter().any(|p| n.contains(p))
}

/// [`Record::kind`] for joining the Training Program.
pub const TRAINING: &str = "training";

/// What's sent to Projord.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Record {
    /// Empty for Panoram's terms; "training" for joining the Training Program (its own terms,
    /// age and country answers).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub kind: String,
    pub record_id: String,
    pub install_id: String,
    /// The Projord account's ID, if signed in (not its email).
    pub account_id: Option<String>,
    pub app_version: String,
    pub os: String,
    pub arch: String,
    pub language: String,
    pub terms_version: u32,
    pub notice_version: u32,
    pub notice_sha256: String,
    /// The notice's words. Projord keeps one copy per fingerprint, not one per person.
    pub notice_text: String,
    /// Panoram's transcript of the answer.
    pub transcript: String,
    /// When it was said, by this computer's clock (Unix milliseconds).
    pub said_at_ms: u64,
    pub audio_sha256: String,
    /// The answer's audio: 16 kHz mono 16-bit WAV, base64.
    pub audio_wav: String,
}

impl Record {
    /// A record of `transcript`, said in `pcm16k` (16 kHz samples).
    pub fn new(install_id: &str, transcript: &str, pcm16k: &[f32]) -> Record {
        let wav = wav_16k(pcm16k);
        Record {
            kind: String::new(),
            record_id: uuid::Uuid::new_v4().to_string(),
            install_id: install_id.to_string(),
            account_id: crate::account::signed_in().map(|u| u.id),
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            language: "en".to_string(),
            terms_version: config::TERMS_VERSION,
            notice_version: NOTICE_VERSION,
            notice_sha256: notice_fingerprint(),
            notice_text: notice(),
            transcript: transcript.trim().to_string(),
            said_at_ms: now_ms(),
            audio_sha256: hex(&Sha256::digest(&wav)),
            audio_wav: base64::engine::general_purpose::STANDARD.encode(&wav),
        }
    }
}

/// Projord's signed answer.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Receipt {
    /// As in [`Record::kind`].
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub kind: String,
    pub record_id: String,
    pub install_id: String,
    pub terms_version: u32,
    pub notice_version: u32,
    pub audio_sha256: String,
    pub confirmed_at_ms: u64,
    /// Ed25519 over [`Receipt::signed_text`], base64.
    pub signature: String,
}

impl Receipt {
    /// What Projord signs.
    /// What Projord signs. Each kind has its own label, so one can't pass for the other.
    pub fn signed_text(&self) -> String {
        let label = if self.kind == TRAINING { "panoram-training-v1" } else { "panoram-agreement-v1" };
        format!(
            "{label}|{}|{}|{}|{}|{}|{}",
            self.record_id, self.install_id, self.terms_version, self.notice_version, self.audio_sha256, self.confirmed_at_ms
        )
    }

    /// Whether Projord signed it, for this installation and the current terms.
    pub fn valid_for(&self, install_id: &str) -> bool {
        self.kind.is_empty()
            && self.install_id == install_id
            && self.terms_version >= config::TERMS_VERSION
            && verify(&self.signed_text(), &self.signature, RECEIPT_KEY)
    }

    /// Whether Projord signed it as joining the Training Program under its current terms.
    pub fn valid_for_training(&self, install_id: &str) -> bool {
        self.kind == TRAINING
            && self.install_id == install_id
            && self.terms_version >= crate::tester::TERMS_VERSION
            && verify(&self.signed_text(), &self.signature, RECEIPT_KEY)
    }

    fn valid_as(&self, rec: &Record) -> bool {
        self.kind == rec.kind
            && if rec.kind == TRAINING { self.valid_for_training(&rec.install_id) } else { self.valid_for(&rec.install_id) }
    }
}

fn verify(text: &str, signature_b64: &str, key_b64: &str) -> bool {
    let b64 = base64::engine::general_purpose::STANDARD;
    let (Ok(sig), Ok(key)) = (b64.decode(signature_b64), b64.decode(key_b64)) else { return false };
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key).verify(text.as_bytes(), &sig).is_ok()
}

/// How sending went.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    Confirmed(Receipt),
    /// No internet on this computer: nothing answers.
    Offline,
    /// The internet works but Projord's service doesn't answer.
    ProjordDown,
    /// Projord heard no agreement in the clip, or the record didn't check out.
    Rejected,
    /// Kept, but the terms have changed since this copy of Panoram was made.
    Outdated,
    /// Projord's service doesn't know this copy's terms or notice yet (it's older than the app):
    /// nothing the person did, and nothing to ask them again now. Tried again later.
    NotReady,
}

/// Sends the record and checks the receipt.
pub fn submit(rec: &Record) -> Outcome {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .http_status_as_error(false)
        .build()
        .into();
    let res = match agent.post(&format!("{SERVICE}/v1/agreement")).header("User-Agent", "Panoram").send_json(rec) {
        Ok(r) => r,
        Err(_) => return if internet_works() { Outcome::ProjordDown } else { Outcome::Offline },
    };
    let status = res.status().as_u16();
    let body: serde_json::Value = res.into_body().read_json().unwrap_or_default();
    // Where the service saw this request from, for where the voice print is offered.
    crate::voiceprint::note_place(&body);
    match status {
        200 => match serde_json::from_value::<Receipt>(body["receipt"].clone()) {
            Ok(r) if r.record_id == rec.record_id && r.audio_sha256 == rec.audio_sha256 && r.valid_as(rec) => Outcome::Confirmed(r),
            _ => Outcome::Rejected,
        },
        409 if body["error"] == "outdated" => Outcome::Outdated,
        422 if server_behind(body["error"].as_str().unwrap_or_default()) => Outcome::NotReady,
        400 | 403 | 409 | 422 => Outcome::Rejected,
        _ => Outcome::ProjordDown,
    }
}

/// The service's answers (cloud/agreement) that mean it hasn't been given this copy's terms
/// version or notice yet: Projord's side is behind, not the person's answer.
fn server_behind(error: &str) -> bool {
    matches!(error, "unknown terms version" | "not a notice Panoram shows")
}

/// Whether anything on the internet answers, to tell "your internet is down" from "Projord's
/// servers are down". Asks Cloudflare (which already runs Projord's services) for its tiny public
/// page; sends nothing about you.
pub(crate) fn internet_works() -> bool {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(6)))
        .http_status_as_error(false)
        .build()
        .into();
    agent.head("https://one.one.one.one/").call().is_ok()
}

// --- Kept until Projord confirms ----------------------------------------------------------------

fn pending_path() -> std::path::PathBuf {
    app_dir().join("agreement-pending.json")
}

/// Keeps the record on this computer until Projord confirms it, so a lost connection or a
/// restart doesn't lose a real agreement.
pub fn save_pending(rec: &Record) -> Result<()> {
    let dir = app_dir();
    std::fs::create_dir_all(&dir)?;
    std::fs::write(pending_path(), serde_json::to_vec(rec)?)?;
    Ok(())
}

pub fn load_pending() -> Option<Record> {
    let rec: Record = serde_json::from_slice(&std::fs::read(pending_path()).ok()?).ok()?;
    // A record for older terms is no use: they'll be asked again.
    (rec.terms_version >= config::TERMS_VERSION && rec.notice_version == NOTICE_VERSION).then_some(rec)
}

pub fn clear_pending() {
    let _ = std::fs::remove_file(pending_path());
}

// --- Helpers ------------------------------------------------------------------------------------

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// 16 kHz mono samples as a 16-bit WAV file.
pub fn wav_16k(pcm: &[f32]) -> Vec<u8> {
    let data_len = (pcm.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&16_000u32.to_le_bytes());
    out.extend_from_slice(&32_000u32.to_le_bytes()); // bytes per second
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in pcm {
        out.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    out
}

/// Retries for an unconfirmed record: quickly at first, then less often.
pub fn retry_delay(attempt: u32) -> Duration {
    Duration::from_secs([3, 5, 10, 20, 30, 60][attempt.min(5) as usize])
}

/// At start: checks the stored receipt's signature (resetting the acceptance if it doesn't hold),
/// then sets [`accepted`]. Returns whether the terms are agreed.
pub fn check_at_start(cfg: &mut config::Config) -> bool {
    if config::TERMS_VERSION > config::LAST_CLICKED_TERMS && cfg.accepted_terms >= config::TERMS_VERSION && load_receipt(cfg).is_none() {
        cfg.accepted_terms = 0;
        cfg.terms_receipt.clear();
        cfg.save();
    }
    let ok = cfg.terms_accepted();
    set_accepted(ok);
    ok
}

/// A receipt just confirmed, for the window to store in config.json.
static DELIVERED: std::sync::Mutex<Option<Receipt>> = std::sync::Mutex::new(None);

/// Projord confirmed: from now on Panoram may give the service.
pub fn deliver(r: Receipt) {
    if let Ok(mut d) = DELIVERED.lock() {
        *d = Some(r);
    }
    set_accepted(true);
}

/// The receipt confirmed since the last call, once.
pub fn take_delivered() -> Option<Receipt> {
    DELIVERED.lock().ok().and_then(|mut d| d.take())
}

/// The receipt stored in config, checked again at every start.
pub fn load_receipt(cfg: &config::Config) -> Option<Receipt> {
    let r: Receipt = serde_json::from_str(&cfg.terms_receipt).ok()?;
    r.valid_for(agreed_id(cfg)).then_some(r)
}

/// The install id the agreement was given under (the current one for older receipts).
fn agreed_id(cfg: &config::Config) -> &str {
    if cfg.agreed_install_id.is_empty() {
        &cfg.install_id
    } else {
        &cfg.agreed_install_id
    }
}

pub fn store_receipt(cfg: &mut config::Config, r: &Receipt) -> Result<()> {
    if !r.valid_for(&r.install_id) || (r.install_id != cfg.install_id && r.install_id != cfg.agreed_install_id) {
        return Err(anyhow!("receipt doesn't check out"));
    }
    cfg.agreed_install_id = r.install_id.clone();
    cfg.terms_receipt = serde_json::to_string(r)?;
    cfg.accepted_terms = r.terms_version;
    Ok(())
}

/// What Pano says when the agreement can't be confirmed yet, by why.
pub fn waiting_line(o: &Outcome) -> &'static str {
    match o {
        Outcome::Offline => "I heard you agree, but this computer isn't connected to the internet, so Projord can't confirm it yet. Panoram can't be used until it does. I'll send it as soon as you're back online.",
        Outcome::ProjordDown | Outcome::NotReady => "I heard you agree, but Projord's servers aren't answering, so it can't be confirmed yet. Panoram can't be used until it is. I'll keep trying.",
        Outcome::Rejected => "I couldn't confirm your agreement, so it isn't accepted yet. To try again, say \u{201c}I agree\u{201d}. If you don't agree, I'll close Panoram.",
        Outcome::Outdated => "The terms have changed since this copy of Panoram was made. Update Panoram, then I'll show you the new ones.",
        Outcome::Confirmed(_) => "",
    }
}

/// After agreeing, with an AI service connected: Pano is ready. With the Projord account's first
/// name once accounts have one.
pub fn ready_line(name: Option<&str>) -> String {
    match name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) => format!("Thanks, {n}! So, what should we start with?"),
        None => "Thanks! So, what should we start with?".to_string(),
    }
}

/// What's said once Projord confirms (green).
pub fn confirmed_line() -> String {
    format!("Confirmed. You agreed to the Terms of Use of {TERMS_DATE}.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_clear_agreement_counts() {
        for yes in ["I agree.", "I agree", "Yes, I agree.", "I accept.", "Pano, I agree.", "Um, I agree.", "I agree to the terms.", "I AGREE!"] {
            assert!(is_clear_agreement(yes), "{yes:?} should count");
        }
        for no in [
            "Yes.", "Yeah.", "Sure.", "OK.", "Fine.", "I don't agree.", "I disagree.", "I agree, but not yet.",
            "I do not accept.", "Agree.", "I guess I agree.", "I agree to nothing.", "", "Open Chrome.",
        ] {
            assert!(!is_clear_agreement(no), "{no:?} shouldn't count");
        }
    }

    #[test]
    fn asking_again() {
        for again in [
            "Read it again.", "Pano, what are the terms?", "What was that again?", "What was that?", "Read it.",
            "Can you say that again, please?", "Huh?", "What?", "Sorry, I missed that.", "I didn't catch that.",
            "Could you repeat it?", "Pardon?", "Come again?", "Excuse me?", "One more time.", "I couldn't hear you.",
        ] {
            assert!(wants_notice_again(again), "{again:?} should repeat the terms");
        }
        for not in ["I agree.", "I don't agree.", "Open Chrome.", "Okay.", ""] {
            assert!(!wants_notice_again(not), "{not:?} shouldn't repeat the terms");
        }
    }

    #[test]
    fn only_a_clear_no_declines() {
        for no in ["I don't agree.", "I disagree.", "No.", "No, I don't agree.", "Nope.", "No thanks.", "I do not accept.", "Pano, I don't agree.", "I'd rather not.", "No, I don't want to."] {
            assert!(is_clear_decline(no), "{no:?} should decline");
        }
        for not in ["I agree.", "Know.", "No, wait.", "Not yet.", "What?", "", "I don't know."] {
            assert!(!is_clear_decline(not), "{not:?} shouldn't decline");
        }
    }

    #[test]
    fn repeating_skips_the_hello_and_ends_on_both_choices() {
        let again = terms_steps();
        assert!(!again.contains(&GREETING.to_string()));
        assert_eq!(again.last(), Some(&question()));
        assert!(question().contains("I agree") && question().contains("I don't agree"));
        assert!(UNCLEAR.contains("I agree") && UNCLEAR.contains("don't agree"));
        assert!(UNCLEAR.ends_with("say \u{201c}I agree\u{201d}."));
    }

    #[test]
    fn the_notice_names_what_matters() {
        let n = notice();
        for must in ["Terms of Use", "Privacy Policy", TERMS_DATE, "no warranty", "liability", "recorded and sent to Projord", "I agree", "I don't agree"] {
            assert!(n.contains(must), "notice is missing {must:?}");
        }
        assert_eq!(notice_fingerprint().len(), 64);
        // For the agreement service's NOTICES list: cargo test the_notice -- --nocapture
        println!("notice fingerprint: {}", notice_fingerprint());
    }

    /// A receipt signed by the agreement service with the real key passes; set
    /// PANORAM_TEST_RECEIPT to its JSON to run it.
    #[test]
    fn a_receipt_from_the_service_checks_out() {
        let Ok(text) = std::env::var("PANORAM_TEST_RECEIPT") else { return };
        let r: Receipt = serde_json::from_str(&text).unwrap();
        assert!(r.valid_for(&r.install_id.clone()), "Projord's key should accept its own receipt");
    }

    /// Sends a real record to Projord's service: PANORAM_TEST_WAV is a 16 kHz mono 16-bit WAV,
    /// PANORAM_TEST_SAID what it says, PANORAM_TEST_EXPECT "confirmed" or "rejected". Leaves a test
    /// record in the bucket (agreements/<random id>/), to delete afterwards.
    #[test]
    #[ignore]
    fn live_round_trip() {
        let wav = std::fs::read(std::env::var("PANORAM_TEST_WAV").unwrap()).unwrap();
        let pcm: Vec<f32> = wav[44..].chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect();
        let id = uuid::Uuid::new_v4().to_string();
        let rec = Record::new(&id, &std::env::var("PANORAM_TEST_SAID").unwrap(), &pcm);
        let out = submit(&rec);
        println!("install {id}: {out:?}");
        match std::env::var("PANORAM_TEST_EXPECT").unwrap().as_str() {
            "confirmed" => assert!(matches!(out, Outcome::Confirmed(_))),
            _ => assert_eq!(out, Outcome::Rejected),
        }
    }

    #[test]
    fn wav_has_a_proper_header() {
        let w = wav_16k(&[0.0, 0.5, -0.5, 1.0]);
        assert_eq!(&w[0..4], b"RIFF");
        assert_eq!(&w[8..12], b"WAVE");
        assert_eq!(w.len(), 44 + 8);
    }

    #[test]
    fn receipts_must_be_signed_by_projord() {
        use ring::signature::{Ed25519KeyPair, KeyPair};
        let rng = ring::rand::SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let b64 = base64::engine::general_purpose::STANDARD;
        let key = b64.encode(pair.public_key().as_ref());
        let mut r = Receipt {
            kind: String::new(),
            record_id: "r".into(),
            install_id: "i".into(),
            terms_version: config::TERMS_VERSION,
            notice_version: NOTICE_VERSION,
            audio_sha256: "a".into(),
            confirmed_at_ms: 1,
            signature: String::new(),
        };
        r.signature = b64.encode(pair.sign(r.signed_text().as_bytes()).as_ref());
        assert!(verify(&r.signed_text(), &r.signature, &key));
        // Changed after signing: no longer valid.
        r.install_id = "someone else".into();
        assert!(!verify(&r.signed_text(), &r.signature, &key));
        // Not Projord's key: the real check refuses a receipt signed by anyone else.
        r.install_id = "i".into();
        assert!(!r.valid_for("i"));
        // A receipt for the terms can't pass as one for joining the Training Program: each kind
        // is signed under its own label.
        r.signature = b64.encode(pair.sign(r.signed_text().as_bytes()).as_ref());
        r.kind = TRAINING.into();
        assert!(!verify(&r.signed_text(), &r.signature, &key));
    }
}
