//! The network on the graphics card, through wgpu (Vulkan or Direct3D 12 on Windows, Metal on
//! macOS, Vulkan on Linux): the same library that draws Panoram's window. Everything is prepared
//! when the model loads: room for every value, the weights uploaded once (convolution weights
//! regrouped so eight output channels' are read together), and one prepared call per operation,
//! or per pair of convolutions that do the same to the frame and the square. A step uploads the
//! inputs, runs every operation in one submission and reads back only the outputs.

use super::cpu::strides_for;
use super::graph::{BinaryKind, Graph, Id, Op};
use anyhow::{anyhow, bail, Result};
use std::collections::HashMap;
use wgpu::util::DeviceExt;

const SHADERS: &str = include_str!(concat!(env!("OUT_DIR"), "/shaders.wgsl"));
/// Most workgroups along one side of a dispatch.
const MAX_GROUPS: u32 = 65535;

struct Call {
    pipeline: usize,
    bind: wgpu::BindGroup,
    groups: (u32, u32, u32),
    /// The operation this call makes (for reading values back layer by layer).
    op: usize,
}

pub struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pub adapter: String,
    pipelines: Vec<wgpu::ComputePipeline>,
    /// The buffers values live in, and where each root value is: (buffer, offset in numbers).
    /// The two pictures' values of a paired convolution share a buffer.
    bufs: Vec<wgpu::Buffer>,
    loc: HashMap<Id, (usize, usize)>,
    /// For an operation run as part of a later call (the first of a pair), that call's operation.
    runs_at: HashMap<usize, usize>,
    calls: Vec<Call>,
    inputs: Vec<(String, Id, usize)>,
    outputs: Vec<(String, Id, usize)>,
    staging: wgpu::Buffer,
    /// The next run's commands, recorded while the card works on the current one (they don't
    /// depend on the inputs, which are written to the card before they're sent).
    ready: Option<(Vec<String>, wgpu::CommandBuffer)>,
    /// Inputs that can be sent as a picture's bytes ([1, colors, h, w]): name, where the bytes
    /// go, and the call that turns them into the input's numbers.
    pictures: Vec<(String, wgpu::Buffer, Call)>,
}

/// The shader's entry points, in the order of the constants below.
const PIPELINES: [&str; 14] = ["conv_tile", "maxpool", "gap", "binary", "concat", "gemm", "conv_finish", "conv_big", "gemm4", "wino_in", "wino_big", "wino_out", "unpack", "gather"];
const CONV: usize = 0;
const MAXPOOL: usize = 1;
const GAP: usize = 2;
const BINARY: usize = 3;
const CONCAT: usize = 4;
const GEMM: usize = 5;
const CONV_FINISH: usize = 6;
const CONV_BIG: usize = 7;
const GEMM4: usize = 8;
const WINO_IN: usize = 9;
const WINO_BIG: usize = 10;
const WINO_OUT: usize = 11;
const UNPACK: usize = 12;
const GATHER: usize = 13;
/// Most parts one gather call can take.
const GATHER_PARTS: usize = 6;
/// Fewest tiles (2x2 output blocks, both pictures together) for a convolution the Winograd way.
const WINO_TILES: usize = 32;
/// Layers with more output pixels than this (both pictures together) use the 64 x 64 tiles.
const BIG_ABOVE: u32 = 32;
/// Workgroups a convolution should have at least, splitting its sums to get them.
const ENOUGH_GROUPS: u32 = 384;

fn words(v: &[u32]) -> Vec<u8> {
    v.iter().flat_map(|w| w.to_le_bytes()).collect()
}

/// Workgroups of 64 for `n` threads, split across two sides when there are many.
fn spread(n: usize) -> (u32, u32, u32) {
    let g = n.div_ceil(64) as u32;
    (g.clamp(1, MAX_GROUPS), g.div_ceil(MAX_GROUPS).max(1), 1)
}

impl Gpu {
    /// The graphics card, if there's one wgpu can use (not a software stand-in).
    pub fn new(g: &Graph) -> Result<Gpu> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        // The same card speech uses (not DirectX 12, whose shader compiler is too slow).
        let adapter = super::speech::pick_adapter(&instance)?;
        let info = adapter.get_info();
        if info.device_type == wgpu::DeviceType::Cpu {
            bail!("only a software graphics device ({})", info.name);
        }
        let limits = adapter.limits();
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("panoram-engine"),
            // Everything the card offers: a convolution reads four buffers and writes one.
            required_limits: limits,
            // For timing each operation (Panoram --skill-compare), where the card offers it.
            required_features: adapter.features() & wgpu::Features::TIMESTAMP_QUERY,
            ..Default::default()
        }))?;
        // A mistake found while setting up is returned (so Panoram uses the processor), not a crash.
        device.on_uncaptured_error(std::sync::Arc::new(|e: wgpu::Error| crate::logs::append("neural", &format!("graphics card: {e}"))));
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("panoram-engine"),
            source: wgpu::ShaderSource::Wgsl(SHADERS.into()),
        });
        let pipelines = PIPELINES
            .iter()
            .map(|entry| {
                let _t = Timed(entry, std::time::Instant::now());
                device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some(entry),
                    layout: None,
                    module: &module,
                    entry_point: Some(entry),
                    // Every kernel writes its workgroup memory before reading it (reviewed Dec 19,
                    // 2026: conv_tile, conv_big, wino_big, gap, gemm, gemm4), so wgpu's zero-filling
                    // before each workgroup is wasted. A new kernel must keep to that.
                    compilation_options: wgpu::PipelineCompilationOptions {
                        zero_initialize_workgroup_memory: false,
                        ..Default::default()
                    },
                    cache: None,
                })
            })
            .collect();
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("outputs"),
            size: 16,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut gpu = Gpu {
            device,
            queue,
            adapter: format!("{} ({:?})", info.name, info.backend),
            pipelines,
            bufs: vec![],
            loc: HashMap::new(),
            runs_at: HashMap::new(),
            calls: vec![],
            inputs: vec![],
            outputs: vec![],
            staging,
            ready: None,
            pictures: vec![],
        };
        let prepared = gpu.prepare(g);
        if let Some(e) = pollster::block_on(scope.pop()) {
            bail!("setting up on the graphics card: {e}");
        }
        prepared?;
        Ok(gpu)
    }

    fn buffer_with(&self, label: &str, data: &[u8], usage: wgpu::BufferUsages) -> wgpu::Buffer {
        // Buffers can't be empty.
        let padded;
        let bytes = if data.is_empty() {
            padded = vec![0u8; 16];
            &padded[..]
        } else {
            data
        };
        self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(label), contents: bytes, usage })
    }

    fn uniform(&self, data: &[u8]) -> wgpu::Buffer {
        // Uniforms are read in 16-byte rows.
        let mut d = data.to_vec();
        d.resize(data.len().div_ceil(16) * 16, 0);
        self.buffer_with("params", &d, wgpu::BufferUsages::UNIFORM)
    }

    fn prepare(&mut self, g: &Graph) -> Result<()> {
        let storage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC;
        // Values a paired convolution reads or writes for both pictures go in one buffer.
        let mut group: Vec<Id> = (0..g.values.len()).collect();
        fn find(group: &mut Vec<Id>, mut v: Id) -> Id {
            while group[v] != v {
                group[v] = group[group[v]];
                v = group[v];
            }
            v
        }
        let mut second: HashMap<usize, usize> = HashMap::new();
        for &(i, j) in &g.pairs {
            if let (Op::Conv { x: xi, y: yi, residual: ri, .. }, Op::Conv { x: xj, y: yj, residual: rj, .. }) = (&g.ops[i], &g.ops[j]) {
                let mut join = |a: Id, b: Id| {
                    let (a, b) = (find(&mut group, g.root(a)), find(&mut group, g.root(b)));
                    group[a] = b;
                };
                join(*xi, *xj);
                join(*yi, *yj);
                if let (Some(ri), Some(rj)) = (ri, rj) {
                    join(*ri, *rj);
                }
                second.insert(j, i);
                self.runs_at.insert(i, j);
            }
        }
        let align = (self.device.limits().min_storage_buffer_offset_alignment as usize / 4).max(1);
        let mut members: HashMap<Id, Vec<Id>> = HashMap::new();
        for (id, v) in g.values.iter().enumerate() {
            if v.alias.is_some() {
                continue;
            }
            match &v.data {
                Some(d) => {
                    self.loc.insert(id, (self.bufs.len(), 0));
                    let buf = self.buffer_with(&v.name, bytemuck::cast_slice(d), storage);
                    self.bufs.push(buf);
                }
                None => members.entry(find(&mut group, id)).or_default().push(id),
            }
        }
        let mut roots: Vec<Id> = members.keys().copied().collect();
        roots.sort();
        for r in roots {
            let mut at = 0;
            for &id in &members[&r] {
                self.loc.insert(id, (self.bufs.len(), at));
                at += g.values[id].len().div_ceil(align) * align;
            }
            let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(&g.values[r].name),
                size: (at.max(4) * 4) as u64,
                usage: storage,
                mapped_at_creation: false,
            });
            self.bufs.push(buf);
        }
        let dummy = self.buffer_with("unused", &[0u8; 16], wgpu::BufferUsages::STORAGE);
        let mut packed: HashMap<(Id, Option<Id>, Vec<u32>), (wgpu::Buffer, wgpu::Buffer, u32)> = HashMap::new();
        let mut turned: HashMap<Id, wgpu::Buffer> = HashMap::new();
        let winograd = std::env::var_os("PANORAM_NO_WINOGRAD").is_none();
        // Gemms of one row that read the same input, with constant weights, whose outputs nothing
        // else reads (a network's heads), run as one: each output is a slice of the one result.
        let read: std::collections::HashSet<Id> = g.ops.iter().flat_map(|op| op.inputs()).map(|v| g.root(v)).collect();
        let mut heads: HashMap<(Id, bool, usize), Vec<usize>> = HashMap::new();
        for (index, op) in g.ops.iter().enumerate() {
            if let Op::Gemm { a, b, c, y, trans_a: false, relu, .. } = op {
                let constant = |v: Id| g.values[g.root(v)].data.is_some();
                if g.shape(*y)[0] == 1 && constant(*b) && c.is_none_or(constant) && !read.contains(&g.root(*y)) {
                    heads.entry((g.root(*a), *relu, g.shape(*a)[1])).or_default().push(index);
                }
            }
        }
        let heads: HashMap<usize, Vec<usize>> = heads.into_values().filter(|m| m.len() > 1).map(|m| (m[0], m)).collect();
        let mut merged: std::collections::HashSet<usize> = heads.values().flat_map(|m| m[1..].iter().copied()).collect();
        let joins = joins(g);
        for members in joins.values() {
            merged.extend(members[1..].iter().copied());
        }
        for (index, op) in g.ops.iter().enumerate() {
            if self.runs_at.contains_key(&index) || merged.contains(&index) {
                continue; // runs with its pair, or with the other heads
            }
            if let Some(members) = heads.get(&index) {
                self.heads(g, members, index);
                continue;
            }
            if let Some(members) = joins.get(&index) {
                self.gather(g, members, index, &dummy);
                continue;
            }
            match op {
                Op::Conv { w, b, pre, .. } => {
                    let ws = g.shape(*w);
                    let (oc, c, kh, kw) = (ws[0], ws[1], ws[2], ws[3]);
                    let groups = oc.div_ceil(8);
                    let key = (g.root(*w), b.map(|b| g.root(b)), pre.iter().flatten().map(|v| v.to_bits()).collect::<Vec<u32>>());
                    if !packed.contains_key(&key) {
                        let wv = g.values[key.0].data.as_ref().ok_or_else(|| anyhow!("convolution weights aren't constant"))?;
                        let mut pw = vec![0f32; groups * c * kh * kw * 8];
                        for o in 0..oc {
                            for i in 0..c * kh * kw {
                                pw[((o / 8) * c * kh * kw + i) * 8 + o % 8] = wv[o * c * kh * kw + i];
                            }
                        }
                        let mut pb = vec![0f32; groups.div_ceil(8) * 64];
                        if let Some(bid) = key.1 {
                            let bv = g.values[bid].data.as_ref().ok_or_else(|| anyhow!("convolution bias isn't constant"))?;
                            pb[..oc].copy_from_slice(&bv[..oc]);
                        }
                        // Then each input channel's scale and shift, if merged in (in fours).
                        let at = (pb.len() / 4) as u32;
                        if let Some(p) = pre {
                            let c4 = c.div_ceil(4) * 4;
                            let mut scale = p[..c].to_vec();
                            scale.resize(c4, 0.0);
                            let mut shift = p[c..].to_vec();
                            shift.resize(c4, 0.0);
                            pb.extend(scale);
                            pb.extend(shift);
                        }
                        let wbuf = self.buffer_with("conv weights", bytemuck::cast_slice(&pw), wgpu::BufferUsages::STORAGE);
                        let bbuf = self.buffer_with("conv bias", bytemuck::cast_slice(&pb), wgpu::BufferUsages::STORAGE);
                        packed.insert(key.clone(), (wbuf, bbuf, at));
                    }
                    let (wbuf, bbuf, at) = &packed[&key];
                    let ops: Vec<&Op> = match second.get(&index) {
                        Some(&i) => vec![&g.ops[i], op],
                        None => vec![op],
                    };
                    // 3x3 with stride 1 and padding 1: the Winograd way, if there are enough tiles to
                    // reuse each weight (its weights are 16/9 the size, which costs more than it
                    // saves on layers that are mostly reading weights).
                    let tiles: usize = ops_of(g, &second, index, op).iter().map(|y| g.shape(*y)[2].div_ceil(2) * g.shape(*y)[3].div_ceil(2)).sum();
                    let fits = tiles >= WINO_TILES && oc % 4 == 0 && matches!(op, Op::Conv { kernel: [3, 3], stride: [1, 1], pad: [1, 1, 1, 1], dilation: [1, 1], pre: None, .. });
                    let u = if winograd && fits {
                        if !turned.contains_key(&key.0) {
                            let wv = g.values[key.0].data.as_ref().ok_or_else(|| anyhow!("convolution weights aren't constant"))?;
                            let u = winograd_weights(wv, oc, c);
                            turned.insert(key.0, self.buffer_with("winograd weights", bytemuck::cast_slice(&u), wgpu::BufferUsages::STORAGE));
                        }
                        turned.get(&key.0)
                    } else {
                        None
                    };
                    self.conv(g, &ops, index, wbuf, bbuf, *at, u, &dummy)?;
                }
                Op::MaxPool { x, y, kernel, stride, pad } => {
                    let (xs, ys) = (g.shape(*x), g.shape(*y));
                    let total = ys.iter().product::<usize>();
                    let params = self.uniform(&words(&[
                        xs[1] as u32, xs[2] as u32, xs[3] as u32, ys[2] as u32,
                        ys[3] as u32, kernel[0] as u32, kernel[1] as u32, stride[0] as u32,
                        stride[1] as u32, pad[0] as u32, pad[1] as u32, total as u32,
                    ]));
                    let bind = self.bind(MAXPOOL, vec![params.as_entire_binding(), self.range(g, *x), self.range(g, *y)]);
                    self.calls.push(Call { pipeline: MAXPOOL, bind, groups: spread(total), op: index });
                }
                Op::GlobalAvgPool { x, y } => {
                    let xs = g.shape(*x);
                    let params = self.uniform(&words(&[xs[1] as u32, (xs[2] * xs[3]) as u32, 0, 0]));
                    let bind = self.bind(GAP, vec![params.as_entire_binding(), self.range(g, *x), self.range(g, *y)]);
                    self.calls.push(Call { pipeline: GAP, bind, groups: (xs[1] as u32, 1, 1), op: index });
                }
                Op::Binary { a, b, y, kind } => {
                    let kind = match kind {
                        BinaryKind::Add => 0,
                        BinaryKind::Sub => 1,
                        BinaryKind::Mul => 2,
                        BinaryKind::Div => 3,
                    };
                    let call = self.binary(g, *a, *b, *y, kind, index)?;
                    self.calls.push(call);
                }
                Op::Relu { x, y } => {
                    let call = self.binary(g, *x, *x, *y, 4, index)?;
                    self.calls.push(call);
                }
                Op::Concat { xs, y, axis } => {
                    let shape = g.shape(*y);
                    let outer: usize = shape[..*axis].iter().product();
                    let out_block: usize = shape[*axis..].iter().product();
                    let mut offset = 0;
                    for &x in xs {
                        let block: usize = g.shape(x)[*axis..].iter().product();
                        let params = self.uniform(&words(&[outer as u32, block as u32, out_block as u32, offset as u32]));
                        let bind = self.bind(CONCAT, vec![params.as_entire_binding(), self.range(g, x), self.range(g, *y)]);
                        self.calls.push(Call { pipeline: CONCAT, bind, groups: spread(outer * block), op: index });
                        offset += block;
                    }
                }
                Op::Gemm { a, b, c, y, alpha, beta, trans_a, trans_b, relu } => {
                    let (sa, ys) = (g.shape(*a), g.shape(*y));
                    let (m, n) = (ys[0], ys[1]);
                    let k = if *trans_a { sa[0] } else { sa[1] };
                    let st = c.map(|c| strides_for(g.shape(c), ys)).unwrap_or(vec![0, 0]);
                    let flags = (*trans_a as u32) | ((*trans_b as u32) << 1) | ((c.is_some() as u32) << 2) | ((*relu as u32) << 3);
                    let mut p = words(&[m as u32, n as u32, k as u32, flags]);
                    p.extend(alpha.to_le_bytes());
                    p.extend(beta.to_le_bytes());
                    p.extend(words(&[st[0] as u32, st[1] as u32]));
                    let params = self.uniform(&p);
                    if m > MAX_GROUPS as usize || n > MAX_GROUPS as usize {
                        bail!("Gemm too large ({m}x{n})");
                    }
                    // Constant weights are packed as [output][inputs, padded to fours].
                    let packed = g.values[g.root(*b)].data.as_ref().map(|bv| {
                        let k4 = k.div_ceil(4) * 4;
                        let mut pb = vec![0f32; n * k4];
                        for j in 0..n {
                            for t in 0..k {
                                pb[j * k4 + t] = if *trans_b { bv[j * k + t] } else { bv[t * n + j] };
                            }
                        }
                        self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                            label: Some("gemm weights"),
                            contents: bytemuck::cast_slice(&pb),
                            usage: wgpu::BufferUsages::STORAGE,
                        })
                    });
                    let cb = c.map(|c| self.range(g, c)).unwrap_or(dummy.as_entire_binding());
                    let (pipeline, bb) = match &packed {
                        Some(pb) => (GEMM4, pb.as_entire_binding()),
                        None => (GEMM, self.range(g, *b)),
                    };
                    let bind = self.bind(pipeline, vec![params.as_entire_binding(), self.range(g, *a), bb, cb, self.range(g, *y)]);
                    self.calls.push(Call { pipeline, bind, groups: (n as u32, m as u32, 1), op: index });
                }
            }
        }
        self.inputs = g.inputs.iter().map(|(n, id)| (n.clone(), g.root(*id), g.values[*id].len())).collect();
        self.pictures.clear();
        for (n, id) in &g.inputs {
            if let [1, colors @ 1..=4, h, w] = *g.shape(*id) {
                let bytes = self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("picture bytes"),
                    size: (colors * h * w).div_ceil(4).max(1) as u64 * 4,
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let params = self.uniform(&words(&[(h * w) as u32, colors as u32, 0, 0]));
                let bind = self.bind(UNPACK, vec![params.as_entire_binding(), bytes.as_entire_binding(), self.range(g, *id)]);
                let call = Call { pipeline: UNPACK, bind, groups: spread(colors * h * w), op: 0 };
                self.pictures.push((n.clone(), bytes, call));
            }
        }
        for (_, id, _) in &self.inputs {
            if !self.loc.contains_key(id) {
                bail!("an input is also a constant");
            }
        }
        let mut offset = 0;
        for (n, id) in &g.outputs {
            let len = g.values[*id].len();
            self.outputs.push((n.clone(), g.root(*id), offset));
            offset += len;
        }
        self.ready = None;
        self.staging = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("outputs"),
            size: (offset.max(4) * 4) as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Ok(())
    }

    fn binary(&self, g: &Graph, a: Id, b: Id, y: Id, kind: u32, op: usize) -> Result<Call> {
        let shape = g.shape(y);
        if shape.len() > 8 {
            bail!("values with more than 8 dimensions aren't supported");
        }
        let fill = |v: Vec<usize>| {
            let mut w: Vec<u32> = v.into_iter().map(|x| x as u32).collect();
            w.resize(8, 1);
            w
        };
        let total = shape.iter().product::<usize>();
        let mut p = fill(shape.to_vec());
        p.extend(fill(strides_for(g.shape(a), shape)));
        p.extend(fill(strides_for(g.shape(b), shape)));
        p.extend([shape.len() as u32, kind, total as u32, 0]);
        let params = self.uniform(&words(&p));
        let bind = self.bind(BINARY, vec![params.as_entire_binding(), self.range(g, a), self.range(g, b), self.range(g, y)]);
        Ok(Call { pipeline: BINARY, bind, groups: spread(total), op })
    }

    /// Gemms of one row reading the same input (heads) as one call: their weights side by side
    /// (times alpha), their biases (times beta), and each output a slice of the one result.
    fn heads(&mut self, g: &Graph, members: &[usize], index: usize) {
        let mut weights: Vec<f32> = vec![];
        let mut bias: Vec<f32> = vec![];
        let mut a = 0;
        let mut relu = false;
        let mut k = 0;
        let mut slices = vec![];
        for &i in members {
            let Op::Gemm { a: x, b, c, y, alpha, beta, trans_b, relu: r, .. } = &g.ops[i] else { unreachable!() };
            let ys = g.shape(*y);
            let n = ys[1];
            (a, relu, k) = (*x, *r, g.shape(*x)[1]);
            let k4 = k.div_ceil(4) * 4;
            let bv = g.values[g.root(*b)].data.as_ref().expect("constant");
            let at = weights.len() / k4;
            weights.resize(weights.len() + n * k4, 0.0);
            for j in 0..n {
                for t in 0..k {
                    weights[(at + j) * k4 + t] = alpha * if *trans_b { bv[j * k + t] } else { bv[t * n + j] };
                }
            }
            match c {
                Some(c) => {
                    let cv = g.values[g.root(*c)].data.as_ref().expect("constant");
                    let st = strides_for(g.shape(*c), ys);
                    bias.extend((0..n).map(|j| beta * cv[j * st[1]]));
                }
                None => bias.extend(std::iter::repeat_n(0.0, n)),
            }
            slices.push((g.root(*y), at));
        }
        let n = bias.len();
        let wbuf = self.buffer_with("head weights", bytemuck::cast_slice(&weights), wgpu::BufferUsages::STORAGE);
        let cbuf = self.buffer_with("head biases", bytemuck::cast_slice(&bias), wgpu::BufferUsages::STORAGE);
        let out = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("heads"),
            size: (n.max(4) * 4) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let mut p = words(&[1, n as u32, k as u32, (1 << 2) | ((relu as u32) << 3)]);
        p.extend(1f32.to_le_bytes());
        p.extend(1f32.to_le_bytes());
        p.extend(words(&[0, 1]));
        let params = self.uniform(&p);
        let bind = self.bind(GEMM4, vec![params.as_entire_binding(), self.range(g, a), wbuf.as_entire_binding(), cbuf.as_entire_binding(), out.as_entire_binding()]);
        self.calls.push(Call { pipeline: GEMM4, bind, groups: (n as u32, 1, 1), op: index });
        let b = self.bufs.len();
        self.bufs.push(out);
        for (y, at) in slices {
            self.loc.insert(y, (b, at));
        }
    }

    /// Joins that feed one another (`members`, the outermost last) as one call writing the
    /// outermost's numbers from all their parts; the inner joins' outputs are slices of it.
    fn gather(&mut self, g: &Graph, members: &[usize], index: usize, dummy: &wgpu::Buffer) {
        let top = *members.last().expect("a join");
        let (parts, starts) = join_parts(g, top, members);
        let (b, at) = self.loc[&g.root(g.ops[top].output())];
        let mut ends = vec![];
        let mut n = 0;
        for &p in &parts {
            n += g.values[p].len();
            ends.push(n as u32);
        }
        ends.resize(8, n as u32);
        let mut p = vec![n as u32, parts.len() as u32, 0, 0];
        p.extend(ends);
        let params = self.uniform(&words(&p));
        let mut entries: Vec<(u32, wgpu::BindingResource)> = vec![(0, params.as_entire_binding())];
        for k in 0..GATHER_PARTS {
            entries.push((1 + k as u32, parts.get(k).map(|&v| self.range(g, v)).unwrap_or(dummy.as_entire_binding())));
        }
        entries.push((7, self.range(g, g.ops[top].output())));
        let bind = self.bind_at(GATHER, entries);
        self.calls.push(Call { pipeline: GATHER, bind, groups: spread(n), op: index });
        for (y, start) in starts {
            self.loc.insert(y, (b, at + start));
        }
    }

    /// A value's numbers, for binding.
    fn range(&self, g: &Graph, id: Id) -> wgpu::BindingResource<'_> {
        let (b, at) = self.loc[&g.root(id)];
        wgpu::BindingResource::Buffer(wgpu::BufferBinding {
            buffer: &self.bufs[b],
            offset: (at * 4) as u64,
            size: std::num::NonZeroU64::new((g.values[g.root(id)].len().max(1) * 4) as u64),
        })
    }

    /// The buffer a value is in, and where in it (in numbers).
    fn whole(&self, g: &Graph, id: Id) -> (&wgpu::Buffer, usize) {
        let (b, at) = self.loc[&g.root(id)];
        (&self.bufs[b], at)
    }

    /// One convolution, or a pair doing the same to two pictures, as a call (and a second that
    /// adds the parts of split sums).
    #[allow(clippy::too_many_arguments)]
    fn conv(&mut self, g: &Graph, ops: &[&Op], index: usize, wbuf: &wgpu::Buffer, bbuf: &wgpu::Buffer, pre_at: u32, wino: Option<&wgpu::Buffer>, dummy: &wgpu::Buffer) -> Result<()> {
        let Op::Conv { x, w, y, kernel, stride, pad, dilation, residual, relu, pre, .. } = ops[0] else { unreachable!() };
        let ws = g.shape(*w);
        let (oc, c, kh, kw) = (ws[0], ws[1], ws[2], ws[3]);
        let groups = oc.div_ceil(8) as u32;
        let sum = (c * kh * kw) as u32;
        let flags = (*relu as u32) | ((residual.is_some() as u32) << 1) | ((pre.is_some() as u32) << 2);
        let pics: Vec<(Id, Id, Option<Id>)> = ops
            .iter()
            .map(|op| match op {
                Op::Conv { x, y, residual, .. } => (*x, *y, *residual),
                _ => unreachable!(),
            })
            .collect();
        let pixels: Vec<u32> = pics.iter().map(|(_, y, _)| (g.shape(*y)[2] * g.shape(*y)[3]) as u32).collect();
        // Tiles of 64 pixels by 64 channels (32 by 32 for layers with few pixels), with the sums
        // split across workgroups when there would be too few to keep the card busy (fewer are
        // needed of the larger ones).
        let all: u32 = pixels.iter().sum();
        let big = all > BIG_ABOVE;
        let (tp, tg, enough) = if big { (64, 8, ENOUGH_GROUPS / 4) } else { (32, 4, ENOUGH_GROUPS) };
        let along = all.div_ceil(tp);
        let tiles = along * groups.div_ceil(tg);
        let mut splits = 1;
        let mut kslice = sum.div_ceil(16) * 16;
        if tiles < enough {
            let want = enough.div_ceil(tiles).min(sum / 64).max(1);
            kslice = sum.div_ceil(want).div_ceil(16) * 16;
            splits = sum.div_ceil(kslice);
        }
        let (xbuf, _) = self.whole(g, *x);
        let (ybuf, _) = self.whole(g, *y);
        let rbuf = residual.map(|r| self.whole(g, r).0);
        let mut p = vec![
            c as u32, oc as u32, kernel[0] as u32, kernel[1] as u32,
            stride[0] as u32, stride[1] as u32, pad[0] as u32, pad[1] as u32,
            dilation[0] as u32, dilation[1] as u32, flags, groups,
            splits, kslice, pre_at, pics.len() as u32,
        ];
        let mut part = 0;
        for (k, (px, py, pr)) in pics.iter().enumerate() {
            if self.whole(g, *px).0 != xbuf || self.whole(g, *py).0 != ybuf || pr.map(|r| self.whole(g, r).0) != rbuf {
                bail!("a paired convolution's pictures aren't stored together");
            }
            let (xs, ys) = (g.shape(*px), g.shape(*py));
            p.extend([
                xs[2] as u32, xs[3] as u32, ys[2] as u32, ys[3] as u32,
                self.whole(g, *px).1 as u32, self.whole(g, *py).1 as u32, pr.map(|r| self.whole(g, r).1 as u32).unwrap_or(0), part,
            ]);
            part += splits * oc as u32 * pixels[k];
        }
        p.resize(16 + 16, 0);
        if let Some(u) = wino {
            let tiles: usize = pics.iter().map(|(_, y, _)| g.shape(*y)[2].div_ceil(2) * g.shape(*y)[3].div_ceil(2)).sum();
            p[12] = 1; // no split sums
            let params = self.uniform(&words(&p));
            let scratch = |n: usize, label| {
                self.device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: (n.max(4) * 4) as u64, usage: wgpu::BufferUsages::STORAGE, mapped_at_creation: false })
            };
            let v = scratch(16 * c * tiles, "winograd inputs");
            let m = scratch(16 * oc * tiles, "winograd sums");
            let res = rbuf.unwrap_or(dummy);
            let into = self.bind_at(WINO_IN, vec![(0, params.as_entire_binding()), (1, xbuf.as_entire_binding()), (5, v.as_entire_binding())]);
            let product = self.bind_at(WINO_BIG, vec![(0, params.as_entire_binding()), (1, v.as_entire_binding()), (2, u.as_entire_binding()), (5, m.as_entire_binding())]);
            let out = self.bind_at(
                WINO_OUT,
                vec![(0, params.as_entire_binding()), (1, m.as_entire_binding()), (3, bbuf.as_entire_binding()), (4, res.as_entire_binding()), (5, ybuf.as_entire_binding())],
            );
            self.calls.extend([
                Call { pipeline: WINO_IN, bind: into, groups: spread(c * tiles), op: index },
                Call { pipeline: WINO_BIG, bind: product, groups: ((tiles as u32).div_ceil(64), groups.div_ceil(8), 16), op: index },
                Call { pipeline: WINO_OUT, bind: out, groups: spread(oc.div_ceil(8) * 8 * tiles.div_ceil(8) * 8), op: index },
            ]);
            return Ok(());
        }
        let params = self.uniform(&words(&p));
        let by = (along, groups.div_ceil(tg), splits);
        let pipeline = if big { CONV_BIG } else { CONV };
        let res = rbuf.unwrap_or(dummy);
        let calls = if splits > 1 {
            let scratch = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("partial sums"),
                size: (part as u64) * 4,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            });
            let first = self.bind(pipeline, [&params, xbuf, wbuf, bbuf, res, &scratch].map(|b| b.as_entire_binding()).to_vec());
            let finish = self.bind_at(
                CONV_FINISH,
                vec![(0, params.as_entire_binding()), (1, scratch.as_entire_binding()), (3, bbuf.as_entire_binding()), (4, res.as_entire_binding()), (5, ybuf.as_entire_binding())],
            );
            let total: usize = pixels.iter().map(|&p| p as usize * oc).sum();
            vec![Call { pipeline, bind: first, groups: by, op: index }, Call { pipeline: CONV_FINISH, bind: finish, groups: spread(total), op: index }]
        } else {
            let bind = self.bind(pipeline, [&params, xbuf, wbuf, bbuf, res, ybuf].map(|b| b.as_entire_binding()).to_vec());
            vec![Call { pipeline, bind, groups: by, op: index }]
        };
        self.calls.extend(calls);
        Ok(())
    }

    fn bind_at(&self, pipeline: usize, entries: Vec<(u32, wgpu::BindingResource<'_>)>) -> wgpu::BindGroup {
        let layout = self.pipelines[pipeline].get_bind_group_layout(0);
        let entries: Vec<wgpu::BindGroupEntry> = entries.into_iter().map(|(binding, resource)| wgpu::BindGroupEntry { binding, resource }).collect();
        self.device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &layout, entries: &entries })
    }

    fn bind(&self, pipeline: usize, entries: Vec<wgpu::BindingResource<'_>>) -> wgpu::BindGroup {
        self.bind_at(pipeline, entries.into_iter().enumerate().map(|(i, r)| (i as u32, r)).collect())
    }

    fn upload(&self, inputs: &[(&str, &[f32])]) -> Result<()> {
        for (name, id, len) in &self.inputs {
            let (_, v) = inputs.iter().find(|(n, _)| n == name).ok_or_else(|| anyhow!("no input {name}"))?;
            if v.len() != *len {
                bail!("input {name} has {} numbers, not {len}", v.len());
            }
            let (b, at) = self.loc[id];
            self.queue.write_buffer(&self.bufs[b], (at * 4) as u64, bytemuck::cast_slice(v));
        }
        Ok(())
    }

    /// Records the calls for operations before `until`.
    fn record(&self, encoder: &mut wgpu::CommandEncoder, until: usize) {
        let n = self.calls.iter().take_while(|c| c.op < until).count();
        self.record_calls(encoder, 0..n);
    }

    fn record_calls(&self, encoder: &mut wgpu::CommandEncoder, which: std::ops::Range<usize>) {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: None, timestamp_writes: None });
        for c in &self.calls[which] {
            pass.set_pipeline(&self.pipelines[c.pipeline]);
            pass.set_bind_group(0, &c.bind, &[]);
            pass.dispatch_workgroups(c.groups.0, c.groups.1, c.groups.2);
        }
    }

    fn read(&self, staging: &wgpu::Buffer, len: usize) -> Result<Vec<f32>> {
        let slice = staging.slice(..(len * 4) as u64);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        self.device.poll(wgpu::PollType::wait_indefinitely()).map_err(|e| anyhow!("graphics card: {e}"))?;
        rx.recv()?.map_err(|e| anyhow!("reading back from the graphics card: {e}"))?;
        let view = slice.get_mapped_range().map_err(|e| anyhow!("reading back from the graphics card: {e:?}"))?;
        // Copied without assuming alignment: a mapped range is only 4-byte aligned on some drivers.
        let out: Vec<f32> = bytemuck::pod_collect_to_vec(&view);
        drop(view);
        staging.unmap();
        Ok(out)
    }

    /// Where each output sits in the staging buffer, and how many numbers it has.
    fn output_spans(&self) -> Vec<(usize, usize)> {
        let lens: Vec<usize> = self.outputs.windows(2).map(|w| w[1].2 - w[0].2).collect();
        self.outputs
            .iter()
            .enumerate()
            .map(|(i, (_, _, offset))| (*offset, lens.get(i).copied().unwrap_or_else(|| (self.staging.size() / 4) as usize - offset)))
            .collect()
    }

    /// One whole run's commands: the named pictures' bytes turned into numbers, every call, then
    /// the outputs copied to the staging buffer.
    fn record_run(&self, pictures: &[String]) -> wgpu::CommandBuffer {
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: None, timestamp_writes: None });
            for (_, _, c) in self.pictures.iter().filter(|(n, _, _)| pictures.contains(n)) {
                pass.set_pipeline(&self.pipelines[c.pipeline]);
                pass.set_bind_group(0, &c.bind, &[]);
                pass.dispatch_workgroups(c.groups.0, c.groups.1, c.groups.2);
            }
        }
        self.record_calls(&mut encoder, 0..self.calls.len());
        for ((_, id, _), (offset, len)) in self.outputs.iter().zip(self.output_spans()) {
            let (b, at) = self.loc[id];
            encoder.copy_buffer_to_buffer(&self.bufs[b], (at * 4) as u64, &self.staging, (offset * 4) as u64, Some((len * 4) as u64));
        }
        encoder.finish()
    }

    /// One run: the outputs by name. The commands were recorded during the last run, so the card
    /// starts at once, and the next run's are recorded while it works.
    #[cfg(test)]
    pub fn run(&mut self, inputs: &[(&str, &[f32])]) -> Result<Vec<(String, Vec<f32>)>> {
        self.run_pictures(&[], inputs)
    }

    /// The same, with some inputs sent as pictures' bytes (each pixel's colors in turn; the
    /// input is each byte / 255, as planes of each color) and the rest as numbers.
    pub fn run_pictures(&mut self, pictures: &[(&str, &[u8])], inputs: &[(&str, &[f32])]) -> Result<Vec<(String, Vec<f32>)>> {
        let mut names = vec![];
        for (name, bytes) in pictures {
            let (_, buf, _) = self.pictures.iter().find(|(n, _, _)| n == name).ok_or_else(|| anyhow!("{name} isn't a picture input"))?;
            let len = self.inputs.iter().find(|(n, _, _)| n == name).map(|i| i.2).unwrap_or(0);
            if bytes.len() != len {
                bail!("picture {name} has {} bytes, not {len}", bytes.len());
            }
            // Writes come in fours of bytes.
            let whole = bytes.len() / 4 * 4;
            if whole > 0 {
                self.queue.write_buffer(buf, 0, &bytes[..whole]);
            }
            if whole < bytes.len() {
                let mut last = [0u8; 4];
                last[..bytes.len() - whole].copy_from_slice(&bytes[whole..]);
                self.queue.write_buffer(buf, whole as u64, &last);
            }
            names.push(name.to_string());
        }
        for (name, id, len) in &self.inputs {
            if names.contains(name) {
                continue;
            }
            let (_, v) = inputs.iter().find(|(n, _)| n == name).ok_or_else(|| anyhow!("no input {name}"))?;
            if v.len() != *len {
                bail!("input {name} has {} numbers, not {len}", v.len());
            }
            let (b, at) = self.loc[id];
            self.queue.write_buffer(&self.bufs[b], (at * 4) as u64, bytemuck::cast_slice(v));
        }
        let commands = match self.ready.take() {
            Some((n, c)) if n == names => c,
            _ => self.record_run(&names),
        };
        self.queue.submit([commands]);
        let next = self.record_run(&names);
        self.ready = Some((names, next));
        let spans = self.output_spans();
        let total = spans.last().map(|(o, l)| o + l).unwrap_or(0);
        let all = self.read(&self.staging, total)?;
        Ok(self.outputs.iter().zip(spans).map(|((name, _, _), (o, l))| (name.clone(), all[o..o + l].to_vec())).collect())
    }

    /// Runs operations up to and including `op`, and reads back its output (for checking layer
    /// by layer).
    pub fn value_after(&self, g: &Graph, inputs: &[(&str, &[f32])], op: usize) -> Result<Vec<f32>> {
        self.upload(inputs)?;
        let id = g.root(g.ops[op].output());
        let len = g.values[id].len();
        let staging = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("check"),
            size: (len.max(4) * 4) as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        self.record(&mut encoder, self.runs_at.get(&op).copied().unwrap_or(op) + 1);
        let (b, at) = self.loc[&id];
        encoder.copy_buffer_to_buffer(&self.bufs[b], (at * 4) as u64, &staging, 0, Some((len * 4) as u64));
        self.queue.submit([encoder.finish()]);
        self.read(&staging, len)
    }

    /// How long each operation takes on the card, in milliseconds (by operation), if the card
    /// can time its work.
    pub fn profile(&self, inputs: &[(&str, &[f32])]) -> Result<Vec<(usize, f64)>> {
        if !self.device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            bail!("this graphics card can't time its work");
        }
        self.upload(inputs)?;
        let n = self.calls.len() as u32;
        let set = self.device.create_query_set(&wgpu::QuerySetDescriptor { label: None, ty: wgpu::QueryType::Timestamp, count: n * 2 });
        let size = (n as u64) * 16;
        let resolve = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size,
            usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let back = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        for (i, c) in self.calls.iter().enumerate() {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: None,
                timestamp_writes: Some(wgpu::ComputePassTimestampWrites {
                    query_set: &set,
                    beginning_of_pass_write_index: Some(i as u32 * 2),
                    end_of_pass_write_index: Some(i as u32 * 2 + 1),
                }),
            });
            pass.set_pipeline(&self.pipelines[c.pipeline]);
            pass.set_bind_group(0, &c.bind, &[]);
            pass.dispatch_workgroups(c.groups.0, c.groups.1, c.groups.2);
        }
        encoder.resolve_query_set(&set, 0..n * 2, &resolve, 0);
        encoder.copy_buffer_to_buffer(&resolve, 0, &back, 0, Some(size));
        self.queue.submit([encoder.finish()]);
        let slice = back.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        self.device.poll(wgpu::PollType::wait_indefinitely()).map_err(|e| anyhow!("graphics card: {e}"))?;
        rx.recv()?.map_err(|e| anyhow!("{e}"))?;
        let view = slice.get_mapped_range().map_err(|e| anyhow!("{e:?}"))?;
        // Copied without assuming alignment: AMD's mapped ranges aren't 8-byte aligned (this panicked).
        let stamps: Vec<u64> = bytemuck::pod_collect_to_vec(&view);
        drop(view);
        back.unmap();
        let period = self.queue.get_timestamp_period() as f64 / 1e6;
        let mut by_op: Vec<(usize, f64)> = vec![];
        let each = std::env::var_os("PANORAM_PROFILE_CALLS").is_some();
        for (i, c) in self.calls.iter().enumerate() {
            let ms = stamps[i * 2 + 1].saturating_sub(stamps[i * 2]) as f64 * period;
            if each {
                eprintln!("{ms:8.4} ms  op #{} {} {:?}", c.op, PIPELINES[c.pipeline], c.groups);
            }
            match by_op.last_mut() {
                Some((op, t)) if *op == c.op => *t += ms,
                _ => by_op.push((c.op, ms)),
            }
        }
        Ok(by_op)
    }
}

/// Logs how long setting up a shader took, when it's slow (some drivers compile slowly).
struct Timed(&'static str, std::time::Instant);

impl Drop for Timed {
    fn drop(&mut self) {
        let t = self.1.elapsed();
        if t.as_millis() > 500 || std::env::var("PANORAM_PROFILE_ALL").is_ok() {
            crate::logs::append("neural", &format!("{} took {} ms to set up", self.0, t.as_millis()));
            eprintln!("{} took {} ms to set up", self.0, t.as_millis());
        }
    }
}

/// 3x3 weights turned for Winograd F(2x2, 3x3): U = G g G^T for each output and input channel,
/// packed [ξ of 16][group of 8 outputs][input channel][8].
fn winograd_weights(w: &[f32], oc: usize, c: usize) -> Vec<f32> {
    let groups = oc.div_ceil(8);
    let mut out = vec![0f32; 16 * groups * c * 8];
    let gm = [[1.0, 0.0, 0.0], [0.5, 0.5, 0.5], [0.5, -0.5, 0.5], [0.0, 0.0, 1.0]];
    for o in 0..oc {
        for i in 0..c {
            let k = &w[(o * c + i) * 9..(o * c + i) * 9 + 9];
            // G g: 4x3, then (G g) G^T: 4x4.
            let mut gg = [[0f32; 3]; 4];
            for a in 0..4 {
                for b in 0..3 {
                    gg[a][b] = (0..3).map(|j| gm[a][j] * k[j * 3 + b]).sum();
                }
            }
            for a in 0..4 {
                for b in 0..4 {
                    let u: f32 = (0..3).map(|j| gg[a][j] * gm[b][j]).sum();
                    out[(((a * 4 + b) * groups + o / 8) * c + i) * 8 + o % 8] = u;
                }
            }
        }
    }
    out
}

/// The outputs of a convolution and of its pair, if it has one.
fn ops_of(g: &Graph, second: &HashMap<usize, usize>, index: usize, op: &Op) -> Vec<Id> {
    let mut ys = vec![op.output()];
    if let Some(&i) = second.get(&index) {
        ys.push(g.ops[i].output());
    }
    ys
}

/// Joins along their first real dimension (one block each) that feed only another such join
/// are run as one: for the first of each such set, its members in order (the outermost last).
/// Only when all the parts are ready before the first member, there are at most GATHER_PARTS of
/// them, and none is a constant.
fn joins(g: &Graph) -> HashMap<usize, Vec<usize>> {
    let flat = |op: &Op| matches!(op, Op::Concat { y, axis, .. } if g.shape(*y)[..*axis].iter().product::<usize>() == 1);
    let mut readers: HashMap<Id, Vec<usize>> = HashMap::new();
    let mut maker: HashMap<Id, usize> = HashMap::new();
    for (i, op) in g.ops.iter().enumerate() {
        for v in op.inputs() {
            readers.entry(g.root(v)).or_default().push(i);
        }
        maker.insert(g.root(op.output()), i);
    }
    // The join each flat join feeds, when that's all it feeds.
    let mut parent: HashMap<usize, usize> = HashMap::new();
    for (i, op) in g.ops.iter().enumerate() {
        if flat(op) {
            if let Some(&[j]) = readers.get(&g.root(op.output())).map(|r| r.as_slice()) {
                if flat(&g.ops[j]) {
                    parent.insert(i, j);
                }
            }
        }
    }
    let mut out = HashMap::new();
    for (top, op) in g.ops.iter().enumerate() {
        if !flat(op) || parent.contains_key(&top) {
            continue;
        }
        let mut members: Vec<usize> = (0..top).filter(|&i| {
            let mut at = i;
            while let Some(&p) = parent.get(&at) {
                if p == top {
                    return true;
                }
                at = p;
            }
            false
        }).collect();
        if members.is_empty() {
            continue;
        }
        members.push(top);
        let (parts, _) = join_parts(g, top, &members);
        let ready = parts.iter().all(|p| maker.get(&g.root(*p)).is_none_or(|&m| m < members[0]));
        let constant = parts.iter().any(|p| g.values[g.root(*p)].data.is_some());
        if ready && !constant && parts.len() <= GATHER_PARTS {
            out.insert(members[0], members);
        }
    }
    out
}

/// A set of joins' parts in order, and where each inner join's output starts in the outermost.
fn join_parts(g: &Graph, top: usize, members: &[usize]) -> (Vec<Id>, Vec<(Id, usize)>) {
    fn walk(g: &Graph, op: usize, members: &[usize], parts: &mut Vec<Id>, starts: &mut Vec<(Id, usize)>, at: &mut usize) {
        let Op::Concat { xs, .. } = &g.ops[op] else { unreachable!() };
        for &x in xs {
            let inner = members.iter().copied().find(|&m| g.root(g.ops[m].output()) == g.root(x));
            match inner {
                Some(m) => {
                    starts.push((g.root(x), *at));
                    walk(g, m, members, parts, starts, at);
                }
                None => {
                    parts.push(x);
                    *at += g.values[x].len();
                }
            }
        }
    }
    let (mut parts, mut starts, mut at) = (vec![], vec![], 0);
    walk(g, top, members, &mut parts, &mut starts, &mut at);
    (parts, starts)
}
