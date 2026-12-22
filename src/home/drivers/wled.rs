//! WLED light strips, through their JSON API. No pairing.

use super::super::{Action, Device};
use super::http;
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};

pub fn name(d: &Device) -> Result<String> {
    let (_, v) = http(d, "GET", "/json/info", None)?;
    v["name"].as_str().map(String::from).ok_or_else(|| anyhow!("no name"))
}

pub fn state(d: &Device) -> Result<String> {
    let (_, v) = http(d, "GET", "/json/state", None)?;
    Ok(if v["on"].as_bool() == Some(true) { format!("on, brightness {}%", v["bri"].as_u64().unwrap_or(0) * 100 / 255) } else { "off".into() })
}

/// A white of `k` kelvin as red, green and blue (Tanner Helland's fit), for strips without white.
pub fn kelvin_rgb(k: u32) -> [u8; 3] {
    let t = k.clamp(1000, 40000) as f64 / 100.0;
    let r = if t <= 66.0 { 255.0 } else { 329.698727446 * (t - 60.0).powf(-0.1332047592) };
    let g = if t <= 66.0 { 99.4708025861 * t.ln() - 161.1195681661 } else { 288.1221695283 * (t - 60.0).powf(-0.0755148492) };
    let b = if t >= 66.0 { 255.0 } else if t <= 19.0 { 0.0 } else { 138.5177312231 * (t - 10.0).ln() - 305.0447927307 };
    [r, g, b].map(|v| v.clamp(0.0, 255.0).round() as u8)
}

pub fn body(a: &Action) -> Option<Value> {
    Some(match a {
        Action::On => json!({ "on": true }),
        Action::Off | Action::Brightness(0) => json!({ "on": false }),
        Action::Brightness(p) => json!({ "on": true, "bri": (*p as u32 * 255 / 100).max(1) }),
        Action::Color(c) => json!({ "on": true, "seg": [{ "col": [c] }] }),
        Action::Temperature(k) => json!({ "on": true, "seg": [{ "col": [kelvin_rgb(*k)] }] }),
        _ => return None,
    })
}

pub fn act(d: &Device, a: &Action) -> Result<()> {
    let b = body(a).ok_or_else(|| super::cannot(d, a))?;
    let (s, _) = http(d, "POST", "/json/state", Some(&b))?;
    if s >= 400 {
        bail!("{} didn't take that", d.name);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whites() {
        let warm = kelvin_rgb(2700);
        assert_eq!(warm[0], 255);
        assert!(warm[2] < 200, "warm white has little blue: {warm:?}");
        assert_eq!(kelvin_rgb(6600), [255, 255, 255]);
    }
}
