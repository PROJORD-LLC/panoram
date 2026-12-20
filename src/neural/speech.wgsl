// Whisper on the graphics card. Weights are stored at half precision (Whisper's own precision, so
// nothing is lost) and widened to 32-bit as they are read; all arithmetic is 32-bit.
//
// Every kernel takes the same parameter block; what each field means is written at the kernel.

struct P {
    m: u32, n: u32, k: u32, batch: u32,
    a_off: u32, a_bs: u32, a_ms: u32, a_ks: u32,
    b_off: u32, b_bs: u32, b_ks: u32, b_ns: u32,
    c_off: u32, c_bs: u32, c_ms: u32, c_ns: u32,
    bias_off: u32, flags: u32, bh: u32, extra: u32,
    scale: f32, eps: f32, splits: u32, pad1: u32,
}

const BIAS: u32 = 1u;
const GELU_ERF: u32 = 2u;
const GELU_TANH: u32 = 4u;
const ACCUMULATE: u32 = 8u;
const CAUSAL: u32 = 16u;

@group(0) @binding(0) var<storage, read> xa: array<f32>;
@group(0) @binding(1) var<storage, read> wh: array<u32>;
@group(0) @binding(2) var<storage, read> bf: array<f32>;
@group(0) @binding(3) var<storage, read> bias: array<f32>;
@group(0) @binding(4) var<storage, read_write> out: array<f32>;
@group(0) @binding(5) var<uniform> p: P;

// A half's exact value, decoded with integer arithmetic rather than unpack2x16float, which
// may turn the smallest halves (about 1% of Whisper's weights) into 0 on some cards.
fn h2f(h: u32) -> f32 {
    let e = (h >> 10u) & 31u;
    let m = h & 1023u;
    let mag = select(bitcast<f32>(((e + 112u) << 23u) | (m << 13u)), f32(m) * 5.9604644775390625e-8, e == 0u);
    return select(mag, -mag, (h & 0x8000u) != 0u);
}

fn halves(w: u32) -> vec2<f32> {
    return vec2<f32>(h2f(w & 0xffffu), h2f(w >> 16u));
}

fn half_at(i: u32) -> f32 {
    let w = wh[i >> 1u];
    return h2f(select(w & 0xffffu, w >> 16u, (i & 1u) == 1u));
}

// erf to within 1.5e-7 (Abramowitz and Stegun 7.1.26), for the exact GELU Whisper was trained with.
fn erf(x: f32) -> f32 {
    let a = abs(x);
    let t = 1.0 / (1.0 + 0.3275911 * a);
    let y = 1.0 - (((((1.061405429 * t - 1.453152027) * t) + 1.421413741) * t - 0.284496736) * t + 0.254829592) * t * exp(-a * a);
    return select(y, -y, x < 0.0);
}

fn finish(v: f32) -> f32 {
    var r = v;
    if ((p.flags & GELU_ERF) != 0u) {
        r = 0.5 * r * (1.0 + erf(r * 0.70710678118654752));
    } else if ((p.flags & GELU_TANH) != 0u) {
        let u = clamp(0.7978845608028654 * (r + 0.044715 * r * r * r), -15.0, 15.0);
        r = 0.5 * r * (1.0 + tanh(u));
    }
    return r;
}

// C[b][m][n] (+)= finish(scale * sum_k A[b][m][k] * B[b][k][n] + bias[n]).
// A, B and C are addressed through offsets and strides (batch, row, column), so the same kernel
// does the layers (B = half-precision weights [n][k], bh = 1) and the attention products (B in
// 32-bit, bh = 0). 64 x 64 outputs a workgroup, 4 x 4 a thread, neighbouring threads on
// neighbouring columns. Each step's numbers are fetched while the last step's are multiplied,
// into the other half of the workgroup's memory (one barrier a step).
// With splits > 1 (one batch only), workgroup z adds up only its share of k and writes the plain
// sum to out[(z * m + row) * n + column]; mm_sum adds the shares and finishes.
// [2 halves x 16 k][16 groups of 4 rows / columns]
var<workgroup> ta: array<vec4<f32>, 512>;
var<workgroup> tb: array<vec4<f32>, 512>;

struct Fetched {
    a: vec4<f32>,
    b: vec4<f32>,
}

// A's share of a step: this thread's 4 rows (4 * (li / 16) ..) at k = li % 16, so 16 threads
// read 16 neighbouring numbers of a row.
fn fetch_a(li: u32, k0: u32, kend: u32, m0: u32, abase: u32) -> vec4<f32> {
    return load_a(k0 + li % 16u, m0 + (li / 16u) * 4u, kend, abase);
}

// A's rows m .. m + 3 at k (zeros past the ends).
fn load_a(k: u32, m: u32, kend: u32, abase: u32) -> vec4<f32> {
    var v = vec4<f32>(0.0);
    if (k < kend) {
        let at = abase + k * p.a_ks;
        if (m < p.m) { v.x = xa[at + m * p.a_ms]; }
        if (m + 1u < p.m) { v.y = xa[at + (m + 1u) * p.a_ms]; }
        if (m + 2u < p.m) { v.z = xa[at + (m + 2u) * p.a_ms]; }
        if (m + 3u < p.m) { v.w = xa[at + (m + 3u) * p.a_ms]; }
    }
    return v;
}

fn b_at(at: u32) -> f32 {
    if (p.bh == 1u) {
        return half_at(at);
    }
    return bf[at];
}

// Where this thread's share of B goes: (k within the step, group of 4 columns). k fastest when
// B's k is contiguous (weights, keys), else the column groups (values).
fn b_slot(li: u32) -> vec2<u32> {
    if (p.b_ns == 1u) {
        return vec2<u32>(li / 16u, li % 16u);
    }
    return vec2<u32>(li % 16u, li / 16u);
}

fn fetch_b(li: u32, k0: u32, kend: u32, n0: u32, bbase: u32) -> vec4<f32> {
    let slot = b_slot(li);
    return load_b(k0 + slot.x, n0 + slot.y * 4u, kend, bbase);
}

// B's columns n .. n + 3 at k (zeros past the ends).
fn load_b(k: u32, n: u32, kend: u32, bbase: u32) -> vec4<f32> {
    var v = vec4<f32>(0.0);
    if (k < kend) {
        let at = bbase + k * p.b_ks + n * p.b_ns;
        if (n < p.n) { v.x = b_at(at); }
        if (n + 1u < p.n) { v.y = b_at(at + p.b_ns); }
        if (n + 2u < p.n) { v.z = b_at(at + 2u * p.b_ns); }
        if (n + 3u < p.n) { v.w = b_at(at + 3u * p.b_ns); }
    }
    return v;
}

fn fetch(li: u32, k0: u32, kend: u32, m0: u32, n0: u32, abase: u32, bbase: u32) -> Fetched {
    return Fetched(fetch_a(li, k0, kend, m0, abase), fetch_b(li, k0, kend, n0, bbase));
}

fn store(m: u32, n: u32, b: u32, acc: f32) {
    if (m >= p.m || n >= p.n) {
        return;
    }
    var v = acc * p.scale;
    if ((p.flags & BIAS) != 0u) {
        v += bias[p.bias_off + n];
    }
    v = finish(v);
    let at = p.c_off + b * p.c_bs + m * p.c_ms + n * p.c_ns;
    if ((p.flags & ACCUMULATE) != 0u) {
        out[at] = out[at] + v;
    } else {
        out[at] = v;
    }
}

fn store_part(m: u32, n: u32, z: u32, acc: f32) {
    if (m < p.m && n < p.n) {
        out[(z * p.m + m) * p.n + n] = acc;
    }
}

fn store4(m: u32, n0: u32, z: u32, acc: vec4<f32>) {
    if (p.splits > 1u) {
        store_part(m, n0, z, acc.x);
        store_part(m, n0 + 1u, z, acc.y);
        store_part(m, n0 + 2u, z, acc.z);
        store_part(m, n0 + 3u, z, acc.w);
        return;
    }
    store(m, n0, z, acc.x);
    store(m, n0 + 1u, z, acc.y);
    store(m, n0 + 2u, z, acc.z);
    store(m, n0 + 3u, z, acc.w);
}

@compute @workgroup_size(256)
fn mm(@builtin(local_invocation_index) li: u32, @builtin(workgroup_id) wg: vec3<u32>) {
    let n0 = wg.x * 64u;
    let m0 = wg.y * 64u;
    let z = wg.z;
    let tx = li % 16u;
    let ty = li / 16u;
    // Rows 4 ty .. 4 ty + 3, columns 4 tx .. 4 tx + 3: one vector per row.
    var a0 = vec4<f32>(0.0);
    var a1 = vec4<f32>(0.0);
    var a2 = vec4<f32>(0.0);
    var a3 = vec4<f32>(0.0);
    var b = z;
    var kbeg = 0u;
    var kend = p.k;
    if (p.splits > 1u) {
        b = 0u;
        let slice = ((p.k + p.splits - 1u) / p.splits + 15u) / 16u * 16u;
        kbeg = z * slice;
        kend = min(p.k, kbeg + slice);
    }
    let abase = p.a_off + b * p.a_bs;
    let bbase = p.b_off + b * p.b_bs;
    let slot = b_slot(li);
    var t = fetch(li, kbeg, kend, m0, n0, abase, bbase);
    var h = 0u;
    for (var k0 = kbeg; k0 < kend; k0 += 16u) {
        ta[(h + li % 16u) * 16u + li / 16u] = t.a;
        tb[(h + slot.x) * 16u + slot.y] = t.b;
        workgroupBarrier();
        t = fetch(li, k0 + 16u, kend, m0, n0, abase, bbase);
        for (var kk = h; kk < h + 16u; kk++) {
            let av = ta[kk * 16u + ty];
            let bv = tb[kk * 16u + tx];
            a0 = fma(vec4<f32>(av.x), bv, a0);
            a1 = fma(vec4<f32>(av.y), bv, a1);
            a2 = fma(vec4<f32>(av.z), bv, a2);
            a3 = fma(vec4<f32>(av.w), bv, a3);
        }
        h = 16u - h;
    }
    let mr = m0 + ty * 4u;
    let nc = n0 + tx * 4u;
    store4(mr, nc, z, a0);
    store4(mr + 1u, nc, z, a1);
    store4(mr + 2u, nc, z, a2);
    store4(mr + 3u, nc, z, a3);
}

// mm with 128 x 128 outputs a workgroup and 8 x 8 a thread (rows 4 ty.. and 64 + 4 ty..,
// columns likewise), steps of 8 along k: four times the arithmetic per read of workgroup memory,
// for big products (the 30-second window). Same parameters, splits and memory as mm:
// ta / tb are [2 halves x 8 k][32 groups of 4 rows / columns].
@compute @workgroup_size(256)
fn mm_big(@builtin(local_invocation_index) li: u32, @builtin(workgroup_id) wg: vec3<u32>) {
    let n0 = wg.x * 128u;
    let m0 = wg.y * 128u;
    let z = wg.z;
    let tx = li % 16u;
    let ty = li / 16u;
    var c0 = vec4<f32>(0.0);
    var c1 = vec4<f32>(0.0);
    var c2 = vec4<f32>(0.0);
    var c3 = vec4<f32>(0.0);
    var c4 = vec4<f32>(0.0);
    var c5 = vec4<f32>(0.0);
    var c6 = vec4<f32>(0.0);
    var c7 = vec4<f32>(0.0);
    var d0 = vec4<f32>(0.0);
    var d1 = vec4<f32>(0.0);
    var d2 = vec4<f32>(0.0);
    var d3 = vec4<f32>(0.0);
    var d4 = vec4<f32>(0.0);
    var d5 = vec4<f32>(0.0);
    var d6 = vec4<f32>(0.0);
    var d7 = vec4<f32>(0.0);
    var b = z;
    var kbeg = 0u;
    var kend = p.k;
    if (p.splits > 1u) {
        b = 0u;
        let slice = ((p.k + p.splits - 1u) / p.splits + 15u) / 16u * 16u;
        kbeg = z * slice;
        kend = min(p.k, kbeg + slice);
    }
    let abase = p.a_off + b * p.a_bs;
    let bbase = p.b_off + b * p.b_bs;
    // This thread's share of each step: A's 4 rows of group li / 8 at k = li % 8 (8 threads
    // read 8 neighbouring numbers of a row); B's group of 4 columns and k, k fastest when B's
    // k is contiguous (weights, keys), else the column groups (values).
    let ka = li % 8u;
    let ga = li / 8u;
    var kb = li % 8u;
    var gb = li / 8u;
    if (p.b_ns == 1u) {
        kb = li / 32u;
        gb = li % 32u;
    }
    var fa = load_a(kbeg + ka, m0 + ga * 4u, kend, abase);
    var fb = load_b(kbeg + kb, n0 + gb * 4u, kend, bbase);
    var h = 0u;
    for (var k0 = kbeg; k0 < kend; k0 += 8u) {
        ta[(h + ka) * 32u + ga] = fa;
        tb[(h + kb) * 32u + gb] = fb;
        workgroupBarrier();
        fa = load_a(k0 + 8u + ka, m0 + ga * 4u, kend, abase);
        fb = load_b(k0 + 8u + kb, n0 + gb * 4u, kend, bbase);
        for (var kk = h; kk < h + 8u; kk++) {
            let a0 = ta[kk * 32u + ty];
            let a1 = ta[kk * 32u + 16u + ty];
            let b0 = tb[kk * 32u + tx];
            let b1 = tb[kk * 32u + 16u + tx];
            c0 = fma(vec4<f32>(a0.x), b0, c0);
            c1 = fma(vec4<f32>(a0.y), b0, c1);
            c2 = fma(vec4<f32>(a0.z), b0, c2);
            c3 = fma(vec4<f32>(a0.w), b0, c3);
            c4 = fma(vec4<f32>(a1.x), b0, c4);
            c5 = fma(vec4<f32>(a1.y), b0, c5);
            c6 = fma(vec4<f32>(a1.z), b0, c6);
            c7 = fma(vec4<f32>(a1.w), b0, c7);
            d0 = fma(vec4<f32>(a0.x), b1, d0);
            d1 = fma(vec4<f32>(a0.y), b1, d1);
            d2 = fma(vec4<f32>(a0.z), b1, d2);
            d3 = fma(vec4<f32>(a0.w), b1, d3);
            d4 = fma(vec4<f32>(a1.x), b1, d4);
            d5 = fma(vec4<f32>(a1.y), b1, d5);
            d6 = fma(vec4<f32>(a1.z), b1, d6);
            d7 = fma(vec4<f32>(a1.w), b1, d7);
        }
        h = 8u - h;
    }
    let r0 = m0 + ty * 4u;
    let r1 = m0 + 64u + ty * 4u;
    let q0 = n0 + tx * 4u;
    let q1 = n0 + 64u + tx * 4u;
    store4(r0, q0, z, c0);
    store4(r0 + 1u, q0, z, c1);
    store4(r0 + 2u, q0, z, c2);
    store4(r0 + 3u, q0, z, c3);
    store4(r1, q0, z, c4);
    store4(r1 + 1u, q0, z, c5);
    store4(r1 + 2u, q0, z, c6);
    store4(r1 + 3u, q0, z, c7);
    store4(r0, q1, z, d0);
    store4(r0 + 1u, q1, z, d1);
    store4(r0 + 2u, q1, z, d2);
    store4(r0 + 3u, q1, z, d3);
    store4(r1, q1, z, d4);
    store4(r1 + 1u, q1, z, d5);
    store4(r1 + 2u, q1, z, d6);
    store4(r1 + 3u, q1, z, d7);
}

// Adds mm's split shares (read through xa) and finishes like mm: one thread an output.
@compute @workgroup_size(64)
fn mm_sum(@builtin(global_invocation_id) gid: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>) {
    let i = gid.x + gid.y * nw.x * 64u;
    if (i >= p.m * p.n) {
        return;
    }
    var v = 0.0;
    for (var z = 0u; z < p.splits; z++) {
        v += xa[z * p.m * p.n + i];
    }
    store(i / p.n, i % p.n, 0u, v);
}

// Attention for one query row and one head, all in the workgroup: scores against `n` keys,
// softmax, and the weighted sum of the values. Workgroup (row, head). Query at
// xa[a_off + row * a_ms + head * k], keys in bf and values in bias at b_off + key * b_ns +
// head * k, result to out[c_off + row * c_ms + head * k]. With CAUSAL, row r sees keys up to
// extra + r. k (the head's width) is at most 64; n at most 1536.
var<workgroup> att_q: array<f32, 64>;
var<workgroup> att_s: array<f32, 1536>;
var<workgroup> att_r: array<f32, 256>;

fn att_reduce(li: u32, v: f32, take_max: bool) -> f32 {
    att_r[li] = v;
    workgroupBarrier();
    for (var s = 128u; s > 0u; s >>= 1u) {
        if (li < s) {
            if (take_max) {
                att_r[li] = max(att_r[li], att_r[li + s]);
            } else {
                att_r[li] += att_r[li + s];
            }
        }
        workgroupBarrier();
    }
    let r = att_r[0];
    workgroupBarrier();
    return r;
}

@compute @workgroup_size(256)
fn attend(@builtin(local_invocation_index) li: u32, @builtin(workgroup_id) wg: vec3<u32>) {
    let row = wg.x;
    let head = wg.y;
    let z = wg.z;
    let d = p.k;
    if (li < d) {
        att_q[li] = xa[p.a_off + row * p.a_ms + head * d + li];
    }
    workgroupBarrier();
    var last = p.n;
    if ((p.flags & CAUSAL) != 0u) {
        last = min(p.n, p.extra + row + 1u);
    }
    // With splits, this workgroup takes one share of the keys.
    var first = 0u;
    if (p.splits > 1u) {
        let share = (p.n + p.splits - 1u) / p.splits;
        first = min(last, z * share);
        last = min(last, first + share);
    }
    var mx = -3.4e38;
    for (var j = first + li; j < last; j += 256u) {
        let kb = p.b_off + j * p.b_ns + head * d;
        var s0 = 0.0;
        var s1 = 0.0;
        for (var i = 0u; i < d; i += 8u) {
            s0 += dot(vec4<f32>(att_q[i], att_q[i + 1u], att_q[i + 2u], att_q[i + 3u]), vec4<f32>(bf[kb + i], bf[kb + i + 1u], bf[kb + i + 2u], bf[kb + i + 3u]));
            s1 += dot(vec4<f32>(att_q[i + 4u], att_q[i + 5u], att_q[i + 6u], att_q[i + 7u]), vec4<f32>(bf[kb + i + 4u], bf[kb + i + 5u], bf[kb + i + 6u], bf[kb + i + 7u]));
        }
        let s = (s0 + s1) * p.scale;
        att_s[j - first] = s;
        mx = max(mx, s);
    }
    let top = att_reduce(li, mx, true);
    var sum = 0.0;
    for (var j = first + li; j < last; j += 256u) {
        let e = exp(att_s[j - first] - top);
        att_s[j - first] = e;
        sum += e;
    }
    let total = att_reduce(li, sum, false);
    // Weighted sum: thread (dimension li % 64, key group li / 64), two keys at a time.
    let dim = li % 64u;
    let grp = li / 64u;
    var acc0 = 0.0;
    var acc1 = 0.0;
    if (dim < d) {
        let vb = p.b_off + head * d + dim;
        var j = first + grp;
        for (; j + 4u < last; j += 8u) {
            acc0 += att_s[j - first] * bias[vb + j * p.b_ns];
            acc1 += att_s[j + 4u - first] * bias[vb + (j + 4u) * p.b_ns];
        }
        if (j < last) {
            acc0 += att_s[j - first] * bias[vb + j * p.b_ns];
        }
    }
    att_r[li] = acc0 + acc1;
    workgroupBarrier();
    if (li < 64u && dim < d) {
        let v = att_r[li] + att_r[li + 64u] + att_r[li + 128u] + att_r[li + 192u];
        if (p.splits > 1u) {
            // This share's maximum, sum and unnormalised result, for attend_sum.
            let base = ((row * p.batch + head) * p.splits + z) * (d + 2u);
            if (li == 0u) {
                out[base] = top;
                out[base + 1u] = total;
            }
            out[base + 2u + dim] = v;
        } else {
            out[p.c_off + row * p.c_ms + head * d + dim] = v / total;
        }
    }
}

// Joins attend's shares (read through xa): workgroup (row, head), one thread a dimension.
@compute @workgroup_size(64)
fn attend_sum(@builtin(local_invocation_index) li: u32, @builtin(workgroup_id) wg: vec3<u32>) {
    let row = wg.x;
    let head = wg.y;
    let d = p.k;
    if (li >= d) {
        return;
    }
    let base = (row * p.batch + head) * p.splits * (d + 2u);
    var top = -3.4e38;
    for (var z = 0u; z < p.splits; z++) {
        top = max(top, xa[base + z * (d + 2u)]);
    }
    var total = 0.0;
    var v = 0.0;
    for (var z = 0u; z < p.splits; z++) {
        let at = base + z * (d + 2u);
        let f = exp(xa[at] - top);
        total += xa[at + 1u] * f;
        v += xa[at + 2u + li] * f;
    }
    out[p.c_off + row * p.c_ms + head * d + li] = v / total;
}

// Attention for many queries (the encoder) without a score table: workgroup (block of 64
// queries, head), one thread a query, its query and running result held in registers. Keys and
// values come through workgroup memory 32 at a time; the softmax is kept as it goes (the
// running maximum, and the sum, rescaled whenever the maximum rises). Heads are 64 wide.
// Queries xa, keys bf, values bias, all [n][a_ms] with the head at head * 64; result to
// out[row * c_ms + head * 64]. m = queries, n = keys.
var<workgroup> fk: array<vec4<f32>, 512>;
var<workgroup> fv: array<vec4<f32>, 512>;

@compute @workgroup_size(64)
fn flash(@builtin(local_invocation_index) li: u32, @builtin(workgroup_id) wg: vec3<u32>) {
    let row = wg.x * 64u + li;
    let head = wg.y;
    let live = row < p.m;
    let qb = min(row, p.m - 1u) * p.a_ms + head * 64u;
    let q0 = vec4<f32>(xa[qb + 0u], xa[qb + 1u], xa[qb + 2u], xa[qb + 3u]);
    let q1 = vec4<f32>(xa[qb + 4u], xa[qb + 5u], xa[qb + 6u], xa[qb + 7u]);
    let q2 = vec4<f32>(xa[qb + 8u], xa[qb + 9u], xa[qb + 10u], xa[qb + 11u]);
    let q3 = vec4<f32>(xa[qb + 12u], xa[qb + 13u], xa[qb + 14u], xa[qb + 15u]);
    let q4 = vec4<f32>(xa[qb + 16u], xa[qb + 17u], xa[qb + 18u], xa[qb + 19u]);
    let q5 = vec4<f32>(xa[qb + 20u], xa[qb + 21u], xa[qb + 22u], xa[qb + 23u]);
    let q6 = vec4<f32>(xa[qb + 24u], xa[qb + 25u], xa[qb + 26u], xa[qb + 27u]);
    let q7 = vec4<f32>(xa[qb + 28u], xa[qb + 29u], xa[qb + 30u], xa[qb + 31u]);
    let q8 = vec4<f32>(xa[qb + 32u], xa[qb + 33u], xa[qb + 34u], xa[qb + 35u]);
    let q9 = vec4<f32>(xa[qb + 36u], xa[qb + 37u], xa[qb + 38u], xa[qb + 39u]);
    let q10 = vec4<f32>(xa[qb + 40u], xa[qb + 41u], xa[qb + 42u], xa[qb + 43u]);
    let q11 = vec4<f32>(xa[qb + 44u], xa[qb + 45u], xa[qb + 46u], xa[qb + 47u]);
    let q12 = vec4<f32>(xa[qb + 48u], xa[qb + 49u], xa[qb + 50u], xa[qb + 51u]);
    let q13 = vec4<f32>(xa[qb + 52u], xa[qb + 53u], xa[qb + 54u], xa[qb + 55u]);
    let q14 = vec4<f32>(xa[qb + 56u], xa[qb + 57u], xa[qb + 58u], xa[qb + 59u]);
    let q15 = vec4<f32>(xa[qb + 60u], xa[qb + 61u], xa[qb + 62u], xa[qb + 63u]);
    var o0 = vec4<f32>(0.0);
    var o1 = vec4<f32>(0.0);
    var o2 = vec4<f32>(0.0);
    var o3 = vec4<f32>(0.0);
    var o4 = vec4<f32>(0.0);
    var o5 = vec4<f32>(0.0);
    var o6 = vec4<f32>(0.0);
    var o7 = vec4<f32>(0.0);
    var o8 = vec4<f32>(0.0);
    var o9 = vec4<f32>(0.0);
    var o10 = vec4<f32>(0.0);
    var o11 = vec4<f32>(0.0);
    var o12 = vec4<f32>(0.0);
    var o13 = vec4<f32>(0.0);
    var o14 = vec4<f32>(0.0);
    var o15 = vec4<f32>(0.0);
    var mx = -3.4e38;
    var l = 0.0;
    // With splits, this workgroup takes one share of the keys (attend_sum joins the shares).
    var kbeg = 0u;
    var kend = p.n;
    if (p.splits > 1u) {
        let share = ((p.n + p.splits - 1u) / p.splits + 31u) / 32u * 32u;
        kbeg = min(p.n, wg.z * share);
        kend = min(p.n, kbeg + share);
    }
    for (var k0 = kbeg; k0 < kend; k0 += 32u) {
        workgroupBarrier();
        for (var t = li; t < 512u; t += 64u) {
            let key = k0 + t / 16u;
            var kv = vec4<f32>(0.0);
            var vv = vec4<f32>(0.0);
            if (key < kend) {
                let at = key * p.a_ms + head * 64u + (t % 16u) * 4u;
                kv = vec4<f32>(bf[at], bf[at + 1u], bf[at + 2u], bf[at + 3u]);
                vv = vec4<f32>(bias[at], bias[at + 1u], bias[at + 2u], bias[at + 3u]);
            }
            fk[t] = kv;
            fv[t] = vv;
        }
        workgroupBarrier();
        let count = min(32u, kend - k0);
        for (var j = 0u; j < count; j++) {
            let s = (dot(q0, fk[j * 16u + 0u]) + dot(q1, fk[j * 16u + 1u]) + dot(q2, fk[j * 16u + 2u]) + dot(q3, fk[j * 16u + 3u]) + dot(q4, fk[j * 16u + 4u]) + dot(q5, fk[j * 16u + 5u]) + dot(q6, fk[j * 16u + 6u]) + dot(q7, fk[j * 16u + 7u]) + dot(q8, fk[j * 16u + 8u]) + dot(q9, fk[j * 16u + 9u]) + dot(q10, fk[j * 16u + 10u]) + dot(q11, fk[j * 16u + 11u]) + dot(q12, fk[j * 16u + 12u]) + dot(q13, fk[j * 16u + 13u]) + dot(q14, fk[j * 16u + 14u]) + dot(q15, fk[j * 16u + 15u])) * p.scale;
            if (s > mx) {
                let alpha = exp(mx - s);
                l *= alpha;
                o0 *= alpha;
                o1 *= alpha;
                o2 *= alpha;
                o3 *= alpha;
                o4 *= alpha;
                o5 *= alpha;
                o6 *= alpha;
                o7 *= alpha;
                o8 *= alpha;
                o9 *= alpha;
                o10 *= alpha;
                o11 *= alpha;
                o12 *= alpha;
                o13 *= alpha;
                o14 *= alpha;
                o15 *= alpha;
                mx = s;
            }
            let pr = exp(s - mx);
            l += pr;
            o0 = fma(vec4<f32>(pr), fv[j * 16u + 0u], o0);
            o1 = fma(vec4<f32>(pr), fv[j * 16u + 1u], o1);
            o2 = fma(vec4<f32>(pr), fv[j * 16u + 2u], o2);
            o3 = fma(vec4<f32>(pr), fv[j * 16u + 3u], o3);
            o4 = fma(vec4<f32>(pr), fv[j * 16u + 4u], o4);
            o5 = fma(vec4<f32>(pr), fv[j * 16u + 5u], o5);
            o6 = fma(vec4<f32>(pr), fv[j * 16u + 6u], o6);
            o7 = fma(vec4<f32>(pr), fv[j * 16u + 7u], o7);
            o8 = fma(vec4<f32>(pr), fv[j * 16u + 8u], o8);
            o9 = fma(vec4<f32>(pr), fv[j * 16u + 9u], o9);
            o10 = fma(vec4<f32>(pr), fv[j * 16u + 10u], o10);
            o11 = fma(vec4<f32>(pr), fv[j * 16u + 11u], o11);
            o12 = fma(vec4<f32>(pr), fv[j * 16u + 12u], o12);
            o13 = fma(vec4<f32>(pr), fv[j * 16u + 13u], o13);
            o14 = fma(vec4<f32>(pr), fv[j * 16u + 14u], o14);
            o15 = fma(vec4<f32>(pr), fv[j * 16u + 15u], o15);
        }
    }
    if (live && p.splits > 1u) {
        let base = ((row * p.batch + head) * p.splits + wg.z) * 66u;
        out[base] = mx;
        out[base + 1u] = l;
        let ob = base + 2u;
        let inv = 1.0;
        out[ob + 0u] = o0.x; out[ob + 1u] = o0.y; out[ob + 2u] = o0.z; out[ob + 3u] = o0.w;
        out[ob + 4u] = o1.x; out[ob + 5u] = o1.y; out[ob + 6u] = o1.z; out[ob + 7u] = o1.w;
        out[ob + 8u] = o2.x; out[ob + 9u] = o2.y; out[ob + 10u] = o2.z; out[ob + 11u] = o2.w;
        out[ob + 12u] = o3.x; out[ob + 13u] = o3.y; out[ob + 14u] = o3.z; out[ob + 15u] = o3.w;
        out[ob + 16u] = o4.x; out[ob + 17u] = o4.y; out[ob + 18u] = o4.z; out[ob + 19u] = o4.w;
        out[ob + 20u] = o5.x; out[ob + 21u] = o5.y; out[ob + 22u] = o5.z; out[ob + 23u] = o5.w;
        out[ob + 24u] = o6.x; out[ob + 25u] = o6.y; out[ob + 26u] = o6.z; out[ob + 27u] = o6.w;
        out[ob + 28u] = o7.x; out[ob + 29u] = o7.y; out[ob + 30u] = o7.z; out[ob + 31u] = o7.w;
        out[ob + 32u] = o8.x; out[ob + 33u] = o8.y; out[ob + 34u] = o8.z; out[ob + 35u] = o8.w;
        out[ob + 36u] = o9.x; out[ob + 37u] = o9.y; out[ob + 38u] = o9.z; out[ob + 39u] = o9.w;
        out[ob + 40u] = o10.x; out[ob + 41u] = o10.y; out[ob + 42u] = o10.z; out[ob + 43u] = o10.w;
        out[ob + 44u] = o11.x; out[ob + 45u] = o11.y; out[ob + 46u] = o11.z; out[ob + 47u] = o11.w;
        out[ob + 48u] = o12.x; out[ob + 49u] = o12.y; out[ob + 50u] = o12.z; out[ob + 51u] = o12.w;
        out[ob + 52u] = o13.x; out[ob + 53u] = o13.y; out[ob + 54u] = o13.z; out[ob + 55u] = o13.w;
        out[ob + 56u] = o14.x; out[ob + 57u] = o14.y; out[ob + 58u] = o14.z; out[ob + 59u] = o14.w;
        out[ob + 60u] = o15.x; out[ob + 61u] = o15.y; out[ob + 62u] = o15.z; out[ob + 63u] = o15.w;
    } else if (live) {
        let inv = 1.0 / l;
        let ob = row * p.c_ms + head * 64u;
        out[ob + 0u] = o0.x * inv; out[ob + 1u] = o0.y * inv; out[ob + 2u] = o0.z * inv; out[ob + 3u] = o0.w * inv;
        out[ob + 4u] = o1.x * inv; out[ob + 5u] = o1.y * inv; out[ob + 6u] = o1.z * inv; out[ob + 7u] = o1.w * inv;
        out[ob + 8u] = o2.x * inv; out[ob + 9u] = o2.y * inv; out[ob + 10u] = o2.z * inv; out[ob + 11u] = o2.w * inv;
        out[ob + 12u] = o3.x * inv; out[ob + 13u] = o3.y * inv; out[ob + 14u] = o3.z * inv; out[ob + 15u] = o3.w * inv;
        out[ob + 16u] = o4.x * inv; out[ob + 17u] = o4.y * inv; out[ob + 18u] = o4.z * inv; out[ob + 19u] = o4.w * inv;
        out[ob + 20u] = o5.x * inv; out[ob + 21u] = o5.y * inv; out[ob + 22u] = o5.z * inv; out[ob + 23u] = o5.w * inv;
        out[ob + 24u] = o6.x * inv; out[ob + 25u] = o6.y * inv; out[ob + 26u] = o6.z * inv; out[ob + 27u] = o6.w * inv;
        out[ob + 28u] = o7.x * inv; out[ob + 29u] = o7.y * inv; out[ob + 30u] = o7.z * inv; out[ob + 31u] = o7.w * inv;
        out[ob + 32u] = o8.x * inv; out[ob + 33u] = o8.y * inv; out[ob + 34u] = o8.z * inv; out[ob + 35u] = o8.w * inv;
        out[ob + 36u] = o9.x * inv; out[ob + 37u] = o9.y * inv; out[ob + 38u] = o9.z * inv; out[ob + 39u] = o9.w * inv;
        out[ob + 40u] = o10.x * inv; out[ob + 41u] = o10.y * inv; out[ob + 42u] = o10.z * inv; out[ob + 43u] = o10.w * inv;
        out[ob + 44u] = o11.x * inv; out[ob + 45u] = o11.y * inv; out[ob + 46u] = o11.z * inv; out[ob + 47u] = o11.w * inv;
        out[ob + 48u] = o12.x * inv; out[ob + 49u] = o12.y * inv; out[ob + 50u] = o12.z * inv; out[ob + 51u] = o12.w * inv;
        out[ob + 52u] = o13.x * inv; out[ob + 53u] = o13.y * inv; out[ob + 54u] = o13.z * inv; out[ob + 55u] = o13.w * inv;
        out[ob + 56u] = o14.x * inv; out[ob + 57u] = o14.y * inv; out[ob + 58u] = o14.z * inv; out[ob + 59u] = o14.w * inv;
        out[ob + 60u] = o15.x * inv; out[ob + 61u] = o15.y * inv; out[ob + 62u] = o15.z * inv; out[ob + 63u] = o15.w * inv;
    }
}

// The next token: the highest of `n` scores (xa) plus the suppression list (bias, 0 or -inf),
// the last one on a tie (as the processor picks it). Written to out[0] as a number.
var<workgroup> best_v: array<f32, 256>;
var<workgroup> best_i: array<u32, 256>;

@compute @workgroup_size(256)
fn best(@builtin(local_invocation_index) li: u32) {
    var bv = -3.4e38;
    var bi = 0u;
    var found = false;
    for (var i = li; i < p.n; i += 256u) {
        let v = xa[p.a_off + i] + bias[i];
        if (!found || v >= bv) {
            bv = v;
            bi = i;
            found = true;
        }
    }
    best_v[li] = bv;
    best_i[li] = bi;
    workgroupBarrier();
    for (var s = 128u; s > 0u; s >>= 1u) {
        if (li < s) {
            let ov = best_v[li + s];
            let oi = best_i[li + s];
            if (ov > best_v[li] || (ov == best_v[li] && oi > best_i[li])) {
                best_v[li] = ov;
                best_i[li] = oi;
            }
        }
        workgroupBarrier();
    }
    if (li == 0u) {
        out[0] = f32(best_i[0]);
    }
}

// A layer for at most 4 rows (the decoder's steps): 256 / MV_LANES outputs a workgroup, one per MV_LANES
// threads, which read the output's weights two at a time along the row, side by side.
// Weights are [n][k] halves from b_off (even), k even.
var<workgroup> part: array<vec4<f32>, 256>;
// Threads per output, a power of two from 4 to 32, chosen per card by timing (speech.rs,
// `use_mv`): few suit cards with few compute units, which otherwise spend their time starting
// workgroups and summing; more suit big cards.
override MV_LANES: u32 = 8u;

@compute @workgroup_size(256)
fn mv(@builtin(local_invocation_index) li: u32, @builtin(workgroup_id) wg: vec3<u32>) {
    let lane = li % MV_LANES;
    let n = wg.x * (256u / MV_LANES) + li / MV_LANES;
    var acc = vec4<f32>(0.0);
    if (n < p.n) {
        let words = p.k / 2u;
        let row = p.b_off / 2u + n * words;
        // Rows past p.m read the last real row and are zeroed by `live`. No vector is indexed
        // by a variable: DirectX's shader compilers get that wrong (it gave zeros on DX12).
        let last = p.m - 1u;
        let r1 = p.a_off + min(1u, last) * p.a_ms;
        let r2 = p.a_off + min(2u, last) * p.a_ms;
        let r3 = p.a_off + min(3u, last) * p.a_ms;
        let live = vec4<bool>(true, p.m > 1u, p.m > 2u, p.m > 3u);
        if (p.m == 1u) {
            // One row (every decoder step after the first): no work for absent rows, which
            // small cards (2 compute units) spend most of their time on. Same order of sums.
            // Four reads in flight per thread, so a card with few threads isn't left waiting
            // on one read at a time.
            var a = vec4<f32>(0.0);
            var w = lane;
            let L = MV_LANES;
            for (; w + 3u * L < words; w += 4u * L) {
                let h0 = halves(wh[row + w]);
                let h1 = halves(wh[row + w + L]);
                let h2 = halves(wh[row + w + 2u * L]);
                let h3 = halves(wh[row + w + 3u * L]);
                let at = p.a_off + w * 2u;
                a = fma(vec4<f32>(xa[at], xa[at + 2u * L], xa[at + 4u * L], xa[at + 6u * L]), vec4<f32>(h0.x, h1.x, h2.x, h3.x), a);
                a = fma(vec4<f32>(xa[at + 1u], xa[at + 2u * L + 1u], xa[at + 4u * L + 1u], xa[at + 6u * L + 1u]), vec4<f32>(h0.y, h1.y, h2.y, h3.y), a);
            }
            for (; w < words; w += L) {
                let h = halves(wh[row + w]);
                let at = p.a_off + w * 2u;
                a.x = fma(xa[at], h.x, a.x);
                a.x = fma(xa[at + 1u], h.y, a.x);
            }
            acc = vec4<f32>(a.x + a.y + a.z + a.w, 0.0, 0.0, 0.0);
        } else {
        for (var w = lane; w < words; w += MV_LANES) {
            let h = halves(wh[row + w]);
            let k = w * 2u;
            let x0 = select(vec4<f32>(0.0), vec4<f32>(xa[p.a_off + k], xa[r1 + k], xa[r2 + k], xa[r3 + k]), live);
            let x1 = select(vec4<f32>(0.0), vec4<f32>(xa[p.a_off + k + 1u], xa[r1 + k + 1u], xa[r2 + k + 1u], xa[r3 + k + 1u]), live);
            acc = fma(x0, vec4<f32>(h.x), acc);
            acc = fma(x1, vec4<f32>(h.y), acc);
        }
        }
    }
    part[li] = acc;
    workgroupBarrier();
    for (var s = MV_LANES / 2u; s > 0u; s >>= 1u) {
        if (lane < s) {
            part[li] += part[li + s];
        }
        workgroupBarrier();
    }
    if (lane == 0u && n < p.n) {
        let t = part[li];
        store(0u, n, 0u, t.x);
        if (p.m > 1u) { store(1u, n, 0u, t.y); }
        if (p.m > 2u) { store(2u, n, 0u, t.z); }
        if (p.m > 3u) { store(3u, n, 0u, t.w); }
    }
}

// Rows of `n` numbers at out[c_off + r * n]: layer normalisation with weight bias[bias_off..] and
// bias bias[bias_off + n..], from xa[a_off + r * n]. One workgroup a row.
var<workgroup> red: array<f32, 64>;

fn row_sum(li: u32, v: f32) -> f32 {
    red[li] = v;
    workgroupBarrier();
    for (var s = 32u; s > 0u; s >>= 1u) {
        if (li < s) {
            red[li] += red[li + s];
        }
        workgroupBarrier();
    }
    let total = red[0];
    workgroupBarrier();
    return total;
}

@compute @workgroup_size(64)
fn layer_norm(@builtin(local_invocation_index) li: u32, @builtin(workgroup_id) wg: vec3<u32>) {
    let r = wg.x;
    let src = p.a_off + r * p.n;
    var s = 0.0;
    for (var i = li; i < p.n; i += 64u) {
        s += xa[src + i];
    }
    let mean = row_sum(li, s) / f32(p.n);
    var q = 0.0;
    for (var i = li; i < p.n; i += 64u) {
        let d = xa[src + i] - mean;
        q += d * d;
    }
    let inv = 1.0 / sqrt(row_sum(li, q) / f32(p.n) + p.eps);
    let dst = p.c_off + r * p.n;
    for (var i = li; i < p.n; i += 64u) {
        out[dst + i] = (xa[src + i] - mean) * inv * bias[p.bias_off + i] + bias[p.bias_off + p.n + i];
    }
}

// Softmax over rows of `n` numbers in place at out[c_off + row * n]; rows come in blocks of `m`
// (one block per head). With CAUSAL, row m of a block sees columns up to extra + m; the rest are 0.
@compute @workgroup_size(64)
fn softmax(@builtin(local_invocation_index) li: u32, @builtin(workgroup_id) wg: vec3<u32>) {
    let r = wg.x + wg.y * 65535u;
    if (r >= p.m * p.batch) {
        return;
    }
    let base = p.c_off + r * p.n;
    var last = p.n;
    if ((p.flags & CAUSAL) != 0u) {
        last = min(p.n, p.extra + (r % p.m) + 1u);
    }
    var mx = -3.4e38;
    for (var i = li; i < last; i += 64u) {
        mx = max(mx, out[base + i]);
    }
    red[li] = mx;
    workgroupBarrier();
    for (var s = 32u; s > 0u; s >>= 1u) {
        if (li < s) {
            red[li] = max(red[li], red[li + s]);
        }
        workgroupBarrier();
    }
    let top = red[0];
    workgroupBarrier();
    var s = 0.0;
    for (var i = li; i < last; i += 64u) {
        s += exp(out[base + i] - top);
    }
    let inv = 1.0 / row_sum(li, s);
    for (var i = li; i < p.n; i += 64u) {
        if (i < last) {
            out[base + i] = exp(out[base + i] - top) * inv;
        } else {
            out[base + i] = 0.0;
        }
    }
}

// The columns of a 1-D convolution with kernel 3 and padding 1:
// out[t][c * 3 + j] = xa[a_off + c * a_ms + (t * k + j - 1) * a_ks], or 0 past either end.
// m = output length, n = input channels, k = stride, batch = input length.
@compute @workgroup_size(64)
fn columns(@builtin(global_invocation_id) gid: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>) {
    let i = gid.x + gid.y * nw.x * 64u;
    let w = p.n * 3u;
    if (i >= p.m * w) {
        return;
    }
    let t = i / w;
    let cj = i % w;
    let c = cj / 3u;
    let j = cj % 3u;
    let s = i32(t * p.k + j) - 1;
    var v = 0.0;
    if (s >= 0 && u32(s) < p.batch) {
        v = xa[p.a_off + c * p.a_ms + u32(s) * p.a_ks];
    }
    out[i] = v;
}

// Token and position embeddings: out[r][c] = token_table[token r][c] + positions[extra + r][c].
// The tokens arrive as numbers in xa (all below 2^24, so exact); the token table is half precision
// in wh, the positions 32-bit in bias. n = width, m = rows.
@compute @workgroup_size(64)
fn embed(@builtin(global_invocation_id) gid: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>) {
    let i = gid.x + gid.y * nw.x * 64u;
    if (i >= p.m * p.n) {
        return;
    }
    let r = i / p.n;
    let c = i % p.n;
    let tok = u32(xa[r]);
    out[i] = half_at(tok * p.n + c) + bias[(p.extra + r) * p.n + c];
}
