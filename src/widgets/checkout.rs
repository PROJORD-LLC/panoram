//! The checkout widget: a service's own checkout shown inside the bubble (plan part O): for now Projord's, for a plan or
//! credit pack. It's accounts.projord.com/checkout, a small page holding Stripe's embedded payment
//! form (projord-accounts, worker/billing.js and site/src/plans.js); the same page opens in the
//! browser where there's no web view. It's the one part of the bar that can be clicked and typed in,
//! because a card number can't safely be said aloud (approved by the owner, Dec 21, 2026).
//!
//! The bubble grows to make room ([`Room`], placed by bar_media.rs) and the checkout page sits in that room, in the
//! system's own web view (WebView2 on Windows) in a window of its own on top of the bar. Like the
//! bar, it's kept out of screenshots, so the AI never sees what's typed into it. It stays until
//! the payment is done, the person cancels on the page, or they ask Pano to close it.
//!
//! macOS and Linux: the checkout opens in the browser instead, until those systems' web views are
//! added (WKWebView and WebKitGTK; wry, used here, supports both).

use super::{At, Kind, Widget};
use crate::bar_style::{CHECKOUT_H, CHECKOUT_W};
use crate::ui_state::UiHandle;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// The checkout's room in the bubble: bar_style's CHECKOUT_W x CHECKOUT_H, PAD in from the
/// bubble's edge like every other widget. Drawn clear, so
/// the checkout's own window shows there and takes the clicks and typing.
pub struct Room {
    pub dpi: f32,
}

impl Widget for Room {
    fn kind(&self) -> Kind {
        Kind::Checkout
    }

    fn size(&self) -> (f32, f32) {
        (CHECKOUT_W * self.dpi, CHECKOUT_H * self.dpi)
    }

    /// Nothing: the room stays clear for the checkout's window.
    fn paint(&self, _x: f32, _y: f32, _at: &At, _c: &mut [f32; 3], _a: &mut f32, _k: f32) {}

    fn moving(&self, _reduce: bool) -> bool {
        false
    }
}

/// Where Projord's checkout page goes when it's done: paid (the form finished, or the bank's page
/// came back and Stripe says it's complete), or cancelled (Cancel on the page, or leaving Stripe's
/// confirm page for a plan switch). projord-accounts, site/src/plans.js `checkoutPageView`.
const DONE: &str = "https://accounts.projord.com/plans?checkout=success";
const CANCELLED: &str = "https://accounts.projord.com/plans?checkout=cancelled";

struct Open {
    /// Where the bar has made room for it, in screen pixels (None until it has).
    rect: Option<(i32, i32, i32, i32)>,
    closed: Arc<AtomicBool>,
}

static OPEN: Mutex<Option<Open>> = Mutex::new(None);
static TALK: Mutex<Option<(UiHandle, crate::voice::Speak)>> = Mutex::new(None);

/// Where Pano reports how a checkout ended (engine.rs, once at start).
pub fn set_voice(ui: &UiHandle, speak: &crate::voice::Speak) {
    if let Ok(mut t) = TALK.lock() {
        *t = Some((ui.clone(), speak.clone()));
    }
}

fn say(line: &str, success: bool) {
    if let Some((ui, speak)) = TALK.lock().ok().and_then(|t| t.clone()) {
        if success {
            ui.success(line.to_string());
        } else {
            ui.message(line.to_string());
        }
        let _ = speak.send(line.to_string());
    }
}

/// Whether a checkout is up (the bar keeps its room and stays open meanwhile).
pub fn is_open() -> bool {
    OPEN.lock().map(|o| o.is_some()).unwrap_or(false)
}

/// Opens or closes the checkout's room without a checkout window (pictures of the bar).
#[cfg(test)]
pub(crate) fn open_for_test(on: bool) {
    if let Ok(mut o) = OPEN.lock() {
        *o = on.then(|| Open { rect: None, closed: Arc::new(AtomicBool::new(false)) });
    }
}

/// The bar made room for it here (screen pixels), or None while the bar is moving.
pub fn place(rect: Option<(i32, i32, i32, i32)>) {
    let moved = OPEN.lock().is_ok_and(|mut o| match o.as_mut() {
        Some(o) if o.rect != rect => {
            o.rect = rect;
            true
        }
        _ => false,
    });
    if moved {
        nudge();
    }
}

/// Wakes the checkout's window to look at what changed: its room, or closing.
fn nudge() {
    #[cfg(windows)]
    imp::nudge();
}

/// Where the checkout is on screen: x, y, width and height in screen pixels.
pub(crate) fn rect() -> Option<(i32, i32, i32, i32)> {
    OPEN.lock().ok()?.as_ref()?.rect
}

/// Closes it ("close the checkout", or the payment is done).
pub fn close() -> bool {
    let was = OPEN.lock().ok().and_then(|mut o| o.take());
    if let Some(o) = &was {
        o.closed.store(true, Ordering::SeqCst);
        nudge();
    }
    crate::overlay::wake();
    was.is_some()
}

/// Opens `url` (Projord's checkout page, or Stripe's confirm page for a plan switch) in the bubble.
pub fn open(url: &str) {
    close();
    if !cfg!(windows) {
        crate::connect::open_page(url);
        return;
    }
    let closed = Arc::new(AtomicBool::new(false));
    if let Ok(mut o) = OPEN.lock() {
        *o = Some(Open { rect: None, closed: closed.clone() });
    }
    crate::overlay::wake();
    #[cfg(windows)]
    {
        let url = url.to_string();
        let _ = std::thread::Builder::new().name("checkout".into()).spawn(move || {
            if let Err(e) = imp::run(&url, &closed) {
                crate::logs::append("checkout", &format!("web view: {e:#}"));
                // No web view on this computer: the browser instead.
                close();
                crate::connect::open_page(&url);
            }
        });
    }
}

/// What a page the checkout went to means: Some(true) paid, Some(false) cancelled.
pub fn finished(url: &str) -> Option<bool> {
    if url.starts_with(DONE) { // gate: compares an address
        Some(true)
    } else if url.starts_with(CANCELLED) { // gate: compares an address
        Some(false)
    } else {
        None
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use anyhow::{anyhow, Result};
    use raw_window_handle::{HandleError, HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle};
    use std::num::NonZeroIsize;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::HBRUSH;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    struct Win(HWND);

    /// The checkout's window while it's up, for [`nudge`].
    static WINDOW: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

    /// Posts the window a message, so its loop wakes and looks again.
    pub fn nudge() {
        let h = WINDOW.load(Ordering::SeqCst);
        if h != 0 {
            unsafe { PostMessageW(h as HWND, WM_APP, 0, 0) };
        }
    }

    impl HasWindowHandle for Win {
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            let h = Win32WindowHandle::new(NonZeroIsize::new(self.0 as isize).ok_or(HandleError::Unavailable)?);
            // SAFETY: the window lives as long as `Win`, on this thread.
            Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(h)) })
        }
    }

    unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        if m == WM_CLOSE {
            super::close();
            return 0;
        }
        DefWindowProcW(h, m, w, l)
    }

    pub fn run(url: &str, closed: &AtomicBool) -> Result<()> {
        unsafe {
            let class: Vec<u16> = "PanoramCheckout\0".encode_utf16().collect();
            let inst = GetModuleHandleW(std::ptr::null());
            let wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: inst,
                hIcon: std::ptr::null_mut(),
                hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
                hbrBackground: std::ptr::null_mut::<core::ffi::c_void>() as HBRUSH,
                lpszMenuName: std::ptr::null(),
                lpszClassName: class.as_ptr(),
            };
            RegisterClassW(&wc);
            let title: Vec<u16> = "Checkout\0".encode_utf16().collect();
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                class.as_ptr(),
                title.as_ptr(),
                WS_POPUP | WS_CLIPCHILDREN,
                0,
                0,
                10,
                10,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                inst,
                std::ptr::null(),
            );
            if hwnd.is_null() {
                return Err(anyhow!("couldn't make the checkout's window"));
            }
            // Out of screenshots, like the bar: the AI never sees the card form.
            // In a Remote Desktop session it stays in them and redact.rs blanks it instead.
            crate::screen::left_out::add(hwnd as isize);
            let win = Win(hwnd);
            let outcome: Arc<Mutex<Option<bool>>> = Arc::new(Mutex::new(None));
            let seen = outcome.clone();
            let view = wry::WebViewBuilder::new()
                .with_url(url)
                .with_bounds(wry::Rect { position: wry::dpi::PhysicalPosition::new(0, 0).into(), size: wry::dpi::PhysicalSize::new(10u32, 10u32).into() })
                // Leaving the checkout for Projord's "done" page closes it. A bank's own page
                // (some payment methods) loads here too and comes back to the checkout page.
                .with_navigation_handler(move |to| match super::finished(&to) {
                    Some(paid) => {
                        if let Ok(mut s) = seen.lock() {
                            *s = Some(paid);
                        }
                        false
                    }
                    None => true,
                })
                // Links that open a new window (Stripe's terms, its privacy page) go to the browser.
                .with_new_window_req_handler(|to, _| {
                    if to.starts_with("https://") {
                        crate::connect::open_page(&to);
                    }
                    wry::NewWindowResponse::Deny
                })
                .build_as_child(&win)
                .map_err(|e| anyhow!("{e}"))?;
            let mut shown: Option<(i32, i32, i32, i32)> = None;
            let mut msg: MSG = std::mem::zeroed();
            WINDOW.store(hwnd as isize, Ordering::SeqCst);
            loop {
                if closed.load(Ordering::SeqCst) {
                    break;
                }
                if let Some(paid) = outcome.lock().ok().and_then(|mut o| o.take()) {
                    super::close();
                    if paid {
                        super::say("Payment done. Thank you! It can take a minute to show on your account.", true);
                    } else {
                        super::say("Okay, the checkout's closed and nothing was bought.", false);
                    }
                    break;
                }
                let want = super::rect();
                if want != shown {
                    match want {
                        Some((x, y, w, h)) => {
                            SetWindowPos(hwnd, HWND_TOPMOST, x, y, w, h, SWP_SHOWWINDOW);
                            let _ = view.set_bounds(wry::Rect {
                                position: wry::dpi::PhysicalPosition::new(0, 0).into(),
                                size: wry::dpi::PhysicalSize::new(w.max(1) as u32, h.max(1) as u32).into(),
                            });
                            if shown.is_none() {
                                SetForegroundWindow(hwnd);
                            }
                        }
                        None => {
                            ShowWindow(hwnd, SW_HIDE);
                        }
                    }
                    shown = want;
                }
                // Asleep until a message comes: the web view's own (a page loaded, a key typed),
                // or a nudge (a new room, closing).
                if GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) <= 0 {
                    break;
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
                while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            WINDOW.store(0, Ordering::SeqCst);
            drop(view);
            DestroyWindow(hwnd);
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_when_its_done() {
        assert_eq!(finished("https://accounts.projord.com/plans?checkout=success"), Some(true));
        assert_eq!(finished("https://accounts.projord.com/plans?checkout=cancelled"), Some(false));
        assert_eq!(finished("https://checkout.stripe.com/c/pay/cs_123"), None);
        // The checkout page itself, before and after a bank's page: still open.
        assert_eq!(finished("https://accounts.projord.com/checkout#key=pk_test_1&secret=cs_test_1_secret_2"), None);
        assert_eq!(finished("https://accounts.projord.com/checkout?session_id=cs_test_1"), None);
    }
}
