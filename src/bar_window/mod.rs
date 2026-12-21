//! The island bar's window on macOS and Linux (plan part F): a borderless, see-through window
//! that floats above other windows, lets clicks through except on the bar, and shows the pixels
//! the bar's own code drew (overlay.rs `Bar`). The drawing is the same on every platform; only
//! this window differs. Windows keeps its own layered window in overlay.rs.
//!
//! - **macOS**: a non-activating panel above full-screen apps and on every Space, left out of the
//!   screen pictures Panoram takes (`sharingType = none`, which the capture call Panoram uses
//!   honours; see docs/platform-dependencies.md).
//! - **Linux**: an X11 override-redirect window with an input shape for click-through. On Wayland
//!   it runs through XWayland.
//!
//! Positions and sizes are in the bar's pixels: physical pixels on Linux, and on macOS points
//! times the main screen's scale, with the origin at the top left of the main screen.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{prepare, pump, shown_now, Window};

#[cfg(all(unix, not(target_os = "macos")))]
mod x11;
#[cfg(all(unix, not(target_os = "macos")))]
pub use x11::{pump, shown_now, Window};

/// How a window learns where the pointer is, which decides where it takes the mouse.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mouse {
    /// It can see the pointer anywhere: it takes the mouse only once the pointer is over the bar,
    /// as on Windows (macOS).
    WhenOver,
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    /// It sees the pointer only over itself (XWayland), so it takes the mouse over the whole bar
    /// whenever Panoram isn't acting (Linux).
    OverBar,
}

/// How far a screen picture (BGRA, `stride` bytes a row) is from the bar's own pixels at the
/// same place: the average difference over the bar's solid pixels, 0 to 255. Small means the
/// screen shows the bar. For `--bar-check`.
pub fn distance(frame: &[u8], w: usize, h: usize, shot: &[u8], stride: usize) -> Option<f32> {
    let (mut sum, mut n) = (0f64, 0f64);
    for j in 0..h {
        for i in 0..w {
            let f = (j * w + i) * 4;
            let s = j * stride + i * 4;
            if frame[f + 3] < 255 || s + 3 >= shot.len() {
                continue;
            }
            sum += (0..3).map(|c| frame[f + c].abs_diff(shot[s + c]) as f64).sum::<f64>() / 3.0;
            n += 1.0;
        }
    }
    (n > 0.0).then(|| (sum / n) as f32)
}

/// Linux: where the bar is on screen and what was behind it when it opened, so Panoram's own
/// screen pictures can show what's behind instead (X11 can't leave a window out of them).
#[cfg(all(unix, not(target_os = "macos")))]
#[derive(Default)]
struct Cover {
    shown: Option<(i32, i32, i32, i32)>,
    /// (x, y, w, h, BGRA pixels w * 4 a row).
    behind: Option<(i32, i32, usize, usize, Vec<u8>)>,
}

#[cfg(all(unix, not(target_os = "macos")))]
static COVER: std::sync::Mutex<Cover> = std::sync::Mutex::new(Cover { shown: None, behind: None });

#[cfg(all(unix, not(target_os = "macos")))]
fn set_shown(rect: Option<(i32, i32, i32, i32)>) {
    if let Ok(mut c) = COVER.lock() {
        c.shown = rect;
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn set_behind(x: i32, y: i32, w: usize, h: usize, bgra: &[u8]) {
    if let Ok(mut c) = COVER.lock() {
        c.behind = Some((x, y, w, h, bgra[..w * h * 4].to_vec()));
    }
}

/// Puts what was behind the bar back over it in a screen picture whose top left is at
/// (`ox`, `oy`), so the AI and the screen-change check see the screen without the bar, as on
/// Windows and macOS. Linux only; elsewhere the bar is never in the picture.
#[cfg(all(unix, not(target_os = "macos")))]
pub fn leave_out(img: &mut image::RgbaImage, ox: i32, oy: i32) {
    let Ok(c) = COVER.lock() else { return };
    let (Some((sx, sy, sw, sh)), Some((bx, by, bw, bh, px))) = (c.shown, c.behind.as_ref()) else { return };
    let (iw, ih) = (img.width() as i32, img.height() as i32);
    for y in sy.max(*by)..(sy + sh).min(by + *bh as i32) {
        for x in sx.max(*bx)..(sx + sw).min(bx + *bw as i32) {
            let (ix, iy) = (x - ox, y - oy);
            if ix < 0 || iy < 0 || ix >= iw || iy >= ih {
                continue;
            }
            let k = ((y - by) as usize * bw + (x - bx) as usize) * 4;
            img.put_pixel(ix as u32, iy as u32, image::Rgba([px[k + 2], px[k + 1], px[k], 255]));
        }
    }
}
