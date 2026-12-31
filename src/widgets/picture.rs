//! A picture a widget shows: decoded once (PNG or JPEG, from a service, an app's cover or a clip),
//! then fitted to the size it's drawn at: whole ([`Picture::fit`]), or a cover's middle square
//! ([`Picture::fill`]).

use std::sync::Arc;
use std::time::Duration;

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

    /// Its middle square, scaled to `size` x `size`: a cover fills its square as music players
    /// show it, where a 16:9 video thumbnail fitted whole is a strip that its rounded corners
    /// make a pill (owner, Dec 31, 2026). Thumbnails that hold square art between bars lose
    /// the bars.
    pub fn fill(&self, size: usize) -> Fitted {
        let side = self.w.min(self.h);
        if self.w == self.h {
            return self.fit(size);
        }
        let (x0, y0) = ((self.w - side) / 2, (self.h - side) / 2);
        let mut rgba = Vec::with_capacity(side * side * 4);
        for y in y0..y0 + side {
            let o = (y * self.w + x0) * 4;
            rgba.extend_from_slice(&self.rgba[o..o + side * 4]);
        }
        Picture { w: side, h: side, rgba }.fit(size)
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

#[cfg(test)]
mod tests {
    use super::*;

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

    /// A wide thumbnail fills the square with its middle: black bars on its sides are cut off.
    #[test]
    fn a_cover_fills_its_square() {
        // 4 x 2: a black column, two white, a black column.
        let px = |x: usize| if x == 0 || x == 3 { [0, 0, 0, 255] } else { [255, 255, 255, 255] };
        let rgba = (0..2).flat_map(|_| (0..4).flat_map(px)).collect();
        let f = Picture { w: 4, h: 2, rgba }.fill(2);
        assert_eq!((f.w, f.h), (2, 2));
        assert!(f.px.iter().all(|c| (c[0] - 255.0).abs() < 0.01), "{:?}", f.px);
    }
}
