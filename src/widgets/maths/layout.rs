//! A formula set as maths is printed, drawn in Inter SemiBold (the bubble's one font): fractions
//! stacked on the maths axis (the middle of a minus sign), scripts raised and lowered at a
//! smaller size, roots under a drawn radical, big operators with their limits under and over,
//! brackets grown to what they hold, matrices in columns. Each piece is a box measured from its
//! baseline; the whole formula is drawn once into one picture.
//!
//! The proportions below are in ems of the size being set, after the ones TeX uses.

use super::tree::N;
use ab_glyph::{point, Font, FontRef, PxScale, ScaleFont};

/// Script and second-level script size, as a share of the size around them.
const SCRIPT: f32 = 0.7;
const SCRIPT2: f32 = 0.5;
/// ∑ and ∏, and ∫, at display size, as a share of the text size.
const BIG_OP: f32 = 1.8;
const INTEGRAL: f32 = 2.2;
/// The thickness of a fraction's line and a root's.
const RULE: f32 = 0.065;
/// Room around a sign, and between a fraction's line and what's above and below it.
const SIGN_ROOM: f32 = 0.22;
const FRAC_GAP: f32 = 0.16;
const FRAC_SIDE: f32 = 0.12;
/// Between limits and their operator, and between scripts.
const LIMIT_GAP: f32 = 0.14;
const SCRIPT_GAP: f32 = 0.15;
/// Between matrix columns and rows.
const COLUMN_GAP: f32 = 0.9;
const ROW_GAP: f32 = 0.35;
/// Room between a root's line and what's under it.
const ROOT_GAP: f32 = 0.12;

/// The drawn formula: a coverage picture, `w` by `h` pixels.
pub struct Ink {
    pub w: usize,
    pub h: usize,
    pub alpha: Vec<u8>,
}

#[derive(Clone, Debug)]
enum Item {
    /// A glyph, its baseline's left end at (x, y), scaled `sx` across and `sy` up.
    Glyph { x: f32, y: f32, c: char, sx: f32, sy: f32 },
    Rect { x: f32, y: f32, w: f32, h: f32 },
    Line { a: (f32, f32), b: (f32, f32), width: f32 },
}

/// A piece's box: its width, how far it reaches above and below its baseline, and what it draws
/// (y down, baseline at 0).
#[derive(Clone, Debug, Default)]
struct Bx {
    w: f32,
    up: f32,
    down: f32,
    items: Vec<Item>,
}

impl Bx {
    fn space(w: f32) -> Bx {
        Bx { w, ..Bx::default() }
    }

    /// Puts `b` with its baseline's left end at (dx, dy).
    fn put(&mut self, b: Bx, dx: f32, dy: f32) {
        self.up = self.up.max(b.up - dy);
        self.down = self.down.max(b.down + dy);
        self.w = self.w.max(dx + b.w);
        for it in b.items {
            self.items.push(match it {
                Item::Glyph { x, y, c, sx, sy } => Item::Glyph { x: x + dx, y: y + dy, c, sx, sy },
                Item::Rect { x, y, w, h } => Item::Rect { x: x + dx, y: y + dy, w, h },
                Item::Line { a, b, width } => Item::Line { a: (a.0 + dx, a.1 + dy), b: (b.0 + dx, b.1 + dy), width },
            });
        }
    }
}

/// How large: display (the formula itself), text (inside a fraction), script, second script.
#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Level {
    Display,
    Text,
    Script,
    Script2,
}

impl Level {
    fn share(self) -> f32 {
        match self {
            Level::Display | Level::Text => 1.0,
            Level::Script => SCRIPT,
            Level::Script2 => SCRIPT2,
        }
    }
    fn script(self) -> Level {
        match self {
            Level::Display | Level::Text => Level::Script,
            _ => Level::Script2,
        }
    }
    fn fraction(self) -> Level {
        match self {
            Level::Display => Level::Text,
            Level::Text => Level::Script,
            _ => Level::Script2,
        }
    }
}

struct Set {
    font: &'static FontRef<'static>,
    /// The maths signs Inter lacks (fonts.rs), when unpacked.
    maths: Option<&'static FontRef<'static>>,
    /// The text size in pixels.
    px: f32,
}

/// Noto Sans Math's signs are lighter and sit smaller than Inter SemiBold's: they're drawn this much
/// larger, and thickened across by this share of their size, to match the letters beside them.
const MATHS_SIZE: f32 = 1.15;
const MATHS_BOLD: f32 = 0.035;

/// The font that draws `c`: Inter, else the maths signs Panoram carries.
fn face(font: &'static FontRef<'static>, maths: Option<&'static FontRef<'static>>, c: char) -> &'static FontRef<'static> {
    match maths {
        Some(m) if font.glyph_id(c).0 == 0 && m.glyph_id(c).0 != 0 => m,
        _ => font,
    }
}

impl Set {
    fn size(&self, l: Level) -> f32 {
        self.px * l.share()
    }

    /// A glyph's advance and ink above and below the baseline, at a scale.
    fn measure(&self, c: char, sx: f32, sy: f32) -> (f32, f32, f32) {
        let f = face(self.font, self.maths, c);
        let (sx, sy, bold) = if std::ptr::eq(f, self.font) { (sx, sy, 0.0) } else { (sx * MATHS_SIZE, sy * MATHS_SIZE, sx * MATHS_BOLD) };
        let id = f.glyph_id(c);
        let adv = f.as_scaled(PxScale { x: sx, y: sy }).h_advance(id) + bold;
        let g = id.with_scale_and_position(PxScale { x: sx, y: sy }, point(0.0, 0.0));
        match f.outline_glyph(g) {
            Some(o) => {
                let b = o.px_bounds();
                (adv, -b.min.y, b.max.y)
            }
            None => (adv, 0.0, 0.0),
        }
    }

    /// The maths axis above the baseline: the middle of a minus sign.
    fn axis(&self, size: f32) -> f32 {
        let (_, up, down) = self.measure('−', size, size);
        (up - down) / 2.0
    }

    fn text(&self, s: &str, l: Level) -> Bx {
        let size = self.size(l);
        let sf = self.font.as_scaled(PxScale::from(size));
        // At least a capital's height, so rows and fractions line up whatever letters they hold.
        let (_, cap, _) = self.measure('H', size, size);
        let mut b = Bx { up: if s.is_empty() { 0.0 } else { cap }, ..Bx::default() };
        let mut x = 0.0;
        let mut prev = None;
        for c in s.chars() {
            let id = self.font.glyph_id(c);
            if let (Some(p), true) = (prev, id.0 != 0) {
                x += sf.kern(p, id);
            }
            let (adv, up, down) = self.measure(c, size, size);
            b.items.push(Item::Glyph { x, y: 0.0, c, sx: size, sy: size });
            b.up = b.up.max(up);
            b.down = b.down.max(down);
            x += adv;
            prev = Some(id);
        }
        b.w = x;
        b
    }

    /// A glyph scaled `sx` by `sy`, its ink centred on the axis.
    fn centred(&self, c: char, sx: f32, sy: f32, axis: f32) -> Bx {
        let (adv, up, down) = self.measure(c, sx, sy);
        let dy = (up - down) / 2.0 - axis;
        Bx { w: adv, up: up - dy, down: down + dy, items: vec![Item::Glyph { x: 0.0, y: dy, c, sx, sy }] }
    }

    fn lay(&self, n: &N, l: Level) -> Bx {
        let size = self.size(l);
        match n {
            N::Row(v) => self.row(v, l),
            N::Text(s) => self.text(s, l),
            N::Sign(c) => {
                let mut g = self.text(&c.to_string(), l);
                let room = SIGN_ROOM * size;
                let w = g.w + 2.0 * room;
                let mut b = Bx::space(w);
                b.put(std::mem::take(&mut g), room, 0.0);
                b
            }
            N::Space(em) => Bx::space(em * size),
            N::Frac(top, bottom) => self.frac(top, bottom, l),
            N::Scripts(base, sub, sup) => self.scripts(base, sub.as_deref(), sup.as_deref(), l),
            N::Root(index, body) => self.root(index.as_deref(), body, l),
            N::Big(s) => self.big(s, l),
            N::Fence(open, body, close) => {
                let b = self.lay(body, l);
                self.fence(*open, b, *close, l)
            }
            N::Matrix(rows, open, close) => {
                let b = self.matrix(rows, l);
                self.fence(*open, b, *close, l)
            }
            N::Over(body) => {
                let b = self.lay(body, l);
                let t = RULE * size;
                let gap = ROOT_GAP * size;
                let mut out = Bx::default();
                let top = b.up + gap;
                let w = b.w;
                out.put(b, 0.0, 0.0);
                out.items.push(Item::Rect { x: 0.0, y: -top - t, w, h: t });
                out.up = out.up.max(top + t);
                out
            }
        }
    }

    fn row(&self, v: &[N], l: Level) -> Bx {
        let mut b = Bx::default();
        let mut x = 0.0;
        for (i, n) in v.iter().enumerate() {
            // A sign that starts something (−x, after "=", after "(") is set close.
            let unary = matches!(n, N::Sign('−' | '+' | '±')) && (i == 0 || matches!(&v[i - 1], N::Sign(_)) || matches!(&v[i - 1], N::Text(t) if t.ends_with(['(', '[', ','])));
            let piece = if unary { self.text(&match n { N::Sign(c) => c.to_string(), _ => String::new() }, l) } else { self.lay(n, l) };
            let w = piece.w;
            b.put(piece, x, 0.0);
            x += w;
        }
        b.w = x;
        b
    }

    fn frac(&self, top: &N, bottom: &N, l: Level) -> Bx {
        let size = self.size(l);
        let inner = l.fraction();
        let (num, den) = (self.lay(top, inner), self.lay(bottom, inner));
        let (axis, t, gap, side) = (self.axis(size), (RULE * size).max(1.0), FRAC_GAP * size, FRAC_SIDE * size);
        let w = num.w.max(den.w) + 2.0 * side;
        let ny = -(axis + t / 2.0 + gap + num.down);
        let dy = -axis + t / 2.0 + gap + den.up;
        let mut b = Bx::space(w);
        let (nx, dx) = ((w - num.w) / 2.0, (w - den.w) / 2.0);
        b.put(num, nx, ny);
        b.put(den, dx, dy);
        b.items.push(Item::Rect { x: side / 2.0, y: -axis - t / 2.0, w: w - side, h: t });
        b
    }

    fn is_limit_op(n: &N) -> bool {
        matches!(n, N::Big(s) if !s.starts_with(['∫', '∬', '∭', '∮']))
    }

    fn scripts(&self, base: &N, sub: Option<&N>, sup: Option<&N>, l: Level) -> Bx {
        let size = self.size(l);
        let sl = l.script();
        let b = self.lay(base, l);
        let sub = sub.map(|s| self.lay(s, sl));
        let sup = sup.map(|s| self.lay(s, sl));
        let gap = LIMIT_GAP * size;
        // ∑, ∏ and lim at display size: limits under and over, centred.
        if Self::is_limit_op(base) && l == Level::Display {
            let w = b.w.max(sub.as_ref().map_or(0.0, |s| s.w)).max(sup.as_ref().map_or(0.0, |s| s.w));
            // A thin space after it, so wide limits don't run into what follows.
            let mut out = Bx::space(w + 0.17 * size);
            let (bw, bu, bd) = (b.w, b.up, b.down);
            out.put(b, (w - bw) / 2.0, 0.0);
            if let Some(s) = sup {
                let (sw, sd) = (s.w, s.down);
                out.put(s, (w - sw) / 2.0, -(bu + gap + sd));
            }
            if let Some(s) = sub {
                let (sw, su) = (s.w, s.up);
                out.put(s, (w - sw) / 2.0, bd + gap + su);
            }
            return out;
        }
        // An integral's limits beside it, at its top and bottom, following its slant.
        if matches!(base, N::Big(s) if s.starts_with(['∫', '∬', '∭', '∮'])) {
            let (bw, bu, bd) = (b.w, b.up, b.down);
            let mut out = Bx::default();
            out.put(b, 0.0, 0.0);
            let mut w = bw;
            if let Some(s) = sup {
                let (sw, su) = (s.w, s.up);
                out.put(s, bw * 0.9, -bu + su);
                w = w.max(bw * 0.9 + sw);
            }
            if let Some(s) = sub {
                let (sw, sd) = (s.w, s.down);
                out.put(s, bw * 0.55, bd - sd);
                w = w.max(bw * 0.55 + sw);
            }
            out.w = w + SCRIPT_GAP * size;
            return out;
        }
        let (bw, bu, bd) = (b.w, b.up, b.down);
        let mut out = Bx::default();
        out.put(b, 0.0, 0.0);
        let x = bw + 0.04 * size;
        let mut u = (bu - 0.25 * size).max(0.42 * size);
        let v = (bd + 0.1 * size).max(0.22 * size);
        if let (Some(p), Some(s)) = (&sup, &sub) {
            // Keep room between the two.
            let between = (u - p.down) - (s.up - v);
            if between < SCRIPT_GAP * size {
                u += SCRIPT_GAP * size - between;
            }
        }
        let mut w = bw;
        if let Some(p) = sup {
            let pw = p.w;
            out.put(p, x, -u);
            w = w.max(x + pw);
        }
        if let Some(s) = sub {
            let sw = s.w;
            out.put(s, x, v);
            w = w.max(x + sw);
        }
        out.w = w + 0.04 * size;
        out
    }

    fn root(&self, index: Option<&N>, body: &N, l: Level) -> Bx {
        let size = self.size(l);
        let b = self.lay(body, l);
        let (t, gap) = ((RULE * size).max(1.0), ROOT_GAP * size);
        let top = -(b.up + gap + t / 2.0);
        let bottom = b.down + 0.04 * size;
        let h = bottom - top;
        let sw = 0.4 * size + 0.1 * h;
        // The radical: a short tick up, down to the bottom, a long stroke up to the line.
        let a = (0.0, bottom - 0.42 * h);
        let p = (0.22 * sw, bottom - 0.5 * h);
        let c = (0.55 * sw, bottom);
        let d = (sw, top);
        let bx = sw + 0.1 * size;
        let e = (bx + b.w + 0.08 * size, top);
        let mut out = Bx::default();
        let bw = b.w;
        out.put(b, bx, 0.0);
        out.items.push(Item::Line { a, b: p, width: t });
        out.items.push(Item::Line { a: p, b: c, width: t * 1.7 });
        out.items.push(Item::Line { a: c, b: d, width: t });
        out.items.push(Item::Line { a: d, b: e, width: t });
        out.up = out.up.max(-top + t);
        out.down = out.down.max(bottom);
        out.w = bx + bw + 0.12 * size;
        if let Some(i) = index {
            let ib = self.lay(i, Level::Script2);
            let (iw, idn) = (ib.w, ib.down);
            let mut whole = Bx::default();
            let shift = (iw - 0.3 * sw).max(0.0);
            whole.put(ib, (0.3 * sw - iw).max(0.0), a.1 - 0.06 * size - idn);
            whole.put(out, shift, 0.0);
            return whole;
        }
        out
    }

    fn big(&self, s: &str, l: Level) -> Bx {
        let size = self.size(l);
        let mut chars = s.chars();
        let (Some(c), None) = (chars.next(), chars.next()) else {
            // A named limit (lim, max): its name, upright.
            return self.text(s, l);
        };
        let integral = matches!(c, '∫' | '∬' | '∭' | '∮');
        let grow = match (l == Level::Display, integral) {
            (true, true) => INTEGRAL,
            (true, false) => BIG_OP,
            (false, true) => 1.3,
            (false, false) => 1.1,
        };
        let g = size * grow;
        let mut b = self.centred(c, g, g, self.axis(size));
        b.w += 0.08 * size;
        b
    }

    /// `b` between two brackets grown to it.
    fn fence(&self, open: char, b: Bx, close: char, l: Level) -> Bx {
        if open == ' ' && close == ' ' {
            return b;
        }
        let size = self.size(l);
        let axis = self.axis(size);
        let reach = (b.up - axis).max(b.down + axis) + 0.18 * size;
        let mut out = Bx::default();
        let mut x = 0.0;
        if open != ' ' {
            let d = self.delimiter(open, 2.0 * reach, size, axis);
            let w = d.w;
            out.put(d, x, 0.0);
            x += w;
        }
        let bw = b.w;
        out.put(b, x, 0.0);
        x += bw;
        if close != ' ' {
            let d = self.delimiter(close, 2.0 * reach, size, axis);
            let w = d.w;
            out.put(d, x, 0.0);
            x += w;
        }
        out.w = x;
        out
    }

    /// A bracket at least `height` tall, centred on the axis: the font's glyph, stretched
    /// upward more than across, or drawn where the font has none (⟨ ⟩ ⌊ ⌋ ⌈ ⌉).
    fn delimiter(&self, c: char, height: f32, size: f32, axis: f32) -> Bx {
        let (_, up, down) = self.measure(c, size, size);
        let natural = up + down;
        if face(self.font, self.maths, c).glyph_id(c).0 != 0 && natural > 0.0 {
            let k = (height / natural).max(1.0);
            return self.centred(c, size * k.powf(0.25), size * k, axis);
        }
        let h = height.max(size);
        let (t, w) = ((RULE * size * 1.3).max(1.0), 0.4 * size);
        let (top, bottom, mid) = (-axis - h / 2.0, -axis + h / 2.0, -axis);
        let lines: Vec<((f32, f32), (f32, f32))> = match c {
            '⟨' => vec![((w * 0.8, top), (w * 0.2, mid)), ((w * 0.2, mid), (w * 0.8, bottom))],
            '⟩' => vec![((w * 0.2, top), (w * 0.8, mid)), ((w * 0.8, mid), (w * 0.2, bottom))],
            '⌊' => vec![((w * 0.35, top), (w * 0.35, bottom)), ((w * 0.35, bottom), (w * 0.85, bottom))],
            '⌋' => vec![((w * 0.65, top), (w * 0.65, bottom)), ((w * 0.15, bottom), (w * 0.65, bottom))],
            '⌈' => vec![((w * 0.35, top), (w * 0.35, bottom)), ((w * 0.35, top), (w * 0.85, top))],
            '⌉' => vec![((w * 0.65, top), (w * 0.65, bottom)), ((w * 0.15, top), (w * 0.65, top))],
            _ => vec![((w * 0.5, top), (w * 0.5, bottom))],
        };
        Bx { w, up: -top + t, down: bottom + t, items: lines.into_iter().map(|(a, b)| Item::Line { a, b, width: t }).collect() }
    }

    fn matrix(&self, rows: &[Vec<N>], l: Level) -> Bx {
        let size = self.size(l);
        let inner = if l == Level::Display { Level::Text } else { l };
        let cells: Vec<Vec<Bx>> = rows.iter().map(|r| r.iter().map(|c| self.lay(c, inner)).collect()).collect();
        let cols = cells.iter().map(Vec::len).max().unwrap_or(0);
        let widths: Vec<f32> = (0..cols).map(|j| cells.iter().filter_map(|r| r.get(j)).map(|c| c.w).fold(0.0, f32::max)).collect();
        let heights: Vec<(f32, f32)> = cells.iter().map(|r| (r.iter().map(|c| c.up).fold(0.0, f32::max), r.iter().map(|c| c.down).fold(0.0, f32::max))).collect();
        let (cg, rg) = (COLUMN_GAP * size, ROW_GAP * size);
        let total_h: f32 = heights.iter().map(|(u, d)| u + d).sum::<f32>() + rg * (heights.len().saturating_sub(1)) as f32;
        let axis = self.axis(size);
        let mut y = -axis - total_h / 2.0;
        let pad = 0.15 * size;
        let mut out = Bx::default();
        for (r, row) in cells.into_iter().enumerate() {
            let (u, d) = heights[r];
            let base = y + u;
            let mut x = pad;
            for (j, c) in row.into_iter().enumerate() {
                let cw = c.w;
                out.put(c, x + (widths[j] - cw) / 2.0, base);
                x += widths[j] + cg;
            }
            y = base + d + rg;
        }
        out.w = pad * 2.0 + widths.iter().sum::<f32>() + cg * cols.saturating_sub(1) as f32;
        out.up = out.up.max(axis + total_h / 2.0);
        out.down = out.down.max(total_h / 2.0 - axis);
        out
    }
}

/// The formula laid out at a text size of `px` pixels.
fn measure(n: &N, font: &'static FontRef<'static>, maths: Option<&'static FontRef<'static>>, px: f32) -> Bx {
    Set { font, maths, px }.lay(n, Level::Display)
}

/// The formula drawn at the text size `px`, shrunk to fit `max_w` when it's wider (scaled, never
/// cut). None without the font.
pub fn draw(n: &N, px: f32, max_w: f32) -> Option<Ink> {
    let font = crate::overlay::font()?;
    let maths = crate::fonts::fallback(crate::fonts::Script::Maths).map(|f| &f.glyphs);
    let mut b = measure(n, font, maths, px);
    if b.w > max_w && b.w > 0.0 {
        b = measure(n, font, maths, px * max_w / b.w);
    }
    Some(render(&b, font, maths))
}

fn render(b: &Bx, font: &'static FontRef<'static>, maths: Option<&'static FontRef<'static>>) -> Ink {
    let m = 2.0;
    let w = (b.w + 2.0 * m).ceil().max(1.0) as usize;
    let h = (b.up + b.down + 2.0 * m).ceil().max(1.0) as usize;
    let (ox, oy) = (m, m + b.up);
    let mut alpha = vec![0u8; w * h];
    let mut put = |x: i32, y: i32, cov: f32| {
        if x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h {
            let p = &mut alpha[y as usize * w + x as usize];
            *p = (*p).max((cov.clamp(0.0, 1.0) * 255.0).round() as u8);
        }
    };
    for it in &b.items {
        match *it {
            Item::Glyph { x, y, c, sx, sy } => {
                let f = face(font, maths, c);
                let (sx, sy, bold) = if std::ptr::eq(f, font) { (sx, sy, 0.0) } else { (sx * MATHS_SIZE, sy * MATHS_SIZE, sx * MATHS_BOLD) };
                // A thickened sign is drawn a few times, stepping across by under a pixel.
                let steps = (bold * 2.0).ceil() as i32;
                for s in 0..=steps {
                    let dx = if steps == 0 { 0.0 } else { bold * s as f32 / steps as f32 };
                    let g = f.glyph_id(c).with_scale_and_position(PxScale { x: sx, y: sy }, point(ox + x + dx, oy + y));
                    if let Some(o) = f.outline_glyph(g) {
                        let bb = o.px_bounds();
                        o.draw(|gx, gy, cov| put(bb.min.x as i32 + gx as i32, bb.min.y as i32 + gy as i32, cov));
                    }
                }
            }
            Item::Rect { x, y, w: rw, h: rh } => {
                let (x0, y0, x1, y1) = (ox + x, oy + y, ox + x + rw, oy + y + rh);
                for py in y0.floor() as i32..y1.ceil() as i32 {
                    let cy = (y1.min(py as f32 + 1.0) - y0.max(py as f32)).clamp(0.0, 1.0);
                    for px in x0.floor() as i32..x1.ceil() as i32 {
                        let cx = (x1.min(px as f32 + 1.0) - x0.max(px as f32)).clamp(0.0, 1.0);
                        put(px, py, cx * cy);
                    }
                }
            }
            Item::Line { a, b: e, width } => {
                let (ax, ay, bx, by) = (ox + a.0, oy + a.1, ox + e.0, oy + e.1);
                let r = width / 2.0 + 1.0;
                let (dx, dy) = (bx - ax, by - ay);
                let len2 = (dx * dx + dy * dy).max(1e-6);
                for py in (ay.min(by) - r).floor() as i32..=(ay.max(by) + r).ceil() as i32 {
                    for px in (ax.min(bx) - r).floor() as i32..=(ax.max(bx) + r).ceil() as i32 {
                        let (cx, cy) = (px as f32 + 0.5, py as f32 + 0.5);
                        let t = (((cx - ax) * dx + (cy - ay) * dy) / len2).clamp(0.0, 1.0);
                        let d = (cx - (ax + t * dx)).hypot(cy - (ay + t * dy));
                        put(px, py, width / 2.0 + 0.5 - d);
                    }
                }
            }
        }
    }
    Ink { w, h, alpha }
}

#[cfg(test)]
mod tests {
    use super::super::tree::read;
    use super::*;

    fn size(latex: &str) -> (usize, usize) {
        let ink = draw(&read(latex), 20.0, 10_000.0).unwrap();
        assert!(ink.alpha.iter().any(|&a| a > 200), "{latex} draws something");
        (ink.w, ink.h)
    }

    #[test]
    fn signs_inter_lacks_are_drawn_from_the_maths_font() {
        let inter = crate::overlay::font().unwrap();
        for (latex, c) in [(r"\in", '∈'), (r"\forall", '∀'), (r"\exists", '∃'), (r"\subseteq", '⊆'), (r"\cup", '∪'), (r"\mathbb{R}", 'ℝ'), (r"\nabla", '∇')] {
            assert_eq!(inter.glyph_id(c).0, 0, "Inter has {c}: this case no longer tests the maths font");
            let (w, _) = size(latex);
            assert!(w > 6, "{latex} is drawn as a sign, not a sliver ({w} px)");
        }
    }

    #[test]
    fn shapes_take_the_room_they_should() {
        let (_, line) = size("x + 1");
        // A fraction stands about two lines tall; a sum with limits taller still.
        let (_, frac) = size(r"\frac{1}{2}");
        assert!(frac as f32 > 1.6 * line as f32, "{frac} vs {line}");
        let (_, sum) = size(r"\sum_{k=1}^{\infty} \frac{1}{k^2}");
        assert!(sum > frac);
        // A wide formula is shrunk to fit, not cut.
        let long = r"\int_0^1 x^2 + x^3 + x^4 + x^5 + x^6 + x^7 + x^8 + x^9 \, dx";
        let fitted = draw(&read(long), 20.0, 200.0).unwrap();
        assert!(fitted.w <= 205, "{}", fitted.w);
    }
}
