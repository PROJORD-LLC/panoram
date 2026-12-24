//! Launch events: which program a click or key in the recorded program started, and on which
//! kind of file. A double-click on a photo shows up in the pictures as a click and then a new
//! window; the event says what connects them ("Photos opened a .jpg from Pictures"), which the
//! trainer can't read from pixels.
//!
//! A thread lists the person's running programs (procs.rs): every second, and every 100 ms for
//! the three seconds after a click or key the recorder kept. A program that wasn't running before
//! becomes an event only when all of these hold:
//!
//! - it started within [`AFTER_INPUT`] of a click or key in a recorded frame (so never while
//!   recording is paused, asleep, or the window in front isn't recorded);
//! - it isn't a helper its own program started (a browser's tab processes);
//! - within [`DEADLINE`] it shows a window, or it ends having handed its file to a copy of itself
//!   that already shows one (a program that runs only once, like most browsers);
//! - it isn't a password manager, a program the person blocked, or a private browser window, and
//!   the step wasn't by an AI model whose maker doesn't allow training on it (crate::actor).
//!
//! Only what kind of thing it opened is kept, never its name or address: for a file, its type
//! (the extension) and which of the person's folders it's in (Pictures, Downloads...); for a web
//! address, only that it was one. Nothing about the file when the click was in a mail, messaging
//! or money window (censor.rs). The other words it started with are left out.
//!
//! Only for members who agreed to the Training Terms that list events (`super::EVENTS_TERMS`).
//!
//! An event goes in the clip that's being recorded when it's confirmed: usually the new program's
//! own, since the program it came from loses the front when the new window shows. "from_clip" and
//! "from_program" say where the click or key was, and "t" is on the clip's clock (below zero when
//! it came before the clip started). Every clip recorded while events are watched has "events", empty
//! when none happened; other clips have none, which means not known, not none.

use super::procs::{self, Proc};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// A program counts as started by a click or key this soon after it.
pub const AFTER_INPUT: Duration = Duration::from_secs(3);
/// It has this long to show a window (a large program can take a while to open).
pub const DEADLINE: Duration = Duration::from_secs(10);
/// A program still running without a window, while a copy of itself shows one, handed what it
/// opened to that copy after this long.
const HANDOFF: Duration = Duration::from_millis(1500);
/// An event found while nothing is being recorded waits this long for a clip.
const KEEP_FOUND: Duration = Duration::from_secs(15);
/// At most this many in a clip.
pub const MAX_PER_CLIP: usize = 100;

pub const NOTE: &str = "events: programs started by a click or key (kind \"launch\"), each with t (ms on this clip's clock; below 0 when before it started), unix_ms, program and program_file (what started), into_running (it handed what it opened to a copy already running), file (what it opened: kind file with type and folder, or kind link; never its name or address), from_clip and from_program (where the click or key was) and who did it (actor, actors). Present and empty when none happened; a clip without it wasn't watched for them (not known).";

/// Words that open a private browser window: never an event.
const PRIVATE_WORDS: &[&str] = &["--incognito", "-incognito", "-private", "--private", "-private-window", "--private-window", "-inprivate", "--inprivate", "--guest"];

/// The click or key a program may have come from.
#[derive(Clone, Debug)]
pub struct Input {
    pub at: Instant,
    /// Who did it (crate::actor).
    pub actors: Vec<String>,
    /// In a mail, messaging or money window: nothing about the file is kept.
    pub careful: bool,
    pub clip: String,
    pub program: String,
}

/// An event confirmed, waiting for the recorder to put it in a clip.
pub struct Found {
    pub at: Instant,
    pub event: Value,
}

static RUNNING: AtomicBool = AtomicBool::new(false);
static LAST_INPUT: Mutex<Option<Input>> = Mutex::new(None);
static FOUND: Mutex<Vec<Found>> = Mutex::new(Vec::new());

/// The recorder kept a frame with a click or key in it.
pub fn input(i: Input) {
    *LAST_INPUT.lock().unwrap_or_else(|e| e.into_inner()) = Some(i);
}

/// Events found since the last call, for the clip being recorded.
pub fn take() -> Vec<Found> {
    std::mem::take(&mut *FOUND.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Starts the watching thread (once).
pub fn start() {
    if RUNNING.swap(true, Ordering::Relaxed) {
        return;
    }
    let _ = std::thread::Builder::new().name("tester-events".into()).spawn(watch_loop);
}

fn watch_loop() {
    let mut t = Tracker::new(std::process::id());
    loop {
        // Not recording at all: nothing is watched, and what's running is forgotten.
        if !super::active() || !super::events_agreed() || super::paused() || super::asleep() {
            t = Tracker::new(std::process::id());
            std::thread::sleep(Duration::from_millis(500));
            continue;
        }
        let input = LAST_INPUT.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let now = Instant::now();
        let all = procs::processes();
        t.see(&all, now, input.as_ref(), read);
        if t.waiting() {
            let windows = procs::with_windows();
            let blocked = super::blocked();
            for (mut event, pid) in t.resolve(&all, &windows, now, &blocked) {
                // A Mac app gets a file from Finder in a message of its own: its window says which.
                if event.get("file").is_none() && event["careful"] != true {
                    if let Some(f) = procs::document(pid).and_then(|d| file_of(&[String::new(), d], &Places::here())) {
                        event["file"] = f;
                    }
                }
                if let Some(m) = event.as_object_mut() {
                    m.remove("careful");
                }
                let mut found = FOUND.lock().unwrap_or_else(|e| e.into_inner());
                found.retain(|f| f.at.elapsed() < KEEP_FOUND);
                found.push(Found { at: now, event });
            }
        }
        let recent = input.as_ref().is_some_and(|i| now.saturating_duration_since(i.at) < AFTER_INPUT);
        std::thread::sleep(Duration::from_millis(if recent || t.waiting() { 100 } else { 1000 }));
    }
}

/// A new program's words and full program file.
fn read(pid: u32) -> (Vec<String>, Option<PathBuf>) {
    (procs::command_line(pid), full_path(pid))
}

#[cfg(windows)]
fn full_path(pid: u32) -> Option<PathBuf> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION};
    let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if h.is_null() {
        return None;
    }
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len) };
    unsafe { CloseHandle(h) };
    (ok != 0).then(|| PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])))
}

#[cfg(not(windows))]
fn full_path(_pid: u32) -> Option<PathBuf> {
    None
}

/// A program that started after a click or key, until it shows a window or its time runs out.
struct Candidate {
    pid: u32,
    stem: String,
    exe: PathBuf,
    args: Vec<String>,
    seen: Instant,
    input: Input,
}

/// Decides which new programs are launch events. Pure: the thread gives it what's running and
/// which programs have windows, so tests can too.
pub struct Tracker {
    own: u32,
    known: HashMap<u32, String>,
    primed: bool,
    candidates: Vec<Candidate>,
}

impl Tracker {
    pub fn new(own: u32) -> Tracker {
        Tracker { own, known: HashMap::new(), primed: false, candidates: vec![] }
    }

    pub fn waiting(&self) -> bool {
        !self.candidates.is_empty()
    }

    /// What's running now. Programs new since the last look become candidates when a click or
    /// key came just before. The first look only learns what's running.
    pub fn see(&mut self, all: &[Proc], now: Instant, input: Option<&Input>, read: impl Fn(u32) -> (Vec<String>, Option<PathBuf>)) {
        let stems: HashMap<u32, String> = all.iter().map(|p| (p.pid, super::os::stem(Some(&p.exe)))).collect();
        let after_input = input.filter(|i| now.saturating_duration_since(i.at) < AFTER_INPUT);
        for p in all {
            if self.known.contains_key(&p.pid) {
                continue;
            }
            let stem = stems[&p.pid].clone();
            self.known.insert(p.pid, stem.clone());
            let (Some(i), true) = (after_input, self.primed) else { continue };
            // Its own program's helper, Panoram itself, or one Panoram started.
            if stem.is_empty() || stems.get(&p.parent) == Some(&stem) || p.pid == self.own || p.parent == self.own {
                continue;
            }
            let (args, path) = read(p.pid);
            self.candidates.push(Candidate { pid: p.pid, stem, exe: path.unwrap_or_else(|| p.exe.clone()), args, seen: now, input: i.clone() });
        }
        self.known.retain(|pid, _| stems.contains_key(pid));
        self.primed = true;
    }

    /// The candidates that became events: each event and the program whose window shows it.
    pub fn resolve(&mut self, all: &[Proc], windows: &[u32], now: Instant, blocked: &[String]) -> Vec<(Value, u32)> {
        let alive: std::collections::HashSet<u32> = all.iter().map(|p| p.pid).collect();
        let copy_of = |c: &Candidate| windows.iter().copied().find(|w| *w != c.pid && self.known.get(w) == Some(&c.stem));
        // Each candidate's window: its own, or a copy's it handed what it opened to. A launcher
        // that hands over may end (most browsers) or stay running without a window (Windows 11's
        // notepad.exe), so after a moment a copy's window counts either way.
        let mut shown: Vec<Option<(u32, bool)>> = vec![];
        let mut keep: Vec<bool> = vec![];
        for c in &self.candidates {
            let waited = now.saturating_duration_since(c.seen);
            let (s, k) = if windows.contains(&c.pid) {
                (Some((c.pid, false)), false)
            } else if !alive.contains(&c.pid) || waited >= HANDOFF {
                match copy_of(c) {
                    Some(w) => (Some((w, true)), false),
                    None => (None, alive.contains(&c.pid) && waited <= DEADLINE),
                }
            } else {
                (None, true)
            };
            shown.push(s);
            keep.push(k);
        }
        let mut out = vec![];
        let places = Places::here();
        let mut done = vec![false; self.candidates.len()];
        for i in 0..self.candidates.len() {
            let Some((pid, into_running)) = shown[i] else { continue };
            if done[i] {
                continue;
            }
            // One click, one event: the same program's other candidates from it join this one,
            // and the first of them that names a file says which.
            let c = &self.candidates[i];
            let same: Vec<usize> = (0..self.candidates.len()).filter(|&j| self.candidates[j].stem == c.stem && self.candidates[j].input.at == c.input.at).collect();
            let args = same.iter().map(|&j| &self.candidates[j].args).find(|a| file_of(a, &places).is_some()).unwrap_or(&c.args).clone();
            for &j in &same {
                done[j] = true;
                keep[j] = false;
            }
            let joined = Candidate { pid: c.pid, stem: c.stem.clone(), exe: c.exe.clone(), args, seen: c.seen, input: c.input.clone() };
            if let Some(e) = event(&joined, into_running, &places, blocked) {
                out.push((e, pid));
            }
        }
        let mut k = keep.into_iter();
        self.candidates.retain(|_| k.next().unwrap_or(false));
        out
    }
}

/// The event for a candidate that showed a window, or None when it must not be one.
fn event(c: &Candidate, into_running: bool, places: &Places, blocked: &[String]) -> Option<Value> {
    let program = super::os::app_name(Some(&c.exe), "");
    if crate::redact::password_manager(&c.stem, &program) {
        return None;
    }
    if blocked.iter().any(|b| b.eq_ignore_ascii_case(&program) || b.eq_ignore_ascii_case(&c.stem)) {
        return None;
    }
    if c.args.iter().any(|a| PRIVATE_WORDS.iter().any(|w| a.eq_ignore_ascii_case(w))) {
        return None;
    }
    if c.input.actors.iter().any(|a| crate::actor::restricted(a)) {
        return None;
    }
    let mut e = json!({
        "kind": "launch",
        "program": program,
        "program_file": c.exe.file_name().map(|f| f.to_string_lossy().into_owned()),
        "into_running": into_running,
        "from_clip": c.input.clip,
        "from_program": c.input.program,
        "careful": c.input.careful,
    });
    if !c.input.careful {
        if let Some(f) = file_of(&c.args, places) {
            e["file"] = f;
        }
    }
    match c.input.actors.as_slice() {
        [one] => e["actor"] = json!(one),
        many => {
            e["actor"] = json!("mixed");
            e["actors"] = json!(many);
        }
    }
    Some(e)
}

/// The person's folders, to say which one a file is in.
pub struct Places(Vec<(&'static str, PathBuf)>);

impl Places {
    pub fn here() -> Places {
        let mut v = vec![];
        for (name, dir) in [
            ("pictures", crate::user_dirs::picture_dir()),
            ("documents", crate::user_dirs::document_dir()),
            ("downloads", crate::user_dirs::download_dir()),
            ("desktop", crate::user_dirs::desktop_dir()),
            ("music", crate::user_dirs::audio_dir()),
            ("videos", crate::user_dirs::video_dir()),
        ] {
            if let Some(d) = dir {
                v.push((name, d));
            }
        }
        v.push(("temporary", std::env::temp_dir()));
        if let Some(h) = crate::user_dirs::home_dir() {
            v.push(("home", h));
        }
        Places(v)
    }

    fn of(&self, file: &Path) -> &'static str {
        let f = folded(file);
        self.0.iter().find(|(_, d)| f.starts_with(&folded(d))).map(|(n, _)| *n).unwrap_or("other")
    }
}

/// A path to compare folders by: one kind of slash, and on Windows and Macs any case.
fn folded(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    let s = if cfg!(any(windows, target_os = "macos")) { s.to_lowercase() } else { s };
    if s.ends_with('/') { s } else { s + "/" }
}

/// What the words a program started with opened: the first file that exists (its type and
/// folder) or web address (only that it was one). Its own file (the first word) and switches
/// are skipped.
pub fn file_of(args: &[String], places: &Places) -> Option<Value> {
    for a in args.iter().skip(1) {
        let a = a.trim().trim_matches('"');
        let a = match a.strip_prefix('-') {
            // A switch's value: --file=C:\x.txt
            Some(_) => match a.split_once('=') {
                Some((_, v)) => v,
                None => continue,
            },
            None => a,
        };
        let lower = a.to_lowercase();
        if lower.starts_with("http://") || lower.starts_with("https://") {
            return Some(json!({ "kind": "link" }));
        }
        let path = match lower.starts_with("file://") {
            true => from_file_url(&a[7..]),
            false => PathBuf::from(a),
        };
        if path.is_absolute() && path.is_file() {
            let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).filter(|e| e.len() <= 10 && e.chars().all(|c| c.is_ascii_alphanumeric()));
            let mut f = json!({ "kind": "file", "folder": places.of(&path) });
            if let Some(e) = ext {
                f["type"] = json!(e);
            }
            return Some(f);
        }
    }
    None
}

/// A file:// address's path, with %20 and the like decoded (and on Windows "/C:/x" as "C:/x").
fn from_file_url(rest: &str) -> PathBuf {
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let b = rest.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    let s = String::from_utf8_lossy(&out).into_owned();
    let s = if cfg!(windows) && s.len() > 2 && s.as_bytes()[0] == b'/' && s.as_bytes()[2] == b':' { s[1..].to_string() } else { s };
    PathBuf::from(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("panoram-events-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn places(pictures: &Path) -> Places {
        Places(vec![("pictures", pictures.to_path_buf()), ("home", pictures.parent().unwrap().to_path_buf())])
    }

    fn input(at: Instant) -> Input {
        Input { at, actors: vec![crate::actor::PERSON.to_string()], careful: false, clip: "c1".into(), program: "File Explorer".into() }
    }

    fn exe(name: &str) -> PathBuf {
        PathBuf::from(if cfg!(windows) { format!("{name}.exe") } else { format!("/usr/bin/{name}") })
    }

    fn proc(pid: u32, parent: u32, name: &str) -> Proc {
        Proc { pid, parent, exe: exe(name) }
    }

    fn args(file: &Path) -> impl Fn(u32) -> (Vec<String>, Option<PathBuf>) {
        let f = file.to_string_lossy().into_owned();
        move |_| (vec!["viewer".into(), f.clone()], None)
    }

    #[test]
    fn only_the_kind_of_file_is_kept() {
        let d = dir("kind");
        let pics = d.join("Pictures");
        std::fs::create_dir_all(&pics).unwrap();
        let photo = pics.join("Divorce papers.JPG");
        std::fs::write(&photo, b"x").unwrap();
        let p = places(&pics);
        let f = file_of(&["viewer".into(), photo.to_string_lossy().into()], &p).unwrap();
        assert_eq!(f, json!({ "kind": "file", "type": "jpg", "folder": "pictures" }));
        assert!(!f.to_string().to_lowercase().contains("divorce"), "never the file's name");
        // As a switch's value, quoted, and as a file:// address with spaces.
        let other = d.join("notes and plans.txt");
        std::fs::write(&other, b"x").unwrap();
        let quoted = format!("\"{}\"", other.display());
        assert_eq!(file_of(&["e".into(), quoted], &p).unwrap()["folder"], "home");
        assert_eq!(file_of(&["e".into(), format!("--open={}", other.display())], &p).unwrap()["type"], "txt");
        let url = format!("file://{}{}", if cfg!(windows) { "/" } else { "" }, other.to_string_lossy().replace('\\', "/").replace(' ', "%20"));
        assert_eq!(file_of(&["e".into(), url], &p).unwrap()["type"], "txt");
        // A web address: only that it was one.
        assert_eq!(file_of(&["b".into(), "https://example.com/private?token=abc".into()], &p).unwrap(), json!({ "kind": "link" }));
        // Switches, missing files and the program's own file aren't anything.
        assert_eq!(file_of(&[photo.to_string_lossy().into(), "--new-window".into(), "/no/such/file.png".into()], &p), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_click_that_opens_a_program_is_an_event() {
        let d = dir("click");
        let photo = d.join("a.png");
        std::fs::write(&photo, b"x").unwrap();
        let t0 = Instant::now();
        let mut t = Tracker::new(1);
        let before = vec![proc(10, 4, "explorer")];
        t.see(&before, t0, None, args(&photo));
        let i = input(t0 + Duration::from_millis(100));
        let after = vec![proc(10, 4, "explorer"), proc(20, 10, "photos")];
        t.see(&after, t0 + Duration::from_millis(300), Some(&i), args(&photo));
        assert!(t.waiting());
        // No window yet: still waiting.
        assert!(t.resolve(&after, &[10], t0 + Duration::from_millis(400), &[]).is_empty());
        let got = t.resolve(&after, &[10, 20], t0 + Duration::from_millis(900), &[]);
        assert_eq!(got.len(), 1);
        let (e, pid) = &got[0];
        assert_eq!(*pid, 20);
        assert_eq!(e["kind"], "launch");
        assert_eq!(e["into_running"], false);
        assert_eq!(e["from_program"], "File Explorer");
        assert_eq!(e["file"]["type"], "png");
        assert_eq!(e["actor"], crate::actor::PERSON);
        assert!(!t.waiting());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_program_handing_its_file_to_its_running_copy_is_an_event() {
        let d = dir("handoff");
        let page = d.join("p.html");
        std::fs::write(&page, b"x").unwrap();
        let t0 = Instant::now();
        let mut t = Tracker::new(1);
        let running = vec![proc(10, 4, "explorer"), proc(30, 4, "browser")];
        t.see(&running, t0, None, args(&page));
        let i = input(t0);
        let mut more = running.clone();
        more.push(proc(31, 10, "browser"));
        t.see(&more, t0 + Duration::from_millis(100), Some(&i), args(&page));
        // It ends; the copy already running shows the page.
        let got = t.resolve(&running, &[10, 30], t0 + Duration::from_millis(400), &[]);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].1, 30);
        assert_eq!(got[0].0["into_running"], true);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Windows 11's notepad.exe passes the file to the real Notepad (a program of the same name,
    /// started by Windows, not by it) and stays running without a window: one event, with the
    /// file the launcher was given.
    #[test]
    fn a_launcher_that_stays_running_is_one_event_with_its_file() {
        let d = dir("launcher");
        let note = d.join("n.txt");
        std::fs::write(&note, b"x").unwrap();
        let t0 = Instant::now();
        let mut t = Tracker::new(1);
        t.see(&[proc(10, 4, "explorer"), proc(5, 1, "svchost")], t0, None, args(&note));
        let i = input(t0);
        let all = vec![proc(10, 4, "explorer"), proc(5, 1, "svchost"), proc(20, 10, "notepad"), proc(21, 5, "notepad")];
        let read = |pid: u32| if pid == 20 { (vec!["notepad".into(), note.to_string_lossy().into()], None) } else { (vec!["Notepad".into(), "/SESSION:abc".into()], None) };
        t.see(&all, t0 + Duration::from_millis(100), Some(&i), read);
        let got = t.resolve(&all, &[10, 21], t0 + Duration::from_millis(600), &[]);
        assert_eq!(got.len(), 1, "one click, one event");
        assert_eq!(got[0].1, 21);
        assert_eq!(got[0].0["file"]["type"], "txt", "the launcher's file");
        assert!(!t.waiting(), "the launcher joined it");
        // Notepad already running: the launcher alone, still running, hands over after a moment.
        let mut t = Tracker::new(1);
        let before = vec![proc(10, 4, "explorer"), proc(21, 5, "notepad")];
        t.see(&before, t0, None, args(&note));
        let mut all = before.clone();
        all.push(proc(20, 10, "notepad"));
        t.see(&all, t0, Some(&i), args(&note));
        assert!(t.resolve(&all, &[10, 21], t0 + Duration::from_millis(500), &[]).is_empty(), "not yet");
        let got = t.resolve(&all, &[10, 21], t0 + HANDOFF, &[]);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].0["into_running"], true);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn programs_nobody_started_are_not_events() {
        let t0 = Instant::now();
        let none = |_| (vec![], None);
        // Started with no click or key just before (an updater): nothing.
        let mut t = Tracker::new(1);
        t.see(&[proc(10, 4, "explorer")], t0, None, none);
        let old = input(t0);
        t.see(&[proc(10, 4, "explorer"), proc(20, 9, "updater")], t0 + AFTER_INPUT + Duration::from_millis(1), Some(&old), none);
        assert!(!t.waiting());
        // A helper its own program started (a browser's tab), and one Panoram started.
        let mut t = Tracker::new(1);
        t.see(&[proc(30, 4, "browser")], t0, None, none);
        let i = input(t0);
        t.see(&[proc(30, 4, "browser"), proc(31, 30, "browser"), proc(40, 1, "helper")], t0, Some(&i), none);
        assert!(!t.waiting());
        // Never shows a window: dropped at the deadline, or when it ends without one.
        let mut t = Tracker::new(1);
        t.see(&[proc(10, 4, "explorer")], t0, None, none);
        let all = vec![proc(10, 4, "explorer"), proc(50, 10, "conhost"), proc(51, 10, "quick")];
        t.see(&all, t0, Some(&i), none);
        assert!(t.resolve(&all[..2], &[10], t0 + Duration::from_secs(1), &[]).is_empty(), "51 ended without a window");
        assert!(t.waiting());
        assert!(t.resolve(&all[..2], &[10], t0 + DEADLINE + Duration::from_secs(1), &[]).is_empty());
        assert!(!t.waiting());
        // The first look learns what's running: nothing already open is new.
        let mut t = Tracker::new(1);
        t.see(&all, t0, Some(&i), none);
        assert!(!t.waiting());
    }

    /// A real program opened on a real file becomes an event. It opens a window, so it runs only
    /// when asked: cargo test --profile quick real_launch -- --ignored (Windows: Notepad; macOS:
    /// TextEdit, which needs the accessibility permission for the file's type).
    #[test]
    #[ignore]
    fn real_launch() {
        let d = dir("real");
        let file = d.join("note.txt");
        std::fs::write(&file, b"hello").unwrap();
        let mut t = Tracker::new(1);
        t.see(&procs::processes(), Instant::now(), None, read);
        let i = input(Instant::now());
        let mut cmd = if cfg!(windows) {
            std::process::Command::new("notepad.exe")
        } else {
            let mut c = std::process::Command::new("open");
            c.args(["-a", "TextEdit"]);
            c
        };
        let mut child = cmd.arg(&file).spawn().unwrap();
        let started = Instant::now();
        let mut got = vec![];
        while got.is_empty() && started.elapsed() < DEADLINE {
            std::thread::sleep(Duration::from_millis(100));
            let all = procs::processes();
            t.see(&all, Instant::now(), Some(&i), read);
            got = t.resolve(&all, &procs::with_windows(), Instant::now(), &[]);
        }
        let _ = child.kill();
        let (mut e, pid) = got.pop().expect("an event within the deadline");
        if e.get("file").is_none() {
            if let Some(f) = procs::document(pid).and_then(|d| file_of(&[String::new(), d], &Places::here())) {
                e["file"] = f;
            }
        }
        eprintln!("{e}");
        assert_eq!(e["file"]["type"], "txt", "{e}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn private_blocked_and_careful_launches_keep_their_promises() {
        let d = dir("careful");
        let photo = d.join("a.png");
        std::fs::write(&photo, b"x").unwrap();
        let p = places(&d);
        let c = |args: Vec<String>, careful: bool, actors: Vec<String>, name: &str| Candidate {
            pid: 2,
            stem: name.into(),
            exe: exe(name),
            args,
            seen: Instant::now(),
            input: Input { careful, actors, ..input(Instant::now()) },
        };
        let person = vec![crate::actor::PERSON.to_string()];
        let with_photo = vec!["v".to_string(), photo.to_string_lossy().into()];
        assert!(event(&c(vec!["chrome".into(), "--incognito".into()], false, person.clone(), "chrome"), false, &p, &[]).is_none());
        assert!(event(&c(with_photo.clone(), false, person.clone(), "viewer"), false, &p, &["viewer".into()]).is_none());
        assert!(event(&c(vec![], false, person.clone(), "keepassxc"), false, &p, &[]).is_none());
        let careful = event(&c(with_photo.clone(), true, person.clone(), "viewer"), false, &p, &[]).unwrap();
        assert!(careful.get("file").is_none(), "nothing about a file opened from a mail, chat or bank window");
        let restricted = "pano:anthropic:claude".to_string();
        assert!(event(&c(with_photo.clone(), false, vec![restricted], "viewer"), false, &p, &[]).is_none());
        let both = event(&c(with_photo, false, vec![crate::actor::PERSON.into(), crate::actor::RULE.into()], "viewer"), false, &p, &[]).unwrap();
        assert_eq!(both["actor"], "mixed");
        let _ = std::fs::remove_dir_all(&d);
    }
}
