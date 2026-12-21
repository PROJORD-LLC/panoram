//! The full build: the speech model, Pano's voice and the program that runs models on this
//! computer (llama.cpp's server, without a model) carried in the download from the website, so
//! Pano hears and speaks at first start, and a model file already on the computer runs, offline. Updates come as the lighter build without
//! them (the same program), and those files download only when their SHA-256 changes (fetch.rs).
//!
//! Where the full build keeps them:
//! - **Windows**: added to the end of Panoram.exe, so it stays one file. Windows runs the program
//!   part as usual and ignores what follows it; Panoram reads it from its own file. At the very
//!   end: [`MAGIC`], then where the list of files starts and how long it is.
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

/// The list at the end of an exe that carries files, or None if it carries none.
fn read_appended(exe: &Path) -> Result<Option<Index>> {
    let mut f = std::fs::File::open(exe)?;
    let len = f.metadata()?.len();
    if len < TRAILER {
        return Ok(None);
    }
    f.seek(SeekFrom::Start(len - TRAILER))?;
    let mut t = [0u8; TRAILER as usize];
    f.read_exact(&mut t)?;
    if &t[..16] != MAGIC {
        return Ok(None);
    }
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

/// Whether this copy of Panoram carries the file with this SHA-256.
pub fn has(sha256: &str) -> bool {
    store().is_some_and(|s| {
        let (Store::Exe(_, index) | Store::Folder(_, index)) = s;
        index.files.iter().any(|i| i.sha256.eq_ignore_ascii_case(sha256))
    })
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
pub fn contents(models: &Path) -> Vec<(&'static str, Vec<&'static str>, Vec<crate::fetch::File>)> {
    let mut out = vec![
        ("the speech model", crate::whisper::SOURCES.to_vec(), crate::whisper::files(&models.join(crate::whisper::DIR))),
        ("Pano's voice", crate::voices::SOURCES.to_vec(), crate::voices::files(&models.join(crate::voices::DIR))),
    ];
    // llama.cpp's server for this platform (none for Intel Macs), so Pano's setup model and a
    // model file found on the computer run without the internet (local.rs). The archive, as
    // downloaded: free_model.rs unpacks it the first time it's needed.
    out.extend(crate::free_model::bundled_engine_files(models));
    // Pano's setup model, once a version is approved (setup_model.rs).
    if let Some(files) = crate::setup_model::files_for_bundle(models) {
        out.push(("Pano's setup model", crate::setup_model::SOURCES.to_vec(), files)); // gate: a list of addresses
    }
    out
}

/// `Panoram --fetch-models <dir>`: downloads what the full build carries into `dir`, laid out as
/// Panoram's models folder, with `index.json`. The release workflow puts that folder in the Mac
/// app and the Linux download, and adds it to Panoram.exe with [`pack`].
pub fn fetch_into(dir: &Path) -> Result<()> {
    let mut index = Index::default();
    for (what, sources, files) in contents(dir) {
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
}
