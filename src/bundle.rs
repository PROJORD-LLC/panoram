//! The full build: the speech model, Pano's voice and its ear for names carried in the download from the website, so
//! Pano hears and speaks at first start, offline. Updates come as the lighter build without
//! them (the same program), and those files download only when their SHA-256 changes (fetch.rs).
//!
//! Where the full build keeps them:
//! - **Windows**: added to the end of Panoram.exe, so it stays one file. Windows runs the program
//!   part as usual and ignores what follows it; Panoram reads it from its own file. At the end:
//!   [`MAGIC`], then where the list of files starts and how long it is. Signing the exe adds its
//!   signature after that, so a signed exe's files end where its signature starts ([`files_end`]).
//! - **macOS**: Panoram.app/Contents/Resources/models (inside the app, so it stays signed).
//! - **Linux**: Panoram/models beside the program in the tar.gz (install.sh copies them to
//!   Panoram's data folder).
//!
//! The folders hold `index.json`, the same list as the Windows one. Files are matched by
//! SHA-256, and copied out to where whisper.rs and voices.rs look (checked as they're copied)
//! the first time they're wanted.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::OnceLock;

/// Marks the end of a Panoram.exe that carries files.
const MAGIC: &[u8; 16] = b"PANORAM-MODELS01";
const TRAILER: u64 = 32;

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Index {
    pub files: Vec<Item>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Item {
    /// Where it goes, under Panoram's models folder ("voice/kokoro.safetensors").
    pub path: String,
    /// Where it starts in Panoram.exe (0 in a folder).
    #[serde(default)]
    pub offset: u64,
    pub size: u64,
    pub sha256: String,
}

/// Where this copy of Panoram keeps its files: in its own exe, or a folder.
enum Store {
    Exe(PathBuf, Index),
    Folder(PathBuf, Index),
}

fn store() -> Option<&'static Store> {
    static STORE: OnceLock<Option<Store>> = OnceLock::new();
    STORE
        .get_or_init(|| {
            let exe = std::env::current_exe().ok()?;
            if let Ok(Some(index)) = read_appended(&exe) {
                return Some(Store::Exe(exe, index));
            }
            let dir = folder(&exe)?;
            let index: Index = serde_json::from_slice(&std::fs::read(dir.join("index.json")).ok()?).ok()?;
            Some(Store::Folder(dir, index))
        })
        .as_ref()
}

/// The folder a Mac app or Linux download keeps its files in, if it has one.
fn folder(exe: &Path) -> Option<PathBuf> {
    let here = exe.parent()?;
    let dirs = [here.join("../Resources/models"), here.join("models")];
    dirs.into_iter().find(|d| d.join("index.json").is_file())
}

/// Where the files carried by an exe end: the end of the file, or where its signature starts when
/// it's signed (the signature's place is in the program's header, and signing first pads the file
/// with up to 7 zeros).
fn files_end(f: &mut std::fs::File, len: u64) -> Result<Vec<u64>> {
    let mut read = |at: u64, n: usize| -> Result<Vec<u8>> {
        let mut b = vec![0u8; n];
        f.seek(SeekFrom::Start(at))?;
        f.read_exact(&mut b)?;
        Ok(b)
    };
    let u32_at = |b: &[u8], i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap_or_default()) as u64;
    let signed = (|| -> Result<Option<u64>> {
        if len < 0x40 || read(0, 2)? != b"MZ" {
            return Ok(None);
        }
        let pe = u32_at(&read(0x3c, 4)?, 0);
        if pe + 24 + 2 > len || read(pe, 4)? != b"PE\0\0" {
            return Ok(None);
        }
        // The data directories follow the optional header's fixed part, 96 bytes for 32-bit
        // programs and 112 for 64-bit; the signature's is the fifth.
        let dirs = match read(pe + 24, 2)?.as_slice() {
            [0x0b, 0x01] => pe + 24 + 96,
            [0x0b, 0x02] => pe + 24 + 112,
            _ => return Ok(None),
        };
        if dirs + 5 * 8 > len {
            return Ok(None);
        }
        let d = read(dirs + 4 * 8, 8)?;
        let (at, size) = (u32_at(&d, 0), u32_at(&d, 4));
        Ok((size > 0 && at + size == len).then_some(at))
    })()?;
    Ok(match signed {
        Some(at) => (at.saturating_sub(7)..=at).rev().collect(),
        None => vec![len],
    })
}

/// The list at the end of an exe that carries files, or None if it carries none.
fn read_appended(exe: &Path) -> Result<Option<Index>> {
    let mut f = std::fs::File::open(exe)?;
    let len = f.metadata()?.len();
    let mut t = [0u8; TRAILER as usize];
    let mut found = None;
    for end in files_end(&mut f, len)? {
        if end < TRAILER {
            continue;
        }
        f.seek(SeekFrom::Start(end - TRAILER))?;
        f.read_exact(&mut t)?;
        if &t[..16] == MAGIC {
            found = Some(end);
            break;
        }
    }
    let Some(len) = found else { return Ok(None) };
    let at = u64::from_le_bytes(t[16..24].try_into()?);
    let n = u64::from_le_bytes(t[24..32].try_into()?);
    if at + n + TRAILER != len || n > 1 << 20 {
        bail!("the list of files at the end of {} is damaged", exe.display());
    }
    f.seek(SeekFrom::Start(at))?;
    let mut list = vec![0u8; n as usize];
    f.read_exact(&mut list)?;
    Ok(Some(serde_json::from_slice(&list)?))
}

/// If this copy of Panoram carries the file with this SHA-256, copies it to `to` (checked as it's
/// copied) and says true.
pub fn copy_out(sha256: &str, to: &Path) -> Result<bool> {
    let Some(store) = store() else { return Ok(false) };
    let (index, open): (&Index, Box<dyn Fn(&Item) -> Result<Box<dyn Read>>>) = match store {
        Store::Exe(exe, index) => (
            index,
            Box::new(move |item: &Item| {
                let mut f = std::fs::File::open(exe)?;
                f.seek(SeekFrom::Start(item.offset))?;
                Ok(Box::new(f.take(item.size)) as Box<dyn Read>)
            }),
        ),
        Store::Folder(dir, index) => (index, Box::new(move |item: &Item| Ok(Box::new(std::fs::File::open(dir.join(&item.path))?) as Box<dyn Read>))),
    };
    let Some(item) = index.files.iter().find(|i| i.sha256.eq_ignore_ascii_case(sha256)) else { return Ok(false) };
    if let Some(d) = to.parent() {
        std::fs::create_dir_all(d)?;
    }
    let mut tmp = to.as_os_str().to_owned();
    tmp.push(".copy");
    let tmp = PathBuf::from(tmp);
    let mut out = std::fs::File::create(&tmp)?;
    let mut h = Sha256::new();
    let mut r = open(item)?;
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = r.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        out.write_all(&buf[..n])?;
    }
    out.sync_all()?;
    drop(out);
    let got: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if !got.eq_ignore_ascii_case(sha256) {
        let _ = std::fs::remove_file(&tmp);
        bail!("{} in the full build isn't the expected file", item.path);
    }
    std::fs::rename(&tmp, to)?;
    crate::logs::append("download", &format!("{} copied from the full build", item.path));
    Ok(true)
}

/// Everything the full build carries: (what, sources, files), with each file's place under
/// `models`.
pub fn contents(models: &Path) -> Vec<(&'static str, Vec<String>, Vec<crate::fetch::File>)> {
    // (Pano's setup model is built into Panoram itself: setup_model.rs.)
    let owned = |s: &[&str]| s.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let mut all = vec![
        ("the speech model", owned(&crate::whisper::SOURCES), crate::whisper::files(&models.join(crate::whisper::DIR))),
        ("Pano's voice", owned(&crate::voices::SOURCES), crate::voices::files(&models.join(crate::voices::DIR))),
        // Hearing how a name is said (phones/), offline from the first start like the rest.
        ("Pano's ear for names", owned(&crate::phones::SOURCES), crate::phones::files(&models.join(crate::phones::DIR))),
    ];
    // The router model that reads setup, once a version is released (router_model.rs).
    if crate::router_model::RELEASE.is_some() {
        all.push(("Pano's setup model", crate::router_model::sources(), crate::router_model::files(models)));
    }
    all
}

/// `Panoram --fetch-models <dir>`: downloads what the full build carries into `dir`, laid out as
/// Panoram's models folder, with `index.json`. The release workflow puts that folder in the Mac
/// app and the Linux download, and adds it to Panoram.exe with [`pack`].
pub fn fetch_into(dir: &Path) -> Result<()> {
    let mut index = Index::default();
    for (what, sources, files) in contents(dir) {
        // The full build carries files as they came: a file locked with this computer's key
        // (own_models.rs) wouldn't open anywhere else.
        let files: Vec<crate::fetch::File> = files.into_iter().map(|mut f| {
            f.locked = false;
            f
        }).collect();
        let sources: Vec<&str> = sources.iter().map(String::as_str).collect();
        crate::fetch::get(what, &sources, &files, &AtomicBool::new(false), &|p| {
            if let Some(n) = p.percent().filter(|n| n % 10 == 0) {
                eprintln!("{what}: {n}%");
            }
        }).with_context(|| format!("downloading {what}"))?;
        for f in files {
            let path = f.to.strip_prefix(dir)?.to_string_lossy().replace('\\', "/");
            let size = std::fs::metadata(&f.to)?.len();
            index.files.push(Item { path, offset: 0, size, sha256: f.sha256 });
        }
    }
    // fetch.rs's own notes aren't part of the build.
    for e in walk(dir)? {
        if e.file_name().is_some_and(|n| n == ".checked.json") {
            std::fs::remove_file(e)?;
        }
    }
    std::fs::write(dir.join("index.json"), serde_json::to_vec_pretty(&index)?)?;
    Ok(())
}

/// `Panoram --bundle-check <dir>`: copies every file the full build should carry out of this
/// copy of Panoram into `dir`, checking each, as a first start would. The release workflow runs
/// it on each full build. Returns how many files and bytes.
pub fn check(dir: &Path) -> Result<(usize, u64)> {
    let (mut n, mut bytes) = (0, 0);
    for (what, _, files) in contents(dir) {
        for f in files {
            if !copy_out(&f.sha256, &f.to)? {
                bail!("this build doesn't carry {} ({what})", f.name);
            }
            n += 1;
            bytes += std::fs::metadata(&f.to)?.len();
        }
    }
    Ok((n, bytes))
}

fn walk(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut out = vec![];
    for e in std::fs::read_dir(dir)? {
        let p = e?.path();
        if p.is_dir() {
            out.extend(walk(&p)?);
        } else {
            out.push(p);
        }
    }
    Ok(out)
}

/// `Panoram --pack-models <dir> <out.exe>`: writes `exe` with the files `dir`'s index.json lists
/// added to its end. Returns the new size.
pub fn pack(exe: &Path, dir: &Path, out: &Path) -> Result<u64> {
    let mut index: Index = serde_json::from_slice(&std::fs::read(dir.join("index.json")).context("index.json")?)?;
    if let Some(d) = out.parent() {
        std::fs::create_dir_all(d)?;
    }
    let mut w = std::fs::File::create(out)?;
    let mut src = std::fs::File::open(exe)?;
    if read_appended(exe)?.is_some() {
        bail!("{} already carries files", exe.display());
    }
    let mut at = std::io::copy(&mut src, &mut w)?;
    for item in &mut index.files {
        let mut f = std::fs::File::open(dir.join(&item.path)).with_context(|| item.path.clone())?;
        item.offset = at;
        let n = std::io::copy(&mut f, &mut w)?;
        if n != item.size {
            bail!("{} is {n} bytes, not {}", item.path, item.size);
        }
        at += n;
    }
    let list = serde_json::to_vec(&index)?;
    w.write_all(&list)?;
    w.write_all(MAGIC)?;
    w.write_all(&at.to_le_bytes())?;
    w.write_all(&(list.len() as u64).to_le_bytes())?;
    w.sync_all()?;
    Ok(at + list.len() as u64 + TRAILER)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packs_and_reads_back() {
        let dir = crate::fetch::tests::temp();
        let models = dir.join("models");
        std::fs::create_dir_all(models.join("voice")).unwrap();
        let (a, b) = (b"first file".to_vec(), vec![7u8; 5000]);
        std::fs::write(models.join("voice/a.bin"), &a).unwrap();
        std::fs::write(models.join("b.bin"), &b).unwrap();
        let sha = crate::fetch::tests::sha;
        let index = Index {
            files: vec![
                Item { path: "voice/a.bin".into(), offset: 0, size: a.len() as u64, sha256: sha(&a) },
                Item { path: "b.bin".into(), offset: 0, size: b.len() as u64, sha256: sha(&b) },
            ],
        };
        std::fs::write(models.join("index.json"), serde_json::to_vec(&index).unwrap()).unwrap();
        let exe = dir.join("Panoram.exe");
        std::fs::write(&exe, b"MZ the program").unwrap();
        assert!(read_appended(&exe).unwrap().is_none());
        let out = dir.join("full.exe");
        let size = pack(&exe, &models, &out).unwrap();
        assert_eq!(size, std::fs::metadata(&out).unwrap().len());
        // The program comes first, unchanged.
        assert!(std::fs::read(&out).unwrap().starts_with(b"MZ the program"));
        let back = read_appended(&out).unwrap().unwrap();
        let raw = std::fs::read(&out).unwrap();
        for (item, data) in back.files.iter().zip([&a, &b]) {
            assert_eq!(&raw[item.offset as usize..(item.offset + item.size) as usize], &data[..]);
        }
        // Packing twice is refused.
        assert!(pack(&out, &models, &dir.join("twice.exe")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Signing adds zeros up to a multiple of 8 bytes and then the signature, and records where
    /// the signature starts in the program's header: the files are still found.
    #[test]
    fn signed_exe_still_carries_its_files() {
        let dir = crate::fetch::tests::temp();
        let models = dir.join("models");
        std::fs::create_dir_all(&models).unwrap();
        let a = b"a model".to_vec();
        let index = Index { files: vec![Item { path: "a.bin".into(), offset: 0, size: a.len() as u64, sha256: crate::fetch::tests::sha(&a) }] };
        std::fs::write(models.join("a.bin"), &a).unwrap();
        std::fs::write(models.join("index.json"), serde_json::to_vec(&index).unwrap()).unwrap();
        // A 64-bit program's header: "MZ", where the PE header is, "PE\0\0", the COFF header, then
        // the optional header (0x20b) up to past its data directories.
        let mut prog = vec![0u8; 0x200];
        prog[..2].copy_from_slice(b"MZ");
        prog[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        prog[0x80..0x84].copy_from_slice(b"PE\0\0");
        prog[0x98..0x9a].copy_from_slice(&[0x0b, 0x02]);
        let exe = dir.join("Panoram.exe");
        std::fs::write(&exe, &prog).unwrap();
        let out = dir.join("full.exe");
        pack(&exe, &models, &out).unwrap();
        for sig_len in [0usize, 24] {
            let mut raw = std::fs::read(&out).unwrap();
            if sig_len > 0 {
                while raw.len() % 8 != 0 {
                    raw.push(0);
                }
                let at = raw.len() as u32;
                raw.extend(std::iter::repeat_n(0xAB, sig_len));
                let dirs = 0x98 + 112 + 4 * 8;
                raw[dirs..dirs + 4].copy_from_slice(&at.to_le_bytes());
                raw[dirs + 4..dirs + 8].copy_from_slice(&(sig_len as u32).to_le_bytes());
            }
            let signed = dir.join("signed.exe");
            std::fs::write(&signed, &raw).unwrap();
            let back = read_appended(&signed).unwrap().expect("files found");
            let item = &back.files[0];
            assert_eq!(&raw[item.offset as usize..(item.offset + item.size) as usize], &a[..]);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
