//! WiZ, through its local messages: JSON over UDP port 38899, no pairing.

use super::super::{Action, Device};
use super::{local, Unreachable};
use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::net::UdpSocket;
use std::time::{Duration, Instant};

fn ask(d: &Device, msg: &Value) -> Result<Value> {
    local(&d.host)?;
    let sock = UdpSocket::bind("0.0.0.0:0")?;
    sock.set_read_timeout(Some(Duration::from_millis(300)))?;
    let mut buf = [0u8; 2048];
    for _ in 0..3 {
        sock.send_to(msg.to_string().as_bytes(), (d.host.as_str(), if d.port == 0 { 38899 } else { d.port }))?;
        let end = Instant::now() + Duration::from_millis(700);
        while Instant::now() < end {
            if let Ok((n, _)) = sock.recv_from(&mut buf) {
                if let Ok(v) = serde_json::from_slice::<Value>(&buf[..n]) {
                    return Ok(v);
                }
            }
        }
    }
    Err(Unreachable(d.name.clone()).into())
}

pub fn state(d: &Device) -> Result<String> {
    let v = ask(d, &json!({ "method": "getPilot", "params": {} }))?;
    let r = &v["result"];
    Ok(if r["state"].as_bool() == Some(true) { format!("on, brightness {}%", r["dimming"].as_u64().unwrap_or(100)) } else { "off".into() })
}

pub fn params(a: &Action) -> Option<Value> {
    Some(match a {
        Action::On => json!({ "state": true }),
        Action::Off | Action::Brightness(0) => json!({ "state": false }),
        Action::Brightness(p) => json!({ "state": true, "dimming": (*p).clamp(10, 100) }),
        Action::Color([r, g, b]) => json!({ "state": true, "r": r, "g": g, "b": b }),
        Action::Temperature(k) => json!({ "state": true, "temp": (*k).clamp(2200, 6500) }),
        _ => return None,
    })
}

pub fn act(d: &Device, a: &Action) -> Result<()> {
    let p = params(a).ok_or_else(|| super::cannot(d, a))?;
    let v = ask(d, &json!({ "method": "setPilot", "params": p }))?;
    if v["result"]["success"].as_bool() != Some(true) {
        bail!("{} said: {}", d.name, v["error"]["message"].as_str().unwrap_or("it didn't work"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pilot() {
        assert_eq!(params(&Action::Brightness(3)).unwrap(), json!({ "state": true, "dimming": 10 }), "WiZ dims to 10% at the lowest");
        assert_eq!(params(&Action::Temperature(9000)).unwrap()["temp"], 6500);
        assert!(params(&Action::Volume(5)).is_none());
    }
}
