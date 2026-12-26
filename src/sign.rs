//! The seal on an agreement record kept on this computer (agreement.rs).
//!
//! Each copy of Panoram has its own Ed25519 key, kept in the system's credential store (Windows
//! Credential Manager, the macOS Keychain, the Secret Service on Linux), or in a file in
//! Panoram's data folder only where there's no store. When the person agrees, the record's fields
//! are signed with it, and the public key and signature go with the record. Panoram refuses to
//! load or send a kept record whose seal doesn't check out with this copy's key, and asks again.
//! Projord's agreement service checks the seal too, and keeps each copy's first key: a later
//! record from the same copy must carry the same one.
//!
//! Its limits, plainly: the person controls their computer and Panoram is open source, so a
//! determined person can always make a new key and a new record and seal it the same way. The
//! seal stops casual editing of the kept file and catches corruption. It proves nothing about
//! whether the agreement is real: Projord's service does that when the record arrives (the
//! audio's fingerprint, the recording's length, its own transcription hearing "I agree", the
//! notice's fingerprint, the terms version and when it was said).

use anyhow::{anyhow, Result};
use base64::Engine as _;
use ring::signature::{Ed25519KeyPair, KeyPair as _};

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

/// The credential store entry for this copy's sealing key.
const STORE: &str = "Panoram";
const ENTRY: &str = "agreement-seal";

fn key_file() -> std::path::PathBuf {
    crate::config::app_dir().join("agreement-seal.key")
}

fn load_pkcs8() -> Option<Vec<u8>> {
    let from_store = keyring::Entry::new(STORE, ENTRY).ok().and_then(|e| e.get_password().ok());
    let text = from_store.or_else(|| std::fs::read_to_string(key_file()).ok())?;
    B64.decode(text.trim()).ok()
}

fn store_pkcs8(pkcs8: &[u8]) -> Result<()> {
    let text = B64.encode(pkcs8);
    if keyring::Entry::new(STORE, ENTRY).and_then(|e| e.set_password(&text)).is_ok() {
        return Ok(());
    }
    // No credential store on this computer (some Linux setups): a file only this user can read.
    let path = key_file();
    std::fs::create_dir_all(crate::config::app_dir())?;
    std::fs::write(&path, text)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// This copy's sealing key, if it has one.
pub fn existing_key() -> Option<Ed25519KeyPair> {
    Ed25519KeyPair::from_pkcs8(&load_pkcs8()?).ok()
}

/// This copy's sealing key, made the first time it's needed.
pub fn key() -> Result<Ed25519KeyPair> {
    if let Some(k) = existing_key() {
        return Ok(k);
    }
    let rng = ring::rand::SystemRandom::new();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).map_err(|_| anyhow!("couldn't make a sealing key"))?;
    store_pkcs8(pkcs8.as_ref())?;
    // Read back, so a key that couldn't be kept is never used.
    existing_key().ok_or_else(|| anyhow!("couldn't keep the sealing key"))
}

pub fn public_b64(key: &Ed25519KeyPair) -> String {
    B64.encode(key.public_key().as_ref())
}

pub fn sign(key: &Ed25519KeyPair, text: &str) -> String {
    B64.encode(key.sign(text.as_bytes()).as_ref())
}

/// Whether `signature_b64` is `public_b64`'s signature of `text` (both base64).
pub fn verify(text: &str, signature_b64: &str, public_b64: &str) -> bool {
    let (Ok(sig), Ok(key)) = (B64.decode(signature_b64), B64.decode(public_b64)) else { return false };
    verify_bytes(text.as_bytes(), &sig, &key)
}

/// Whether `sig` is the Ed25519 signature of `message` by the public key `key`: a 32-byte key and
/// a 64-byte signature, checked by ring. Every Ed25519 check in Panoram goes through here (seals,
/// receipts, release lists, widgets).
pub fn verify_bytes(message: &[u8], sig: &[u8], key: &[u8]) -> bool {
    key.len() == 32 && sig.len() == 64 && ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key).verify(message, sig).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seals_check_out_only_unchanged() {
        let rng = ring::rand::SystemRandom::new();
        let pair = Ed25519KeyPair::from_pkcs8(Ed25519KeyPair::generate_pkcs8(&rng).unwrap().as_ref()).unwrap();
        let sig = sign(&pair, "hello");
        assert!(verify("hello", &sig, &public_b64(&pair)));
        assert!(!verify("hellO", &sig, &public_b64(&pair)));
        assert!(!verify("hello", "not base64!", &public_b64(&pair)));
        assert!(!verify("hello", &sig, "AAAA"));
        let raw = B64.decode(&sig).unwrap();
        let key = B64.decode(public_b64(&pair)).unwrap();
        assert!(verify_bytes(b"hello", &raw, &key));
        assert!(!verify_bytes(b"hello", &raw[..63], &key));
        assert!(!verify_bytes(b"hello", &raw, &key[..31]));
    }
}
