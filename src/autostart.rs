//! Starting with the computer (plan part K, first half): the entry that makes the computer start
//! Panoram when the user signs in.
//!
//! - Windows: the value "Panoram" in the current user's Run key.
//! - macOS 13 and later, from Panoram.app: a login item through SMAppService, the system's own
//!   way, listed in System Settings > General > Login Items. It's the agent the app carries in
//!   Contents/Library/LaunchAgents (packaging/macos), registered by calling SMAppService through
//!   objc2 (already in the build), so no new crate. Older macOS, or a copy outside an app: a
//!   LaunchAgent plist in ~/Library/LaunchAgents, which works for every copy.
//! - Linux: an XDG autostart `.desktop` file in $XDG_CONFIG_HOME/autostart.
//!
//! Every entry starts Panoram with [`AT_SIGN_IN`], so it knows to start asleep (sleep.rs).
//!
//! `set` runs at every start, so it only writes when the entry differs. Development builds
//! (cargo's target\debug and target\quick folders, and tests) never touch the real entry, so a
//! test run can't replace the release copy the owner starts with.

use std::path::{Component, Path};

/// The argument the start entry passes: Panoram was started by the computer at sign-in, so it
/// starts asleep, listening for its name, with nothing on screen.
pub const AT_SIGN_IN: &str = "--asleep";

/// Makes the computer start Panoram when the user signs in, or stops it. Errors are for the log.
pub fn set(on: bool) -> anyhow::Result<()> {
    if cfg!(test) || cfg!(feature = "local-servers") {
        return Ok(());
    }
    let exe = std::env::current_exe()?;
    if is_dev_build(&exe) {
        return Ok(());
    }
    imp::set(on, &exe)
}

/// Whether the computer is set to start Panoram.
#[allow(dead_code)]
pub fn is_set() -> bool {
    imp::is_set()
}

/// True when the program runs from cargo's `target/debug` or `target/quick` folder (tests run
/// from `target/<profile>/deps`). `target/release` is the copy the owner runs, so it counts.
fn is_dev_build(exe: &Path) -> bool {
    let parts: Vec<String> = exe
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().to_ascii_lowercase()),
            _ => None,
        })
        .collect();
    parts.windows(2).any(|w| w[0] == "target" && (w[1] == "debug" || w[1] == "quick"))
}

// ---------------------------------------------------------------------------------------------
// Windows

/// The Run value's data: the program's path in quotes, so a path with spaces starts the right
/// file, and [`AT_SIGN_IN`].
#[cfg(any(windows, test))]
fn run_value(exe: &Path) -> String {
    format!("\"{}\" {AT_SIGN_IN}", exe.display())
}

#[cfg(windows)]
mod imp {
    use std::path::Path;
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ,
    };

    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const NAME: &str = "Panoram";

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// The text of a Run value now, or None when there is none.
    fn read(value_name: &str) -> Option<String> {
        let (key, name) = (wide(RUN_KEY), wide(value_name));
        let mut size: u32 = 0;
        // SAFETY: both strings end in a nul; a null buffer asks only for the size.
        let rc = unsafe {
            RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), std::ptr::null_mut(), &mut size)
        };
        if rc != ERROR_SUCCESS || size == 0 {
            return None;
        }
        let mut buf = vec![0u16; (size as usize).div_ceil(2)];
        // SAFETY: buf holds `size` bytes.
        let rc = unsafe {
            RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut size)
        };
        if rc != ERROR_SUCCESS {
            return None;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]))
    }

    fn write(value_name: &str, data: &str) -> anyhow::Result<()> {
        let (key, name, value) = (wide(RUN_KEY), wide(value_name), wide(data));
        // SAFETY: all three strings end in a nul; the byte count includes it.
        let rc = unsafe {
            RegSetKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), REG_SZ, value.as_ptr().cast(), (value.len() * 2) as u32)
        };
        anyhow::ensure!(rc == ERROR_SUCCESS, "writing the Run key failed (error {rc})");
        Ok(())
    }

    fn remove(value_name: &str) -> anyhow::Result<()> {
        let (key, name) = (wide(RUN_KEY), wide(value_name));
        // SAFETY: both strings end in a nul.
        let rc = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) };
        anyhow::ensure!(rc == ERROR_SUCCESS || rc == ERROR_FILE_NOT_FOUND, "removing the Run key value failed (error {rc})");
        Ok(())
    }

    pub fn set(on: bool, exe: &Path) -> anyhow::Result<()> {
        if !on {
            return remove(NAME);
        }
        let want = super::run_value(exe);
        if read(NAME).as_deref() == Some(want.as_str()) {
            return Ok(());
        }
        write(NAME, &want)
    }

    pub fn is_set() -> bool {
        read(NAME).is_some()
    }

    #[cfg(test)]
    mod tests {
        /// Writes, reads and removes a real Run value under another name. Run by hand:
        /// `cargo test --profile quick autostart -- --ignored`.
        #[test]
        #[ignore]
        fn round_trips_the_real_registry() {
            use super::*;
            const TEST_NAME: &str = "Panoram test entry";
            let data = super::super::run_value(std::path::Path::new(r"C:\no where\Panoram.exe"));
            write(TEST_NAME, &data).unwrap();
            assert_eq!(read(TEST_NAME).as_deref(), Some(data.as_str()));
            remove(TEST_NAME).unwrap();
            assert_eq!(read(TEST_NAME), None);
            remove(TEST_NAME).unwrap(); // already gone is fine
        }
    }
}

// ---------------------------------------------------------------------------------------------
// macOS

/// The LaunchAgent's label and file name (`<label>.plist`), the app's bundle identifier.
#[cfg(any(target_os = "macos", test))]
const AGENT_LABEL: &str = "com.projord.panoram";

/// The Panoram.app the program runs from, if any (`.../Panoram.app/Contents/MacOS/Panoram`).
#[cfg(any(target_os = "macos", test))]
fn app_bundle(exe: &Path) -> Option<&Path> {
    let bundle = exe.parent()?.parent()?.parent()?;
    (bundle.extension()? == "app").then_some(bundle)
}

/// The LaunchAgent plist. From a Panoram.app it starts the app through `open`, the way Finder
/// does, so the system treats it as the app (Dock icon, microphone permission). Otherwise it
/// starts the program itself. Either way with [`AT_SIGN_IN`].
#[cfg(any(target_os = "macos", test))]
fn launch_agent_plist(exe: &Path) -> String {
    let args: Vec<String> = match app_bundle(exe) {
        Some(bundle) => vec![
            "/usr/bin/open".into(),
            "-a".into(),
            bundle.display().to_string(),
            "--args".into(),
            AT_SIGN_IN.into(),
        ],
        None => vec![exe.display().to_string(), AT_SIGN_IN.into()],
    };
    let args: String = args.iter().map(|a| format!("\t\t<string>{}</string>\n", xml_escape(a))).collect();
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
<plist version=\"1.0\">\n\
<dict>\n\
\t<key>Label</key>\n\
\t<string>{AGENT_LABEL}</string>\n\
\t<key>ProgramArguments</key>\n\
\t<array>\n\
{args}\t</array>\n\
\t<key>RunAtLoad</key>\n\
\t<true/>\n\
\t<key>LimitLoadToSessionType</key>\n\
\t<string>Aqua</string>\n\
\t<key>ProcessType</key>\n\
\t<string>Interactive</string>\n\
</dict>\n\
</plist>\n"
    )
}

#[cfg(any(target_os = "macos", test))]
fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The agent Panoram.app carries for SMAppService, in Contents/Library/LaunchAgents (written by
/// the release workflow from packaging/macos/com.projord.panoram.agent.plist).
#[cfg(target_os = "macos")]
const BUNDLED_AGENT: &str = "com.projord.panoram.agent.plist";

#[cfg(target_os = "macos")]
mod imp {
    use std::path::{Path, PathBuf};

    fn plist_path() -> Option<PathBuf> {
        Some(crate::user_dirs::home_dir()?.join("Library/LaunchAgents").join(format!("{}.plist", super::AGENT_LABEL)))
    }

    pub fn set(on: bool, exe: &Path) -> anyhow::Result<()> {
        let path = plist_path().ok_or_else(|| anyhow::anyhow!("no home folder"))?;
        // From Panoram.app on macOS 13 or later: the system's login item. The old plist goes, so
        // Panoram doesn't start twice.
        if let Some(agent) = super::app_bundle(exe).and_then(|b| sm::Agent::find(b)) {
            if on {
                agent.register()?;
            } else {
                agent.unregister()?;
            }
            return super::write_or_remove(&path, None);
        }
        super::write_or_remove(&path, on.then(|| super::launch_agent_plist(exe)))
    }

    pub fn is_set() -> bool {
        if let Some(agent) = std::env::current_exe().ok().as_deref().and_then(super::app_bundle).and_then(sm::Agent::find) {
            return agent.enabled();
        }
        plist_path().is_some_and(|p| p.is_file())
    }

    /// SMAppService (macOS 13 and later), called through the Objective-C runtime.
    mod sm {
        use objc2::rc::Retained;
        use objc2::runtime::{AnyClass, AnyObject, Bool};
        use objc2::msg_send;
        use std::path::Path;

        #[link(name = "ServiceManagement", kind = "framework")]
        extern "C" {}

        /// SMAppServiceStatus
        const NOT_REGISTERED: isize = 0;
        const ENABLED: isize = 1;
        const REQUIRES_APPROVAL: isize = 2;

        pub struct Agent(Retained<AnyObject>);

        impl Agent {
            /// The app's own agent, when this macOS has SMAppService and the app carries it.
            pub fn find(bundle: &Path) -> Option<Agent> {
                if !bundle.join("Contents/Library/LaunchAgents").join(super::super::BUNDLED_AGENT).is_file() {
                    return None;
                }
                let class = AnyClass::get(c"SMAppService")?;
                let name = objc2_foundation_string(super::super::BUNDLED_AGENT)?;
                // SAFETY: +[SMAppService agentServiceWithPlistName:] takes an NSString and returns
                // an autoreleased SMAppService.
                let agent: Option<Retained<AnyObject>> = unsafe { msg_send![class, agentServiceWithPlistName: &*name] };
                agent.map(Agent)
            }

            fn status(&self) -> isize {
                // SAFETY: -[SMAppService status] returns an NSInteger.
                unsafe { msg_send![&*self.0, status] }
            }

            pub fn enabled(&self) -> bool {
                self.status() == ENABLED
            }

            /// Registers it, unless it already is, or the user turned it off in System Settings
            /// (then it waits for their approval there, and asking again would only nag).
            pub fn register(&self) -> anyhow::Result<()> {
                if matches!(self.status(), ENABLED | REQUIRES_APPROVAL) {
                    return Ok(());
                }
                let mut err: *mut AnyObject = std::ptr::null_mut();
                // SAFETY: -[SMAppService registerAndReturnError:] returns NO and fills in an
                // autoreleased NSError on failure.
                let ok: Bool = unsafe { msg_send![&*self.0, registerAndReturnError: &mut err] };
                if ok.as_bool() {
                    return Ok(());
                }
                // SAFETY: on failure `err` is null or a valid NSError.
                let why = unsafe { err.as_ref() }.map(describe).unwrap_or_default();
                anyhow::bail!("SMAppService couldn't register Panoram's login item: {why}")
            }

            pub fn unregister(&self) -> anyhow::Result<()> {
                if self.status() == NOT_REGISTERED {
                    return Ok(());
                }
                let mut err: *mut AnyObject = std::ptr::null_mut();
                // SAFETY: -[SMAppService unregisterAndReturnError:] returns NO and fills in an
                // autoreleased NSError on failure.
                let ok: Bool = unsafe { msg_send![&*self.0, unregisterAndReturnError: &mut err] };
                if ok.as_bool() {
                    return Ok(());
                }
                // SAFETY: on failure `err` is null or a valid NSError.
                let why = unsafe { err.as_ref() }.map(describe).unwrap_or_default();
                anyhow::bail!("SMAppService couldn't remove Panoram's login item: {why}")
            }
        }

        /// An NSError's description, for the log.
        fn describe(e: &AnyObject) -> String {
            // SAFETY: -[NSError localizedDescription] returns an NSString; -[NSString UTF8String]
            // a nul-terminated string that lives as long as it.
            unsafe {
                let text: Option<Retained<AnyObject>> = msg_send![e, localizedDescription];
                let Some(text) = text else { return String::new() };
                let c: *const std::ffi::c_char = msg_send![&*text, UTF8String];
                if c.is_null() {
                    return String::new();
                }
                std::ffi::CStr::from_ptr(c).to_string_lossy().into_owned()
            }
        }

        /// An NSString, made through the runtime (objc2-foundation isn't in the build).
        fn objc2_foundation_string(s: &str) -> Option<Retained<AnyObject>> {
            let class = AnyClass::get(c"NSString")?;
            let c = std::ffi::CString::new(s).ok()?;
            // SAFETY: +[NSString stringWithUTF8String:] copies a nul-terminated UTF-8 string.
            unsafe { msg_send![class, stringWithUTF8String: c.as_ptr()] }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Linux and other Unix desktops

/// The autostart folder: $XDG_CONFIG_HOME/autostart, or ~/.config/autostart. A relative
/// $XDG_CONFIG_HOME is ignored, as the XDG spec says.
#[cfg(any(all(unix, not(target_os = "macos")), test))]
fn autostart_dir(xdg_config_home: Option<&str>, home: Option<&Path>) -> Option<std::path::PathBuf> {
    match xdg_config_home.filter(|s| Path::new(s).is_absolute()) {
        Some(dir) => Some(Path::new(dir).join("autostart")),
        None => Some(home?.join(".config/autostart")),
    }
}

/// The `.desktop` entry that starts Panoram at sign-in.
#[cfg(any(all(unix, not(target_os = "macos")), test))]
fn desktop_entry(exe: &Path) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=Panoram\nExec={} {AT_SIGN_IN}\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
        desktop_exec_quote(&exe.display().to_string())
    )
}

/// Quotes a path for a `.desktop` Exec line: in double quotes with `"`, `` ` ``, `$` and `\`
/// escaped by a backslash, `%` doubled, and then every backslash doubled again because the
/// value itself is a string where `\\` means one backslash.
#[cfg(any(all(unix, not(target_os = "macos")), test))]
fn desktop_exec_quote(path: &str) -> String {
    let mut quoted = String::from("\"");
    for c in path.chars() {
        match c {
            '"' | '`' | '$' | '\\' => {
                quoted.push('\\');
                quoted.push(c);
            }
            '%' => quoted.push_str("%%"),
            _ => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted.replace('\\', "\\\\")
}

/// Whether a `.desktop` file's text still starts the program (not hidden or turned off).
#[cfg(any(all(unix, not(target_os = "macos")), test))]
fn desktop_entry_enabled(text: &str) -> bool {
    !text.lines().map(str::trim).any(|l| l == "Hidden=true" || l == "X-GNOME-Autostart-enabled=false")
}

#[cfg(all(unix, not(target_os = "macos")))]
mod imp {
    use std::path::{Path, PathBuf};

    fn entry_path() -> Option<PathBuf> {
        let xdg = crate::user_dirs::folder_var("XDG_CONFIG_HOME").and_then(|v| v.into_string().ok());
        Some(super::autostart_dir(xdg.as_deref(), crate::user_dirs::home_dir().as_deref())?.join("panoram.desktop"))
    }

    pub fn set(on: bool, exe: &Path) -> anyhow::Result<()> {
        let path = entry_path().ok_or_else(|| anyhow::anyhow!("no home folder"))?;
        // Inside an AppImage the program runs from a temporary mount; start the AppImage itself.
        let appimage = std::env::var_os("APPIMAGE").map(PathBuf::from);
        let exe = appimage.as_deref().unwrap_or(exe);
        super::write_or_remove(&path, on.then(|| super::desktop_entry(exe)))
    }

    pub fn is_set() -> bool {
        entry_path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .is_some_and(|t| super::desktop_entry_enabled(&t))
    }
}

/// Writes `content` to `path` when it differs from what's there, or removes the file when
/// `content` is None (a missing file is fine).
#[cfg(unix)]
fn write_or_remove(path: &Path, content: Option<String>) -> anyhow::Result<()> {
    match content {
        Some(text) => {
            if std::fs::read_to_string(path).is_ok_and(|old| old == text) {
                return Ok(());
            }
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::write(path, text)?;
        }
        None => match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        },
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn dev_builds_are_left_out() {
        #[cfg(windows)]
        {
            assert!(is_dev_build(Path::new(r"C:\code\panoram\target\debug\Panoram.exe")));
            assert!(is_dev_build(Path::new(r"C:\code\panoram\target\quick\deps\panoram-1234.exe")));
            assert!(is_dev_build(Path::new(r"C:\code\panoram\Target\Debug\Panoram.exe")));
            assert!(!is_dev_build(Path::new(r"C:\code\panoram\target\release\Panoram.exe")));
            assert!(!is_dev_build(Path::new(r"C:\Users\a\AppData\Local\Panoram\Panoram.exe")));
        }
        assert!(is_dev_build(Path::new("/home/a/panoram/target/debug/Panoram")));
        assert!(is_dev_build(Path::new("/home/a/panoram/target/quick/deps/panoram-1234")));
        assert!(!is_dev_build(Path::new("/home/a/panoram/target/release/Panoram")));
        assert!(!is_dev_build(Path::new("/Applications/Panoram.app/Contents/MacOS/Panoram")));
        assert!(!is_dev_build(Path::new("/home/a/debug/Panoram")));
    }

    #[test]
    fn run_value_quotes_the_path() {
        assert_eq!(run_value(Path::new(r"C:\Program Files\Panoram\Panoram.exe")), r#""C:\Program Files\Panoram\Panoram.exe" --asleep"#);
    }

    #[test]
    fn launch_agent_opens_the_app_bundle() {
        let plist = launch_agent_plist(Path::new("/Applications/Panoram.app/Contents/MacOS/Panoram"));
        assert!(plist.contains("<string>com.projord.panoram</string>"));
        assert!(plist.contains("<string>/usr/bin/open</string>\n\t\t<string>-a</string>\n\t\t<string>/Applications/Panoram.app</string>\n\t\t<string>--args</string>\n\t\t<string>--asleep</string>\n"));
        assert!(plist.contains("<key>RunAtLoad</key>\n\t<true/>"));
    }

    #[test]
    fn launch_agent_without_a_bundle_starts_the_program() {
        let plist = launch_agent_plist(Path::new("/Users/a/Tools & more/Panoram"));
        assert!(plist.contains("<array>\n\t\t<string>/Users/a/Tools &amp; more/Panoram</string>\n\t\t<string>--asleep</string>\n\t</array>"));
        assert!(!plist.contains("/usr/bin/open"));
    }

    #[test]
    fn autostart_dir_follows_xdg() {
        let home = PathBuf::from("/home/a");
        let cfg = std::env::temp_dir(); // absolute on every system
        assert_eq!(autostart_dir(cfg.to_str(), Some(&home)), Some(cfg.join("autostart")));
        assert_eq!(autostart_dir(None, Some(&home)), Some(home.join(".config/autostart")));
        assert_eq!(autostart_dir(Some("relative"), Some(&home)), Some(home.join(".config/autostart")));
        assert_eq!(autostart_dir(Some(""), Some(&home)), Some(home.join(".config/autostart")));
        assert_eq!(autostart_dir(None, None), None);
    }

    #[test]
    fn desktop_entry_quotes_exec() {
        let entry = desktop_entry(Path::new("/opt/My Apps/Panoram"));
        assert!(entry.starts_with("[Desktop Entry]\n"));
        assert!(entry.contains("\nExec=\"/opt/My Apps/Panoram\" --asleep\n"));
        assert_eq!(desktop_exec_quote(r#"/a/$b"c%d\e"#), r#""/a/\\$b\\"c%%d\\\\e""#);
    }

    #[test]
    fn desktop_entry_enabled_reads_off_switches() {
        assert!(desktop_entry_enabled(&desktop_entry(Path::new("/usr/bin/Panoram"))));
        assert!(!desktop_entry_enabled("[Desktop Entry]\nHidden=true\n"));
        assert!(!desktop_entry_enabled("[Desktop Entry]\nX-GNOME-Autostart-enabled=false\n"));
    }

    #[cfg(unix)]
    #[test]
    fn write_or_remove_round_trips() {
        let dir = std::env::temp_dir().join(format!("panoram-autostart-{}", std::process::id()));
        let path = dir.join("sub/panoram.desktop");
        write_or_remove(&path, Some("a".into())).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "a");
        write_or_remove(&path, None).unwrap();
        assert!(!path.exists());
        write_or_remove(&path, None).unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }
}
