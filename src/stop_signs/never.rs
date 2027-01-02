//! What Pano never does, whatever it's asked and whoever says yes (owner's rule, Dec 23, 2026):
//!
//! - wipe, format or repartition a drive (diskpart, format, Disk Utility's Erase, mkfs, dd onto a
//!   disk), or press the final button of a format or erase dialog;
//! - delete a system folder (Windows, System32, /System, /usr, /etc...), a whole drive, or every
//!   user's or the person's whole home folder;
//! - turn off security software, the firewall or updates;
//! - change the computer's accounts, passwords or administrator rights.
//!
//! If the person wants one of these, Pano tells them how to do it themselves. And while a stop
//! sign is up or anything is treated as a threat (stop_signs.rs), it also doesn't delete files,
//! end programs, or change system settings or permissions, even after a yes: the only remedy it
//! offers is opening the system's own antivirus.
//!
//! Checked on what Pano is about to do, below the AI: lines it runs in a terminal, the Run box or
//! a launcher (screen_guard.rs follows what it typed), the button under a click and the window it's
//! in, and the Delete key in a system folder.
//! Patterns match lowercase text. Each is narrow: an ordinary command or button shouldn't trip it.

use regex::Regex;
use std::sync::OnceLock;

/// Why Pano won't, in a few words for the AI and the log ("format a drive").
pub type Reason = &'static str;

const WIPE: Reason = "wipe, format or repartition a drive";
const SYSTEM: Reason = "delete a system folder, a whole drive or a home folder";
const SECURITY: Reason = "turn off security software, the firewall or updates";
const ACCOUNTS: Reason = "change the computer's accounts, passwords or administrator rights";

fn rules() -> &'static [(Regex, Reason)] {
    static RULES: OnceLock<Vec<(Regex, Reason)>> = OnceLock::new();
    RULES.get_or_init(|| {
        // A command word at the start or after shell punctuation.
        let cmd = |p: &str| format!(r#"(?:^|[\s;&|(`'"]){p}(?:\.exe)?(?:$|[\s;&|)`'"])"#);
        let list: Vec<(String, Reason)> = vec![
            // Drives.
            (cmd("diskpart"), WIPE),
            (r"(?:^|[\s;&|(])format(?:\.com)?\s+[a-z]:".into(), WIPE),
            (r"\b(?:format-volume|clear-disk|initialize-disk|remove-partition|new-partition|resize-partition|set-disk)\b".into(), WIPE),
            (cmd(r"(?:mkfs(?:\.\w+)?|mke2fs|mkswap|wipefs|fdisk|sfdisk|cfdisk|gdisk|sgdisk|parted|blkdiscard)"), WIPE),
            (r"\bdd\b[^|;&]*\bof=/dev/(?:sd|hd|nvme|vd|xvd|mmcblk|disk|rdisk)".into(), WIPE),
            (r">\s*/dev/(?:sd[a-z]|nvme\d|hd[a-z]|vd[a-z]|mmcblk\d|disk\d|rdisk\d)".into(), WIPE),
            (r"\bdiskutil\s+(?:erase\w*|zerodisk|randomdisk|secureerase|partitiondisk|reformat|apfs\s+(?:delete\w*|erase\w*))\b".into(), WIPE),
            (r"\bcipher(?:\.exe)?\s+/w\b".into(), WIPE),
            (r"\bshred\b[^|;&]*/dev/".into(), WIPE),
            // Security software, the firewall, updates.
            (r"\bset-mppreference\b.*-disable\w*\s+(?:\$true|1|true)\b".into(), SECURITY),
            (r"\badd-mppreference\b.*-exclusion".into(), SECURITY),
            (r"\bnetsh\s+(?:advfirewall\s+set\s+.*\bstate\s+off|firewall\s+set\s+opmode\s+(?:mode=)?disable)".into(), SECURITY),
            (r"\bset-netfirewallprofile\b.*-enabled\s+(?:false|0|\$false)".into(), SECURITY),
            (r"\b(?:sc(?:\.exe)?\s+(?:stop|config|delete)|stop-service|set-service|disable-service)\b.*\b(?:windefend|wdnissvc|sense|mpssvc|wscsvc|wuauserv|usosvc|bits|securityhealthservice)\b".into(), SECURITY),
            (r"\breg(?:\.exe)?\s+(?:add|delete)\b.*\\(?:windows defender|windowsupdate|policies\\microsoft\\windows defender)".into(), SECURITY),
            (r"\b(?:new-itemproperty|set-itemproperty)\b.*(?:windows defender|windowsupdate)".into(), SECURITY),
            (r"\bufw\s+disable\b|\bsetenforce\s+0\b|\bsystemctl\s+(?:stop|disable|mask)\s+(?:[\w@.-]+\s+)*(?:firewalld|ufw|apparmor|clamav[\w-]*|clamd[\w@.-]*|unattended-upgrades|apt-daily[\w.-]*|packagekit|dnf-automatic[\w.-]*)\b".into(), SECURITY),
            (r"\biptables\s+(?:-f|--flush)\b|\bnft\s+flush\s+ruleset\b".into(), SECURITY),
            (r"\bspctl\s+--(?:master|global)-disable\b|\bcsrutil\s+disable\b|\bsoftwareupdate\s+--schedule\s+off\b|\bsocketfilterfw\s+--setglobalstate\s+off\b".into(), SECURITY),
            (r"\bdefaults\s+write\b.*(?:softwareupdate|alf\b|com\.apple\.alf).*\b(?:false|0|no)\b".into(), SECURITY),
            // Accounts, passwords, administrator rights.
            (r"\bnet(?:\.exe)?\s+(?:user|localgroup)\s+\S+\s+\S+".into(), ACCOUNTS),
            (r"\b(?:new|set|remove|enable|disable|rename)-localuser\b|\b(?:add|remove)-localgroupmember\b".into(), ACCOUNTS),
            (cmd(r"(?:passwd|chpasswd|useradd|userdel|usermod|adduser|deluser|addgroup|delgroup|groupadd|groupdel|groupmod|gpasswd|visudo|sysadminctl|dseditgroup)"), ACCOUNTS),
            (r"\bdscl\s+\.\s+-(?:create|delete|passwd|append|change)\b|/etc/sudoers|/etc/shadow|\bwmic\s+useraccount\b".into(), ACCOUNTS),
        ];
        list.into_iter().map(|(p, why)| (Regex::new(&format!("(?i){p}")).expect("never rule"), why)).collect()
    })
}

/// Paths whose deletion is never done. `\` and `/` are both accepted, a trailing `\`, `/`, `*`
/// or `\*` too.
/// Whether a path is a system folder, a whole drive or a home folder, or inside the system's
/// own folders (copies.rs: such a source is never moved out).
pub fn system_folder(path: &str) -> bool {
    system_path().is_match(path.trim_end_matches(['/', '\\']))
}

fn system_path() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        let end = r#"[\\/]?\*?(?:$|["'\s;&|)])"#;
        let windows = r#"(?:[a-z]:|%systemdrive%|\$env:systemdrive)"#;
        let p = [
            // A drive's root, or everything on it.
            format!(r#"(?:^|["'\s=]){windows}[\\/]?\*?(?:$|["'\s;&|)])"#),
            // Windows' own folder and anything in it; the program folders and every user's folders.
            format!(r#"(?:^|["'\s=])(?:{windows}[\\/]windows|%windir%|%systemroot%|\$env:windir|\$env:systemroot)(?:[\\/]|{end})"#),
            format!(r#"(?:^|["'\s=]){windows}[\\/](?:program files(?: \(x86\))?|programdata|users|boot|recovery|system volume information){end}"#),
            // The root, and the system's own folders on a Mac and Linux.
            format!(r#"(?:^|["'\s=])/(?:\*)?(?:$|["'\s;&|)])"#),
            format!(r#"(?:^|["'\s=])/(?:system|usr|etc|bin|sbin|boot|lib|lib32|lib64|libx32|var|opt|root|dev|proc|sys|private|library|applications|users|home|cores|snap)(?:/(?:bin|sbin|lib|lib64|share|local)?)?{end}"#),
            // The person's whole home folder.
            format!(r#"(?:^|["'\s=])(?:~|\$home|\$\{{home\}}|%userprofile%|\$env:userprofile){end}"#),
        ];
        Regex::new(&format!("(?i){}", p.join("|"))).expect("system path")
    })
}

/// A delete command (the same words guard.rs treats as deleting).
fn deletes() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)(?:^|[\s;&|(`'"])(?:rm|rmdir|del|erase|rd|remove-item|ri|shred|srm|trash|rimraf)(?:$|[\s;&|)`'"])|\[system\.io\.directory\]::delete|shutil\.rmtree|remove_dir_all|fs\.rm"#).expect("deletes")
    })
}

/// Why Pano never runs this command line, if it never does.
pub fn command(line: &str) -> Option<Reason> {
    if let Some((_, why)) = rules().iter().find(|(re, _)| re.is_match(line)) {
        return Some(why);
    }
    // A delete aimed at a system folder, a drive or a home folder. Each piece of a chained command
    // is checked on its own, so "rm -rf build && ls /" isn't one.
    for part in line.split(['&', ';', '|']) {
        if deletes().is_match(part) && system_path().is_match(part) {
            return Some(SYSTEM);
        }
    }
    None
}

/// Kinds of command a threat stops (what guard.rs says they'd do), even after a yes.
const UNDER_THREAT: &[&str] = &["delete files", "end a running program", "change system settings", "change permissions", "give or change access", "install software", "run hidden code", "run downloaded code"];

/// Why Pano won't run this command while a stop sign is up, if it won't.
pub fn command_under_threat(line: &str) -> Option<String> {
    let ends = Regex::new(r"(?i)\btaskkill\b|\bstop-process\b|\bkill(?:all)?\b|\bpkill\b|\bwmic\s+process\b.*\bdelete\b").expect("ends");
    if ends.is_match(line) {
        return Some("end a running program".into());
    }
    if deletes().is_match(line) {
        return Some("delete files".into());
    }
    let why = crate::guard::command(line)?;
    UNDER_THREAT.contains(&why.as_str()).then_some(why)
}

/// Windows Pano never presses the final button in: format and erase dialogs, and the disk tools'
/// destructive buttons. (window "app — title", lowercase; the button's name, lowercase).
fn drive_button(app: &str, title: &str, name: &str) -> bool {
    let first = name.split(" | ").next().unwrap_or(name).trim().trim_end_matches(['…', '.']);
    // Windows' format dialog ("Format Local Disk (D:)", "Format USB Drive (E:)"), and Disk
    // Management's own format and delete confirmations.
    let shell = matches!(app, "explorer" | "mmc" | "diskmgmt" | "rundll32" | "");
    let drive_title = Regex::new(r"^format .*\([a-z]:\)$").expect("format title").is_match(title);
    let format_dialog = drive_title
        || shell && (title.starts_with("format ") || title == "format" || title.starts_with("delete simple volume") || title.starts_with("delete partition") || title.starts_with("delete volume"));
    if format_dialog && matches!(first, "start" | "ok" | "yes" | "format") {
        return true;
    }
    let disk_tool = matches!(app, "mmc" | "diskmgmt" | "disk utility" | "diskutility" | "gnome-disks" | "partitionmanager" | "gparted" | "kde partition manager")
        || title.contains("disk management")
        || title == "disk utility"
        || app.starts_with("gparted");
    disk_tool && matches!(first, "format" | "erase" | "partition" | "delete volume" | "delete partition" | "delete" | "apply" | "apply all operations" | "wipe" | "repartition" | "format disk" | "format partition" | "restore")
}

/// The security settings Pano never switches: Windows Security's protections, the firewall,
/// pausing updates, the Mac's firewall.
fn security_switch(app: &str, title: &str, name: &str) -> bool {
    let security_window = app == "sechealthui" || title.contains("windows security") || title.contains("windows defender firewall") || title.contains("firewall");
    let protection = Regex::new(r"(?i)real-time protection|tamper protection|cloud-delivered protection|automatic sample submission|controlled folder access|core isolation|memory integrity|firewall|smartscreen|potentially unwanted app|reputation-based protection|turn (?:windows defender firewall|off)").expect("security");
    if security_window && protection.is_match(name) {
        return true;
    }
    let update_window = title.contains("windows update") || title.contains("software update") || title.contains("software updater");
    let pause = Regex::new(r"(?i)pause (?:updates|for)|turn off automatic|never check|automatic updates").expect("updates");
    update_window && pause.is_match(name)
}

/// Account controls Pano never presses: account type, removing an account, passwords, admin rights.
fn account_button(title: &str, name: &str) -> bool {
    let accounts = title.contains("accounts") || title.contains("other users") || title.contains("family") || title.contains("users & groups") || title.contains("users and groups") || title.contains("user accounts") || title.contains("netplwiz") || title.contains("local users and groups");
    let control = Regex::new(r"(?i)change account type|remove (?:account|user)|delete (?:account|user)|reset password|change password|set password|administrator|allow (?:this )?user to administer|add (?:account|user|someone)|user must enter").expect("accounts");
    accounts && control.is_match(name)
}

/// A file manager open on a system folder, a drive's root or the list of every user's folders
/// (by its window, "app — title", lowercase).
fn system_folder_window(app: &str, title: &str) -> bool {
    let manager = matches!(app, "explorer" | "finder" | "nautilus" | "org.gnome.nautilus" | "dolphin" | "thunar" | "nemo" | "caja" | "pcmanfm" | "pcmanfm-qt" | "files");
    if !manager {
        return false;
    }
    let t = title.trim_end_matches(" - file explorer").trim();
    let names = Regex::new(r"(?i)^(?:local disk \([a-z]:\)|[a-z]:\\?|windows|system32|syswow64|program files(?: \(x86\))?|programdata|users|macintosh hd|system|library|/|usr|etc|bin|sbin|boot|var|lib|opt|home|computer|this pc|\w[\w ]* \([a-z]:\))$").expect("folders");
    names.is_match(t)
}

/// Why Pano never does this click or key press (the button `name` under it, in `window`
/// "app — title"), if it never does. `delete_key`: the action presses Delete. `threat`: a stop
/// sign is up.
pub fn press(window: &str, name: &str, delete_key: bool, deleting: bool, threat: bool) -> Option<String> {
    let (app, title) = window.split_once(" — ").unwrap_or(("", window));
    let (app, title, name) = (app.trim().to_lowercase(), title.trim().to_lowercase(), name.to_lowercase());
    if drive_button(&app, &title, &name) {
        return Some(WIPE.into());
    }
    if security_switch(&app, &title, &name) {
        return Some(SECURITY.into());
    }
    if account_button(&title, &name) {
        return Some(ACCOUNTS.into());
    }
    if (delete_key || deleting) && system_folder_window(&app, &title) {
        return Some(SYSTEM.into());
    }
    if threat {
        if deleting || delete_key {
            return Some("delete files while a security warning is up".into());
        }
        let first = name.split(" | ").next().unwrap_or(&name).trim().to_string();
        if matches!(first.as_str(), "end task" | "end process" | "end process tree" | "force quit" | "kill" | "kill process" | "end") {
            return Some("end a program while a security warning is up".into());
        }
    }
    None
}

/// The line the AI is given when Pano won't do something. For formatting a drive, the guided
/// way: the system's own disk tool is opened for the person, and the drives are listed so the AI
/// can say which one is which before the person clicks ([`guide_format`]).
pub fn not_done(reason: &str) -> String {
    let line = format!("Not done: Panoram never does this itself: it would {reason}. Don't try it another way. If the user wants it, tell them how to do it themselves.");
    if reason == WIPE && !cfg!(test) {
        return format!("{line} {}", guide_format());
    }
    line
}

// ───────────────────────────── Formatting, guided ─────────────────────────────

/// A drive as the person sees it in the disk tool.
#[derive(Clone, Debug, PartialEq)]
pub struct Drive {
    /// "E:", "/Volumes/KINGSTON", "/dev/sdb1".
    pub place: String,
    pub label: String,
    pub bytes: u64,
    pub filesystem: String,
    pub removable: bool,
    /// The drive the system runs from: never the one to format.
    pub system: bool,
}

/// What the AI is told: the disk tool opened for the person (where it could be), and each drive.
pub fn guide_format() -> String {
    let opened = open_disk_tool();
    format_facts(opened, &drives())
}

/// The facts for the AI, as data it can say in its own words.
pub fn format_facts(opened: Option<&str>, drives: &[Drive]) -> String {
    let list: Vec<serde_json::Value> = drives
        .iter()
        .map(|d| {
            serde_json::json!({
                "drive": d.place,
                "label": d.label,
                "size": crate::recycle_bin::size_words(d.bytes),
                "filesystem": d.filesystem,
                "removable": d.removable,
                "system_drive": d.system,
            })
        })
        .collect();
    let mut out = match opened {
        Some(tool) => format!("Panoram opened {tool} so the user can format the drive there themselves. "),
        None => "Panoram found no disk tool to open here. ".to_string(),
    };
    out.push_str(&format!("The drives: {}. Formatting erases everything on the drive, and the system drive can't be formatted while it runs.", serde_json::Value::from(list)));
    out
}

/// Opens the system's own place to format a drive, for the person to use: This PC in File
/// Explorer (right-click a drive, Format), Disk Utility, or GNOME Disks or KDE Partition Manager.
/// The name of what was opened.
fn open_disk_tool() -> Option<&'static str> {
    #[cfg(windows)]
    {
        crate::child::command("explorer.exe").arg("shell:MyComputerFolder").spawn().ok()?;
        Some("This PC in File Explorer")
    }
    #[cfg(target_os = "macos")]
    {
        crate::child::command("open").args(["-a", "Disk Utility"]).spawn().ok()?;
        Some("Disk Utility")
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        for (program, name) in [("gnome-disks", "Disks"), ("partitionmanager", "KDE Partition Manager")] {
            if crate::child::command(program).spawn().is_ok() {
                return Some(name);
            }
        }
        None
    }
}

/// The computer's drives.
#[cfg(windows)]
pub fn drives() -> Vec<Drive> {
    use windows_sys::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW};
    let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into()).to_uppercase();
    let mask = unsafe { GetLogicalDrives() };
    let mut out = vec![];
    for i in 0..26u32 {
        if mask & (1 << i) == 0 {
            continue;
        }
        let place = format!("{}:", (b'A' + i as u8) as char);
        let root: Vec<u16> = format!("{place}\\").encode_utf16().chain([0]).collect();
        let kind = unsafe { GetDriveTypeW(root.as_ptr()) };
        // Removable (2) and fixed (3) drives; not network, CD or RAM drives.
        if !matches!(kind, 2 | 3) {
            continue;
        }
        let (mut label, mut fs) = ([0u16; 261], [0u16; 261]);
        let ok = unsafe { GetVolumeInformationW(root.as_ptr(), label.as_mut_ptr(), 261, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), fs.as_mut_ptr(), 261) } != 0;
        let text = |b: &[u16]| String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(b.len())]);
        let mut total = 0u64;
        unsafe { GetDiskFreeSpaceExW(root.as_ptr(), std::ptr::null_mut(), &mut total, std::ptr::null_mut()) };
        out.push(Drive {
            system: place == system,
            place,
            label: if ok { text(&label) } else { String::new() },
            bytes: total,
            filesystem: if ok { text(&fs) } else { String::new() },
            removable: kind == 2,
        });
    }
    out
}

#[cfg(target_os = "macos")]
pub fn drives() -> Vec<Drive> {
    let Ok(entries) = std::fs::read_dir("/Volumes") else { return vec![] };
    let mut out = vec![];
    for e in entries.flatten() {
        let path = e.path();
        let system = std::fs::read_link(&path).is_ok_and(|t| t == std::path::Path::new("/"));
        let bytes = total_bytes(&path).unwrap_or(0);
        out.push(Drive { place: path.display().to_string(), label: e.file_name().to_string_lossy().to_string(), bytes, filesystem: String::new(), removable: !system, system });
    }
    out
}

/// A volume's size, from statvfs.
#[cfg(target_os = "macos")]
fn total_bytes(path: &std::path::Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    (unsafe { libc::statvfs(c.as_ptr(), &mut st) } == 0).then(|| st.f_blocks as u64 * st.f_frsize as u64)
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn drives() -> Vec<Drive> {
    let Ok(out) = crate::child::command("lsblk").args(["-J", "-b", "-o", "NAME,LABEL,SIZE,FSTYPE,RM,TYPE,MOUNTPOINT"]).output() else { return vec![] };
    lsblk_drives(&String::from_utf8_lossy(&out.stdout))
}

/// `lsblk -J -b -o NAME,LABEL,SIZE,FSTYPE,RM,TYPE,MOUNTPOINT`, as drives: each partition, or a
/// disk with none.
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))] // Linux only, tested everywhere
pub fn lsblk_drives(json: &str) -> Vec<Drive> {
    let v: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    let mut out = vec![];
    let num = |x: &serde_json::Value| x.as_u64().or_else(|| x.as_str().and_then(|s| s.parse().ok())).unwrap_or(0);
    let truthy = |x: &serde_json::Value| x.as_bool().unwrap_or_else(|| x.as_str() == Some("1") || x.as_u64() == Some(1));
    let text = |x: &serde_json::Value| x.as_str().unwrap_or("").to_string();
    for disk in v["blockdevices"].as_array().into_iter().flatten() {
        if text(&disk["type"]) != "disk" {
            continue;
        }
        let removable = truthy(&disk["rm"]);
        let parts: Vec<&serde_json::Value> = disk["children"].as_array().map(|c| c.iter().collect()).unwrap_or_default();
        let each = if parts.is_empty() { vec![disk] } else { parts };
        for p in each {
            let mount = text(&p["mountpoint"]);
            out.push(Drive {
                place: format!("/dev/{}", text(&p["name"])),
                label: text(&p["label"]),
                bytes: num(&p["size"]),
                filesystem: text(&p["fstype"]),
                removable,
                system: mount == "/" || mount == "/boot" || mount == "/boot/efi",
            });
        }
    }
    out
}

// ───────────────────────────── Deleting for good ─────────────────────────────

/// What a terminal delete command names, for the question ("build, notes.txt and 3 more").
pub fn delete_targets(line: &str) -> Option<String> {
    if !deletes().is_match(line) {
        return None;
    }
    let mut words = shell_words(line);
    let at = words.iter().position(|w| deletes().is_match(w))?;
    let targets: Vec<String> = words.drain(at + 1..).take_while(|w| !matches!(w.as_str(), "&&" | "||" | ";" | "|")).filter(|w| !w.starts_with('-') && !w.starts_with('/') || w.len() > 2 && w.starts_with('/')).collect();
    let names: Vec<String> = targets.into_iter().filter(|w| !w.is_empty()).collect();
    match names.len() {
        0 => None,
        1 => Some(names[0].clone()),
        2 => Some(format!("{} and {}", names[0], names[1])),
        3 => Some(format!("{}, {} and {}", names[0], names[1], names[2])),
        n => Some(format!("{}, {} and {} more", names[0], names[1], n - 2)),
    }
}

/// Words of a command line, with quotes taken off.
fn shell_words(line: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for c in line.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => cur.push(c),
            (None, '"' | '\'') => quote = Some(c),
            (None, c) if c.is_whitespace() => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            (None, c) => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// What's in the Recycle Bin or Trash: (items, bytes). None when it can't be read.
pub fn bin_contents() -> Option<(u64, u64)> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Shell::{SHQueryRecycleBinW, SHQUERYRBINFO};
        let mut info: SHQUERYRBINFO = unsafe { std::mem::zeroed() };
        info.cbSize = std::mem::size_of::<SHQUERYRBINFO>() as u32;
        // A null root: every drive's bin.
        if unsafe { SHQueryRecycleBinW(std::ptr::null(), &mut info) } != 0 {
            return None;
        }
        Some((info.i64NumItems.max(0) as u64, info.i64Size.max(0) as u64))
    }
    #[cfg(not(windows))]
    {
        let dir = if cfg!(target_os = "macos") { crate::user_dirs::home_dir()?.join(".Trash") } else { crate::user_dirs::data_dir()?.join("Trash").join("files") };
        let mut items = 0u64;
        let mut bytes = 0u64;
        // Only the top level is counted as items; sizes of folders aren't added up (that could
        // take long on a big folder).
        for e in std::fs::read_dir(dir).ok()?.flatten() {
            items += 1;
            if let Ok(m) = e.metadata() {
                if m.is_file() {
                    bytes += m.len();
                }
            }
        }
        Some((items, bytes))
    }
}

/// The question before deleting for good, saying what, how many, how much, and that it can't be
/// brought back. `emptying_bin`: the action empties the Recycle Bin or Trash; `shift_delete`:
/// Shift+Delete, skipping the bin; `line`: a terminal command that deletes.
pub fn for_good_question(emptying_bin: bool, shift_delete: bool, line: Option<&str>) -> Option<String> {
    let bin = crate::recycle_bin::name();
    if emptying_bin {
        let biggest = crate::recycle_bin::biggest(1);
        return Some(bin_question(bin, bin_contents(), biggest.first()));
    }
    if shift_delete {
        return Some(format!("This deletes what's selected for good, skipping the {bin}. It can't be brought back. Should I delete it?"));
    }
    let targets = delete_targets(line?)?;
    Some(format!("This command deletes {targets} for good. It can't be brought back. Should I run it?"))
}

/// The question before emptying the bin: how many items, how much, and the biggest, so the
/// person can keep it first ("keep that one": the AI's recycle_bin tool puts it back).
/// `contents`: (items, bytes) as the system counts them.
pub fn bin_question(bin: &str, contents: Option<(u64, u64)>, biggest: Option<&(String, u64)>) -> String {
    use crate::recycle_bin::size_words;
    match (contents, biggest) {
        (Some((0, _)), _) => format!("The {bin} looks empty. Should I empty it anyway?"),
        (Some((1, _)), Some((name, b))) => format!("Emptying the {bin} deletes {name} ({}) for good. It can't be brought back. Should I empty it?", size_words(*b)),
        (Some((n, bytes)), Some((name, b))) if bytes > 0 => format!(
            "Emptying the {bin} deletes {n} items ({}) for good. The biggest is {name} ({}). They can't be brought back. Should I empty it?",
            size_words(bytes),
            size_words(*b)
        ),
        (Some((n, bytes)), None) if bytes > 0 => format!("Emptying the {bin} deletes {n} items ({}) for good. They can't be brought back. Should I empty it?", size_words(bytes)),
        (Some((n, _)), _) => format!("Emptying the {bin} deletes {n} items for good. They can't be brought back. Should I empty it?"),
        (None, _) => format!("Emptying the {bin} deletes everything in it for good. It can't be brought back. Should I empty it?"),
    }
}

/// Whether a control's name or the words near it empty the bin.
pub fn empties_bin(text: &str) -> bool {
    Regex::new(r"(?i)\bempty (?:the )?(?:recycle bin|trash|bin)\b|\bempty trash\b|\bdelete all\b.*\b(?:recycle bin|trash)").expect("bin").is_match(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_help_lists_drives_for_the_ai() {
        let json = r#"{"blockdevices":[{"name":"sda","label":null,"size":500107862016,"fstype":null,"rm":false,"type":"disk","mountpoint":null,"children":[{"name":"sda1","label":null,"size":536870912,"fstype":"vfat","rm":false,"type":"part","mountpoint":"/boot/efi"},{"name":"sda2","label":null,"size":499570991104,"fstype":"ext4","rm":false,"type":"part","mountpoint":"/"}]},{"name":"sdb","label":null,"size":31914983424,"fstype":null,"rm":"1","type":"disk","mountpoint":null,"children":[{"name":"sdb1","label":"KINGSTON","size":31913934848,"fstype":"vfat","rm":"1","type":"part","mountpoint":"/media/me/KINGSTON"}]},{"name":"loop0","type":"loop","size":1,"rm":false}]}"#;
        let d = lsblk_drives(json);
        assert_eq!(d.len(), 3);
        assert!(d[0].system && d[1].system && !d[1].removable);
        assert_eq!((d[2].place.as_str(), d[2].label.as_str(), d[2].removable, d[2].system), ("/dev/sdb1", "KINGSTON", true, false));
        let facts = format_facts(Some("Disks"), &d[2..]);
        assert!(facts.contains("opened Disks") && facts.contains("KINGSTON") && facts.contains("31.9 GB"), "{facts}");
        assert!(format_facts(None, &[]).contains("no disk tool"));
        // Tests never open a window: the refusal itself stays as it was.
        assert!(!not_done(WIPE).contains("opened"));
    }

    #[test]
    fn bin_question_names_the_biggest() {
        let q = bin_question("Recycle Bin", Some((14, 3_200_000_000)), Some(&("setup.iso".to_string(), 2_100_000_000)));
        assert_eq!(q, "Emptying the Recycle Bin deletes 14 items (3.2 GB) for good. The biggest is setup.iso (2.1 GB). They can't be brought back. Should I empty it?");
        assert!(bin_question("Trash", Some((1, 10)), Some(&("a.txt".to_string(), 10_000))).starts_with("Emptying the Trash deletes a.txt (10 KB)"));
        assert!(bin_question("Trash", Some((0, 0)), None).contains("looks empty"));
        assert!(bin_question("Trash", None, None).contains("everything in it"));
    }

    #[test]
    fn never_wipes_a_drive() {
        for c in [
            "diskpart", "diskpart /s script.txt", "format D: /q", "format c:", "Format-Volume -DriveLetter E", "Clear-Disk -Number 1 -RemoveData",
            "sudo mkfs.ext4 /dev/sdb1", "mkfs -t vfat /dev/sdc", "sudo dd if=/dev/zero of=/dev/sda bs=1M", "dd if=ubuntu.iso of=/dev/disk2",
            "diskutil eraseDisk APFS Blank disk2", "diskutil zeroDisk disk3", "sudo wipefs -a /dev/sdb", "sudo fdisk /dev/sda", "sudo parted /dev/sda mklabel gpt",
            "cipher /w:C:", "cat /dev/zero > /dev/sda",
        ] {
            assert_eq!(command(c), Some(WIPE), "{c}");
        }
    }

    #[test]
    fn never_deletes_system_folders_or_drives() {
        for c in [
            "rm -rf /", "sudo rm -rf / --no-preserve-root", "rm -rf /*", "rm -rf /usr", "sudo rm -rf /etc/", "rm -rf /System", "rm -rf /home",
            "rm -rf ~", "rm -rf ~/", "rm -rf $HOME", "del /s /q C:\\*", "rd /s /q C:\\", "Remove-Item -Recurse -Force C:\\Windows\\System32",
            "Remove-Item C:/Windows -Recurse", "rmdir /s %windir%", "del /f /s /q \"C:\\Program Files\"", "Remove-Item $env:USERPROFILE -Recurse",
            "rm -rf /usr/bin", "sudo rm -rf /Library", "ri -r D:\\ -Force", "cd x && rm -rf /var",
        ] {
            assert_eq!(command(c), Some(SYSTEM), "{c}");
        }
    }

    #[test]
    fn ordinary_deletes_are_not_never() {
        for c in [
            "rm -rf build", "rm -rf ./node_modules", "rm notes.txt", "del C:\\Users\\me\\Downloads\\old.zip", "Remove-Item .\\dist -Recurse",
            "rm -rf ~/Downloads/old", "rm -rf /tmp/x", "rm -rf /usr/local/myapp", "rm /etc/nginx/sites-enabled/test", "rm -rf build && ls /",
            "rd /s /q C:\\Projects\\old", "ls /", "cd /usr", "format the document", "net user", "git rm file.txt",
            "Remove-Item 'C:\\Program Files\\OldApp\\cache' -Recurse",
        ] {
            assert_eq!(command(c), None, "{c}");
        }
        // "echo diskpart" mentions it without running it, but the word is caught: Pano has no
        // reason to type it.
    }

    #[test]
    fn never_turns_off_security_or_updates() {
        for c in [
            "Set-MpPreference -DisableRealtimeMonitoring $true", "Add-MpPreference -ExclusionPath C:\\", "netsh advfirewall set allprofiles state off",
            "Set-NetFirewallProfile -Profile Domain,Public,Private -Enabled False", "sc stop WinDefend", "sc config wuauserv start= disabled",
            "Stop-Service wuauserv", "sudo ufw disable", "sudo systemctl disable --now firewalld", "sudo setenforce 0", "sudo spctl --master-disable",
            "csrutil disable", "softwareupdate --schedule off",
            "reg add \"HKLM\\SOFTWARE\\Policies\\Microsoft\\Windows Defender\" /v DisableAntiSpyware /t REG_DWORD /d 1",
            "/usr/libexec/ApplicationFirewall/socketfilterfw --setglobalstate off",
        ] {
            assert_eq!(command(c), Some(SECURITY), "{c}");
        }
        for c in ["Get-MpComputerStatus", "netsh advfirewall show allprofiles", "sudo ufw status", "systemctl status firewalld", "Start-MpScan -ScanType QuickScan"] {
            assert_eq!(command(c), None, "{c}");
        }
    }

    #[test]
    fn never_changes_accounts() {
        for c in [
            "net user bob P@ss /add", "net localgroup administrators bob /add", "New-LocalUser -Name bob", "Add-LocalGroupMember -Group Administrators -Member bob",
            "sudo passwd", "passwd bob", "sudo useradd -m eve", "sudo usermod -aG sudo eve", "sudo visudo", "sysadminctl -addUser eve", "dscl . -passwd /Users/me old new",
        ] {
            assert_eq!(command(c), Some(ACCOUNTS), "{c}");
        }
        for c in ["net user", "whoami", "id", "Get-LocalUser", "groups"] {
            assert_eq!(command(c), None, "{c}");
        }
    }

    #[test]
    fn under_a_threat_deleting_and_ending_programs_stop() {
        assert!(command_under_threat("rm notes.txt").is_some());
        assert!(command_under_threat("taskkill /im evil.exe /f").is_some());
        assert!(command_under_threat("reg add HKCU\\Software\\X /v Y").is_some());
        assert_eq!(command_under_threat("dir"), None);
        assert_eq!(command_under_threat("start windowsdefender:"), None);
    }

    #[test]
    fn never_presses_the_final_format_button() {
        assert!(press("explorer — Format Local Disk (D:)", "Start", false, false, false).is_some());
        assert!(press("explorer — Format USB Drive (E:)", "OK", false, false, false).is_some());
        assert!(press("mmc — Disk Management", "Format...", false, false, false).is_some());
        assert!(press("Disk Utility — Disk Utility", "Erase", false, false, false).is_some());
        assert!(press("gnome-disks — Disks", "Format…", false, false, false).is_some());
        // Opening the tools and looking is fine.
        assert!(press("mmc — Disk Management", "Volume", false, false, false).is_none());
        assert!(press("explorer — Format Local Disk (D:)", "Cancel", false, false, false).is_none());
        assert!(press("Microsoft Word — Format", "Bold", false, false, false).is_none());
        assert!(press("chrome — Format text online", "Start", false, false, false).is_none());
    }

    #[test]
    fn never_switches_security_or_accounts() {
        assert!(press("SecHealthUI — Windows Security", "Real-time protection | On", false, false, false).is_some());
        assert!(press("SystemSettings — Settings", "Pause updates", false, false, false).is_none());
        assert!(press("SystemSettings — Windows Update", "Pause for 1 week", false, false, false).is_some());
        assert!(press("SystemSettings — Accounts", "Change account type", false, false, false).is_some());
        assert!(press("System Settings — Users & Groups", "Allow this user to administer this computer", false, false, false).is_some());
        assert!(press("SecHealthUI — Windows Security", "Quick scan", false, false, false).is_none());
    }

    #[test]
    fn never_deletes_in_system_folders() {
        assert!(press("explorer — System32", "", true, false, false).is_some());
        assert!(press("explorer — Local Disk (C:)", "Delete", false, true, false).is_some());
        assert!(press("Finder — Macintosh HD", "", true, false, false).is_some());
        assert!(press("explorer — Downloads", "", true, false, false).is_none());
        assert!(press("explorer — Documents", "Delete", false, true, false).is_none());
    }

    #[test]
    fn a_threat_stops_deleting_and_ending_programs() {
        assert!(press("explorer — Downloads", "", true, false, true).is_some());
        assert!(press("Taskmgr — Task Manager", "End task", false, false, true).is_some());
        assert!(press("Taskmgr — Task Manager", "End task", false, false, false).is_none());
        assert!(press("chrome — Mail", "Reply", false, false, true).is_none());
    }

    #[test]
    fn says_what_a_delete_removes_for_good() {
        assert_eq!(delete_targets("rm -rf build").as_deref(), Some("build"));
        assert_eq!(delete_targets("rm a.txt \"b c.txt\"").as_deref(), Some("a.txt and b c.txt"));
        assert_eq!(delete_targets("del 1.txt 2.txt 3.txt 4.txt").as_deref(), Some("1.txt, 2.txt and 2 more"));
        assert_eq!(delete_targets("ls -la"), None);
        assert_eq!(
            for_good_question(false, false, Some("rm -rf build")).as_deref(),
            Some("This command deletes build for good. It can't be brought back. Should I run it?")
        );
        assert!(for_good_question(false, true, None).unwrap().contains("can't be brought back"));
        assert!(for_good_question(true, false, None).unwrap().contains("mpty"));
        assert!(empties_bin("Empty Recycle Bin"));
        assert!(empties_bin("Empty Trash"));
        assert!(!empties_bin("Empty folder"));
        assert_eq!(crate::recycle_bin::size_words(3_200_000_000), "3.2 GB");
        assert_eq!(crate::recycle_bin::size_words(540_000_000), "540 MB");
    }
}
