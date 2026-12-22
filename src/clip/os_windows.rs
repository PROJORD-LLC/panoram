//! The system's own decoder for clips on Windows (see decode.rs): Media Foundation's Source
//! Reader. Windows' licence covers the AAC, H.264 and HEVC decoders it uses, so Panoram ships
//! none of its own. HEVC works only when the HEVC Video Extensions are installed from the
//! Microsoft Store; without them the error says so.
//!
//! Threading: Media Foundation's objects are free-threaded (they live in COM's multithreaded
//! apartment and need no marshalling), so the decoder can be created on one thread and used on
//! another. Every call that touches Media Foundation first joins the multithreaded apartment on
//! the calling thread (once per thread, see `com`), which makes the move between threads safe and
//! is why `MfDecoder` can promise `Send` even though the `windows` crate's interface wrappers
//! don't. The decoder is never shared between threads at the same time (`&mut self` for reads).

use super::decode::{scaled, Decoder, Frame, Info, Packet};
use anyhow::{anyhow, bail, Context, Result};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows::core::{Interface, GUID, PCWSTR};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PROPVARIANT};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
use windows::Win32::System::Variant::{VT_I8, VT_LPWSTR, VT_UI8};

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const SOURCE: u32 = MF_SOURCE_READER_MEDIASOURCE.0 as u32;
/// Media Foundation counts time in 100-nanosecond units.
const TICKS: f64 = 10_000_000.0;
const HEVC_NEEDED: &str = "this video is in HEVC, which Windows plays only with the HEVC Video Extensions from the Microsoft Store";

/// Joins COM's multithreaded apartment on this thread, once, and leaves it when the thread ends.
/// A thread already in a single-threaded apartment stays there: Media Foundation's objects work
/// from either.
struct Com(bool);
impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}
thread_local!(static COM: Com = Com(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok()));
fn com() {
    COM.with(|_| {});
}

/// Media Foundation stays started while any decoder is open (MFStartup and MFShutdown count).
struct Started;
impl Started {
    fn new() -> Result<Self> {
        com();
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) }.context("Windows' media decoder didn't start")?;
        Ok(Started)
    }
}
impl Drop for Started {
    fn drop(&mut self) {
        com();
        unsafe {
            let _ = MFShutdown();
        }
    }
}

/// The pictures as the video processor hands them over.
#[derive(Default)]
struct Picture {
    /// The frame's full size, and the part of it that shows (H.264 pads 1080 rows to 1088).
    w: u32,
    h: u32,
    show: (u32, u32, u32, u32),
    /// Bytes from one row to the next, negative when the image is stored bottom row first.
    stride: i32,
}

pub struct MfDecoder {
    // Released before `_mf` shuts Media Foundation down (fields drop in this order).
    reader: IMFSourceReader,
    info: Info,
    audio: bool,
    video: bool,
    /// The sound track being played (a file can hold several, see `pick_audio`).
    audio_stream: u32,
    /// How far the stored pictures must turn, counter-clockwise, to stand upright (0, 90, 180 or
    /// 270): phones store portrait video sideways and tag the turn.
    turn: u32,
    /// How far each stream has got, in seconds, and whether it has ended: the one behind is read
    /// next, so sound and pictures come out in time order.
    audio_t: f64,
    video_t: f64,
    audio_done: bool,
    video_done: bool,
    pic: Picture,
    /// For each column of the scaled picture (before turning), the byte where its source pixel
    /// starts in a row (reused).
    xmap: Vec<usize>,
    /// After a seek, packets that end before this are dropped (the reader starts at the key
    /// frame before the spot, which can be seconds earlier).
    skip_until: f64,
    _mf: Started,
}

// See the comment at the top: the objects are free-threaded and every use joins the MTA first.
unsafe impl Send for MfDecoder {}

pub fn open(path: &Path, max_w: u32) -> Result<Box<dyn Decoder>> {
    let mf = Started::new()?;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    unsafe {
        let mut attrs: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attrs, 1)?;
        let attrs = attrs.ok_or_else(|| anyhow!("Windows' media decoder didn't start"))?;
        // Advanced processing converts to RGB and also resizes, so big videos arrive small.
        attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
        let reader = MFCreateSourceReaderFromURL(PCWSTR(wide.as_ptr()), &attrs).context("Windows can't read this file")?;
        // Which sound track a player would choose, read before the selection is cleared.
        let audio_stream = pick_audio(&reader, path).unwrap_or(MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32);
        let _ = reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false);

        let mut info = Info::default();
        let audio = reader.GetNativeMediaType(audio_stream, 0).is_ok() && {
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
            reader.SetStreamSelection(audio_stream, true).is_ok() && reader.SetCurrentMediaType(audio_stream, None, &t).is_ok()
        };
        if audio {
            let cur = reader.GetCurrentMediaType(audio_stream)?;
            let rate = cur.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?;
            let channels = cur.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)?.clamp(1, u16::MAX as u32) as u16;
            info.audio = Some((rate, channels));
        } else {
            let _ = reader.SetStreamSelection(audio_stream, false);
        }

        let mut video = false;
        if let Ok(native) = reader.GetNativeMediaType(VIDEO, 0) {
            let hevc = native.GetGUID(&MF_MT_SUBTYPE).map_or(false, |g| g == MFVideoFormat_HEVC || g == MFVideoFormat_HEVC_ES);
            let (w, h) = frame_size(&native);
            let (_, _, sw, sh) = shown(&native, w, h);
            // Phone videos are stored sideways with a turn to show them by. The shown shape is the
            // turned one. The video processor turns the pictures itself (to fit them in the
            // size asked for); any turn it leaves is done while converting (see
            // `read_picture_type`).
            let sideways = native.GetUINT32(&MF_MT_VIDEO_ROTATION).is_ok_and(|r| r % 180 == 90);
            let (ow, oh) = if sideways { scaled(sh, sw, max_w) } else { scaled(sw, sh, max_w) };
            let rgb = |size: bool| -> windows::core::Result<IMFMediaType> {
                let t = MFCreateMediaType()?;
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
                if size && ow > 0 {
                    t.SetUINT64(&MF_MT_FRAME_SIZE, (ow as u64) << 32 | oh as u64)?;
                }
                Ok(t)
            };
            let _ = reader.SetStreamSelection(VIDEO, true);
            // Ask for the small size first; if the processor won't resize, take the full size
            // and scale here.
            video = reader.SetCurrentMediaType(VIDEO, None, &rgb(true)?).is_ok() || reader.SetCurrentMediaType(VIDEO, None, &rgb(false)?).is_ok();
            if !video {
                let _ = reader.SetStreamSelection(VIDEO, false);
                if hevc {
                    bail!(HEVC_NEEDED);
                }
                if !audio {
                    bail!("Windows has no decoder for this video's format");
                }
                // A picture format Windows can't decode, beside sound it can: play the sound.
            } else if ow > 0 {
                info.video = Some((ow, oh));
            }
        }
        if !audio && !video {
            bail!("no sound or pictures Windows can play in this file");
        }

        info.duration = duration(&reader);
        let video = video && info.video.is_some();
        let mut d = MfDecoder {
            reader,
            info,
            audio,
            video,
            audio_stream,
            turn: 0,
            audio_t: 0.0,
            video_t: 0.0,
            audio_done: !audio,
            video_done: !video,
            pic: Picture::default(),
            xmap: Vec::new(),
            skip_until: f64::NEG_INFINITY,
            _mf: mf,
        };
        if d.video {
            d.read_picture_type()?;
        }
        Ok(Box::new(d))
    }
}

/// Width and height from a media type (packed into one number: width high, height low).
fn frame_size(t: &IMFMediaType) -> (u32, u32) {
    match unsafe { t.GetUINT64(&MF_MT_FRAME_SIZE) } {
        Ok(v) => ((v >> 32) as u32, v as u32),
        Err(_) => (0, 0),
    }
}

/// The part of a `w` x `h` frame that shows: x, y, width, height.
fn shown(t: &IMFMediaType, w: u32, h: u32) -> (u32, u32, u32, u32) {
    let mut area = MFVideoArea::default();
    let bytes = unsafe { std::slice::from_raw_parts_mut(&mut area as *mut MFVideoArea as *mut u8, std::mem::size_of::<MFVideoArea>()) };
    if unsafe { t.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, bytes, None) }.is_ok() {
        let (x, y) = (area.OffsetX.value.max(0) as u32, area.OffsetY.value.max(0) as u32);
        let (aw, ah) = (area.Area.cx.max(0) as u32, area.Area.cy.max(0) as u32);
        if aw > 0 && ah > 0 && x + aw <= w && y + ah <= h {
            return (x, y, aw, ah);
        }
    }
    (0, 0, w, h)
}

fn duration(reader: &IMFSourceReader) -> f64 {
    match unsafe { reader.GetPresentationAttribute(SOURCE, &MF_PD_DURATION) } {
        Ok(v) => unsafe {
            let inner = &v.Anonymous.Anonymous;
            if inner.vt == VT_UI8 {
                inner.Anonymous.uhVal as f64 / TICKS
            } else {
                0.0
            }
        },
        Err(_) => 0.0,
    }
}

/// A sound track: its stream number, whether the file marks it to play by default, and its
/// language tag.
struct Track {
    stream: u32,
    default: bool,
    lang: Option<String>,
}

/// The sound track a player would choose: the one the file marks as default; if that doesn't
/// settle it, the one in Pano's language; else the first. None when there's no sound.
///
/// Media Foundation's own starting selection always holds exactly one sound track and ignores
/// the file's marks, and its stream numbers don't follow the file's track numbers (checked with
/// ffmpeg's files: it lists the tracks in reverse). So the mark is read from the file itself: in
/// MP4, M4A and MOV it's the track's "enabled" flag, and a track is matched to Media
/// Foundation's stream by its language and sample rate. When that can't tell them apart, or
/// for other files, it goes by language.
fn pick_audio(reader: &IMFSourceReader, path: &Path) -> Option<u32> {
    let file = iso_sound_tracks(path).unwrap_or_default();
    let mut tracks = Vec::new();
    for i in 0..64u32 {
        let t = match unsafe { reader.GetNativeMediaType(i, 0) } {
            Ok(t) => t,
            Err(e) if e.code() == MF_E_INVALIDSTREAMNUMBER => break,
            Err(_) => continue,
        };
        if unsafe { t.GetGUID(&MF_MT_MAJOR_TYPE) }.ok() != Some(MFMediaType_Audio) {
            continue;
        }
        let lang = language(reader, i);
        let rate = unsafe { t.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND) }.ok();
        let default = file_default(&file, lang.as_deref(), rate);
        tracks.push(Track { stream: i, default, lang });
    }
    choose(&tracks, crate::lang::current().code)
}

fn choose(tracks: &[Track], want: &str) -> Option<u32> {
    let defaults: Vec<&Track> = tracks.iter().filter(|t| t.default).collect();
    if defaults.len() == 1 {
        return Some(defaults[0].stream);
    }
    let pool: Vec<&Track> = if defaults.is_empty() { tracks.iter().collect() } else { defaults };
    let want = primary(want);
    pool.iter().find(|t| !want.is_empty() && t.lang.as_deref().map(primary) == Some(want)).or(pool.first()).map(|t| t.stream)
}

/// A language tag's main language as two letters: "en", "eng" and "en-US" are all "en".
fn primary(tag: &str) -> &'static str {
    let main = tag.split(['-', '_']).next().unwrap_or("").trim().to_ascii_lowercase();
    const THREE: [(&str, &str); 12] = [
        ("eng", "en"),
        ("spa", "es"),
        ("fra", "fr"),
        ("fre", "fr"),
        ("ita", "it"),
        ("por", "pt"),
        ("hin", "hi"),
        ("jpn", "ja"),
        ("zho", "zh"),
        ("chi", "zh"),
        ("deu", "de"),
        ("ger", "de"),
    ];
    const TWO: [&str; 9] = ["en", "es", "fr", "it", "pt", "hi", "ja", "zh", "de"];
    THREE.iter().find(|(t, _)| *t == main).map(|(_, c)| *c).or_else(|| TWO.iter().find(|c| **c == main).copied()).unwrap_or("")
}

/// A sound track as the MP4 file describes it.
#[derive(Debug, Clone, PartialEq)]
struct FileTrack {
    /// The mark players use to choose a sound track.
    enabled: bool,
    /// Its language as two letters ("" when untagged), and its time scale (for sound, nearly
    /// always the sample rate).
    lang: &'static str,
    rate: u32,
}

/// Whether the file's track matching this language and rate is marked to play. False when no
/// track or several differently marked tracks match.
fn file_default(file: &[FileTrack], lang: Option<&str>, rate: Option<u32>) -> bool {
    let lang = lang.map_or("", primary);
    let same_lang: Vec<&FileTrack> = file.iter().filter(|t| t.lang == lang).collect();
    let same_rate: Vec<&FileTrack> = same_lang.iter().copied().filter(|t| Some(t.rate) == rate).collect();
    let pool = if same_rate.is_empty() { same_lang } else { same_rate };
    !pool.is_empty() && pool.iter().all(|t| t.enabled)
}

/// The sound tracks an MP4, M4A or MOV file describes. None for other files or when the file
/// can't be read.
fn iso_sound_tracks(path: &Path) -> Option<Vec<FileTrack>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    // Find the top-level "moov" box (at the start or the end of the file) by hopping box to box.
    let mut at = 0u64;
    let moov = loop {
        if at + 8 > len {
            return None;
        }
        f.seek(SeekFrom::Start(at)).ok()?;
        let mut head = [0u8; 16];
        f.read_exact(&mut head[..8]).ok()?;
        let mut size = u32::from_be_bytes(head[..4].try_into().ok()?) as u64;
        let mut header = 8;
        if size == 1 {
            f.read_exact(&mut head[8..16]).ok()?;
            size = u64::from_be_bytes(head[8..16].try_into().ok()?);
            header = 16;
        } else if size == 0 {
            size = len - at;
        }
        if size < header {
            return None;
        }
        if &head[4..8] == b"moov" {
            // The index of a long video is a few megabytes at most; anything bigger isn't one.
            if size - header > 64 << 20 {
                return None;
            }
            let mut b = vec![0u8; (size - header) as usize];
            f.read_exact(&mut b).ok()?;
            break b;
        }
        at += size;
    };
    let mut out = Vec::new();
    for (_, trak) in boxes(&moov).filter(|(t, _)| t == b"trak") {
        let Some((_, mdia)) = boxes(trak).find(|(t, _)| t == b"mdia") else { continue };
        // hdlr: version and flags, a reserved word, then the kind of track.
        if !boxes(mdia).any(|(t, b)| &t == b"hdlr" && b.get(8..12) == Some(b"soun")) {
            continue;
        }
        // tkhd: version, then three flag bytes; bit 0 of the last is "enabled".
        let enabled = boxes(trak).find(|(t, _)| t == b"tkhd").and_then(|(_, b)| b.get(3).copied()).is_some_and(|f| f & 1 != 0);
        // mdhd: the time scale and a packed three-letter language, after two times (4 or 8
        // bytes each by version).
        let Some((_, mdhd)) = boxes(mdia).find(|(t, _)| t == b"mdhd") else { continue };
        let at = if mdhd.first() == Some(&1) { 20 } else { 12 };
        let Some(rate) = mdhd.get(at..at + 4).and_then(|b| b.try_into().ok()).map(u32::from_be_bytes) else { continue };
        let lang_at = at + if mdhd.first() == Some(&1) { 12 } else { 8 };
        let code = mdhd.get(lang_at..lang_at + 2).map_or(0, |b| u16::from_be_bytes([b[0], b[1]]));
        let letters: String = [10, 5, 0].iter().map(|s| (((code >> s) & 31) as u8 + 0x60) as char).collect();
        out.push(FileTrack { enabled, lang: primary(&letters), rate });
    }
    Some(out)
}

/// The boxes directly inside an MP4 box's contents: type and contents.
fn boxes(b: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> + '_ {
    let mut at = 0usize;
    std::iter::from_fn(move || {
        let head = b.get(at..at + 8)?;
        let size = u32::from_be_bytes(head[..4].try_into().ok()?) as usize;
        let kind: [u8; 4] = head[4..8].try_into().ok()?;
        let (start, end) = match size {
            0 => (at + 8, b.len()),
            1 => (at + 16, at.checked_add(u64::from_be_bytes(b.get(at + 8..at + 16)?.try_into().ok()?) as usize)?),
            n if n >= 8 => (at + 8, at.checked_add(n)?),
            _ => return None,
        };
        let body = b.get(start..end)?;
        at = end;
        Some((kind, body))
    })
}

/// A stream's language tag, when the file has one.
fn language(reader: &IMFSourceReader, stream: u32) -> Option<String> {
    let mut v = unsafe { reader.GetPresentationAttribute(stream, &MF_SD_LANGUAGE) }.ok()?;
    let tag = unsafe {
        let inner = &v.Anonymous.Anonymous;
        if inner.vt == VT_LPWSTR && !inner.Anonymous.pwszVal.is_null() {
            inner.Anonymous.pwszVal.to_string().ok()
        } else {
            None
        }
    };
    unsafe {
        let _ = PropVariantClear(&mut v);
    }
    tag.filter(|t| !t.is_empty())
}

impl MfDecoder {
    /// The size and row layout of the pictures the reader now hands out (asked again when the
    /// reader says they changed).
    fn read_picture_type(&mut self) -> Result<()> {
        let cur = unsafe { self.reader.GetCurrentMediaType(VIDEO) }?;
        let (w, h) = frame_size(&cur);
        if w == 0 || h == 0 {
            bail!("the video has no picture size");
        }
        let stride = unsafe { cur.GetUINT32(&MF_MT_DEFAULT_STRIDE) }.map(|s| s as i32).unwrap_or((w * 4) as i32);
        // A turn the processor didn't do. Media Foundation counts it clockwise (a phone's "show
        // it a quarter turn counter-clockwise" reads 270); `turn` counts counter-clockwise.
        self.turn = unsafe { cur.GetUINT32(&MF_MT_VIDEO_ROTATION) }.map_or(0, |r| (360 - r % 360 / 90 * 90) % 360);
        self.pic = Picture { w, h, show: shown(&cur, w, h), stride };
        let (tw, _) = self.stored_size().unwrap_or((w, h));
        let (sx, _, sw, _) = self.pic.show;
        self.xmap.clear();
        self.xmap.extend((0..tw as usize).map(|x| (sx as usize + x * sw as usize / tw as usize) * 4));
        Ok(())
    }

    /// Reads one sample from `stream`. None when it gave nothing this time (a gap, a type change
    /// or the end).
    fn read(&mut self, stream: u32) -> Result<Option<Packet>> {
        let (mut flags, mut ts) = (0u32, 0i64);
        let mut sample: Option<IMFSample> = None;
        com();
        let res = unsafe { self.reader.ReadSample(stream, 0, None, Some(&mut flags), Some(&mut ts), Some(&mut sample)) };
        let is_video = stream == VIDEO;
        if let Err(e) = res {
            return Err(self.decode_error(is_video, e));
        }
        let flags = flags as i32;
        if flags & MF_SOURCE_READERF_ERROR.0 != 0 {
            return Err(self.decode_error(is_video, windows::core::Error::from_hresult(windows::core::HRESULT(0x80004005u32 as i32))));
        }
        let at = ts as f64 / TICKS;
        if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 != 0 {
            if is_video {
                self.video_done = true;
            } else {
                self.audio_done = true;
            }
        }
        if is_video && flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 != 0 {
            self.read_picture_type()?;
        }
        let Some(sample) = sample else {
            // A gap in the stream (a tick) still moves its time on.
            if flags & MF_SOURCE_READERF_STREAMTICK.0 != 0 {
                if is_video {
                    self.video_t = self.video_t.max(at);
                } else {
                    self.audio_t = self.audio_t.max(at);
                }
            }
            return Ok(None);
        };
        let dur = unsafe { sample.GetSampleDuration() }.unwrap_or(0) as f64 / TICKS;
        if is_video {
            self.video_t = at + dur.max(0.001);
            if at + dur <= self.skip_until {
                return Ok(None);
            }
            Ok(Some(Packet::Video(self.picture(&sample, at)?)))
        } else {
            let samples = audio_samples(&sample)?;
            let (rate, ch) = self.info.audio.unwrap_or((48_000, 1));
            let frames = samples.len() / ch as usize;
            let end = at + frames as f64 / rate as f64;
            self.audio_t = end;
            if end <= self.skip_until || frames == 0 {
                return Ok(None);
            }
            if at < self.skip_until {
                // Starts before the spot asked for: keep only the part from the spot on.
                let cut = (((self.skip_until - at) * rate as f64) as usize).min(frames) * ch as usize;
                return Ok(Some(Packet::Audio { at: self.skip_until, samples: samples[cut..].to_vec() }));
            }
            Ok(Some(Packet::Audio { at, samples }))
        }
    }

    fn decode_error(&self, video: bool, e: windows::core::Error) -> anyhow::Error {
        if video {
            let hevc = unsafe { self.reader.GetNativeMediaType(VIDEO, 0) }
                .and_then(|t| unsafe { t.GetGUID(&MF_MT_SUBTYPE) })
                .map_or(false, |g| g == MFVideoFormat_HEVC || g == MFVideoFormat_HEVC_ES);
            if hevc {
                return anyhow!(HEVC_NEEDED);
            }
            anyhow!(e).context("Windows couldn't decode the video")
        } else {
            anyhow!(e).context("Windows couldn't decode the sound")
        }
    }

    /// The scaled size before turning.
    fn stored_size(&self) -> Option<(u32, u32)> {
        let (w, h) = self.info.video?;
        Some(if self.turn % 180 == 90 { (h, w) } else { (w, h) })
    }

    /// One picture as RGBA at the size in `Info::video`: in one pass, top row first, blue and red
    /// swapped back, turned upright, and scaled here when the video processor didn't do it.
    fn picture(&self, sample: &IMFSample, at: f64) -> Result<Frame> {
        let (ow, oh) = self.info.video.ok_or_else(|| anyhow!("no video"))?;
        let (tw, th) = self.stored_size().unwrap_or((ow, oh));
        let buffer = unsafe { sample.ConvertToContiguousBuffer() }.context("Windows couldn't hand over the picture")?;
        let Picture { w, h, show: (_, sy, _, sh), stride } = self.pic;
        let mut rgba = vec![0u8; ow as usize * oh as usize * 4];
        // A 2D buffer knows its own row layout (and whether it's upside down); otherwise the
        // media type's stride says it.
        let two_d = buffer.cast::<IMF2DBuffer>().ok();
        let (base, pitch, locked_len) = unsafe {
            let mut p: *mut u8 = std::ptr::null_mut();
            let mut pitch = 0i32;
            if two_d.as_ref().is_some_and(|b| b.Lock2D(&mut p, &mut pitch).is_ok()) {
                (p as *const u8, pitch as isize, None)
            } else {
                let mut len = 0u32;
                buffer.Lock(&mut p, None, Some(&mut len))?;
                let pitch = stride as isize;
                // Bottom-up: the top row is the last one in memory.
                let top = if pitch < 0 { p.offset(-pitch * (h as isize - 1)) } else { p };
                (top as *const u8, pitch, Some(len as usize))
            }
        };
        let row_bytes = (w as usize) * 4;
        let fits = match locked_len {
            Some(len) => !base.is_null() && pitch.unsigned_abs() >= row_bytes && pitch.unsigned_abs() * h as usize <= len,
            None => !base.is_null() && pitch.unsigned_abs() >= row_bytes,
        };
        if fits {
            let (tw, th, ow) = (tw as usize, th as usize, ow as usize);
            for y in 0..th {
                let src_y = (sy as usize + y * sh as usize / th).min(h as usize - 1);
                let row = unsafe { std::slice::from_raw_parts(base.offset(pitch * src_y as isize), row_bytes) };
                // Where stored pixel (x, y) lands once turned counter-clockwise: the start and the
                // step from one x to the next, in pixels of the output.
                let (start, step) = match self.turn {
                    90 => ((tw - 1) * ow + y, -(ow as isize)),
                    180 => ((th - 1 - y) * ow + tw - 1, -1),
                    270 => (th - 1 - y, ow as isize),
                    _ => (y * ow, 1),
                };
                for (i, &x) in self.xmap.iter().enumerate().take(tw) {
                    if let Some(s) = row.get(x..x + 4) {
                        let o = (start as isize + step * i as isize) as usize * 4;
                        rgba[o..o + 4].copy_from_slice(&[s[2], s[1], s[0], 255]);
                    }
                }
            }
        }
        unsafe {
            match &two_d {
                Some(b) if locked_len.is_none() => {
                    let _ = b.Unlock2D();
                }
                _ => {
                    let _ = buffer.Unlock();
                }
            }
        }
        if !fits {
            bail!("the picture Windows handed over is the wrong size");
        }
        Ok(Frame { w: ow, h: oh, rgba, at })
    }
}

/// A sound sample's interleaved f32 values.
fn audio_samples(sample: &IMFSample) -> Result<Vec<f32>> {
    unsafe {
        let buffer = sample.ConvertToContiguousBuffer().context("Windows couldn't hand over the sound")?;
        let mut p: *mut u8 = std::ptr::null_mut();
        let mut len = 0u32;
        buffer.Lock(&mut p, None, Some(&mut len))?;
        let out = if p.is_null() {
            Vec::new()
        } else {
            std::slice::from_raw_parts(p, len as usize).chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect()
        };
        let _ = buffer.Unlock();
        Ok(out)
    }
}

impl Decoder for MfDecoder {
    fn info(&self) -> &Info {
        &self.info
    }

    fn next(&mut self) -> Result<Option<Packet>> {
        loop {
            let stream = match (self.audio_done, self.video_done) {
                (true, true) => return Ok(None),
                (false, true) => self.audio_stream,
                (true, false) => VIDEO,
                (false, false) if self.audio_t <= self.video_t => self.audio_stream,
                _ => VIDEO,
            };
            if let Some(p) = self.read(stream)? {
                return Ok(Some(p));
            }
        }
    }

    fn seek(&mut self, secs: f64) -> Result<()> {
        com();
        let secs = secs.max(0.0);
        let mut pos = PROPVARIANT::default();
        unsafe {
            let inner = &mut *pos.Anonymous.Anonymous;
            inner.vt = VT_I8;
            inner.Anonymous.hVal = (secs * TICKS) as i64;
            self.reader.SetCurrentPosition(&GUID::zeroed(), &pos).context("Windows couldn't move to that spot in the clip")?;
        }
        self.audio_done = !self.audio;
        self.video_done = !self.video;
        self.audio_t = secs;
        self.video_t = secs;
        self.skip_until = secs;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::process::Command;

    /// A command that opens no console window (tests run without one, so each ffmpeg would
    /// otherwise pop up its own) and whose output is captured.
    fn quiet(program: impl AsRef<std::ffi::OsStr>) -> Command {
        use std::os::windows::process::CommandExt;
        use std::process::Stdio;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut c = Command::new(program);
        c.creation_flags(CREATE_NO_WINDOW).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        c
    }

    /// ffmpeg on PATH, or where winget puts it on the owner's machine; None skips the test.
    fn ffmpeg() -> Option<PathBuf> {
        if quiet("ffmpeg").arg("-version").output().map_or(false, |o| o.status.success()) {
            return Some("ffmpeg".into());
        }
        let local = std::env::var_os("LOCALAPPDATA")?;
        let p = PathBuf::from(local)
            .join(r"Microsoft\WinGet\Packages\Gyan.FFmpeg_Microsoft.Winget.Source_8wekyb3d8bbwe\ffmpeg-9.1-full_build\bin\ffmpeg.exe");
        p.exists().then_some(p)
    }

    /// Makes `name` with ffmpeg from these arguments; None (with a note) when ffmpeg is missing
    /// or can't make that format.
    fn make(name: &str, args: &[&str]) -> Option<PathBuf> {
        let Some(ff) = ffmpeg() else {
            eprintln!("skipped: ffmpeg isn't installed");
            return None;
        };
        let dir = std::env::temp_dir().join(format!("panoram-clip-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).ok()?;
        let out = dir.join(name);
        let ok = quiet(ff).args(["-y", "-loglevel", "error"]).args(args).arg(&out).output().map_or(false, |o| o.status.success());
        if !ok {
            eprintln!("skipped: ffmpeg couldn't make {name}");
            return None;
        }
        Some(out)
    }

    const BARS: [&str; 6] = ["-f", "lavfi", "-i", "smptebars=size=1280x720:rate=30", "-f", "lavfi"];

    fn av(name: &str, vcodec: &[&str], acodec: &[&str]) -> Option<PathBuf> {
        let mut args: Vec<&str> = BARS.to_vec();
        args.extend(["-i", "sine=frequency=440:sample_rate=44100", "-t", "2"]);
        args.extend(vcodec);
        args.extend(acodec);
        make(name, &args)
    }

    const H264: [&str; 4] = ["-c:v", "libx264", "-pix_fmt", "yuv420p"];
    const AAC: [&str; 2] = ["-c:a", "aac"];

    struct Read {
        samples: usize,
        frames: Vec<Frame>,
    }

    fn read_all(d: &mut dyn Decoder) -> Read {
        let mut r = Read { samples: 0, frames: Vec::new() };
        while let Some(p) = d.next().expect("decodes") {
            match p {
                Packet::Audio { samples, .. } => r.samples += samples.len(),
                Packet::Video(f) => r.frames.push(f),
            }
        }
        r
    }

    fn pixel(f: &Frame, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * f.w + x) * 4) as usize;
        [f.rgba[i], f.rgba[i + 1], f.rgba[i + 2], f.rgba[i + 3]]
    }

    fn check_video_and_sound(path: &Path) {
        let mut d = open(path, 640).expect("opens");
        let info = d.info().clone();
        println!("{}: {:?}", path.display(), info);
        assert_eq!(info.video, Some((640, 360)));
        let (rate, ch) = info.audio.expect("has sound");
        assert!((info.duration - 2.0).abs() < 0.15, "duration {}", info.duration);
        let r = read_all(d.as_mut());
        let want = rate as f64 * 2.0 * ch as f64;
        assert!((r.samples as f64 - want).abs() / want < 0.06, "{} samples, want about {want}", r.samples);
        assert!((55..=62).contains(&r.frames.len()), "{} frames", r.frames.len());
        assert!(r.frames.windows(2).all(|w| w[1].at > w[0].at), "frame times go up");
        let f = &r.frames[r.frames.len() / 2];
        assert_eq!((f.w, f.h, f.rgba.len()), (640, 360, 640 * 360 * 4));
        // smptebars: the second bar of the top part is yellow (red and green, no blue). If red
        // and blue were swapped it would be cyan; upside down it would be the white block below.
        let [r_, g, b, a] = pixel(f, 640 * 3 / 14, 360 / 4);
        assert!(r_ > 140 && g > 140 && b < 80 && a == 255, "yellow bar is {:?}", [r_, g, b, a]);
        // Fourth bar is green, sixth is red.
        let [r_, g, b, _] = pixel(f, 640 * 7 / 14, 360 / 4);
        assert!(g > 120 && r_ < 80 && b < 80, "green bar is {:?}", [r_, g, b]);
        let [r_, g, b, _] = pixel(f, 640 * 11 / 14, 360 / 4);
        assert!(r_ > 120 && g < 80 && b < 80, "red bar is {:?}", [r_, g, b]);
    }

    #[test]
    fn mp4_h264_aac() {
        let Some(p) = av("a.mp4", &H264, &AAC) else { return };
        check_video_and_sound(&p);
    }

    #[test]
    fn mov_h264_aac() {
        let Some(p) = av("a.mov", &H264, &AAC) else { return };
        check_video_and_sound(&p);
    }

    #[test]
    fn m4v_h264_aac() {
        let mut v = H264.to_vec();
        v.extend(["-f", "mp4"]);
        let Some(p) = av("a.m4v", &v, &AAC) else { return };
        check_video_and_sound(&p);
    }

    fn check_sound_only(path: &Path) {
        let mut d = open(path, 640).expect("opens");
        let info = d.info().clone();
        println!("{}: {:?}", path.display(), info);
        assert_eq!(info.video, None);
        let (rate, ch) = info.audio.expect("has sound");
        assert!((info.duration - 2.0).abs() < 0.15, "duration {}", info.duration);
        let r = read_all(d.as_mut());
        let want = rate as f64 * 2.0 * ch as f64;
        assert!((r.samples as f64 - want).abs() / want < 0.06, "{} samples, want about {want}", r.samples);
    }

    #[test]
    fn m4a_aac() {
        let Some(p) = make("a.m4a", &["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=44100", "-t", "2", "-c:a", "aac"]) else { return };
        check_sound_only(&p);
    }

    #[test]
    fn mp3_through_windows() {
        let Some(p) = make("a.mp3", &["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=44100", "-t", "2", "-c:a", "libmp3lame"]) else { return };
        check_sound_only(&p);
    }

    #[test]
    fn video_without_sound() {
        let Some(p) = make("red.mp4", &["-f", "lavfi", "-i", "color=c=red:size=320x240:rate=25", "-t", "2", "-c:v", "libx264", "-pix_fmt", "yuv420p"]) else { return };
        let mut d = open(&p, 640).expect("opens");
        let info = d.info().clone();
        println!("{}: {:?}", p.display(), info);
        assert_eq!((info.audio, info.video), (None, Some((320, 240))));
        let r = read_all(d.as_mut());
        assert!((48..=52).contains(&r.frames.len()), "{} frames", r.frames.len());
        let [r_, g, b, _] = pixel(&r.frames[10], 160, 120);
        assert!(r_ > 200 && g < 60 && b < 60, "red is {:?}", [r_, g, b]);
    }

    #[test]
    fn seeks() {
        let Some(p) = av("seek.mp4", &H264, &AAC) else { return };
        let mut d = open(&p, 640).expect("opens");
        d.next().unwrap();
        d.seek(1.0).expect("seeks");
        let (mut audio, mut video) = (None, None);
        while audio.is_none() || video.is_none() {
            match d.next().unwrap().expect("more after the seek") {
                Packet::Audio { at, .. } => {
                    audio.get_or_insert(at);
                }
                Packet::Video(f) => {
                    video.get_or_insert(f.at);
                }
            }
        }
        let (a, v) = (audio.unwrap(), video.unwrap());
        println!("after seek(1.0): sound at {a:.3}, picture at {v:.3}");
        assert!((a - 1.0).abs() < 0.05, "sound starts at {a}");
        assert!((0.95..1.05).contains(&v), "picture starts at {v}");
    }

    #[test]
    fn hevc_plays_or_says_what_it_needs() {
        let v = ["-c:v", "libx265", "-pix_fmt", "yuv420p", "-tag:v", "hvc1", "-x265-params", "log-level=error"];
        let Some(p) = av("hevc.mp4", &v, &AAC) else { return };
        match open(&p, 640).and_then(|mut d| {
            let r = read_all(d.as_mut());
            if r.frames.is_empty() {
                bail!("no pictures")
            }
            Ok(r.frames.len())
        }) {
            Ok(n) => println!("HEVC plays here ({n} frames)"),
            Err(e) => {
                println!("HEVC: {e:#}");
                assert!(format!("{e:#}").contains("HEVC Video Extensions"), "{e:#}");
            }
        }
    }

    #[test]
    fn turns_a_phone_video_upright() {
        // smptebars stored landscape, tagged to show turned a quarter counter-clockwise.
        let mut v = H264.to_vec();
        v.extend(["-an"]);
        let Some(flat) = make("flat.mp4", &[&BARS[..4], &["-t", "1"], &v[..]].concat()) else { return };
        let flat_s = flat.to_str().unwrap().to_string();
        let Some(p) = make("turned.mp4", &["-display_rotation", "90", "-i", &flat_s, "-c", "copy"]) else { return };
        let mut d = open(&p, 640).expect("opens");
        println!("{}: {:?}", p.display(), d.info());
        // 1280x720 turned is 720x1280, scaled to 640 wide.
        assert_eq!(d.info().video, Some((640, 1136)));
        let r = read_all(d.as_mut());
        let f = &r.frames[10];
        assert_eq!((f.w, f.h), (640, 1136));
        // The bars' top part is now down the left side, its left end at the bottom: yellow (the
        // second bar) near the bottom, red (the sixth) near the top.
        let yellow = pixel(f, 640 / 4, 1136 - 1136 * 3 / 14);
        let red = pixel(f, 640 / 4, 1136 * 3 / 14);
        println!("turned: yellow spot {yellow:?}, red spot {red:?}");
        assert!(yellow[0] > 140 && yellow[1] > 140 && yellow[2] < 80, "yellow spot is {yellow:?}");
        assert!(red[0] > 120 && red[1] < 80 && red[2] < 80, "red spot is {red:?}");
    }

    /// Crossings of zero in the first second, two per cycle: tells the tones apart.
    fn crossings(d: &mut dyn Decoder) -> usize {
        let (rate, ch) = d.info().audio.expect("has sound");
        let mut mono = Vec::new();
        while mono.len() < rate as usize {
            match d.next().unwrap() {
                Some(Packet::Audio { samples, .. }) => mono.extend(samples.chunks(ch as usize).map(|c| c[0])),
                Some(_) => {}
                None => break,
            }
        }
        mono.truncate(rate as usize);
        mono.windows(2).filter(|w| (w[0] < 0.0) != (w[1] < 0.0)).count()
    }

    /// Two AAC tracks, 440 Hz then 1000 Hz, with these languages and default marks; returns the
    /// zero crossings in the first second of the track the decoder picks (about 880 or 2000).
    fn two_tracks(name: &str, langs: [&str; 2], defaults: [&str; 2]) -> Option<usize> {
        let (l0, l1) = (format!("language={}", langs[0]), format!("language={}", langs[1]));
        let p = make(
            name,
            &[
                "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=44100", "-f", "lavfi", "-i", "sine=frequency=1000:sample_rate=44100", "-t", "2",
                "-map", "0", "-map", "1", "-c:a", "aac", "-metadata:s:a:0", &l0, "-metadata:s:a:1", &l1,
                "-disposition:a:0", defaults[0], "-disposition:a:1", defaults[1],
            ],
        )?;
        let mut d = open(&p, 640).expect("opens");
        let n = crossings(d.as_mut());
        println!("{name}: {langs:?} {defaults:?}: {n} crossings in a second");
        Some(n)
    }

    const HIGH: std::ops::Range<usize> = 1900..2100;

    #[test]
    fn picks_the_default_sound_track() {
        // The second track is marked default: it plays, whatever its language.
        let Some(n) = two_tracks("def-eng.mp4", ["fra", "eng"], ["0", "default"]) else { return };
        assert!(HIGH.contains(&n), "{n} crossings: not the 1000 Hz track");
        let Some(n) = two_tracks("def-fra.mp4", ["eng", "fra"], ["0", "default"]) else { return };
        assert!(HIGH.contains(&n), "{n} crossings: not the 1000 Hz track");
    }

    #[test]
    fn picks_panos_language_when_both_are_default() {
        // Both marked: the one in Pano's language (English unless a test changed it).
        if crate::lang::current().code != "en" {
            return;
        }
        let Some(n) = two_tracks("both.mp4", ["fra", "eng"], ["default", "default"]) else { return };
        assert!(HIGH.contains(&n), "{n} crossings: not the English track");
    }

    #[test]
    fn chooses_tracks_like_a_player() {
        let t = |stream, default, lang: Option<&str>| Track { stream, default, lang: lang.map(String::from) };
        // The one marked default wins.
        assert_eq!(choose(&[t(1, false, Some("eng")), t(2, true, Some("fra"))], "en"), Some(2));
        // No default (or several): Pano's language, however it's written.
        assert_eq!(choose(&[t(1, false, Some("fra")), t(2, false, Some("eng"))], "en"), Some(2));
        assert_eq!(choose(&[t(1, true, Some("fra")), t(2, true, Some("en-US"))], "en"), Some(2));
        assert_eq!(choose(&[t(1, false, Some("spa")), t(2, false, Some("por"))], "pt-BR"), Some(2));
        // Nothing settles it: the first.
        assert_eq!(choose(&[t(3, false, None), t(4, false, Some("deu"))], "en"), Some(3));
        assert_eq!(choose(&[], "en"), None);
        // A Media Foundation stream finds its file track by language, then sample rate.
        let ft = |enabled, lang, rate| FileTrack { enabled, lang, rate };
        let file = [ft(false, "fr", 44100), ft(true, "en", 44100), ft(true, "de", 48000), ft(false, "de", 44100)];
        assert!(file_default(&file, Some("eng"), Some(44100)));
        assert!(!file_default(&file, Some("fra"), Some(44100)));
        assert!(file_default(&file, Some("deu"), Some(48000)));
        assert!(!file_default(&file, Some("de"), None), "two German tracks, marked differently");
        assert!(!file_default(&file, Some("ja"), Some(44100)));
    }

    #[test]
    fn wmv() {
        let Some(p) = av("a.wmv", &["-c:v", "wmv2"], &["-c:a", "wmav2"]) else { return };
        let mut d = open(&p, 640).expect("opens");
        println!("{}: {:?}", p.display(), d.info());
        let r = read_all(d.as_mut());
        println!("wmv: {} samples, {} frames", r.samples, r.frames.len());
        assert!(r.samples > 0 && !r.frames.is_empty());
    }
}
