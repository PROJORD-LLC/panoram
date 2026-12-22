//! How Panoram talks to each brand. Every request goes to an address on the local network only.

pub mod elgato;
pub mod hue;
pub mod lifx;
pub mod nanoleaf;
pub mod roku;
pub mod shelly;
pub mod sonos;
pub mod wiz;
pub mod wled;

use super::{Action, Brand, Device, Part};
use anyhow::{bail, Result};
use serde_json::Value;
use std::net::Ipv4Addr;

/// The device didn't answer at its address (it may have moved).
#[derive(Debug)]
pub struct Unreachable(pub String);

impl std::fmt::Display for Unreachable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} isn't answering on the network", self.0)
    }
}

impl std::error::Error for Unreachable {}

pub fn unreachable(e: &anyhow::Error) -> bool {
    e.downcast_ref::<Unreachable>().is_some()
}

/// Only addresses on this network: a saved list can't send Panoram anywhere else.
pub fn local(host: &str) -> Result<Ipv4Addr> {
    let ip: Ipv4Addr = host.parse().map_err(|_| anyhow::anyhow!("{host} isn't an address on this network"))?;
    // The fake devices in the tests answer on this computer, for the thread that asks.
    #[cfg(test)]
    if ip.is_loopback() && super::fake_devices::LOOPBACK.with(|l| l.get()) {
        return Ok(ip);
    }
    if !(ip.is_private() || ip.is_link_local()) {
        bail!("{host} isn't an address on this network");
    }
    Ok(ip)
}

fn agent() -> ureq::Agent {
    super::discover::agent(4)
}

/// A request's answer: its status and body as JSON (Null when it isn't JSON).
pub(crate) fn http(d: &Device, method: &str, path: &str, body: Option<&Value>) -> Result<(u16, Value)> {
    let text = http_text(d, method, path, body.map(|b| b.to_string()), None)?;
    Ok((text.0, serde_json::from_str(&text.1).unwrap_or(Value::Null)))
}

pub(crate) fn http_text(d: &Device, method: &str, path: &str, body: Option<String>, soap_action: Option<&str>) -> Result<(u16, String)> {
    local(&d.host)?;
    let url = format!("http://{}:{}{}", d.host, d.port, path);
    let a = agent();
    let res = match (method, body) {
        ("GET", _) => a.get(&url).call(),
        ("PUT", b) => a.put(&url).content_type("application/json").send(b.unwrap_or_default()),
        ("POST", b) => match soap_action {
            Some(act) => a.post(&url).content_type("text/xml; charset=\"utf-8\"").header("SOAPACTION", act).send(b.unwrap_or_default()),
            None => a.post(&url).content_type("application/json").send(b.unwrap_or_default()),
        },
        _ => bail!("no such method"),
    };
    let mut res = res.map_err(|e| anyhow::Error::new(Unreachable(d.name.clone())).context(e.to_string()))?;
    let status = res.status().as_u16();
    let text = res.body_mut().with_config().limit(2 << 20).read_to_string().unwrap_or_default();
    Ok((status, text))
}

/// What a device that can't do this says.
fn cannot(d: &Device, a: &Action) -> anyhow::Error {
    anyhow::anyhow!("{} ({}) can't do {:?}", d.name, d.brand.name(), a)
}

/// Pairs with the device, saying what the person needs to do; returns its key when it gives one.
pub fn pair(d: &Device, say: &dyn Fn(&str)) -> Result<Option<String>> {
    match d.brand {
        Brand::Hue => hue::pair(d, say).map(Some),
        Brand::Nanoleaf => nanoleaf::pair(d, say).map(Some),
        // The others answer anyone on the network: check it does.
        _ => parts(d).map(|_| None),
    }
}

/// The name the person gave it in its own app, when it says.
pub fn own_name(d: &Device) -> Result<Option<String>> {
    Ok(match d.brand {
        Brand::Hue => hue::name(d).ok(),
        Brand::Lifx => lifx::name(d).ok(),
        Brand::Shelly => shelly::name(d).ok().flatten(),
        Brand::Elgato => elgato::name(d).ok(),
        Brand::Nanoleaf => nanoleaf::name(d).ok(),
        Brand::Wled => wled::name(d).ok(),
        Brand::Roku => roku::name(&d.host),
        Brand::Sonos => sonos::room(&d.host),
        _ => None,
    }
    .filter(|n| !n.trim().is_empty()))
}

pub fn parts(d: &Device) -> Result<Vec<Part>> {
    let whole = |kind: &'static str| Ok(vec![Part { name: d.name.clone(), kind, key: String::new() }]);
    match d.brand {
        Brand::Hue => hue::parts(d),
        Brand::Shelly => shelly::parts(d),
        Brand::Lifx => lifx::state(d).and_then(|_| whole("light")),
        Brand::Wiz => wiz::state(d).and_then(|_| whole("light")),
        Brand::Elgato | Brand::Nanoleaf | Brand::Wled => whole("light"),
        Brand::Roku => whole("tv"),
        Brand::Sonos => whole("speaker"),
        _ => bail!("{}", d.brand.not_yet()),
    }
}

/// Whether things are on, in a few words.
pub fn state(d: &Device) -> Result<String> {
    match d.brand {
        Brand::Hue => hue::state(d),
        Brand::Lifx => lifx::state(d),
        Brand::Wiz => wiz::state(d),
        Brand::Shelly => shelly::state(d),
        Brand::Elgato => elgato::state(d),
        Brand::Nanoleaf => nanoleaf::state(d),
        Brand::Wled => wled::state(d),
        Brand::Sonos => sonos::state(d),
        _ => Ok(String::new()),
    }
}

pub fn act(d: &Device, key: &str, a: &Action) -> Result<()> {
    match d.brand {
        Brand::Hue => hue::act(d, key, a),
        Brand::Lifx => lifx::act(d, a),
        Brand::Wiz => wiz::act(d, a),
        Brand::Shelly => shelly::act(d, key, a),
        Brand::Elgato => elgato::act(d, a),
        Brand::Nanoleaf => nanoleaf::act(d, a),
        Brand::Wled => wled::act(d, a),
        Brand::Roku => roku::act(d, a),
        Brand::Sonos => sonos::act(d, a),
        _ => bail!("{}", d.brand.not_yet()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_local_addresses() {
        assert!(local("192.168.1.20").is_ok());
        assert!(local("10.0.0.5").is_ok());
        assert!(local("169.254.3.3").is_ok());
        assert!(local("8.8.8.8").is_err());
        assert!(local("example.com").is_err());
        assert!(local("127.0.0.1").is_err(), "not this computer either");
    }
}
