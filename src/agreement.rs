//! Agreeing to the terms by voice (plan part M).
//!
//! Panoram shows the notice in the bar and reads it out, then waits for a clear "I agree". The
//! answer's audio, its transcript and the versions shown make a record, which Projord checks:
//! it transcribes the clip itself, keeps the record and sends back a receipt it signs. Only a
//! receipt that checks out with Projord's public key (below) counts as confirmed.
//!
//! Three states:
//! - **Not agreed**: Panoram does nothing else. [`require`] is checked by the voice loop, every
//!   request to an AI service, every mouse and keyboard action and the task runner,
//!   so no one path can give the service before the terms are agreed.
//! - **Agreed here, not yet confirmed**: the record is kept on this computer, sealed (sign.rs)
//!   and with its recording locked to Projord's key (lock.rs), in `agreement-pending.json`.
//!   Panoram can be used, so setup works offline with a model on this computer. The record is
//!   sent in the background whenever there's internet, and nothing else goes to Projord until
//!   it's confirmed (gate.rs). If Projord rejects it, or the terms changed, Panoram asks again.
//! - **Confirmed**: Projord's receipt is kept in config.json.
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
pub const NOTICE_VERSION: u32 = 8;

/// The "Updated" date on the terms and privacy pages for [`config::TERMS_VERSION`]. Keep in step
/// with the pages.
pub const TERMS_DATE: &str = "December 24, 2026";

/// Projord's public keys for receipts (Ed25519), by key id: each receipt names the key that
/// signed it ([`Receipt::key_id`]). The private half of each is a secret of the agreement service
/// only (RECEIPT_KEY, with RECEIPT_KEY_ID). To rotate, add the new key here in a release before
/// the service switches to it, and keep the old one so receipts already kept stay valid; remove a
/// key only if it leaked (docs/keys.md). The tester service has the same list.
const RECEIPT_KEYS: &[(&str, &str)] = &[("r1", "NSsL6SPxyCwkUMBT1kejihaYdAoRSTgkTgHzXsYaiwE="), ("r2", "SZv64hnYKmv0LaeQj5VikTrlHcs1krHvIRClZb6366A=")];

/// The public key for `key_id`, if Panoram knows it. The local test copy knows only the local
/// agreement service's key, whatever id it signs with.
#[cfg(feature = "local-servers")]
fn receipt_key(_key_id: &str) -> Option<&'static str> {
    Some(crate::local_servers::RECEIPT_KEY)
}

/// The public key for `key_id`, if Panoram knows it.
#[cfg(not(feature = "local-servers"))]
fn receipt_key(key_id: &str) -> Option<&'static str> {
    RECEIPT_KEYS.iter().find(|(id, _)| *id == key_id).map(|(_, k)| *k)
}

/// The only clickable words in the bar. Projord's pages come last: a later label's words win
/// (overlay/text.rs), so "Projord's Privacy Policy" links to Projord's page, not Panoram's.
pub const LINKS: Links = &[
    ("Terms of Use", config::TERMS_URL),
    ("Privacy Policy", config::PRIVACY_URL),
    ("Projord's Terms of Use", PROJORD_TERMS_URL),
    ("Projord's Privacy Policy", PROJORD_PRIVACY_URL),
];
/// Projord's own pages, agreed to with Panoram's for the Projord account Panoram works through
/// (Terms of Use v6: "for the Projord account Panoram works through").
pub const PROJORD_TERMS_URL: &str = "https://www.projord.com/terms";
pub const PROJORD_PRIVACY_URL: &str = "https://www.projord.com/privacy";

/// Projord confirmed the agreement. Set at start from config and when a receipt arrives.
static CONFIRMED: AtomicBool = AtomicBool::new(false);
/// Agreed on this computer, with a sealed record waiting to be sent.
static AGREED_HERE: AtomicBool = AtomicBool::new(false);

pub fn set_confirmed(on: bool) {
    let was = CONFIRMED.swap(on, Ordering::SeqCst);
    if on && !was {
        crate::tester::agreement_confirmed();
    }
}

/// Projord confirmed the agreement: only then may anything else go to Projord (gate.rs).
pub fn confirmed() -> bool {
    CONFIRMED.load(Ordering::SeqCst)
}

/// For developer checks on the model on this computer only: counts as agreed here (nothing is
/// sent to Projord, which still needs a confirmed agreement).
pub fn set_accepted(on: bool) {
    AGREED_HERE.store(on, Ordering::SeqCst);
}

/// Agreed on this computer, not yet confirmed.
pub fn agreed_here() -> bool {
    AGREED_HERE.load(Ordering::SeqCst)
}

/// Agreed, here or confirmed: Panoram may be used on this computer.
pub fn accepted() -> bool {
    confirmed() || agreed_here()
}

/// The safeguard: an error unless the terms are agreed (here or confirmed). Every path that gives
/// the service (AI requests, mouse and keyboard, tasks) calls this first.
pub fn require() -> Result<()> {
    if accepted() {
        Ok(())
    } else {
        bail!("the terms haven't been agreed to yet")
    }
}

/// Pano's hello, shown and said just before the notice.
pub const GREETING: &str = "Hi, I'm Pano. I'll help you get things done on your computer, just by asking.";

/// The notice: Pano's hello, then the question, which stays up until answered. Both together
/// are the notice that's recorded (see [`notice`]). Like a checkbox beside linked terms, it names
/// the pages (linked on screen) and says what the answer does; the pages say the rest. It also
/// says the answer is recorded, which a checkbox doesn't need to (owner, Dec 24, 2026: the
/// longer notice explained the pages line by line).
pub fn steps() -> Vec<String> {
    vec![GREETING.to_string(), question()]
}

/// The notice without Pano's hello: what "read it again" repeats.
pub fn terms_steps() -> Vec<String> {
    steps().into_iter().filter(|s| s != GREETING).collect()
}

/// The last step, left up while waiting. Both answers are quoted the same way, with what each does.
/// What the speech model is told to expect while Pano waits for the answer (whisper::hint).
pub const HEAR: &str = "I agree. I don't agree. Can you repeat that?";

pub fn question() -> String {
    "Before we start, do you agree to Panoram's Terms of Use and Privacy Policy, and, for your Projord account, Projord's Terms of Use and Projord's Privacy Policy? Your answer is recorded as proof. Say \u{201c}I agree\u{201d} to continue, or \u{201c}I don't agree\u{201d} to close Panoram.".to_string()
}

/// Everything shown and said before asking, in order: what the record's fingerprint covers.
pub fn notice() -> String {
    steps().join("\n")
}

/// The notice's fingerprint, sent with the record so Projord can match it to its stored copy.
pub fn notice_fingerprint() -> String {
    crate::fetch::hex(&Sha256::digest(notice().as_bytes()))
}

/// Said to a question about the terms before agreeing: no AI is connected yet to answer it.
pub const ABOUT_TERMS: &str = "Good question. The Terms of Use and Privacy Policy are linked right here, and they explain it in full. When you're ready, say \u{201c}I agree\u{201d} to continue, or \u{201c}I don't agree\u{201d} to close Panoram.";

/// What's said when the answer wasn't a clear "I agree".
/// Short, and ending on what to say, so the answer comes after Pano stops talking: words said
/// over Pano's voice that match its own are taken for its echo.
pub const UNCLEAR: &str = "Nothing is accepted yet. I can read the terms again. Say \u{201c}I agree\u{201d} to continue, or \u{201c}I don't agree\u{201d} to close Panoram.";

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

/// [`Record::kind`] for agreeing to one of Projord's connectors' own terms: this, then the
/// connector's slug ("connector:ad-skipper"). No connector has terms of its own now (Projord's
/// own come under Panoram's Terms, Dec 23, 2026), so Panoram makes no such record; the kind stays
/// while the agreement service still accepts it (docs/STATUS.md).
pub const CONNECTOR: &str = "connector:";

/// Whether `kind` names one of Projord's connectors by a well-formed slug.
pub fn is_connector_kind(kind: &str) -> bool {
    kind.strip_prefix(CONNECTOR).is_some_and(|slug| {
        !slug.is_empty() && slug.len() <= 64 && slug.split('-').all(|w| !w.is_empty() && w.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()))
    })
}

/// The SHA-256 of a notice's words, as records carry it.
pub fn fingerprint_of(text: &str) -> String {
    crate::fetch::hex(&Sha256::digest(text.as_bytes()))
}

/// What's sent to Projord.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Record {
    /// Empty for Panoram's terms; "training" for joining the Training Program (its own terms,
    /// age and country answers); "connector:<slug>" for one of Projord's connectors' terms.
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
    /// The plain recording's fingerprint (SHA-256 of the WAV).
    pub audio_sha256: String,
    /// The answer's audio as plain 16 kHz mono 16-bit WAV, base64: only from copies older than
    /// the locked recording. Empty from this version on.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub audio_wav: String,
    /// The answer's audio, locked to Projord's key [`Record::audio_key_id`] (lock.rs), base64.
    /// Its key id is in the sealed file and in the record's seal, and the service checks the
    /// opened recording against [`Record::audio_sha256`].
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub audio_locked: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub audio_key_id: String,
    /// This copy's sealing key (Ed25519, base64) and its signature of [`Record::sealed_text`].
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub seal_key: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub seal: String,
}

/// The key the recording is locked to: Projord's current one (lock.rs). In tests, the committed
/// test key (cloud/agreement/fixtures/test-key.json, cloud/shared/lock.test.mjs).
fn audio_key() -> Result<(&'static str, [u8; 32])> {
    #[cfg(test)]
    return Ok(("t9", base64::engine::general_purpose::STANDARD.decode(TEST_AUDIO_KEY)?.try_into().map_err(|_| anyhow!("key"))?));
    #[allow(unreachable_code)]
    Ok((crate::lock::KEY_ID, crate::lock::public_key(crate::lock::KEY_ID)?))
}

#[cfg(test)]
const TEST_AUDIO_KEY: &str = "vP8CYwcv454uP6yHwuNbb5BZ3U1RrghhxbYK92/ZdiI=";

/// Whether `locked` (base64) is a recording sealed to Projord under `kid`, no longer than a
/// recording can be. It's opened only by Projord's service.
fn looks_locked(locked: &str, kid: &str) -> bool {
    let Ok(b) = base64::engine::general_purpose::STANDARD.decode(locked) else { return false };
    let n = kid.len();
    b.len() <= MAX_WAV + 4096 && crate::lock::is_locked(&b) && b.len() > 6 + n && b[4] == 1 && b[5] as usize == n && &b[6..6 + n] == kid.as_bytes()
}

/// The longest recording kept or sent: 25 seconds of 16 kHz 16-bit audio is 800 KB, a 40-second
/// Training Program answer 1.3 MB.
const MAX_WAV: usize = 2 * 1024 * 1024;

/// The recording sealed to `public` under `kid` (lock.rs), base64.
fn lock_to(kid: &str, public: &[u8; 32], wav: &[u8]) -> Result<String> {
    let mut s = crate::lock::Sealer::to(kid, public, Vec::with_capacity(wav.len() + 1024))?;
    std::io::Write::write_all(&mut s, wav)?;
    let (out, _) = s.finish()?;
    Ok(base64::engine::general_purpose::STANDARD.encode(out))
}

impl Record {
    /// A record of `transcript`, said in `pcm16k` (16 kHz samples): the recording locked to
    /// Projord's key, and sealed. The plain recording stays in memory only. A record whose
    /// recording couldn't be locked or sealed is never kept or sent (see [`Record::check`]).
    pub fn new(install_id: &str, transcript: &str, pcm16k: &[f32]) -> Record {
        let mut rec = Record::unsealed(install_id, transcript, pcm16k, crate::account::signed_in().map(|u| u.id));
        rec.seal();
        rec
    }

    /// [`Record::new`] before it's sealed.
    fn unsealed(install_id: &str, transcript: &str, pcm16k: &[f32], account_id: Option<String>) -> Record {
        let wav = wav_16k(pcm16k);
        let audio_sha256 = crate::fetch::hex(&Sha256::digest(&wav));
        let (kid, audio_locked) = match audio_key() {
            Ok((kid, public)) => (kid, lock_to(kid, &public, &wav).unwrap_or_default()),
            Err(_) => (crate::lock::KEY_ID, String::new()),
        };
        drop(wav);
        Record {
            kind: String::new(),
            record_id: uuid::Uuid::new_v4().to_string(),
            install_id: install_id.to_string(),
            account_id,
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
            audio_sha256,
            audio_wav: String::new(),
            audio_locked,
            audio_key_id: kid.to_string(),
            seal_key: String::new(),
            seal: String::new(),
        }
    }

    /// What the seal signs: every field that matters, the variable-length ones by fingerprint so
    /// no field can run into the next. cloud/agreement sealedText is the same.
    pub fn sealed_text(&self) -> String {
        let h = |s: &str| crate::fetch::hex(&Sha256::digest(s.as_bytes()));
        format!(
            "panoram-record-v1|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
            self.kind,
            self.record_id,
            self.install_id,
            h(self.account_id.as_deref().unwrap_or("")),
            h(&self.app_version),
            h(&self.os),
            h(&self.arch),
            h(&self.language),
            self.terms_version,
            self.notice_version,
            self.notice_sha256,
            h(&self.transcript),
            self.said_at_ms,
            self.audio_sha256,
            self.audio_key_id,
            h(&self.audio_locked),
            h(&self.audio_wav),
        )
    }

    /// Seals the record with this copy's key, as it is now. Called when the person agrees, and
    /// again by a caller that changed it before keeping it (training_voice::record). Without a
    /// key (no credential store and no data folder), it stays unsealed and is never kept.
    pub fn seal(&mut self) {
        match crate::sign::key() {
            Ok(key) => self.seal_with(&key),
            Err(e) => {
                crate::logs::append("agreement", &format!("couldn't seal the record: {e:#}"));
                self.seal_key.clear();
                self.seal.clear();
            }
        }
    }

    pub fn seal_with(&mut self, key: &ring::signature::Ed25519KeyPair) {
        self.seal_key = crate::sign::public_b64(key);
        self.seal = crate::sign::sign(key, &self.sealed_text());
    }

    /// Why this record can't be kept or sent, if it can't: a check of everything on this
    /// computer, for a record read back from a file anyone could have changed. `key` is this
    /// copy's sealing key's public half: the seal must be this copy's.
    pub fn check(&self, key: Option<&str>) -> std::result::Result<(), &'static str> {
        let uuid = |s: &str| uuid::Uuid::parse_str(s).is_ok_and(|u| u.hyphenated().to_string() == s);
        if !uuid(&self.record_id) || !uuid(&self.install_id) {
            return Err("bad ids");
        }
        if self.kind != "" && self.kind != TRAINING && !is_connector_kind(&self.kind) {
            return Err("unknown kind");
        }
        if self.account_id.as_ref().is_some_and(|a| a.is_empty() || a.len() > 64) {
            return Err("bad account");
        }
        if [&self.app_version, &self.os, &self.arch, &self.language].iter().any(|v| v.is_empty() || v.len() > 32) {
            return Err("bad details");
        }
        if self.notice_text.len() > 4000 || crate::fetch::hex(&Sha256::digest(self.notice_text.as_bytes())) != self.notice_sha256 {
            return Err("notice doesn't match its fingerprint");
        }
        if self.transcript.is_empty() || self.transcript.chars().count() > 300 {
            return Err("bad transcript");
        }
        if self.audio_sha256.len() != 64 || !self.audio_sha256.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()) {
            return Err("bad audio fingerprint");
        }
        if !self.audio_wav.is_empty() || audio_key().map_or(true, |(k, _)| k != self.audio_key_id) {
            return Err("recording not locked");
        }
        if !looks_locked(&self.audio_locked, &self.audio_key_id) {
            return Err("bad locked recording");
        }
        if self.said_at_ms > now_ms() + DAY_MS {
            return Err("said in the future");
        }
        if self.seal_key.is_empty() || key.is_some_and(|k| k != self.seal_key) || key.is_none() {
            return Err("not sealed by this copy");
        }
        if !crate::sign::verify(&self.sealed_text(), &self.seal, &self.seal_key) {
            return Err("seal doesn't check out");
        }
        Ok(())
    }
}

const DAY_MS: u64 = 24 * 3600 * 1000;

/// Projord's signed answer.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Receipt {
    /// As in [`Record::kind`].
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub kind: String,
    /// Which of Projord's receipt keys signed it ([`RECEIPT_KEYS`]).
    pub key_id: String,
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
    /// What Projord signs. Each kind has its own label, so one can't pass for the other, and the
    /// key id is signed too. cloud/agreement signedText is the same.
    pub fn signed_text(&self) -> String {
        // A connector's receipt names the connector in its label, so it can't pass for another's.
        let label = if self.kind == TRAINING {
            "panoram-training-v2".to_string()
        } else if let Some(slug) = self.kind.strip_prefix(CONNECTOR) {
            format!("panoram-connector-v1:{slug}")
        } else {
            "panoram-agreement-v2".to_string()
        };
        format!(
            "{label}|{}|{}|{}|{}|{}|{}|{}",
            self.key_id, self.record_id, self.install_id, self.terms_version, self.notice_version, self.audio_sha256, self.confirmed_at_ms
        )
    }

    /// Whether one of Projord's receipt keys signed it, under the key id it names.
    fn signed_by_projord(&self) -> bool {
        receipt_key(&self.key_id).is_some_and(|k| verify(&self.signed_text(), &self.signature, k))
    }

    /// Whether Projord signed it, for this installation and the current terms.
    pub fn valid_for(&self, install_id: &str) -> bool {
        self.kind.is_empty() && self.install_id == install_id && self.terms_version >= config::TERMS_VERSION && self.signed_by_projord()
    }

    /// Whether Projord signed it as joining the Training Program under its current terms.
    pub fn valid_for_training(&self, install_id: &str) -> bool {
        self.kind == TRAINING
            && self.install_id == install_id
            && self.terms_version >= crate::tester::TERMS_VERSION
            && self.signed_by_projord()
    }

    /// Whether Projord signed it as agreeing to that connector's terms, at `version` or later.
    pub fn valid_for_connector(&self, install_id: &str, kind: &str, version: u32) -> bool {
        is_connector_kind(kind) && self.kind == kind && self.install_id == install_id && self.terms_version >= version && self.signed_by_projord()
    }

    fn valid_as(&self, rec: &Record) -> bool {
        self.kind == rec.kind
            && if rec.kind == TRAINING {
                self.valid_for_training(&rec.install_id)
            } else if is_connector_kind(&rec.kind) {
                self.valid_for_connector(&rec.install_id, &rec.kind, rec.terms_version)
            } else {
                self.valid_for(&rec.install_id)
            }
    }
}

/// A receipt's signature is checked as a seal is (sign.rs).
use crate::sign::verify;

/// How sending went.
#[derive(Debug, PartialEq, Clone)]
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
    /// Projord already has a different sealing key for this copy (its key was lost or replaced,
    /// or config.json came from another computer): this copy needs a new ID to agree again.
    KeyChanged,
}

/// Sends the record and checks the receipt. A Training Program or connector record goes only once
/// the terms agreement is confirmed: a pending one is sent first.
pub fn submit(rec: &Record) -> Outcome {
    if !rec.kind.is_empty() && !confirmed() {
        match send_pending_now() {
            Some(Outcome::Confirmed(_)) => {}
            Some(o @ (Outcome::Offline | Outcome::ProjordDown)) => return o,
            _ => return Outcome::Rejected,
        }
    }
    let url = format!("{SERVICE}/v1/agreement");
    if crate::gate::check(&url).is_err() {
        return Outcome::Rejected;
    }
    // Connecting has its own limit, shared out over the server's addresses (IPv6 first): an
    // address that doesn't answer gives way in seconds, instead of taking most of the 30
    // (Dec 22, 2026: two stalled IPv6 addresses took 24 s, and the answer came after 30).
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .timeout_connect(Some(Duration::from_secs(8)))
        .http_status_as_error(false)
        .build()
        .into();
    let res = match agent.post(&url).header("User-Agent", "Panoram").send_json(rec) {
        Ok(r) => r,
        Err(_) => return if internet_works() { Outcome::ProjordDown } else { Outcome::Offline },
    };
    let status = res.status().as_u16();
    let body: serde_json::Value = res.into_body().read_json().unwrap_or_default();
    // Where the service saw this request from, for where the voice print is offered.
    crate::voiceprint::note_place(&body);
    // Why it was turned down, in the log (the service's short reason, such as "no clear agreement
    // heard"), so a refused "I agree" can be told apart from a fault.
    if status != 200 {
        crate::logs::append("agreement", &format!("Projord answered {status}: {}", body["error"].as_str().unwrap_or("no reason given")));
    }
    match status {
        200 => match serde_json::from_value::<Receipt>(body["receipt"].clone()) {
            Ok(r) if r.record_id == rec.record_id && r.audio_sha256 == rec.audio_sha256 && r.valid_as(rec) => Outcome::Confirmed(r),
            _ => Outcome::Rejected,
        },
        409 if body["error"] == "outdated" => Outcome::Outdated,
        422 if server_behind(body["error"].as_str().unwrap_or_default()) => Outcome::NotReady,
        409 if body["error"] == "seal key changed" => Outcome::KeyChanged,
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

/// The largest pending file read back: a locked recording of [`MAX_WAV`] in base64, and the rest.
const MAX_PENDING: u64 = 4 * 1024 * 1024;

/// A record that couldn't be written to disk, kept for this session only.
static IN_MEMORY: std::sync::Mutex<Option<Record>> = std::sync::Mutex::new(None);

/// Keeps the record on this computer until Projord confirms it, so a lost connection or a
/// restart doesn't lose a real agreement. Only a sealed record with a locked recording is kept.
pub fn save_pending(rec: &Record) -> Result<()> {
    save_pending_to(&pending_path(), rec)
}

pub(crate) fn save_pending_to(path: &std::path::Path, rec: &Record) -> Result<()> {
    rec.check(Some(&rec.seal_key)).map_err(|why| anyhow!("the record isn't ready to keep: {why}"))?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // Written whole, then moved into place, so a crash never leaves half a record.
    let part = path.with_extension("part");
    std::fs::write(&part, serde_json::to_vec(rec)?)?;
    std::fs::rename(&part, path)?;
    Ok(())
}

/// The kept record, if it checks out: sealed by this copy, for the current terms and notice. One
/// that doesn't (changed, corrupted, for older terms) is deleted, and the person is asked again.
pub fn load_pending() -> Option<Record> {
    if let Some(rec) = IN_MEMORY.lock().ok().and_then(|m| m.clone()) {
        return Some(rec);
    }
    let path = pending_path();
    let key = crate::sign::existing_key().map(|k| crate::sign::public_b64(&k));
    match read_pending(&path, key.as_deref()) {
        Ok(rec) => rec,
        Err(why) => {
            crate::logs::append("agreement", &format!("the kept agreement was dropped: {why}"));
            let _ = std::fs::remove_file(&path);
            None
        }
    }
}

/// Reads any kept record: `Ok(None)` if there's none, `Err`
/// if there's one that doesn't check out as sealed by this copy (`key`).
pub(crate) fn read_record(path: &std::path::Path, key: Option<&str>) -> std::result::Result<Option<Record>, &'static str> {
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(_) => return Ok(None),
    };
    if file.metadata().map_or(true, |m| m.len() > MAX_PENDING) {
        return Err("too large");
    }
    let rec: Record = serde_json::from_reader(std::io::BufReader::new(file)).map_err(|_| "not a record")?;
    rec.check(key)?;
    Ok(Some(rec))
}

/// Reads a kept record: `Ok(None)` if there's none, `Err` if there's one that doesn't check out.
fn read_pending(path: &std::path::Path, key: Option<&str>) -> std::result::Result<Option<Record>, &'static str> {
    let Some(rec) = read_record(path, key)? else { return Ok(None) };
    // Only the terms are kept this way, and only for the terms and notice of this copy.
    if !rec.kind.is_empty() || rec.terms_version != config::TERMS_VERSION || rec.notice_version != NOTICE_VERSION {
        return Err("not for the current terms");
    }
    if rec.notice_text != notice() || !is_clear_agreement(&rec.transcript) {
        return Err("not this copy's notice and answer");
    }
    Ok(Some(rec))
}

pub fn clear_pending() {
    if let Ok(mut m) = IN_MEMORY.lock() {
        *m = None;
    }
    let _ = std::fs::remove_file(pending_path());
}

/// The person said "I agree": keeps the record and lets Panoram be used on this computer. The
/// record is sent by the caller ([`send_pending_now`]) and, if that can't confirm it yet, in the
/// background ([`send_in_background`]).
pub fn agree_here(rec: Record) {
    if let Err(e) = save_pending(&rec) {
        crate::logs::append("agreement", &format!("couldn't keep the agreement on disk, kept for this session: {e:#}"));
        if let Ok(mut m) = IN_MEMORY.lock() {
            *m = Some(rec);
        }
    }
    AGREED_HERE.store(true, Ordering::SeqCst);
}

/// One send at a time, from the background, a Training Program answer or signing in.
static SENDING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Sends the kept record now, once, and acts on the answer: confirmed, the receipt is delivered;
/// rejected or outdated, it's dropped and Panoram asks again ([`take_revoked`]). `None` when
/// nothing is waiting.
pub fn send_pending_now() -> Option<Outcome> {
    send_pending(true)
}

/// [`send_pending_now`] right after the answer, from the agreement mode, which says itself what
/// went wrong (only a changed key needs the window, for a new ID).
pub fn send_answer_now() -> Option<Outcome> {
    send_pending(false)
}

fn send_pending(revoke: bool) -> Option<Outcome> {
    let _one = SENDING.lock().unwrap_or_else(|e| e.into_inner());
    if confirmed() {
        return None;
    }
    let rec = load_pending()?;
    let outcome = submit(&rec);
    crate::logs::append("agreement", &format!("sent to Projord: {outcome:?}"));
    settle(&outcome, revoke);
    Some(outcome)
}

/// What Projord's answer changes here. Turned down or outdated, the agreement given here no longer
/// counts: [`require`] fails at once, so no AI request of any kind (Projord's, a key of the
/// person's own, a model on this computer) and nothing on the computer runs until it's agreed
/// again, and with `revoke` the window stops Pano and asks again ([`take_revoked`]).
fn settle(outcome: &Outcome, revoke: bool) {
    match outcome {
        Outcome::Confirmed(r) => {
            clear_pending();
            AGREED_HERE.store(false, Ordering::SeqCst);
            deliver(r.clone());
        }
        Outcome::Rejected | Outcome::Outdated | Outcome::KeyChanged => {
            clear_pending();
            AGREED_HERE.store(false, Ordering::SeqCst);
            if revoke || *outcome == Outcome::KeyChanged {
                if let Ok(mut r) = REVOKED.lock() {
                    *r = Some(outcome.clone());
                }
                if let Ok(mut r) = ASK_AGAIN.lock() {
                    *r = Some(outcome.clone());
                }
            }
        }
        Outcome::Offline | Outcome::ProjordDown | Outcome::NotReady => {}
    }
}

/// Keeps sending the kept record until Projord answers, quickly at first, then once a minute;
/// across restarts too (it's started again at each start while a record waits).
pub fn send_in_background() {
    static RUNNING: AtomicBool = AtomicBool::new(false);
    if RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    let _ = std::thread::Builder::new().name("agreement-send".into()).spawn(|| {
        let mut attempt = 0;
        while let Some(Outcome::Offline | Outcome::ProjordDown) = send_pending_now() {
            std::thread::sleep(retry_delay(attempt));
            attempt += 1;
        }
        RUNNING.store(false, Ordering::SeqCst);
    });
}

/// Before anything else goes to Projord on the person's request (signing in): a kept agreement
/// is sent first. Ok once Projord has confirmed it.
pub fn confirm_first() -> std::result::Result<(), Outcome> {
    if confirmed() {
        return Ok(());
    }
    match send_pending_now() {
        Some(Outcome::Confirmed(_)) => Ok(()),
        Some(o) => Err(o),
        None if confirmed() => Ok(()),
        None => Err(Outcome::Rejected),
    }
}

/// Projord turned down a record that was agreed here: for the window, to ask again.
static REVOKED: std::sync::Mutex<Option<Outcome>> = std::sync::Mutex::new(None);
/// The same, for the agreement mode to say why it asks again.
static ASK_AGAIN: std::sync::Mutex<Option<Outcome>> = std::sync::Mutex::new(None);

pub fn take_revoked() -> Option<Outcome> {
    REVOKED.lock().ok().and_then(|mut r| r.take())
}

/// Why the terms are being asked again, once.
pub fn take_ask_again() -> Option<Outcome> {
    ASK_AGAIN.lock().ok().and_then(|mut r| r.take())
}

// --- Helpers ------------------------------------------------------------------------------------

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// 16 kHz mono samples as a 16-bit WAV file.
pub fn wav_16k(pcm: &[f32]) -> Vec<u8> {
    crate::wav::pcm16(16_000, 1, pcm.iter().map(|&s| crate::wav::truncated(s)))
}

/// Retries for an unconfirmed record: quickly at first, then less often.
pub fn retry_delay(attempt: u32) -> Duration {
    Duration::from_secs([3, 5, 10, 20, 30, 60][attempt.min(5) as usize])
}

/// At start: checks the stored receipt's signature (resetting the acceptance if it doesn't hold),
/// then sets [`accepted`]. Returns whether the terms are agreed.
/// Also picks up an agreement kept here (checked, and for this copy's ID), and starts sending it.
pub fn check_at_start(cfg: &mut config::Config) -> bool {
    if config::TERMS_VERSION > config::LAST_CLICKED_TERMS && cfg.accepted_terms >= config::TERMS_VERSION && load_receipt(cfg).is_none() {
        cfg.accepted_terms = 0;
        cfg.terms_receipt.clear();
        cfg.save();
    }
    let ok = cfg.terms_confirmed();
    set_confirmed(ok);
    if ok {
        clear_pending();
    } else if let Some(rec) = load_pending() {
        if rec.install_id == cfg.install_id || rec.install_id == cfg.agreed_install_id {
            AGREED_HERE.store(true, Ordering::SeqCst);
            send_in_background();
        } else {
            clear_pending();
        }
    }
    accepted()
}

/// A receipt just confirmed, for the window to store in config.json.
static DELIVERED: std::sync::Mutex<Option<Receipt>> = std::sync::Mutex::new(None);

/// Projord confirmed: from now on Panoram may contact Projord too.
pub fn deliver(r: Receipt) {
    if let Ok(mut d) = DELIVERED.lock() {
        *d = Some(r);
    }
    set_confirmed(true);
}

/// The receipt confirmed since the last call, once.
pub fn take_delivered() -> Option<Receipt> {
    DELIVERED.lock().ok().and_then(|mut d| d.take())
}

/// The id (`record_id`) of the agreement to Panoram's current terms: the receipt Projord confirmed,
/// else the one agreed on this computer and waiting to be sent. Sent with the Projord account so
/// the account holds it (account.rs).
pub fn record_id() -> Option<String> {
    let cfg = config::Config::load();
    load_receipt(&cfg)
        .filter(|r| r.kind.is_empty())
        .map(|r| r.record_id)
        .or_else(|| load_pending().filter(|r| r.kind.is_empty()).map(|r| r.record_id))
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

/// What Pano says when an answer can't be confirmed yet, by why. Also used for joining the
/// Training Program, which tries a few more times while Pano waits.
pub fn waiting_line(o: &Outcome) -> &'static str {
    match o {
        Outcome::Offline => "I heard you agree, but this computer is offline. I'll try again in a moment.",
        Outcome::ProjordDown | Outcome::NotReady => "I heard you agree, but Projord's servers aren't answering. I'll try again in a moment.",
        Outcome::Rejected | Outcome::KeyChanged => "I couldn't confirm your agreement, so it isn't accepted yet. Say \u{201c}I agree\u{201d} to try again, or \u{201c}I don't agree\u{201d} to close Panoram.",
        Outcome::Outdated => "The terms have changed since this copy of Panoram was made. Update Panoram, then I'll show you the new ones.",
        Outcome::Confirmed(_) => "",
    }
}

/// After "I agree" when Projord can't be reached yet (green): the agreement is kept here and
/// Panoram can be used, so there's nothing for the person to do. It's sent in the background;
/// only a refusal from Projord is ever mentioned (it asks again).
pub fn agreed_line() -> String {
    format!("You agreed to the Terms of Use of {TERMS_DATE}.")
}

/// After agreeing, with an AI service connected: Pano is ready. With the Projord account's first
/// name once accounts have one.
pub fn ready_line(name: Option<&str>) -> String {
    match name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) => format!("Thanks, {n}! What can I help with?"),
        None => "Thanks! What can I help with?".to_string(),
    }
}

/// What's said once Projord confirms (green).
pub fn confirmed_line() -> String {
    format!("Confirmed. You agreed to the Terms of Use of {TERMS_DATE}.")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An agreement given here, offline, with the person's own AI in use: once Projord turns it
    /// down, nothing acts until it's agreed again. No AI request goes out (the own AI's included,
    /// refused before anything is sent), and the window is told to stop Pano and ask again.
    #[test]
    fn turned_down_stops_everything_until_agreed_again() {
        if confirmed() {
            return;
        }
        set_accepted(true);
        assert!(require().is_ok());
        settle(&Outcome::Rejected, true);
        assert!(!accepted() && require().is_err());
        assert_eq!(take_revoked(), Some(Outcome::Rejected), "the window stops Pano and asks again");
        assert_eq!(take_ask_again(), Some(Outcome::Rejected));
        // A model on this computer that would answer anything: never reached.
        let own = crate::own_ai::Own { kind: crate::own_ai::Kind::Local, base: "http://127.0.0.1:9/v1".into(), model: "m".into(), fast: None };
        let s = crate::config::RunSettings { model: "m".into(), projord: false, own: Some(own) };
        let sent = std::sync::atomic::AtomicBool::new(false);
        let err = crate::llm::post(
            &s,
            || {
                sent.store(true, Ordering::SeqCst);
                Ok(("http://127.0.0.1:9/v1/chat/completions".into(), vec![]))
            },
            &serde_json::json!({"messages": []}),
        )
        .unwrap_err();
        assert!(err.to_string().contains("terms"), "{err}");
        assert!(!sent.load(Ordering::SeqCst), "not even its address was looked up");
        // Projord asked about it while it's outdated: the same.
        set_accepted(true);
        settle(&Outcome::Outdated, true);
        assert!(require().is_err());
        assert_eq!(take_revoked(), Some(Outcome::Outdated));
        let _ = take_ask_again();
    }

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
        assert!(question().contains("Say \u{201c}I agree\u{201d} to continue") && question().contains("\u{201c}I don't agree\u{201d} to close Panoram"));
        // Only the legal choice is quoted, both of its answers the same way: anything else is in
        // the person's own words.
        for line in steps().iter().chain([ABOUT_TERMS, UNCLEAR].map(str::to_string).iter()) {
            let quoted = line.matches("\u{201c}I agree\u{201d}").count() + line.matches("\u{201c}I don't agree\u{201d}").count();
            assert_eq!(line.matches('\u{201c}').count(), quoted, "{line}");
        }
        assert!(UNCLEAR.contains("I agree") && UNCLEAR.contains("don't agree"));
        assert!(UNCLEAR.ends_with("\u{201c}I don't agree\u{201d} to close Panoram."));
    }

    #[test]
    fn the_notice_names_what_matters() {
        let n = notice();
        for must in ["Terms of Use", "Privacy Policy", "Projord's Terms of Use", "Projord's Privacy Policy", "recorded as proof", "I agree", "close Panoram"] {
            assert!(n.contains(must), "notice is missing {must:?}");
        }
        // Every page it names is a link to that page (the last label that matches wins, overlay/text.rs).
        let last = |label: &str| LINKS.iter().rposition(|(l, _)| label.ends_with(l)).map(|i| LINKS[i].1);
        assert_eq!(last("Projord's Privacy Policy"), Some(PROJORD_PRIVACY_URL));
        assert_eq!(last("Projord's Terms of Use"), Some(PROJORD_TERMS_URL));
        assert_eq!(last("Privacy Policy"), Some(config::PRIVACY_URL));
        assert_eq!(notice_fingerprint().len(), 64);
        // The agreement service accepts only notices on its list: a change here must be added there.
        let vars = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/cloud/agreement/wrangler.jsonc")).unwrap();
        assert!(vars.contains(&notice_fingerprint()), "add {} to NOTICES in cloud/agreement/wrangler.jsonc", notice_fingerprint());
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


    fn test_key() -> ring::signature::Ed25519KeyPair {
        let rng = ring::rand::SystemRandom::new();
        ring::signature::Ed25519KeyPair::from_pkcs8(ring::signature::Ed25519KeyPair::generate_pkcs8(&rng).unwrap().as_ref()).unwrap()
    }

    /// A record as the agreement mode makes one, sealed with `key`.
    fn agreed(key: &ring::signature::Ed25519KeyPair) -> Record {
        let pcm: Vec<f32> = (0..16_000).map(|i| ((i as f32) / 30.0).sin() * 0.2).collect();
        let mut rec = Record::unsealed(&uuid::Uuid::new_v4().to_string(), "I agree.", &pcm, None);
        rec.seal_with(key);
        rec
    }

    fn temp_file() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("panoram-test-{}", uuid::Uuid::new_v4())).join("agreement-pending.json")
    }

    #[test]
    fn a_kept_record_round_trips_locked_and_sealed() {
        let key = test_key();
        let public = crate::sign::public_b64(&key);
        let rec = agreed(&key);
        assert!(rec.audio_wav.is_empty() && !rec.audio_locked.is_empty());
        assert_eq!(rec.audio_key_id, "t9");
        let path = temp_file();
        save_pending_to(&path, &rec).unwrap();
        let back = read_pending(&path, Some(&public)).unwrap().unwrap();
        assert_eq!(back.record_id, rec.record_id);
        assert_eq!(back.audio_locked, rec.audio_locked);
        // No plain recording on disk: no WAV header, and none of its samples' bytes.
        let raw = std::fs::read(&path).unwrap();
        let text = String::from_utf8_lossy(&raw);
        assert!(!text.contains("UklGR"), "a base64 WAV header was written");
        assert!(!raw.windows(4).any(|w| w == b"RIFF"));
        let dir = path.parent().unwrap();
        assert_eq!(std::fs::read_dir(dir).unwrap().count(), 1, "nothing else is written");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_changed_or_hostile_kept_record_is_dropped() {
        let key = test_key();
        let public = crate::sign::public_b64(&key);
        let good = agreed(&key);
        let path = temp_file();
        let try_with = |rec: &Record| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, serde_json::to_vec(rec).unwrap()).unwrap();
            read_pending(&path, Some(&public))
        };
        assert!(try_with(&good).is_ok_and(|r| r.is_some()));
        let changed: Vec<(&str, Box<dyn Fn(&mut Record)>)> = vec![
            ("transcript", Box::new(|r| r.transcript = "I accept.".into())),
            ("said_at", Box::new(|r| r.said_at_ms -= 1000)),
            ("audio fingerprint", Box::new(|r| r.audio_sha256 = "0".repeat(64))),
            ("locked recording", Box::new(|r| {
                let mut b = base64::engine::general_purpose::STANDARD.decode(&r.audio_locked).unwrap();
                b[60] ^= 1;
                r.audio_locked = base64::engine::general_purpose::STANDARD.encode(b);
            })),
            ("key id", Box::new(|r| r.audio_key_id = "p9".into())),
            ("plain recording", Box::new(|r| r.audio_wav = "UklGRg==".into())),
            ("terms version", Box::new(|r| r.terms_version += 1)),
            ("install id", Box::new(|r| r.install_id = "../../etc".into())),
            ("seal", Box::new(|r| r.seal = "AAAA".into())),
        ];
        for (what, change) in changed {
            let mut rec = good.clone();
            change(&mut rec);
            assert!(try_with(&rec).is_err(), "a changed {what} should be refused");
        }
        // Re-sealed with another key: not this copy's seal.
        let mut other = good.clone();
        other.transcript = "I accept.".into();
        other.seal_with(&test_key());
        assert!(try_with(&other).is_err());
        // No key on this computer any more: nothing can be checked, so it's refused.
        std::fs::write(&path, serde_json::to_vec(&good).unwrap()).unwrap();
        assert!(read_pending(&path, None).is_err());
        // Garbage, the wrong shape, and a file too large to be a record.
        for junk in [&b"not json"[..], b"[]", b"{\"record_id\": 5}", b""] {
            std::fs::write(&path, junk).unwrap();
            assert!(read_pending(&path, Some(&public)).is_err());
        }
        std::fs::write(&path, vec![b' '; MAX_PENDING as usize + 1]).unwrap();
        assert_eq!(read_pending(&path, Some(&public)).err(), Some("too large"));
        // None kept: nothing to send.
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        assert!(read_pending(&path, Some(&public)).unwrap().is_none());
        // An unsealed record is never kept.
        let mut unsealed = good.clone();
        unsealed.seal.clear();
        unsealed.seal_key.clear();
        assert!(save_pending_to(&path, &unsealed).is_err());
    }

    #[test]
    fn the_seal_covers_the_locked_recording() {
        let key = test_key();
        let rec = agreed(&key);
        let text = rec.sealed_text();
        let mut other = rec.clone();
        other.audio_locked.push('A');
        assert_ne!(text, other.sealed_text());
        other = rec.clone();
        other.audio_key_id = "p1".into();
        assert_ne!(text, other.sealed_text());
        // For cloud/agreement test.mjs: the same text from the same fields.
        assert!(text.starts_with("panoram-record-v1||"));
        assert_eq!(text.split('|').count(), 18);
    }

    #[test]
    fn local_use_and_projord_are_separate() {
        set_confirmed(false);
        AGREED_HERE.store(true, Ordering::SeqCst);
        assert!(accepted() && require().is_ok() && !confirmed());
        assert!(crate::gate::check(&format!("{}/api/me", crate::account::ACCOUNTS_URL)).is_err());
        AGREED_HERE.store(false, Ordering::SeqCst);
        assert!(require().is_err());
    }

    /// Writes cloud/agreement/fixtures/sealed-record.json for the agreement service's tests (node
    /// test.mjs): a whole record as Panoram sends it, its recording locked to the committed test
    /// key and sealed with a throwaway key. Run when the record or seal changes:
    /// cargo test --profile quick write_record_fixture -- --ignored
    /// Writes cloud/agreement/fixtures/locked-audio.json for the service's tests (node test.mjs): a
    /// recording sealed by lock.rs to the committed test key. Run when the lock format changes:
    /// cargo test --profile quick write_lock_fixture -- --ignored
    #[test]
    #[ignore]
    fn write_lock_fixture() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("cloud/agreement/fixtures");
        let test: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("test-key.json")).unwrap()).unwrap();
        let public: [u8; 32] = base64::engine::general_purpose::STANDARD.decode(test["public"].as_str().unwrap()).unwrap().try_into().unwrap();
        let kid = test["kid"].as_str().unwrap();
        let wav = wav_16k(&(0..16_000).map(|i| ((i as f32) / 40.0).sin() * 0.3).collect::<Vec<_>>());
        let out = serde_json::json!({
            "kid": kid,
            "audio_sha256": crate::fetch::hex(&Sha256::digest(&wav)),
            "audio_locked": lock_to(kid, &public, &wav).unwrap(),
            "wav_b64": base64::engine::general_purpose::STANDARD.encode(&wav),
        });
        std::fs::write(dir.join("locked-audio.json"), serde_json::to_string_pretty(&out).unwrap() + "\n").unwrap();
    }

    #[test]
    #[ignore]
    fn write_record_fixture() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("cloud/agreement/fixtures");
        let test: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("test-key.json")).unwrap()).unwrap();
        let pcm: Vec<f32> = (0..16_000).map(|i| ((i as f32) / 30.0).sin() * 0.2).collect();
        let mut rec = Record::unsealed(&uuid::Uuid::new_v4().to_string(), "I agree.", &pcm, None);
        let wav = wav_16k(&pcm);
        let public: [u8; 32] = base64::engine::general_purpose::STANDARD.decode(test["public"].as_str().unwrap()).unwrap().try_into().unwrap();
        rec.audio_key_id = test["kid"].as_str().unwrap().into();
        rec.audio_locked = lock_to(&rec.audio_key_id, &public, &wav).unwrap();
        rec.seal_with(&test_key());
        let out = serde_json::json!({ "record": rec, "sealed_text": rec.sealed_text() });
        std::fs::write(dir.join("sealed-record.json"), serde_json::to_string_pretty(&out).unwrap() + "\n").unwrap();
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
            key_id: "r1".into(),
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
        // The key id is signed: a receipt can't be moved to another key's id.
        r.kind = String::new();
        assert!(verify(&r.signed_text(), &r.signature, &key));
        r.key_id = "r2".into();
        assert!(!verify(&r.signed_text(), &r.signature, &key));
        assert_eq!(r.signed_text(), "panoram-agreement-v2|r2|r|i|".to_string() + &format!("{}|{}|a|1", config::TERMS_VERSION, NOTICE_VERSION));
        // An unknown key id is never valid.
        assert!(receipt_key("r9").is_none() && receipt_key("r1").is_some());
        // A connector's receipt names the connector: it can't pass for another's, or the terms'.
        r.kind = "connector:ad-skipper".into();
        assert!(r.signed_text().starts_with("panoram-connector-v1:ad-skipper|r2|"));
        r.kind = "connector:reactive-metronome".into();
        assert!(r.signed_text().starts_with("panoram-connector-v1:reactive-metronome|"));
    }

    #[test]
    fn a_connector_record_is_sealed_kept_and_read_back() {
        for (kind, ok) in [("connector:ad-skipper", true), ("connector:a1-b2", true), ("connector:", false), ("connector:Ad", false), ("connector:a--b", false), ("connector:a b", false), ("other", false)] {
            assert_eq!(is_connector_kind(kind), ok, "{kind}");
        }
        let key = test_key();
        let public = crate::sign::public_b64(&key);
        let mut rec = agreed(&key);
        rec.kind = "connector:ad-skipper".into();
        rec.terms_version = 1;
        rec.notice_text = "Ad Skipper presses the Skip button. The Ad Skipper Terms are linked here.".into();
        rec.notice_sha256 = fingerprint_of(&rec.notice_text);
        rec.seal_with(&key);
        assert_eq!(rec.check(Some(&public)), Ok(()));
        let path = temp_file();
        save_pending_to(&path, &rec).unwrap();
        assert_eq!(read_record(&path, Some(&public)).unwrap().unwrap().kind, "connector:ad-skipper");
        // Not Panoram's terms: never read back as the terms agreement.
        assert!(read_pending(&path, Some(&public)).is_err());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        rec.kind = "connector:Bad Slug".into();
        rec.seal_with(&key);
        assert_eq!(rec.check(Some(&public)), Err("unknown kind"));
    }
}
