//! A learned model's network as a list of operations on numbered values, with every value's size
//! worked out ahead (Panoram's models have fixed sizes). Renaming steps (Identity, Flatten,
//! Unsqueeze, Reshape) cost nothing: the new value shares the old one's numbers. Steps that can
//! run as one pass are merged: a convolution with the ReLU after it, and with the shortcut it's
//! added to; a fully connected layer with its ReLU.
//!
//! Only the operations Panoram's models use are here. A model using another one fails to load
//! with its name, and gets added here (with its check against the processor version in neural::tests).

use super::onnx::{self, Attr};
use anyhow::{anyhow, bail, Context, Result};
use std::collections::HashMap;

pub type Id = usize;

#[derive(Debug, Clone)]
pub struct Value {
    pub name: String,
    pub shape: Vec<usize>,
    /// A weight or constant.
    pub data: Option<Vec<f32>>,
    /// Shares this other value's numbers (a renaming step).
    pub alias: Option<Id>,
}

impl Value {
    pub fn len(&self) -> usize {
        self.shape.iter().product()
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BinaryKind {
    Add,
    Sub,
    Mul,
    Div,
}

#[derive(Debug, Clone)]
pub enum Op {
    /// 2D convolution over (1, C, H, W), weights (OC, C, KH, KW).
    Conv {
        x: Id,
        w: Id,
        b: Option<Id>,
        y: Id,
        kernel: [usize; 2],
        stride: [usize; 2],
        /// Top, left, bottom, right.
        pad: [usize; 4],
        dilation: [usize; 2],
        /// Added to the result before the ReLU.
        residual: Option<Id>,
        relu: bool,
        /// Each input channel's numbers are first multiplied and shifted: C scales, then C shifts
        /// (an input's normalization, merged in). The padding stays 0, as when it was its own step.
        pre: Option<Vec<f32>>,
    },
    MaxPool { x: Id, y: Id, kernel: [usize; 2], stride: [usize; 2], pad: [usize; 4] },
    GlobalAvgPool { x: Id, y: Id },
    /// a (op) b with numpy broadcasting.
    Binary { a: Id, b: Id, y: Id, kind: BinaryKind },
    Relu { x: Id, y: Id },
    Concat { xs: Vec<Id>, y: Id, axis: usize },
    /// y = alpha * a' x b' + beta * c, where ' transposes when asked.
    Gemm { a: Id, b: Id, c: Option<Id>, y: Id, alpha: f32, beta: f32, trans_a: bool, trans_b: bool, relu: bool },
}

impl Op {
    pub fn output(&self) -> Id {
        match self {
            Op::Conv { y, .. }
            | Op::MaxPool { y, .. }
            | Op::GlobalAvgPool { y, .. }
            | Op::Binary { y, .. }
            | Op::Relu { y, .. }
            | Op::Concat { y, .. }
            | Op::Gemm { y, .. } => *y,
        }
    }

    pub fn inputs(&self) -> Vec<Id> {
        match self {
            Op::Conv { x, w, b, residual, .. } => [Some(*x), Some(*w), *b, *residual].into_iter().flatten().collect(),
            Op::MaxPool { x, .. } | Op::GlobalAvgPool { x, .. } | Op::Relu { x, .. } => vec![*x],
            Op::Binary { a, b, .. } => vec![*a, *b],
            Op::Concat { xs, .. } => xs.clone(),
            Op::Gemm { a, b, c, .. } => [Some(*a), Some(*b), *c].into_iter().flatten().collect(),
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Op::Conv { .. } => "Conv",
            Op::MaxPool { .. } => "MaxPool",
            Op::GlobalAvgPool { .. } => "GlobalAveragePool",
            Op::Binary { .. } => "elementwise",
            Op::Relu { .. } => "Relu",
            Op::Concat { .. } => "Concat",
            Op::Gemm { .. } => "Gemm",
        }
    }
}

#[derive(Debug)]
pub struct Graph {
    pub values: Vec<Value>,
    pub ops: Vec<Op>,
    pub inputs: Vec<(String, Id)>,
    pub outputs: Vec<(String, Id)>,
    /// Convolutions with the same weights at the same depth of two branches (the frame's and the
    /// square's pass through one backbone), by operation: the graphics card runs each pair as one.
    pub pairs: Vec<(usize, usize)>,
}

impl Graph {
    /// The value whose numbers `id` uses (itself, unless it's a renaming).
    pub fn root(&self, mut id: Id) -> Id {
        while let Some(a) = self.values[id].alias {
            id = a;
        }
        id
    }

    pub fn shape(&self, id: Id) -> &[usize] {
        &self.values[id].shape
    }

    pub fn load(model: &onnx::Model) -> Result<Graph> {
        let mut g = Graph { values: vec![], ops: vec![], inputs: vec![], outputs: vec![], pairs: vec![] };
        let mut by_name: HashMap<String, Id> = HashMap::new();
        let add = |g: &mut Graph, v: Value| {
            g.values.push(v);
            g.values.len() - 1
        };
        for w in &model.weights {
            let id = add(&mut g, Value { name: w.name.clone(), shape: w.dims.clone(), data: Some(weight_values(w)), alias: None });
            by_name.insert(w.name.clone(), id);
        }
        for i in &model.inputs {
            let id = add(&mut g, Value { name: i.name.clone(), shape: i.dims.clone(), data: None, alias: None });
            by_name.insert(i.name.clone(), id);
            g.inputs.push((i.name.clone(), id));
        }
        for n in &model.nodes {
            build(&mut g, &mut by_name, n).with_context(|| format!("{} ({})", n.op, n.outputs.first().cloned().unwrap_or_default()))?;
        }
        for o in &model.outputs {
            let id = *by_name.get(&o.name).ok_or_else(|| anyhow!("output {} is never made", o.name))?;
            if g.values[id].shape != o.dims {
                bail!("output {} is {:?}, not {:?}", o.name, g.values[id].shape, o.dims);
            }
            g.outputs.push((o.name.clone(), id));
        }
        g.fuse();
        g.pair();
        Ok(g)
    }

    /// How many operations (and outputs) read each value's numbers.
    fn readers(&self) -> Vec<usize> {
        let mut n = vec![0; self.values.len()];
        for op in &self.ops {
            for i in op.inputs() {
                n[self.root(i)] += 1;
            }
        }
        for (_, o) in &self.outputs {
            n[self.root(*o)] += 1;
        }
        n
    }

    /// Orders operations by how deep in the network they are (each still after what it reads), so
    /// the two branches' matching layers sit side by side, and pairs convolutions that do the
    /// same thing to different pictures.
    pub fn pair(&mut self) {
        let made_by: HashMap<Id, usize> = self.ops.iter().enumerate().map(|(i, op)| (self.root(op.output()), i)).collect();
        let mut depth = vec![0usize; self.ops.len()];
        for i in 0..self.ops.len() {
            depth[i] = self.ops[i].inputs().iter().filter_map(|&v| made_by.get(&self.root(v))).map(|&j| depth[j] + 1).max().unwrap_or(0);
        }
        let mut order: Vec<usize> = (0..self.ops.len()).collect();
        order.sort_by_key(|&i| (depth[i], i));
        let mut slots: Vec<Option<Op>> = std::mem::take(&mut self.ops).into_iter().map(Some).collect();
        self.ops = order.iter().map(|&i| slots[i].take().unwrap()).collect();
        let depth: Vec<usize> = order.iter().map(|&i| depth[i]).collect();
        // Operations between two of the same depth are of that depth too, so neither reads the
        // other's output: the pair can run where the second one is.
        let key = |g: &Graph, op: &Op| match op {
            Op::Conv { w, b, kernel, stride, pad, dilation, residual, relu, pre, .. } => Some((
                g.root(*w),
                b.map(|b| g.root(b)),
                (*kernel, *stride, *pad, *dilation),
                residual.is_some(),
                *relu,
                pre.as_ref().map(|p| p.iter().map(|v| v.to_bits()).collect::<Vec<u32>>()),
            )),
            _ => None,
        };
        let mut paired = vec![false; self.ops.len()];
        self.pairs.clear();
        for j in 0..self.ops.len() {
            let Some(kj) = key(self, &self.ops[j]) else { continue };
            for i in (0..j).rev() {
                if depth[i] != depth[j] {
                    break;
                }
                if !paired[i] && key(self, &self.ops[i]).as_ref() == Some(&kj) {
                    paired[i] = true;
                    paired[j] = true;
                    self.pairs.push((i, j));
                    break;
                }
            }
        }
    }

    /// Merges adding, subtracting, multiplying or dividing by a number per channel (an input's
    /// normalization) into the convolution that alone reads the result.
    fn fold_into_convs(&mut self) {
        loop {
            let readers = self.readers();
            let made_by: HashMap<Id, usize> = self.ops.iter().enumerate().map(|(i, op)| (op.output(), i)).collect();
            let mut merge = None;
            for (j, op) in self.ops.iter().enumerate() {
                let Op::Conv { x, w, residual, .. } = op else { continue };
                if self.values[*x].alias.is_some() || readers[*x] != 1 || *residual == Some(*x) {
                    continue;
                }
                let Some(&i) = made_by.get(x) else { continue };
                let Op::Binary { a, b, kind, .. } = &self.ops[i] else { continue };
                let channels = self.shape(*w)[1];
                let (Some(c), sa) = (self.values[self.root(*b)].data.as_ref(), self.shape(*a)) else { continue };
                // A number per channel of a (1, C, H, W) picture, or one for all.
                let per = sa.len() == 4 && sa[1] == channels && (c.len() == 1 || (c.len() == channels && self.shape(*b).iter().rev().take(2).all(|&d| d == 1)));
                if !per || self.shape(*b).len() > 4 {
                    continue;
                }
                let at = |ch: usize| if c.len() == 1 { c[0] } else { c[ch] };
                let (scale, shift): (Vec<f32>, Vec<f32>) = (0..channels)
                    .map(|ch| match kind {
                        BinaryKind::Add => (1.0, at(ch)),
                        BinaryKind::Sub => (1.0, -at(ch)),
                        BinaryKind::Mul => (at(ch), 0.0),
                        BinaryKind::Div => (1.0 / at(ch), 0.0),
                    })
                    .unzip();
                merge = Some((i, j, *a, scale, shift));
                break;
            }
            let Some((i, j, a, scale, shift)) = merge else { break };
            if let Op::Conv { x, pre, .. } = &mut self.ops[j] {
                let n = scale.len();
                // The convolution already scaled p and shifted q: p(s x + h) + q.
                let (ps, pq) = match pre.take() {
                    Some(v) => (v[..n].to_vec(), v[n..].to_vec()),
                    None => (vec![1.0; n], vec![0.0; n]),
                };
                let mut v: Vec<f32> = (0..n).map(|ch| scale[ch] * ps[ch]).collect();
                v.extend((0..n).map(|ch| shift[ch] * ps[ch] + pq[ch]));
                *pre = Some(v);
                *x = a;
            }
            self.ops.remove(i);
        }
    }

    /// Merges a convolution with the shortcut added to it and the ReLU after, and a fully
    /// connected layer with its ReLU, when nothing else reads the value in between.
    pub fn fuse(&mut self) {
        self.fold_into_convs();
        loop {
            let readers = self.readers();
            let made_by: HashMap<Id, usize> = self.ops.iter().enumerate().map(|(i, op)| (op.output(), i)).collect();
            let mut merged = None;
            for (i, op) in self.ops.iter().enumerate() {
                match op {
                    Op::Relu { x, y } if self.values[*x].alias.is_none() && readers[*x] == 1 => {
                        if let Some(&j) = made_by.get(x) {
                            match &self.ops[j] {
                                Op::Conv { relu: false, .. } | Op::Gemm { relu: false, .. } => {
                                    merged = Some((i, j, *y, None));
                                    break;
                                }
                                _ => {}
                            }
                        }
                    }
                    Op::Binary { a, b, y, kind: BinaryKind::Add } if self.shape(*a) == self.shape(*b) => {
                        // Merge into whichever convolution runs later; the other side must be ready by then.
                        let conv = |v: Id| -> Option<usize> {
                            let j = *made_by.get(&v)?;
                            let ok = self.values[v].alias.is_none()
                                && readers[v] == 1
                                && matches!(self.ops[j], Op::Conv { residual: None, relu: false, .. });
                            ok.then_some(j)
                        };
                        let ready = |v: Id, before: usize| made_by.get(&self.root(v)).is_none_or(|&k| k < before);
                        let pick = match (conv(*a), conv(*b)) {
                            (Some(ja), Some(jb)) if ja > jb => Some((ja, *b)),
                            (Some(_), Some(jb)) => Some((jb, *a)),
                            (Some(ja), None) => Some((ja, *b)),
                            (None, Some(jb)) => Some((jb, *a)),
                            _ => None,
                        };
                        if let Some((j, other)) = pick {
                            if ready(other, j) {
                                merged = Some((i, j, *y, Some(other)));
                                break;
                            }
                        }
                    }
                    _ => {}
                }
            }
            let Some((i, j, out, residual_input)) = merged else { break };
            match &mut self.ops[j] {
                Op::Conv { y, relu, residual, .. } => {
                    *y = out;
                    match residual_input {
                        Some(r) => *residual = Some(r),
                        None => *relu = true,
                    }
                }
                Op::Gemm { y, relu, .. } => {
                    *y = out;
                    *relu = true;
                }
                _ => unreachable!(),
            }
            self.ops.remove(i);
        }
    }
}

fn weight_values(t: &onnx::Tensor) -> Vec<f32> {
    if !t.floats.is_empty() || t.ints.is_empty() {
        t.floats.clone()
    } else {
        t.ints.iter().map(|&v| v as f32).collect()
    }
}

/// A constant's values as whole numbers (axes, shapes).
fn ints_of(g: &Graph, id: Id) -> Option<Vec<i64>> {
    g.values[g.root(id)].data.as_ref().map(|d| d.iter().map(|&v| v as i64).collect())
}

fn pair(v: Option<Vec<i64>>, default: usize) -> Result<[usize; 2]> {
    match v.as_deref() {
        None => Ok([default, default]),
        Some([a, b]) => Ok([*a as usize, *b as usize]),
        Some(other) => bail!("expected two numbers, got {other:?}"),
    }
}

fn pads(v: Option<Vec<i64>>) -> Result<[usize; 4]> {
    match v.as_deref() {
        None => Ok([0; 4]),
        // ONNX order: top, left, bottom, right.
        Some([t, l, b, r]) => Ok([*t as usize, *l as usize, *b as usize, *r as usize]),
        Some(other) => bail!("expected four pads, got {other:?}"),
    }
}

/// numpy broadcasting of two shapes.
pub fn broadcast(a: &[usize], b: &[usize]) -> Result<Vec<usize>> {
    let n = a.len().max(b.len());
    let mut out = vec![0; n];
    for i in 0..n {
        let x = if i + a.len() >= n { a[i + a.len() - n] } else { 1 };
        let y = if i + b.len() >= n { b[i + b.len() - n] } else { 1 };
        out[i] = match (x, y) {
            (x, y) if x == y => x,
            (1, y) => y,
            (x, 1) => x,
            _ => bail!("sizes {a:?} and {b:?} don't fit together"),
        };
    }
    Ok(out)
}

fn build(g: &mut Graph, by_name: &mut HashMap<String, Id>, n: &onnx::Node) -> Result<()> {
    let input = |i: usize| -> Result<Id> {
        let name = n.inputs.get(i).filter(|s| !s.is_empty()).ok_or_else(|| anyhow!("missing input {i}"))?;
        by_name.get(name).copied().ok_or_else(|| anyhow!("input {name} isn't made before it's used"))
    };
    let optional = |i: usize| n.inputs.get(i).filter(|s| !s.is_empty()).and_then(|name| by_name.get(name).copied());
    let out_name = n.outputs.first().cloned().ok_or_else(|| anyhow!("no output"))?;
    let new = |g: &mut Graph, shape: Vec<usize>| {
        g.values.push(Value { name: out_name.clone(), shape, data: None, alias: None });
        g.values.len() - 1
    };
    let alias = |g: &mut Graph, of: Id, shape: Vec<usize>| -> Result<Id> {
        if shape.iter().product::<usize>() != g.values[of].len() {
            bail!("can't reshape {:?} to {shape:?}", g.values[of].shape);
        }
        g.values.push(Value { name: out_name.clone(), shape, data: None, alias: Some(of) });
        Ok(g.values.len() - 1)
    };
    let y = match n.op.as_str() {
        "Constant" => {
            let Some(Attr::Tensor(t)) = n.attr("value") else { bail!("Constant without a tensor value") };
            let id = new(g, t.dims.clone());
            g.values[id].data = Some(weight_values(t));
            id
        }
        "Identity" => {
            let x = input(0)?;
            let shape = g.shape(x).to_vec();
            alias(g, x, shape)?
        }
        "Flatten" => {
            let x = input(0)?;
            let s = g.shape(x).to_vec();
            let axis = n.int("axis", 1).rem_euclid(s.len().max(1) as i64) as usize;
            alias(g, x, vec![s[..axis].iter().product(), s[axis..].iter().product()])?
        }
        "Unsqueeze" | "Reshape" | "Squeeze" => {
            let x = input(0)?;
            let s = g.shape(x).to_vec();
            let arg = optional(1).and_then(|i| ints_of(g, i)).or_else(|| n.ints("axes"));
            let shape = match n.op.as_str() {
                "Unsqueeze" => {
                    let axes = arg.ok_or_else(|| anyhow!("no axes"))?;
                    let rank = s.len() + axes.len();
                    let mut axes: Vec<usize> = axes.iter().map(|a| a.rem_euclid(rank as i64) as usize).collect();
                    axes.sort();
                    let mut out = s.clone();
                    for a in axes {
                        out.insert(a, 1);
                    }
                    out
                }
                "Squeeze" => match arg {
                    Some(axes) => {
                        let axes: Vec<usize> = axes.iter().map(|a| a.rem_euclid(s.len() as i64) as usize).collect();
                        s.iter().enumerate().filter(|(i, _)| !axes.contains(i)).map(|(_, d)| *d).collect()
                    }
                    None => s.iter().copied().filter(|&d| d != 1).collect(),
                },
                _ => {
                    let want = arg.ok_or_else(|| anyhow!("no shape"))?;
                    let total: usize = s.iter().product();
                    let mut out: Vec<usize> = want.iter().enumerate().map(|(i, &d)| if d == 0 { s[i] } else { d.max(1) as usize }).collect();
                    if let Some(free) = want.iter().position(|&d| d == -1) {
                        let known: usize = out.iter().enumerate().filter(|(i, _)| *i != free).map(|(_, d)| *d).product();
                        out[free] = total / known.max(1);
                    }
                    out
                }
            };
            alias(g, x, shape)?
        }
        "Conv" => {
            let (x, w) = (input(0)?, input(1)?);
            let b = optional(2);
            if n.int("group", 1) != 1 {
                bail!("grouped convolutions aren't supported yet");
            }
            let (xs, ws) = (g.shape(x).to_vec(), g.shape(w).to_vec());
            if xs.len() != 4 || ws.len() != 4 || xs[0] != 1 || xs[1] != ws[1] {
                bail!("expected one picture's (1, C, H, W) and weights (OC, C, KH, KW), got {xs:?} and {ws:?}");
            }
            let kernel = [ws[2], ws[3]];
            let stride = pair(n.ints("strides"), 1)?;
            let dilation = pair(n.ints("dilations"), 1)?;
            let pad = pads(n.ints("pads"))?;
            if matches!(n.attr("auto_pad"), Some(Attr::Text(t)) if t != "NOTSET") {
                bail!("auto_pad isn't supported");
            }
            let oh = (xs[2] + pad[0] + pad[2] - dilation[0] * (kernel[0] - 1) - 1) / stride[0] + 1;
            let ow = (xs[3] + pad[1] + pad[3] - dilation[1] * (kernel[1] - 1) - 1) / stride[1] + 1;
            let y = new(g, vec![1, ws[0], oh, ow]);
            g.ops.push(Op::Conv { x, w, b, y, kernel, stride, pad, dilation, residual: None, relu: false, pre: None });
            y
        }
        "MaxPool" => {
            let x = input(0)?;
            let xs = g.shape(x).to_vec();
            if n.int("ceil_mode", 0) != 0 || n.ints("dilations").is_some_and(|d| d.iter().any(|&v| v != 1)) {
                bail!("only plain max pooling is supported");
            }
            let kernel = pair(n.ints("kernel_shape"), 1)?;
            let stride = pair(n.ints("strides"), 1)?;
            let pad = pads(n.ints("pads"))?;
            let oh = (xs[2] + pad[0] + pad[2] - kernel[0]) / stride[0] + 1;
            let ow = (xs[3] + pad[1] + pad[3] - kernel[1]) / stride[1] + 1;
            let y = new(g, vec![xs[0], xs[1], oh, ow]);
            g.ops.push(Op::MaxPool { x, y, kernel, stride, pad });
            y
        }
        "GlobalAveragePool" => {
            let x = input(0)?;
            let xs = g.shape(x).to_vec();
            let y = new(g, vec![xs[0], xs[1], 1, 1]);
            g.ops.push(Op::GlobalAvgPool { x, y });
            y
        }
        "Relu" => {
            let x = input(0)?;
            let s = g.shape(x).to_vec();
            let y = new(g, s);
            g.ops.push(Op::Relu { x, y });
            y
        }
        "Add" | "Sub" | "Mul" | "Div" => {
            let (a, b) = (input(0)?, input(1)?);
            let s = broadcast(g.shape(a), g.shape(b))?;
            let kind = match n.op.as_str() {
                "Add" => BinaryKind::Add,
                "Sub" => BinaryKind::Sub,
                "Mul" => BinaryKind::Mul,
                _ => BinaryKind::Div,
            };
            let y = new(g, s);
            g.ops.push(Op::Binary { a, b, y, kind });
            y
        }
        "Concat" => {
            let xs: Vec<Id> = (0..n.inputs.len()).map(input).collect::<Result<_>>()?;
            let first = g.shape(xs[0]).to_vec();
            let axis = n.int("axis", 0).rem_euclid(first.len() as i64) as usize;
            let mut s = first.clone();
            s[axis] = 0;
            for &x in &xs {
                let xs_ = g.shape(x);
                if xs_.len() != first.len() || xs_.iter().enumerate().any(|(i, d)| i != axis && *d != first[i]) {
                    bail!("can't join {:?} with {first:?} along {axis}", xs_);
                }
                s[axis] += xs_[axis];
            }
            let y = new(g, s);
            g.ops.push(Op::Concat { xs, y, axis });
            y
        }
        "Gemm" => {
            let (a, b) = (input(0)?, input(1)?);
            let c = optional(2);
            let (trans_a, trans_b) = (n.int("transA", 0) != 0, n.int("transB", 0) != 0);
            let (sa, sb) = (g.shape(a).to_vec(), g.shape(b).to_vec());
            if sa.len() != 2 || sb.len() != 2 {
                bail!("Gemm takes two tables, got {sa:?} and {sb:?}");
            }
            let (m, k) = if trans_a { (sa[1], sa[0]) } else { (sa[0], sa[1]) };
            let (k2, nn) = if trans_b { (sb[1], sb[0]) } else { (sb[0], sb[1]) };
            if k != k2 {
                bail!("Gemm sizes {sa:?} and {sb:?} don't fit together");
            }
            if let Some(c) = c {
                broadcast(&[m, nn], g.shape(c)).context("Gemm's added term")?;
            }
            let y = new(g, vec![m, nn]);
            g.ops.push(Op::Gemm { a, b, c, y, alpha: n.float("alpha", 1.0), beta: n.float("beta", 1.0), trans_a, trans_b, relu: false });
            y
        }
        other => bail!("this model uses {other}, which Panoram's engine doesn't run yet"),
    };
    if n.outputs.len() > 1 && n.outputs[1..].iter().any(|o| !o.is_empty()) {
        bail!("{} with more than one output isn't supported", n.op);
    }
    by_name.insert(out_name, y);
    Ok(())
}
