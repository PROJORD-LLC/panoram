//! Panoram's AV1 encoder for screen recordings: SVT-AV1 (built from source by build.rs) behind a
//! small safe interface. AV1 is royalty-free under the Alliance for Open Media's patent licence.
//!
//! Pictures go in as RGB (or 8-bit 4:2:0); each comes out as one packet (an AV1 temporal unit), in
//! the order sent. Packets can come out a few pictures later than their picture went in (the
//! encoder looks ahead to compress better), and all of them do once [`Encoder::finish`] is called.
//! [`ivf`] writes and reads the IVF files Panoram keeps them in.
//!
//! A stream can instead go to a hardware AV1 encoder when the computer has one that is allowed and
//! passes a check of its quality (hw.rs); the files are the same either way.

use std::ffi::{c_char, c_int, CStr, CString};

mod hw;
#[cfg(windows)]
mod mf;

mod ffi {
    use std::ffi::{c_char, c_int};
    #[repr(C)]
    pub struct PanoAv1 {
        _private: [u8; 0],
    }
    extern "C" {
        pub fn pano_av1_new(keys: *const *const c_char, values: *const *const c_char, count: usize, err: *mut c_char, err_len: usize) -> *mut PanoAv1;
        pub fn pano_av1_send(e: *mut PanoAv1, y: *const u8, u: *const u8, v: *const u8, y_stride: u32, uv_stride: u32, pts: i64, key: c_int) -> c_int;
        pub fn pano_av1_finish(e: *mut PanoAv1) -> c_int;
        pub fn pano_av1_receive(e: *mut PanoAv1, finished: c_int, data: *mut *const u8, len: *mut usize, pts: *mut i64) -> c_int;
        pub fn pano_av1_free(e: *mut PanoAv1);
        pub fn pano_av1_version() -> *const c_char;
    }
}

/// How a stream is encoded.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// Picture size: both even.
    pub width: u32,
    pub height: u32,
    /// Constant quality (0-70, lower is better): what each picture aims for.
    pub crf: u32,
    /// The most a second of pictures may take, in kilobits, counting 20 pictures a second: a cap
    /// for busy moments, so a picture never takes more than `max_kbps / 20` kilobits for long.
    pub max_kbps: u32,
}

impl Settings {
    /// SVT-AV1's settings by name, as its own command line takes them.
    fn options(&self) -> Vec<(&'static str, String)> {
        vec![
            ("width", self.width.to_string()),
            ("height", self.height.to_string()),
            // Pictures come as fast as the screen changes; the cap counts 20 a second.
            ("fps-num", "20".into()),
            ("fps-denom", "1".into()),
            // The fastest preset that keeps SVT-AV1's full set of tools for ordinary pictures
            // (measured against 10 and 11 in docs/optimization-plan.md, section 2).
            ("preset", "12".into()),
            ("rc", "0".into()),
            ("crf", self.crf.to_string()),
            ("mbr", self.max_kbps.to_string()),
            // One worker's worth of threads: recording runs beside a game.
            ("lp", "1".into()),
            // A key frame where Panoram asks for one (after a gap in a recording).
            ("enable-force-key-frames", "1".into()),
        ]
    }
}

/// What turns a stream's pictures into packets: SVT-AV1, or a hardware encoder (hw.rs).
pub(crate) trait Backend: Send {
    /// Adds a picture of 8-bit 4:2:0 planes (Y, then U, then V). `key`: start a key frame with it.
    fn send(&mut self, yuv: &[u8], key: bool) -> Result<(), String>;
    /// The packets ready now, in order.
    fn ready(&mut self) -> Result<Vec<Vec<u8>>, String>;
    /// No more pictures: every packet not yet given.
    fn finish(&mut self) -> Result<Vec<Vec<u8>>, String>;
}

/// SVT-AV1's stream.
pub(crate) struct Svt {
    raw: *mut ffi::PanoAv1,
    width: usize,
    sent: u64,
    received: u64,
}

// The encoder's handle is used from one thread at a time (it's behind &mut).
unsafe impl Send for Svt {}

impl Svt {
    pub(crate) fn new(settings: &Settings) -> Result<Svt, String> {
        let options = settings.options();
        let keys: Vec<CString> = options.iter().map(|(k, _)| CString::new(*k).unwrap()).collect();
        let values: Vec<CString> = options.iter().map(|(_, v)| CString::new(v.as_str()).unwrap()).collect();
        let kp: Vec<*const c_char> = keys.iter().map(|c| c.as_ptr()).collect();
        let vp: Vec<*const c_char> = values.iter().map(|c| c.as_ptr()).collect();
        let mut err = [0 as c_char; 512];
        let raw = unsafe { ffi::pano_av1_new(kp.as_ptr(), vp.as_ptr(), kp.len(), err.as_mut_ptr(), err.len()) };
        if raw.is_null() {
            return Err(unsafe { CStr::from_ptr(err.as_ptr()) }.to_string_lossy().into_owned());
        }
        Ok(Svt { raw, width: settings.width as usize, sent: 0, received: 0 })
    }

    fn receive(&mut self, finished: bool) -> Result<Vec<Vec<u8>>, String> {
        let mut out = vec![];
        while self.received < self.sent {
            let (mut data, mut len, mut pts) = (std::ptr::null(), 0usize, 0i64);
            let r = unsafe { ffi::pano_av1_receive(self.raw, finished as c_int, &mut data, &mut len, &mut pts) };
            match r {
                0 => break,
                1 | 2 => {
                    if pts != self.received as i64 {
                        return Err(format!("the encoder gave picture {pts}'s packet where {} was next", self.received));
                    }
                    out.push(unsafe { std::slice::from_raw_parts(data, len) }.to_vec());
                    self.received += 1;
                    if r == 2 {
                        break;
                    }
                }
                3 => break,
                _ => return Err("the encoder failed".into()),
            }
        }
        Ok(out)
    }
}

impl Backend for Svt {
    fn send(&mut self, yuv: &[u8], key: bool) -> Result<(), String> {
        let w = self.width;
        let h = yuv.len() * 2 / 3 / w;
        let (y, uv) = yuv.split_at(w * h);
        let (u, v) = uv.split_at(w * h / 4);
        let r = unsafe { ffi::pano_av1_send(self.raw, y.as_ptr(), u.as_ptr(), v.as_ptr(), w as u32, (w / 2) as u32, self.sent as i64, key as c_int) };
        if r != 0 {
            return Err("the encoder refused a picture".into());
        }
        self.sent += 1;
        Ok(())
    }

    fn ready(&mut self) -> Result<Vec<Vec<u8>>, String> {
        self.receive(false)
    }

    fn finish(&mut self) -> Result<Vec<Vec<u8>>, String> {
        if self.sent == 0 {
            return Ok(vec![]);
        }
        if unsafe { ffi::pano_av1_finish(self.raw) } != 0 {
            return Err("the encoder couldn't finish".into());
        }
        self.receive(true)
    }
}

impl Drop for Svt {
    fn drop(&mut self) {
        unsafe { ffi::pano_av1_free(self.raw) };
    }
}

/// One stream being encoded.
pub struct Encoder {
    backend: Box<dyn Backend>,
    kind: String,
    width: usize,
    height: usize,
    yuv: Vec<u8>,
    sent: u64,
    received: u64,
    finished: bool,
}

impl Encoder {
    /// A stream on a hardware AV1 encoder if one may be used and passes its check (hw.rs),
    /// otherwise on SVT-AV1.
    pub fn new(settings: &Settings) -> Result<Encoder, String> {
        Self::check_size(settings)?;
        match hw::open(settings) {
            Some((backend, name)) => Ok(Self::with(backend, format!("hardware: {name}"), settings)),
            None => Self::processor(settings),
        }
    }

    /// A stream on SVT-AV1, on the processor.
    pub fn processor(settings: &Settings) -> Result<Encoder, String> {
        Self::check_size(settings)?;
        Ok(Self::with(Box::new(Svt::new(settings)?), format!("SVT-AV1 {}", version()), settings))
    }

    fn check_size(settings: &Settings) -> Result<(), String> {
        if settings.width % 2 != 0 || settings.height % 2 != 0 || settings.width == 0 || settings.height == 0 {
            return Err(format!("a picture {}x{} can't be encoded: both sides must be even", settings.width, settings.height));
        }
        Ok(())
    }

    fn with(backend: Box<dyn Backend>, kind: String, settings: &Settings) -> Encoder {
        let (width, height) = (settings.width as usize, settings.height as usize);
        Encoder { backend, kind, width, height, yuv: vec![0; width * height * 3 / 2], sent: 0, received: 0, finished: false }
    }

    /// Which encoder the stream is on, for logs: "SVT-AV1 <version>" or "hardware: <name>".
    pub fn kind(&self) -> &str {
        &self.kind
    }

    /// Adds a picture of RGB bytes (width x height x 3). `key`: start a key frame with it.
    pub fn send_rgb(&mut self, rgb: &[u8], key: bool) -> Result<(), String> {
        if rgb.len() != self.width * self.height * 3 {
            return Err(format!("a picture of {} bytes isn't {}x{} RGB", rgb.len(), self.width, self.height));
        }
        let mut yuv = std::mem::take(&mut self.yuv);
        rgb_to_i420(rgb, self.width, self.height, &mut yuv);
        let r = self.send_i420(&yuv, key);
        self.yuv = yuv;
        r
    }

    /// Adds a picture of 8-bit 4:2:0 planes, one after another (Y, then U, then V).
    pub fn send_i420(&mut self, yuv: &[u8], key: bool) -> Result<(), String> {
        let (w, h) = (self.width, self.height);
        if self.finished {
            return Err("the stream is finished".into());
        }
        if yuv.len() != w * h * 3 / 2 {
            return Err(format!("a picture of {} bytes isn't {w}x{h} 4:2:0", yuv.len()));
        }
        self.backend.send(yuv, key)?;
        self.sent += 1;
        Ok(())
    }

    /// The packets ready now, in order: one for each picture sent, none twice.
    pub fn packets(&mut self) -> Result<Vec<Vec<u8>>, String> {
        if self.finished {
            return Ok(vec![]);
        }
        let out = self.backend.ready()?;
        self.count(out)
    }

    /// No more pictures: every packet not yet taken.
    pub fn finish(&mut self) -> Result<Vec<Vec<u8>>, String> {
        if self.finished {
            return Ok(vec![]);
        }
        self.finished = true;
        let out = self.backend.finish()?;
        let out = self.count(out)?;
        if self.received != self.sent {
            return Err(format!("the encoder ended with {} of {} pictures", self.received, self.sent));
        }
        Ok(out)
    }

    fn count(&mut self, out: Vec<Vec<u8>>) -> Result<Vec<Vec<u8>>, String> {
        self.received += out.len() as u64;
        if self.received > self.sent {
            return Err(format!("the encoder gave {} packets for {} pictures", self.received, self.sent));
        }
        Ok(out)
    }

    /// Pictures sent whose packets haven't come out yet.
    pub fn waiting(&self) -> u64 {
        self.sent - self.received
    }
}

/// SVT-AV1's version.
pub fn version() -> String {
    unsafe { CStr::from_ptr(ffi::pano_av1_version()) }.to_string_lossy().into_owned()
}

/// RGB to 8-bit 4:2:0 (BT.601, limited range: what decoders assume when a stream doesn't say).
/// Each colour sample is from the 2x2 pixels' average. `out` is Y, then U, then V.
pub fn rgb_to_i420(rgb: &[u8], width: usize, height: usize, out: &mut [u8]) {
    let (w, h) = (width, height);
    let (y_plane, uv) = out.split_at_mut(w * h);
    let (u_plane, v_plane) = uv.split_at_mut(w * h / 4);
    for (i, px) in rgb.chunks_exact(3).enumerate() {
        let (r, g, b) = (px[0] as i32, px[1] as i32, px[2] as i32);
        y_plane[i] = (((66 * r + 129 * g + 25 * b) >> 8) + 16) as u8;
    }
    for cy in 0..h / 2 {
        for cx in 0..w / 2 {
            let (mut r, mut g, mut b) = (0i32, 0i32, 0i32);
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let p = ((cy * 2 + dy) * w + cx * 2 + dx) * 3;
                r += rgb[p] as i32;
                g += rgb[p + 1] as i32;
                b += rgb[p + 2] as i32;
            }
            // Sums of four pixels: the coefficients are over 1024 rather than 256.
            u_plane[cy * (w / 2) + cx] = ((-38 * r - 74 * g + 112 * b + 128 * 1024) >> 10) as u8;
            v_plane[cy * (w / 2) + cx] = ((112 * r - 94 * g - 18 * b + 128 * 1024) >> 10) as u8;
        }
    }
}

/// IVF, the plain container for AV1 packets: a 32-byte header, then each packet after its size
/// and time. Players, ffmpeg and PyAV read it (format "ivf"). Times are in milliseconds.
pub mod ivf {
    /// The file's header. The frame count is left 0 (files are written as they're recorded);
    /// readers count the packets.
    pub fn header(width: u32, height: u32) -> [u8; 32] {
        let mut h = [0u8; 32];
        h[0..4].copy_from_slice(b"DKIF");
        h[6..8].copy_from_slice(&32u16.to_le_bytes());
        h[8..12].copy_from_slice(b"AV01");
        h[12..14].copy_from_slice(&(width as u16).to_le_bytes());
        h[14..16].copy_from_slice(&(height as u16).to_le_bytes());
        // Time base 1/1000: times in milliseconds.
        h[16..20].copy_from_slice(&1000u32.to_le_bytes());
        h[20..24].copy_from_slice(&1u32.to_le_bytes());
        h
    }

    /// What goes before a packet: its length and its time (ms).
    pub fn frame_header(len: usize, ms: u64) -> [u8; 12] {
        let mut h = [0u8; 12];
        h[0..4].copy_from_slice(&(len as u32).to_le_bytes());
        h[4..12].copy_from_slice(&ms.to_le_bytes());
        h
    }

    /// The packets of an IVF file, with their times; None if it isn't one or is cut short
    /// inside a packet.
    pub fn packets(file: &[u8]) -> Option<Vec<(u64, &[u8])>> {
        if file.len() < 32 || &file[0..4] != b"DKIF" {
            return None;
        }
        let start = u16::from_le_bytes([file[6], file[7]]) as usize;
        let mut at = start;
        let mut out = vec![];
        while at < file.len() {
            let head = file.get(at..at + 12)?;
            let len = u32::from_le_bytes(head[0..4].try_into().ok()?) as usize;
            let ms = u64::from_le_bytes(head[4..12].try_into().ok()?);
            out.push((ms, file.get(at + 12..at + 12 + len)?));
            at += 12 + len;
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(w: u32, h: u32) -> Settings {
        Settings { width: w, height: h, crf: 40, max_kbps: 128 }
    }

    fn picture(w: usize, h: usize, i: usize) -> Vec<u8> {
        (0..w * h).flat_map(|p| [((p % w + i * 3) % 256) as u8, ((p / w) * 2 % 256) as u8, 90]).collect()
    }

    #[test]
    fn every_picture_comes_out_once_in_order() {
        let (w, h) = (256, 144);
        let mut e = Encoder::new(&settings(w as u32, h as u32)).unwrap();
        let mut got = vec![];
        for i in 0..90 {
            e.send_rgb(&picture(w, h, i), i == 40).unwrap();
            got.extend(e.packets().unwrap());
        }
        got.extend(e.finish().unwrap());
        assert_eq!(got.len(), 90);
        assert_eq!(e.waiting(), 0);
        assert!(got.iter().all(|p| !p.is_empty()));
    }

    #[test]
    fn a_stream_with_no_pictures_finishes_empty() {
        let mut e = Encoder::new(&settings(128, 128)).unwrap();
        assert!(e.finish().unwrap().is_empty());
    }

    #[test]
    fn odd_sizes_and_wrong_pictures_are_refused() {
        assert!(Encoder::new(&settings(255, 144)).is_err());
        let mut e = Encoder::new(&settings(128, 128)).unwrap();
        assert!(e.send_rgb(&[0; 10], false).is_err());
    }

    #[test]
    fn refused_settings_say_why() {
        let err = Encoder::new(&Settings { width: 128, height: 128, crf: 99, max_kbps: 64 }).err().unwrap();
        assert!(err.to_lowercase().contains("crf"), "{err}");
    }

    #[test]
    fn colours_convert_as_bt601_limited_range() {
        let mut out = vec![0u8; 2 * 2 * 3 / 2];
        rgb_to_i420(&[255, 255, 255].repeat(4), 2, 2, &mut out);
        assert_eq!(out, [235, 235, 235, 235, 128, 128]);
        rgb_to_i420(&[0, 0, 0].repeat(4), 2, 2, &mut out);
        assert_eq!(out, [16, 16, 16, 16, 128, 128]);
        rgb_to_i420(&[255, 0, 0].repeat(4), 2, 2, &mut out);
        assert_eq!(out, [81, 81, 81, 81, 90, 239]);
    }

    #[test]
    fn ivf_round_trips() {
        let mut f = ivf::header(256, 144).to_vec();
        for (ms, p) in [(0u64, &b"abc"[..]), (37, &b"de"[..])] {
            f.extend_from_slice(&ivf::frame_header(p.len(), ms));
            f.extend_from_slice(p);
        }
        assert_eq!(ivf::packets(&f).unwrap(), vec![(0, &b"abc"[..]), (37, &b"de"[..])]);
        assert!(ivf::packets(&f[..f.len() - 1]).is_none(), "cut inside a packet");
        assert!(ivf::packets(b"not a video").is_none());
    }
}
