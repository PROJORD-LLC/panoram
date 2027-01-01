//! Windows: Panoram installs itself the first time it's opened from anywhere else (a download), with
//! nothing to click and no window of its own. It copies itself to the user's programs folder
//! (`%LOCALAPPDATA%\Programs\Panoram`, no administrator needed), lists itself in Settings > Apps with
//! an Uninstall button, starts that copy and closes. From then on the Start menu, starting at sign-in
//! and panoram:// links all point at the installed copy (each follows the copy that runs), and
//! updates replace it (updater.rs).
//!
//! `Panoram --uninstall`, which Settings > Apps runs, removes everything installing and running
//! added: the Start menu entry, starting at sign-in, panoram:// links, the Apps entry and the
//! program. The person's data stays (deleting it is "Delete my data", account.rs).
//!
//! Only builds made for people install themselves (`PANORAM_DISTRIBUTED`, set by release.yml): a
//! build made on a developer's computer runs where it is.

/// The option Settings > Apps starts Panoram with to uninstall it.
pub const UNINSTALL: &str = "--uninstall";

/// Moves this copy to the installed one and starts that instead, when this copy is a download.
/// Returns only when this copy is the one to run.
pub fn handover() {
    #[cfg(windows)]
    if option_env!("PANORAM_DISTRIBUTED").is_some() {
        if let Err(e) = imp::handover() {
            crate::logs::append("install", &format!("running from where it is: {e:#}"));
        }
    }
}

/// `Panoram --uninstall`: removes Panoram from this computer, keeping the person's data.
pub fn uninstall() -> ! {
    #[cfg(windows)]
    imp::uninstall();
    std::process::exit(0)
}

/// Whether `version` may replace the installed `installed` (None: nothing installed).
#[cfg_attr(not(windows), allow(dead_code))]
fn replaces(version: &str, installed: Option<&str>) -> bool {
    installed.is_none_or(|i| crate::updater::is_newer(version, i))
}

#[cfg(windows)]
mod imp {
    use anyhow::{Context, Result};
    use std::path::{Path, PathBuf};
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        RegDeleteTreeW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_DWORD, REG_SZ, RRF_RT_REG_SZ,
    };

    use crate::win32::wide;

    const APPS_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Panoram";
    const VERSION: &str = env!("CARGO_PKG_VERSION");

    fn dir() -> Option<PathBuf> {
        Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Programs").join("Panoram"))
    }

    fn same(a: &Path, b: &Path) -> bool {
        match (a.canonicalize(), b.canonicalize()) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        }
    }

    pub fn handover() -> Result<()> {
        let exe = std::env::current_exe()?;
        let dir = dir().context("no LOCALAPPDATA folder")?;
        let target = dir.join("Panoram.exe");
        if same(&exe, &target) {
            // The installed copy: the Apps entry shows this version (after an update too).
            return listed(&target);
        }
        let installed = read(APPS_KEY, "DisplayVersion").filter(|_| target.is_file());
        if super::replaces(VERSION, installed.as_deref()) {
            place(&exe, &dir, &target)?;
            listed(&target)?;
            crate::logs::append("install", &format!("installed {VERSION} in {}", dir.display()));
        }
        // The same arguments (starting at sign-in, after an update), to the installed copy.
        crate::child::command(&target).args(std::env::args_os().skip(1)).spawn().context("starting the installed copy")?;
        std::process::exit(0)
    }

    /// Copies this program in. A running installed copy can't be overwritten but can be renamed,
    /// as updates do.
    fn place(exe: &Path, dir: &Path, target: &Path) -> Result<()> {
        std::fs::create_dir_all(dir)?;
        let old = target.with_extension("exe.old");
        let _ = std::fs::remove_file(&old);
        if target.exists() {
            std::fs::rename(target, &old).context("moving the installed copy aside")?;
        }
        if let Err(e) = std::fs::copy(exe, target) {
            let _ = std::fs::remove_file(target);
            let _ = std::fs::rename(&old, target);
            return Err(e).context("copying Panoram in");
        }
        Ok(())
    }

    /// The Settings > Apps entry, written when it's missing or names another version.
    fn listed(target: &Path) -> Result<()> {
        let exe = target.display().to_string();
        let uninstall = format!("\"{exe}\" {}", super::UNINSTALL);
        if read(APPS_KEY, "DisplayVersion").as_deref() == Some(VERSION) && read(APPS_KEY, "UninstallString").as_deref() == Some(uninstall.as_str()) {
            return Ok(());
        }
        let location = target.parent().map(|d| d.display().to_string()).unwrap_or_default();
        for (name, value) in [
            ("DisplayName", "Panoram"),
            ("DisplayVersion", VERSION),
            ("Publisher", "PROJORD LLC"),
            ("DisplayIcon", &format!("\"{exe}\",0")),
            ("InstallLocation", &location),
            ("UninstallString", &uninstall),
            ("QuietUninstallString", &uninstall),
            ("URLInfoAbout", "https://projord.com/panoram"),
        ] {
            write_text(APPS_KEY, name, value)?;
        }
        let kb = std::fs::metadata(target).map(|m| (m.len() / 1024) as u32).unwrap_or(0);
        for (name, value) in [("NoModify", 1), ("NoRepair", 1), ("EstimatedSize", kb)] {
            write_number(APPS_KEY, name, value)?;
        }
        Ok(())
    }

    pub fn uninstall() {
        let log = |m: &str| crate::logs::append("install", m);
        match crate::link::quit_running(crate::link::QUIT_WAIT) {
            Ok(_) => {}
            Err(e) => log(&format!("uninstall: the running copy didn't close: {e:#}")),
        }
        if let Err(e) = crate::autostart::set(false) {
            log(&format!("uninstall: starting at sign-in: {e:#}"));
        }
        crate::shortcut::remove();
        crate::link::unregister_scheme();
        let key = wide(APPS_KEY);
        // SAFETY: the key's name ends in a nul.
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, key.as_ptr()) };
        // The program itself, once this process has ended (a running .exe can't be deleted). Only
        // the installed folder, never a copy run from elsewhere.
        let (Ok(exe), Some(dir)) = (std::env::current_exe(), dir()) else { return };
        if !exe.parent().is_some_and(|p| same(p, &dir)) {
            log("uninstall: this copy isn't the installed one, so no program files were removed");
            return;
        }
        let script = "Wait-Process -Id $env:PANORAM_PID -ErrorAction SilentlyContinue; \
                      Remove-Item -LiteralPath $env:PANORAM_DIR -Recurse -Force -ErrorAction SilentlyContinue";
        let started = crate::child::command("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script])
            .env("PANORAM_PID", std::process::id().to_string())
            .env("PANORAM_DIR", &dir)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        match started {
            Ok(_) => log("uninstalled; the program folder goes once this copy has closed"),
            Err(e) => log(&format!("uninstall: couldn't remove the program folder: {e}")),
        }
    }

    fn read(key: &str, value: &str) -> Option<String> {
        let (k, n) = (wide(key), wide(value));
        let mut buf = vec![0u16; 1024];
        let mut size = (buf.len() * 2) as u32;
        // SAFETY: both names end in a nul; buf holds `size` bytes.
        let rc = unsafe {
            RegGetValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut size)
        };
        if rc != ERROR_SUCCESS {
            return None;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]))
    }

    fn write_text(key: &str, name: &str, value: &str) -> Result<()> {
        let (k, n, v) = (wide(key), wide(name), wide(value));
        // SAFETY: all three end in a nul; the byte count includes it.
        let rc = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr(), REG_SZ, v.as_ptr().cast(), (v.len() * 2) as u32) };
        anyhow::ensure!(rc == ERROR_SUCCESS, "writing {name} in Settings > Apps failed (error {rc})");
        Ok(())
    }

    fn write_number(key: &str, name: &str, value: u32) -> Result<()> {
        let (k, n) = (wide(key), wide(name));
        // SAFETY: both names end in a nul; the value is 4 bytes.
        let rc = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr(), REG_DWORD, (&value as *const u32).cast(), 4) };
        anyhow::ensure!(rc == ERROR_SUCCESS, "writing {name} in Settings > Apps failed (error {rc})");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    /// A download replaces the installed copy only when it's newer; an older download just opens
    /// the installed one.
    #[test]
    fn only_a_newer_copy_replaces_the_installed_one() {
        assert!(super::replaces("0.6.0", None));
        assert!(super::replaces("0.6.0", Some("0.5.9")));
        assert!(!super::replaces("0.6.0", Some("0.6.0")));
        assert!(!super::replaces("0.5.9", Some("0.6.0")));
    }
}
