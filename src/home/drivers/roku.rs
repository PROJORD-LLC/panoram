//! Roku TVs and players, through Roku's External Control Protocol (HTTP port 8060). No pairing.

use super::super::discover::{agent, xml_tag};
use super::super::{Action, Device};
use super::{http_text, local};
use anyhow::{bail, Result};

/// The name the person gave it, or its model's.
pub fn name(host: &str) -> Option<String> {
    local(host).ok()?;
    let mut r = agent(2).get(&format!("http://{host}:8060/query/device-info")).call().ok()?;
    let xml = r.body_mut().with_config().limit(64 * 1024).read_to_string().ok()?;
    xml_tag(&xml, "user-device-name").or_else(|| xml_tag(&xml, "friendly-device-name")).or_else(|| xml_tag(&xml, "model-name"))
}

/// A remote's button, as Roku names it.
pub fn key(said: &str) -> String {
    let s = said.trim().to_lowercase().replace(['-', '_'], " ");
    let known = match s.as_str() {
        "home" => "Home",
        "back" => "Back",
        "up" => "Up",
        "down" => "Down",
        "left" => "Left",
        "right" => "Right",
        "select" | "ok" | "enter" => "Select",
        "power" => "Power",
        "power on" | "on" => "PowerOn",
        "power off" | "off" => "PowerOff",
        "play" | "pause" | "play pause" => "Play",
        "rewind" | "rev" => "Rev",
        "fast forward" | "forward" | "fwd" => "Fwd",
        "replay" | "instant replay" => "InstantReplay",
        "info" | "options" | "star" => "Info",
        "search" => "Search",
        "volume up" => "VolumeUp",
        "volume down" => "VolumeDown",
        "mute" => "VolumeMute",
        "channel up" => "ChannelUp",
        "channel down" => "ChannelDown",
        "input tuner" | "tv" | "antenna" => "InputTuner",
        "input av1" | "av" => "InputAV1",
        _ => "",
    };
    if !known.is_empty() {
        return known.to_string();
    }
    // "input hdmi 2", "hdmi2"
    let compact = s.replace(' ', "");
    if let Some(n) = compact.strip_prefix("inputhdmi").or_else(|| compact.strip_prefix("hdmi")) {
        if n.chars().all(|c| c.is_ascii_digit()) && !n.is_empty() {
            return format!("InputHDMI{n}");
        }
    }
    // Anything else as Roku spells keys.
    s.split_whitespace().map(|w| { let mut c = w.chars(); c.next().map(|f| f.to_uppercase().chain(c).collect::<String>()).unwrap_or_default() }).collect()
}

pub fn act(d: &Device, a: &Action) -> Result<()> {
    let k = match a {
        Action::On => "PowerOn".to_string(),
        Action::Off => "PowerOff".to_string(),
        Action::Play | Action::Pause => "Play".to_string(),
        Action::Next => "Fwd".to_string(),
        Action::Previous => "Rev".to_string(),
        Action::Mute(_) => "VolumeMute".to_string(),
        Action::Press(b) => key(b),
        Action::Volume(_) => bail!("A Roku's volume can only go a step up or down: use press with volume up or volume down"),
        _ => return Err(super::cannot(d, a)),
    };
    let (s, _) = http_text(d, "POST", &format!("/keypress/{k}"), Some(String::new()), None)?;
    if s == 403 {
        bail!("{} turned it down: its setting for control by mobile apps is off. Tell the user to turn it on in the Roku's settings", d.name);
    }
    if s >= 400 {
        bail!("{} didn't take the {k} button", d.name);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys() {
        assert_eq!(key("home"), "Home");
        assert_eq!(key("OK"), "Select");
        assert_eq!(key("input HDMI 2"), "InputHDMI2");
        assert_eq!(key("hdmi1"), "InputHDMI1");
        assert_eq!(key("volume up"), "VolumeUp");
        assert_eq!(key("find remote"), "FindRemote");
    }
}
