//! Screenshot capture of the primary monitor, scaled for the vision model.

use anyhow::{anyhow, Result};
use base64::Engine as _;
use image::{imageops::FilterType, RgbaImage};
use std::io::Cursor;

/// Longest edge we send to the model. 1366x768 sits inside every provider's image limits and the
/// recommended computer-use resolutions, which keeps click accuracy high and token cost low.
const MAX_EDGE: f64 = 1366.0;
const MAX_PIXELS: f64 = 1_150_000.0;

pub struct Shot {
    /// Full-resolution capture (physical pixels).
    pub full: RgbaImage,
    /// model-space = physical * scale
    pub scale: f64,
    pub width: u32,
    pub height: u32,
    pub png_b64: String,
}

pub fn primary_monitor() -> Result<xcap::Monitor> {
    let monitors = xcap::Monitor::all().map_err(|e| anyhow!("cannot list monitors: {e}"))?;
    let mut fallback = None;
    for m in monitors {
        if m.is_primary().unwrap_or(false) {
            return Ok(m);
        }
        if fallback.is_none() {
            fallback = Some(m);
        }
    }
    fallback.ok_or_else(|| anyhow!("no monitor found"))
}

pub fn capture_full() -> Result<RgbaImage> {
    primary_monitor()?
        .capture_image()
        .map_err(|e| anyhow!("screen capture failed: {e}"))
}

/// The pixels of a small square around physical point (x, y) on the primary monitor, to tell
/// whether something there moved (a scroll took effect). None if it can't be captured.
pub fn patch_around(x: i32, y: i32, half: u32) -> Option<Vec<u8>> {
    let m = primary_monitor().ok()?;
    let (w, h) = (m.width().ok()?, m.height().ok()?);
    let (mx, my) = (m.x().ok()?, m.y().ok()?);
    let (px, py) = ((x - mx).max(0) as u32, (y - my).max(0) as u32);
    let left = px.saturating_sub(half).min(w.saturating_sub(1));
    let top = py.saturating_sub(half).min(h.saturating_sub(1));
    let (cw, ch) = ((half * 2).min(w - left), (half * 2).min(h - top));
    m.capture_region(left, top, cw, ch).ok().map(|img| img.into_raw())
}

pub fn scale_for(w: u32, h: u32) -> f64 {
    let (w, h) = (w as f64, h as f64);
    (MAX_EDGE / w.max(h)).min((MAX_PIXELS / (w * h)).sqrt()).min(1.0)
}

pub fn capture() -> Result<Shot> {
    let full = capture_full()?;
    let scale = scale_for(full.width(), full.height());
    let width = ((full.width() as f64) * scale).round().max(1.0) as u32;
    let height = ((full.height() as f64) * scale).round().max(1.0) as u32;
    let small = if scale < 1.0 {
        image::imageops::resize(&full, width, height, FilterType::Triangle)
    } else {
        full.clone()
    };
    let png_b64 = encode_png(&small)?;
    Ok(Shot {
        full,
        scale,
        width,
        height,
        png_b64,
    })
}

pub fn encode_png(img: &RgbaImage) -> Result<String> {
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgba8(img.clone())
        .to_rgb8()
        .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)?;
    Ok(base64::engine::general_purpose::STANDARD.encode(bytes))
}

/// Crop a region given in model-space coordinates out of the full-res capture, and return it
/// scaled to fit the model limits (this is what the `zoom` action returns).
pub fn zoom(shot: &Shot, region: [i64; 4]) -> Result<String> {
    let to_phys = |v: i64| ((v as f64) / shot.scale).round().max(0.0) as u32;
    let (fw, fh) = (shot.full.width(), shot.full.height());
    let x0 = to_phys(region[0].min(region[2])).min(fw.saturating_sub(1));
    let y0 = to_phys(region[1].min(region[3])).min(fh.saturating_sub(1));
    let x1 = to_phys(region[0].max(region[2])).clamp(x0 + 1, fw);
    let y1 = to_phys(region[1].max(region[3])).clamp(y0 + 1, fh);
    let crop = image::imageops::crop_imm(&shot.full, x0, y0, x1 - x0, y1 - y0).to_image();
    let s = (MAX_EDGE / (crop.width().max(crop.height()) as f64))
        .min((MAX_PIXELS / (crop.width() as f64 * crop.height() as f64)).sqrt());
    let out = if (s - 1.0).abs() > 0.01 {
        let w = ((crop.width() as f64) * s).round().max(1.0) as u32;
        let h = ((crop.height() as f64) * s).round().max(1.0) as u32;
        image::imageops::resize(&crop, w, h, FilterType::CatmullRom)
    } else {
        crop
    };
    encode_png(&out)
}

/// Mouse/keyboard coordinates per screenshot pixel. On a Mac the input system works in points
/// while captures come in Retina pixels (2 per point); elsewhere they are the same pixels.
pub fn input_per_pixel() -> f64 {
    #[cfg(target_os = "macos")]
    {
        if let Ok(s) = primary_monitor().and_then(|m| m.scale_factor().map_err(|e| anyhow!("{e}"))) {
            if s > 0.0 {
                return 1.0 / s as f64;
            }
        }
    }
    1.0
}
