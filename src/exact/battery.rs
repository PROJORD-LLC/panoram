//! The battery's level and whether it's charging, read from the system: Windows'
//! GetSystemPowerStatus, macOS's `pmset -g batt`, Linux's /sys/class/power_supply.

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Power {
    /// No battery: a desktop, or one the system doesn't report.
    NoBattery,
    Battery {
        /// 0 to 100.
        percent: u8,
        charging: bool,
        /// Plugged in (charging, or full and holding).
        plugged: bool,
    },
}

/// The battery now, or None when the system can't say.
pub fn read() -> Option<Power> {
    os::read()
}

#[cfg(windows)]
mod os {
    use super::Power;
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

    pub fn read() -> Option<Power> {
        let mut s: SYSTEM_POWER_STATUS = unsafe { std::mem::zeroed() };
        // SAFETY: `s` is a valid, writable SYSTEM_POWER_STATUS.
        if unsafe { GetSystemPowerStatus(&mut s) } == 0 {
            return None;
        }
        super::from_windows(s.ACLineStatus, s.BatteryFlag, s.BatteryLifePercent)
    }
}

/// Windows' power status fields: AC line (1 plugged in), battery flags (8 charging, 128 no
/// battery, 255 unknown), percent (255 unknown).
#[cfg_attr(not(windows), allow(dead_code))]
fn from_windows(ac: u8, flags: u8, percent: u8) -> Option<Power> {
    if flags == 255 {
        return None;
    }
    if flags & 128 != 0 {
        return Some(Power::NoBattery);
    }
    if percent > 100 {
        return None;
    }
    Some(Power::Battery { percent, charging: flags & 8 != 0, plugged: ac == 1 })
}

#[cfg(target_os = "macos")]
mod os {
    use super::Power;

    pub fn read() -> Option<Power> {
        let out = std::process::Command::new("/usr/bin/pmset").args(["-g", "batt"]).output().ok()?;
        super::from_pmset(&String::from_utf8_lossy(&out.stdout))
    }
}

/// `pmset -g batt`: "Now drawing from 'AC Power'" and a line like " -InternalBattery-0 (id=…)
/// 85%; charging; 1:02 remaining present: true". No battery line: no battery.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn from_pmset(text: &str) -> Option<Power> {
    let plugged = text.contains("'AC Power'");
    let Some(line) = text.lines().find(|l| l.contains("InternalBattery")) else {
        return text.contains("Now drawing from").then_some(Power::NoBattery);
    };
    let pct_at = line.find('%')?;
    let start = line[..pct_at].rfind(|c: char| !c.is_ascii_digit()).map_or(0, |i| i + 1);
    let percent: u8 = line[start..pct_at].parse().ok().filter(|p| *p <= 100)?;
    let state = line[pct_at + 1..].split(';').nth(1).unwrap_or("").trim();
    let charging = state == "charging" || state == "finishing charge";
    Some(Power::Battery { percent, charging, plugged: plugged || charging })
}

#[cfg(all(unix, not(target_os = "macos")))]
mod os {
    use super::Power;

    pub fn read() -> Option<Power> {
        let dir = std::fs::read_dir("/sys/class/power_supply").ok()?;
        let mut online = false;
        let mut battery = None;
        for e in dir.flatten() {
            let p = e.path();
            let get = |f: &str| std::fs::read_to_string(p.join(f)).map(|s| s.trim().to_string()).unwrap_or_default();
            match get("type").as_str() {
                "Mains" | "USB" => online |= get("online") == "1",
                // A mouse's or headphones' battery has scope "Device": not the computer's.
                "Battery" if get("scope") != "Device" && battery.is_none() => battery = Some((get("capacity"), get("status"))),
                _ => {}
            }
        }
        super::from_sysfs(battery, online)
    }
}

/// Linux's battery (capacity, status), and whether mains power is online.
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
fn from_sysfs(battery: Option<(String, String)>, online: bool) -> Option<Power> {
    let Some((capacity, status)) = battery else { return Some(Power::NoBattery) };
    let percent: u8 = capacity.parse().ok().filter(|p| *p <= 100)?;
    let charging = status == "Charging";
    Some(Power::Battery { percent, charging, plugged: online || charging || status == "Full" || status == "Not charging" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_system_read_the_same_way() {
        assert_eq!(from_windows(1, 8, 64), Some(Power::Battery { percent: 64, charging: true, plugged: true }));
        assert_eq!(from_windows(0, 1, 90), Some(Power::Battery { percent: 90, charging: false, plugged: false }));
        assert_eq!(from_windows(1, 128, 255), Some(Power::NoBattery));
        assert_eq!(from_windows(1, 255, 255), None);
        let mac = "Now drawing from 'AC Power'\n -InternalBattery-0 (id=1234)\t85%; charging; 1:02 remaining present: true\n";
        assert_eq!(from_pmset(mac), Some(Power::Battery { percent: 85, charging: true, plugged: true }));
        let mac = "Now drawing from 'Battery Power'\n -InternalBattery-0 (id=1234)\t42%; discharging; 3:10 remaining present: true\n";
        assert_eq!(from_pmset(mac), Some(Power::Battery { percent: 42, charging: false, plugged: false }));
        let mac = "Now drawing from 'AC Power'\n -InternalBattery-0 (id=1234)\t100%; charged; 0:00 remaining present: true\n";
        assert_eq!(from_pmset(mac), Some(Power::Battery { percent: 100, charging: false, plugged: true }));
        assert_eq!(from_pmset("Now drawing from 'AC Power'\n"), Some(Power::NoBattery));
        assert_eq!(from_sysfs(Some(("57".into(), "Discharging".into())), false), Some(Power::Battery { percent: 57, charging: false, plugged: false }));
        assert_eq!(from_sysfs(Some(("100".into(), "Full".into())), true), Some(Power::Battery { percent: 100, charging: false, plugged: true }));
        assert_eq!(from_sysfs(None, true), Some(Power::NoBattery));
        // Whatever this computer has, reading it doesn't fail or hang.
        let _ = read();
    }
}
