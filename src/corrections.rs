//! One store on this computer for what Panoram learned from the person's corrections: names
//! speech recognition got wrong (kind `heard`, heard_fixes.rs) and lessons about working in apps
//! (kind `action` from a correction or a step that failed and then worked another way, `quicker
//! way` from a quicker way that did the same job; lessons.rs). Each part reads only its own kind:
//! speech recognition gets the heard names, the AI gets the lessons.
//!
//! It's `corrections.json` next to config.json, and nothing in it is sent to Projord. The person
//! can open it ("show my lessons") and delete an entry or the whole file; Panoram notices the
//! change at its next read. A file that can't be read is left alone: nothing new is saved over it.
//!
//! Earlier versions kept the same things in `heard-fixes.json` and `lessons/<app>.json`;
//! [`migrate`] moves them in at start and removes the old files once the store is saved.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::SystemTime;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind")]
pub enum Entry {
    /// A name speech recognition got wrong.
    #[serde(rename = "heard")]
    Heard(crate::heard_fixes::Fix),
    /// A lesson from a correction, or from a step that failed and then worked another way.
    #[serde(rename = "action")]
    Action(AppLesson),
    /// A quicker way that did the same job.
    #[serde(rename = "quicker way")]
    QuickerWay(AppLesson),
}

/// A lesson and the app it's about.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct AppLesson {
    /// The app's name as the AI gave it ("Illustrator").
    pub app: String,
    #[serde(flatten)]
    pub lesson: crate::lessons::Lesson,
}

impl Entry {
    pub fn lesson(lesson: crate::lessons::Lesson, app: &str) -> Entry {
        let l = AppLesson { app: app.trim().to_string(), lesson };
        if l.lesson.source == "faster" {
            Entry::QuickerWay(l)
        } else {
            Entry::Action(l)
        }
    }

    pub fn as_lesson(&self) -> Option<&AppLesson> {
        match self {
            Entry::Action(l) | Entry::QuickerWay(l) => Some(l),
            Entry::Heard(_) => None,
        }
    }

    pub fn as_lesson_mut(&mut self) -> Option<&mut AppLesson> {
        match self {
            Entry::Action(l) | Entry::QuickerWay(l) => Some(l),
            Entry::Heard(_) => None,
        }
    }
}

#[derive(Serialize, Deserialize, Default)]
struct Store {
    entries: Vec<Entry>,
}

struct Cache {
    /// The file's modified time when it was read or written (None: no file).
    stamp: Option<SystemTime>,
    /// The file is there but couldn't be read: nothing is saved over it.
    broken: bool,
    entries: Vec<Entry>,
}

static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

pub fn path() -> PathBuf {
    crate::config::app_dir().join("corrections.json")
}

fn stamp() -> Option<SystemTime> {
    std::fs::metadata(path()).and_then(|m| m.modified()).ok()
}

fn read_file() -> Cache {
    let stamp = stamp();
    match std::fs::read(path()) {
        Err(_) => Cache { stamp, broken: false, entries: vec![] },
        Ok(bytes) => match serde_json::from_slice::<Store>(&bytes) {
            Ok(s) => Cache { stamp, broken: false, entries: s.entries },
            Err(e) => {
                crate::logs::append("note", &format!("corrections.json couldn't be read, so nothing new is saved to it: {e}"));
                Cache { stamp, broken: true, entries: vec![] }
            }
        },
    }
}

fn write_file(entries: &[Entry]) -> std::io::Result<()> {
    let _ = std::fs::create_dir_all(crate::config::app_dir());
    let json = serde_json::to_vec_pretty(&Store { entries: entries.to_vec() }).map_err(std::io::Error::other)?;
    let tmp = path().with_extension("json.tmp");
    std::fs::write(&tmp, json)?;
    std::fs::rename(&tmp, path())
}

/// The cache, read again when the file changed on disk. Tests never touch the file.
fn with_cache<R>(f: impl FnOnce(&mut Cache) -> R) -> R {
    let mut g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if cfg!(test) {
        return f(g.get_or_insert_with(|| Cache { stamp: None, broken: false, entries: vec![] }));
    }
    let now = stamp();
    if g.as_ref().is_none_or(|c| c.stamp != now) {
        *g = Some(read_file());
    }
    f(g.as_mut().expect("just filled"))
}

/// Reads the entries.
pub fn read<R>(f: impl FnOnce(&[Entry]) -> R) -> R {
    with_cache(|c| f(&c.entries))
}

/// Changes the entries, and saves them if anything changed.
pub fn update<R>(f: impl FnOnce(&mut Vec<Entry>) -> R) -> R {
    with_cache(|c| {
        let before = c.entries.clone();
        let r = f(&mut c.entries);
        if c.entries != before && !cfg!(test) {
            if c.broken {
                c.entries = before;
            } else if write_file(&c.entries).is_ok() {
                c.stamp = stamp();
            }
        }
        r
    })
}

/// Moves `heard-fixes.json` and `lessons/*.json` from earlier versions into the store, then
/// removes each old file once the store holding it is saved. Nothing is lost: a lesson or name
/// already in the store isn't added twice, and an old file that can't be read stays where it is.
pub fn migrate() {
    let dir = crate::config::app_dir();
    migrate_from(&dir.join("heard-fixes.json"), &dir.join("lessons"));
}

fn migrate_from(heard: &std::path::Path, lessons: &std::path::Path) {
    #[derive(Deserialize)]
    struct OldAppLessons {
        #[serde(default)]
        app: String,
        lessons: Vec<crate::lessons::Lesson>,
    }
    let mut found: Vec<Entry> = vec![];
    let mut done: Vec<PathBuf> = vec![];
    if let Ok(bytes) = std::fs::read(heard) {
        if let Ok(list) = serde_json::from_slice::<Vec<crate::heard_fixes::Fix>>(&bytes) {
            found.extend(list.into_iter().map(Entry::Heard));
            done.push(heard.to_path_buf());
        }
    }
    let mut files: Vec<PathBuf> = std::fs::read_dir(lessons)
        .map(|r| r.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect())
        .unwrap_or_default();
    files.sort();
    for p in files {
        let Ok(text) = std::fs::read_to_string(&p) else { continue };
        let Ok(old) = serde_json::from_str::<OldAppLessons>(&text) else { continue };
        let app = if old.app.trim().is_empty() { p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default() } else { old.app };
        found.extend(old.lessons.into_iter().map(|l| Entry::lesson(l, &app)));
        done.push(p);
    }
    if done.is_empty() {
        return;
    }
    let saved = with_cache(|c| {
        if c.broken {
            return false;
        }
        for e in found {
            let have = c.entries.iter().any(|x| match (x, &e) {
                (Entry::Heard(a), Entry::Heard(b)) => a.heard == b.heard && a.meant == b.meant,
                _ => match (x.as_lesson(), e.as_lesson()) {
                    (Some(a), Some(b)) => crate::lessons::key(&a.app) == crate::lessons::key(&b.app) && a.lesson.text == b.lesson.text,
                    _ => false,
                },
            });
            if !have {
                c.entries.push(e);
            }
        }
        if cfg!(test) {
            return true;
        }
        let ok = write_file(&c.entries).is_ok();
        c.stamp = stamp();
        ok
    });
    if saved {
        for p in done {
            let _ = std::fs::remove_file(p);
        }
        // The folder goes only if nothing else was in it.
        let _ = std::fs::remove_dir(lessons);
    }
}

/// Shows the store in the computer's file manager, with the file selected where it can be.
/// Makes an empty store first if there's none, so there's something to show.
pub fn show() {
    if !crate::input_gate::allowed() {
        return;
    }
    let p = path();
    if !p.exists() {
        let _ = write_file(&[]);
    }
    let _ = if cfg!(windows) {
        std::process::Command::new("explorer").arg(format!("/select,{}", p.display())).spawn()
    } else if cfg!(target_os = "macos") {
        std::process::Command::new("open").arg("-R").arg(&p).spawn()
    } else {
        std::process::Command::new("xdg-open").arg(crate::config::app_dir()).spawn()
    };
}

/// How many lessons and names misheard the store holds.
/// Forgets the lesson learned last ("forget that"), and returns it; None when there's none.
pub fn forget_last() -> Option<String> {
    update(|entries| {
        let i = entries.iter().rposition(|e| e.as_lesson().is_some())?;
        let gone = entries.remove(i);
        gone.as_lesson().map(|l| l.lesson.text.clone())
    })
}

pub fn counts() -> (usize, usize) {
    read(|e| {
        let names = e.iter().filter(|x| matches!(x, Entry::Heard(_))).count();
        (e.len() - names, names)
    })
}

/// What the computer's trash is called, or None where there's none to use, so forgetting is
/// permanent.
pub fn trash_name() -> Option<&'static str> {
    if cfg!(windows) {
        Some("Recycle Bin")
    } else if cfg!(target_os = "macos") {
        Some("Trash")
    } else {
        linux_trash().map(|_| "trash")
    }
}

/// "Forget what you've learned": the store goes to the trash (or, with no trash, is deleted), so
/// nothing learned is used again. True when it went to the trash.
pub fn forget() -> std::io::Result<bool> {
    let mut g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    *g = Some(Cache { stamp: None, broken: false, entries: vec![] });
    if cfg!(test) {
        return Ok(true);
    }
    let p = path();
    if !p.exists() {
        return Ok(true);
    }
    // Asked with the trash named, so if it refuses, nothing is deleted.
    if trash_name().is_some() {
        to_trash(&p)?;
        return Ok(true);
    }
    std::fs::remove_file(&p)?;
    Ok(false)
}

#[cfg(windows)]
fn to_trash(p: &std::path::Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::{SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FO_DELETE, SHFILEOPSTRUCTW};
    // A list of paths, each ending in a nul, ended by one more.
    let from: Vec<u16> = p.as_os_str().encode_wide().chain([0, 0]).collect();
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: from.as_ptr(),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT) as u16,
        ..Default::default()
    };
    match unsafe { SHFileOperationW(&mut op) } {
        0 if op.fAnyOperationsAborted == 0 => Ok(()),
        code => Err(std::io::Error::other(format!("the Recycle Bin refused it ({code})"))),
    }
}

#[cfg(target_os = "macos")]
fn to_trash(p: &std::path::Path) -> std::io::Result<()> {
    use objc2::rc::{autoreleasepool, Retained};
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use objc2_foundation::NSString;
    let ok = autoreleasepool(|_| unsafe {
        let path = NSString::from_str(&p.to_string_lossy());
        let url: Option<Retained<AnyObject>> = msg_send![class!(NSURL), fileURLWithPath: &*path];
        let Some(url) = url else { return false };
        let fm: Option<Retained<AnyObject>> = msg_send![class!(NSFileManager), defaultManager];
        let Some(fm) = fm else { return false };
        let ok: bool = msg_send![&*fm, trashItemAtURL: &*url, resultingItemURL: std::ptr::null_mut::<*mut AnyObject>(), error: std::ptr::null_mut::<*mut AnyObject>()];
        ok
    });
    if ok {
        Ok(())
    } else {
        Err(std::io::Error::other("the Trash refused it"))
    }
}

/// The freedesktop.org home trash (`$XDG_DATA_HOME/Trash`), when it's on the same drive as the
/// store, so moving the file there is a rename.
#[cfg(all(unix, not(target_os = "macos")))]
fn linux_trash() -> Option<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let trash = crate::user_dirs::data_dir()?.join("Trash");
    std::fs::create_dir_all(trash.join("files")).ok()?;
    std::fs::create_dir_all(trash.join("info")).ok()?;
    let here = std::fs::metadata(crate::config::app_dir()).ok()?.dev();
    (std::fs::metadata(&trash).ok()?.dev() == here).then_some(trash)
}

#[cfg(not(all(unix, not(target_os = "macos"))))]
fn linux_trash() -> Option<PathBuf> {
    None
}

#[cfg(all(unix, not(target_os = "macos")))]
fn to_trash(p: &std::path::Path) -> std::io::Result<()> {
    let trash = linux_trash().ok_or_else(|| std::io::Error::other("there's no trash on this drive"))?;
    let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "corrections".into());
    let mut name = format!("{stem}.json");
    let mut n = 1;
    while trash.join("files").join(&name).exists() || trash.join("info").join(format!("{name}.trashinfo")).exists() {
        n += 1;
        name = format!("{stem}.{n}.json");
    }
    // The trash's record of where the file came from, so it can be put back.
    let original: String = p
        .to_string_lossy()
        .bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect();
    let info = format!("[Trash Info]\nPath={original}\nDeletionDate={}\n", chrono::Local::now().format("%Y-%m-%dT%H:%M:%S"));
    let info_path = trash.join("info").join(format!("{name}.trashinfo"));
    std::fs::write(&info_path, info)?;
    if let Err(e) = std::fs::rename(p, trash.join("files").join(&name)) {
        let _ = std::fs::remove_file(&info_path);
        return Err(e);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_are_named_in_the_file() {
        let l = |source: &str| crate::lessons::Lesson {
            text: "Press F2 to rename the cell.".into(),
            source: source.into(),
            learned: "2026-12-23".into(),
            times_learned: 1,
            used: 0,
            bad: 0,
            quick: 0.0,
            from: String::new(),
        };
        let store = Store {
            entries: vec![
                Entry::Heard(crate::heard_fixes::Fix { heard: "spottify".into(), meant: "Spotify".into(), times: 2 }),
                Entry::lesson(l("correction"), "Excel"),
                Entry::lesson(l("faster"), "Excel"),
            ],
        };
        let json = serde_json::to_value(&store).unwrap();
        let kinds: Vec<&str> = json["entries"].as_array().unwrap().iter().map(|e| e["kind"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["heard", "action", "quicker way"]);
        assert_eq!(json["entries"][1]["app"], "Excel");
        assert_eq!(json["entries"][1]["text"], "Press F2 to rename the cell.");
        let back: Store = serde_json::from_value(json).unwrap();
        assert_eq!(back.entries, store.entries);
    }

    #[test]
    fn migrates_old_files_and_removes_them() {
        let dir = std::env::temp_dir().join(format!("panoram-corrections-{}", std::process::id()));
        let lessons = dir.join("lessons");
        std::fs::create_dir_all(&lessons).unwrap();
        let heard = dir.join("heard-fixes.json");
        std::fs::write(&heard, r#"[{"heard":"antheropic","meant":"Anthropic","times":2}]"#).unwrap();
        std::fs::write(
            lessons.join("paint.json"),
            r#"{"app":"Paint","lessons":[{"text":"Hold shift to draw a straight line.","source":"retry","learned":"2026-12-20","used":3,"bad":1,"quick":0.5}]}"#,
        )
        .unwrap();
        std::fs::write(lessons.join("broken.json"), "not json").unwrap();
        migrate_from(&heard, &lessons);
        read(|e| {
            assert!(e.iter().any(|x| matches!(x, Entry::Heard(f) if f.meant == "Anthropic" && f.times == 2)));
            assert!(e.iter().any(|x| matches!(x, Entry::Action(l) if l.app == "Paint" && l.lesson.used == 3 && l.lesson.times_learned == 1)));
        });
        assert!(!heard.exists());
        assert!(!lessons.join("paint.json").exists());
        assert!(lessons.join("broken.json").exists(), "a file that can't be read stays");
        assert!(counts().0 >= 1 && counts().1 >= 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
