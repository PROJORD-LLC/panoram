//! Draws the games to PNGs for checking their look: `cargo run --release --example shots -- <dir>`.
//! Uses Inter SemiBold and Projord's colours from the app's assets (court-card icons, which come
//! from the app's icon set, are left out here; Panoram's own snapshot test draws them).

use panoram_games::games::canvas::{set_ink, Canvas, Ink};
use panoram_games::games::palette::{self, Style};
use panoram_games::games::{pool, solitaire, Ev, Game};

struct Font(ab_glyph::FontVec);

impl Ink for Font {
    fn text(&self, s: &str, x: f32, y: f32, px: f32, put: &mut dyn FnMut(i64, i64, f32)) {
        use ab_glyph::{point, Font as _, PxScale, ScaleFont};
        let sf = self.0.as_scaled(PxScale::from(px));
        let mut pen = x;
        for ch in s.chars() {
            let id = self.0.glyph_id(ch);
            let g = id.with_scale_and_position(PxScale::from(px), point(pen, y));
            if let Some(o) = self.0.outline_glyph(g) {
                let b = o.px_bounds();
                o.draw(|gx, gy, c| put(b.min.x as i64 + gx as i64, b.min.y as i64 + gy as i64, c));
            }
            pen += sf.h_advance(id);
        }
    }
    fn width(&self, s: &str, px: f32) -> f32 {
        use ab_glyph::{Font as _, PxScale, ScaleFont};
        let sf = self.0.as_scaled(PxScale::from(px));
        s.chars().map(|c| sf.h_advance(self.0.glyph_id(c))).sum()
    }
    fn glyph(&self, _: &str, _: usize) -> Option<Vec<f32>> {
        None
    }
}

fn hex(v: &serde_json::Value) -> [f32; 3] {
    let s = v.as_str().unwrap().trim_start_matches('#');
    let n = u32::from_str_radix(s, 16).unwrap();
    [(n >> 16) as f32, ((n >> 8) & 255) as f32, (n & 255) as f32]
}

fn setup() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let font = std::fs::read(root.join("assets/fonts/Inter-SemiBold.ttf")).unwrap();
    set_ink(Box::new(Font(ab_glyph::FontVec::try_from_vec(font).unwrap())));
    let look: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(root.join("assets/projord-look.json")).unwrap()).unwrap();
    let c = &look["colours"];
    let orb = |n: &str| {
        let a = look["orbs"][n].as_array().unwrap();
        let p = |i: usize| [a[i][0].as_f64().unwrap() as f32, a[i][1].as_f64().unwrap() as f32, a[i][2].as_f64().unwrap() as f32];
        [p(0), p(1), p(2)]
    };
    let (text, fill) = (hex(&c["text"]), hex(&c["background"]));
    let op = |want: [f32; 3]| {
        let avg = |c: [f32; 3]| (c[0] + c[1] + c[2]) / 3.0;
        ((avg(want) - avg(fill)) / (avg(text) - avg(fill))).clamp(0.0, 1.0)
    };
    palette::set(Style {
        text,
        fill,
        light: [255.0; 3],
        link: hex(&c["blue"]),
        panel: op(hex(&c["surface"])),
        line: op(hex(&c["border"])),
        dim: op(hex(&c["text-secondary"])),
        pro: orb("pro"),
        plus: orb("plus"),
        max: orb("max"),
        enterprise: orb("enterprise"),
        warning: orb("warning"),
        stop: orb("stop"),
        token: orb("token"),
        ..Style::plain()
    });
}

/// The canvas over the bubble's dark, as the bar shows it, saved as a PNG.
fn save(c: &Canvas, dir: &str, name: &str) {
    let fill = palette::fill();
    let pad = 14usize;
    let mut img = image::RgbaImage::new((c.w + 2 * pad) as u32, (c.h + 2 * pad) as u32);
    for (x, y, p) in img.enumerate_pixels_mut() {
        let (i, j) = (x as i64 - pad as i64, y as i64 - pad as i64);
        let mut col = fill;
        if i >= 0 && j >= 0 && (i as usize) < c.w && (j as usize) < c.h {
            let s = c.px[j as usize * c.w + i as usize];
            for k in 0..3 {
                col[k] = s[k] + col[k] * (1.0 - s[3]);
            }
        }
        *p = image::Rgba([col[0] as u8, col[1] as u8, col[2] as u8, 255]);
    }
    img.save(format!("{dir}/{name}.png")).unwrap();
}

fn run(g: &mut dyn Game, secs: f32) {
    let mut t = 0.0;
    while t < secs {
        g.step(1.0 / 60.0);
        t += 1.0 / 60.0;
    }
}

fn main() {
    let dir = std::env::args().nth(1).unwrap_or_else(|| ".".into());
    let scale: f32 = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(1.5);
    setup();
    // Solitaire: start, a few moves in, a hint, the win.
    let mut s = solitaire::Solitaire::with_seed(7, false);
    s.size(560.0);
    run(&mut s, 2.0);
    save(s.paint(scale), &dir, "solitaire-start");
    for _ in 0..40 {
        s.play_hint();
        run(&mut s, 0.4);
    }
    let t0 = std::time::Instant::now();
    run(&mut s, 2.0);
    s.voice("hint");
    run(&mut s, 0.5);
    save(s.paint(scale), &dir, "solitaire-mid");
    // Drag a card part way.
    s.force_win();
    run(&mut s, 0.5);
    save(s.paint(scale), &dir, "solitaire-winning");
    run(&mut s, 4.0);
    while let Some(l) = s.take_line() {
        eprintln!("solitaire: {l}");
    }
    save(s.paint(scale), &dir, "solitaire-win");
    eprintln!("solitaire done {:?}", t0.elapsed());
    // Pool.
    let mut p = pool::Pool::new(3, pool::ai::Level::Medium);
    p.size(560.0);
    run(&mut p, 0.2);
    save(p.paint(scale), &dir, "pool-start");
    // Aim and pull back without letting go.
    let (cx, cy) = p.cue_px();
    p.pointer(Ev::Down, cx - 4.0, cy + 1.0);
    p.pointer(Ev::Move, cx - 70.0, cy + 6.0);
    save(p.paint(scale), &dir, "pool-aiming");
    p.pointer(Ev::Up, cx - 70.0, cy + 6.0);
    run(&mut p, 12.0);
    // Run until it's Pano's turn and it's lining up.
    for _ in 0..600 {
        if p.pano_lining_up() {
            break;
        }
        if p.my_shot() {
            if p.voice("shoot") != panoram_games::games::Said::Done(None) {
                let n = p.rules().targets(0, &p.table().balls)[0];
                p.voice(&format!("hit the {n} firm"));
            }
        }
        run(&mut p, 1.0 / 30.0);
    }
    save(p.paint(scale), &dir, "pool-pano");
    while !p.over() {
        if p.my_shot() {
            if p.voice("shoot") != panoram_games::games::Said::Done(None) {
                let n = p.rules().targets(0, &p.table().balls)[0];
                p.voice(&format!("hit the {n} firm"));
            }
        }
        run(&mut p, 0.5);
    }
    save(p.paint(scale), &dir, "pool-over");
    while let Some(l) = p.take_line() {
        eprintln!("pool: {l}");
    }
    // Timing: one painted frame of each while moving.
    let n = 120;
    let t = std::time::Instant::now();
    for _ in 0..n {
        p.step(1.0 / 60.0);
        let _ = p.paint(scale);
    }
    eprintln!("pool frame {:.2} ms at scale {scale}", t.elapsed().as_secs_f64() * 1000.0 / n as f64);
    let t = std::time::Instant::now();
    for _ in 0..n {
        s.pointer(Ev::Down, 300.0, 300.0);
        s.step(1.0 / 60.0);
        let _ = s.paint(scale);
    }
    eprintln!("solitaire frame {:.2} ms at scale {scale}", t.elapsed().as_secs_f64() * 1000.0 / n as f64);
}
