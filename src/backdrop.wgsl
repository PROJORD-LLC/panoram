// Refracted, prism-split light behind Panoram's window: the same light as the projord.com home
// hero (js/features/heroLight.js), ported from GLSL. Soft beams and a few flare shards, bent by
// uneven glass that changes shape in place, each split into a spectrum the way a prism does:
// pale cores with rainbow fringes.
//
// Two passes. fs_light draws the light at half resolution into a texture (it's soft anyway);
// fs_blit scales it up over the page color into egui's frame.

struct U {
    // Light texture size, the area it covers on screen and that area's top-left, in pixels.
    res: vec2<f32>,
    full: vec2<f32>,
    origin: vec2<f32>,
    time: f32,
    // 1 on the light theme, 0 on dark.
    light: f32,
    // 1 when the frame is sRGB (expects linear color), 0 when it takes gamma-space color.
    linear_out: f32,
    // The light's scale: one unit of the field, in light texture pixels (see fs_light).
    unit: f32,
    p2: f32,
    p3: f32,
    page: vec4<f32>,
    // Frosted-glass cards: up to two rounded rects [x0, y0, x1, y1] in frame pixels, the glass
    // tint (alpha = how much it covers the light), and x = corner radius, y = how many cards,
    // z = blur radius, all in pixels.
    glass0: vec4<f32>,
    glass1: vec4<f32>,
    tint: vec4<f32>,
    gp: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var light_tex: texture_2d<f32>;
@group(0) @binding(2) var light_smp: sampler;

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    // One triangle covering the target.
    var p = array<vec2<f32>, 3>(vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0));
    return vec4(p[i], 0.0, 1.0);
}

const SAMPLES: i32 = 9;
// One edge softness for every beam and shard, so it all reads as one layer of light.
const SOFT: f32 = 0.05;

fn hash(q: vec2<f32>) -> f32 {
    var p = fract(q * vec2(123.34, 456.21));
    p += dot(p, p + 45.32);
    return fract(p.x * p.y);
}

// The noise's random values at whole-number grid points, from an integer hash (PCG). The float
// hash above turns a rounding difference of a thousandth into a different value, and the GPU can
// round the same grid point differently for pixels on either side of a grid line, so the light
// jumped along those lines: the seams. Grid points are whole numbers, so this is exact.
fn pcg(v: u32) -> u32 {
    let s = v * 747796405u + 2891336453u;
    let w = ((s >> ((s >> 28u) + 4u)) ^ s) * 277803737u;
    return (w >> 22u) ^ w;
}

fn grid_hash(q: vec2<f32>) -> f32 {
    let i = bitcast<vec2<u32>>(vec2<i32>(q));
    return f32(pcg(i.x + pcg(i.y))) / 4294967295.0;
}

fn noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let w = f * f * (3.0 - 2.0 * f);
    return mix(mix(grid_hash(i), grid_hash(i + vec2(1.0, 0.0)), w.x),
               mix(grid_hash(i + vec2(0.0, 1.0)), grid_hash(i + vec2(1.0, 1.0)), w.x), w.y);
}

// Value noise in x, y and time: the pattern changes shape where it is rather than drifting.
fn hash3(q: vec3<f32>) -> f32 {
    let i = bitcast<vec3<u32>>(vec3<i32>(q));
    return f32(pcg(i.x + pcg(i.y + pcg(i.z)))) / 4294967295.0;
}

fn noise3(p: vec3<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let w = f * f * (3.0 - 2.0 * f);
    return mix(mix(mix(hash3(i), hash3(i + vec3(1.0, 0.0, 0.0)), w.x),
                   mix(hash3(i + vec3(0.0, 1.0, 0.0)), hash3(i + vec3(1.0, 1.0, 0.0)), w.x), w.y),
               mix(mix(hash3(i + vec3(0.0, 0.0, 1.0)), hash3(i + vec3(1.0, 0.0, 1.0)), w.x),
                   mix(hash3(i + vec3(0.0, 1.0, 1.0)), hash3(i + vec3(1.0, 1.0, 1.0)), w.x), w.y), w.z);
}

// The uneven glass: an offset for every point that evolves in place over time.
fn glass(p: vec2<f32>, t: f32) -> vec2<f32> {
    var o = vec2(noise3(vec3(p * 0.9, t * 0.09)),
                 noise3(vec3(p * 0.9 + 5.2, t * 0.09 + 3.1))) - 0.5;
    o += 0.45 * (vec2(noise3(vec3(p * 2.1 + 1.7, t * 0.14)),
                      noise3(vec3(p * 2.1 + 8.3, t * 0.14 + 6.4))) - 0.5);
    return p + 0.32 * o;
}

// Visible spectrum, w = 0 (violet) .. 1 (red). Zucconi's six-bump fit of the CIE curves.
fn bump(x: vec3<f32>, y: vec3<f32>) -> vec3<f32> {
    return clamp(1.0 - x * x - y, vec3(0.0), vec3(1.0));
}

fn spectrum(w: f32) -> vec3<f32> {
    return bump(vec3(3.54585, 2.93225, 2.41594) * (w - vec3(0.69549, 0.49228, 0.27700)),
                vec3(0.02313, 0.15225, 0.52608))
         + bump(vec3(3.90307, 3.21183, 3.96587) * (w - vec3(0.11749, 0.86755, 0.66078)),
                vec3(0.84897, 0.88445, 0.73949));
}

// 1 inside |x| < e, fading out over SOFT on each side.
fn edge(e: f32, x: f32) -> f32 {
    return 1.0 - smoothstep(e - SOFT, e + SOFT, x);
}

// A beam: a soft band across the screen at angle a, centred c from the origin, half-width w,
// arcing (k), rippling in waves that swell and fade in place, pinching and spreading as the glass
// focuses it, and broken up along its length. d shifts it across itself: one wavelength's
// dispersion.
fn beam(p: vec2<f32>, a: f32, c: f32, w: f32, k: f32, d: f32, seed: f32, t: f32) -> f32 {
    let n = vec2(cos(a), sin(a));
    let along = dot(p, vec2(-n.y, n.x));
    let f1 = 2.2 + 0.6 * sin(t * 0.07 + seed * 1.7);
    let f2 = 4.7 + 1.2 * sin(t * 0.05 + seed * 2.9);
    let bend = k * along * along
             + 0.13 * sin(t * 0.11 + seed * 2.0) * sin(along * f1 + seed * 2.3)
             + 0.06 * sin(t * 0.17 + seed * 4.0) * sin(along * f2 + seed * 5.1)
             + 0.05 * along * along * along * sin(t * 0.08 + seed * 3.3);
    let x = dot(p, n) - c - bend - d;
    let focus = 0.55 + 0.9 * noise(vec2(along * 1.3 + seed * 3.0, t * 0.04 + seed));
    let wv = w * focus;
    let band = edge(wv, abs(x)) * clamp(inverseSqrt(focus), 0.8, 1.35);
    let breakup = smoothstep(0.15, 0.85, noise(vec2(along * 1.6 + seed * 7.0, seed + t * 0.06)));
    return band * breakup;
}

// A flare shard: a short bright crescent pointing away from the light source, tapering at both ends.
fn shard(p: vec2<f32>, c: vec2<f32>, dir: vec2<f32>, len: f32, wid: f32, k: f32, d: f32) -> f32 {
    let q = p - c;
    let nrm = vec2(-dir.y, dir.x);
    let s = dot(q, dir) / len;
    let v = dot(q, nrm) - d - k * s * s * len;
    return edge(wid, abs(v)) * (1.0 - smoothstep(0.0, 1.0, abs(s)));
}

fn field(p: vec2<f32>, d: f32, t: f32) -> f32 {
    var s = 0.0;
    s += 0.95 * beam(p, 2.45 + 0.03 * sin(t * 0.11), -0.05 + 0.04 * sin(t * 0.07), 0.16, 0.30 * sin(t * 0.06 + 0.4), d, 1.0, t);
    s += 0.80 * beam(p, 2.35 + 0.04 * sin(t * 0.09 + 1.0), 0.42 + 0.05 * sin(t * 0.05 + 2.0), 0.07, -0.38 * sin(t * 0.05 + 1.3), d, 2.0, t);
    s += 0.70 * beam(p, 2.55 + 0.03 * cos(t * 0.08), -0.55 + 0.05 * cos(t * 0.06), 0.10, 0.45 * cos(t * 0.045 + 0.2), d, 3.0, t);
    s += 0.55 * beam(p, 2.30 + 0.05 * sin(t * 0.10 + 3.0), 0.85 + 0.04 * sin(t * 0.08), 0.05, -0.30 * sin(t * 0.07 + 2.0), d, 4.0, t);
    s += 0.50 * beam(p, 2.65 + 0.03 * sin(t * 0.07 + 2.0), -0.95 + 0.04 * cos(t * 0.09), 0.13, 0.25 * cos(t * 0.055 + 3.0), d, 5.0, t);

    // Shards radiate from a light source off the top-left corner.
    let src = vec2(-1.4, 1.1);
    for (var i = 0; i < 7; i++) {
        let fi = f32(i);
        let c = vec2(-0.9 + 0.32 * fi + 0.05 * sin(t * 0.13 + fi * 2.1),
                     0.55 - 0.18 * fi + 0.35 * sin(fi * 2.7) + 0.04 * cos(t * 0.11 + fi));
        let dir = normalize(c - src);
        let len = 0.12 + 0.06 * hash(vec2(fi, 3.0));
        let twinkle = 0.6 + 0.4 * sin(t * (0.3 + 0.1 * fi) + fi * 4.0);
        s += 0.8 * twinkle * shard(p, c, dir, len, 0.03, 1.2 * sin(t * (0.15 + 0.03 * fi) + fi * 2.4), d);
    }
    return s;
}

@fragment
fn fs_light(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    // A fixed scale pinned to the window's top-left corner, y up: resizing the window shows more
    // or less of the same light instead of stretching and shifting all of it (which showed as
    // seams while the window eased to a new size). Centred on a typical Panoram window.
    let frag = vec2(pos.x, -pos.y);
    let t = u.time;
    let p = glass((frag - vec2(0.75, -0.5) * u.unit) / u.unit, t);

    var col = vec3(0.0);
    var norm = vec3(0.0);
    let spread = 0.095;
    for (var i = 0; i < SAMPLES; i++) {
        let w = (f32(i) + 0.5) / f32(SAMPLES);
        let s = spectrum(w);
        col += s * field(p, (w - 0.5) * spread, t);
        norm += s;
    }
    col /= norm;

    // Take most of the white core out on dark (it reads as grey bars) and let the fringes glow,
    // dimmed so the text on top stays readable. On light, white vanishes into the page anyway.
    let core = min(col.r, min(col.g, col.b));
    col -= core * mix(0.8, 0.0, u.light);
    let lum = dot(col, vec3(0.2126, 0.7152, 0.0722));
    col = soft_floor(mix(vec3(lum), col, mix(1.6, 1.7, u.light)));
    col = soft_ceil(col * mix(0.55, 0.7, u.light));

    col += (hash(frag + fract(t)) - 0.5) / 255.0;
    col = clamp(col, vec3(0.0), vec3(1.0));
    return vec4(col, soft_max(col)); // premultiplied
}

// min(x, 1), rounded off as x nears 1. Where beams overlap the light can pass full brightness;
// cutting it off there put a crease along the line where a channel hit the top, which ran
// straight along the beams and showed as a seam.
fn soft_ceil(x: vec3<f32>) -> vec3<f32> {
    let k = 0.7;
    return select(x, k + (1.0 - k) * tanh((x - k) / (1.0 - k)), x > vec3(k));
}

// max(x, 0), rounded off where x crosses zero: a hard cutoff puts a crease in the color along
// the line where a channel runs out, which shows as a seam across a beam.
fn soft_floor(x: vec3<f32>) -> vec3<f32> {
    let e = 0.02;
    return 0.5 * (x + sqrt(x * x + e * e)) - 0.5 * e;
}

// Nearly the brightest channel, but smooth: with a plain max, the light's opacity changes
// abruptly where one channel takes over from another, and along a beam's fringe that line is
// straight, so it showed as a seam across the light.
fn soft_max(c: vec3<f32>) -> f32 {
    let c2 = c * c;
    return clamp(sqrt(sqrt(dot(c2, c2))), 0.0, 1.0);
}

// Signed distance to a rounded rect (negative inside).
fn rrect(p: vec2<f32>, r: vec4<f32>, rad: f32) -> f32 {
    let half = (r.zw - r.xy) * 0.5;
    let q = abs(p - (r.xy + r.zw) * 0.5) - half + rad;
    return length(max(q, vec2(0.0))) + min(max(q.x, q.y), 0.0) - rad;
}

@fragment
fn fs_blit(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let uv = (pos.xy - u.origin) / u.full;
    let l = textureSample(light_tex, light_smp, uv);
    // The light over the page color.
    var c = l.rgb + u.page.rgb * (1.0 - l.a);

    // Glass: inside a card the light is blurred (a spiral of taps over a wide disc, sampled
    // before any branch so it stays uniform) and tinted with the card color.
    var d = 1e6;
    if (u.gp.y > 0.5) {
        d = rrect(pos.xy, u.glass0, u.gp.x);
    }
    if (u.gp.y > 1.5) {
        d = min(d, rrect(pos.xy, u.glass1, u.gp.x));
    }
    let inside = 1.0 - smoothstep(-0.75, 0.75, d);
    var acc = vec4(0.0);
    let taps = 24;
    for (var i = 0; i < taps; i++) {
        let f = (f32(i) + 0.5) / f32(taps);
        let a = f32(i) * 2.39996;
        let off = vec2(cos(a), sin(a)) * sqrt(f) * u.gp.z / u.full;
        acc += textureSampleLevel(light_tex, light_smp, uv + off, 0.0);
    }
    let b = acc / f32(taps);
    let frosted = mix(b.rgb + u.page.rgb * (1.0 - b.a), u.tint.rgb, u.tint.a);
    c = mix(c, frosted, inside);
    if (u.linear_out > 0.5) {
        c = pow(c, vec3(2.2));
    }
    return vec4(c, 1.0);
}
