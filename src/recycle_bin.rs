//! What's in the Recycle Bin or Trash, item by item, and putting items back: the summary Pano
//! gives before emptying it (how many, how much, the biggest) and the AI's `recycle_bin` tool
//! ("keep that one", "put them back").
//!
//! - Windows: each drive's `$Recycle.Bin\<user>` folder, where every deleted item is a `$R` file
//!   or folder with a `$I` record beside it (its original path, size and when it was deleted).
//!   Putting back renames the `$R` item to its original path and removes the record, as
//!   Explorer's Restore does.
//! - Linux: the freedesktop home trash (`~/.local/share/Trash`): `files/` and a `.trashinfo`
//!   record per item in `info/`, with its original path.
//! - macOS: `~/.Trash`. Finder keeps where each item came from to itself, so items are listed
//!   but put back in Finder.

use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::path::PathBuf;

pub const TOOL: &str = "recycle_bin";
pub const UNWRITTEN: &str = "(description not written yet)";

/// One deleted item.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// Its name as it was ("setup.iso").
    pub name: String,
    /// Where it was, when the system recorded it.
    pub original: Option<PathBuf>,
    pub bytes: u64,
    /// Where it is in the bin now.
    stored: PathBuf,
    /// The record beside it (`$I` file, `.trashinfo`), removed when it's put back.
    record: Option<PathBuf>,
}

/// The bin's name on this system, as Pano says it.
pub fn name() -> &'static str {
    if cfg!(windows) {
        "Recycle Bin"
    } else {
        "Trash"
    }
}

/// Every item in this user's bin, biggest first.
pub fn items() -> Vec<Item> {
    let mut all = read_all();
    all.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.name.cmp(&b.name)));
    all
}

#[cfg(windows)]
fn read_all() -> Vec<Item> {
    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_FIXED: u32 = 3;
    let mask = unsafe { GetLogicalDrives() };
    let mut out = vec![];
    for i in 0..26u32 {
        if mask & (1 << i) == 0 {
            continue;
        }
        let letter = (b'A' + i as u8) as char;
        let root: Vec<u16> = format!("{letter}:\\").encode_utf16().chain([0]).collect();
        if !matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, DRIVE_FIXED | DRIVE_REMOVABLE) {
            continue;
        }
        // One folder per user; only this user's can be read without administrator rights.
        let Ok(users) = std::fs::read_dir(format!("{letter}:\\$Recycle.Bin")) else { continue };
        for user in users.flatten() {
            let Ok(entries) = std::fs::read_dir(user.path()) else { continue };
            for e in entries.flatten() {
                let file = e.file_name().to_string_lossy().to_string();
                let Some(suffix) = file.strip_prefix("$I") else { continue };
                let Ok(bytes) = std::fs::read(e.path()) else { continue };
                let Some((size, original)) = parse_windows_record(&bytes) else { continue };
                let stored = user.path().join(format!("$R{suffix}"));
                if !stored.exists() {
                    continue;
                }
                let name = original.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| original.display().to_string());
                out.push(Item { name, original: Some(original), bytes: size, stored, record: Some(e.path()) });
            }
        }
    }
    out
}

#[cfg(all(unix, not(target_os = "macos")))]
fn read_all() -> Vec<Item> {
    let Some(trash) = crate::user_dirs::data_dir().map(|d| d.join("Trash")) else { return vec![] };
    let sizes = std::fs::read_to_string(trash.join("directorysizes")).map(|t| directory_sizes(&t)).unwrap_or_default();
    let Ok(infos) = std::fs::read_dir(trash.join("info")) else { return vec![] };
    let mut out = vec![];
    for e in infos.flatten() {
        let file = e.file_name().to_string_lossy().to_string();
        let Some(stem) = file.strip_suffix(".trashinfo") else { continue };
        let stored = trash.join("files").join(stem);
        let Ok(meta) = std::fs::symlink_metadata(&stored) else { continue };
        let original = std::fs::read_to_string(e.path()).ok().and_then(|t| parse_trashinfo(&t));
        let bytes = if meta.is_dir() { sizes.iter().find(|(n, _)| n == stem).map(|(_, b)| *b).unwrap_or(0) } else { meta.len() };
        let name = original.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| stem.to_string());
        out.push(Item { name, original, bytes, stored, record: Some(e.path()) });
    }
    out
}

#[cfg(target_os = "macos")]
fn read_all() -> Vec<Item> {
    let Some(dir) = crate::user_dirs::home_dir().map(|h| h.join(".Trash")) else { return vec![] };
    let Ok(entries) = std::fs::read_dir(dir) else { return vec![] };
    entries
        .flatten()
        .filter(|e| e.file_name() != ".DS_Store")
        .map(|e| {
            let meta = e.metadata().ok();
            // Folders' sizes aren't added up: that could take long on a big folder.
            let bytes = meta.filter(|m| m.is_file()).map(|m| m.len()).unwrap_or(0);
            Item { name: e.file_name().to_string_lossy().to_string(), original: None, bytes, stored: e.path(), record: None }
        })
        .collect()
}

/// A Windows `$I` record: (size in bytes, original path). Version 1 (Vista to 8.1) has a fixed
/// 260-character path; version 2 (Windows 10 and later) a length first.
pub fn parse_windows_record(b: &[u8]) -> Option<(u64, PathBuf)> {
    let u64_at = |at: usize| b.get(at..at + 8).map(|s| u64::from_le_bytes(s.try_into().unwrap()));
    let version = u64_at(0)?;
    let size = u64_at(8)?;
    let (start, chars) = match version {
        1 => (24, 260),
        2 => (28, u32::from_le_bytes(b.get(24..28)?.try_into().ok()?) as usize),
        _ => return None,
    };
    let raw = b.get(start..(start + chars * 2).min(b.len()))?;
    let units: Vec<u16> = raw.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|u| *u != 0).collect();
    let path = String::from_utf16(&units).ok()?;
    (!path.is_empty()).then(|| (size, PathBuf::from(path)))
}

/// A `.trashinfo` record's original path, with its %-escapes undone.
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))] // Linux only, tested everywhere
pub fn parse_trashinfo(text: &str) -> Option<PathBuf> {
    let raw = text.lines().find_map(|l| l.strip_prefix("Path="))?.trim();
    let mut out = vec![];
    let b = raw.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).ok()?, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    let p = String::from_utf8(out).ok()?;
    (!p.is_empty()).then(|| PathBuf::from(p))
}

/// The freedesktop `directorysizes` file: (folder name in `files/`, bytes).
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))] // Linux only, tested everywhere
fn directory_sizes(text: &str) -> Vec<(String, u64)> {
    text.lines()
        .filter_map(|l| {
            let mut p = l.splitn(3, ' ');
            let bytes = p.next()?.parse().ok()?;
            let _mtime = p.next()?;
            let name = parse_trashinfo(&format!("Path={}", p.next()?))?;
            Some((name.to_string_lossy().to_string(), bytes))
        })
        .collect()
}

/// The items a name means: an exact name first (any case), then names containing it.
pub fn matching<'a>(all: &'a [Item], wanted: &str) -> Vec<&'a Item> {
    let w = wanted.trim().to_lowercase();
    if w.is_empty() {
        return vec![];
    }
    let exact: Vec<&Item> = all.iter().filter(|i| i.name.to_lowercase() == w || i.original.as_ref().is_some_and(|o| o.to_string_lossy().to_lowercase() == w)).collect();
    if !exact.is_empty() {
        return exact;
    }
    all.iter().filter(|i| i.name.to_lowercase().contains(&w)).collect()
}

/// Puts one item back where it was. Refuses when something of that name is there now.
pub fn restore(item: &Item) -> Result<PathBuf> {
    let Some(to) = item.original.clone() else {
        bail!("Finder keeps where items in the Trash came from, so {} is put back from the Trash in Finder (Put Back).", item.name);
    };
    if to.exists() {
        bail!("{} is already at {}, so it stays in the {}.", item.name, to.display(), name());
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::rename(&item.stored, &to)?;
    if let Some(r) = &item.record {
        let _ = std::fs::remove_file(r);
    }
    Ok(to)
}

/// "3.2 GB", "540 MB", "12 KB".
pub fn size_words(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1e9 {
        format!("{:.1} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.0} MB", b / 1e6)
    } else {
        format!("{:.0} KB", (b / 1e3).max(1.0))
    }
}

/// The tool's inputs.
pub fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "action": { "type": "string", "enum": ["list", "restore"] },
            "names": { "type": "array", "items": { "type": "string" } },
            "all": { "type": "boolean" }
        },
        "required": ["action"]
    })
}

/// Runs the tool: lists the bin, or puts items back by name (or all of them).
pub fn call(input: &Value) -> Result<String> {
    let all = items();
    match input["action"].as_str().unwrap_or("list") {
        "list" => {
            let shown: Vec<Value> = all
                .iter()
                .take(25)
                .map(|i| json!({ "name": i.name, "from": i.original.as_ref().and_then(|o| o.parent()).map(|p| p.display().to_string()), "size": size_words(i.bytes) }))
                .collect();
            Ok(json!({ "bin": name(), "items": all.len(), "bytes": size_words(all.iter().map(|i| i.bytes).sum()), "biggest_first": shown }).to_string())
        }
        "restore" => {
            let chosen: Vec<&Item> = if input["all"].as_bool() == Some(true) {
                all.iter().collect()
            } else {
                let names: Vec<&str> = input["names"].as_array().map(|a| a.iter().filter_map(|v| v.as_str()).collect()).unwrap_or_default();
                if names.is_empty() {
                    bail!("restore: give names, or all: true");
                }
                let mut v = vec![];
                for n in names {
                    let found = matching(&all, n);
                    if found.is_empty() {
                        bail!("Nothing called {n} is in the {}.", name());
                    }
                    v.extend(found);
                }
                v
            };
            let (mut back, mut kept) = (vec![], vec![]);
            for i in chosen {
                match restore(i) {
                    Ok(to) => back.push(to.display().to_string()),
                    Err(e) => kept.push(format!("{e:#}")),
                }
            }
            Ok(json!({ "put_back": back, "not_put_back": kept }).to_string())
        }
        other => bail!("unknown action {other:?}: list or restore"),
    }
}

/// The biggest items, for the question before emptying: up to `n`, only those with a size.
pub fn biggest(n: usize) -> Vec<(String, u64)> {
    items().into_iter().filter(|i| i.bytes > 0).take(n).map(|i| (i.name, i.bytes)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn record(version: u64, size: u64, path: &str) -> Vec<u8> {
        let mut b = vec![];
        b.extend(version.to_le_bytes());
        b.extend(size.to_le_bytes());
        b.extend(0u64.to_le_bytes());
        let units: Vec<u16> = path.encode_utf16().collect();
        if version == 2 {
            b.extend((units.len() as u32 + 1).to_le_bytes());
            for u in units.iter().chain([&0u16]) {
                b.extend(u.to_le_bytes());
            }
        } else {
            let mut fixed = units.clone();
            fixed.resize(260, 0);
            for u in fixed {
                b.extend(u.to_le_bytes());
            }
        }
        b
    }

    #[test]
    fn reads_windows_records() {
        assert_eq!(parse_windows_record(&record(2, 2_100_000_000, r"C:\Users\me\Downloads\setup.iso")), Some((2_100_000_000, PathBuf::from(r"C:\Users\me\Downloads\setup.iso"))));
        assert_eq!(parse_windows_record(&record(1, 42, r"D:\notes.txt")), Some((42, PathBuf::from(r"D:\notes.txt"))));
        assert_eq!(parse_windows_record(&record(3, 42, r"D:\notes.txt")), None);
        assert_eq!(parse_windows_record(&[1, 0, 0]), None);
    }

    #[test]
    fn reads_trashinfo() {
        let t = "[Trash Info]\nPath=/home/me/My%20Photos/beach%2B1.jpg\nDeletionDate=2026-12-31T10:00:00\n";
        assert_eq!(parse_trashinfo(t), Some(PathBuf::from("/home/me/My Photos/beach+1.jpg")));
        assert_eq!(parse_trashinfo("[Trash Info]\n"), None);
        assert_eq!(directory_sizes("4096 1700000000 old%20stuff\n"), vec![("old stuff".to_string(), 4096)]);
    }

    fn item(name: &str, bytes: u64, dir: &Path) -> Item {
        let stored = dir.join(format!("stored-{name}"));
        std::fs::write(&stored, b"x").unwrap();
        let record = dir.join(format!("record-{name}"));
        std::fs::write(&record, b"r").unwrap();
        Item { name: name.into(), original: Some(dir.join("back").join(name)), bytes, stored, record: Some(record) }
    }

    #[test]
    fn puts_back_where_it_was_and_never_over_a_file() {
        let dir = std::env::temp_dir().join(format!("panoram-bin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let a = item("a.txt", 10, &dir);
        let to = restore(&a).unwrap();
        assert!(to.exists() && !a.stored.exists() && !a.record.as_ref().unwrap().exists());
        let again = item("a.txt", 10, &dir);
        assert!(restore(&again).is_err(), "something is there now");
        assert!(again.stored.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn names_match_exactly_first() {
        let dir = std::env::temp_dir().join(format!("panoram-bin-match-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let all = vec![item("photo.jpg", 5, &dir), item("photo.jpg.bak", 3, &dir), item("notes.txt", 1, &dir)];
        assert_eq!(matching(&all, "Photo.jpg").len(), 1);
        assert_eq!(matching(&all, "photo").len(), 2);
        assert!(matching(&all, "").is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
