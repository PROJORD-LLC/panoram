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
pub use macos::Window;

#[cfg(all(unix, not(target_os = "macos")))]
mod x11;
#[cfg(all(unix, not(target_os = "macos")))]
pub use x11::Window;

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
