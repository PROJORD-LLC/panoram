//! Turns a clip's file into sound and pictures. One interface, several decoders:
//!
//! - **free.rs** (every system): MP3, FLAC, Ogg Vorbis and WAV, decoded by Panoram itself
//!   (symphonia). These formats are free to use.
//! - **The system's own decoder** for the formats a licence covers (AAC, H.264, HEVC, and the MP4,
//!   M4A, M4V and MOV files that hold them): Media Foundation on Windows (os_windows.rs),
//!   AVFoundation on macOS (os_macos.rs), GStreamer on Linux when it's installed (os_linux.rs).
//!   The licence for those comes with the system, so Panoram ships no decoder of its own for them.
//!
//! A decoder reads a file on disk (the player saves a downloaded clip to a temporary file first)
//! and hands back packets roughly in time order: sound as interleaved f32 samples, pictures as
//! RGBA frames no wider than [`MAX_VIDEO_W`].

use anyhow::Result;
use std::path::Path;

/// Pictures are never decoded wider than this (the bar shows them far smaller): decoders scale
/// down, keeping the shape, so a 4K video costs no more than a small one.
pub const MAX_VIDEO_W: u32 = 640;

/// What a file holds.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Info {
    /// Sample rate and channel count of the sound, when it has sound.
    pub audio: Option<(u32, u16)>,
    /// The pictures' size after scaling, when it has pictures.
    pub video: Option<(u32, u32)>,
    /// Length in seconds, 0 when unknown.
    pub duration: f64,
}

/// One picture, RGBA, `w * h * 4` bytes, top row first.
#[derive(Debug, Clone)]
pub struct Frame {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
    /// When it shows, in seconds from the start.
    pub at: f64,
}

#[derive(Debug, Clone)]
pub enum Packet {
    /// Interleaved samples (`Info::audio`'s channel count), starting at `at` seconds.
    Audio { at: f64, samples: Vec<f32> },
    Video(Frame),
}

pub trait Decoder: Send {
    fn info(&self) -> &Info;
    /// The next packet, None at the end. Sound and pictures come roughly in time order.
    fn next(&mut self) -> Result<Option<Packet>>;
    /// Moves to this many seconds in (the next packets start there or just before).
    fn seek(&mut self, secs: f64) -> Result<()>;
}

/// What kind of file it is, from its first bytes (a service's stated type can be wrong).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Mp3,
    Flac,
    Ogg,
    Wav,
    /// MP4, M4A, M4V, MOV and 3GP (the ISO family): AAC, H.264 or HEVC inside.
    Iso,
    /// WebM and Matroska.
    Matroska,
    /// Something else: tried with the system's decoder.
    Other,
}

pub fn sniff(head: &[u8]) -> Kind {
    let at = |i: usize, s: &[u8]| head.len() >= i + s.len() && &head[i..i + s.len()] == s;
    if at(0, b"ID3") || (head.len() >= 2 && head[0] == 0xFF && head[1] & 0xE0 == 0xE0) {
        Kind::Mp3
    } else if at(0, b"fLaC") {
        Kind::Flac
    } else if at(0, b"OggS") {
        Kind::Ogg
    } else if at(0, b"RIFF") && at(8, b"WAVE") {
        Kind::Wav
    } else if at(4, b"ftyp") || at(4, b"moov") || at(4, b"mdat") || at(4, b"wide") || at(4, b"free") {
        Kind::Iso
    } else if at(0, &[0x1A, 0x45, 0xDF, 0xA3]) {
        Kind::Matroska
    } else {
        Kind::Other
    }
}

/// Opens a clip with the decoder for its kind: Panoram's own for the free formats, otherwise the
/// system's. An Ogg file Panoram can't read (Opus inside) goes to the system's too.
pub fn open(path: &Path) -> Result<Box<dyn Decoder>> {
    let mut head = [0u8; 16];
    let n = {
        use std::io::Read;
        std::fs::File::open(path)?.read(&mut head)?
    };
    let kind = sniff(&head[..n]);
    if matches!(kind, Kind::Mp3 | Kind::Flac | Kind::Ogg | Kind::Wav) {
        match super::free::open(path) {
            Ok(d) => return Ok(d),
            Err(e) if kind != Kind::Ogg => return Err(e),
            Err(_) => {}
        }
    }
    system(path)
}

/// The system's decoder, or a plain reason it isn't there.
fn system(path: &Path) -> Result<Box<dyn Decoder>> {
    #[cfg(windows)]
    return super::os_windows::open(path, MAX_VIDEO_W);
    #[cfg(target_os = "macos")]
    return super::os_macos::open(path, MAX_VIDEO_W);
    #[cfg(all(unix, not(target_os = "macos")))]
    return super::os_linux::open(path, MAX_VIDEO_W);
    #[allow(unreachable_code)]
    {
        let _ = path;
        anyhow::bail!("this system has no decoder for that kind of file")
    }
}

/// The width and height a `w` x `h` picture is scaled to: no wider than `max_w`, the same shape,
/// both even (some decoders need that).
pub fn scaled(w: u32, h: u32, max_w: u32) -> (u32, u32) {
    if w == 0 || h == 0 {
        return (0, 0);
    }
    let (nw, nh) = if w <= max_w { (w, h) } else { (max_w, ((h as u64 * max_w as u64) / w as u64) as u32) };
    ((nw & !1).max(2), (nh & !1).max(2))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_files_by_their_first_bytes() {
        assert_eq!(sniff(b"ID3\x04\0\0\0\0"), Kind::Mp3);
        assert_eq!(sniff(&[0xFF, 0xFB, 0x90, 0x00]), Kind::Mp3);
        assert_eq!(sniff(b"fLaC\0\0\0\x22"), Kind::Flac);
        assert_eq!(sniff(b"OggS\0\x02"), Kind::Ogg);
        assert_eq!(sniff(b"RIFF\x24\0\0\0WAVEfmt "), Kind::Wav);
        assert_eq!(sniff(b"\0\0\0\x20ftypisom"), Kind::Iso);
        assert_eq!(sniff(b"\0\0\0\x14ftypqt  "), Kind::Iso);
        assert_eq!(sniff(&[0x1A, 0x45, 0xDF, 0xA3, 0x9F]), Kind::Matroska);
        assert_eq!(sniff(b"hello"), Kind::Other);
    }

    #[test]
    fn scales_down_keeping_the_shape() {
        assert_eq!(scaled(3840, 2160, 640), (640, 360));
        assert_eq!(scaled(320, 240, 640), (320, 240));
        assert_eq!(scaled(1081, 1921, 640), (640, 1136));
        assert_eq!(scaled(0, 10, 640), (0, 0));
    }
}
