//! What Panoram shares with the overlay it draws inside full-screen games: a block of memory named
//! [`NAME`], a [`Header`] followed by the bubble's pixels (premultiplied BGRA, top-down, the same
//! picture Panoram shows in its own window). Panoram (src/ingame.rs) writes it; the code loaded
//! into the game (overlay-hook) reads it each frame. Included by both, so they can't disagree.

pub const NAME: &str = "Local\\PanoramOverlay";
pub const MAGIC: u32 = 0x504e_4f31; // "PNO1"
/// Room for the pixels: the bubble's window at up to 300% display scaling.
pub const MAX_PIXELS: usize = 1600 * 1000 * 4;
pub const SIZE: usize = std::mem::size_of::<Header>() + MAX_PIXELS;
/// The game stops drawing the bubble when Panoram hasn't written for this long (it quit or hung).
pub const STALE_MS: u64 = 2000;

#[repr(C)]
pub struct Header {
    pub magic: u32,
    /// Odd while Panoram is writing; read the picture only while it's even and unchanged.
    pub seq: u32,
    /// GetTickCount64 when Panoram last wrote.
    pub alive_ms: u64,
    /// 1 when the bubble or its captions show.
    pub visible: u32,
    /// 1 while Panoram takes a screenshot: the AI never sees the bubble.
    pub hide: u32,
    pub width: u32,
    pub height: u32,
    /// Where Panoram's window is, in screen pixels, on a screen this size: the game scales it to
    /// its own picture.
    pub left: i32,
    pub top: i32,
    pub screen_w: u32,
    pub screen_h: u32,
    pub _reserved: [u32; 6],
}
