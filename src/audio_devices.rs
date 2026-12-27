//! The speakers and microphones: every audio device Panoram opens comes from here, never from
//! `cpal::default_host()` elsewhere (`tests::every_device_is_here` fails otherwise).
//!
//! Under `cargo test` there are none: each call returns no device, as on a computer without
//! speakers or a microphone, so no test plays a sound or listens (Dec 23, 2026: a test run played
//! sounds on the owner's speakers with Panoram closed). Tests of audio work on samples in memory.

#[cfg(not(test))]
use cpal::traits::HostTrait;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The default speakers. On Windows, the device itself, found by its id: opening "the default"
/// goes through Windows' asynchronous activation, which failed now and then right after the
/// speakers changed ("Cannot change thread mode after it is set"), and a stream on it ends at a
/// switch anyway. [`hold`] moves each stream to the new speakers instead.
pub fn output() -> Option<cpal::Device> {
    #[cfg(test)]
    return None;
    #[cfg(not(test))]
    {
        let host = cpal::default_host();
        let default = host.default_output_device()?;
        #[cfg(windows)]
        {
            if let Some(d) = same_device(&default, host.output_devices().ok()) {
                return Some(d);
            }
        }
        Some(default)
    }
}

/// The default microphone, found as [`output`] finds the speakers.
pub fn input() -> Option<cpal::Device> {
    #[cfg(test)]
    return None;
    #[cfg(not(test))]
    {
        let host = cpal::default_host();
        let default = host.default_input_device()?;
        #[cfg(windows)]
        {
            if let Some(d) = same_device(&default, host.input_devices().ok()) {
                return Some(d);
            }
        }
        Some(default)
    }
}

/// The device among `all` that the default is now.
#[cfg(all(windows, not(test)))]
fn same_device(default: &cpal::Device, all: Option<impl Iterator<Item = cpal::Device>>) -> Option<cpal::Device> {
    use cpal::traits::DeviceTrait;
    let id = default.id().ok()?;
    all?.find(|d| d.id().ok().as_ref() == Some(&id))
}

/// Which default device a stream is on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum On {
    Speakers,
    /// Both: the microphone with what the speakers play (ears.rs).
    Both,
}

static SPEAKERS: AtomicU64 = AtomicU64::new(0);
static MICROPHONE: AtomicU64 = AtomicU64::new(0);

/// A number that goes up each time the default speakers or microphone change (someone picks
/// other ones, or plugs in or connects headphones): a stream opened at one number is on the old
/// device once it differs. The first call starts the watch.
pub fn changes(on: On) -> u64 {
    watch();
    let (s, m) = (SPEAKERS.load(Ordering::SeqCst), MICROPHONE.load(Ordering::SeqCst));
    match on {
        On::Speakers => s,
        On::Both => s + m,
    }
}

/// Notified when the default speakers or microphone change, a held stream loses its device, or
/// one is let go: what [`hold`] keeps waits on it.
static DEVICES: crate::waits::Signal = crate::waits::Signal::new();

/// Watches which speakers and microphone are the default, on its own thread, once. The system's
/// notice that its audio devices changed wakes it (Windows: an IMMNotificationClient; macOS: Core
/// Audio's property listeners), and it compares the defaults then. Linux needs no watch: cpal
/// opens ALSA's "default" device there, which the sound server (PipeWire or PulseAudio) moves to
/// the new speakers or microphone by itself.
fn watch() {
    #[cfg(all(not(test), any(windows, target_os = "macos")))]
    {
        static STARTED: std::sync::Once = std::sync::Once::new();
        STARTED.call_once(|| {
            let _ = std::thread::Builder::new().name("audio devices".into()).spawn(|| {
                use cpal::traits::DeviceTrait;
                let Some((_kept, notices)) = notice::start() else {
                    crate::logs::append("audio", "the system's notice of a device change couldn't be had: streams stay on the device they opened on");
                    return;
                };
                let id = |d: Option<cpal::Device>| d.and_then(|d| d.id().ok());
                let name = |d: Option<cpal::Device>| d.and_then(|d| d.description().ok()).map_or_else(|| "none".to_string(), |d| d.name().to_string());
                let host = cpal::default_host();
                let mut last = (id(host.default_output_device()), id(host.default_input_device()));
                for () in notices.iter() {
                    // One look for a burst of notices (a headset brings several).
                    while notices.try_recv().is_ok() {}
                    let now = (id(host.default_output_device()), id(host.default_input_device()));
                    if now.0 != last.0 {
                        SPEAKERS.fetch_add(1, Ordering::SeqCst);
                        crate::logs::append("audio", &format!("speakers now: {}", name(host.default_output_device())));
                    }
                    if now.1 != last.1 {
                        MICROPHONE.fetch_add(1, Ordering::SeqCst);
                        crate::logs::append("audio", &format!("microphone now: {}", name(host.default_input_device())));
                    }
                    if now != last {
                        DEVICES.notify();
                    }
                    last = now;
                }
            });
        });
    }
}

/// Windows' notice that an audio device was added, removed, turned off or made the default.
#[cfg(all(windows, not(test)))]
mod notice {
    use crossbeam_channel::{Receiver, Sender};
    use windows::core::{implement, Result, PCWSTR};
    use windows::Win32::Foundation::PROPERTYKEY;
    use windows::Win32::Media::Audio::{EDataFlow, ERole, IMMDeviceEnumerator, IMMNotificationClient, IMMNotificationClient_Impl, MMDeviceEnumerator, DEVICE_STATE};
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED};

    #[implement(IMMNotificationClient)]
    struct Client(Sender<()>);

    impl IMMNotificationClient_Impl for Client_Impl {
        fn OnDeviceStateChanged(&self, _id: &PCWSTR, _state: DEVICE_STATE) -> Result<()> {
            let _ = self.0.send(());
            Ok(())
        }
        fn OnDeviceAdded(&self, _id: &PCWSTR) -> Result<()> {
            let _ = self.0.send(());
            Ok(())
        }
        fn OnDeviceRemoved(&self, _id: &PCWSTR) -> Result<()> {
            let _ = self.0.send(());
            Ok(())
        }
        fn OnDefaultDeviceChanged(&self, _flow: EDataFlow, _role: ERole, _id: &PCWSTR) -> Result<()> {
            let _ = self.0.send(());
            Ok(())
        }
        /// A device's volume or name: not a change of device.
        fn OnPropertyValueChanged(&self, _id: &PCWSTR, _key: &PROPERTYKEY) -> Result<()> {
            Ok(())
        }
    }

    /// Keeps the notices coming while held.
    pub struct Kept(IMMDeviceEnumerator, IMMNotificationClient);

    impl Drop for Kept {
        fn drop(&mut self) {
            unsafe {
                let _ = self.0.UnregisterEndpointNotificationCallback(&self.1);
            }
        }
    }

    pub fn start() -> Option<(Kept, Receiver<()>)> {
        let (tx, rx) = crossbeam_channel::unbounded();
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
            let client: IMMNotificationClient = Client(tx).into();
            devices.RegisterEndpointNotificationCallback(&client).ok()?;
            Some((Kept(devices, client), rx))
        }
    }
}

/// Core Audio's notice that the default speakers or microphone, or the list of devices, changed.
#[cfg(all(target_os = "macos", not(test)))]
mod notice {
    use crossbeam_channel::{Receiver, Sender};
    use std::ffi::c_void;
    use std::sync::OnceLock;

    #[repr(C)]
    struct Address {
        selector: u32,
        scope: u32,
        element: u32,
    }

    type Listener = unsafe extern "C" fn(object: u32, count: u32, addresses: *const Address, data: *mut c_void) -> i32;

    #[link(name = "CoreAudio", kind = "framework")]
    extern "C" {
        fn AudioObjectAddPropertyListener(object: u32, address: *const Address, listener: Listener, data: *mut c_void) -> i32;
    }

    static TX: OnceLock<Sender<()>> = OnceLock::new();

    unsafe extern "C" fn changed(_object: u32, _count: u32, _addresses: *const Address, _data: *mut c_void) -> i32 {
        if let Some(tx) = TX.get() {
            let _ = tx.send(());
        }
        0
    }

    const fn code(s: &[u8; 4]) -> u32 {
        u32::from_be_bytes(*s)
    }

    /// The listeners stay for as long as Panoram runs.
    pub struct Kept;

    pub fn start() -> Option<(Kept, Receiver<()>)> {
        let (tx, rx) = crossbeam_channel::unbounded();
        TX.set(tx).ok()?;
        // The default output and input devices, and the device list, on the system object (1),
        // in the global scope, main element.
        let mut any = false;
        for selector in [b"dOut", b"dIn ", b"dev#"] {
            let address = Address { selector: code(selector), scope: code(b"glob"), element: 0 };
            any |= unsafe { AudioObjectAddPropertyListener(1, &address, changed, std::ptr::null_mut()) } == 0;
        }
        any.then_some((Kept, rx))
    }
}

/// Set by a stream's error callback when its sound stopped ([`lost_on`]).
pub type Lost = Arc<AtomicBool>;

/// The error callback for a stream kept by [`hold`]: marks it lost when its sound stopped (its
/// device went), not for a glitch it plays on through.
pub fn lost_on(lost: &Lost, name: &'static str) -> impl FnMut(cpal::Error) + Send + 'static {
    let lost = lost.clone();
    move |e: cpal::Error| {
        if ended(&e) && !lost.swap(true, Ordering::SeqCst) {
            crate::logs::append("audio", &format!("{name}: its device stopped ({e})"));
            DEVICES.notify();
        }
    }
}

/// Whether a stream's error means its sound stopped, rather than a glitch it plays on through.
pub fn ended(e: &cpal::Error) -> bool {
    !matches!(e.kind(), cpal::ErrorKind::Xrun | cpal::ErrorKind::RealtimeDenied | cpal::ErrorKind::DeviceChanged)
}

/// A stream kept open on the default device by [`hold`]. Dropping it closes it.
pub struct Held {
    stop: Arc<AtomicBool>,
}

impl Drop for Held {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        DEVICES.notify();
    }
}

/// How long a held stream waits after losing its device, for the system to settle on what's
/// next, and between tries when the new device won't open.
const SETTLE: Duration = Duration::from_millis(100);
const RETRY: Duration = Duration::from_secs(2);

/// Every stream Panoram keeps open goes through here. `open` makes the streams (on the default
/// device, from [`output`] or [`input`], with [`lost_on`] as their error callback), and they're
/// kept on a thread of their own: they can't move between threads on every system. Each time the
/// default `on` changes, or a stream reports its device gone, they're closed and `open` runs
/// again, on the device in use now. Returns once the first opening worked, or with why it didn't;
/// a later one that fails is tried again until one works.
pub fn hold<T: 'static>(name: &'static str, on: On, open: impl FnMut(&Lost) -> Result<T, String> + Send + 'static) -> Result<Held, String> {
    let stop = Arc::new(AtomicBool::new(false));
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let s = stop.clone();
    std::thread::Builder::new()
        .name(format!("{name} audio"))
        .spawn(move || {
            audio_thread();
            keep(name, on, open, &s, tx)
        })
        .map_err(|e| format!("couldn't start ({e})"))?;
    rx.recv().unwrap_or_else(|_| Err("it stopped while opening".into()))?;
    Ok(Held { stop })
}

fn keep<T>(name: &str, on: On, mut open: impl FnMut(&Lost) -> Result<T, String>, stop: &AtomicBool, first: std::sync::mpsc::SyncSender<Result<(), String>>) {
    let mut first = Some(first);
    let mut failed_at = None;
    let mut retried = false;
    // Until the device changes, the stream loses it, it's let go, or `until` (DEVICES).
    let wait_while = |until: Option<Instant>, at: u64, lost: &AtomicBool| {
        let moved = || stop.load(Ordering::SeqCst) || lost.load(Ordering::SeqCst) || changes(on) != at;
        match until {
            Some(u) => {
                DEVICES.wait_timeout_until(u.saturating_duration_since(Instant::now()), moved);
            }
            None => DEVICES.wait_until(moved),
        }
    };
    while !stop.load(Ordering::SeqCst) {
        let at = changes(on);
        let lost: Lost = Arc::default();
        match open(&lost) {
            Ok(kept) => {
                match first.take() {
                    Some(f) => {
                        let _ = f.send(Ok(()));
                    }
                    None => crate::logs::append("audio", &format!("{name}: on the device in use now")),
                }
                failed_at = None;
                wait_while(None, at, &lost);
                drop(kept);
                if lost.load(Ordering::SeqCst) {
                    // A moment for the system to settle on what's next.
                    std::thread::sleep(SETTLE);
                }
            }
            Err(e) => {
                if let Some(f) = first.take() {
                    // Windows' audio refusing over the thread's COM mode was passing, every time
                    // it was seen (Dec 22 to 24, 2026): tried once more before it's an error.
                    if changed_mode(&e) && !retried {
                        retried = true;
                        first = Some(f);
                        crate::logs::append("audio", &format!("{name}: {e}; trying again"));
                        wait_while(Some(Instant::now() + RETRY), at, &lost);
                        continue;
                    }
                    let _ = f.send(Err(e));
                    return;
                }
                if failed_at != Some(at) {
                    crate::logs::append("audio", &format!("{name}: the device in use now won't open ({e}); trying again"));
                    failed_at = Some(at);
                }
                wait_while(Some(Instant::now() + RETRY), at, &lost);
            }
        }
    }
}

/// Readies a thread that opens audio devices: on Windows it joins COM's multithreaded apartment
/// first, the one Panoram's device notices use (`notice::start`), so the audio library's own
/// setup finds the mode already set (which it accepts) instead of setting another. "Cannot change
/// thread mode after it is set" stopped the microphone, the name listener and a ring (Dec 22
/// to 24, 2026).
pub fn audio_thread() {
    #[cfg(windows)]
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
    }
}

/// Windows' RPC_E_CHANGED_MODE, as the audio library words its errors.
pub(crate) fn changed_mode(e: &str) -> bool {
    e.contains("-2147417850") || e.contains("Cannot change thread mode")
}

/// Every input device (on Linux, the speakers' monitor is one: playback.rs).
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
pub fn inputs() -> Vec<cpal::Device> {
    #[cfg(test)]
    return Vec::new();
    #[cfg(not(test))]
    cpal::default_host().input_devices().map(|d| d.collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    /// Windows' "Cannot change thread mode" is told from other errors as the audio library words it.
    #[test]
    fn knows_the_com_mode_error() {
        assert!(super::changed_mode("Failed to get audio client: Cannot change thread mode after it is set. (os error -2147417850)"));
        assert!(!super::changed_mode("no microphone found"));
    }

    /// Under tests there's no device to open.
    #[test]
    fn no_device_under_tests() {
        assert!(super::output().is_none() && super::input().is_none() && super::inputs().is_empty());
    }

    /// A held stream opens again when its device changes or is lost, and closes when dropped;
    /// a first opening that fails says why.
    #[test]
    fn held_streams_follow_the_device() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        let opened = Arc::new(AtomicUsize::new(0));
        let closed = Arc::new(AtomicUsize::new(0));
        struct Stream(Arc<AtomicUsize>);
        impl Drop for Stream {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        let last_lost: Arc<std::sync::Mutex<Option<super::Lost>>> = Arc::default();
        let held = {
            let (o, c, l) = (opened.clone(), closed.clone(), last_lost.clone());
            super::hold("test", super::On::Speakers, move |lost| {
                o.fetch_add(1, Ordering::SeqCst);
                *l.lock().unwrap() = Some(lost.clone());
                Ok(Stream(c.clone()))
            })
            .unwrap()
        };
        let until = |n: usize, what: &Arc<AtomicUsize>| {
            let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while what.load(Ordering::SeqCst) < n && std::time::Instant::now() < end {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            what.load(Ordering::SeqCst)
        };
        assert_eq!(opened.load(Ordering::SeqCst), 1);
        // Other speakers: closed, and opened on them.
        super::SPEAKERS.fetch_add(1, Ordering::SeqCst);
        super::DEVICES.notify();
        assert_eq!(until(2, &opened), 2);
        assert_eq!(closed.load(Ordering::SeqCst), 1);
        // Its device gone: the same.
        last_lost.lock().unwrap().as_ref().unwrap().store(true, Ordering::SeqCst);
        super::DEVICES.notify();
        assert_eq!(until(3, &opened), 3);
        // Dropped: closed, and not opened again.
        drop(held);
        assert_eq!(until(3, &closed), 3);
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert_eq!(opened.load(Ordering::SeqCst), 3);
        let r = super::hold("test", super::On::Both, |_| Err::<(), _>("no microphone".to_string()));
        assert_eq!(r.err().as_deref(), Some("no microphone"));
    }

    /// Every file that opens a stream keeps it through `hold`, or (the timer's ring) checks
    /// `changes` itself, so a stream follows the speakers and microphone in use. A chime, a
    /// second or two, plays out where it started.
    #[test]
    fn every_stream_follows_the_device() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut bad = vec![];
        let mut stack = vec![src.clone()];
        while let Some(dir) = stack.pop() {
            for e in std::fs::read_dir(&dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                    continue;
                }
                if p.extension().is_none_or(|x| x != "rs") {
                    continue;
                }
                let text = std::fs::read_to_string(&p).unwrap();
                // Split so this line isn't counted itself (here, or by safe_listening's own check).
                let (out, inp) = (concat!(".build_output", "_stream("), concat!(".build_input", "_stream("));
                let opens = text.matches(out).count() + text.matches(inp).count();
                if opens > 0 && !text.contains("audio_devices::hold(") && !text.contains("audio_devices::changes(") {
                    bad.push(p.strip_prefix(&src).unwrap().to_string_lossy().to_string());
                }
            }
        }
        assert!(bad.is_empty(), "keep streams through audio_devices::hold so they follow the device in use:\n{}", bad.join("\n"));
    }

    /// No code opens an audio device except through this file.
    #[test]
    fn every_device_is_here() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut bad = vec![];
        let mut stack = vec![src.clone()];
        while let Some(dir) = stack.pop() {
            for e in std::fs::read_dir(&dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                    continue;
                }
                if p.extension().is_none_or(|x| x != "rs") {
                    continue;
                }
                let rel = p.strip_prefix(&src).unwrap().to_string_lossy().replace('\\', "/");
                if rel == "audio_devices.rs" {
                    continue;
                }
                let text = std::fs::read_to_string(&p).unwrap();
                for (i, line) in text.lines().enumerate() {
                    for pat in ["default_host(", "host_from_id(", "available_hosts(", "default_output_device(", "default_input_device(", "output_devices(", ".input_devices("] {
                        if line.contains(pat) {
                            bad.push(format!("{rel}:{}: {}", i + 1, line.trim()));
                        }
                    }
                }
            }
        }
        assert!(bad.is_empty(), "open audio devices through audio_devices.rs, so tests open none:\n{}", bad.join("\n"));
    }
}
