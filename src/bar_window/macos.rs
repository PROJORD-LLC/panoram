//! macOS: the bar in a borderless, non-activating panel (clicking it never takes the focus from
//! the app you're in), at the status-bar level, on every Space and over full-screen apps, left out
//! of Mission Control and the window cycle. It lets clicks through except while the pointer is on
//! the bar. Its pixels are a layer's contents, set from the bar's own drawing.
//!
//! AppKit wants windows changed on the main thread, which runs Panoram's (hidden) eframe window,
//! so the bar's thread draws and hands each change to the main thread through Grand Central
//! Dispatch, latest wins: a slow main thread skips frames rather than queueing them.
//!
//! Left out of Panoram's own screen pictures with `sharingType = none`: the capture Panoram uses
//! (xcap's CGWindowListCreateImage) honours it. ScreenCaptureKit, which other apps' screen sharing
//! uses on macOS 15 and later, doesn't: the bar shows in their recordings, as any window does.

use super::Mouse;
use crate::overlay::Area;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSCursor, NSPanel, NSScreen, NSStatusWindowLevel, NSWindowCollectionBehavior,
    NSWindowSharingType, NSWindowStyleMask, NSWorkspace,
};
use objc2_core_foundation::{CFData, CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGEvent, CGEventSource,
    CGEventSourceStateID, CGImage, CGMouseButton, CGWindowImageOption, CGWindowListOption,
};
use objc2_quartz_core::CATransaction;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc;
use std::sync::Mutex;
use std::time::Duration;

/// The screen, as the main thread last saw it.
#[derive(Clone, Copy)]
struct Screen {
    /// Backing pixels per point on the main screen.
    scale: f64,
    /// The main screen's height in points (to turn top-left positions into AppKit's bottom-left).
    height: f64,
    /// Its visible frame (without the menu bar and the Dock), in AppKit's points.
    visible: CGRect,
    reduce_motion: bool,
}

/// One change for the main thread to make. Newer changes replace older ones not yet made.
#[derive(Default)]
struct Pending {
    /// The new picture, where it goes (AppKit points), and its pixels per point.
    frame: Option<(CFRetained<CGImage>, CGRect, f64)>,
    visible: Option<bool>,
    ignore_mouse: Option<bool>,
    hand: Option<bool>,
    raise: bool,
    close: bool,
}

/// Changes waiting, by window.
static PENDING: Mutex<BTreeMap<u32, Pending>> = Mutex::new(BTreeMap::new());
/// The next window's number.
static NEXT: AtomicU32 = AtomicU32::new(1);
/// A main-thread turn is already on its way, so another isn't needed.
static SCHEDULED: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// The panels (the bar, the pointer), on the main thread only.
    static PANELS: RefCell<BTreeMap<u32, Retained<NSPanel>>> = const { RefCell::new(BTreeMap::new()) };
}

fn post(id: u32, change: impl FnOnce(&mut Pending)) {
    if let Ok(mut p) = PENDING.lock() {
        change(p.entry(id).or_default());
    }
    if !SCHEDULED.swap(true, Ordering::AcqRel) {
        dispatch2::DispatchQueue::main().exec_async(apply);
    }
}

/// On the main thread: makes the latest changes.
fn apply() {
    SCHEDULED.store(false, Ordering::Release);
    let Some(all) = PENDING.lock().ok().map(|mut p| std::mem::take(&mut *p)) else { return };
    if MainThreadMarker::new().is_none() {
        return;
    }
    for (id, p) in all {
        apply_one(id, p);
    }
}

fn apply_one(id: u32, p: Pending) {
    PANELS.with(|cell| {
        let mut cell = cell.borrow_mut();
        let Some(panel) = cell.get(&id) else { return };
        if let Some(ignore) = p.ignore_mouse {
            panel.setIgnoresMouseEvents(ignore);
        }
        if let Some(hand) = p.hand {
            if hand {
                NSCursor::pointingHandCursor().set();
            } else {
                NSCursor::arrowCursor().set();
            }
        }
        if let Some((image, rect, scale)) = &p.frame {
            if panel.frame() != rect_ns(*rect) {
                panel.setFrame_display(rect_ns(*rect), false);
            }
            if let Some(view) = panel.contentView() {
                if let Some(layer) = view.layer() {
                    CATransaction::begin();
                    CATransaction::setDisableActions(true);
                    // SAFETY: a CGImage is a valid layer contents object.
                    let obj: &AnyObject = unsafe { &*(&**image as *const CGImage as *const AnyObject) };
                    unsafe { layer.setContents(Some(obj)) };
                    layer.setContentsScale(*scale);
                    CATransaction::commit();
                }
            }
        }
        match p.visible {
            Some(true) => panel.orderFrontRegardless(),
            Some(false) => panel.orderOut(None),
            None if p.raise => panel.orderFrontRegardless(),
            None => {}
        }
        if p.close {
            panel.orderOut(None);
            cell.remove(&id);
        }
    });
}

fn rect_ns(r: CGRect) -> objc2_foundation::NSRect {
    objc2_foundation::NSRect::new(
        objc2_foundation::NSPoint::new(r.origin.x, r.origin.y),
        objc2_foundation::NSSize::new(r.size.width, r.size.height),
    )
}

/// The main screen (the one with the menu bar), on the main thread.
fn screen(mtm: MainThreadMarker) -> Option<Screen> {
    let screens = NSScreen::screens(mtm);
    let main = screens.firstObject()?;
    let f = main.frame();
    let v = main.visibleFrame();
    Some(Screen {
        scale: main.backingScaleFactor().max(1.0),
        height: f.size.height,
        visible: CGRect::new(CGPoint::new(v.origin.x, v.origin.y), CGSize::new(v.size.width, v.size.height)),
        reduce_motion: NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion(),
    })
}

/// Runs `f` on the main thread and waits for its answer, up to `wait`.
fn on_main<T: Send + 'static>(wait: Duration, f: impl FnOnce(MainThreadMarker) -> T + Send + 'static) -> Option<T> {
    if let Some(mtm) = MainThreadMarker::new() {
        return Some(f(mtm));
    }
    let (tx, rx) = mpsc::channel();
    dispatch2::DispatchQueue::main().exec_async(move || {
        if let Some(mtm) = MainThreadMarker::new() {
            let _ = tx.send(f(mtm));
        }
    });
    rx.recv_timeout(wait).ok()
}

/// Makes the panel (on the main thread). Returns its window number.
fn make_panel(mtm: MainThreadMarker, id: u32) -> isize {
    let style = NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel;
    let rect = objc2_foundation::NSRect::new(objc2_foundation::NSPoint::new(0.0, 0.0), objc2_foundation::NSSize::new(1.0, 1.0));
    let panel = NSPanel::initWithContentRect_styleMask_backing_defer(NSPanel::alloc(mtm), rect, style, NSBackingStoreType::Buffered, false);
    unsafe { panel.setReleasedWhenClosed(false) };
    panel.setOpaque(false);
    panel.setBackgroundColor(Some(&NSColor::clearColor()));
    panel.setHasShadow(false);
    // Above other apps' windows and full-screen apps, on every Space, out of Mission Control and
    // the window cycle.
    panel.setLevel(NSStatusWindowLevel);
    panel.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary
            | NSWindowCollectionBehavior::IgnoresCycle,
    );
    // Panels hide when their app isn't in front; this one stays.
    panel.setHidesOnDeactivate(false);
    panel.setCanHide(false);
    panel.setFloatingPanel(true);
    panel.setBecomesKeyOnlyIfNeeded(true);
    panel.setIgnoresMouseEvents(true);
    panel.setSharingType(NSWindowSharingType::None);
    if let Some(view) = panel.contentView() {
        view.setWantsLayer(true);
    }
    let number = panel.windowNumber();
    PANELS.with(|p| p.borrow_mut().insert(id, panel));
    number
}

/// For `--bar-check`: lets the main thread make the bar's changes for `secs`.
pub fn pump(secs: f64) {
    objc2_core_foundation::CFRunLoop::run_in_mode(unsafe { objc2_core_foundation::kCFRunLoopDefaultMode }, secs, false);
}

/// For `--bar-check`: where the bar's panel is showing, if it is (AppKit points).
pub fn shown_now() -> Option<String> {
    PANELS.with(|p| p.borrow().values().find(|p| p.isVisible()).map(|p| format!("{:?}", p.frame())))
}

/// For `--bar-check`, which runs without the rest of Panoram: an app for the panel to belong to.
pub fn prepare() {
    if let Some(mtm) = MainThreadMarker::new() {
        let app = objc2_app_kit::NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(objc2_app_kit::NSApplicationActivationPolicy::Accessory);
        app.finishLaunching();
    }
}

pub struct Window {
    /// Which panel (the bar and the pointer each have one).
    id: u32,
    screen: Screen,
    /// The panel's number, to read the screen below it.
    number: isize,
    space: CFRetained<CGColorSpace>,
    hand: bool,
    shown: bool,
}

impl Window {
    pub fn open() -> Result<Window, String> {
        // Waits for the main thread, which may still be starting the app.
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let (number, screen) = on_main(Duration::from_secs(30), move |mtm| (make_panel(mtm, id), screen(mtm)))
            .ok_or("the main thread didn't answer")?;
        let screen = screen.ok_or("no screen")?;
        let space = CGColorSpace::with_name(Some(unsafe { objc2_core_graphics::kCGColorSpaceSRGB }))
            .or_else(CGColorSpace::new_device_rgb)
            .ok_or("no colour space")?;
        Ok(Window { id, screen, number, space, hand: false, shown: false })
    }

    pub fn scale(&self) -> f32 {
        self.screen.scale as f32
    }

    /// The main screen's visible area, in the bar's pixels (top-left origin).
    pub fn area(&mut self) -> Area {
        if let Some(Some(s)) = on_main(Duration::from_secs(1), screen) {
            self.screen = s;
        }
        let s = self.screen;
        let v = s.visible;
        let top = s.height - (v.origin.y + v.size.height);
        Area {
            l: (v.origin.x * s.scale) as f32,
            t: (top * s.scale) as f32,
            r: ((v.origin.x + v.size.width) * s.scale) as f32,
            b: ((top + v.size.height) * s.scale) as f32,
        }
    }

    /// Accessibility's "Reduce motion", as last seen by [`Window::area`].
    pub fn reduce_motion(&mut self) -> bool {
        self.screen.reduce_motion
    }

    /// Where the pointer is (the bar's pixels), and whether the left button is down.
    pub fn pointer(&mut self) -> (f32, f32, bool) {
        let s = self.screen.scale;
        let at = CGEvent::new(None).map(|e| CGEvent::location(Some(&e)));
        let down = CGEventSource::button_state(CGEventSourceStateID::CombinedSessionState, CGMouseButton::Left);
        match at {
            Some(p) => ((p.x * s) as f32, (p.y * s) as f32, down),
            None => (-1e6, -1e6, false),
        }
    }

    pub fn mouse(&self) -> Mouse {
        Mouse::WhenOver
    }

    pub fn take_mouse(&mut self, rect: Option<(i32, i32, i32, i32)>, hot: bool) {
        let hand = (hot != self.hand).then_some(hot);
        self.hand = hot;
        post(self.id, |p| {
            p.ignore_mouse = Some(rect.is_none());
            if hand.is_some() {
                p.hand = hand;
            }
        });
    }

    /// The panel's level and collection behaviour keep it on top; nothing to watch for.
    pub fn front_changed(&mut self) -> bool {
        false
    }

    pub fn reads_behind_itself(&self) -> bool {
        true
    }

    /// Reads the screen below the bar at (`x`, `y`), `w` x `h` (the bar's pixels), as BGRA.
    /// Only once Panoram may record the screen (it never asks for that here). Returns the bytes
    /// per row.
    #[allow(deprecated)]
    pub fn read_behind(&mut self, x: i32, y: i32, w: usize, h: usize, out: &mut Vec<u8>) -> Option<usize> {
        if !objc2_core_graphics::CGPreflightScreenCaptureAccess() {
            return None;
        }
        let s = self.screen.scale;
        let rect = CGRect::new(CGPoint::new(x as f64 / s, y as f64 / s), CGSize::new(w as f64 / s, h as f64 / s));
        let img = objc2_core_graphics::CGWindowListCreateImage(
            rect,
            CGWindowListOption::OptionOnScreenBelowWindow,
            self.number as u32,
            CGWindowImageOption::BestResolution,
        )?;
        let (iw, ih) = (CGImage::width(Some(&img)), CGImage::height(Some(&img)));
        let stride = CGImage::bytes_per_row(Some(&img));
        let data = CGDataProvider::data(CGImage::data_provider(Some(&img)).as_deref())?;
        let bytes = data.to_vec();
        if iw == 0 || ih == 0 || bytes.len() < stride * ih {
            return None;
        }
        // At the bar's pixels (the picture may come at another scale).
        out.clear();
        out.resize(w * h * 4, 0);
        for j in 0..h {
            let sj = (j * ih / h).min(ih - 1);
            for i in 0..w {
                let si = (i * iw / w).min(iw - 1);
                let (o, k) = ((j * w + i) * 4, sj * stride + si * 4);
                out[o..o + 4].copy_from_slice(&bytes[k..k + 4]);
            }
        }
        Some(w * 4)
    }

    pub fn raise(&mut self) {
        post(self.id, |p| p.raise = true);
    }

    /// Shows `frame` (premultiplied BGRA, `w` x `h`) with its top left at (`x`, `y`).
    pub fn show(&mut self, frame: &[u8], w: usize, h: usize, x: i32, y: i32) {
        let s = self.screen.scale;
        let data = CFData::from_bytes(frame);
        let Some(provider) = CGDataProvider::with_cf_data(Some(&data)) else { return };
        // Premultiplied alpha first, 32-bit little-endian: B, G, R, A in memory.
        let info = CGBitmapInfo(2 | (2 << 12));
        let image = unsafe {
            CGImage::new(w, h, 8, 32, w * 4, Some(&self.space), info, Some(&provider), std::ptr::null(), false, CGColorRenderingIntent::RenderingIntentDefault)
        };
        let Some(image) = image else { return };
        let rect = CGRect::new(
            CGPoint::new(x as f64 / s, self.screen.height - (y as f64 + h as f64) / s),
            CGSize::new(w as f64 / s, h as f64 / s),
        );
        let appear = !std::mem::replace(&mut self.shown, true);
        post(self.id, |p| {
            p.frame = Some((image, rect, s));
            if appear {
                p.visible = Some(true);
            }
        });
    }

    pub fn hide(&mut self) {
        self.shown = false;
        post(self.id, |p| {
            p.frame = None;
            p.visible = Some(false);
        });
    }

    /// For `--bar-check` (on the main thread): the panel is shown where asked, lets clicks
    /// through, and is left out of the screen picture Panoram takes, while the same picture
    /// shows it once it's allowed to be captured (so the check can tell the two apart).
    #[allow(deprecated)]
    pub fn verify(&mut self, frame: &[u8], w: usize, h: usize, x: i32, y: i32, notes: &mut Vec<String>) -> Result<(), String> {
        let mtm = MainThreadMarker::new().ok_or("--bar-check runs on the main thread")?;
        let _ = mtm;
        let pump = |secs: f64| {
            objc2_core_foundation::CFRunLoop::run_in_mode(unsafe { objc2_core_foundation::kCFRunLoopDefaultMode }, secs, false);
        };
        pump(0.6);
        let s = self.screen.scale;
        let want = rect_ns(CGRect::new(
            CGPoint::new(x as f64 / s, self.screen.height - (y as f64 + h as f64) / s),
            CGSize::new(w as f64 / s, h as f64 / s),
        ));
        let (visible, at, ignores, sharing) = PANELS.with(|p| {
            p.borrow().get(&self.id).map(|p| (p.isVisible(), p.frame(), p.ignoresMouseEvents(), p.sharingType()))
        })
        .ok_or("no panel")?;
        if !visible {
            return Err("the panel isn't visible".into());
        }
        if (at.origin.x - want.origin.x).abs() > 1.0 || (at.origin.y - want.origin.y).abs() > 1.0 || (at.size.width - want.size.width).abs() > 1.0 {
            return Err(format!("the panel is at {at:?}, not {want:?}"));
        }
        if !ignores {
            return Err("the panel takes clicks while it should let them through".into());
        }
        if sharing != NSWindowSharingType::None {
            return Err("the panel can be captured".into());
        }
        notes.push(format!("panel visible at {:?}, letting clicks through, sharing type none", at));
        // Panoram's own screen picture: the call xcap makes.
        let shoot = || -> Option<Vec<u8>> {
            let rect = CGRect::new(CGPoint::new(x as f64 / s, y as f64 / s), CGSize::new(w as f64 / s, h as f64 / s));
            let img = objc2_core_graphics::CGWindowListCreateImage(rect, CGWindowListOption::OptionOnScreenOnly, 0, CGWindowImageOption::BestResolution)?;
            let (iw, ih, stride) = (CGImage::width(Some(&img)), CGImage::height(Some(&img)), CGImage::bytes_per_row(Some(&img)));
            let bytes = CGDataProvider::data(CGImage::data_provider(Some(&img)).as_deref())?.to_vec();
            let mut out = vec![0u8; w * h * 4];
            for j in 0..h {
                for i in 0..w {
                    let k = (j * ih / h).min(ih.saturating_sub(1)) * stride + (i * iw / w).min(iw.saturating_sub(1)) * 4;
                    if k + 4 <= bytes.len() {
                        out[(j * w + i) * 4..][..4].copy_from_slice(&bytes[k..k + 4]);
                    }
                }
            }
            Some(out)
        };
        let hidden = shoot().and_then(|shot| super::distance(frame, w, h, &shot, w * 4));
        PANELS.with(|p| {
            if let Some(p) = p.borrow().get(&self.id) {
                p.setSharingType(NSWindowSharingType::ReadOnly);
            }
        });
        pump(0.4);
        let shown = shoot().and_then(|shot| super::distance(frame, w, h, &shot, w * 4));
        PANELS.with(|p| {
            if let Some(p) = p.borrow().get(&self.id) {
                p.setSharingType(NSWindowSharingType::None);
            }
        });
        notes.push(format!(
            "screen picture vs the bar: {hidden:?} with sharing none, {shown:?} when allowed (0 is identical); screen recording allowed: {}",
            objc2_core_graphics::CGPreflightScreenCaptureAccess()
        ));
        match (hidden, shown) {
            (Some(hd), Some(sd)) if sd < 12.0 && hd > 12.0 => {
                notes.push("left out of Panoram's screen pictures".into());
                Ok(())
            }
            (Some(hd), Some(sd)) if sd < 12.0 && hd <= 12.0 => Err("the bar shows in Panoram's own screen picture".into()),
            _ => {
                notes.push("couldn't take a screen picture that shows the panel here, so leaving it out wasn't tested".into());
                Ok(())
            }
        }
    }

    pub fn close(self) {
        post(self.id, |p| p.close = true);
    }
}
