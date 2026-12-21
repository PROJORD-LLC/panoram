//! Model servers on this computer, and which ones Panoram talks to.
//!
//! - Panoram's own llama-server (the free model, a model file, the setup model) starts with a new
//!   random API key each time, given in its environment rather than on its command line, and sent
//!   with every request; its slots page and web chat are off. Once it answers, Panoram checks that
//!   the program listening on its port is the process it started ([`verify_own`]).
//! - Any other server answering on this computer (Ollama, LM Studio or llama.cpp, started by the
//!   person or by another program) is used only after the person says yes once, with Pano naming
//!   the program listening on that port. The yes is kept for that program (trusted-servers.json
//!   in Panoram's folder), so it isn't asked again.
//!
//! Every request to a server on this computer goes through [`require`] (llm.rs, stream.rs), so a
//! program that takes over a model's port gets nothing from Panoram.

use anyhow::{bail, Result};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The program listening on a port: its process and its file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Owner {
    /// 0 when the system wouldn't say.
    pub pid: u32,
    /// Empty when the system wouldn't say (a program run by another user, for example).
    pub path: PathBuf,
    /// On Linux, the user running it when the program itself can't be seen (a system service
    /// such as Ollama's runs as its own user).
    pub user: Option<String>,
    pub port: u16,
}

impl Owner {
    /// The program as Pano says it: "Ollama", "LM Studio", "llama.cpp", else its file's name.
    pub fn name(&self) -> String {
        let stem = self.path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let low = format!("{} {} {}", stem.to_lowercase(), self.path.to_string_lossy().to_lowercase(), self.user.as_deref().unwrap_or(""));
        if low.contains("ollama") {
            "Ollama".into()
        } else if low.contains("lm studio") || low.contains("lmstudio") || low.contains("lm-studio") {
            "LM Studio".into()
        } else if low.contains("llama-server") || low.contains("llama.cpp") {
            "llama.cpp".into()
        } else if let Some(u) = self.user.as_deref().filter(|_| stem.is_empty()) {
            format!("A program run by the user {u}")
        } else if stem.is_empty() {
            "A program I can't name".into()
        } else {
            stem
        }
    }

    /// What a yes is kept under: the program's file (any case on Windows and macOS), or the user
    /// running it when only that is known.
    fn key(&self) -> Option<String> {
        let p = self.path.to_string_lossy().to_string();
        if p.is_empty() {
            return self.user.as_ref().map(|u| format!("user:{u}"));
        }
        Some(if cfg!(any(windows, target_os = "macos")) { p.to_lowercase() } else { p })
    }
}

/// Panoram's own servers: address, key and the process started.
struct Own {
    url: String,
    key: String,
    pid: u32,
}

static OWN: Mutex<Vec<Own>> = Mutex::new(Vec::new());

/// A new random API key for a server Panoram starts (32 random bytes, hex).
pub fn new_key() -> String {
    use ring::rand::SecureRandom;
    let mut b = [0u8; 32];
    // The system's randomness failing is next to impossible; the key is then still unguessable
    // enough from the time and process, and the port check below still holds.
    if ring::rand::SystemRandom::new().fill(&mut b).is_err() {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        b[..16].copy_from_slice(&t.to_le_bytes());
        b[16..20].copy_from_slice(&std::process::id().to_le_bytes());
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The environment variable llama-server reads its API key from (not the command line, which
/// other programs can read).
pub const KEY_ENV: &str = "LLAMA_API_KEY";

/// llama-server's options that keep it to Panoram: no slots page (what it's working on) and no
/// web chat page.
pub const SERVER_ARGS: &[&str] = &["--no-slots", "--no-webui"];

/// Registers a server Panoram just started: its address, key and process.
pub fn add_own(url: &str, key: &str, pid: u32) {
    if let Ok(mut own) = OWN.lock() {
        own.retain(|o| o.url != url);
        own.push(Own { url: url.to_string(), key: key.to_string(), pid });
    }
    forget_checked(url);
}

/// Once Panoram's server answers: fails (and forgets it) when the program listening on its port
/// isn't the process Panoram started, so another program took the port first.
pub fn verify_own(url: &str) -> Result<()> {
    let Some(pid) = OWN.lock().ok().and_then(|o| o.iter().find(|o| o.url == url).map(|o| o.pid)) else {
        bail!("{url} isn't a server Panoram started");
    };
    if let Some(o) = port_of(url).and_then(owner) {
        if o.pid != pid {
            remove_own(url);
            bail!("another program ({}, process {}) is listening on {url}", o.name(), o.pid);
        }
    }
    Ok(())
}

/// The server at `url` stopped.
pub fn remove_own(url: &str) {
    if let Ok(mut own) = OWN.lock() {
        own.retain(|o| o.url != url);
    }
    forget_checked(url);
}

/// The API key of Panoram's own server at `url`, to send with each request.
pub fn key_for(url: &str) -> Option<String> {
    let base = base_of(url);
    OWN.lock().ok()?.iter().find(|o| base_of(&o.url) == base).map(|o| o.key.clone())
}

/// `http://127.0.0.1:41780/v1/chat/completions` -> `http://127.0.0.1:41780`.
fn base_of(url: &str) -> &str {
    let after = url.find("://").map(|i| i + 3).unwrap_or(0);
    match url[after..].find('/') {
        Some(i) => &url[..after + i],
        None => url,
    }
}

/// The port in a local address (80 when none is written).
pub fn port_of(url: &str) -> Option<u16> {
    let rest = url.split("://").nth(1)?;
    let authority = rest.split('/').next()?;
    let port = if authority.starts_with('[') { authority.rsplit("]:").next().filter(|p| !p.starts_with('[')) } else { authority.split(':').nth(1) };
    match port {
        Some(p) => p.parse().ok(),
        None => Some(80),
    }
}

/// Whether Panoram may talk to the server at `url`.
#[derive(Clone, Debug, PartialEq)]
pub enum Trust {
    /// Panoram started it.
    Ours,
    /// The person said yes to the program listening there.
    Yes,
    /// Neither: the person is asked first about this program.
    Ask(Owner),
    /// Nothing listens there (yet): nothing to trust, and nothing to send to.
    Nobody,
}

/// Who the server at `url` (on this computer) is, as far as Panoram may trust it.
pub fn check(url: &str) -> Trust {
    let owner = port_of(url).and_then(owner);
    let own_pid = OWN.lock().ok().and_then(|o| o.iter().find(|o| base_of(&o.url) == base_of(url)).map(|o| o.pid));
    if let Some(pid) = own_pid {
        // Where the system won't say who listens, the key Panoram gave it is the check.
        if owner.as_ref().is_none_or(|o| o.pid == pid) {
            return Trust::Ours;
        }
    }
    if crate::local::started(url) {
        return Trust::Ours;
    }
    let port = port_of(url).unwrap_or(0);
    if owner.is_none() && port != 0 && std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() {
        return Trust::Nobody;
    }
    let owner = owner.unwrap_or(Owner { pid: 0, path: PathBuf::new(), user: None, port });
    if said_yes(&owner) {
        Trust::Yes
    } else {
        Trust::Ask(owner)
    }
}

/// Pano's question before using a server it didn't start.
pub fn question(owner: &Owner) -> String {
    format!("{} is running a model on this computer, and I didn't start it. Should I use it?", owner.name())
}

/// Said when a server isn't used: the person said no, or it isn't the program they said yes to.
pub fn refused_line() -> &'static str {
    "Okay, I won't use that model server. To choose one, connect the model on this computer again."
}

/// The person said yes to this program: kept for next time (for one this session only when the
/// system won't name it).
pub fn allow(owner: &Owner) {
    let Ok(mut yes) = YES.lock() else { return };
    let list = yes.get_or_insert_with(load);
    match owner.key() {
        Some(k) => {
            if !list.programs.contains(&k) {
                list.programs.push(k);
                let _ = std::fs::write(file(), serde_json::json!({ "programs": list.programs }).to_string());
            }
        }
        None => list.unnamed.push(owner.port),
    }
    drop(yes);
    if let Ok(mut c) = CHECKED.lock() {
        c.clear();
    }
    crate::logs::append("local", &format!("the person said yes to the model server from {}", owner.name()));
}

#[derive(Default)]
struct Yes {
    programs: Vec<String>,
    /// Ports where the system wouldn't name the program, said yes to this session.
    unnamed: Vec<u16>,
}

static YES: Mutex<Option<Yes>> = Mutex::new(None);

fn file() -> PathBuf {
    crate::config::app_dir().join("trusted-servers.json")
}

fn load() -> Yes {
    let programs = std::fs::read_to_string(file())
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v["programs"].as_array().map(|a| a.iter().filter_map(|p| p.as_str().map(String::from)).collect()))
        .unwrap_or_default();
    Yes { programs, unnamed: vec![] }
}

fn said_yes(owner: &Owner) -> bool {
    let Ok(mut yes) = YES.lock() else { return false };
    let list = yes.get_or_insert_with(load);
    match owner.key() {
        Some(k) => list.programs.contains(&k),
        None => list.unnamed.contains(&owner.port),
    }
}

/// Addresses checked lately, so a conversation's requests don't look the port up each time.
static CHECKED: Mutex<Vec<(String, Instant)>> = Mutex::new(Vec::new());
const RECHECK: Duration = Duration::from_secs(30);

fn forget_checked(url: &str) {
    if let Ok(mut c) = CHECKED.lock() {
        c.retain(|(u, _)| u != base_of(url));
    }
}

/// Ok to send a request to `url`: it isn't on this computer, Panoram started it, or the person
/// said yes to the program listening there. Checked again every 30 seconds.
/// Servers named for this run only by whoever started it (`--task-check projord` with
/// PANORAM_TASK_URL: the switching rule's own model server on Modal). Never saved.
static NAMED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Trusts the server at `url` for this run: the command that started Panoram named it.
pub fn named_for_run(url: &str) {
    if let Ok(mut n) = NAMED.lock() {
        n.push(base_of(url).to_string());
    }
}

pub fn require(url: &str) -> Result<()> {
    if !crate::llm::is_local(url) {
        return Ok(());
    }
    let base = base_of(url).to_string();
    if NAMED.lock().is_ok_and(|n| n.contains(&base)) {
        return Ok(());
    }
    if CHECKED.lock().is_ok_and(|c| c.iter().any(|(u, t)| *u == base && t.elapsed() < RECHECK)) {
        return Ok(());
    }
    match check(url) {
        Trust::Ours | Trust::Yes => {
            if let Ok(mut c) = CHECKED.lock() {
                c.retain(|(u, _)| *u != base);
                c.push((base, Instant::now()));
            }
            Ok(())
        }
        // The request finds no one; checked again next time.
        Trust::Nobody => Ok(()),
        Trust::Ask(o) => bail!(Untrusted(o)),
    }
}

/// A request refused because the server on this computer isn't trusted (see [`require`]).
#[derive(Debug)]
pub struct Untrusted(pub Owner);

impl std::fmt::Display for Untrusted {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "the model server on this computer is {} (process {}), which you haven't said yes to", self.0.name(), self.0.pid)
    }
}

impl std::error::Error for Untrusted {}

// --- Who listens on a port ------------------------------------------------------------------------

/// The program listening on `port` on this computer, if the system says.
#[cfg(not(all(unix, not(target_os = "macos"))))]
pub fn owner(port: u16) -> Option<Owner> {
    let pid = listener_pid(port)?;
    Some(Owner { pid, path: program_of(pid).unwrap_or_default(), user: None, port })
}

/// On Linux the listening socket's user is always known, its process only when it's this user's.
#[cfg(all(unix, not(target_os = "macos")))]
pub fn owner(port: u16) -> Option<Owner> {
    let (pid, uid) = listener_pid(port)?;
    match pid {
        Some(pid) => Some(Owner { pid, path: program_of(pid).unwrap_or_default(), user: None, port }),
        None => Some(Owner { pid: 0, path: PathBuf::new(), user: Some(user_name(uid)), port }),
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn user_name(uid: u32) -> String {
    std::fs::read_to_string("/etc/passwd")
        .ok()
        .and_then(|t| t.lines().find_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            (f.get(2).and_then(|u| u.parse::<u32>().ok()) == Some(uid)).then(|| f[0].to_string())
        }))
        .unwrap_or_else(|| uid.to_string())
}

#[cfg(windows)]
fn listener_pid(port: u16) -> Option<u32> {
    #[link(name = "iphlpapi")]
    extern "system" {
        fn GetExtendedTcpTable(table: *mut core::ffi::c_void, size: *mut u32, order: i32, af: u32, class: i32, reserved: u32) -> u32;
    }
    const LISTENER: i32 = 3; // TCP_TABLE_OWNER_PID_LISTENER
    // (address family, bytes per row, where the port and the process are in a row)
    for (af, row, port_at, pid_at) in [(2u32, 24usize, 8usize, 20usize), (23, 56, 20, 52)] {
        let mut size = 0u32;
        unsafe { GetExtendedTcpTable(std::ptr::null_mut(), &mut size, 0, af, LISTENER, 0) };
        if size == 0 {
            continue;
        }
        // Rows are read as u32s: a u32 buffer keeps them aligned.
        let mut buf = vec![0u32; (size as usize).div_ceil(4) + 16];
        let mut size = (buf.len() * 4) as u32;
        if unsafe { GetExtendedTcpTable(buf.as_mut_ptr().cast(), &mut size, 0, af, LISTENER, 0) } != 0 {
            continue;
        }
        let bytes: &[u8] = unsafe { std::slice::from_raw_parts(buf.as_ptr().cast(), buf.len() * 4) };
        let n = u32::from_ne_bytes(bytes[0..4].try_into().ok()?) as usize;
        for i in 0..n {
            let at = 4 + i * row;
            if at + row > bytes.len() {
                break;
            }
            let p = u32::from_ne_bytes(bytes[at + port_at..at + port_at + 4].try_into().ok()?);
            // The port is in network byte order in the low two bytes.
            if u16::from_be(p as u16) == port {
                return Some(u32::from_ne_bytes(bytes[at + pid_at..at + pid_at + 4].try_into().ok()?));
            }
        }
    }
    None
}

#[cfg(windows)]
fn program_of(pid: u32) -> Option<PathBuf> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len);
        CloseHandle(h);
        (ok != 0).then(|| PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])))
    }
}

#[cfg(target_os = "macos")]
fn listener_pid(port: u16) -> Option<u32> {
    let out = std::process::Command::new("/usr/sbin/lsof")
        .args(["-nP", &format!("-iTCP:{port}"), "-sTCP:LISTEN", "-Fp"])
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout).lines().find_map(|l| l.strip_prefix('p')?.parse().ok())
}

#[cfg(target_os = "macos")]
fn program_of(pid: u32) -> Option<PathBuf> {
    let mut buf = vec![0u8; 4096];
    let n = unsafe { libc::proc_pidpath(pid as i32, buf.as_mut_ptr().cast(), buf.len() as u32) };
    (n > 0).then(|| PathBuf::from(String::from_utf8_lossy(&buf[..n as usize]).to_string()))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn listener_pid(port: u16) -> Option<(Option<u32>, u32)> {
    // The listening socket's inode and user, from the kernel's tables...
    let mut inodes = vec![];
    let mut uid = None;
    for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
        let Ok(t) = std::fs::read_to_string(table) else { continue };
        for line in t.lines().skip(1) {
            let f: Vec<&str> = line.split_whitespace().collect();
            // local address "0100007F:A2E4", state 0A = listening, inode in the tenth column.
            let Some(local) = f.get(1) else { continue };
            let p = local.rsplit(':').next().and_then(|p| u16::from_str_radix(p, 16).ok());
            if p == Some(port) && f.get(3) == Some(&"0A") {
                if let Some(i) = f.get(9) {
                    inodes.push(format!("socket:[{i}]"));
                }
                uid = uid.or_else(|| f.get(7).and_then(|u| u.parse::<u32>().ok()));
            }
        }
    }
    let uid = uid?;
    // ...then the process holding it (only this user's processes can be looked into).
    for entry in std::fs::read_dir("/proc").ok()?.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
        let Ok(fds) = std::fs::read_dir(entry.path().join("fd")) else { continue };
        for fd in fds.flatten() {
            if std::fs::read_link(fd.path()).is_ok_and(|l| inodes.iter().any(|i| std::path::Path::new(i) == l)) {
                return Some((Some(pid), uid));
            }
        }
    }
    Some((None, uid))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn program_of(pid: u32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/exe")).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_who_listens() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let o = owner(port).expect("this test's own listener");
        assert_eq!(o.pid, std::process::id());
        let me = std::env::current_exe().unwrap();
        assert_eq!(o.path.file_name(), me.file_name());
        drop(l);
    }

    #[test]
    fn own_server_checks() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}/v1", l.local_addr().unwrap().port());
        // Another process's id: refused as Panoram's own once it answers.
        add_own(&url, "k", std::process::id() + 1);
        assert!(matches!(check(&url), Trust::Ask(_)));
        assert!(verify_own(&url).is_err());
        assert_eq!(key_for(&url), None);
        add_own(&url, "k1", std::process::id());
        verify_own(&url).unwrap();
        assert_eq!(key_for(&format!("{url}/chat/completions")).as_deref(), Some("k1"));
        assert_eq!(check(&url), Trust::Ours);
        assert!(require(&format!("{url}/chat/completions")).is_ok());
        remove_own(&url);
        assert_eq!(key_for(&url), None);
        // Not started by Panoram and never said yes to: asked, naming the program.
        match check(&url) {
            Trust::Ask(o) => assert_eq!(o.pid, std::process::id()),
            t => panic!("{t:?}"),
        }
        assert!(require(&format!("{url}/chat/completions")).unwrap_err().downcast_ref::<Untrusted>().is_some());
        // Nothing listening: nothing to trust or send to.
        drop(l);
        assert_eq!(check(&url), Trust::Nobody);
        // Somewhere else than this computer isn't this module's to check.
        assert!(require("https://openrouter.ai/api/v1/chat/completions").is_ok());
    }

    #[test]
    fn keys_ports_and_names() {
        let (a, b) = (new_key(), new_key());
        assert_eq!(a.len(), 64);
        assert_ne!(a, b);
        assert_eq!(port_of("http://localhost:11434/v1"), Some(11434));
        assert_eq!(port_of("http://[::1]:1234/v1"), Some(1234));
        assert_eq!(port_of("http://localhost/v1"), Some(80));
        assert_eq!(base_of("http://127.0.0.1:41780/v1/chat/completions"), "http://127.0.0.1:41780");
        let o = |p: &str| Owner { pid: 1, path: PathBuf::from(p), user: None, port: 1 };
        assert_eq!(o("C:\\Users\\x\\AppData\\Local\\Programs\\Ollama\\ollama.exe").name(), "Ollama");
        assert_eq!(o("/Applications/LM Studio.app/Contents/MacOS/LM Studio").name(), "LM Studio");
        assert_eq!(o("/usr/local/bin/llama-server").name(), "llama.cpp");
        assert_eq!(o("/opt/thing/modelbox").name(), "modelbox");
        assert_eq!(o("").name(), "A program I can't name");
        assert_eq!(Owner { user: Some("ollama".into()), ..o("") }.name(), "Ollama");
        assert_eq!(Owner { user: Some("svc".into()), ..o("") }.name(), "A program run by the user svc");
        assert_eq!(Owner { user: Some("svc".into()), ..o("") }.key().as_deref(), Some("user:svc"));
        assert_eq!(o("").key(), None);
        assert!(question(&o("/usr/bin/ollama")).starts_with("Ollama is running a model"));
    }
}
