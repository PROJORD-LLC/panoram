//! LIFX, through its LAN protocol: small binary messages over UDP port 56700, no pairing.

use super::super::{color, Action, Device};
use super::{local, Unreachable};
use anyhow::{bail, Result};
use std::net::UdpSocket;
use std::time::{Duration, Instant};

pub const GET_SERVICE: u16 = 2;
pub const STATE_SERVICE: u16 = 3;
pub const GET_LABEL: u16 = 23;
pub const STATE_LABEL: u16 = 25;
const LIGHT_GET: u16 = 101;
const SET_COLOR: u16 = 102;
const LIGHT_STATE: u16 = 107;
const SET_POWER: u16 = 117;
const STATE_POWER: u16 = 118;
/// Who's asking, in every message (any number; "PANO").
const SOURCE: u32 = 0x4f4e_4150;

/// A message: the 36-byte header, then the payload. No target means every light (a broadcast).
pub fn packet(kind: u16, target: Option<[u8; 8]>, payload: &[u8], res_required: bool) -> Vec<u8> {
    let mut b = Vec::with_capacity(36 + payload.len());
    b.extend_from_slice(&((36 + payload.len()) as u16).to_le_bytes());
    let tagged: u16 = if target.is_none() { 1 << 13 } else { 0 };
    b.extend_from_slice(&(1024u16 | (1 << 12) | tagged).to_le_bytes());
    b.extend_from_slice(&SOURCE.to_le_bytes());
    b.extend_from_slice(&target.unwrap_or([0; 8]));
    b.extend_from_slice(&[0; 6]);
    b.push(if res_required { 1 } else { 0 });
    b.push(0); // sequence
    b.extend_from_slice(&[0; 8]);
    b.extend_from_slice(&kind.to_le_bytes());
    b.extend_from_slice(&[0; 2]);
    b.extend_from_slice(payload);
    b
}

/// A message's kind, the light's address and its payload.
pub fn read(b: &[u8]) -> Option<(u16, [u8; 8], &[u8])> {
    if b.len() < 36 || u16::from_le_bytes([b[0], b[1]]) as usize > b.len() {
        return None;
    }
    let mut mac = [0u8; 8];
    mac.copy_from_slice(&b[8..16]);
    Some((u16::from_le_bytes([b[32], b[33]]), mac, &b[36..]))
}

pub fn label(p: &[u8]) -> String {
    let raw = &p[..p.len().min(32)];
    let end = raw.iter().position(|&c| c == 0).unwrap_or(raw.len());
    String::from_utf8_lossy(&raw[..end]).trim().to_string()
}

fn target(d: &Device) -> Result<[u8; 8]> {
    let mut t = [0u8; 8];
    for (i, chunk) in d.extra.as_bytes().chunks(2).take(6).enumerate() {
        t[i] = u8::from_str_radix(std::str::from_utf8(chunk)?, 16)?;
    }
    Ok(t)
}

/// Sends a message and waits for the answer of kind `want` (twice, then gives up).
fn ask(d: &Device, kind: u16, payload: &[u8], want: u16) -> Result<Vec<u8>> {
    local(&d.host)?;
    let sock = UdpSocket::bind("0.0.0.0:0")?;
    sock.set_read_timeout(Some(Duration::from_millis(300)))?;
    let msg = packet(kind, Some(target(d)?), payload, true);
    let mut buf = [0u8; 512];
    for _ in 0..3 {
        sock.send_to(&msg, (d.host.as_str(), if d.port == 0 { 56700 } else { d.port }))?;
        let end = Instant::now() + Duration::from_millis(600);
        while Instant::now() < end {
            if let Ok((n, _)) = sock.recv_from(&mut buf) {
                if let Some((k, _, p)) = read(&buf[..n]) {
                    if k == want {
                        return Ok(p.to_vec());
                    }
                }
            }
        }
    }
    Err(Unreachable(d.name.clone()).into())
}

pub fn name(d: &Device) -> Result<String> {
    Ok(label(&ask(d, GET_LABEL, &[], STATE_LABEL)?))
}

/// Hue, saturation, brightness, kelvin and power, as the light gives them.
fn hsbk(d: &Device) -> Result<([u16; 4], bool)> {
    let p = ask(d, LIGHT_GET, &[], LIGHT_STATE)?;
    if p.len() < 12 {
        bail!("{} sent a short answer", d.name);
    }
    let v = |i: usize| u16::from_le_bytes([p[i], p[i + 1]]);
    Ok(([v(0), v(2), v(4), v(6)], v(10) > 0))
}

pub fn state(d: &Device) -> Result<String> {
    let (c, on) = hsbk(d)?;
    Ok(if on { format!("on, brightness {}%", (c[2] as u32 * 100 + 32767) / 65535) } else { "off".into() })
}

fn power(d: &Device, on: bool) -> Result<()> {
    let mut p = Vec::new();
    p.extend_from_slice(&(if on { 65535u16 } else { 0 }).to_le_bytes());
    p.extend_from_slice(&300u32.to_le_bytes());
    ask(d, SET_POWER, &p, STATE_POWER).map(|_| ())
}

fn set_color(d: &Device, c: [u16; 4]) -> Result<()> {
    let mut p = vec![0u8];
    for v in c {
        p.extend_from_slice(&v.to_le_bytes());
    }
    p.extend_from_slice(&300u32.to_le_bytes());
    ask(d, SET_COLOR, &p, LIGHT_STATE).map(|_| ())
}

pub fn act(d: &Device, a: &Action) -> Result<()> {
    match a {
        Action::On => power(d, true),
        Action::Off | Action::Brightness(0) => power(d, false),
        Action::Brightness(pct) => {
            let (mut c, on) = hsbk(d)?;
            c[2] = (*pct as u32 * 65535 / 100) as u16;
            set_color(d, c)?;
            if !on { power(d, true) } else { Ok(()) }
        }
        Action::Color(rgb) => {
            let (mut c, on) = hsbk(d)?;
            let (h, s, _) = color::hsv(*rgb);
            c[0] = (h / 360.0 * 65535.0).round() as u16;
            c[1] = (s * 65535.0).round() as u16;
            set_color(d, c)?;
            if !on { power(d, true) } else { Ok(()) }
        }
        Action::Temperature(k) => {
            let (mut c, on) = hsbk(d)?;
            c[1] = 0;
            c[3] = (*k).clamp(1500, 9000) as u16;
            set_color(d, c)?;
            if !on { power(d, true) } else { Ok(()) }
        }
        _ => Err(super::cannot(d, a)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_round_trip() {
        let p = packet(GET_SERVICE, None, &[], false);
        assert_eq!(p.len(), 36);
        assert_eq!(u16::from_le_bytes([p[2], p[3]]), 0x3400, "protocol 1024, addressable, tagged for a broadcast");
        let t = [1, 2, 3, 4, 5, 6, 0, 0];
        let q = packet(SET_POWER, Some(t), &[0xff, 0xff, 0, 0, 0, 0], true);
        assert_eq!(u16::from_le_bytes([q[2], q[3]]), 0x1400, "not tagged when it has a target");
        let (kind, mac, payload) = read(&q).unwrap();
        assert_eq!((kind, mac, payload.len()), (SET_POWER, t, 6));
        assert_eq!(q[22] & 1, 1, "asks for an answer");
        assert!(read(&q[..20]).is_none());
    }

    #[test]
    fn labels() {
        let mut p = b"Desk lamp".to_vec();
        p.resize(32, 0);
        assert_eq!(label(&p), "Desk lamp");
    }
}
