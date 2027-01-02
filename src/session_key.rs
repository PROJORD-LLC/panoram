//! This run's session key: a P-256 key pair made in memory when Panoram first signs in, never
//! written to disk, so a copied Projord sign-in is useless on any other computer (projord-accounts
//! worker/proof.js).
//!
//! When this computer's key (computer_key.rs) signs Projord's challenge, it signs this key's public
//! half with it, and Projord binds the session to it. From then on every signed-in request to
//! accounts.projord.com carries a `Projord-Proof` header: this key's signature over the method, the
//! path, a hash of the body, the time and a random nonce, and a hash of the sign-in. Signing takes
//! a fraction of a millisecond; the computer key (the TPM on Windows, 50 to 200 ms) signs only once
//! per run, when the session is first bound or bound again after Panoram restarts.

use anyhow::{anyhow, Result};
use base64::Engine as _;
use ring::signature::{EcdsaKeyPair, KeyPair, ECDSA_P256_SHA256_FIXED_SIGNING};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

/// The header each signed-in request carries.
pub const HEADER: &str = "projord-proof";
const PREFIX: &str = "projord-proof-v1";

struct Key {
    pair: EcdsaKeyPair,
    /// The public key as SPKI DER, base64url: what Projord is sent.
    public: String,
}

static KEY: Mutex<Option<Arc<Key>>> = Mutex::new(None);
/// Whether Projord bound the current session to [`KEY`] (it said `session_key_bound`).
static BOUND: AtomicBool = AtomicBool::new(false);
/// Projord didn't take a session key (a service from before them, or this computer's key isn't on
/// the signed-in account): not offered again this run.
static DECLINED: AtomicBool = AtomicBool::new(false);
/// Projord's clock less this computer's, in milliseconds, from the last session it sent.
static OFFSET_MS: AtomicI64 = AtomicI64::new(0);

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn make_key() -> Result<Key> {
    let rng = ring::rand::SystemRandom::new();
    let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).map_err(|_| anyhow!("couldn't make a session key"))?;
    let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref(), &rng).map_err(|_| anyhow!("couldn't read the session key"))?;
    let public = b64(&crate::computer_key::spki(pair.public_key().as_ref())?);
    Ok(Key { pair, public })
}

fn key() -> Result<Arc<Key>> {
    let mut k = KEY.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(k) = k.as_ref() {
        return Ok(k.clone());
    }
    let made = Arc::new(make_key()?);
    *k = Some(made.clone());
    Ok(made)
}

/// This run's session key to send with a computer-key signature, made now if there's none; None
/// when Projord declined one this run.
pub fn to_offer() -> Option<String> {
    if DECLINED.load(Ordering::Relaxed) {
        return None;
    }
    key().ok().map(|k| k.public.clone())
}

/// What the computer key signs when a session key goes with the challenge (worker/computer.js
/// `boundChallenge`).
pub fn bound_challenge(challenge: &str, session_key: &str) -> String {
    format!("{challenge}\n{session_key}")
}

/// Projord refused the session key (an older service, or this computer's key isn't on the
/// account): sign-ins go on without one this run.
pub fn decline() {
    DECLINED.store(true, Ordering::Relaxed);
    BOUND.store(false, Ordering::Relaxed);
}

/// Reads a session Projord just started or refreshed: bound to this run's key or not, and its clock.
pub fn note_session(session: &serde_json::Value) {
    let bound = session["session_key_bound"].as_bool() == Some(true) && KEY.lock().map(|k| k.is_some()).unwrap_or(false);
    BOUND.store(bound, Ordering::Relaxed);
    if let Some(t) = session["server_time"].as_i64() {
        OFFSET_MS.store(t - crate::now::millis(), Ordering::Relaxed);
    }
}

/// Whether the current session is bound to this run's key.
pub fn bound() -> bool {
    BOUND.load(Ordering::Relaxed)
}

/// Signed out, or the session ended: the next one is bound afresh.
pub fn unbind() {
    BOUND.store(false, Ordering::Relaxed);
}

/// The `Projord-Proof` header for a request to accounts.projord.com, when the session is bound:
/// `method` and `url` as sent, `body` the exact bytes sent (empty for none), `token` the Bearer
/// sign-in (the refresh token for a refresh). None for any other address or an unbound session.
pub fn proof(method: &str, url: &str, body: &[u8], token: &str) -> Option<String> {
    if !bound() {
        return None;
    }
    let path = path_of(url)?;
    let k = KEY.lock().ok()?.clone()?;
    sign(&k, method, path, body, token, crate::now::millis() + OFFSET_MS.load(Ordering::Relaxed)).ok()
}

/// The path a proof names: the address on accounts.projord.com without its query. None elsewhere.
fn path_of(url: &str) -> Option<&str> {
    let path = url.strip_prefix(crate::account::ACCOUNTS_URL)?; // gate: compares an address
    let path = path.split(['?', '#']).next().unwrap_or("");
    path.starts_with('/').then_some(path)
}

/// The proof for a request whose headers hold its `authorization: Bearer ...`.
pub fn proof_for(method: &str, url: &str, headers: &[(impl AsRef<str>, impl AsRef<str>)], body: &[u8]) -> Option<String> {
    let token = headers.iter().find(|(k, _)| k.as_ref().eq_ignore_ascii_case("authorization"))?.1.as_ref().strip_prefix("Bearer ")?.to_string();
    proof(method, url, body, &token)
}

fn sign(k: &Key, method: &str, path: &str, body: &[u8], token: &str, ts: i64) -> Result<String> {
    let rng = ring::rand::SystemRandom::new();
    let mut nonce = [0u8; 16];
    ring::rand::SecureRandom::fill(&rng, &mut nonce).map_err(|_| anyhow!("no randomness"))?;
    let nonce = b64(&nonce);
    let text = format!(
        "{PREFIX}\n{}\n{path}\n{ts}\n{nonce}\n{}\n{}",
        method.to_ascii_uppercase(),
        hex(&Sha256::digest(body)),
        hex(&Sha256::digest(token.as_bytes()))
    );
    let sig = k.pair.sign(&rng, text.as_bytes()).map_err(|_| anyhow!("couldn't sign with the session key"))?;
    Ok(format!("v1.{ts}.{nonce}.{}.{}", k.public, b64(sig.as_ref())))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn verify(header: &str, method: &str, path: &str, body: &[u8], token: &str) -> bool {
        let p: Vec<&str> = header.split('.').collect();
        assert_eq!(p.len(), 5);
        let d = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        let spki = d.decode(p[3]).unwrap();
        let text = format!("{PREFIX}\n{method}\n{path}\n{}\n{}\n{}\n{}", p[1], p[2], hex(&Sha256::digest(body)), hex(&Sha256::digest(token.as_bytes())));
        let key = ring::signature::UnparsedPublicKey::new(&ring::signature::ECDSA_P256_SHA256_FIXED, &spki[crate::computer_key::SPKI_P256.len()..]);
        key.verify(text.as_bytes(), &d.decode(p[4]).unwrap()).is_ok()
    }

    #[test]
    fn a_proof_signs_the_request_and_sign_in() {
        let k = make_key().unwrap();
        assert_eq!(k.public.len(), 122, "SPKI DER of a P-256 key, base64url");
        let path = "/api/ai/projord/v1/chat/completions";
        let h = sign(&k, "post", path, b"{\"a\":1}", "tok", 1_700_000_000_000).unwrap();
        assert!(h.starts_with("v1.1700000000000.") && h.contains(&k.public));
        assert!(verify(&h, "POST", path, b"{\"a\":1}", "tok"));
        assert!(!verify(&h, "POST", path, b"{\"a\":2}", "tok"), "another body");
        assert!(!verify(&h, "POST", "/api/search", b"{\"a\":1}", "tok"), "another path");
        assert!(!verify(&h, "POST", path, b"{\"a\":1}", "stolen"), "another sign-in");
        assert_ne!(sign(&k, "POST", path, b"", "t", 1).unwrap(), sign(&k, "POST", path, b"", "t", 1).unwrap(), "a new nonce each time");
        assert_eq!(bound_challenge("c", "k"), "c\nk");
    }

    #[test]
    fn only_projord_addresses_get_a_proof() {
        let base = crate::account::ACCOUNTS_URL;
        assert_eq!(path_of(&format!("{base}/api/ai/projord/v1/chat/completions?x=1")), Some("/api/ai/projord/v1/chat/completions"));
        assert_eq!(path_of(&format!("{base}/api/usage")), Some("/api/usage"));
        assert_eq!(path_of("https://example.com/api/x"), None);
        assert_eq!(path_of(&format!("{base}.evil.com/api/x")), None);
        assert!(proof("POST", "https://example.com/api/x", b"", "t").is_none());
    }

    /// How long a proof takes on this computer, with a 30 KB body (a long conversation with no
    /// screenshots; a screenshot adds about 1 ms per megabyte of hashing).
    #[test]
    fn a_proof_is_fast() {
        let k = make_key().unwrap();
        let body = vec![b'x'; 30_000];
        let t = std::time::Instant::now();
        for _ in 0..1000 {
            sign(&k, "POST", "/api/ai/projord/v1/chat/completions", &body, "tok", 1).unwrap();
        }
        let each = t.elapsed().as_secs_f64();
        println!("a session-key proof takes {each:.3} ms here");
        assert!(each < 5.0, "{each} ms");
    }
}
