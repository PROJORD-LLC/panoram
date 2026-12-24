//! Training recorder: records you playing a game, as data to teach Panoram's game models.
//!
//! Panoram captures the game's window itself, 20 times a second, shrinks each frame to 640x360
//! and adds it to an H.264 video. In the same step it writes down what you were doing for that
//! frame: the keys and mouse buttons held, how far the mouse moved (raw movement, so turning the
//! camera with a locked cursor counts), the scroll wheel, and where the cursor is when a menu or
//! inventory shows it. Frames and inputs come from one loop, so they line up exactly.
//!
//! Only the game's window is recorded, and only while it's in front: switch to another window
//! and recording pauses, so nothing else you do ends up in the data. Long idle stretches (no
//! input, nothing moving) are left out.
//!
//! Each session is a folder under `training/<game>/`: `video.h264`, `frames.jsonl` (one line per
//! frame in the video, in order, or a `gap` line where recording paused), and `meta.json`.

use anyhow::{anyhow, bail, Result};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const FPS: f64 = 20.0;
pub const WIDTH: u32 = 640;
pub const HEIGHT: u32 = 360;
/// No input for this long and nothing moving on screen: frames are left out until either changes.
const IDLE_AFTER: Duration = Duration::from_secs(5);
/// Video bitrate: about 270 MB an hour.
const BITRATE: u32 = 600_000;

/// What the window shows about a recording.
#[derive(Clone, Default)]
pub struct Status {
    pub active: bool,
    /// The game window being recorded (its title), once found.
    pub window: Option<String>,
    pub game: String,
    /// Recording right now (the game is in front and something is happening).
    pub live: bool,
    /// Why it isn't recording right now, when it isn't.
    pub waiting: Option<String>,
    pub frames: u64,
    pub bytes: u64,
    pub folder: Option<PathBuf>,
    pub error: Option<String>,
}

static STATUS: Mutex<Option<Status>> = Mutex::new(None);
static STOP: AtomicBool = AtomicBool::new(false);
/// The recorded game is in front: Escape belongs to the game then, not to Panoram's off switch.
static GAME_IN_FRONT: AtomicBool = AtomicBool::new(false);
/// Held by whichever recorder is watching the keyboard and mouse (one at a time).
pub(crate) static INPUT_OWNER: Mutex<()> = Mutex::new(());
/// A recording you started wants the keyboard and mouse: the tester recorder lets go of them.
pub(crate) static MANUAL_WANTS: AtomicBool = AtomicBool::new(false);

/// Says a recording you started wants the keyboard and mouse, for as long as it's held.
struct WantInput;

impl WantInput {
    fn new() -> WantInput {
        MANUAL_WANTS.store(true, Ordering::Relaxed);
        WantInput
    }
}

impl Drop for WantInput {
    fn drop(&mut self) {
        MANUAL_WANTS.store(false, Ordering::Relaxed);
    }
}

pub(crate) const INPUTS_NOTE: &str = "frames.jsonl: per frame, keys and mouse buttons held at the frame, every key and button pressed since the previous frame (pressed: catches quick taps), raw mouse movement (dx, dy), wheel (120 per notch), and the cursor (0-1 across the window) when it's showing. A gap line marks where recording paused; the frame after it starts a new clip.";

pub fn status() -> Option<Status> {
    STATUS.lock().ok()?.clone()
}

pub fn is_active() -> bool {
    status().is_some_and(|s| s.active)
}

/// Whether Escape should be left to the game (it opens Minecraft's menu, for one).
pub fn game_in_front() -> bool {
    GAME_IN_FRONT.load(Ordering::Relaxed)
}

/// Where recordings go.
pub fn root() -> PathBuf {
    crate::config::app_dir().join("training")
}

fn set(f: impl FnOnce(&mut Status)) {
    if let Ok(mut s) = STATUS.lock() {
        if let Some(st) = s.as_mut() {
            f(st);
        }
    }
}

/// A folder-safe version of a name.
fn slug(s: &str) -> String {
    let t: String = s
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect();
    let t = t.split('-').filter(|w| !w.is_empty()).collect::<Vec<_>>().join("-");
    if t.is_empty() {
        "game".into()
    } else {
        t
    }
}

/// Start recording. `game` picks the window (the first window in front whose title contains it;
/// empty: whatever program you switch to, named automatically).
pub fn start(game: &str) -> Result<()> {
    if !cfg!(windows) {
        bail!("Recording gameplay works on Windows only for now.");
    }
    if is_active() {
        bail!("Already recording. Stop it first.");
    }
    STOP.store(false, Ordering::Relaxed);
    if let Ok(mut s) = STATUS.lock() {
        *s = Some(Status {
            active: true,
            game: game.trim().to_string(),
            waiting: Some(if game.trim().is_empty() { "switch to the game".into() } else { format!("switch to {}", game.trim()) }),
            ..Default::default()
        });
    }
    let game = game.trim().to_string();
    std::thread::Builder::new()
        .name("recorder".into())
        .spawn(move || {
            if let Err(e) = win::run(&game) {
                set(|s| s.error = Some(format!("{e:#}")));
            }
            GAME_IN_FRONT.store(false, Ordering::Relaxed);
            set(|s| {
                s.active = false;
                s.live = false;
                s.waiting = None;
            });
        })
        .map_err(|e| anyhow!("can't start the recorder: {e}"))?;
    Ok(())
}

pub fn stop() {
    STOP.store(true, Ordering::Relaxed);
}

/// A recording asked for by voice.
#[derive(Debug, PartialEq)]
pub enum Voice {
    Start { game: String },
    Stop,
    /// Tester recording: stop for now / go on.
    Pause,
    Resume,
}

/// "Record me playing Minecraft", "start recording minecraft", "stop recording". Matched here,
/// without the AI. Anything said after the game ("…, chopping trees") is ignored: the game is
/// the words before a comma or a word like "doing", else the longest run that names an open
/// window, else the first word.
pub fn voice(text: &str, titles: &[String]) -> Option<Voice> {
    // Lowercase words, keeping commas (they end the game's name).
    let soft: String = text
        .to_lowercase()
        .replace('\u{2019}', "'")
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '\'' || c == ',' { c } else { ' ' })
        .collect();
    let soft = soft.replace(',', " , ").split_whitespace().collect::<Vec<_>>().join(" ");
    let words = |s: &str| -> Vec<String> { s.split(' ').filter(|w| !w.is_empty() && *w != ",").map(str::to_string).collect() };
    const FILLER: &[&str] = &["hey", "panoram", "panorama", "pano", "okay", "ok", "please", "can", "you", "now", "so", "alright"];
    let only_filler = |s: &str| words(s).iter().all(|w| FILLER.contains(&w.as_str()));
    const STOP_PHRASES: &[&str] = &[
        "stop recording", "stop the recording", "end recording", "end the recording", "finish recording",
        "stop recording me", "stop recording gameplay", "done recording",
    ];
    let plain = words(&soft).into_iter().filter(|w| !FILLER.contains(&w.as_str())).collect::<Vec<_>>().join(" ");
    if STOP_PHRASES.contains(&plain.as_str()) {
        return Some(Voice::Stop);
    }
    const PAUSE: &[&str] = &["pause recording", "pause the recording", "pause training", "pause tester recording"];
    const RESUME: &[&str] = &["resume recording", "resume the recording", "continue recording", "unpause recording", "resume training"];
    if PAUSE.contains(&plain.as_str()) {
        return Some(Voice::Pause);
    }
    if RESUME.contains(&plain.as_str()) {
        return Some(Voice::Resume);
    }
    const STARTS: &[&str] = &[
        "start recording me playing", "start recording my gameplay of", "start recording my gameplay",
        "start recording gameplay of", "start recording gameplay", "record me playing", "record my gameplay of",
        "record my gameplay", "record gameplay of", "record gameplay", "record training for", "record training",
        "start recording",
    ];
    let rest = STARTS.iter().find_map(|p| {
        let i = soft.find(p)?;
        let after = &soft[i + p.len()..];
        (only_filler(&soft[..i]) && (after.is_empty() || after.starts_with(' '))).then(|| after.trim().to_string())
    })?;
    let rest = rest.trim_start_matches(", ").trim_end_matches(" please").to_string();
    for sep in [" , ", " doing ", " for ", " while ", " practicing ", " practising "] {
        if let Some(i) = rest.find(sep) {
            return Some(Voice::Start { game: words(&rest[..i]).join(" ") });
        }
    }
    let w = words(&rest);
    if w.is_empty() {
        return Some(Voice::Start { game: String::new() });
    }
    // The longest run of leading words that names an open window is the game.
    let titles: Vec<String> = titles.iter().map(|t| t.to_lowercase()).collect();
    for k in (1..=w.len()).rev() {
        let g = w[..k].join(" ");
        if titles.iter().any(|t| t.contains(&g)) {
            return Some(Voice::Start { game: g });
        }
    }
    Some(Voice::Start { game: w[0].clone() })
}
/// Programs that run something else, so their own name says nothing about what you're doing.
pub(crate) fn is_host(name: &str) -> bool {
    const HOSTS: &[&str] = &[
        "java", "javaw", "java(tm) platform se binary", "openjdk platform binary", "python", "pythonw", "node",
        "electron", "chrome", "google chrome", "msedge", "microsoft edge", "firefox", "opera", "opera internet browser",
        "brave", "brave browser", "vivaldi", "applicationframehost", "application frame host", "safari", "chromium", "arc",
        "python3", "wine", "wine64-preloader", "wine-preloader",
    ];
    HOSTS.contains(&name)
}

/// A window title down to the program's or game's name: "Minecraft* 1.21.4 - Singleplayer" is
/// Minecraft, "2048 • Play the Free Online Game - Google Chrome" is 2048.
pub(crate) fn clean_title(title: &str) -> String {
    let mut t = title.trim().to_string();
    for browser in [" - Google Chrome", " - Microsoft\u{200b} Edge", " - Microsoft Edge", " \u{2014} Mozilla Firefox", " - Mozilla Firefox", " - Opera", " - Brave", " - Vivaldi", " - Chromium"] {
        if let Some(i) = t.find(browser) {
            t.truncate(i);
        }
    }
    // Browsers add "and N more pages" or a profile name; keep the first part of the title.
    for sep in [" - ", " \u{2014} ", " \u{2013} ", " \u{2022} ", " | ", ": "] {
        if let Some(i) = t.find(sep) {
            t.truncate(i);
        }
    }
    // A trailing note in brackets: "(64-bit, DX11)".
    if let Some(i) = t.find(" (") {
        if t.trim_end().ends_with(')') {
            t.truncate(i);
        }
    }
    // Version numbers after the name ("1.21.4", "v2.0") go; a name that is a number (2048) stays.
    let is_version = |w: &str| !w.is_empty() && w.trim_start_matches('v').chars().all(|c| c.is_ascii_digit() || c == '.') && w.trim_start_matches('v').chars().any(|c| c.is_ascii_digit());
    let words: Vec<&str> = t
        .split_whitespace()
        .map(|w| w.trim_end_matches('*'))
        .enumerate()
        .filter(|(i, w)| !w.is_empty() && (*i == 0 || !is_version(w)))
        .map(|(_, w)| w)
        .collect();
    let out = words.join(" ");
    if out.is_empty() {
        title.trim().to_string()
    } else {
        out
    }
}

/// One frame's inputs.
#[derive(Default, Clone)]
pub(crate) struct Inputs {
    keys: Vec<u16>,
    buttons: u8,
    dx: i64,
    dy: i64,
    wheel: i64,
    /// Any key or button went down since the last frame.
    pressed: bool,
    /// Keys and buttons that went down since the last frame, even if already let go: a quick tap
    /// can start and end between two frames.
    tapped: Vec<u16>,
    tapped_buttons: u8,
    /// Who made the events since the last frame (crate::actor), first one first.
    actors: Vec<String>,
    /// Who pressed each key or button still held (buttons as BUTTON_KEY + their number).
    held_by: std::collections::HashMap<u16, String>,
}

/// Mouse buttons in `Inputs::held_by`: past every key code.
const BUTTON_KEY: u16 = 0xF000;

impl Inputs {
    /// Notes who made an event.
    fn by(&mut self, actor: &str) {
        if !self.actors.iter().any(|a| a == actor) {
            self.actors.push(actor.to_string());
        }
    }

    /// Mouse buttons that went down since the last frame, by name.
    pub(crate) fn clicked(&self) -> Vec<&'static str> {
        (0..5).filter(|i| self.tapped_buttons & (1 << i) != 0).map(|i| BUTTON_NAMES[i]).collect()
    }

    /// Key presses since the last frame (repeats included).
    pub(crate) fn key_presses(&self) -> usize {
        self.tapped.len()
    }

    /// The scroll wheel since the last frame (120 per notch).
    pub(crate) fn wheel(&self) -> i64 {
        self.wheel
    }

    /// Records typing without what was typed: every key that types a character becomes "typed"
    /// (HIDDEN_KEY). Enter, Tab, Backspace, arrows, function keys and shortcuts (with Ctrl, Alt
    /// or the Windows key held, but not Ctrl+Alt, which types characters on some keyboards) stay.
    /// On a Mac, Option types characters (Option+E, Option+2) and Command (recorded as the Windows
    /// key) makes the shortcuts, so Option alone doesn't count as a shortcut there.
    pub(crate) fn hide_typing(&mut self) {
        let held = |vks: &[u16]| self.keys.iter().any(|k| vks.contains(k));
        let (ctrl, alt, win) = (held(&[0x11, 0xa2, 0xa3]), held(&[0x12, 0xa4, 0xa5]), held(&[0x5b, 0x5c]));
        let alt = alt && !cfg!(target_os = "macos");
        if (ctrl || alt || win) && !(ctrl && alt) {
            return;
        }
        let hide = |vk: &mut u16| {
            if types_character(*vk) {
                *vk = HIDDEN_KEY;
            }
        };
        self.tapped.iter_mut().for_each(hide);
        self.keys.iter_mut().for_each(hide);
        self.keys.dedup();
        let held_by: Vec<(u16, String)> = self.held_by.drain().collect();
        for (mut k, who) in held_by {
            hide(&mut k);
            self.held_by.insert(k, who);
        }
    }

    /// A key (`vk`, Windows' key code, which every platform's recording uses) went down or up.
    /// Every press counts, as on Windows: "hello" typed within one frame keeps both l's. A key
    /// held down repeating counts once, also as on Windows.
    #[cfg_attr(windows, allow(dead_code))] // Windows' raw input fills these in itself (win::on_input)
    pub(crate) fn key(&mut self, vk: u16, down: bool, who: String) {
        if vk == 0 {
            return;
        }
        self.by(&who);
        if !down {
            self.keys.retain(|x| *x != vk);
            self.held_by.remove(&vk);
            return;
        }
        if !self.keys.contains(&vk) {
            self.keys.push(vk);
            self.held_by.insert(vk, who);
            self.tapped.push(vk);
            self.pressed = true;
        }
    }

    /// Mouse button `i` (left, right, middle, back, forward) went down or up.
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) fn button(&mut self, i: usize, down: bool, who: String) {
        if i >= BUTTON_NAMES.len() {
            return;
        }
        self.by(&who);
        if down {
            self.buttons |= 1 << i;
            self.tapped_buttons |= 1 << i;
            self.pressed = true;
            self.held_by.insert(BUTTON_KEY + i as u16, who);
        } else {
            self.buttons &= !(1 << i);
            self.held_by.remove(&(BUTTON_KEY + i as u16));
        }
    }

    /// The mouse moved by (`dx`, `dy`), as the device reported it (so turning a game's camera
    /// with the cursor locked counts too).
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) fn moved(&mut self, dx: i64, dy: i64, who: String) {
        self.by(&who);
        self.dx += dx;
        self.dy += dy;
    }

    /// The wheel turned: 120 per notch, positive away from you, as on Windows.
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) fn scrolled(&mut self, delta: i64, who: String) {
        self.by(&who);
        self.wheel += delta;
    }

    /// Ctrl+Alt+P (Control+Option+P on a Mac), which pauses and resumes recording, is held.
    #[cfg_attr(windows, allow(dead_code))] // Windows asks the keyboard itself (GetAsyncKeyState)
    pub(crate) fn pause_keys(&self) -> bool {
        let held = |vks: &[u16]| self.keys.iter().any(|k| vks.contains(k));
        held(&[0x11, 0xa2, 0xa3]) && held(&[0x12, 0xa4, 0xa5]) && (held(&[0x50]) || self.tapped.contains(&0x50))
    }

    /// Who acted in this frame: whoever made its events, else whoever holds what's held, else
    /// whoever Pano is acting for (choosing to wait is a step too), else the person.
    pub(crate) fn step_actors(&self, acting: Option<String>) -> Vec<String> {
        let mut who = self.actors.clone();
        if who.is_empty() {
            let mut held: Vec<&String> = self.held_by.values().collect();
            held.sort();
            held.dedup();
            who = held.into_iter().cloned().collect();
        }
        if who.is_empty() {
            who.push(acting.unwrap_or_else(|| crate::actor::PERSON.to_string()));
        }
        who
    }
}

/// A key that typed a character in a field whose text isn't recorded: named "typed".
const HIDDEN_KEY: u16 = 0xFE00;

/// Keys that type a character: space, digits, letters, the number pad and punctuation.
fn types_character(vk: u16) -> bool {
    matches!(vk, 0x20 | 0x30..=0x39 | 0x41..=0x5a | 0x60..=0x6f | 0xba..=0xc0 | 0xdb..=0xdf | 0xe2)
}

/// A key's name in the data.
fn key_name(vk: u16) -> String {
    match vk {
        HIDDEN_KEY => "typed".into(),
        0x08 => "backspace".into(),
        0x09 => "tab".into(),
        0x0d => "enter".into(),
        0x10 | 0xa0 | 0xa1 => "shift".into(),
        0x11 | 0xa2 | 0xa3 => "ctrl".into(),
        0x12 | 0xa4 | 0xa5 => "alt".into(),
        0x14 => "capslock".into(),
        0x1b => "escape".into(),
        0x20 => "space".into(),
        0x25 => "left".into(),
        0x26 => "up".into(),
        0x27 => "right".into(),
        0x28 => "down".into(),
        0x30..=0x39 | 0x41..=0x5a => ((vk as u8) as char).to_ascii_lowercase().to_string(),
        0x70..=0x87 => format!("f{}", vk - 0x6f),
        0xba => ";".into(),
        0xbb => "=".into(),
        0xbc => ",".into(),
        0xbd => "-".into(),
        0xbe => ".".into(),
        0xbf => "/".into(),
        0xc0 => "`".into(),
        0xdb => "[".into(),
        0xdc => "\\".into(),
        0xdd => "]".into(),
        0xde => "'".into(),
        _ => format!("vk{vk}"),
    }
}

/// Shrinks a captured picture to `w`x`h` RGB by averaging each block of pixels (up to 4x4 samples
/// a block). Much faster than a general resize: a full-HD frame takes a few milliseconds, where
/// the recorder has 50 for each frame.
/// A square of `img` at `size`x`size` covering `share` of its height, around `center` (0-1 in the
/// picture; kept inside it), and where its center ended up. Panoram records it with each frame
/// and its learned models see it: the detail around the pointer that the shrunk frame loses.
pub(crate) fn square(img: &image::RgbaImage, center: [f64; 2], share: f64, size: u32) -> (Vec<u8>, [f64; 2]) {
    let (w, h) = img.dimensions();
    let side = ((h as f64 * share).round() as u32).clamp(16, w.min(h));
    let half = side as f64 / 2.0;
    let cx = (center[0] * w as f64).clamp(half, w as f64 - half);
    let cy = (center[1] * h as f64).clamp(half, h as f64 - half);
    let (x, y) = ((cx - half).round() as u32, (cy - half).round() as u32);
    let crop = image::imageops::crop_imm(img, x.min(w - side), y.min(h - side), side, side).to_image();
    (shrink(&crop, size, size), [cx / w as f64, cy / h as f64])
}

pub(crate) fn shrink(img: &image::RgbaImage, w: u32, h: u32) -> Vec<u8> {
    let (sw, sh) = img.dimensions();
    let src = img.as_raw();
    let mut out = Vec::with_capacity((w * h * 3) as usize);
    for oy in 0..h {
        let y0 = (oy as u64 * sh as u64 / h as u64) as u32;
        let y1 = (((oy + 1) as u64 * sh as u64 / h as u64) as u32).max(y0 + 1).min(sh);
        let ystep = ((y1 - y0) / 4).max(1);
        for ox in 0..w {
            let x0 = (ox as u64 * sw as u64 / w as u64) as u32;
            let x1 = (((ox + 1) as u64 * sw as u64 / w as u64) as u32).max(x0 + 1).min(sw);
            let xstep = ((x1 - x0) / 4).max(1);
            let (mut r, mut g, mut b, mut n) = (0u32, 0u32, 0u32, 0u32);
            let mut y = y0;
            while y < y1 {
                let row = (y * sw) as usize * 4;
                let mut x = x0;
                while x < x1 {
                    let i = row + x as usize * 4;
                    r += src[i] as u32;
                    g += src[i + 1] as u32;
                    b += src[i + 2] as u32;
                    n += 1;
                    x += xstep;
                }
                y += ystep;
            }
            let n = n.max(1);
            out.extend_from_slice(&[(r / n) as u8, (g / n) as u8, (b / n) as u8]);
        }
    }
    out
}

const BUTTON_NAMES: [&str; 5] = ["left", "right", "middle", "back", "forward"];

/// What every platform shares: the clip being written, the screen stream and the inputs taken
/// since the last frame. Windows' own window and input calls are in `win`; the Training Program's
/// layer for every platform is tester/os.
mod imp {
    use super::*;
    use openh264::encoder::{BitRate, Encoder, EncoderConfig, FrameRate, RateControlMode};
    use openh264::formats::{RgbSliceU8, YUVBuffer};
    use openh264::OpenH264API;
    use std::io::Write;
    use crate::lock::FileOut;

    pub(crate) static INPUTS: Mutex<Option<Inputs>> = Mutex::new(None);

    /// The inputs since the last call: movement and wheel are reset, held keys and buttons stay.
    pub fn take_inputs() -> Inputs {
        let Ok(mut g) = INPUTS.lock() else { return Inputs::default() };
        let Some(inp) = g.as_mut() else { return Inputs::default() };
        let out = inp.clone();
        inp.dx = 0;
        inp.dy = 0;
        inp.wheel = 0;
        inp.pressed = false;
        inp.tapped.clear();
        inp.tapped_buttons = 0;
        inp.actors.clear();
        out
    }

    /// How many times a second the monitor showing the middle of `rect` refreshes (60 if unknown).
    pub fn refresh_hz(rect: (i32, i32, u32, u32)) -> u32 {
        let center = (rect.0 + rect.2 as i32 / 2, rect.1 + rect.3 as i32 / 2);
        xcap::Monitor::from_point(center.0, center.1)
            .and_then(|m| m.frequency())
            .map(|f| f.round() as u32)
            .ok()
            .filter(|f| *f >= 24)
            .unwrap_or(60)
    }

    /// Average difference between two frames, sampled sparsely (0-255).
    pub fn change(a: &[u8], b: &[u8]) -> f64 {
        if a.len() != b.len() || a.is_empty() {
            return 255.0;
        }
        let (mut sum, mut n) = (0u64, 0u64);
        for i in (0..a.len()).step_by(3 * 13) {
            sum += a[i].abs_diff(b[i]) as u64;
            n += 1;
        }
        sum as f64 / n.max(1) as f64
    }

    /// Captures a window's inside, shrunk to a set size, as RGB bytes.
    ///
    /// Frames come from a GPU stream of the window's area (DXGI desktop duplication on Windows,
    /// ScreenCaptureKit on macOS, through xcap): a few milliseconds a frame even while a game
    /// draws, where copying the screen the ordinary way can take 150 ms then. The stream only
    /// sends a frame when the picture changes, so the last one is reused until it does. If the
    /// stream can't start (some exclusive-fullscreen games), each frame is copied the ordinary way
    /// instead. Linux always copies (X11's GetImage through xcap): xcap streams only whole
    /// monitors there, and on X11 that's a copy a frame too.
    pub struct Grabber {
        monitor: Option<(xcap::Monitor, i32, i32)>,
        stream: Option<Stream>,
        /// The stream failed for this area: copy instead until the area changes.
        no_stream: Option<(u32, u32, u32, u32)>,
        /// Pictures a second the stream delivers.
        fps: u32,
        /// The last picture at full size, kept when asked for (grab_detail). Shared, so the
        /// Training Program can keep it for a keyframe without copying it.
        full: Option<std::sync::Arc<image::RgbaImage>>,
        keep_full: bool,
        /// The last grab got a picture the screen hadn't shown before (or copied one).
        fresh: bool,
    }

    #[cfg(any(windows, target_os = "macos"))]
    struct Stream {
        recorder: xcap::VideoRecorder,
        frames: xcap::FrameReceiver,
        area: (u32, u32, u32, u32),
        /// The last frame, shrunk, at this output size.
        last: Option<(Vec<u8>, (u32, u32))>,
        /// A frame `wait` received, not yet taken.
        pending: Option<xcap::Frame>,
        started: Instant,
    }

    #[cfg(any(windows, target_os = "macos"))]
    impl Drop for Stream {
        fn drop(&mut self) {
            let _ = self.recorder.stop();
        }
    }

    /// No stream on Linux (see [`Grabber`]): never made, so every frame is copied.
    #[cfg(not(any(windows, target_os = "macos")))]
    struct Stream {
        area: (u32, u32, u32, u32),
    }

    impl Grabber {
        pub fn new() -> Grabber {
            Grabber::at(30)
        }

        /// A grabber whose stream delivers `fps` pictures a second (at least as many as are taken).
        pub fn at(fps: u32) -> Grabber {
            Grabber { monitor: None, stream: None, no_stream: None, fps, full: None, keep_full: false, fresh: false }
        }

        /// Asks the stream for up to `fps` pictures a second from now on.
        pub fn set_fps(&mut self, fps: u32) {
            if fps != self.fps {
                self.fps = fps;
                self.stream = None;
            }
        }

        /// Waits up to `timeout` for the screen to show something new (the stream only delivers
        /// a picture when one was drawn). False if nothing came, or there's no stream to wait on.
        pub fn wait(&mut self, timeout: Duration) -> bool {
            #[cfg(any(windows, target_os = "macos"))]
            {
                let Some(s) = self.stream.as_mut() else { return false };
                if s.pending.is_none() {
                    s.pending = s.frames.recv_timeout(timeout).ok();
                }
                s.pending.is_some()
            }
            #[cfg(not(any(windows, target_os = "macos")))]
            {
                let _ = timeout;
                false
            }
        }

        /// The last grab's picture was new: not the same one as before.
        pub fn fresh(&self) -> bool {
            self.fresh
        }

        /// Pictures come from the stream, not the slower ordinary copy.
        pub fn streaming(&self) -> bool {
            self.stream.is_some()
        }

        /// The last picture at full size, when kept (after grab_detail).
        pub fn full(&self) -> Option<&image::RgbaImage> {
            self.full.as_deref()
        }

        /// The same picture, shared (no copy).
        pub fn full_shared(&self) -> Option<std::sync::Arc<image::RgbaImage>> {
            self.full.clone()
        }

        /// Changes the last full-size picture in place (the Training Program blacks out what's
        /// private in it), so everything taken from it afterwards has the change. A copy shared
        /// earlier keeps the picture it had.
        pub fn edit_full(&mut self, f: impl FnOnce(&mut image::RgbaImage)) -> Option<&image::RgbaImage> {
            f(std::sync::Arc::make_mut(self.full.as_mut()?));
            self.full.as_deref()
        }

        /// The picture inside `rect` (screen pixels) at `w`x`h`, and the size captured.
        pub fn grab(&mut self, rect: (i32, i32, u32, u32), w: u32, h: u32) -> Option<(Vec<u8>, (u32, u32))> {
            // The monitor the window is on (found again if the window moves).
            let center = (rect.0 + rect.2 as i32 / 2, rect.1 + rect.3 as i32 / 2);
            let fresh = self.monitor.as_ref().is_none_or(|(m, mx, my)| {
                let (mw, mh) = (m.width().unwrap_or(0) as i32, m.height().unwrap_or(0) as i32);
                !(center.0 >= *mx && center.0 < mx + mw && center.1 >= *my && center.1 < my + mh)
            });
            if fresh {
                self.stream = None;
                let m = xcap::Monitor::from_point(center.0, center.1).ok()?;
                let (mx, my) = (m.x().unwrap_or(0), m.y().unwrap_or(0));
                self.monitor = Some((m, mx, my));
            }
            let (m, mx, my) = self.monitor.as_ref()?;
            let (mw, mh) = (m.width().unwrap_or(0), m.height().unwrap_or(0));
            let x = (rect.0 - mx).max(0) as u32;
            let y = (rect.1 - my).max(0) as u32;
            let cw = rect.2.min(mw.saturating_sub(x));
            let ch = rect.3.min(mh.saturating_sub(y));
            if cw < 64 || ch < 64 {
                return None;
            }
            let area = (x, y, cw, ch);

            // A new stream when the window moved or changed size.
            if self.stream.as_ref().is_some_and(|s| s.area != area) {
                self.stream = None;
            }
            #[cfg(any(windows, target_os = "macos"))]
            if self.stream.is_none() && self.no_stream != Some(area) {
                // The cursor and Panoram's own windows stay out, as DXGI leaves them out on Windows.
                let options = xcap::VideoRecorderOptions::default()
                    .fps(self.fps)
                    .region(xcap::CaptureRegion { x, y, width: cw, height: ch })
                    .captures_cursor(false)
                    .excludes_own_windows(true);
                match m.video_recorder_with_options(options) {
                    Ok((recorder, frames)) if recorder.start().is_ok() => {
                        self.stream = Some(Stream { recorder, frames, area, last: None, pending: None, started: Instant::now() });
                    }
                    _ => self.no_stream = Some(area),
                }
            }
            #[cfg(any(windows, target_os = "macos"))]
            if let Some(s) = self.stream.as_mut() {
                let mut newest = s.pending.take();
                while let Ok(f) = s.frames.try_recv() {
                    newest = Some(f);
                }
                // Just started: wait a moment for the first frame.
                if newest.is_none() && s.last.is_none() {
                    newest = s.frames.recv_timeout(Duration::from_millis(100)).ok();
                }
                self.fresh = newest.is_some();
                if let Some(f) = newest {
                    if let Some(img) = image::RgbaImage::from_raw(f.width, f.height, f.raw) {
                        s.last = Some((super::shrink(&img, w, h), (w, h)));
                        if self.keep_full {
                            self.full = Some(std::sync::Arc::new(img));
                        }
                    }
                }
                match &s.last {
                    Some((rgb, size)) if *size == (w, h) => return Some((rgb.clone(), (cw, ch))),
                    _ => {
                        // No frame for a second after starting: this area can't be streamed.
                        if s.started.elapsed() > Duration::from_secs(1) {
                            self.stream = None;
                            self.no_stream = Some(area);
                        }
                    }
                }
            }
            #[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(unused_mut))]
            let mut img = m.capture_region(x, y, cw, ch).ok()?;
            // X11 can't leave the bar out of a copy: what was behind it is put back (screen.rs).
            #[cfg(all(unix, not(target_os = "macos")))]
            crate::screen::leave_out_bar(&mut img, mx + x as i32, my + y as i32);
            self.fresh = true;
            let out = super::shrink(&img, w, h);
            if self.keep_full {
                self.full = Some(std::sync::Arc::new(img));
            }
            Some((out, (cw, ch)))
        }

        /// As `grab`, plus the detail square (super::square) around `center` (0-1 in the area)
        /// and where its center ended up.
        pub fn grab_detail(
            &mut self,
            rect: (i32, i32, u32, u32),
            w: u32,
            h: u32,
            center: [f64; 2],
            share: f64,
            size: u32,
        ) -> Option<(Vec<u8>, (Vec<u8>, [f64; 2]), (u32, u32))> {
            self.keep_full = true;
            let (rgb, captured) = self.grab(rect, w, h)?;
            let detail = super::square(self.full.as_deref()?, center, share, size);
            Some((rgb, detail, captured))
        }
    }
    /// One recording being written: `video.h264` and `frames.jsonl`, one line per video frame.
    pub struct Clip {
        encoder: Encoder,
        video: FileOut,
        lines: FileOut,
        /// How its files are written: in the open, or locked with a key held only in memory
        /// (the Training Program's clips, until they're sealed for Projord).
        to: crate::lock::To,
        yuv: YUVBuffer,
        size: (u32, u32),
        /// The detail squares' video (`detail.h264`), one square per frame, when recorded.
        detail: Option<Detail>,
        fps: f64,
        t0: Instant,
        gap: bool,
        pub frames: u64,
        pub bytes: u64,
        /// Time actually recorded, in ms: the time between kept frames, not counting gaps.
        pub active_ms: u64,
        last_t: Option<u64>,
        /// The last frame line's "t".
        pub last_line_t: u64,
        /// Marks written on the next frame's line as `"<mark>": true`, then cleared (the Training
        /// Program's "autoplay" and "after_takeover").
        pub marks: Vec<&'static str>,
        /// Frames per actor (crate::actor), and frames training leaves out by default.
        actor_frames: std::collections::BTreeMap<String, u64>,
        restricted_frames: u64,
        correction_frames: u64,
    }

    struct Detail {
        encoder: Encoder,
        video: FileOut,
        yuv: YUVBuffer,
        size: u32,
    }

    impl Clip {
        /// Seconds actually recorded (frames can come slower than FPS when the computer is busy).
        pub fn seconds(&self) -> f64 {
            self.active_ms as f64 / 1000.0
        }

        /// Milliseconds since the clip started: the clock of frames.jsonl's "t".
        pub fn now_ms(&self) -> u64 {
            self.t0.elapsed().as_millis() as u64
        }

        /// Frames a second actually kept.
        pub fn real_fps(&self) -> f64 {
            if self.active_ms == 0 {
                0.0
            } else {
                (self.frames as f64 / self.seconds() * 10.0).round() / 10.0
            }
        }
    }

    impl Clip {
        pub fn create(folder: &std::path::Path, w: u32, h: u32, bitrate: u32) -> Result<Clip> {
            Clip::create_at(folder, w, h, bitrate, FPS)
        }

        /// A clip recorded at `fps` frames a second.
        pub fn create_at(folder: &std::path::Path, w: u32, h: u32, bitrate: u32, fps: f64) -> Result<Clip> {
            Clip::create_to(folder, w, h, bitrate, fps, crate::lock::To::Plain)
        }

        /// A clip whose files are written as `to` says (locked with a key in memory, for the
        /// Training Program).
        pub fn create_to(folder: &std::path::Path, w: u32, h: u32, bitrate: u32, fps: f64, to: crate::lock::To) -> Result<Clip> {
            std::fs::create_dir_all(folder)?;
            let config = EncoderConfig::new()
                .bitrate(BitRate::from_bps(bitrate))
                .max_frame_rate(FrameRate::from_hz(fps as f32))
                // Never drop frames: every frame must stay paired with its inputs line.
                .rate_control_mode(RateControlMode::Quality)
                .skip_frames(false);
            let encoder = Encoder::with_api_config(OpenH264API::from_source(), config).map_err(|e| anyhow!("video encoder: {e}"))?;
            Ok(Clip {
                encoder,
                video: FileOut::create(&folder.join("video.h264"), &to)?,
                lines: FileOut::create(&folder.join("frames.jsonl"), &to)?,
                to,
                yuv: YUVBuffer::new(w as usize, h as usize),
                size: (w, h),
                detail: None,
                fps,
                t0: Instant::now(),
                gap: false,
                frames: 0,
                bytes: 0,
                active_ms: 0,
                last_t: None,
                last_line_t: 0,
                marks: Vec::new(),
                actor_frames: Default::default(),
                restricted_frames: 0,
                correction_frames: 0,
            })
        }

        /// Also records a detail square (`size`x`size`) with every frame, in `detail.h264`.
        pub fn with_detail(mut self, folder: &std::path::Path, size: u32, bitrate: u32) -> Result<Clip> {
            let config = EncoderConfig::new()
                .bitrate(BitRate::from_bps(bitrate))
                .max_frame_rate(FrameRate::from_hz(self.fps as f32))
                .rate_control_mode(RateControlMode::Quality)
                .skip_frames(false);
            let encoder = Encoder::with_api_config(OpenH264API::from_source(), config).map_err(|e| anyhow!("video encoder: {e}"))?;
            self.detail = Some(Detail {
                encoder,
                video: FileOut::create(&folder.join("detail.h264"), &self.to)?,
                yuv: YUVBuffer::new(size as usize, size as usize),
                size,
            });
            Ok(self)
        }

        /// Something was left out here (paused, idle, excluded): the next frame starts a new clip.
        pub fn gap(&mut self) {
            self.gap = true;
        }

        pub fn add(&mut self, rgb: &[u8], inputs: &Inputs, cursor: Option<[f64; 2]>) -> Result<()> {
            self.add_with(rgb, None, inputs, cursor)
        }

        /// A frame and, for a clip with detail squares, its square and where its center was (0-1
        /// in the window).
        pub fn add_with(&mut self, rgb: &[u8], square: Option<(&[u8], [f64; 2])>, inputs: &Inputs, cursor: Option<[f64; 2]>) -> Result<()> {
            if self.gap && self.frames > 0 {
                let gap = format!("{{\"gap\":true,\"t\":{}}}", self.t0.elapsed().as_millis());
                writeln!(self.lines, "{gap}")?;
                self.encoder.force_intra_frame();
                if let Some(d) = self.detail.as_mut() {
                    d.encoder.force_intra_frame();
                }
            }
            let mut detail_at = None;
            if let Some(d) = self.detail.as_mut() {
                let (sq, at) = square.ok_or_else(|| anyhow!("this clip needs a detail square with each frame"))?;
                d.yuv.read_rgb8(RgbSliceU8::new(sq, (d.size as usize, d.size as usize)));
                let encoded = d.encoder.encode(&d.yuv).map_err(|e| anyhow!("video encoder: {e}"))?;
                let chunk = encoded.to_vec();
                d.video.write_all(&chunk)?;
                self.bytes += chunk.len() as u64;
                detail_at = Some([(at[0] * 1000.0).round() / 1000.0, (at[1] * 1000.0).round() / 1000.0]);
            }
            let now = self.t0.elapsed().as_millis() as u64;
            if let (Some(prev), false) = (self.last_t, self.gap) {
                self.active_ms += now - prev;
            }
            self.last_t = Some(now);
            self.gap = false;
            self.yuv.read_rgb8(RgbSliceU8::new(rgb, (self.size.0 as usize, self.size.1 as usize)));
            let encoded = self.encoder.encode(&self.yuv).map_err(|e| anyhow!("video encoder: {e}"))?;
            let chunk = encoded.to_vec();
            self.video.write_all(&chunk)?;
            self.bytes += chunk.len() as u64;
            let keys: Vec<String> = inputs.keys.iter().map(|k| key_name(*k)).collect();
            let buttons: Vec<&str> = (0..5).filter(|i| inputs.buttons & (1 << i) != 0).map(|i| BUTTON_NAMES[i]).collect();
            let pressed: Vec<String> = inputs
                .tapped
                .iter()
                .map(|k| key_name(*k))
                .chain((0..5).filter(|i| inputs.tapped_buttons & (1 << i) != 0).map(|i| BUTTON_NAMES[i].to_string()))
                .collect();
            self.last_line_t = self.t0.elapsed().as_millis() as u64;
            let line = serde_json::json!({
                "i": self.frames,
                "t": self.last_line_t,
                "keys": keys,
                "buttons": buttons,
                "pressed": pressed,
                "dx": inputs.dx,
                "dy": inputs.dy,
                "wheel": inputs.wheel,
                "cursor": cursor,
            });
            let mut line = line;
            if let Some(at) = detail_at {
                line["detail"] = serde_json::json!(at);
            }
            for m in self.marks.drain(..) {
                line[m] = serde_json::json!(true);
            }
            self.mark_actor(&mut line, inputs);
            let line = line.to_string();
            writeln!(self.lines, "{line}")?;
            self.bytes += 80;
            self.frames += 1;
            if self.frames % (FPS as u64 * 5) == 0 {
                self.video.flush()?;
                self.lines.flush()?;
                if let Some(d) = self.detail.as_mut() {
                    d.video.flush()?;
                }
            }
            Ok(())
        }

        /// Writes who acted in this frame ("actor", or "actor": "mixed" with "actors"), the request
        /// being worked on ("task"), and whether the person is correcting Pano ("correction": the
        /// request they're correcting).
        fn mark_actor(&mut self, line: &mut serde_json::Value, inputs: &Inputs) {
            let who = inputs.step_actors(crate::actor::current());
            if let [one] = who.as_slice() {
                line["actor"] = serde_json::json!(one);
            } else {
                line["actor"] = serde_json::json!("mixed");
                line["actors"] = serde_json::json!(who);
            }
            if let Some(t) = crate::actor::running_task() {
                line["task"] = serde_json::json!(t);
            }
            if who.len() == 1 && who[0] == crate::actor::PERSON && touched(inputs) {
                // Ctrl+Z (0x5A with Ctrl held).
                let ctrl = inputs.keys.iter().any(|k| matches!(k, 0x11 | 0xa2 | 0xa3));
                crate::actor::person_acted(ctrl && inputs.tapped.contains(&0x5a));
                if let Some(t) = crate::actor::correcting() {
                    line["correction"] = serde_json::json!(t);
                    self.correction_frames += 1;
                }
            }
            for a in &who {
                *self.actor_frames.entry(a.clone()).or_insert(0) += 1;
            }
            if who.iter().any(|a| crate::actor::restricted(a)) {
                self.restricted_frames += 1;
            }
        }

        /// The clip's actor fields for meta.json: who acted in how many frames, how many frames
        /// training leaves out by default, and the requests made while it was recorded (unix ms).
        pub fn actor_meta(&self, from_ms: i64, to_ms: i64) -> serde_json::Value {
            serde_json::json!({
                "actor_version": crate::actor::VERSION,
                "actor_frames": self.actor_frames,
                "restricted_frames": self.restricted_frames,
                "correction_frames": self.correction_frames,
                "tasks": crate::actor::tasks_between(from_ms, to_ms),
            })
        }

        /// The key its files are locked with, if they are.
        pub fn local_key(&self) -> Option<[u8; 32]> {
            self.to.local_key().copied()
        }

        /// Makes the clip whole on the disk up to its last frame, and returns each file's length
        /// there: cut to those lengths, video and inputs still pair frame for frame (the
        /// Training Program keeps a clip cut so when Panoram ends suddenly).
        pub fn checkpoint(&mut self) -> Result<Vec<(&'static str, u64)>> {
            let mut out = vec![("video.h264", self.video.checkpoint()?), ("frames.jsonl", self.lines.checkpoint()?)];
            if let Some(d) = self.detail.as_mut() {
                out.push(("detail.h264", d.video.checkpoint()?));
            }
            Ok(out)
        }

        pub fn finish(self) -> Result<()> {
            self.video.finish()?;
            self.lines.finish()?;
            if let Some(d) = self.detail {
                d.video.finish()?;
            }
            Ok(())
        }
    }

    /// Whether anyone touched the keyboard or mouse in these inputs.
    pub fn touched(i: &Inputs) -> bool {
        i.pressed || !i.keys.is_empty() || i.buttons != 0 || i.dx != 0 || i.dy != 0 || i.wheel != 0
    }

}

#[cfg(windows)]
mod win {
    use super::*;
    use super::imp::{change, touched, Clip, Grabber, INPUTS};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::Input::{
        GetRawInputData, RegisterRawInputDevices, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RIDEV_INPUTSINK,
        RIDEV_REMOVE, RID_INPUT, RIM_TYPEKEYBOARD, RIM_TYPEMOUSE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, DispatchMessageW, EnumWindows, GetClientRect, GetCursorInfo,
        GetForegroundWindow, GetMessageW, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible, PostThreadMessageW,
        CURSORINFO, CURSOR_SHOWING, MSG, WM_INPUT, WM_QUIT,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn title(h: HWND) -> String {
        let mut buf = [0u16; 512];
        let n = unsafe { GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32) };
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }

    /// Titles of the visible top-level windows.
    pub fn titles() -> Vec<String> {
        unsafe extern "system" fn each(h: HWND, l: LPARAM) -> i32 {
            let out = &mut *(l as *mut Vec<String>);
            if IsWindowVisible(h) != 0 {
                let t = title(h);
                if !t.is_empty() {
                    out.push(t);
                }
            }
            1
        }
        let mut out: Vec<String> = vec![];
        unsafe { EnumWindows(Some(each), &mut out as *mut _ as LPARAM) };
        out
    }

    /// The program file behind a window.
    pub fn exe_path(h: HWND) -> Option<PathBuf> {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION};
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(h, &mut pid) };
        let proc = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if proc.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = unsafe { QueryFullProcessImageNameW(proc, 0, buf.as_mut_ptr(), &mut len) };
        unsafe { CloseHandle(proc) };
        (ok != 0).then(|| PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])))
    }

    /// The name a program file gives itself (its "file description", e.g. "Microsoft Excel").
    fn file_description(path: &std::path::Path) -> Option<String> {
        use windows_sys::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
        let w = wide(&path.to_string_lossy());
        let size = unsafe { GetFileVersionInfoSizeW(w.as_ptr(), std::ptr::null_mut()) };
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        if unsafe { GetFileVersionInfoW(w.as_ptr(), 0, size, data.as_mut_ptr() as *mut _) } == 0 {
            return None;
        }
        // The first language the file has strings for.
        let mut ptr: *mut core::ffi::c_void = std::ptr::null_mut();
        let mut len = 0u32;
        let q = wide("\\VarFileInfo\\Translation");
        let lang = if unsafe { VerQueryValueW(data.as_ptr() as *const _, q.as_ptr(), &mut ptr, &mut len) } != 0 && len >= 4 {
            let t = unsafe { std::slice::from_raw_parts(ptr as *const u16, 2) };
            format!("{:04x}{:04x}", t[0], t[1])
        } else {
            "040904b0".to_string()
        };
        let q = wide(&format!("\\StringFileInfo\\{lang}\\FileDescription"));
        if unsafe { VerQueryValueW(data.as_ptr() as *const _, q.as_ptr(), &mut ptr, &mut len) } == 0 || len == 0 {
            return None;
        }
        let s = unsafe { std::slice::from_raw_parts(ptr as *const u16, len as usize) };
        let d = String::from_utf16_lossy(s).trim_end_matches('\0').trim().to_string();
        (!d.is_empty()).then_some(d)
    }

    /// What to call the program in a window: its own name, or for programs that only host
    /// something else (Java runs Minecraft, a browser runs web games) the window's title.
    pub fn app_name(exe: Option<&std::path::Path>, title: &str) -> String {
        let stem = exe.and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
        if !super::is_host(&stem) {
            if let Some(d) = exe.and_then(file_description) {
                if !super::is_host(&d.to_lowercase()) {
                    return super::clean_title(&d);
                }
            }
            if !stem.is_empty() {
                return exe.and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            }
        }
        super::clean_title(title)
    }

    /// The window's inside (no title bar or border), in screen pixels.
    pub fn client_rect(h: HWND) -> Option<(i32, i32, u32, u32)> {
        let mut r: RECT = unsafe { std::mem::zeroed() };
        if unsafe { GetClientRect(h, &mut r) } == 0 {
            return None;
        }
        let mut p = POINT { x: 0, y: 0 };
        unsafe { ClientToScreen(h, &mut p) };
        let (w, hgt) = ((r.right - r.left) as u32, (r.bottom - r.top) as u32);
        (w >= 64 && hgt >= 64).then_some((p.x, p.y, w, hgt))
    }

    /// Raw keyboard and mouse input, received whichever window is in front, on its own thread.
    pub struct RawInput {
        thread: u32,
        handle: Option<std::thread::JoinHandle<()>>,
    }

    impl RawInput {
        pub fn start() -> Result<RawInput> {
            if let Ok(mut i) = INPUTS.lock() {
                *i = Some(Inputs::default());
            }
            let (tx, rx) = std::sync::mpsc::channel();
            let handle = std::thread::Builder::new().name("raw-input".into()).spawn(move || unsafe {
                let class = wide("STATIC");
                let name = wide("Panoram recorder");
                let hwnd = CreateWindowExW(0, class.as_ptr(), name.as_ptr(), 0, 0, 0, 0, 0, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null());
                let devices = [
                    RAWINPUTDEVICE { usUsagePage: 1, usUsage: 2, dwFlags: RIDEV_INPUTSINK, hwndTarget: hwnd },
                    RAWINPUTDEVICE { usUsagePage: 1, usUsage: 6, dwFlags: RIDEV_INPUTSINK, hwndTarget: hwnd },
                ];
                let ok = !hwnd.is_null()
                    && RegisterRawInputDevices(devices.as_ptr(), devices.len() as u32, std::mem::size_of::<RAWINPUTDEVICE>() as u32) != 0;
                let _ = tx.send((GetCurrentThreadId(), ok));
                if !ok {
                    return;
                }
                let mut msg: MSG = std::mem::zeroed();
                while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                    if msg.message == WM_INPUT {
                        on_input(msg.lParam as HRAWINPUT);
                    }
                    DispatchMessageW(&msg);
                }
                let off = [
                    RAWINPUTDEVICE { usUsagePage: 1, usUsage: 2, dwFlags: RIDEV_REMOVE, hwndTarget: std::ptr::null_mut() },
                    RAWINPUTDEVICE { usUsagePage: 1, usUsage: 6, dwFlags: RIDEV_REMOVE, hwndTarget: std::ptr::null_mut() },
                ];
                RegisterRawInputDevices(off.as_ptr(), off.len() as u32, std::mem::size_of::<RAWINPUTDEVICE>() as u32);
                DestroyWindow(hwnd);
            })?;
            let (thread, ok) = rx.recv_timeout(Duration::from_secs(3)).map_err(|_| anyhow!("input capture didn't start"))?;
            if !ok {
                bail!("couldn't watch the keyboard and mouse");
            }
            Ok(RawInput { thread, handle: Some(handle) })
        }
    }

    impl Drop for RawInput {
        fn drop(&mut self) {
            unsafe { PostThreadMessageW(self.thread, WM_QUIT, 0, 0) };
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
        }
    }

    unsafe fn on_input(h: HRAWINPUT) {
        let mut raw: RAWINPUT = std::mem::zeroed();
        let mut size = std::mem::size_of::<RAWINPUT>() as u32;
        let got = GetRawInputData(h, RID_INPUT, &mut raw as *mut _ as *mut _, &mut size, std::mem::size_of::<RAWINPUTHEADER>() as u32);
        if got == u32::MAX || got == 0 {
            return;
        }
        // Input a program sent has no device. Panoram's own carries its stamp (crate::actor).
        let injected = raw.header.hDevice.is_null();
        let Ok(mut guard) = INPUTS.lock() else { return };
        let Some(inp) = guard.as_mut() else { return };
        if raw.header.dwType == RIM_TYPEMOUSE {
            let m = raw.data.mouse;
            let who = crate::actor::classify(m.ulExtraInformation, injected);
            inp.by(&who);
            // Relative movement (the usual case; absolute comes from tablets and remote desktops).
            if m.usFlags & 1 == 0 {
                inp.dx += m.lLastX as i64;
                inp.dy += m.lLastY as i64;
            }
            let flags = m.Anonymous.Anonymous.usButtonFlags;
            let data = m.Anonymous.Anonymous.usButtonData as i16;
            // Down/up flag pairs for left, right, middle, back, forward.
            for (i, (down, up)) in [(0x1, 0x2), (0x4, 0x8), (0x10, 0x20), (0x40, 0x80), (0x100, 0x200)].iter().enumerate() {
                if flags & down != 0 {
                    inp.buttons |= 1 << i;
                    inp.tapped_buttons |= 1 << i;
                    inp.pressed = true;
                    inp.held_by.insert(BUTTON_KEY + i as u16, who.clone());
                }
                if flags & up != 0 {
                    inp.buttons &= !(1 << i);
                    inp.held_by.remove(&(BUTTON_KEY + i as u16));
                }
            }
            if flags & 0x400 != 0 {
                inp.wheel += data as i64;
            }
        } else if raw.header.dwType == RIM_TYPEKEYBOARD {
            let k = raw.data.keyboard;
            let vk = k.VKey;
            if vk == 0 || vk == 0xff {
                return;
            }
            let who = crate::actor::classify(k.ExtraInformation, injected);
            inp.by(&who);
            let up = k.Flags & 1 != 0;
            if up {
                inp.keys.retain(|x| *x != vk);
                inp.held_by.remove(&vk);
            } else if !inp.keys.contains(&vk) {
                inp.keys.push(vk);
                inp.held_by.insert(vk, who);
                // Every press, repeats included: "hello" typed within one frame keeps both l's.
                inp.tapped.push(vk);
                inp.pressed = true;
            }
        }
    }

    pub fn cursor_in(rect: (i32, i32, u32, u32)) -> Option<[f64; 2]> {
        let mut ci: CURSORINFO = unsafe { std::mem::zeroed() };
        ci.cbSize = std::mem::size_of::<CURSORINFO>() as u32;
        if unsafe { GetCursorInfo(&mut ci) } == 0 || ci.flags & CURSOR_SHOWING == 0 {
            return None;
        }
        let (x, y) = ((ci.ptScreenPos.x - rect.0) as f64 / rect.2 as f64, (ci.ptScreenPos.y - rect.1) as f64 / rect.3 as f64);
        ((0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y)).then(|| [(x * 1000.0).round() / 1000.0, (y * 1000.0).round() / 1000.0])
    }

    pub fn run(game: &str) -> Result<()> {
        unsafe {
            windows_sys::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        let own_pid = std::process::id();
        let wanted = game.to_lowercase();
        // Wait for the game to come to the front.
        let target: HWND = loop {
            if STOP.load(Ordering::Relaxed) {
                return Ok(());
            }
            let fg = unsafe { GetForegroundWindow() };
            if !fg.is_null() {
                let mut pid = 0u32;
                unsafe { GetWindowThreadProcessId(fg, &mut pid) };
                let t = title(fg);
                if pid != own_pid && !t.is_empty() && (wanted.is_empty() || t.to_lowercase().contains(&wanted)) && client_rect(fg).is_some() {
                    break fg;
                }
            }
            std::thread::sleep(Duration::from_millis(200));
        };
        let window_title = title(target);
        let exe = exe_path(target);
        // Named after the program itself unless the request named it.
        let game_name = if game.is_empty() { app_name(exe.as_deref(), &window_title) } else { game.to_string() };
        set(|s| s.game = game_name.clone());
        let started = chrono::Local::now();
        let folder = root().join(slug(&game_name)).join(started.format("%Y-%m-%d %H%M%S").to_string());
        set(|s| {
            s.window = Some(window_title.clone());
            s.folder = Some(folder.clone());
        });

        // The keyboard and mouse are watched by one recorder at a time: the tester recorder
        // steps aside while this one runs.
        let _want = WantInput::new();
        let _owner = INPUT_OWNER.lock().unwrap_or_else(|e| e.into_inner());
        let _raw = RawInput::start()?;
        let mut clip = Clip::create(&folder, WIDTH, HEIGHT, BITRATE)?;
        let mut grab = Grabber::new();

        let step = Duration::from_secs_f64(1.0 / FPS);
        let mut next = Instant::now();
        let (mut idle_skipped, mut paused_s) = (0u64, 0.0f64);
        let mut last_input = Instant::now();
        let mut last_kept: Vec<u8> = vec![];
        let mut capture_size = (0u32, 0u32);

        while !STOP.load(Ordering::Relaxed) {
            let now = Instant::now();
            if now < next {
                std::thread::sleep(next - now);
            }
            next += step;
            if Instant::now() > next + step * 5 {
                // Fell far behind (the computer was busy): don't try to catch up.
                next = Instant::now() + step;
            }
            let in_front = unsafe { GetForegroundWindow() } == target;
            GAME_IN_FRONT.store(in_front, Ordering::Relaxed);
            let inputs = take_inputs();
            if !in_front {
                if unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsWindow(target) } == 0 {
                    set(|s| s.error = Some("The game was closed.".into()));
                    break;
                }
                clip.gap();
                paused_s += step.as_secs_f64();
                set(|s| {
                    s.live = false;
                    s.waiting = Some(format!("paused while {} isn't in front", game_name));
                });
                continue;
            }
            let Some(rect) = client_rect(target) else { continue };
            let Some((rgb, size)) = grab.grab(rect, WIDTH, HEIGHT) else { continue };
            capture_size = size;
            let active = touched(&inputs);
            if active {
                last_input = Instant::now();
            }
            // Idle: nobody touching anything for a while and the picture barely moving.
            if !active && last_input.elapsed() > IDLE_AFTER && change(&rgb, &last_kept) < 1.5 {
                idle_skipped += 1;
                clip.gap();
                set(|s| {
                    s.live = false;
                    s.waiting = Some("idle (not recording until you play)".into());
                });
                continue;
            }
            clip.add(&rgb, &inputs, cursor_in(rect))?;
            last_kept = rgb;
            let (frames, bytes) = (clip.frames, clip.bytes);
            set(|s| {
                s.live = true;
                s.waiting = None;
                s.frames = frames;
                s.bytes = bytes;
            });
        }
        GAME_IN_FRONT.store(false, Ordering::Relaxed);
        let frames = clip.frames;
        let (seconds, real_fps) = (clip.seconds(), clip.real_fps());
        let actors = clip.actor_meta(started.timestamp_millis(), chrono::Local::now().timestamp_millis());
        clip.finish()?;
        let mut meta = serde_json::json!({
            "game": game_name,
            "window_title": window_title,
            "program": exe.as_ref().and_then(|p| p.file_name()).map(|f| f.to_string_lossy().to_string()),
            "started": started.to_rfc3339(),
            "seconds_recorded": seconds,
            "fps_kept": real_fps,
            "seconds_paused": paused_s.round(),
            "idle_frames_left_out": idle_skipped,
            "frames": frames,
            "fps": FPS,
            "video": { "file": "video.h264", "codec": "h264", "width": WIDTH, "height": HEIGHT },
            "captured_size": [capture_size.0, capture_size.1],
            "inputs": INPUTS_NOTE,
            "panoram_version": env!("CARGO_PKG_VERSION"),
        });
        if let (Some(m), Some(a)) = (meta.as_object_mut(), actors.as_object()) {
            m.extend(a.clone());
        }
        std::fs::write(folder.join("meta.json"), serde_json::to_string_pretty(&meta)?)?;
        Ok(())
    }
}

/// Recording gameplay by voice is Windows only; the Training Program records on every platform
/// (tester/os).
#[cfg(not(windows))]
mod win {
    use super::*;
    pub fn titles() -> Vec<String> {
        vec![]
    }
    pub fn run(_game: &str) -> Result<()> {
        bail!("Recording gameplay works on Windows only for now.")
    }
}

pub use win::titles;
pub(crate) use imp::{change, refresh_hz, take_inputs, touched, Clip, Grabber};
/// The tester's own input readers fill it on macOS and Linux (tester/os).
#[cfg_attr(windows, allow(unused_imports))]
pub(crate) use imp::INPUTS;
#[cfg(windows)]
pub(crate) use win::{app_name, client_rect, cursor_in, exe_path, title, RawInput};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hides_what_was_typed() {
        let mut i = Inputs { keys: vec![0x41], tapped: vec![0x48, 0x49, 0x0d, 0x08, 0x31, 0x25], ..Default::default() };
        i.held_by.insert(0x41, "person".into());
        i.hide_typing();
        let names: Vec<String> = i.tapped.iter().map(|k| key_name(*k)).collect();
        assert_eq!(names, ["typed", "typed", "enter", "backspace", "typed", "left"]);
        assert_eq!(i.keys, [HIDDEN_KEY]);
        assert!(i.held_by.contains_key(&HIDDEN_KEY) && !i.held_by.contains_key(&0x41));
        // Shortcuts stay: Ctrl+C is a command, not text.
        let mut c = Inputs { keys: vec![0xa2, 0x43], tapped: vec![0x43], ..Default::default() };
        c.hide_typing();
        assert_eq!(c.tapped, [0x43]);
        // Ctrl+Alt types characters on some Windows and Linux keyboards (AltGr): hidden. On a Mac,
        // Option alone types characters (hidden) and Control+Option+key is a shortcut (kept).
        let mut g = Inputs { keys: vec![0xa2, 0xa4, 0x51], tapped: vec![0x51], ..Default::default() };
        g.hide_typing();
        if cfg!(target_os = "macos") {
            assert_eq!(g.tapped, [0x51]);
            let mut o = Inputs { keys: vec![0xa4, 0x51], tapped: vec![0x51], ..Default::default() };
            o.hide_typing();
            assert_eq!(o.tapped, [HIDDEN_KEY]);
        } else {
            assert_eq!(g.tapped, [HIDDEN_KEY]);
        }
    }

    #[test]
    fn shrinks_frames() {
        // Left half red, right half blue: the shrunk picture keeps the split.
        let img = image::RgbaImage::from_fn(1920, 1080, |x, _| if x < 960 { image::Rgba([255, 0, 0, 255]) } else { image::Rgba([0, 0, 255, 255]) });
        let out = shrink(&img, 256, 144);
        assert_eq!(out.len(), 256 * 144 * 3);
        assert_eq!(&out[0..3], &[255, 0, 0]);
        assert_eq!(&out[out.len() - 3..], &[0, 0, 255]);
        let t = std::time::Instant::now();
        for _ in 0..10 {
            shrink(&img, 640, 360);
        }
        assert!(t.elapsed().as_millis() / 10 < 25, "too slow: {:?}", t.elapsed() / 10);
    }

    #[test]
    fn understands_voice() {
        let titles = vec!["Minecraft* 1.21.4 - Singleplayer".to_string(), "Rocket League (64-bit, DX11)".to_string()];
        let start = |g: &str| Some(Voice::Start { game: g.into() });
        assert_eq!(voice("Record me playing Minecraft, chopping trees.", &titles), start("minecraft"));
        assert_eq!(voice("record me playing minecraft chopping trees", &titles), start("minecraft"));
        assert_eq!(voice("Hey Panoram, start recording rocket league doing aerials", &titles), start("rocket league"));
        assert_eq!(voice("record me playing rocket league", &titles), start("rocket league"));
        assert_eq!(voice("Record gameplay.", &titles), start(""));
        assert_eq!(voice("Stop recording.", &titles), Some(Voice::Stop));
        assert_eq!(voice("Pause recording please", &titles), Some(Voice::Pause));
        assert_eq!(voice("resume recording", &titles), Some(Voice::Resume));
        assert_eq!(voice("delete the last email", &titles), None);
        assert_eq!(voice("record the meeting notes into a doc", &titles), None);
        assert_eq!(voice("open minecraft", &titles), None);
    }

    /// The video decodes back to one picture per frame recorded, so frames.jsonl lines up with it.
    #[cfg(windows)]
    #[test]
    fn video_round_trips() {
        use openh264::decoder::Decoder;
        use openh264::encoder::{BitRate, Encoder, EncoderConfig, FrameRate, RateControlMode};
        use openh264::formats::{RgbSliceU8, YUVBuffer};
        use openh264::OpenH264API;
        let config = EncoderConfig::new()
            .bitrate(BitRate::from_bps(BITRATE))
            .max_frame_rate(FrameRate::from_hz(FPS as f32))
            .rate_control_mode(RateControlMode::Quality)
            .skip_frames(false);
        let mut enc = Encoder::with_api_config(OpenH264API::from_source(), config).unwrap();
        let mut yuv = YUVBuffer::new(WIDTH as usize, HEIGHT as usize);
        let mut stream = vec![];
        for f in 0..30u32 {
            let rgb: Vec<u8> = (0..WIDTH * HEIGHT).flat_map(|i| [((i % WIDTH + f * 7) % 256) as u8, (i / WIDTH % 256) as u8, 90]).collect();
            yuv.read_rgb8(RgbSliceU8::new(&rgb, (WIDTH as usize, HEIGHT as usize)));
            enc.encode(&yuv).unwrap().write_vec(&mut stream);
        }
        let mut dec = Decoder::new().unwrap();
        let mut pictures = 0;
        for nal in openh264::nal_units(&stream) {
            if let Ok(Some(_)) = dec.decode(nal) {
                pictures += 1;
            }
        }
        if let Ok(rest) = dec.flush_remaining() {
            pictures += rest.len();
        }
        assert_eq!(pictures, 30);
    }
    #[test]
    fn names_programs() {
        assert_eq!(clean_title("Minecraft* 1.21.4 - Singleplayer"), "Minecraft");
        assert_eq!(clean_title("Minecraft 1.20.1"), "Minecraft");
        assert_eq!(clean_title("2048 • Play the Free Online Game - Google Chrome"), "2048");
        assert_eq!(clean_title("Terraria: Dig Peon, Dig!"), "Terraria");
        assert_eq!(clean_title("Rocket League (64-bit, DX11, Cooked)"), "Rocket League");
        assert!(is_host("javaw") && is_host("chrome") && !is_host("excel"));
        assert_eq!(clean_title("Windows PowerShell 5.1"), "Windows PowerShell");
    }

    #[test]
    fn names() {
        assert_eq!(key_name(0x57), "w");
        assert_eq!(key_name(0x20), "space");
        assert_eq!(key_name(0x72), "f3");
        assert_eq!(slug("Chopping Trees!"), "chopping-trees");
        assert_eq!(slug("  "), "game");
    }
}
