//! Input that doesn't use your mouse. Windows has only one mouse cursor, so Panoram acts through
//! its own virtual touch screen and virtual pen instead (Windows synthetic pointer input), and
//! sends scrolls straight to the window under the point:
//!
//! - a plain left click is a touch tap;
//! - right-click is a pen tap with the pen's barrel button held;
//! - double/triple clicks and modifier clicks (ctrl+click…) are pen taps;
//! - drags and drawing are pen strokes;
//! - scrolling is a wheel message posted to the window under the point.
//!
//! Windows still parks the (hidden) cursor where the touch or pen went, so after each gesture
//! the cursor is put back where you left it. Anything these can't do (a middle click, hovering,
//! a scroll the window ignored) briefly borrows the real cursor instead (see hands.rs).

#[cfg(windows)]
mod imp {
    use std::time::Duration;
    use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
    use windows_sys::Win32::UI::Controls::{
        CreateSyntheticPointerDevice, DestroySyntheticPointerDevice, HSYNTHETICPOINTERDEVICE,
        POINTER_FEEDBACK_NONE, POINTER_TYPE_INFO,
    };
    use windows_sys::Win32::UI::Input::Pointer::{
        InjectSyntheticPointerInput, POINTER_FLAGS, POINTER_FLAG_DOWN, POINTER_FLAG_INCONTACT,
        POINTER_FLAG_INRANGE, POINTER_FLAG_UP, POINTER_FLAG_UPDATE, POINTER_PEN_INFO, POINTER_TOUCH_INFO,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, PostMessageW, SetCursorPos, WindowFromPoint, PEN_FLAG_BARREL, PEN_MASK_PRESSURE,
        PT_PEN, PT_TOUCH, TOUCH_MASK_CONTACTAREA, WM_MOUSEHWHEEL, WM_MOUSEWHEEL,
    };

    pub struct Touch {
        touch: HSYNTHETICPOINTERDEVICE,
        /// The virtual pen, if Windows let us make one.
        pen: Option<HSYNTHETICPOINTERDEVICE>,
    }

    // The device handles are only used from the thread that owns the Hands.
    unsafe impl Send for Touch {}

    const DOWN: POINTER_FLAGS = POINTER_FLAG_DOWN | POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT;
    const MOVE: POINTER_FLAGS = POINTER_FLAG_UPDATE | POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT;
    const HOVER: POINTER_FLAGS = POINTER_FLAG_UPDATE | POINTER_FLAG_INRANGE;
    const UP: POINTER_FLAGS = POINTER_FLAG_UP | POINTER_FLAG_INRANGE;
    /// The pen leaves the screen (no longer in range): without this Windows would keep it
    /// hovering, and the real mouse would stay ignored.
    const GONE: POINTER_FLAGS = POINTER_FLAG_UPDATE;

    impl Touch {
        /// None on Windows versions without synthetic pointer input (before 10 1809).
        pub fn new() -> Option<Touch> {
            if !crate::input_gate::allowed() {
                return None;
            }
            let touch = unsafe { CreateSyntheticPointerDevice(PT_TOUCH, 1, POINTER_FEEDBACK_NONE) };
            if touch == 0 as HSYNTHETICPOINTERDEVICE {
                return None;
            }
            let pen = unsafe { CreateSyntheticPointerDevice(PT_PEN, 1, POINTER_FEEDBACK_NONE) };
            let pen = (pen != 0 as HSYNTHETICPOINTERDEVICE).then_some(pen);
            Some(Touch { touch, pen })
        }

        pub fn has_pen(&self) -> bool {
            self.pen.is_some()
        }

        fn touch(&self, x: i32, y: i32, flags: POINTER_FLAGS) -> bool {
            if !crate::input_gate::allowed() {
                return false;
            }
            let mut info = POINTER_TYPE_INFO {
                r#type: PT_TOUCH,
                ..Default::default()
            };
            let mut t = POINTER_TOUCH_INFO::default();
            t.pointerInfo.pointerType = PT_TOUCH;
            t.pointerInfo.pointerId = 0;
            t.pointerInfo.pointerFlags = flags;
            t.pointerInfo.ptPixelLocation = POINT { x, y };
            t.touchMask = TOUCH_MASK_CONTACTAREA;
            t.rcContact = RECT {
                left: x - 2,
                top: y - 2,
                right: x + 2,
                bottom: y + 2,
            };
            info.Anonymous.touchInfo = t;
            unsafe { InjectSyntheticPointerInput(self.touch, &info, 1) != 0 }
        }

        fn pen(&self, x: i32, y: i32, flags: POINTER_FLAGS, barrel: bool) -> bool {
            if !crate::input_gate::allowed() {
                return false;
            }
            let Some(dev) = self.pen else { return false };
            let mut info = POINTER_TYPE_INFO {
                r#type: PT_PEN,
                ..Default::default()
            };
            let mut p = POINTER_PEN_INFO::default();
            p.pointerInfo.pointerType = PT_PEN;
            p.pointerInfo.pointerId = 0;
            p.pointerInfo.pointerFlags = flags;
            p.pointerInfo.ptPixelLocation = POINT { x, y };
            p.penFlags = if barrel { PEN_FLAG_BARREL } else { 0 };
            p.penMask = PEN_MASK_PRESSURE;
            p.pressure = if flags & POINTER_FLAG_INCONTACT != 0 { 512 } else { 0 };
            info.Anonymous.penInfo = p;
            unsafe { InjectSyntheticPointerInput(dev, &info, 1) != 0 }
        }

        /// One tap at physical screen pixel (x, y). Returns false if Windows refused it.
        pub fn tap(&self, x: i32, y: i32) -> bool {
            keep_cursor((x, y), || {
                if !self.touch(x, y, DOWN) {
                    return false;
                }
                sleep(30);
                self.touch(x, y, POINTER_FLAG_UP)
            })
        }

        /// `count` pen taps at (x, y) (a double or triple click), with the barrel button held for
        /// a right-click. Returns false if Windows refused the pen.
        pub fn pen_taps(&self, x: i32, y: i32, count: u32, barrel: bool) -> bool {
            if self.pen.is_none() {
                return false;
            }
            keep_cursor((x, y), || {
                let ok = (|| {
                    if !self.pen(x, y, HOVER, barrel) {
                        return false;
                    }
                    sleep(15);
                    for i in 0..count.max(1) {
                        if i > 0 {
                            sleep(60);
                        }
                        if !(self.pen(x, y, DOWN, barrel) && {
                            sleep(25);
                            self.pen(x, y, UP, barrel)
                        }) {
                            return false;
                        }
                    }
                    true
                })();
                sleep(15);
                self.pen(x, y, GONE, false);
                ok
            })
        }

        /// One pen stroke along `path` (physical pixels): a drag, or a line when drawing. Pauses
        /// `step_ms` between points so the app sees every one.
        pub fn pen_stroke(&self, path: &[(i32, i32)], step_ms: u64) -> bool {
            let (Some(&first), Some(&last)) = (path.first(), path.last()) else { return true };
            if self.pen.is_none() {
                return false;
            }
            keep_cursor(last, || {
                let ok = (|| {
                    if !self.pen(first.0, first.1, HOVER, false) {
                        return false;
                    }
                    sleep(20);
                    if !self.pen(first.0, first.1, DOWN, false) {
                        return false;
                    }
                    sleep(30);
                    for &(x, y) in &path[1..] {
                        self.pen(x, y, MOVE, false);
                        sleep(step_ms);
                    }
                    // A single-point stroke is a dot: nudge so the app sees a stroke.
                    if path.len() == 1 {
                        self.pen(first.0 + 1, first.1, MOVE, false);
                    }
                    sleep(30);
                    self.pen(last.0, last.1, UP, false)
                })();
                sleep(15);
                self.pen(last.0, last.1, GONE, false);
                ok
            })
        }

        /// Pen strokes one after another (drawing).
        pub fn pen_strokes(&self, paths: &[Vec<(i32, i32)>]) -> bool {
            for p in paths {
                if !self.pen_stroke(p, 3) {
                    return false;
                }
                sleep(15);
            }
            true
        }
    }

    impl Drop for Touch {
        fn drop(&mut self) {
            unsafe {
                DestroySyntheticPointerDevice(self.touch);
                if let Some(p) = self.pen {
                    DestroySyntheticPointerDevice(p);
                }
            }
        }
    }

    /// Scrolls the window under (x, y) by posting it wheel messages: no cursor involved. `notches`
    /// is signed (negative = up/left). Returns false if there's no window there to post to. Some
    /// windows ignore posted wheel messages; the caller checks whether anything moved.
    pub fn post_scroll(x: i32, y: i32, notches: i32, horizontal: bool) -> bool {
        if !crate::input_gate::allowed() {
            return false;
        }
        let hwnd: HWND = unsafe { WindowFromPoint(POINT { x, y }) };
        if hwnd.is_null() {
            return false;
        }
        // WM_MOUSEWHEEL: positive is away from the user (up); WM_MOUSEHWHEEL: positive is right.
        let msg = if horizontal { WM_MOUSEHWHEEL } else { WM_MOUSEWHEEL };
        let step: i32 = (if horizontal { 120 } else { -120 }) * notches.signum();
        let lparam = ((y as u16 as u32) << 16 | (x as u16 as u32)) as isize;
        for i in 0..notches.unsigned_abs() {
            if i > 0 {
                sleep(20);
            }
            let wparam = ((step as i16 as u16 as u32) << 16) as usize;
            if unsafe { PostMessageW(hwnd, msg, wparam, lparam) } == 0 {
                return false;
            }
        }
        true
    }

    /// Runs a touch or pen gesture that ends at `end`, then puts your cursor back: Windows parks
    /// the (hidden) cursor at the gesture's end a few ms after it. If you moved your mouse in the
    /// meantime, it's left where you moved it.
    fn keep_cursor(end: (i32, i32), gesture: impl FnOnce() -> bool) -> bool {
        let saved = cursor_pos();
        let ok = gesture();
        if let Some(saved) = saved.filter(|s| *s != end) {
            for _ in 0..20 {
                sleep(10);
                match cursor_pos() {
                    Some(p) if p == end => {
                        set_cursor_pos(saved);
                        break;
                    }
                    Some(p) if p != saved => break,
                    _ => {}
                }
            }
        }
        ok
    }

    fn sleep(ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }

    /// Where your mouse cursor is now (physical pixels).
    pub fn cursor_pos() -> Option<(i32, i32)> {
        let mut p = POINT { x: 0, y: 0 };
        (unsafe { GetCursorPos(&mut p) } != 0).then_some((p.x, p.y))
    }

    pub fn set_cursor_pos(p: (i32, i32)) {
        if !crate::input_gate::allowed() {
            return;
        }
        unsafe { SetCursorPos(p.0, p.1) };
    }
}

#[cfg(not(windows))]
mod imp {
    pub struct Touch;
    impl Touch {
        pub fn new() -> Option<Touch> {
            None
        }
        pub fn has_pen(&self) -> bool {
            false
        }
        pub fn tap(&self, _x: i32, _y: i32) -> bool {
            false
        }
        pub fn pen_taps(&self, _x: i32, _y: i32, _count: u32, _barrel: bool) -> bool {
            false
        }
        pub fn pen_stroke(&self, _path: &[(i32, i32)], _step_ms: u64) -> bool {
            false
        }
        pub fn pen_strokes(&self, _paths: &[Vec<(i32, i32)>]) -> bool {
            false
        }
    }
    pub fn post_scroll(_x: i32, _y: i32, _notches: i32, _horizontal: bool) -> bool {
        false
    }
    pub fn cursor_pos() -> Option<(i32, i32)> {
        None
    }
    pub fn set_cursor_pos(_p: (i32, i32)) {}
}

pub use imp::*;
