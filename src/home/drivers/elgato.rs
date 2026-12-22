//! Elgato Key Lights and Light Strips, through their HTTP API on port 9123. No pairing.

use super::super::{color, Action, Device};
use super::http;
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};

pub fn name(d: &Device) -> Result<String> {
    let (_, v) = http(d, "GET", "/elgato/accessory-info", None)?;
    v["displayName"].as_str().filter(|n| !n.is_empty()).or(v["productName"].as_str()).map(String::from).ok_or_else(|| anyhow!("no name"))
}

pub fn state(d: &Device) -> Result<String> {
    let (_, v) = http(d, "GET", "/elgato/lights", None)?;
    let l = &v["lights"][0];
    Ok(if l["on"].as_i64() == Some(1) { format!("on, brightness {}%", l["brightness"].as_i64().unwrap_or(0)) } else { "off".into() })
}

pub fn light(a: &Action) -> Option<Value> {
    Some(match a {
        Action::On => json!({ "on": 1 }),
        Action::Off | Action::Brightness(0) => json!({ "on": 0 }),
        Action::Brightness(p) => json!({ "on": 1, "brightness": p }),
        // Its temperature is in its own units: mireds, 143 (cool) to 344 (warm).
        Action::Temperature(k) => json!({ "on": 1, "temperature": (1_000_000 / (*k).max(1)).clamp(143, 344) }),
        Action::Color(c) => {
            let (h, s, _) = color::hsv(*c);
            json!({ "on": 1, "hue": h.round(), "saturation": (s * 100.0).round() })
        }
        _ => return None,
    })
}

pub fn act(d: &Device, a: &Action) -> Result<()> {
    let l = light(a).ok_or_else(|| super::cannot(d, a))?;
    let (s, _) = http(d, "PUT", "/elgato/lights", Some(&json!({ "numberOfLights": 1, "lights": [l] })))?;
    if s >= 400 {
        bail!("{} didn't take that", d.name);
    }
    Ok(())
}
