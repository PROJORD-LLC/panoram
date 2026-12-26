//! Ad Skipper (owner, Dec 23, 2026): one of Projord's own connectors (connectors/mod.rs
//! [`MADE`](crate::connectors::MADE)). While it's connected, Pano presses a video's own Skip
//! button on an ad as soon as the button shows, the way the person would, and keeps doing it until
//! it's disconnected. It never blocks, hides, mutes or speeds through an ad: an ad with no Skip
//! button plays as usual. Nothing is recorded, nothing is sent anywhere, and no screenshot is
//! taken: it reads the names of buttons through the system's accessibility interface, on this
//! computer.
//!
//! It presses only a button that says it skips an ad ("Skip ad", "Skip ads", or the same in
//! another language), or a button that says "Skip" which the page itself marks as an ad's skip
//! button (YouTube's `ytp-skip-ad-button`). "Skip intro" or "Skip navigation" are never pressed.
//! It presses through the accessibility interface's own action, so the pointer and the keyboard
//! focus stay where the person left them, and never while Pano is doing a task in that window.
//!
//! | | When it looks | How it presses |
//! |---|---|---|
//! | Windows | while an app plays (Windows' media controls say so), when UI Automation says part of that app's window appeared | Invoke |
//! | Linux | while an app plays (MPRIS, followed through `playerctl --follow`), when AT-SPI says part of that app appeared | the button's own action |
//! | macOS | once a second while the speakers are in use (Core Audio says when they start and stop) and a browser is in front | AXPress |
//!
//! macOS gets the once-a-second look while sound plays because it has no notice that says what a
//! browser is playing, and browsers don't reliably tell the accessibility interface when part of
//! a page appears. A Skip button stays up until the ad ends, so a look each second presses it
//! within a second of showing. While nothing plays it doesn't look at all.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Mutex, OnceLock};

/// Its id among the connectors.
pub const ID: &str = "ad_skipper";
/// Said when it's connected, and when it's disconnected.
pub const ON_LINE: &str = "Okay, Ad Skipper is on: I'll press Skip on ads as soon as it shows up.";
pub const OFF_LINE: &str = "Okay, Ad Skipper is off.";

static ON: AtomicBool = AtomicBool::new(false);
static WAKE: Mutex<Option<Sender<()>>> = Mutex::new(None);

/// Turns skipping on or off. The watcher starts the first time it's turned on, so it costs
/// nothing for anyone who never connects it.
pub fn set_enabled(on: bool) {
    ON.store(on, Ordering::SeqCst);
    if on {
        start();
    }
    recheck();
}

pub fn on() -> bool {
    ON.load(Ordering::SeqCst)
}

/// Look again now: a task ended, or what's playing changed.
pub fn recheck() {
    if let Some(tx) = WAKE.lock().ok().and_then(|w| w.clone()) {
        let _ = tx.send(());
    }
}

fn start() {
    let Ok(mut w) = WAKE.lock() else { return };
    if w.is_some() {
        return;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    *w = Some(tx.clone());
    drop(w);
    // What's playing changing wakes it (media.rs).
    if let Some(changes) = crate::media::changes() {
        let tx = tx.clone();
        let _ = std::thread::Builder::new().name("skip-ads-media".into()).spawn(move || {
            for _ in changes.iter() {
                if tx.send(()).is_err() {
                    return;
                }
            }
        });
    }
    let _ = std::thread::Builder::new().name("skip-ads".into()).spawn(move || sys::run(rx, tx));
}

/// Pano is doing a task in a window of one of these processes (or, where the window in front
/// can't be told, doing any task): its Skip button is left for now.
fn task_in(pids: &[u32]) -> bool {
    crate::screen_guard::acting() && crate::desktop::foreground().is_none_or(|(_, pid)| pids.contains(&pid))
}

/// The one line the log keeps for each press: the app, nothing about what played.
fn pressed(app: &str) {
    crate::logs::append("skip_ads", &format!("Pressed Skip on an ad in {}.", crate::media::app_name(app)));
}

// ───────────────────────────── Which buttons ─────────────────────────────

/// What a Skip button on an ad says, in the languages Pano speaks and German. Each means "skip
/// ad", so a button that says one of these can only be that.
const PHRASES: &[&str] = &[
    "skip ad", "skip ads", "skip the ad", "skip this ad", "skip advert", "skip adverts", "skip advertisement",
    "skip advertisements", "omitir anuncio", "omitir anuncios", "saltar anuncio", "saltar anuncios", "ignorer l'annonce",
    "ignorer les annonces", "passer l'annonce", "passer les annonces", "passer la publicité", "salta annuncio", "salta annunci",
    "salta l'annuncio", "pular anúncio", "pular anúncios", "ignorar anúncio", "ignorar anúncios", "saltar anúncio",
    "werbung überspringen", "anzeige überspringen", "広告をスキップ", "跳过广告", "跳過廣告", "略過廣告", "विज्ञापन छोड़ें",
];

/// "Skip" on its own in those languages: pressed only on a button the page marks as an ad's.
const BARE: &[&str] = &[
    "skip", "omitir", "saltar", "ignorer", "passer", "salta", "pular", "ignorar", "überspringen", "スキップ", "跳过", "跳過", "略過",
    "छोड़ें",
];

/// Lower case, with punctuation, arrows, symbols and icon-font characters taken out and spaces
/// made single: "Skip Ad ▸" reads "skip ad".
fn plain(text: &str) -> String {
    let mut out = String::new();
    for c in text.to_lowercase().replace('\u{2019}', "'").chars() {
        let gap = c.is_whitespace()
            || (c.is_ascii() && !c.is_ascii_alphanumeric() && c != '\'')
            || ('\u{2000}'..='\u{2BFF}').contains(&c)
            || ('\u{E000}'..='\u{F8FF}').contains(&c);
        if !gap {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with(' ') {
            out.push(' ');
        }
    }
    out.trim_end().to_string()
}

/// Whether the button's name is "Skip" on its own, in one of [`BARE`]'s languages.
#[cfg_attr(windows, allow(dead_code))] // macOS and Linux
fn bare(name: &str) -> bool {
    BARE.contains(&plain(name).as_str())
}

/// The page marks the button as an ad's skip button: its class or id says "skip-ad" or
/// "ad-skip" (YouTube's `ytp-skip-ad-button`, `ytp-ad-skip-button-modern`).
fn ad_mark(marks: &str) -> bool {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"(?:^|[^a-z])ad[-_]?skip|skip[-_]?ads?(?:[^a-z]|$)").expect("ad mark"))
        .is_match(&marks.to_lowercase())
}

/// Whether a button named `name`, with the page's class and id `marks`, skips an ad. A
/// countdown ("Skip in 5") isn't one yet.
pub fn is_skip_ad(name: &str, marks: &str) -> bool {
    let n = plain(name);
    if n.is_empty() || n.chars().any(|c| c.is_ascii_digit()) {
        return false;
    }
    PHRASES.iter().any(|p| plain(p) == n) || (BARE.contains(&n.as_str()) && ad_mark(marks))
}

// ───────────────────────────── By voice ─────────────────────────────

/// "Skip ads for me" (connect Ad Skipper: `Some(true)`), "stop skipping ads" (disconnect:
/// `Some(false)`). One ad ("skip this ad") is a task for the AI, not this.
pub fn asks(text: &str) -> Option<bool> {
    let lower = text.to_lowercase().replace('\u{2019}', "'");
    let words: Vec<&str> = lower.split(|c: char| !(c.is_alphanumeric() || c == '\'')).filter(|w| !w.is_empty()).collect();
    const ADS: &[&str] = &["ads", "adverts", "advertisements", "commercials"];
    const SKIP: &[&str] = &["skip", "skipping", "skipper", "skipped"];
    const OFF: &[&str] = &["stop", "don't", "dont", "not", "off", "disable", "quit", "anymore", "longer", "no"];
    const OK: &[&str] = &[
        "hey", "pano", "panno", "please", "can", "could", "would", "will", "you", "for", "me", "the", "all", "youtube", "video",
        "automatically", "always", "from", "now", "on", "turn", "switch", "enable", "keep", "start", "whenever", "they", "there",
        "are", "any", "ad", "do", "just", "i", "want", "to", "my", "more", "okay", "ok",
    ];
    let has_ads = words.iter().any(|w| ADS.contains(w)) || words.windows(2).any(|p| p[0] == "ad" && SKIP.contains(&p[1]));
    if !has_ads || !words.iter().any(|w| SKIP.contains(w)) {
        return None;
    }
    if !words.iter().all(|w| ADS.contains(w) || SKIP.contains(w) || OFF.contains(w) || OK.contains(w)) {
        return None;
    }
    Some(!words.iter().any(|w| OFF.contains(w)))
}

// ───────────────────────────── Windows: UI Automation ─────────────────────────────

#[cfg(windows)]
mod sys {
    use std::sync::mpsc::{Receiver, Sender};
    use std::sync::Mutex;
    use uiautomation::events::{CustomStructureChangedEventHandlerFn, UIStructureChangeEventHandler};
    use uiautomation::patterns::UIInvokePattern;
    use uiautomation::types::{ControlType, Handle, PropertyConditionFlags, StructureChangeType, TreeScope, UIProperty};
    use uiautomation::variants::Variant;
    use uiautomation::core::{UICacheRequest, UICondition};
    use uiautomation::{UIAutomation, UIElement};

    /// The app being watched and its processes, for the event handler.
    static WATCHED: Mutex<Option<(String, Vec<u32>)>> = Mutex::new(None);

    /// A search for candidate buttons, with what the check needs read in the same call.
    struct Finder {
        cond: UICondition,
        cache: UICacheRequest,
    }

    impl Finder {
        fn new(uia: &UIAutomation) -> Option<Finder> {
            // Buttons whose name holds a skip word, or whose class or id says "skip". The
            // matching is [`super::is_skip_ad`]'s; this only narrows what's read.
            let has = |p: UIProperty, v: &str| uia.create_property_condition(p, Variant::from(v), Some(PropertyConditionFlags::All)).ok();
            let mut any = has(UIProperty::ClassName, "skip")?;
            for c in std::iter::once(has(UIProperty::AutomationId, "skip")?).chain(super::BARE.iter().filter_map(|w| has(UIProperty::Name, w))) {
                any = uia.create_or_condition(any, c).ok()?;
            }
            let button = uia.create_property_condition(UIProperty::ControlType, Variant::from(ControlType::Button as i32), None).ok()?;
            let cond = uia.create_and_condition(button, any).ok()?;
            let cache = uia.create_cache_request().ok()?;
            for p in [UIProperty::Name, UIProperty::ClassName, UIProperty::AutomationId, UIProperty::IsEnabled, UIProperty::IsOffscreen] {
                cache.add_property(p).ok()?;
            }
            Some(Finder { cond, cache })
        }

        /// Presses the first skip-ad button in `e` or under it. Returns whether it did.
        fn press_in(&self, e: &UIElement) -> bool {
            if !crate::input_gate::allowed() {
                return false;
            }
            let Ok(found) = e.find_all_build_cache(TreeScope::Subtree, &self.cond, &self.cache) else { return false };
            for b in found {
                let name = b.get_cached_name().unwrap_or_default();
                let marks = format!("{} {}", b.get_cached_classname().unwrap_or_default(), b.get_cached_automation_id().unwrap_or_default());
                if !super::is_skip_ad(&name, &marks) || !b.is_cached_enabled().unwrap_or(false) || b.is_cached_offscreen().unwrap_or(false) {
                    continue;
                }
                if b.get_pattern::<UIInvokePattern>().and_then(|p| p.invoke()).is_ok() {
                    return true;
                }
            }
            false
        }
    }

    thread_local! {
        /// Each thread's own (UI Automation calls its handlers on its own threads).
        static HERE: Option<(UIAutomation, Finder)> = UIAutomation::new()
            .or_else(|_| UIAutomation::new_direct())
            .ok()
            .and_then(|u| Finder::new(&u).map(|f| (u, f)));
    }

    /// Looks in `e` and under it, and presses a skip-ad button there.
    fn look(e: &UIElement) {
        let Some((app, pids)) = WATCHED.lock().ok().and_then(|w| w.clone()) else { return };
        if !super::on() || super::task_in(&pids) {
            return;
        }
        if HERE.with(|h| h.as_ref().is_some_and(|(_, f)| f.press_in(e))) {
            super::pressed(&app);
        }
    }

    /// Part of the watched window changed: an ad's Skip button appearing is one such change.
    /// Only what was added is searched, so a busy page costs little.
    fn changed(e: &UIElement, kind: StructureChangeType, _: Option<&[i32]>) -> uiautomation::Result<()> {
        if !matches!(kind, StructureChangeType::ChildRemoved | StructureChangeType::ChildrenBulkRemoved) {
            look(e);
        }
        Ok(())
    }

    pub fn run(wake: Receiver<()>, _tx: Sender<()>) {
        let Ok(uia) = UIAutomation::new().or_else(|_| UIAutomation::new_direct()) else { return };
        let handler: UIStructureChangeEventHandler = (Box::new(changed) as Box<CustomStructureChangedEventHandlerFn>).into();
        let mut watching: Vec<(isize, UIElement)> = Vec::new();
        while wake.recv().is_ok() {
            while wake.try_recv().is_ok() {}
            let app = if super::on() { crate::media::playing_app() } else { None };
            let wins = app.as_deref().map(windows_of).unwrap_or_default();
            if wins.iter().map(|w| w.0).ne(watching.iter().map(|w| w.0)) {
                for (_, e) in watching.drain(..) {
                    let _ = uia.remove_structure_changed_event_handler(&e, &handler);
                }
                for &(h, _) in &wins {
                    let Ok(e) = uia.element_from_handle(Handle::from(h)) else { continue };
                    if uia.add_structure_changed_event_handler(&e, TreeScope::Subtree, None, &handler).is_ok() {
                        watching.push((h, e));
                    }
                }
            }
            if let Ok(mut w) = WATCHED.lock() {
                *w = app.filter(|_| !watching.is_empty()).map(|a| (a, wins.iter().map(|w| w.1).collect()));
            }
            // The button may already be up: just connected, a task just ended, an ad just began.
            for (_, e) in &watching {
                look(e);
            }
        }
    }

    /// The app's visible top-level windows and their processes.
    fn windows_of(app: &str) -> Vec<(isize, u32)> {
        use windows_sys::Win32::Foundation::{HWND, LPARAM};
        use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindow, GetWindowThreadProcessId, IsWindowVisible, GW_OWNER};
        let stem = crate::media::app_stem(app);
        if stem.is_empty() {
            return vec![];
        }
        unsafe extern "system" fn each(h: HWND, l: LPARAM) -> i32 {
            let all = &mut *(l as *mut Vec<(isize, u32)>);
            if IsWindowVisible(h) != 0 && GetWindow(h, GW_OWNER).is_null() {
                let mut pid = 0u32;
                GetWindowThreadProcessId(h, &mut pid);
                all.push((h as isize, pid));
            }
            1
        }
        let mut all: Vec<(isize, u32)> = Vec::new();
        unsafe { EnumWindows(Some(each), &mut all as *mut Vec<(isize, u32)> as LPARAM) };
        let me = std::process::id();
        let mut names: Vec<(u32, bool)> = Vec::new();
        all.retain(|&(_, pid)| {
            if pid == me {
                return false;
            }
            if let Some(&(_, m)) = names.iter().find(|(p, _)| *p == pid) {
                return m;
            }
            let m = crate::media::process_name(pid).to_lowercase().contains(&stem);
            names.push((pid, m));
            m
        });
        all
    }

    /// For the real test: watches one window as if its app were playing.
    #[cfg(test)]
    pub fn watch_for_test(hwnd: isize, pid: u32) -> Option<(UIAutomation, UIElement, UIStructureChangeEventHandler)> {
        let uia = UIAutomation::new().or_else(|_| UIAutomation::new_direct()).ok()?;
        let handler: UIStructureChangeEventHandler = (Box::new(changed) as Box<CustomStructureChangedEventHandlerFn>).into();
        let e = uia.element_from_handle(Handle::from(hwnd)).ok()?;
        uia.add_structure_changed_event_handler(&e, TreeScope::Subtree, None, &handler).ok()?;
        *WATCHED.lock().ok()? = Some(("msedge".into(), vec![pid]));
        look(&e);
        Some((uia, e, handler))
    }
}

// ───────────────────────────── Linux: AT-SPI ─────────────────────────────

#[cfg(all(unix, not(target_os = "macos")))]
mod sys {
    use std::collections::{HashMap, HashSet};
    use std::process::Command;
    use std::sync::mpsc::{Receiver, Sender};
    use std::sync::Mutex;
    use zbus::blocking::Connection;
    use zbus::zvariant::{OwnedObjectPath, OwnedValue};

    type Node = (String, OwnedObjectPath);
    const ROOT: &str = "/org/a11y/atspi/accessible/root";
    const EVENT: &str = "object:children-changed";

    /// The player's name (for the log) and its programs on the accessibility bus.
    static TARGET: Mutex<Option<(String, HashSet<String>)>> = Mutex::new(None);

    fn call<B, R>(bus: &Connection, n: &Node, iface: &str, method: &str, body: &B) -> Option<R>
    where
        B: serde::Serialize + zbus::zvariant::Type,
        R: serde::de::DeserializeOwned + zbus::zvariant::Type,
    {
        let reply = bus.call_method(Some(n.0.as_str()), n.1.as_str(), Some(iface), method, body).ok()?;
        reply.body().deserialize::<R>().ok()
    }

    fn name(bus: &Connection, n: &Node) -> String {
        call::<_, OwnedValue>(bus, n, "org.freedesktop.DBus.Properties", "Get", &("org.a11y.atspi.Accessible", "Name"))
            .and_then(|v| String::try_from(v).ok())
            .unwrap_or_default()
    }

    /// The page's class and id for a control (browsers put them in its attributes).
    fn marks(bus: &Connection, n: &Node) -> String {
        let a: HashMap<String, String> = call(bus, n, "org.a11y.atspi.Accessible", "GetAttributes", &()).unwrap_or_default();
        format!("{} {}", a.get("class").map_or("", |s| s), a.get("id").map_or("", |s| s))
    }

    /// Presses the first skip-ad button in `n` or under it, found by the program itself
    /// (Collection.GetMatches: showing, enabled push buttons). Returns whether it did.
    fn press_in(bus: &Connection, n: &Node) -> bool {
        if !crate::input_gate::allowed() {
            return false;
        }
        // AT-SPI states: Sensitive 24, Showing 25. Role: push button 43.
        let states = vec![(1i32 << 24) | (1i32 << 25), 0i32];
        let roles = vec![0i32, 1i32 << (43 - 32)];
        let rule = (states, 1i32, HashMap::<String, String>::new(), 0i32, roles, 2i32, Vec::<String>::new(), 0i32, false);
        let found: Vec<Node> = call(bus, n, "org.a11y.atspi.Collection", "GetMatches", &(rule, 1u32, 0i32, true)).unwrap_or_default();
        for b in found.iter().take(500) {
            let label = name(bus, b);
            let skips = super::is_skip_ad(&label, "") || (super::bare(&label) && super::is_skip_ad(&label, &marks(bus, b)));
            if skips && call::<_, bool>(bus, b, "org.a11y.atspi.Action", "DoAction", &(0i32,)) == Some(true) {
                return true;
            }
        }
        false
    }

    /// The players playing now, by playerctl's names ("chromium", "firefox").
    fn playing() -> Vec<String> {
        if !crate::other_apps::reachable() {
            return vec![];
        }
        let Ok(out) = Command::new("playerctl").args(["--all-players", "--format", "{{playerName}}\t{{status}}", "status"]).output() else {
            return vec![];
        };
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| l.split_once('\t'))
            .filter(|(_, s)| s.trim() == "Playing")
            .map(|(p, _)| p.trim().to_lowercase())
            .collect()
    }

    /// Listens for parts of programs appearing, and searches what appeared in a playing one.
    fn listen(bus: &'static Connection) {
        let _ = std::thread::Builder::new().name("skip-ads-events".into()).spawn(move || {
            let rule = zbus::MatchRule::builder()
                .msg_type(zbus::message::Type::Signal)
                .interface("org.a11y.atspi.Event.Object")
                .and_then(|r| r.member("ChildrenChanged"))
                .map(|r| r.build());
            let Ok(rule) = rule else { return };
            let Ok(messages) = zbus::blocking::MessageIterator::for_match_rule(rule, bus, Some(256)) else { return };
            for m in messages {
                let Ok(m) = m else { continue };
                let h = m.header();
                let (Some(sender), Some(path)) = (h.sender(), h.path()) else { continue };
                let Some((player, programs)) = TARGET.lock().ok().and_then(|t| t.clone()) else { continue };
                if !programs.contains(sender.as_str()) || !super::on() || super::task_in(&[]) {
                    continue;
                }
                let body = m.body();
                let kind = body
                    .deserialize::<(String, i32, i32, OwnedValue, HashMap<String, OwnedValue>)>()
                    .map(|b| b.0)
                    .or_else(|_| body.deserialize::<(String, i32, i32, OwnedValue)>().map(|b| b.0))
                    .unwrap_or_default();
                if !kind.starts_with("add") {
                    continue;
                }
                let Ok(path) = OwnedObjectPath::try_from(path.as_str()) else { continue };
                if press_in(bus, &(sender.to_string(), path)) {
                    super::pressed(&player);
                }
            }
        });
    }

    /// The programs on the accessibility bus whose name holds the player's ("Google Chrome" for
    /// "chrome").
    fn programs_of(bus: &Connection, player: &str) -> HashSet<String> {
        let stem: String = player.split('.').next().unwrap_or(player).chars().filter(|c| c.is_alphanumeric()).collect();
        if stem.is_empty() {
            return HashSet::new();
        }
        let root: Node = ("org.a11y.atspi.Registry".into(), OwnedObjectPath::try_from(ROOT).expect("root path"));
        let apps: Vec<Node> = call(bus, &root, "org.a11y.atspi.Accessible", "GetChildren", &()).unwrap_or_default();
        apps.into_iter()
            .filter(|a| name(bus, a).to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect::<String>().contains(&stem))
            .map(|a| a.0)
            .collect()
    }

    fn register(bus: &Connection, on: bool) {
        let method = if on { "RegisterEvent" } else { "DeregisterEvent" };
        let _ = bus.call_method(Some("org.a11y.atspi.Registry"), "/org/a11y/atspi/registry", Some("org.a11y.atspi.Registry"), method, &(EVENT,));
    }

    /// Players starting, pausing or stopping wake it through media.rs's notice (start).
    pub fn run(wake: Receiver<()>, _tx: Sender<()>) {
        let Some(bus) = crate::screen_guard::read::atspi_bus() else { return };
        let (mut registered, mut listening) = (false, false);
        while wake.recv().is_ok() {
            while wake.try_recv().is_ok() {}
            let players = if super::on() { playing() } else { vec![] };
            let target = players.first().map(|p| (p.clone(), players.iter().flat_map(|p| programs_of(bus, p)).collect::<HashSet<_>>()));
            let target = target.filter(|(_, programs)| !programs.is_empty());
            // Programs send these notices only while someone has asked for them.
            if target.is_some() != registered {
                register(bus, target.is_some());
                registered = target.is_some();
            }
            if registered && !listening {
                listen(bus);
                listening = true;
            }
            if let Ok(mut t) = TARGET.lock() {
                *t = target.clone();
            }
            // The button may already be up: just connected, a task just ended, an ad just began.
            if let Some((player, programs)) = target {
                if super::task_in(&[]) {
                    continue;
                }
                for p in programs {
                    let root: Node = (p, OwnedObjectPath::try_from(ROOT).expect("root path"));
                    if press_in(bus, &root) {
                        super::pressed(&player);
                        break;
                    }
                }
            }
        }
    }
}

// ───────────────────────────── macOS: the accessibility interface ─────────────────────────────

#[cfg(target_os = "macos")]
mod sys {
    use crate::screen_guard::read::mac::{attr, cfstr, string, system, text, Cf};
    use std::ffi::c_void;
    use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
    use std::time::Duration;

    type CFTypeRef = *const c_void;

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXUIElementCopyParameterizedAttributeValue(element: CFTypeRef, attribute: CFTypeRef, parameter: CFTypeRef, value: *mut CFTypeRef) -> i32;
        fn AXUIElementPerformAction(element: CFTypeRef, action: CFTypeRef) -> i32;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        static kCFTypeDictionaryKeyCallBacks: u8;
        static kCFTypeDictionaryValueCallBacks: u8;
        static kCFBooleanTrue: CFTypeRef;
        static kCFBooleanFalse: CFTypeRef;
        fn CFDictionaryCreate(alloc: *const c_void, keys: *const CFTypeRef, values: *const CFTypeRef, count: isize, key_callbacks: *const c_void, value_callbacks: *const c_void) -> CFTypeRef;
        fn CFNumberCreate(alloc: *const c_void, kind: isize, value: *const c_void) -> CFTypeRef;
        fn CFArrayGetCount(array: CFTypeRef) -> isize;
        fn CFArrayGetValueAtIndex(array: CFTypeRef, index: isize) -> CFTypeRef;
        fn CFArrayGetTypeID() -> usize;
        fn CFGetTypeID(v: CFTypeRef) -> usize;
        fn CFRetain(v: CFTypeRef) -> CFTypeRef;
        fn CFEqual(a: CFTypeRef, b: CFTypeRef) -> u8;
    }
    #[repr(C)]
    struct Address {
        selector: u32,
        scope: u32,
        element: u32,
    }
    type Listener = unsafe extern "C" fn(object: u32, count: u32, addresses: *const Address, data: *mut c_void) -> i32;
    #[link(name = "CoreAudio", kind = "framework")]
    extern "C" {
        fn AudioObjectGetPropertyData(id: u32, address: *const Address, qualifier_size: u32, qualifier: *const c_void, size: *mut u32, data: *mut c_void) -> i32;
        fn AudioObjectAddPropertyListener(id: u32, address: *const Address, listener: Listener, data: *mut c_void) -> i32;
        fn AudioObjectRemovePropertyListener(id: u32, address: *const Address, listener: Listener, data: *mut c_void) -> i32;
    }

    /// See the module's notes for why once a second.
    const EVERY: Duration = Duration::from_secs(1);
    /// Browsers, by the name macOS gives the app.
    const BROWSERS: &[&str] = &["Safari", "Google Chrome", "Chromium", "Firefox", "Microsoft Edge", "Brave Browser", "Arc", "Opera", "Vivaldi", "Orion"];
    /// CFNumber's 32-bit integer.
    const SINT32: isize = 3;

    const fn code(s: &[u8; 4]) -> u32 {
        u32::from_be_bytes(*s)
    }

    /// The default speakers (kAudioHardwarePropertyDefaultOutputDevice on the system object, 1);
    /// 0 when there are none.
    fn speakers() -> u32 {
        let mut device = 0u32;
        let mut size = 4u32;
        let addr = Address { selector: code(b"dOut"), scope: code(b"glob"), element: 0 };
        if unsafe { AudioObjectGetPropertyData(1, &addr, 0, std::ptr::null(), &mut size, &mut device as *mut u32 as *mut c_void) } != 0 {
            return 0;
        }
        device
    }

    /// kAudioDevicePropertyDeviceIsRunningSomewhere: some app is using the device.
    const IN_USE: Address = Address { selector: code(b"gone"), scope: code(b"glob"), element: 0 };

    /// Whether any app is using the speakers (the default output device is running).
    fn sound_playing() -> bool {
        let device = speakers();
        if device == 0 {
            return false;
        }
        let mut running = 0u32;
        let mut size = 4u32;
        unsafe { AudioObjectGetPropertyData(device, &IN_USE, 0, std::ptr::null(), &mut size, &mut running as *mut u32 as *mut c_void) == 0 && running != 0 }
    }

    /// Core Audio's notice: the default speakers changed, or started or stopped being used.
    unsafe extern "C" fn speakers_changed(_object: u32, _count: u32, _addresses: *const Address, _data: *mut c_void) -> i32 {
        super::recheck();
        0
    }

    /// Keeps Core Audio's notices coming: on the system object for a change of default speakers,
    /// and on the default speakers for being used, moved when the default changes. Whether both
    /// are in place.
    fn follow_speakers(system: &mut bool, on: &mut Option<u32>) -> bool {
        if !*system {
            let addr = Address { selector: code(b"dOut"), scope: code(b"glob"), element: 0 };
            *system = unsafe { AudioObjectAddPropertyListener(1, &addr, speakers_changed, std::ptr::null_mut()) } == 0;
        }
        let now = speakers();
        if *on != Some(now) {
            if let Some(old) = on.take() {
                unsafe { AudioObjectRemovePropertyListener(old, &IN_USE, speakers_changed, std::ptr::null_mut()) };
            }
            if now != 0 && unsafe { AudioObjectAddPropertyListener(now, &IN_USE, speakers_changed, std::ptr::null_mut()) } == 0 {
                *on = Some(now);
            }
        }
        *system && on.is_some()
    }

    fn retained(v: CFTypeRef) -> Cf {
        Cf(unsafe { CFRetain(v) })
    }

    /// A CFArray's items, each retained.
    fn items(a: &Cf) -> Vec<Cf> {
        unsafe {
            if CFGetTypeID(a.0) != CFArrayGetTypeID() {
                return vec![];
            }
            (0..CFArrayGetCount(a.0)).map(|i| CFArrayGetValueAtIndex(a.0, i)).filter(|v| !v.is_null()).map(retained).collect()
        }
    }

    /// The page in the window (its AXWebArea), kept between looks while the window and page
    /// stay the same.
    fn web_area(win: &Cf, kept: &mut Option<(Cf, Cf)>) -> Option<Cf> {
        if let Some((w, a)) = kept.as_ref() {
            if unsafe { CFEqual(w.0, win.0) } != 0 && text(a, "AXRole") == "AXWebArea" && attr(a, "AXParent").is_some() {
                return Some(retained(a.0));
            }
        }
        *kept = None;
        // Breadth first from the window, through the browser's own controls to the page.
        let mut queue = std::collections::VecDeque::from([retained(win.0)]);
        let mut seen = 0;
        while let Some(n) = queue.pop_front() {
            seen += 1;
            if seen > 400 {
                break;
            }
            if text(&n, "AXRole") == "AXWebArea" {
                *kept = Some((retained(win.0), retained(n.0)));
                return Some(n);
            }
            if let Some(kids) = attr(&n, "AXChildren") {
                queue.extend(items(&kids));
            }
        }
        None
    }

    /// The page's visible buttons, found by the browser itself (its search for assistive apps).
    fn buttons(area: &Cf) -> Vec<Cf> {
        unsafe {
            let limit: i32 = 200;
            let number = Cf(CFNumberCreate(std::ptr::null(), SINT32, &limit as *const i32 as *const c_void));
            let (search, button, direction, visible, immediate) =
                (cfstr("AXSearchKey"), cfstr("AXButtonSearchKey"), cfstr("AXDirection"), cfstr("AXVisibleOnly"), cfstr("AXImmediateDescendantsOnly"));
            let (results, next) = (cfstr("AXResultsLimit"), cfstr("AXDirectionNext"));
            let keys: [CFTypeRef; 5] = [search.0, results.0, direction.0, visible.0, immediate.0];
            let values: [CFTypeRef; 5] = [button.0, number.0, next.0, kCFBooleanTrue, kCFBooleanFalse];
            let dict = Cf(CFDictionaryCreate(
                std::ptr::null(),
                keys.as_ptr(),
                values.as_ptr(),
                5,
                std::ptr::addr_of!(kCFTypeDictionaryKeyCallBacks) as *const c_void,
                std::ptr::addr_of!(kCFTypeDictionaryValueCallBacks) as *const c_void,
            ));
            if dict.0.is_null() || number.0.is_null() {
                return vec![];
            }
            let what = cfstr("AXUIElementsForSearchPredicate");
            let mut out: CFTypeRef = std::ptr::null();
            if AXUIElementCopyParameterizedAttributeValue(area.0, what.0, dict.0, &mut out) != 0 || out.is_null() {
                return vec![];
            }
            items(&Cf(out))
        }
    }

    /// The page's class and id for a control.
    fn marks(b: &Cf) -> String {
        let mut m = text(b, "AXDOMIdentifier");
        if let Some(list) = attr(b, "AXDOMClassList") {
            for c in items(&list) {
                if let Some(s) = string(&c) {
                    m.push(' ');
                    m.push_str(&s);
                }
            }
        }
        m
    }

    fn skips(b: &Cf) -> bool {
        let title = text(b, "AXTitle");
        let label = if title.trim().is_empty() { text(b, "AXDescription") } else { title };
        super::is_skip_ad(&label, "") || (super::bare(&label) && super::is_skip_ad(&label, &marks(b)))
    }

    fn look(kept: &mut Option<(Cf, Cf)>) {
        if !crate::input_gate::allowed() {
            return;
        }
        if !sound_playing() {
            return;
        }
        let Some(app) = attr(&system(), "AXFocusedApplication") else { return };
        let name = text(&app, "AXTitle");
        if !BROWSERS.contains(&name.as_str()) {
            return;
        }
        let Some(win) = attr(&app, "AXFocusedWindow") else { return };
        let Some(area) = web_area(&win, kept) else { return };
        let press = cfstr("AXPress");
        for b in buttons(&area) {
            if skips(&b) && unsafe { AXUIElementPerformAction(b.0, press.0) } == 0 {
                super::pressed(&name);
                return;
            }
        }
    }

    pub fn run(wake: Receiver<()>, _tx: Sender<()>) {
        let mut kept: Option<(Cf, Cf)> = None;
        let (mut system, mut on) = (false, None);
        loop {
            // Asleep while it's off, or while nothing plays (where Core Audio's notice can be had:
            // otherwise it looks every second, and each look first checks for sound).
            let heard = follow_speakers(&mut system, &mut on);
            if !super::on() || (heard && !sound_playing()) {
                kept = None;
                if wake.recv().is_err() {
                    return;
                }
                continue;
            }
            if let Err(RecvTimeoutError::Disconnected) = wake.recv_timeout(EVERY) {
                return;
            }
            // The app in front is the one a task works in.
            if super::on() && !super::task_in(&[]) {
                look(&mut kept);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presses_only_skip_ad_buttons() {
        for name in ["Skip Ad", "Skip ads", "skip ad ▸", "Skip this ad", "Omitir anuncio", "Ignorer l\u{2019}annonce", "Werbung überspringen", "広告をスキップ", "跳过广告"] {
            assert!(is_skip_ad(name, ""), "{name}");
        }
        for name in ["Skip", "Skip intro", "Skip navigation", "Skip to main content", "Skip recap", "Skip ad in 5", "Skip in 5", "Ad", "Next", ""] {
            assert!(!is_skip_ad(name, ""), "{name}");
        }
    }

    #[test]
    fn plain_skip_counts_only_on_a_marked_ad_button() {
        assert!(is_skip_ad("Skip", "ytp-skip-ad-button skip-button:2"));
        assert!(is_skip_ad("Skip", "ytp-ad-skip-button-modern ytp-button"));
        assert!(is_skip_ad("Omitir", "ytp-skip-ad-button"));
        assert!(is_skip_ad("Skip", "skipAd"));
        assert!(!is_skip_ad("Skip", "skip-navigation"));
        assert!(!is_skip_ad("Skip", "skip-intro-button"));
        assert!(!is_skip_ad("Skip", "skip-address"));
        assert!(!is_skip_ad("Skip", "header-skip"));
        assert!(!is_skip_ad("Skip intro", "ytp-skip-ad-button"));
        assert!(!is_skip_ad("Skip in 3", "ytp-skip-ad-button"));
    }

    #[test]
    fn hears_turning_it_on_and_off() {
        for on in ["skip ads for me", "Pano, skip the ads", "please skip YouTube ads automatically", "turn on ad skipping", "always skip ads"] {
            assert_eq!(asks(on), Some(true), "{on}");
        }
        for off in ["stop skipping ads", "don't skip ads anymore", "turn off ad skipping", "no more skipping ads"] {
            assert_eq!(asks(off), Some(false), "{off}");
        }
        for other in ["skip this ad", "skip", "skip this song", "how do ads work", "skip ad", "skip the ads on this page and open my email"] {
            assert_eq!(asks(other), None, "{other}");
        }
    }

    /// Opens a page in Edge whose ad-style Skip button appears after a moment, next to a "Skip
    /// navigation" button, and checks the right one is pressed by UI Automation alone. Run by
    /// hand: `cargo test --profile quick skip_ads -- --ignored`.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn presses_a_real_skip_button() {
        let page = std::env::temp_dir().join("panoram-skip-test.html");
        std::fs::write(
            &page,
            r#"<!doctype html><title>Panoram skip test</title>
<button id="skip-navigation" onclick="document.title='wrong'">Skip navigation</button>
<button onclick="document.title='wrong'">Skip intro</button>
<div id="player"></div>
<script>setTimeout(function(){var b=document.createElement('button');b.className='ytp-skip-ad-button';b.id='skip-button:1';
b.innerHTML='<div>Skip</div>';b.onclick=function(){document.title='skipped'};document.getElementById('player').appendChild(b)},3000)</script>"#,
        )
        .unwrap();
        crate::child::command("cmd").args(["/C", "start", "msedge", "--new-window", page.to_str().unwrap()]).spawn().unwrap();
        let find = |t: &str| xcap::Window::all().ok()?.into_iter().find(|w| w.title().is_ok_and(|x| x.contains(t)));
        let start = std::time::Instant::now();
        let w = loop {
            if let Some(w) = find("Panoram skip test") {
                break w;
            }
            assert!(start.elapsed().as_secs() < 20, "Edge didn't open the page");
            std::thread::sleep(std::time::Duration::from_millis(200));
        };
        ON.store(true, Ordering::SeqCst);
        let _watch = sys::watch_for_test(w.id().unwrap() as isize, w.pid().unwrap()).expect("watch");
        let start = std::time::Instant::now();
        let title = loop {
            let t = find("skipped").or_else(|| find("wrong")).and_then(|w| w.title().ok());
            if let Some(t) = t {
                break t;
            }
            assert!(start.elapsed().as_secs() < 15, "the Skip button wasn't pressed");
            std::thread::sleep(std::time::Duration::from_millis(200));
        };
        ON.store(false, Ordering::SeqCst);
        assert!(title.contains("skipped"), "pressed the wrong button: {title}");
    }
}
