//! Panoram's app icon: Pano's orb in its blue resting state, drawn by orb.rs itself and caught at
//! the moment of its own idle wobble where it is furthest from round. Every icon file comes from
//! here: `assets/panoram.ico` (Windows: the program, its shortcut and the tray, through build.rs),
//! `assets/panoram-256.png` (the window, the Linux desktop icon and tray, the macOS menu bar) and
//! `assets/panoram-1024.png` (the macOS app's icns, made by release.yml).
//!
//! Run it after a change to the orb's look or colours:
//! `PANORAM_ICON_OUT=assets cargo test --profile quick app_icon -- --ignored`.

use crate::orb::{Look, Orb};
use image::RgbaImage;

/// The sizes in the Windows icon (Explorer, the taskbar, the tray at 100% to 250% scaling).
const ICO_SIZES: [u32; 9] = [16, 20, 24, 32, 40, 48, 64, 128, 256];
/// Half the icon's width, in the orb's own units (its radius is `ORB_R`, 16): from 64 px up the
/// orb fills about four fifths of the square, with room for its soft glow.
const HALF: f32 = 20.0;
/// The idle step the bar takes (60 frames a second), so the rim's colour sweep is where the bar
/// would have it at that moment.
const DT: f32 = 1.0 / 60.0;

/// The orb at rest, as the bar draws it with no voice and nothing happening: Pano's blue.
/// `half` is half the picture's width in the orb's own units.
fn look(t: f32, px: f32, half: f32) -> Look {
    Look {
        x: px / 2.0,
        y: px / 2.0,
        dpi: px / (2.0 * half),
        t,
        colors: crate::overlay::tone("pro"),
        breath: 1.0,
        listen: 0.0,
        pitch: 0.4,
        reduce: false,
    }
}

/// How bubbly the icon's orb is, between the roundest its resting wobble gets (0) and the most
/// bubbly (1).
const BUBBLY: f32 = 0.0;

/// How far from round the resting orb is at `t`: its widest over its narrowest radius, less 1.
fn out_of_round(orb: &Orb, t: f32) -> f32 {
    let (lo, hi) = orb.frame(&look(t, 64.0, HALF)).edge_range();
    hi / lo - 1.0
}

/// The first time in the first half minute when the resting orb is `share` of the way from its
/// roundest to its most bubbly.
fn moment(share: f32) -> f32 {
    let orb = Orb::default();
    let times = (0..(30.0 / DT) as usize).map(|i| i as f32 * DT);
    let (least, most) = times.clone().map(|t| out_of_round(&orb, t)).fold((f32::MAX, 0f32), |(lo, hi), r| (lo.min(r), hi.max(r)));
    let want = least + (most - least) * share;
    times.min_by(|&a, &b| (out_of_round(&orb, a) - want).abs().total_cmp(&(out_of_round(&orb, b) - want).abs())).unwrap()
}

/// How a size is framed: half its width, and where the glow has faded out by (both in the orb's
/// units). Small icons drop most of the glow and grow the orb into its room, so they read as a
/// crisp bubble rather than a blur.
fn framing(size: u32) -> (f32, f32, f32) {
    match size {
        0..=32 => (17.5, 16.8, 17.5),
        33..=48 => (18.5, 17.0, 18.5),
        _ => (HALF, HALF - 3.0, HALF - 0.5),
    }
}

/// The orb at `t`, `size` pixels square, transparent round it. Each pixel is the average of
/// `ss` x `ss` samples of the orb's own paint. The bar works its edge out in 128 directions,
/// plenty at its size; here each sample is moved along its direction so the orb's edge falls
/// on the same edge smoothed between them.
fn render(t: f32, size: u32) -> RgbaImage {
    let ss: u32 = if size <= 64 { 8 } else { 4 };
    let (half, fade_from, fade_to) = framing(size);
    let mut orb = Orb::default();
    let mut now = 0.0;
    while now + DT <= t {
        orb.step(DT, now, false);
        now += DT;
    }
    let px = (size * ss) as f32;
    let f = orb.frame(&look(t, px, half));
    let unit = px / (2.0 * half);
    let centre = px / 2.0;
    let n = (ss * ss) as f32;
    RgbaImage::from_fn(size, size, |x, y| {
        let mut acc = [0f32; 4];
        for j in 0..ss {
            for i in 0..ss {
                let (ox, oy) = ((x * ss + i) as f32 + 0.5 - centre, (y * ss + j) as f32 + 0.5 - centre);
                let (stepped, smooth) = f.edge_pair(ox, oy);
                let k = stepped / smooth;
                let (mut c, mut a) = ([0f32; 3], 0f32);
                f.paint(centre + ox * k, centre + oy * k, 1.0, &mut c, &mut a);
                let rho = ox.hypot(oy) / unit;
                a *= 1.0 - crate::overlay::smoothstep(fade_from, fade_to, rho);
                for k in 0..3 {
                    acc[k] += c[k] * a;
                }
                acc[3] += a;
            }
        }
        let a = acc[3] / n;
        let ch = |v: f32| if acc[3] > 0.0 { (v / acc[3]).round().clamp(0.0, 255.0) as u8 } else { 0 };
        image::Rgba([ch(acc[0]), ch(acc[1]), ch(acc[2]), (a * 255.0).round().clamp(0.0, 255.0) as u8])
    })
}

fn png(img: &RgbaImage) -> Vec<u8> {
    let mut out = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
    out
}

/// A Windows icon holding each size as a PNG (Windows Vista and later read these).
fn ico(images: &[RgbaImage]) -> Vec<u8> {
    let pngs: Vec<Vec<u8>> = images.iter().map(png).collect();
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&(images.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * images.len() as u32;
    for (img, data) in images.iter().zip(&pngs) {
        let side = |v: u32| if v >= 256 { 0 } else { v as u8 };
        out.extend_from_slice(&[side(img.width()), side(img.height()), 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += data.len() as u32;
    }
    for data in &pngs {
        out.extend_from_slice(data);
    }
    out
}

/// Writes every icon file into `PANORAM_ICON_OUT` (the repo's `assets` to replace them).
#[test]
#[ignore]
fn app_icon() {
    let Some(out) = std::env::var_os("PANORAM_ICON_OUT").map(std::path::PathBuf::from) else { return };
    std::fs::create_dir_all(&out).unwrap();
    let share = std::env::var("PANORAM_ICON_BUBBLY").ok().and_then(|v| v.parse().ok()).unwrap_or(BUBBLY);
    let t = moment(share);
    println!("the orb at t = {t:.3} s, {:.1}% out of round", out_of_round(&Orb::default(), t) * 100.0);
    let set: Vec<RgbaImage> = ICO_SIZES.iter().map(|&s| render(t, s)).collect();
    std::fs::write(out.join("panoram.ico"), ico(&set)).unwrap();
    render(t, 256).save(out.join("panoram-256.png")).unwrap();
    render(t, 1024).save(out.join("panoram-1024.png")).unwrap();
}
