//! Clips: sound and video that a connector's service hands Panoram, played in the bar (plan part
//! O). The player shows the video's picture above the title, turns the clip down while the
//! person or Pano talks, and makes the orb ripple with its sound (Pano's own voice takes over the
//! ripples while it speaks).

pub mod decode;
mod free;
mod player;
#[cfg(all(unix, not(target_os = "macos")))]
mod os_linux;
#[cfg(target_os = "macos")]
mod os_macos;
#[cfg(windows)]
mod os_windows;

pub use player::{active, duck, frame, level, pause, play, seek, state, stop, Clip, Data, State, MAX_BYTES};
#[cfg(test)]
pub(crate) use player::set_for_test;
