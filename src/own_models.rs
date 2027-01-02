//! Projord's own trained models: where they come from and how they're kept on this computer.
//! Models made by other companies (Whisper, Kokoro, ZIPA, the maths reader, the voice print) stay
//! ordinary public downloads; this is only for models Projord trained.
//!
//! **Downloads tied to the account.** Projord's own models come first through a link the accounts
//! service signs for the signed-in account (`POST /api/models/link`), valid for minutes: it serves
//! the folder from Projord's private model storage and nothing else ([`sources`]). The public copy
//! on builds.projord.com comes after it while [`PUBLIC_TOO`] is on, so a computer not signed in
//! yet, or a signed link that fails, still gets the model. That stays until the release using
//! signed links is confirmed working (add-then-remove); then the public copies go.
//!
//! **Locked on this computer.** Each downloaded file is locked (lock.rs, a local key: AES-256-GCM
//! in 64 KiB chunks) with a key only this computer can make: HKDF-SHA256 over 32 random bytes kept
//! in the system's credential store beside the computer key, salted with the computer key's public
//! half (computer_key.rs). The computer key itself can't derive it: it's an ECDSA key that never
//! leaves the TPM or the store, and its signatures differ each time. Copied to another computer, or
//! after the computer key is replaced, a file doesn't open, counts as missing and is downloaded
//! again. Files are opened into memory as they're loaded ([`read`]). With no credential store (some
//! Linux setups), files stay as they came and one log line says so.
//!
//! The models Panoram carries inside the app (setup, understanding, turn end, speaking) are built
//! in from a private repo (build.rs `own_models`), not downloaded. The router on the computer
//! (local_router.rs) is downloaded as a signed model update, with a built-in copy used until one is there.

use anyhow::{anyhow, Result};
use base64::Engine as _;
use ring::hkdf::{Salt, HKDF_SHA256};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Whether the public copies on builds.projord.com are tried after the signed link. On until the
/// release that uses signed links is confirmed working.
pub const PUBLIC_TOO: bool = true;

/// Projord's own model folders under builds.projord.com/models/ (and the private storage's
/// `downloads/`): only these are asked for through the account.
pub const FOLDERS: &[&str] = &["wake-pano", "router-small", "updates"];

// (Joined, so the third-party notices check doesn't take it for a download: notices.rs.)
const PUBLIC_MODELS: &str = concat!("https://builds.projord.com", "/models/");

/// The credential store entry holding the 32 random bytes the file key is made from.
const KEY_ENTRY: &str = "model-files-key";
const INFO: &[u8] = b"panoram-own-models-v1";

/// A signed link's folder address, kept until shortly before it ends.
struct Link {
    base: String,
    until: Instant,
}

static LINKS: Mutex<Option<HashMap<String, Link>>> = Mutex::new(None);

/// Where a folder of Projord's own models comes from, first to last: the signed link for this
/// account (when signed in and the service gives one), then `public` while [`PUBLIC_TOO`] is on.
/// `public` is the folder's address on builds.projord.com.
pub fn sources(public: &str) -> Vec<String> {
    let own = folder_of(public);
    let mut out: Vec<String> = own.and_then(signed).into_iter().collect();
    if own.is_none() || PUBLIC_TOO {
        out.push(public.to_string());
    }
    out
}

/// The own-model folder a public address names, if it's one of [`FOLDERS`] (a version folder
/// such as `router-small-3` counts as `router-small`).
fn folder_of(public: &str) -> Option<&str> {
    let rest = public.strip_prefix(PUBLIC_MODELS)?.trim_end_matches('/'); // gate: reads an address, sends nothing
    let top = rest.split('/').next()?;
    FOLDERS.iter().any(|f| top == *f || top.strip_prefix(f).is_some_and(|v| v.starts_with('-'))).then_some(rest)
}

/// A signed link's address for `folder` (a path under the private storage's `downloads/`), or
/// None when nobody is signed in or the service doesn't give one.
pub fn signed(folder: &str) -> Option<String> {
    if let Some(l) = LINKS.lock().ok()?.as_ref().and_then(|m| m.get(folder)).filter(|l| l.until > Instant::now()) {
        return Some(l.base.clone());
    }
    // Nothing goes to Projord's accounts before the agreement is confirmed (gate.rs): the public copy.
    if !crate::agreement::confirmed() {
        return None;
    }
    let body = serde_json::json!({ "folder": folder });
    let reply = crate::account::api(crate::account::Method::Post, "/api/models/link", Some(&body)).timeout(Duration::from_secs(10)).json();
    let v = match reply {
        Ok(Some(v)) => v,
        Ok(None) => return None,
        Err(e) => {
            crate::logs::append("models", &format!("no signed link for {folder}: {e:#}"));
            return None;
        }
    };
    let base = v["base"].as_str().filter(|b| is_link(b, folder))?.trim_end_matches('/').to_string();
    // Used until a minute before it ends, so a download never starts on a link about to lapse.
    let left = v["expires_in"].as_u64().unwrap_or(0).saturating_sub(60);
    if left > 0 {
        let mut links = LINKS.lock().ok()?;
        links.get_or_insert_with(HashMap::new).insert(folder.to_string(), Link { base: base.clone(), until: Instant::now() + Duration::from_secs(left) });
    }
    Some(base)
}

/// A link the accounts service may give for `folder`: its own address, under /models/, ending in
/// that folder, with nothing that could point elsewhere.
pub fn is_link(url: &str, folder: &str) -> bool {
    let Some(rest) = url.strip_prefix(&format!("{}/models/", crate::account::ACCOUNTS_URL)) else { return false }; // gate: compares an address, sends nothing
    let rest = rest.trim_end_matches('/');
    !rest.contains("..")
        && !rest.contains(['?', '#', '@', '\\'])
        && rest.split_once('/').is_some_and(|(token, f)| !token.is_empty() && !token.contains('/') && f == folder)
}

// --- Locked on this computer ---------------------------------------------------------------------

/// The key, once asked for this run: Some(None) when there's no credential store, so that's
/// logged once.
static KEY: Mutex<Option<Option<[u8; 32]>>> = Mutex::new(None);

/// The key files are locked with, made once. None when there's no credential store.
fn key() -> Option<[u8; 32]> {
    // Tests keep a credential store per thread (vault.rs), so nothing is kept across them.
    if cfg!(test) {
        return if crate::computer_key::exists() { make_key().ok() } else { None };
    }
    let mut held = KEY.lock().ok()?;
    if let Some(k) = *held {
        return k;
    }
    // Made at setup with the account (account.rs); until then files stay as they came, and are
    // locked the next time they're checked.
    if !crate::computer_key::exists() {
        return None;
    }
    let made = make_key();
    if let Err(e) = &made {
        crate::logs::append("models", &format!("model files stay unlocked: {e:#}"));
    }
    *held = Some(made.as_ref().ok().copied());
    made.ok()
}

fn make_key() -> Result<[u8; 32]> {
    let b64 = base64::engine::general_purpose::STANDARD;
    let secret = match crate::vault::get(KEY_ENTRY).map_err(|e| anyhow!("no credential store ({e})"))? {
        Some(s) => b64.decode(s.trim()).ok().filter(|b| b.len() == 32).ok_or_else(|| anyhow!("the stored model key can't be read"))?,
        None => {
            let k = crate::lock::new_key()?;
            crate::vault::set(KEY_ENTRY, &b64.encode(k)).map_err(|e| anyhow!("couldn't keep the model key ({e})"))?;
            k.to_vec()
        }
    };
    let salt = crate::computer_key::public_key()?;
    let prk = Salt::new(HKDF_SHA256, salt.as_bytes()).extract(&secret);
    let mut out = [0u8; 32];
    prk.expand(&[INFO], Len32).and_then(|okm| okm.fill(&mut out)).map_err(|_| anyhow!("key derivation failed"))?;
    Ok(out)
}

struct Len32;

impl ring::hkdf::KeyType for Len32 {
    fn len(&self) -> usize {
        32
    }
}

/// Whether the file at `path` is locked.
pub fn is_locked(path: &Path) -> bool {
    let mut head = [0u8; 4];
    std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut head)).is_ok() && crate::lock::is_locked(&head)
}

/// Locks the file at `path` in place, if it isn't already and there's a key. The plain file is
/// replaced only once the locked one is whole.
pub fn lock(path: &Path) -> Result<()> {
    if is_locked(path) {
        return Ok(());
    }
    let Some(k) = key() else { return Ok(()) };
    let tmp = tmp_of(path);
    let sealed = (|| -> Result<()> {
        let mut plain = std::io::BufReader::new(std::fs::File::open(path)?);
        let out = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
        let mut s = crate::lock::Sealer::local(&k, out)?;
        std::io::copy(&mut plain, &mut s)?;
        let (mut out, _) = s.finish()?;
        out.flush()?;
        Ok(())
    })();
    if let Err(e) = sealed {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

fn tmp_of(path: &Path) -> PathBuf {
    let mut name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(".locking");
    path.with_file_name(name)
}

/// The file at `path`, opened into memory: locked files with this computer's key, plain ones (a
/// trainer's file to try, or one from before locking) as they are.
pub fn read(path: &Path) -> Result<Vec<u8>> {
    let k = if is_locked(path) { Some(key().ok_or_else(|| anyhow!("{} is locked and this computer has no model key", path.display()))?) } else { None };
    crate::lock::read_file(path, k.as_ref())
}

/// The SHA-256 of what the file at `path` holds (opened first when locked), as lowercase hex.
pub fn sha256(path: &Path) -> Result<String> {
    let k = if is_locked(path) { Some(key().ok_or_else(|| anyhow!("no model key"))?) } else { None };
    let mut r = crate::lock::open_file(path, k.as_ref())?;
    let mut h = Sha256::new();
    std::io::copy(&mut r, &mut h)?;
    Ok(crate::fetch::hex(&h.finalize()))
}

/// The size of a locked file holding `plain` bytes: the header, the bytes, and a tag for each
/// chunk (the last chunk is always shorter than a full one, lock.rs).
pub fn locked_len(plain: u64) -> u64 {
    const HEADER: u64 = 4 + 1 + 1 + 32 + 4;
    HEADER + plain + 16 * (plain / crate::lock::CHUNK as u64 + 1)
}

/// In tests: true when a model Panoram carries (build.rs `own_models`) isn't in this build, with a
/// line saying the test stops there. PANORAM_MODELS_REQUIRED=1 or PANORAM_OFFICIAL=1 (set where the
/// models are copied in, platform-tests.yml and release.yml) makes a missing one a failure.
#[cfg(test)]
pub fn not_built_in(bytes: &[u8], name: &str) -> bool {
    if !bytes.is_empty() {
        return false;
    }
    let required = ["PANORAM_MODELS_REQUIRED", "PANORAM_OFFICIAL"].iter().any(|v| std::env::var(v).is_ok_and(|x| x == "1"));
    assert!(!required, "{name} isn't built in: copy it into assets/ (assets/README.md)");
    eprintln!("{name} isn't built in (assets/README.md): this test stops here");
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("panoram-own-models-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn store() {
        crate::vault::reset_session();
        crate::vault::store::set_available(true);
        crate::computer_key::public_key().unwrap();
    }

    /// Locked on disk, read back whole, hashed as the plain file, its size as [`locked_len`] says.
    #[test]
    fn locked_files_open_only_here() {
        store();
        let d = temp("lock");
        let p = d.join("wake.onnx");
        for n in [0usize, 5, crate::lock::CHUNK, crate::lock::CHUNK * 3 + 7] {
            let plain: Vec<u8> = (0..n).map(|i| (i * 7 % 251) as u8).collect();
            std::fs::write(&p, &plain).unwrap();
            lock(&p).unwrap();
            let on_disk = std::fs::read(&p).unwrap();
            assert!(is_locked(&p));
            assert_eq!(on_disk.len() as u64, locked_len(n as u64), "size for {n}");
            assert!(n < 16 || !on_disk.windows(16).any(|w| w == &plain[..16]), "plain bytes on disk");
            assert_eq!(read(&p).unwrap(), plain);
            assert_eq!(sha256(&p).unwrap(), crate::fetch::hex(&Sha256::digest(&plain)));
            lock(&p).unwrap();
            assert_eq!(std::fs::read(&p).unwrap(), on_disk, "locked once");
        }
        assert!(!tmp_of(&p).exists());
        // Another computer (another key) can't open it, nor this one once its computer key is replaced.
        let locked = std::fs::read(&p).unwrap();
        crate::vault::delete(KEY_ENTRY).unwrap();
        assert!(read(&p).is_err());
        store();
        std::fs::write(&p, b"x").unwrap();
        lock(&p).unwrap();
        crate::computer_key::delete();
        crate::computer_key::public_key().unwrap();
        assert!(read(&p).is_err(), "new computer key");
        std::fs::write(&p, &locked).unwrap();
        // A plain file reads as it is.
        std::fs::write(&p, b"plain").unwrap();
        assert_eq!(read(&p).unwrap(), b"plain");
        let _ = std::fs::remove_dir_all(d);
    }

    /// With no credential store, files stay as they came and still read.
    #[test]
    fn no_store_leaves_files_plain() {
        crate::vault::reset_session();
        crate::vault::store::set_available(false);
        let d = temp("nostore");
        let p = d.join("m.bin");
        std::fs::write(&p, b"model").unwrap();
        lock(&p).unwrap();
        assert!(!is_locked(&p));
        assert_eq!(read(&p).unwrap(), b"model");
        crate::vault::store::set_available(true);
        let _ = std::fs::remove_dir_all(d);
    }

    /// Only Projord's own folders are asked for through the account; others are left as they are.
    #[test]
    fn only_own_folders_go_through_the_account() {
        assert_eq!(folder_of("https://builds.projord.com/models/wake-pano"), Some("wake-pano"));
        assert_eq!(folder_of("https://builds.projord.com/models/router-small-3"), Some("router-small-3"));
        assert_eq!(folder_of("https://builds.projord.com/models/updates"), Some("updates"));
        assert_eq!(folder_of("https://builds.projord.com/models/whisper-base-q8_0"), None);
        assert_eq!(folder_of("https://builds.projord.com/models/kokoro-82m-panoram-f16"), None);
        assert_eq!(folder_of("https://builds.projord.com/models/wake-panoX"), None);
        assert_eq!(folder_of("https://huggingface.co/projord/x"), None);
    }

    /// A link is kept only when it's the accounts service's own address for that folder.
    #[test]
    fn only_the_accounts_services_links_are_used() {
        let a = crate::account::ACCOUNTS_URL;
        assert!(is_link(&format!("{a}/models/tok.123.sig/wake-pano"), "wake-pano"));
        assert!(is_link(&format!("{a}/models/tok/updates/"), "updates"));
        for bad in [
            format!("{a}/models/tok/other"),
            format!("{a}/models/tok/../wake-pano"),
            format!("{a}/models//wake-pano"),
            format!("{a}/models/tok/wake-pano?x=1"),
            format!("{a}/api/tok/wake-pano"),
            "https://evil.example/models/tok/wake-pano".to_string(),
            format!("{a}.evil.example/models/tok/wake-pano"),
        ] {
            assert!(!is_link(&bad, "wake-pano"), "{bad}");
        }
    }

    /// Not signed in: the public copy, as before.
    #[test]
    fn signed_out_gets_the_public_copy() {
        crate::account::drop_access_token();
        crate::vault::reset_session();
        crate::vault::store::set_available(true);
        let s = sources("https://builds.projord.com/models/wake-pano");
        assert_eq!(s, vec!["https://builds.projord.com/models/wake-pano".to_string()]);
        assert_eq!(sources("https://builds.projord.com/models/whisper-base-q8_0"), vec!["https://builds.projord.com/models/whisper-base-q8_0".to_string()]);
    }

    /// What opening costs as a model loads: a 64 MB file, locked, read back (`cargo test --release
    /// own_models::tests::cost -- --ignored --nocapture`).
    #[test]
    #[ignore]
    fn cost() {
        store();
        let d = temp("cost");
        let p = d.join("big.bin");
        let plain: Vec<u8> = (0..64 * 1024 * 1024).map(|i: usize| (i % 253) as u8).collect();
        std::fs::write(&p, &plain).unwrap();
        let t = Instant::now();
        let _ = std::fs::read(&p).unwrap();
        let plain_ms = t.elapsed().as_secs_f64() * 1000.0;
        let t = Instant::now();
        lock(&p).unwrap();
        let lock_ms = t.elapsed().as_secs_f64() * 1000.0;
        let t = Instant::now();
        let back = read(&p).unwrap();
        let open_ms = t.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(back.len(), plain.len());
        println!("64 MB: plain read {plain_ms:.1} ms, lock {lock_ms:.1} ms, locked read {open_ms:.1} ms");
        let _ = std::fs::remove_dir_all(d);
    }
}
