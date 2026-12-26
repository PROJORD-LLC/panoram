//! The network on the processor: each operation written plainly. It's what the graphics-card
//! version is checked against, layer by layer, and what runs when there's no graphics card
//! Panoram can use.

use super::graph::{BinaryKind, Graph, Id, Op};
use anyhow::{anyhow, Result};
use rayon::prelude::*;

/// Every value's numbers by root value (renamings share their root's).
pub struct Run<'g> {
    g: &'g Graph,
    pub data: Vec<Option<Vec<f32>>>,
}

impl<'g> Run<'g> {
    pub fn new(g: &'g Graph) -> Run<'g> {
        let data = g.values.iter().map(|v| if v.alias.is_none() { v.data.clone() } else { None }).collect();
        Run { g, data }
    }

    pub fn get(&self, id: Id) -> &[f32] {
        self.data[self.g.root(id)].as_deref().unwrap_or(&[])
    }

    pub fn set(&mut self, id: Id, v: Vec<f32>) {
        let r = self.g.root(id);
        self.data[r] = Some(v);
    }

    /// Runs every operation, calling `after` with each one's output.
    pub fn all(&mut self, mut after: impl FnMut(&Op, &[f32])) -> Result<()> {
        for op in &self.g.ops {
            let out = self.op(op)?;
            after(op, &out);
            self.set(op.output(), out);
        }
        Ok(())
    }

    pub fn op(&self, op: &Op) -> Result<Vec<f32>> {
        let g = self.g;
        Ok(match op {
            Op::Conv { x, w, b, y, kernel, stride, pad, dilation, residual, relu, pre } => {
                // As one matrix product: weights (OC x C*KH*KW) times the input's patches
                // (C*KH*KW x pixels), laid out first unless the convolution is 1x1 and plain.
                let (xs, ys) = (g.shape(*x), g.shape(*y));
                let (c, h, wd) = (xs[1], xs[2], xs[3]);
                let (oc, oh, ow) = (ys[1], ys[2], ys[3]);
                let [kh, kw] = *kernel;
                let (k, px) = (c * kh * kw, oh * ow);
                let input = self.get(*x);
                let plain = kh == 1 && kw == 1 && *stride == [1, 1] && *pad == [0; 4] && pre.is_none();
                let patches;
                let cols: &[f32] = if plain {
                    input
                } else {
                    let mut p = vec![0f32; k * px];
                    p.par_chunks_mut(px).enumerate().for_each(|(row, out)| {
                        let (ci, ky, kx) = (row / (kh * kw), (row / kw) % kh, row % kw);
                        let (scale, shift) = pre.as_ref().map(|p| (p[ci], p[c + ci])).unwrap_or((1.0, 0.0));
                        for oy in 0..oh {
                            let iy = (oy * stride[0] + ky * dilation[0]) as isize - pad[0] as isize;
                            if iy < 0 || iy >= h as isize {
                                continue;
                            }
                            for ox in 0..ow {
                                let ix = (ox * stride[1] + kx * dilation[1]) as isize - pad[1] as isize;
                                if ix >= 0 && ix < wd as isize {
                                    out[oy * ow + ox] = input[(ci * h + iy as usize) * wd + ix as usize] * scale + shift;
                                }
                            }
                        }
                    });
                    patches = p;
                    &patches
                };
                let mut out = vec![0f32; oc * px];
                product(&mut out, oc, px, k, self.get(*w), (k, 1), cols, (px, 1), 1.0);
                let bias = b.map(|b| self.get(b));
                let res = residual.map(|r| self.get(r));
                out.par_chunks_mut(px).enumerate().for_each(|(o, plane)| {
                    for (i, v) in plane.iter_mut().enumerate() {
                        let mut s = *v + bias.map(|b| b[o]).unwrap_or(0.0);
                        if let Some(r) = res {
                            s += r[o * px + i];
                        }
                        *v = if *relu { s.max(0.0) } else { s };
                    }
                });
                out
            }
            Op::MaxPool { x, y, kernel, stride, pad } => {
                let (xs, ys) = (g.shape(*x), g.shape(*y));
                let (c, h, w) = (xs[1], xs[2], xs[3]);
                let (oh, ow) = (ys[2], ys[3]);
                let input = self.get(*x);
                let mut out = vec![f32::NEG_INFINITY; c * oh * ow];
                for ci in 0..c {
                    for oy in 0..oh {
                        for ox in 0..ow {
                            let mut m = f32::NEG_INFINITY;
                            for ky in 0..kernel[0] {
                                let iy = (oy * stride[0] + ky) as isize - pad[0] as isize;
                                if iy < 0 || iy >= h as isize {
                                    continue;
                                }
                                for kx in 0..kernel[1] {
                                    let ix = (ox * stride[1] + kx) as isize - pad[1] as isize;
                                    if ix < 0 || ix >= w as isize {
                                        continue;
                                    }
                                    m = m.max(input[(ci * h + iy as usize) * w + ix as usize]);
                                }
                            }
                            out[(ci * oh + oy) * ow + ox] = m;
                        }
                    }
                }
                out
            }
            Op::GlobalAvgPool { x, .. } => {
                let xs = g.shape(*x);
                let n = xs[2] * xs[3];
                self.get(*x).chunks(n).map(|p| p.iter().sum::<f32>() / n as f32).collect()
            }
            Op::Relu { x, .. } => self.get(*x).iter().map(|v| v.max(0.0)).collect(),
            Op::Binary { a, b, y, kind } => {
                let shape = g.shape(*y);
                let (sa, sb) = (strides_for(g.shape(*a), shape), strides_for(g.shape(*b), shape));
                let (va, vb) = (self.get(*a), self.get(*b));
                let total: usize = shape.iter().product();
                (0..total)
                    .map(|i| {
                        let (mut ia, mut ib, mut rest) = (0, 0, i);
                        for d in (0..shape.len()).rev() {
                            let k = rest % shape[d];
                            rest /= shape[d];
                            ia += k * sa[d];
                            ib += k * sb[d];
                        }
                        let (p, q) = (va[ia], vb[ib]);
                        match kind {
                            BinaryKind::Add => p + q,
                            BinaryKind::Sub => p - q,
                            BinaryKind::Mul => p * q,
                            BinaryKind::Div => p / q,
                        }
                    })
                    .collect()
            }
            Op::Concat { xs, y, axis } => {
                let shape = g.shape(*y);
                let outer: usize = shape[..*axis].iter().product();
                let mut out = Vec::with_capacity(shape.iter().product());
                for o in 0..outer {
                    for &x in xs {
                        let s = g.shape(x);
                        let block: usize = s[*axis..].iter().product();
                        out.extend_from_slice(&self.get(x)[o * block..(o + 1) * block]);
                    }
                }
                out
            }
            Op::Gemm { a, b, c, y, alpha, beta, trans_a, trans_b, relu } => {
                let (sa, ys) = (g.shape(*a), g.shape(*y));
                let (m, n) = (ys[0], ys[1]);
                let k = if *trans_a { sa[0] } else { sa[1] };
                // Strides (row, column) of a' (m x k) and b' (k x n).
                let ast = if *trans_a { (1, m) } else { (k, 1) };
                let bst = if *trans_b { (1, k) } else { (n, 1) };
                let mut out = vec![0f32; m * n];
                product(&mut out, m, n, k, self.get(*a), ast, self.get(*b), bst, *alpha);
                let vc = c.map(|c| (self.get(c), strides_for(g.shape(c), ys)));
                for i in 0..m {
                    for j in 0..n {
                        let o = &mut out[i * n + j];
                        if let Some((vc, st)) = &vc {
                            *o += beta * vc[i * st[0] + j * st[1]];
                        }
                        if *relu {
                            *o = o.max(0.0);
                        }
                    }
                }
                out
            }
        })
    }
}

/// out (m x n, row by row) = scale * lhs (m x k) * rhs (k x n), each read with its (row,
/// column) strides.
#[allow(clippy::too_many_arguments)]
pub(crate) fn product(out: &mut [f32], m: usize, n: usize, k: usize, lhs: &[f32], ls: (usize, usize), rhs: &[f32], rs: (usize, usize), scale: f32) {
    assert!(out.len() >= m * n);
    assert!(m == 0 || k == 0 || (m - 1) * ls.0 + (k - 1) * ls.1 < lhs.len());
    assert!(k == 0 || n == 0 || (k - 1) * rs.0 + (n - 1) * rs.1 < rhs.len());
    // Safety: the asserts above keep every index gemm reads or writes inside the slices.
    unsafe {
        gemm::gemm(
            m, n, k,
            out.as_mut_ptr(), 1, n as isize, false,
            lhs.as_ptr(), ls.1 as isize, ls.0 as isize,
            rhs.as_ptr(), rs.1 as isize, rs.0 as isize,
            0.0, scale, false, false, false,
            gemm::Parallelism::Rayon(0),
        );
    }
}

/// [`product`] on the calling thread alone, for work that's already spread over the cores.
#[allow(clippy::too_many_arguments)]
pub(crate) fn product_alone(out: &mut [f32], m: usize, n: usize, k: usize, lhs: &[f32], ls: (usize, usize), rhs: &[f32], rs: (usize, usize), scale: f32) {
    assert!(out.len() >= m * n);
    assert!(m == 0 || k == 0 || (m - 1) * ls.0 + (k - 1) * ls.1 < lhs.len());
    assert!(k == 0 || n == 0 || (k - 1) * rs.0 + (n - 1) * rs.1 < rhs.len());
    // Safety: the asserts above keep every index gemm reads or writes inside the slices.
    unsafe {
        gemm::gemm(
            m, n, k,
            out.as_mut_ptr(), 1, n as isize, false,
            lhs.as_ptr(), ls.1 as isize, ls.0 as isize,
            rhs.as_ptr(), rs.1 as isize, rs.0 as isize,
            0.0, scale, false, false, false,
            gemm::Parallelism::None,
        );
    }
}

/// Strides to read a value of `shape` as if it had `out`'s shape (numpy broadcasting: 0 along
/// the dimensions it's repeated in).
pub fn strides_for(shape: &[usize], out: &[usize]) -> Vec<usize> {
    let mut st = vec![0; out.len()];
    let mut step = 1;
    for d in (0..shape.len()).rev() {
        let o = d + out.len() - shape.len();
        st[o] = if shape[d] == 1 { 0 } else { step };
        step *= shape[d];
    }
    st
}

/// Runs the whole network once on the processor.
pub fn run(g: &Graph, inputs: &[(&str, &[f32])]) -> Result<Vec<(String, Vec<f32>)>> {
    let mut r = Run::new(g);
    for (name, id) in &g.inputs {
        let (_, v) = inputs.iter().find(|(n, _)| n == name).ok_or_else(|| anyhow!("no input {name}"))?;
        r.set(*id, v.to_vec());
    }
    r.all(|_, _| {})?;
    Ok(g.outputs.iter().map(|(n, id)| (n.clone(), r.get(*id).to_vec())).collect())
}
