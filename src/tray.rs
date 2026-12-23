//! Panoram's icon by the clock (plan part M): the one place with a menu, for when voice can't be
//! used. Its menu follows Panoram's state (part K): awake, "Go to sleep"; asleep, "Wake up"; off
//! (before setup is done, or the microphone failed), "Turn on". Always "Quit Panoram", which
//! closes it and the microphone. (A separate "Turn off" was dropped on December 22, 2026: asking
//! Pano to turn off puts it to sleep, and quitting is the real off.)
//!
//! The same icon and menu on every platform, each through the system's own way:
//! - **Windows**: a notification-area icon, on its own thread.
//! - **macOS**: a menu-bar item, on the main thread (AppKit's rule).
//! - **Linux**: a StatusNotifierItem with its menu over D-Bus (the tray KDE, Xfce, Cinnamon and
//!   Ubuntu's GNOME show; other GNOME setups need the AppIndicator extension to show it).
//!
//! The menu's choices are queued here for the window (main.rs) to act on.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};

/// A choice from the icon's menu.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    TurnOn,
    /// Asleep: listening for Pano's name only (sleep.rs).
    Sleep,
    Wake,
    /// Safe listening on (true) or off (safe_listening/).
    SafeListening(bool),
    Quit,
}

/// What Panoram is doing, for the menu and the tooltip.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Off = 0,
    Asleep = 1,
    Awake = 2,
}

static ACTIONS: Mutex<Vec<Action>> = Mutex::new(Vec::new());
static WAKE: OnceLock<eframe::egui::Context> = OnceLock::new();
/// The [`State`], for the menu and the tooltip.
static STATE: AtomicU8 = AtomicU8::new(State::Off as u8);

fn state() -> State {
    match STATE.load(Ordering::Relaxed) {
        2 => State::Awake,
        1 => State::Asleep,
        _ => State::Off,
    }
}

fn queue(a: Action) {
    if let Ok(mut q) = ACTIONS.lock() {
        q.push(a);
    }
    if let Some(ctx) = WAKE.get() {
        ctx.request_repaint();
    }
}

/// Closes Panoram as if "Quit Panoram" were picked: for a clear "I don't agree" to the terms.
pub fn quit() {
    queue(Action::Quit);
}

/// For the window: what was picked from the menu since it last looked.
pub fn take_actions() -> Vec<Action> {
    ACTIONS.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default()
}

/// Shows the icon. `ctx` wakes the window when something is picked.
pub fn show(ctx: &eframe::egui::Context) {
    let _ = WAKE.set(ctx.clone());
    imp::show();
}

/// Keeps the tooltip and menu in step with Panoram's state. Cheap when nothing changed.
pub fn set_state(s: State) {
    if STATE.swap(s as u8, Ordering::Relaxed) != s as u8 {
        imp::refresh();
    }
}

/// Takes the icon away (on quitting), so no ghost icon stays by the clock.
pub fn remove() {
    imp::remove();
}

fn tooltip() -> &'static str {
    match state() {
        State::Awake => "Panoram: listening",
        State::Asleep => "Panoram: asleep, listening for its name",
        State::Off => "Panoram: off",
    }
}

/// The menu's choices for a state, before "Quit Panoram": the state's, then safe listening's.
fn choices(s: State) -> Vec<(&'static str, Action)> {
    let state = match s {
        State::Awake => ("Go to sleep", Action::Sleep),
        State::Asleep => ("Wake up", Action::Wake),
        State::Off => ("Turn on", Action::TurnOn),
    };
    let safe = if crate::safe_listening::on() {
        ("Turn off safe listening", Action::SafeListening(false))
    } else {
        ("Turn on safe listening", Action::SafeListening(true))
    };
    vec![state, safe]
}

/// Builds the menu again (safe listening was switched).
pub fn refresh() {
    imp::refresh();
}

#[cfg(windows)]
mod imp {
    use super::{choices, queue, state, tooltip, Action};
    use std::sync::atomic::{AtomicIsize, Ordering};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Shell::{
        Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DispatchMessageW,
        GetCursorPos, GetMessageW, GetSystemMetrics, LoadImageW, PostMessageW, RegisterClassW,
        RegisterWindowMessageW, SetForegroundWindow, TrackPopupMenu, TranslateMessage, HICON, HWND_MESSAGE,
        IMAGE_ICON, LR_DEFAULTCOLOR, MF_SEPARATOR, MF_STRING, MSG, SM_CXSMICON, SM_CYSMICON, TPM_BOTTOMALIGN,
        TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WNDCLASSW,
    };

    const CALLBACK: u32 = WM_APP + 41;
    /// Menu ids: the state's choices are 1, 2, ...; Quit is this.
    const ID_QUIT: usize = 100;
    static HWND_: AtomicIsize = AtomicIsize::new(0);
    static ICON: AtomicIsize = AtomicIsize::new(0);
    static TASKBAR_CREATED: AtomicIsize = AtomicIsize::new(0);

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn data(hwnd: HWND) -> NOTIFYICONDATAW {
        let mut d: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        d.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        d.hWnd = hwnd;
        d.uID = 1;
        d.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        d.uCallbackMessage = CALLBACK;
        d.hIcon = ICON.load(Ordering::Relaxed) as HICON;
        for (dst, src) in d.szTip.iter_mut().zip(tooltip().encode_utf16().take(127)) {
            *dst = src;
        }
        d
    }

    fn add(hwnd: HWND) {
        let d = data(hwnd);
        if unsafe { Shell_NotifyIconW(NIM_ADD, &d) } == 0 {
            crate::logs::append("tray", "Windows didn't add the tray icon");
        }
    }

    pub fn show() {
        if HWND_.load(Ordering::Relaxed) != 0 {
            return;
        }
        let _ = std::thread::Builder::new().name("tray".into()).spawn(|| unsafe {
            let inst = GetModuleHandleW(std::ptr::null());
            let class = wide("PanoramTray");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(proc_),
                hInstance: inst,
                lpszClassName: class.as_ptr(),
                ..std::mem::zeroed()
            };
            RegisterClassW(&wc);
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                class.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                std::ptr::null_mut(),
                inst,
                std::ptr::null(),
            );
            if hwnd.is_null() {
                crate::logs::append("tray", "couldn't make the tray icon's window");
                return;
            }
            // The program's own icon (embedded by build.rs as resource 1), at the small size.
            let icon = LoadImageW(
                inst,
                1 as _,
                IMAGE_ICON,
                GetSystemMetrics(SM_CXSMICON),
                GetSystemMetrics(SM_CYSMICON),
                LR_DEFAULTCOLOR,
            );
            ICON.store(icon as isize, Ordering::Relaxed);
            TASKBAR_CREATED.store(RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) as isize, Ordering::Relaxed);
            HWND_.store(hwnd as isize, Ordering::Relaxed);
            add(hwnd);
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        });
    }

    pub fn refresh() {
        let hwnd = HWND_.load(Ordering::Relaxed) as HWND;
        if !hwnd.is_null() {
            let d = data(hwnd);
            unsafe { Shell_NotifyIconW(NIM_MODIFY, &d) };
        }
    }

    pub fn remove() {
        let hwnd = HWND_.swap(0, Ordering::Relaxed) as HWND;
        if !hwnd.is_null() {
            let d = data(hwnd);
            unsafe { Shell_NotifyIconW(NIM_DELETE, &d) };
        }
    }

    unsafe fn menu(hwnd: HWND) {
        let m = CreatePopupMenu();
        let shown = choices(state());
        for (i, (label, _)) in shown.iter().enumerate() {
            let label = wide(label);
            AppendMenuW(m, MF_STRING, i + 1, label.as_ptr());
        }
        let quit = wide("Quit Panoram");
        AppendMenuW(m, MF_SEPARATOR, 0, std::ptr::null());
        AppendMenuW(m, MF_STRING, ID_QUIT, quit.as_ptr());
        let mut at = POINT { x: 0, y: 0 };
        GetCursorPos(&mut at);
        // Without this, the menu doesn't close when clicking elsewhere.
        SetForegroundWindow(hwnd);
        let picked = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, at.x, at.y, 0, hwnd, std::ptr::null());
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(m);
        match picked as usize {
            ID_QUIT => queue(Action::Quit),
            n if (1..=shown.len()).contains(&n) => queue(shown[n - 1].1),
            _ => {}
        }
    }

    unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        if msg == CALLBACK {
            if matches!(l as u32, WM_LBUTTONUP | WM_RBUTTONUP) {
                menu(hwnd);
            }
            return 0;
        }
        // Explorer restarted: put the icon back.
        if msg as isize == TASKBAR_CREATED.load(Ordering::Relaxed) && msg != 0 {
            add(hwnd);
            return 0;
        }
        DefWindowProcW(hwnd, msg, w, l)
    }
}

/// What a menu item's number means: the state's choices are 1, 2, ...; Quit is [`ID_QUIT`].
#[cfg(not(windows))]
const ID_QUIT: i32 = 100;

/// A menu item was picked, by its number.
#[cfg(not(windows))]
fn pick(id: i32) {
    if id == ID_QUIT {
        queue(Action::Quit);
    } else if let Some((_, a)) = usize::try_from(id - 1).ok().and_then(|i| choices(state()).get(i).copied()) {
        queue(a);
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::{choices, pick, state, tooltip, ID_QUIT};
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
    use objc2::{define_class, msg_send, sel, AllocAnyThread, MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{NSImage, NSMenu, NSMenuItem, NSStatusBar, NSStatusItem, NSVariableStatusItemLength};
    use objc2_foundation::{NSData, NSSize, NSString};
    use std::cell::RefCell;

    define_class!(
        // SAFETY: NSObject has no subclassing rules, and Target has no Drop.
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "PanoramTrayTarget"]
        struct Target;

        impl Target {
            #[unsafe(method(pick:))]
            fn picked(&self, sender: &NSMenuItem) {
                pick(sender.tag() as i32);
            }
        }

        unsafe impl NSObjectProtocol for Target {}
    );

    struct Tray {
        item: Retained<NSStatusItem>,
        menu: Retained<NSMenu>,
        target: Retained<Target>,
    }

    thread_local! {
        static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
    }

    /// Runs `f` on the main thread: now if this is it, else soon.
    fn on_main(f: impl FnOnce(MainThreadMarker) + Send + 'static) {
        match MainThreadMarker::new() {
            Some(mtm) => f(mtm),
            None => dispatch2::DispatchQueue::main().exec_async(move || {
                if let Some(mtm) = MainThreadMarker::new() {
                    f(mtm)
                }
            }),
        }
    }

    fn fill(t: &Tray, mtm: MainThreadMarker) {
        t.menu.removeAllItems();
        let add = |label: &str, id: i32| {
            let title = NSString::from_str(label);
            let empty = NSString::from_str("");
            let item = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &title, Some(sel!(pick:)), &empty)
            };
            item.setTag(id as isize);
            unsafe { item.setTarget(Some(&*(&*t.target as *const Target as *const AnyObject))) };
            t.menu.addItem(&item);
        };
        for (i, (label, _)) in choices(state()).iter().enumerate() {
            add(label, i as i32 + 1);
        }
        t.menu.addItem(&NSMenuItem::separatorItem(mtm));
        add("Quit Panoram", ID_QUIT);
        if let Some(button) = t.item.button(mtm) {
            button.setToolTip(Some(&NSString::from_str(tooltip())));
        }
    }

    pub fn show() {
        on_main(|mtm| {
            if TRAY.with(|t| t.borrow().is_some()) {
                return;
            }
            let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
            if let Some(button) = item.button(mtm) {
                // Panoram's own icon, at the menu bar's size.
                let data = NSData::with_bytes(include_bytes!("../assets/panoram-256.png"));
                if let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) {
                    image.setSize(NSSize::new(18.0, 18.0));
                    button.setImage(Some(&image));
                }
            }
            let menu = NSMenu::new(mtm);
            menu.setAutoenablesItems(false);
            item.setMenu(Some(&menu));
            let target: Retained<Target> = unsafe { msg_send![Target::alloc(mtm), init] };
            let tray = Tray { item, menu, target };
            fill(&tray, mtm);
            TRAY.with(|t| *t.borrow_mut() = Some(tray));
        });
    }

    pub fn refresh() {
        on_main(|mtm| {
            TRAY.with(|t| {
                if let Some(tray) = t.borrow().as_ref() {
                    fill(tray, mtm);
                }
            })
        });
    }

    pub fn remove() {
        on_main(|_| {
            if let Some(tray) = TRAY.with(|t| t.borrow_mut().take()) {
                NSStatusBar::systemStatusBar().removeStatusItem(&tray.item);
            }
        });
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod imp {
    use super::{choices, pick, state, tooltip, ID_QUIT};
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Mutex;
    use zbus::object_server::SignalEmitter;
    use zbus::zvariant::{OwnedObjectPath, OwnedValue, StructureBuilder, Value};

    static CONN: Mutex<Option<zbus::blocking::Connection>> = Mutex::new(None);
    /// Goes up each time the menu changes, as the menu protocol asks.
    static REVISION: AtomicU32 = AtomicU32::new(1);

    /// A picture for the tray: (width, height, ARGB bytes, alpha first, big-endian).
    type Pixmap = (i32, i32, Vec<u8>);

    /// Panoram's own icon at the sizes trays use.
    fn icons() -> Vec<Pixmap> {
        static ICONS: std::sync::OnceLock<Vec<Pixmap>> = std::sync::OnceLock::new();
        ICONS
            .get_or_init(|| {
                let Ok(img) = image::load_from_memory(include_bytes!("../assets/panoram-256.png")) else { return Vec::new() };
                let img = img.to_rgba8();
                [22u32, 32, 48]
                    .iter()
                    .map(|&s| {
                        let small = image::imageops::resize(&img, s, s, image::imageops::FilterType::Triangle);
                        let argb = small.pixels().flat_map(|p| [p.0[3], p.0[0], p.0[1], p.0[2]]).collect();
                        (s as i32, s as i32, argb)
                    })
                    .collect()
            })
            .clone()
    }

    struct Item;

    /// The icon itself (the StatusNotifierItem spec).
    #[zbus::interface(name = "org.kde.StatusNotifierItem")]
    impl Item {
        #[zbus(property)]
        fn category(&self) -> &str {
            "ApplicationStatus"
        }
        #[zbus(property)]
        fn id(&self) -> &str {
            "panoram"
        }
        #[zbus(property)]
        fn title(&self) -> &str {
            "Panoram"
        }
        #[zbus(property)]
        fn status(&self) -> &str {
            "Active"
        }
        #[zbus(property)]
        fn window_id(&self) -> i32 {
            0
        }
        #[zbus(property)]
        fn icon_name(&self) -> &str {
            ""
        }
        #[zbus(property)]
        fn icon_pixmap(&self) -> Vec<Pixmap> {
            icons()
        }
        #[zbus(property)]
        fn tool_tip(&self) -> (String, Vec<Pixmap>, String, String) {
            (String::new(), Vec::new(), "Panoram".into(), tooltip().into())
        }
        /// A click shows the menu, as on Windows and macOS.
        #[zbus(property)]
        fn item_is_menu(&self) -> bool {
            true
        }
        #[zbus(property)]
        fn menu(&self) -> OwnedObjectPath {
            OwnedObjectPath::try_from("/MenuBar").expect("a valid path")
        }
        fn activate(&self, _x: i32, _y: i32) {}
        fn secondary_activate(&self, _x: i32, _y: i32) {}
        fn context_menu(&self, _x: i32, _y: i32) {}
        fn scroll(&self, _delta: i32, _orientation: &str) {}
        #[zbus(signal)]
        async fn new_tool_tip(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
    }

    /// One menu item's properties, by the menu protocol's names.
    fn props(id: i32) -> HashMap<String, OwnedValue> {
        let mut p = HashMap::new();
        let mut put = |k: &str, v: Value<'_>| {
            if let Ok(v) = OwnedValue::try_from(v) {
                p.insert(k.to_string(), v);
            }
        };
        match id {
            0 => put("children-display", Value::from("submenu")),
            99 => put("type", Value::from("separator")),
            ID_QUIT => put("label", Value::from("Quit Panoram")),
            n => {
                if let Some((label, _)) = usize::try_from(n - 1).ok().and_then(|i| choices(state()).get(i).copied()) {
                    put("label", Value::from(label));
                }
            }
        }
        p
    }

    /// The menu's items in order: the state's choices, a line, then Quit.
    fn ids() -> Vec<i32> {
        let mut v: Vec<i32> = (1..=choices(state()).len() as i32).collect();
        v.extend([99, ID_QUIT]);
        v
    }

    type Layout = (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>);

    fn node(id: i32) -> Option<OwnedValue> {
        let p: HashMap<String, Value<'_>> = props(id).into_iter().map(|(k, v)| (k, Value::from(v))).collect();
        let s = StructureBuilder::new().add_field(id).add_field(p).add_field(Vec::<Value<'_>>::new()).build().ok()?;
        OwnedValue::try_from(Value::from(s)).ok()
    }

    struct Menu;

    /// The icon's menu (the com.canonical.dbusmenu protocol trays use).
    #[zbus::interface(name = "com.canonical.dbusmenu")]
    impl Menu {
        #[zbus(property)]
        fn version(&self) -> u32 {
            3
        }
        #[zbus(property)]
        fn text_direction(&self) -> &str {
            "ltr"
        }
        #[zbus(property)]
        fn status(&self) -> &str {
            "normal"
        }
        #[zbus(property)]
        fn icon_theme_path(&self) -> Vec<String> {
            Vec::new()
        }
        fn get_layout(&self, parent_id: i32, _recursion_depth: i32, _property_names: Vec<String>) -> (u32, Layout) {
            let children = if parent_id == 0 { ids().into_iter().filter_map(node).collect() } else { Vec::new() };
            (REVISION.load(Ordering::Relaxed), (parent_id, props(parent_id), children))
        }
        fn get_group_properties(&self, ids: Vec<i32>, _property_names: Vec<String>) -> Vec<(i32, HashMap<String, OwnedValue>)> {
            ids.into_iter().map(|id| (id, props(id))).collect()
        }
        fn get_property(&self, id: i32, name: String) -> zbus::fdo::Result<OwnedValue> {
            props(id).remove(&name).ok_or_else(|| zbus::fdo::Error::InvalidArgs(name))
        }
        fn event(&self, id: i32, event_id: &str, _data: Value<'_>, _timestamp: u32) {
            if event_id == "clicked" {
                pick(id);
            }
        }
        fn event_group(&self, events: Vec<(i32, String, OwnedValue, u32)>) -> Vec<i32> {
            for (id, event_id, _, _) in events {
                if event_id == "clicked" {
                    pick(id);
                }
            }
            Vec::new()
        }
        fn about_to_show(&self, _id: i32) -> bool {
            false
        }
        fn about_to_show_group(&self, _ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
            (Vec::new(), Vec::new())
        }
        #[zbus(signal)]
        async fn layout_updated(emitter: &SignalEmitter<'_>, revision: u32, parent: i32) -> zbus::Result<()>;
    }

    fn start() -> zbus::Result<zbus::blocking::Connection> {
        let name = format!("org.kde.StatusNotifierItem-{}-1", std::process::id());
        let conn = zbus::blocking::connection::Builder::session()?
            .name(name.as_str())?
            .serve_at("/StatusNotifierItem", Item)?
            .serve_at("/MenuBar", Menu)?
            .build()?;
        conn.call_method(
            Some("org.kde.StatusNotifierWatcher"),
            "/StatusNotifierWatcher",
            Some("org.kde.StatusNotifierWatcher"),
            "RegisterStatusNotifierItem",
            &(name.as_str(),),
        )?;
        Ok(conn)
    }

    pub fn show() {
        if CONN.lock().map(|c| c.is_some()).unwrap_or(true) {
            return;
        }
        let _ = std::thread::Builder::new().name("tray".into()).spawn(|| match start() {
            Ok(conn) => {
                if let Ok(mut c) = CONN.lock() {
                    *c = Some(conn);
                }
            }
            // GNOME without the AppIndicator extension, or no session bus.
            Err(e) => crate::logs::append("tray", &format!("no tray icon on this desktop: {e}")),
        });
    }

    pub fn refresh() {
        let Some(conn) = CONN.lock().ok().and_then(|c| c.clone()) else { return };
        let rev = REVISION.fetch_add(1, Ordering::Relaxed) + 1;
        let _ = std::thread::Builder::new().name("tray".into()).spawn(move || {
            let server = conn.object_server();
            if let Ok(menu) = server.interface::<_, Menu>("/MenuBar") {
                let _ = zbus::block_on(Menu::layout_updated(menu.signal_emitter(), rev, 0));
            }
            if let Ok(item) = server.interface::<_, Item>("/StatusNotifierItem") {
                let _ = zbus::block_on(Item::new_tool_tip(item.signal_emitter()));
            }
        });
    }

    pub fn remove() {
        if let Ok(mut c) = CONN.lock() {
            // Closing the connection takes the icon away.
            c.take();
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// The menu as a tray reads it: the state's choices, a line, Quit; a click on one queues
        /// its action. Needs a D-Bus session (`dbus-run-session -- cargo test tray`).
        #[test]
        #[ignore]
        fn menu_over_dbus() {
            let name = format!("org.kde.StatusNotifierItem-{}-9", std::process::id());
            let conn = zbus::blocking::connection::Builder::session()
                .unwrap()
                .name(name.as_str())
                .unwrap()
                .serve_at("/MenuBar", Menu)
                .unwrap()
                .build()
                .unwrap();
            crate::tray::set_state(crate::tray::State::Awake);
            let reply = conn
                .call_method(Some(name.as_str()), "/MenuBar", Some("com.canonical.dbusmenu"), "GetLayout", &(0i32, -1i32, Vec::<String>::new()))
                .unwrap();
            let (_rev, (_id, _props, children)): (u32, Layout) = reply.body().deserialize().unwrap();
            let labels: Vec<String> = children
                .iter()
                .map(|c| {
                    let (_, p, _): (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>) = c.try_clone().unwrap().try_into().unwrap();
                    p.get("label").and_then(|v| String::try_from(v.try_clone().unwrap()).ok()).unwrap_or_else(|| "-".into())
                })
                .collect();
            assert_eq!(labels, ["Go to sleep", "Turn off safe listening", "-", "Quit Panoram"]);
            conn.call_method(Some(name.as_str()), "/MenuBar", Some("com.canonical.dbusmenu"), "Event", &(1i32, "clicked", Value::from(0i32), 0u32))
                .unwrap();
            assert_eq!(crate::tray::take_actions(), [crate::tray::Action::Sleep]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_follows_the_state() {
        crate::safe_listening::set_for_test(true);
        let safe = Action::SafeListening(false);
        assert_eq!(choices(State::Awake).iter().map(|c| c.1).collect::<Vec<_>>(), [Action::Sleep, safe]);
        assert_eq!(choices(State::Asleep).iter().map(|c| c.1).collect::<Vec<_>>(), [Action::Wake, safe]);
        assert_eq!(choices(State::Off).iter().map(|c| c.1).collect::<Vec<_>>(), [Action::TurnOn, safe]);
        crate::safe_listening::set_for_test(false);
        assert_eq!(choices(State::Awake)[1], ("Turn on safe listening", Action::SafeListening(true)));
    }
}
