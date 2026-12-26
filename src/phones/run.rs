//! Runs the phone recognizer's network (an ONNX file) on the processor, with candle doing the
//! arithmetic. It covers the operations that network uses, as ONNX defines them (opset 13), with
//! sizes that change from one clip to the next.
//!
//! The matrices stored as 8-bit whole numbers (ONNX Runtime's dynamic quantization:
//! DynamicQuantizeLinear, then MatMulInteger, then a multiply by both scales) run as candle's
//! q8_0 products straight on the decimals: each block of 32 weights keeps its whole numbers
//! exactly, with a scale of 1, so only the inputs are rounded, in blocks of 32 instead of all at
//! once. A matrix whose rows don't split into blocks of 32 is widened to decimals instead.

use crate::neural::onnx::{self, Attr, Node};
use anyhow::{anyhow, bail, Context, Result};
use candle_core::quantized::{GgmlDType, QMatMul, QStorage, QTensor};
use candle_core::{DType, Device, Module, Tensor};
use std::collections::HashMap;
use std::sync::Arc;

/// A product with 8-bit weights.
enum Weights {
    /// q8_0 blocks, (n, k), scale 1 in every block.
    Blocks(QMatMul),
    /// Widened to decimals, (k, n).
    Floats(Tensor),
}

struct Step {
    node: Node,
    inputs: Vec<Option<usize>>,
    outputs: Vec<usize>,
    /// Values no later step reads, dropped once this one is done.
    drop: Vec<usize>,
}

pub struct Net {
    steps: Vec<Step>,
    /// Weights and constants, by value number.
    fixed: Vec<Option<Tensor>>,
    /// MatMulInteger weights by value number.
    weights: HashMap<usize, Weights>,
    /// For each DynamicQuantizeLinear output y: its scale's value number.
    scale_of: HashMap<usize, usize>,
    inputs: Vec<usize>,
    outputs: Vec<usize>,
    values: usize,
}

fn tensor_of(t: &onnx::Tensor) -> Result<Tensor> {
    let dev = &Device::Cpu;
    let dims = t.dims.clone();
    Ok(match t.kind {
        1 => Tensor::from_vec(t.floats.clone(), dims, dev)?,
        7 => Tensor::from_vec(t.ints.clone(), dims, dev)?,
        2 | 9 => Tensor::from_vec(t.ints.iter().map(|&v| v as u8).collect::<Vec<_>>(), dims, dev)?,
        3 => Tensor::from_vec(t.int8.iter().map(|&v| v as f32).collect::<Vec<_>>(), dims, dev)?,
        k => bail!("unsupported number type {k}"),
    })
}

/// (k, n) 8-bit weights as q8_0 blocks along k, when k splits into blocks of 32.
fn blocks(w: &onnx::Tensor) -> Result<Weights> {
    let (k, n) = match w.dims[..] {
        [k, n] => (k, n),
        _ => bail!("8-bit weights of shape {:?}", w.dims),
    };
    if k % 32 != 0 {
        return Ok(Weights::Floats(tensor_of(w)?));
    }
    // Each row of the (n, k) matrix: k / 32 blocks of a half-precision scale (1.0) and 32 bytes.
    let one = 0x3C00u16.to_le_bytes(); // 1.0 at half precision
    let mut bytes = Vec::with_capacity(n * k / 32 * 34);
    for j in 0..n {
        for b in 0..k / 32 {
            bytes.extend_from_slice(&one);
            bytes.extend((0..32).map(|i| w.int8[(b * 32 + i) * n + j] as u8));
        }
    }
    let storage = QStorage::from_data(std::borrow::Cow::Owned(bytes), &Device::Cpu, GgmlDType::Q8_0)?;
    Ok(Weights::Blocks(QMatMul::from_arc(Arc::new(QTensor::new(storage, (n, k))?))?))
}

impl Net {
    pub fn load(bytes: &[u8]) -> Result<Net> {
        let model = onnx::parse_dynamic(bytes)?;
        let mut index: HashMap<String, usize> = HashMap::new();
        let id = |name: &str, index: &mut HashMap<String, usize>| -> usize {
            let n = index.len();
            *index.entry(name.to_string()).or_insert(n)
        };
        let inputs: Vec<usize> = model.inputs.iter().map(|i| id(&i.name, &mut index)).collect();
        let mut raw: HashMap<usize, &onnx::Tensor> = HashMap::new();
        for w in &model.weights {
            raw.insert(id(&w.name, &mut index), w);
        }
        let mut steps = Vec::with_capacity(model.nodes.len());
        for node in model.nodes {
            let ins = node.inputs.iter().map(|n| (!n.is_empty()).then(|| id(n, &mut index))).collect();
            let outs = node.outputs.iter().map(|n| id(n, &mut index)).collect();
            steps.push(Step { node, inputs: ins, outputs: outs, drop: vec![] });
        }
        let outputs: Vec<usize> = model.outputs.iter().map(|o| id(&o.name, &mut index)).collect();
        let values = index.len();
        // 8-bit weights become products; everything else fixed becomes a tensor.
        let mut weights = HashMap::new();
        let mut scale_of = HashMap::new();
        for s in &steps {
            match s.node.op.as_str() {
                "MatMulInteger" => {
                    let b = s.inputs.get(1).copied().flatten().ok_or_else(|| anyhow!("MatMulInteger without weights"))?;
                    let w = raw.get(&b).ok_or_else(|| anyhow!("MatMulInteger weights aren't fixed"))?;
                    if s.inputs.get(3).copied().flatten().and_then(|z| raw.get(&z)).is_some_and(|z| z.ints.iter().any(|&v| v != 0) || z.int8.iter().any(|&v| v != 0)) {
                        bail!("8-bit weights with a zero point");
                    }
                    if !weights.contains_key(&b) {
                        weights.insert(b, blocks(w)?);
                    }
                }
                "DynamicQuantizeLinear" => {
                    scale_of.insert(s.outputs[0], s.outputs[1]);
                }
                _ => {}
            }
        }
        let mut fixed: Vec<Option<Tensor>> = vec![None; values];
        for (&i, t) in &raw {
            if !weights.contains_key(&i) {
                fixed[i] = Some(tensor_of(t).with_context(|| t.name.clone())?);
            }
        }
        // Free each value after the last step that reads it.
        let mut last = vec![usize::MAX; values];
        for (n, s) in steps.iter().enumerate() {
            for i in s.inputs.iter().flatten() {
                last[*i] = n;
            }
            // MatMulInteger also reads its input's scale, which the file doesn't list as an input.
            if s.node.op == "MatMulInteger" {
                if let Some(&sc) = s.inputs[0].and_then(|a| scale_of.get(&a)) {
                    last[sc] = n;
                }
            }
        }
        for (v, &n) in last.iter().enumerate() {
            if n != usize::MAX && fixed[v].is_none() && !outputs.contains(&v) && !weights.contains_key(&v) {
                steps[n].drop.push(v);
            }
        }
        Ok(Net { steps, fixed, weights, scale_of, inputs, outputs, values })
    }

    /// Runs the network on `inputs` (in the file's order); returns its outputs.
    pub fn run(&self, inputs: Vec<Tensor>) -> Result<Vec<Tensor>> {
        let mut v: Vec<Option<Tensor>> = vec![None; self.values];
        for (i, t) in self.inputs.iter().zip(inputs) {
            v[*i] = Some(t);
        }
        for s in &self.steps {
            let get = |k: usize| -> Result<Tensor> {
                let i = s.inputs.get(k).copied().flatten().ok_or_else(|| anyhow!("{} has no input {k}", s.node.op))?;
                v[i].clone().or_else(|| self.fixed[i].clone()).ok_or_else(|| anyhow!("{} reads {} before it's made", s.node.op, s.node.inputs[k]))
            };
            let has = |k: usize| s.inputs.get(k).copied().flatten().is_some();
            let out = self.step(s, &get, &has, &v).with_context(|| format!("{} ({})", s.node.op, s.node.outputs.first().cloned().unwrap_or_default()))?;
            for (o, t) in s.outputs.iter().zip(out) {
                v[*o] = Some(t);
            }
            for d in &s.drop {
                v[*d] = None;
            }
        }
        self.outputs.iter().map(|o| v[*o].clone().ok_or_else(|| anyhow!("output not made"))).collect()
    }

    fn step(&self, s: &Step, get: &dyn Fn(usize) -> Result<Tensor>, has: &dyn Fn(usize) -> bool, v: &[Option<Tensor>]) -> Result<Vec<Tensor>> {
        let n = &s.node;
        let one = |t: Tensor| Ok(vec![t]);
        match n.op.as_str() {
            "Constant" => match n.attr("value") {
                Some(Attr::Tensor(t)) => one(tensor_of(t)?),
                _ => bail!("Constant without a tensor value"),
            },
            "Add" => one(binary(&get(0)?, &get(1)?, |a, b| a.broadcast_add(b))?),
            "Sub" => one(binary(&get(0)?, &get(1)?, |a, b| a.broadcast_sub(b))?),
            "Mul" => one(binary(&get(0)?, &get(1)?, |a, b| a.broadcast_mul(b))?),
            "Div" => one(binary(&get(0)?, &get(1)?, |a, b| a.broadcast_div(b))?),
            "Max" => {
                let mut t = get(0)?;
                for k in 1..s.inputs.len() {
                    t = binary(&t, &get(k)?, |a, b| a.broadcast_maximum(b))?;
                }
                one(t)
            }
            "Pow" => {
                let (a, b) = (get(0)?, get(1)?);
                if b.elem_count() == 1 {
                    let e = b.flatten_all()?.to_dtype(DType::F64)?.to_vec1::<f64>()?[0];
                    one(if e == 2.0 { a.sqr()? } else if e == 0.5 { a.sqrt()? } else if e == 1.0 { a } else { a.powf(e)? })
                } else {
                    one(a.broadcast_pow(&b)?)
                }
            }
            "Equal" => one(binary(&get(0)?, &get(1)?, |a, b| a.broadcast_eq(b))?),
            "GreaterOrEqual" => one(binary(&get(0)?, &get(1)?, |a, b| a.broadcast_ge(b))?),
            "Where" => {
                let (c, a, b) = (get(0)?, get(1)?, get(2)?);
                let shape = broadcast_dims(&broadcast_dims(c.dims(), a.dims())?, b.dims())?;
                let (a, b) = same_dtype(a, b)?;
                one(c.broadcast_as(shape.clone())?.contiguous()?.where_cond(&a.broadcast_as(shape.clone())?.contiguous()?, &b.broadcast_as(shape)?.contiguous()?)?)
            }
            "Exp" => one(get(0)?.exp()?),
            "Log" => one(get(0)?.log()?),
            "Tanh" => one(get(0)?.tanh()?),
            "Sigmoid" => one(candle_nn::ops::sigmoid(&get(0)?)?),
            "Abs" => one(unary_any(&get(0)?, |t| t.abs())?),
            "Neg" => one(unary_any(&get(0)?, |t| t.neg())?),
            "Cast" => {
                let x = get(0)?;
                one(match n.int("to", 1) {
                    1 => x.to_dtype(DType::F32)?,
                    6 | 7 => x.to_dtype(DType::I64)?,
                    9 => x.to_dtype(DType::F32)?.ne(0f64)?,
                    k => bail!("Cast to type {k}"),
                })
            }
            "Shape" => {
                let x = get(0)?;
                one(Tensor::from_vec(x.dims().iter().map(|&d| d as i64).collect::<Vec<_>>(), x.rank(), &Device::Cpu)?)
            }
            "Unsqueeze" => {
                let mut x = get(0)?;
                let mut axes = ints(&get(1)?)?;
                let rank = x.rank() + axes.len();
                for a in axes.iter_mut() {
                    if *a < 0 {
                        *a += rank as i64;
                    }
                }
                axes.sort();
                for a in axes {
                    x = x.unsqueeze(a as usize)?;
                }
                one(x)
            }
            "Reshape" => {
                let x = get(0)?;
                let want = ints(&get(1)?)?;
                let mut dims: Vec<usize> = Vec::with_capacity(want.len());
                let mut hole = None;
                for (i, &w) in want.iter().enumerate() {
                    match w {
                        0 => dims.push(x.dims()[i]),
                        -1 => {
                            hole = Some(i);
                            dims.push(1);
                        }
                        w => dims.push(w as usize),
                    }
                }
                if let Some(h) = hole {
                    let known: usize = dims.iter().enumerate().filter(|(i, _)| *i != h).map(|(_, d)| *d).product();
                    dims[h] = if known == 0 { 0 } else { x.elem_count() / known };
                }
                one(x.reshape(dims)?)
            }
            "Transpose" => {
                let x = get(0)?;
                let perm: Vec<usize> = match n.ints("perm") {
                    Some(p) => p.into_iter().map(|a| a as usize).collect(),
                    None => (0..x.rank()).rev().collect(),
                };
                one(x.permute(perm)?)
            }
            "Concat" => {
                let ts: Vec<Tensor> = (0..s.inputs.len()).map(get).collect::<Result<_>>()?;
                let ts: Vec<Tensor> = ts.into_iter().filter(|t| t.elem_count() > 0 || t.rank() > 1).collect();
                let axis = axis(n.int("axis", 0), ts[0].rank());
                one(Tensor::cat(&ts, axis)?)
            }
            "Gather" => {
                let (x, idx) = (get(0)?, get(1)?);
                let a = axis(n.int("axis", 0), x.rank());
                let dim = x.dims()[a] as i64;
                let flat: Vec<i64> = ints(&idx)?.into_iter().map(|i| if i < 0 { i + dim } else { i }).collect();
                let picked = x.index_select(&Tensor::from_vec(flat.clone(), flat.len(), &Device::Cpu)?, a)?;
                let mut dims = x.dims()[..a].to_vec();
                dims.extend(idx.dims());
                dims.extend(&x.dims()[a + 1..]);
                one(picked.reshape(dims)?)
            }
            "GatherElements" => {
                let (x, idx) = (get(0)?, get(1)?);
                let a = axis(n.int("axis", 0), x.rank());
                let dim = x.dims()[a] as i64;
                let idx = idx.to_dtype(DType::I64)?;
                let fixed = idx.lt(0i64)?.where_cond(&(idx.clone() + dim as f64)?, &idx)?;
                one(x.contiguous()?.gather(&fixed.contiguous()?, a)?)
            }
            "Slice" => {
                let mut x = get(0)?;
                let starts = ints(&get(1)?)?;
                let ends = ints(&get(2)?)?;
                let axes = if has(3) { ints(&get(3)?)? } else { (0..starts.len() as i64).collect() };
                let steps = if has(4) { ints(&get(4)?)? } else { vec![1; starts.len()] };
                for i in 0..starts.len() {
                    let a = axis(axes[i], x.rank());
                    let dim = x.dims()[a] as i64;
                    let step = steps[i];
                    let clamp = |v: i64, lo: i64, hi: i64| v.max(lo).min(hi);
                    let fix = |v: i64| if v < 0 { v + dim } else { v };
                    if step > 0 {
                        let (s0, e0) = (clamp(fix(starts[i]), 0, dim), clamp(fix(ends[i]), 0, dim));
                        let len = (e0 - s0).max(0);
                        if step == 1 {
                            x = x.narrow(a, s0 as usize, len as usize)?;
                        } else {
                            let idx: Vec<i64> = (s0..e0).step_by(step as usize).collect();
                            x = x.index_select(&Tensor::from_vec(idx.clone(), idx.len(), &Device::Cpu)?, a)?;
                        }
                    } else {
                        let (s0, e0) = (clamp(fix(starts[i]), -1, dim - 1), clamp(fix(ends[i]), -1, dim - 1));
                        let mut idx = vec![];
                        let mut k = s0;
                        while k > e0 {
                            idx.push(k);
                            k += step;
                        }
                        x = x.index_select(&Tensor::from_vec(idx.clone(), idx.len(), &Device::Cpu)?, a)?;
                    }
                }
                one(x)
            }
            "Range" => {
                let (a, b, d) = (get(0)?, get(1)?, get(2)?);
                if a.dtype() == DType::I64 {
                    let (a, b, d) = (ints(&a)?[0], ints(&b)?[0], ints(&d)?[0]);
                    let mut out = vec![];
                    let mut k = a;
                    while (d > 0 && k < b) || (d < 0 && k > b) {
                        out.push(k);
                        k += d;
                    }
                    one(Tensor::from_vec(out.clone(), out.len(), &Device::Cpu)?)
                } else {
                    let f = |t: Tensor| -> Result<f32> { Ok(t.flatten_all()?.to_dtype(DType::F32)?.to_vec1::<f32>()?[0]) };
                    let (a, b, d) = (f(a)?, f(b)?, f(d)?);
                    let count = ((b - a) / d).ceil().max(0.0) as usize;
                    let out: Vec<f32> = (0..count).map(|i| a + i as f32 * d).collect();
                    one(Tensor::from_vec(out, count, &Device::Cpu)?)
                }
            }
            "Expand" => {
                let x = get(0)?;
                let want: Vec<usize> = ints(&get(1)?)?.into_iter().map(|d| d as usize).collect();
                let dims = broadcast_dims(x.dims(), &want)?;
                one(x.broadcast_as(dims)?.contiguous()?)
            }
            "Tile" => {
                let x = get(0)?;
                let reps: Vec<usize> = ints(&get(1)?)?.into_iter().map(|d| d as usize).collect();
                one(x.repeat(reps)?)
            }
            "ConstantOfShape" => {
                let dims: Vec<usize> = ints(&get(0)?)?.into_iter().map(|d| d as usize).collect();
                let value = match n.attr("value") {
                    Some(Attr::Tensor(t)) => tensor_of(t)?,
                    _ => Tensor::new(&[0f32], &Device::Cpu)?,
                };
                one(value.reshape(())?.broadcast_as(dims)?.contiguous()?)
            }
            "ReduceMean" | "ReduceSum" | "ReduceMax" => {
                let mut x = get(0)?;
                let keep = n.int("keepdims", 1) == 1;
                let axes: Vec<i64> = if n.op == "ReduceSum" && has(1) {
                    ints(&get(1)?)?
                } else {
                    n.ints("axes").unwrap_or_default()
                };
                let mut axes: Vec<usize> = if axes.is_empty() { (0..x.rank()).collect() } else { axes.iter().map(|&a| axis(a, x.rank())).collect() };
                axes.sort();
                for &a in &axes {
                    x = match n.op.as_str() {
                        "ReduceMean" => x.mean_keepdim(a)?,
                        "ReduceSum" => x.sum_keepdim(a)?,
                        _ => x.max_keepdim(a)?,
                    };
                }
                if !keep {
                    for &a in axes.iter().rev() {
                        x = x.squeeze(a)?;
                    }
                }
                one(x)
            }
            "Softmax" | "LogSoftmax" => {
                let x = get(0)?;
                let a = axis(n.int("axis", -1), x.rank());
                let shifted = x.broadcast_sub(&x.max_keepdim(a)?)?;
                let e = shifted.exp()?;
                let sum = e.sum_keepdim(a)?;
                one(if n.op == "Softmax" { e.broadcast_div(&sum)? } else { shifted.broadcast_sub(&sum.log()?)? })
            }
            "MatMul" => {
                let (a, b) = (get(0)?, get(1)?);
                one(a.contiguous()?.broadcast_matmul(&b.contiguous()?)?)
            }
            "Conv" => conv(n, &get(0)?, &get(1)?, if has(2) { Some(get(2)?) } else { None }).map(|t| vec![t]),
            "DynamicQuantizeLinear" => {
                // The input passes on as decimals; MatMulInteger rounds it itself (see the top).
                let x = get(0)?;
                let lo = x.flatten_all()?.min(0)?.to_scalar::<f32>()?.min(0.0);
                let hi = x.flatten_all()?.max(0)?.to_scalar::<f32>()?.max(0.0);
                let scale = if hi > lo { (hi - lo) / 255.0 } else { 1.0 };
                let zp = (-lo / scale).round().clamp(0.0, 255.0);
                Ok(vec![x, Tensor::new(scale, &Device::Cpu)?, Tensor::new(zp, &Device::Cpu)?])
            }
            "MatMulInteger" => {
                let a_id = s.inputs[0].ok_or_else(|| anyhow!("no input"))?;
                let b_id = s.inputs[1].ok_or_else(|| anyhow!("no weights"))?;
                let scale_id = *self.scale_of.get(&a_id).ok_or_else(|| anyhow!("MatMulInteger whose input isn't from DynamicQuantizeLinear"))?;
                let scale = v[scale_id].clone().ok_or_else(|| anyhow!("no scale"))?.to_scalar::<f32>()?;
                let x = get(0)?.contiguous()?;
                let y = match &self.weights[&b_id] {
                    Weights::Blocks(q) => q.forward(&x)?,
                    Weights::Floats(w) => x.broadcast_matmul(w)?,
                };
                // What MatMulInteger gives on the rounded input: the product over the input's scale.
                one(y.affine(1.0 / scale as f64, 0.0)?)
            }
            op => bail!("operation {op} isn't supported"),
        }
    }
}

fn axis(a: i64, rank: usize) -> usize {
    if a < 0 { (a + rank as i64) as usize } else { a as usize }
}

fn ints(t: &Tensor) -> Result<Vec<i64>> {
    Ok(t.flatten_all()?.to_dtype(DType::I64)?.to_vec1::<i64>()?)
}

/// Both as the wider type when one side is decimals.
fn same_dtype(a: Tensor, b: Tensor) -> Result<(Tensor, Tensor)> {
    if a.dtype() == b.dtype() {
        return Ok((a, b));
    }
    Ok((a.to_dtype(DType::F32)?, b.to_dtype(DType::F32)?))
}

fn binary(a: &Tensor, b: &Tensor, f: impl Fn(&Tensor, &Tensor) -> candle_core::Result<Tensor>) -> Result<Tensor> {
    let (a, b) = same_dtype(a.clone(), b.clone())?;
    Ok(f(&a, &b)?)
}

/// A unary operation candle may lack for whole numbers: those go through decimals and back.
fn unary_any(t: &Tensor, f: impl Fn(&Tensor) -> candle_core::Result<Tensor>) -> Result<Tensor> {
    if t.dtype() == DType::F32 {
        return Ok(f(t)?);
    }
    let dt = t.dtype();
    Ok(f(&t.to_dtype(DType::F64)?)?.to_dtype(dt)?)
}

/// NumPy's rule for the shape two shapes broadcast to.
fn broadcast_dims(a: &[usize], b: &[usize]) -> Result<Vec<usize>> {
    let r = a.len().max(b.len());
    let mut out = vec![0; r];
    for i in 0..r {
        let x = if i + a.len() >= r { a[i + a.len() - r] } else { 1 };
        let y = if i + b.len() >= r { b[i + b.len() - r] } else { 1 };
        out[i] = match (x, y) {
            (x, y) if x == y => x,
            (1, y) => y,
            (x, 1) => x,
            _ => bail!("shapes {a:?} and {b:?} don't broadcast"),
        };
    }
    Ok(out)
}

fn conv(n: &Node, x: &Tensor, w: &Tensor, b: Option<Tensor>) -> Result<Tensor> {
    let spatial = w.rank() - 2;
    let group = n.int("group", 1) as usize;
    let pads = n.ints("pads").unwrap_or_else(|| vec![0; spatial * 2]);
    let strides = n.ints("strides").unwrap_or_else(|| vec![1; spatial]);
    let dil = n.ints("dilations").unwrap_or_else(|| vec![1; spatial]);
    let mut x = x.clone();
    // Padding goes on beforehand, so each side can differ.
    for d in 0..spatial {
        let (l, r) = (pads[d] as usize, pads[d + spatial] as usize);
        if l + r > 0 {
            x = x.pad_with_zeros(2 + d, l, r)?;
        }
    }
    let y = match spatial {
        1 => x.contiguous()?.conv1d(&w.contiguous()?, 0, strides[0] as usize, dil[0] as usize, group)?,
        2 => {
            if dil[0] != dil[1] {
                bail!("Conv with different dilations across and down");
            }
            if strides[0] == strides[1] {
                x.contiguous()?.conv2d(&w.contiguous()?, 0, strides[0] as usize, dil[0] as usize, group)?
            } else {
                // Different steps each way: convolve at every position, then keep every n-th.
                let mut y = x.contiguous()?.conv2d(&w.contiguous()?, 0, 1, dil[0] as usize, group)?;
                for (d, &step) in strides.iter().enumerate() {
                    if step > 1 {
                        let keep: Vec<u32> = (0..y.dim(2 + d)? as u32).step_by(step as usize).collect();
                        y = y.index_select(&Tensor::new(keep, y.device())?, 2 + d)?;
                    }
                }
                y
            }
        }
        s => bail!("Conv over {s} dimensions"),
    };
    Ok(match b {
        Some(b) => {
            let mut shape = vec![1, b.elem_count()];
            shape.extend(std::iter::repeat_n(1, spatial));
            y.broadcast_add(&b.reshape(shape)?)?
        }
        None => y,
    })
}
