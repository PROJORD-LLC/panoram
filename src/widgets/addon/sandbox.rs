//! The sandbox a downloaded widget runs in: a WebAssembly interpreter (wasmi) with nothing linked
//! but Panoram's own narrow host API. A widget is isolated (owner, Dec 23, 2026): Panoram hands
//! it inputs and reads its outputs, checks each output against what the signed manifest declared,
//! and chooses whether to act on it. A widget never calls anything of Panoram's: no tools, no other
//! widget, no files, network, audio, clock, processes or environment. A module that imports
//! anything but the calls below fails to load.
//!
//! Its imports (module `pano`), all of them:
//! - `draw`: `rect(x, y, w, h, colour, alpha, round)`, `circle(x, y, r, colour, alpha)`,
//!   `text(ptr, len, x, y)`, `image(asset, x, y, w, h)`, and for Panoram's own widgets (packs.rs)
//!   `label(ptr, len, x, y, size, colour, dim, max_w)` (the one text style at size 1, the text's,
//!   or 2, a clock's; colour -1 is the text's; cut with "…" past max_w), `arc(x, y, r, width, from, len, colour, alpha)` (on its
//!   faint track, in turns from the top; colour 30 is the usage ring's for how much is left),
//!   `line(x1, y1, x2, y2, width, colour, alpha)`, `panel(x, y, w, h)` (the shared panel),
//!   `maths(ptr, len, x, y, max_w)` (a formula, laid out by Panoram within max_w) and `sky(kind, night, x, y, size)`
//!   (the weather's picture of a sky, kinds in weather.rs `Sky`'s order). Pure drawing: colours are the
//!   style set's by number ([`colour`]), text is in the one style, an image is one of its own
//!   assets, and everything is clipped to its own rect.
//! - Measuring, which draws nothing: `measure(ptr, len, size, max_w)` a line's width as drawn within max_w, `text_h(size)` a
//!   line's height, `maths_w(ptr, len, max_w)` and `maths_h(ptr, len, max_w)` a formula's size, and
//!   `size(w, h)` its own size for this frame (else the manifest's).
//! - `emit(kind_ptr, kind_len, data_ptr, data_len)`: one output ([`Output`]): `say` a line,
//!   `sound` one of its own clips by file name, `move` a game event (data for Panoram), `save` its
//!   own small state. Refused ([`DENIED`], noted) unless declared and well formed.
//!
//! Its exports, which Panoram calls: `frame(t)` (required; `t` is the only time it gets),
//! `input(kind, x, y)` for `pointer`, and `alloc(len) -> ptr` with `data(kind, index, ptr, len)`
//! for `saved` (kind 0), `voice` (kind 1), `assets` (kind 2, by index) and `data` (kind 3: what
//! Panoram shows in one of its own widgets, as JSON), each only when declared.
//!
//! Hard limits: the module's size ([`MODULE_MAX`]), its memory ([`MEMORY_MAX`]), its work per call
//! ([`FRAME_FUEL`], counted by the interpreter) and what it hands back per frame. Hitting one, or
//! any trap, stops that widget only.

use super::manifest::Manifest;
use anyhow::{anyhow, bail, Result};
use wasmi::{Caller, Config, Engine, Extern, Instance, Linker, Memory, Module, Store, StoreLimits, StoreLimitsBuilder, TypedFunc};

/// The largest module accepted.
pub const MODULE_MAX: usize = 8 * 1024 * 1024;
/// The most memory a widget may grow to.
pub const MEMORY_MAX: usize = 32 * 1024 * 1024;
/// The interpreter's work allowed for one frame (and for each other call).
pub const FRAME_FUEL: u64 = 20_000_000;
/// Shapes drawn in one frame, at most.
pub const SHAPES_MAX: usize = 4096;
/// Outputs handed back in one frame, at most.
pub const OUTPUTS_MAX: usize = 16;
/// Its saved state, at most.
pub const SAVE_MAX: usize = 64 * 1024;
/// A line for Pano to say, at most (bytes).
pub const SAY_MAX: usize = 200;
/// What a refused call returns.
pub const DENIED: i32 = -1;
/// A string a widget hands over, at most.
const STRING_MAX: usize = 4096;

/// One shape the widget drew this frame, in its own logical pixels.
#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Rect { x: f32, y: f32, w: f32, h: f32, colour: u32, alpha: f32, round: bool },
    Circle { x: f32, y: f32, r: f32, colour: u32, alpha: f32 },
    Text { x: f32, y: f32, text: String },
    Image { asset: u32, x: f32, y: f32, w: f32, h: f32 },
    /// Text in the one style at `size` 1 (the text's) or 2 (a clock's), in a style colour or the
    /// text's.
    Label { x: f32, y: f32, text: String, size: u8, colour: Option<u32>, dim: bool, max_w: f32 },
    /// An arc on a faint ring, as the timer and progress rings are drawn.
    Arc { x: f32, y: f32, r: f32, width: f32, from: f32, len: f32, colour: u32, alpha: f32 },
    Line { x1: f32, y1: f32, x2: f32, y2: f32, width: f32, colour: u32, alpha: f32 },
    /// The shared panel behind a widget.
    Panel { x: f32, y: f32, w: f32, h: f32 },
    /// A formula, laid out by Panoram's maths layout.
    Maths { x: f32, y: f32, latex: String, max_w: f32 },
    /// A sky, as the weather draws it.
    Sky { kind: u32, night: bool, x: f32, y: f32, size: f32 },
}

/// The text size and line height for a label's size: 1 the text's, 2 a clock's.
pub fn text_size(size: u8) -> (f32, f32) {
    use crate::bar_style::{CLOCK_LINE, CLOCK_PX, LINE, TEXT_PX};
    if size >= 2 {
        (CLOCK_PX, CLOCK_LINE)
    } else {
        (TEXT_PX, LINE)
    }
}

/// A line's width in the one text style at a label's size as drawn within `max_w` (cut short
/// past it), in logical pixels at `dpi`.
pub fn text_width(text: &str, size: u8, max_w: f32, dpi: f32) -> f32 {
    let (px, line) = text_size(size);
    crate::overlay::layout(&[(text, false, 1)], px * dpi, line * dpi, max_w * dpi, &[]).w as f32 / dpi
}

/// A formula's size in logical pixels within `max_w`, as drawn at `dpi`, without a panel.
pub fn maths_size(latex: &str, max_w: f32, dpi: f32) -> (f32, f32) {
    crate::widgets::maths::ink(latex, dpi, max_w * dpi).map_or((0.0, 0.0), |i| (i.w as f32 / dpi, i.h as f32 / dpi))
}

/// A width a widget gave, kept to what a bubble can be.
fn width(w: f32) -> f32 {
    if w.is_finite() {
        w.clamp(1.0, 4096.0)
    } else {
        4096.0
    }
}

/// One output, checked: what the widget asks for. Panoram decides whether it happens.
#[derive(Clone, Debug, PartialEq)]
pub enum Output {
    /// A line for Pano to say.
    Say(String),
    /// One of its own clips, by its index in the manifest's assets.
    Sound(usize),
    /// A game event ("move made"): data for Panoram, which acts on nothing in it.
    Move(String),
    /// Its state, to be handed back as `saved` next time.
    Save(Vec<u8>),
    /// One of its declared alerts at a time ahead (seconds since 1970): interruptions.rs keeps it
    /// only if Can interrupt is allowed.
    Schedule { alert: String, at: u64 },
}

/// What the signed manifest declared, as the sandbox checks it.
#[derive(Clone, Debug, Default)]
pub struct Declared {
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    /// Its own asset files' names, by index.
    pub assets: Vec<String>,
    /// Its declared alerts' ids (Can interrupt), for `schedule`.
    pub alerts: Vec<String>,
}

impl Declared {
    pub fn of(m: &Manifest) -> Declared {
        Declared {
            inputs: m.inputs.clone(),
            outputs: m.outputs.clone(),
            assets: m.assets.iter().map(|a| a.file.clone()).collect(),
            alerts: m.interrupt.iter().flat_map(|i| i.alerts.iter().map(|a| a.id.clone())).collect(),
        }
    }

    fn takes(&self, input: &str) -> bool {
        self.inputs.iter().any(|i| i == input)
    }

    fn gives(&self, output: &str) -> bool {
        self.outputs.iter().any(|o| o == output)
    }
}

/// What the host keeps for one widget.
pub struct Host {
    declared: Declared,
    pub shapes: Vec<Shape>,
    /// Its own size this frame, when it set one.
    pub size: Option<(f32, f32)>,
    /// The scale it's drawn at, so what it measures matches what's drawn to the pixel.
    pub dpi: f32,
    outputs: Vec<Output>,
    /// What it tried that was refused, once each, for the log.
    pub refused: Vec<String>,
    limits: StoreLimits,
}

impl Host {
    fn refuse(&mut self, what: String) -> i32 {
        if !self.refused.contains(&what) {
            self.refused.push(what);
        }
        DENIED
    }
}

/// One running widget.
pub struct Sandbox {
    store: Store<Host>,
    instance: Instance,
    memory: Option<Memory>,
    frame: TypedFunc<f32, ()>,
}

fn mem(caller: &Caller<'_, Host>) -> Option<Memory> {
    match caller.get_export("memory") {
        Some(Extern::Memory(m)) => Some(m),
        _ => None,
    }
}

fn read_bytes(caller: &Caller<'_, Host>, ptr: i32, len: i32, max: usize) -> Option<Vec<u8>> {
    let (ptr, len) = (usize::try_from(ptr).ok()?, usize::try_from(len).ok()?);
    if len > max {
        return None;
    }
    let mut buf = vec![0u8; len];
    mem(caller)?.read(caller, ptr, &mut buf).ok()?;
    Some(buf)
}

fn read_str(caller: &Caller<'_, Host>, ptr: i32, len: i32) -> Option<String> {
    String::from_utf8(read_bytes(caller, ptr, len, STRING_MAX)?).ok()
}

fn push(caller: &mut Caller<'_, Host>, s: Shape) -> i32 {
    let h = caller.data_mut();
    if !h.declared.gives("draw") {
        return h.refuse("draw (not declared)".into());
    }
    if h.shapes.len() >= SHAPES_MAX {
        return h.refuse("more shapes than a frame holds".into());
    }
    h.shapes.push(s);
    0
}

/// Checks one output against what's declared. Its own assets only, by exact file name.
pub fn check(d: &Declared, kind: &str, data: Vec<u8>) -> std::result::Result<Output, String> {
    if kind == "draw" || !d.gives(kind) {
        return Err(format!("{kind} (not declared)"));
    }
    let text = |data: Vec<u8>| String::from_utf8(data).map_err(|_| format!("{kind} (not text)"));
    match kind {
        "say" => {
            let line = text(data)?;
            let line = line.trim();
            if line.is_empty() || line.len() > SAY_MAX || line.contains(['\n', '\r']) {
                return Err("say (not one short line)".into());
            }
            Ok(Output::Say(line.to_string()))
        }
        "sound" => {
            let name = text(data)?;
            match d.assets.iter().position(|a| *a == name) {
                Some(i) => Ok(Output::Sound(i)),
                None => Err(format!("sound {name:?} (not one of its own files)")),
            }
        }
        "move" if data.len() <= STRING_MAX => Ok(Output::Move(text(data)?)),
        "save" if data.len() <= SAVE_MAX => Ok(Output::Save(data)),
        "move" | "save" => Err(format!("{kind} (too big)")),
        "schedule" if data.len() <= 128 => {
            #[derive(serde::Deserialize)]
            #[serde(deny_unknown_fields)]
            struct S {
                alert: String,
                at: u64,
            }
            let s: S = serde_json::from_slice(&data).map_err(|_| "schedule (not {alert, at})".to_string())?;
            if !d.alerts.contains(&s.alert) {
                return Err(format!("schedule {:?} (not one of its declared alerts)", s.alert));
            }
            Ok(Output::Schedule { alert: s.alert, at: s.at })
        }
        "schedule" => Err("schedule (too big)".into()),
        _ => Err(format!("{kind} (unknown)")),
    }
}

fn linker(engine: &Engine) -> Result<Linker<Host>> {
    let mut l = Linker::<Host>::new(engine);
    l.func_wrap("pano", "rect", |mut c: Caller<'_, Host>, x: f32, y: f32, w: f32, h: f32, colour: i32, alpha: f32, round: i32| -> i32 {
        push(&mut c, Shape::Rect { x, y, w, h, colour: colour.max(0) as u32, alpha: alpha.clamp(0.0, 1.0), round: round != 0 })
    })
    .map_err(|e| anyhow!("{e}"))?;
    l.func_wrap("pano", "circle", |mut c: Caller<'_, Host>, x: f32, y: f32, r: f32, colour: i32, alpha: f32| -> i32 {
        push(&mut c, Shape::Circle { x, y, r, colour: colour.max(0) as u32, alpha: alpha.clamp(0.0, 1.0) })
    })
    .map_err(|e| anyhow!("{e}"))?;
    l.func_wrap("pano", "text", |mut c: Caller<'_, Host>, ptr: i32, len: i32, x: f32, y: f32| -> i32 {
        match read_str(&c, ptr, len) {
            Some(text) => push(&mut c, Shape::Text { x, y, text }),
            None => DENIED,
        }
    })
    .map_err(|e| anyhow!("{e}"))?;
    l.func_wrap("pano", "label", |mut c: Caller<'_, Host>, ptr: i32, len: i32, x: f32, y: f32, size: i32, colour: i32, dim: i32, max_w: f32| -> i32 {
        match read_str(&c, ptr, len) {
            Some(text) => push(&mut c, Shape::Label { x, y, text, size: size.clamp(1, 2) as u8, colour: u32::try_from(colour).ok(), dim: dim != 0, max_w: width(max_w) }),
            None => DENIED,
        }
    })
    .map_err(|e| anyhow!("{e}"))?;
    l.func_wrap("pano", "arc", |mut c: Caller<'_, Host>, x: f32, y: f32, r: f32, width: f32, from: f32, len: f32, colour: i32, alpha: f32| -> i32 {
        push(&mut c, Shape::Arc { x, y, r, width, from, len: len.clamp(0.0, 1.0), colour: colour.max(0) as u32, alpha: alpha.clamp(0.0, 1.0) })
    })
    .map_err(|e| anyhow!("{e}"))?;
    l.func_wrap("pano", "line", |mut c: Caller<'_, Host>, x1: f32, y1: f32, x2: f32, y2: f32, width: f32, colour: i32, alpha: f32| -> i32 {
        push(&mut c, Shape::Line { x1, y1, x2, y2, width, colour: colour.max(0) as u32, alpha: alpha.clamp(0.0, 1.0) })
    })
    .map_err(|e| anyhow!("{e}"))?;
    l.func_wrap("pano", "panel", |mut c: Caller<'_, Host>, x: f32, y: f32, w: f32, h: f32| -> i32 { push(&mut c, Shape::Panel { x, y, w, h }) })
        .map_err(|e| anyhow!("{e}"))?;
    l.func_wrap("pano", "maths", |mut c: Caller<'_, Host>, ptr: i32, len: i32, x: f32, y: f32, max_w: f32| -> i32 {
        match read_str(&c, ptr, len) {
            Some(latex) => push(&mut c, Shape::Maths { x, y, latex, max_w: width(max_w) }),
            None => DENIED,
        }
    })
    .map_err(|e| anyhow!("{e}"))?;
    l.func_wrap("pano", "sky", |mut c: Caller<'_, Host>, kind: i32, night: i32, x: f32, y: f32, size: f32| -> i32 {
        push(&mut c, Shape::Sky { kind: kind.max(0) as u32, night: night != 0, x, y, size: size.clamp(0.0, 512.0) })
    })
    .map_err(|e| anyhow!("{e}"))?;
    l.func_wrap("pano", "measure", |c: Caller<'_, Host>, ptr: i32, len: i32, size: i32, max_w: f32| -> f32 {
        let dpi = c.data().dpi;
        read_str(&c, ptr, len).map_or(0.0, |t| text_width(&t, size.clamp(1, 2) as u8, width(max_w), dpi))
    })
    .map_err(|e| anyhow!("{e}"))?;
    l.func_wrap("pano", "text_h", |_c: Caller<'_, Host>, size: i32| -> f32 { text_size(size.clamp(1, 2) as u8).1 })
        .map_err(|e| anyhow!("{e}"))?;
    l.func_wrap("pano", "maths_w", |c: Caller<'_, Host>, ptr: i32, len: i32, max_w: f32| -> f32 { read_str(&c, ptr, len).map_or(0.0, |t| maths_size(&t, width(max_w), c.data().dpi).0) })
        .map_err(|e| anyhow!("{e}"))?;
    l.func_wrap("pano", "maths_h", |c: Caller<'_, Host>, ptr: i32, len: i32, max_w: f32| -> f32 { read_str(&c, ptr, len).map_or(0.0, |t| maths_size(&t, width(max_w), c.data().dpi).1) })
        .map_err(|e| anyhow!("{e}"))?;
    l.func_wrap("pano", "size", |mut c: Caller<'_, Host>, w: f32, h: f32| -> i32 {
        if !(w.is_finite() && h.is_finite()) || w < 0.0 || h < 0.0 || w > 4096.0 || h > 4096.0 {
            return c.data_mut().refuse("a size out of range".into());
        }
        c.data_mut().size = Some((w, h));
        0
    })
    .map_err(|e| anyhow!("{e}"))?;
    l.func_wrap("pano", "image", |mut c: Caller<'_, Host>, asset: i32, x: f32, y: f32, w: f32, h: f32| -> i32 {
        let own = usize::try_from(asset).is_ok_and(|i| i < c.data().declared.assets.len());
        if !own {
            return c.data_mut().refuse(format!("image {asset} (not one of its own files)"));
        }
        push(&mut c, Shape::Image { asset: asset as u32, x, y, w, h })
    })
    .map_err(|e| anyhow!("{e}"))?;
    l.func_wrap("pano", "emit", |mut c: Caller<'_, Host>, kp: i32, kl: i32, dp: i32, dl: i32| -> i32 {
        let (Some(kind), Some(data)) = (read_str(&c, kp, kl), read_bytes(&c, dp, dl, SAVE_MAX.max(STRING_MAX))) else {
            return c.data_mut().refuse("an output it couldn't hand over".into());
        };
        let h = c.data_mut();
        if h.outputs.len() >= OUTPUTS_MAX {
            return h.refuse("more outputs than a frame holds".into());
        }
        match check(&h.declared, &kind, data) {
            Ok(o) => {
                h.outputs.push(o);
                0
            }
            Err(why) => h.refuse(why),
        }
    })
    .map_err(|e| anyhow!("{e}"))?;
    Ok(l)
}

impl Sandbox {
    /// Loads a verified module with what its manifest declared, then hands it its inputs to start
    /// with: its assets' bytes and its saved state, each only when declared.
    pub fn new(module: &[u8], declared: Declared, assets: &[Vec<u8>], saved: Option<&[u8]>) -> Result<Sandbox> {
        if module.len() > MODULE_MAX {
            bail!("the module is over {} MB", MODULE_MAX / 1024 / 1024);
        }
        let mut config = Config::default();
        config.consume_fuel(true);
        let engine = Engine::new(&config);
        let module = Module::new(&engine, module).map_err(|e| anyhow!("the module isn't valid: {e}"))?;
        let limits = StoreLimitsBuilder::new().memory_size(MEMORY_MAX).memories(1).tables(4).instances(1).trap_on_grow_failure(true).build();
        let host = Host { declared, shapes: vec![], size: None, dpi: 1.0, outputs: vec![], refused: vec![], limits };
        let mut store = Store::new(&engine, host);
        store.limiter(|h| &mut h.limits);
        store.set_fuel(FRAME_FUEL).map_err(|e| anyhow!("{e}"))?;
        let instance: Instance = linker(&engine)?.instantiate_and_start(&mut store, &module).map_err(|e| anyhow!("it can't start: {e}"))?;
        let memory = instance.get_memory(&store, "memory");
        let frame = instance.get_typed_func::<f32, ()>(&store, "frame").map_err(|_| anyhow!("it has no frame function"))?;
        let mut s = Sandbox { store, instance, memory, frame };
        if let Ok(init) = instance.get_typed_func::<(), ()>(&s.store, "init") {
            s.store.set_fuel(FRAME_FUEL).map_err(|e| anyhow!("{e}"))?;
            init.call(&mut s.store, ()).map_err(stopped)?;
        }
        if s.store.data().declared.takes("assets") {
            for (i, a) in assets.iter().enumerate() {
                s.give(2, i as i32, a)?;
            }
        }
        if let (true, Some(saved)) = (s.store.data().declared.takes("saved"), saved) {
            s.give(0, 0, saved)?;
        }
        Ok(s)
    }

    /// Hands it data: into memory it allocated itself, then its `data` export.
    fn give(&mut self, kind: i32, index: i32, bytes: &[u8]) -> Result<()> {
        let (Ok(alloc), Ok(data), Some(m)) = (
            self.instance.get_typed_func::<i32, i32>(&self.store, "alloc"),
            self.instance.get_typed_func::<(i32, i32, i32, i32), ()>(&self.store, "data"),
            self.memory,
        ) else {
            return Ok(());
        };
        let len = i32::try_from(bytes.len()).map_err(|_| anyhow!("too much to hand over"))?;
        self.store.set_fuel(FRAME_FUEL).map_err(|e| anyhow!("{e}"))?;
        let ptr = alloc.call(&mut self.store, len).map_err(stopped)?;
        let at = usize::try_from(ptr).map_err(|_| anyhow!("it gave a bad place for its data"))?;
        m.write(&mut self.store, at, bytes).map_err(|_| anyhow!("it gave a bad place for its data"))?;
        self.store.set_fuel(FRAME_FUEL).map_err(|e| anyhow!("{e}"))?;
        data.call(&mut self.store, (kind, index, ptr, len)).map_err(stopped)
    }

    /// Runs one frame: the widget draws into a fresh list of shapes. An error stops it.
    pub fn frame(&mut self, t: f32) -> Result<&[Shape]> {
        self.store.data_mut().shapes.clear();
        self.store.set_fuel(FRAME_FUEL).map_err(|e| anyhow!("{e}"))?;
        self.frame.call(&mut self.store, t).map_err(stopped)?;
        Ok(&self.store.data().shapes)
    }

    /// A pointer event while it's focused, when it declared `pointer` and has an `input` export.
    pub fn pointer(&mut self, kind: i32, x: f32, y: f32) -> Result<()> {
        if !self.store.data().declared.takes("pointer") {
            return Ok(());
        }
        let Ok(f) = self.instance.get_typed_func::<(i32, f32, f32), ()>(&self.store, "input") else { return Ok(()) };
        self.store.set_fuel(FRAME_FUEL).map_err(|e| anyhow!("{e}"))?;
        f.call(&mut self.store, (kind, x, y)).map_err(stopped)
    }

    /// Sets the scale it's drawn at (for `measure`).
    pub fn set_dpi(&mut self, dpi: f32) {
        self.store.data_mut().dpi = dpi;
    }

    /// What Panoram shows in one of its own widgets, as JSON, when it declared `data`.
    pub fn data(&mut self, json: &[u8]) -> Result<()> {
        if !self.store.data().declared.takes("data") {
            return Ok(());
        }
        self.give(3, 0, json)
    }

    /// A line Panoram routed to it ("move the seven onto the eight"), when it declared `voice`.
    pub fn voice(&mut self, line: &str) -> Result<()> {
        if !self.store.data().declared.takes("voice") {
            return Ok(());
        }
        self.give(1, 0, line.as_bytes())
    }

    /// Its checked outputs since last asked, for Panoram to choose what to do with.
    pub fn take_outputs(&mut self) -> Vec<Output> {
        std::mem::take(&mut self.store.data_mut().outputs)
    }

    pub fn host(&self) -> &Host {
        self.store.data()
    }

    /// How much memory it uses now, in bytes.
    pub fn memory_bytes(&self) -> usize {
        self.memory.map_or(0, |m| m.data(&self.store).len())
    }
}

/// Why a call stopped the widget, in words for the log.
fn stopped(e: wasmi::Error) -> anyhow::Error {
    if e.as_trap_code() == Some(wasmi::TrapCode::OutOfFuel) || e.to_string().to_lowercase().contains("fuel") {
        anyhow!("it used more than a frame's work")
    } else {
        anyhow!("it stopped: {e}")
    }
}

/// The style set's opacities, for packs: the panel's, dimmed text's and a track's.
pub fn alphas() -> serde_json::Value {
    let l = crate::bar_style::look();
    serde_json::json!({ "panel": l.panel, "dim": l.dim, "line": l.line })
}

/// The style set's colour for a number a widget uses: 0 the text, 1 the bubble's own colour,
/// 2 links' blue, 3 the stand-in tile, then each orb's three tones (highlight, body, rim) in
/// [`ORBS`]' order from 4, then 28 the green of something done or on time, 29 the red of something
/// that failed and 31 the amber of something late. Unknown numbers are the text's colour.
pub fn colour(n: u32) -> [f32; 3] {
    let l = crate::bar_style::look();
    match n {
        0 => l.text,
        1 => l.fill,
        2 => l.link,
        3 => l.tile,
        28 => l.green,
        29 => l.red,
        31 => l.amber,
        n => {
            let i = (n - 4) as usize;
            ORBS.get(i / 3).map_or(l.text, |o| l.orb(o)[i % 3])
        }
    }
}

/// The orbs' names in [`colour`]'s numbering.
pub const ORBS: &[&str] = &["free", "plus", "pro", "max", "enterprise", "token", "warning", "stop"];


#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn wasm(wat: &str) -> Vec<u8> {
        wat::parse_str(wat).unwrap()
    }

    fn declared(d: &[&str]) -> Declared {
        let inputs = super::super::manifest::INPUTS;
        Declared {
            inputs: d.iter().filter(|c| inputs.contains(c)).map(|c| c.to_string()).collect(),
            outputs: d.iter().filter(|c| !inputs.contains(c)).map(|c| c.to_string()).collect(),
            assets: vec!["paper.bin".into(), "tap.wav".into()],
            alerts: vec!["your-turn".into()],
        }
    }

    /// `schedule` holds only one of its own declared alerts and a time: no other field, no text.
    #[test]
    fn a_schedule_names_only_a_declared_alert() {
        let d = declared(&["schedule"]);
        assert_eq!(check(&d, "schedule", br#"{"alert":"your-turn","at":1900000000}"#.to_vec()), Ok(Output::Schedule { alert: "your-turn".into(), at: 1_900_000_000 }));
        assert!(check(&d, "schedule", br#"{"alert":"arrival","at":1900000000}"#.to_vec()).is_err(), "not declared");
        assert!(check(&d, "schedule", br#"{"alert":"your-turn","at":1900000000,"say":"hi"}"#.to_vec()).is_err(), "no free text");
        assert!(check(&declared(&["say"]), "schedule", br#"{"alert":"your-turn","at":1}"#.to_vec()).is_err(), "schedule not declared");
    }

    /// Draws one rect each frame and, the first frame, says "hi".
    pub(crate) const DRAWS: &str = r#"(module
        (import "pano" "rect" (func $rect (param f32 f32 f32 f32 i32 f32 i32) (result i32)))
        (import "pano" "emit" (func $emit (param i32 i32 i32 i32) (result i32)))
        (memory (export "memory") 1)
        (data (i32.const 0) "sayhi")
        (global $said (mut i32) (i32.const 0))
        (func (export "frame") (param $t f32)
          (drop (call $rect (f32.const 10) (f32.const 10) (f32.const 50) (f32.const 30) (i32.const 6) (f32.const 1) (i32.const 1)))
          (if (i32.eqz (global.get $said)) (then (drop (call $emit (i32.const 0) (i32.const 3) (i32.const 3) (i32.const 2))) (global.set $said (i32.const 1))))))"#;

    /// Emits each `kind` with its `data` (pairs laid out in memory) once, the first frame.
    fn emits(pairs: &[(&str, &str)]) -> Vec<u8> {
        let mut data = String::new();
        let mut calls = String::new();
        let mut at = 0;
        for (k, d) in pairs {
            data.push_str(&format!("(data (i32.const {at}) \"{k}{d}\")"));
            calls.push_str(&format!("(drop (call $emit (i32.const {at}) (i32.const {}) (i32.const {}) (i32.const {})))", k.len(), at + k.len(), d.len()));
            at += k.len() + d.len() + 1;
        }
        wasm(&format!(
            r#"(module (import "pano" "emit" (func $emit (param i32 i32 i32 i32) (result i32))) (memory (export "memory") 1) {data}
               (func (export "frame") (param f32) {calls}))"#
        ))
    }

    #[test]
    fn a_widget_draws_and_hands_back_what_it_declared() {
        let mut s = Sandbox::new(&wasm(DRAWS), declared(&["draw", "say"]), &[], None).unwrap();
        let shapes = s.frame(0.0).unwrap().to_vec();
        assert_eq!(shapes, vec![Shape::Rect { x: 10.0, y: 10.0, w: 50.0, h: 30.0, colour: 6, alpha: 1.0, round: true }]);
        assert_eq!(s.take_outputs(), vec![Output::Say("hi".into())]);
        assert!(s.host().refused.is_empty());
    }

    /// An output it didn't declare is refused and noted; drawing too.
    #[test]
    fn an_undeclared_output_is_refused() {
        let mut s = Sandbox::new(&wasm(DRAWS), declared(&[]), &[], None).unwrap();
        assert!(s.frame(0.0).unwrap().is_empty());
        assert!(s.take_outputs().is_empty());
        assert_eq!(s.host().refused, vec!["draw (not declared)".to_string(), "say (not declared)".to_string()]);
    }

    /// Everything a widget might try past its declared outputs: Panoram's tools, other widgets, the
    /// computer. Each is either an import Panoram doesn't offer (the module doesn't load) or an
    /// output kind no manifest can declare (refused).
    #[test]
    fn a_widget_cant_reach_anything_beyond_its_declared_outputs() {
        for (module, name, params) in [
            ("wasi_snapshot_preview1", "path_open", "(param i32 i32 i32 i32 i32 i64 i64 i32 i32) (result i32)"),
            ("wasi_snapshot_preview1", "fd_read", "(param i32 i32 i32 i32) (result i32)"),
            ("wasi_snapshot_preview1", "sock_open", "(param i32 i32 i32) (result i32)"),
            ("wasi_snapshot_preview1", "clock_time_get", "(param i32 i64 i32) (result i32)"),
            ("wasi_snapshot_preview1", "proc_exit", "(param i32)"),
            ("wasi_snapshot_preview1", "environ_get", "(param i32 i32) (result i32)"),
            ("env", "fopen", "(param i32 i32) (result i32)"),
            ("pano", "open_file", "(param i32 i32) (result i32)"),
            ("pano", "tool", "(param i32 i32 i32 i32) (result i32)"),
            ("pano", "open_page", "(param i32 i32) (result i32)"),
            ("pano", "play_sound", "(param i32 i32) (result i32)"),
            ("pano", "say", "(param i32 i32) (result i32)"),
            ("pano", "store_get", "(param i32 i32 i32 i32) (result i32)"),
            ("pano", "asset_read", "(param i32 i32 i32) (result i32)"),
            ("pano", "widget", "(param i32 i32 i32 i32) (result i32)"),
            ("pano", "now", "(result f64)"),
        ] {
            let w = format!(r#"(module (import "{module}" "{name}" (func {params})) (memory (export "memory") 1) (func (export "frame") (param f32)))"#);
            let all = [super::super::manifest::INPUTS, super::super::manifest::OUTPUTS].concat();
            let e = Sandbox::new(&wasm(&w), declared(&all), &[], None).err().expect(name).to_string();
            assert!(e.contains("can't start"), "{name}: {e}");
        }
        // Output kinds that would be actions: refused even when a (forged) list names them.
        let tries = [("tool", "open_page https://example.com"), ("open_page", "https://example.com"), ("widget", "other"), ("run", "calc.exe")];
        let mut s = Sandbox::new(&emits(&tries), declared(&["tool", "open_page", "widget", "run"]), &[], None).unwrap();
        s.frame(0.0).unwrap();
        assert!(s.take_outputs().is_empty());
        assert_eq!(s.host().refused.len(), tries.len(), "{:?}", s.host().refused);
    }

    /// `sound` names one of its own files exactly; another widget's, a path, or anything not in
    /// its pack is refused.
    #[test]
    fn an_output_naming_another_widgets_assets_is_refused() {
        let tries = [
            ("sound", "tap.wav"),
            ("sound", "../other/flip.wav"),
            ("sound", "other/flip.wav"),
            ("sound", "flip.wav"),
            ("sound", "C:/Windows/Media/chord.wav"),
            ("sound", "/sketch/tap.wav"),
        ];
        let mut s = Sandbox::new(&emits(&tries), declared(&["sound"]), &[], None).unwrap();
        s.frame(0.0).unwrap();
        assert_eq!(s.take_outputs(), vec![Output::Sound(1)]);
        assert_eq!(s.host().refused.len(), 5, "{:?}", s.host().refused);
        // The same for drawing: an image index past its own pack.
        let w = r#"(module (import "pano" "image" (func $i (param i32 f32 f32 f32 f32) (result i32))) (memory (export "memory") 1)
            (func (export "frame") (param f32) (drop (call $i (i32.const 0) (f32.const 0) (f32.const 0) (f32.const 9) (f32.const 9)))
              (drop (call $i (i32.const 2) (f32.const 0) (f32.const 0) (f32.const 9) (f32.const 9)))
              (drop (call $i (i32.const -1) (f32.const 0) (f32.const 0) (f32.const 9) (f32.const 9)))))"#;
        let mut s = Sandbox::new(&wasm(w), declared(&["draw"]), &[], None).unwrap();
        assert_eq!(s.frame(0.0).unwrap().len(), 1);
        assert_eq!(s.host().refused.len(), 2);
    }

    #[test]
    fn outputs_are_checked_for_shape_and_size() {
        let d = declared(&["say", "move", "save"]);
        assert!(check(&d, "say", b"two\nlines".to_vec()).is_err());
        assert!(check(&d, "say", vec![b'a'; SAY_MAX + 1]).is_err());
        assert!(check(&d, "say", vec![0xff]).is_err());
        assert!(check(&d, "save", vec![0; SAVE_MAX + 1]).is_err());
        assert_eq!(check(&d, "move", b"{\"card\":\"7h\"}".to_vec()), Ok(Output::Move("{\"card\":\"7h\"}".into())));
        assert!(check(&d, "draw", vec![]).is_err(), "drawing is calls, not an output");
    }

    /// An endless loop runs out of the frame's work and stops that widget only: another goes on.
    #[test]
    fn a_fuel_overrun_stops_only_that_widget() {
        let spin = r#"(module (memory (export "memory") 1) (func (export "frame") (param f32) (loop $l (br $l))))"#;
        let mut bad = Sandbox::new(&wasm(spin), declared(&[]), &[], None).unwrap();
        let mut good = Sandbox::new(&wasm(DRAWS), declared(&["draw"]), &[], None).unwrap();
        let e = bad.frame(0.0).unwrap_err().to_string();
        assert!(e.contains("more than a frame's work"), "{e}");
        assert_eq!(good.frame(0.0).unwrap().len(), 1);
        assert_eq!(good.frame(1.0).unwrap().len(), 1);
    }

    #[test]
    fn memory_and_size_are_capped() {
        let grow = r#"(module (memory (export "memory") 1) (func (export "frame") (param f32) (drop (memory.grow (i32.const 1000)))))"#;
        let mut s = Sandbox::new(&wasm(grow), declared(&[]), &[], None).unwrap();
        assert!(s.frame(0.0).is_err() || s.memory_bytes() <= MEMORY_MAX, "past {MEMORY_MAX} bytes");
        let big = r#"(module (memory (export "memory") 1000) (func (export "frame") (param f32)))"#;
        assert!(Sandbox::new(&wasm(big), declared(&[]), &[], None).is_err(), "starts over the memory cap");
        assert!(Sandbox::new(&vec![0u8; MODULE_MAX + 1], declared(&[]), &[], None).is_err());
    }

    /// Inputs arrive only when declared: its assets, its saved state, a voice line, the pointer.
    #[test]
    fn inputs_arrive_only_when_declared() {
        // Adds up every byte length handed to it and counts pointer events.
        let w = r#"(module (memory (export "memory") 1)
            (global (export "got") (mut i32) (i32.const 0))
            (func (export "alloc") (param i32) (result i32) (i32.const 1024))
            (func (export "data") (param $k i32) (param $i i32) (param $p i32) (param $l i32)
              (global.set 0 (i32.add (global.get 0) (local.get $l))))
            (func (export "input") (param i32 f32 f32) (global.set 0 (i32.add (global.get 0) (i32.const 1000))))
            (func (export "frame") (param f32)))"#;
        let got = |s: &Sandbox| -> i32 {
            let Some(wasmi::Extern::Global(g)) = s.instance.get_export(&s.store, "got") else { panic!() };
            g.get(&s.store).i32().unwrap()
        };
        let assets = vec![b"leaf".to_vec(), b"click".to_vec()];
        let mut s = Sandbox::new(&wasm(w), declared(&[]), &assets, Some(b"saved")).unwrap();
        s.voice("hello").unwrap();
        s.pointer(0, 1.0, 1.0).unwrap();
        assert_eq!(got(&s), 0, "nothing declared, nothing handed over");
        let mut s = Sandbox::new(&wasm(w), declared(&["assets", "saved", "voice", "pointer"]), &assets, Some(b"saved")).unwrap();
        assert_eq!(got(&s), 4 + 5 + 5);
        s.voice("hello").unwrap();
        s.pointer(0, 1.0, 1.0).unwrap();
        assert_eq!(got(&s), 14 + 5 + 1000);
    }

    /// How long a frame of a busy widget takes in the interpreter (not a check): a game drawing
    /// 52 cards and some work per card. `cargo test --profile quick sandbox::tests::frame_cost
    /// -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn frame_cost() {
        let w = r#"(module
            (import "pano" "rect" (func $rect (param f32 f32 f32 f32 i32 f32 i32) (result i32)))
            (memory (export "memory") 1)
            (func (export "frame") (param $t f32) (local $i i32) (local $j i32) (local $acc f32)
              (local.set $i (i32.const 0))
              (loop $cards
                (local.set $j (i32.const 0))
                (loop $work
                  (local.set $acc (f32.add (local.get $acc) (f32.mul (local.get $t) (f32.const 1.0001))))
                  (local.set $j (i32.add (local.get $j) (i32.const 1)))
                  (br_if $work (i32.lt_u (local.get $j) (i32.const 200))))
                (drop (call $rect (f32.convert_i32_u (local.get $i)) (local.get $acc) (f32.const 40) (f32.const 56) (i32.const 0) (f32.const 1) (i32.const 1)))
                (local.set $i (i32.add (local.get $i) (i32.const 1)))
                (br_if $cards (i32.lt_u (local.get $i) (i32.const 52))))))"#;
        let mut s = Sandbox::new(&wasm(w), declared(&["draw"]), &[], None).unwrap();
        let n = 600;
        let at = std::time::Instant::now();
        for i in 0..n {
            s.frame(i as f32 / 60.0).unwrap();
        }
        println!("{:.3} ms a frame (52 shapes, ~10,000 instructions)", at.elapsed().as_secs_f64() * 1000.0 / n as f64);
    }
}
