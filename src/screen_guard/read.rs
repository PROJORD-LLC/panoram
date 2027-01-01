//! Reading the screen for the check (screen_guard/mod.rs): what the control under a point, or the
//! one with the keyboard, is called and what kind it is, and the words on screen around it. The
//! same on every system, each through its own interfaces:
//!
//! | | Controls | Words on screen |
//! |---|---|---|
//! | Windows | UI Automation | Windows' text recognition |
//! | macOS | the accessibility interface | Apple's Vision text recognition |
//! | Linux | AT-SPI, the accessibility bus | Tesseract, when it's installed |
//!
//! Everything is read on this computer. Coordinates are input coordinates (physical pixels on
//! Windows and Linux, points on a Mac). `None` means it couldn't be read, which the check
//! treats with more caution than a reading that found nothing risky.

use super::{Caption, Element, Role};

/// For tests: the title-bar button under every point of the made-up screen.
#[cfg(test)]
pub static FAKE_CAPTION: std::sync::Mutex<Option<Caption>> = std::sync::Mutex::new(None);

/// For tests: a made-up screen (the control everywhere, the window title, the words read), so a
/// test never depends on what's really in front.
#[cfg(test)]
pub static FAKE: std::sync::Mutex<Option<(Option<Element>, String, Option<String>)>> = std::sync::Mutex::new(None);

#[allow(clippy::type_complexity)]
fn fake() -> Option<(Option<Element>, String, Option<String>)> {
    #[cfg(test)]
    return FAKE.lock().ok().and_then(|f| f.clone());
    #[cfg(not(test))]
    None
}

/// For tests: whether the made-up screen's focused field is a password field, and where the
/// window in front is.
#[cfg(test)]
pub static FAKE_PASSWORD: std::sync::Mutex<bool> = std::sync::Mutex::new(false);
#[cfg(test)]
pub static FAKE_FRONT: std::sync::Mutex<Option<[i32; 4]>> = std::sync::Mutex::new(None);

/// Whether the field with the keyboard is a password field, as the system marks it.
pub fn focus_is_password() -> bool {
    #[cfg(test)]
    if fake().is_some() {
        return FAKE_PASSWORD.lock().map(|p| *p).unwrap_or(false);
    }
    crate::stop_signs::focus_is_password()
}

/// For tests: the site the made-up browser is on.
#[cfg(test)]
pub static FAKE_SITE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// The site the browser in front is on ("notion.com"), or None when it can't be read.
pub fn site() -> Option<String> {
    #[cfg(test)]
    if fake().is_some() {
        return FAKE_SITE.lock().ok().and_then(|s| s.clone());
    }
    crate::stop_signs::front_site()
}

/// How many items a file manager in front has selected, asked of the file manager itself
/// (Windows' File Explorer); None elsewhere or when it can't say.
pub fn selected_in_file_manager(window: &str) -> Option<u64> {
    if fake().is_some() {
        return None;
    }
    let app = window.split_once(" — ").map(|(a, _)| a.trim().to_lowercase()).unwrap_or_default();
    #[cfg(windows)]
    if app == "explorer" {
        return win::explorer_selected();
    }
    let _ = app;
    None
}

/// The window's words with the file manager's own count of what's selected added when the words
/// show none ("12 items selected", which sight.rs reads as the count).
pub fn with_selection_count(window: &str, seen: Option<String>) -> Option<String> {
    let shows = seen.as_deref().is_some_and(|s| super::sight::count_on_screen(s).is_some());
    if shows {
        return seen;
    }
    match selected_in_file_manager(window) {
        Some(n) if n > 0 => Some(format!("{}\n{n} items selected", seen.unwrap_or_default())),
        _ => seen,
    }
}

/// Where the window in front is (input coordinates).
pub fn front_rect() -> Option<[i32; 4]> {
    #[cfg(test)]
    if fake().is_some() {
        return FAKE_FRONT.lock().ok().and_then(|f| *f);
    }
    crate::desktop::front_rect()
}

/// The window in front, "app — title".
pub fn window() -> String {
    fake().map(|f| f.1).unwrap_or_else(crate::desktop::front_window)
}

pub fn element_at(p: (i32, i32)) -> Option<Element> {
    if let Some(f) = fake() {
        return f.0;
    }
    #[cfg(windows)]
    return win::element_at(p);
    #[cfg(target_os = "macos")]
    return mac::element_at(p);
    #[cfg(all(unix, not(target_os = "macos")))]
    return lin::element_at(p);
}

pub fn focused() -> Option<Element> {
    if let Some(f) = fake() {
        return f.0;
    }
    #[cfg(windows)]
    return win::focused();
    #[cfg(target_os = "macos")]
    return mac::focused();
    #[cfg(all(unix, not(target_os = "macos")))]
    return lin::focused();
}

/// The title-bar button (or the title bar) at a point. Each system's own answer first (Windows'
/// hit test and UI Automation, the Mac's accessibility subroles); then, on every system, where
/// those buttons sit on the window under the point.
pub fn caption_at(p: (i32, i32)) -> Option<Caption> {
    #[cfg(test)]
    if fake().is_some() {
        return FAKE_CAPTION.lock().ok().and_then(|c| *c);
    }
    #[cfg(windows)]
    if let Some(c) = win::caption_at(p) {
        return Some(c);
    }
    #[cfg(target_os = "macos")]
    if let Some(c) = mac::caption_at(p) {
        return Some(c);
    }
    let rect = crate::desktop::window_at(p)?;
    let scale = crate::screen::primary_monitor().ok().and_then(|m| m.scale_factor().ok()).unwrap_or(1.0) as f64;
    let k = (scale * crate::screen::input_per_pixel()).max(1.0);
    super::caption_zone(rect, p, cfg!(target_os = "macos"), k)
}

/// The words on screen around a point, about the size of a wide button.
pub fn read_around(p: (i32, i32)) -> Option<String> {
    if let Some(f) = fake() {
        return f.2;
    }
    // A button is about 220 by 44 at 100% scaling; larger on a scaled screen. On a Mac the
    // coordinates are already in points.
    let scale = crate::screen::primary_monitor().ok().and_then(|m| m.scale_factor().ok()).unwrap_or(1.0) as f64;
    let k = (scale * crate::screen::input_per_pixel()).max(1.0);
    let (w, h) = ((110.0 * k) as i32, (22.0 * k) as i32);
    read_box([p.0 - w, p.1 - h, p.0 + w, p.1 + h])
}

/// The words in the window in front, read off the screen: what a request's question and the
/// check at the press compare (sight.rs). None when it can't be read.
pub fn read_window() -> Option<String> {
    if let Some(f) = fake() {
        return f.2;
    }
    read_box(front_rect()?)
}

/// The words in the middle of the window in front (half its width and height), where games put
/// their prompts: a quarter of the window, so read in about a quarter of the time.
pub fn read_middle() -> Option<String> {
    if let Some(f) = fake() {
        return f.2;
    }
    let r = front_rect()?;
    let (w, h) = ((r[2] - r[0]) / 4, (r[3] - r[1]) / 4);
    read_box([r[0] + w, r[1] + h, r[2] - w, r[3] - h])
}

/// The words on screen in a box, with a little room around it.
pub fn read_box(r: [i32; 4]) -> Option<String> {
    if let Some(f) = fake() {
        return f.2;
    }
    let ipp = crate::screen::input_per_pixel();
    let px = |v: i32| (v as f64 / ipp).round() as i32;
    let img = crate::screen::region([px(r[0] - 12), px(r[1] - 6), px(r[2] + 12), px(r[3] + 6)])?;
    #[cfg(windows)]
    return win::read(&img);
    #[cfg(target_os = "macos")]
    return mac::read(&img);
    #[cfg(all(unix, not(target_os = "macos")))]
    return tesseract::read(&img);
}

// ───────────────────────── AT-SPI, the Linux accessibility bus ─────────────────────────
//
// The walk over the accessibility tree is written against [`Tree`], so it's tested with a
// made-up tree on every system; `lin` is the real bus.

/// AT-SPI state bits.
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))] // Linux only, tested everywhere
const ACTIVE: u64 = 1 << 1;
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))] // Linux only, tested everywhere
const EDITABLE: u64 = 1 << 7;
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))] // Linux only, tested everywhere
const FOCUSED: u64 = 1 << 12;

/// An AT-SPI role number, as a [`Role`]. `editable`: the control has the Editable state.
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))] // Linux only, tested everywhere
pub fn atspi_role(role: u32, editable: bool) -> Role {
    if editable {
        return Role::Field;
    }
    match role {
        // Entry, password text.
        79 | 40 => Role::Field,
        // Button, button with a menu, link, menu item, image, icon.
        43 | 129 | 88 | 35 | 27 | 26 => Role::Action,
        // Check box, check menu item, radio button and menu item, page tab and tab list, scroll
        // bar, slider, spin button, toggle button, tree item, headers, progress bar, separator,
        // tooltip, status bar, title bar, a combo box that isn't editable.
        7 | 8 | 44 | 45 | 37 | 38 | 48 | 51 | 52 | 62 | 91 | 10 | 47 | 57 | 58 | 42 | 50 | 64 | 54 | 104 | 11 => Role::Inert,
        _ => Role::Other,
    }
}

/// An accessibility tree, as the walk below needs it.
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))] // Linux only, tested everywhere
pub trait Tree {
    type Node: Clone + PartialEq;
    /// The desktop: its children are the programs, theirs the windows.
    fn root(&self) -> Self::Node;
    fn children(&self, n: &Self::Node) -> Vec<Self::Node>;
    fn states(&self, n: &Self::Node) -> u64;
    fn role(&self, n: &Self::Node) -> u32;
    /// Name and description.
    fn text(&self, n: &Self::Node) -> String;
    fn extents(&self, n: &Self::Node) -> Option<[i32; 4]>;
    /// The child of `n` at a point on screen.
    fn child_at(&self, n: &Self::Node, p: (i32, i32)) -> Option<Self::Node>;
    /// The control with the keyboard inside window `n`, asked of the program directly. `None`
    /// when the program can't answer that way.
    fn focused_in(&self, n: &Self::Node) -> Option<Self::Node>;
}

/// The window the user is working in.
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))] // Linux only, tested everywhere
fn active_window<T: Tree>(t: &T) -> Option<T::Node> {
    for app in t.children(&t.root()).iter().take(200) {
        if let Some(w) = t.children(app).into_iter().take(50).find(|w| t.states(w) & ACTIVE != 0) {
            return Some(w);
        }
    }
    None
}

/// What a control is, with the button or link around it (`chain` runs from the window down to it).
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))] // Linux only, tested everywhere
fn describe_chain<T: Tree>(t: &T, chain: &[T::Node]) -> Option<Element> {
    let leaf = chain.last()?;
    let mut role = atspi_role(t.role(leaf), t.states(leaf) & EDITABLE != 0);
    let mut name = t.text(leaf);
    let mut rect = t.extents(leaf);
    // A tab's × button: "Close" inside a page tab closes the tab.
    if name.trim().eq_ignore_ascii_case("close") && chain.iter().rev().skip(1).take(3).any(|n| t.role(n) == 37) {
        name = "Close tab".to_string();
    }
    // The words or icon inside a button: the button is what's pressed, so its name counts.
    if matches!(role, Role::Other | Role::Action) {
        for up in chain.iter().rev().skip(1).take(3) {
            if atspi_role(t.role(up), false) == Role::Action {
                let n = t.text(up);
                if !n.is_empty() {
                    name = if name.is_empty() { n } else { format!("{name} | {n}") };
                }
                role = Role::Action;
                rect = t.extents(up).or(rect);
            }
        }
    }
    Some(Element { name: name.chars().take(400).collect(), role, rect })
}

/// The control at a point in the active window.
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))] // Linux only, tested everywhere
pub fn atspi_at_point<T: Tree>(t: &T, p: (i32, i32)) -> Option<Element> {
    let mut chain = vec![active_window(t)?];
    for _ in 0..40 {
        let last = chain.last()?.clone();
        match t.child_at(&last, p) {
            Some(c) if c != last && !chain.contains(&c) => chain.push(c),
            _ => break,
        }
    }
    if chain.len() < 2 {
        return None;
    }
    // A control that isn't where the point is means the coordinates don't line up (some Wayland
    // programs answer in window coordinates): couldn't read, rather than read the wrong thing.
    let r = t.extents(chain.last()?)?;
    if p.0 < r[0] || p.0 > r[2] || p.1 < r[1] || p.1 > r[3] {
        return None;
    }
    describe_chain(t, &chain)
}

/// The control with the keyboard in the active window.
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))] // Linux only, tested everywhere
pub fn atspi_focused<T: Tree>(t: &T) -> Option<Element> {
    let window = active_window(t)?;
    let found = t.focused_in(&window).or_else(|| {
        // Look through the window, nearest first, a few hundred controls at most.
        let mut queue = std::collections::VecDeque::from([window.clone()]);
        let mut seen = 0;
        while let Some(n) = queue.pop_front() {
            seen += 1;
            if seen > 400 {
                return None;
            }
            if n != window && t.states(&n) & FOCUSED != 0 {
                return Some(n);
            }
            queue.extend(t.children(&n).into_iter().take(200));
        }
        None
    })?;
    describe_chain(t, &[found])
}

/// The accessibility bus (AT-SPI), for skip_ads.rs.
#[cfg(all(unix, not(target_os = "macos")))]
pub(crate) fn atspi_bus() -> Option<&'static zbus::blocking::Connection> {
    lin::bus()
}

#[cfg(all(unix, not(target_os = "macos")))]
mod lin {
    //! AT-SPI over D-Bus. Programs that don't put their controls on the bus, or a desktop with the
    //! bus off, read as "couldn't read".
    use super::{Element, Tree};
    use std::collections::HashMap;
    use std::sync::OnceLock;
    use std::time::Duration;
    use zbus::blocking::Connection;
    use zbus::zvariant::{OwnedObjectPath, OwnedValue, Type};

    type Node = (String, OwnedObjectPath);
    const NULL: &str = "/org/a11y/atspi/null";

    pub(crate) fn bus() -> Option<&'static Connection> {
        static BUS: OnceLock<Option<Connection>> = OnceLock::new();
        BUS.get_or_init(|| {
            let session = Connection::session().ok()?;
            let reply = session.call_method(Some("org.a11y.Bus"), "/org/a11y/bus", Some("org.a11y.Bus"), "GetAddress", &()).ok()?;
            let address: String = reply.body().deserialize().ok()?;
            zbus::blocking::connection::Builder::address(address.as_str()).ok()?.method_timeout(Duration::from_millis(800)).build().ok()
        })
        .as_ref()
    }

    struct Bus(&'static Connection);

    impl Bus {
        fn call<B, R>(&self, n: &Node, iface: &str, method: &str, body: &B) -> Option<R>
        where
            B: serde::Serialize + Type,
            R: serde::de::DeserializeOwned + Type,
        {
            let reply = self.0.call_method(Some(n.0.as_str()), n.1.as_str(), Some(iface), method, body).ok()?;
            reply.body().deserialize::<R>().ok()
        }

        fn prop(&self, n: &Node, name: &str) -> String {
            self.call::<_, OwnedValue>(n, "org.freedesktop.DBus.Properties", "Get", &("org.a11y.atspi.Accessible", name))
                .and_then(|v| String::try_from(v).ok())
                .unwrap_or_default()
        }

        fn node(n: Option<(String, OwnedObjectPath)>) -> Option<Node> {
            n.filter(|(bus, path)| !bus.is_empty() && path.as_str() != NULL)
        }
    }

    impl Tree for Bus {
        type Node = Node;

        fn root(&self) -> Node {
            ("org.a11y.atspi.Registry".into(), OwnedObjectPath::try_from("/org/a11y/atspi/accessible/root").expect("root path"))
        }
        fn children(&self, n: &Node) -> Vec<Node> {
            self.call::<_, Vec<Node>>(n, "org.a11y.atspi.Accessible", "GetChildren", &()).unwrap_or_default()
        }
        fn states(&self, n: &Node) -> u64 {
            let s: Vec<u32> = self.call(n, "org.a11y.atspi.Accessible", "GetState", &()).unwrap_or_default();
            s.first().copied().unwrap_or(0) as u64 | (s.get(1).copied().unwrap_or(0) as u64) << 32
        }
        fn role(&self, n: &Node) -> u32 {
            self.call(n, "org.a11y.atspi.Accessible", "GetRole", &()).unwrap_or(0)
        }
        fn text(&self, n: &Node) -> String {
            let mut parts = vec![self.prop(n, "Name"), self.prop(n, "Description")];
            parts.retain(|p| !p.trim().is_empty());
            parts.join(" | ")
        }
        fn extents(&self, n: &Node) -> Option<[i32; 4]> {
            // Coordinates on the whole screen.
            let (x, y, w, h): (i32, i32, i32, i32) = self.call(n, "org.a11y.atspi.Component", "GetExtents", &(0u32,))?;
            (w > 0 && h > 0).then_some([x, y, x + w, y + h])
        }
        fn child_at(&self, n: &Node, p: (i32, i32)) -> Option<Node> {
            Self::node(self.call(n, "org.a11y.atspi.Component", "GetAccessibleAtPoint", &(p.0, p.1, 0u32)))
        }
        fn focused_in(&self, n: &Node) -> Option<Node> {
            // Collection.GetMatches: the first control in the window with the Focused state.
            let rule = (
                vec![(super::FOCUSED & 0xffff_ffff) as i32, (super::FOCUSED >> 32) as i32],
                1i32, // all of these states
                HashMap::<String, String>::new(),
                0i32,
                Vec::<i32>::new(),
                0i32,
                Vec::<String>::new(),
                0i32,
                false,
            );
            let found: Vec<Node> = self.call(n, "org.a11y.atspi.Collection", "GetMatches", &(rule, 1u32, 1i32, true))?;
            found.into_iter().find_map(|f| Self::node(Some(f)))
        }
    }

    pub fn element_at(p: (i32, i32)) -> Option<Element> {
        super::atspi_at_point(&Bus(bus()?), p)
    }

    pub fn focused() -> Option<Element> {
        super::atspi_focused(&Bus(bus()?))
    }
}

// ───────────────────────── Tesseract, for words on screen on Linux ─────────────────────────

/// Linux has no text recognition of its own, and Panoram's engine (src/neural) has no model for
/// it. Tesseract, the common open-source one, is used when it's installed (`tesseract` on the
/// path, in most distributions' packages). Without it, words on screen read as "couldn't read".
#[cfg(all(unix, not(target_os = "macos")))]
mod tesseract {
    use std::io::Write;
    use std::process::{Command, Stdio};
    use std::sync::OnceLock;

    fn installed() -> bool {
        static HAVE: OnceLock<bool> = OnceLock::new();
        *HAVE.get_or_init(|| Command::new("tesseract").arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success()))
    }

    pub fn read(img: &image::RgbaImage) -> Option<String> {
        if !installed() {
            return None;
        }
        let big = image::imageops::resize(img, img.width() * 2, img.height() * 2, image::imageops::FilterType::Triangle);
        let mut png = Vec::new();
        big.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
        // Sparse text: a screen's scattered labels rather than a page of prose.
        let mut child = Command::new("tesseract")
            .args(["stdin", "stdout", "--psm", "11"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        child.stdin.take()?.write_all(&png).ok()?;
        let out = child.wait_with_output().ok()?;
        out.status.success().then(|| super::tesseract_lines(&String::from_utf8_lossy(&out.stdout)))
    }
}

/// Tesseract's output as one line per label: blank lines and its page break dropped.
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))] // Linux only, tested everywhere
pub fn tesseract_lines(out: &str) -> String {
    out.lines().map(|l| l.trim_matches(|c: char| c.is_whitespace() || c == '\u{c}')).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n")
}

#[cfg(windows)]
mod win {
    //! UI Automation, and Windows' own text recognition.
    use super::{Caption, Element, Role};
    use uiautomation::types::ControlType;
    use uiautomation::patterns::UIValuePattern;
    use uiautomation::types::Point;
    use uiautomation::{UIAutomation, UIElement};

    thread_local! {
        static UIA: Option<UIAutomation> = UIAutomation::new().or_else(|_| UIAutomation::new_direct()).ok();
    }

    fn role_of(e: &UIElement) -> Role {
        let Ok(t) = e.get_control_type() else { return Role::Other };
        match t {
            ControlType::Edit => Role::Field,
            ControlType::ComboBox | ControlType::Document => {
                let editable = e.get_pattern::<UIValuePattern>().and_then(|p| p.is_readonly()).map(|ro| !ro).unwrap_or(false);
                if editable {
                    Role::Field
                } else if matches!(t, ControlType::ComboBox) {
                    Role::Inert
                } else {
                    Role::Other
                }
            }
            ControlType::Button | ControlType::SplitButton | ControlType::Hyperlink | ControlType::MenuItem | ControlType::Image => Role::Action,
            ControlType::CheckBox | ControlType::RadioButton | ControlType::Tab | ControlType::TabItem | ControlType::ScrollBar
            | ControlType::Slider | ControlType::Spinner | ControlType::TreeItem | ControlType::Header | ControlType::HeaderItem
            | ControlType::ProgressBar | ControlType::TitleBar | ControlType::Separator | ControlType::Thumb | ControlType::ToolTip
            | ControlType::StatusBar => Role::Inert,
            _ => Role::Other,
        }
    }

    fn text_of(e: &UIElement) -> String {
        let mut parts = vec![e.get_name().unwrap_or_default(), e.get_help_text().unwrap_or_default()];
        if role_of(e) != Role::Field {
            parts.push(e.get_pattern::<UIValuePattern>().and_then(|p| p.get_value()).unwrap_or_default());
        }
        parts.retain(|p| !p.trim().is_empty());
        parts.join(" | ")
    }

    fn describe(uia: &UIAutomation, e: UIElement) -> Option<Element> {
        // Panoram's own windows (the bubble, the pointer) aren't what's being pressed.
        if e.get_process_id().ok() == Some(std::process::id()) {
            return None;
        }
        let rect = |e: &UIElement| e.get_bounding_rectangle().ok().map(|r| [r.get_left(), r.get_top(), r.get_right(), r.get_bottom()]);
        let mut name = text_of(&e);
        let mut role = role_of(&e);
        let mut at = rect(&e);
        // The words or icon inside a button: the button is what's pressed, so its name counts.
        if role == Role::Other || role == Role::Action {
            if let Ok(walker) = uia.get_control_view_walker() {
                let mut cur = e;
                for _ in 0..3 {
                    let Ok(parent) = walker.get_parent(&cur) else { break };
                    // A tab's × button: "Close" there closes the tab.
                    if matches!(parent.get_control_type(), Ok(ControlType::TabItem)) && name.trim().eq_ignore_ascii_case("close") {
                        name = "Close tab".to_string();
                    }
                    if role_of(&parent) == Role::Action {
                        let n = text_of(&parent);
                        if !n.is_empty() {
                            name = format!("{name} | {n}");
                        }
                        role = Role::Action;
                        at = rect(&parent).or(at);
                    }
                    if matches!(parent.get_control_type(), Ok(ControlType::Window | ControlType::Pane)) {
                        break;
                    }
                    cur = parent;
                }
            }
        }
        Some(Element { name: name.chars().take(400).collect(), role, rect: at })
    }

    /// Windows' own answer: the window's hit test (what it tells Windows is under the point), then
    /// UI Automation's title-bar buttons.
    pub fn caption_at(p: (i32, i32)) -> Option<Caption> {
        use windows_sys::Win32::Foundation::POINT;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetAncestor, GetWindowThreadProcessId, SendMessageTimeoutW, WindowFromPoint, GA_ROOT, HTCAPTION, HTCLOSE, HTMAXBUTTON,
            HTMINBUTTON, SMTO_ABORTIFHUNG, WM_NCHITTEST,
        };
        unsafe {
            let h = WindowFromPoint(POINT { x: p.0, y: p.1 });
            if h.is_null() {
                return None;
            }
            let root = GetAncestor(h, GA_ROOT);
            let root = if root.is_null() { h } else { root };
            let mut pid = 0u32;
            GetWindowThreadProcessId(root, &mut pid);
            if pid == std::process::id() {
                return None;
            }
            let lparam = (((p.1 as u16 as u32) << 16) | (p.0 as u16 as u32)) as isize;
            let mut hit: usize = 0;
            if SendMessageTimeoutW(root, WM_NCHITTEST, 0, lparam, SMTO_ABORTIFHUNG, 200, &mut hit) != 0 {
                match hit as u32 {
                    HTCLOSE => return Some(Caption::Close),
                    HTMINBUTTON => return Some(Caption::Minimize),
                    HTMAXBUTTON => return Some(Caption::Maximize),
                    HTCAPTION => return Some(Caption::TitleBar),
                    _ => {}
                }
            }
        }
        UIA.with(|u| {
            let u = u.as_ref()?;
            let e = u.element_from_point(Point::new(p.0, p.1)).ok()?;
            if !matches!(e.get_control_type(), Ok(ControlType::Button)) {
                return None;
            }
            let parent = u.get_control_view_walker().ok()?.get_parent(&e).ok()?;
            if !matches!(parent.get_control_type(), Ok(ControlType::TitleBar)) {
                return None;
            }
            let id = format!("{} {}", e.get_automation_id().unwrap_or_default(), e.get_name().unwrap_or_default()).to_lowercase();
            if id.contains("close") {
                Some(Caption::Close)
            } else if id.contains("minimi") {
                Some(Caption::Minimize)
            } else if id.contains("maximi") || id.contains("restore") {
                Some(Caption::Maximize)
            } else {
                None
            }
        })
    }

    pub fn element_at(p: (i32, i32)) -> Option<Element> {
        UIA.with(|u| {
            let u = u.as_ref()?;
            let e = u.element_from_point(Point::new(p.0, p.1)).ok()?;
            describe(u, e)
        })
    }

    pub fn focused() -> Option<Element> {
        UIA.with(|u| {
            let u = u.as_ref()?;
            let e = u.get_focused_element().ok()?;
            describe(u, e)
        })
    }

    /// How many items are selected in the File Explorer window in front: its items view's own
    /// selection, read by UI Automation, so it holds with the status bar hidden.
    pub fn explorer_selected() -> Option<u64> {
        use uiautomation::patterns::UISelectionPattern;
        use uiautomation::types::{TreeScope, UIProperty};
        let hwnd = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
        if hwnd.is_null() {
            return None;
        }
        UIA.with(|u| {
            let u = u.as_ref()?;
            let window = u.element_from_handle((hwnd as isize).into()).ok()?;
            let view = u.create_property_condition(UIProperty::ClassName, "UIItemsView".into(), None).ok()?;
            let items = window.find_first(TreeScope::Descendants, &view).ok()?;
            let n = items.get_pattern::<UISelectionPattern>().ok()?.get_selection().ok()?.len();
            Some(n as u64)
        })
    }

    /// Windows' own text recognition (Windows 10 and later), on this computer.
    pub fn read(img: &image::RgbaImage) -> Option<String> {
        ocr(img).ok()
    }

    fn ocr(img: &image::RgbaImage) -> ::windows::core::Result<String> {
        use ::windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
        use ::windows::Media::Ocr::OcrEngine;
        use ::windows::Storage::Streams::DataWriter;
        // Small text reads better a little larger.
        let img = image::imageops::resize(img, img.width() * 2, img.height() * 2, image::imageops::FilterType::Triangle);
        let max = OcrEngine::MaxImageDimension().unwrap_or(2600);
        let img = if img.width() > max || img.height() > max {
            let s = max as f32 / img.width().max(img.height()) as f32;
            image::imageops::resize(&img, (img.width() as f32 * s) as u32, (img.height() as f32 * s) as u32, image::imageops::FilterType::Triangle)
        } else {
            img
        };
        let gray: Vec<u8> = img.pixels().map(|p| ((p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114) / 1000) as u8).collect();
        let writer = DataWriter::new()?;
        writer.WriteBytes(&gray)?;
        let buffer = writer.DetachBuffer()?;
        let bitmap = SoftwareBitmap::CreateCopyFromBuffer(&buffer, BitmapPixelFormat::Gray8, img.width() as i32, img.height() as i32)?;
        let engine = OcrEngine::TryCreateFromUserProfileLanguages()?;
        let result = engine.RecognizeAsync(&bitmap)?.join()?;
        let mut lines = vec![];
        for line in result.Lines()? {
            lines.push(line.Text()?.to_string_lossy());
        }
        Ok(lines.join("\n"))
    }
}


#[cfg(target_os = "macos")]
pub(crate) mod mac {
    //! The macOS accessibility interface (the permission Panoram already has to use the mouse
    //! and keyboard), and Apple's text recognition.
    use super::{Caption, Element, Role};
    use std::ffi::c_void;

    type CFTypeRef = *const c_void;
    type AXUIElementRef = *const c_void;

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXUIElementCreateSystemWide() -> AXUIElementRef;
        fn AXUIElementCopyElementAtPosition(app: AXUIElementRef, x: f32, y: f32, element: *mut AXUIElementRef) -> i32;
        fn AXUIElementCopyAttributeValue(element: AXUIElementRef, attribute: CFTypeRef, value: *mut CFTypeRef) -> i32;
        fn AXUIElementSetMessagingTimeout(element: AXUIElementRef, seconds: f32) -> i32;
        fn AXUIElementGetPid(element: AXUIElementRef, pid: *mut i32) -> i32;
        fn AXValueGetValue(value: CFTypeRef, kind: u32, out: *mut c_void) -> u8;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFStringCreateWithBytes(alloc: *const c_void, bytes: *const u8, len: isize, encoding: u32, external: u8) -> CFTypeRef;
        fn CFStringGetCString(s: CFTypeRef, buf: *mut u8, size: isize, encoding: u32) -> u8;
        fn CFStringGetLength(s: CFTypeRef) -> isize;
        fn CFGetTypeID(v: CFTypeRef) -> usize;
        fn CFStringGetTypeID() -> usize;
        fn CFRelease(v: CFTypeRef);
    }
    const UTF8: u32 = 0x0800_0100;
    const POINT: u32 = 1;
    const SIZE: u32 = 2;

    /// An owned Core Foundation object, released when dropped.
    pub(crate) struct Cf(pub(crate) CFTypeRef);
    impl Drop for Cf {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CFRelease(self.0) }
            }
        }
    }

    pub(crate) fn cfstr(s: &str) -> Cf {
        Cf(unsafe { CFStringCreateWithBytes(std::ptr::null(), s.as_ptr(), s.len() as isize, UTF8, 0) })
    }

    pub(crate) fn attr(e: &Cf, name: &str) -> Option<Cf> {
        let key = cfstr(name);
        let mut v: CFTypeRef = std::ptr::null();
        let err = unsafe { AXUIElementCopyAttributeValue(e.0, key.0, &mut v) };
        (err == 0 && !v.is_null()).then(|| Cf(v))
    }

    pub(crate) fn string(v: &Cf) -> Option<String> {
        unsafe {
            if CFGetTypeID(v.0) != CFStringGetTypeID() {
                return None;
            }
            let size = CFStringGetLength(v.0) * 4 + 1;
            let mut buf = vec![0u8; size.clamp(1, 4096) as usize];
            if CFStringGetCString(v.0, buf.as_mut_ptr(), buf.len() as isize, UTF8) == 0 {
                return None;
            }
            let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
            Some(String::from_utf8_lossy(&buf[..end]).into_owned())
        }
    }

    pub(crate) fn text(e: &Cf, name: &str) -> String {
        attr(e, name).and_then(|v| string(&v)).unwrap_or_default()
    }

    fn role_of(e: &Cf) -> Role {
        match text(e, "AXRole").as_str() {
            "AXTextField" | "AXTextArea" | "AXComboBox" | "AXSearchField" => Role::Field,
            "AXButton" | "AXLink" | "AXMenuItem" | "AXMenuButton" | "AXPopUpButton" | "AXImage" => Role::Action,
            "AXCheckBox" | "AXRadioButton" | "AXTabGroup" | "AXScrollBar" | "AXSlider" | "AXIncrementor" | "AXDisclosureTriangle"
            | "AXValueIndicator" | "AXSplitter" => Role::Inert,
            _ => Role::Other,
        }
    }

    fn text_of(e: &Cf, role: Role) -> String {
        let mut parts = vec![text(e, "AXTitle"), text(e, "AXDescription"), text(e, "AXHelp")];
        if role != Role::Field {
            parts.push(text(e, "AXValue"));
        }
        parts.retain(|p| !p.trim().is_empty());
        parts.join(" | ")
    }

    fn rect(e: &Cf) -> Option<[i32; 4]> {
        let (mut p, mut s) = ([0f64; 2], [0f64; 2]);
        let pos = attr(e, "AXPosition")?;
        let size = attr(e, "AXSize")?;
        unsafe {
            if AXValueGetValue(pos.0, POINT, p.as_mut_ptr() as *mut c_void) == 0 || AXValueGetValue(size.0, SIZE, s.as_mut_ptr() as *mut c_void) == 0 {
                return None;
            }
        }
        Some([p[0] as i32, p[1] as i32, (p[0] + s[0]) as i32, (p[1] + s[1]) as i32])
    }

    fn describe(e: Cf) -> Option<Element> {
        let mut pid = 0i32;
        unsafe { AXUIElementGetPid(e.0, &mut pid) };
        if pid as u32 == std::process::id() {
            return None;
        }
        let mut role = role_of(&e);
        let mut name = text_of(&e, role);
        let mut at = rect(&e);
        if role == Role::Other || role == Role::Action {
            let mut cur = e;
            for _ in 0..3 {
                let Some(parent) = attr(&cur, "AXParent") else { break };
                let r = role_of(&parent);
                if r == Role::Action {
                    let n = text_of(&parent, r);
                    if !n.is_empty() {
                        name = format!("{name} | {n}");
                    }
                    role = Role::Action;
                    at = rect(&parent).or(at);
                }
                if matches!(text(&parent, "AXRole").as_str(), "AXWindow" | "AXApplication" | "AXWebArea") {
                    break;
                }
                cur = parent;
            }
        }
        Some(Element { name: name.chars().take(400).collect(), role, rect: at })
    }

    pub(crate) fn system() -> Cf {
        let s = Cf(unsafe { AXUIElementCreateSystemWide() });
        unsafe { AXUIElementSetMessagingTimeout(s.0, 0.5) };
        s
    }

    pub fn element_at(p: (i32, i32)) -> Option<Element> {
        let sys = system();
        let mut e: AXUIElementRef = std::ptr::null();
        let err = unsafe { AXUIElementCopyElementAtPosition(sys.0, p.0 as f32, p.1 as f32, &mut e) };
        if err != 0 || e.is_null() {
            return None;
        }
        describe(Cf(e))
    }

    /// The window buttons, by their accessibility subrole.
    pub fn caption_at(p: (i32, i32)) -> Option<Caption> {
        let sys = system();
        let mut e: AXUIElementRef = std::ptr::null();
        let err = unsafe { AXUIElementCopyElementAtPosition(sys.0, p.0 as f32, p.1 as f32, &mut e) };
        if err != 0 || e.is_null() {
            return None;
        }
        let e = Cf(e);
        match text(&e, "AXSubrole").as_str() {
            "AXCloseButton" => Some(Caption::Close),
            "AXMinimizeButton" => Some(Caption::Minimize),
            "AXZoomButton" | "AXFullScreenButton" => Some(Caption::Maximize),
            _ => None,
        }
    }

    pub fn focused() -> Option<Element> {
        let sys = system();
        describe(attr(&sys, "AXFocusedUIElement")?)
    }

    #[link(name = "Vision", kind = "framework")]
    extern "C" {}

    /// Apple's text recognition (the Vision framework), on this computer.
    pub fn read(img: &image::RgbaImage) -> Option<String> {
        use objc2::rc::{autoreleasepool, Allocated, Retained};
        use objc2::runtime::AnyObject;
        use objc2::{class, msg_send};
        use objc2_foundation::{NSArray, NSData, NSDictionary, NSString};
        // Small text reads better a little larger.
        let big = image::imageops::resize(img, img.width() * 2, img.height() * 2, image::imageops::FilterType::Triangle);
        let mut png = Vec::new();
        big.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
        autoreleasepool(|_| unsafe {
            let data = NSData::with_bytes(&png);
            let a: Allocated<AnyObject> = msg_send![class!(VNRecognizeTextRequest), alloc];
            let request: Retained<AnyObject> = msg_send![a, init];
            // VNRequestTextRecognitionLevelAccurate: small button text needs it.
            let _: () = msg_send![&*request, setRecognitionLevel: 0isize];
            let _: () = msg_send![&*request, setUsesLanguageCorrection: false];
            let options = NSDictionary::<NSString, AnyObject>::new();
            let a: Allocated<AnyObject> = msg_send![class!(VNImageRequestHandler), alloc];
            let handler: Retained<AnyObject> = msg_send![a, initWithData: &*data, options: &*options];
            let requests = NSArray::from_retained_slice(&[request.clone()]);
            let ok: bool = msg_send![&*handler, performRequests: &*requests, error: std::ptr::null_mut::<*mut AnyObject>()];
            if !ok {
                return None;
            }
            let results: Option<Retained<NSArray<AnyObject>>> = msg_send![&*request, results];
            let results = results?;
            let mut lines = vec![];
            for i in 0..results.count() {
                let observation = results.objectAtIndex(i);
                let candidates: Retained<NSArray<AnyObject>> = msg_send![&*observation, topCandidates: 1usize];
                if let Some(best) = candidates.firstObject() {
                    let text: Retained<NSString> = msg_send![&*best, string];
                    lines.push(text.to_string());
                }
            }
            Some(lines.join("\n"))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up accessibility tree: (role, states, text, extents, children).
    struct Fake {
        nodes: Vec<(u32, u64, &'static str, [i32; 4], Vec<usize>)>,
        collection: bool,
    }

    impl Tree for Fake {
        type Node = usize;
        fn root(&self) -> usize {
            0
        }
        fn children(&self, n: &usize) -> Vec<usize> {
            self.nodes[*n].4.clone()
        }
        fn states(&self, n: &usize) -> u64 {
            self.nodes[*n].1
        }
        fn role(&self, n: &usize) -> u32 {
            self.nodes[*n].0
        }
        fn text(&self, n: &usize) -> String {
            self.nodes[*n].2.to_string()
        }
        fn extents(&self, n: &usize) -> Option<[i32; 4]> {
            Some(self.nodes[*n].3)
        }
        fn child_at(&self, n: &usize, p: (i32, i32)) -> Option<usize> {
            self.children(n).into_iter().find(|c| {
                let r = self.nodes[*c].3;
                p.0 >= r[0] && p.0 <= r[2] && p.1 >= r[1] && p.1 <= r[3]
            })
        }
        fn focused_in(&self, n: &usize) -> Option<usize> {
            if !self.collection {
                return None;
            }
            let mut stack = vec![*n];
            while let Some(c) = stack.pop() {
                if c != *n && self.states(&c) & FOCUSED != 0 {
                    return Some(c);
                }
                stack.extend(self.children(&c));
            }
            None
        }
    }

    /// A shop's page in the browser in front, behind a text editor in the back.
    fn shop(collection: bool) -> Fake {
        let all = [0, 0, 2000, 1200];
        Fake {
            collection,
            nodes: vec![
                (14, 0, "", all, vec![1, 3]),                               // 0 desktop
                (75, 0, "gedit", all, vec![2]),                             // 1 a program
                (23, 0, "notes.txt", all, vec![]),                          // 2 its window, in the back
                (75, 0, "Firefox", all, vec![4]),                           // 3 the browser
                (23, ACTIVE, "Checkout", all, vec![5]),                     // 4 its window, in front
                (95, 0, "Checkout - Example Store", all, vec![6, 8, 9]),    // 5 the page
                (43, FOCUSED, "", [900, 700, 1100, 744], vec![7]),          // 6 a button with no name
                (61, 0, "Place your order", [920, 710, 1080, 734], vec![]), // 7 the words in it
                (79, EDITABLE, "Coupon code", [100, 300, 400, 330], vec![]), // 8 a text box
                (7, 0, "Save my address", [100, 400, 300, 420], vec![]),     // 9 a checkbox
            ],
        }
    }

    #[test]
    fn reads_atspi_roles() {
        assert_eq!(atspi_role(43, false), Role::Action);
        assert_eq!(atspi_role(88, false), Role::Action);
        assert_eq!(atspi_role(79, false), Role::Field);
        assert_eq!(atspi_role(85, true), Role::Field);
        assert_eq!(atspi_role(7, false), Role::Inert);
        assert_eq!(atspi_role(37, false), Role::Inert);
        assert_eq!(atspi_role(61, false), Role::Other);
    }

    /// The words inside a button count as the button, as on Windows and the Mac.
    #[test]
    fn finds_the_control_at_a_point() {
        let t = shop(true);
        let e = atspi_at_point(&t, (1000, 720)).unwrap();
        assert_eq!(e.role, Role::Action);
        assert!(e.name.contains("Place your order"), "{}", e.name);
        assert_eq!(e.rect, Some([900, 700, 1100, 744]));
        assert_eq!(atspi_at_point(&t, (200, 315)).unwrap().role, Role::Field);
        assert_eq!(atspi_at_point(&t, (200, 410)).unwrap().role, Role::Inert);
        // Nothing there but the page itself.
        assert_eq!(atspi_at_point(&t, (1500, 100)).unwrap().role, Role::Other);
        // Off the window: couldn't read.
        assert!(atspi_at_point(&t, (5000, 5000)).is_none());
    }

    /// Coordinates that don't line up (some Wayland programs): couldn't read, never the wrong control.
    #[test]
    fn mismatched_coordinates_read_as_unread() {
        let mut t = shop(true);
        t.nodes[7].3 = [20, 10, 180, 34];
        t.nodes[6].4 = vec![7];
        // The page says the button is at the point, but the words it holds are elsewhere.
        struct Lying(Fake);
        impl Tree for Lying {
            type Node = usize;
            fn root(&self) -> usize { 0 }
            fn children(&self, n: &usize) -> Vec<usize> { self.0.children(n) }
            fn states(&self, n: &usize) -> u64 { self.0.states(n) }
            fn role(&self, n: &usize) -> u32 { self.0.role(n) }
            fn text(&self, n: &usize) -> String { self.0.text(n) }
            fn extents(&self, n: &usize) -> Option<[i32; 4]> { self.0.extents(n) }
            fn child_at(&self, n: &usize, _p: (i32, i32)) -> Option<usize> { self.0.children(n).first().copied() }
            fn focused_in(&self, n: &usize) -> Option<usize> { self.0.focused_in(n) }
        }
        let t = Lying(t);
        assert!(atspi_at_point(&t, (1000, 720)).is_none());
    }

    #[test]
    fn finds_the_focused_control() {
        for collection in [true, false] {
            let e = atspi_focused(&shop(collection)).unwrap();
            assert_eq!(e.role, Role::Action, "collection {collection}");
            assert_eq!(e.rect, Some([900, 700, 1100, 744]));
        }
        // No window active: couldn't read.
        let mut t = shop(true);
        t.nodes[4].1 = 0;
        assert!(atspi_focused(&t).is_none());
        assert!(atspi_at_point(&t, (1000, 720)).is_none());
    }

    /// A tab's × button reads as "Close tab", so closing the tab asks.
    #[test]
    fn a_tabs_close_button_is_close_tab() {
        let all = [0, 0, 2000, 1200];
        let t = Fake {
            collection: true,
            nodes: vec![
                (14, 0, "", all, vec![1]),
                (75, 0, "Firefox", all, vec![2]),
                (23, ACTIVE, "Inbox", all, vec![3]),
                (37, 0, "Inbox - Gmail", [0, 0, 240, 40], vec![4]),
                (43, 0, "Close", [210, 10, 230, 30], vec![]),
            ],
        };
        let e = atspi_at_point(&t, (220, 20)).unwrap();
        assert_eq!(e.name, "Close tab");
        assert_eq!(super::super::closes(&e.name), Some(super::super::What::CloseTab));
    }

    #[test]
    fn reads_tesseract_output() {
        assert_eq!(tesseract_lines("Place your order\n\n  Order total: $42.10 \n\u{c}"), "Place your order\nOrder total: $42.10");
        assert_eq!(tesseract_lines("\u{c}"), "");
    }
}
