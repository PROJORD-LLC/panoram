//! The system's own decoder for clips on macOS (see decode.rs): AVFoundation. Its decoders for AAC,
//! H.264, HEVC and ProRes come licensed with macOS, so Panoram ships none of its own for them.
//!
//! An AVAssetReader reads the file with one output per track: sound as 32-bit float samples at the
//! track's own rate and channel count, pictures as BGRA that Apple's decoder has already scaled
//! down. The reader can't seek, so a seek starts a new reader at that time.

use super::decode::{scaled, Decoder, Frame, Info, Packet};
use anyhow::{anyhow, bail, Result};
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::AnyObject;
use objc2_av_foundation::{
    AVAsset, AVAssetReader, AVAssetReaderStatus, AVAssetReaderTrackOutput, AVAssetTrack, AVMediaType, AVMediaTypeAudio, AVMediaTypeVideo, AVURLAsset,
};
use objc2_core_foundation::{CFString, CGAffineTransform};
use objc2_core_media::{kCMTimePositiveInfinity, CMAudioFormatDescriptionGetStreamBasicDescription, CMSampleBuffer, CMTime, CMTimeRange};
use objc2_core_video::{
    kCVPixelBufferHeightKey, kCVPixelBufferPixelFormatTypeKey, kCVPixelBufferWidthKey, kCVPixelFormatType_32BGRA, kCVReturnSuccess,
    CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress,
    CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
};
use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};
use std::path::Path;
use std::ptr::NonNull;

/// kAudioFormatLinearPCM ('lpcm'): plain samples, the only kind an asset reader hands back.
const LINEAR_PCM: u32 = 0x6C70_636D;

/// How far a video's pictures are turned for showing, clockwise. Phones store portrait video
/// sideways and say how to turn it in the track's preferred transform.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Turn {
    None,
    Quarter,
    Half,
    ThreeQuarters,
}

impl Turn {
    fn of(t: CGAffineTransform) -> Turn {
        let near = |v: f64, want: f64| (v - want).abs() < 0.01;
        let is = |a, b, c, d| near(t.a as f64, a) && near(t.b as f64, b) && near(t.c as f64, c) && near(t.d as f64, d);
        if is(0.0, 1.0, -1.0, 0.0) {
            Turn::Quarter
        } else if is(-1.0, 0.0, 0.0, -1.0) {
            Turn::Half
        } else if is(0.0, -1.0, 1.0, 0.0) {
            Turn::ThreeQuarters
        } else {
            // Upright, or something rarer (a mirror image): shown as stored.
            Turn::None
        }
    }

    fn sideways(self) -> bool {
        matches!(self, Turn::Quarter | Turn::ThreeQuarters)
    }

    /// A `w` x `h` RGBA picture, turned. Returns the new width, height and pixels.
    fn apply(self, w: usize, h: usize, rgba: Vec<u8>) -> (usize, usize, Vec<u8>) {
        if self == Turn::None {
            return (w, h, rgba);
        }
        let (nw, nh) = if self.sideways() { (h, w) } else { (w, h) };
        let mut out = vec![0u8; rgba.len()];
        for y in 0..nh {
            for x in 0..nw {
                // Where this shown pixel comes from in the stored picture.
                let (sx, sy) = match self {
                    Turn::Quarter => (y, h - 1 - x),
                    Turn::Half => (w - 1 - x, h - 1 - y),
                    Turn::ThreeQuarters => (w - 1 - y, x),
                    Turn::None => (x, y),
                };
                let s = (sy * w + sx) * 4;
                let d = (y * nw + x) * 4;
                out[d..d + 4].copy_from_slice(&rgba[s..s + 4]);
            }
        }
        (nw, nh, out)
    }
}

/// What a reader needs to start: the file and the tracks Panoram reads from it.
struct Source {
    asset: Retained<AVAsset>,
    audio: Option<Retained<AVAssetTrack>>,
    video: Option<Retained<AVAssetTrack>>,
    /// The size Apple's decoder scales pictures to, before they're turned.
    decode_size: (u32, u32),
    turn: Turn,
}

/// One track being read, with the next sample buffer already taken out so the two tracks can be
/// handed over in time order.
struct Lane {
    out: Retained<AVAssetReaderTrackOutput>,
    next: Option<Retained<CMSampleBuffer>>,
    video: bool,
}

/// One pass through the file, from the start or from a seek.
struct Reading {
    reader: Retained<AVAssetReader>,
    audio: Option<Lane>,
    video: Option<Lane>,
}

pub struct OsMac {
    src: Source,
    reading: Reading,
    info: Info,
}

// Apple's objects aren't marked Send in the bindings, since most aren't safe to use from two
// threads at once. The decoder never does that: one owner at a time makes, uses and drops it (the
// player moves it to the clip's own thread and uses it only there), and an asset, its reader and
// the reader's outputs aren't tied to the thread that made them, so moving them is safe.
unsafe impl Send for OsMac {}

pub fn open(path: &Path, max_w: u32) -> Result<Box<dyn Decoder>> {
    // Everything Apple's code hands back to be released "later" is released before this returns.
    autoreleasepool(|_| open_here(path, max_w))
}

fn open_here(path: &Path, max_w: u32) -> Result<Box<dyn Decoder>> {
    let path = std::path::absolute(path)?;
    let url = NSURL::from_file_path(&path).ok_or_else(|| anyhow!("not a file path macOS can open"))?;
    let asset = unsafe { AVURLAsset::URLAssetWithURL_options(&url, None) };
    let asset: Retained<AVAsset> = Retained::into_super(asset);
    let audio = sound_track(&asset, crate::lang::current().code);
    let mut video = first_track(&asset, unsafe { AVMediaTypeVideo });
    if audio.is_none() && video.is_none() {
        bail!("macOS finds no sound or video in this file");
    }

    let (mut decode_size, mut turn) = ((0, 0), Turn::None);
    if let Some(track) = &video {
        let size = unsafe { track.naturalSize() };
        turn = Turn::of(unsafe { track.preferredTransform() });
        let (w, h) = (size.width.abs().round() as u32, size.height.abs().round() as u32);
        // Scaled for the way it's shown (a portrait phone video is limited by its shown width),
        // then decoded at the stored shape of that size and turned afterwards.
        let (sw, sh) = if turn.sideways() { scaled(h, w, max_w) } else { scaled(w, h, max_w) };
        decode_size = if turn.sideways() { (sh, sw) } else { (sw, sh) };
        if decode_size.0 == 0 {
            // A video track with no size can't be decoded: the sound alone still plays.
            video = None;
        }
    }

    let duration = unsafe { asset.duration().seconds() };
    let duration = if duration.is_finite() && duration > 0.0 { duration } else { 0.0 };
    let mut src = Source { asset, audio, video, decode_size, turn };
    let reading = match start(&src, 0.0) {
        Ok(r) => r,
        // A picture format this Mac can't decode (an old macOS and a newer codec) shouldn't keep
        // the sound from playing.
        Err(_) if src.video.is_some() && src.audio.is_some() => {
            src.video = None;
            start(&src, 0.0)?
        }
        Err(e) => return Err(e),
    };

    let audio_info = reading.audio.as_ref().and_then(|l| l.next.as_deref()).and_then(sound_format);
    let video_info = reading.video.as_ref().and_then(|l| l.next.as_deref()).and_then(|sb| picture_size(sb, src.turn));
    if audio_info.is_none() && video_info.is_none() {
        bail!("macOS couldn't decode any sound or video in this file");
    }
    Ok(Box::new(OsMac { src, reading, info: Info { audio: audio_info, video: video_info, duration } }))
}

/// The track of this kind, if the file has one. The synchronous track list is deprecated in
/// favour of loading it in the background, but the decoder has its own thread and a file on disk
/// loads at once.
#[allow(deprecated)]
fn first_track(asset: &AVAsset, kind: Option<&AVMediaType>) -> Option<Retained<AVAssetTrack>> {
    unsafe { asset.tracksWithMediaType(kind?) }.firstObject()
}

/// The sound track a player would pick when there are several (a film with dubs): the enabled
/// one; if more than one is enabled (or none), the one in Pano's language (`lang`, "en" or
/// "pt-BR"); otherwise the first.
#[allow(deprecated)]
fn sound_track(asset: &AVAsset, lang: &str) -> Option<Retained<AVAssetTrack>> {
    let all = unsafe { asset.tracksWithMediaType(AVMediaTypeAudio?) }.to_vec();
    let enabled: Vec<_> = all.iter().filter(|t| unsafe { t.isEnabled() }).cloned().collect();
    let pool = if enabled.is_empty() { &all } else { &enabled };
    if pool.len() <= 1 {
        return pool.first().cloned();
    }
    let speaks = |t: &AVAssetTrack| {
        let tag = unsafe { t.extendedLanguageTag() }.map(|s| s.to_string());
        let code = unsafe { t.languageCode() }.map(|s| s.to_string());
        [tag, code].into_iter().flatten().any(|c| same_language(&c, lang))
    };
    pool.iter().find(|t| speaks(t)).or(pool.first()).cloned()
}

/// Whether a track's language tag ("en", "eng", "en-US", "por") is the same language as Pano's
/// code ("en", "pt-BR"). Files mostly carry ISO 639-2 three-letter codes, Pano two-letter ones.
fn same_language(tag: &str, pano: &str) -> bool {
    let main = |s: &str| s.split(['-', '_']).next().unwrap_or("").to_ascii_lowercase();
    let (tag, pano) = (main(tag), main(pano));
    if tag.is_empty() || tag == "und" {
        return false;
    }
    let two = match tag.as_str() {
        "eng" => "en",
        "spa" => "es",
        "fra" | "fre" => "fr",
        "hin" => "hi",
        "ita" => "it",
        "jpn" => "ja",
        "por" => "pt",
        "zho" | "chi" | "cmn" => "zh",
        other => other,
    };
    two == pano
}

/// A dictionary of settings for an asset reader's output.
fn settings(pairs: &[(&NSString, Retained<NSNumber>)]) -> Retained<NSDictionary<NSString, AnyObject>> {
    let keys: Vec<&NSString> = pairs.iter().map(|p| p.0).collect();
    let values: Vec<&AnyObject> = pairs.iter().map(|p| any(&p.1)).collect();
    NSDictionary::from_slices(&keys, &values)
}

fn any(n: &NSNumber) -> &AnyObject {
    n
}

/// Core Video's key names are CFStrings, which are the same objects as NSStrings.
fn cf_key(key: &CFString) -> &NSString {
    unsafe { &*(key as *const CFString).cast::<NSString>() }
}

/// Starts a reader at `from` seconds.
fn start(src: &Source, from: f64) -> Result<Reading> {
    let reader = unsafe { AVAssetReader::assetReaderWithAsset_error(&src.asset) }
        .map_err(|e| anyhow!("macOS can't read this file: {}", e.localizedDescription()))?;
    if from > 0.0 {
        let range = CMTimeRange { start: unsafe { CMTime::with_seconds(from, 600) }, duration: unsafe { kCMTimePositiveInfinity } };
        unsafe { reader.setTimeRange(range) };
    }

    let add = |track: &AVAssetTrack, settings: &NSDictionary<NSString, AnyObject>, video: bool| -> Result<Lane> {
        let out = unsafe { AVAssetReaderTrackOutput::assetReaderTrackOutputWithTrack_outputSettings(track, Some(settings)) };
        // Each buffer is copied out at once, so the reader can hand over its own memory.
        unsafe { out.setAlwaysCopiesSampleData(false) };
        if !unsafe { reader.canAddOutput(&out) } {
            bail!("macOS can't decode this file's {}", if video { "video" } else { "sound" });
        }
        unsafe { reader.addOutput(&out) };
        Ok(Lane { out, next: None, video })
    };

    let mut audio = match &src.audio {
        Some(track) => {
            // AVFAudio's setting names, whose values are their own names (AVFormatIDKey is
            // @"AVFormatIDKey"): written out rather than binding another framework for five strings.
            // No rate or channel count, so both stay the track's own.
            let s = settings(&[
                (&NSString::from_str("AVFormatIDKey"), NSNumber::new_u32(LINEAR_PCM)),
                (&NSString::from_str("AVLinearPCMIsFloatKey"), NSNumber::new_bool(true)),
                (&NSString::from_str("AVLinearPCMBitDepthKey"), NSNumber::new_u32(32)),
                (&NSString::from_str("AVLinearPCMIsBigEndianKey"), NSNumber::new_bool(false)),
                (&NSString::from_str("AVLinearPCMIsNonInterleaved"), NSNumber::new_bool(false)),
            ]);
            Some(add(track, &s, false)?)
        }
        None => None,
    };
    let mut video = match &src.video {
        Some(track) => {
            let s = settings(&[
                (cf_key(unsafe { kCVPixelBufferPixelFormatTypeKey }), NSNumber::new_u32(kCVPixelFormatType_32BGRA)),
                (cf_key(unsafe { kCVPixelBufferWidthKey }), NSNumber::new_u32(src.decode_size.0)),
                (cf_key(unsafe { kCVPixelBufferHeightKey }), NSNumber::new_u32(src.decode_size.1)),
            ]);
            Some(add(track, &s, true)?)
        }
        None => None,
    };

    if !unsafe { reader.startReading() } {
        bail!("macOS can't decode this file: {}", reader_error(&reader));
    }
    for lane in [&mut audio, &mut video].into_iter().flatten() {
        lane.next = pull(&reader, lane);
    }
    if unsafe { reader.status() } == AVAssetReaderStatus::Failed {
        bail!("macOS can't decode this file: {}", reader_error(&reader));
    }
    Ok(Reading { reader, audio, video })
}

fn reader_error(reader: &AVAssetReader) -> String {
    match unsafe { reader.error() } {
        Some(e) => e.localizedDescription().to_string(),
        None => "no reason given".into(),
    }
}

/// The lane's next buffer that holds something, None at its end. Buffers that only mark time
/// (no samples, no picture) are passed over.
fn pull(reader: &AVAssetReader, lane: &Lane) -> Option<Retained<CMSampleBuffer>> {
    loop {
        // Asking a reader that has stopped (finished, failed or cancelled) for more is an error in
        // Apple's code, so the lane ends there.
        if unsafe { reader.status() } != AVAssetReaderStatus::Reading {
            return None;
        }
        let sb = unsafe { lane.out.copyNextSampleBuffer() }?;
        let holds = if lane.video { unsafe { sb.image_buffer() }.is_some() } else { (unsafe { sb.num_samples() }) > 0 && unsafe { sb.data_buffer() }.is_some() };
        if holds {
            return Some(sb);
        }
    }
}

fn seconds(t: CMTime) -> f64 {
    let s = unsafe { t.seconds() };
    if s.is_finite() {
        s
    } else {
        0.0
    }
}

/// Sample rate and channel count of a sound buffer.
fn sound_format(sb: &CMSampleBuffer) -> Option<(u32, u16)> {
    let desc = unsafe { sb.format_description() }?;
    let asbd = unsafe { CMAudioFormatDescriptionGetStreamBasicDescription(&desc) };
    if asbd.is_null() {
        return None;
    }
    let asbd = unsafe { &*asbd };
    let (rate, channels) = (asbd.mSampleRate.round() as u32, asbd.mChannelsPerFrame as u16);
    (rate > 0 && channels > 0).then_some((rate, channels))
}

/// The shown size of a picture buffer, after turning.
fn picture_size(sb: &CMSampleBuffer, turn: Turn) -> Option<(u32, u32)> {
    let pb = unsafe { sb.image_buffer() }?;
    let (w, h) = (CVPixelBufferGetWidth(&pb) as u32, CVPixelBufferGetHeight(&pb) as u32);
    if w == 0 || h == 0 {
        return None;
    }
    Some(if turn.sideways() { (h, w) } else { (w, h) })
}

/// A sound buffer's interleaved samples.
fn samples(sb: &CMSampleBuffer) -> Option<Vec<f32>> {
    let block = unsafe { sb.data_buffer() }?;
    let len = unsafe { block.data_length() } / 4;
    if len == 0 {
        return None;
    }
    let mut out = vec![0f32; len];
    // Copied rather than read in place: the buffer's memory may come in several pieces.
    let dest = NonNull::from(&mut out[..]).cast();
    (unsafe { block.copy_data_bytes(0, len * 4, dest) } == 0).then_some(out)
}

/// A picture buffer as an RGBA frame, turned upright.
fn picture(sb: &CMSampleBuffer, turn: Turn, at: f64) -> Option<Frame> {
    let pb = unsafe { sb.image_buffer() }?;
    if unsafe { CVPixelBufferLockBaseAddress(&pb, CVPixelBufferLockFlags::ReadOnly) } != kCVReturnSuccess {
        return None;
    }
    let (w, h) = (CVPixelBufferGetWidth(&pb), CVPixelBufferGetHeight(&pb));
    let stride = CVPixelBufferGetBytesPerRow(&pb);
    let base = CVPixelBufferGetBaseAddress(&pb) as *const u8;
    let mut rgba = Vec::with_capacity(w * h * 4);
    // Rows can be padded past the picture's width, so each row starts at its own stride.
    if !base.is_null() && stride >= w * 4 {
        for y in 0..h {
            let row = unsafe { std::slice::from_raw_parts(base.add(y * stride), w * 4) };
            for p in row.chunks_exact(4) {
                // BGRA to RGBA. Video has no transparency, so alpha is always opaque.
                rgba.extend_from_slice(&[p[2], p[1], p[0], 255]);
            }
        }
    }
    unsafe { CVPixelBufferUnlockBaseAddress(&pb, CVPixelBufferLockFlags::ReadOnly) };
    if w == 0 || h == 0 || rgba.len() != w * h * 4 {
        return None;
    }
    let (w, h, rgba) = turn.apply(w, h, rgba);
    Some(Frame { w: w as u32, h: h as u32, rgba, at })
}

impl OsMac {
    fn next_here(&mut self) -> Result<Option<Packet>> {
        loop {
            let r = &mut self.reading;
            let when = |lane: &Option<Lane>| lane.as_ref().and_then(|l| l.next.as_ref()).map(|sb| seconds(unsafe { sb.presentation_time_stamp() }));
            // The track that's behind goes next, so sound and pictures come in time order.
            let lane = match (when(&r.audio), when(&r.video)) {
                (None, None) => {
                    if unsafe { r.reader.status() } == AVAssetReaderStatus::Failed {
                        bail!("macOS stopped decoding the clip: {}", reader_error(&r.reader));
                    }
                    return Ok(None);
                }
                (Some(a), Some(v)) if v < a => r.video.as_mut(),
                (None, Some(_)) => r.video.as_mut(),
                _ => r.audio.as_mut(),
            };
            let Some(lane) = lane else { return Ok(None) };
            let Some(sb) = lane.next.take() else { continue };
            lane.next = pull(&r.reader, lane);
            // A little sound can start before zero (an encoder's priming); it plays from the start.
            let at = seconds(unsafe { sb.presentation_time_stamp() }).max(0.0);
            let packet = if lane.video { picture(&sb, self.src.turn, at).map(Packet::Video) } else { samples(&sb).map(|samples| Packet::Audio { at, samples }) };
            if let Some(p) = packet {
                return Ok(Some(p));
            }
        }
    }
}

impl Decoder for OsMac {
    fn info(&self) -> &Info {
        &self.info
    }

    fn next(&mut self) -> Result<Option<Packet>> {
        autoreleasepool(|_| self.next_here())
    }

    fn seek(&mut self, secs: f64) -> Result<()> {
        autoreleasepool(|_| {
            unsafe { self.reading.reader.cancelReading() };
            self.reading = start(&self.src, secs.max(0.0))?;
            Ok(())
        })
    }
}

impl Drop for Reading {
    fn drop(&mut self) {
        // Stops the decoders' work at once rather than when the last reference goes.
        if unsafe { self.reader.status() } == AVAssetReaderStatus::Reading {
            unsafe { self.reader.cancelReading() };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::process::Command;

    /// A folder for this test's files.
    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("panoram-macos-{name}-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&d);
        d
    }

    /// Makes a test file with ffmpeg, or None (with a note) when ffmpeg isn't installed or can't
    /// make that kind of file.
    fn make(name: &str, args: &[&str]) -> Option<PathBuf> {
        let out = dir(name).join(name);
        let run = Command::new("ffmpeg").args(["-y", "-v", "error"]).args(args).arg(&out).output();
        match run {
            Err(_) => {
                println!("skipped {name}: ffmpeg isn't installed");
                None
            }
            Ok(o) if !o.status.success() => {
                println!("skipped {name}: ffmpeg couldn't make it: {}", String::from_utf8_lossy(&o.stderr));
                None
            }
            Ok(_) => Some(out),
        }
    }

    /// Red on the left half, blue on the right, two seconds at 30 frames a second.
    const PICTURE: &str = "color=c=red:s=640x720:r=30[a];color=c=blue:s=640x720:r=30[b];[a][b]hstack[out0]";
    /// Red on top, blue below.
    const PICTURE_TALL: &str = "color=c=red:s=1280x360:r=30[a];color=c=blue:s=1280x360:r=30[b];[a][b]vstack[out0]";
    /// ffmpeg's sine source plays at an eighth of full scale (peaks near 0.125).
    const SOUND: &str = "sine=frequency=440:sample_rate=48000";

    fn video_args<'a>(picture: &'a str, codec: &'a [&'a str], sound: Option<&'a [&'a str]>) -> Vec<&'a str> {
        let mut a = vec!["-f", "lavfi", "-i", picture];
        if sound.is_some() {
            a.extend(["-f", "lavfi", "-i", SOUND]);
        }
        a.extend(["-t", "2"]);
        a.extend(codec);
        match sound {
            Some(s) => {
                a.extend(["-ac", "2"]);
                a.extend(s);
            }
            None => a.push("-an"),
        }
        a
    }

    struct Seen {
        samples: usize,
        frames: Vec<Frame>,
        loud: f32,
    }

    /// Reads the whole clip, checking packets come in time order.
    fn read_all(d: &mut Box<dyn Decoder>) -> Seen {
        let mut seen = Seen { samples: 0, frames: Vec::new(), loud: 0.0 };
        let mut latest = 0.0f64;
        let mut last_frame = -1.0f64;
        while let Some(p) = d.next().unwrap() {
            let at = match &p {
                Packet::Audio { at, .. } => *at,
                Packet::Video(f) => f.at,
            };
            assert!(at >= latest - 0.25, "a packet at {at} came after one at {latest}");
            latest = latest.max(at);
            match p {
                Packet::Audio { samples, .. } => {
                    seen.samples += samples.len();
                    seen.loud = samples.iter().fold(seen.loud, |m, s| m.max(s.abs()));
                }
                Packet::Video(f) => {
                    assert!(f.at > last_frame, "frame at {} after one at {last_frame}", f.at);
                    last_frame = f.at;
                    assert_eq!(f.rgba.len(), (f.w * f.h * 4) as usize);
                    seen.frames.push(f);
                }
            }
        }
        seen
    }

    fn pixel(f: &Frame, x: u32, y: u32) -> [u8; 3] {
        let i = ((y * f.w + x) * 4) as usize;
        [f.rgba[i], f.rgba[i + 1], f.rgba[i + 2]]
    }

    fn red(p: [u8; 3]) -> bool {
        p[0] > 180 && p[1] < 80 && p[2] < 80
    }

    fn blue(p: [u8; 3]) -> bool {
        p[2] > 180 && p[0] < 80 && p[1] < 80
    }

    /// Opens a 1280x720 two-second clip with sound and checks everything a player relies on.
    fn check_video_with_sound(name: &str, codec: &[&str], sound: &[&str]) {
        let Some(p) = make(name, &video_args(PICTURE, codec, Some(sound))) else { return };
        let mut d = open(&p, 640).unwrap_or_else(|e| panic!("{name}: {e}"));
        let info = d.info().clone();
        println!("{name}: {info:?}");
        assert_eq!(info.video, Some((640, 360)), "{name}");
        let (rate, ch) = info.audio.unwrap_or_else(|| panic!("{name}: no sound"));
        assert_eq!((rate, ch), (48000, 2), "{name}");
        assert!((info.duration - 2.0).abs() < 0.1, "{name}: {}", info.duration);

        let seen = read_all(&mut d);
        let want = (rate * 2 * ch as u32) as f64;
        assert!((seen.samples as f64 - want).abs() / want < 0.05, "{name}: {} samples, want about {want}", seen.samples);
        assert!(seen.loud > 0.05, "{name}: silent ({})", seen.loud);
        assert!((55..=65).contains(&seen.frames.len()), "{name}: {} frames", seen.frames.len());
        assert!(seen.frames[0].at < 0.05, "{name}: first frame at {}", seen.frames[0].at);
        let f = &seen.frames[10];
        assert_eq!((f.w, f.h), (640, 360), "{name}");
        // Red on the left and blue on the right: the colours aren't swapped and the rows aren't
        // reversed.
        assert!(red(pixel(f, 160, 180)), "{name}: left is {:?}", pixel(f, 160, 180));
        assert!(blue(pixel(f, 480, 180)), "{name}: right is {:?}", pixel(f, 480, 180));

        d.seek(1.0).unwrap();
        let (mut sound_at, mut frame_at) = (None, None);
        while sound_at.is_none() || frame_at.is_none() {
            match d.next().unwrap() {
                Some(Packet::Audio { at, .. }) => sound_at = sound_at.or(Some(at)),
                Some(Packet::Video(f)) => frame_at = frame_at.or(Some(f.at)),
                None => break,
            }
        }
        println!("{name}: after seek(1.0), sound at {sound_at:?}, video at {frame_at:?}");
        for at in [sound_at, frame_at] {
            let at = at.unwrap_or_else(|| panic!("{name}: nothing after the seek"));
            assert!((0.8..=1.1).contains(&at), "{name}: {at}");
        }
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn mp4_h264_aac() {
        check_video_with_sound("clip.mp4", &["-c:v", "libx264", "-pix_fmt", "yuv420p"], &["-c:a", "aac"]);
    }

    #[test]
    fn mov_h264_aac() {
        check_video_with_sound("clip.mov", &["-c:v", "libx264", "-pix_fmt", "yuv420p"], &["-c:a", "aac"]);
    }

    #[test]
    fn m4v_h264_aac() {
        check_video_with_sound("clip.m4v", &["-c:v", "libx264", "-pix_fmt", "yuv420p"], &["-c:a", "aac"]);
    }

    #[test]
    fn mov_hevc() {
        check_video_with_sound("hevc.mov", &["-c:v", "libx265", "-tag:v", "hvc1", "-pix_fmt", "yuv420p"], &["-c:a", "aac"]);
    }

    #[test]
    fn mov_prores() {
        check_video_with_sound("prores.mov", &["-c:v", "prores_ks", "-profile:v", "2"], &["-c:a", "pcm_s16le"]);
    }

    fn check_sound_only(name: &str, codec: &[&str]) {
        let mut args = vec!["-f", "lavfi", "-i", SOUND, "-t", "2", "-ac", "2"];
        args.extend(codec);
        let Some(p) = make(name, &args) else { return };
        let mut d = open(&p, 640).unwrap_or_else(|e| panic!("{name}: {e}"));
        let info = d.info().clone();
        println!("{name}: {info:?}");
        assert_eq!(info.video, None);
        assert_eq!(info.audio, Some((48000, 2)), "{name}");
        assert!((info.duration - 2.0).abs() < 0.1, "{name}: {}", info.duration);
        let seen = read_all(&mut d);
        assert!(seen.frames.is_empty());
        let want = 48000.0 * 2.0 * 2.0;
        assert!((seen.samples as f64 - want).abs() / want < 0.05, "{name}: {} samples", seen.samples);
        assert!(seen.loud > 0.05, "{name}: silent");
        d.seek(1.0).unwrap();
        let Some(Packet::Audio { at, .. }) = d.next().unwrap() else { panic!("{name}: nothing after the seek") };
        println!("{name}: after seek(1.0), sound at {at}");
        assert!((0.8..=1.1).contains(&at), "{name}: {at}");
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn m4a_aac() {
        check_sound_only("sound.m4a", &["-c:a", "aac"]);
    }

    #[test]
    fn mp3() {
        // Panoram reads MP3 itself (free.rs); macOS's decoder reads it too, should that ever fail.
        check_sound_only("sound.mp3", &["-c:a", "libmp3lame"]);
    }

    #[test]
    fn video_without_sound() {
        let Some(p) = make("silent.mp4", &video_args(PICTURE, &["-c:v", "libx264", "-pix_fmt", "yuv420p"], None)) else { return };
        let mut d = open(&p, 640).unwrap();
        println!("silent.mp4: {:?}", d.info());
        assert_eq!(d.info().audio, None);
        assert_eq!(d.info().video, Some((640, 360)));
        let seen = read_all(&mut d);
        assert_eq!(seen.samples, 0);
        assert!((55..=65).contains(&seen.frames.len()), "{} frames", seen.frames.len());
        d.seek(1.0).unwrap();
        let Some(Packet::Video(f)) = d.next().unwrap() else { panic!("nothing after the seek") };
        assert!((0.8..=1.1).contains(&f.at), "{}", f.at);
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn small_video_keeps_its_size() {
        let Some(p) = make("small.mp4", &["-f", "lavfi", "-i", "testsrc=size=320x240:rate=30", "-t", "1", "-c:v", "libx264", "-pix_fmt", "yuv420p"]) else { return };
        let mut d = open(&p, 640).unwrap();
        assert_eq!(d.info().video, Some((320, 240)));
        let seen = read_all(&mut d);
        let f = &seen.frames[5];
        assert!(f.rgba.chunks_exact(4).any(|p| p[0] > 100 || p[1] > 100 || p[2] > 100), "all dark");
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn turns_a_phone_video_upright() {
        // Colour bars stored landscape with a quarter turn, as phones store portrait video.
        // ffmpeg's display_rotation is counter-clockwise, so the bars' top row (grey on the left,
        // blue on the right) ends up down the left side, blue at the top and grey at the bottom.
        let flat_args = ["-f", "lavfi", "-i", "smptebars=size=1280x720:rate=30", "-t", "1", "-c:v", "libx264", "-pix_fmt", "yuv420p"];
        let Some(flat) = make("flat.mp4", &flat_args) else { return };
        let Some(p) = make("turned.mp4", &["-display_rotation", "90", "-i", flat.to_str().unwrap(), "-c", "copy"]) else { return };
        let mut d = open(&p, 640).unwrap();
        println!("turned.mp4: {:?}", d.info());
        // 1280x720 turned is 720x1280, scaled to 640 wide.
        assert_eq!(d.info().video, Some((640, 1136)));
        let seen = read_all(&mut d);
        let f = &seen.frames[10];
        assert_eq!((f.w, f.h), (640, 1136));
        let (top, yellow_row, bottom) = (pixel(f, 80, 1136 / 14), pixel(f, 80, 1136 * 11 / 14), pixel(f, 80, 1136 * 13 / 14));
        println!("turned.mp4: top left {top:?}, near the bottom {yellow_row:?}, bottom left {bottom:?}");
        assert!(top[2] > 150 && top[0] < 80 && top[1] < 80, "top left should be blue: {top:?}");
        assert!(yellow_row[0] > 150 && yellow_row[1] > 150 && yellow_row[2] < 80, "yellow expected: {yellow_row:?}");
        assert!(bottom.iter().all(|&c| c > 150), "bottom left should be grey: {bottom:?}");
        let _ = std::fs::remove_dir_all(flat.parent().unwrap());
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    /// The pitch of the first channel, from how often it crosses zero.
    fn pitch(d: &mut Box<dyn Decoder>) -> f64 {
        let (rate, ch) = d.info().audio.unwrap();
        let mut first = Vec::new();
        while let Some(p) = d.next().unwrap() {
            if let Packet::Audio { samples, .. } = p {
                first.extend(samples.iter().step_by(ch as usize).copied());
            }
        }
        let crossings = first.windows(2).filter(|w| (w[0] < 0.0) != (w[1] < 0.0)).count();
        crossings as f64 / 2.0 / (first.len() as f64 / rate as f64)
    }

    /// Two sound tracks: 440 Hz in French, 880 Hz in English, with the given dispositions.
    fn two_tracks(name: &str, dispositions: [&str; 2]) -> Option<PathBuf> {
        make(
            name,
            &[
                "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000", "-f", "lavfi", "-i", "sine=frequency=880:sample_rate=48000",
                "-t", "1", "-map", "0", "-map", "1", "-c:a", "aac", "-metadata:s:a:0", "language=fra", "-metadata:s:a:1", "language=eng",
                "-disposition:a:0", dispositions[0], "-disposition:a:1", dispositions[1],
            ],
        )
    }

    #[test]
    fn picks_the_sound_track_in_panos_language() {
        // Both tracks enabled: the English one, in Pano's language.
        let Some(p) = two_tracks("both.mp4", ["default", "default"]) else { return };
        let url = NSURL::from_file_path(&p).unwrap();
        let asset: Retained<AVAsset> = Retained::into_super(unsafe { AVURLAsset::URLAssetWithURL_options(&url, None) });
        let langs: Vec<_> = {
            #[allow(deprecated)]
            let all = unsafe { asset.tracksWithMediaType(AVMediaTypeAudio.unwrap()) }.to_vec();
            all.iter().map(|t| (unsafe { t.isEnabled() }, unsafe { t.languageCode() }.map(|s| s.to_string()), unsafe { t.extendedLanguageTag() }.map(|s| s.to_string()))).collect()
        };
        println!("both.mp4 tracks (enabled, language, tag): {langs:?}");
        let en = sound_track(&asset, "en").unwrap();
        let fr = sound_track(&asset, "fr").unwrap();
        println!("both.mp4: en picks {:?}, fr picks {:?}", unsafe { en.languageCode() }, unsafe { fr.languageCode() });
        assert!(same_language(&unsafe { en.languageCode() }.unwrap().to_string(), "en"));
        assert!(same_language(&unsafe { fr.languageCode() }.unwrap().to_string(), "fr"));
        // And through the decoder, in Pano's language (English unless a test changed it).
        let mut d = open(&p, 640).unwrap();
        let hz = pitch(&mut d);
        println!("both.mp4: decoded pitch {hz:.0} Hz");
        if crate::lang::current().code == "en" {
            assert!((hz - 880.0).abs() < 30.0, "{hz}");
        }
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn picks_the_enabled_sound_track() {
        // Only the French track is enabled: it plays even though Pano speaks English.
        let Some(p) = two_tracks("one.mp4", ["default", "0"]) else { return };
        let mut d = open(&p, 640).unwrap();
        let hz = pitch(&mut d);
        println!("one.mp4: decoded pitch {hz:.0} Hz");
        assert!((hz - 440.0).abs() < 30.0, "{hz}");
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn knows_language_codes() {
        assert!(same_language("en", "en"));
        assert!(same_language("eng", "en"));
        assert!(same_language("en-US", "en"));
        assert!(same_language("por", "pt-BR"));
        assert!(same_language("pt-BR", "pt-BR"));
        assert!(same_language("zh-Hans", "zh"));
        assert!(!same_language("fra", "en"));
        assert!(!same_language("und", "en"));
        assert!(!same_language("", "en"));
    }

    #[test]
    fn turns_pictures_the_right_way() {
        // A 2x1 picture: red, then blue.
        let px = vec![255, 0, 0, 255, 0, 0, 255, 255];
        // A quarter turn clockwise puts the left pixel on top.
        assert_eq!(Turn::Quarter.apply(2, 1, px.clone()), (1, 2, px.clone()));
        assert_eq!(Turn::ThreeQuarters.apply(2, 1, px.clone()), (1, 2, vec![0, 0, 255, 255, 255, 0, 0, 255]));
        assert_eq!(Turn::Half.apply(2, 1, px.clone()), (2, 1, vec![0, 0, 255, 255, 255, 0, 0, 255]));
    }

    #[test]
    fn a_file_that_isnt_media_fails_plainly() {
        let p = dir("text").join("notes.mp4");
        std::fs::write(&p, b"not a video").unwrap();
        let e = open(&p, 640).err().expect("a text file opened as a clip");
        println!("text file: {e}");
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }
}
