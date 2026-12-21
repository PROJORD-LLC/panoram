//! The island bar's window on macOS and Linux (plan part F): a borderless, see-through window
//! that floats above other windows, lets clicks through except on the bar, and shows the pixels
//! the bar's own code drew (overlay.rs `Bar`). The drawing is the same on every platform; only
//! this window differs. Windows keeps its own layered window in overlay.rs.
//!
//! - **macOS**: a non-activating panel above full-screen apps and on every Space, left out of the
//!   screen pictures Panoram takes (`sharingType = none`, which the capture call Panoram uses
//!   honours; see docs/platform-dependencies.md).
//! - **Linux**: on Wayland desktops with layer-shell (KDE, Sway, Hyprland), a surface on the
//!   overlay layer; elsewhere an X11 override-redirect window with an input shape for
//!   click-through (through XWayland on GNOME's Wayland).
//!
//! Positions and sizes are in the bar's pixels: physical pixels on Linux, and on macOS points
//! times the main screen's scale, with the origin at the top left of the main screen.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{prepare, pump, shown_now, Window};

#[cfg(all(unix, not(target_os = "macos")))]
mod wayland;
#[cfg(all(unix, not(target_os = "macos")))]
mod x11;
#[cfg(all(unix, not(target_os = "macos")))]
pub use x11::pump;
#[cfg(all(unix, not(target_os = "macos")))]
pub use linux::Window;

/// Linux: layer-shell on Wayland desktops that offer it, else the X11 window (XWayland on
/// GNOME's Wayland).
#[cfg(all(unix, not(target_os = "macos")))]
mod linux {
    use super::{wayland, x11, Mouse};
    use crate::overlay::Area;

    pub enum Window {
        X(x11::Window),
        W(wayland::Window),
    }

    macro_rules! each {
        ($self:ident, $w:ident => $e:expr) => {
            match $self {
                Window::X($w) => $e,
                Window::W($w) => $e,
            }
        };
    }

    impl Window {
        pub fn open() -> Result<Window, String> {
            if std::env::var_os("WAYLAND_DISPLAY").is_some() {
                match wayland::Window::open() {
                    Ok(w) => return Ok(Window::W(w)),
                    Err(e) => crate::logs::append("overlay", &format!("no layer-shell here ({e}), so the bar uses XWayland")),
                }
            }
            x11::Window::open().map(Window::X).map_err(|e| e.to_string())
        }
        pub fn scale(&self) -> f32 {
            each!(self, w => w.scale())
        }
        pub fn area(&mut self) -> Area {
            each!(self, w => w.area())
        }
        pub fn reduce_motion(&mut self) -> bool {
            each!(self, w => w.reduce_motion())
        }
        pub fn pointer(&mut self) -> (f32, f32, bool) {
            each!(self, w => w.pointer())
        }
        pub fn mouse(&self) -> Mouse {
            each!(self, w => w.mouse())
        }
        pub fn take_mouse(&mut self, rect: Option<(i32, i32, i32, i32)>, hot: bool) {
            each!(self, w => w.take_mouse(rect, hot))
        }
        pub fn front_changed(&mut self) -> bool {
            each!(self, w => w.front_changed())
        }
        pub fn reads_behind_itself(&self) -> bool {
            each!(self, w => w.reads_behind_itself())
        }
        pub fn read_behind(&mut self, x: i32, y: i32, w_: usize, h: usize, out: &mut Vec<u8>) -> Option<usize> {
            each!(self, w => w.read_behind(x, y, w_, h, out))
        }
        pub fn raise(&mut self) {
            each!(self, w => w.raise())
        }
        pub fn show(&mut self, frame: &[u8], w_: usize, h: usize, x: i32, y: i32) {
            each!(self, w => w.show(frame, w_, h, x, y))
        }
        pub fn hide(&mut self) {
            each!(self, w => w.hide())
        }
        pub fn close(self) {
            each!(self, w => w.close())
        }
        pub fn verify(&mut self, frame: &[u8], w_: usize, h: usize, x: i32, y: i32, notes: &mut Vec<String>) -> Result<(), String> {
            match self {
                Window::X(w) => w.verify(frame, w_, h, x, y, notes),
                Window::W(w) => {
                    // Wayland lets no app look at another's windows: the compositor configured the
                    // surface, and it stays up a moment for an outside screenshot (grim).
                    if !w.is_shown() {
                        return Err("the compositor didn't show the layer-shell surface".into());
                    }
                    notes.push("shown as a layer-shell surface on the overlay layer".into());
                    std::thread::sleep(std::time::Duration::from_secs(2));
                    Ok(())
                }
            }
        }
    }
}

/// Where a shown bar window is, if one is.
#[cfg(all(unix, not(target_os = "macos")))]
pub fn shown_now() -> Option<String> {
    x11::shown_now().or_else(|| COVER.lock().ok()?.shown.map(|(x, y, w, h)| format!("{x},{y} {w}x{h}")))
}

/// The desktop's "reduce animation" setting (GNOME's, which Ubuntu and most desktops follow),
/// looked up at most once a minute (it runs a small program).
#[cfg(all(unix, not(target_os = "macos")))]
fn reduce_motion(cache: &mut Option<(bool, std::time::Instant)>) -> bool {
    if let Some((on, at)) = *cache {
        if at.elapsed() < std::time::Duration::from_secs(60) {
            return on;
        }
    }
    let on = std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "enable-animations"])
        .output()
        .is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "false");
    *cache = Some((on, std::time::Instant::now()));
    on
}

/// How a window learns where the pointer is, which decides where it takes the mouse.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mouse {
    /// It can see the pointer anywhere: it takes the mouse only once the pointer is over the bar,
    /// as on Windows (macOS).
    #[cfg_attr(target_os = "linux", allow(dead_code))]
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
