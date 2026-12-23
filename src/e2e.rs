//! End-to-end encrypted account data, Panoram's side (projord-accounts docs/E2E.md; the same
//! formats as its shared/e2e.js, pinned by the vectors in the tests below and in its
//! `npm run check:wallet`).
//!
//! The account key is made on the person's first device and never reaches Projord in the clear.
//! Panoram keeps its copy in the system's credential store (vault.rs, `e2e-key-<account id>`) and
//! uses it to open what the person sealed elsewhere: for now Projord Wallet's card nicknames and
//! colours (wallet.rs). It gets the key from another of the person's devices by a handoff: a
//! one-time P-256 key pair made here, a code from its public key that the person checks on the
//! device that allows it, and the account key sealed to that public key (ECDH, HKDF-SHA256,
//! AES-256-GCM). The server carries the handoff but can't open it.

use anyhow::{anyhow, bail, Result};
use base64::Engine;
use ring::{aead, agreement, digest, hkdf, hmac, rand};

const V: &str = "projord-e2e v1";

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn unb64(text: &str) -> Result<Vec<u8>> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(text).map_err(|_| anyhow!("not base64url"))
}

/// Crockford's base32 (no I, L, O or U), the first `chars` characters.
fn base32(bytes: &[u8], chars: usize) -> String {
    const B32: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let (mut out, mut bits, mut value) = (String::new(), 0u32, 0u32);
    for &b in bytes {
        value = (value << 8) | b as u32;
        bits += 8;
        while bits >= 5 && out.len() < chars {
            out.push(B32[((value >> (bits - 5)) & 31) as usize] as char);
            bits -= 5;
        }
        value &= 0xff;
    }
    out
}

fn groups(s: &str) -> String {
    s.as_bytes().chunks(4).map(|c| std::str::from_utf8(c).unwrap_or_default()).collect::<Vec<_>>().join("-")
}

struct Len(usize);
impl hkdf::KeyType for Len {
    fn len(&self) -> usize {
        self.0
    }
}

fn hkdf32(ikm: &[u8], salt: &[u8], info: &str) -> [u8; 32] {
    let mut out = [0u8; 32];
    hkdf::Salt::new(hkdf::HKDF_SHA256, salt)
        .extract(ikm)
        .expand(&[info.as_bytes()], Len(32))
        .and_then(|okm| okm.fill(&mut out))
        .expect("32 bytes is a valid HKDF-SHA256 length");
    out
}

/// Opens `<nonce>.<ciphertext and tag>` (both base64url) with AES-256-GCM.
fn open(key: &[u8; 32], sealed: &str, aad: &str) -> Result<Vec<u8>> {
    let (n, c) = sealed.split_once('.').ok_or_else(|| anyhow!("not sealed"))?;
    let nonce: [u8; 12] = unb64(n)?.try_into().map_err(|_| anyhow!("bad nonce"))?;
    let mut buf = unb64(c)?;
    let k = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, key).map_err(|_| anyhow!("bad key"))?);
    let plain = k
        .open_in_place(aead::Nonce::assume_unique_for_key(nonce), aead::Aad::from(aad.as_bytes()), &mut buf)
        .map_err(|_| anyhow!("this device's key can't open it"))?;
    Ok(plain.to_vec())
}

/// The key's id: HMAC-SHA256(key, label), first 16 bytes, base64url. Safe to publish.
pub fn key_id(key: &[u8; 32]) -> String {
    let tag = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, key), format!("{V} key-id").as_bytes());
    b64(&tag.as_ref()[..16])
}

/// A record the person sealed (`e2e1.…`), opened as JSON. Bound to the account and its kind.
pub fn open_record(key: &[u8; 32], account_id: &str, kind: &str, sealed: &str) -> Result<serde_json::Value> {
    let body = sealed.strip_prefix("e2e1.").ok_or_else(|| anyhow!("not a sealed record"))?;
    let record_key = hkdf32(key, &[0u8; 32], &format!("{V} record"));
    let plain = open(&record_key, body, &format!("{V}|record|{account_id}|{kind}"))?;
    Ok(serde_json::from_slice(&plain)?)
}

// --- This device's copy of the key -------------------------------------------------------------

fn vault_name(account_id: &str) -> String {
    format!("e2e-key-{account_id}")
}

/// The account key on this computer, if it has the account's (`expected_id`).
pub fn device_key(account_id: &str, expected_id: &str) -> Option<[u8; 32]> {
    let stored = crate::vault::get(&vault_name(account_id)).ok()??;
    let key: [u8; 32] = unb64(&stored).ok()?.try_into().ok()?;
    (key_id(&key) == expected_id).then_some(key)
}

#[cfg_attr(not(test), allow(dead_code))]
fn keep_key(account_id: &str, key: &[u8; 32]) -> Result<()> {
    crate::vault::set(&vault_name(account_id), &b64(key)).map_err(|e| anyhow!("{e}"))
}

// --- Getting the key from another device ---------------------------------------------------------

/// A request for the key, waiting for the person's yes on another device. The one-time private
/// key lives only here, in memory.
#[cfg_attr(not(test), allow(dead_code))]
pub struct Handoff {
    pub id: String,
    /// What the person checks on the device that allows it: "XXXX-XXXX-XXXX".
    pub code: String,
    public_key: String,
    private: agreement::EphemeralPrivateKey,
}

/// The code for a handoff's public key: the first 60 bits of SHA-256 over a label and the key.
pub fn handoff_code(public_key_b64: &str) -> Result<String> {
    let mut data = format!("{V} handoff code").into_bytes();
    data.push(0);
    data.extend(unb64(public_key_b64)?);
    Ok(groups(&base32(digest::digest(&digest::SHA256, &data).as_ref(), 12)))
}

fn handoff_wrap_key(shared: &[u8], account_id: &str, handoff_id: &str, receiver: &str, sender: &str) -> [u8; 32] {
    hkdf32(shared, handoff_id.as_bytes(), &format!("{V} handoff|{account_id}|{receiver}|{sender}"))
}

/// How a request is going.
#[cfg_attr(not(test), allow(dead_code))]
pub enum HandoffState {
    Waiting { viewed: bool },
    /// Allowed: the account key, checked and kept in the credential store.
    Done([u8; 32]),
    Denied,
    Ended,
}

fn api(method: &str, path: &str, body: Option<serde_json::Value>) -> Result<serde_json::Value> {
    let token = crate::account::access_token()?.ok_or_else(|| anyhow!("not signed in to a Projord account"))?;
    let url = format!("{}{path}", crate::account::ACCOUNTS_URL);
    crate::gate::check(&url)?;
    let agent: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).timeout_global(Some(std::time::Duration::from_secs(8))).build().into();
    let auth = format!("Bearer {token}");
    let mut res = match body {
        Some(b) => agent.post(&url).header("authorization", &auth).send_json(&b),
        None => agent.get(&url).header("authorization", &auth).call(),
    }
    .map_err(|e| anyhow!("couldn't reach Projord ({e})"))?;
    let status = res.status().as_u16();
    let v: serde_json::Value = res.body_mut().read_json().unwrap_or_default();
    if status >= 400 {
        bail!("{} ({method} {path}, HTTP {status})", v["error"]["message"].as_str().unwrap_or("Projord refused it"));
    }
    Ok(v)
}

/// Asks the account's other devices for the key. `label` names this computer on their screens.
#[cfg_attr(not(test), allow(dead_code))]
pub fn start_handoff(label: &str) -> Result<Handoff> {
    let rng = rand::SystemRandom::new();
    let private = agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &rng).map_err(|_| anyhow!("no randomness"))?;
    let public_key = b64(private.compute_public_key().map_err(|_| anyhow!("no public key"))?.as_ref());
    let v = api("POST", "/api/e2e/handoff/start", Some(serde_json::json!({ "public_key": public_key, "label": label })))?;
    let id = v["id"].as_str().ok_or_else(|| anyhow!("no handoff id"))?.to_string();
    Ok(Handoff { code: handoff_code(&public_key)?, id, public_key, private })
}

/// Where the request is. Allowed, the key is opened, checked against the account's key id and
/// kept; the request is used up either way, so this takes it.
#[cfg_attr(not(test), allow(dead_code))]
pub fn poll_handoff(h: Handoff, account_id: &str) -> Result<(HandoffState, Option<Handoff>)> {
    let v = api("GET", &format!("/api/e2e/handoff?id={}", h.id), None)?;
    match v["status"].as_str() {
        Some("waiting") => Ok((HandoffState::Waiting { viewed: v["viewed"].as_bool().unwrap_or(false) }, Some(h))),
        Some("answered") => {
            let key = finish_handoff(h, account_id, &v)?;
            keep_key(account_id, &key)?;
            Ok((HandoffState::Done(key), None))
        }
        Some("denied") => Ok((HandoffState::Denied, None)),
        _ => Ok((HandoffState::Ended, None)),
    }
}

/// Opens an answered handoff (`sender_public_key`, `wrapped`, `key_id`).
fn finish_handoff(h: Handoff, account_id: &str, answer: &serde_json::Value) -> Result<[u8; 32]> {
    let sender = answer["sender_public_key"].as_str().ok_or_else(|| anyhow!("no sender key"))?;
    let wrapped = answer["wrapped"].as_str().and_then(|w| w.strip_prefix("e2h1.")).ok_or_else(|| anyhow!("not a handoff"))?;
    let expected = answer["key_id"].as_str().unwrap_or_default();
    let peer = agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, unb64(sender)?);
    let shared = agreement::agree_ephemeral(h.private, &peer, |s| s.to_vec()).map_err(|_| anyhow!("bad sender key"))?;
    let wrap = handoff_wrap_key(&shared, account_id, &h.id, &h.public_key, sender);
    let key: [u8; 32] = open(&wrap, wrapped, &format!("{V}|handoff|{account_id}|{}", h.id))?.try_into().map_err(|_| anyhow!("not a key"))?;
    if key_id(&key) != expected {
        bail!("that isn't this account's key");
    }
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "11111111-1111-4111-8111-111111111111";
    const HANDOFF: &str = "33333333-3333-4333-8333-333333333333";

    fn fixed_key() -> [u8; 32] {
        std::array::from_fn(|i| i as u8)
    }

    // The same vectors as projord-accounts scripts/wallet-check.mjs ("pinned").
    #[test]
    fn reads_what_the_web_sealed() {
        let key = fixed_key();
        assert_eq!(key_id(&key), "_-3NGR1Z32opFUQDHjbAgg");
        let sealed = "e2e1.ZGVmZ2hpamtsbW5v.GnMpH__ZaOm4v352sSfUof4M9QEMfZtks0j2n2ZjTM1W-fFMsvEKKW4vFRZuSXV9401lB3EHBTSGGlcX3o2N-7hHqK3ovTlEEW4kCBjwVlXdU8MlSKDx2SdTItP4IzhXPXpy";
        let v = open_record(&key, A, "wallet", sealed).unwrap();
        assert_eq!(v["cards"]["pm_123"]["nickname"], "Travel");
        assert_eq!(v["cards"]["pm_123"]["finish"], "gold");
        assert!(open_record(&key, "22222222-2222-4222-8222-222222222222", "wallet", sealed).is_err(), "another account");
        assert!(open_record(&key, A, "notes", sealed).is_err(), "another kind");
        assert!(open_record(&[9; 32], A, "wallet", sealed).is_err(), "another key");
    }

    #[test]
    fn the_handoff_matches_the_web() {
        let public: Vec<u8> = (0..65u8).map(|i| if i == 0 { 4 } else { i }).collect();
        let public = b64(&public);
        assert_eq!(handoff_code(&public).unwrap(), "VVCN-DG7D-AZCV");
        let shared: Vec<u8> = (0..32u8).map(|i| 200 - i).collect();
        assert_eq!(b64(&handoff_wrap_key(&shared, A, HANDOFF, &public, &public)), "QdJDy03APpC5lawmyCbwZt7uLGCOZsaTNaXIWPMrQOw");
    }

    #[test]
    fn a_handoff_opens_only_here() {
        // The approving side, done here as the web does it, against this device's one-time key.
        let rng = rand::SystemRandom::new();
        let mine = agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &rng).unwrap();
        let public = b64(mine.compute_public_key().unwrap().as_ref());
        let h = Handoff { id: HANDOFF.into(), code: handoff_code(&public).unwrap(), public_key: public.clone(), private: mine };
        let sender = agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &rng).unwrap();
        let sender_public = b64(sender.compute_public_key().unwrap().as_ref());
        let peer = agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, unb64(&public).unwrap());
        let shared = agreement::agree_ephemeral(sender, &peer, |s| s.to_vec()).unwrap();
        let wrap = handoff_wrap_key(&shared, A, HANDOFF, &public, &sender_public);
        let k = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, &wrap).unwrap());
        let mut buf = fixed_key().to_vec();
        let nonce = [7u8; 12];
        k.seal_in_place_append_tag(aead::Nonce::assume_unique_for_key(nonce), aead::Aad::from(format!("{V}|handoff|{A}|{HANDOFF}").as_bytes()), &mut buf).unwrap();
        let answer = serde_json::json!({ "sender_public_key": sender_public, "wrapped": format!("e2h1.{}.{}", b64(&nonce), b64(&buf)), "key_id": key_id(&fixed_key()) });
        assert_eq!(finish_handoff(h, A, &answer).unwrap(), fixed_key());
    }

    #[test]
    fn keeps_the_key_only_when_it_is_the_accounts() {
        crate::vault::reset_session();
        keep_key(A, &fixed_key()).unwrap();
        assert_eq!(device_key(A, &key_id(&fixed_key())), Some(fixed_key()));
        assert_eq!(device_key(A, "another-key-id-xxxxxxx"), None);
    }
}
