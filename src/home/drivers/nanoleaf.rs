//! Nanoleaf panels, through their HTTP API on the network. Pairing needs the power button held.

use super::super::{color, key_of, Action, Device};
use super::http;
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(40);

pub fn pair(d: &Device, say: &dyn Fn(&str)) -> Result<String> {
    say("Hold the power button on your Nanoleaf for about 6 seconds, until its lights flash.");
    let end = Instant::now() + WAIT;
    while Instant::now() < end {
        let (s, v) = http(d, "POST", "/api/v1/new", None)?;
        if s == 200 {
            if let Some(t) = v["auth_token"].as_str() {
                return Ok(t.to_string());
            }
        }
        std::thread::sleep(Duration::from_millis(1500));
    }
    bail!("The Nanoleaf's power button wasn't held, so it isn't connected. Tell the user they can try again.")
}

fn base(d: &Device) -> Result<String> {
    let t = key_of(&d.id).ok_or_else(|| anyhow!("{} needs connecting again (its key is missing from this computer)", d.name))?;
    Ok(format!("/api/v1/{t}"))
}

fn get(d: &Device, path: &str) -> Result<Value> {
    let (s, v) = http(d, "GET", &format!("{}{path}", base(d)?), None)?;
    if s == 401 || s == 403 {
        bail!("The Nanoleaf no longer knows Panoram: {} needs connecting again", d.name);
    }
    Ok(v)
}

pub fn name(d: &Device) -> Result<String> {
    get(d, "/")?["name"].as_str().map(String::from).ok_or_else(|| anyhow!("no name"))
}

pub fn state(d: &Device) -> Result<String> {
    let v = get(d, "/state")?;
    Ok(if v["on"]["value"].as_bool() == Some(true) { format!("on, brightness {}%", v["brightness"]["value"].as_i64().unwrap_or(0)) } else { "off".into() })
}

pub fn body(a: &Action) -> Option<Value> {
    Some(match a {
        Action::On => json!({ "on": { "value": true } }),
        Action::Off | Action::Brightness(0) => json!({ "on": { "value": false } }),
        Action::Brightness(p) => json!({ "on": { "value": true }, "brightness": { "value": p } }),
        Action::Color(c) => {
            let (h, s, _) = color::hsv(*c);
            json!({ "on": { "value": true }, "hue": { "value": h.round() as u32 }, "sat": { "value": (s * 100.0).round() as u32 } })
        }
        Action::Temperature(k) => json!({ "on": { "value": true }, "ct": { "value": (*k).clamp(1200, 6500) } }),
        _ => return None,
    })
}

pub fn act(d: &Device, a: &Action) -> Result<()> {
    let b = body(a).ok_or_else(|| super::cannot(d, a))?;
    let (s, _) = http(d, "PUT", &format!("{}/state", base(d)?), Some(&b))?;
    if s >= 400 {
        bail!("{} didn't take that", d.name);
    }
    Ok(())
}
