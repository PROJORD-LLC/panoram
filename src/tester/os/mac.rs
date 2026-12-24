//! macOS: the window in front from the window list (CGWindowList: front to back, with each
//! window's place and program), pictures from ScreenCaptureKit (recorder.rs Grabber, through
//! xcap), keys and mouse from a listen-only event tap, and password fields, private windows and
//! the text to censor from the accessibility interface (the permission Panoram already has to
//! use the mouse and keyboard).
//!
//! Recording needs three of the Mac's permissions: Screen Recording (for the pictures, and for
//! other programs' window titles), Input Monitoring (for the keys) and Accessibility (for password
//! fields and the text to black out; Panoram already asks for it to act). Pano asks for what's
//! missing after joining ([`ask_permissions`]); until it's on, only conversations are recorded and
//! the status says what's missing.
//!
//! Differences from Windows, each the Mac's own:
//! - The window's picture includes its title bar: the window list gives the whole window.
//! - The pointer counts as shown whenever it's over the window (no supported call says it's
//!   hidden, as a game does).
//! - While a password field has the keyboard, macOS sends the tap no keys at all (Secure Event
//!   Input), so typing there can't reach a recording even before the field is checked.
//! - The wheel's direction is the one macOS gives programs, so with natural scrolling on it's the
//!   reverse of Windows'.
//! - Safari doesn't name its private windows anywhere a program can read, so no Safari window is
//!   recorded, nor what's said while one is in front. Chromium browsers' private windows are found by
//!   their toolbar ("Incognito" or "Private") and Firefox's by the title, as on Windows.

use super::{Rect, Wid};
use crate::screen_guard::read::mac::{attr, cfstr, string, text, Cf};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

type CFTypeRef = *const c_void;

/// The Mac's sign-in, unlock and password prompts (SecurityAgent asks for an administrator's
/// password; coreautha is Touch ID's and the password sheet's; loginwindow the lock screen).
pub const SECURITY: &[&str] = &["securityagent", "loginwindow", "coreautha", "coreauthuiagent", "screensaverengine", "universalaccessauthwarn"];
pub const SECURITY_PROMPT: &str = "a macOS sign-in or password prompt is in front";
pub const PAUSE_KEYS: &str = "Control+Option+P";

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGPoint {
    x: f64,
    y: f64,
}

type TapCallback = extern "C" fn(proxy: *mut c_void, kind: u32, event: *mut c_void, user: *mut c_void) -> *mut c_void;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGWindowListCopyWindowInfo(option: u32, relative_to: u32) -> CFTypeRef;
    fn CGEventTapCreate(tap: u32, place: u32, options: u32, events: u64, callback: TapCallback, user: *mut c_void) -> *mut c_void;
    fn CGEventTapEnable(tap: *mut c_void, enable: bool);
    fn CGEventGetIntegerValueField(event: *mut c_void, field: u32) -> i64;
    fn CGEventGetFlags(event: *mut c_void) -> u64;
    fn CGEventCreate(source: *const c_void) -> *mut c_void;
    fn CGEventGetLocation(event: *mut c_void) -> CGPoint;
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
    fn CGPreflightListenEventAccess() -> bool;
    fn CGRequestListenEventAccess() -> bool;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFArrayGetCount(array: CFTypeRef) -> isize;
    fn CFArrayGetValueAtIndex(array: CFTypeRef, index: isize) -> CFTypeRef;
    fn CFArrayGetTypeID() -> usize;
    fn CFArrayCreate(alloc: *const c_void, values: *const CFTypeRef, count: isize, callbacks: *const c_void) -> CFTypeRef;
    fn CFDictionaryGetValue(dict: CFTypeRef, key: CFTypeRef) -> CFTypeRef;
    fn CFDictionaryGetTypeID() -> usize;
    fn CFNumberGetValue(number: CFTypeRef, kind: isize, out: *mut c_void) -> u8;
    fn CFNumberGetTypeID() -> usize;
    fn CFBooleanGetValue(b: CFTypeRef) -> u8;
    fn CFBooleanGetTypeID() -> usize;
    fn CFURLGetString(url: CFTypeRef) -> CFTypeRef;
    fn CFURLGetTypeID() -> usize;
    fn CFGetTypeID(v: CFTypeRef) -> usize;
    fn CFRetain(v: CFTypeRef) -> CFTypeRef;
    fn CFRelease(v: CFTypeRef);
    fn CFMachPortCreateRunLoopSource(alloc: *const c_void, port: *mut c_void, order: isize) -> *mut c_void;
    fn CFMachPortInvalidate(port: *mut c_void);
    fn CFRunLoopGetCurrent() -> *mut c_void;
    fn CFRunLoopAddSource(rl: *mut c_void, source: *mut c_void, mode: CFTypeRef);
    fn CFRunLoopRunInMode(mode: CFTypeRef, seconds: f64, return_after_source: u8) -> i32;
    static kCFRunLoopCommonModes: CFTypeRef;
    static kCFRunLoopDefaultMode: CFTypeRef;
    static kCFTypeArrayCallBacks: u8;
    static kCFBooleanTrue: CFTypeRef;
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXUIElementCreateApplication(pid: i32) -> CFTypeRef;
    fn AXUIElementCopyMultipleAttributeValues(element: CFTypeRef, attributes: CFTypeRef, options: u32, values: *mut CFTypeRef) -> i32;
    fn AXUIElementSetMessagingTimeout(element: CFTypeRef, seconds: f32) -> i32;
    fn AXUIElementSetAttributeValue(element: CFTypeRef, attribute: CFTypeRef, value: CFTypeRef) -> i32;
    fn AXUIElementGetPid(element: CFTypeRef, pid: *mut i32) -> i32;
    fn AXValueGetValue(value: CFTypeRef, kind: u32, out: *mut c_void) -> u8;
    fn AXIsProcessTrusted() -> u8;
}

const K_CF_NUMBER_SINT64: isize = 4;
const K_CF_NUMBER_DOUBLE: isize = 13;

fn type_is(v: CFTypeRef, id: usize) -> bool {
    !v.is_null() && unsafe { CFGetTypeID(v) } == id
}

fn number(v: CFTypeRef) -> Option<f64> {
    if !type_is(v, unsafe { CFNumberGetTypeID() }) {
        return None;
    }
    let mut out = 0f64;
    (unsafe { CFNumberGetValue(v, K_CF_NUMBER_DOUBLE, &mut out as *mut f64 as *mut c_void) } != 0).then_some(out)
}

fn int(v: CFTypeRef) -> Option<i64> {
    if !type_is(v, unsafe { CFNumberGetTypeID() }) {
        return None;
    }
    let mut out = 0i64;
    (unsafe { CFNumberGetValue(v, K_CF_NUMBER_SINT64, &mut out as *mut i64 as *mut c_void) } != 0).then_some(out)
}

/// A value borrowed from a dictionary or array (not released here).
fn borrowed_string(v: CFTypeRef) -> Option<String> {
    if v.is_null() {
        return None;
    }
    let held = Cf(unsafe { CFRetain(v) });
    string(&held)
}

/// One window in the window list.
#[derive(Clone, Debug, Default)]
struct Info {
    id: Wid,
    pid: u32,
    layer: i64,
    title: String,
    /// The program's own name ("Google Chrome").
    owner: String,
    bounds: (f64, f64, f64, f64),
}

/// The on-screen windows, front to back.
fn list() -> Vec<Info> {
    // kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements
    let arr = unsafe { CGWindowListCopyWindowInfo(1 | 16, 0) };
    if arr.is_null() {
        return vec![];
    }
    let arr = Cf(arr);
    let keys = ["kCGWindowNumber", "kCGWindowOwnerPID", "kCGWindowLayer", "kCGWindowName", "kCGWindowOwnerName", "kCGWindowBounds", "kCGWindowAlpha"].map(cfstr);
    let (x, y, w, h) = (cfstr("X"), cfstr("Y"), cfstr("Width"), cfstr("Height"));
    let mut out = vec![];
    unsafe {
        for i in 0..CFArrayGetCount(arr.0) {
            let d = CFArrayGetValueAtIndex(arr.0, i);
            if !type_is(d, CFDictionaryGetTypeID()) {
                continue;
            }
            let get = |k: &Cf| CFDictionaryGetValue(d, k.0);
            if number(get(&keys[6])).is_some_and(|a| a <= 0.0) {
                continue;
            }
            let b = get(&keys[5]);
            let bounds = if type_is(b, CFDictionaryGetTypeID()) {
                let n = |k: &Cf| number(CFDictionaryGetValue(b, k.0)).unwrap_or(0.0);
                (n(&x), n(&y), n(&w), n(&h))
            } else {
                (0.0, 0.0, 0.0, 0.0)
            };
            out.push(Info {
                id: int(get(&keys[0])).unwrap_or(0) as Wid,
                pid: int(get(&keys[1])).unwrap_or(0) as u32,
                layer: int(get(&keys[2])).unwrap_or(-1),
                title: borrowed_string(get(&keys[3])).unwrap_or_default(),
                owner: borrowed_string(get(&keys[4])).unwrap_or_default(),
                bounds,
            });
        }
    }
    out
}

/// The window list, read again at most every 30 ms: the recorder asks several things of the same
/// window each picture.
fn windows() -> Vec<Info> {
    static LAST: Mutex<Option<(Instant, Vec<Info>)>> = Mutex::new(None);
    let mut g = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, l)) = g.as_ref() {
        if at.elapsed() < Duration::from_millis(30) {
            return l.clone();
        }
    }
    let l = list();
    *g = Some((Instant::now(), l.clone()));
    l
}

fn info(w: Wid) -> Option<Info> {
    windows().into_iter().find(|i| i.id == w)
}

/// The recording thread needs nothing set up on a Mac.
pub fn dpi_aware() {}

/// Why the screen can't be recorded now: one of the three permissions isn't on yet (looked up at
/// most every two seconds). Conversations are still recorded meanwhile.
pub fn screen_why_not() -> Option<String> {
    static LAST: Mutex<Option<(Instant, Option<&'static str>)>> = Mutex::new(None);
    let mut g = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let missing = match *g {
        Some((at, m)) if at.elapsed() < Duration::from_secs(2) => m,
        _ => {
            let m = unsafe {
                if !CGPreflightScreenCaptureAccess() {
                    Some("Screen Recording")
                } else if !CGPreflightListenEventAccess() {
                    Some("Input Monitoring")
                } else if AXIsProcessTrusted() == 0 {
                    // Without it password fields can't be found, so nothing could be recorded.
                    Some("Accessibility")
                } else {
                    None
                }
            };
            *g = Some((Instant::now(), m));
            m
        }
    };
    missing.map(|m| format!("macOS hasn't allowed Panoram {m} yet (System Settings, Privacy & Security): only conversations are recorded"))
}

/// Asks macOS for what recording needs (its own windows open, once each) and says what to turn
/// on: Screen Recording for the pictures, Input Monitoring for the keys, and Accessibility (which
/// Panoram already uses to act) to find password fields and the text to black out.
pub fn ask_permissions() -> Option<String> {
    let (screen, input, access) = unsafe { (CGPreflightScreenCaptureAccess(), CGPreflightListenEventAccess(), AXIsProcessTrusted() != 0) };
    unsafe {
        if !screen {
            CGRequestScreenCaptureAccess();
        }
        if !input {
            CGRequestListenEventAccess();
        }
    }
    let missing: Vec<&str> = [(screen, "Screen Recording"), (input, "Input Monitoring"), (access, "Accessibility")].into_iter().filter(|(ok, _)| !ok).map(|(_, name)| name).collect();
    let list = match missing.as_slice() {
        [] => return None,
        [one] => one.to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    };
    Some(format!("One more step on a Mac: in System Settings, under Privacy and Security, turn on Panoram for {list}. Then I can record."))
}

/// The front window: the first ordinary window (layer 0) in the list. Panoram's bar floats above
/// on a layer of its own, so it's never this.
pub fn front() -> Wid {
    windows().into_iter().find(|i| i.layer == 0 && i.bounds.2 >= 1.0 && i.bounds.3 >= 1.0).map(|i| i.id).unwrap_or(0)
}

pub fn pid(w: Wid) -> u32 {
    info(w).map(|i| i.pid).unwrap_or(0)
}

/// The window's title, or its program's name when it has none (titles need Screen Recording).
pub fn title(w: Wid) -> String {
    info(w).map(|i| if i.title.trim().is_empty() { i.owner } else { i.title }).unwrap_or_default()
}

pub fn exe_path(w: Wid) -> Option<PathBuf> {
    let pid = pid(w);
    if pid == 0 {
        return None;
    }
    let mut buf = vec![0u8; 4096];
    let n = unsafe { libc::proc_pidpath(pid as i32, buf.as_mut_ptr() as *mut c_void, buf.len() as u32) };
    (n > 0).then(|| PathBuf::from(String::from_utf8_lossy(&buf[..n as usize]).into_owned()))
}

/// What to call the program: its app's name ("Microsoft Excel" from Microsoft Excel.app), or for
/// programs that only host something else (browsers, Java) the window's title, as on Windows.
pub fn app_name(exe: Option<&Path>, title: &str) -> String {
    if !crate::recorder::is_host(&super::stem(exe)) {
        let bundle = exe.and_then(|p| p.ancestors().find(|a| a.extension().is_some_and(|e| e == "app")));
        if let Some(name) = bundle.and_then(|b| b.file_stem()) {
            return name.to_string_lossy().into_owned();
        }
        if let Some(name) = exe.and_then(|p| p.file_stem()) {
            return name.to_string_lossy().into_owned();
        }
    }
    crate::recorder::clean_title(title)
}

/// The whole window, in points (the window list has no inside without the title bar).
pub fn client_rect(w: Wid) -> Option<Rect> {
    let (x, y, wd, ht) = info(w)?.bounds;
    (wd >= 64.0 && ht >= 64.0).then(|| (x.round() as i32, y.round() as i32, wd.round() as u32, ht.round() as u32))
}

pub fn visible() -> Vec<Wid> {
    windows().into_iter().filter(|i| i.layer == 0 && !i.title.trim().is_empty()).map(|i| i.id).collect()
}

pub fn cursor_in(rect: Rect) -> Option<[f64; 2]> {
    let e = unsafe { CGEventCreate(std::ptr::null()) };
    if e.is_null() {
        return None;
    }
    let p = unsafe { CGEventGetLocation(e) };
    unsafe { CFRelease(e) };
    let (x, y) = ((p.x - rect.0 as f64) / rect.2 as f64, (p.y - rect.1 as f64) / rect.3 as f64);
    ((0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y)).then(|| [(x * 1000.0).round() / 1000.0, (y * 1000.0).round() / 1000.0])
}

/// Control+Option+P, from the keys the tap saw held.
pub fn pause_keys(inputs: &crate::recorder::Inputs) -> bool {
    inputs.pause_keys()
}

// ───────────────────────────── Keys and mouse ─────────────────────────────

/// The tap, so it can be turned back on when macOS turns it off (a slow callback, or input it
/// guards).
static TAP: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());

/// The keyboard and mouse, from a listen-only event tap on its own thread, for as long as it's
/// held. Every event Panoram sends carries its stamp as the event source's user data (actor.rs).
/// Until Input Monitoring is allowed the thread waits for it (and screen_why_not keeps pictures
/// off), so allowing it later needs no restart.
pub struct Input {
    stop: std::sync::Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Input {
    pub fn start() -> anyhow::Result<Input> {
        if let Ok(mut i) = crate::recorder::INPUTS.lock() {
            *i = Some(Default::default());
        }
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let quit = stop.clone();
        let handle = std::thread::Builder::new().name("tester-input".into()).spawn(move || unsafe {
            while !CGPreflightListenEventAccess() {
                if quit.load(Ordering::Relaxed) {
                    return;
                }
                std::thread::sleep(Duration::from_secs(1));
            }
            // Left, right and other buttons down and up, moves and drags, keys, modifiers, wheel.
            let kinds: [u32; 14] = [1, 2, 3, 4, 5, 6, 7, 10, 11, 12, 22, 25, 26, 27];
            let mask = kinds.iter().fold(0u64, |m, k| m | (1u64 << k));
            // kCGSessionEventTap, kCGHeadInsertEventTap, kCGEventTapOptionListenOnly
            let tap = CGEventTapCreate(1, 0, 1, mask, on_event, std::ptr::null_mut());
            if tap.is_null() {
                return;
            }
            TAP.store(tap, Ordering::SeqCst);
            let source = CFMachPortCreateRunLoopSource(std::ptr::null(), tap, 0);
            CFRunLoopAddSource(CFRunLoopGetCurrent(), source, kCFRunLoopCommonModes);
            CGEventTapEnable(tap, true);
            // Half a second at a time, so letting go is noticed without signalling the loop.
            while !quit.load(Ordering::Relaxed) {
                CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.5, 0);
            }
            CGEventTapEnable(tap, false);
            TAP.store(std::ptr::null_mut(), Ordering::SeqCst);
            CFMachPortInvalidate(tap);
            CFRelease(source as CFTypeRef);
            CFRelease(tap as CFTypeRef);
        })?;
        Ok(Input { stop, handle: Some(handle) })
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

/// Modifier keys: (Mac key code, device flag for that side, Windows key code recorded).
const MODIFIERS: [(i64, u64, u16); 8] = [
    (0x38, 0x02, 0x10),   // left Shift
    (0x3C, 0x04, 0x10),   // right Shift
    (0x3B, 0x01, 0x11),   // left Control
    (0x3E, 0x2000, 0x11), // right Control
    (0x3A, 0x20, 0x12),   // left Option (Alt)
    (0x3D, 0x40, 0x12),   // right Option
    (0x37, 0x08, 0x5B),   // left Command (the Windows key)
    (0x36, 0x10, 0x5C),   // right Command
];

extern "C" fn on_event(_proxy: *mut c_void, kind: u32, event: *mut c_void, _user: *mut c_void) -> *mut c_void {
    // macOS turned the tap off (it took too long, or for secure input): on again.
    if kind == 0xFFFF_FFFE || kind == 0xFFFF_FFFF {
        let tap = TAP.load(Ordering::SeqCst);
        if !tap.is_null() {
            unsafe { CGEventTapEnable(tap, true) };
        }
        return event;
    }
    if event.is_null() {
        return event;
    }
    let field = |f: u32| unsafe { CGEventGetIntegerValueField(event, f) };
    // kCGEventSourceUserData carries Panoram's stamp; kCGEventSourceUnixProcessID is 0 for the
    // keyboard and mouse themselves, a program's for input it sent.
    let who = crate::actor::classify(field(42) as u32, field(41) != 0);
    let Ok(mut g) = crate::recorder::INPUTS.lock() else { return event };
    let Some(inp) = g.as_mut() else { return event };
    match kind {
        1 => inp.button(0, true, who),
        2 => inp.button(0, false, who),
        3 => inp.button(1, true, who),
        4 => inp.button(1, false, who),
        // Other buttons: 2 middle, 3 back, 4 forward.
        25 | 26 => {
            let i = match field(3) {
                2 => 2,
                3 => 3,
                4 => 4,
                _ => usize::MAX,
            };
            inp.button(i, kind == 25, who);
        }
        5 | 6 | 7 | 27 => inp.moved(field(4), field(5), who),
        10 | 11 => {
            if let Some(vk) = vk_of(field(9)) {
                inp.key(vk, kind == 10, who);
            }
        }
        12 => {
            let code = field(9);
            let flags = unsafe { CGEventGetFlags(event) };
            if code == 0x39 {
                // Caps Lock: one event a press.
                inp.key(0x14, true, who.clone());
                inp.key(0x14, false, who);
            } else if let Some(&(_, _, vk)) = MODIFIERS.iter().find(|(c, _, _)| *c == code) {
                // Down while either side of it is held.
                let held = MODIFIERS.iter().filter(|(_, _, v)| *v == vk).any(|(_, bit, _)| flags & bit != 0);
                inp.key(vk, held, who);
            }
        }
        22 => {
            // A trackpad scrolls in points (about ten a notch), a wheel in lines.
            let delta = if field(88) != 0 { field(96) * 12 } else { field(11) * 120 };
            if delta != 0 {
                inp.scrolled(delta, who);
            }
        }
        _ => {}
    }
    event
}

/// A Mac key code (where the key is, on a US keyboard) as Windows' virtual-key code.
fn vk_of(code: i64) -> Option<u16> {
    const LETTERS: [(i64, u8); 26] = [
        (0x00, b'A'), (0x0B, b'B'), (0x08, b'C'), (0x02, b'D'), (0x0E, b'E'), (0x03, b'F'), (0x05, b'G'), (0x04, b'H'), (0x22, b'I'),
        (0x26, b'J'), (0x28, b'K'), (0x25, b'L'), (0x2E, b'M'), (0x2D, b'N'), (0x1F, b'O'), (0x23, b'P'), (0x0C, b'Q'), (0x0F, b'R'),
        (0x01, b'S'), (0x11, b'T'), (0x20, b'U'), (0x09, b'V'), (0x0D, b'W'), (0x07, b'X'), (0x10, b'Y'), (0x06, b'Z'),
    ];
    if let Some((_, c)) = LETTERS.iter().find(|(k, _)| *k == code) {
        return Some(*c as u16);
    }
    Some(match code {
        0x1D => 0x30,
        0x12 => 0x31,
        0x13 => 0x32,
        0x14 => 0x33,
        0x15 => 0x34,
        0x17 => 0x35,
        0x16 => 0x36,
        0x1A => 0x37,
        0x1C => 0x38,
        0x19 => 0x39,
        0x24 | 0x4C => 0x0D, // Return, keypad Enter
        0x30 => 0x09,
        0x31 => 0x20,
        0x33 => 0x08, // Delete (backspace)
        0x75 => 0x2E, // forward Delete
        0x35 => 0x1B,
        0x7B => 0x25,
        0x7E => 0x26,
        0x7C => 0x27,
        0x7D => 0x28,
        0x73 => 0x24, // Home
        0x77 => 0x23, // End
        0x74 => 0x21, // Page Up
        0x79 => 0x22, // Page Down
        0x72 => 0x2D, // Help (Insert)
        0x29 => 0xBA,
        0x18 => 0xBB,
        0x2B => 0xBC,
        0x1B => 0xBD,
        0x2F => 0xBE,
        0x2C => 0xBF,
        0x32 => 0xC0,
        0x21 => 0xDB,
        0x2A => 0xDC,
        0x1E => 0xDD,
        0x27 => 0xDE,
        0x0A => 0xE2, // the key beside left Shift on ISO keyboards
        0x52 => 0x60,
        0x53 => 0x61,
        0x54 => 0x62,
        0x55 => 0x63,
        0x56 => 0x64,
        0x57 => 0x65,
        0x58 => 0x66,
        0x59 => 0x67,
        0x5B => 0x68,
        0x5C => 0x69,
        0x43 => 0x6A,
        0x45 => 0x6B,
        0x4E => 0x6D,
        0x41 => 0x6E,
        0x4B => 0x6F,
        0x51 => 0xBB, // keypad =
        0x7A => 0x70,
        0x78 => 0x71,
        0x63 => 0x72,
        0x76 => 0x73,
        0x60 => 0x74,
        0x61 => 0x75,
        0x62 => 0x76,
        0x64 => 0x77,
        0x65 => 0x78,
        0x6D => 0x79,
        0x67 => 0x7A,
        0x6F => 0x7B,
        0x69 => 0x7C,
        0x6B => 0x7D,
        0x71 => 0x7E,
        0x6A => 0x7F,
        0x40 => 0x80,
        0x4F => 0x81,
        0x50 => 0x82,
        0x5A => 0x83,
        _ => return None,
    })
}

// ───────────────────────────── Accessibility ─────────────────────────────

/// Several attributes of one element in one request (one message to its program, not one each).
/// Missing ones come back as None.
fn attrs(e: &Cf, names: &[&Cf]) -> Vec<Option<Cf>> {
    let ptrs: Vec<CFTypeRef> = names.iter().map(|n| n.0).collect();
    let array = Cf(unsafe { CFArrayCreate(std::ptr::null(), ptrs.as_ptr(), ptrs.len() as isize, &kCFTypeArrayCallBacks as *const u8 as *const c_void) });
    let mut values: CFTypeRef = std::ptr::null();
    let err = unsafe { AXUIElementCopyMultipleAttributeValues(e.0, array.0, 0, &mut values) };
    if err != 0 || values.is_null() {
        return names.iter().map(|_| None).collect();
    }
    let values = Cf(values);
    (0..names.len())
        .map(|i| {
            let v = unsafe { CFArrayGetValueAtIndex(values.0, i as isize) };
            (!v.is_null()).then(|| Cf(unsafe { CFRetain(v) }))
        })
        .collect()
}

/// The items of a CFArray, each retained.
fn items(a: &Cf) -> Vec<Cf> {
    unsafe {
        if !type_is(a.0, CFArrayGetTypeID()) {
            return vec![];
        }
        (0..CFArrayGetCount(a.0)).map(|i| CFArrayGetValueAtIndex(a.0, i)).filter(|v| !v.is_null()).map(|v| Cf(CFRetain(v))).collect()
    }
}

fn boolean(v: &Option<Cf>) -> bool {
    v.as_ref().is_some_and(|v| type_is(v.0, unsafe { CFBooleanGetTypeID() }) && unsafe { CFBooleanGetValue(v.0) } != 0)
}

fn text_of(v: &Option<Cf>) -> String {
    v.as_ref().and_then(string).unwrap_or_default()
}

fn point(v: &Option<Cf>, kind: u32) -> Option<(f64, f64)> {
    let v = v.as_ref()?;
    let mut p = [0f64; 2];
    (unsafe { AXValueGetValue(v.0, kind, p.as_mut_ptr() as *mut c_void) } != 0).then_some((p[0], p[1]))
}

fn url(v: &Option<Cf>) -> String {
    let Some(v) = v.as_ref() else { return String::new() };
    if !type_is(v.0, unsafe { CFURLGetTypeID() }) {
        return string(v).unwrap_or_default();
    }
    borrowed_string(unsafe { CFURLGetString(v.0) }).unwrap_or_default()
}

/// The app's window `title` (or its focused window), with the app's messages limited to `wait`.
/// Chromium browsers and Electron apps make their pages readable when asked this way.
fn window_of(pid: u32, title: &str, wait: f32) -> Option<Cf> {
    let app = Cf(unsafe { AXUIElementCreateApplication(pid as i32) });
    if app.0.is_null() {
        return None;
    }
    unsafe {
        AXUIElementSetMessagingTimeout(app.0, wait);
        AXUIElementSetAttributeValue(app.0, cfstr("AXManualAccessibility").0, kCFBooleanTrue);
    }
    let all = attr(&app, "AXWindows").map(|w| items(&w)).unwrap_or_default();
    all.into_iter().find(|w| text(w, "AXTitle") == title).or_else(|| attr(&app, "AXFocusedWindow"))
}

/// The file the program's focused window shows (its AXDocument, a file:// address), when it says.
/// A file opened from Finder reaches the program in a message of its own, not in the words it
/// starts with, so this is how a launch event learns which file it was (procs.rs).
pub fn document(pid: u32) -> Option<String> {
    let w = window_of(pid, "\u{0}", 0.5)?;
    let d = url(&attr(&w, "AXDocument"));
    (!d.is_empty()).then_some(d)
}

/// The field with the keyboard is a password field, and which program has it.
fn focused_password() -> Option<(u32, bool)> {
    let sys = crate::screen_guard::read::mac::system();
    let app = attr(&sys, "AXFocusedApplication")?;
    let mut pid = 0i32;
    unsafe { AXUIElementGetPid(app.0, &mut pid) };
    let pw = attr(&app, "AXFocusedUIElement").is_some_and(|e| text(&e, "AXSubrole") == "AXSecureTextField");
    Some((pid as u32, pw))
}

/// What the password check last found: the program in front, whether its field with the keyboard
/// is a password field, and when.
static LAST_FIELD: Mutex<Option<(u32, bool, Instant)>> = Mutex::new(None);
static POLLING: AtomicBool = AtomicBool::new(false);

/// Password fields and private windows, through the accessibility interface.
pub struct Guard;

impl Guard {
    pub fn new() -> Guard {
        Guard
    }

    /// Starts the check of the field with the keyboard, ten times a second on its own thread,
    /// so a program slow to answer never holds up recording.
    pub fn start(&self) {
        if POLLING.swap(true, Ordering::SeqCst) {
            return;
        }
        let _ = std::thread::Builder::new().name("tester-password-poll".into()).spawn(|| loop {
            if super::super::SHUTDOWN.load(Ordering::Relaxed) {
                return;
            }
            if super::super::active() {
                if let Some((pid, pw)) = focused_password() {
                    if let Ok(mut g) = LAST_FIELD.lock() {
                        *g = Some((pid, pw, Instant::now()));
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(100));
        });
    }

    /// The last check's answer for this window's program, if it's fresh; None until there is one
    /// (the recorder treats that as a password field).
    pub fn password(&mut self, _w: Wid, pid: u32) -> Option<bool> {
        let g = LAST_FIELD.lock().ok()?;
        let (p, pw, at) = (*g)?;
        (p == pid && at.elapsed() < Duration::from_millis(500)).then_some(pw)
    }

    /// Chromium browsers name a private window in their toolbar, not the title. Safari names it
    /// nowhere a program can read, so every Safari window counts as private and isn't recorded.
    pub fn private(&mut self, w: Wid, pid: u32, stem: &str) -> bool {
        let word = match stem {
            "safari" => return true,
            "chrome" | "chromium" | "vivaldi" | "arc" => "Incognito",
            "brave" | "opera" | "opera_gx" => "Private",
            _ => return false,
        };
        let Some(win) = window_of(pid, &title(w), 0.5) else { return true };
        let mut queue = std::collections::VecDeque::from([(win, 0u32)]);
        let mut seen = 0;
        while let Some((n, depth)) = queue.pop_front() {
            seen += 1;
            if seen > 400 {
                break;
            }
            if [text(&n, "AXTitle"), text(&n, "AXDescription")].iter().any(|t| t.contains(word)) {
                return true;
            }
            if depth < 8 {
                if let Some(kids) = attr(&n, "AXChildren") {
                    queue.extend(items(&kids).into_iter().map(|k| (k, depth + 1)));
                }
            }
        }
        false
    }
}

/// Every element of the window with its text and place, for censoring (censor.rs), as shares of
/// the window. A browser window without a readable page is an error: its page is never recorded
/// unread.
pub(in crate::tester) fn read(want: &super::super::censor::live::Want) -> Result<Vec<super::super::censor::Element>, String> {
    use super::super::censor::{Element, Kind};
    let win = window_of(want.pid, &want.title, 1.0).ok_or("the window can't be read")?;
    let names = ["AXRole", "AXSubrole", "AXTitle", "AXDescription", "AXValue", "AXPosition", "AXSize", "AXFocused", "AXURL", "AXChildren"].map(cfstr);
    let refs: Vec<&Cf> = names.iter().collect();
    let (x, y, cw, ch) = (want.rect.0 as f64, want.rect.1 as f64, want.rect.2.max(1) as f64, want.rect.3.max(1) as f64);
    let started = Instant::now();
    let mut out = vec![];
    let mut page = false;
    let mut queue = std::collections::VecDeque::from([win]);
    let mut seen = 0;
    while let Some(n) = queue.pop_front() {
        seen += 1;
        // A very big window is read in part, as far as two seconds go.
        if seen > 5000 || started.elapsed() > Duration::from_secs(2) {
            break;
        }
        let v = attrs(&n, &refs);
        let role = text_of(&v[0]);
        let subrole = text_of(&v[1]);
        let password = subrole == "AXSecureTextField";
        let title = text_of(&v[2]);
        let label = if title.trim().is_empty() { text_of(&v[3]) } else { title };
        let value = if password { String::new() } else { text_of(&v[4]) };
        let kind = match role.as_str() {
            "AXRadioButton" if subrole == "AXTabButton" => Kind::Tab,
            "AXButton" | "AXMenuButton" | "AXPopUpButton" | "AXDisclosureTriangle" => Kind::Button,
            "AXLink" => Kind::Link,
            "AXMenuItem" | "AXMenuBarItem" => Kind::MenuItem,
            "AXCheckBox" | "AXRadioButton" => Kind::Check,
            "AXStaticText" | "AXHeading" | "AXHelpTag" => Kind::Text,
            "AXTextField" | "AXTextArea" | "AXComboBox" | "AXSearchField" => Kind::Edit,
            "AXWebArea" => Kind::Document,
            "AXImage" => Kind::Image,
            "AXRow" | "AXCell" | "AXOutlineRow" => Kind::Item,
            "AXScrollBar" | "AXSlider" | "AXValueIndicator" | "AXProgressIndicator" | "AXSplitter" | "AXIncrementor" | "AXLevelIndicator" => Kind::Other,
            _ => Kind::Container,
        };
        page |= kind == Kind::Document;
        // The text a label shows is its value on a Mac; Windows calls it the name.
        let (name, value) = match kind {
            Kind::Text if !value.is_empty() => (value, String::new()),
            Kind::Document => (label, url(&v[8])),
            _ => (label, value),
        };
        if let (Some((px, py)), Some((sw, sh))) = (point(&v[5], 1), point(&v[6], 2)) {
            let rect = [
                ((px - x) / cw).clamp(0.0, 1.0) as f32,
                ((py - y) / ch).clamp(0.0, 1.0) as f32,
                ((px + sw - x) / cw).clamp(0.0, 1.0) as f32,
                ((py + sh - y) / ch).clamp(0.0, 1.0) as f32,
            ];
            if rect[2] > rect[0] && rect[3] > rect[1] {
                out.push(Element { kind, name, value, rect, password, focused: boolean(&v[7]) });
            }
        }
        if let Some(kids) = v[9].as_ref() {
            queue.extend(items(kids));
        }
    }
    if want.browser && !page {
        return Err("the browser's page can't be read".into());
    }
    Ok(out)
}
