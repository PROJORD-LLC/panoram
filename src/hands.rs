//! "Hands": turns the model's computer actions into real mouse and keyboard input.
//! The action vocabulary follows Claude's computer toolset (`screenshot`, `left_click`, `type`,
//! `key`, `scroll`, …). OpenAI and Gemini get a function with the same fields.

use anyhow::{anyhow, bail, Result};
use enigo::{Axis, Button, Coordinate, Direction, Enigo, Key, Keyboard, Mouse, Settings};
use serde_json::Value;
use std::thread::sleep;
use std::time::Duration;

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
}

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
            Action::Click { button, count, at, .. } => {
                let kind = match (button, count) {
                    (Button::Right, _) => "right-click",
                    (Button::Middle, _) => "middle-click",
                    (_, 2) => "double-click",
                    (_, 3) => "triple-click",
                    _ => "click",
                };
                match at {
                    Some((x, y)) => format!("{kind} at ({x}, {y})"),
                    None => kind.into(),
                }
            }
            Action::Drag { from, to, .. } => format!("drag {from:?} → {to:?}"),
            Action::MouseMove(p) => format!("move mouse to {p:?}"),
            Action::MouseDown => "mouse down".into(),
            Action::MouseUp => "mouse up".into(),
            Action::CursorPosition => "cursor position".into(),
            Action::Scroll { direction, amount, .. } => format!("scroll {direction} ×{amount}"),
            Action::Type(t) => {
                let short: String = t.chars().take(40).collect();
                format!("type \"{short}{}\"", if t.chars().count() > 40 { "…" } else { "" })
            }
            Action::Key { .. } => "key press".into(),
            Action::HoldKey { secs, .. } => format!("hold key {secs:.1}s"),
            Action::Wait(s) => format!("wait {s:.1}s"),
            Action::WaitForScreenChange(s) => format!("watch screen (up to {s:.0}s)"),
        }
    }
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

pub struct Hands {
    enigo: Enigo,
    pointer: Option<std::sync::Arc<crate::pointer::Pointer>>,
    /// Panoram's own virtual touch device: plain clicks go through it and leave your mouse alone.
    touch: Option<crate::touch::Touch>,
    /// Where Panoram last acted (physical pixels): its own "cursor", separate from yours.
    last_at: Option<(i32, i32)>,
    /// Input coordinates per screen pixel (0.5 on a Retina Mac, else 1).
    ipp: f64,
}

impl Hands {
    pub fn new() -> Result<Hands> {
        let enigo = Enigo::new(&Settings::default()).map_err(|e| anyhow!("input init: {e}"))?;
        let touch = if std::env::var_os("PANORAM_REAL_MOUSE").is_some() {
            None
        } else {
            crate::touch::Touch::new()
        };
        Ok(Hands {
            enigo,
            pointer: None,
            touch,
            last_at: None,
            ipp: crate::screen::input_per_pixel(),
        })
    }

    /// Run `f` with the real mouse, then put your cursor back where it was.
    fn borrow_mouse(&mut self, f: impl FnOnce(&mut Enigo) -> Result<()>) -> Result<()> {
        let saved = self.enigo.location().ok();
        let r = f(&mut self.enigo);
        // Let the target window receive the input before the cursor leaves it.
        sleep(Duration::from_millis(30));
        if let Some(p) = saved {
            let _ = self.enigo.move_mouse(p.0, p.1, Coordinate::Abs);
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
            None => self.enigo.location().map_err(|e| anyhow!("{e}"))?,
        };
        let k = scale / self.ipp;
        Ok(((x as f64 * k).round() as i64, (y as f64 * k).round() as i64))
    }

    /// Execute a mouse/keyboard action. `scale` maps model-space to physical pixels
    /// (physical = model / scale). Screenshot/zoom/wait actions are handled by the agent.
    pub fn perform(&mut self, action: &Action, scale: f64) -> Result<()> {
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
            .or_else(|| self.enigo.location().ok())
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
                let tapped = *button == Button::Left
                    && *count == 1
                    && mods.is_empty()
                    && self.touch.as_ref().is_some_and(|t| t.tap(target.0, target.1));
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
                self.enigo.move_mouse(x, y, Coordinate::Abs).map_err(err)?;
            }
            Action::MouseDown => self.enigo.button(Button::Left, Direction::Press).map_err(err)?,
            Action::MouseUp => self.enigo.button(Button::Left, Direction::Release).map_err(err)?,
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
                let mods = mods.clone();
                // The wheel goes to the window under the cursor: borrow it for a moment.
                self.borrow_mouse(|e| {
                    e.move_mouse(target.0, target.1, Coordinate::Abs).map_err(err)?;
                    sleep(Duration::from_millis(30));
                    press_all(e, &mods, Direction::Press)?;
                    e.scroll(len, axis).map_err(err)?;
                    press_all(e, &mods, Direction::Release)
                })?;
            }
            Action::Type(text) => {
                // Send in modest chunks so long text doesn't overflow the input queue.
                let chars: Vec<char> = text.chars().collect();
                for chunk in chars.chunks(64) {
                    let s: String = chunk.iter().collect();
                    self.enigo.text(&s).map_err(err)?;
                    sleep(Duration::from_millis(15));
                }
            }
            Action::Key { combo, repeat } => {
                for _ in 0..*repeat {
                    tap_combo(&mut self.enigo, combo)?;
                    sleep(Duration::from_millis(30));
                }
            }
            Action::HoldKey { combo, secs } => {
                press_all(&mut self.enigo, combo, Direction::Press)?;
                sleep(Duration::from_secs_f64(*secs));
                press_all(&mut self.enigo, combo, Direction::Release)?;
            }
            Action::Screenshot
            | Action::Zoom(_)
            | Action::CursorPosition
            | Action::Wait(_)
            | Action::WaitForScreenChange(_) => {}
        }
        Ok(())
    }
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
