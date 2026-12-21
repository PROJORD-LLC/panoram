//! Linux: the bar in an X11 override-redirect window (no title bar, never managed or moved by
//! the window manager), with a 32-bit visual so the desktop's compositor blends its see-through
//! corners, and an input shape so clicks pass through it except on the bar. On Wayland desktops
//! the same window runs through XWayland.
//!
//! X11 has no way to leave a window out of screen reads, so the frosted background is read just
//! before the bar shows (the window is unmapped then), once per opening.

use super::Mouse;
use crate::overlay::Area;
use std::time::{Duration, Instant};
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::shape::{self, ConnectionExt as _};
use x11rb::protocol::xproto::*;
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

type Res<T> = Result<T, Box<dyn std::error::Error>>;

pub struct Window {
    conn: RustConnection,
    root: u32,
    win: u32,
    gc: u32,
    depth: u8,
    scale: f32,
    /// Shown, where and how big.
    mapped: bool,
    geometry: (i32, i32, u16, u16),
    /// The window takes the mouse.
    taking: bool,
    active_atom: u32,
    workarea_atom: u32,
    front: bool,
    /// The most bytes one request may carry (images are sent in strips under it).
    max_request: usize,
    /// "Reduce motion", looked up at most this often (it runs a small program).
    reduce: Option<(bool, Instant)>,
}

fn intern(conn: &RustConnection, name: &str) -> Res<u32> {
    Ok(conn.intern_atom(false, name.as_bytes())?.reply()?.atom)
}

impl Window {
    pub fn open() -> Res<Window> {
        let (conn, screen_num) = RustConnection::connect(None)?;
        let screen = conn.setup().roots.get(screen_num).ok_or("no X11 screen")?.clone();
        let root = screen.root;
        // A 32-bit visual for see-through pixels. Without one (rare: very old servers), the bar
        // still shows, with the screen's own depth and dark corners.
        let argb = screen
            .allowed_depths
            .iter()
            .filter(|d| d.depth == 32)
            .flat_map(|d| d.visuals.iter())
            .find(|v| v.class == VisualClass::TRUE_COLOR)
            .map(|v| v.visual_id);
        let (depth, visual) = match argb {
            Some(v) => (32, v),
            None => (screen.root_depth, screen.root_visual),
        };
        let colormap = conn.generate_id()?;
        conn.create_colormap(ColormapAlloc::NONE, colormap, root, visual)?;
        let win = conn.generate_id()?;
        conn.create_window(
            depth,
            win,
            root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_OUTPUT,
            visual,
            &CreateWindowAux::new()
                // No background: a resize keeps the old pixels until the new ones arrive (no flash).
                .background_pixmap(x11rb::NONE)
                .border_pixel(0)
                .override_redirect(1)
                .colormap(colormap),
        )?;
        let utf8 = intern(&conn, "UTF8_STRING")?;
        conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_NAME, AtomEnum::STRING, b"Panoram")?;
        conn.change_property8(PropMode::REPLACE, win, intern(&conn, "_NET_WM_NAME")?, utf8, b"Panoram")?;
        conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, b"panoram\0Panoram\0")?;
        let kind = intern(&conn, "_NET_WM_WINDOW_TYPE")?;
        let notification = intern(&conn, "_NET_WM_WINDOW_TYPE_NOTIFICATION")?;
        conn.change_property32(PropMode::REPLACE, win, kind, AtomEnum::ATOM, &[notification])?;
        // Clicks pass through: an empty input shape (Shape 1.1).
        if conn.extension_information(shape::X11_EXTENSION_NAME)?.is_none() {
            return Err("the X server has no Shape extension, so the bar can't let clicks through".into());
        }
        conn.shape_rectangles(shape::SO::SET, shape::SK::INPUT, ClipOrdering::UNSORTED, win, 0, 0, &[])?;
        // The hand over the bar, as on Windows.
        let font = conn.generate_id()?;
        if conn.open_font(font, b"cursor")?.check().is_ok() {
            let cursor = conn.generate_id()?;
            // XC_hand2 and its mask.
            conn.create_glyph_cursor(cursor, font, font, 60, 61, 0, 0, 0, 0xffff, 0xffff, 0xffff)?;
            conn.change_window_attributes(win, &ChangeWindowAttributesAux::new().cursor(cursor))?;
            conn.close_font(font)?;
        }
        let gc = conn.generate_id()?;
        conn.create_gc(gc, win, &CreateGCAux::new())?;
        // Told when another window comes to the front, to go back on top.
        conn.change_window_attributes(root, &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE))?;
        let active_atom = intern(&conn, "_NET_ACTIVE_WINDOW")?;
        let workarea_atom = intern(&conn, "_NET_WORKAREA")?;
        let scale = xft_scale(&conn, root).unwrap_or(1.0);
        let max_request = conn.maximum_request_bytes();
        conn.flush()?;
        Ok(Window {
            conn,
            root,
            win,
            gc,
            depth,
            scale,
            mapped: false,
            geometry: (0, 0, 1, 1),
            taking: false,
            active_atom,
            workarea_atom,
            front: false,
            max_request,
            reduce: None,
        })
    }

    /// Display scaling (Xft.dpi, which GNOME, KDE and Xfce set), at least 1.
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// The main screen's work area: the primary monitor, less the desktop's panels.
    pub fn area(&mut self) -> Area {
        let s = &self.conn.setup().roots[0];
        let full = (0i32, 0i32, s.width_in_pixels as i32, s.height_in_pixels as i32);
        let primary = self.primary().unwrap_or(full);
        let work = self.workarea().unwrap_or(full);
        // Where the two overlap (the work area spans every monitor).
        let l = primary.0.max(work.0);
        let t = primary.1.max(work.1);
        let r = (primary.0 + primary.2).min(work.0 + work.2);
        let b = (primary.1 + primary.3).min(work.1 + work.3);
        let (l, t, r, b) = if r - l > 100 && b - t > 100 {
            (l, t, r, b)
        } else {
            (primary.0, primary.1, primary.0 + primary.2, primary.1 + primary.3)
        };
        Area { l: l as f32, t: t as f32, r: r as f32, b: b as f32 }
    }

    fn primary(&self) -> Option<(i32, i32, i32, i32)> {
        let out = self.conn.randr_get_output_primary(self.root).ok()?.reply().ok()?.output;
        let info = self.conn.randr_get_output_info(out, 0).ok()?.reply().ok()?;
        let crtc = self.conn.randr_get_crtc_info(info.crtc, 0).ok()?.reply().ok()?;
        (crtc.width > 0 && crtc.height > 0).then_some((crtc.x as i32, crtc.y as i32, crtc.width as i32, crtc.height as i32))
    }

    fn workarea(&self) -> Option<(i32, i32, i32, i32)> {
        let p = self.conn.get_property(false, self.root, self.workarea_atom, AtomEnum::CARDINAL, 0, 4).ok()?.reply().ok()?;
        let v: Vec<u32> = p.value32()?.collect();
        (v.len() >= 4 && v[2] > 0 && v[3] > 0).then(|| (v[0] as i32, v[1] as i32, v[2] as i32, v[3] as i32))
    }

    /// The desktop's "reduce animation" setting (GNOME's, which Ubuntu and most desktops follow).
    pub fn reduce_motion(&mut self) -> bool {
        if let Some((on, at)) = self.reduce {
            if at.elapsed() < Duration::from_secs(60) {
                return on;
            }
        }
        let on = std::process::Command::new("gsettings")
            .args(["get", "org.gnome.desktop.interface", "enable-animations"])
            .output()
            .is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "false");
        self.reduce = Some((on, Instant::now()));
        on
    }

    /// Where the pointer is, and whether the left button is down. On XWayland the position is
    /// known only while the pointer is over an X11 window, this one included.
    pub fn pointer(&mut self) -> (f32, f32, bool) {
        match self.conn.query_pointer(self.root).ok().and_then(|c| c.reply().ok()) {
            Some(p) => (p.root_x as f32, p.root_y as f32, p.mask.contains(KeyButMask::BUTTON1)),
            None => (-1e6, -1e6, false),
        }
    }

    pub fn mouse(&self) -> Mouse {
        Mouse::OverBar
    }

    /// Takes the mouse over the window (it's only as big as the bar), or lets every click
    /// through.
    pub fn take_mouse(&mut self, rect: Option<(i32, i32, i32, i32)>, _hot: bool) {
        let take = rect.is_some();
        if take == self.taking {
            return;
        }
        self.taking = take;
        let all = [Rectangle { x: 0, y: 0, width: u16::MAX, height: u16::MAX }];
        let rects: &[Rectangle] = if take { &all } else { &[] };
        let _ = self.conn.shape_rectangles(shape::SO::SET, shape::SK::INPUT, ClipOrdering::UNSORTED, self.win, 0, 0, rects);
        let _ = self.conn.flush();
    }

    /// Another window came to the front since the last look.
    pub fn front_changed(&mut self) -> bool {
        while let Ok(Some(ev)) = self.conn.poll_for_event() {
            if let Event::PropertyNotify(p) = ev {
                if p.atom == self.active_atom {
                    self.front = true;
                }
            }
        }
        std::mem::take(&mut self.front)
    }

    /// X11 can't leave a window out of a screen read.
    pub fn reads_behind_itself(&self) -> bool {
        false
    }

    /// Reads the screen at (`x`, `y`), `w` x `h`, as BGRA into `out`, while the bar isn't shown.
    /// Returns the bytes per row.
    pub fn read_behind(&mut self, x: i32, y: i32, w: usize, h: usize, out: &mut Vec<u8>) -> Option<usize> {
        if self.mapped {
            return None;
        }
        let img = self
            .conn
            .get_image(ImageFormat::Z_PIXMAP, self.root, x as i16, y as i16, w as u16, h as u16, !0)
            .ok()?
            .reply()
            .ok()?;
        // 24- and 32-bit screens both use 4 bytes a pixel, blue first.
        if img.data.len() < w * h * 4 {
            return None;
        }
        out.clear();
        out.extend_from_slice(&img.data);
        super::set_behind(x, y, w, h, out);
        Some(w * 4)
    }

    pub fn raise(&mut self) {
        if self.mapped {
            let _ = self.conn.configure_window(self.win, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE));
            let _ = self.conn.flush();
        }
    }

    /// Shows `frame` (premultiplied BGRA, `w` x `h`) with its top left at (`x`, `y`).
    pub fn show(&mut self, frame: &[u8], w: usize, h: usize, x: i32, y: i32) {
        let _ = self.show_(frame, w, h, x, y);
    }

    fn show_(&mut self, frame: &[u8], w: usize, h: usize, x: i32, y: i32) -> Res<()> {
        let g = (x, y, w as u16, h as u16);
        if g != self.geometry || !self.mapped {
            let mut aux = ConfigureWindowAux::new().x(x).y(y).width(w as u32).height(h as u32);
            if !self.mapped {
                aux = aux.stack_mode(StackMode::ABOVE);
            }
            self.conn.configure_window(self.win, &aux)?;
            self.geometry = g;
        }
        if !self.mapped {
            self.conn.map_window(self.win)?;
            self.mapped = true;
        }
        super::set_shown(Some((x, y, w as i32, h as i32)));
        // In strips small enough for one request each.
        let row = w * 4;
        let rows = ((self.max_request.saturating_sub(64)) / row.max(1)).max(1);
        let mut top = 0;
        while top < h {
            let n = rows.min(h - top);
            self.conn.put_image(
                ImageFormat::Z_PIXMAP,
                self.win,
                self.gc,
                w as u16,
                n as u16,
                0,
                top as i16,
                0,
                self.depth,
                &frame[top * row..(top + n) * row],
            )?;
            top += n;
        }
        self.conn.flush()?;
        Ok(())
    }

    pub fn hide(&mut self) {
        super::set_shown(None);
        if self.mapped {
            let _ = self.conn.unmap_window(self.win);
            let _ = self.conn.flush();
            self.mapped = false;
        }
    }

    /// For `--bar-check`: the window is shown where asked, above the others, lets clicks
    /// through until told otherwise, and the screen shows the bar.
    pub fn verify(&mut self, frame: &[u8], w: usize, h: usize, x: i32, y: i32, notes: &mut Vec<String>) -> Result<(), String> {
        let e = |e: &dyn std::fmt::Display| e.to_string();
        let attrs = self.conn.get_window_attributes(self.win).map_err(|x| e(&x))?.reply().map_err(|x| e(&x))?;
        if attrs.map_state != MapState::VIEWABLE || !attrs.override_redirect {
            return Err(format!("not shown as an override-redirect window: {:?}, {}", attrs.map_state, attrs.override_redirect));
        }
        let g = self.conn.get_geometry(self.win).map_err(|x| e(&x))?.reply().map_err(|x| e(&x))?;
        if (g.x as i32, g.y as i32, g.width as usize, g.height as usize) != (x, y, w, h) {
            return Err(format!("at {},{} {}x{}, not where asked", g.x, g.y, g.width, g.height));
        }
        notes.push(format!("shown at {x},{y} {w}x{h}, override-redirect, depth {}", self.depth));
        let tree = self.conn.query_tree(self.root).map_err(|x| e(&x))?.reply().map_err(|x| e(&x))?;
        if tree.children.last() != Some(&self.win) {
            return Err("another window is above the bar".into());
        }
        notes.push("above every other window".into());
        let input = |s: &Self| -> Result<usize, String> {
            Ok(s.conn.shape_get_rectangles(s.win, shape::SK::INPUT).map_err(|x| e(&x))?.reply().map_err(|x| e(&x))?.rectangles.len())
        };
        if input(self)? != 0 {
            return Err("it takes clicks while it should let them through".into());
        }
        self.take_mouse(Some((x, y, w as i32, h as i32)), true);
        if input(self)? == 0 {
            return Err("it doesn't take clicks over the bar".into());
        }
        self.take_mouse(None, false);
        notes.push("lets clicks through, and takes them over the bar when asked".into());
        let shot = self
            .conn
            .get_image(ImageFormat::Z_PIXMAP, self.root, x as i16, y as i16, w as u16, h as u16, !0)
            .map_err(|x| e(&x))?
            .reply()
            .map_err(|x| e(&x))?;
        let d = super::distance(frame, w, h, &shot.data, w * 4).ok_or("nothing to compare")?;
        notes.push(format!("the screen shows the bar (average difference {d:.1} of 255; X11 can't leave it out of screen pictures)"));
        if d > 12.0 {
            return Err(format!("the screen doesn't show the bar (average difference {d:.1})"));
        }
        Ok(())
    }

    pub fn close(self) {
        super::set_shown(None);
        let _ = self.conn.destroy_window(self.win);
        let _ = self.conn.flush();
    }
}

/// For `--bar-check`: waits while the bar's own thread works.
pub fn pump(secs: f64) {
    std::thread::sleep(Duration::from_secs_f64(secs));
}

/// For `--bar-check`: where a shown bar window is, if one is (found by its name).
pub fn shown_now() -> Option<String> {
    let (conn, n) = RustConnection::connect(None).ok()?;
    let root = conn.setup().roots.get(n)?.root;
    let tree = conn.query_tree(root).ok()?.reply().ok()?;
    tree.children.iter().rev().find_map(|&w| {
        let a = conn.get_window_attributes(w).ok()?.reply().ok()?;
        let name = conn.get_property(false, w, AtomEnum::WM_NAME, AtomEnum::STRING, 0, 64).ok()?.reply().ok()?;
        (a.map_state == MapState::VIEWABLE && a.override_redirect && name.value == b"Panoram").then(|| {
            let g = conn.get_geometry(w).ok().and_then(|c| c.reply().ok());
            g.map_or_else(String::new, |g| format!("{},{} {}x{}", g.x, g.y, g.width, g.height))
        })
    })
}

/// Xft.dpi from the root window's resources, as a scale (96 is 1).
fn xft_scale(conn: &RustConnection, root: u32) -> Option<f32> {
    let p = conn
        .get_property(false, root, AtomEnum::RESOURCE_MANAGER, AtomEnum::STRING, 0, 1 << 20)
        .ok()?
        .reply()
        .ok()?;
    let text = String::from_utf8_lossy(&p.value).into_owned();
    let dpi: f32 = text.lines().find_map(|l| l.strip_prefix("Xft.dpi:"))?.trim().parse().ok()?;
    Some((dpi / 96.0).max(1.0))
}
