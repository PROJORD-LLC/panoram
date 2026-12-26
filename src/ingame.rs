//! The bubble inside full-screen games. A game in exclusive full screen has the screen to itself:
//! no window shows over it, not even an always-on-top one. There Panoram does what Discord and
//! Steam do: it loads a small library (overlay-hook, carried inside Panoram.exe) into the game,
//! which draws the bubble into each of the game's frames. Panoram shares the bubble's picture with
//! it through memory (overlay-hook/src/shared.rs), and hides it while taking a screenshot so the AI
//! never sees it.
//!
//! Only into a game that Windows reports as running in exclusive full screen (borderless games
//! show the normal bubble), only 64-bit ones, and never into a game with anti-cheat loaded, or one
//! whose anti-cheat is built in (Overwatch, Counter-Strike and others): anti-cheat treats code
//! loaded into a game as cheating, and Panoram isn't on any allow list.

#[cfg(windows)]
#[path = "../overlay-hook/src/shared.rs"]
#[allow(dead_code)]
mod shared;

use std::sync::atomic::{AtomicBool, Ordering};

/// Some game has the overlay loaded: screenshots hide the bubble first.
static LOADED: AtomicBool = AtomicBool::new(false);
static HIDE: AtomicBool = AtomicBool::new(false);

/// Runs a screen capture with the in-game bubble hidden, when there is one.
pub fn hidden<T>(capture: impl FnOnce() -> T) -> T {
    if !LOADED.load(Ordering::Relaxed) {
        return capture();
    }
    HIDE.store(true, Ordering::SeqCst);
    // The overlay thread passes this on within a frame; then the game needs a frame or two.
    std::thread::sleep(std::time::Duration::from_millis(60));
    let out = capture();
    HIDE.store(false, Ordering::SeqCst);
    out
}

/// Module and program names that mean anti-cheat is watching the game.
pub(crate) const ANTI_CHEAT: [&str; 18] = [
    "anticheat", "anti-cheat", "easyanticheat", "beclient", "battleye", "vgk", "vgc", "xigncode", "gamemon",
    "gameguard", "faceit", "esea", "pbcl", "punkbuster", "mhyprot", "javelin", "ricochet", "nprotect",
];

/// Games whose anti-cheat is built into the game itself, so no module gives it away: their
/// program names (lowercase, without .exe). Blizzard's (Overwatch, World of Warcraft, Diablo),
/// Valve's VAC (Counter-Strike, Dota 2, Deadlock, Team Fortress 2), and Riot's and Call of
/// Duty's, whose drivers run outside the game.
pub(crate) const BUILT_IN_ANTI_CHEAT: [&str; 15] = [
    "overwatch", "wow", "diablo iv", "cs2", "csgo", "dota2", "project8", "tf_win64", "tf", "hl2",
    "valorant-win64-shipping", "league of legends", "cod", "blackopscoldwar", "modernwarfare",
];

/// Whether a program's own name says anti-cheat watches it (a built-in one, or the anti-cheat
/// program itself), by its file name without ".exe", any case.
pub fn anti_cheat_by_name(stem: &str) -> bool {
    let lower = stem.to_lowercase();
    ANTI_CHEAT.iter().any(|a| lower.contains(a)) || BUILT_IN_ANTI_CHEAT.contains(&lower.as_str())
}

/// The anti-cheat watching the program with this process id, in words for the person ("Easy
/// Anti-Cheat", "built into Counter-Strike"), or None when none is found. On Windows the game's
/// loaded modules are read too; a game whose modules can't be read counts as watched. On macOS and
/// Linux only the program's name is known.
pub fn anti_cheat_in(pid: u32, stem: &str) -> Option<String> {
    if BUILT_IN_ANTI_CHEAT.contains(&stem.to_lowercase().as_str()) {
        return Some(format!("anti-cheat built into {stem}"));
    }
    if anti_cheat_by_name(stem) {
        return Some(stem.to_string());
    }
    #[cfg(windows)]
    match imp::anti_cheat(pid) {
        Ok(Some(m)) => return Some(m),
        Ok(None) => {}
        Err(_) => return Some("a protected process, which anti-cheat uses".into()),
    }
    #[cfg(not(windows))]
    let _ = pid;
    None
}

#[cfg(windows)]
pub use imp::{check, dll_name, maybe_load, Writer};

/// The overlay library this Panoram writes, by name (none off Windows): any other in the overlay
/// folder is an earlier version's, removed at start (items.rs).
#[cfg(not(windows))]
pub fn dll_name() -> Option<String> {
    None
}

#[cfg(not(windows))]
pub struct Writer;
#[cfg(not(windows))]
impl Writer {
    pub fn open() -> Option<Writer> {
        None
    }
}

#[cfg(windows)]
mod imp {
    use super::shared::{Header, MAGIC, MAX_PIXELS, NAME, SIZE};
    use super::{HIDE, LOADED};
    use anyhow::{bail, Result};
    use std::collections::HashSet;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Mutex;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::Debug::WriteProcessMemory;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Module32FirstW, Module32NextW, MODULEENTRY32W, TH32CS_SNAPMODULE,
    };
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    use windows_sys::Win32::System::Memory::{
        CreateFileMappingW, MapViewOfFile, VirtualAllocEx, VirtualFreeEx, FILE_MAP_ALL_ACCESS, MEM_COMMIT, MEM_RELEASE,
        MEM_RESERVE, PAGE_READWRITE,
    };
    use windows_sys::Win32::System::SystemInformation::GetTickCount64;
    use windows_sys::Win32::System::Threading::{
        CreateRemoteThread, IsWow64Process, OpenProcess, WaitForSingleObject,
        PROCESS_CREATE_THREAD, PROCESS_QUERY_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_OPERATION,
        PROCESS_VM_READ, PROCESS_VM_WRITE,
    };
    use windows_sys::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetSystemMetrics, GetWindowThreadProcessId, SM_CXSCREEN, SM_CYSCREEN};

    /// The library, built by build.rs from overlay-hook/.
    static HOOK_DLL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/panoram_overlay.dll"));

    /// Games already tried (loaded into, or skipped), by process id.
    static TRIED: Mutex<Option<HashSet<u32>>> = Mutex::new(None);

    use crate::win32::wide;

    /// Panoram's side of the shared picture.
    pub struct Writer {
        h: *mut Header,
        _map: HANDLE,
    }

    impl Writer {
        pub fn open() -> Option<Writer> {
            unsafe {
                let name = wide(NAME);
                let map = CreateFileMappingW(INVALID_HANDLE_VALUE, std::ptr::null(), PAGE_READWRITE, 0, SIZE as u32, name.as_ptr());
                if map.is_null() {
                    return None;
                }
                let view = MapViewOfFile(map, FILE_MAP_ALL_ACCESS, 0, 0, SIZE);
                if view.Value.is_null() {
                    CloseHandle(map);
                    return None;
                }
                let h = view.Value as *mut Header;
                (*h).magic = MAGIC;
                Some(Writer { h, _map: map })
            }
        }

        /// Says Panoram is alive (the game stops drawing a bubble Panoram stopped updating).
        pub fn alive(&self) {
            unsafe {
                std::ptr::write_volatile(&mut (*self.h).alive_ms, GetTickCount64());
                (*self.h).hide = HIDE.load(Ordering::Relaxed) as u32;
            }
        }

        /// Shares the bubble's latest picture (premultiplied BGRA, top-down), and where its window
        /// is on the screen.
        pub fn write(&self, bgra: &[u8], width: u32, height: u32, left: i32, top: i32, screen: (u32, u32), visible: bool) {
            if !LOADED.load(Ordering::Relaxed) {
                return; // nobody reads it
            }
            unsafe {
                let h = self.h;
                (*h).visible = visible as u32;
                self.alive();
                if !visible || bgra.len() > MAX_PIXELS || bgra.len() != (width * height * 4) as usize {
                    return;
                }
                let seq = &*(std::ptr::addr_of!((*h).seq) as *const AtomicU32);
                let s = seq.load(Ordering::Relaxed);
                seq.store(s.wrapping_add(1) | 1, Ordering::Release); // odd: writing
                (*h).width = width;
                (*h).height = height;
                (*h).left = left;
                (*h).top = top;
                (*h).screen_w = screen.0;
                (*h).screen_h = screen.1;
                let dst = (h as *mut u8).add(std::mem::size_of::<Header>());
                std::ptr::copy_nonoverlapping(bgra.as_ptr(), dst, bgra.len());
                seq.store((s | 1).wrapping_add(1), Ordering::Release); // even: done
            }
        }
    }

    /// A game just came to the front, or might have gone full screen: if it took the screen to
    /// itself, load the overlay into it (once per game, and never where it isn't safe).
    pub fn maybe_load(log: impl Fn(String)) {
        let mut state = 0;
        if unsafe { SHQueryUserNotificationState(&mut state) } != 0 || state != QUNS_RUNNING_D3D_FULL_SCREEN {
            return;
        }
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut pid) };
        if pid == 0 || pid == std::process::id() {
            return;
        }
        {
            let mut tried = TRIED.lock().unwrap_or_else(|e| e.into_inner());
            if !tried.get_or_insert_with(HashSet::new).insert(pid) {
                return;
            }
        }
        match load(pid) {
            Ok(name) => log(format!("Showing the bubble inside {name} (exclusive full screen)")),
            Err(e) => log(format!("Not showing the bubble inside the full-screen game: {e:#}")),
        }
    }

    fn program_name(process: HANDLE) -> String {
        crate::win32::image_path(process).and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned())).unwrap_or_default()
    }

    /// The first anti-cheat module loaded in a process, if any. Err if its modules can't be read
    /// (a protected process): then it isn't touched either.
    pub(super) fn anti_cheat(pid: u32) -> Result<Option<String>> {
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE, pid);
            if snap == INVALID_HANDLE_VALUE {
                bail!("its modules can't be read");
            }
            let mut e: MODULEENTRY32W = std::mem::zeroed();
            e.dwSize = std::mem::size_of::<MODULEENTRY32W>() as u32;
            let mut ok = Module32FirstW(snap, &mut e) != 0;
            let mut found = None;
            while ok {
                let len = e.szModule.iter().position(|c| *c == 0).unwrap_or(e.szModule.len());
                let name = String::from_utf16_lossy(&e.szModule[..len]).to_lowercase();
                if super::ANTI_CHEAT.iter().any(|a| name.contains(a)) {
                    found = Some(name);
                    break;
                }
                ok = Module32NextW(snap, &mut e) != 0;
            }
            CloseHandle(snap);
            Ok(found)
        }
    }

    /// The library's file name, from its contents.
    pub fn dll_name() -> Option<String> {
        use sha2::Digest;
        if HOOK_DLL.is_empty() {
            return None;
        }
        let hash = sha2::Sha256::digest(HOOK_DLL);
        let tag: String = hash.iter().take(6).map(|b| format!("{b:02x}")).collect();
        Some(format!("panoram-overlay-{tag}.dll"))
    }

    /// The library on disk, named by its contents so a newer Panoram never collides with one a
    /// game still has loaded.
    fn dll_path() -> Result<std::path::PathBuf> {
        use sha2::Digest;
        let hash = sha2::Sha256::digest(HOOK_DLL);
        let tag: String = hash.iter().take(6).map(|b| format!("{b:02x}")).collect();
        let dir = crate::config::app_dir().join("overlay");
        let path = dir.join(format!("panoram-overlay-{tag}.dll"));
        if !path.exists() {
            if HOOK_DLL.is_empty() {
                bail!("this Panoram was built without the overlay");
            }
            std::fs::create_dir_all(&dir)?;
            let part = dir.join(format!("panoram-overlay-{tag}.part"));
            std::fs::write(&part, HOOK_DLL)?;
            std::fs::rename(&part, &path)?;
        }
        Ok(path)
    }

    /// Loads the overlay into a process. Returns the program's name.
    pub fn load(pid: u32) -> Result<String> {
        unsafe {
            let peek = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if peek.is_null() {
                bail!("the game can't be opened");
            }
            let name = program_name(peek);
            let mut wow = 0;
            IsWow64Process(peek, &mut wow);
            CloseHandle(peek);
            if super::anti_cheat_by_name(&name) {
                bail!("{name} has anti-cheat");
            }
            if wow != 0 {
                bail!("{name} is a 32-bit game");
            }
            if let Some(m) = anti_cheat(pid)? {
                bail!("{name} has anti-cheat loaded ({m})");
            }
            let path = dll_path()?;
            let path_w = wide(&path.to_string_lossy());
            let bytes = path_w.len() * 2;
            let access = PROCESS_CREATE_THREAD | PROCESS_QUERY_INFORMATION | PROCESS_VM_OPERATION | PROCESS_VM_WRITE | PROCESS_VM_READ;
            let process = OpenProcess(access, 0, pid);
            if process.is_null() {
                bail!("{name} can't be opened (it may run as administrator)");
            }
            let result = (|| -> Result<()> {
                let remote = VirtualAllocEx(process, std::ptr::null(), bytes, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
                if remote.is_null() {
                    bail!("no memory in {name}");
                }
                let mut written = 0usize;
                let wrote = WriteProcessMemory(process, remote, path_w.as_ptr() as *const _, bytes, &mut written) != 0;
                let kernel = GetModuleHandleW(wide("kernel32.dll").as_ptr());
                let load_library = GetProcAddress(kernel, c"LoadLibraryW".as_ptr() as *const u8);
                let thread = match (wrote, load_library) {
                    (true, Some(f)) => CreateRemoteThread(
                        process,
                        std::ptr::null(),
                        0,
                        Some(std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "system" fn(*mut core::ffi::c_void) -> u32>(f)),
                        remote,
                        0,
                        std::ptr::null_mut(),
                    ),
                    _ => std::ptr::null_mut(),
                };
                if thread.is_null() {
                    VirtualFreeEx(process, remote, 0, MEM_RELEASE);
                    bail!("{name} didn't accept the overlay");
                }
                WaitForSingleObject(thread, 5000);
                CloseHandle(thread);
                VirtualFreeEx(process, remote, 0, MEM_RELEASE);
                Ok(())
            })();
            CloseHandle(process);
            result?;
            LOADED.store(true, Ordering::SeqCst);
            Ok(name)
        }
    }

    /// For checking the overlay: loads it into process `pid` and shares a test picture (a green
    /// bar at the top center) for `secs` seconds.
    pub fn check(pid: u32, secs: f64) -> String {
        let Some(w) = Writer::open() else { return "couldn't share memory".into() };
        let loaded = match load(pid) {
            Ok(n) => format!("loaded into {n}"),
            Err(e) => return format!("not loaded: {e:#}"),
        };
        let (bw, bh) = (200u32, 100u32);
        let green: Vec<u8> = [0u8, 200, 0, 255].iter().copied().cycle().take((bw * bh * 4) as usize).collect();
        let (sw, sh) = unsafe { (GetSystemMetrics(SM_CXSCREEN) as u32, GetSystemMetrics(SM_CYSCREEN) as u32) };
        let started = std::time::Instant::now();
        while started.elapsed().as_secs_f64() < secs {
            w.write(&green, bw, bh, (sw / 2) as i32 - (bw / 2) as i32, 0, (sw, sh), true);
            std::thread::sleep(std::time::Duration::from_millis(16));
        }
        loaded
    }
}
