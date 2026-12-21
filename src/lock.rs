//! Locking data to Projord's public key, so only Projord's services can open it: what waits on
//! this computer to be sent (the recording of an agreement answer, Training Program recordings)
//! is locked before anything is written, and the plain data only ever exists in memory.
//!
//! A standard hybrid scheme, all from `ring`: a one-time X25519 key agreed with Projord's key,
//! HKDF-SHA256 (salt = one-time public key || Projord's public key, info = "projord-lock-v1|" and
//! the key id), then AES-256-GCM with a random nonce and the caller's associated data. The result,
//! base64: one-time public key (32 bytes) || nonce (12) || ciphertext and tag. Opened by
//! cloud/shared/lock.js `open`.
//!
//! What it protects: the data from other programs and from anyone reading the file while it
//! waits. It proves nothing about who made it: anyone can lock data to a public key. Projord's
//! services still check what they open.

use anyhow::{anyhow, Result};
use base64::Engine as _;
use ring::rand::SecureRandom as _;

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

/// Projord's public keys (X25519, base64), by key id. Data is locked to [`KEY_ID`]; the private
/// halves exist only as the services' secret AUDIO_KEYS (JSON: key id -> private JWK).
///
/// LAUNCH: "dev-1" is a development key (its private half is only in a developer's
/// cloud/agreement/.dev.vars). Before release the owner makes Projord's own key (steps in
/// cloud/shared/lock.js), adds it here as "p1", sets KEY_ID to it and removes "dev-1".
pub const PUBLIC_KEYS: &[(&str, &str)] = &[("dev-1", "nZnooLKINNSZ4UBHF6pRTyzyHZHHp5/eteKyjUWjX0c=")];

/// The key id data is locked to now. Raised when Projord's key is replaced (the services keep
/// the old private key while copies that use it may still send).
pub const KEY_ID: &str = "dev-1";

/// Locks `plain` to Projord's current key, bound to `aad` (the same `aad` is needed to open it).
pub fn seal(plain: &[u8], aad: &[u8]) -> Result<String> {
    let public = PUBLIC_KEYS.iter().find(|(k, _)| *k == KEY_ID).map(|(_, p)| *p).ok_or_else(|| anyhow!("unknown key id"))?;
    seal_to(plain, aad, KEY_ID, public)
}

/// [`seal`] to a given key (tests).
pub fn seal_to(plain: &[u8], aad: &[u8], kid: &str, public_b64: &str) -> Result<String> {
    use ring::{aead, agreement, hkdf};
    let fail = |_| anyhow!("couldn't lock the data");
    let projord = B64.decode(public_b64)?;
    if projord.len() != 32 {
        return Err(anyhow!("bad public key"));
    }
    let rng = ring::rand::SystemRandom::new();
    let mine = agreement::EphemeralPrivateKey::generate(&agreement::X25519, &rng).map_err(fail)?;
    let mine_pub = mine.compute_public_key().map_err(fail)?.as_ref().to_vec();
    let mut salt = mine_pub.clone();
    salt.extend_from_slice(&projord);
    let info = format!("projord-lock-v1|{kid}");
    let key = agreement::agree_ephemeral(mine, &agreement::UnparsedPublicKey::new(&agreement::X25519, &projord), |shared| {
        let info = [info.as_bytes()];
        hkdf::Salt::new(hkdf::HKDF_SHA256, &salt).extract(shared).expand(&info, &aead::AES_256_GCM).map(aead::UnboundKey::from)
    })
    .map_err(fail)?
    .map_err(fail)?;
    let mut nonce = [0u8; 12];
    rng.fill(&mut nonce).map_err(fail)?;
    let mut buf = plain.to_vec();
    aead::LessSafeKey::new(key)
        .seal_in_place_append_tag(aead::Nonce::assume_unique_for_key(nonce), aead::Aad::from(aad), &mut buf)
        .map_err(fail)?;
    let mut out = mine_pub;
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&buf);
    Ok(B64.encode(out))
}

/// Whether `locked` has the shape of locked data of at most `max_plain` bytes (only Projord can
/// open it to check more).
pub fn looks_sealed(locked: &str, max_plain: usize) -> bool {
    let max = max_plain + 32 + 12 + 16;
    locked.len() <= max.div_ceil(3) * 4 && B64.decode(locked).is_ok_and(|b| b.len() > 32 + 12 + 16 && b.len() <= max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locked_data_hides_what_it_holds() {
        let wav = crate::agreement::wav_16k(&vec![0.25f32; 16_000]);
        let locked = seal(&wav, b"context").unwrap();
        let bytes = B64.decode(&locked).unwrap();
        assert_eq!(bytes.len(), 32 + 12 + wav.len() + 16);
        assert!(!bytes.windows(4).any(|w| w == b"RIFF" || w == b"WAVE"));
        assert!(looks_sealed(&locked, wav.len()));
        assert!(!looks_sealed(&locked, wav.len() - 1));
        assert!(!looks_sealed("not base64!", 1000));
        // A one-time key each time: the same data never locks the same way twice.
        assert_ne!(locked, seal(&wav, b"context").unwrap());
        assert!(seal_to(&wav, b"", "x", "AAAA").is_err());
        assert!(PUBLIC_KEYS.iter().any(|(k, _)| *k == KEY_ID));
    }

    /// Writes cloud/agreement/fixtures/locked-audio.json for the services' tests (node test.mjs):
    /// a recording locked by this code to the committed test key. Run when the scheme changes:
    /// cargo test --profile quick write_lock_fixture -- --ignored
    #[test]
    #[ignore]
    fn write_lock_fixture() {
        use sha2::Digest as _;
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("cloud/agreement/fixtures");
        let key: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("test-key.json")).unwrap()).unwrap();
        let wav = crate::agreement::wav_16k(&(0..16_000).map(|i| ((i as f32) / 40.0).sin() * 0.3).collect::<Vec<_>>());
        let sha: String = sha2::Sha256::digest(&wav).iter().map(|b| format!("{b:02x}")).collect();
        let aad = crate::agreement::audio_aad("test-1", &sha);
        let locked = seal_to(&wav, aad.as_bytes(), "test-1", key["public"].as_str().unwrap()).unwrap();
        let out = serde_json::json!({ "kid": "test-1", "audio_sha256": sha, "audio_locked": locked, "wav_b64": B64.encode(&wav) });
        std::fs::write(dir.join("locked-audio.json"), serde_json::to_string_pretty(&out).unwrap() + "\n").unwrap();
    }
}
