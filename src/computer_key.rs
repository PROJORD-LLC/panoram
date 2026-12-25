//! This computer's key: an ECDSA P-256 key pair made once, which signs Projord's challenges so the
//! computer can make its Projord account and sign in to it again with nothing typed (account.rs).
//! Only the public key leaves the computer, as SPKI DER in base64url; the private key is never
//! exported, written to a file or logged.
//!
//! Where the private key lives:
//! - Windows: the computer's TPM, through the Microsoft Platform Crypto Provider, or where there's
//!   no usable TPM, the Microsoft Software Key Storage Provider (kept by Windows for this user, not
//!   exportable). Either way the key is used through Windows, never read by Panoram.
//! - macOS and Linux: the system's credential store (the login keychain, the Secret Service),
//!   under Panoram's name, read only to sign.
//!
//! Signatures are ECDSA P-256 with SHA-256 over the challenge's UTF-8 bytes, as 64 bytes (r then s,
//! IEEE P1363), in base64url.

use anyhow::{anyhow, Result};
use base64::Engine as _;

/// The DER header of a P-256 public key in SubjectPublicKeyInfo form, before the 65-byte point.
const SPKI_P256: [u8; 26] = [
    0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01,
    0x07, 0x03, 0x42, 0x00,
];

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// SPKI DER for an uncompressed P-256 point (0x04, then x and y).
fn spki(point: &[u8]) -> Result<Vec<u8>> {
    if point.len() != 65 || point[0] != 4 {
        return Err(anyhow!("not a P-256 public key"));
    }
    Ok([&SPKI_P256[..], point].concat())
}

/// This computer's public key (SPKI DER, base64url), making the key first if there's none.
pub fn public_key() -> Result<String> {
    Ok(b64(&spki(&imp::public_point(true)?)?))
}

/// Whether this computer has its key.
pub fn exists() -> bool {
    imp::public_point(false).is_ok()
}

/// Signs `challenge` with this computer's key: base64url of the 64-byte P1363 signature.
pub fn sign(challenge: &str) -> Result<String> {
    let sig = imp::sign(challenge.as_bytes())?;
    if sig.len() != 64 {
        return Err(anyhow!("the key store gave a signature Panoram doesn't understand"));
    }
    Ok(b64(&sig))
}

/// Makes a key under a name of its own, signs with it, checks the signature, and deletes it:
/// `Panoram --computer-key-check`, for this computer's key store. This computer's own key isn't
/// touched.
pub fn check() -> Result<Vec<String>> {
    imp::use_check_name();
    let mut out = vec![];
    delete();
    let public = public_key()?;
    out.push(format!("made in: {}", store_kind().unwrap_or("nowhere")));
    out.push(format!("same key again: {}", public_key()? == public));
    let sig = sign("challenge")?;
    let d = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let spki = d.decode(&public)?;
    let key = ring::signature::UnparsedPublicKey::new(&ring::signature::ECDSA_P256_SHA256_FIXED, &spki[SPKI_P256.len()..]);
    out.push(format!("signature checks out: {}", key.verify(b"challenge", &d.decode(&sig)?).is_ok()));
    out.push(format!("wrong text refused: {}", key.verify(b"challengf", &d.decode(&sig)?).is_err()));
    delete();
    out.push(format!("deleted: {}", !exists()));
    Ok(out)
}

/// Deletes this computer's key (fine if there's none): for a key Projord no longer knows.
pub fn delete() {
    imp::delete();
}

/// Where the key is kept, for logs and Pano's facts: "the TPM", "Windows' key storage", "the
/// keychain" or "the Secret Service". None when there's no key.
pub fn store_kind() -> Option<&'static str> {
    imp::store_kind()
}

// --- Windows: NCrypt (TPM first) -------------------------------------------------------------------

#[cfg(all(windows, not(test)))]
mod imp {
    use anyhow::{anyhow, Result};
    use windows_sys::Win32::Foundation::{NTE_BAD_KEYSET, NTE_NO_KEY};
    use windows_sys::Win32::Security::Cryptography::{
        NCryptCreatePersistedKey, NCryptDeleteKey, NCryptExportKey, NCryptFinalizeKey, NCryptFreeObject, NCryptOpenKey,
        NCryptOpenStorageProvider, NCryptSignHash, BCRYPT_ECCPUBLIC_BLOB, BCRYPT_ECDSA_P256_ALGORITHM, BCRYPT_ECDSA_PUBLIC_P256_MAGIC,
        MS_KEY_STORAGE_PROVIDER, MS_PLATFORM_CRYPTO_PROVIDER, NCRYPT_KEY_HANDLE, NCRYPT_PROV_HANDLE, NCRYPT_SILENT_FLAG,
    };
    use windows_sys::core::PCWSTR;

    static CHECK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// A name of its own for the key check (`super::check`).
    pub fn use_check_name() {
        CHECK.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// The key's name in Windows' key storage, for this user.
    fn name() -> Vec<u16> {
        let name = if CHECK.load(std::sync::atomic::Ordering::Relaxed) { "Panoram computer key check" } else { "Panoram computer key" };
        name.encode_utf16().chain(std::iter::once(0)).collect()
    }

    struct Handle(usize);
    impl Drop for Handle {
        fn drop(&mut self) {
            if self.0 != 0 {
                // SAFETY: a handle NCrypt gave, freed once.
                unsafe { NCryptFreeObject(self.0) };
            }
        }
    }

    fn provider(which: PCWSTR) -> Option<Handle> {
        let mut h: NCRYPT_PROV_HANDLE = 0;
        // SAFETY: `which` is a NUL-terminated provider name from windows-sys; `h` is written on success.
        let r = unsafe { NCryptOpenStorageProvider(&mut h, which, 0) };
        (r == 0).then_some(Handle(h))
    }

    /// The TPM provider first, then the software one.
    const PROVIDERS: [(PCWSTR, &str); 2] = [(MS_PLATFORM_CRYPTO_PROVIDER, "the TPM"), (MS_KEY_STORAGE_PROVIDER, "Windows' key storage")];

    /// The existing key and where it is.
    fn open() -> Option<(Handle, &'static str)> {
        let name = name();
        for (which, kind) in PROVIDERS {
            let Some(p) = provider(which) else { continue };
            let mut k: NCRYPT_KEY_HANDLE = 0;
            // SAFETY: valid provider handle, NUL-terminated name; `k` is written on success.
            let r = unsafe { NCryptOpenKey(p.0, &mut k, name.as_ptr(), 0, NCRYPT_SILENT_FLAG) };
            if r == 0 {
                return Some((Handle(k), kind));
            }
        }
        None
    }

    /// Makes the key: in the TPM when it takes one, else in the software provider. Not exportable
    /// (NCrypt's default), and no prompt.
    fn create() -> Result<(Handle, &'static str)> {
        let name = name();
        let mut last = 0;
        for (which, kind) in PROVIDERS {
            let Some(p) = provider(which) else { continue };
            let mut k: NCRYPT_KEY_HANDLE = 0;
            // SAFETY: valid provider handle and NUL-terminated strings; `k` is written on success.
            let r = unsafe { NCryptCreatePersistedKey(p.0, &mut k, BCRYPT_ECDSA_P256_ALGORITHM, name.as_ptr(), 0, 0) };
            if r != 0 {
                last = r;
                continue;
            }
            let key = Handle(k);
            // SAFETY: a key handle just created and not yet finalized.
            let r = unsafe { NCryptFinalizeKey(key.0, NCRYPT_SILENT_FLAG) };
            if r == 0 {
                return Ok((key, kind));
            }
            last = r;
            // A half-made key isn't left behind: deleting it frees the handle too.
            let h = key.0;
            std::mem::forget(key);
            // SAFETY: the unfinalized key's own handle, freed by this call.
            unsafe { NCryptDeleteKey(h, 0) };
        }
        Err(anyhow!("Windows couldn't make this computer's key (error {last:#x})"))
    }

    fn opened(make: bool) -> Result<(Handle, &'static str)> {
        match open() {
            Some(k) => Ok(k),
            None if make => create(),
            None => Err(anyhow!("this computer has no key yet")),
        }
    }

    pub fn public_point(make: bool) -> Result<Vec<u8>> {
        let (key, _) = opened(make)?;
        let mut blob = vec![0u8; 8 + 64];
        let mut len = 0u32;
        // SAFETY: valid key handle; the buffer is as long as the length given.
        let r = unsafe {
            NCryptExportKey(key.0, 0, BCRYPT_ECCPUBLIC_BLOB, std::ptr::null(), blob.as_mut_ptr(), blob.len() as u32, &mut len, 0)
        };
        if r != 0 || len != 72 {
            return Err(anyhow!("Windows couldn't give this computer's public key (error {r:#x})"));
        }
        // BCRYPT_ECCKEY_BLOB: magic, key length, then x and y.
        let magic = u32::from_le_bytes([blob[0], blob[1], blob[2], blob[3]]);
        let size = u32::from_le_bytes([blob[4], blob[5], blob[6], blob[7]]);
        if magic != BCRYPT_ECDSA_PUBLIC_P256_MAGIC || size != 32 {
            return Err(anyhow!("Windows gave a public key Panoram doesn't understand"));
        }
        Ok([&[4u8][..], &blob[8..72]].concat())
    }

    pub fn sign(message: &[u8]) -> Result<Vec<u8>> {
        let (key, _) = opened(false)?;
        let digest = ring::digest::digest(&ring::digest::SHA256, message);
        let mut sig = vec![0u8; 64];
        let mut len = 0u32;
        // SAFETY: valid key handle; the digest and signature buffers are as long as the lengths given.
        let r = unsafe {
            NCryptSignHash(key.0, std::ptr::null(), digest.as_ref().as_ptr(), 32, sig.as_mut_ptr(), sig.len() as u32, &mut len, NCRYPT_SILENT_FLAG)
        };
        if r != 0 {
            return Err(anyhow!("Windows couldn't sign with this computer's key (error {r:#x})"));
        }
        sig.truncate(len as usize);
        Ok(sig)
    }

    pub fn delete() {
        if let Some((key, _)) = open() {
            let h = key.0;
            std::mem::forget(key);
            // SAFETY: the key's own handle, freed by this call.
            let r = unsafe { NCryptDeleteKey(h, 0) };
            if r != 0 && r != NTE_BAD_KEYSET && r != NTE_NO_KEY {
                crate::logs::append("computer key", &format!("couldn't delete the key (error {r:#x})"));
            }
        }
    }

    pub fn store_kind() -> Option<&'static str> {
        open().map(|(_, kind)| kind)
    }
}

// --- macOS, Linux, and tests: the credential store -------------------------------------------------

#[cfg(any(not(windows), test))]
mod imp {
    use anyhow::{anyhow, Result};
    use base64::Engine as _;
    use ring::signature::{EcdsaKeyPair, KeyPair, ECDSA_P256_SHA256_FIXED_SIGNING};

    static CHECK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// A name of its own for the key check (`super::check`).
    pub fn use_check_name() {
        CHECK.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// The credential store entry holding the private key (PKCS#8, base64).
    fn entry() -> &'static str {
        if CHECK.load(std::sync::atomic::Ordering::Relaxed) {
            "computer-key-check"
        } else {
            "computer-key"
        }
    }

    fn pair(make: bool) -> Result<EcdsaKeyPair> {
        let rng = ring::rand::SystemRandom::new();
        let b64 = base64::engine::general_purpose::STANDARD;
        let stored = crate::vault::get(entry()).map_err(|e| anyhow!("this computer's credential store isn't available ({e})"))?;
        let pkcs8 = match stored {
            Some(s) => b64.decode(s.trim()).map_err(|_| anyhow!("this computer's key can't be read"))?,
            None if make => {
                let doc = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).map_err(|_| anyhow!("couldn't make this computer's key"))?;
                crate::vault::set(entry(), &b64.encode(doc.as_ref())).map_err(|e| anyhow!("couldn't keep this computer's key ({e})"))?;
                doc.as_ref().to_vec()
            }
            None => return Err(anyhow!("this computer has no key yet")),
        };
        EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &pkcs8, &rng).map_err(|_| anyhow!("this computer's key can't be read"))
    }

    pub fn public_point(make: bool) -> Result<Vec<u8>> {
        Ok(pair(make)?.public_key().as_ref().to_vec())
    }

    pub fn sign(message: &[u8]) -> Result<Vec<u8>> {
        let rng = ring::rand::SystemRandom::new();
        Ok(pair(false)?.sign(&rng, message).map_err(|_| anyhow!("couldn't sign with this computer's key"))?.as_ref().to_vec())
    }

    pub fn delete() {
        let _ = crate::vault::delete(entry());
    }

    pub fn store_kind() -> Option<&'static str> {
        crate::vault::get(entry()).ok().flatten().map(|_| if cfg!(target_os = "macos") { "the keychain" } else { "the Secret Service" })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn verify(public_b64: &str, message: &str, sig_b64: &str) -> bool {
        let d = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        let spki = d.decode(public_b64).unwrap();
        assert_eq!(&spki[..26], &SPKI_P256[..], "SPKI header");
        let key = ring::signature::UnparsedPublicKey::new(&ring::signature::ECDSA_P256_SHA256_FIXED, &spki[26..]);
        key.verify(message.as_bytes(), &d.decode(sig_b64).unwrap()).is_ok()
    }

    /// Made once and kept; the public key is SPKI DER; signatures are P1363 and verify; deleting
    /// leaves no key.
    #[test]
    fn makes_signs_and_deletes() {
        crate::vault::reset_session();
        crate::vault::store::set_available(true);
        delete();
        assert!(!exists());
        assert!(sign("x").is_err(), "nothing to sign with yet");
        let public = public_key().unwrap();
        assert!(exists());
        assert_eq!(public_key().unwrap(), public, "made once");
        assert_eq!(base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(&public).unwrap().len(), 91);
        let sig = sign("challenge-123").unwrap();
        assert_eq!(base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(&sig).unwrap().len(), 64);
        assert!(verify(&public, "challenge-123", &sig));
        assert!(!verify(&public, "challenge-124", &sig));
        delete();
        assert!(!exists());
    }
}
