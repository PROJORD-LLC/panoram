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
use std::sync::OnceLock;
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
    ],
    "libgstreamer-1.0.so.0" => [
        gst_init_check: unsafe extern "C" fn(*mut c_int, *mut *mut *mut c_char, *mut *mut GError) -> Gboolean,
        gst_filename_to_uri: unsafe extern "C" fn(*const c_char, *mut *mut GError) -> *mut c_char,
        gst_parse_launch: unsafe extern "C" fn(*const c_char, *mut *mut GError) -> Ptr,
        gst_object_ref_sink: unsafe extern "C" fn(Ptr) -> Ptr,
        gst_object_unref: unsafe extern "C" fn(Ptr),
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

/// What the discoverer found in a file.
struct Streams {
    /// Rate and channels.
    audio: Option<(u32, u16)>,
    /// Width and height as shown (the pixel shape applied), before scaling.
    video: Option<(u32, u32)>,
    duration: f64,
}

/// Reads what the file holds, without playing it.
fn discover(g: &Gst, path: &CStr) -> Result<Streams> {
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

    // SAFETY: all the getters below take the info (or a stream info from its lists, which stay
    // alive until the list is freed) and return plain numbers or lists we own.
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
        let audio = if list.is_null() {
            None
        } else {
            let a = (*list).data;
            let rate = (g.gst_discoverer_audio_info_get_sample_rate)(a);
            let channels = (g.gst_discoverer_audio_info_get_channels)(a);
            (g.gst_discoverer_stream_info_list_free)(list);
            // Unknown values get common ones; the pipeline then converts to them, so what
            // Info says is always what comes out.
            Some((if rate == 0 { 48_000 } else { rate }, if channels == 0 { 2 } else { channels.min(8) as u16 }))
        };

        let list = (g.gst_discoverer_info_get_video_streams)(info.1);
        let mut video = None;
        let mut node = list;
        while !node.is_null() {
            let v = (*node).data;
            // A still picture (an album's cover in an M4A) isn't the clip's video.
            if (g.gst_discoverer_video_info_is_image)(v) == 0 {
                let (w, h) = ((g.gst_discoverer_video_info_get_width)(v), (g.gst_discoverer_video_info_get_height)(v));
                let (n, d) = ((g.gst_discoverer_video_info_get_par_num)(v), (g.gst_discoverer_video_info_get_par_denom)(v));
                // Pixels that aren't square (some camera and TV files) are widened or narrowed so
                // the picture keeps the shape it's meant to show at.
                let w = if n > 0 && d > 0 && n != d { (w as u64 * n as u64 / d as u64) as u32 } else { w };
                video = Some(if w == 0 || h == 0 { (16, 9) } else { (w, h) });
                break;
            }
            node = (*node).next;
        }
        if !list.is_null() {
            (g.gst_discoverer_stream_info_list_free)(list);
        }

        let ns = (g.gst_discoverer_info_get_duration)(info.1);
        let duration = if ns == CLOCK_TIME_NONE { 0.0 } else { ns as f64 / SECOND as f64 };
        Ok(Streams { audio, video, duration })
    }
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
    info: Info,
    /// The last packet's time, for a buffer that comes without one.
    last_at: f64,
}

// SAFETY: GStreamer's elements, bus and samples are reference-counted and their functions used
// here are thread-safe (MT safe in GStreamer's documentation). The decoder is moved to the one
// thread that plays the clip and used only there (Decoder is Send, not Sync).
unsafe impl Send for Gstreamer {}

pub fn open(path: &Path, max_w: u32) -> Result<Box<dyn Decoder>> {
    let g = gst().map_err(|e| anyhow!("{INSTALL} ({e})"))?;
    let cpath = CString::new(path.as_os_str().as_bytes()).map_err(|_| anyhow!("the clip's file name can't be passed to GStreamer"))?;
    let streams = discover(g, &cpath)?;
    if streams.audio.is_none() && streams.video.is_none() {
        bail!("there's no sound or picture in this clip");
    }
    let video = streams.video.map(|(w, h)| scaled(w, h, max_w));

    // Each branch starts with a converter, not a queue: decodebin's pads appear while the file is
    // read, and the converter only accepts its own kind (sound or pictures), so each pad links to
    // the right branch. Pictures are scaled before the conversion to RGBA, so fewer pixels are
    // converted (the first videoconvert passes through unless the scaler can't take the format).
    // sync=false: Panoram's player does its own timing, so the sinks hand packets over as soon
    // as they're decoded; max-buffers keeps the decoding only a little ahead.
    let mut desc = String::from("filesrc name=src ! decodebin name=d");
    if let Some((rate, channels)) = streams.audio {
        desc += &format!(
            " d. ! audioconvert ! audioresample ! audio/x-raw,format=F32LE,layout=interleaved,rate={rate},channels={channels} ! queue ! appsink name=a sync=false max-buffers=8 enable-last-sample=false"
        );
    }
    if let Some((w, h)) = video {
        desc += &format!(
            " d. ! videoconvert ! videoscale add-borders=false ! videoconvert ! video/x-raw,format=RGBA,width={w},height={h},pixel-aspect-ratio=1/1 ! queue ! appsink name=v sync=false max-buffers=4 enable-last-sample=false"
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
        // The elements used are all in GStreamer's base plugins, so a failure here means they're
        // missing.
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
        info: Info { audio: streams.audio, video, duration: streams.duration },
        last_at: 0.0,
    };

    // SAFETY: the pipeline is a bin holding these names (from the description above); each
    // get_by_name returns a reference Drop (or here, for src) releases. g_object_set takes
    // name/value pairs ended by null; "location" is a string property.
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
}
