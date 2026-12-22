//! Sonos speakers, through their UPnP control on port 1400. No pairing.

use super::super::discover::{agent, xml_tag};
use super::super::{Action, Device};
use super::{http_text, local};
use anyhow::{bail, Result};

/// The room it's in, as the Sonos app names it.
pub fn room(host: &str) -> Option<String> {
    local(host).ok()?;
    let mut r = agent(2).get(&format!("http://{host}:1400/xml/device_description.xml")).call().ok()?;
    let xml = r.body_mut().with_config().limit(256 * 1024).read_to_string().ok()?;
    xml_tag(&xml, "roomName")
}

const AV: (&str, &str) = ("/MediaRenderer/AVTransport/Control", "urn:schemas-upnp-org:service:AVTransport:1");
const RC: (&str, &str) = ("/MediaRenderer/RenderingControl/Control", "urn:schemas-upnp-org:service:RenderingControl:1");

pub fn envelope(service: &str, action: &str, args: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body><u:{action} xmlns:u=\"{service}\"><InstanceID>0</InstanceID>{args}</u:{action}></s:Body></s:Envelope>"
    )
}

fn soap(d: &Device, (path, service): (&str, &str), action: &str, args: &str) -> Result<String> {
    let (s, text) = http_text(d, "POST", path, Some(envelope(service, action, args)), Some(&format!("\"{service}#{action}\"")))?;
    if s >= 400 {
        // 701 to 712: the transport can't do that now; 800 and above: it's grouped under another room.
        match xml_tag(&text, "errorCode").and_then(|c| c.parse::<u32>().ok()) {
            Some(c) if c >= 800 => bail!("{} is grouped with another room; control the room that leads the group", d.name),
            Some(701) => bail!("{} has nothing to play right now", d.name),
            _ => bail!("{} didn't take that", d.name),
        }
    }
    Ok(text)
}

pub fn state(d: &Device) -> Result<String> {
    let v = soap(d, RC, "GetVolume", "<Channel>Master</Channel>")?;
    let t = soap(d, AV, "GetTransportInfo", "")?;
    let playing = xml_tag(&t, "CurrentTransportState").unwrap_or_default();
    Ok(format!("{}, volume {}", if playing == "PLAYING" { "playing" } else { "not playing" }, xml_tag(&v, "CurrentVolume").unwrap_or_default()))
}

pub fn act(d: &Device, a: &Action) -> Result<()> {
    match a {
        Action::Play | Action::On => soap(d, AV, "Play", "<Speed>1</Speed>"),
        Action::Pause | Action::Off | Action::Stop => soap(d, AV, "Pause", ""),
        Action::Next => soap(d, AV, "Next", ""),
        Action::Previous => soap(d, AV, "Previous", ""),
        Action::Volume(v) => soap(d, RC, "SetVolume", &format!("<Channel>Master</Channel><DesiredVolume>{v}</DesiredVolume>")),
        Action::Mute(m) => soap(d, RC, "SetMute", &format!("<Channel>Master</Channel><DesiredMute>{}</DesiredMute>", u8::from(*m))),
        _ => return Err(super::cannot(d, a)),
    }
    .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn soap_body() {
        let e = envelope(RC.1, "SetVolume", "<Channel>Master</Channel><DesiredVolume>20</DesiredVolume>");
        assert!(e.contains("<u:SetVolume xmlns:u=\"urn:schemas-upnp-org:service:RenderingControl:1\"><InstanceID>0</InstanceID><Channel>Master</Channel><DesiredVolume>20</DesiredVolume></u:SetVolume>"));
    }
}
