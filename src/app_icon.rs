//! Pano's orb in its blue resting state as a picture, drawn by orb.rs itself and caught at a moment
//! of its own idle wobble (`BUBBLY` says which): `assets/panoram-bubble.svg`, a vector picture for
//! web pages (within a few levels of the orb at 1024 px; only anti-aliased edge pixels differ more).
//! The app icon is the Panoram mark, not the orb: `assets/panoram.ico`, `panoram-256.png` and
//! `panoram-1024.png` are kept as drawn files and nothing here writes them.
//!
//! Run it after a change to the orb's look or colours:
//! `PANORAM_ICON_OUT=assets cargo test --profile quick app_icon -- --ignored`.

use crate::orb::{Look, Orb};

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

/// The resting orb as the bar has it at `t`: stepped frame by frame, so its rim's sweep is where
/// the bar would have it.
fn orb_at(t: f32) -> Orb {
    let mut orb = Orb::default();
    let mut now = 0.0;
    while now + DT <= t {
        orb.step(DT, now, false);
        now += DT;
    }
    orb
}

fn hex(c: [f32; 3]) -> String {
    let b = |v: f32| v.round().clamp(0.0, 255.0) as u8;
    format!("#{:02x}{:02x}{:02x}", b(c[0]), b(c[1]), b(c[2]))
}

/// A number for the SVG: at most three decimals, no trailing zeros.
fn num(v: f32) -> String {
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    let s = if s == "-0" { "0" } else { s };
    s.strip_prefix("0.").map(|r| format!(".{r}")).or_else(|| s.strip_prefix("-0.").map(|r| format!("-.{r}"))).unwrap_or_else(|| s.to_string())
}

/// Gradient stops sampling `f` (opacity) over `from..=to` in `n` steps, at offsets `x / r`.
fn stops(colour: &str, r: f32, from: f32, to: f32, n: usize, f: impl Fn(f32) -> f32) -> String {
    (0..=n)
        .map(|i| {
            let x = from + (to - from) * i as f32 / n as f32;
            format!(r##"<stop offset="{}" stop-color="{colour}" stop-opacity="{}"/>"##, num(x / r), num(f(x)))
        })
        .collect()
}

/// The same orb at `t` as an SVG, 40 x 40 units (HALF each side of the centre), drawn the way
/// orb.rs paints it at rest:
/// - the outline: the frame's edge, smoothed between orb.rs's 128 directions;
/// - the body: the orb's colour, then its highlight towards the rim and its third colour on the
///   rim's far side, each a gradient over one of orb.rs's 128 directions, sized to that
///   direction's edge and as strong as the rim's sweep there; then the white shine; all at the
///   paint's 96%;
/// - the glow: each direction's colour, fading out from its edge as orb.rs fades it (a mask),
///   then faded before the square's edge. It starts a hair inside the edge,
///   under the body, so the outline's smoothed pixels sit over it as the paint's do.
/// Gradients are straight lines between stops, so the smooth curves are sampled finely. The
/// wedges share their corners exactly and are drawn without smoothing, so no seams show.
fn svg(t: f32) -> String {
    let f = orb_at(t).frame(&look(t, 2.0 * HALF, HALF));
    let (r, (cx, cy), edge, sweep) = f.parts();
    let n = edge.len();
    let [c0, col, c2] = crate::overlay::tone("pro");
    let th = |k: usize| k as f32 / n as f32 * std::f32::consts::TAU - std::f32::consts::PI;
    let pt = |a: f32, e: f32| format!("{} {}", num(cx + a.cos() * e), num(cy + a.sin() * e));
    // The outline: twice the directions, each midway point on the smoothed edge.
    let mut d = String::new();
    for i in 0..2 * n {
        let k = i / 2;
        let e = if i % 2 == 0 { edge[k] } else { (edge[k] + edge[(k + 1) % n]) / 2.0 };
        let a = th(k) + if i % 2 == 0 { 0.0 } else { std::f32::consts::PI / n as f32 };
        d += &format!("{}{}", if i == 0 { "M" } else { "L" }, pt(a, e));
    }
    d += "Z";
    let smooth = crate::ease::smoothstep;
    let mean = edge.iter().sum::<f32>() / n as f32;
    let (fade_from, fade_to) = (HALF - 3.0, HALF - 0.5);
    let (sx, sy, sr) = (cx - 0.35 * r, cy - 0.4 * r, 0.55 * r);
    // How far past its edge each direction's glow gradient reaches, in edges.
    const OUT: f32 = 1.3;
    let mut o = String::from(r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 40 40"><defs>"##);
    // One wedge per direction, out past the square, corners shared with its neighbours.
    for k in 0..n {
        o += &format!(r##"<path id="w{k}" d="M{}L{}L{}Z"/>"##, pt(0.0, 0.0), pt(th(k), 2.0 * HALF), pt(th(k + 1), 2.0 * HALF));
    }
    o += &format!(r##"<path id="o" d="{d}"/><clipPath id="c"><use href="#o"/></clipPath>"##);
    let grad = |id: &str, gx: f32, gy: f32, gr: f32, body: String| {
        format!(r##"<radialGradient id="{id}" gradientUnits="userSpaceOnUse" cx="{}" cy="{}" r="{}">{body}</radialGradient>"##, num(gx), num(gy), num(gr))
    };
    // Body: the share of the highlight (c0) and the third colour (c2) by distance, in edges.
    o += &grad("A", cx, cy, 1.0, stops(&hex(c0), 1.0, 0.2, 1.0, 16, |x| smooth(0.2, 1.0, x)));
    o += &grad("B", cx, cy, 1.0, stops(&hex(c2), 1.0, 0.5, 1.0, 10, |x| 0.75 * smooth(0.5, 1.0, x)));
    o += &grad("S", sx, sy, sr, stops("#fff", 1.0, 0.0, 1.0, 12, |x| (1.0 - x).powi(2) * 0.6));
    // Glow: orb.rs's 0.3 exp(-(distance past the edge) / 3), in edges of the mean edge.
    let glow = format!(r##"<stop offset="{}" stop-color="#fff" stop-opacity="0"/><stop offset="{}" stop-color="#fff" stop-opacity=".3"/>"##, num(0.98 / OUT), num(0.985 / OUT))
        + &stops("#fff", OUT, 1.0, OUT, 24, |x| 0.3 * (-(x - 1.0) * mean / 3.0).exp());
    o += &grad("G", cx, cy, 1.0, glow);
    o += &grad("F", cx, cy, HALF, stops("#fff", HALF, fade_from, fade_to, 10, |x| 1.0 - smooth(fade_from, fade_to, x)));
    for k in 0..n {
        let e = num(edge[k]);
        o += &format!(r##"<radialGradient id="a{k}" href="#A" r="{e}"/><radialGradient id="b{k}" href="#B" r="{e}"/><radialGradient id="g{k}" href="#G" r="{}"/>"##, num(edge[k] * OUT));
    }
    o += r##"<mask id="m" maskUnits="userSpaceOnUse" x="0" y="0" width="40" height="40"><g shape-rendering="crispEdges">"##;
    for k in 0..n {
        o += &format!(r##"<use href="#w{k}" fill="url(#g{k})"/>"##);
    }
    o += r##"</g></mask><mask id="f" maskUnits="userSpaceOnUse" x="0" y="0" width="40" height="40"><rect width="40" height="40" fill="url(#F)"/></mask></defs>"##;
    o += r##"<g mask="url(#f)"><g mask="url(#m)" shape-rendering="crispEdges">"##;
    for k in 0..n {
        o += &format!(r##"<use href="#w{k}" fill="{}"/>"##, hex(crate::ease::mix(col, c0, 0.3 + 0.5 * sweep[k])));
    }
    o += &format!(r##"</g><g clip-path="url(#c)" opacity=".96"><rect width="40" height="40" fill="{}"/><g shape-rendering="crispEdges">"##, hex(col));
    for k in 0..n {
        o += &format!(r##"<use href="#w{k}" fill="url(#a{k})" fill-opacity="{}"/>"##, num(0.35 + 0.65 * sweep[k]));
    }
    for k in 0..n {
        o += &format!(r##"<use href="#w{k}" fill="url(#b{k})" fill-opacity="{}"/>"##, num(1.0 - sweep[k]));
    }
    o += &format!(r##"</g><circle cx="{}" cy="{}" r="{}" fill="url(#S)"/></g></g></svg>"##, num(sx), num(sy), num(sr));
    o + "\n"
}

/// Writes the orb picture into `PANORAM_ICON_OUT` (the repo's `assets` to replace them).
#[test]
#[ignore]
fn app_icon() {
    let Some(out) = std::env::var_os("PANORAM_ICON_OUT").map(std::path::PathBuf::from) else { return };
    std::fs::create_dir_all(&out).unwrap();
    let share = std::env::var("PANORAM_ICON_BUBBLY").ok().and_then(|v| v.parse().ok()).unwrap_or(BUBBLY);
    let t = moment(share);
    println!("the orb at t = {t:.3} s, {:.1}% out of round", out_of_round(&Orb::default(), t) * 100.0);
    std::fs::write(out.join("panoram-bubble.svg"), svg(t)).unwrap();
}
