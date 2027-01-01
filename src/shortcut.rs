//! Puts Panoram in the system's app list: the Start menu on Windows (All apps and Start search),
//! the app menu on Linux. On macOS the system already lists every .app, so nothing is needed.
//!
//! On Linux the entry also makes panoram:// links open Panoram (link.rs).
//!
//! On Windows a build made for people installs itself first (install.rs); other copies can run
//! straight from where they are, so the entry is made here, not by an installer. It's made once for
//! each place the program runs from: a user who deletes it isn't overridden, but if Panoram is
//! moved, the entry follows it. Debug builds leave it alone. Uninstalling removes it ([`remove`]).

/// Makes or repoints the app-list entry in the background. Never fails visibly.
pub fn ensure() {
    #[cfg(all(not(debug_assertions), any(windows, all(unix, not(target_os = "macos")))))]
    std::thread::spawn(|| {
        if let Err(e) = once() {
            eprintln!("app list entry: {e:#}");
        }
    });
}

#[cfg(all(not(debug_assertions), any(windows, all(unix, not(target_os = "macos")))))]
fn once() -> anyhow::Result<()> {
    let exe = std::env::current_exe()?;
    // Remembers which copy the entry was made for, and its version: raising ENTRY remakes every
    // entry once (2: the Linux entry opens panoram:// links).
    const ENTRY: u32 = 2;
    let stamp = format!("{}\n{ENTRY}", exe.to_string_lossy());
    let marker = crate::config::app_dir().join("start-menu-shortcut");
    if std::fs::read_to_string(&marker).ok().as_deref() == Some(stamp.as_str()) {
        return Ok(());
    }
    make(&exe)?;
    std::fs::create_dir_all(crate::config::app_dir())?;
    std::fs::write(&marker, &stamp)?;
    Ok(())
}

/// Takes the Start menu entry away, and the note of which copy it was made for, so installing
/// again makes it again (uninstalling, install.rs).
#[cfg(windows)]
pub fn remove() {
    if let Some(data) = crate::user_dirs::data_dir() {
        let _ = std::fs::remove_file(data.join(r"Microsoft\Windows\Start Menu\Programs\Panoram.lnk"));
    }
    let _ = std::fs::remove_file(crate::config::app_dir().join("start-menu-shortcut"));
}

/// A shortcut in the Start menu's Programs folder.
#[cfg(all(windows, not(debug_assertions)))]
fn make(exe: &std::path::Path) -> anyhow::Result<()> {
    use anyhow::{bail, Context};
    use std::process::Stdio;

    let programs = crate::user_dirs::data_dir()
        .context("no AppData folder")?
        .join(r"Microsoft\Windows\Start Menu\Programs");
    std::fs::create_dir_all(&programs)?;
    let link = programs.join("Panoram.lnk");
    // The paths go in through the environment, so no quoting can break the script.
    let script = "$s = (New-Object -ComObject WScript.Shell).CreateShortcut($env:PANORAM_LINK); \
                  $s.TargetPath = $env:PANORAM_EXE; \
                  $s.WorkingDirectory = Split-Path -Parent $env:PANORAM_EXE; \
                  $s.IconLocation = \"$env:PANORAM_EXE,0\"; \
                  $s.Description = 'Panoram'; \
                  $s.Save()";
    let status = crate::child::command("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script])
        .env("PANORAM_LINK", &link)
        .env("PANORAM_EXE", exe)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .context("can't start PowerShell")?;
    if !status.success() || !link.exists() {
        bail!("PowerShell couldn't save the shortcut");
    }
    Ok(())
}

/// A menu entry in ~/.local/share/applications, the same one packaging/linux/install.sh writes,
/// pointing at this copy.
#[cfg(all(unix, not(target_os = "macos"), not(debug_assertions)))]
fn make(exe: &std::path::Path) -> anyhow::Result<()> {
    use anyhow::Context;
    let share = crate::user_dirs::data_dir().context("no data folder")?;
    let icons = share.join("icons/hicolor/256x256/apps");
    std::fs::create_dir_all(&icons)?;
    std::fs::write(icons.join("panoram.png"), crate::LOGO_PNG)?;
    let apps = share.join("applications");
    std::fs::create_dir_all(&apps)?;
    // Desktop Entry quoting: the path in double quotes, with ", `, $ and \ escaped, and % doubled.
    let mut path = String::new();
    for c in exe.to_string_lossy().chars() {
        match c {
            '"' | '`' | '$' | '\\' => {
                path.push('\\');
                path.push(c);
            }
            '%' => path.push_str("%%"),
            _ => path.push(c),
        }
    }
    let entry = include_str!("../packaging/linux/panoram.desktop")
        .lines()
        .map(|l| if l.starts_with("Exec=") { format!("Exec=\"{path}\" %u") } else { l.to_string() })
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(apps.join("panoram.desktop"), entry + "\n")?;
    // panoram:// links open this copy (the entry's MimeType line). Both tools are optional: a
    // desktop without them still finds the entry, just later.
    use std::process::{Command, Stdio};
    let quiet = |c: &mut Command| {
        let _ = c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    };
    quiet(Command::new("update-desktop-database").arg("-q").arg(&apps));
    quiet(Command::new("xdg-mime").args(["default", "panoram.desktop", "x-scheme-handler/panoram"]));
    Ok(())
}
