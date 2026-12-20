// Panoram's network engine on the graphics card (neural/gpu.rs). One entry point per operation;
// each thread makes one output number (or, for convolutions, one pixel's eight channels).

// ── Convolution (with its bias, shortcut and ReLU) ──────────────────────────
// Weights are laid out as [channel group of 8][input channel][ky][kx] x two vec4s, so eight
// output channels' weights are read together. One call can run the same convolution on two
// pictures (the frame's and the square's pass through the same backbone): their numbers sit in
// the same buffers, at the offsets in `im`.

// One picture: its sizes, and where its input, output, shortcut and partial sums start.
struct Img {
    h: u32, w: u32, oh: u32, ow: u32,
    x: u32, y: u32, r: u32, p: u32,
}

struct ConvP {
    c: u32, oc: u32, kh: u32, kw: u32,
    sh: u32, sw: u32, ph: u32, pw: u32,
    dh: u32, dw: u32, flags: u32, groups: u32,
    // Sums split across this many workgroups, each taking `kslice` numbers of them.
    splits: u32, kslice: u32,
    // Where each input channel's scale and shift are kept in `cb` (in fours), with PRE; how many
    // pictures (1 or 2).
    pre: u32, images: u32,
    im: array<Img, 2>,
}

@group(0) @binding(0) var<uniform> cp: ConvP;
@group(0) @binding(1) var<storage, read> cx: array<f32>;
@group(0) @binding(2) var<storage, read> cw: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read> cb: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read> cr: array<f32>;
@group(0) @binding(5) var<storage, read_write> cy: array<f32>;

// Component i % 4 of a vector, without indexing the vector by a variable (which some drivers'
// compilers get wrong; DX12's turned such code into zeros).
fn comp(v: vec4<f32>, i: u32) -> f32 {
    let j = i % 4u;
    return select(select(v.x, v.y, j == 1u), select(v.z, v.w, j == 3u), j >= 2u);
}

fn compu(v: vec4<u32>, i: u32) -> u32 {
    let j = i % 4u;
    return select(select(v.x, v.y, j == 1u), select(v.z, v.w, j == 3u), j >= 2u);
}

const RELU: u32 = 1u;
const RESIDUAL: u32 = 2u;
const PRE: u32 = 4u;

// Input channel ci's scale and shift (1 and 0 unless an input's normalization was merged in).
fn prep(ci: u32) -> vec2<f32> {
    if ((cp.flags & PRE) == 0u) {
        return vec2<f32>(1.0, 0.0);
    }
    let c4 = (cp.c + 3u) / 4u;
    return vec2<f32>(comp(cb[cp.pre + ci / 4u], ci), comp(cb[cp.pre + c4 + ci / 4u], ci));
}

// Pixels are numbered across both pictures: the first picture's, then the second's. A
// workgroup's pixels can come from either.

// Which picture pixel `gp` is in, and its number within that picture.
fn pic(gp: u32) -> vec2<u32> {
    let first = cp.im[0].oh * cp.im[0].ow;
    if (gp < first) {
        return vec2<u32>(0u, gp);
    }
    return vec2<u32>(1u, gp - first);
}

// Where pixel `gp` starts reading, and its picture (far outside any picture if there's no such
// pixel).
fn origin(gp: u32) -> vec3<i32> {
    let at = pic(gp);
    let im = cp.im[at.x];
    if (at.x >= cp.images || at.y >= im.oh * im.ow) {
        return vec3<i32>(-1000000, -1000000, 0);
    }
    return vec3<i32>(i32((at.y / im.ow) * cp.sh) - i32(cp.ph), i32((at.y % im.ow) * cp.sw) - i32(cp.pw), i32(at.x));
}

// One input number of input channel `ci`, scaled and shifted by `k`, or 0 outside the picture
// (the padding). Without
// branches: Direct3D's shader compiler is far slower with them.
fn tap(o: vec3<i32>, ci: u32, d: vec2<i32>, k: vec2<f32>) -> f32 {
    let im = cp.im[u32(o.z)];
    let iy = o.x + d.x;
    let ix = o.y + d.y;
    let inside = iy >= 0 && iy < i32(im.h) && ix >= 0 && ix < i32(im.w);
    let v = cx[select(0u, im.x + (ci * im.h + u32(iy)) * im.w + u32(ix), inside)];
    return select(0.0, v * k.x + k.y, inside);
}

// Writes one output number: the sum plus bias, shortcut and ReLU, or with split sums, this
// workgroup's part of it.
fn put1(im: Img, z: u32, o: u32, pix: u32, sum: f32, bias: f32) {
    let pixels = im.oh * im.ow;
    if (o >= cp.oc) {
        return;
    }
    if (cp.splits > 1u) {
        cy[im.p + (z * cp.oc + o) * pixels + pix] = sum;
        return;
    }
    let at = o * pixels + pix;
    var x = sum + bias;
    if ((cp.flags & RESIDUAL) != 0u) {
        x += cr[im.r + at];
    }
    if ((cp.flags & RELU) != 0u) {
        x = max(x, 0.0);
    }
    cy[im.y + at] = x;
}

// Pixel `gp`'s four channels from `ob`. (Written out rather than as a loop: Direct3D's shader
// compiler takes seconds over loops here.)
fn put(z: u32, ob: u32, gp: u32, sum: vec4<f32>) {
    let at = pic(gp);
    let im = cp.im[at.x];
    if (at.x >= cp.images || at.y >= im.oh * im.ow) {
        return;
    }
    let bias = cb[ob / 4u];
    put1(im, z, ob, at.y, sum.x, bias.x);
    put1(im, z, ob + 1u, at.y, sum.y, bias.y);
    put1(im, z, ob + 2u, at.y, sum.z, bias.z);
    put1(im, z, ob + 3u, at.y, sum.w, bias.w);
}

struct TileIn { xa: vec4<f32>, xb: vec4<f32>, w0: vec4<f32>, w1: vec4<f32> }

// One thread's share of a conv_tile step: input row k for its 8 pixels, and its 8 weights.
fn fetch_tile(k: u32, kend: u32, taps: u32, total: u32, lg: u32, o0: vec3<i32>, o1: vec3<i32>, o2: vec3<i32>, o3: vec3<i32>, o4: vec3<i32>, o5: vec3<i32>, o6: vec3<i32>, o7: vec3<i32>) -> TileIn {
    var t = TileIn(vec4<f32>(0.0), vec4<f32>(0.0), vec4<f32>(0.0), vec4<f32>(0.0));
    if (k < kend) {
        let ci = k / taps;
        let r = k % taps;
        let d = vec2<i32>(i32((r / cp.kw) * cp.dh), i32((r % cp.kw) * cp.dw));
        let ks = prep(ci);
        t.xa = vec4<f32>(tap(o0, ci, d, ks), tap(o1, ci, d, ks), tap(o2, ci, d, ks), tap(o3, ci, d, ks));
        t.xb = vec4<f32>(tap(o4, ci, d, ks), tap(o5, ci, d, ks), tap(o6, ci, d, ks), tap(o7, ci, d, ks));
        if (lg < cp.groups) {
            let wi = (lg * total + k) * 2u;
            t.w0 = cw[wi];
            t.w1 = cw[wi + 1u];
        }
    }
    return t;
}

struct BigIn { x: vec4<f32>, w: vec4<f32> }

// One thread's share of a conv_big step: input row k for its 4 pixels, and 4 weights.
fn fetch_big(k: u32, kend: u32, taps: u32, total: u32, lg: u32, half: u32, o0: vec3<i32>, o1: vec3<i32>, o2: vec3<i32>, o3: vec3<i32>) -> BigIn {
    var t = BigIn(vec4<f32>(0.0), vec4<f32>(0.0));
    if (k < kend) {
        let ci = k / taps;
        let r = k % taps;
        let d = vec2<i32>(i32((r / cp.kw) * cp.dh), i32((r % cp.kw) * cp.dw));
        let ks = prep(ci);
        t.x = vec4<f32>(tap(o0, ci, d, ks), tap(o1, ci, d, ks), tap(o2, ci, d, ks), tap(o3, ci, d, ks));
        if (lg < cp.groups) {
            t.w = cw[(lg * total + k) * 2u + half];
        }
    }
    return t;
}

// A convolution as a tiled product: a workgroup makes 32 pixels' 32 channels. It loads 16 input
// numbers for each of its pixels and the matching weights into shared memory together, then each
// thread makes 4 pixels' 4 channels from them. Layers with few pixels split each sum across
// several workgroups (wg.z), and conv_finish adds the parts; otherwise the card would sit idle.

var<workgroup> tile_x: array<vec4<f32>, 128>; // [16 inputs][8 groups of 4 pixels]
var<workgroup> tile_w: array<vec4<f32>, 128>; // [16 inputs][8 groups of 4 channels]

@compute @workgroup_size(64)
fn conv_tile(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) li: u32) {
    let px0 = wg.x * 32u;
    let taps = cp.kh * cp.kw;
    let total = cp.c * taps;
    let g0 = wg.y * 4u;
    // What this thread loads: input row `lk` of the tile for 8 pixels, and 8 weights.
    let lk = li / 4u;
    let lp = (li % 4u) * 8u;
    let o0 = origin(px0 + lp);
    let o1 = origin(px0 + lp + 1u);
    let o2 = origin(px0 + lp + 2u);
    let o3 = origin(px0 + lp + 3u);
    let o4 = origin(px0 + lp + 4u);
    let o5 = origin(px0 + lp + 5u);
    let o6 = origin(px0 + lp + 6u);
    let o7 = origin(px0 + lp + 7u);
    let lg = g0 + li % 4u;
    // What this thread makes: pixels q*4.. and channels c4*4.. (neighbouring threads make
    // neighbouring pixels, so their writes land side by side).
    let q = li % 8u;
    let c4 = li / 8u;
    var a0 = vec4<f32>(0.0);
    var a1 = vec4<f32>(0.0);
    var a2 = vec4<f32>(0.0);
    var a3 = vec4<f32>(0.0);
    let kbeg = wg.z * cp.kslice;
    let kend = min(total, kbeg + cp.kslice);
    // The next step's numbers are fetched while this step's are multiplied.
    var t = fetch_tile(kbeg + lk, kend, taps, total, lg, o0, o1, o2, o3, o4, o5, o6, o7);
    for (var k0 = kbeg; k0 < kend; k0 += 16u) {
        tile_x[lk * 8u + lp / 4u] = t.xa;
        tile_x[lk * 8u + lp / 4u + 1u] = t.xb;
        tile_w[lk * 8u + (li % 4u) * 2u] = t.w0;
        tile_w[lk * 8u + (li % 4u) * 2u + 1u] = t.w1;
        workgroupBarrier();
        t = fetch_tile(k0 + 16u + lk, kend, taps, total, lg, o0, o1, o2, o3, o4, o5, o6, o7);
        for (var kk = 0u; kk < 16u; kk++) {
            let xv = tile_x[kk * 8u + q];
            let wv = tile_w[kk * 8u + c4];
            a0 += xv.x * wv;
            a1 += xv.y * wv;
            a2 += xv.z * wv;
            a3 += xv.w * wv;
        }
        workgroupBarrier();
    }
    let ob = g0 * 8u + c4 * 4u;
    if (ob >= cp.oc) {
        return;
    }
    let p = px0 + q * 4u;
    put(wg.z, ob, p, a0);
    put(wg.z, ob, p + 1u, a1);
    put(wg.z, ob, p + 2u, a2);
    put(wg.z, ob, p + 3u, a3);
}

// The same with tiles of 64 pixels by 64 channels and 256 threads, for layers with more pixels:
// each number loaded is used twice as often.

// Two of each, used in turn: while the workgroup multiplies from one, the next step's numbers
// go into the other, so each step needs one barrier rather than two.
var<workgroup> big_x: array<vec4<f32>, 512>; // [2][16 inputs][16 groups of 4 pixels]
var<workgroup> big_w: array<vec4<f32>, 512>; // [2][16 inputs][16 groups of 4 channels]

@compute @workgroup_size(256)
fn conv_big(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) li: u32) {
    let px0 = wg.x * 64u;
    let taps = cp.kh * cp.kw;
    let total = cp.c * taps;
    let g0 = wg.y * 8u;
    let lk = li / 16u;
    let lq = li % 16u;
    let o0 = origin(px0 + lq * 4u);
    let o1 = origin(px0 + lq * 4u + 1u);
    let o2 = origin(px0 + lq * 4u + 2u);
    let o3 = origin(px0 + lq * 4u + 3u);
    let lg = g0 + lq / 2u;
    var a0 = vec4<f32>(0.0);
    var a1 = vec4<f32>(0.0);
    var a2 = vec4<f32>(0.0);
    var a3 = vec4<f32>(0.0);
    let kbeg = wg.z * cp.kslice;
    let kend = min(total, kbeg + cp.kslice);
    var t = fetch_big(kbeg + lk, kend, taps, total, lg, lq % 2u, o0, o1, o2, o3);
    var half = 0u;
    for (var k0 = kbeg; k0 < kend; k0 += 16u) {
        big_x[half + lk * 16u + lq] = t.x;
        big_w[half + lk * 16u + lq] = t.w;
        workgroupBarrier();
        t = fetch_big(k0 + 16u + lk, kend, taps, total, lg, lq % 2u, o0, o1, o2, o3);
        for (var kk = 0u; kk < 16u; kk++) {
            let x = big_x[half + kk * 16u + lq];
            let w = big_w[half + kk * 16u + lk];
            a0 += x.x * w;
            a1 += x.y * w;
            a2 += x.z * w;
            a3 += x.w * w;
        }
        half = 256u - half;
    }
    // This thread makes pixel group lq's channel group lk (neighbouring threads make
    // neighbouring pixels, so their writes land side by side).
    let ob = g0 * 8u + lk * 4u;
    if (ob >= cp.oc) {
        return;
    }
    let p = px0 + lq * 4u;
    put(wg.z, ob, p, a0);
    put(wg.z, ob, p + 1u, a1);
    put(wg.z, ob, p + 2u, a2);
    put(wg.z, ob, p + 3u, a3);
}

// Adds the parts conv_tile made of each sum (read through `cx`), the bias and the shortcut.
@compute @workgroup_size(64)
fn conv_finish(@builtin(global_invocation_id) id: vec3<u32>) {
    var i = id.x + id.y * 65535u * 64u;
    var im = cp.im[0];
    var n = cp.oc * im.oh * im.ow;
    if (i >= n) {
        if (cp.images < 2u) {
            return;
        }
        i -= n;
        im = cp.im[1];
        n = cp.oc * im.oh * im.ow;
        if (i >= n) {
            return;
        }
    }
    let pixels = im.oh * im.ow;
    let o = i / pixels;
    var x = comp(cb[o / 4u], o);
    for (var z = 0u; z < cp.splits; z++) {
        x += cx[im.p + z * n + i];
    }
    if ((cp.flags & RESIDUAL) != 0u) {
        x += cr[im.r + i];
    }
    if ((cp.flags & RELU) != 0u) {
        x = max(x, 0.0);
    }
    cy[im.y + i] = x;
}

// ── Max pooling ─────────────────────────────────────────────────────────────

struct PoolP {
    c: u32, h: u32, w: u32, oh: u32,
    ow: u32, kh: u32, kw: u32, sh: u32,
    sw: u32, ph: u32, pw: u32, total: u32,
}

@group(0) @binding(0) var<uniform> pp: PoolP;
@group(0) @binding(1) var<storage, read> px: array<f32>;
@group(0) @binding(2) var<storage, read_write> py: array<f32>;

@compute @workgroup_size(64)
fn maxpool(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x + id.y * 65535u * 64u;
    if (i >= pp.total) {
        return;
    }
    let ox = i % pp.ow;
    let oy = (i / pp.ow) % pp.oh;
    let c = i / (pp.ow * pp.oh);
    var m = -3.4e38;
    for (var ky = 0u; ky < pp.kh; ky++) {
        let iy = i32(oy * pp.sh + ky) - i32(pp.ph);
        if (iy < 0 || iy >= i32(pp.h)) {
            continue;
        }
        for (var kx = 0u; kx < pp.kw; kx++) {
            let ix = i32(ox * pp.sw + kx) - i32(pp.pw);
            if (ix < 0 || ix >= i32(pp.w)) {
                continue;
            }
            m = max(m, px[(c * pp.h + u32(iy)) * pp.w + u32(ix)]);
        }
    }
    py[i] = m;
}

// ── Global average pooling: one workgroup per channel, summed together ──────

struct GapP { c: u32, n: u32, _a: u32, _b: u32 }

@group(0) @binding(0) var<uniform> gp: GapP;
@group(0) @binding(1) var<storage, read> gx: array<f32>;
@group(0) @binding(2) var<storage, read_write> gy: array<f32>;

var<workgroup> gsum: array<f32, 64>;

@compute @workgroup_size(64)
fn gap(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) li: u32) {
    let c = wg.x;
    var s = 0.0;
    for (var i = li; i < gp.n; i += 64u) {
        s += gx[c * gp.n + i];
    }
    gsum[li] = s;
    workgroupBarrier();
    for (var span = 32u; span > 0u; span >>= 1u) {
        if (li < span) {
            gsum[li] += gsum[li + span];
        }
        workgroupBarrier();
    }
    if (li == 0u) {
        gy[c] = gsum[0] / f32(gp.n);
    }
}

// ── Elementwise a (op) b with broadcasting, and ReLU ────────────────────────

struct BinP {
    shape: array<vec4<u32>, 2>,
    sa: array<vec4<u32>, 2>,
    sb: array<vec4<u32>, 2>,
    rank: u32, kind: u32, total: u32, _a: u32,
}

@group(0) @binding(0) var<uniform> bp: BinP;
@group(0) @binding(1) var<storage, read> ba: array<f32>;
@group(0) @binding(2) var<storage, read> bb: array<f32>;
@group(0) @binding(3) var<storage, read_write> by: array<f32>;

fn at8(v: array<vec4<u32>, 2>, i: u32) -> u32 {
    return compu(v[i / 4u], i);
}

@compute @workgroup_size(64)
fn binary(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x + id.y * 65535u * 64u;
    if (i >= bp.total) {
        return;
    }
    var rest = i;
    var ia = 0u;
    var ib = 0u;
    for (var d = i32(bp.rank) - 1; d >= 0; d--) {
        let n = at8(bp.shape, u32(d));
        let k = rest % n;
        rest = rest / n;
        ia += k * at8(bp.sa, u32(d));
        ib += k * at8(bp.sb, u32(d));
    }
    let p = ba[ia];
    let q = bb[ib];
    var r: f32;
    switch (bp.kind) {
        case 0u: { r = p + q; }
        case 1u: { r = p - q; }
        case 2u: { r = p * q; }
        case 3u: { r = p / q; }
        default: { r = max(p, 0.0); } // ReLU (b unused)
    }
    by[i] = r;
}

// ── Concat: copies one input into its place in the output ───────────────────

struct CatP { outer: u32, block: u32, out_block: u32, offset: u32 }

@group(0) @binding(0) var<uniform> qp: CatP;
@group(0) @binding(1) var<storage, read> qx: array<f32>;
@group(0) @binding(2) var<storage, read_write> qy: array<f32>;

@compute @workgroup_size(64)
fn concat(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x + id.y * 65535u * 64u;
    if (i >= qp.outer * qp.block) {
        return;
    }
    let o = i / qp.block;
    let j = i % qp.block;
    qy[o * qp.out_block + qp.offset + j] = qx[i];
}

// ── Gemm: one workgroup per output number, its sum split across 64 threads ──

struct GemmP {
    m: u32, n: u32, k: u32, flags: u32,
    alpha: f32, beta: f32, c0: u32, c1: u32,
}

@group(0) @binding(0) var<uniform> mp: GemmP;
@group(0) @binding(1) var<storage, read> ma: array<f32>;
@group(0) @binding(2) var<storage, read> mb: array<f32>;
@group(0) @binding(3) var<storage, read> mc: array<f32>;
@group(0) @binding(4) var<storage, read_write> my: array<f32>;

const TRANS_A: u32 = 1u;
const TRANS_B: u32 = 2u;
const HAS_C: u32 = 4u;
const GEMM_RELU: u32 = 8u;

var<workgroup> msum: array<f32, 64>;

@compute @workgroup_size(64)
fn gemm(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) li: u32) {
    let j = wg.x;
    let i = wg.y;
    var s = 0.0;
    for (var t = li; t < mp.k; t += 64u) {
        var a: f32;
        var b: f32;
        if ((mp.flags & TRANS_A) != 0u) {
            a = ma[t * mp.m + i];
        } else {
            a = ma[i * mp.k + t];
        }
        if ((mp.flags & TRANS_B) != 0u) {
            b = mb[j * mp.k + t];
        } else {
            b = mb[t * mp.n + j];
        }
        s += a * b;
    }
    msum[li] = s;
    workgroupBarrier();
    for (var span = 32u; span > 0u; span >>= 1u) {
        if (li < span) {
            msum[li] += msum[li + span];
        }
        workgroupBarrier();
    }
    if (li == 0u) {
        var r = mp.alpha * msum[0];
        if ((mp.flags & HAS_C) != 0u) {
            r += mp.beta * mc[i * mp.c0 + j * mp.c1];
        }
        if ((mp.flags & GEMM_RELU) != 0u) {
            r = max(r, 0.0);
        }
        my[i * mp.n + j] = r;
    }
}

// The same for constant weights, packed when loaded as [output][inputs in fours] (padded with
// zeros), so each thread reads four weights at once.
@group(0) @binding(2) var<storage, read> mb4: array<vec4<f32>>;

fn gemm_a(i: u32, t: u32) -> f32 {
    if (t >= mp.k) {
        return 0.0;
    }
    if ((mp.flags & TRANS_A) != 0u) {
        return ma[t * mp.m + i];
    }
    return ma[i * mp.k + t];
}

@compute @workgroup_size(64)
fn gemm4(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) li: u32) {
    let j = wg.x;
    let i = wg.y;
    let k4 = (mp.k + 3u) / 4u;
    var s = vec4<f32>(0.0);
    for (var t = li; t < k4; t += 64u) {
        let a = vec4<f32>(gemm_a(i, t * 4u), gemm_a(i, t * 4u + 1u), gemm_a(i, t * 4u + 2u), gemm_a(i, t * 4u + 3u));
        s += a * mb4[j * k4 + t];
    }
    msum[li] = s.x + s.y + s.z + s.w;
    workgroupBarrier();
    for (var span = 32u; span > 0u; span >>= 1u) {
        if (li < span) {
            msum[li] += msum[li + span];
        }
        workgroupBarrier();
    }
    if (li == 0u) {
        var r = mp.alpha * msum[0];
        if ((mp.flags & HAS_C) != 0u) {
            r += mp.beta * mc[i * mp.c0 + j * mp.c1];
        }
        if ((mp.flags & GEMM_RELU) != 0u) {
            r = max(r, 0.0);
        }
        my[i * mp.n + j] = r;
    }
}

// ── 3x3 convolutions the Winograd way, F(2x2, 3x3) ──────────────────────────
// For 3x3 convolutions with stride 1 and padding 1: each 2x2 block of outputs ("tile") is made
// from a 4x4 patch of inputs with 16 multiplications per input channel instead of 36. Three
// calls: wino_in turns each patch into 16 numbers, wino_big multiplies them by the weights
// (turned the same way when loaded) as 16 products side by side, and wino_out turns each tile's
// 16 sums back into its 2x2 outputs, with the bias, shortcut and ReLU. They use the
// convolution's parameters and buffers; tiles are numbered across both pictures, like pixels.

// How many tiles picture `k` has.
fn wtiles(k: u32) -> u32 {
    if (k >= cp.images) {
        return 0u;
    }
    return ((cp.im[k].oh + 1u) / 2u) * ((cp.im[k].ow + 1u) / 2u);
}

// Which picture tile `t` is in, and its number within that picture.
fn wpic(t: u32) -> vec2<u32> {
    let first = wtiles(0u);
    if (t < first) {
        return vec2<u32>(0u, t);
    }
    return vec2<u32>(1u, t - first);
}

fn wrow(im: Img, c: u32, y: i32, x0: i32) -> vec4<f32> {
    var r = vec4<f32>(0.0);
    if (y < 0 || y >= i32(im.h)) {
        return r;
    }
    let base = im.x + (c * im.h + u32(y)) * im.w;
    // Fixed components only: a vector indexed by a variable miscompiles on some drivers.
    let x = vec4<i32>(x0, x0 + 1, x0 + 2, x0 + 3);
    let at = vec4<u32>(clamp(x, vec4<i32>(0), vec4<i32>(i32(im.w) - 1)));
    let inside = x >= vec4<i32>(0) & x < vec4<i32>(i32(im.w));
    r = select(r, vec4<f32>(cx[base + at.x], cx[base + at.y], cx[base + at.z], cx[base + at.w]), inside);
    return r;
}

// B^T d B on one 4x4 patch's rows, as columns of the result's rows.
fn wcols(r: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(r.x - r.z, r.y + r.z, r.z - r.y, r.y - r.w);
}

// One thread per input channel and tile: writes V[ξ][c][tile].
@compute @workgroup_size(64)
fn wino_in(@builtin(global_invocation_id) id: vec3<u32>) {
    let tiles = wtiles(0u) + wtiles(1u);
    let i = id.x + id.y * 65535u * 64u;
    if (i >= cp.c * tiles) {
        return;
    }
    let c = i / tiles;
    let t = i % tiles;
    let at = wpic(t);
    let im = cp.im[at.x];
    let tw = (im.ow + 1u) / 2u;
    let y0 = i32((at.y / tw) * 2u) - 1;
    let x0 = i32((at.y % tw) * 2u) - 1;
    let d0 = wrow(im, c, y0, x0);
    let d1 = wrow(im, c, y0 + 1, x0);
    let d2 = wrow(im, c, y0 + 2, x0);
    let d3 = wrow(im, c, y0 + 3, x0);
    var v: array<vec4<f32>, 4>;
    v[0] = wcols(d0 - d2);
    v[1] = wcols(d1 + d2);
    v[2] = wcols(d2 - d1);
    v[3] = wcols(d1 - d3);
    let step = cp.c * tiles;
    for (var a = 0u; a < 4u; a++) {
        let va = v[a];
        let at = a * 4u * step + c * tiles + t;
        cy[at] = va.x;
        cy[at + step] = va.y;
        cy[at + 2u * step] = va.z;
        cy[at + 3u * step] = va.w;
    }
}

// One thread per output channel and tile: A^T M A, then bias, shortcut and ReLU.
@compute @workgroup_size(64)
fn wino_out(@builtin(global_invocation_id) id: vec3<u32>) {
    let tiles = wtiles(0u) + wtiles(1u);
    // Each workgroup takes 8 channels of 8 tiles, so both its reads (channels side by side) and
    // its writes (tiles side by side) come in runs.
    let i = id.x + id.y * 65535u * 64u;
    let wgi = i / 64u;
    let li = i % 64u;
    let og = (cp.oc + 7u) / 8u;
    let o = (wgi % og) * 8u + li % 8u;
    let t = (wgi / og) * 8u + li / 8u;
    if (o >= cp.oc || t >= tiles) {
        return;
    }
    let step = cp.oc * tiles;
    var m: array<vec4<f32>, 4>;
    for (var a = 0u; a < 4u; a++) {
        let at = a * 4u * step + t * cp.oc + o;
        m[a] = vec4<f32>(cx[at], cx[at + step], cx[at + 2u * step], cx[at + 3u * step]);
    }
    // A^T M: two rows; then times A: two columns each.
    let r0 = m[0] + m[1] + m[2];
    let r1 = m[1] - m[2] - m[3];
    let out = array<vec2<f32>, 2>(
        vec2<f32>(r0.x + r0.y + r0.z, r0.y - r0.z - r0.w),
        vec2<f32>(r1.x + r1.y + r1.z, r1.y - r1.z - r1.w),
    );
    let at = wpic(t);
    let im = cp.im[at.x];
    let tw = (im.ow + 1u) / 2u;
    let oy0 = (at.y / tw) * 2u;
    let ox0 = (at.y % tw) * 2u;
    let bias = comp(cb[o / 4u], o);
    for (var dy = 0u; dy < 2u; dy++) {
        for (var dx = 0u; dx < 2u; dx++) {
            let oy = oy0 + dy;
            let ox = ox0 + dx;
            if (oy < im.oh && ox < im.ow) {
                let k = (o * im.oh + oy) * im.ow + ox;
                let row = out[dy];
                var v = select(row.x, row.y, dx == 1u) + bias;
                if ((cp.flags & RESIDUAL) != 0u) {
                    v += cr[im.r + k];
                }
                if ((cp.flags & RELU) != 0u) {
                    v = max(v, 0.0);
                }
                cy[im.y + k] = v;
            }
        }
    }
}

// The 16 products: M[ξ][tile][o] = sum over c of U[ξ][o][c] V[ξ][c][tile], ξ = wg.z, in tiles
// of 64 tiles by 64 channels as conv_big. Weights are packed [ξ][group of 8][c][8]. Sums are
// kept with channels side by side, so a thread's four channels are one write.
@group(0) @binding(5) var<storage, read_write> cy4: array<vec4<f32>>;

fn fetch_wino_big(k: u32, xi: u32, tiles: u32, t0: u32, lg: u32, half: u32) -> BigIn {
    var r = BigIn(vec4<f32>(0.0), vec4<f32>(0.0));
    if (k < cp.c) {
        let base = (xi * cp.c + k) * tiles;
        var xs: array<f32, 4>;
        for (var j = 0u; j < 4u; j++) {
            let t = t0 + j;
            xs[j] = select(0.0, cx[base + min(t, tiles - 1u)], t < tiles);
        }
        r.x = vec4<f32>(xs[0], xs[1], xs[2], xs[3]);
        if (lg < cp.groups) {
            r.w = cw[((xi * cp.groups + lg) * cp.c + k) * 2u + half];
        }
    }
    return r;
}

@compute @workgroup_size(256)
fn wino_big(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) li: u32) {
    let tiles = wtiles(0u) + wtiles(1u);
    let xi = wg.z;
    let px0 = wg.x * 64u;
    let g0 = wg.y * 8u;
    let lk = li / 16u;
    let lq = li % 16u;
    let lg = g0 + lq / 2u;
    var a0 = vec4<f32>(0.0);
    var a1 = vec4<f32>(0.0);
    var a2 = vec4<f32>(0.0);
    var a3 = vec4<f32>(0.0);
    var t = fetch_wino_big(lk, xi, tiles, px0 + lq * 4u, lg, lq % 2u);
    var half = 0u;
    for (var k0 = 0u; k0 < cp.c; k0 += 16u) {
        big_x[half + lk * 16u + lq] = t.x;
        big_w[half + lk * 16u + lq] = t.w;
        workgroupBarrier();
        t = fetch_wino_big(k0 + 16u + lk, xi, tiles, px0 + lq * 4u, lg, lq % 2u);
        for (var kk = 0u; kk < 16u; kk++) {
            let x = big_x[half + kk * 16u + lq];
            let w = big_w[half + kk * 16u + lk];
            a0 += x.x * w;
            a1 += x.y * w;
            a2 += x.z * w;
            a3 += x.w * w;
        }
        half = 256u - half;
    }
    let ob = g0 * 8u + lk * 4u;
    if (ob >= cp.oc) {
        return;
    }
    let p = px0 + lq * 4u;
    let oc4 = cp.oc / 4u;
    let at = (xi * tiles + p) * oc4 + ob / 4u;
    if (p < tiles) { cy4[at] = a0; }
    if (p + 1u < tiles) { cy4[at + oc4] = a1; }
    if (p + 2u < tiles) { cy4[at + 2u * oc4] = a2; }
    if (p + 3u < tiles) { cy4[at + 3u * oc4] = a3; }
}

// ── Pictures as bytes ───────────────────────────────────────────────────────
// A picture sent as its bytes (red, green, blue for each pixel, a quarter the size of its
// numbers) is turned into the network's input here: each color's plane, each byte / 255.

struct UnpackP { pixels: u32, colors: u32, _a: u32, _b: u32 }

@group(0) @binding(0) var<uniform> up: UnpackP;
@group(0) @binding(1) var<storage, read> ub: array<u32>;
@group(0) @binding(2) var<storage, read_write> uo: array<f32>;

@compute @workgroup_size(64)
fn unpack(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x + id.y * 65535u * 64u;
    if (i >= up.pixels * up.colors) {
        return;
    }
    let b = (i % up.pixels) * up.colors + i / up.pixels;
    uo[i] = f32((ub[b / 4u] >> ((b % 4u) * 8u)) & 255u) / 255.0;
}

// ── Joins of joins, as one ──────────────────────────────────────────────────
// Concats along their first dimension that feed one another make one list of up to six parts:
// this writes the whole list at once, each part from its own buffer.

struct GatherP { n: u32, parts: u32, _a: u32, _b: u32, ends: array<vec4<u32>, 2> }

@group(0) @binding(0) var<uniform> jp: GatherP;
@group(0) @binding(1) var<storage, read> j0: array<f32>;
@group(0) @binding(2) var<storage, read> j1: array<f32>;
@group(0) @binding(3) var<storage, read> j2: array<f32>;
@group(0) @binding(4) var<storage, read> j3: array<f32>;
@group(0) @binding(5) var<storage, read> j4: array<f32>;
@group(0) @binding(6) var<storage, read> j5: array<f32>;
@group(0) @binding(7) var<storage, read_write> jy: array<f32>;

fn gend(k: u32) -> u32 {
    return compu(jp.ends[k / 4u], k);
}

@compute @workgroup_size(64)
fn gather(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x + id.y * 65535u * 64u;
    if (i >= jp.n) {
        return;
    }
    var k = 0u;
    while (k + 1u < jp.parts && i >= gend(k)) {
        k++;
    }
    let j = i - select(0u, gend(k - 1u), k > 0u);
    var v: f32;
    switch k {
        case 0u: { v = j0[j]; }
        case 1u: { v = j1[j]; }
        case 2u: { v = j2[j]; }
        case 3u: { v = j3[j]; }
        case 4u: { v = j4[j]; }
        default: { v = j5[j]; }
    }
    jy[i] = v;
}
