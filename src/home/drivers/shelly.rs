//! Shelly switches, plugs, dimmers and covers, through their own HTTP API: the RPC of the second
//! generation and later, or the first generation's paths. No pairing (unless a password is set).

use super::super::{Action, Device, Part};
use super::http;
use anyhow::{bail, Result};
use serde_json::{json, Value};

fn first_gen(d: &Device) -> bool {
    d.extra == "1"
}

fn checked(d: &Device, status: u16, v: Value) -> Result<Value> {
    if status == 401 {
        bail!("{} has a password set in its settings, and Panoram can't use password-protected Shelly devices yet", d.name);
    }
    if status >= 400 {
        bail!("{} said: {}", d.name, v["message"].as_str().or(v["error"]["message"].as_str()).unwrap_or("it didn't work"));
    }
    Ok(v)
}

fn rpc(d: &Device, method: &str, params: Value) -> Result<Value> {
    let (s, v) = http(d, "POST", "/rpc", Some(&json!({ "id": 1, "method": method, "params": params })))?;
    let v = checked(d, s, v)?;
    if let Some(e) = v["error"]["message"].as_str() {
        bail!("{} said: {e}", d.name);
    }
    Ok(v["result"].clone())
}

fn get(d: &Device, path: &str) -> Result<Value> {
    let (s, v) = http(d, "GET", path, None)?;
    checked(d, s, v)
}

pub fn name(d: &Device) -> Result<Option<String>> {
    Ok(if first_gen(d) { get(d, "/settings")?["name"].as_str().map(String::from) } else { rpc(d, "Shelly.GetDeviceInfo", json!({}))?["name"].as_str().map(String::from) })
}

/// The kinds of part a second-generation Shelly has, and what Panoram calls them.
const KINDS: &[(&str, &str)] = &[("switch", "switch"), ("light", "light"), ("rgb", "light"), ("rgbw", "light"), ("cover", "cover")];

pub fn parts(d: &Device) -> Result<Vec<Part>> {
    let mut out = Vec::new();
    if first_gen(d) {
        let s = get(d, "/settings")?;
        for (list, kind, path) in [("relays", "switch", "relay"), ("lights", "light", "light"), ("rollers", "cover", "roller")] {
            let items = s[list].as_array().cloned().unwrap_or_default();
            for (i, r) in items.iter().enumerate() {
                let n = r["name"].as_str().filter(|n| !n.is_empty()).map(String::from).unwrap_or_else(|| if items.len() == 1 { d.name.clone() } else { format!("{} {}", d.name, i + 1) });
                out.push(Part { name: n, kind, key: format!("{path}/{i}") });
            }
        }
        return Ok(out);
    }
    let config = rpc(d, "Shelly.GetConfig", json!({}))?;
    let mut keys: Vec<(&str, &str, String)> = Vec::new();
    for (k, _) in config.as_object().into_iter().flatten() {
        if let Some((kind, _)) = k.split_once(':') {
            if let Some((_, what)) = KINDS.iter().find(|(x, _)| *x == kind) {
                keys.push((kind, what, k.clone()));
            }
        }
    }
    keys.sort_by(|a, b| a.2.cmp(&b.2));
    let single = keys.len() == 1;
    for (_, what, k) in keys {
        let n = config[&k]["name"].as_str().filter(|n| !n.is_empty()).map(String::from).unwrap_or_else(|| if single { d.name.clone() } else { format!("{} {}", d.name, k.replace(':', " ")) });
        out.push(Part { name: n, kind: what, key: k });
    }
    Ok(out)
}

pub fn state(d: &Device) -> Result<String> {
    let parts = parts(d)?;
    let s = if first_gen(d) { get(d, "/status")? } else { rpc(d, "Shelly.GetStatus", json!({}))? };
    let mut out = Vec::new();
    for p in parts {
        let v = if first_gen(d) {
            let (path, i) = p.key.split_once('/').unwrap_or(("relay", "0"));
            let list = match path { "relay" => "relays", "light" => "lights", _ => "rollers" };
            s[list][i.parse::<usize>().unwrap_or(0)].clone()
        } else {
            s[&p.key].clone()
        };
        let word = match (v["output"].as_bool().or(v["ison"].as_bool()), v["state"].as_str()) {
            (Some(true), _) => "on".to_string(),
            (Some(false), _) => "off".to_string(),
            (None, Some(st)) => st.to_string(),
            _ => continue,
        };
        out.push(format!("{} {word}", p.name));
    }
    Ok(out.join(", "))
}

pub fn act(d: &Device, key: &str, a: &Action) -> Result<()> {
    let key = if key.is_empty() { parts(d)?.first().map(|p| p.key.clone()).unwrap_or_default() } else { key.to_string() };
    if first_gen(d) {
        let path = match a {
            Action::On => format!("/{key}?turn=on"),
            Action::Off | Action::Brightness(0) => format!("/{key}?turn=off"),
            Action::Brightness(p) if key.starts_with("light") => format!("/{key}?turn=on&brightness={p}"),
            Action::Brightness(p) if key.starts_with("roller") => format!("/{key}?go=to_pos&roller_pos={p}"),
            Action::Open if key.starts_with("roller") => format!("/{key}?go=open"),
            Action::Close if key.starts_with("roller") => format!("/{key}?go=close"),
            Action::Stop if key.starts_with("roller") => format!("/{key}?go=stop"),
            _ => return Err(super::cannot(d, a)),
        };
        get(d, &path)?;
        return Ok(());
    }
    let (kind, id) = key.split_once(':').unwrap_or(("switch", "0"));
    let id: u32 = id.parse().unwrap_or(0);
    let (method, params) = match (kind, a) {
        ("cover", Action::Open | Action::On) => ("Cover.Open", json!({ "id": id })),
        ("cover", Action::Close | Action::Off) => ("Cover.Close", json!({ "id": id })),
        ("cover", Action::Stop) => ("Cover.Stop", json!({ "id": id })),
        ("cover", Action::Brightness(p)) => ("Cover.GoToPosition", json!({ "id": id, "pos": p })),
        ("switch", Action::On) => ("Switch.Set", json!({ "id": id, "on": true })),
        ("switch", Action::Off) => ("Switch.Set", json!({ "id": id, "on": false })),
        ("light", Action::On) => ("Light.Set", json!({ "id": id, "on": true })),
        ("light", Action::Off | Action::Brightness(0)) => ("Light.Set", json!({ "id": id, "on": false })),
        ("light", Action::Brightness(p)) => ("Light.Set", json!({ "id": id, "on": true, "brightness": p })),
        ("rgb" | "rgbw", Action::On) => (if kind == "rgb" { "RGB.Set" } else { "RGBW.Set" }, json!({ "id": id, "on": true })),
        ("rgb" | "rgbw", Action::Off | Action::Brightness(0)) => (if kind == "rgb" { "RGB.Set" } else { "RGBW.Set" }, json!({ "id": id, "on": false })),
        ("rgb" | "rgbw", Action::Brightness(p)) => (if kind == "rgb" { "RGB.Set" } else { "RGBW.Set" }, json!({ "id": id, "on": true, "brightness": p })),
        ("rgb" | "rgbw", Action::Color(c)) => (if kind == "rgb" { "RGB.Set" } else { "RGBW.Set" }, json!({ "id": id, "on": true, "rgb": c })),
        _ => return Err(super::cannot(d, a)),
    };
    rpc(d, method, params).map(|_| ())
}
