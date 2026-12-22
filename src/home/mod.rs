//! Devices on the home network (plan part T): lights, plugs, speakers and TVs the person already
//! has, found on the network and controlled there, with nothing to install.
//!
//! - **Built in, like Projord's own.** "Home" is a connector that's always there
//!   (connectors/mod.rs), so the AI reaches it through connector_tools and connector_call like any
//!   other service, and decides from the request what to find, offer or connect: one device when
//!   the person names one, an overview when they ask what can be connected. Nothing here suggests.
//! - **Looking only when asked.** The network is searched only when a request needs it (finding
//!   devices, or connecting one not seen yet), never at start: searching a work network can set
//!   off its security alarms.
//! - **The person's yes for each device.** A device is used only once connected, which the person
//!   asks for. Devices that pair with a button (Hue, Nanoleaf) need that press too. What's
//!   connected is kept in home.json; a device's key, if it gives one, in the credential store.
//! - **Asking first.** Anything named as a lock, door, garage, gate or alarm waits for the
//!   person's spoken yes before every change (screen_guard.rs).
//! - **On this network only.** Panoram talks to the devices directly; nothing goes to Projord or
//!   the devices' makers.

pub mod color;
pub mod discover;
mod drivers;

use crate::connectors::mcp::Tool;
use crate::connectors::Out;
use crate::ui_state::UiHandle;
use anyhow::{anyhow, bail, Result};
use crossbeam_channel::Sender;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Who made a device, which says how Panoram talks to it.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Brand {
    Hue,
    Lifx,
    Wiz,
    Shelly,
    Elgato,
    Nanoleaf,
    Wled,
    Roku,
    Sonos,
    // Found, not controlled yet: each says what will control it.
    HomeAssistant,
    Cast,
    Printer,
    HomeKit,
    Matter,
    Tv,
    Other,
}

impl Brand {
    pub fn name(self) -> &'static str {
        match self {
            Brand::Hue => "Philips Hue",
            Brand::Lifx => "LIFX",
            Brand::Wiz => "WiZ",
            Brand::Shelly => "Shelly",
            Brand::Elgato => "Elgato",
            Brand::Nanoleaf => "Nanoleaf",
            Brand::Wled => "WLED",
            Brand::Roku => "Roku",
            Brand::Sonos => "Sonos",
            Brand::HomeAssistant => "Home Assistant",
            Brand::Cast => "Google Cast",
            Brand::Printer => "printer",
            Brand::HomeKit => "Apple Home accessory",
            Brand::Matter => "Matter device",
            Brand::Tv => "TV",
            Brand::Other => "device",
        }
    }

    /// What it is, for the AI and for "what can you control?".
    pub fn kind(self) -> &'static str {
        match self {
            Brand::Hue | Brand::Lifx | Brand::Wiz | Brand::Elgato | Brand::Nanoleaf | Brand::Wled => "lights",
            Brand::Shelly => "switches, plugs, lights and covers",
            Brand::Roku | Brand::Tv => "TV",
            Brand::Sonos => "speakers",
            Brand::Cast => "TVs and speakers",
            Brand::Printer => "printer",
            Brand::HomeAssistant => "smart home hub",
            Brand::HomeKit | Brand::Matter | Brand::Other => "device",
        }
    }

    /// Whether Panoram can control it now.
    pub fn controllable(self) -> bool {
        matches!(self, Brand::Hue | Brand::Lifx | Brand::Wiz | Brand::Shelly | Brand::Elgato | Brand::Nanoleaf | Brand::Wled | Brand::Roku | Brand::Sonos)
    }

    /// For one Panoram finds but can't control yet: why, for the AI to say in its own words.
    fn not_yet(self) -> &'static str {
        match self {
            Brand::HomeAssistant => "Panoram can't use Home Assistant yet; connecting it is planned",
            Brand::Cast => "Panoram can't cast or control Google Cast devices yet",
            Brand::Printer => "Panoram can't check or use printers yet",
            Brand::HomeKit => "it's an Apple Home accessory; Panoram can't control Apple Home yet",
            Brand::Matter => "it's a Matter device; Panoram can't control Matter devices yet",
            Brand::Tv => "Panoram can't control this TV yet",
            _ => "Panoram can't control this kind of device yet",
        }
    }
}

/// A device on the network: found, or connected (home.json).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Device {
    /// Stays the same when its address changes: the brand and its serial or hardware address.
    pub id: String,
    pub brand: Brand,
    /// Its own name, as its app shows it when the device says.
    pub name: String,
    pub host: String,
    pub port: u16,
    /// What its driver needs to know: a model, a generation.
    #[serde(default)]
    pub extra: String,
}

/// Something in a device that can be controlled by name: a light, a room, a switch, the device.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub name: String,
    /// light, room, switch, cover, speaker, tv.
    pub kind: &'static str,
    /// Which part, for the driver ("" for the whole device).
    pub key: String,
}

/// What to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    On,
    Off,
    /// 0 to 100.
    Brightness(u8),
    Color([u8; 3]),
    /// Kelvin.
    Temperature(u32),
    /// 0 to 100.
    Volume(u8),
    Play,
    Pause,
    Next,
    Previous,
    Mute(bool),
    Open,
    Close,
    Stop,
    /// A remote's button, by name (home, back, up, select, input hdmi1).
    Press(String),
}

impl Action {
    pub fn parse(action: &str, value: &Value) -> Result<Action> {
        let num = || -> Result<f64> {
            value.as_f64().or_else(|| value.as_str().and_then(|s| s.trim().trim_end_matches(['%', 'k', 'K']).trim().parse().ok())).ok_or_else(|| anyhow!("{action} needs a number as its value"))
        };
        let pct = || -> Result<u8> { Ok(num()?.round().clamp(0.0, 100.0) as u8) };
        Ok(match action.trim().to_lowercase().replace([' ', '-'], "_").as_str() {
            "on" | "turn_on" => Action::On,
            "off" | "turn_off" => Action::Off,
            "brightness" | "dim" => Action::Brightness(pct()?),
            "color" | "colour" => {
                let s = value.as_str().ok_or_else(|| anyhow!("color needs a colour name or #rrggbb as its value"))?;
                Action::Color(color::parse(s).ok_or_else(|| anyhow!("{s} isn't a colour Panoram knows; give #rrggbb"))?)
            }
            "temperature" | "white" | "warmth" => Action::Temperature(num()?.round().clamp(1500.0, 9000.0) as u32),
            "volume" => Action::Volume(pct()?),
            "play" => Action::Play,
            "pause" => Action::Pause,
            "next" | "skip" => Action::Next,
            "previous" | "back_track" => Action::Previous,
            "mute" => Action::Mute(true),
            "unmute" => Action::Mute(false),
            "open" => Action::Open,
            "close" => Action::Close,
            "stop" => Action::Stop,
            "press" | "button" | "key" => Action::Press(value.as_str().ok_or_else(|| anyhow!("press needs a button name as its value"))?.to_string()),
            other => bail!("{other} isn't an action; use one of on, off, brightness, color, temperature, volume, play, pause, next, previous, mute, unmute, open, close, stop, press"),
        })
    }

    /// Changes the person must say yes to first on a part named like a lock or a door.
    fn changes(&self) -> bool {
        !matches!(self, Action::Volume(_) | Action::Play | Action::Pause | Action::Next | Action::Previous | Action::Mute(_))
    }
}

/// Words in a part's name that make every change wait for the person's spoken yes.
const ASK_FIRST: &[&str] = &["lock", "door", "garage", "gate", "alarm", "security", "oven", "stove", "heater", "boiler", "valve"];

pub fn asks_first(name: &str) -> bool {
    let n = name.to_lowercase();
    n.split(|c: char| !c.is_alphanumeric()).any(|w| ASK_FIRST.iter().any(|a| w == *a || w == format!("{a}s")))
}

// ───────────────────────────── Connected devices ─────────────────────────────

fn saved_path() -> std::path::PathBuf {
    crate::config::app_dir().join("home.json")
}

pub fn connected() -> Vec<Device> {
    std::fs::read_to_string(saved_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save(list: &[Device]) -> Result<()> {
    std::fs::write(saved_path(), serde_json::to_string_pretty(list)?)?;
    Ok(())
}

fn remember(d: &Device) -> Result<()> {
    let mut list = connected();
    list.retain(|x| x.id != d.id);
    list.push(d.clone());
    save(&list)
}

#[cfg(not(feature = "local-servers"))]
const STORE: &str = "Panoram";
#[cfg(feature = "local-servers")]
const STORE: &str = crate::local_servers::APP_NAME;

/// A device's key (a Hue bridge's user name, a Nanoleaf token), in the credential store.
pub(crate) fn key_of(id: &str) -> Option<String> {
    keyring::Entry::new(STORE, &format!("home-{id}")).ok()?.get_password().ok()
}

fn save_key(id: &str, key: &str) -> Result<()> {
    keyring::Entry::new(STORE, &format!("home-{id}"))?.set_password(key).map_err(|e| anyhow!("couldn't save the device's key in this computer's credential store: {e}"))
}

fn forget_key(id: &str) {
    if let Ok(e) = keyring::Entry::new(STORE, &format!("home-{id}")) {
        let _ = e.delete_credential();
    }
}

/// The last search's results, kept for a few minutes.
static FOUND: Mutex<Option<(Instant, Vec<Device>)>> = Mutex::new(None);
const FOUND_KEPT: Duration = Duration::from_secs(300);

fn last_found() -> Option<Vec<Device>> {
    FOUND.lock().ok()?.as_ref().filter(|(at, _)| at.elapsed() < FOUND_KEPT).map(|(_, f)| f.clone())
}

/// What Pano says before its first search on a computer. True on every system: macOS and Windows
/// ask the person the first time Panoram uses the local network, Linux doesn't, and a system that
/// starts asking later is covered too.
pub const NETWORK_NOTICE: &str = "If your computer asks whether I can use your network, choose Allow.";

/// Says [`NETWORK_NOTICE`] once on this computer, before the first search, and holds the search
/// (which is what makes the system ask) until it's been said and had time to be read.
fn notice_first_search(say: &dyn Fn(&str)) {
    let marker = crate::config::app_dir().join("home-network-notice");
    if marker.exists() {
        return;
    }
    say(NETWORK_NOTICE);
    let _ = std::fs::write(&marker, "");
    wait_until_said(NETWORK_NOTICE);
}

/// Waits for Pano's voice to start on `line` (it may be finishing something else), then to stop,
/// and at least the time it takes to read it in the bar, for someone with spoken replies off.
fn wait_until_said(line: &str) {
    let words = line.split_whitespace().count() as u64;
    let read = Duration::from_millis(1200 + words * 260);
    let started = Instant::now();
    while started.elapsed() < Duration::from_millis(1500) && !crate::voice::speaking_now() {
        std::thread::sleep(Duration::from_millis(50));
    }
    // A voice that never stops can't hold the search for ever.
    while crate::voice::speaking_now() && started.elapsed() < read * 3 {
        std::thread::sleep(Duration::from_millis(50));
    }
    while started.elapsed() < read {
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Where the person lets Panoram on the network again, if they turned it down.
fn where_to_allow() -> &'static str {
    if cfg!(target_os = "macos") {
        "in System Settings, under Privacy & Security, then Local Network"
    } else if cfg!(windows) {
        "in Windows Security, under Firewall & network protection, then Allow an app through firewall"
    } else {
        "in your firewall's settings"
    }
}

/// Whether the last search heard nothing at all from the network: not even other computers
/// announcing themselves, which usually means Panoram isn't allowed on it.
static HEARD_NOTHING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Searches the network now (a few seconds) and keeps what it found. `say` tells the person what's
/// about to happen, when the system is about to ask them something.
pub fn search(say: &dyn Fn(&str)) -> Vec<Device> {
    notice_first_search(say);
    let (found, heard) = discover::all(discover::WAIT);
    HEARD_NOTHING.store(!heard, std::sync::atomic::Ordering::Relaxed);
    crate::logs::append("home", &format!("searched the network: {} devices{}", found.len(), if heard { "" } else { ", nothing heard at all" }));
    if let Ok(mut f) = FOUND.lock() {
        *f = Some((Instant::now(), found.clone()));
    }
    // A connected device that moved to a new address is followed there.
    let mut list = connected();
    let mut moved = false;
    for d in list.iter_mut() {
        if let Some(n) = found.iter().find(|n| n.id == d.id && (n.host != d.host || n.port != d.port)) {
            d.host = n.host.clone();
            d.port = n.port;
            moved = true;
        }
    }
    if moved {
        let _ = save(&list);
    }
    found
}

// ───────────────────────────── For the AI ─────────────────────────────

pub const ID: &str = "home";

pub fn tools() -> Vec<Tool> {
    let t = |name: &str, description: &str, schema: Value, read_only: bool| Tool { name: name.into(), description: description.into(), schema, read_only: Some(read_only), destructive: Some(false) };
    let device = json!({ "type": "string", "description": "The device, light, room or switch by name, as devices gives it" });
    vec![
        t("devices", "The devices connected to Panoram on this network, each with its lights, rooms or switches and whether they're on, and devices found nearby that aren't connected. Doesn't search the network.", json!({ "type": "object", "properties": {} }), true),
        t(
            "find",
            "Search this network for devices now (takes a few seconds), for when the user asks what's around, or to connect something not found yet. Says which ones Panoram can control and which it can't yet.",
            json!({ "type": "object", "properties": {} }),
            true,
        ),
        t(
            "connect",
            "Connect one device the user asked for, by its name or brand as find gives it. Some need a button on the device pressed, which Panoram asks the user for out loud.",
            json!({ "type": "object", "properties": { "device": device }, "required": ["device"] }),
            false,
        ),
        t(
            "control",
            "Change a connected device, or a light, room or switch in one. Actions: on, off, brightness (0-100), color (a name or #rrggbb), temperature (kelvin, 2200 warm to 6500 cool), volume (0-100), play, pause, next, previous, mute, unmute, open, close, stop (covers), press (a remote's button: home, back, up, down, left, right, select, power, input hdmi1...). Panoram asks the user out loud first for anything named as a lock, door, garage, gate or alarm.",
            json!({ "type": "object", "properties": {
                "device": device,
                "action": { "type": "string" },
                "value": { "description": "For brightness, color, temperature, volume and press" }
            }, "required": ["device", "action"] }),
            false,
        ),
        t("forget", "Disconnect a device the user asks to, deleting its key from this computer.", json!({ "type": "object", "properties": { "device": device }, "required": ["device"] }), false),
    ]
}

/// The line about Home in what the AI is told with each request (connectors.rs).
pub fn note() -> String {
    let on = connected();
    let names: Vec<String> = on.iter().map(|d| d.name.clone()).collect();
    format!(
        "Home (built in: devices on this network, such as lights, plugs, speakers and TVs; {}; tools: {})",
        if names.is_empty() { "none connected yet".to_string() } else { format!("connected: {}", names.join(", ")) },
        tools().iter().map(|t| t.name.clone()).collect::<Vec<_>>().join(", ")
    )
}

fn out(text: impl Into<String>) -> Result<Out> {
    Ok(Out { text: text.into(), is_error: false })
}

fn norm(s: &str) -> String {
    s.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty() && *w != "the" && *w != "my").collect::<Vec<_>>().join(" ")
}

/// Runs one of Home's tools.
pub fn call(tool: &str, args: &Value, ui: &UiHandle, speak: &Sender<String>) -> Result<Out> {
    match tool {
        "devices" => out(devices_text()),
        "find" => {
            ui.status("Looking for devices on your network".to_string());
            let found = search(&|line: &str| {
                ui.message(line.to_string());
                let _ = speak.send(line.to_string());
            });
            out(found_text(&found))
        }
        "connect" => {
            let said = args["device"].as_str().unwrap_or("").trim();
            out(connect(said, ui, speak)?)
        }
        "control" => {
            let said = args["device"].as_str().unwrap_or("").trim();
            let action = Action::parse(args["action"].as_str().unwrap_or(""), args.get("value").unwrap_or(&Value::Null))?;
            out(control(said, &action, ui)?)
        }
        "forget" => out(forget(args["device"].as_str().unwrap_or(""))?),
        _ => bail!("Home has no tool called {tool}. Its tools: devices, find, connect, control, forget"),
    }
}

fn forget(said: &str) -> Result<String> {
    let mut list = connected();
    let Some(d) = pick(said, &list).cloned() else {
        if list.is_empty() {
            bail!("No devices are connected.");
        }
        bail!("No connected device is called {said}. Connected: {}.", list.iter().map(|d| d.name.as_str()).collect::<Vec<_>>().join(", "));
    };
    list.retain(|x| x.id != d.id);
    forget_key(&d.id);
    save(&list)?;
    crate::logs::append("home", &format!("disconnected {} ({})", d.name, d.brand.name()));
    Ok(format!("Okay, {} is disconnected, and its key is gone from this computer.", d.name))
}

/// Disconnecting by voice (connectors.rs): what Pano says.
pub fn forget_named(said: &str) -> String {
    forget(said).unwrap_or_else(|e| format!("{e:#}"))
}

/// The brands people name, as speech recognition writes them.
const HEARD: &[&str] = &["hue", "philips hue", "hue bridge", "lifx", "life x", "wiz", "shelly", "elgato", "key light", "nanoleaf", "nano leaf", "wled", "roku", "sonos"];

/// Whether a name is a device's: a brand Panoram controls, or a device connected or found.
pub fn names_device(said: &str) -> bool {
    let n = format!(" {} ", norm(said));
    if n.trim().is_empty() {
        return false;
    }
    if HEARD.iter().any(|h| n.contains(&format!(" {h} "))) {
        return true;
    }
    let known = connected().into_iter().chain(last_found().unwrap_or_default().into_iter().filter(|d| d.brand.controllable()));
    known.map(|d| norm(&d.name)).any(|name| name.len() >= 3 && (n.trim() == name || n.contains(&format!(" {name} "))))
}

/// Connecting by voice (connectors.rs): carries on in the background, saying how it went.
pub fn connect_in_background(said: &str, ui: &UiHandle, speak: &Sender<String>) -> String {
    let (said, ui, speak) = (said.to_string(), ui.clone(), speak.clone());
    let _ = std::thread::Builder::new().name("home-connect".into()).spawn(move || {
        let _busy = ui.busy();
        let line = match connect(&said, &ui, &speak) {
            Ok(l) => {
                ui.success(l.clone());
                l
            }
            Err(e) => format!("{e:#}"),
        };
        ui.message(line.clone());
        let _ = speak.send(line);
    });
    "Looking for it on your network.".into()
}

fn devices_text() -> String {
    let on = connected();
    let mut s = String::new();
    if on.is_empty() {
        s.push_str("No devices are connected yet.\n");
    }
    for d in &on {
        match drivers::parts(d) {
            Ok(parts) => {
                s.push_str(&format!("- {} ({}, {})\n", d.name, d.brand.name(), d.brand.kind()));
                for p in parts.iter().filter(|p| !p.key.is_empty()).take(60) {
                    s.push_str(&format!("  - {} ({})\n", p.name, p.kind));
                }
                if let Ok(st) = drivers::state(d) {
                    if !st.is_empty() {
                        s.push_str(&format!("  now: {st}\n"));
                    }
                }
            }
            Err(e) => s.push_str(&format!("- {} ({}): not answering ({e:#})\n", d.name, d.brand.name())),
        }
    }
    let waiting: Vec<Device> = last_found().unwrap_or_default().into_iter().filter(|f| !on.iter().any(|d| d.id == f.id)).collect();
    if !waiting.is_empty() {
        s.push_str("Found on the network, not connected:\n");
        s.push_str(&list_found(&waiting));
    } else {
        s.push_str("(Use find to search the network for others.)\n");
    }
    s
}

fn list_found(found: &[Device]) -> String {
    let mut s = String::new();
    for f in found {
        if f.brand.controllable() {
            s.push_str(&format!("- {} ({}, {}): can be connected\n", f.name, f.brand.name(), f.brand.kind()));
        } else {
            s.push_str(&format!("- {} ({}): {}\n", f.name, f.brand.name(), f.brand.not_yet()));
        }
    }
    s
}

fn found_text(found: &[Device]) -> String {
    let on = connected();
    if found.is_empty() && HEARD_NOTHING.load(std::sync::atomic::Ordering::Relaxed) {
        return format!(
            "Nothing at all answered on this network, not even other computers, so Panoram probably isn't allowed to use it. Tell the user that if they turned down their computer's question about the network, they can allow Panoram {}, and then ask again.",
            where_to_allow()
        );
    }
    if found.is_empty() {
        return "No devices answered on this network. Panoram looks for Philips Hue, LIFX, WiZ, Shelly, Elgato, Nanoleaf, WLED, Roku and Sonos, and notices Google Cast, Apple Home, Matter, Home Assistant and printers. On some networks, such as guest or office ones, devices can't be seen from a computer.".into();
    }
    let (have, new): (Vec<Device>, Vec<Device>) = found.iter().cloned().partition(|f| on.iter().any(|d| d.id == f.id));
    let mut s = String::new();
    if !have.is_empty() {
        s.push_str(&format!("Already connected: {}\n", have.iter().map(|d| d.name.as_str()).collect::<Vec<_>>().join(", ")));
    }
    if !new.is_empty() {
        s.push_str("Found:\n");
        s.push_str(&list_found(&new));
    }
    s
}

/// The device a name means among `list`: its name, or its brand when only one has it.
fn pick<'a>(said: &str, list: &'a [Device]) -> Option<&'a Device> {
    let n = norm(said);
    if n.is_empty() {
        return None;
    }
    list.iter()
        .find(|d| norm(&d.name) == n)
        .or_else(|| list.iter().find(|d| norm(&d.name).contains(&n) || n.contains(&norm(&d.name))))
        .or_else(|| {
            let by_brand: Vec<&Device> = list.iter().filter(|d| n.contains(&norm(d.brand.name())) || norm(d.brand.name()).contains(&n)).collect();
            (by_brand.len() == 1).then(|| by_brand[0])
        })
}

fn connect(said: &str, ui: &UiHandle, speak: &Sender<String>) -> Result<String> {
    if let Some(d) = pick(said, &connected()) {
        return Ok(format!("{} is already connected.", d.name));
    }
    let say = |line: &str| {
        ui.message(line.to_string());
        let _ = speak.send(line.to_string());
    };
    let found = match last_found().filter(|f| pick(said, f).is_some()) {
        Some(f) => f,
        None => {
            ui.status("Looking for devices on your network".to_string());
            search(&say)
        }
    };
    let Some(d) = pick(said, &found).cloned() else {
        let by_brand: Vec<&Device> = found.iter().filter(|d| norm(said).contains(&norm(d.brand.name()))).collect();
        if by_brand.len() > 1 {
            bail!("I found more than one {}: {}. Which one should I connect?", by_brand[0].brand.name(), by_brand.iter().map(|d| d.name.as_str()).collect::<Vec<_>>().join(", "));
        }
        let can: Vec<&str> = found.iter().filter(|d| d.brand.controllable()).map(|d| d.name.as_str()).collect();
        if found.is_empty() && HEARD_NOTHING.load(std::sync::atomic::Ordering::Relaxed) {
            bail!("I couldn't hear anything on your network, so I may not be allowed on it. You can allow Panoram {}, then ask me again.", where_to_allow());
        }
        if can.is_empty() {
            bail!("I couldn't find {said} on your network.");
        }
        bail!("I couldn't find {said} on your network. I did find {}.", can.join(", "));
    };
    if !d.brand.controllable() {
        bail!("I found {}, but {}.", d.name, d.brand.not_yet());
    }
    if let Some(key) = drivers::pair(&d, &say)? {
        save_key(&d.id, &key)?;
    }
    // Its own name, now that it can be asked.
    let mut d = d;
    if let Ok(Some(name)) = drivers::own_name(&d) {
        d.name = name;
    }
    remember(&d)?;
    crate::logs::append("home", &format!("connected {} ({})", d.name, d.brand.name()));
    let parts = drivers::parts(&d).unwrap_or_default();
    let named: Vec<String> = parts.iter().filter(|p| !p.key.is_empty()).take(20).map(|p| p.name.clone()).collect();
    Ok(if named.is_empty() { format!("Connected {} ({}).", d.name, d.brand.name()) } else { format!("Connected {} ({}), with {}.", d.name, d.brand.name(), named.join(", ")) })
}

/// Which connected device and part a name means. "lights" or "all lights" means every light.
fn targets(said: &str) -> Result<Vec<(Device, Part)>> {
    let n = norm(said);
    let on = connected();
    if on.is_empty() {
        bail!("No devices are connected. Use find, then connect the one the user wants.");
    }
    let mut all: Vec<(Device, Part)> = Vec::new();
    for d in &on {
        match drivers::parts(d) {
            Ok(parts) => all.extend(parts.into_iter().map(|p| (d.clone(), p))),
            Err(_) => all.push((d.clone(), Part { name: d.name.clone(), kind: "device", key: String::new() })),
        }
    }
    let exact: Vec<(Device, Part)> = all.iter().filter(|(_, p)| norm(&p.name) == n).cloned().collect();
    if !exact.is_empty() {
        return Ok(exact.into_iter().take(1).collect());
    }
    let near: Vec<(Device, Part)> = all.iter().filter(|(_, p)| { let pn = norm(&p.name); !pn.is_empty() && (pn.contains(&n) || n.contains(&pn)) }).cloned().collect();
    if near.len() == 1 {
        return Ok(near);
    }
    // Every light, every speaker...
    let kind = ["light", "speaker", "tv", "switch", "plug"].into_iter().find(|k| n == *k || n == format!("{k}s") || n == format!("all {k}s") || n == format!("all {k}"));
    if let Some(k) = kind {
        let k = if k == "plug" { "switch" } else { k };
        // A device's own lights count once: a Hue bridge's lights, not its rooms too.
        let every: Vec<(Device, Part)> = all.iter().filter(|(_, p)| p.kind == k).cloned().collect();
        if !every.is_empty() {
            return Ok(every);
        }
    }
    if near.len() > 1 {
        bail!("That could be {}. Ask the user which, or use the exact name.", near.iter().map(|(_, p)| p.name.as_str()).collect::<Vec<_>>().join(", "));
    }
    bail!("Nothing connected is called {said}. Connected: {}", all.iter().map(|(_, p)| p.name.as_str()).collect::<Vec<_>>().join(", "))
}

fn control(said: &str, action: &Action, ui: &UiHandle) -> Result<String> {
    let list = targets(said)?;
    for (_, p) in &list {
        if action.changes() && asks_first(&p.name) {
            let doing = match action {
                Action::On => "turn on",
                Action::Off => "turn off",
                Action::Open => "open",
                Action::Close => "close",
                _ => "change",
            };
            crate::screen_guard::ask_spoken(&format!("Should I {doing} {}?", p.name), &format!("{doing} {}", p.name))?;
        }
    }
    let mut done = Vec::new();
    let mut failed = Vec::new();
    for (d, p) in &list {
        ui.log(format!("{}: {:?} {}", d.brand.name(), action, p.name));
        match drivers::act(d, &p.key, action).or_else(|e| {
            // It may have moved to a new address: search once and try again there.
            if drivers::unreachable(&e) {
                // Not the first search: the system's question, if any, came then.
                search(&|_: &str| {});
                match connected().into_iter().find(|x| x.id == d.id) {
                    Some(moved) if moved.host != d.host => drivers::act(&moved, &p.key, action),
                    _ => Err(e),
                }
            } else {
                Err(e)
            }
        }) {
            Ok(()) => done.push(p.name.clone()),
            Err(e) => failed.push(format!("{} ({e:#})", p.name)),
        }
    }
    let mut s = String::new();
    if !done.is_empty() {
        s.push_str(&format!("Done: {}.", done.join(", ")));
    }
    if !failed.is_empty() {
        if done.is_empty() {
            bail!("Didn't work: {}", failed.join("; "));
        }
        s.push_str(&format!(" Didn't work: {}.", failed.join("; ")));
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actions_parse() {
        assert_eq!(Action::parse("on", &Value::Null).unwrap(), Action::On);
        assert_eq!(Action::parse("brightness", &json!(40)).unwrap(), Action::Brightness(40));
        assert_eq!(Action::parse("brightness", &json!("40%")).unwrap(), Action::Brightness(40));
        assert_eq!(Action::parse("brightness", &json!(140)).unwrap(), Action::Brightness(100));
        assert_eq!(Action::parse("color", &json!("red")).unwrap(), Action::Color([255, 0, 0]));
        assert_eq!(Action::parse("temperature", &json!("2700K")).unwrap(), Action::Temperature(2700));
        assert_eq!(Action::parse("press", &json!("home")).unwrap(), Action::Press("home".into()));
        assert!(Action::parse("explode", &Value::Null).is_err());
        assert!(Action::parse("volume", &Value::Null).is_err());
    }

    #[test]
    fn locks_and_doors_ask_first() {
        assert!(asks_first("Front door lock"));
        assert!(asks_first("Garage"));
        assert!(asks_first("Gates"));
        assert!(!asks_first("Doorbell light strip"), "a word that only starts with door doesn't count");
        assert!(!asks_first("Living room"));
        assert!(!Action::Volume(10).changes());
        assert!(Action::Open.changes());
    }

    fn dev(name: &str, brand: Brand) -> Device {
        Device { id: format!("{name}-id"), brand, name: name.into(), host: "10.0.0.2".into(), port: 80, extra: String::new() }
    }

    #[test]
    fn picks_by_name_or_single_brand() {
        let list = vec![dev("Hue Bridge", Brand::Hue), dev("Living Room", Brand::Sonos), dev("Desk strip", Brand::Wled)];
        assert_eq!(pick("the living room", &list).unwrap().name, "Living Room");
        assert_eq!(pick("my sonos", &list).unwrap().name, "Living Room");
        assert_eq!(pick("philips hue", &list).unwrap().name, "Hue Bridge");
        assert!(pick("roku", &list).is_none());
        let two = vec![dev("Kitchen", Brand::Sonos), dev("Office", Brand::Sonos)];
        assert!(pick("sonos", &two).is_none(), "two of a brand: ask which");
    }
}
