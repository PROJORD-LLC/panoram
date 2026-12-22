//! The system's own decoder for clips on Linux (see decode.rs): GStreamer, when the computer has
//! it. AAC, H.264 and HEVC come from the GStreamer plugins the person's distribution ships, never
//! from Panoram.
//!
//! GStreamer is loaded when a clip first needs it (dlopen), not linked when Panoram is built. So
//! Panoram builds without GStreamer's development files and starts on a computer with no GStreamer
//! at all; there, a clip in those formats doesn't play and open() says what to install.
//!
//! How a clip plays: GStreamer's discoverer first reads what the file holds (sound, pictures,
//! length), then a pipeline is built with one branch per stream that's there. Each branch ends in
//! an appsink that hands over sound as interleaved f32 and pictures as RGBA already scaled to
//! size, so Panoram does no conversion of its own.

use super::decode::{scaled, Decoder, Frame, Info, Packet};
use anyhow::{anyhow, bail, Result};
use std::ffi::{c_char, c_int, c_uint, c_void, CStr, CString};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// What open() says when GStreamer or a plugin it needs is missing. Package names are Debian's
/// and Ubuntu's; other distributions name them alike.
const INSTALL: &str = "Playing this needs GStreamer and its plugins: install gstreamer1.0-plugins-good, gstreamer1.0-plugins-bad, gstreamer1.0-plugins-ugly and gstreamer1.0-libav (on Fedora gstreamer1-plugins-*, on Arch gst-plugins-* and gst-libav)";

type Ptr = *mut c_void;
type Gboolean = c_int;

// The few C structures Panoram reads directly. Their layouts are part of GLib's and GStreamer
// 1.x's stable ABI (the same definitions the gstreamer-sys crate uses).

#[repr(C)]
#[allow(dead_code)]
struct GError {
    domain: u32,
    code: c_int,
    message: *mut c_char,
}

#[repr(C)]
#[allow(dead_code)]
struct GList {
    data: Ptr,
    next: *mut GList,
    prev: *mut GList,
}

#[repr(C)]
#[allow(dead_code)]
struct GstMiniObject {
    type_: usize,
    refcount: c_int,
    lockstate: c_int,
    flags: c_uint,
    copy: Ptr,
    dispose: Ptr,
    free: Ptr,
    priv_uint: c_uint,
    priv_pointer: Ptr,
}

/// Only `pts` is read: C reads it with a macro, so there's no function to call for it.
#[repr(C)]
#[allow(dead_code)]
struct GstBuffer {
    mini_object: GstMiniObject,
    pool: Ptr,
    pts: u64,
    dts: u64,
    duration: u64,
    offset: u64,
    offset_end: u64,
}

#[repr(C)]
#[allow(dead_code)]
struct GstMapInfo {
    memory: Ptr,
    flags: c_uint,
    data: *mut u8,
    size: usize,
    maxsize: usize,
    user_data: [Ptr; 4],
    reserved: [Ptr; 4],
}

// GStreamer's constants (gstformat.h, gstelement.h, gstmessage.h, gstevent.h, gstdiscoverer.h).
const FORMAT_TIME: c_int = 3;
const STATE_NULL: c_int = 1;
const STATE_PLAYING: c_int = 4;
const STATE_CHANGE_FAILURE: c_int = 0;
const STATE_CHANGE_ASYNC: c_int = 2;
const MESSAGE_ERROR: c_uint = 1 << 1;
const MAP_READ: c_int = 1;
const SEEK_FLUSH: c_int = 1 << 0;
const SEEK_ACCURATE: c_int = 1 << 1;
const CLOCK_TIME_NONE: u64 = u64::MAX;
const DISCOVERER_OK: c_int = 0;
const DISCOVERER_MISSING_PLUGINS: c_int = 5;
const SECOND: u64 = 1_000_000_000;
/// GST_EVENT_STREAM_START: number 40, flowing downstream, serialized and sticky.
const EVENT_STREAM_START: c_int = (40 << 8) | (1 << 1) | (1 << 2) | (1 << 3);

/// Declares the functions Panoram calls, library by library, and loads them all at once: if any
/// is missing, GStreamer counts as not installed.
macro_rules! api {
    ($($lib:literal => [$($name:ident: $ty:ty),* $(,)?]),* $(,)?) => {
        struct Gst {
            $($($name: $ty,)*)*
        }

        impl Gst {
            /// # Safety
            /// Each `$ty` must match the C function's real signature.
            unsafe fn load() -> Result<Gst, String> {
                $(
                    let lib = open_lib($lib)?;
                    // SAFETY: the caller vouches for the types.
                    $(let $name: $ty = unsafe { sym(lib, stringify!($name)) }?;)*
                )*
                Ok(Gst { $($($name,)*)* })
            }
        }
    };
}

api! {
    "libglib-2.0.so.0" => [
        g_free: unsafe extern "C" fn(Ptr),
        g_error_free: unsafe extern "C" fn(*mut GError),
    ],
    "libgobject-2.0.so.0" => [
        g_object_unref: unsafe extern "C" fn(Ptr),
        g_object_set: unsafe extern "C" fn(Ptr, *const c_char, ...),
        g_signal_connect_data: unsafe extern "C" fn(Ptr, *const c_char, Ptr, Ptr, Ptr, c_int) -> std::ffi::c_ulong,
    ],
    "libgstreamer-1.0.so.0" => [
        gst_init_check: unsafe extern "C" fn(*mut c_int, *mut *mut *mut c_char, *mut *mut GError) -> Gboolean,
        gst_filename_to_uri: unsafe extern "C" fn(*const c_char, *mut *mut GError) -> *mut c_char,
        gst_parse_launch: unsafe extern "C" fn(*const c_char, *mut *mut GError) -> Ptr,
        gst_object_ref_sink: unsafe extern "C" fn(Ptr) -> Ptr,
        gst_object_unref: unsafe extern "C" fn(Ptr),
        gst_object_ref: unsafe extern "C" fn(Ptr) -> Ptr,
        gst_pad_get_sticky_event: unsafe extern "C" fn(Ptr, c_int, c_uint) -> Ptr,
        gst_event_parse_stream_flags: unsafe extern "C" fn(Ptr, *mut c_uint),
        gst_mini_object_unref: unsafe extern "C" fn(Ptr),
        gst_bin_get_by_name: unsafe extern "C" fn(Ptr, *const c_char) -> Ptr,
        gst_element_set_state: unsafe extern "C" fn(Ptr, c_int) -> c_int,
        gst_element_get_state: unsafe extern "C" fn(Ptr, *mut c_int, *mut c_int, u64) -> c_int,
        gst_element_get_bus: unsafe extern "C" fn(Ptr) -> Ptr,
        gst_element_seek_simple: unsafe extern "C" fn(Ptr, c_int, c_int, i64) -> Gboolean,
        gst_element_query_duration: unsafe extern "C" fn(Ptr, c_int, *mut i64) -> Gboolean,
        gst_bus_pop_filtered: unsafe extern "C" fn(Ptr, c_uint) -> Ptr,
        gst_message_parse_error: unsafe extern "C" fn(Ptr, *mut *mut GError, *mut *mut c_char),
        gst_sample_get_buffer: unsafe extern "C" fn(Ptr) -> *mut GstBuffer,
        gst_sample_get_segment: unsafe extern "C" fn(Ptr) -> Ptr,
        gst_segment_to_stream_time: unsafe extern "C" fn(Ptr, c_int, u64) -> u64,
        gst_buffer_map: unsafe extern "C" fn(*mut GstBuffer, *mut GstMapInfo, c_int) -> Gboolean,
        gst_buffer_unmap: unsafe extern "C" fn(*mut GstBuffer, *mut GstMapInfo),
        gst_element_get_static_pad: unsafe extern "C" fn(Ptr, *const c_char) -> Ptr,
        gst_pad_get_current_caps: unsafe extern "C" fn(Ptr) -> Ptr,
        gst_pad_query_caps: unsafe extern "C" fn(Ptr, Ptr) -> Ptr,
        gst_pad_get_stream_id: unsafe extern "C" fn(Ptr) -> *mut c_char,
        gst_pad_is_linked: unsafe extern "C" fn(Ptr) -> Gboolean,
        gst_pad_link: unsafe extern "C" fn(Ptr, Ptr) -> c_int,
        gst_caps_get_structure: unsafe extern "C" fn(Ptr, c_uint) -> Ptr,
        gst_structure_get_name: unsafe extern "C" fn(Ptr) -> *const c_char,
        gst_tag_list_get_string: unsafe extern "C" fn(Ptr, *const c_char, *mut *mut c_char) -> Gboolean,
    ],
    "libgstapp-1.0.so.0" => [
        gst_app_sink_try_pull_sample: unsafe extern "C" fn(Ptr, u64) -> Ptr,
        gst_app_sink_is_eos: unsafe extern "C" fn(Ptr) -> Gboolean,
    ],
    "libgstpbutils-1.0.so.0" => [
        gst_discoverer_new: unsafe extern "C" fn(u64, *mut *mut GError) -> Ptr,
        gst_discoverer_discover_uri: unsafe extern "C" fn(Ptr, *const c_char, *mut *mut GError) -> Ptr,
        gst_discoverer_info_get_result: unsafe extern "C" fn(Ptr) -> c_int,
        gst_discoverer_info_get_duration: unsafe extern "C" fn(Ptr) -> u64,
        gst_discoverer_info_get_audio_streams: unsafe extern "C" fn(Ptr) -> *mut GList,
        gst_discoverer_info_get_video_streams: unsafe extern "C" fn(Ptr) -> *mut GList,
        gst_discoverer_info_get_missing_elements_installer_details: unsafe extern "C" fn(Ptr) -> *const *const c_char,
        gst_discoverer_stream_info_list_free: unsafe extern "C" fn(*mut GList),
        gst_discoverer_audio_info_get_sample_rate: unsafe extern "C" fn(Ptr) -> c_uint,
        gst_discoverer_audio_info_get_channels: unsafe extern "C" fn(Ptr) -> c_uint,
        gst_discoverer_video_info_get_width: unsafe extern "C" fn(Ptr) -> c_uint,
        gst_discoverer_video_info_get_height: unsafe extern "C" fn(Ptr) -> c_uint,
        gst_discoverer_video_info_get_par_num: unsafe extern "C" fn(Ptr) -> c_uint,
        gst_discoverer_video_info_get_par_denom: unsafe extern "C" fn(Ptr) -> c_uint,
        gst_discoverer_video_info_is_image: unsafe extern "C" fn(Ptr) -> Gboolean,
        gst_discoverer_info_get_tags: unsafe extern "C" fn(Ptr) -> Ptr,
        gst_discoverer_stream_info_get_tags: unsafe extern "C" fn(Ptr) -> Ptr,
        gst_discoverer_stream_info_get_stream_id: unsafe extern "C" fn(Ptr) -> *const c_char,
        gst_discoverer_audio_info_get_language: unsafe extern "C" fn(Ptr) -> *const c_char,
    ],
    "libgsttag-1.0.so.0" => [
        gst_tag_get_language_code_iso_639_1: unsafe extern "C" fn(*const c_char) -> *const c_char,
    ],
}

fn open_lib(name: &str) -> Result<Ptr, String> {
    let c = CString::new(name).map_err(|e| e.to_string())?;
    // SAFETY: dlopen takes a NUL-terminated name, which CString guarantees. The library stays
    // loaded for the rest of the run (never dlclosed), so the function pointers taken from it
    // stay valid.
    let lib = unsafe { libc::dlopen(c.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
    if lib.is_null() {
        return Err(format!("{name} isn't installed"));
    }
    Ok(lib)
}

/// # Safety
/// `T` must be the `extern "C" fn` type of the symbol called `name`.
unsafe fn sym<T: Copy>(lib: Ptr, name: &str) -> Result<T, String> {
    let c = CString::new(name).map_err(|e| e.to_string())?;
    // SAFETY: `lib` is a handle from dlopen and `c` is NUL-terminated.
    let p = unsafe { libc::dlsym(lib, c.as_ptr()) };
    if p.is_null() {
        return Err(format!("this GStreamer has no {name} (too old?)"));
    }
    assert_eq!(std::mem::size_of::<T>(), std::mem::size_of::<Ptr>());
    // SAFETY: a function pointer is pointer-sized on Linux, and the caller vouches for its type.
    Ok(unsafe { std::mem::transmute_copy::<Ptr, T>(&p) })
}

/// GStreamer, loaded and started once for the whole run; the error says why it can't be.
fn gst() -> Result<&'static Gst, String> {
    static GST: OnceLock<Result<Gst, String>> = OnceLock::new();
    GST.get_or_init(|| {
        // SAFETY: every signature in api! is copied from GLib's and GStreamer's headers.
        let g = unsafe { Gst::load() }?;
        let mut err: *mut GError = ptr::null_mut();
        // SAFETY: gst_init_check accepts null argc/argv (no command line to read) and sets `err`
        // only on failure; it's safe to call from any thread and more than once.
        if unsafe { (g.gst_init_check)(ptr::null_mut(), ptr::null_mut(), &mut err) } == 0 {
            return Err(unsafe { take_error(&g, err) }.unwrap_or_else(|| "GStreamer wouldn't start".into()));
        }
        Ok(g)
    })
    .as_ref()
    .map_err(|e| e.clone())
}

/// The text of a GError, freeing it. None when there was no error.
///
/// # Safety
/// `err` is null or a GError the caller owns.
unsafe fn take_error(g: &Gst, err: *mut GError) -> Option<String> {
    if err.is_null() {
        return None;
    }
    // SAFETY: a GError's message is a NUL-terminated string (or null), freed with the error.
    let text = unsafe {
        let m = (*err).message;
        let t = if m.is_null() { "unknown error".to_string() } else { CStr::from_ptr(m).to_string_lossy().into_owned() };
        (g.g_error_free)(err);
        t
    };
    Some(text)
}

/// A sound track the file holds.
struct AudioTrack {
    rate: u32,
    channels: u16,
    /// Its language as a two-letter ISO 639-1 code, when the file says.
    lang: Option<String>,
    id: Option<String>,
}

/// The video the clip shows.
struct VideoTrack {
    /// Width and height as shown: the pixel shape and the rotation applied, before scaling.
    size: (u32, u32),
    /// videoflip's method that turns the picture the right way up, when it's stored turned.
    flip: Option<u8>,
    id: Option<String>,
}

/// What the discoverer found in a file. When it holds several sound tracks, `audio` is the one
/// [`choose`] picks.
struct Streams {
    audio: Option<AudioTrack>,
    /// With several sound tracks, each one's ID (its track part) and language, for choosing while
    /// the pipeline starts: only then does GStreamer say which one the file marks as the default.
    audio_tracks: Vec<(String, Option<String>)>,
    video: Option<VideoTrack>,
    several_video: bool,
    duration: f64,
}

const STREAM_FLAG_SELECT: c_uint = 1 << 1;
const STREAM_FLAG_UNSELECT: c_uint = 1 << 2;

/// Which sound track to play, as a player would: the one the file marks as the default; when it
/// marks none or several, the one in Pano's language (`want`, two letters); otherwise the first
/// (of the marked ones, if several are).
fn choose(tracks: &[(c_uint, Option<String>)], want: &str) -> usize {
    let mut marked: Vec<usize> = (0..tracks.len()).filter(|&i| tracks[i].0 & STREAM_FLAG_SELECT != 0).collect();
    // Files mark tracks either way: the default one selected, or the others unselected.
    if marked.is_empty() && tracks.iter().any(|t| t.0 & STREAM_FLAG_UNSELECT != 0) {
        marked = (0..tracks.len()).filter(|&i| tracks[i].0 & STREAM_FLAG_UNSELECT == 0).collect();
    }
    if marked.len() == 1 {
        return marked[0];
    }
    let pool: Vec<usize> = if marked.is_empty() { (0..tracks.len()).collect() } else { marked };
    pool.iter().copied().find(|&i| tracks[i].1.as_deref().is_some_and(|l| l.eq_ignore_ascii_case(want))).or(pool.first().copied()).unwrap_or(0)
}

/// videoflip's method for GStreamer's image-orientation tag. Rotations are clockwise; "flip"
/// means mirrored left to right first.
fn flip_method(orientation: &str) -> Option<u8> {
    Some(match orientation {
        "rotate-90" => 1,
        "rotate-180" => 2,
        "rotate-270" => 3,
        "flip-rotate-0" => 4,
        "flip-rotate-180" => 5,
        "flip-rotate-270" => 6,
        "flip-rotate-90" => 7,
        _ => return None,
    })
}

/// Whether that method turns the picture on its side (width and height swap).
fn turns_sideways(method: u8) -> bool {
    matches!(method, 1 | 3 | 6 | 7)
}

/// The part of a stream ID after the first '/': the demuxer's own name for the track. The part
/// before it is made from how the file was opened, which differs between the discoverer and the
/// pipeline.
fn track_part(id: &str) -> &str {
    id.split_once('/').map_or(id, |(_, t)| t)
}

/// A string GStreamer owns (transfer none), copied; None when null.
///
/// # Safety
/// `p` is null or a NUL-terminated string alive for this call.
unsafe fn borrowed(p: *const c_char) -> Option<String> {
    if p.is_null() {
        None
    } else {
        // SAFETY: as the caller vouches.
        Some(unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
    }
}

/// A language code as two letters (GStreamer knows both ISO 639 forms: "eng" and "en").
fn two_letters(g: &Gst, code: &str) -> Option<String> {
    let c = CString::new(code).ok()?;
    // SAFETY: takes a NUL-terminated code and returns a static string or null.
    let two = unsafe { borrowed((g.gst_tag_get_language_code_iso_639_1)(c.as_ptr())) };
    two.or_else(|| (code.len() == 2).then(|| code.to_string())).map(|s| s.to_ascii_lowercase())
}

/// A stream's image-orientation tag, if it has one.
///
/// # Safety
/// `tags` is null or a live GstTagList.
unsafe fn orientation(g: &Gst, tags: Ptr) -> Option<String> {
    if tags.is_null() {
        return None;
    }
    let mut s: *mut c_char = ptr::null_mut();
    // SAFETY: get_string copies the value into a string we own (freed here) when it returns true.
    unsafe {
        if (g.gst_tag_list_get_string)(tags, c"image-orientation".as_ptr(), &mut s) == 0 || s.is_null() {
            return None;
        }
        let o = borrowed(s);
        (g.g_free)(s.cast());
        o
    }
}

/// Reads what the file holds, without playing it. `lang` is Pano's language, for choosing among
/// several sound tracks.
fn discover(g: &Gst, path: &CStr, lang: &str) -> Result<Streams> {
    let mut err: *mut GError = ptr::null_mut();
    // SAFETY: `path` is NUL-terminated; the returned string is ours to g_free.
    let uri = unsafe { (g.gst_filename_to_uri)(path.as_ptr(), &mut err) };
    if uri.is_null() {
        bail!("GStreamer can't open this file: {}", unsafe { take_error(g, err) }.unwrap_or_default());
    }
    // SAFETY: the discoverer is a GObject we own (freed below). It waits at most 10 seconds.
    let disc = unsafe { (g.gst_discoverer_new)(10 * SECOND, &mut err) };
    if disc.is_null() {
        unsafe { (g.g_free)(uri.cast()) };
        bail!("{INSTALL} ({})", unsafe { take_error(g, err) }.unwrap_or_default());
    }
    // SAFETY: discover_uri blocks until it's done and needs no main loop running; it returns a
    // GstDiscovererInfo we own (or null), and may set `err` either way.
    let info = unsafe { (g.gst_discoverer_discover_uri)(disc, uri, &mut err) };
    unsafe {
        (g.g_free)(uri.cast());
        (g.g_object_unref)(disc);
    }
    let problem = unsafe { take_error(g, err) };
    if info.is_null() {
        bail!("GStreamer can't read this file: {}", problem.unwrap_or_default());
    }
    // Freed however this ends.
    struct Owned<'a>(&'a Gst, Ptr);
    impl Drop for Owned<'_> {
        fn drop(&mut self) {
            // SAFETY: the info is a GObject this holds the only reference to.
            unsafe { (self.0.g_object_unref)(self.1) }
        }
    }
    let info = Owned(g, info);
    let want = two_letters(g, lang).unwrap_or_else(|| lang.to_ascii_lowercase());

    // SAFETY: all the getters below take the info (or a stream info from its lists, which stay
    // alive until the list is freed) and return plain numbers, borrowed strings and tag lists
    // (copied before the list is freed), or lists we own.
    unsafe {
        let result = (g.gst_discoverer_info_get_result)(info.1);
        if result == DISCOVERER_MISSING_PLUGINS {
            // A missing decoder for sound or pictures means the clip can't play. Something else
            // missing (a decoder for a data or subtitle track, say) doesn't matter here.
            let details = (g.gst_discoverer_info_get_missing_elements_installer_details)(info.1);
            let mut needed = Vec::new();
            let mut i = 0;
            while !details.is_null() && !(*details.add(i)).is_null() {
                let d = CStr::from_ptr(*details.add(i)).to_string_lossy();
                if d.contains("decoder-audio/") || d.contains("decoder-video/") {
                    needed.push(d.rsplit('|').next().unwrap_or("").to_string());
                }
                i += 1;
            }
            if !needed.is_empty() || details.is_null() {
                bail!("{INSTALL} (missing: {})", needed.join("; "));
            }
        } else if result != DISCOVERER_OK {
            bail!("GStreamer can't read this file{}", problem.map(|p| format!(": {p}")).unwrap_or_default());
        }

        let list = (g.gst_discoverer_info_get_audio_streams)(info.1);
        let mut tracks = Vec::new();
        let mut node = list;
        while !node.is_null() {
            let a = (*node).data;
            let rate = (g.gst_discoverer_audio_info_get_sample_rate)(a);
            let channels = (g.gst_discoverer_audio_info_get_channels)(a);
            // Unknown values get common ones; the pipeline then converts to them, so what Info
            // says is always what comes out.
            tracks.push(AudioTrack {
                rate: if rate == 0 { 48_000 } else { rate },
                channels: if channels == 0 { 2 } else { channels.min(8) as u16 },
                lang: borrowed((g.gst_discoverer_audio_info_get_language)(a)).and_then(|l| two_letters(g, &l)),
                id: borrowed((g.gst_discoverer_stream_info_get_stream_id)(a)),
            });
            node = (*node).next;
        }
        if !list.is_null() {
            (g.gst_discoverer_stream_info_list_free)(list);
        }
        let audio_tracks = if tracks.len() > 1 {
            tracks.iter().filter_map(|t| Some((track_part(t.id.as_deref()?).to_string(), t.lang.clone()))).collect()
        } else {
            Vec::new()
        };
        // Info's rate and channels come from the track Pano's language picks; the pipeline
        // converts whichever track plays to them.
        let audio = if tracks.is_empty() {
            None
        } else {
            let pick = choose(&tracks.iter().map(|t| (0, t.lang.clone())).collect::<Vec<_>>(), &want);
            Some(tracks.swap_remove(pick))
        };

        let global_tags = (g.gst_discoverer_info_get_tags)(info.1);
        let list = (g.gst_discoverer_info_get_video_streams)(info.1);
        let mut video = None;
        let mut moving = 0;
        let mut node = list;
        while !node.is_null() {
            let v = (*node).data;
            // A still picture (an album's cover in an M4A) isn't the clip's video.
            if (g.gst_discoverer_video_info_is_image)(v) == 0 {
                moving += 1;
                if video.is_none() {
                    let (w, h) = ((g.gst_discoverer_video_info_get_width)(v), (g.gst_discoverer_video_info_get_height)(v));
                    let (n, d) = ((g.gst_discoverer_video_info_get_par_num)(v), (g.gst_discoverer_video_info_get_par_denom)(v));
                    // Pixels that aren't square (some camera and TV files) are widened or narrowed
                    // so the picture keeps the shape it's meant to show at.
                    let w = if n > 0 && d > 0 && n != d { (w as u64 * n as u64 / d as u64) as u32 } else { w };
                    let (w, h) = if w == 0 || h == 0 { (16, 9) } else { (w, h) };
                    // Phones store a video as the camera saw it and tag how to turn it upright.
                    let flip = orientation(g, (g.gst_discoverer_stream_info_get_tags)(v))
                        .or_else(|| orientation(g, global_tags))
                        .and_then(|o| flip_method(&o));
                    let size = if flip.is_some_and(turns_sideways) { (h, w) } else { (w, h) };
                    video = Some(VideoTrack { size, flip, id: borrowed((g.gst_discoverer_stream_info_get_stream_id)(v)) });
                }
            }
            node = (*node).next;
        }
        if !list.is_null() {
            (g.gst_discoverer_stream_info_list_free)(list);
        }

        let ns = (g.gst_discoverer_info_get_duration)(info.1);
        let duration = if ns == CLOCK_TIME_NONE { 0.0 } else { ns as f64 / SECOND as f64 };
        Ok(Streams { audio, audio_tracks, video, several_video: moving > 1, duration })
    }
}

/// Links decodebin's pads, as they appear, to the sound and picture branches: each to its own
/// kind, and when the file has several of a kind, only the chosen track.
struct Linker {
    g: &'static Gst,
    /// The branch's first element's sink pad, and the track it wants (None: the first that comes).
    audio: Option<(Ptr, Option<String>)>,
    video: Option<(Ptr, Option<String>)>,
    /// With several sound tracks, the choice made once decodebin has added all its pads.
    pick: Option<Pick>,
}

/// Choosing among several sound tracks.
struct Pick {
    /// Pano's language, two letters.
    want: String,
    /// Each track's ID (track part) and language, from the discoverer.
    langs: Vec<(String, Option<String>)>,
    /// The sound pads decodebin has added so far (a reference each), with their flags and language.
    seen: Mutex<Vec<(Ptr, c_uint, Option<String>)>>,
}

impl Linker {
    /// # Safety
    /// `pad` is a live pad decodebin just added.
    unsafe fn link(&self, pad: Ptr) {
        let g = self.g;
        // SAFETY: the caps are ours (unreffed below); the structure and its name belong to them.
        let kind = unsafe {
            let mut caps = (g.gst_pad_get_current_caps)(pad);
            if caps.is_null() {
                caps = (g.gst_pad_query_caps)(pad, ptr::null_mut());
            }
            if caps.is_null() {
                return;
            }
            let s = (g.gst_caps_get_structure)(caps, 0);
            let name = if s.is_null() { None } else { borrowed((g.gst_structure_get_name)(s)) };
            (g.gst_mini_object_unref)(caps);
            name.unwrap_or_default()
        };
        let branch = if kind.starts_with("audio/") {
            &self.audio
        } else if kind.starts_with("video/") {
            &self.video
        } else {
            return;
        };
        let Some((sink, want)) = branch else { return };
        if let (Some(pick), true) = (&self.pick, kind.starts_with("audio/")) {
            // SAFETY: the pad is live; the reference taken here is released in no_more_pads or
            // Drop. The sticky event is ours to unref, and its flags are read into `flags`.
            unsafe {
                let mut flags: c_uint = 0;
                let ev = (g.gst_pad_get_sticky_event)(pad, EVENT_STREAM_START, 0);
                if !ev.is_null() {
                    (g.gst_event_parse_stream_flags)(ev, &mut flags);
                    (g.gst_mini_object_unref)(ev);
                }
                let id = (g.gst_pad_get_stream_id)(pad);
                let this = borrowed(id);
                if !id.is_null() {
                    (g.g_free)(id.cast());
                }
                let lang = this.and_then(|this| pick.langs.iter().find(|l| l.0 == track_part(&this)).and_then(|l| l.1.clone()));
                (g.gst_object_ref)(pad);
                if let Ok(mut seen) = pick.seen.lock() {
                    seen.push((pad, flags, lang));
                }
            }
            return;
        }
        // SAFETY: `sink` is a pad this holds a reference to; the stream ID is ours to free.
        unsafe {
            if (g.gst_pad_is_linked)(*sink) != 0 {
                return;
            }
            if let Some(want) = want {
                let id = (g.gst_pad_get_stream_id)(pad);
                let this = borrowed(id);
                if !id.is_null() {
                    (g.g_free)(id.cast());
                }
                if this.is_some_and(|this| track_part(&this) != track_part(want)) {
                    return;
                }
            }
            (g.gst_pad_link)(pad, *sink);
        }
    }
}

impl Linker {
    /// decodebin has added all its pads: links the chosen sound track.
    fn no_more_pads(&self) {
        let (Some(pick), Some((sink, _))) = (&self.pick, &self.audio) else { return };
        let Ok(mut seen) = pick.seen.lock() else { return };
        #[cfg(test)]
        eprintln!("TEMPDIAG seen {:?}", seen.iter().map(|s| (s.1, s.2.clone())).collect::<Vec<_>>());
        if !seen.is_empty() {
            let i = choose(&seen.iter().map(|s| (s.1, s.2.clone())).collect::<Vec<_>>(), &pick.want);
            // SAFETY: both pads are live (this holds references to them).
            unsafe { (self.g.gst_pad_link)(seen[i].0, *sink) };
        }
        for (pad, _, _) in seen.drain(..) {
            // SAFETY: releases the reference link() took.
            unsafe { (self.g.gst_object_unref)(pad) };
        }
    }
}

impl Drop for Linker {
    fn drop(&mut self) {
        if let Some(pick) = &self.pick {
            if let Ok(mut seen) = pick.seen.lock() {
                for (pad, _, _) in seen.drain(..) {
                    // SAFETY: a reference link() took and no_more_pads didn't release.
                    unsafe { (self.g.gst_object_unref)(pad) };
                }
            }
        }
        for (pad, _) in [&self.audio, &self.video].into_iter().flatten() {
            // SAFETY: each pad's reference was taken for this Linker and is released once.
            unsafe { (self.g.gst_object_unref)(*pad) };
        }
    }
}

/// decodebin's "pad-added" signal, on one of its streaming threads.
unsafe extern "C" fn pad_added(_decodebin: Ptr, pad: Ptr, linker: Ptr) {
    // A panic mustn't unwind into C.
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // SAFETY: `linker` is the Box<Linker> the decoder owns, which outlives the pipeline's
        // threads (Drop stops them first); it's only read.
        unsafe { (*(linker as *const Linker)).link(pad) }
    }));
}

/// decodebin's "no-more-pads" signal: every pad is there, none has data flowing yet.
unsafe extern "C" fn no_more_pads(_decodebin: Ptr, linker: Ptr) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // SAFETY: as in pad_added.
        unsafe { (*(linker as *const Linker)).no_more_pads() }
    }));
}

/// One appsink: the end of the sound branch or the picture branch.
struct Sink {
    el: Ptr,
    video: bool,
    /// The next packet, pulled but not handed on yet (to compare times with the other sink).
    pending: Option<Packet>,
    eos: bool,
}

pub struct Gstreamer {
    g: &'static Gst,
    pipeline: Ptr,
    bus: Ptr,
    sinks: Vec<Sink>,
    /// Dropped after the pipeline (fields drop after Drop::drop), so no pad-added call outlives it.
    linker: Option<Box<Linker>>,
    info: Info,
    /// The last packet's time, for a buffer that comes without one.
    last_at: f64,
}

// SAFETY: GStreamer's elements, pads, bus and samples are reference-counted and their functions
// used here are thread-safe (MT safe in GStreamer's documentation); the Linker is only read. The
// decoder is moved to the one thread that plays the clip and used only there (Decoder is Send,
// not Sync).
unsafe impl Send for Gstreamer {}

pub fn open(path: &Path, max_w: u32) -> Result<Box<dyn Decoder>> {
    open_in(path, max_w, crate::lang::current().code)
}

/// open() with Pano's language given, for the tests.
fn open_in(path: &Path, max_w: u32, lang: &str) -> Result<Box<dyn Decoder>> {
    let g = gst().map_err(|e| anyhow!("{INSTALL} ({e})"))?;
    let cpath = CString::new(path.as_os_str().as_bytes()).map_err(|_| anyhow!("the clip's file name can't be passed to GStreamer"))?;
    let streams = discover(g, &cpath, lang)?;
    if streams.audio.is_none() && streams.video.is_none() {
        bail!("there's no sound or picture in this clip");
    }
    let video = streams.video.as_ref().map(|v| scaled(v.size.0, v.size.1, max_w));

    // decodebin's pads appear while the file is read; pad_added links each to its branch. Pictures
    // are scaled before the conversion to RGBA, so fewer pixels are converted (the first
    // videoconvert passes through unless the scaler can't take the format), and turned upright
    // after scaling, for the same reason. sync=false: Panoram's player does its own timing, so the
    // sinks hand packets over as soon as they're decoded; max-buffers keeps the decoding only a
    // little ahead.
    let mut desc = String::from("filesrc name=src ! decodebin name=d");
    if let Some(a) = &streams.audio {
        let (rate, channels) = (a.rate, a.channels);
        desc += &format!(
            " audioconvert name=ac ! audioresample ! audio/x-raw,format=F32LE,layout=interleaved,rate={rate},channels={channels} ! queue ! appsink name=a sync=false max-buffers=8 enable-last-sample=false"
        );
    }
    if let (Some((w, h)), Some(v)) = (video, &streams.video) {
        let turn = match v.flip {
            Some(m) => {
                let (sw, sh) = if turns_sideways(m) { (h, w) } else { (w, h) };
                format!("video/x-raw,width={sw},height={sh},pixel-aspect-ratio=1/1 ! videoflip method={m} ! ")
            }
            None => String::new(),
        };
        desc += &format!(
            " videoconvert name=vc ! videoscale add-borders=false ! {turn}videoconvert ! video/x-raw,format=RGBA,width={w},height={h},pixel-aspect-ratio=1/1 ! queue ! appsink name=v sync=false max-buffers=4 enable-last-sample=false"
        );
    }
    let desc = CString::new(desc)?;
    let mut err: *mut GError = ptr::null_mut();
    // SAFETY: the description is NUL-terminated. The result is a floating reference (or null);
    // with an error set it may be a partly built pipeline, which is dropped.
    let pipeline = unsafe { (g.gst_parse_launch)(desc.as_ptr(), &mut err) };
    if let Some(e) = unsafe { take_error(g, err) } {
        if !pipeline.is_null() {
            unsafe { (g.gst_object_unref)((g.gst_object_ref_sink)(pipeline)) };
        }
        // The elements used are all in GStreamer's base and good plugins, so a failure here means
        // they're missing.
        bail!("{INSTALL} ({e})");
    }
    if pipeline.is_null() {
        bail!("{INSTALL}");
    }
    // SAFETY: takes ownership of the floating reference; Drop releases it.
    let pipeline = unsafe { (g.gst_object_ref_sink)(pipeline) };
    let mut d = Gstreamer {
        g,
        pipeline,
        bus: ptr::null_mut(),
        sinks: Vec::new(),
        linker: None,
        info: Info { audio: streams.audio.as_ref().map(|a| (a.rate, a.channels)), video, duration: streams.duration },
        last_at: 0.0,
    };

    // SAFETY: the pipeline is a bin holding these names (from the description above); each
    // get_by_name and get_static_pad returns a reference that Drop (Linker's for the pads, or
    // here) releases. g_object_set takes name/value pairs ended by null; "location" is a string
    // property. The signal handler gets the Linker's address, which stays put inside its Box.
    unsafe {
        d.bus = (g.gst_element_get_bus)(pipeline);
        let src = (g.gst_bin_get_by_name)(pipeline, c"src".as_ptr());
        if src.is_null() {
            bail!("{INSTALL}");
        }
        (g.g_object_set)(src, c"location".as_ptr(), cpath.as_ptr(), ptr::null::<c_char>());
        (g.gst_object_unref)(src);
        for (name, video) in [(c"a", false), (c"v", true)] {
            let el = (g.gst_bin_get_by_name)(pipeline, name.as_ptr());
            if !el.is_null() {
                d.sinks.push(Sink { el, video, pending: None, eos: false });
            }
        }
        let first_pad = |name: &CStr| {
            let el = (g.gst_bin_get_by_name)(pipeline, name.as_ptr());
            if el.is_null() {
                return ptr::null_mut();
            }
            let pad = (g.gst_element_get_static_pad)(el, c"sink".as_ptr());
            (g.gst_object_unref)(el);
            pad
        };
        let (ac, vc) = (first_pad(c"ac"), first_pad(c"vc"));
        // A video track is asked for by ID only when the file has several; several sound tracks
        // are chosen between once all are known (Pick).
        let video_id = streams.video.as_ref().and_then(|v| v.id.clone()).filter(|_| streams.several_video);
        let pick = (!streams.audio_tracks.is_empty()).then(|| Pick {
            want: two_letters(g, lang).unwrap_or_else(|| lang.to_ascii_lowercase()),
            langs: streams.audio_tracks.clone(),
            seen: Mutex::new(Vec::new()),
        });
        let linker = Box::new(Linker {
            g,
            audio: (!ac.is_null()).then_some((ac, None)),
            video: (!vc.is_null()).then(|| (vc, video_id)),
            pick,
        });
        let decodebin = (g.gst_bin_get_by_name)(pipeline, c"d".as_ptr());
        if decodebin.is_null() {
            d.linker = Some(linker);
            bail!("{INSTALL}");
        }
        let handler: unsafe extern "C" fn(Ptr, Ptr, Ptr) = pad_added;
        (g.g_signal_connect_data)(decodebin, c"pad-added".as_ptr(), handler as Ptr, &*linker as *const Linker as Ptr, ptr::null_mut(), 0);
        let done: unsafe extern "C" fn(Ptr, Ptr) = no_more_pads;
        (g.g_signal_connect_data)(decodebin, c"no-more-pads".as_ptr(), done as Ptr, &*linker as *const Linker as Ptr, ptr::null_mut(), 0);
        (g.gst_object_unref)(decodebin);
        d.linker = Some(linker);
    }

    // SAFETY: the pipeline is ours; get_state waits (up to 10 s) for the first packets to reach
    // the sinks, so a file that can't play fails here rather than in the player.
    unsafe {
        if (g.gst_element_set_state)(pipeline, STATE_PLAYING) == STATE_CHANGE_FAILURE {
            d.bus_error()?;
            bail!("GStreamer couldn't start playing this clip");
        }
        match (g.gst_element_get_state)(pipeline, ptr::null_mut(), ptr::null_mut(), 10 * SECOND) {
            STATE_CHANGE_FAILURE => {
                d.bus_error()?;
                bail!("GStreamer couldn't start playing this clip");
            }
            STATE_CHANGE_ASYNC => bail!("GStreamer took too long to start this clip"),
            _ => {}
        }
        if d.info.duration <= 0.0 {
            let mut ns = 0i64;
            if (g.gst_element_query_duration)(pipeline, FORMAT_TIME, &mut ns) != 0 && ns > 0 {
                d.info.duration = ns as f64 / SECOND as f64;
            }
        }
    }
    Ok(Box::new(d))
}

impl Gstreamer {
    /// An error GStreamer reported while playing, if any.
    fn bus_error(&self) -> Result<()> {
        if self.bus.is_null() {
            return Ok(());
        }
        // SAFETY: pop_filtered returns a message we own (or null); parse_error hands back a
        // GError and a debug string we own, both freed here.
        unsafe {
            let msg = (self.g.gst_bus_pop_filtered)(self.bus, MESSAGE_ERROR);
            if msg.is_null() {
                return Ok(());
            }
            let mut err: *mut GError = ptr::null_mut();
            let mut debug: *mut c_char = ptr::null_mut();
            (self.g.gst_message_parse_error)(msg, &mut err, &mut debug);
            if !debug.is_null() {
                (self.g.g_free)(debug.cast());
            }
            (self.g.gst_mini_object_unref)(msg);
            let text = take_error(self.g, err).unwrap_or_default();
            if text.contains("plug-in") || text.contains("plugin") {
                bail!("{INSTALL} ({text})");
            }
            bail!("GStreamer couldn't play this clip: {text}")
        }
    }

    /// The next packet from one sink, waiting at most `wait_ns`. None when there's nothing yet,
    /// or at the end (then `eos` is set).
    fn pull(&mut self, i: usize, wait_ns: u64) -> Option<Packet> {
        let g = self.g;
        let (el, video) = (self.sinks[i].el, self.sinks[i].video);
        loop {
            // SAFETY: `el` is an appsink we hold a reference to; the sample is ours to unref.
            let sample = unsafe { (g.gst_app_sink_try_pull_sample)(el, wait_ns) };
            if sample.is_null() {
                // SAFETY: as above.
                if unsafe { (g.gst_app_sink_is_eos)(el) } != 0 {
                    self.sinks[i].eos = true;
                }
                return None;
            }
            // SAFETY: the sample is alive until the unref just after.
            let packet = unsafe { self.packet(sample, video) };
            unsafe { (g.gst_mini_object_unref)(sample) };
            if packet.is_some() {
                return packet;
            }
        }
    }

    /// A sample's contents as a packet; None for one that can't be used (it's skipped).
    ///
    /// # Safety
    /// `sample` is a live GstSample from one of this decoder's appsinks.
    unsafe fn packet(&mut self, sample: Ptr, video: bool) -> Option<Packet> {
        let g = self.g;
        // SAFETY: the buffer and segment belong to the sample (not referenced separately), and
        // the buffer's layout is GStreamer 1.x's (see GstBuffer above).
        let buffer = unsafe { (g.gst_sample_get_buffer)(sample) };
        if buffer.is_null() {
            return None;
        }
        let pts = unsafe { (*buffer).pts };
        let at = if pts == CLOCK_TIME_NONE {
            self.last_at
        } else {
            // The position in the clip, which is what the buffer's time means unless the file
            // starts its timeline somewhere other than 0.
            let segment = unsafe { (g.gst_sample_get_segment)(sample) };
            let t = if segment.is_null() { CLOCK_TIME_NONE } else { unsafe { (g.gst_segment_to_stream_time)(segment, FORMAT_TIME, pts) } };
            (if t == CLOCK_TIME_NONE { pts } else { t }) as f64 / SECOND as f64
        };
        self.last_at = at;

        let mut map = GstMapInfo {
            memory: ptr::null_mut(),
            flags: 0,
            data: ptr::null_mut(),
            size: 0,
            maxsize: 0,
            user_data: [ptr::null_mut(); 4],
            reserved: [ptr::null_mut(); 4],
        };
        // SAFETY: a successful map makes `data` readable for `size` bytes until the unmap.
        if unsafe { (g.gst_buffer_map)(buffer, &mut map, MAP_READ) } == 0 {
            return None;
        }
        let bytes = unsafe { std::slice::from_raw_parts(map.data, map.size) };
        let packet = if video {
            // The caps fix the size and RGBA rows are always 4-byte aligned, so the rows are
            // packed with no padding.
            let (w, h) = self.info.video.unwrap_or((0, 0));
            let need = w as usize * h as usize * 4;
            (bytes.len() >= need && need > 0).then(|| Packet::Video(Frame { w, h, rgba: bytes[..need].to_vec(), at }))
        } else {
            let samples: Vec<f32> = bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
            (!samples.is_empty()).then_some(Packet::Audio { at, samples })
        };
        unsafe { (g.gst_buffer_unmap)(buffer, &mut map) };
        packet
    }
}

fn at(p: &Packet) -> f64 {
    match p {
        Packet::Audio { at, .. } => *at,
        Packet::Video(f) => f.at,
    }
}

impl Decoder for Gstreamer {
    fn info(&self) -> &Info {
        &self.info
    }

    fn next(&mut self) -> Result<Option<Packet>> {
        // Each sink holds one packet in hand and the earlier one goes first, so sound and
        // pictures come in time order. A sink that has nothing yet gets a short wait, then the
        // other's packet goes anyway: waiting longer could stall both, since the decoder may be
        // blocked until the other sink is emptied.
        let started = Instant::now();
        loop {
            self.bus_error()?;
            for i in 0..self.sinks.len() {
                if self.sinks[i].pending.is_none() && !self.sinks[i].eos {
                    self.sinks[i].pending = self.pull(i, 0);
                }
            }
            for i in 0..self.sinks.len() {
                if self.sinks[i].pending.is_none() && !self.sinks[i].eos {
                    self.sinks[i].pending = self.pull(i, 20_000_000);
                }
            }
            let earliest = (0..self.sinks.len())
                .filter(|&i| self.sinks[i].pending.is_some())
                .min_by(|&a, &b| at(self.sinks[a].pending.as_ref().unwrap()).total_cmp(&at(self.sinks[b].pending.as_ref().unwrap())));
            if let Some(i) = earliest {
                return Ok(self.sinks[i].pending.take());
            }
            if self.sinks.iter().all(|s| s.eos) {
                return Ok(None);
            }
            if started.elapsed() > Duration::from_secs(20) {
                bail!("GStreamer stopped sending this clip");
            }
        }
    }

    fn seek(&mut self, secs: f64) -> Result<()> {
        let ns = (secs.max(0.0) * SECOND as f64) as i64;
        // SAFETY: the pipeline is ours. A flushing seek empties the sinks before it returns;
        // get_state then waits (up to 5 s) for the packets from the new place. ACCURATE starts
        // exactly there rather than at the keyframe before it, which may be many seconds back.
        unsafe {
            if (self.g.gst_element_seek_simple)(self.pipeline, FORMAT_TIME, SEEK_FLUSH | SEEK_ACCURATE, ns) == 0 {
                self.bus_error()?;
                bail!("GStreamer couldn't move in this clip");
            }
            (self.g.gst_element_get_state)(self.pipeline, ptr::null_mut(), ptr::null_mut(), 5 * SECOND);
        }
        for s in &mut self.sinks {
            s.pending = None;
            s.eos = false;
        }
        self.last_at = secs.max(0.0);
        Ok(())
    }
}

impl Drop for Gstreamer {
    fn drop(&mut self) {
        // SAFETY: stopping the pipeline (NULL state) ends its threads before the references this
        // holds are released, each once.
        unsafe {
            (self.g.gst_element_set_state)(self.pipeline, STATE_NULL);
            for s in &self.sinks {
                (self.g.gst_object_unref)(s.el);
            }
            if !self.bus.is_null() {
                (self.g.gst_object_unref)(self.bus);
            }
            (self.g.gst_object_unref)(self.pipeline);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::decode::MAX_VIDEO_W;
    use super::*;
    use std::path::PathBuf;
    use std::process::Command;

    /// True when this computer can run the tests; otherwise says why they're skipped.
    fn ready(test: &str) -> bool {
        if let Err(e) = gst() {
            println!("{test}: skipped, no GStreamer ({e})");
            return false;
        }
        if Command::new("ffmpeg").arg("-version").output().map_or(true, |o| !o.status.success()) {
            println!("{test}: skipped, no ffmpeg to make the test files");
            return false;
        }
        true
    }

    /// Makes a two-second test file with ffmpeg. None (with a note) when this ffmpeg can't, such
    /// as one built without libx265.
    fn make(name: &str, args: &[&str]) -> Option<PathBuf> {
        let dir = std::env::temp_dir().join(format!("panoram-gst-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        let out = Command::new("ffmpeg").args(["-y", "-loglevel", "error"]).args(args).arg(&path).output().unwrap();
        if !out.status.success() {
            println!("{name}: skipped, ffmpeg couldn't make it: {}", String::from_utf8_lossy(&out.stderr));
            return None;
        }
        Some(path)
    }

    const TESTSRC: [&str; 4] = ["-f", "lavfi", "-i", "testsrc=size=1280x720:rate=30:duration=2"];
    const SINE: [&str; 4] = ["-f", "lavfi", "-i", "sine=frequency=440:duration=2"];

    struct Played {
        samples: usize,
        loud: f32,
        frames: Vec<Frame>,
    }

    /// Plays the whole file, checking that times only go forward (allowing for the two streams
    /// overlapping a little).
    fn play(d: &mut Box<dyn Decoder>) -> Played {
        let mut p = Played { samples: 0, loud: 0.0, frames: Vec::new() };
        let mut latest = f64::MIN;
        while let Some(packet) = d.next().unwrap() {
            let t = at(&packet);
            assert!(t >= latest - 0.5, "{t} came after {latest}");
            latest = latest.max(t);
            match packet {
                Packet::Audio { samples, .. } => {
                    p.samples += samples.len();
                    p.loud = samples.iter().fold(p.loud, |m, s| m.max(s.abs()));
                }
                Packet::Video(f) => {
                    if let Some(prev) = p.frames.last() {
                        assert!(f.at > prev.at, "frame at {} after {}", f.at, prev.at);
                    }
                    assert_eq!(f.rgba.len(), (f.w * f.h * 4) as usize);
                    p.frames.push(f);
                }
            }
        }
        p
    }

    fn pixel(f: &Frame, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * f.w + x) * 4) as usize;
        [f.rgba[i], f.rgba[i + 1], f.rgba[i + 2], f.rgba[i + 3]]
    }

    fn not_black(f: &Frame) -> bool {
        f.rgba.chunks_exact(4).any(|p| p[0] > 100 || p[1] > 100 || p[2] > 100)
    }

    /// The checks every file with both sound and pictures gets: sizes, length, all the sound, 60
    /// frames, and a seek to one second.
    fn check_av(path: &Path) -> Played {
        let mut d = open(path, MAX_VIDEO_W).unwrap();
        let info = d.info().clone();
        assert_eq!(info.video, Some((640, 360)), "{path:?}");
        assert_eq!(info.audio, Some((44100, 1)), "{path:?}");
        assert!((info.duration - 2.0).abs() < 0.15, "{path:?}: {}", info.duration);
        let p = play(&mut d);
        // AAC adds a little silence at the start and end.
        assert!((p.samples as f64 - 88200.0).abs() < 4410.0, "{path:?}: {} samples", p.samples);
        // ffmpeg's sine plays at an eighth of full volume.
        assert!((0.1..0.16).contains(&p.loud), "{path:?}: the sound is too quiet or loud ({})", p.loud);
        assert!((57..=63).contains(&p.frames.len()), "{path:?}: {} frames", p.frames.len());
        assert!(p.frames.iter().all(not_black), "{path:?}: a black frame");
        assert!(p.frames[0].at < 0.1, "{path:?}: first frame at {}", p.frames[0].at);

        d.seek(1.0).unwrap();
        let (mut audio_at, mut video_at) = (None, None);
        for _ in 0..200 {
            match d.next().unwrap() {
                Some(Packet::Audio { at, .. }) => {
                    audio_at.get_or_insert(at);
                }
                Some(Packet::Video(f)) => {
                    video_at.get_or_insert(f.at);
                }
                None => break,
            }
            if audio_at.is_some() && video_at.is_some() {
                break;
            }
        }
        let (a, v) = (audio_at.expect("no sound after the seek"), video_at.expect("no picture after the seek"));
        assert!((0.8..=1.1).contains(&a), "{path:?}: sound at {a} after seeking to 1");
        assert!((0.8..=1.1).contains(&v), "{path:?}: picture at {v} after seeking to 1");
        println!("{}: ok ({} samples, {} frames, seek to {a:.3}/{v:.3})", path.file_name().unwrap().to_string_lossy(), p.samples, p.frames.len());
        p
    }

    #[test]
    fn plays_an_mp4_with_the_right_colours() {
        if !ready("mp4") {
            return;
        }
        // Red on the left, blue on the right, to catch red and blue swapped.
        let Some(p) = make(
            "colours.mp4",
            &[
                SINE[0], SINE[1], SINE[2], SINE[3],
                "-filter_complex", "color=c=red:s=640x720:r=30:d=2[l];color=c=blue:s=640x720:r=30:d=2[r];[l][r]hstack,format=yuv420p[v]",
                "-map", "[v]", "-map", "0:a", "-c:v", "libx264", "-c:a", "aac",
            ],
        ) else {
            return;
        };
        let played = check_av(&p);
        let f = &played.frames[10];
        let (left, right) = (pixel(f, 160, 180), pixel(f, 480, 180));
        assert!(left[0] > 200 && left[2] < 60 && left[3] == 255, "left should be red: {left:?}");
        assert!(right[2] > 200 && right[0] < 60, "right should be blue: {right:?}");
    }

    #[test]
    fn plays_a_mov() {
        if !ready("mov") {
            return;
        }
        let mut args = TESTSRC.to_vec();
        args.extend(SINE);
        args.extend(["-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac"]);
        if let Some(p) = make("testsrc.mov", &args) {
            check_av(&p);
        }
    }

    #[test]
    fn plays_hevc() {
        if !ready("hevc") {
            return;
        }
        let mut args = TESTSRC.to_vec();
        args.extend(SINE);
        args.extend(["-c:v", "libx265", "-pix_fmt", "yuv420p", "-tag:v", "hvc1", "-c:a", "aac"]);
        if let Some(p) = make("hevc.mp4", &args) {
            check_av(&p);
        }
    }

    #[test]
    fn plays_sound_only() {
        if !ready("m4a") {
            return;
        }
        let mut args = SINE.to_vec();
        args.extend(["-c:a", "aac"]);
        let Some(p) = make("sine.m4a", &args) else { return };
        let mut d = open(&p, MAX_VIDEO_W).unwrap();
        assert_eq!(d.info().video, None);
        assert_eq!(d.info().audio, Some((44100, 1)));
        assert!((d.info().duration - 2.0).abs() < 0.15, "{}", d.info().duration);
        let played = play(&mut d);
        assert!(played.frames.is_empty());
        assert!((played.samples as f64 - 88200.0).abs() < 4410.0, "{} samples", played.samples);
        d.seek(1.0).unwrap();
        let Some(Packet::Audio { at, .. }) = d.next().unwrap() else { panic!("nothing after the seek") };
        assert!((0.8..=1.1).contains(&at), "{at}");
        println!("m4a: ok ({} samples, seek to {at:.3})", played.samples);
    }

    #[test]
    fn plays_pictures_only() {
        if !ready("video only") {
            return;
        }
        let mut args = TESTSRC.to_vec();
        args.extend(["-c:v", "libx264", "-pix_fmt", "yuv420p", "-an"]);
        let Some(p) = make("silent.mp4", &args) else { return };
        let mut d = open(&p, MAX_VIDEO_W).unwrap();
        assert_eq!(d.info().audio, None);
        assert_eq!(d.info().video, Some((640, 360)));
        let played = play(&mut d);
        assert_eq!(played.samples, 0);
        assert!((57..=63).contains(&played.frames.len()), "{} frames", played.frames.len());
        assert!(played.frames.iter().all(not_black));
        d.seek(1.0).unwrap();
        let Some(Packet::Video(f)) = d.next().unwrap() else { panic!("nothing after the seek") };
        assert!((0.8..=1.1).contains(&f.at), "{}", f.at);
        println!("video only: ok ({} frames, seek to {:.3})", played.frames.len(), f.at);
    }

    #[test]
    fn a_file_that_isnt_a_clip_is_an_error() {
        if gst().is_err() {
            println!("not a clip: skipped, no GStreamer");
            return;
        }
        let dir = std::env::temp_dir().join(format!("panoram-gst-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("junk.mp4");
        std::fs::write(&p, b"\0\0\0\x20ftypisom this is not really a video at all").unwrap();
        let e = open(&p, MAX_VIDEO_W).err().expect("junk opened");
        println!("not a clip: {e}");
    }

    #[test]
    fn without_gstreamer_says_what_to_install() {
        if let Err(why) = gst() {
            let e = open(Path::new("/nonexistent/clip.mp4"), MAX_VIDEO_W).err().expect("opened without GStreamer");
            assert!(e.to_string().contains("GStreamer"), "{e}");
            println!("no GStreamer ({why}): {e}");
        } else {
            println!("without GStreamer: skipped, this computer has it");
        }
    }

    #[test]
    fn chooses_the_sound_track_a_player_would() {
        let en = || Some("en".to_string());
        let fr = || Some("fr".to_string());
        // The one marked as the default wins over the language.
        assert_eq!(choose(&[(0, en()), (STREAM_FLAG_SELECT, fr())], "en"), 1);
        // Marked the other way: the others unselected.
        assert_eq!(choose(&[(STREAM_FLAG_UNSELECT, en()), (0, fr())], "en"), 1);
        // Several marked: Pano's language among them.
        assert_eq!(choose(&[(STREAM_FLAG_SELECT, fr()), (STREAM_FLAG_SELECT, en())], "en"), 1);
        assert_eq!(choose(&[(STREAM_FLAG_SELECT, fr()), (0, en()), (STREAM_FLAG_SELECT, None)], "en"), 0);
        // None marked: the language, else the first.
        assert_eq!(choose(&[(0, fr()), (0, en())], "en"), 1);
        assert_eq!(choose(&[(0, fr()), (0, None)], "en"), 0);
        assert_eq!(choose(&[(0, None)], "en"), 0);
    }

    #[test]
    fn turns_pictures_by_their_tag() {
        assert_eq!(flip_method("rotate-90"), Some(1));
        assert_eq!(flip_method("rotate-0"), None);
        assert!(turns_sideways(flip_method("rotate-270").unwrap()));
        assert!(!turns_sideways(flip_method("rotate-180").unwrap()));
        assert_eq!(track_part("abc123/001"), "001");
    }

    /// How far a file says to turn its video clockwise, as ffprobe (so any player) reads it.
    fn clockwise(path: &Path) -> Option<i32> {
        let out = Command::new("ffprobe")
            .args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream_side_data=rotation", "-of", "default=nw=1:nk=1"])
            .arg(path)
            .output()
            .ok()?;
        let ccw: i32 = String::from_utf8_lossy(&out.stdout).lines().find_map(|l| l.trim().parse().ok())?;
        Some((-ccw).rem_euclid(360))
    }

    fn is_red(p: [u8; 4]) -> bool {
        p[0] > 180 && p[1] < 80 && p[2] < 80
    }

    #[test]
    fn plays_turned_phone_video_upright() {
        if !ready("rotation") {
            return;
        }
        // Grey with a red square in the top left corner, as the camera saw it.
        let Some(plain) = make(
            "upright.mp4",
            &["-f", "lavfi", "-i", "color=c=gray:s=1280x720:r=30:d=1,drawbox=x=0:y=0:w=240:h=240:color=red:t=fill", "-c:v", "libx264", "-pix_fmt", "yuv420p"],
        ) else {
            return;
        };
        let plain_s = plain.to_string_lossy().to_string();
        for ccw in ["90", "180", "270"] {
            let name = format!("turned-{ccw}.mp4");
            // Tags the turn without touching the pictures, the way phones store it.
            let Some(p) = make(&name, &["-display_rotation", ccw, "-i", &plain_s, "-c", "copy"])
                .or_else(|| make(&name, &["-i", &plain_s, "-c", "copy", "-metadata:s:v", &format!("rotate={}", (360 - ccw.parse::<i32>().unwrap()) % 360)]))
            else {
                return;
            };
            let Some(cw) = clockwise(&p) else {
                panic!("{name}: ffmpeg wrote no rotation");
            };
            let mut d = open(&p, MAX_VIDEO_W).unwrap();
            let want = if cw == 180 { (640, 360) } else { (640, 1136) };
            assert_eq!(d.info().video, Some(want), "{name}: turned {cw} clockwise");
            let f = loop {
                match d.next().unwrap() {
                    Some(Packet::Video(f)) => break f,
                    Some(_) => {}
                    None => panic!("{name}: no pictures"),
                }
            };
            let (w, h) = (f.w, f.h);
            let corners = [(w / 20, h / 20), (w - w / 20, h / 20), (w - w / 20, h - h / 20), (w / 20, h - h / 20)];
            // Turning clockwise moves the top left corner round the corners in that order.
            let red_at = (cw / 90) as usize % 4;
            for (i, (x, y)) in corners.iter().enumerate() {
                let p = pixel(&f, (*x).min(w - 1), (*y).min(h - 1));
                assert_eq!(is_red(p), i == red_at, "{name}: corner {i} is {p:?}, the red one should be {red_at}");
            }
            println!("{name}: ok (turned {cw} clockwise, {w}x{h}, red in corner {red_at})");
        }
    }

    /// The main pitch of some sound, from how often it crosses zero.
    fn pitch(d: &mut Box<dyn Decoder>) -> f64 {
        let (rate, channels) = d.info().audio.unwrap();
        let mut mono = Vec::new();
        while let Some(p) = d.next().unwrap() {
            if let Packet::Audio { samples, .. } = p {
                mono.extend(samples.chunks(channels as usize).map(|c| c[0]));
            }
        }
        let crossings = mono.windows(2).filter(|w| (w[0] < 0.0) != (w[1] < 0.0)).count();
        crossings as f64 / 2.0 / (mono.len() as f64 / rate as f64)
    }

    /// Two AAC tracks: 440 Hz first, 1000 Hz second, with these extra ffmpeg options.
    fn two_tracks(name: &str, opts: &[&str]) -> Option<PathBuf> {
        let mut args = vec!["-f", "lavfi", "-i", "sine=frequency=440:duration=2", "-f", "lavfi", "-i", "sine=frequency=1000:duration=2", "-map", "0:a", "-map", "1:a", "-c:a", "aac"];
        args.extend(opts);
        make(name, &args)
    }

    fn near(hz: f64, want: f64) -> bool {
        (hz - want).abs() < want * 0.1
    }

    #[test]
    fn plays_the_right_one_of_several_sound_tracks() {
        if !ready("tracks") {
            return;
        }
        let lang = |a: &str, b: &str| ["-metadata:s:a:0".to_string(), format!("language={a}"), "-metadata:s:a:1".to_string(), format!("language={b}")];
        for ext in ["mp4", "mkv"] {
            // The second is marked as the default; the first is in Pano's language.
            let l = lang("eng", "fra");
            let mut o: Vec<&str> = l.iter().map(String::as_str).collect();
            o.extend(["-disposition:a:0", "0", "-disposition:a:1", "default"]);
            if let Some(p) = two_tracks(&format!("default.{ext}"), &o) {
                let hz = pitch(&mut open_in(&p, MAX_VIDEO_W, "en").unwrap());
                assert!(near(hz, 1000.0), "default.{ext}: played {hz:.0} Hz, not the default track");
                println!("default.{ext}: ok ({hz:.0} Hz)");
            }
            // Both marked: Pano's language decides; three-letter tags match two-letter codes.
            let l = lang("fra", "eng");
            let mut o: Vec<&str> = l.iter().map(String::as_str).collect();
            o.extend(["-disposition:a:0", "default", "-disposition:a:1", "default"]);
            if let Some(p) = two_tracks(&format!("languages.{ext}"), &o) {
                let en = pitch(&mut open_in(&p, MAX_VIDEO_W, "en").unwrap());
                let fr = pitch(&mut open_in(&p, MAX_VIDEO_W, "fr").unwrap());
                assert!(near(en, 1000.0), "languages.{ext}: English played {en:.0} Hz");
                assert!(near(fr, 440.0), "languages.{ext}: French played {fr:.0} Hz");
                println!("languages.{ext}: ok (en {en:.0} Hz, fr {fr:.0} Hz)");
            }
            // Neither marked apart nor tagged: the first.
            if let Some(p) = two_tracks(&format!("plain.{ext}"), &["-disposition:a:0", "default", "-disposition:a:1", "default"]) {
                let hz = pitch(&mut open_in(&p, MAX_VIDEO_W, "en").unwrap());
                assert!(near(hz, 440.0), "plain.{ext}: played {hz:.0} Hz, not the first track");
                println!("plain.{ext}: ok ({hz:.0} Hz)");
            }
        }
    }
}
