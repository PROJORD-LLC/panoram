//! Fake devices on this computer that answer as the real ones do, over real sockets: each brand's
//! driver is tried end to end (its requests, the device's answers, pairing) without the hardware.
//! They listen on 127.0.0.1 only, which the drivers accept just in these tests ([`LOOPBACK`]).

use super::drivers;
use super::{Action, Brand, Device};
use serde_json::{json, Value};
use std::cell::Cell;
use std::io::{Read, Write};
use std::net::{TcpListener, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::Duration;

thread_local! {
    /// Lets this test thread's drivers reach the fakes on 127.0.0.1.
    pub static LOOPBACK: Cell<bool> = const { Cell::new(false) };
}

type Seen = Arc<Mutex<Vec<String>>>;

/// A fake device's listener, closed when its test ends: one left open would hold its port for the
/// rest of the test run, where another test may expect that port to be dead.
struct Fake {
    stop: Arc<std::sync::atomic::AtomicBool>,
    port: u16,
    udp: bool,
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        // Wakes the listener so it sees the stop and closes.
        if self.udp {
            if let Ok(s) = UdpSocket::bind("127.0.0.1:0") {
                let _ = s.send_to(b"stop", ("127.0.0.1", self.port));
            }
        } else {
            let _ = std::net::TcpStream::connect(("127.0.0.1", self.port));
        }
    }
}

fn stopped(stop: &std::sync::atomic::AtomicBool) -> bool {
    stop.load(std::sync::atomic::Ordering::SeqCst)
}

/// An HTTP device: `answer(method, path, body)` gives the status and body. Every request is kept
/// as "METHOD path body" (and its SOAP action, if any).
fn http_device(answer: impl Fn(&str, &str, &str) -> (u16, String) + Send + 'static) -> (u16, Seen, Fake) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let seen: Seen = Arc::default();
    let log = seen.clone();
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let fake = Fake { stop: stop.clone(), port, udp: false };
    std::thread::spawn(move || {
        for s in l.incoming() {
            if stopped(&stop) {
                break;
            }
            let Ok(mut s) = s else { continue };
            let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let (head, body) = loop {
                let n = s.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break (String::new(), String::new());
                }
                buf.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&buf).to_string();
                if let Some(end) = text.find("\r\n\r\n") {
                    let head = text[..end].to_string();
                    let len: usize = head.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap_or(0))).unwrap_or(0);
                    while buf.len() < end + 4 + len {
                        let n = s.read(&mut chunk).unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                    }
                    break (head, String::from_utf8_lossy(&buf[end + 4..]).to_string());
                }
            };
            let mut first = head.lines().next().unwrap_or("").split_whitespace();
            let (method, path) = (first.next().unwrap_or("").to_string(), first.next().unwrap_or("").to_string());
            let soap = head.lines().find_map(|l| l.to_lowercase().starts_with("soapaction:").then(|| l[11..].trim().trim_matches('"').to_string()));
            log.lock().unwrap().push(format!("{method} {path} {body}{}", soap.map(|a| format!(" [{a}]")).unwrap_or_default()));
            let (status, out) = answer(&method, &path, &body);
            let _ = write!(s, "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}", out.len());
        }
    });
    (port, seen, fake)
}

fn device(brand: Brand, port: u16, extra: &str) -> Device {
    Device { id: format!("{brand:?}-fake-{}", uuid::Uuid::new_v4()).to_lowercase(), brand, name: format!("Fake {}", brand.name()), host: "127.0.0.1".into(), port, extra: extra.into() }
}

fn last(seen: &Seen) -> String {
    seen.lock().unwrap().last().cloned().unwrap_or_default()
}

#[test]
fn hue_pairs_with_its_button_then_controls_lights_and_rooms() {
    LOOPBACK.with(|l| l.set(true));
    let presses = Arc::new(Mutex::new(0));
    let p = presses.clone();
    let (port, seen, _fake) = http_device(move |method, path, _| {
        let ok = |v: Value| (200, v.to_string());
        match (method, path) {
            // The button is pressed between the first and second try.
            ("POST", "/api") => {
                let mut n = p.lock().unwrap();
                *n += 1;
                if *n == 1 { ok(json!([{ "error": { "type": 101, "description": "link button not pressed" } }])) } else { ok(json!([{ "success": { "username": "fakekey" } }])) }
            }
            ("GET", "/api/fakekey/config") => ok(json!({ "name": "Hallway bridge" })),
            ("GET", "/api/fakekey/groups") => ok(json!({ "1": { "name": "Living room", "type": "Room", "state": { "any_on": true } }, "2": { "name": "Lamps", "type": "LightGroup" } })),
            ("GET", "/api/fakekey/lights") => ok(json!({ "1": { "name": "Desk lamp" } })),
            ("PUT", _) => ok(json!([{ "success": {} }])),
            _ => (404, "[]".into()),
        }
    });
    let d = device(Brand::Hue, port, "");
    let said = Arc::new(Mutex::new(Vec::<String>::new()));
    let s = said.clone();
    let key = drivers::pair(&d, &move |l: &str| s.lock().unwrap().push(l.to_string())).unwrap().unwrap();
    assert_eq!(key, "fakekey");
    assert_eq!(said.lock().unwrap().as_slice(), ["Press the round button on your Hue bridge."]);
    if super::save_key(&d.id, &key).is_err() {
        // No credential store here (Linux in Docker): pairing is checked; control needs the saved key.
        return;
    }
    let result = (|| -> anyhow::Result<()> {
        assert_eq!(drivers::own_name(&d)?.as_deref(), Some("Hallway bridge"));
        let parts = drivers::parts(&d)?;
        let names: Vec<(&str, &str)> = parts.iter().map(|p| (p.name.as_str(), p.kind)).collect();
        assert_eq!(names, [("Living room", "room"), ("Desk lamp", "light")], "rooms and lights; other groups left out");
        assert_eq!(drivers::state(&d)?, "Living room on");
        drivers::act(&d, "lights/1", &Action::Brightness(50))?;
        assert_eq!(last(&seen), r#"PUT /api/fakekey/lights/1/state {"bri":127,"on":true}"#);
        drivers::act(&d, "groups/1", &Action::Off)?;
        assert_eq!(last(&seen), r#"PUT /api/fakekey/groups/1/action {"on":false}"#);
        assert!(drivers::act(&d, "lights/1", &Action::Play).is_err(), "a light can't play");
        Ok(())
    })();
    super::forget_key(&d.id);
    assert!(super::key_of(&d.id).is_none(), "the key is gone from the credential store");
    result.unwrap();
}

#[test]
fn shelly_lists_named_switches_and_switches_them() {
    LOOPBACK.with(|l| l.set(true));
    let (port, seen, _fake) = http_device(|_, _, body| {
        let v: Value = serde_json::from_str(body).unwrap_or_default();
        let result = match v["method"].as_str().unwrap_or("") {
            "Shelly.GetConfig" => json!({ "switch:0": { "name": "Kettle" }, "switch:1": { "name": null }, "sys": {} }),
            "Shelly.GetStatus" => json!({ "switch:0": { "output": true }, "switch:1": { "output": false } }),
            "Shelly.GetDeviceInfo" => json!({ "name": "Kitchen plugs" }),
            _ => json!({ "was_on": false }),
        };
        (200, json!({ "id": 1, "result": result }).to_string())
    });
    let d = device(Brand::Shelly, port, "2");
    let parts = drivers::parts(&d).unwrap();
    let names: Vec<&str> = parts.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["Kettle", "Fake Shelly switch 1"]);
    assert_eq!(drivers::state(&d).unwrap(), "Kettle on, Fake Shelly switch 1 off");
    drivers::act(&d, "switch:1", &Action::On).unwrap();
    assert!(last(&seen).contains(r#""method":"Switch.Set""#) && last(&seen).contains(r#""params":{"id":1,"on":true}"#), "{}", last(&seen));
    assert_eq!(drivers::own_name(&d).unwrap().as_deref(), Some("Kitchen plugs"));
}

#[test]
fn shelly_with_a_password_says_so() {
    LOOPBACK.with(|l| l.set(true));
    let (port, _, _fake) = http_device(|_, _, _| (401, "{}".into()));
    let e = drivers::parts(&device(Brand::Shelly, port, "2")).unwrap_err();
    assert!(format!("{e:#}").contains("password"), "{e:#}");
}

#[test]
fn wled_colours_and_dims() {
    LOOPBACK.with(|l| l.set(true));
    let (port, seen, _fake) = http_device(|method, path, _| match (method, path) {
        ("GET", "/json/info") => (200, json!({ "name": "Shelf strip" }).to_string()),
        ("GET", "/json/state") => (200, json!({ "on": true, "bri": 128 }).to_string()),
        _ => (200, json!({ "success": true }).to_string()),
    });
    let d = device(Brand::Wled, port, "");
    assert_eq!(drivers::own_name(&d).unwrap().as_deref(), Some("Shelf strip"));
    assert_eq!(drivers::state(&d).unwrap(), "on, brightness 50%");
    drivers::act(&d, "", &Action::Color([255, 0, 0])).unwrap();
    assert_eq!(last(&seen), r#"POST /json/state {"on":true,"seg":[{"col":[[255,0,0]]}]}"#);
}

#[test]
fn sonos_plays_and_sets_volume_over_upnp() {
    LOOPBACK.with(|l| l.set(true));
    let (port, seen, _fake) = http_device(|_, _, body| {
        if body.contains("GetVolume") {
            (200, "<s:Envelope><s:Body><u:GetVolumeResponse><CurrentVolume>20</CurrentVolume></u:GetVolumeResponse></s:Body></s:Envelope>".into())
        } else if body.contains("GetTransportInfo") {
            (200, "<CurrentTransportState>PLAYING</CurrentTransportState>".into())
        } else if body.contains("<u:Next") {
            (500, "<UPnPError><errorCode>800</errorCode></UPnPError>".into())
        } else {
            (200, "<ok/>".into())
        }
    });
    let d = device(Brand::Sonos, port, "");
    assert_eq!(drivers::state(&d).unwrap(), "playing, volume 20");
    drivers::act(&d, "", &Action::Volume(35)).unwrap();
    let l = last(&seen);
    assert!(l.starts_with("POST /MediaRenderer/RenderingControl/Control") && l.contains("<DesiredVolume>35</DesiredVolume>") && l.ends_with("[urn:schemas-upnp-org:service:RenderingControl:1#SetVolume]"), "{l}");
    drivers::act(&d, "", &Action::Pause).unwrap();
    assert!(last(&seen).ends_with("#Pause]"));
    let e = drivers::act(&d, "", &Action::Next).unwrap_err();
    assert!(format!("{e:#}").contains("grouped"), "a grouped speaker says so: {e:#}");
}

#[test]
fn roku_presses_buttons_and_explains_a_refusal() {
    LOOPBACK.with(|l| l.set(true));
    let (port, seen, _fake) = http_device(|_, path, _| if path == "/keypress/PowerOff" { (403, String::new()) } else { (200, String::new()) });
    let d = device(Brand::Roku, port, "");
    drivers::act(&d, "", &Action::Press("input hdmi 2".into())).unwrap();
    assert!(last(&seen).starts_with("POST /keypress/InputHDMI2"));
    let e = drivers::act(&d, "", &Action::Off).unwrap_err();
    assert!(format!("{e:#}").contains("mobile apps"), "{e:#}");
}

#[test]
fn a_device_that_went_away_counts_as_moved() {
    LOOPBACK.with(|l| l.set(true));
    // A port nothing listens on.
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let e = drivers::act(&device(Brand::Wled, port, ""), "", &Action::On).unwrap_err();
    assert!(drivers::unreachable(&e), "{e:#}");
}

#[test]
fn lifx_and_wiz_answer_over_udp() {
    LOOPBACK.with(|l| l.set(true));
    // LIFX on its port: a light that's off at half brightness.
    // Any free port: the light's own (56700) can be reserved, as on GitHub's Windows machines.
    let lifx = UdpSocket::bind("127.0.0.1:0").unwrap();
    let lifx_port = lifx.local_addr().unwrap().port();
    let lifx_seen: Seen = Arc::default();
    let ls = lifx_seen.clone();
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let _lifx_fake = Fake { stop: stop.clone(), port: lifx_port, udp: true };
    std::thread::spawn(move || {
        let mut buf = [0u8; 512];
        while let Ok((n, from)) = lifx.recv_from(&mut buf) {
            if stopped(&stop) {
                break;
            }
            let Some((kind, mac, payload)) = drivers::lifx::read(&buf[..n]) else { continue };
            ls.lock().unwrap().push(format!("{kind} {}", crate::fetch::hex(payload)));
            let reply = match kind {
                101 | 102 => {
                    let mut p = Vec::new();
                    for v in [0u16, 0, 32768, 3500, 0, 0] {
                        p.extend_from_slice(&v.to_le_bytes());
                    }
                    p.extend_from_slice(&[0; 40]);
                    drivers::lifx::packet(107, Some(mac), &p, false)
                }
                117 => drivers::lifx::packet(118, Some(mac), &[0xff, 0xff], false),
                23 => drivers::lifx::packet(25, Some(mac), b"Reading light\0", false),
                _ => continue,
            };
            let _ = lifx.send_to(&reply, from);
        }
    });
    let d = device(Brand::Lifx, lifx_port, "d073d5000001");
    assert_eq!(drivers::state(&d).unwrap(), "off");
    assert_eq!(drivers::own_name(&d).unwrap().as_deref(), Some("Reading light"));
    drivers::act(&d, "", &Action::Brightness(25)).unwrap();
    let seen = lifx_seen.lock().unwrap().clone();
    // Asked its colour, set it at 25% keeping the rest, then turned it on since it was off.
    assert_eq!(seen[seen.len() - 3..].iter().map(|s| s.split(' ').next().unwrap()).collect::<Vec<_>>(), ["101", "102", "117"]);
    assert!(seen[seen.len() - 2].starts_with("102 0000000000ff3fac0d"), "hue and saturation 0, brightness 0x3fff (25%), the light's own 3500 K kept: {}", seen[seen.len() - 2]);

    // WiZ on its port.
    let wiz = UdpSocket::bind("127.0.0.1:0").unwrap();
    let wiz_port = wiz.local_addr().unwrap().port();
    let wiz_seen: Seen = Arc::default();
    let ws = wiz_seen.clone();
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let _wiz_fake = Fake { stop: stop.clone(), port: wiz_port, udp: true };
    std::thread::spawn(move || {
        let mut buf = [0u8; 1024];
        while let Ok((n, from)) = wiz.recv_from(&mut buf) {
            if stopped(&stop) {
                break;
            }
            let v: Value = serde_json::from_slice(&buf[..n]).unwrap_or_default();
            ws.lock().unwrap().push(v.to_string());
            let reply = if v["method"] == "getPilot" { json!({ "method": "getPilot", "result": { "mac": "a8bb50000001", "state": true, "dimming": 70 } }) } else { json!({ "method": "setPilot", "result": { "success": true } }) };
            let _ = wiz.send_to(reply.to_string().as_bytes(), from);
        }
    });
    let w = device(Brand::Wiz, wiz_port, "");
    assert_eq!(drivers::state(&w).unwrap(), "on, brightness 70%");
    drivers::act(&w, "", &Action::Temperature(2700)).unwrap();
    assert_eq!(wiz_seen.lock().unwrap().last().unwrap(), r#"{"method":"setPilot","params":{"state":true,"temp":2700}}"#);
}
