//! The bar's text: lines laid out once into an alpha mask, word by word, with codes drawn in
//! their box and links marked.

use super::*;

// --- Text ---------------------------------------------------------------------------------------

/// Lines of text drawn once to an alpha mask, with which word each pixel belongs to, so words can
/// fade in one after another at almost no cost.
pub(crate) struct TextBlock {
    pub(crate) w: usize,
    pub(crate) h: usize,
    pub(crate) alpha: Vec<u8>,
    /// Word index + 1 per pixel (0: none).
    pub(super) word: Vec<u16>,
    pub(super) words: usize,
    /// Per word: which link it's part of, + 1 (0: not a link).
    pub(super) link: Vec<u8>,
}

/// Marks around a code in shown text ("WDJB-MJHT"): the bubble draws it in a box, each letter in
/// a cell of the same width, like a code on a screen. Only for text that's shown, never said.
const CODE_START: char = '\u{E000}';
const CODE_END: char = '\u{E001}';
/// How much bigger a code on its own line is drawn than the words.
const CODE_SCALE: f32 = 1.7;

/// `code` marked to be shown as a code (see [`CODE_START`]).
pub fn code(code: &str) -> String {
    format!("{CODE_START}{code}{CODE_END}")
}

/// Text without code marks, for anywhere that isn't the bubble (the log, the main window).
pub fn plain(text: &str) -> String {
    text.replace([CODE_START, CODE_END], "")
}

/// Text with its codes taken out: what Pano says of a bubble that shows a code (a code is shown,
/// like a connection's icon, and never part of what's spoken).
pub fn without_codes(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(s) = rest.find(CODE_START) {
        out.push_str(&rest[..s]);
        rest = match rest[s..].find(CODE_END) {
            Some(e) => &rest[s + e + CODE_END.len_utf8()..],
            None => "",
        };
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A word that's a marked code: (the code, what follows it, such as a full stop).
fn split_code(word: &str) -> Option<(&str, &str)> {
    let inner = word.strip_prefix(CODE_START)?;
    let end = inner.find(CODE_END)?;
    Some((&inner[..end], &inner[end + CODE_END.len_utf8()..]))
}

pub(crate) fn font() -> Option<&'static ab_glyph::FontRef<'static>> {
    static FONT: std::sync::OnceLock<Option<ab_glyph::FontRef<'static>>> = std::sync::OnceLock::new();
    FONT.get_or_init(|| ab_glyph::FontRef::try_from_slice(crate::fonts::inter_semibold()).ok()).as_ref()
}

/// A backup font (fonts.rs) or None for Inter.
type Face = Option<&'static crate::fonts::Fallback>;

/// The font that draws `c`: Inter when it has it, else the backup font for its script. A joiner
/// stays in the font of the letters around it (Hindi uses them inside words).
fn face_for(c: char, japanese: bool, current: Option<Face>) -> Face {
    use crate::fonts::{fallback, script_of, Script::*};
    use ab_glyph::Font;
    if matches!(c, '\u{200C}' | '\u{200D}') {
        if let Some(Some(f)) = current {
            return Some(f);
        }
    }
    if font().is_none_or(|f| f.glyph_id(c).0 != 0) {
        return None;
    }
    let order = match script_of(c, japanese)? {
        Devanagari => [Devanagari, Chinese, Japanese],
        Japanese => [Japanese, Chinese, Devanagari],
        Chinese => [Chinese, Japanese, Devanagari],
    };
    order.into_iter().filter_map(fallback).find(|f| f.has(c))
}

/// `word` cut into pieces each drawn in one font.
fn runs(word: &str, japanese: bool) -> Vec<(Face, &str)> {
    let mut out: Vec<(Face, &str)> = Vec::new();
    let (mut start, mut current): (usize, Option<Face>) = (0, None);
    for (i, c) in word.char_indices() {
        let f = face_for(c, japanese, current);
        match current {
            Some(cur) if cur.map(|x| x as *const _) == f.map(|x| x as *const _) => {}
            Some(cur) => {
                out.push((cur, &word[start..i]));
                start = i;
            }
            None => {}
        }
        current = Some(f);
    }
    if let Some(cur) = current {
        out.push((cur, &word[start..]));
    }
    out
}

/// `text` shaped in a backup font at `px`: each glyph's id and place from the piece's start (y
/// down), and the piece's width. The same scale ab_glyph draws with, so the two agree.
fn shaped(f: &crate::fonts::Fallback, text: &str, px: f32) -> (Vec<(u16, f32, f32)>, f32) {
    use ab_glyph::{Font, PxScale, ScaleFont};
    let k = f.glyphs.as_scaled(PxScale::from(px)).h_scale_factor();
    let mut b = harfrust::Buffer::new();
    b.push_str(text);
    b.guess_segment_properties();
    if harfrust::shape(&harfrust::ShaperFont::new(&f.shaper), &mut b, harfrust::ShapeOptions::new()).is_err() {
        return (Vec::new(), 0.0);
    }
    let mut x = 0.0;
    let mut out = Vec::with_capacity(b.glyph_infos().len());
    for (info, p) in b.glyph_infos().iter().zip(b.glyph_positions()) {
        out.push((info.glyph_id as u16, x + p.x_offset as f32 * k, -(p.y_offset as f32) * k));
        x += p.x_advance as f32 * k;
    }
    (out, x)
}

/// Lays out `lines` (text, dimmed, most lines it may wrap to) left-aligned in Inter SemiBold at
/// `px`, `line_h` apart, wrapping at `max_w`. A line cut short ends in an ellipsis.
/// Lays out lines of text, left-aligned and wrapped at `max_w`, cut with "…" past each line's
/// `max_lines`. A line starting "• " is a bullet point: its wrapped rows line up after the bullet.
/// Words matching a link's words (ignoring trailing punctuation) are marked as that link.
pub(crate) fn layout(lines: &[(&str, bool, usize)], px: f32, line_h: f32, max_w: f32, links: Links) -> TextBlock {
    use ab_glyph::{point, Font, PxScale, ScaleFont};
    let empty = TextBlock { w: 0, h: 0, alpha: Vec::new(), word: Vec::new(), words: 0, link: Vec::new() };
    let Some(font) = font() else { return empty };
    let sf = font.as_scaled(PxScale::from(px));
    let japanese = lines.iter().any(|(t, _, _)| crate::fonts::has_kana(t));
    let width = |s: &str| -> f32 {
        let mut x = 0.0;
        for (face, piece) in runs(s, japanese) {
            if let Some(f) = face {
                x += shaped(f, piece, px).1;
                continue;
            }
            let mut prev = None;
            for c in piece.chars() {
                let id = font.glyph_id(c);
                if let Some(p) = prev {
                    x += sf.kern(p, id);
                }
                x += sf.h_advance(id);
                prev = Some(id);
            }
        }
        x
    };
    let space = width(" ");
    // A code's box: each letter in a cell as wide as its widest, with room inside the box.
    // The letters spaced out evenly (as the website shows a code: Inter has no fixed-width
    // letters, so the same gap between each reads evener than same-width cells), room inside the
    // box, and a little space outside it so it doesn't crowd the words beside it.
    let tracking = px * 0.22;
    let code_w = |code: &str| -> f32 {
        let n = code.chars().count() as f32;
        code.chars().map(|c| sf.h_advance(font.glyph_id(c))).sum::<f32>() + tracking * (n - 1.0).max(0.0)
    };
    let pad = (px * 0.45).round();
    let margin = (px * 0.2).round();
    let box_w = |code: &str| -> f32 { margin * 2.0 + pad * 2.0 + code_w(code) };
    // An icon in the words (bar_style::glyph_word): as wide as it's tall, GLYPH at this size.
    let glyph_px = (px * crate::bar_style::GLYPH / TEXT_PX).round();
    let width = |s: &str| -> f32 {
        if s.starts_with(crate::bar_style::GLYPH_START) {
            // With the space after it, a half-gap before the words (at this size).
            return glyph_px + (crate::bar_style::HALF * px / TEXT_PX - space).max(0.0);
        }
        match split_code(s) {
            Some((code, rest)) => box_w(code) + width(rest),
            None => width(s),
        }
    };
    // Rows of (word, x, word index, dimmed), and each row's size: a code on a line of its own is
    // drawn bigger (CODE_SCALE), in a taller row.
    let mut rows: Vec<Vec<(String, f32, usize, bool)>> = Vec::new();
    let mut scales: Vec<f32> = Vec::new();
    let mut index = 0;
    let mut link_of: Vec<u8> = Vec::new();
    let bare = |w: &str| w.trim_end_matches(['.', ',', ';', ':', '!', '?']).to_string();
    for &(text, dim, max_lines) in lines {
        let words: Vec<&str> = text.split_whitespace().collect();
        if words.is_empty() {
            continue;
        }
        if let [only] = words[..] {
            if split_code(only).is_some_and(|(_, rest)| rest.is_empty()) {
                rows.push(vec![(only.to_string(), 0.0, index, dim)]);
                scales.push(CODE_SCALE);
                link_of.push(0);
                index += 1;
                continue;
            }
        }
        // Which of this line's words are links.
        let mut marks = vec![0u8; words.len()];
        for (li, (label, _)) in links.iter().enumerate() {
            let lw: Vec<&str> = label.split_whitespace().collect();
            if lw.is_empty() || lw.len() > words.len() {
                continue;
            }
            for st in 0..=words.len() - lw.len() {
                if lw.iter().enumerate().all(|(k, l)| bare(words[st + k]).eq_ignore_ascii_case(l)) {
                    for m in &mut marks[st..st + lw.len()] {
                        *m = (li + 1).min(255) as u8;
                    }
                }
            }
        }
        let indent = if text.starts_with("\u{2022} ") { width("\u{2022} ") } else { 0.0 };
        // Balanced: a line that wraps is split into rows of about the same length, so no word is
        // left hanging alone on the last row. Same number of rows as filling each one, at the
        // narrowest width that still gives that many.
        let widths: Vec<f32> = words.iter().map(|w| width(w)).collect();
        let rows_at = |limit: f32| -> usize {
            let (mut n, mut x) = (1, 0.0);
            for (i, &ww) in widths.iter().enumerate() {
                let at = if i == 0 || x == 0.0 { 0.0 } else { x + space };
                if i > 0 && x > 0.0 && at + ww > limit {
                    n += 1;
                    x = indent + ww;
                } else {
                    x = at + ww;
                }
            }
            n
        };
        let full = rows_at(max_w);
        let line_w = if full > 1 && full <= max_lines.max(1) {
            let widest = widths.iter().copied().fold(0.0, f32::max) + indent;
            let (mut lo, mut hi) = ((max_w / full as f32).max(widest), max_w);
            for _ in 0..16 {
                let mid = (lo + hi) / 2.0;
                if rows_at(mid) <= full {
                    hi = mid;
                } else {
                    lo = mid;
                }
            }
            hi
        } else {
            max_w
        };
        let first = rows.len();
        let mut row: Vec<(String, f32, usize, bool)> = Vec::new();
        let mut x = 0.0;
        let mut cut = false;
        for (wi, word) in words.iter().enumerate() {
            let ww = width(word);
            let at = if row.is_empty() { 0.0 } else { x + space };
            if !row.is_empty() && at + ww > line_w {
                if rows.len() - first + 1 >= max_lines.max(1) {
                    cut = true;
                    break;
                }
                rows.push(std::mem::take(&mut row));
                scales.push(1.0);
                row.push((word.to_string(), indent, index, dim));
                x = indent + ww;
            } else {
                row.push((word.to_string(), at, index, dim));
                x = at + ww;
            }
            link_of.push(marks[wi]);
            index += 1;
        }
        if cut {
            // Shorten the last row until "…" fits after it.
            while let Some(last) = row.last_mut() {
                let end = last.1 + width(&last.0) + width("…");
                if end <= max_w || last.0.chars().count() <= 1 {
                    break;
                }
                last.0.pop();
            }
            if let Some(last) = row.last_mut() {
                last.0 = format!("{}…", last.0.trim_end_matches([' ', ',', '.', ';', ':']));
            }
        }
        // A single word wider than the line is cut at the edge by the mask's width.
        rows.push(row);
        scales.push(1.0);
    }
    if rows.is_empty() {
        return empty;
    }
    let row_w = |r: &Vec<(String, f32, usize, bool)>, s: f32| r.last().map_or(0.0, |l| l.1 + width(&l.0) * s);
    let w = (rows.iter().zip(&scales).map(|(r, s)| row_w(r, *s)).fold(0.0, f32::max).min(max_w).ceil() as usize) + 2;
    let h = (line_h * scales.iter().sum::<f32>()).ceil() as usize;
    let mut alpha = vec![0u8; w * h];
    let mut word = vec![0u16; w * h];
    let mut top = 0.0;
    for (row, &scale) in rows.iter().zip(&scales) {
        // This row's size: everything in it scales together (a big code's letters, box and room).
        let (px, line_h) = (px * scale, line_h * scale);
        let (row_top, sf) = (top, font.as_scaled(PxScale::from(px)));
        top += line_h;
        let (tracking, pad, margin) = (tracking * scale, pad * scale, margin * scale);
        let box_w = |code: &str| box_w(code) * scale;
        // Each line's letters centred in its row.
        let lift = (sf.ascent() + sf.descent()) / 2.0;
        let baseline = row_top + line_h / 2.0 + lift;
        // A big code on its own line sits in the middle of the message.
        let centre = if scale != 1.0 { ((w as f32 - 2.0) - row_w(row, scale)).max(0.0) / 2.0 } else { 0.0 };
        for (text, x0, idx, dim) in row {
            let mut x = 1.0 + x0 + centre;
            let shade = if *dim { look().dim } else { 1.0 };
            let mut put = |px_: i32, py_: i32, cov: f32, shade: f32| {
                if px_ >= 0 && py_ >= 0 && (px_ as usize) < w && (py_ as usize) < h {
                    let i = py_ as usize * w + px_ as usize;
                    let a = (cov.clamp(0.0, 1.0) * shade * 255.0) as u8;
                    if a > alpha[i] {
                        alpha[i] = a;
                    }
                    if cov > 0.0 {
                        word[i] = (*idx + 1).min(u16::MAX as usize) as u16;
                    }
                }
            };
            let glyph_at = |c: char, gx0: f32, put: &mut dyn FnMut(i32, i32, f32, f32)| {
                let glyph = font.glyph_id(c).with_scale_and_position(PxScale::from(px), point(gx0, baseline));
                if let Some(o) = font.outline_glyph(glyph) {
                    let b = o.px_bounds();
                    o.draw(|gx, gy, cov| put(b.min.x as i32 + gx as i32, b.min.y as i32 + gy as i32, cov, shade));
                }
            };
            if let Some(name) = text.strip_prefix(crate::bar_style::GLYPH_START) {
                // An icon: drawn as tall as the text's size, centred on the row.
                if let Some(g) = crate::bar_style::glyph(name, glyph_px as usize) {
                    let (gx0, gy0) = (x.round() as i32, (row_top + (line_h - glyph_px) / 2.0).round() as i32);
                    for (k, &cov) in g.alpha.iter().enumerate() {
                        if cov > 0.0 {
                            put(gx0 + (k % g.size) as i32, gy0 + (k / g.size) as i32, cov, shade);
                        }
                    }
                }
                continue;
            }
            let rest = match split_code(text) {
                Some((code, rest)) => {
                    // The box: a rounded outline the height of the row, a little in from its edges.
                    let after = x + box_w(code);
                    let stroke = (px * 0.07).max(1.0);
                    // Lined up with the text's left edge when it starts a row, with room for the
                    // outline's own width (else its left side is cut off at the edge).
                    let (bx0, bx1) = (if *x0 > 0.0 { x + margin } else { x + stroke / 2.0 + 0.5 }, after - margin);
                    let inset = (line_h * 0.1).max(1.0);
                    let (by0, by1) = (row_top + inset, row_top + line_h - inset);
                    let radius = ((by1 - by0) * 0.3).min(px * 0.5);
                    for py_ in by0.floor() as i32..=by1.ceil() as i32 {
                        for px_ in bx0.floor() as i32..=bx1.ceil() as i32 {
                            let (cx, cy) = (px_ as f32 + 0.5, py_ as f32 + 0.5);
                            // Distance to the rounded rectangle's edge (negative inside).
                            let (hx, hy) = ((bx1 - bx0) / 2.0 - radius, (by1 - by0) / 2.0 - radius);
                            let (dx, dy) = ((cx - (bx0 + bx1) / 2.0).abs() - hx, (cy - (by0 + by1) / 2.0).abs() - hy);
                            let d = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt() + dx.max(dy).min(0.0) - radius;
                            let cov = (stroke / 2.0 + 0.5 - d.abs()).clamp(0.0, 1.0);
                            if cov > 0.0 {
                                put(px_, py_, cov, shade * look().dim);
                            }
                        }
                    }
                    let mut lx = bx0 + pad;
                    for c in code.chars() {
                        glyph_at(c, lx, &mut put);
                        lx += sf.h_advance(font.glyph_id(c)) + tracking;
                    }
                    x = after;
                    rest
                }
                None => text.as_str(),
            };
            for (face, piece) in runs(rest, japanese) {
                if let Some(f) = face {
                    // A backup font's piece, shaped: Hindi's letters joined and in their order.
                    let (glyphs, w) = shaped(f, piece, px);
                    for (id, gx, gy) in glyphs {
                        let g = ab_glyph::GlyphId(id).with_scale_and_position(PxScale::from(px), point(x + gx, baseline + gy));
                        if let Some(o) = f.glyphs.outline_glyph(g) {
                            let b = o.px_bounds();
                            o.draw(|ox, oy, cov| put(b.min.x as i32 + ox as i32, b.min.y as i32 + oy as i32, cov, shade));
                        }
                    }
                    x += w;
                    continue;
                }
                let mut prev = None;
                for c in piece.chars() {
                    let id = font.glyph_id(c);
                    if let Some(p) = prev {
                        x += sf.kern(p, id);
                    }
                    glyph_at(c, x, &mut put);
                    x += sf.h_advance(id);
                    prev = Some(id);
                }
            }
        }
    }
    TextBlock { w, h, alpha, word, words: index, link: link_of }
}

#[cfg(test)]
mod backup_fonts {
    use super::*;
    use crate::fonts::{fallback, Script};

    /// Hindi, Japanese and Chinese letters are drawn by a font that has them, not as boxes, on a
    /// computer that has the backup font (Docker's Linux may not: then there's nothing to check).
    #[test]
    fn other_scripts_draw_without_boxes() {
        for (script, text, japanese) in [
            (Script::Devanagari, "नमस्ते, आप कैसे हैं?", false),
            (Script::Japanese, "こんにちは、元気ですか？", true),
            (Script::Chinese, "你好，今天怎么样？", false),
        ] {
            if fallback(script).is_none() {
                continue;
            }
            for c in text.chars().filter(|c| !c.is_ascii()) {
                let face = face_for(c, japanese, None);
                assert!(face.is_some_and(|f| f.has(c)) || ab_glyph::Font::glyph_id(font().unwrap(), c).0 != 0, "{c:?} in {script:?} has no font");
            }
            let b = layout(&[(text, false, 3)], 18.0, 26.0, 900.0, &[]);
            assert!(b.alpha.iter().filter(|a| **a > 0).count() > 100, "{script:?} drew nothing");
        }
    }

    /// Hindi is shaped: in "कि" the vowel sign is drawn before the letter it follows in the text.
    #[test]
    fn hindi_is_shaped() {
        let Some(f) = fallback(Script::Devanagari) else { return };
        let (glyphs, w) = shaped(f, "कि", 18.0);
        let ka = ab_glyph::Font::glyph_id(&f.glyphs, 'क').0;
        assert!(w > 0.0 && glyphs.len() >= 2);
        assert_ne!(glyphs[0].0, ka, "the vowel sign comes first");
    }

    /// Latin text stays in Inter, as before.
    #[test]
    fn latin_stays_in_inter() {
        assert!(runs("Hello, café!", false).iter().all(|(f, _)| f.is_none()));
        if fallback(Script::Chinese).is_some() {
            assert_eq!(runs("Hi你好", false).len(), 2);
        }
    }
}
