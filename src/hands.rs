//! "Hands": turns the model's computer actions into real mouse and keyboard input.
//! The action vocabulary follows Claude's computer toolset (`screenshot`, `left_click`, `type`,
//! `key`, `scroll`, …). OpenAI and Gemini get a function with the same fields.

use anyhow::{anyhow, bail, Result};
use enigo::{Axis, Button, Coordinate, Direction, Enigo, Key, Keyboard, Mouse};
use serde_json::Value;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::sleep;
use std::time::Duration;

/// Raised by [`stop_input`]: every [`Hands`] made before it stops typing, holding keys, repeating
/// keys and drawing at once, so a stopped task can't go on acting in the next task's window.
static STOP_GEN: AtomicU64 = AtomicU64::new(0);

/// Stops the input of every task started before now (engine.rs, when a new request replaces
/// the running task, or Pano is stopped or goes to sleep). Tasks started after it act normally.
pub fn stop_input() {
    STOP_GEN.fetch_add(1, Ordering::SeqCst);
}

/// How many times [`stop_input`] has run: a wait that sees it change stops waiting.
pub fn stop_count() -> u64 {
    STOP_GEN.load(Ordering::SeqCst)
}

#[derive(Debug, Clone)]
pub enum Action {
    Screenshot,
    Zoom([i64; 4]),
    Click {
        button: Button,
        count: u8,
        at: Option<(i64, i64)>,
        mods: Vec<Key>,
    },
    Drag {
        from: (i64, i64),
        to: (i64, i64),
        mods: Vec<Key>,
    },
    MouseMove((i64, i64)),
    MouseDown,
    MouseUp,
    CursorPosition,
    Scroll {
        direction: String,
        amount: i32,
        at: Option<(i64, i64)>,
        mods: Vec<Key>,
    },
    Type(String),
    Key {
        combo: Vec<Key>,
        repeat: u32,
    },
    HoldKey {
        combo: Vec<Key>,
        secs: f64,
    },
    Wait(f64),
    WaitForScreenChange(f64),
    /// Freehand strokes, each drawn with the button held: for drawing on a canvas.
    Draw {
        strokes: Vec<Stroke>,
        button: Button,
    },
    /// Bring an open window (an id from the open-windows list) to the front.
    FocusWindow(u32),
}

#[derive(Debug, Clone)]
pub struct Stroke {
    /// Points in screenshot pixels.
    pub points: Vec<(f64, f64)>,
    /// Curve smoothly through the points instead of straight lines between them.
    pub smooth: bool,
}

/// Limits for one draw call, so a runaway call can't hold the mouse for long.
const MAX_DRAW_POINTS: usize = 4000;
const MAX_STROKES: usize = 400;

impl Action {
    /// Short human-readable description for the log.
    /// A short, plain caption for actions the user would recognize as Panoram doing something,
    /// shown on screen under the voice bubble. `None` for behind-the-scenes steps (screenshots,
    /// zooms, waits, cursor moves).
    pub fn caption(&self) -> Option<String> {
        let with_mods = |mods: &[Key], verb: &str| {
            if mods.is_empty() {
                verb.to_string()
            } else {
                format!("{}+{verb}", mods.iter().map(key_label).collect::<Vec<_>>().join("+"))
            }
        };
        Some(match self {
            Action::Click { button, count, mods, .. } => {
                let verb = match (button, count) {
                    (Button::Right, _) => "Right-clicking",
                    (Button::Middle, _) => "Middle-clicking",
                    (_, 2) => "Double-clicking",
                    (_, 3) => "Triple-clicking",
                    _ => "Clicking",
                };
                with_mods(mods, verb)
            }
            Action::Drag { .. } => "Dragging".into(),
            Action::Draw { .. } => "Drawing".into(),
            Action::FocusWindow(_) => "Switching windows".into(),
            Action::Scroll { direction, .. } => format!("Scrolling {direction}"),
            Action::Type(t) => {
                let short: String = t.chars().take(48).collect();
                let more = if t.chars().count() > 48 { "…" } else { "" };
                format!("Typing \u{201c}{}{more}\u{201d}", short.trim_end())
            }
            Action::Key { combo, repeat } => {
                let keys = combo.iter().map(key_label).collect::<Vec<_>>().join("+");
                if *repeat > 1 {
                    format!("Pressing {keys} ×{repeat}")
                } else {
                    format!("Pressing {keys}")
                }
            }
            Action::HoldKey { combo, .. } => {
                format!("Holding {}", combo.iter().map(key_label).collect::<Vec<_>>().join("+"))
            }
            _ => return None,
        })
    }

    pub fn describe(&self) -> String {
        match self {
            Action::Screenshot => "screenshot".into(),
            Action::Zoom(r) => format!("zoom {r:?}"),
            Action::Click { button, count, at, mods } => {
                let kind = match (button, count) {
                    (Button::Right, _) => "right-click",
                    (Button::Middle, _) => "middle-click",
                    (_, 2) => "double-click",
                    (_, 3) => "triple-click",
                    _ => "click",
                };
                let kind = if mods.is_empty() {
                    kind.to_string()
                } else {
                    format!("{}+{kind}", mods.iter().map(key_label).collect::<Vec<_>>().join("+"))
                };
                match at {
                    Some((x, y)) => format!("{kind} at ({x}, {y})"),
                    None => kind.into(),
                }
            }
            Action::Drag { from, to, mods } => {
                let held = mods.iter().map(key_label).collect::<Vec<_>>().join("+");
                format!("{}drag {from:?} → {to:?}", if held.is_empty() { String::new() } else { format!("{held}+") })
            }
            Action::MouseMove(p) => format!("move mouse to {p:?}"),
            Action::MouseDown => "mouse down".into(),
            Action::MouseUp => "mouse up".into(),
            Action::CursorPosition => "cursor position".into(),
            Action::Scroll { direction, amount, .. } => format!("scroll {direction} ×{amount}"),
            Action::Type(t) => {
                let short: String = t.chars().take(40).collect();
                format!("type \"{short}{}\"", if t.chars().count() > 40 { "…" } else { "" })
            }
            Action::Key { combo, repeat } => {
                let keys = combo.iter().map(key_label).collect::<Vec<_>>().join("+");
                if *repeat > 1 {
                    format!("press {keys} ×{repeat}")
                } else {
                    format!("press {keys}")
                }
            }
            Action::HoldKey { secs, .. } => format!("hold key {secs:.1}s"),
            Action::Wait(s) => format!("wait {s:.1}s"),
            Action::WaitForScreenChange(s) => format!("watch screen (up to {s:.0}s)"),
            Action::Draw { strokes, .. } => {
                let n = strokes.len();
                format!("draw {n} stroke{}", if n == 1 { "" } else { "s" })
            }
            Action::FocusWindow(id) => format!("focus window {id}"),
        }
    }
}

/// Parses `draw`'s `strokes`: each `{ "points": [[x, y], …], "smooth": bool }`, or a bare list
/// of points.
fn parse_strokes(v: &Value) -> Result<Vec<Stroke>> {
    let list = v.as_array().ok_or_else(|| anyhow!("draw: `strokes` must be a list"))?;
    let mut strokes = Vec::new();
    let mut total = 0;
    for s in list.iter().take(MAX_STROKES) {
        let (pts, smooth) = match s {
            Value::Array(p) => (p, false),
            _ => (
                s["points"].as_array().ok_or_else(|| anyhow!("draw: each stroke needs `points`"))?,
                s["smooth"].as_bool().unwrap_or(false),
            ),
        };
        let points: Vec<(f64, f64)> = pts
            .iter()
            .filter_map(|p| {
                let a = p.as_array()?;
                Some((a.first()?.as_f64()?, a.get(1)?.as_f64()?))
            })
            .collect();
        if points.is_empty() {
            continue;
        }
        total += points.len();
        if total > MAX_DRAW_POINTS {
            bail!("draw: too many points in one call (max {MAX_DRAW_POINTS}); split it into several calls");
        }
        strokes.push(Stroke { points, smooth });
    }
    if strokes.is_empty() {
        bail!("draw: no strokes with points");
    }
    Ok(strokes)
}

/// The path the pointer follows for a stroke: every few pixels along straight segments, or along
/// a Catmull-Rom curve through the points when smooth.
pub fn trace(stroke: &Stroke, step: f64) -> Vec<(f64, f64)> {
    let p = &stroke.points;
    let mut out = vec![p[0]];
    for i in 0..p.len().saturating_sub(1) {
        let (a, b) = (p[i], p[i + 1]);
        let len = ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
        let n = ((len / step).ceil() as usize).clamp(1, 400);
        for k in 1..=n {
            let t = k as f64 / n as f64;
            out.push(if stroke.smooth {
                let p0 = if i == 0 { a } else { p[i - 1] };
                let p3 = if i + 2 < p.len() { p[i + 2] } else { b };
                catmull_rom(p0, a, b, p3, t)
            } else {
                (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
            });
        }
    }
    out
}

fn catmull_rom(p0: (f64, f64), p1: (f64, f64), p2: (f64, f64), p3: (f64, f64), t: f64) -> (f64, f64) {
    let (t2, t3) = (t * t, t * t * t);
    let f = |a: f64, b: f64, c: f64, d: f64| {
        0.5 * (2.0 * b + (c - a) * t + (2.0 * a - 5.0 * b + 4.0 * c - d) * t2 + (3.0 * b - a - 3.0 * c + d) * t3)
    };
    (f(p0.0, p1.0, p2.0, p3.0), f(p0.1, p1.1, p2.1, p3.1))
}

fn coord(v: &Value) -> Option<(i64, i64)> {
    let a = v.as_array()?;
    if a.len() != 2 {
        return None;
    }
    Some((a[0].as_f64()?.round() as i64, a[1].as_f64()?.round() as i64))
}

fn mods(v: &Value) -> Result<Vec<Key>> {
    match v["text"].as_str() {
        Some(t) if !t.trim().is_empty() => parse_combo(t),
        _ => Ok(vec![]),
    }
}

/// Parse a tool call into an [`Action`]. `name` is the toolset member (`left_click`, …) or, for
/// OpenAI/Gemini, the `action` field of the `computer` function.
pub fn parse(name: &str, input: &Value) -> Result<Action> {
    let need_coord = |field: &str| {
        coord(&input[field]).ok_or_else(|| anyhow!("{name}: missing or invalid `{field}` [x, y]"))
    };
    let click = |button: Button, count: u8| -> Result<Action> {
        Ok(Action::Click {
            button,
            count,
            at: coord(&input["coordinate"]),
            mods: mods(input)?,
        })
    };
    Ok(match name {
        "screenshot" => Action::Screenshot,
        "zoom" => {
            let r = input["region"]
                .as_array()
                .filter(|a| a.len() == 4)
                .ok_or_else(|| anyhow!("zoom: `region` must be [x0, y0, x1, y1]"))?;
            let n = |i: usize| r[i].as_f64().unwrap_or(0.0).round() as i64;
            Action::Zoom([n(0), n(1), n(2), n(3)])
        }
        "left_click" => click(Button::Left, 1)?,
        "right_click" => click(Button::Right, 1)?,
        "middle_click" => click(Button::Middle, 1)?,
        "double_click" => click(Button::Left, 2)?,
        "triple_click" => click(Button::Left, 3)?,
        "left_click_drag" => Action::Drag {
            from: need_coord("start_coordinate")?,
            to: need_coord("coordinate")?,
            mods: mods(input)?,
        },
        "mouse_move" => Action::MouseMove(need_coord("coordinate")?),
        "left_mouse_down" => Action::MouseDown,
        "left_mouse_up" => Action::MouseUp,
        "cursor_position" => Action::CursorPosition,
        "scroll" => Action::Scroll {
            direction: input["scroll_direction"].as_str().unwrap_or("down").to_lowercase(),
            amount: input["scroll_amount"].as_f64().unwrap_or(3.0).round().clamp(1.0, 50.0) as i32,
            at: coord(&input["coordinate"]),
            mods: mods(input)?,
        },
        "type" => Action::Type(
            input["text"]
                .as_str()
                .ok_or_else(|| anyhow!("type: missing `text`"))?
                .to_string(),
        ),
        "key" => Action::Key {
            combo: parse_combo(
                input["text"]
                    .as_str()
                    .ok_or_else(|| anyhow!("key: missing `text`"))?,
            )?,
            repeat: input["repeat"].as_u64().unwrap_or(1).clamp(1, 100) as u32,
        },
        "hold_key" => Action::HoldKey {
            combo: parse_combo(
                input["text"]
                    .as_str()
                    .ok_or_else(|| anyhow!("hold_key: missing `text`"))?,
            )?,
            secs: input["duration"].as_f64().unwrap_or(1.0).clamp(0.0, 30.0),
        },
        "wait" => Action::Wait(input["duration"].as_f64().unwrap_or(1.0).clamp(0.0, 60.0)),
        "wait_for_screen_change" => Action::WaitForScreenChange(
            input["timeout_seconds"].as_f64().unwrap_or(30.0).clamp(1.0, 300.0),
        ),
        "draw" => Action::Draw {
            strokes: parse_strokes(&input["strokes"])?,
            button: if input["button"].as_str() == Some("right") {
                Button::Right
            } else {
                Button::Left
            },
        },
        "focus_window" => Action::FocusWindow(
            input["id"]
                .as_u64()
                .or_else(|| input["id"].as_str().and_then(|s| s.trim().parse().ok()))
                .ok_or_else(|| anyhow!("focus_window: missing `id`"))? as u32,
        ),
        other => bail!("unknown action `{other}`"),
    })
}

/// Parse "ctrl+shift+t", "Return", "alt+Tab", "super", "Page_Down", "a" … into enigo keys.
/// How a key is written for people: "Ctrl", "Enter", "L".
pub fn key_label(k: &Key) -> String {
    match k {
        Key::Control | Key::LControl | Key::RControl => "Ctrl".into(),
        Key::Shift | Key::LShift | Key::RShift => "Shift".into(),
        Key::Alt => "Alt".into(),
        Key::Meta => "Win".into(),
        Key::Return => "Enter".into(),
        Key::Escape => "Esc".into(),
        Key::Backspace => "Backspace".into(),
        Key::Tab => "Tab".into(),
        Key::Space => "Space".into(),
        Key::Delete => "Delete".into(),
        Key::PageUp => "Page Up".into(),
        Key::PageDown => "Page Down".into(),
        Key::UpArrow => "Up".into(),
        Key::DownArrow => "Down".into(),
        Key::LeftArrow => "Left".into(),
        Key::RightArrow => "Right".into(),
        Key::Unicode(c) => c.to_uppercase().collect(),
        other => format!("{other:?}"),
    }
}

pub fn parse_combo(s: &str) -> Result<Vec<Key>> {
    let s = s.trim();
    if s == "+" {
        return Ok(vec![Key::Unicode('+')]);
    }
    // "ctrl++": the last key is the plus key itself (zoom in), not an empty name.
    if let Some(rest) = s.strip_suffix("++") {
        let mut keys = parse_combo(rest)?;
        keys.push(Key::Unicode('+'));
        return Ok(keys);
    }
    s.split('+')
        .filter(|p| !p.trim().is_empty())
        .map(|p| parse_key(p.trim()))
        .collect()
}

fn parse_key(name: &str) -> Result<Key> {
    let lower = name.to_lowercase().replace(['-', ' '], "_");
    let key = match lower.as_str() {
        "ctrl" | "control" | "control_l" | "control_r" | "ctl" => Key::Control,
        "shift" | "shift_l" | "shift_r" => Key::Shift,
        "alt" | "alt_l" | "alt_r" | "option" => Key::Alt,
        "super" | "super_l" | "super_r" | "win" | "windows" | "meta" | "cmd" | "command" => Key::Meta,
        "return" | "enter" | "kp_enter" => Key::Return,
        "tab" => Key::Tab,
        "escape" | "esc" => Key::Escape,
        "backspace" | "back_space" => Key::Backspace,
        "delete" | "del" => Key::Delete,
        "space" => Key::Space,
        "home" => Key::Home,
        "end" => Key::End,
        "page_up" | "pageup" | "prior" | "pgup" => Key::PageUp,
        "page_down" | "pagedown" | "next" | "pgdn" => Key::PageDown,
        "up" | "uparrow" | "up_arrow" => Key::UpArrow,
        "down" | "downarrow" | "down_arrow" => Key::DownArrow,
        "left" | "leftarrow" | "left_arrow" => Key::LeftArrow,
        "right" | "rightarrow" | "right_arrow" => Key::RightArrow,
        #[cfg(not(target_os = "macos"))]
        "insert" | "ins" => Key::Insert,
        "capslock" | "caps_lock" => Key::CapsLock,
        #[cfg(not(target_os = "macos"))]
        "print" | "printscreen" | "print_screen" | "prtsc" => Key::PrintScr,
        "volumeup" | "volume_up" | "xf86audioraisevolume" => Key::VolumeUp,
        "volumedown" | "volume_down" | "xf86audiolowervolume" => Key::VolumeDown,
        "volumemute" | "volume_mute" | "mute" | "xf86audiomute" => Key::VolumeMute,
        "playpause" | "play_pause" | "media_play_pause" | "xf86audioplay" => Key::MediaPlayPause,
        "nexttrack" | "media_next" | "xf86audionext" => Key::MediaNextTrack,
        "prevtrack" | "media_prev" | "xf86audioprev" => Key::MediaPrevTrack,
        "minus" => Key::Unicode('-'),
        "plus" => Key::Unicode('+'),
        "equal" | "equals" => Key::Unicode('='),
        "comma" => Key::Unicode(','),
        "period" => Key::Unicode('.'),
        "slash" => Key::Unicode('/'),
        _ => {
            if let Some(n) = lower.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()) {
                return fkey(n);
            }
            let mut chars = name.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => Key::Unicode(c.to_ascii_lowercase()),
                _ => bail!("unknown key name `{name}`"),
            }
        }
    };
    Ok(key)
}

fn fkey(n: u8) -> Result<Key> {
    Ok(match n {
        1 => Key::F1,
        2 => Key::F2,
        3 => Key::F3,
        4 => Key::F4,
        5 => Key::F5,
        6 => Key::F6,
        7 => Key::F7,
        8 => Key::F8,
        9 => Key::F9,
        10 => Key::F10,
        11 => Key::F11,
        12 => Key::F12,
        _ => bail!("unsupported function key F{n}"),
    })
}

/// Text boxes that handle typed input late, reading the key (and Shift) only when they get round to
/// it: sent as a burst, their text comes out garbled. Found so far: Windows 11 Notepad's editor,
/// which turned "Get eggs, bread…" into "Get ……" (and a burst of real keys into "Hi sam … 9real
/// keys0"). Panoram types into these one character at a time. The log names the text box each
/// time Panoram types, to add others.
const SLOW_TEXT_BOXES: &[&str] = &["RichEditD2DPT"];
/// Pause between characters in those: 15 ms was exact in testing; 5 ms still dropped a letter.
const SLOW_TYPE_GAP_MS: u64 = 15;

/// Why a click or key press can't happen: the system hasn't let Panoram use the keyboard and mouse.
pub const NO_INPUT: &str = if cfg!(target_os = "macos") {
    "Panoram isn't allowed to use the keyboard and mouse yet. Turn on Panoram in System Settings, Privacy & Security, Accessibility."
} else {
    "Panoram can't use the keyboard and mouse right now."
};

pub struct Hands {
    /// The keyboard and mouse, once the system lets Panoram use them (on macOS, Accessibility):
    /// without them a task still looks and answers; a step that clicks or types says what's missing.
    enigo: Option<Enigo>,
    pointer: Option<std::sync::Arc<crate::pointer::Pointer>>,
    /// Panoram's own virtual touch device: plain clicks go through it and leave your mouse alone.
    touch: Option<crate::touch::Touch>,
    /// Where Panoram last acted (physical pixels): its own "cursor", separate from yours.
    last_at: Option<(i32, i32)>,
    /// Input coordinates per screen pixel (0.5 on a Retina Mac, else 1).
    ipp: f64,
    /// The window Panoram is working in (handle, process id) and when it last confirmed that.
    work: Option<(u32, u32, std::time::Instant)>,
    /// Your window, when you had switched away and Panoram handed focus back to you after typing.
    away: Option<(u32, u32)>,
    /// [`STOP_GEN`] when this was made: a newer value means this task was stopped.
    gen: u64,
    /// The left button is down (left_mouse_down without its up yet): released when dropped.
    mouse_down: bool,
}

impl Drop for Hands {
    /// A task that ends (or is stopped) with the left button down doesn't leave it pressed.
    fn drop(&mut self) {
        if self.mouse_down {
            if let Some(e) = self.enigo.as_mut() {
                let _ = e.button(Button::Left, Direction::Release);
            }
        }
    }
}

impl Hands {
    pub fn new() -> Result<Hands> {
        if !crate::input_gate::allowed() {
            return Err(anyhow!("the keyboard and mouse aren't used under tests"));
        }
        crate::userinput::start();
        // Every event carries Panoram's stamp, so recordings can tell it from the person's (actor.rs).
        // Without the permission, the task goes on: only clicking and typing wait for it (`input`).
        let enigo = Enigo::new(&enigo::Settings { open_prompt_to_get_permissions: false, ..crate::actor::enigo_settings() }).ok();
        let touch = if std::env::var_os("PANORAM_REAL_MOUSE").is_some() {
            None
        } else {
            crate::touch::Touch::new()
        };
        let mut hands = Hands {
            enigo,
            pointer: None,
            touch,
            last_at: None,
            ipp: crate::screen::input_per_pixel(),
            work: None,
            away: None,
            gen: STOP_GEN.load(Ordering::SeqCst),
            mouse_down: false,
        };
        // The window in front when the task starts is the one the AI is about to see.
        hands.note_focus();
        Ok(hands)
    }

    /// This task was stopped by [`stop_input`] since it started.
    pub fn stopped(&self) -> bool {
        STOP_GEN.load(Ordering::SeqCst) != self.gen
    }

    /// Notes the window in front as the one Panoram is working in. Called when the AI gets a new
    /// screenshot (that's the window it sees) and after each of Panoram's own actions. Your window,
    /// after Panoram handed focus back to you, never counts.
    pub fn note_focus(&mut self) {
        if let Some((h, pid)) = crate::desktop::foreground() {
            if pid != std::process::id() && self.away.is_none_or(|a| a.1 != pid) {
                self.work = Some((h, pid, std::time::Instant::now()));
            }
        }
    }

    /// Keyboard input goes to the window in front. Before Panoram types, makes sure that's the
    /// window it's working in: if you switched to another app yourself (you clicked or typed
    /// since Panoram last acted), brings Panoram's window back and returns yours, to hand focus
    /// back afterwards. A change Panoram or the app made (a new window, a dialog) is followed.
    fn focus_for_keys(&mut self) -> Option<(u32, u32)> {
        let (fg, fg_pid) = crate::desktop::foreground()?;
        let Some((h, pid, at)) = self.work else {
            self.note_focus();
            return None;
        };
        if fg_pid == pid {
            // Same app (perhaps a dialog it opened): that's where the keys go.
            self.work = Some((fg, fg_pid, std::time::Instant::now()));
            return None;
        }
        let you_switched = crate::userinput::since(at) || self.away.is_some_and(|a| a.1 == fg_pid);
        if !you_switched || !crate::desktop::exists(h) {
            self.note_focus();
            return None;
        }
        if crate::desktop::raise(h).is_err() {
            return None;
        }
        sleep(Duration::from_millis(60));
        Some((fg, fg_pid))
    }

    /// Hands focus back to your window after typing, if Panoram took it from you.
    fn give_back(&mut self, yours: Option<(u32, u32)>) {
        if let Some((h, pid)) = yours {
            if crate::desktop::exists(h) && crate::desktop::raise(h).is_ok() {
                self.away = Some((h, pid));
            }
        }
    }

    /// Holds Panoram's keystrokes while you're typing yourself (up to 5 s), so they don't mix.
    fn wait_for_your_typing(&self) {
        let quiet = Duration::from_millis(600);
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < until && crate::userinput::last_key().is_some_and(|t| t.elapsed() < quiet) {
            sleep(Duration::from_millis(100));
        }
    }

    /// The keyboard and mouse, tried again if the system refused them when the task started (the
    /// person may have turned the permission on since); without the system prompt again.
    fn input(&mut self) -> Result<&mut Enigo> {
        input_of(&mut self.enigo)
    }

    /// Where the mouse is, when Panoram may use it.
    fn location(&self) -> Option<(i32, i32)> {
        self.enigo.as_ref().and_then(|e| e.location().ok())
    }

    /// Run `f` with the real mouse, then put your cursor back where it was.
    fn borrow_mouse(&mut self, f: impl FnOnce(&mut Enigo) -> Result<()>) -> Result<()> {
        let saved = self.location();
        let r = f(self.input()?);
        // Let the target window receive the input before the cursor leaves it.
        sleep(Duration::from_millis(30));
        if let (Some(p), Some(e)) = (saved, self.enigo.as_mut()) {
            let _ = e.move_mouse(p.0, p.1, Coordinate::Abs);
        }
        r
    }

    /// Show clicks on screen with the animated pointer.
    pub fn with_pointer(mut self, p: std::sync::Arc<crate::pointer::Pointer>) -> Hands {
        self.pointer = Some(p);
        self
    }

    /// Current cursor position in model space.
    pub fn cursor(&self, scale: f64) -> Result<(i64, i64)> {
        let (x, y) = match self.last_at {
            Some(p) => p,
            None => self.location().ok_or_else(|| anyhow!("{NO_INPUT}"))?,
        };
        let k = scale / self.ipp;
        Ok(((x as f64 * k).round() as i64, (y as f64 * k).round() as i64))
    }

    /// Execute a mouse/keyboard action. `scale` maps model-space to physical pixels
    /// (physical = model / scale). Screenshot/zoom/wait actions are handled by the agent.
    pub fn perform(&mut self, action: &Action, scale: f64) -> Result<()> {
        if self.stopped() {
            bail!("stopped: a newer request took over");
        }
        // Safeguard: no mouse or keyboard before the terms are agreed (agreement.rs).
        crate::agreement::require()?;
        // Safeguard: a click or key press that would place an order, pay, send, post, delete or
        // give access is refused here unless the AI asked first and the user said yes out loud
        // (screen_guard.rs). Below the AI, so no prompt or model changes it.
        let k = self.ipp / scale;
        let to_input = |(x, y): (i64, i64)| (((x as f64) * k).round() as i32, ((y as f64) * k).round() as i32);
        let here = self.last_at.or_else(|| self.location()).unwrap_or((0, 0));
        // Safeguard: a security warning on screen (a dangerous site, a scam page, an unknown
        // program, an administrator prompt, an antivirus alert, a lookalike sign-in page) stops
        // the keyboard and mouse until the user's spoken yes (stop_signs.rs).
        crate::stop_signs::before_step(action, &to_input, here)?;
        crate::door::press(action, &to_input, here)?;
        // Using the keyboard or mouse: from here your own key or click takes over (takeover.rs).
        if !matches!(action, Action::Screenshot | Action::Zoom(_) | Action::CursorPosition | Action::Wait(_) | Action::WaitForScreenChange(_)) {
            if !crate::takeover::may_use_hands() {
                bail!("stopped: you took over");
            }
            crate::takeover::hands_used();
        }
        // Escape stops Pano when you press it, but not when Panoram presses it itself.
        let own_escape = matches!(action,
            Action::Key { combo, .. } | Action::HoldKey { combo, .. } if combo.contains(&Key::Escape));
        if own_escape {
            crate::hotkey::note_self_escape();
        }
        // Marked as Panoram sending, for input that can't carry the stamp (actor.rs).
        let sending = crate::actor::sending();
        let r = self.perform_inner(action, scale);
        drop(sending);
        if own_escape {
            crate::hotkey::note_self_escape();
        }
        // Whatever is in front after Panoram's own action is where it's working now.
        self.note_focus();
        // One of Pano's steps, for the trainer: signs after it are noted on it (actor.rs). Then the
        // program is watched for an error, a hang or closing because of it (stop_signs/failure.rs).
        if r.is_ok() && !matches!(action, Action::Screenshot | Action::Zoom(_) | Action::CursorPosition | Action::Wait(_) | Action::WaitForScreenChange(_)) {
            crate::actor::note_step();
            crate::stop_signs::after_step();
        }
        r
    }

    fn perform_inner(&mut self, action: &Action, scale: f64) -> Result<()> {
        // Model pixels -> screen pixels -> input coordinates (points on a Retina Mac).
        let k = self.ipp / scale;
        let to_phys = |(x, y): (i64, i64)| {
            (
                ((x as f64) * k).round() as i32,
                ((y as f64) * k).round() as i32,
            )
        };
        let err = |x: enigo::InputError| anyhow!("input error: {x}");
        // Panoram's own cursor position: where it last acted, else where your mouse is.
        let here = self
            .last_at
            .or_else(|| self.location())
            .unwrap_or((0, 0));
        match action {
            Action::Click {
                button,
                count,
                at,
                mods,
            } => {
                let target = at.map(to_phys).unwrap_or(here);
                // Let the on-screen pointer glide there first, then click when it arrives.
                if let Some(ptr) = &self.pointer {
                    ptr.glide(here, target);
                    ptr.click(target, *count);
                }
                self.last_at = Some(target);
                // A plain left click is a tap on Panoram's own touch device: your mouse doesn't
                // move, and moving it can't knock the click off target.
                // Right-clicks, double/triple clicks and modifier clicks are pen taps (the pen's
                // barrel button makes a right-click). Only a middle click needs the real mouse.
                let tapped = match (self.touch.as_ref(), *button) {
                    (Some(t), Button::Left) if *count == 1 && mods.is_empty() => t.tap(target.0, target.1),
                    (Some(t), Button::Left | Button::Right) if t.has_pen() => {
                        press_all(input_of(&mut self.enigo)?, mods, Direction::Press)?;
                        let ok = t.pen_taps(target.0, target.1, *count as u32, *button == Button::Right);
                        press_all(input_of(&mut self.enigo)?, mods, Direction::Release)?;
                        ok
                    }
                    _ => false,
                };
                if !tapped {
                    let (b, n, mods) = (*button, *count, mods.clone());
                    self.borrow_mouse(|e| {
                        e.move_mouse(target.0, target.1, Coordinate::Abs).map_err(err)?;
                        sleep(Duration::from_millis(40));
                        press_all(e, &mods, Direction::Press)?;
                        for i in 0..n {
                            if i > 0 {
                                sleep(Duration::from_millis(60));
                            }
                            e.button(b, Direction::Click).map_err(err)?;
                        }
                        press_all(e, &mods, Direction::Release)
                    })?;
                }
            }
            Action::Drag { from, to, mods } => {
                let (fx, fy) = to_phys(*from);
                let (tx, ty) = to_phys(*to);
                self.last_at = Some((tx, ty));
                // A pen stroke drags like a mouse (selects text, moves things) without your cursor.
                let path: Vec<(i32, i32)> = (0..=12)
                    .map(|s| {
                        let t = s as f64 / 12.0;
                        (
                            (fx as f64 + (tx - fx) as f64 * t).round() as i32,
                            (fy as f64 + (ty - fy) as f64 * t).round() as i32,
                        )
                    })
                    .collect();
                if let Some(t) = self.touch.as_ref().filter(|t| t.has_pen()) {
                    press_all(input_of(&mut self.enigo)?, mods, Direction::Press)?;
                    let ok = t.pen_stroke(&path, 25);
                    press_all(input_of(&mut self.enigo)?, mods, Direction::Release)?;
                    if ok {
                        return Ok(());
                    }
                }
                let mods = mods.clone();
                self.borrow_mouse(|e| {
                    e.move_mouse(fx, fy, Coordinate::Abs).map_err(err)?;
                    press_all(e, &mods, Direction::Press)?;
                    e.button(Button::Left, Direction::Press).map_err(err)?;
                    for step in 1..=12 {
                        let t = step as f64 / 12.0;
                        let x = fx as f64 + (tx - fx) as f64 * t;
                        let y = fy as f64 + (ty - fy) as f64 * t;
                        e.move_mouse(x.round() as i32, y.round() as i32, Coordinate::Abs)
                            .map_err(err)?;
                        sleep(Duration::from_millis(25));
                    }
                    e.button(Button::Left, Direction::Release).map_err(err)?;
                    press_all(e, &mods, Direction::Release)
                })?;
            }
            // Hovering needs the real cursor to stay put, so this one does take your mouse.
            Action::MouseMove(p) => {
                let (x, y) = to_phys(*p);
                self.last_at = Some((x, y));
                self.input()?.move_mouse(x, y, Coordinate::Abs).map_err(err)?;
            }
            Action::MouseDown => {
                self.input()?.button(Button::Left, Direction::Press).map_err(err)?;
                self.mouse_down = true;
            }
            Action::MouseUp => {
                self.input()?.button(Button::Left, Direction::Release).map_err(err)?;
                self.mouse_down = false;
            }
            Action::Scroll {
                direction,
                amount,
                at,
                mods,
            } => {
                let target = at.map(to_phys).unwrap_or(here);
                self.last_at = Some(target);
                let (len, axis) = match direction.as_str() {
                    "up" => (-amount, Axis::Vertical),
                    "left" => (-amount, Axis::Horizontal),
                    "right" => (*amount, Axis::Horizontal),
                    _ => (*amount, Axis::Vertical),
                };
                // First, wheel messages straight to the window under the point: no cursor at all.
                // Some windows ignore those, so check that something there moved.
                if mods.is_empty() && self.touch.is_some() {
                    if let Some(before) = crate::screen::patch_around(target.0, target.1, 120) {
                        if crate::touch::post_scroll(target.0, target.1, len, axis == Axis::Horizontal) {
                            for _ in 0..6 {
                                sleep(Duration::from_millis(70));
                                if crate::screen::patch_around(target.0, target.1, 120).is_some_and(|p| p != before) {
                                    return Ok(());
                                }
                            }
                        }
                    }
                }
                let mods = mods.clone();
                // That didn't move anything: the real wheel goes to the window under the real
                // cursor, so borrow it for a moment.
                self.borrow_mouse(|e| {
                    e.move_mouse(target.0, target.1, Coordinate::Abs).map_err(err)?;
                    sleep(Duration::from_millis(30));
                    press_all(e, &mods, Direction::Press)?;
                    e.scroll(len, axis).map_err(err)?;
                    press_all(e, &mods, Direction::Release)
                })?;
            }
            Action::Type(text) => {
                // Small chunks: between them Panoram waits out your own typing and makes sure
                // its window is still the one in front. Where the AI wrote {name}, the user's
                // name is typed (profile.rs); the AI itself never sees it.
                let chars: Vec<char> = crate::profile::fill(text).chars().collect();
                let mut yours = None;
                for chunk in chars.chunks(16) {
                    if self.stopped() {
                        break;
                    }
                    self.wait_for_your_typing();
                    if let Some(y) = self.focus_for_keys() {
                        yours = Some(y);
                    }
                    // Most text boxes take a whole chunk at once. A few handle typing late and
                    // garble a burst (see SLOW_TEXT_BOXES): those get one character at a time.
                    let paced = crate::desktop::focused_class().is_some_and(|c| SLOW_TEXT_BOXES.contains(&c.as_str()));
                    let pieces: Vec<String> = if paced {
                        chunk.iter().map(|c| c.to_string()).collect()
                    } else {
                        vec![chunk.iter().collect()]
                    };
                    for s in pieces {
                        let r = self.input().and_then(|e| e.text(&s).map_err(err));
                        if r.is_err() {
                            self.give_back(yours);
                        }
                        r?;
                        sleep(Duration::from_millis(if paced { SLOW_TYPE_GAP_MS } else { 5 }));
                    }
                }
                self.give_back(yours);
            }
            Action::Key { combo, repeat } => {
                self.wait_for_your_typing();
                let yours = self.focus_for_keys();
                let mut r = Ok(());
                for _ in 0..*repeat {
                    if self.stopped() {
                        break;
                    }
                    r = self.input().and_then(|e| tap_combo(e, combo));
                    if r.is_err() {
                        break;
                    }
                    sleep(Duration::from_millis(30));
                }
                self.give_back(yours);
                r?;
            }
            Action::HoldKey { combo, secs } => {
                self.wait_for_your_typing();
                let yours = self.focus_for_keys();
                let r = self.input().and_then(|e| press_all(e, combo, Direction::Press));
                if r.is_ok() {
                    // In small steps, so a stopped task lets go at once.
                    let until = std::time::Instant::now() + Duration::from_secs_f64(*secs);
                    while std::time::Instant::now() < until && !self.stopped() {
                        sleep(Duration::from_millis(25).min(until.saturating_duration_since(std::time::Instant::now())));
                    }
                }
                let r2 = self.input().and_then(|e| press_all(e, combo, Direction::Release));
                self.give_back(yours);
                r?;
                r2?;
            }
            Action::Draw { strokes, button } => {
                let b = *button;
                // Follow each stroke in small steps (about 3 screenshot pixels), pausing a moment
                // between moves so the app registers every one as part of the stroke.
                let paths: Vec<Vec<(i32, i32)>> = strokes
                    .iter()
                    .map(|s| {
                        let mut path: Vec<(i32, i32)> = trace(s, 3.0)
                            .into_iter()
                            .map(|(x, y)| ((x * k).round() as i32, (y * k).round() as i32))
                            .collect();
                        path.dedup();
                        path
                    })
                    .collect();
                if let Some(end) = paths.last().and_then(|p| p.last()) {
                    self.last_at = Some(*end);
                }
                // A left-button drawing is pen strokes, which leave your cursor alone.
                if b == Button::Left {
                    if let Some(t) = self.touch.as_ref().filter(|t| t.has_pen()) {
                        if t.pen_strokes(&paths) {
                            return Ok(());
                        }
                    }
                }
                let gen = self.gen;
                self.borrow_mouse(|e| {
                    for path in &paths {
                        if STOP_GEN.load(Ordering::SeqCst) != gen {
                            break;
                        }
                        let Some(&(x0, y0)) = path.first() else { continue };
                        e.move_mouse(x0, y0, Coordinate::Abs).map_err(err)?;
                        sleep(Duration::from_millis(20));
                        e.button(b, Direction::Press).map_err(err)?;
                        sleep(Duration::from_millis(10));
                        for &(x, y) in &path[1..] {
                            e.move_mouse(x, y, Coordinate::Abs).map_err(err)?;
                            sleep(Duration::from_millis(3));
                        }
                        // A single-point stroke is a dot: nudge so the app sees a stroke.
                        if path.len() == 1 {
                            e.move_mouse(x0 + 1, y0, Coordinate::Abs).map_err(err)?;
                        }
                        sleep(Duration::from_millis(10));
                        e.button(b, Direction::Release).map_err(err)?;
                        sleep(Duration::from_millis(15));
                    }
                    Ok(())
                })?;
            }
            Action::Screenshot
            | Action::Zoom(_)
            | Action::CursorPosition
            | Action::Wait(_)
            | Action::WaitForScreenChange(_)
            | Action::FocusWindow(_) => {}
        }
        Ok(())
    }
}

/// [`Hands::input`] on the field alone, so it can be borrowed beside the others.
fn input_of(slot: &mut Option<Enigo>) -> Result<&mut Enigo> {
    if slot.is_none() {
        if !crate::input_gate::allowed() {
            return Err(anyhow!("the keyboard and mouse aren't used under tests"));
        }
        // The system's own question (macOS: Accessibility) comes the first time a step needs the
        // keyboard or mouse in a run, not before; after that the step only says what's missing.
        static ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let ask = !ASKED.swap(true, std::sync::atomic::Ordering::SeqCst);
        let settings = enigo::Settings { open_prompt_to_get_permissions: ask, ..crate::actor::enigo_settings() };
        *slot = Some(Enigo::new(&settings).map_err(|e| anyhow!("{NO_INPUT} ({e})"))?);
    }
    Ok(slot.as_mut().expect("set above"))
}

fn press_all(e: &mut Enigo, keys: &[Key], dir: Direction) -> Result<()> {
    let iter: Box<dyn Iterator<Item = &Key>> = match dir {
        Direction::Release => Box::new(keys.iter().rev()),
        _ => Box::new(keys.iter()),
    };
    for k in iter {
        e.key(*k, dir).map_err(|x| anyhow!("input error: {x}"))?;
    }
    Ok(())
}

fn tap_combo(e: &mut Enigo, combo: &[Key]) -> Result<()> {
    let Some((last, mods)) = combo.split_last() else {
        return Ok(());
    };
    press_all(e, mods, Direction::Press)?;
    let r = e.key(*last, Direction::Click).map_err(|x| anyhow!("input error: {x}"));
    press_all(e, mods, Direction::Release)?;
    r
}

#[cfg(test)]
mod tests {
    use super::{parse, parse_combo, trace, Action, Stroke};
    use enigo::Key;

    #[test]
    fn smooth_strokes_pass_through_their_points() {
        let s = Stroke { points: vec![(0.0, 0.0), (30.0, 30.0), (60.0, 0.0)], smooth: true };
        let path = trace(&s, 3.0);
        for p in &s.points {
            assert!(path.iter().any(|q| (q.0 - p.0).abs() < 0.01 && (q.1 - p.1).abs() < 0.01), "{p:?}");
        }
        // A curve, not two straight lines: halfway along the first span it bulges past the chord.
        let mid = path[path.len() / 4];
        assert!((mid.1 - mid.0).abs() > 0.5, "{mid:?}");
        // Steps stay small enough for the app to draw a continuous line.
        assert!(path.windows(2).all(|w| ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt() < 4.0));
    }

    #[test]
    fn plus_key_after_a_modifier() {
        // "ctrl++" (zoom in) used to come out as Ctrl alone.
        assert_eq!(format!("{:?}", parse_combo("ctrl++").unwrap()), format!("{:?}", [Key::Control, Key::Unicode('+')]));
        assert_eq!(format!("{:?}", parse_combo("+").unwrap()), format!("{:?}", [Key::Unicode('+')]));
        assert_eq!(format!("{:?}", parse_combo("ctrl+plus").unwrap()), format!("{:?}", [Key::Control, Key::Unicode('+')]));
    }

    #[test]
    fn parses_draw_calls() {
        let v = serde_json::json!({ "strokes": [
            { "points": [[10, 10], [20, 25], [30, 10]], "smooth": true },
            [[0, 0], [5, 5]]
        ], "button": "right" });
        match parse("draw", &v).unwrap() {
            Action::Draw { strokes, button } => {
                assert_eq!(strokes.len(), 2);
                assert!(strokes[0].smooth && !strokes[1].smooth);
                assert_eq!(button, enigo::Button::Right);
            }
            other => panic!("{other:?}"),
        }
        assert!(parse("draw", &serde_json::json!({ "strokes": [] })).is_err());
        assert!(matches!(parse("focus_window", &serde_json::json!({ "id": 42 })), Ok(Action::FocusWindow(42))));
    }
}
