//! Panoram's orb ([`orb`], the bar's own src/orb.rs) for web pages, as a loader: the bar's
//! busy breath while a page works ("loading"), and the orb searching the web, a small orb
//! circling it, while it waits on the network ("internet"), and the orb at rest ("calm", a
//! status page's orb while nothing is working). build.mjs compiles this to
//! WebAssembly; orb-loader.js draws it on a canvas.
//!
//! Only the orb's own file and the ripple's timing (ripple.rs) are included. What it asks of the rest of Panoram is stubbed below:
//! nothing on a page plays sounds, counts usage or checks the internet.

#![allow(dead_code, unused_imports)]

#[path = "../../../src/ease.rs"]
mod ease;
#[path = "../../../src/orb.rs"]
mod orb;

/// The ring a click or key leaves (ripple.rs), which the orb's own ripples share.
#[path = "../../../src/ripple.rs"]
mod ripple;

/// The bar's blending helpers (overlay.rs), and its tone colours, which only the usage ring
/// (never shown here) reads.
mod overlay {
    pub(crate) const ORANGE: [[f32; 3]; 3] = [[0.0; 3]; 3];
    pub(crate) const RED: [[f32; 3]; 3] = [[0.0; 3]; 3];
    pub(crate) const GREEN: [[f32; 3]; 3] = [[0.0; 3]; 3];

    pub(crate) fn wake() {}

    pub(crate) fn tone(_: &str) -> [[f32; 3]; 3] {
        [[0.0; 3]; 3]
    }

    #[inline]
    pub(crate) fn over(c: &mut [f32; 3], a: &mut f32, src: [f32; 3], sa: f32) {
        if sa <= 0.0 {
            return;
        }
        let na = sa + *a * (1.0 - sa);
        if na > 0.0 {
            for k in 0..3 {
                c[k] = (src[k] * sa + c[k] * *a * (1.0 - sa)) / na;
            }
        }
        *a = na;
    }

    #[inline]
    pub(crate) fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
        let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    #[inline]
    pub(crate) fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
        let t = t.clamp(0.0, 1.0);
        [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
    }
}

mod chime {
    pub enum Sound {
        HeardNothing,
    }
    pub fn play_before_words(_: Sound) {}
}

mod agreement {
    pub fn internet_works() -> bool {
        true
    }
}

mod projord {
    pub fn ring_fraction() -> Option<f32> {
        None
    }
}

mod clip {
    pub fn level() -> f32 {
        0.0
    }
}

use orb::{Look, Orb, Signals};

/// One loader on the page: its orb, colours, kind, and the pixels of its last frame.
struct Loader {
    orb: Orb,
    colors: [[f32; 3]; 3],
    internet: bool,
    calm: bool,
    pixels: Vec<u8>,
}

static mut LOADERS: Vec<Option<Loader>> = Vec::new();

#[allow(static_mut_refs)]
fn loaders() -> &'static mut Vec<Option<Loader>> {
    // Pages run this on one thread.
    unsafe { &mut LOADERS }
}

fn loader(id: u32) -> Option<&'static mut Loader> {
    loaders().get_mut(id as usize)?.as_mut()
}

/// A new loader at time `t` (seconds), its colours set by [`orb_colors`].
#[no_mangle]
pub extern "C" fn orb_new(t: f32) -> u32 {
    let mut orb = Orb::default();
    // Seen from the start, so a search starting later eases in as it does on the bar.
    orb.set_signals(Signals::default(), t, true);
    let l = Loader { orb, colors: [[0.0; 3]; 3], internet: false, calm: false, pixels: Vec::new() };
    let all = loaders();
    if let Some(i) = all.iter().position(|s| s.is_none()) {
        all[i] = Some(l);
        i as u32
    } else {
        all.push(Some(l));
        (all.len() - 1) as u32
    }
}

#[no_mangle]
pub extern "C" fn orb_free(id: u32) {
    if let Some(s) = loaders().get_mut(id as usize) {
        *s = None;
    }
}

/// The three colours (highlight, body, rim; 0 to 255), as the bar's tones give them.
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn orb_colors(id: u32, r0: f32, g0: f32, b0: f32, r1: f32, g1: f32, b1: f32, r2: f32, g2: f32, b2: f32) {
    if let Some(l) = loader(id) {
        l.colors = [[r0, g0, b0], [r1, g1, b1], [r2, g2, b2]];
    }
}

/// What's happening: 0 the page is working (the busy breath), 1 waiting on the network (the
/// orb searching the web too), 2 at rest (no breath).
#[no_mangle]
pub extern "C" fn orb_kind(id: u32, kind: u32, t: f32) {
    if let Some(l) = loader(id) {
        l.internet = kind == 1;
        l.calm = kind == 2;
        l.orb.set_signals(Signals { search: l.internet, ..Signals::default() }, t, true);
    }
}

/// Moves the orb on by `dt` to time `t` and draws it into a `w` x `h` RGBA buffer (straight
/// alpha, as a canvas's ImageData), the orb centred, `scale` device pixels to the bar's
/// logical pixel. Returns where the pixels are, or 0 for no such loader.
#[no_mangle]
pub extern "C" fn orb_draw(id: u32, dt: f32, t: f32, reduce: u32, w: u32, h: u32, scale: f32) -> *const u8 {
    let Some(l) = loader(id) else { return std::ptr::null() };
    let reduce = reduce != 0;
    l.orb.step(dt.clamp(0.0, 0.1), t, reduce);
    // The bar's busy breath (overlay.rs) while working; none at rest.
    let breath = if reduce || l.calm { 1.0 } else { 1.0 + 0.07 * (t * std::f32::consts::TAU / 1.6).sin() };
    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
    let frame = l.orb.frame(&Look { x: cx, y: cy, dpi: scale, t, colors: l.colors, breath, listen: 0.0, pitch: 0.4, reduce });
    let n = (w * h * 4) as usize;
    l.pixels.resize(n, 0);
    for y in 0..h {
        for x in 0..w {
            let (mut c, mut a) = ([0f32; 3], 0f32);
            frame.paint(x as f32 + 0.5, y as f32 + 0.5, 1.0, &mut c, &mut a);
            let i = ((y * w + x) * 4) as usize;
            l.pixels[i] = c[0].clamp(0.0, 255.0) as u8;
            l.pixels[i + 1] = c[1].clamp(0.0, 255.0) as u8;
            l.pixels[i + 2] = c[2].clamp(0.0, 255.0) as u8;
            l.pixels[i + 3] = (a.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        }
    }
    l.pixels.as_ptr()
}

