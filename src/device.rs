//! Device details for a sent log (plan part C): the system, processor, memory, graphics cards,
//! screens, microphone and Panoram's own setup. Collected only when a log is sent, through the
//! system's own calls (the registry and kernel32 on Windows, sysctl on macOS, /proc on Linux) and
//! the libraries Panoram already uses for the card (wgpu), screens (xcap) and sound (cpal).
//!
//! Every part is optional and has a time limit: one that fails or hangs is left out. Never
//! collected: the computer's name, the user's name, serial numbers, IP or MAC addresses, hardware
//! IDs or API keys. Names the system gives devices ("Jordan's AirPods") have the owner's name
//! taken out, and the user and computer names are taken out of anything that still has them.

use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::sync::mpsc::Receiver;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long collecting may take, all parts together (they run side by side).
const LIMIT: Duration = Duration::from_secs(3);
const MB: u64 = 1024 * 1024;

/// Facts other parts of Panoram note as they start (the speech engine and where it runs, whether
/// this computer's own sound can be heard). Kept here, read only when a log is sent.
static NOTES: Mutex<BTreeMap<&'static str, Value>> = Mutex::new(BTreeMap::new());

/// Remembers a fact for the next sent log, under `panoram` in the JSON.
pub fn note(key: &'static str, value: impl Into<Value>) {
    if let Ok(mut n) = NOTES.lock() {
        n.insert(key, value.into());
    }
}

/// The last collection, reused for a minute: sending a log asks for the block, then the JSON.
static LAST: Mutex<Option<(Instant, Value)>> = Mutex::new(None);

/// The block put at the top of a sent log.
pub fn report() -> String {
    render(&json())
}

/// The same details as JSON, for the log row's `device` column.
pub fn json() -> Value {
    if let Ok(g) = LAST.lock() {
        if let Some((t, v)) = &*g {
            if t.elapsed() < Duration::from_secs(60) {
                return v.clone();
            }
        }
    }
    let v = collect();
    if let Ok(mut g) = LAST.lock() {
        *g = Some((Instant::now(), v.clone()));
    }
    v
}

/// The computer's memory in MB, for checking it can run the free model (free_model.rs).
pub fn memory_total_mb() -> Option<u64> {
    sys::memory()?["total_mb"].as_u64()
}

/// Free space where `path` is (or would be), in bytes.
/// The computer's language setting ("en-US", "es-MX"), if it can be read.
pub fn locale() -> Option<String> {
    sys::locale()
}

pub fn disk_free(path: &std::path::Path) -> Option<u64> {
    path.ancestors().find(|d| d.exists()).and_then(sys::disk_free)
}

/// The graphics cards: whether one is a card of its own (not built into the processor), and
/// whether any can be used through Vulkan.
pub fn cards() -> (bool, bool) {
    let list = gpus().unwrap_or_default();
    let cards = list.as_array().cloned().unwrap_or_default();
    let own = cards.iter().any(|c| c["type"] == "discrete");
    let vulkan = cards.iter().any(|c| c["apis"].as_array().is_some_and(|a| a.iter().any(|x| x == "Vulkan")));
    (own, vulkan)
}

fn collect() -> Value {
    let deadline = Instant::now() + LIMIT;
    let parts: [(&str, fn() -> Option<Value>); 7] = [
        ("os", sys::os),
        ("cpu", sys::cpu),
        ("memory", sys::memory),
        ("gpus", gpus),
        ("screens", screens),
        ("microphone", microphone),
        ("panoram", panoram),
    ];
    let waiting: Vec<_> = parts.into_iter().map(|(k, f)| (k, spawn(f))).collect();
    let mut out = Map::new();
    for (key, rx) in waiting {
        let got = rx.and_then(|rx| rx.recv_timeout(deadline.saturating_duration_since(Instant::now())).ok());
        if let Some(v) = got {
            out.insert(key.to_string(), v);
        }
    }
    // The version is known without asking anything.
    if !out.contains_key("panoram") {
        out.insert("panoram".into(), json!({ "version": env!("CARGO_PKG_VERSION") }));
    }
    let private = Private::new();
    private.scrub(Value::Object(out))
}

/// Runs one part on its own thread. A part that panics or hangs just never answers.
fn spawn(f: fn() -> Option<Value>) -> Option<Receiver<Value>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("device".into())
        .spawn(move || {
            if let Some(v) = f() {
                let _ = tx.send(v);
            }
        })
        .ok()?;
    Some(rx)
}

/// Every graphics card wgpu can see (each listed once, with the ways it can be used).
fn gpus() -> Option<Value> {
    // Never at the same moment as the speech engine lists or opens a card (see neural::speech::CARDS).
    let _cards = crate::neural::speech::CARDS.lock().unwrap_or_else(|e| e.into_inner());
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapters = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::all()));
    let mut cards: Vec<Map<String, Value>> = Vec::new();
    for a in adapters {
        let i = a.get_info();
        let api = Value::from(format!("{:?}", i.backend));
        let driver = [i.driver.trim(), i.driver_info.trim()].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" ");
        if let Some(c) = cards.iter_mut().find(|c| c["name"] == i.name.as_str()) {
            if let Some(apis) = c.get_mut("apis").and_then(Value::as_array_mut) {
                apis.push(api);
            }
            if c["driver"] == "" {
                c.insert("driver".into(), driver.into());
            }
            continue;
        }
        let kind = match i.device_type {
            wgpu::DeviceType::DiscreteGpu => "discrete",
            wgpu::DeviceType::IntegratedGpu => "integrated",
            wgpu::DeviceType::VirtualGpu => "virtual",
            wgpu::DeviceType::Cpu => "software",
            wgpu::DeviceType::Other => "other",
        };
        let mut c = Map::new();
        c.insert("name".into(), i.name.clone().into());
        c.insert("type".into(), kind.into());
        c.insert("driver".into(), driver.into());
        c.insert("apis".into(), json!([api]));
        cards.push(c);
    }
    Some(Value::Array(cards.into_iter().map(Value::Object).collect()))
}

fn screens() -> Option<Value> {
    let all = xcap::Monitor::all().ok()?;
    let list = all
        .iter()
        .map(|m| {
            json!({
                "width": m.width().ok(),
                "height": m.height().ok(),
                "scale": m.scale_factor().ok().map(|s| (s as f64 * 100.0).round() / 100.0),
                "main": m.is_primary().ok(),
            })
        })
        .collect();
    Some(Value::Array(list))
}

/// The default microphone's name and rate.
fn microphone() -> Option<Value> {
    use cpal::traits::{DeviceTrait, HostTrait};
    let d = cpal::default_host().default_input_device()?;
    let name = d.description().ok().map(|x| x.name().to_string());
    let rate = d.default_input_config().ok().map(|c| c.config().sample_rate);
    Some(json!({ "name": name, "sample_rate": rate }))
}

/// Panoram's own setup: version, the AI service and models (never the key or a local server's
/// address), free space where it keeps its files, language and region, and the notes.
fn panoram() -> Option<Value> {
    let cfg = crate::config::Config::load();
    let s = cfg.run_settings();
    let dir = crate::config::app_dir();
    let mut p = json!({
        "version": env!("CARGO_PKG_VERSION"),
        "ai_service": format!("{:?}", s.provider),
        "connected": cfg.connected(),
        "action_model": s.agent_model,
        "fast_model": s.fast_model,
        "router_model": s.router_model,
        "disk_free_mb": dir.ancestors().find(|d| d.exists()).and_then(sys::disk_free).map(|b| b / MB),
        "locale": sys::locale(),
    });
    if let (Some(p), Ok(n)) = (p.as_object_mut(), NOTES.lock()) {
        for (k, v) in n.iter() {
            p.insert(k.to_string(), v.clone());
        }
    }
    Some(p)
}

/// Words that would say whose computer this is: the user's and the computer's names.
struct Private {
    words: Option<regex::Regex>,
    /// A possessive before a device's name: "Jordan's AirPods", "Jordan’s MacBook".
    owner: regex::Regex,
}

impl Private {
    fn new() -> Private {
        let mut words: Vec<String> = ["COMPUTERNAME", "USERNAME", "USER", "LOGNAME", "HOSTNAME", "USERDOMAIN"]
            .iter()
            .filter_map(|k| std::env::var(k).ok())
            .collect();
        if let Some(home) = crate::user_dirs::home_dir().and_then(|h| h.file_name().map(|n| n.to_string_lossy().into_owned())) {
            words.push(home);
        }
        if let Some(h) = sys::host_name() {
            words.push(h);
        }
        Private::with(words)
    }

    fn with(words: Vec<String>) -> Private {
        let mut words: Vec<String> = words
            .into_iter()
            .map(|w| w.trim().to_string())
            .filter(|w| w.chars().count() >= 3)
            .map(|w| regex::escape(&w))
            .collect();
        // Longest first, so a name isn't left half replaced.
        words.sort_by_key(|w| std::cmp::Reverse(w.len()));
        words.dedup();
        let words = (!words.is_empty()).then(|| regex::Regex::new(&format!("(?i){}", words.join("|")))).and_then(Result::ok);
        let owner = regex::Regex::new(r"[\p{L}\p{N}._-]+['’]s\s+").expect("fixed pattern");
        Private { words, owner }
    }

    fn text(&self, s: &str) -> String {
        let s = self.owner.replace_all(s, "");
        let s = match &self.words {
            Some(w) => w.replace_all(&s, "[name]").into_owned(),
            None => s.into_owned(),
        };
        s.trim().to_string()
    }

    fn scrub(&self, v: Value) -> Value {
        match v {
            Value::String(s) => Value::String(self.text(&s)),
            Value::Array(a) => Value::Array(a.into_iter().map(|v| self.scrub(v)).collect()),
            Value::Object(o) => Value::Object(o.into_iter().map(|(k, v)| (k, self.scrub(v))).collect()),
            v => v,
        }
    }
}

/// The JSON as lines for the top of the log. Parts that weren't found are left out.
fn render(v: &Value) -> String {
    let s = |v: &Value| v.as_str().filter(|s| !s.is_empty()).map(str::to_string);
    let gb = |mb: &Value| mb.as_u64().map(|m| format!("{:.1} GB", m as f64 / 1024.0));
    let mut lines = vec!["Device details".to_string()];
    let mut add = |label: &str, text: Option<String>| {
        if let Some(t) = text.filter(|t| !t.is_empty()) {
            lines.push(format!("{label}: {t}"));
        }
    };

    let os = &v["os"];
    add(
        "System",
        s(&os["name"]).map(|n| {
            let mut t = n;
            if let Some(ver) = s(&os["version"]) {
                t += &format!(" {ver}");
            }
            if let Some(b) = s(&os["build"]) {
                t += &format!(", build {b}");
            }
            if let Some(x) = s(&os["session"]) {
                t += &format!(", {x}");
            }
            if let Some(a) = s(&os["arch"]) {
                t += &format!(" ({a})");
            }
            t
        }),
    );
    let cpu = &v["cpu"];
    add(
        "Processor",
        (!cpu.is_null()).then(|| {
            let mut t: Vec<String> = s(&cpu["model"]).into_iter().collect();
            if let Some(c) = cpu["cores"].as_u64() {
                t.push(format!("{c} cores"));
            }
            if let Some(c) = cpu["threads"].as_u64() {
                t.push(format!("{c} threads"));
            }
            t.join(", ")
        }),
    );
    let mem = &v["memory"];
    add(
        "Memory",
        gb(&mem["total_mb"]).map(|t| match gb(&mem["available_mb"]) {
            Some(a) => format!("{t}, {a} available"),
            None => t,
        }),
    );
    for card in v["gpus"].as_array().into_iter().flatten() {
        let mut extra: Vec<String> = s(&card["type"]).into_iter().collect();
        let apis: Vec<&str> = card["apis"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        if !apis.is_empty() {
            extra.push(apis.join(", "));
        }
        if let Some(d) = s(&card["driver"]) {
            extra.push(format!("driver {d}"));
        }
        add("Graphics card", s(&card["name"]).map(|n| format!("{n} ({})", extra.join("; "))));
    }
    let screens: Vec<String> = v["screens"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| {
            let mut t = format!("{} x {}", m["width"].as_u64().unwrap_or(0), m["height"].as_u64().unwrap_or(0));
            if let Some(sc) = m["scale"].as_f64() {
                t += &format!(" at {:.0}%", sc * 100.0);
            }
            if m["main"] == true {
                t += " (main)";
            }
            t
        })
        .collect();
    add("Screens", (!screens.is_empty()).then(|| format!("{}: {}", screens.len(), screens.join("; "))));
    let mic = &v["microphone"];
    add(
        "Microphone",
        s(&mic["name"]).map(|n| match mic["sample_rate"].as_u64() {
            Some(r) => format!("{n} ({r} Hz)"),
            None => n,
        }),
    );

    let p = &v["panoram"];
    add("Panoram", s(&p["version"]));
    add(
        "AI service",
        s(&p["ai_service"]).map(|a| {
            let mut t = a;
            if p["connected"] == false {
                t += " (not connected)";
            }
            for (label, key) in [("action model", "action_model"), ("fast model", "fast_model"), ("router model", "router_model")] {
                if let Some(m) = s(&p[key]) {
                    t += &format!(", {label} {m}");
                }
            }
            t
        }),
    );
    add("Speech", s(&p["speech"]));
    add("Hears this computer's sound", p["hears_computer"].as_bool().map(|b| if b { "yes" } else { "no" }.to_string()));
    add("Free space for Panoram's files", gb(&p["disk_free_mb"]));
    add("Language and region", s(&p["locale"]));
    lines.join("\n")
}

#[cfg(windows)]
mod sys {
    use serde_json::{json, Value};
    use std::path::Path;
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ};

    const NT: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    fn reg_string(root: HKEY, key: &str, name: &str) -> Option<String> {
        let (k, n) = (wide(key), wide(name));
        let mut buf = vec![0u16; 512];
        let mut len = (buf.len() * 2) as u32;
        // SAFETY: the buffer and its length in bytes are passed together.
        let r = unsafe { RegGetValueW(root, k.as_ptr(), n.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut len) };
        if r != 0 {
            return None;
        }
        buf.truncate((len as usize / 2).min(buf.len()));
        let s = String::from_utf16_lossy(&buf).trim_end_matches('\0').trim().to_string();
        (!s.is_empty()).then_some(s)
    }

    fn reg_dword(root: HKEY, key: &str, name: &str) -> Option<u32> {
        let (k, n) = (wide(key), wide(name));
        let mut v = 0u32;
        let mut len = 4u32;
        // SAFETY: a 4-byte value for a DWORD.
        let r = unsafe { RegGetValueW(root, k.as_ptr(), n.as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), (&mut v as *mut u32).cast(), &mut len) };
        (r == 0).then_some(v)
    }

    pub fn os() -> Option<Value> {
        let build: Option<u32> = reg_string(HKEY_LOCAL_MACHINE, NT, "CurrentBuildNumber").and_then(|b| b.parse().ok());
        let mut name = reg_string(HKEY_LOCAL_MACHINE, NT, "ProductName").unwrap_or_else(|| "Windows".into());
        // Windows 11 still calls itself Windows 10 here; its builds start at 22000.
        if build.is_some_and(|b| b >= 22000) {
            name = name.replacen("Windows 10", "Windows 11", 1);
        }
        let ubr = reg_dword(HKEY_LOCAL_MACHINE, NT, "UBR");
        Some(json!({
            "name": name,
            "version": reg_string(HKEY_LOCAL_MACHINE, NT, "DisplayVersion"),
            "build": build.map(|b| match ubr { Some(u) => format!("{b}.{u}"), None => b.to_string() }),
            "arch": std::env::consts::ARCH,
        }))
    }

    pub fn cpu() -> Option<Value> {
        use windows_sys::Win32::System::SystemInformation::{GetLogicalProcessorInformationEx, RelationProcessorCore};
        let model = reg_string(HKEY_LOCAL_MACHINE, r"HARDWARE\DESCRIPTION\System\CentralProcessor\0", "ProcessorNameString");
        let cores = (|| {
            let mut len = 0u32;
            // SAFETY: asks only for the size needed.
            unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, std::ptr::null_mut(), &mut len) };
            if len == 0 {
                return None;
            }
            // u64s, for the records' alignment.
            let mut buf = vec![0u64; (len as usize).div_ceil(8)];
            // SAFETY: `buf` holds at least `len` bytes.
            if unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, buf.as_mut_ptr().cast(), &mut len) } == 0 {
                return None;
            }
            // SAFETY: the system wrote `len` bytes into `buf`.
            let bytes = unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), (len as usize).min(buf.len() * 8)) };
            // One record per core; each starts with its kind (4 bytes) and its size (4 bytes).
            let (mut at, mut n) = (0usize, 0u32);
            while at + 8 <= bytes.len() {
                let size = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().ok()?) as usize;
                if size == 0 {
                    break;
                }
                n += 1;
                at += size;
            }
            (n > 0).then_some(n)
        })();
        let threads = std::thread::available_parallelism().ok().map(|n| n.get());
        Some(json!({ "model": model, "cores": cores, "threads": threads }))
    }

    pub fn memory() -> Option<Value> {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        // SAFETY: a plain struct, its length set as the call requires.
        let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
        m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 {
            return None;
        }
        Some(json!({ "total_mb": m.ullTotalPhys / super::MB, "available_mb": m.ullAvailPhys / super::MB }))
    }

    pub fn disk_free(path: &Path) -> Option<u64> {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let p: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut free = 0u64;
        // SAFETY: a nul-terminated path; the totals we don't need are left out.
        let ok = unsafe { GetDiskFreeSpaceExW(p.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
        (ok != 0).then_some(free)
    }

    pub fn locale() -> Option<String> {
        reg_string(HKEY_CURRENT_USER, r"Control Panel\International", "LocaleName")
    }

    /// Windows gives the computer's name in COMPUTERNAME, already taken out.
    pub fn host_name() -> Option<String> {
        None
    }
}

#[cfg(unix)]
mod unix {
    use std::path::Path;

    pub fn disk_free(path: &Path) -> Option<u64> {
        use std::os::unix::ffi::OsStrExt;
        let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
        // SAFETY: a plain struct filled in by the call; the path is nul-terminated.
        let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
            return None;
        }
        Some(u64::from(s.f_bavail) * u64::from(s.f_frsize))
    }

    /// From the usual settings, "en_US.UTF-8" as "en-US".
    pub fn env_locale() -> Option<String> {
        ["LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .filter_map(|k| std::env::var(k).ok())
            .map(|v| v.split(['.', '@']).next().unwrap_or("").replace('_', "-"))
            .find(|v| !v.is_empty() && v != "C" && v != "POSIX")
    }
}

#[cfg(target_os = "macos")]
mod sys {
    use serde_json::{json, Value};
    use std::ffi::CString;
    pub use super::unix::disk_free;

    fn raw(name: &str) -> Option<Vec<u8>> {
        let c = CString::new(name).ok()?;
        let mut len: libc::size_t = 0;
        // SAFETY: asks only for the size first, then fills a buffer of that size.
        if unsafe { libc::sysctlbyname(c.as_ptr(), std::ptr::null_mut(), &mut len, std::ptr::null_mut(), 0) } != 0 || len == 0 {
            return None;
        }
        let mut buf = vec![0u8; len];
        if unsafe { libc::sysctlbyname(c.as_ptr(), buf.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0) } != 0 {
            return None;
        }
        buf.truncate(len);
        Some(buf)
    }

    fn text(name: &str) -> Option<String> {
        let s = String::from_utf8_lossy(&raw(name)?).trim_end_matches('\0').trim().to_string();
        (!s.is_empty()).then_some(s)
    }

    fn number(name: &str) -> Option<u64> {
        let b = raw(name)?;
        match b.len() {
            4 => Some(u32::from_ne_bytes(b.try_into().ok()?) as u64),
            8 => Some(u64::from_ne_bytes(b.try_into().ok()?)),
            _ => None,
        }
    }

    pub fn os() -> Option<Value> {
        Some(json!({
            "name": "macOS",
            "version": text("kern.osproductversion"),
            "build": text("kern.osversion"),
            "arch": std::env::consts::ARCH,
        }))
    }

    pub fn cpu() -> Option<Value> {
        Some(json!({
            "model": text("machdep.cpu.brand_string"),
            "cores": number("hw.physicalcpu"),
            "threads": number("hw.logicalcpu"),
        }))
    }

    pub fn memory() -> Option<Value> {
        let total = number("hw.memsize")?;
        // The share of memory the system counts as available, in percent.
        let level = number("kern.memorystatus_level").filter(|l| *l <= 100);
        Some(json!({ "total_mb": total / super::MB, "available_mb": level.map(|l| total / 100 * l / super::MB) }))
    }

    pub fn locale() -> Option<String> {
        super::unix::env_locale().or_else(|| {
            // Apps opened from the Dock have no LANG: the system's own setting, "en_US".
            let out = std::process::Command::new("/usr/bin/defaults").args(["read", "-g", "AppleLocale"]).output().ok()?;
            let s = String::from_utf8_lossy(&out.stdout).trim().split('@').next().unwrap_or("").replace('_', "-");
            (!s.is_empty()).then_some(s)
        })
    }

    /// The computer's name, to take out of anything that has it.
    pub fn host_name() -> Option<String> {
        text("kern.hostname").map(|h| h.trim_end_matches(".local").to_string())
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod sys {
    use serde_json::{json, Value};
    pub use super::unix::disk_free;

    /// The value after `key` in a "key: value" or "KEY=value" file.
    fn field(text: &str, key: &str, sep: char) -> Option<String> {
        text.lines().find_map(|l| {
            let (k, v) = l.split_once(sep)?;
            (k.trim() == key).then(|| v.trim().trim_matches('"').to_string()).filter(|v| !v.is_empty())
        })
    }

    pub fn os() -> Option<Value> {
        let release = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
        let name = field(&release, "NAME", '=').unwrap_or_else(|| "Linux".into());
        let kernel = std::fs::read_to_string("/proc/sys/kernel/osrelease").ok().map(|s| s.trim().to_string());
        // Wayland or X11, and which desktop.
        let session: Vec<String> = ["XDG_SESSION_TYPE", "XDG_CURRENT_DESKTOP"]
            .iter()
            .filter_map(|k| std::env::var(k).ok())
            .filter(|s| !s.is_empty())
            .collect();
        Some(json!({
            "name": name,
            "version": field(&release, "VERSION_ID", '='),
            "build": kernel.map(|k| format!("kernel {k}")),
            "session": session.join(", "),
            "arch": std::env::consts::ARCH,
        }))
    }

    pub fn cpu() -> Option<Value> {
        let info = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
        // Cores: different (package, core) pairs.
        let mut pairs = std::collections::HashSet::new();
        for block in info.split("\n\n") {
            if let (Some(p), Some(c)) = (field(block, "physical id", ':'), field(block, "core id", ':')) {
                pairs.insert((p, c));
            }
        }
        Some(json!({
            "model": field(&info, "model name", ':'),
            "cores": (!pairs.is_empty()).then_some(pairs.len()),
            "threads": std::thread::available_parallelism().ok().map(|n| n.get()),
        }))
    }

    pub fn memory() -> Option<Value> {
        let info = std::fs::read_to_string("/proc/meminfo").ok()?;
        let kb = |k: &str| field(&info, k, ':').and_then(|v| v.trim_end_matches("kB").trim().parse::<u64>().ok());
        Some(json!({ "total_mb": kb("MemTotal")? / 1024, "available_mb": kb("MemAvailable").map(|k| k / 1024) }))
    }

    pub fn locale() -> Option<String> {
        super::unix::env_locale()
    }

    /// The computer's name, to take out of anything that has it.
    pub fn host_name() -> Option<String> {
        std::fs::read_to_string("/proc/sys/kernel/hostname").ok().map(|s| s.trim().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_has_no_user_or_computer_name() {
        let report = report().to_lowercase();
        let text = json().to_string().to_lowercase();
        for k in ["COMPUTERNAME", "USERNAME", "USER", "HOSTNAME"] {
            if let Ok(v) = std::env::var(k) {
                let v = v.trim().to_lowercase();
                if v.chars().count() >= 3 {
                    assert!(!report.contains(&v), "{k} appears in the report");
                    assert!(!text.contains(&v), "{k} appears in the JSON");
                }
            }
        }
        // Never an API key either.
        for key in crate::config::Config::load().keys.values().map(|k| k.trim()).filter(|k| k.len() >= 8) {
            assert!(!text.contains(key));
        }
    }

    #[test]
    fn json_shape() {
        let v = json();
        let o = v.as_object().expect("an object");
        for k in o.keys() {
            assert!(["os", "cpu", "memory", "gpus", "screens", "microphone", "panoram"].contains(&k.as_str()), "unexpected part {k}");
        }
        assert_eq!(v["panoram"]["version"], env!("CARGO_PKG_VERSION"));
        assert!(v["panoram"].get("api_key").is_none());
        if let Some(os) = o.get("os") {
            assert!(os["name"].is_string());
        }
        if let Some(g) = o.get("gpus") {
            for card in g.as_array().expect("a list") {
                assert!(card["name"].is_string() && card["apis"].is_array());
            }
        }
        if let Some(m) = o.get("memory") {
            assert!(m["total_mb"].as_u64().is_some_and(|t| t > 0));
        }
        let r = report();
        assert!(r.starts_with("Device details\n"));
        assert!(r.contains(&format!("Panoram: {}", env!("CARGO_PKG_VERSION"))));
    }

    #[test]
    fn names_taken_out() {
        let p = Private::with(vec!["Jordan".into(), "DESK-1234".into(), "ab".into()]);
        assert_eq!(p.text("Jordan’s AirPods Pro"), "AirPods Pro");
        assert_eq!(p.text("Headset (Sam's AirPods)"), "Headset (AirPods)");
        assert_eq!(p.text("Mic on desk-1234 for JORDAN"), "Mic on [name] for [name]");
        // Too short to be sure it's a name.
        assert_eq!(p.text("Fab Mic"), "Fab Mic");
    }

    #[test]
    fn renders_what_was_found() {
        let v = json!({
            "os": { "name": "Windows 11 Pro", "version": "24H2", "build": "26100.1", "arch": "x86_64" },
            "cpu": { "model": "Some CPU", "cores": 8, "threads": 16 },
            "memory": { "total_mb": 32768, "available_mb": 16384 },
            "gpus": [{ "name": "Card", "type": "discrete", "driver": "1.2", "apis": ["Vulkan", "Gl"] }],
            "screens": [{ "width": 2560, "height": 1440, "scale": 1.25, "main": true }],
            "panoram": { "version": "1.0.0", "ai_service": "Anthropic", "connected": true, "action_model": "m" },
        });
        assert_eq!(
            render(&v),
            "Device details\n\
             System: Windows 11 Pro 24H2, build 26100.1 (x86_64)\n\
             Processor: Some CPU, 8 cores, 16 threads\n\
             Memory: 32.0 GB, 16.0 GB available\n\
             Graphics card: Card (discrete; Vulkan, Gl; driver 1.2)\n\
             Screens: 1: 2560 x 1440 at 125% (main)\n\
             Panoram: 1.0.0\n\
             AI service: Anthropic, action model m"
        );
    }
}
