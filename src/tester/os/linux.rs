//! Linux: on X11, the window in front and its place from the window manager's own list
//! (_NET_ACTIVE_WINDOW), pictures copied with xcap, and keys and mouse from the X server's raw
//! input (XInput 2). Password fields, private windows and the text to censor come from the
//! accessibility bus (AT-SPI) on X11 and Wayland alike.
//!
//! Wayland lets no program see other programs' windows' places or the keyboard and mouse, and
//! xcap's screen recording there asks the person to pick a screen each time through the desktop
//! portal. So on Wayland only conversations are recorded: the program in front still comes from
//! the accessibility bus (for the name a conversation is kept under, and the same never-record
//! rules), and the status says why there are no pictures.
//!
//! Differences from Windows, each the platform's own:
//! - Keys are recorded by where they are on the keyboard (a US layout's key codes), as on a Mac:
//!   the X server's raw events carry no layout.
//! - Pictures are copies, not a stream: the X server has no screen stream (slower, at most the
//!   rate a copy takes).
//! - Chrome and Firefox show their pages on the accessibility bus only while it's on (it is when
//!   a screen reader or the desktop's accessibility setting is on). Until then a browser page
//!   can't be read, so it isn't recorded (censor.rs fails closed).
//! - The pointer counts as shown whenever it's over the window (X11 doesn't say when a game hides
//!   it).

use super::{Rect, Wid};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, Window};
use x11rb::rust_connection::RustConnection;
use zbus::zvariant::{OwnedObjectPath, OwnedValue};

/// Common sign-in and password prompts: polkit's agents, GNOME's keyring prompt, KDE's wallet,
/// screen lockers.
pub const SECURITY: &[&str] = &[
    "polkit-gnome-authentication-agent-1",
    "polkit-kde-authentication-agent-1",
    "polkit-mate-authentication-agent-1",
    "lxpolkit",
    "gcr-prompter",
    "pinentry",
    "pinentry-gnome3",
    "pinentry-qt",
    "pinentry-gtk-2",
    "ksecretd",
    "kwalletd5",
    "kwalletd6",
    "gnome-screensaver",
    "xscreensaver",
    "light-locker",
    "i3lock",
    "xsecurelock",
];
pub const SECURITY_PROMPT: &str = "a Linux sign-in or password prompt is in front";
pub const PAUSE_KEYS: &str = "Ctrl+Alt+P";

/// A Wayland session: the place other programs' windows are and the keyboard can't be seen.
fn wayland() -> bool {
    static W: OnceLock<bool> = OnceLock::new();
    *W.get_or_init(|| std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) || std::env::var("XDG_SESSION_TYPE").is_ok_and(|v| v == "wayland"))
}

// ───────────────────────────── X11 ─────────────────────────────

struct X {
    conn: RustConnection,
    root: Window,
    active: u32,
    name: u32,
    utf8: u32,
    pid: u32,
    stacking: u32,
    state: u32,
    hidden: u32,
}

fn x11() -> Option<&'static X> {
    static X11: OnceLock<Option<X>> = OnceLock::new();
    X11.get_or_init(|| {
        if wayland() {
            return None;
        }
        let (conn, screen) = x11rb::connect(None).ok()?;
        let root = conn.setup().roots.get(screen)?.root;
        let atom = |n: &[u8]| conn.intern_atom(false, n).ok()?.reply().ok().map(|r| r.atom);
        Some(X {
            active: atom(b"_NET_ACTIVE_WINDOW")?,
            name: atom(b"_NET_WM_NAME")?,
            utf8: atom(b"UTF8_STRING")?,
            pid: atom(b"_NET_WM_PID")?,
            stacking: atom(b"_NET_CLIENT_LIST_STACKING")?,
            state: atom(b"_NET_WM_STATE")?,
            hidden: atom(b"_NET_WM_STATE_HIDDEN")?,
            conn,
            root,
        })
    })
    .as_ref()
}

impl X {
    fn words(&self, w: Window, prop: u32) -> Vec<u32> {
        self.conn
            .get_property(false, w, prop, AtomEnum::ANY, 0, 4096)
            .ok()
            .and_then(|c| c.reply().ok())
            .and_then(|r| r.value32().map(|v| v.collect()))
            .unwrap_or_default()
    }

    fn text(&self, w: Window, prop: u32, kind: u32) -> Option<String> {
        let r = self.conn.get_property(false, w, prop, kind, 0, 1024).ok()?.reply().ok()?;
        (!r.value.is_empty()).then(|| String::from_utf8_lossy(&r.value).trim_end_matches('\0').to_string())
    }
}

// ───────────────────────────── Accessibility (AT-SPI) ─────────────────────────────

type Node = (String, OwnedObjectPath);

const ROLE_PASSWORD_TEXT: u32 = 40;
const STATE_ACTIVE: u64 = 1 << 1;
const STATE_FOCUSED: u64 = 1 << 12;
const STATE_SHOWING: u64 = 1 << 25;

fn bus() -> Option<&'static zbus::blocking::Connection> {
    crate::screen_guard::read::atspi_bus()
}

fn call<B, R>(n: &Node, iface: &str, method: &str, body: &B) -> Option<R>
where
    B: serde::Serialize + zbus::zvariant::Type,
    R: serde::de::DeserializeOwned + zbus::zvariant::Type,
{
    let reply = bus()?.call_method(Some(n.0.as_str()), n.1.as_str(), Some(iface), method, body).ok()?;
    reply.body().deserialize::<R>().ok()
}

fn prop(n: &Node, name: &str) -> String {
    call::<_, OwnedValue>(n, "org.freedesktop.DBus.Properties", "Get", &("org.a11y.atspi.Accessible", name))
        .and_then(|v| String::try_from(v).ok())
        .unwrap_or_default()
}

fn children(n: &Node) -> Vec<Node> {
    call::<_, Vec<Node>>(n, "org.a11y.atspi.Accessible", "GetChildren", &())
        .unwrap_or_default()
        .into_iter()
        .filter(|(bus, path)| !bus.is_empty() && path.as_str() != "/org/a11y/atspi/null")
        .collect()
}

fn role(n: &Node) -> u32 {
    call(n, "org.a11y.atspi.Accessible", "GetRole", &()).unwrap_or(0)
}

fn states(n: &Node) -> u64 {
    let s: Vec<u32> = call(n, "org.a11y.atspi.Accessible", "GetState", &()).unwrap_or_default();
    s.first().copied().unwrap_or(0) as u64 | (s.get(1).copied().unwrap_or(0) as u64) << 32
}

fn extents(n: &Node) -> Option<(i32, i32, i32, i32)> {
    call(n, "org.a11y.atspi.Component", "GetExtents", &(0u32,))
}

/// The process behind a program on the accessibility bus.
fn pid_of(bus_name: &str) -> u32 {
    let Some(b) = bus() else { return 0 };
    b.call_method(Some("org.freedesktop.DBus"), "/org/freedesktop/DBus", Some("org.freedesktop.DBus"), "GetConnectionUnixProcessID", &(bus_name,))
        .ok()
        .and_then(|r| r.body().deserialize::<u32>().ok())
        .unwrap_or(0)
}

fn registry() -> Option<Node> {
    Some(("org.a11y.atspi.Registry".into(), OwnedObjectPath::try_from("/org/a11y/atspi/accessible/root").ok()?))
}

/// One program's window on the accessibility bus.
#[derive(Clone)]
struct A11yWindow {
    node: Node,
    pid: u32,
    title: String,
    active: bool,
}

/// Every program's windows on the accessibility bus, read again at most every 250 ms.
fn a11y_windows() -> Vec<A11yWindow> {
    static LAST: Mutex<Option<(Instant, Vec<A11yWindow>)>> = Mutex::new(None);
    let mut g = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, l)) = g.as_ref() {
        if at.elapsed() < Duration::from_millis(250) {
            return l.clone();
        }
    }
    let mut out = vec![];
    if let Some(root) = registry() {
        for app in children(&root).into_iter().take(80) {
            let pid = pid_of(&app.0);
            for w in children(&app).into_iter().take(40) {
                let st = states(&w);
                out.push(A11yWindow { title: prop(&w, "Name"), active: st & STATE_ACTIVE != 0, node: w, pid });
            }
        }
    }
    *g = Some((Instant::now(), out.clone()));
    out
}

/// A program's window on the accessibility bus: the one titled `title`, else its active one.
fn a11y_window(pid: u32, title: &str) -> Option<Node> {
    let all: Vec<A11yWindow> = a11y_windows().into_iter().filter(|w| w.pid == pid).collect();
    all.iter().find(|w| w.title == title).or_else(|| all.iter().find(|w| w.active)).or(all.first()).map(|w| w.node.clone())
}

/// A Wayland window's number: made from its place on the bus, never 0.
fn wid_of(n: &Node) -> Wid {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    n.0.hash(&mut h);
    n.1.as_str().hash(&mut h);
    (h.finish() as isize & isize::MAX) | 1
}

/// On Wayland: each window seen in front so far, by number (its program and title).
static SEEN: Mutex<Option<HashMap<Wid, (u32, String)>>> = Mutex::new(None);

fn wayland_info(w: Wid) -> Option<(u32, String)> {
    SEEN.lock().ok()?.as_ref()?.get(&w).cloned()
}

// ───────────────────────────── The window in front ─────────────────────────────

/// The recording thread needs nothing set up on Linux.
pub fn dpi_aware() {}

/// Why the screen can't be recorded: a Wayland session.
pub fn screen_why_not() -> Option<String> {
    wayland().then(|| {
        "only conversations are recorded on Wayland: it lets no program see where other windows are or what's typed (an X11 session records the screen too)".to_string()
    })
}

/// Nothing to allow on Linux. On Wayland Pano says once that only conversations are recorded.
pub fn ask_permissions() -> Option<String> {
    wayland().then(|| {
        "On this desktop I can record our conversations for training, but not the screen or keyboard: Wayland doesn't let programs see them. Signing in with an X11 session records both.".to_string()
    })
}

pub fn front() -> Wid {
    if let Some(x) = x11() {
        return x.words(x.root, x.active).first().copied().unwrap_or(0) as Wid;
    }
    let Some(w) = a11y_windows().into_iter().find(|w| w.active) else { return 0 };
    let id = wid_of(&w.node);
    if let Ok(mut g) = SEEN.lock() {
        let map = g.get_or_insert_with(HashMap::new);
        if map.len() > 500 {
            map.clear();
        }
        map.insert(id, (w.pid, w.title));
    }
    id
}

pub fn pid(w: Wid) -> u32 {
    if w == 0 {
        return 0;
    }
    match x11() {
        Some(x) => x.words(w as Window, x.pid).first().copied().unwrap_or(0),
        None => wayland_info(w).map(|i| i.0).unwrap_or(0),
    }
}

pub fn title(w: Wid) -> String {
    if w == 0 {
        return String::new();
    }
    match x11() {
        Some(x) => x.text(w as Window, x.name, x.utf8).or_else(|| x.text(w as Window, AtomEnum::WM_NAME.into(), AtomEnum::ANY.into())).unwrap_or_default(),
        None => wayland_info(w).map(|i| i.1).unwrap_or_default(),
    }
}

pub fn exe_path(w: Wid) -> Option<PathBuf> {
    let pid = pid(w);
    (pid != 0).then(|| std::fs::read_link(format!("/proc/{pid}/exe")).ok()).flatten()
}

/// What to call the program: the program's own name ("libreoffice", "gimp"), or for programs
/// that only host something else (browsers, Java, Python, Wine) the window's title, as on Windows.
pub fn app_name(exe: Option<&Path>, title: &str) -> String {
    let stem = super::stem(exe);
    if !stem.is_empty() && !crate::recorder::is_host(&stem) {
        return exe.and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().into_owned()).unwrap_or(stem);
    }
    crate::recorder::clean_title(title)
}

/// The inside of the window, on the screen (X11 only).
pub fn client_rect(w: Wid) -> Option<Rect> {
    let x = x11()?;
    let g = x.conn.get_geometry(w as Window).ok()?.reply().ok()?;
    let t = x.conn.translate_coordinates(w as Window, x.root, 0, 0).ok()?.reply().ok()?;
    (g.width >= 64 && g.height >= 64).then_some((t.dst_x as i32, t.dst_y as i32, g.width as u32, g.height as u32))
}

pub fn visible() -> Vec<Wid> {
    let Some(x) = x11() else { return vec![] };
    x.words(x.root, x.stacking)
        .into_iter()
        .rev()
        .filter(|w| !x.words(*w, x.state).contains(&x.hidden))
        .map(|w| w as Wid)
        .filter(|w| !title(*w).trim().is_empty())
        .collect()
}

pub fn cursor_in(rect: Rect) -> Option<[f64; 2]> {
    let x = x11()?;
    let p = x.conn.query_pointer(x.root).ok()?.reply().ok()?;
    let (fx, fy) = ((p.root_x as f64 - rect.0 as f64) / rect.2 as f64, (p.root_y as f64 - rect.1 as f64) / rect.3 as f64);
    ((0.0..=1.0).contains(&fx) && (0.0..=1.0).contains(&fy)).then(|| [(fx * 1000.0).round() / 1000.0, (fy * 1000.0).round() / 1000.0])
}

/// Ctrl+Alt+P, from the keys the raw input saw held.
pub fn pause_keys(inputs: &crate::recorder::Inputs) -> bool {
    inputs.pause_keys()
}

// ───────────────────────────── Keys and mouse ─────────────────────────────

/// The keyboard and mouse from the X server's raw input (XInput 2.1 and later), on their own
/// connection and thread, for as long as this is held. On Wayland nothing can be seen, so this
/// holds nothing (and the pause keys work through Pano only).
pub struct Input {
    stop: std::sync::Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Input {
    pub fn start() -> anyhow::Result<Input> {
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        if wayland() {
            return Ok(Input { stop, handle: None });
        }
        use x11rb::protocol::xinput::{self, ConnectionExt as _};
        let (conn, screen) = x11rb::connect(None)?;
        let root = conn.setup().roots.get(screen).ok_or_else(|| anyhow::anyhow!("no X screen"))?.root;
        let v = conn.xinput_xi_query_version(2, 2)?.reply()?;
        if (v.major_version, v.minor_version) < (2, 1) {
            anyhow::bail!("the X server has no raw input (XInput 2.1)");
        }
        // Input other programs send arrives from the XTEST devices.
        let xtest: Vec<u16> = conn
            .xinput_xi_query_device(0u16)?
            .reply()?
            .infos
            .iter()
            .filter(|d| String::from_utf8_lossy(&d.name).contains("XTEST"))
            .map(|d| d.deviceid)
            .collect();
        let mask = xinput::XIEventMask::RAW_KEY_PRESS
            | xinput::XIEventMask::RAW_KEY_RELEASE
            | xinput::XIEventMask::RAW_BUTTON_PRESS
            | xinput::XIEventMask::RAW_BUTTON_RELEASE
            | xinput::XIEventMask::RAW_MOTION;
        // XIAllMasterDevices: the real keyboards and mice, each event once.
        conn.xinput_xi_select_events(root, &[xinput::EventMask { deviceid: 1, mask: vec![mask] }])?;
        conn.flush()?;
        if let Ok(mut i) = crate::recorder::INPUTS.lock() {
            *i = Some(Default::default());
        }
        let quit = stop.clone();
        let handle = std::thread::Builder::new().name("tester-input".into()).spawn(move || {
            while !quit.load(Ordering::Relaxed) {
                let event = match conn.poll_for_event() {
                    Ok(Some(e)) => e,
                    Ok(None) => {
                        std::thread::sleep(Duration::from_millis(2));
                        continue;
                    }
                    Err(_) => return,
                };
                on_event(&event, &xtest);
            }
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

fn on_event(event: &x11rb::protocol::Event, xtest: &[u16]) {
    use x11rb::protocol::Event;
    // X11 events carry no stamp: what Panoram sent is told apart by its timing (actor.rs).
    let who = |source: u16| crate::actor::classify(0, xtest.contains(&source));
    let Ok(mut g) = crate::recorder::INPUTS.lock() else { return };
    let Some(inp) = g.as_mut() else { return };
    match event {
        Event::XinputRawKeyPress(e) | Event::XinputRawKeyRelease(e) => {
            let down = matches!(event, Event::XinputRawKeyPress(_));
            if let Some(vk) = vk_of(e.detail.saturating_sub(8)) {
                inp.key(vk, down, who(e.sourceid));
            }
        }
        Event::XinputRawButtonPress(e) | Event::XinputRawButtonRelease(e) => {
            let down = matches!(event, Event::XinputRawButtonPress(_));
            let who = who(e.sourceid);
            match e.detail {
                1 => inp.button(0, down, who),
                3 => inp.button(1, down, who),
                2 => inp.button(2, down, who),
                8 => inp.button(3, down, who),
                9 => inp.button(4, down, who),
                // The wheel: one press a notch.
                4 if down => inp.scrolled(120, who),
                5 if down => inp.scrolled(-120, who),
                _ => {}
            }
        }
        Event::XinputRawMotion(e) => {
            // The values given, in the order of the axes they're for: 0 across, 1 down.
            let mut values = e.axisvalues_raw.iter();
            let (mut dx, mut dy) = (0f64, 0f64);
            let axes = (e.valuator_mask.len() as u32 * 32).min(64);
            for axis in 0..axes {
                if e.valuator_mask[(axis / 32) as usize] & (1 << (axis % 32)) == 0 {
                    continue;
                }
                let Some(v) = values.next() else { break };
                let v = v.integral as f64 + v.frac as f64 / 4_294_967_296.0;
                match axis {
                    0 => dx = v,
                    1 => dy = v,
                    _ => {}
                }
            }
            if dx != 0.0 || dy != 0.0 {
                inp.moved(dx.round() as i64, dy.round() as i64, who(e.sourceid));
            }
        }
        _ => {}
    }
}

/// A Linux key code (evdev: where the key is) as Windows' virtual-key code.
fn vk_of(code: u32) -> Option<u16> {
    const ROWS: [(u32, &[u8]); 4] = [(2, b"1234567890"), (16, b"QWERTYUIOP"), (30, b"ASDFGHJKL"), (44, b"ZXCVBNM")];
    for (start, keys) in ROWS {
        if (start..start + keys.len() as u32).contains(&code) {
            return Some(keys[(code - start) as usize] as u16);
        }
    }
    Some(match code {
        1 => 0x1B,
        12 => 0xBD,
        13 => 0xBB,
        14 => 0x08,
        15 => 0x09,
        26 => 0xDB,
        27 => 0xDD,
        28 | 96 => 0x0D,
        29 | 97 => 0x11,
        39 => 0xBA,
        40 => 0xDE,
        41 => 0xC0,
        42 | 54 => 0x10,
        43 => 0xDC,
        51 => 0xBC,
        52 => 0xBE,
        53 => 0xBF,
        55 => 0x6A,
        56 | 100 => 0x12,
        57 => 0x20,
        58 => 0x14,
        59..=68 => 0x70 + (code - 59) as u16,
        69 => 0x90,
        70 => 0x91,
        71 => 0x67,
        72 => 0x68,
        73 => 0x69,
        74 => 0x6D,
        75 => 0x64,
        76 => 0x65,
        77 => 0x66,
        78 => 0x6B,
        79 => 0x61,
        80 => 0x62,
        81 => 0x63,
        82 => 0x60,
        83 => 0x6E,
        86 => 0xE2,
        87 => 0x7A,
        88 => 0x7B,
        98 => 0x6F,
        99 => 0x2C,
        102 => 0x24,
        103 => 0x26,
        104 => 0x21,
        105 => 0x25,
        106 => 0x27,
        107 => 0x23,
        108 => 0x28,
        109 => 0x22,
        110 => 0x2D,
        111 => 0x2E,
        119 => 0x13,
        125 => 0x5B,
        126 => 0x5C,
        127 => 0x5D,
        _ => return None,
    })
}

// ───────────────────────────── Password fields and private windows ─────────────────────────────

/// The field with the keyboard: which program has it, and whether it's a password field.
fn focused_password() -> Option<(u32, bool)> {
    let w = a11y_windows().into_iter().find(|w| w.active)?;
    // Collection.GetMatches: the first control in the window with the Focused state.
    let rule = (
        vec![(STATE_FOCUSED & 0xffff_ffff) as i32, (STATE_FOCUSED >> 32) as i32],
        1i32,
        HashMap::<String, String>::new(),
        0i32,
        Vec::<i32>::new(),
        0i32,
        Vec::<String>::new(),
        0i32,
        false,
    );
    let found: Vec<Node> = call(&w.node, "org.a11y.atspi.Collection", "GetMatches", &(rule, 1u32, 1i32, true)).unwrap_or_default();
    let pw = found.first().is_some_and(|n| role(n) == ROLE_PASSWORD_TEXT);
    Some((w.pid, pw))
}

static LAST_FIELD: Mutex<Option<(u32, bool, Instant)>> = Mutex::new(None);
static POLLING: AtomicBool = AtomicBool::new(false);

/// Password fields and private windows, through the accessibility bus.
pub struct Guard;

impl Guard {
    pub fn new() -> Guard {
        Guard
    }

    /// Starts the check of the field with the keyboard, ten times a second on its own thread.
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

    /// The last check's answer for this window's program, if fresh; None until there is one, or
    /// for a program not on the accessibility bus (the recorder treats that as a password field).
    pub fn password(&mut self, _w: Wid, pid: u32) -> Option<bool> {
        let g = LAST_FIELD.lock().ok()?;
        let (p, pw, at) = (*g)?;
        (p == pid && at.elapsed() < Duration::from_millis(500)).then_some(pw)
    }

    /// Chromium browsers name a private window in their toolbar, not the title.
    pub fn private(&mut self, w: Wid, pid: u32, stem: &str) -> bool {
        let word = match stem {
            "chrome" | "chromium" | "vivaldi" => "Incognito",
            "brave" | "opera" => "Private",
            _ => return false,
        };
        // Not on the bus: treated as private, so it isn't recorded.
        let Some(win) = a11y_window(pid, &title(w)) else { return true };
        let mut queue = std::collections::VecDeque::from([(win, 0u32)]);
        let mut seen = 0;
        while let Some((n, depth)) = queue.pop_front() {
            seen += 1;
            if seen > 400 {
                break;
            }
            if [prop(&n, "Name"), prop(&n, "Description")].iter().any(|t| t.contains(word)) {
                return true;
            }
            if depth < 8 {
                queue.extend(children(&n).into_iter().take(100).map(|k| (k, depth + 1)));
            }
        }
        false
    }
}

/// What censor.rs calls an AT-SPI role (its numbers are AT-SPI's own).
fn kind_of(role: u32) -> super::super::censor::Kind {
    use super::super::censor::Kind;
    match role {
        43 | 62 | 10 | 57 => Kind::Button,        // push and toggle buttons, column headers
        88 => Kind::Link,                         // link
        35 | 8 | 45 => Kind::MenuItem,            // menu items, check and radio menu items
        37 => Kind::Tab,                          // page tab
        7 | 44 => Kind::Check,                    // check box, radio button
        29 | 116 | 83 | 73 | 81 | 64 => Kind::Text, // label, static, heading, paragraph, caption, tool tip
        79 | 61 | 40 | 11 | 52 | 76 => Kind::Edit, // entry, text, password, combo box, spin button, autocomplete
        82 | 95 | 92 | 93 | 94 | 96 => Kind::Document, // document frame, web, spreadsheet, presentation, text, email
        27 | 26 => Kind::Image,                   // image, icon
        32 | 91 | 56 | 90 => Kind::Item,          // list item, tree item, table cell, table row
        42 | 48 | 51 | 50 => Kind::Other,         // progress bar, scroll bar, slider, separator
        _ => Kind::Container,
    }
}

/// Every element of the window with its text and place, for censoring (censor.rs), as shares of
/// the window. A browser window without a readable page is an error: its page is never recorded
/// unread.
pub(in crate::tester) fn read(want: &super::super::censor::live::Want) -> Result<Vec<super::super::censor::Element>, String> {
    use super::super::censor::{Element, Kind};
    let win = a11y_window(want.pid, &want.title).ok_or("the window isn't on the accessibility bus")?;
    let (x, y, cw, ch) = (want.rect.0 as f64, want.rect.1 as f64, want.rect.2.max(1) as f64, want.rect.3.max(1) as f64);
    let started = Instant::now();
    let mut out = vec![];
    let mut page = false;
    let mut queue = std::collections::VecDeque::from([win]);
    let mut seen = 0;
    while let Some(n) = queue.pop_front() {
        seen += 1;
        // Each control is a few messages over the bus: as far as two seconds go.
        if seen > 2000 || started.elapsed() > Duration::from_secs(2) {
            break;
        }
        let r = role(&n);
        let st = states(&n);
        let kind = kind_of(r);
        let password = r == ROLE_PASSWORD_TEXT;
        page |= kind == Kind::Document;
        // Something not drawn is never kept visible, but its text is still checked.
        let kind = if st & STATE_SHOWING == 0 && kind != Kind::Document { Kind::Container } else { kind };
        let label = prop(&n, "Name");
        let value = if password {
            String::new()
        } else if kind == Kind::Edit || (kind == Kind::Text && label.trim().is_empty()) {
            call::<_, String>(&n, "org.a11y.atspi.Text", "GetText", &(0i32, 2000i32)).unwrap_or_default()
        } else if kind == Kind::Document {
            call::<_, String>(&n, "org.a11y.atspi.Document", "GetAttributeValue", &("DocURL",)).unwrap_or_default()
        } else {
            String::new()
        };
        // A label's text is its name, as on Windows.
        let (name, value) = if kind == Kind::Text && label.trim().is_empty() { (value, String::new()) } else { (label, value) };
        if let Some((ex, ey, ew, eh)) = extents(&n).filter(|e| e.2 > 0 && e.3 > 0) {
            let rect = [
                ((ex as f64 - x) / cw).clamp(0.0, 1.0) as f32,
                ((ey as f64 - y) / ch).clamp(0.0, 1.0) as f32,
                ((ex as f64 + ew as f64 - x) / cw).clamp(0.0, 1.0) as f32,
                ((ey as f64 + eh as f64 - y) / ch).clamp(0.0, 1.0) as f32,
            ];
            if rect[2] > rect[0] && rect[3] > rect[1] {
                out.push(Element { kind, name, value, rect, password, focused: st & STATE_FOCUSED != 0 });
            }
        }
        queue.extend(children(&n).into_iter().take(500));
    }
    if want.browser && !page {
        return Err("the browser's page isn't on the accessibility bus".into());
    }
    Ok(out)
}
