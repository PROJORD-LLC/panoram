//! Clicks that don't use your mouse: Panoram taps through its own virtual touch device
//! (Windows synthetic pointer input), so a click lands where the AI aimed even while you keep
//! moving your own mouse. Actions that need a real mouse (scrolling, right-click, dragging,
//! hovering) briefly borrow the cursor instead and then put it back where you left it.

#[cfg(windows)]
mod imp {
    use std::time::Duration;
    use windows_sys::Win32::Foundation::{POINT, RECT};
    use windows_sys::Win32::UI::Controls::{
        CreateSyntheticPointerDevice, DestroySyntheticPointerDevice, HSYNTHETICPOINTERDEVICE,
        POINTER_FEEDBACK_NONE, POINTER_TYPE_INFO,
    };
    use windows_sys::Win32::UI::Input::Pointer::{
        InjectSyntheticPointerInput, POINTER_FLAGS, POINTER_FLAG_DOWN, POINTER_FLAG_INCONTACT,
        POINTER_FLAG_INRANGE, POINTER_FLAG_UP, POINTER_TOUCH_INFO,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, SetCursorPos, PT_TOUCH, TOUCH_MASK_CONTACTAREA,
    };

    pub struct Touch(HSYNTHETICPOINTERDEVICE);

    // The device handle is only used from the thread that owns the Hands.
    unsafe impl Send for Touch {}

    impl Touch {
        /// None on Windows versions without synthetic pointer input (before 10 1809).
        pub fn new() -> Option<Touch> {
            let h = unsafe { CreateSyntheticPointerDevice(PT_TOUCH, 1, POINTER_FEEDBACK_NONE) };
            (h != 0 as HSYNTHETICPOINTERDEVICE).then_some(Touch(h))
        }

        fn inject(&self, x: i32, y: i32, flags: POINTER_FLAGS) -> bool {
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
            unsafe { InjectSyntheticPointerInput(self.0, &info, 1) != 0 }
        }

        /// One tap at physical screen pixel (x, y). Returns false if Windows refused it.
        pub fn tap(&self, x: i32, y: i32) -> bool {
            let down = POINTER_FLAG_DOWN | POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT;
            if !self.inject(x, y, down) {
                return false;
            }
            let saved = cursor_pos();
            std::thread::sleep(Duration::from_millis(30));
            let ok = self.inject(x, y, POINTER_FLAG_UP);
            // Windows turns the tap into mouse messages and parks the (hidden) cursor at the tap
            // point a few ms later. Put your cursor back as soon as that happens; if you have
            // moved your mouse in the meantime, leave it where you moved it.
            if let Some(saved) = saved.filter(|s| *s != (x, y)) {
                for _ in 0..20 {
                    std::thread::sleep(Duration::from_millis(10));
                    match cursor_pos() {
                        Some(p) if p == (x, y) => {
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
    }

    impl Drop for Touch {
        fn drop(&mut self) {
            unsafe { DestroySyntheticPointerDevice(self.0) };
        }
    }

    /// Where your mouse cursor is now (physical pixels).
    pub fn cursor_pos() -> Option<(i32, i32)> {
        let mut p = POINT { x: 0, y: 0 };
        (unsafe { GetCursorPos(&mut p) } != 0).then_some((p.x, p.y))
    }

    pub fn set_cursor_pos(p: (i32, i32)) {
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
        pub fn tap(&self, _x: i32, _y: i32) -> bool {
            false
        }
    }
    pub fn cursor_pos() -> Option<(i32, i32)> {
        None
    }
    pub fn set_cursor_pos(_p: (i32, i32)) {}
}

pub use imp::*;
