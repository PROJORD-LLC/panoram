//! Windows' hardware video encoders and decoders through Media Foundation: the one interface every
//! graphics card maker's driver offers on Windows (NVIDIA, AMD and Intel all register their AV1
//! encoders with it, as does Microsoft's Direct3D 12 encoder), so Panoram needs no vendor's SDK.
//!
//! Only hardware encoders are used (they run asynchronously: the encoder says when it wants a
//! picture and when a packet is ready). Decoding is for hw.rs's check only, and uses any decoder
//! Windows has (Microsoft's AV1 Video Extension for AV1).

use crate::Backend;
use std::collections::VecDeque;
use windows::core::{Interface, GUID, PWSTR};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{D3D11CreateDevice, ID3D11Device, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_MULTITHREADED};
use windows::Win32::System::Variant::VARIANT;

/// 100-nanosecond units per picture, at the 20 pictures a second the settings count.
const FRAME_100NS: i64 = 10_000_000 / 20;

/// COM on this thread (whatever kind it already has) and Media Foundation in the process.
fn start() -> Result<(), String> {
    // A thread COM already runs on in another mode keeps it (RPC_E_CHANGED_MODE): fine for MF.
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    static STARTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let ok = *STARTED.get_or_init(|| unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE).is_ok() });
    if ok {
        Ok(())
    } else {
        Err("Media Foundation didn't start".into())
    }
}

fn e(what: &str) -> impl Fn(windows::core::Error) -> String + '_ {
    move |err| format!("{what}: {err}")
}

/// One encoder or decoder Windows lists: its name, maker (`VEN_10DE` and so on, empty when it
/// doesn't say), the way to make it, and for an encoder the graphics card it runs on.
pub(crate) struct Found {
    pub name: String,
    pub vendor: String,
    activate: IMFActivate,
    adapter: Option<IDXGIAdapter1>,
}

// IMFActivate objects are free-threaded (they're used from the thread that checks them).
unsafe impl Send for Found {}
unsafe impl Sync for Found {}

fn string(a: &IMFActivate, key: &GUID) -> String {
    let mut p = PWSTR::null();
    let mut len = 0u32;
    unsafe {
        if a.GetAllocatedString(key, &mut p, &mut len).is_ok() && !p.is_null() {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as *const _));
            return s;
        }
    }
    String::new()
}

/// What Windows lists for these types; with `adapter`, only what runs on that graphics card.
fn list(category: GUID, flags: MFT_ENUM_FLAG, input: Option<GUID>, output: Option<GUID>, adapter: Option<&IDXGIAdapter1>) -> Vec<Found> {
    if start().is_err() {
        return vec![];
    }
    let info = |g: GUID| MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: g };
    let (inp, out) = (input.map(info), output.map(info));
    let mut acts: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut n = 0u32;
    let r = unsafe {
        let attrs = adapter.and_then(|a| {
            let luid = a.GetDesc1().ok()?.AdapterLuid;
            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 1).ok()?;
            let attrs = attrs?;
            attrs.SetBlob(&MFT_ENUM_ADAPTER_LUID, std::slice::from_raw_parts(&luid as *const _ as *const u8, std::mem::size_of_val(&luid))).ok()?;
            Some(attrs)
        });
        MFTEnum2(category, flags, inp.as_ref().map(|p| p as *const _), out.as_ref().map(|p| p as *const _), attrs.as_ref(), &mut acts, &mut n)
    };
    if r.is_err() || acts.is_null() {
        return vec![];
    }
    let mut found = vec![];
    for i in 0..n as usize {
        // Each entry is taken out of the array (and released by its Found); then the array goes.
        if let Some(a) = unsafe { std::ptr::read(acts.add(i)) } {
            found.push(Found { name: string(&a, &MFT_FRIENDLY_NAME_Attribute), vendor: string(&a, &MFT_ENUM_HARDWARE_VENDOR_ID_Attribute), activate: a, adapter: adapter.cloned() });
        }
    }
    unsafe { CoTaskMemFree(Some(acts as *const _)) };
    found
}

/// The hardware encoders that make `codec` (MFVideoFormat_AV1 for Panoram) from NV12 pictures, on
/// each graphics card in turn (the first is the one Windows puts first), best first on each as
/// Windows sorts them: the card makers' own, and Microsoft's Direct3D 12 one where the card can.
pub(crate) fn encoders(codec: GUID) -> Vec<Found> {
    let flags = MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_ASYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER;
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else { return vec![] };
    let mut found = vec![];
    for i in 0.. {
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(i) }) else { break };
        let software = unsafe { adapter.GetDesc1() }.map_or(true, |d| d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0);
        if !software {
            found.extend(list(MFT_CATEGORY_VIDEO_ENCODER, flags, Some(MFVideoFormat_NV12), Some(codec), Some(&adapter)));
        }
    }
    found
}

/// The decoders (synchronous ones: software, or hardware behind a software face) for `codec`.
fn decoders(codec: GUID) -> Vec<Found> {
    list(MFT_CATEGORY_VIDEO_DECODER, MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_LOCALMFT | MFT_ENUM_FLAG_SORTANDFILTER, Some(codec), None, None)
}

fn video_type(subtype: &GUID, w: u32, h: u32) -> Result<IMFMediaType, String> {
    unsafe {
        let t = MFCreateMediaType().map_err(e("a media type"))?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).map_err(e("a media type"))?;
        t.SetGUID(&MF_MT_SUBTYPE, subtype).map_err(e("a media type"))?;
        set_size(&t, w, h)?;
        Ok(t)
    }
}

fn set_size(t: &IMFMediaType, w: u32, h: u32) -> Result<(), String> {
    unsafe {
        t.SetUINT64(&MF_MT_FRAME_SIZE, ((w as u64) << 32) | h as u64).map_err(e("the picture size"))?;
        t.SetUINT64(&MF_MT_FRAME_RATE, (20u64 << 32) | 1).map_err(e("the picture rate"))?;
        t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1).map_err(e("the pixel shape"))?;
        t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32).map_err(e("progressive pictures"))?;
    }
    Ok(())
}

/// A sample holding these bytes, at picture `pts`.
fn sample(bytes: &[u8], pts: i64) -> Result<IMFSample, String> {
    unsafe {
        let buf = MFCreateMemoryBuffer(bytes.len() as u32).map_err(e("a buffer"))?;
        let mut p = std::ptr::null_mut();
        buf.Lock(&mut p, None, None).map_err(e("a buffer"))?;
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
        buf.Unlock().map_err(e("a buffer"))?;
        buf.SetCurrentLength(bytes.len() as u32).map_err(e("a buffer"))?;
        let s = MFCreateSample().map_err(e("a sample"))?;
        s.AddBuffer(&buf).map_err(e("a sample"))?;
        s.SetSampleTime(pts * FRAME_100NS).map_err(e("a sample"))?;
        s.SetSampleDuration(FRAME_100NS).map_err(e("a sample"))?;
        Ok(s)
    }
}

fn bytes_of(s: &IMFSample) -> Result<Vec<u8>, String> {
    unsafe {
        let buf = s.ConvertToContiguousBuffer().map_err(e("a packet"))?;
        let (mut p, mut len) = (std::ptr::null_mut(), 0u32);
        buf.Lock(&mut p, None, Some(&mut len)).map_err(e("a packet"))?;
        let v = std::slice::from_raw_parts(p, len as usize).to_vec();
        let _ = buf.Unlock();
        Ok(v)
    }
}

/// One output from a transform: a sample it made, or one into a buffer of the size it asks for.
/// None when it needs more input. Err(STREAM_CHANGE) is passed on.
fn output(t: &IMFTransform, stream: u32) -> Result<Option<IMFSample>, windows::core::Error> {
    unsafe {
        let info = t.GetOutputStreamInfo(stream)?;
        let provides = info.dwFlags & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0 as u32) != 0;
        let mine = if provides {
            None
        } else {
            let s = MFCreateSample()?;
            s.AddBuffer(&MFCreateMemoryBuffer(info.cbSize.max(1 << 16))?)?;
            Some(s)
        };
        let mut out = [MFT_OUTPUT_DATA_BUFFER { dwStreamID: stream, pSample: std::mem::ManuallyDrop::new(mine), dwStatus: 0, pEvents: std::mem::ManuallyDrop::new(None) }];
        let mut status = 0u32;
        let r = t.ProcessOutput(0, &mut out, &mut status);
        let sample = std::mem::ManuallyDrop::take(&mut out[0].pSample);
        drop(std::mem::ManuallyDrop::take(&mut out[0].pEvents));
        match r {
            Ok(()) => Ok(sample),
            Err(err) if err.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => Ok(None),
            Err(err) => Err(err),
        }
    }
}

/// A hardware encoder's stream (Backend), fed NV12 pictures, giving one packet per picture in the
/// order sent (no pictures reordered: B-frames off, low latency on).
pub(crate) struct Encoder {
    /// What made `t`: shutting it down ends `t`, and lets it make a fresh one for the next stream.
    activate: IMFActivate,
    /// The card's device, shared with the encoder (kept for as long as it runs).
    _device: Option<(ID3D11Device, IMFDXGIDeviceManager)>,
    t: IMFTransform,
    events: IMFMediaEventGenerator,
    codec_api: Option<ICodecAPI>,
    out_stream: u32,
    in_stream: u32,
    width: usize,
    height: usize,
    /// Pictures the encoder has asked for and not yet been given.
    wanted: u32,
    drained: bool,
    ready: VecDeque<Vec<u8>>,
    sent: i64,
    nv12: Vec<u8>,
}

// Media Foundation's transforms are used from one thread at a time here (behind &mut).
unsafe impl Send for Encoder {}

impl Encoder {
    /// An encoder from `found`, making `codec` at these settings.
    pub(crate) fn new(found: &Found, codec: GUID, s: &crate::Settings) -> Result<Encoder, String> {
        start()?;
        unsafe {
            let t: IMFTransform = found.activate.ActivateObject().map_err(e("starting the encoder"))?;
            let attrs = t.GetAttributes().map_err(e("the encoder's attributes"))?;
            if attrs.GetUINT32(&MF_TRANSFORM_ASYNC).unwrap_or(0) == 0 {
                return Err("the encoder isn't asynchronous".into());
            }
            attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1).map_err(e("unlocking the encoder"))?;
            let _ = attrs.SetUINT32(&MF_LOW_LATENCY, 1);
            let events: IMFMediaEventGenerator = t.cast().map_err(e("the encoder's events"))?;
            // The encoder's card, shared through a device manager: some encoders (Microsoft's
            // Direct3D 12 one) need it; the others take it or say they don't use one.
            let device = found.adapter.as_ref().and_then(|a| {
                let mut dev = None;
                D3D11CreateDevice(a, D3D_DRIVER_TYPE_UNKNOWN, Default::default(), D3D11_CREATE_DEVICE_VIDEO_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut dev), None, None).ok()?;
                let dev: ID3D11Device = dev?;
                if let Ok(mt) = dev.cast::<windows::Win32::Graphics::Direct3D11::ID3D11Multithread>() {
                    let _ = mt.SetMultithreadProtected(true);
                }
                let (mut token, mut mgr) = (0u32, None);
                MFCreateDXGIDeviceManager(&mut token, &mut mgr).ok()?;
                let mgr = mgr?;
                mgr.ResetDevice(&dev, token).ok()?;
                Some((dev, mgr))
            });
            if let Some((_, mgr)) = &device {
                let _ = t.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, mgr.as_raw() as usize);
            }
            let (mut ins, mut outs) = ([0u32], [0u32]);
            let (in_stream, out_stream) = if t.GetStreamIDs(&mut ins, &mut outs).is_ok() { (ins[0], outs[0]) } else { (0, 0) };
            let codec_api: Option<ICodecAPI> = t.cast().ok();
            let configure = |api: &ICodecAPI| {
                // Constant quality, the processor path's crf mapped onto 0 (worst) to 100 (best),
                // with its cap as the most it may spend; no pictures held back or reordered.
                let quality = 100u32.saturating_sub(s.crf * 100 / 63);
                let _ = api.SetValue(&CODECAPI_AVEncCommonRateControlMode, &VARIANT::from(eAVEncCommonRateControlMode_Quality.0 as u32));
                let _ = api.SetValue(&CODECAPI_AVEncCommonQuality, &VARIANT::from(quality));
                let _ = api.SetValue(&CODECAPI_AVEncCommonMaxBitRate, &VARIANT::from(s.max_kbps * 1000));
                let _ = api.SetValue(&CODECAPI_AVEncMPVDefaultBPictureCount, &VARIANT::from(0u32));
                let _ = api.SetValue(&CODECAPI_AVLowLatencyMode, &VARIANT::from(true));
            };
            if let Some(api) = &codec_api {
                configure(api);
            }
            let out = video_type(&codec, s.width, s.height)?;
            out.SetUINT32(&MF_MT_AVG_BITRATE, s.max_kbps * 1000).map_err(e("the bitrate"))?;
            if codec == MFVideoFormat_H264 {
                // eAVEncH264VProfile_Main: H.264 is only used by the tests of this code.
                let _ = out.SetUINT32(&MF_MT_MPEG2_PROFILE, 77);
            }
            t.SetOutputType(out_stream, &out, 0).map_err(e("the encoder refused its output"))?;
            let mut set_input = Err("the encoder takes no NV12 pictures".to_string());
            for i in 0.. {
                let Ok(it) = t.GetInputAvailableType(in_stream, i) else { break };
                if it.GetGUID(&MF_MT_SUBTYPE).ok() == Some(MFVideoFormat_NV12) {
                    set_size(&it, s.width, s.height)?;
                    set_input = t.SetInputType(in_stream, &it, 0).map_err(e("the encoder refused NV12 pictures"));
                    break;
                }
            }
            set_input?;
            if let Some(api) = &codec_api {
                configure(api);
            }
            t.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0).map_err(e("starting the stream"))?;
            t.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0).map_err(e("starting the stream"))?;
            let (width, height) = (s.width as usize, s.height as usize);
            Ok(Encoder { activate: found.activate.clone(), _device: device, t, events, codec_api, out_stream, in_stream, width, height, wanted: 0, drained: false, ready: VecDeque::new(), sent: 0, nv12: vec![0; width * height * 3 / 2] })
        }
    }

    /// Handles the encoder's next event (waiting for one when `wait`). false when there's none.
    fn pump(&mut self, wait: bool) -> Result<bool, String> {
        let flags = if wait { MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0) } else { MF_EVENT_FLAG_NO_WAIT };
        let ev = match unsafe { self.events.GetEvent(flags) } {
            Ok(ev) => ev,
            Err(err) if err.code() == MF_E_NO_EVENTS_AVAILABLE => return Ok(false),
            Err(err) => return Err(format!("the encoder's events: {err}")),
        };
        unsafe { ev.GetStatus() }.and_then(|status| status.ok()).map_err(e("the encoder failed"))?;
        let kind = MF_EVENT_TYPE(unsafe { ev.GetType() }.map_err(e("the encoder's events"))? as i32);
        if kind == METransformNeedInput {
            self.wanted += 1;
        } else if kind == METransformHaveOutput {
            loop {
                match output(&self.t, self.out_stream) {
                    Ok(Some(s)) => {
                        self.ready.push_back(bytes_of(&s)?);
                        break;
                    }
                    Ok(None) => break,
                    Err(err) if err.code() == MF_E_TRANSFORM_STREAM_CHANGE => unsafe {
                        // The encoder changed its output: take what it offers now, then read again.
                        let t = self.t.GetOutputAvailableType(self.out_stream, 0).map_err(e("the encoder's new output"))?;
                        self.t.SetOutputType(self.out_stream, &t, 0).map_err(e("the encoder's new output"))?;
                    },
                    Err(err) => return Err(format!("the encoder's packet: {err}")),
                }
            }
        } else if kind == METransformDrainComplete {
            self.drained = true;
        }
        Ok(true)
    }
}

impl Backend for Encoder {
    fn send(&mut self, yuv: &[u8], key: bool) -> Result<(), String> {
        let (w, h) = (self.width, self.height);
        // I420 to NV12: the same Y plane, then U and V samples interleaved.
        self.nv12[..w * h].copy_from_slice(&yuv[..w * h]);
        let (u, v) = yuv[w * h..].split_at(w * h / 4);
        for (i, (cu, cv)) in u.iter().zip(v).enumerate() {
            self.nv12[w * h + 2 * i] = *cu;
            self.nv12[w * h + 2 * i + 1] = *cv;
        }
        let s = sample(&self.nv12, self.sent)?;
        if key {
            if let Some(api) = &self.codec_api {
                unsafe { api.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &VARIANT::from(1u32)) }.map_err(e("asking for a key frame"))?;
            }
        }
        while self.wanted == 0 {
            self.pump(true)?;
        }
        unsafe { self.t.ProcessInput(self.in_stream, &s, 0) }.map_err(e("the encoder refused a picture"))?;
        self.wanted -= 1;
        self.sent += 1;
        Ok(())
    }

    fn ready(&mut self) -> Result<Vec<Vec<u8>>, String> {
        while self.pump(false)? {}
        Ok(self.ready.drain(..).collect())
    }

    fn finish(&mut self) -> Result<Vec<Vec<u8>>, String> {
        unsafe {
            self.t.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0).map_err(e("ending the stream"))?;
            self.t.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0).map_err(e("ending the stream"))?;
        }
        while !self.drained {
            self.pump(true)?;
        }
        Ok(self.ready.drain(..).collect())
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe {
            let _ = self.t.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            let _ = self.activate.ShutdownObject();
        }
    }
}

/// Decodes packets of `codec` (each one picture, w x h) with a decoder Windows has: each
/// picture's Y plane (w x h bytes). For checking an encoder, not for recordings.
pub(crate) fn decode(codec: GUID, packets: &[Vec<u8>], w: u32, h: u32) -> Result<Vec<Vec<u8>>, String> {
    start()?;
    let mut last = format!("Windows has no decoder for {codec:?}");
    for d in decoders(codec) {
        match decode_with(&d, codec, packets, w, h) {
            Ok(v) => return Ok(v),
            Err(err) => last = format!("{}: {err}", d.name),
        }
    }
    Err(last)
}

fn decode_with(d: &Found, codec: GUID, packets: &[Vec<u8>], w: u32, h: u32) -> Result<Vec<Vec<u8>>, String> {
    unsafe {
        let t: IMFTransform = d.activate.ActivateObject().map_err(e("starting the decoder"))?;
        if let Ok(a) = t.GetAttributes() {
            let _ = a.SetUINT32(&MF_LOW_LATENCY, 1);
        }
        t.SetInputType(0, &video_type(&codec, w, h)?, 0).map_err(e("the decoder refused its input"))?;
        let choose_output = |t: &IMFTransform| -> Result<(), String> {
            for i in 0.. {
                let Ok(ot) = t.GetOutputAvailableType(0, i) else { break };
                if ot.GetGUID(&MF_MT_SUBTYPE).ok() == Some(MFVideoFormat_NV12) {
                    return t.SetOutputType(0, &ot, 0).map_err(e("the decoder refused NV12"));
                }
            }
            Err("the decoder gives no NV12 pictures".into())
        };
        choose_output(&t)?;
        let _ = t.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0);
        let _ = t.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0);
        let mut pictures = vec![];
        let take = |t: &IMFTransform, pictures: &mut Vec<Vec<u8>>| -> Result<(), String> {
            loop {
                match output(t, 0) {
                    Ok(Some(s)) => pictures.push(luma(t, &s, w, h)?),
                    Ok(None) => return Ok(()),
                    Err(err) if err.code() == MF_E_TRANSFORM_STREAM_CHANGE => choose_output(t)?,
                    Err(err) => return Err(format!("decoding: {err}")),
                }
            }
        };
        for (i, p) in packets.iter().enumerate() {
            t.ProcessInput(0, &sample(p, i as i64)?, 0).map_err(e("the decoder refused a packet"))?;
            take(&t, &mut pictures)?;
        }
        let _ = t.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
        t.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0).map_err(e("draining the decoder"))?;
        take(&t, &mut pictures)?;
        let _ = d.activate.ShutdownObject();
        Ok(pictures)
    }
}

/// The Y plane (w x h) of a decoded NV12 sample, whatever its rows' pitch.
fn luma(t: &IMFTransform, s: &IMFSample, w: u32, h: u32) -> Result<Vec<u8>, String> {
    let (w, h) = (w as usize, h as usize);
    unsafe {
        let buf = s.GetBufferByIndex(0).map_err(e("a picture"))?;
        let mut out = vec![0u8; w * h];
        if let Ok(b2) = buf.cast::<IMF2DBuffer>() {
            let (mut p, mut pitch) = (std::ptr::null_mut(), 0i32);
            b2.Lock2D(&mut p, &mut pitch).map_err(e("a picture"))?;
            for y in 0..h {
                let row = p.offset(y as isize * pitch as isize);
                std::ptr::copy_nonoverlapping(row, out.as_mut_ptr().add(y * w), w);
            }
            let _ = b2.Unlock2D();
        } else {
            let ot = t.GetOutputCurrentType(0).map_err(e("a picture"))?;
            let stride = ot.GetUINT32(&MF_MT_DEFAULT_STRIDE).map(|v| v as i32 as isize).unwrap_or(w as isize);
            let bytes = bytes_of(s)?;
            for y in 0..h {
                let at = y * stride.unsigned_abs();
                out[y * w..y * w + w].copy_from_slice(bytes.get(at..at + w).ok_or("a picture smaller than its size")?);
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hw::{ssim, test_clip};

    fn encode(b: &mut dyn Backend, clip: &[Vec<u8>]) -> Result<Vec<Vec<u8>>, String> {
        let mut out = vec![];
        for (i, p) in clip.iter().enumerate() {
            b.send(p, i == 0)?;
            out.extend(b.ready()?);
        }
        out.extend(b.finish()?);
        Ok(out)
    }

    fn mean_ssim(clip: &[Vec<u8>], pictures: &[Vec<u8>], w: usize, h: usize) -> f64 {
        clip.iter().zip(pictures).map(|(a, b)| ssim(&a[..w * h], b, w, h)).sum::<f64>() / clip.len() as f64
    }

    /// Windows' AV1 decoder (the check's) reads SVT-AV1's packets back to the pictures.
    #[test]
    fn decodes_svt_av1() {
        for (w, h) in [(256u32, 144u32), (128, 128)] {
            let s = crate::Settings { width: w, height: h, crf: 40, max_kbps: 128 };
            let clip = test_clip(w as usize, h as usize);
            let packets = encode(&mut crate::Svt::new(&s).unwrap(), &clip).unwrap();
            match decode(MFVideoFormat_AV1, &packets, w, h) {
                Ok(pictures) => {
                    assert_eq!(pictures.len(), clip.len());
                    let q = mean_ssim(&clip, &pictures, w as usize, h as usize);
                    println!("{w}x{h}: SSIM {q:.4}");
                    assert!(q > 0.9, "{q}");
                }
                Err(err) if decoders(MFVideoFormat_AV1).is_empty() => println!("skipped: no AV1 decoder ({err})"),
                Err(err) => panic!("{err}"),
            }
        }
    }

    /// The hardware encoder path end to end, on the encoders this computer has. There's no AV1
    /// one here, so it runs on the same cards' H.264 encoders (same Media Foundation interface,
    /// another output type): pictures in, one packet each in order, decoded back to the clip. An
    /// encoder may refuse a size (some can't make pictures this small; hw.rs's check then keeps
    /// SVT-AV1), but each that takes it must round-trip, and at least one must.
    #[test]
    fn hardware_encoders_round_trip() {
        println!("AV1 hardware encoders: {:?}", encoders(MFVideoFormat_AV1).iter().map(|f| (&f.name, &f.vendor)).collect::<Vec<_>>());
        let found = encoders(MFVideoFormat_H264);
        if found.is_empty() {
            println!("skipped: no hardware H.264 encoder");
            return;
        }
        let mut worked = 0;
        for f in &found {
            for (w, h) in [(256u32, 144u32), (128, 128)] {
                let s = crate::Settings { width: w, height: h, crf: 30, max_kbps: 400 };
                let clip = test_clip(w as usize, h as usize);
                let mut e = match Encoder::new(f, MFVideoFormat_H264, &s) {
                    Ok(e) => e,
                    Err(err) => {
                        println!("{} ({}) {w}x{h}: didn't start: {err}", f.name, f.vendor);
                        continue;
                    }
                };
                let packets = match encode(&mut e, &clip) {
                    Ok(p) => p,
                    Err(err) => {
                        println!("{} ({}) {w}x{h}: refused: {err}", f.name, f.vendor);
                        continue;
                    }
                };
                assert_eq!(packets.len(), clip.len(), "{}: one packet per picture", f.name);
                let pictures = decode(MFVideoFormat_H264, &packets, w, h).unwrap();
                assert_eq!(pictures.len(), clip.len(), "{}", f.name);
                let q = mean_ssim(&clip, &pictures, w as usize, h as usize);
                println!("{} ({}) {w}x{h}: {} bytes, SSIM {q:.4}", f.name, f.vendor, packets.iter().map(|p| p.len()).sum::<usize>());
                assert!(q > 0.8, "{}: {q}", f.name);
                worked += 1;
            }
        }
        assert!(worked > 0, "no hardware encoder here round-tripped");
    }
}
