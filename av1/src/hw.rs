//! Hardware AV1 encoders, beside SVT-AV1 on the processor. A hardware encoder is used for a stream
//! only when all of these hold; otherwise the stream is SVT-AV1's, as before:
//!
//! - the computer has one (on Windows through Media Foundation, mf.rs: NVIDIA RTX 40 and later,
//!   AMD RX 7000 and later, Intel Arc and recent Intel graphics); macOS and Linux have no hardware
//!   path here yet;
//! - its maker is in [`VERIFIED`] (a maker is added once its encoder has been seen passing on a
//!   real card), or `PANORAM_AV1_HARDWARE=try` asks to try any (`=off` turns them all off);
//! - it passes [`check`] at the stream's size and settings: it encodes a test clip, the clip is
//!   decoded again, and its pictures must be as close to the original as SVT-AV1's at no more bytes.
//!
//! Each encoder is checked once per size and settings while Panoram runs.

use crate::{Backend, Settings};
use std::collections::HashMap;
use std::sync::Mutex;

/// Makers (PCI vendor ids as Windows writes them) whose hardware AV1 encoders have passed on a real
/// card. None yet: no computer here has one (the RTX 2080 SUPER and this AMD processor's graphics
/// don't make AV1), so every maker stays off until checked.
pub const VERIFIED: &[&str] = &[];

/// How close a hardware encoder's pictures must come: its mean SSIM may be at most this much under
/// SVT-AV1's on the test clip (differences this small are within the measure's noise)...
const SSIM_SLACK: f64 = 0.001;
/// ...and it may spend at most this share of SVT-AV1's bytes.
const SIZE_SLACK: f64 = 1.02;
/// The longest a check may take (a hung driver fails it).
const CHECK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Mode {
    Off,
    Verified,
    Try,
}

fn mode() -> Mode {
    match std::env::var("PANORAM_AV1_HARDWARE").as_deref() {
        Ok("off") => Mode::Off,
        Ok("try") => Mode::Try,
        _ => Mode::Verified,
    }
}

/// An encoder the computer has: its name, its maker, and how to start a stream on it.
pub(crate) struct Candidate {
    pub name: String,
    pub vendor: String,
    pub open: Box<dyn Fn(&Settings) -> Result<Box<dyn Backend>, String> + Send + Sync>,
}

/// Decodes a stream's packets to each picture's Y plane (for the check).
pub(crate) type Decode = dyn Fn(&[Vec<u8>], u32, u32) -> Result<Vec<Vec<u8>>, String> + Send + Sync;

/// Each check's outcome, by encoder and settings.
static CHECKED: Mutex<Option<HashMap<String, Result<(), String>>>> = Mutex::new(None);

/// A hardware stream for these settings, with the encoder's name, if one may be used and passes.
pub(crate) fn open(s: &Settings) -> Option<(Box<dyn Backend>, String)> {
    let m = mode();
    if m == Mode::Off {
        return None;
    }
    #[cfg(windows)]
    {
        let found = crate::mf::encoders(windows::Win32::Media::MediaFoundation::MFVideoFormat_AV1);
        if found.is_empty() {
            return None;
        }
        let candidates = found
            .into_iter()
            .map(|f| {
                let f = std::sync::Arc::new(f);
                let (name, vendor) = (f.name.clone(), f.vendor.clone());
                Candidate {
                    name,
                    vendor,
                    open: Box::new(move |s: &Settings| {
                        crate::mf::Encoder::new(&f, windows::Win32::Media::MediaFoundation::MFVideoFormat_AV1, s).map(|e| Box::new(e) as Box<dyn Backend>)
                    }),
                }
            })
            .collect();
        let decode: std::sync::Arc<Decode> =
            std::sync::Arc::new(|p: &[Vec<u8>], w, h| crate::mf::decode(windows::Win32::Media::MediaFoundation::MFVideoFormat_AV1, p, w, h));
        choose(s, m, candidates, decode)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// The first candidate allowed by `mode` that passes its check, started for `s`.
pub(crate) fn choose(s: &Settings, mode: Mode, candidates: Vec<Candidate>, decode: std::sync::Arc<Decode>) -> Option<(Box<dyn Backend>, String)> {
    for c in candidates {
        if mode == Mode::Off || (mode == Mode::Verified && !VERIFIED.contains(&c.vendor.as_str())) {
            continue;
        }
        let key = format!("{}|{}|{}x{}|{}|{}", c.name, c.vendor, s.width, s.height, s.crf, s.max_kbps);
        let known = CHECKED.lock().unwrap().get_or_insert_with(HashMap::new).get(&key).cloned();
        let c = std::sync::Arc::new(c);
        let result = known.unwrap_or_else(|| {
            let r = check_in_time(&c, s, decode.clone());
            CHECKED.lock().unwrap().get_or_insert_with(HashMap::new).insert(key, r.clone());
            r
        });
        if result.is_ok() {
            if let Ok(b) = (c.open)(s) {
                return Some((b, c.name.clone()));
            }
        }
    }
    None
}

/// The check, on its own thread, failed if it takes longer than CHECK_TIMEOUT.
fn check_in_time(c: &std::sync::Arc<Candidate>, s: &Settings, decode: std::sync::Arc<Decode>) -> Result<(), String> {
    let (tx, rx) = std::sync::mpsc::channel();
    let (c, s) = (c.clone(), s.clone());
    std::thread::Builder::new()
        .name("av1-hardware-check".into())
        .spawn(move || {
            let _ = tx.send(check(&c, &s, &*decode));
        })
        .map_err(|e| e.to_string())?;
    rx.recv_timeout(CHECK_TIMEOUT).unwrap_or_else(|_| Err("the check took too long".into()))
}

/// Encodes every picture with `b`: the packets, one per picture.
fn encode_all(b: &mut dyn Backend, clip: &[Vec<u8>]) -> Result<Vec<Vec<u8>>, String> {
    let mut out = vec![];
    for (i, p) in clip.iter().enumerate() {
        b.send(p, i == 0)?;
        out.extend(b.ready()?);
    }
    out.extend(b.finish()?);
    Ok(out)
}

/// What the check measured: SVT-AV1's and the candidate's mean SSIM and bytes on the test clip.
#[derive(Debug)]
pub(crate) struct Measured {
    pub svt: (f64, usize),
    pub candidate: (f64, usize),
}

/// Whether candidate `c` keeps Panoram's quality at settings `s` (see the module's notes).
pub(crate) fn check(c: &Candidate, s: &Settings, decode: &Decode) -> Result<(), String> {
    let m = measure(c, s, decode)?;
    if m.candidate.0 < m.svt.0 - SSIM_SLACK {
        return Err(format!("SSIM {:.4}, SVT-AV1's {:.4}", m.candidate.0, m.svt.0));
    }
    if m.candidate.1 as f64 > m.svt.1 as f64 * SIZE_SLACK {
        return Err(format!("{} bytes, SVT-AV1's {}", m.candidate.1, m.svt.1));
    }
    Ok(())
}

pub(crate) fn measure(c: &Candidate, s: &Settings, decode: &Decode) -> Result<Measured, String> {
    let clip = test_clip(s.width as usize, s.height as usize);
    let mut svt = crate::Svt::new(s)?;
    let svt_packets = encode_all(&mut svt, &clip)?;
    let mut b = (c.open)(s)?;
    let packets = encode_all(&mut *b, &clip)?;
    if packets.len() != clip.len() {
        return Err(format!("{} packets for {} pictures", packets.len(), clip.len()));
    }
    for (i, p) in packets.iter().enumerate() {
        let (sequence_header, frame) = obu_stream(p).ok_or_else(|| format!("packet {i} isn't an AV1 OBU stream"))?;
        if !frame || (i == 0 && !sequence_header) {
            return Err(format!("packet {i} has no {}", if frame { "sequence header" } else { "frame" }));
        }
    }
    let quality = |packets: &[Vec<u8>]| -> Result<(f64, usize), String> {
        let pictures = decode(packets, s.width, s.height)?;
        if pictures.len() != clip.len() {
            return Err(format!("{} pictures decoded of {}", pictures.len(), clip.len()));
        }
        let n = (s.width * s.height) as usize;
        let mean = clip.iter().zip(&pictures).map(|(a, b)| ssim(&a[..n], b, s.width as usize, s.height as usize)).sum::<f64>() / clip.len() as f64;
        Ok((mean, packets.iter().map(|p| p.len()).sum()))
    };
    Ok(Measured { svt: quality(&svt_packets)?, candidate: quality(&packets)? })
}

/// Whether `p` is AV1 in its usual low-overhead form (each OBU with its size, IVF's and the
/// trainer's form), and if so whether it holds a sequence header and a frame.
pub(crate) fn obu_stream(p: &[u8]) -> Option<(bool, bool)> {
    let (mut at, mut seq, mut frame) = (0usize, false, false);
    while at < p.len() {
        let h = p[at];
        let kind = (h >> 3) & 0xF;
        if h & 0x80 != 0 || h & 0x02 == 0 {
            return None; // forbidden bit, or no size field
        }
        at += 1 + ((h >> 2) & 1) as usize;
        let mut size = 0u64;
        for i in 0..8 {
            let b = *p.get(at)?;
            at += 1;
            size |= ((b & 0x7F) as u64) << (7 * i);
            if b & 0x80 == 0 {
                break;
            }
        }
        at = at.checked_add(size as usize)?;
        if at > p.len() {
            return None;
        }
        match kind {
            1 => seq = true,
            3 | 6 => frame = true,
            2 | 4 | 5 | 7 | 8 | 15 => {}
            _ => return None,
        }
    }
    Some((seq, frame))
}

/// Mean SSIM of two w x h Y planes, over 8x8 windows every 4 pixels.
pub(crate) fn ssim(a: &[u8], b: &[u8], w: usize, h: usize) -> f64 {
    let (c1, c2) = ((0.01f64 * 255.0).powi(2), (0.03f64 * 255.0).powi(2));
    let (mut total, mut n) = (0.0, 0usize);
    let mut y = 0;
    while y + 8 <= h {
        let mut x = 0;
        while x + 8 <= w {
            let (mut sa, mut sb, mut saa, mut sbb, mut sab) = (0f64, 0f64, 0f64, 0f64, 0f64);
            for yy in y..y + 8 {
                for xx in x..x + 8 {
                    let (pa, pb) = (a[yy * w + xx] as f64, b[yy * w + xx] as f64);
                    sa += pa;
                    sb += pb;
                    saa += pa * pa;
                    sbb += pb * pb;
                    sab += pa * pb;
                }
            }
            let k = 64.0;
            let (ma, mb) = (sa / k, sb / k);
            let (va, vb, cov) = (saa / k - ma * ma, sbb / k - mb * mb, sab / k - ma * mb);
            total += ((2.0 * ma * mb + c1) * (2.0 * cov + c2)) / ((ma * ma + mb * mb + c1) * (va + vb + c2));
            n += 1;
            x += 4;
        }
        y += 4;
    }
    if n == 0 {
        1.0
    } else {
        total / n as f64
    }
}

/// A short clip like a recording's (8-bit 4:2:0 pictures): a dark window with a title bar, lines
/// of "text", a box moving across, and a still stretch in the middle.
pub(crate) fn test_clip(w: usize, h: usize) -> Vec<Vec<u8>> {
    let mut seed = 0x2545F491u32;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    };
    // Lines of text: (row, start, length) of light runs.
    let mut runs = vec![];
    let mut row = h / 8 + 4;
    while row + 4 < h {
        let mut x = 4 + (next() as usize % 12);
        while x + 8 < w {
            let len = 3 + next() as usize % 14;
            runs.push((row, x, len.min(w - x - 4)));
            x += len + 2 + next() as usize % 6;
        }
        row += 10;
    }
    (0..36)
        .map(|i| {
            let f = if (12..24).contains(&i) { 11 } else { i };
            let mut p = vec![0u8; w * h * 3 / 2];
            let (y, uv) = p.split_at_mut(w * h);
            for (r, v) in y.chunks_mut(w).enumerate() {
                v.fill(if r < h / 12 { 200 } else { 40 });
            }
            for &(r, x, len) in runs.iter().filter(|r| (r.0 / 10 + f) % 7 != 0) {
                for rr in r..r + 3 {
                    y[rr * w + x..rr * w + x + len].fill(180);
                }
            }
            let (bw, bh) = (w / 6, h / 4);
            let bx = (f * 3) % (w - bw);
            for r in h / 2..h / 2 + bh {
                y[r * w + bx..r * w + bx + bw].fill(220);
            }
            uv.fill(128);
            let (cw, uvn) = (w / 2, w * h / 4);
            for r in h / 4..(h / 2 + bh) / 2 {
                for c in bx / 2..(bx + bw) / 2 {
                    uv[r * cw + c] = 90;
                    uv[uvn + r * cw + c] = 160;
                }
            }
            p
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> Settings {
        Settings { width: 256, height: 144, crf: 40, max_kbps: 128 }
    }

    /// A candidate whose streams come from `make`.
    fn fake(vendor: &str, make: fn(&Settings) -> Result<Box<dyn Backend>, String>) -> Candidate {
        Candidate { name: format!("test {vendor}"), vendor: vendor.into(), open: Box::new(make) }
    }

    /// A stream that gives one packet per picture that isn't AV1.
    struct Garbage(usize);
    impl Backend for Garbage {
        fn send(&mut self, _: &[u8], _: bool) -> Result<(), String> {
            self.0 += 1;
            Ok(())
        }
        fn ready(&mut self) -> Result<Vec<Vec<u8>>, String> {
            Ok(std::mem::take(&mut self.0).checked_sub(0).map(|n| vec![b"not av1".to_vec(); n]).unwrap())
        }
        fn finish(&mut self) -> Result<Vec<Vec<u8>>, String> {
            self.ready()
        }
    }

    fn no_decoder() -> std::sync::Arc<Decode> {
        std::sync::Arc::new(|_: &[Vec<u8>], _, _| Err("no decoder".to_string()))
    }

    #[test]
    fn streams_stay_on_svt_unless_a_maker_is_verified_or_tried() {
        assert!(VERIFIED.is_empty(), "a maker added to VERIFIED needs its check seen passing on a real card");
        let good = |s: &Settings| crate::Svt::new(s).map(|e| Box::new(e) as Box<dyn Backend>);
        assert!(choose(&settings(), Mode::Verified, vec![fake("VEN_10DE", good)], no_decoder()).is_none());
        assert!(choose(&settings(), Mode::Off, vec![fake("VEN_10DE", good)], no_decoder()).is_none());
        // Panoram's own encoder: SVT-AV1 here (no maker is verified, and this computer has no
        // hardware AV1 encoder either).
        let e = crate::Encoder::new(&settings()).unwrap();
        assert!(e.kind().starts_with("SVT-AV1"), "{}", e.kind());
    }

    #[test]
    fn a_failing_check_falls_back() {
        let s = settings();
        // Not AV1 at all.
        let c = fake("VEN_TEST1", |_| Ok(Box::new(Garbage(0))));
        let err = check(&c, &s, &*no_decoder()).unwrap_err();
        assert!(err.contains("isn't an AV1 OBU stream"), "{err}");
        assert!(choose(&s, Mode::Try, vec![fake("VEN_TEST1", |_| Ok(Box::new(Garbage(0))))], no_decoder()).is_none());
        // AV1, but nothing can decode it to confirm its quality.
        let c = fake("VEN_TEST2", |s| crate::Svt::new(s).map(|e| Box::new(e) as Box<dyn Backend>));
        assert!(check(&c, &s, &*no_decoder()).is_err());
        // An encoder that can't start.
        let c = fake("VEN_TEST3", |_| Err("no such card".into()));
        assert!(check(&c, &s, &*no_decoder()).is_err());
    }

    #[test]
    fn obu_streams_are_recognised() {
        let s = settings();
        let mut e = crate::Svt::new(&s).unwrap();
        let packets = encode_all(&mut e, &test_clip(256, 144)).unwrap();
        assert_eq!(packets.len(), 36);
        assert_eq!(obu_stream(&packets[0]), Some((true, true)));
        assert!(packets.iter().all(|p| obu_stream(p).is_some_and(|(_, f)| f)));
        assert_eq!(obu_stream(b"not av1"), None);
        assert_eq!(obu_stream(&packets[0][..packets[0].len() - 1]), None, "cut short");
    }

    #[test]
    fn ssim_measures_likeness() {
        let clip = test_clip(128, 128);
        let y = |i: usize| clip[i][..128 * 128].to_vec();
        assert!((ssim(&y(0), &y(0), 128, 128) - 1.0).abs() < 1e-9);
        assert!(ssim(&y(0), &y(30), 128, 128) < 0.99);
        assert_eq!(clip[12], clip[23], "the still stretch");
    }

    /// The whole path a hardware encoder takes, passing: a candidate that is SVT-AV1 itself
    /// matches SVT-AV1, so it's chosen (with Windows' AV1 decoder to confirm it).
    #[cfg(windows)]
    #[test]
    fn a_passing_check_is_chosen() {
        let decode: std::sync::Arc<Decode> =
            std::sync::Arc::new(|p: &[Vec<u8>], w, h| crate::mf::decode(windows::Win32::Media::MediaFoundation::MFVideoFormat_AV1, p, w, h));
        let s = settings();
        let svt = |s: &Settings| crate::Svt::new(s).map(|e| Box::new(e) as Box<dyn Backend>);
        match measure(&fake("VEN_SELF", svt), &s, &*decode) {
            Err(err) if err.contains("no decoder") => {
                println!("skipped: Windows has no AV1 decoder here ({err})");
                return;
            }
            r => println!("{r:?}"),
        }
        let (_, name) = choose(&s, Mode::Try, vec![fake("VEN_SELF", svt)], decode).expect("chosen");
        assert_eq!(name, "test VEN_SELF");
    }
}
