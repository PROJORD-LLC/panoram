//! Cards in the bar (plan part O): a picture beside a few lines, under Pano's message, for an
//! answer from a connector ("what plans are there?" shows each plan with its orb). The bar's rules
//! hold: the lines are in the one size and weight, and nothing on a card is clicked.
//!
//! Whoever has cards to show offers them here just before putting up the message they go with;
//! the bar takes them with that message (bar_media.rs) and they leave with it.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A decoded picture, RGBA, straight (not premultiplied) alpha.
#[derive(Debug, PartialEq)]
pub struct Picture {
    pub w: usize,
    pub h: usize,
    pub rgba: Vec<u8>,
}

/// Pictures bigger than this are refused (a cover or a product photo is far smaller).
const MAX_BYTES: usize = 4 * 1024 * 1024;

impl Picture {
    /// From PNG or JPEG bytes.
    pub fn decode(bytes: &[u8]) -> Option<Arc<Picture>> {
        if bytes.len() > MAX_BYTES {
            return None;
        }
        let img = image::load_from_memory(bytes).ok()?.to_rgba8();
        let (w, h) = (img.width() as usize, img.height() as usize);
        (w > 0 && h > 0 && w * h <= 4096 * 4096).then(|| Arc::new(Picture { w, h, rgba: img.into_raw() }))
    }

    pub fn from_base64(b64: &str) -> Option<Arc<Picture>> {
        use base64::Engine;
        let b64 = b64.split_once("base64,").map(|(_, d)| d).unwrap_or(b64);
        Picture::decode(&base64::engine::general_purpose::STANDARD.decode(b64.trim()).ok()?)
    }

    /// From an https address (a service's cover or product picture). Small and quick or nothing.
    pub fn fetch(url: &str) -> Option<Arc<Picture>> {
        if url.starts_with("data:") {
            return Picture::from_base64(url);
        }
        if !url.starts_with("https://") {
            return None;
        }
        let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(6))).build().into();
        let mut res = agent.get(url).call().ok()?;
        let bytes = res.body_mut().with_config().limit(MAX_BYTES as u64).read_to_vec().ok()?;
        Picture::decode(&bytes)
    }

    /// Scaled to fit inside `size` x `size`, keeping its shape (never cropped), as premultiplied
    /// RGBA floats for drawing.
    pub fn fit(&self, size: usize) -> Fitted {
        let k = (size as f32 / self.w as f32).min(size as f32 / self.h as f32);
        let (w, h) = (((self.w as f32 * k).round() as usize).max(1), ((self.h as f32 * k).round() as usize).max(1));
        let mut px = vec![[0f32; 4]; w * h];
        // Box filter: each output pixel averages the source pixels it covers.
        for (y, row) in px.chunks_mut(w).enumerate() {
            let (sy0, sy1) = ((y as f32 / k) as usize, (((y + 1) as f32 / k).ceil() as usize).clamp(1, self.h));
            for (x, out) in row.iter_mut().enumerate() {
                let (sx0, sx1) = ((x as f32 / k) as usize, (((x + 1) as f32 / k).ceil() as usize).clamp(1, self.w));
                let (mut acc, mut n) = ([0f32; 4], 0f32);
                for sy in sy0.min(self.h - 1)..sy1.max(sy0.min(self.h - 1) + 1) {
                    for sx in sx0.min(self.w - 1)..sx1.max(sx0.min(self.w - 1) + 1) {
                        let o = (sy * self.w + sx) * 4;
                        let a = self.rgba[o + 3] as f32 / 255.0;
                        acc[0] += self.rgba[o] as f32 * a;
                        acc[1] += self.rgba[o + 1] as f32 * a;
                        acc[2] += self.rgba[o + 2] as f32 * a;
                        acc[3] += a;
                        n += 1.0;
                    }
                }
                *out = acc.map(|v| v / n.max(1.0));
            }
        }
        Fitted { w, h, px }
    }
}

/// A picture at its drawn size: premultiplied colour (0-255) and alpha (0-1).
#[derive(Debug, Clone)]
pub struct Fitted {
    pub w: usize,
    pub h: usize,
    pub px: Vec<[f32; 4]>,
}

/// What sits at a card's left.
#[derive(Debug, Clone)]
pub enum Pic {
    /// A Projord plan's orb, by plan id ("free", "plus", "pro", "max", "enterprise").
    Orb(String),
    /// What's left of the usage (the day's or the month's): Pano's orb with the usage ring.
    Usage(f32),
    /// A credit pack: a stack of 1 to 3 tokens.
    Tokens(u8),
    /// A picture the service sent (a product, an album cover).
    Image(Arc<Picture>),
}

/// Before a card's line: the bar draws Projord's clock glyph in front of it, as the Plans page
/// does before a plan's usage (pa-launch site/src/glyphs.js).
pub const CLOCK: char = '\u{E000}';

#[derive(Debug, Clone)]
pub struct Card {
    pub pic: Pic,
    /// The first is the card's name; each is one line of text in the bar's one style.
    pub lines: Vec<String>,
}

/// The most cards shown at once, and lines on each.
pub const MAX_CARDS: usize = 5;
pub const MAX_LINES: usize = 3;

static OFFERED: Mutex<Option<(Instant, Vec<Card>)>> = Mutex::new(None);

/// Cards to show with the next message Pano puts up.
pub fn offer(mut cards: Vec<Card>) {
    cards.truncate(MAX_CARDS);
    for c in &mut cards {
        c.lines.retain(|l| !l.trim().is_empty());
        c.lines.truncate(MAX_LINES);
    }
    cards.retain(|c| !c.lines.is_empty());
    if let Ok(mut o) = OFFERED.lock() {
        *o = (!cards.is_empty()).then(|| (Instant::now(), cards));
    }
}

/// The cards offered for the message being put up now, once. Cards offered long ago (a message
/// that never came) are dropped.
pub fn take() -> Option<Vec<Card>> {
    let (at, cards) = OFFERED.lock().ok()?.take()?;
    (at.elapsed() < Duration::from_secs(5)).then_some(cards)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offered_cards_go_with_one_message() {
        offer(vec![
            Card { pic: Pic::Orb("pro".into()), lines: vec!["Pro".into(), "$20 a month".into(), "".into(), "x".into(), "y".into()] },
            Card { pic: Pic::Tokens(1), lines: vec![" ".into()] },
        ]);
        let got = take().expect("offered");
        assert_eq!(got.len(), 1, "a card with nothing to say is dropped");
        assert_eq!(got[0].lines, vec!["Pro", "$20 a month", "x"]);
        assert!(take().is_none(), "taken once");
    }

    #[test]
    fn pictures_fit_without_cropping() {
        let p = Picture { w: 4, h: 2, rgba: vec![255; 4 * 2 * 4] };
        let f = p.fit(2);
        assert_eq!((f.w, f.h), (2, 1));
        assert!(f.px.iter().all(|c| (c[3] - 1.0).abs() < 1e-4 && (c[0] - 255.0).abs() < 0.01));
        // A real PNG round trip.
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(3, 3, image::Rgba([10, 20, 30, 255])).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let d = Picture::decode(&png).unwrap();
        assert_eq!((d.w, d.h, d.rgba[0]), (3, 3, 10));
    }
}
