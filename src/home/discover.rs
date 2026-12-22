//! Finding devices on the network: mDNS (Bonjour), SSDP (UPnP), and the broadcasts LIFX and WiZ
//! answer. All at once, for a few seconds, and only when asked (mod.rs).

use super::drivers::lifx;
use super::{Brand, Device};
use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

/// How long a search listens.
pub const WAIT: Duration = Duration::from_millis(3000);

/// The mDNS services looked for, and whose they are.
const MDNS: &[(&str, Brand)] = &[
    ("_hue._tcp.local.", Brand::Hue),
    ("_shelly._tcp.local.", Brand::Shelly),
    ("_http._tcp.local.", Brand::Shelly), // first-generation Shelly; anything else on it is skipped
    ("_elg._tcp.local.", Brand::Elgato),
    ("_nanoleafapi._tcp.local.", Brand::Nanoleaf),
    ("_wled._tcp.local.", Brand::Wled),
    ("_home-assistant._tcp.local.", Brand::HomeAssistant),
    ("_googlecast._tcp.local.", Brand::Cast),
    ("_ipp._tcp.local.", Brand::Printer),
    ("_hap._tcp.local.", Brand::HomeKit),
    ("_matterc._udp.local.", Brand::Matter),
    ("_androidtvremote2._tcp.local.", Brand::Tv),
];

/// Every device that answers within `wait`, each once, and whether anything at all was heard
/// from the network (any mDNS announcement or SSDP answer, a device of any kind or not). Nothing
/// heard usually means the system or a firewall isn't letting Panoram on the network.
pub fn all(wait: Duration) -> (Vec<Device>, bool) {
    let ((a, heard), b, c, d) = std::thread::scope(|s| {
        let a = s.spawn(|| mdns(wait));
        let b = s.spawn(|| ssdp(wait));
        let c = s.spawn(|| lifx_search(wait));
        let d = s.spawn(|| wiz(wait));
        (a.join().unwrap_or_default(), b.join().unwrap_or_default(), c.join().unwrap_or_default(), d.join().unwrap_or_default())
    });
    let heard = heard || !b.is_empty() || !c.is_empty() || !d.is_empty();
    let mut out: Vec<Device> = Vec::new();
    for dev in a.into_iter().chain(b).chain(c).chain(d) {
        if !out.iter().any(|o| o.id == dev.id) {
            out.push(dev);
        }
    }
    // A device that also shows itself as an Apple Home accessory (a Hue bridge does) is listed
    // once, as what Panoram can control.
    let controlled: Vec<String> = out.iter().filter(|d| d.brand.controllable()).map(|d| d.host.clone()).collect();
    out.retain(|d| d.brand.controllable() || !controlled.contains(&d.host));
    out.sort_by(|x, y| y.brand.controllable().cmp(&x.brand.controllable()).then(x.name.cmp(&y.name)));
    (out, heard)
}

fn slug(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| c.is_ascii_alphanumeric()).collect()
}

// ───────────────────────────── mDNS ─────────────────────────────

/// The devices found over mDNS, and whether anything announced itself at all.
fn mdns(wait: Duration) -> (Vec<Device>, bool) {
    let Ok(daemon) = mdns_sd::ServiceDaemon::new() else { return (Vec::new(), false) };
    let rx: Vec<(Brand, mdns_sd::Receiver<mdns_sd::ServiceEvent>)> = MDNS.iter().filter_map(|(ty, b)| daemon.browse(ty).ok().map(|r| (*b, r))).collect();
    // Every kind of service on the network, only to tell whether the network can be heard.
    let anything = daemon.browse("_services._dns-sd._udp.local.").ok();
    let mut heard = false;
    let end = Instant::now() + wait;
    let mut out = Vec::new();
    while Instant::now() < end {
        let mut any = false;
        if let Some(r) = &anything {
            while let Ok(ev) = r.try_recv() {
                any = true;
                heard |= matches!(ev, mdns_sd::ServiceEvent::ServiceFound(..));
            }
        }
        for (brand, r) in &rx {
            while let Ok(ev) = r.try_recv() {
                any = true;
                heard |= matches!(ev, mdns_sd::ServiceEvent::ServiceFound(..) | mdns_sd::ServiceEvent::ServiceResolved(_));
                if let mdns_sd::ServiceEvent::ServiceResolved(info) = ev {
                    if let Some(d) = from_mdns(*brand, &info) {
                        out.push(d);
                    }
                }
            }
        }
        if !any {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    let _ = daemon.shutdown();
    (out, heard)
}

fn from_mdns(brand: Brand, s: &mdns_sd::ResolvedService) -> Option<Device> {
    let host = s.get_addresses_v4().into_iter().next()?.to_string();
    let instance = mdns_sd::instance_name_unescaped(s.get_fullname());
    let instance = instance.split("._").next().unwrap_or(&instance).to_string();
    let txt = |k: &str| s.get_property_val_str(k).map(|v| v.to_string());
    let port = s.get_port();
    let dev = |id: String, name: String, port: u16, extra: String| Some(Device { id, brand, name, host: host.clone(), port, extra });
    match brand {
        Brand::Hue => {
            let id = txt("bridgeid").unwrap_or_else(|| slug(&instance));
            // The bridge's older API, which pairs with the button, is on port 80.
            dev(format!("hue-{}", slug(&id)), instance, 80, String::new())
        }
        Brand::Shelly => {
            let low = instance.to_lowercase();
            if s.get_primary_type().starts_with("_http.") {
                // Only Shelly's first generation, which names itself shelly1-…, shellyplug-….
                if !low.starts_with("shelly") {
                    return None;
                }
                return dev(format!("shelly-{}", slug(&instance)), instance, port, "1".into());
            }
            let generation = txt("gen").unwrap_or_else(|| "2".into());
            dev(format!("shelly-{}", slug(&instance)), instance, port, generation)
        }
        Brand::Elgato => dev(format!("elgato-{}", slug(&txt("id").unwrap_or(instance.clone()))), instance, port, txt("md").unwrap_or_default()),
        Brand::Nanoleaf => dev(format!("nanoleaf-{}", slug(&txt("id").unwrap_or(instance.clone()))), instance, port, txt("md").unwrap_or_default()),
        Brand::Wled => dev(format!("wled-{}", slug(&txt("mac").unwrap_or(instance.clone()))), instance, port, String::new()),
        Brand::HomeAssistant => {
            let name = txt("location_name").unwrap_or(instance.clone());
            dev(format!("homeassistant-{}", slug(&txt("uuid").unwrap_or(instance))), name, port, txt("base_url").unwrap_or_default())
        }
        Brand::Cast => {
            let name = txt("fn").unwrap_or(instance.clone());
            dev(format!("cast-{}", slug(&txt("id").unwrap_or(instance))), name, port, txt("md").unwrap_or_default())
        }
        Brand::Printer => {
            let name = txt("ty").unwrap_or(instance.clone());
            dev(format!("printer-{}", slug(&instance)), name, port, String::new())
        }
        Brand::HomeKit => dev(format!("homekit-{}", slug(&txt("id").unwrap_or(instance.clone()))), instance, port, txt("md").unwrap_or_default()),
        Brand::Matter => dev(format!("matter-{}", slug(&instance)), "A device ready to add over Matter".into(), port, String::new()),
        Brand::Tv => dev(format!("androidtv-{}", slug(&instance)), instance, port, "android".into()),
        _ => None,
    }
}

/// Everything that answers at all, for `--home-scan`: the mDNS service types announced on the
/// network, and each SSDP answer's server line, so a search that finds nothing can tell an empty
/// network from one Panoram can't hear.
pub fn survey(wait: Duration) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(daemon) = mdns_sd::ServiceDaemon::new() {
        if let Ok(rx) = daemon.browse("_services._dns-sd._udp.local.") {
            let end = Instant::now() + wait;
            while Instant::now() < end {
                match rx.recv_timeout(Duration::from_millis(100)) {
                    Ok(mdns_sd::ServiceEvent::ServiceFound(_, name)) => out.push(format!("mdns {name}")),
                    _ => {}
                }
            }
        }
        let _ = daemon.shutdown();
    }
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        let _ = sock.set_read_timeout(Some(Duration::from_millis(200)));
        let msg = "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 2\r\nST: ssdp:all\r\n\r\n";
        let _ = sock.send_to(msg.as_bytes(), "239.255.255.250:1900");
        let end = Instant::now() + wait;
        let mut buf = [0u8; 2048];
        while Instant::now() < end {
            if let Ok((n, from)) = sock.recv_from(&mut buf) {
                let h = headers(&String::from_utf8_lossy(&buf[..n]));
                out.push(format!("ssdp {} {} {}", from.ip(), h.get("server").map(String::as_str).unwrap_or("?"), h.get("st").map(String::as_str).unwrap_or("?")));
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

// ───────────────────────────── SSDP ─────────────────────────────

/// One SSDP answer's headers, lower-cased names.
pub(crate) fn headers(text: &str) -> HashMap<String, String> {
    text.lines().filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_lowercase(), v.trim().to_string())).collect()
}

fn ssdp(wait: Duration) -> Vec<Device> {
    let Ok(sock) = UdpSocket::bind("0.0.0.0:0") else { return Vec::new() };
    let _ = sock.set_read_timeout(Some(Duration::from_millis(200)));
    let target: SocketAddr = "239.255.255.250:1900".parse().unwrap();
    for st in ["roku:ecp", "urn:schemas-upnp-org:device:ZonePlayer:1", "urn:schemas-upnp-org:device:MediaRenderer:1"] {
        let msg = format!("M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 2\r\nST: {st}\r\n\r\n");
        let _ = sock.send_to(msg.as_bytes(), target);
    }
    let end = Instant::now() + wait;
    let mut seen: HashMap<String, (Brand, String, String)> = HashMap::new();
    let mut buf = [0u8; 2048];
    while Instant::now() < end {
        let Ok((n, from)) = sock.recv_from(&mut buf) else { continue };
        let h = headers(&String::from_utf8_lossy(&buf[..n]));
        let st = h.get("st").cloned().unwrap_or_default();
        let server = h.get("server").cloned().unwrap_or_default().to_lowercase();
        let usn = h.get("usn").cloned().unwrap_or_default();
        let uuid = usn.trim_start_matches("uuid:").split("::").next().unwrap_or("").to_string();
        let location = h.get("location").cloned().unwrap_or_default();
        let brand = if st == "roku:ecp" || server.contains("roku") {
            Brand::Roku
        } else if server.contains("sonos") || st.contains("ZonePlayer") {
            Brand::Sonos
        } else if st.contains("MediaRenderer") {
            Brand::Tv
        } else {
            continue;
        };
        let key = if uuid.is_empty() { from.ip().to_string() } else { uuid };
        // A Sonos or Roku also answers as a media renderer; its own kind wins.
        match seen.get(&key) {
            Some((b, _, _)) if *b != Brand::Tv => {}
            _ => {
                seen.insert(key, (brand, from.ip().to_string(), location));
            }
        }
    }
    // Their names, from each one's own description (in parallel, a second each).
    std::thread::scope(|s| {
        let jobs: Vec<_> = seen
            .into_iter()
            .map(|(key, (brand, host, location))| {
                s.spawn(move || {
                    let (name, port) = match brand {
                        Brand::Roku => (super::drivers::roku::name(&host).unwrap_or_else(|| "Roku".into()), 8060),
                        Brand::Sonos => (super::drivers::sonos::room(&host).unwrap_or_else(|| "Sonos speaker".into()), 1400),
                        _ => (friendly_name(&location).unwrap_or_else(|| "TV or media player".into()), 0),
                    };
                    // Sonos speakers in one room share its name; each keeps its own id.
                    Device { id: format!("{}-{}", match brand { Brand::Roku => "roku", Brand::Sonos => "sonos", _ => "renderer" }, slug(&key)), brand, name, host, port, extra: location }
                })
            })
            .collect();
        jobs.into_iter().filter_map(|j| j.join().ok()).collect()
    })
}

pub(crate) fn agent(secs: u64) -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(secs))).http_status_as_error(false).build().into()
}

/// The `<tag>` in an XML text (the first), unescaped enough for names.
pub(crate) fn xml_tag(xml: &str, tag: &str) -> Option<String> {
    let start = xml.find(&format!("<{tag}>"))? + tag.len() + 2;
    let end = xml[start..].find(&format!("</{tag}>"))? + start;
    let v = xml[start..end].replace("&amp;", "&").replace("&apos;", "'").replace("&quot;", "\"").replace("&lt;", "<").replace("&gt;", ">");
    let v = v.trim().to_string();
    (!v.is_empty()).then_some(v)
}

fn friendly_name(location: &str) -> Option<String> {
    // Only an address on the local network.
    let host = location.strip_prefix("http://")?.split(['/', ':']).next()?;
    let ip: Ipv4Addr = host.parse().ok()?;
    if !(ip.is_private() || ip.is_link_local()) {
        return None;
    }
    let mut r = agent(1).get(location).call().ok()?;
    let xml = r.body_mut().with_config().limit(256 * 1024).read_to_string().ok()?;
    xml_tag(&xml, "friendlyName")
}

// ───────────────────────────── LIFX and WiZ ─────────────────────────────

fn lifx_search(wait: Duration) -> Vec<Device> {
    let Ok(sock) = UdpSocket::bind("0.0.0.0:0") else { return Vec::new() };
    let _ = sock.set_broadcast(true);
    let _ = sock.set_read_timeout(Some(Duration::from_millis(200)));
    let _ = sock.send_to(&lifx::packet(lifx::GET_SERVICE, None, &[], false), "255.255.255.255:56700");
    let end = Instant::now() + wait;
    let mut found: HashMap<String, Device> = HashMap::new();
    let mut buf = [0u8; 512];
    while Instant::now() < end {
        let Ok((n, from)) = sock.recv_from(&mut buf) else { continue };
        let Some((kind, mac, payload)) = lifx::read(&buf[..n]) else { continue };
        let id = format!("lifx-{}", mac.iter().take(6).map(|b| format!("{b:02x}")).collect::<String>());
        match kind {
            lifx::STATE_SERVICE => {
                if !found.contains_key(&id) {
                    let _ = sock.send_to(&lifx::packet(lifx::GET_LABEL, Some(mac), &[], true), from);
                    found.insert(id.clone(), Device { id, brand: Brand::Lifx, name: "LIFX light".into(), host: from.ip().to_string(), port: 56700, extra: hex(&mac) });
                }
            }
            lifx::STATE_LABEL => {
                if let Some(d) = found.get_mut(&id) {
                    d.name = lifx::label(payload);
                }
            }
            _ => {}
        }
    }
    found.into_values().collect()
}

pub(crate) fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn wiz(wait: Duration) -> Vec<Device> {
    let Ok(sock) = UdpSocket::bind("0.0.0.0:0") else { return Vec::new() };
    let _ = sock.set_broadcast(true);
    let _ = sock.set_read_timeout(Some(Duration::from_millis(200)));
    let _ = sock.send_to(br#"{"method":"getPilot","params":{}}"#, "255.255.255.255:38899");
    let end = Instant::now() + wait;
    let mut out: Vec<Device> = Vec::new();
    let mut buf = [0u8; 1024];
    while Instant::now() < end {
        let Ok((n, from)) = sock.recv_from(&mut buf) else { continue };
        let Ok(v) = serde_json::from_slice::<serde_json::Value>(&buf[..n]) else { continue };
        let Some(mac) = v["result"]["mac"].as_str() else { continue };
        let id = format!("wiz-{}", slug(mac));
        if !out.iter().any(|d| d.id == id) {
            let tail: String = mac.chars().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect();
            out.push(Device { id, brand: Brand::Wiz, name: format!("WiZ light {}", tail.to_uppercase()), host: from.ip().to_string(), port: 38899, extra: String::new() });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssdp_headers() {
        let h = headers("HTTP/1.1 200 OK\r\nCache-Control: max-age=3600\r\nST: roku:ecp\r\nLOCATION: http://192.168.1.5:8060/\r\nUSN: uuid:roku:ecp:X0123\r\n\r\n");
        assert_eq!(h["st"], "roku:ecp");
        assert_eq!(h["location"], "http://192.168.1.5:8060/");
        assert_eq!(h["usn"], "uuid:roku:ecp:X0123");
    }

    #[test]
    fn xml_names() {
        assert_eq!(xml_tag("<root><friendlyName>Living Room &amp; Den</friendlyName></root>", "friendlyName").as_deref(), Some("Living Room & Den"));
        assert_eq!(xml_tag("<a></a>", "friendlyName"), None);
    }

    #[test]
    fn only_local_descriptions() {
        assert_eq!(friendly_name("http://8.8.8.8/desc.xml"), None, "never fetched from outside the network");
        assert_eq!(friendly_name("https://192.168.1.2/desc.xml"), None);
    }
}
