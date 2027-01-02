//! Linux on Wayland: the bar in a layer-shell surface on the overlay layer (KDE, Sway, Hyprland
//! and other wlroots desktops), so it floats above every window, full-screen ones included. Its
//! input region is the bar while Panoram isn't acting, empty otherwise. GNOME has no layer-shell;
//! there Panoram uses its X11 window through XWayland.
//!
//! The surface is made when the bar opens and dropped when it closes, so nothing of Panoram's is
//! left for the desktop to draw while it's hidden. Wayland gives apps no way to read the screen
//! without asking, so the bar has its plain dark background here.

use super::Mouse;
use crate::overlay::Area;
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, Region},
    delegate_compositor, delegate_layer, delegate_output, delegate_pointer, delegate_registry, delegate_seat,
    delegate_shm,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        pointer::{PointerEvent, PointerEventKind, PointerHandler},
        Capability, SeatHandler, SeatState,
    },
    shell::{
        wlr_layer::{Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface, LayerSurfaceConfigure},
        WaylandSurface,
    },
    shm::{slot::SlotPool, Shm, ShmHandler},
};
use std::os::fd::AsRawFd;
use std::time::{Duration, Instant};
use wayland_client::{
    globals::registry_queue_init,
    protocol::{wl_output, wl_pointer, wl_seat, wl_shm, wl_surface},
    Connection, EventQueue, QueueHandle,
};

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// The left mouse button (Linux input code BTN_LEFT).
const BTN_LEFT: u32 = 0x110;

struct State {
    registry: RegistryState,
    seat: SeatState,
    outputs: OutputState,
    compositor: CompositorState,
    layer_shell: LayerShell,
    shm: Shm,
    pool: SlotPool,
    layer: Option<LayerSurface>,
    configured: bool,
    pointer: Option<wl_pointer::WlPointer>,
    /// The pointer over the surface (logical, the surface's own), and the left button.
    at: Option<(f64, f64)>,
    down: bool,
}

pub struct Window {
    _conn: Connection,
    queue: EventQueue<State>,
    qh: QueueHandle<State>,
    state: State,
    scale: i32,
    /// Where the surface is (logical) and how big (pixels).
    placed: (i32, i32, usize, usize),
    taking: bool,
    reduce: Option<(bool, Instant)>,
    /// It's the bar, whose place Panoram's screen pictures cover (false for the pointer).
    pub(super) bar: bool,
}

impl Window {
    /// A layer-shell window, if this is a Wayland desktop that offers layer-shell.
    pub fn open() -> Res<Window> {
        let conn = Connection::connect_to_env()?;
        let (globals, mut queue) = registry_queue_init::<State>(&conn)?;
        let qh = queue.handle();
        let compositor = CompositorState::bind(&globals, &qh)?;
        let layer_shell = LayerShell::bind(&globals, &qh)?;
        let shm = Shm::bind(&globals, &qh)?;
        let pool = SlotPool::new(256 * 64 * 4, &shm)?;
        let mut state = State {
            registry: RegistryState::new(&globals),
            seat: SeatState::new(&globals, &qh),
            outputs: OutputState::new(&globals, &qh),
            compositor,
            layer_shell,
            shm,
            pool,
            layer: None,
            configured: false,
            pointer: None,
            at: None,
            down: false,
        };
        // The outputs' details and the seat's pointer arrive over a couple of round trips.
        queue.roundtrip(&mut state)?;
        queue.roundtrip(&mut state)?;
        let scale = state.output().map_or(1, |o| o.scale_factor.max(1));
        Ok(Window { _conn: conn, queue, qh, state, scale, placed: (0, 0, 0, 0), taking: false, reduce: None, bar: true })
    }

    /// Reads and handles whatever the compositor sent, without waiting.
    fn pump(&mut self) {
        let _ = self.queue.flush();
        if let Some(guard) = self.queue.prepare_read() {
            let mut fd = libc::pollfd { fd: guard.connection_fd().as_raw_fd(), events: libc::POLLIN, revents: 0 };
            if unsafe { libc::poll(&mut fd, 1, 0) } > 0 {
                let _ = guard.read();
            }
        }
        let _ = self.queue.dispatch_pending(&mut self.state);
    }

    pub fn scale(&self) -> f32 {
        self.scale as f32
    }

    /// The main output, in pixels. Positions are measured from the part the desktop's panels
    /// leave free.
    pub fn area(&mut self) -> Area {
        self.pump();
        let (w, h) = self.state.output().and_then(|o| o.logical_size).unwrap_or((1920, 1080));
        Area { l: 0.0, t: 0.0, r: (w * self.scale) as f32, b: (h * self.scale) as f32 }
    }

    pub fn reduce_motion(&mut self) -> bool {
        super::reduce_motion(&mut self.reduce)
    }

    /// The pointer, when it's over the bar (Wayland tells a window nothing else).
    pub fn pointer(&mut self) -> (f32, f32, bool) {
        self.pump();
        let s = self.scale as f64;
        match self.state.at {
            Some((x, y)) => (((self.placed.0 as f64 + x) * s) as f32, ((self.placed.1 as f64 + y) * s) as f32, self.state.down),
            None => (-1e6, -1e6, self.state.down),
        }
    }

    pub fn mouse(&self) -> Mouse {
        Mouse::OverBar
    }

    pub fn take_mouse(&mut self, rect: Option<(i32, i32, i32, i32)>, _hot: bool) {
        self.taking = rect.is_some();
        self.set_input();
    }

    fn set_input(&mut self) {
        let Some(layer) = &self.state.layer else { return };
        if let Ok(r) = Region::new(&self.state.compositor) {
            if self.taking {
                r.add(0, 0, i32::MAX / 2, i32::MAX / 2);
            }
            layer.wl_surface().set_input_region(Some(r.wl_region()));
            layer.commit();
            let _ = self.queue.flush();
        }
    }

    pub fn front_changed(&mut self) -> bool {
        false
    }

    pub fn reads_behind_itself(&self) -> bool {
        false
    }

    pub fn read_behind(&mut self, _x: i32, _y: i32, _w: usize, _h: usize, _out: &mut Vec<u8>) -> Option<usize> {
        None
    }

    /// The overlay layer is above everything already.
    pub fn raise(&mut self) {}

    pub fn show(&mut self, frame: &[u8], w: usize, h: usize, x: i32, y: i32) {
        let s = self.scale;
        // Whole logical pixels: the buffer must be a multiple of the scale.
        let (lw, lh) = ((w as i32 + s - 1) / s, (h as i32 + s - 1) / s);
        let (lx, ly) = (x.div_euclid(s), y.div_euclid(s));
        if self.state.layer.is_none() {
            let surface = self.state.compositor.create_surface(&self.qh);
            let layer = self.state.layer_shell.create_layer_surface(&self.qh, surface, Layer::Overlay, Some("panoram"), None);
            layer.set_anchor(Anchor::TOP | Anchor::LEFT);
            layer.set_keyboard_interactivity(KeyboardInteractivity::None);
            layer.set_size(lw as u32, lh as u32);
            layer.set_margin(ly, 0, 0, lx);
            layer.wl_surface().set_buffer_scale(s);
            self.state.layer = Some(layer);
            self.state.configured = false;
            self.set_input();
            // The first buffer may only come after the compositor's first configure.
            let until = Instant::now() + Duration::from_millis(500);
            while !self.state.configured && Instant::now() < until {
                self.pump();
                std::thread::sleep(Duration::from_millis(1));
            }
            self.placed = (lx, ly, 0, 0);
        }
        let Some(layer) = &self.state.layer else { return };
        if (lx, ly) != (self.placed.0, self.placed.1) {
            layer.set_margin(ly, 0, 0, lx);
        }
        let (bw, bh) = ((lw * s) as usize, (lh * s) as usize);
        if (bw, bh) != (self.placed.2, self.placed.3) {
            layer.set_size(lw as u32, lh as u32);
        }
        self.placed = (lx, ly, bw, bh);
        let Ok((buffer, canvas)) = self.state.pool.create_buffer(bw as i32, bh as i32, bw as i32 * 4, wl_shm::Format::Argb8888) else { return };
        canvas.fill(0);
        // The bar's frame, at its place in the buffer (premultiplied BGRA is ARGB8888 here).
        let (dx, dy) = ((x - lx * s) as usize, (y - ly * s) as usize);
        for j in 0..h.min(bh.saturating_sub(dy)) {
            let n = (w.min(bw.saturating_sub(dx))) * 4;
            canvas[((j + dy) * bw + dx) * 4..][..n].copy_from_slice(&frame[j * w * 4..][..n]);
        }
        let surface = layer.wl_surface();
        if buffer.attach_to(surface).is_ok() {
            surface.damage_buffer(0, 0, bw as i32, bh as i32);
            layer.commit();
        }
        let _ = self.queue.flush();
        if self.bar {
            super::set_shown(Some((x, y, w as i32, h as i32)));
        }
    }

    pub fn hide(&mut self) {
        if self.bar {
            super::set_shown(None);
        }
        if self.state.layer.take().is_some() {
            self.state.at = None;
            let _ = self.queue.flush();
        }
    }

    pub fn close(mut self) {
        self.hide();
    }

    pub fn is_shown(&self) -> bool {
        self.state.layer.is_some() && self.state.configured
    }
}

impl State {
    fn output(&self) -> Option<smithay_client_toolkit::output::OutputInfo> {
        self.outputs.outputs().next().and_then(|o| self.outputs.info(&o))
    }
}

impl CompositorHandler for State {
    fn scale_factor_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: i32) {}
    fn transform_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: wl_output::Transform) {}
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {}
    fn surface_enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
    fn surface_leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
}

impl OutputHandler for State {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl LayerShellHandler for State {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface) {
        self.layer = None;
    }
    fn configure(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface, _: LayerSurfaceConfigure, _: u32) {
        self.configured = true;
    }
}

impl SeatHandler for State {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat
    }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
    fn new_capability(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: wl_seat::WlSeat, capability: Capability) {
        if capability == Capability::Pointer && self.pointer.is_none() {
            self.pointer = self.seat.get_pointer(qh, &seat).ok();
        }
    }
    fn remove_capability(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat, capability: Capability) {
        if capability == Capability::Pointer {
            if let Some(p) = self.pointer.take() {
                p.release();
            }
        }
    }
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl PointerHandler for State {
    fn pointer_frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_pointer::WlPointer, events: &[PointerEvent]) {
        for e in events {
            match e.kind {
                PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => self.at = Some(e.position),
                PointerEventKind::Leave { .. } => self.at = None,
                PointerEventKind::Press { button: BTN_LEFT, .. } => self.down = true,
                PointerEventKind::Release { button: BTN_LEFT, .. } => self.down = false,
                _ => {}
            }
        }
    }
}

impl ShmHandler for State {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for State {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState];
}

delegate_compositor!(State);
delegate_output!(State);
delegate_shm!(State);
delegate_seat!(State);
delegate_pointer!(State);
delegate_layer!(State);
delegate_registry!(State);
