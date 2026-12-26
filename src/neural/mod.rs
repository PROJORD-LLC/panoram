//! Panoram's own engine for its learned models: reads the network the trainer exports (ONNX),
//! and runs it on the graphics card through wgpu (Direct3D 12, Metal or Vulkan), or on the
//! processor when there's no graphics card it can use. It runs only the operations Panoram's
//! models use, so it's small; each is checked against the processor version here, and the whole
//! network against ONNX Runtime in a developer build (`Panoram --skill-compare <model>`).

pub mod awake;
pub(crate) mod cpu;
mod gpu;
mod graph;
pub(crate) mod onnx;
pub mod kokoro;
pub mod quant;
pub mod speech;
pub mod speech_cpu;

use anyhow::Result;
use std::collections::HashMap;

pub use graph::Graph;

pub struct Engine {
    graph: Graph,
    gpu: Option<gpu::Gpu>,
    /// Why the graphics card isn't used, when it isn't.
    pub why_cpu: Option<String>,
}

impl Engine {
    /// The network in `onnx` (the bytes of an ONNX file), on the graphics card if there's one.
    pub fn load(onnx: &[u8]) -> Result<Engine> {
        let mut e = Engine::load_cpu(onnx)?;
        match gpu::Gpu::new(&e.graph) {
            Ok(g) => e.gpu = Some(g),
            Err(err) => e.why_cpu = Some(format!("{err:#}")),
        }
        Ok(e)
    }

    /// The same, with the weights named in `take` handed back instead of loaded: numbers a model
    /// carries for steps done outside the engine (the voice print's last layer, voiceprint.rs).
    pub fn load_taking(onnx: &[u8], take: &[&str], cpu_only: bool) -> Result<(Engine, HashMap<String, Vec<f32>>)> {
        let mut model = onnx::parse(onnx)?;
        let mut taken = HashMap::new();
        model.weights.retain(|w| {
            if take.contains(&w.name.as_str()) {
                taken.insert(w.name.clone(), w.floats.clone());
                false
            } else {
                true
            }
        });
        let mut e = Engine { graph: Graph::load(&model)?, gpu: None, why_cpu: Some("asked for the processor".into()) };
        if !cpu_only {
            match gpu::Gpu::new(&e.graph) {
                Ok(g) => {
                    e.gpu = Some(g);
                    e.why_cpu = None;
                }
                Err(err) => e.why_cpu = Some(format!("{err:#}")),
            }
        }
        Ok((e, taken))
    }

    /// One run, on the graphics card if there's one: each output's numbers by name.
    pub fn run_once(&mut self, inputs: &[(&str, &[f32])]) -> Result<HashMap<String, Vec<f32>>> {
        let out = match &mut self.gpu {
            Some(g) => g.run_pictures(&[], inputs)?,
            None => cpu::run(&self.graph, inputs)?,
        };
        Ok(out.into_iter().collect())
    }

    /// The network on the processor only.
    pub fn load_cpu(onnx: &[u8]) -> Result<Engine> {
        let model = onnx::parse(onnx)?;
        Ok(Engine { graph: Graph::load(&model)?, gpu: None, why_cpu: Some("asked for the processor".into()) })
    }

    /// Where it runs, for logs.
    pub fn describe(&self) -> String {
        match &self.gpu {
            Some(g) => format!("graphics card: {}", g.adapter),
            None => format!("processor ({})", self.why_cpu.as_deref().unwrap_or("no graphics card")),
        }
    }

    /// The inputs' names and sizes.
    pub fn inputs(&self) -> Vec<(String, Vec<usize>)> {
        self.graph.inputs.iter().map(|(n, id)| (n.clone(), self.graph.shape(*id).to_vec())).collect()
    }

    /// One run: each output's numbers by name.
    #[cfg(test)]
    pub fn run(&mut self, inputs: &[(&str, &[f32])]) -> Result<HashMap<String, Vec<f32>>> {
        let out = match &mut self.gpu {
            Some(g) => g.run(inputs)?,
            None => cpu::run(&self.graph, inputs)?,
        };
        Ok(out.into_iter().collect())
    }

    /// The same, with some inputs given as pictures' bytes: each pixel's colors in turn, for an
    /// input of [1, colors, height, width] that is each byte / 255. On the graphics card the
    /// bytes are sent as they are (a quarter the size) and turned into numbers there.
    pub fn run_pictures(&mut self, pictures: &[(&str, &[u8])], inputs: &[(&str, &[f32])]) -> Result<HashMap<String, Vec<f32>>> {
        if let Some(g) = &mut self.gpu {
            return Ok(g.run_pictures(pictures, inputs)?.into_iter().collect());
        }
        let planes: Vec<(&str, Vec<f32>)> = pictures.iter().map(|(n, b)| Ok((*n, self.planes(n, b)?))).collect::<Result<_>>()?;
        let mut all: Vec<(&str, &[f32])> = planes.iter().map(|(n, v)| (*n, v.as_slice())).collect();
        all.extend(inputs.iter().copied());
        Ok(cpu::run(&self.graph, &all)?.into_iter().collect())
    }

    /// A picture's bytes as input `name`'s numbers: each color's plane, each byte / 255.
    pub fn planes(&self, name: &str, bytes: &[u8]) -> Result<Vec<f32>> {
        let id = self.graph.inputs.iter().find(|(n, _)| n == name).map(|(_, id)| *id).ok_or_else(|| anyhow::anyhow!("no input {name}"))?;
        let colors = self.graph.shape(id).get(1).copied().unwrap_or(1).max(1);
        let pixels = bytes.len() / colors;
        let mut planes = vec![0f32; bytes.len()];
        for (i, px) in bytes.chunks_exact(colors).enumerate() {
            for c in 0..colors {
                planes[c * pixels + i] = px[c] as f32 / 255.0;
            }
        }
        Ok(planes)
    }

    /// Runs every operation on the processor and, if there is one, the graphics card, and lists
    /// the largest difference after each: where a wrong result first appears.
    pub fn layer_by_layer(&self, inputs: &[(&str, &[f32])]) -> Result<Vec<(String, usize, f32)>> {
        let g = &self.graph;
        let mut r = cpu::Run::new(g);
        for (name, id) in &g.inputs {
            if let Some((_, v)) = inputs.iter().find(|(n, _)| n == name) {
                r.set(*id, v.to_vec());
            }
        }
        let mut rows = vec![];
        for (i, op) in g.ops.iter().enumerate() {
            let want = r.op(op)?;
            let diff = match &self.gpu {
                Some(gpu) => max_diff(&want, &gpu.value_after(g, inputs, i)?),
                None => 0.0,
            };
            rows.push((format!("{} → {}", op.name(), g.values[op.output()].name), want.len(), diff));
            r.set(op.output(), want);
        }
        Ok(rows)
    }

    /// Each operation's time on the graphics card, slowest first: (operation, its size, ms).
    pub fn profile(&self, inputs: &[(&str, &[f32])]) -> Result<Vec<(String, f64)>> {
        let gpu = self.gpu.as_ref().ok_or_else(|| anyhow::anyhow!("not on a graphics card"))?;
        let g = &self.graph;
        let mut rows: Vec<(String, f64)> = gpu
            .profile(inputs)?
            .into_iter()
            .map(|(i, ms)| {
                let op = &g.ops[i];
                let shapes: Vec<String> = op.inputs().iter().take(2).map(|&v| format!("{:?}", g.shape(v))).collect();
                (format!("#{i} {} {} → {:?}", op.name(), shapes.join(" "), g.shape(op.output())), ms)
            })
            .collect();
        rows.sort_by(|a, b| b.1.total_cmp(&a.1));
        Ok(rows)
    }

    /// The same run on the processor (for comparing).
    pub fn run_cpu(&self, inputs: &[(&str, &[f32])]) -> Result<HashMap<String, Vec<f32>>> {
        Ok(cpu::run(&self.graph, inputs)?.into_iter().collect())
    }
}

/// The largest difference between two lists of numbers, relative to the size of the numbers
/// (so 1e-3 means "agrees to about three digits").
pub fn max_diff(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() {
        return f32::INFINITY;
    }
    let scale = a.iter().fold(1f32, |m, v| m.max(v.abs()));
    a.iter().zip(b).fold(0f32, |m, (x, y)| if x.is_nan() != y.is_nan() { f32::INFINITY } else { m.max((x - y).abs() / scale) })
}

/// Repeatable numbers for test inputs, between `lo` and `hi`.
pub fn sample(n: usize, seed: u64, lo: f32, hi: f32) -> Vec<f32> {
    let mut s = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    (0..n)
        .map(|_| {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            lo + (hi - lo) * ((s >> 40) as f32 / (1u64 << 24) as f32)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::graph::{BinaryKind, Graph, Op, Value};
    use super::*;

    fn value(g: &mut Graph, name: &str, shape: &[usize], data: Option<Vec<f32>>) -> usize {
        g.values.push(Value { name: name.into(), shape: shape.to_vec(), data, alias: None });
        g.values.len() - 1
    }

    /// A small network with one of each operation, in the shapes Panoram's models use them.
    fn small() -> Graph {
        let mut g = Graph { values: vec![], ops: vec![], inputs: vec![], outputs: vec![], pairs: vec![] };
        let x = value(&mut g, "x", &[1, 3, 19, 23], None);
        let side = value(&mut g, "side", &[1, 4], None);
        g.inputs = vec![("x".into(), x), ("side".into(), side)];
        let mean = value(&mut g, "mean", &[1, 3, 1, 1], Some(vec![0.4, 0.5, 0.6]));
        let centered = value(&mut g, "centered", &[1, 3, 19, 23], None);
        g.ops.push(Op::Binary { a: x, b: mean, y: centered, kind: BinaryKind::Sub });
        // 7x7 stride 2 (the stem), 11 channels so the last group of eight is partial.
        let w1 = value(&mut g, "w1", &[11, 3, 7, 7], Some(sample(11 * 3 * 49, 1, -0.3, 0.3)));
        let b1 = value(&mut g, "b1", &[11], Some(sample(11, 2, -0.1, 0.1)));
        let c1 = value(&mut g, "c1", &[1, 11, 10, 12], None);
        g.ops.push(Op::Conv { x: centered, w: w1, b: Some(b1), y: c1, kernel: [7, 7], stride: [2, 2], pad: [3, 3, 3, 3], dilation: [1, 1], residual: None, relu: true, pre: None });
        let p = value(&mut g, "p", &[1, 11, 5, 6], None);
        g.ops.push(Op::MaxPool { x: c1, y: p, kernel: [3, 3], stride: [2, 2], pad: [1, 1, 1, 1] });
        // 3x3 with a shortcut, as in a residual block.
        let w2 = value(&mut g, "w2", &[11, 11, 3, 3], Some(sample(11 * 11 * 9, 3, -0.2, 0.2)));
        let c2 = value(&mut g, "c2", &[1, 11, 5, 6], None);
        g.ops.push(Op::Conv { x: p, w: w2, b: None, y: c2, kernel: [3, 3], stride: [1, 1], pad: [1, 1, 1, 1], dilation: [1, 1], residual: Some(p), relu: true, pre: None });
        let pooled = value(&mut g, "pooled", &[1, 11, 1, 1], None);
        g.ops.push(Op::GlobalAvgPool { x: c2, y: pooled });
        let flat = value(&mut g, "flat", &[1, 11], None);
        g.values[flat].alias = Some(pooled);
        let joined = value(&mut g, "joined", &[1, 15], None);
        g.ops.push(Op::Concat { xs: vec![flat, side], y: joined, axis: 1 });
        let w3 = value(&mut g, "w3", &[9, 15], Some(sample(9 * 15, 4, -0.5, 0.5)));
        let b3 = value(&mut g, "b3", &[9], Some(sample(9, 5, -0.1, 0.1)));
        let h = value(&mut g, "h", &[1, 9], None);
        g.ops.push(Op::Gemm { a: joined, b: w3, c: Some(b3), y: h, alpha: 1.0, beta: 1.0, trans_a: false, trans_b: true, relu: true });
        let w4 = value(&mut g, "w4", &[9, 5], Some(sample(9 * 5, 6, -0.5, 0.5)));
        let out = value(&mut g, "out", &[1, 5], None);
        g.ops.push(Op::Gemm { a: h, b: w4, c: None, y: out, alpha: 0.5, beta: 1.0, trans_a: false, trans_b: false, relu: false });
        let half = value(&mut g, "half", &[1], Some(vec![2.0]));
        let scaled = value(&mut g, "scaled", &[1, 5], None);
        g.ops.push(Op::Binary { a: out, b: half, y: scaled, kind: BinaryKind::Div });
        let r = value(&mut g, "r", &[1, 5], None);
        g.ops.push(Op::Relu { x: scaled, y: r });
        g.outputs = vec![("out".into(), scaled), ("r".into(), r)];
        // Merges the first step (subtracting each channel's mean) into the first convolution.
        g.fuse();
        assert!(matches!(g.ops[0], Op::Conv { pre: Some(_), .. }));
        g
    }

    /// Two pictures of different sizes through the same two convolutions (one with a shortcut),
    /// as the frame and the square go through one backbone.
    fn two_pictures() -> Graph {
        let mut g = Graph { values: vec![], ops: vec![], inputs: vec![], outputs: vec![], pairs: vec![] };
        let w1 = value(&mut g, "w1", &[20, 3, 3, 3], Some(sample(20 * 27, 11, -0.3, 0.3)));
        let b1 = value(&mut g, "b1", &[20], Some(sample(20, 12, -0.1, 0.1)));
        let w2 = value(&mut g, "w2", &[20, 20, 3, 3], Some(sample(20 * 180, 13, -0.2, 0.2)));
        let mut pooled = vec![];
        for (name, h, w) in [("a", 13, 17), ("b", 6, 5)] {
            let x = value(&mut g, name, &[1, 3, h, w], None);
            g.inputs.push((name.into(), x));
            let c1 = value(&mut g, &format!("{name}1"), &[1, 20, h, w], None);
            g.ops.push(Op::Conv { x, w: w1, b: Some(b1), y: c1, kernel: [3, 3], stride: [1, 1], pad: [1, 1, 1, 1], dilation: [1, 1], residual: None, relu: true, pre: None });
            let c2 = value(&mut g, &format!("{name}2"), &[1, 20, h, w], None);
            g.ops.push(Op::Conv { x: c1, w: w2, b: None, y: c2, kernel: [3, 3], stride: [1, 1], pad: [1, 1, 1, 1], dilation: [1, 1], residual: Some(c1), relu: true, pre: None });
            let p = value(&mut g, &format!("{name}p"), &[1, 20, 1, 1], None);
            g.ops.push(Op::GlobalAvgPool { x: c2, y: p });
            pooled.push(p);
        }
        let joined = value(&mut g, "joined", &[1, 40, 1, 1], None);
        g.ops.push(Op::Concat { xs: pooled, y: joined, axis: 1 });
        g.outputs = vec![("joined".into(), joined)];
        g.pair();
        g
    }

    #[test]
    fn processor_operations_are_right() {
        // A 1x1 convolution and a fully connected layer worked by hand.
        let mut g = Graph { values: vec![], ops: vec![], inputs: vec![], outputs: vec![], pairs: vec![] };
        let x = value(&mut g, "x", &[1, 2, 1, 2], None);
        let w = value(&mut g, "w", &[1, 2, 1, 1], Some(vec![1.0, -1.0]));
        let y = value(&mut g, "y", &[1, 1, 1, 2], None);
        g.ops.push(Op::Conv { x, w, b: None, y, kernel: [1, 1], stride: [1, 1], pad: [0; 4], dilation: [1, 1], residual: None, relu: false, pre: None });
        g.inputs = vec![("x".into(), x)];
        g.outputs = vec![("y".into(), y)];
        let out = cpu::run(&g, &[("x", &[1.0, 2.0, 5.0, 1.0])]).unwrap();
        assert_eq!(out[0].1, vec![-4.0, 1.0]);
        let g = small();
        let x = sample(3 * 19 * 23, 7, 0.0, 1.0);
        let out = cpu::run(&g, &[("x", &x), ("side", &[0.1, -0.2, 0.3, 1.0])]).unwrap();
        assert_eq!(out[0].1.len(), 5);
        assert!(out[1].1.iter().all(|v| *v >= 0.0));
        assert!(out.iter().all(|(_, v)| v.iter().all(|x| x.is_finite())));
    }

    /// The engine on the graphics card, or None if this computer has none (or only a software one,
    /// as in a container, where the app runs on the processor too). Any other failure
    /// (a shader that doesn't compile, say) fails the test rather than skipping it.
    fn card(g: &Graph) -> Option<gpu::Gpu> {
        match gpu::Gpu::new(g) {
            Ok(gpu) => Some(gpu),
            Err(e) if ["no graphics card", "only a software graphics device"].iter().any(|w| format!("{e:#}").starts_with(w)) => {
                eprintln!("no graphics card to test on: {e:#}");
                None
            }
            Err(e) => panic!("setting up on the graphics card: {e:#}"),
        }
    }

    #[test]
    fn graphics_card_matches_the_processor() {
        let g = small();
        let Some(gpu) = card(&g) else { return };
        let x = sample(3 * 19 * 23, 7, 0.0, 1.0);
        let inputs: [(&str, &[f32]); 2] = [("x", &x), ("side", &[0.1, -0.2, 0.3, 1.0])];
        let e = Engine { graph: g, gpu: Some(gpu), why_cpu: None };
        for (name, _, diff) in e.layer_by_layer(&inputs).unwrap() {
            assert!(diff < 1e-5, "{name} differs by {diff}");
        }
        let mut e = e;
        let want = e.run_cpu(&inputs).unwrap();
        let got = e.run(&inputs).unwrap();
        for (name, v) in &want {
            assert!(max_diff(v, &got[name]) < 1e-5, "{name}");
        }
    }

    #[test]
    fn heads_run_as_one_match_the_processor() {
        let mut g = Graph { values: vec![], ops: vec![], inputs: vec![], outputs: vec![], pairs: vec![] };
        let x = value(&mut g, "x", &[1, 37], None);
        g.inputs.push(("x".into(), x));
        let heads: [(usize, bool, bool, f32, f32, bool); 4] =
            [(5, true, false, 1.0, 1.0, false), (3, false, true, 0.5, 2.0, false), (7, true, true, 1.5, 0.25, false), (4, true, true, 1.0, 1.0, true)];
        for (i, (n, trans_b, bias, alpha, beta, relu)) in heads.into_iter().enumerate() {
            let shape = if trans_b { [n, 37] } else { [37, n] };
            let w = value(&mut g, &format!("w{i}"), &shape, Some(sample(37 * n, 40 + i as u64, -1.0, 1.0)));
            let c = bias.then(|| value(&mut g, &format!("c{i}"), &[n], Some(sample(n, 50 + i as u64, -1.0, 1.0))));
            let y = value(&mut g, &format!("y{i}"), &[1, n], None);
            g.ops.push(Op::Gemm { a: x, b: w, c, y, alpha, beta, trans_a: false, trans_b, relu });
            g.outputs.push((format!("y{i}"), y));
        }
        let Some(gpu) = card(&g) else { return };
        let x = sample(37, 60, -1.0, 1.0);
        let mut e = Engine { graph: g, gpu: Some(gpu), why_cpu: None };
        let want = e.run_cpu(&[("x", &x)]).unwrap();
        let got = e.run(&[("x", &x)]).unwrap();
        for (name, v) in &want {
            assert!(max_diff(v, &got[name]) < 1e-5, "{name}");
        }
        for (name, _, diff) in e.layer_by_layer(&[("x", &x)]).unwrap() {
            assert!(diff < 1e-5, "{name} differs by {diff}");
        }
    }

    #[test]
    fn joins_of_joins_match_the_processor() {
        let mut g = Graph { values: vec![], ops: vec![], inputs: vec![], outputs: vec![], pairs: vec![] };
        let a = value(&mut g, "a", &[1, 5], None);
        let b = value(&mut g, "b", &[1, 3], None);
        let d = value(&mut g, "d", &[1, 2], None);
        let e = value(&mut g, "e", &[1, 4], None);
        for (n, v) in [("a", a), ("b", b), ("d", d), ("e", e)] {
            g.inputs.push((n.into(), v));
        }
        // A part made by an operation, then joins feeding joins; the innermost is also an output.
        let two = value(&mut g, "two", &[1], Some(vec![2.0]));
        let doubled = value(&mut g, "doubled", &[1, 3], None);
        g.ops.push(Op::Binary { a: b, b: two, y: doubled, kind: BinaryKind::Mul });
        let row = value(&mut g, "row", &[1, 8], None);
        g.ops.push(Op::Concat { xs: vec![a, doubled], y: row, axis: 1 });
        let mid = value(&mut g, "mid", &[1, 10], None);
        g.ops.push(Op::Concat { xs: vec![row, d], y: mid, axis: 1 });
        let all = value(&mut g, "all", &[1, 14], None);
        g.ops.push(Op::Concat { xs: vec![e, mid], y: all, axis: 1 });
        g.outputs.push(("row".into(), row));
        g.outputs.push(("all".into(), all));
        let Some(gpu) = card(&g) else { return };
        let (va, vb, vd, ve) = (sample(5, 70, -1.0, 1.0), sample(3, 71, -1.0, 1.0), sample(2, 72, -1.0, 1.0), sample(4, 73, -1.0, 1.0));
        let inputs: [(&str, &[f32]); 4] = [("a", &va), ("b", &vb), ("d", &vd), ("e", &ve)];
        let mut e = Engine { graph: g, gpu: Some(gpu), why_cpu: None };
        let want = e.run_cpu(&inputs).unwrap();
        let got = e.run(&inputs).unwrap();
        for (name, v) in &want {
            assert_eq!(v, &got[name], "{name}");
        }
        for (name, _, diff) in e.layer_by_layer(&inputs).unwrap() {
            assert!(diff == 0.0, "{name} differs by {diff}");
        }
    }

    #[test]
    fn pictures_sent_as_bytes_match_the_processor() {
        let g = two_pictures();
        let Some(gpu) = card(&g) else { return };
        // Odd sizes, so the last write isn't a whole four bytes.
        let bytes = |n: usize, seed| sample(n, seed, 0.0, 255.99).into_iter().map(|v| v as u8).collect::<Vec<u8>>();
        let (a, b) = (bytes(3 * 13 * 17, 31), bytes(3 * 6 * 5, 32));
        let mut e = Engine { graph: g, gpu: Some(gpu), why_cpu: None };
        let (pa, pb) = (e.planes("a", &a).unwrap(), e.planes("b", &b).unwrap());
        let want = e.run_cpu(&[("a", &pa), ("b", &pb)]).unwrap();
        for _ in 0..2 {
            let got = e.run_pictures(&[("a", &a), ("b", &b)], &[]).unwrap();
            for (name, v) in &want {
                assert!(max_diff(v, &got[name]) < 1e-5, "{name}");
            }
        }
        // Then as numbers again: the commands recorded for pictures aren't reused.
        let got = e.run(&[("a", &pa), ("b", &pb)]).unwrap();
        for (name, v) in &want {
            assert!(max_diff(v, &got[name]) < 1e-5, "{name}");
        }
    }

    #[test]
    fn paired_convolutions_match_the_processor() {
        let g = two_pictures();
        assert_eq!(g.pairs.len(), 2, "both convolutions are paired");
        let Some(gpu) = card(&g) else { return };
        let (a, b) = (sample(3 * 13 * 17, 21, 0.0, 1.0), sample(3 * 6 * 5, 22, 0.0, 1.0));
        let inputs: [(&str, &[f32]); 2] = [("a", &a), ("b", &b)];
        let mut e = Engine { graph: g, gpu: Some(gpu), why_cpu: None };
        for (name, _, diff) in e.layer_by_layer(&inputs).unwrap() {
            assert!(diff < 1e-5, "{name} differs by {diff}");
        }
        let want = e.run_cpu(&inputs).unwrap();
        let got = e.run(&inputs).unwrap();
        assert!(max_diff(&want["joined"], &got["joined"]) < 1e-5);
    }
}
