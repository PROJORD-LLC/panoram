//! What a widget pack calls: Panoram's drawing calls (src/widgets/addon/sandbox.rs), the data it
//! hands over, and the style set's sizes that came with it.

pub use serde_json::Value;
use std::cell::RefCell;

mod ffi {
    #[link(wasm_import_module = "pano")]
    extern "C" {
        pub fn rect(x: f32, y: f32, w: f32, h: f32, colour: i32, alpha: f32, round: i32) -> i32;
        pub fn circle(x: f32, y: f32, r: f32, colour: i32, alpha: f32) -> i32;
        pub fn label(ptr: *const u8, len: usize, x: f32, y: f32, size: i32, colour: i32, dim: i32, max_w: f32) -> i32;
        pub fn arc(x: f32, y: f32, r: f32, width: f32, from: f32, len: f32, colour: i32, alpha: f32) -> i32;
        pub fn line(x1: f32, y1: f32, x2: f32, y2: f32, width: f32, colour: i32, alpha: f32) -> i32;
        pub fn maths(ptr: *const u8, len: usize, x: f32, y: f32, max_w: f32) -> i32;
        pub fn sky(kind: i32, night: i32, x: f32, y: f32, size: f32) -> i32;
        pub fn measure(ptr: *const u8, len: usize, size: i32, max_w: f32) -> f32;
        pub fn maths_w(ptr: *const u8, len: usize, max_w: f32) -> f32;
        pub fn maths_h(ptr: *const u8, len: usize, max_w: f32) -> f32;
        pub fn size(w: f32, h: f32) -> i32;
    }
}

/// The style set's colours by number (sandbox.rs `colour`).
pub const TEXT: i32 = 0;
pub const LINK: i32 = 2;
pub const GREEN: i32 = 28;
pub const RED: i32 = 29;
/// An arc's colour: the usage ring's for how much is left.
pub const USAGE: i32 = 30;
pub const AMBER: i32 = 31;
/// Label sizes: the text's and a clock's.
pub const BODY: i32 = 1;
pub const CLOCK: i32 = 2;

// The calls take only numbers and strings Panoram checks; none can reach anything but drawing.
pub fn rect(x: f32, y: f32, w: f32, h: f32, colour: i32, alpha: f32, round: bool) {
    unsafe { ffi::rect(x, y, w, h, colour, alpha, round as i32) };
}
pub fn circle(x: f32, y: f32, r: f32, colour: i32, alpha: f32) {
    unsafe { ffi::circle(x, y, r, colour, alpha) };
}
pub fn label(text: &str, x: f32, y: f32, size: i32, colour: i32, dim: bool, max_w: f32) {
    unsafe { ffi::label(text.as_ptr(), text.len(), x, y, size, colour, dim as i32, max_w) };
}
pub fn arc(x: f32, y: f32, r: f32, width: f32, from: f32, len: f32, colour: i32) {
    unsafe { ffi::arc(x, y, r, width, from, len, colour, 1.0) };
}
pub fn line(x1: f32, y1: f32, x2: f32, y2: f32, width: f32, colour: i32, alpha: f32) {
    unsafe { ffi::line(x1, y1, x2, y2, width, colour, alpha) };
}
pub fn maths(latex: &str, x: f32, y: f32, max_w: f32) {
    unsafe { ffi::maths(latex.as_ptr(), latex.len(), x, y, max_w) };
}
pub fn sky(kind: i64, night: bool, x: f32, y: f32, size: f32) {
    unsafe { ffi::sky(kind as i32, night as i32, x, y, size) };
}
/// A line's width at a label size, as drawn within `max_w` (cut short past it).
pub fn measure(text: &str, size: i32, max_w: f32) -> f32 {
    unsafe { ffi::measure(text.as_ptr(), text.len(), size, max_w) }
}
/// A formula's size within `max_w`.
pub fn maths_size(latex: &str, max_w: f32) -> (f32, f32) {
    unsafe { (ffi::maths_w(latex.as_ptr(), latex.len(), max_w), ffi::maths_h(latex.as_ptr(), latex.len(), max_w)) }
}
/// The widget's size this frame.
pub fn size(w: f32, h: f32) {
    unsafe { ffi::size(w, h) };
}

thread_local! {
    static DATA: RefCell<Option<Value>> = const { RefCell::new(None) };
}

/// What Panoram handed over last: `room` (the width it may take), `reduce` (Reduce Motion),
/// `style` (the style set's sizes) and `data` (what the widget shows).
pub struct Ctx<'a> {
    pub all: &'a Value,
}

impl Ctx<'_> {
    pub fn room(&self) -> f32 {
        num(&self.all["room"])
    }
    pub fn reduce(&self) -> bool {
        self.all["reduce"].as_bool().unwrap_or(false)
    }
    /// A style size by name ("pad", "gap", "line", ...).
    pub fn s(&self, name: &str) -> f32 {
        num(&self.all["style"][name])
    }
    /// A style opacity by name ("panel", "dim", "line").
    pub fn alpha(&self, name: &str) -> f32 {
        num(&self.all["style"]["alpha"][name])
    }
    pub fn data(&self) -> &Value {
        &self.all["data"]
    }
}

/// A JSON number as f32 (0 when it isn't one).
pub fn num(v: &Value) -> f32 {
    v.as_f64().unwrap_or(0.0) as f32
}

/// A JSON string (empty when it isn't one).
pub fn text(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

#[doc(hidden)]
pub fn take(kind: i32, ptr: *mut u8, len: usize) {
    if kind != 3 {
        return;
    }
    // SAFETY: Panoram wrote `len` bytes at the place `alloc` gave it.
    let bytes = unsafe { Vec::from_raw_parts(ptr, len, len) };
    if let Ok(v) = serde_json::from_slice::<Value>(&bytes) {
        DATA.with(|d| *d.borrow_mut() = Some(v));
    }
}

#[doc(hidden)]
pub fn alloc(len: usize) -> *mut u8 {
    let mut v = Vec::<u8>::with_capacity(len);
    let p = v.as_mut_ptr();
    std::mem::forget(v);
    p
}

#[doc(hidden)]
pub fn with(f: impl FnOnce(&Ctx<'_>)) {
    DATA.with(|d| {
        if let Some(all) = d.borrow().as_ref() {
            f(&Ctx { all });
        }
    });
}

/// Smooth ease in and out, 0 to 1.
pub fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Makes a crate a widget pack: `draw(ctx, t)` runs each frame once data has come.
#[macro_export]
macro_rules! widget {
    ($draw:path) => {
        #[no_mangle]
        pub extern "C" fn frame(t: f32) {
            $crate::with(|c| $draw(c, t));
        }
        #[no_mangle]
        pub extern "C" fn alloc(len: i32) -> i32 {
            $crate::alloc(len.max(0) as usize) as i32
        }
        #[no_mangle]
        pub extern "C" fn data(kind: i32, _index: i32, ptr: i32, len: i32) {
            $crate::take(kind, ptr as *mut u8, len.max(0) as usize);
        }
    };
}
