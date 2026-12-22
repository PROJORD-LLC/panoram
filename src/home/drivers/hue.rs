//! Philips Hue, through the bridge's API on the network. Pairing needs the bridge's button.

use super::super::{color, key_of, Action, Device, Part};
use super::http;
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// How long Panoram waits for the button.
const WAIT: Duration = Duration::from_secs(30);

pub fn pair(d: &Device, say: &dyn Fn(&str)) -> Result<String> {
    say("Press the round button on your Hue bridge.");
    let end = Instant::now() + WAIT;
    while Instant::now() < end {
        let (_, v) = http(d, "POST", "/api", Some(&json!({ "devicetype": "panoram#computer" })))?;
        if let Some(user) = v[0]["success"]["username"].as_str() {
            return Ok(user.to_string());
        }
        // 101: the button hasn't been pressed yet.
        if v[0]["error"]["type"].as_i64() != Some(101) {
            bail!("The Hue bridge said: {}", v[0]["error"]["description"].as_str().unwrap_or("something unexpected"));
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    bail!("The Hue bridge's button wasn't pressed within 30 seconds, so it isn't connected. Tell the user they can try again.")
}

fn base(d: &Device) -> Result<String> {
    let key = key_of(&d.id).ok_or_else(|| anyhow!("{} needs connecting again (its key is missing from this computer)", d.name))?;
    Ok(format!("/api/{key}"))
}

fn get(d: &Device, path: &str) -> Result<Value> {
    let (_, v) = http(d, "GET", &format!("{}{path}", base(d)?), None)?;
    if v[0]["error"]["type"].as_i64() == Some(1) {
        bail!("The Hue bridge no longer knows Panoram: {} needs connecting again", d.name);
    }
    Ok(v)
}

pub fn name(d: &Device) -> Result<String> {
    get(d, "/config")?["name"].as_str().map(String::from).ok_or_else(|| anyhow!("no name"))
}

pub fn parts(d: &Device) -> Result<Vec<Part>> {
    let mut out = Vec::new();
    let groups = get(d, "/groups")?;
    for (id, g) in groups.as_object().into_iter().flatten() {
        if matches!(g["type"].as_str(), Some("Room") | Some("Zone")) {
            out.push(Part { name: g["name"].as_str().unwrap_or("Room").to_string(), kind: "room", key: format!("groups/{id}") });
        }
    }
    let lights = get(d, "/lights")?;
    for (id, l) in lights.as_object().into_iter().flatten() {
        out.push(Part { name: l["name"].as_str().unwrap_or("Light").to_string(), kind: "light", key: format!("lights/{id}") });
    }
    Ok(out)
}

pub fn state(d: &Device) -> Result<String> {
    let groups = get(d, "/groups")?;
    let rooms: Vec<String> = groups
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, g)| g["type"].as_str() == Some("Room"))
        .map(|(_, g)| format!("{} {}", g["name"].as_str().unwrap_or("Room"), if g["state"]["any_on"].as_bool() == Some(true) { "on" } else { "off" }))
        .collect();
    Ok(rooms.join(", "))
}

/// What the bridge takes for an action.
pub fn body(a: &Action) -> Option<Value> {
    Some(match a {
        Action::On => json!({ "on": true }),
        Action::Off => json!({ "on": false }),
        Action::Brightness(0) => json!({ "on": false }),
        Action::Brightness(p) => json!({ "on": true, "bri": ((*p as u32 * 254 + 50) / 100).clamp(1, 254) }),
        Action::Color(c) => {
            let (x, y) = color::xy(*c);
            json!({ "on": true, "xy": [(x * 10000.0).round() / 10000.0, (y * 10000.0).round() / 10000.0] })
        }
        Action::Temperature(k) => json!({ "on": true, "ct": (1_000_000 / (*k).max(1)).clamp(153, 500) }),
        _ => return None,
    })
}

pub fn act(d: &Device, key: &str, a: &Action) -> Result<()> {
    let b = body(a).ok_or_else(|| super::cannot(d, a))?;
    let path = match key {
        k if k.starts_with("lights/") => format!("{}/{k}/state", base(d)?),
        k if k.starts_with("groups/") => format!("{}/{k}/action", base(d)?),
        _ => format!("{}/groups/0/action", base(d)?),
    };
    let (_, v) = http(d, "PUT", &path, Some(&b))?;
    if let Some(e) = v.as_array().into_iter().flatten().find_map(|r| r["error"]["description"].as_str()) {
        bail!("The Hue bridge said: {e}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bodies() {
        assert_eq!(body(&Action::Brightness(100)).unwrap(), json!({ "on": true, "bri": 254 }));
        assert_eq!(body(&Action::Brightness(1)).unwrap(), json!({ "on": true, "bri": 3 }));
        assert_eq!(body(&Action::Brightness(0)).unwrap(), json!({ "on": false }));
        assert_eq!(body(&Action::Temperature(2700)).unwrap(), json!({ "on": true, "ct": 370 }));
        assert_eq!(body(&Action::Temperature(9000)).unwrap()["ct"], 153);
        assert!(body(&Action::Play).is_none());
    }
}
