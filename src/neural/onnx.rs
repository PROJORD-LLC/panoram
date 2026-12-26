//! Just enough of the ONNX file format to read a learned model: its nodes, weights, inputs and
//! outputs. ONNX files are Protocol Buffers; this reads the wire format directly (the fields are
//! numbered as in onnx.proto) instead of pulling in a protobuf library.

use anyhow::{anyhow, bail, Result};

/// One field: its number and what it held.
enum Field<'a> {
    Varint(u64),
    Fixed32(u32),
    Fixed64(#[allow(dead_code)] u64),
    Bytes(&'a [u8]),
}

struct Reader<'a> {
    b: &'a [u8],
}

impl<'a> Reader<'a> {
    fn varint(&mut self) -> Result<u64> {
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let (&byte, rest) = self.b.split_first().ok_or_else(|| anyhow!("model file ends early"))?;
            self.b = rest;
            v |= ((byte & 0x7f) as u64) << shift;
            if byte & 0x80 == 0 {
                return Ok(v);
            }
        }
        bail!("bad number in model file")
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if self.b.len() < n {
            bail!("model file ends early");
        }
        let (a, rest) = self.b.split_at(n);
        self.b = rest;
        Ok(a)
    }

    fn next(&mut self) -> Result<Option<(u32, Field<'a>)>> {
        if self.b.is_empty() {
            return Ok(None);
        }
        let key = self.varint()?;
        let num = (key >> 3) as u32;
        let f = match key & 7 {
            0 => Field::Varint(self.varint()?),
            1 => Field::Fixed64(u64::from_le_bytes(self.take(8)?.try_into()?)),
            2 => {
                let n = self.varint()? as usize;
                Field::Bytes(self.take(n)?)
            }
            5 => Field::Fixed32(u32::from_le_bytes(self.take(4)?.try_into()?)),
            w => bail!("unsupported field kind {w} in model file"),
        };
        Ok(Some((num, f)))
    }
}

fn fields(b: &[u8]) -> impl Iterator<Item = Result<(u32, Field<'_>)>> {
    let mut r = Reader { b };
    std::iter::from_fn(move || r.next().transpose())
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// Repeated int64s, packed or one per field.
fn ints(f: &Field, out: &mut Vec<i64>) -> Result<()> {
    match f {
        Field::Varint(v) => out.push(*v as i64),
        Field::Bytes(b) => {
            let mut r = Reader { b };
            while !r.b.is_empty() {
                out.push(r.varint()? as i64);
            }
        }
        _ => bail!("expected whole numbers in model file"),
    }
    Ok(())
}

/// Repeated floats, packed or one per field.
fn floats(f: &Field, out: &mut Vec<f32>) -> Result<()> {
    match f {
        Field::Fixed32(v) => out.push(f32::from_bits(*v)),
        Field::Bytes(b) => out.extend(b.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap()))),
        _ => bail!("expected decimals in model file"),
    }
    Ok(())
}

#[derive(Debug, Clone, Default)]
pub struct Tensor {
    pub name: String,
    pub dims: Vec<usize>,
    /// Float tensors' values.
    pub floats: Vec<f32>,
    /// Whole-number tensors' values (shapes and axes; also 8-bit unsigned and true/false ones).
    pub ints: Vec<i64>,
    /// 8-bit signed tensors' values (the weights of a model stored as whole numbers, phones/).
    pub int8: Vec<i8>,
    /// ONNX's number type (1 float, 2 uint8, 3 int8, 7 int64, 9 bool).
    pub kind: u64,
}

const FLOAT: u64 = 1;
const UINT8: u64 = 2;
const INT8: u64 = 3;
const INT64: u64 = 7;
const BOOL: u64 = 9;

fn tensor(b: &[u8]) -> Result<Tensor> {
    let mut t = Tensor::default();
    let mut kind = 0;
    let mut raw: Option<&[u8]> = None;
    for f in fields(b) {
        match f? {
            (1, f) => {
                let mut d = vec![];
                ints(&f, &mut d)?;
                t.dims.extend(d.into_iter().map(|v| v as usize));
            }
            (2, Field::Varint(v)) => kind = v,
            (4, f) => floats(&f, &mut t.floats)?,
            // int32_data: where small whole numbers (8-bit, true/false) go without raw bytes.
            (5, f) => ints(&f, &mut t.ints)?,
            (7, f) => ints(&f, &mut t.ints)?,
            (8, Field::Bytes(b)) => t.name = text(b),
            (9, Field::Bytes(b)) => raw = Some(b),
            (13, _) => bail!("model weights kept in a separate file aren't supported"),
            _ => {}
        }
    }
    if let Some(raw) = raw {
        match kind {
            FLOAT => t.floats = raw.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect(),
            INT64 => t.ints = raw.chunks_exact(8).map(|c| i64::from_le_bytes(c.try_into().unwrap())).collect(),
            UINT8 | BOOL => t.ints = raw.iter().map(|&b| b as i64).collect(),
            INT8 => t.int8 = raw.iter().map(|&b| b as i8).collect(),
            k => bail!("unsupported number type {k} in model file"),
        }
    } else if kind == INT8 {
        t.int8 = t.ints.drain(..).map(|v| v as i8).collect();
    } else if !matches!(kind, FLOAT | INT64 | UINT8 | BOOL) {
        bail!("unsupported number type {kind} in model file");
    }
    t.kind = kind;
    Ok(t)
}

#[derive(Debug, Clone)]
pub enum Attr {
    Float(f32),
    Int(i64),
    Ints(Vec<i64>),
    Floats(#[allow(dead_code)] Vec<f32>),
    Text(#[allow(dead_code)] String),
    Tensor(Tensor),
}

#[derive(Debug, Clone, Default)]
pub struct Node {
    pub op: String,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    pub attrs: Vec<(String, Attr)>,
}

impl Node {
    pub fn attr(&self, name: &str) -> Option<&Attr> {
        self.attrs.iter().find(|(n, _)| n == name).map(|(_, a)| a)
    }

    pub fn ints(&self, name: &str) -> Option<Vec<i64>> {
        match self.attr(name)? {
            Attr::Ints(v) => Some(v.clone()),
            Attr::Int(v) => Some(vec![*v]),
            _ => None,
        }
    }

    pub fn int(&self, name: &str, default: i64) -> i64 {
        match self.attr(name) {
            Some(Attr::Int(v)) => *v,
            _ => default,
        }
    }

    pub fn float(&self, name: &str, default: f32) -> f32 {
        match self.attr(name) {
            Some(Attr::Float(v)) => *v,
            _ => default,
        }
    }
}

fn attribute(b: &[u8]) -> Result<(String, Attr)> {
    let (mut name, mut f, mut i, mut t, mut s) = (String::new(), None, None, None, None);
    let (mut fs, mut is) = (vec![], vec![]);
    let mut kind = 0;
    for field in fields(b) {
        match field? {
            (1, Field::Bytes(b)) => name = text(b),
            (2, Field::Fixed32(v)) => f = Some(f32::from_bits(v)),
            (3, Field::Varint(v)) => i = Some(v as i64),
            (4, Field::Bytes(b)) => s = Some(text(b)),
            (5, Field::Bytes(b)) => t = Some(tensor(b)?),
            (7, f) => floats(&f, &mut fs)?,
            (8, f) => ints(&f, &mut is)?,
            (20, Field::Varint(v)) => kind = v,
            _ => {}
        }
    }
    // AttributeProto.AttributeType: FLOAT 1, INT 2, STRING 3, TENSOR 4, FLOATS 6, INTS 7.
    let a = match kind {
        1 => Attr::Float(f.unwrap_or(0.0)),
        2 => Attr::Int(i.unwrap_or(0)),
        3 => Attr::Text(s.unwrap_or_default()),
        4 => Attr::Tensor(t.ok_or_else(|| anyhow!("attribute {name} has no tensor"))?),
        6 => Attr::Floats(fs),
        7 => Attr::Ints(is),
        k => bail!("unsupported attribute kind {k} ({name})"),
    };
    Ok((name, a))
}

fn node(b: &[u8]) -> Result<Node> {
    let mut n = Node::default();
    for f in fields(b) {
        match f? {
            (1, Field::Bytes(b)) => n.inputs.push(text(b)),
            (2, Field::Bytes(b)) => n.outputs.push(text(b)),
            (4, Field::Bytes(b)) => n.op = text(b),
            (5, Field::Bytes(b)) => n.attrs.push(attribute(b)?),
            (7, Field::Bytes(b)) if !b.is_empty() && b != b"ai.onnx" => bail!("unsupported operation set {}", text(b)),
            _ => {}
        }
    }
    Ok(n)
}

/// An input or output: its name and fixed size.
#[derive(Debug, Clone)]
pub struct Io {
    pub name: String,
    pub dims: Vec<usize>,
}

fn io(b: &[u8], dynamic: bool) -> Result<Io> {
    let mut name = String::new();
    let mut dims = vec![];
    for f in fields(b) {
        match f? {
            (1, Field::Bytes(b)) => name = text(b),
            // TypeProto -> tensor_type (1) -> shape (2) -> dim (1) -> dim_value (1)
            (2, Field::Bytes(ty)) => {
                for f in fields(ty) {
                    if let (1, Field::Bytes(tt)) = f? {
                        for f in fields(tt) {
                            if let (2, Field::Bytes(shape)) = f? {
                                for f in fields(shape) {
                                    if let (1, Field::Bytes(dim)) = f? {
                                        let mut v = None;
                                        for f in fields(dim) {
                                            match f? {
                                                (1, Field::Varint(x)) => v = Some(x as usize),
                                                // A size that changes (dim_param) is 0 where it's allowed.
                                                (2, Field::Bytes(_)) if dynamic => v = Some(0),
                                                (2, Field::Bytes(p)) => bail!("{name} has a size that isn't fixed ({})", text(p)),
                                                _ => {}
                                            }
                                        }
                                        dims.push(v.ok_or_else(|| anyhow!("{name} has a size that isn't fixed"))?);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    Ok(Io { name, dims })
}

#[derive(Debug, Default)]
pub struct Model {
    pub nodes: Vec<Node>,
    pub weights: Vec<Tensor>,
    pub inputs: Vec<Io>,
    pub outputs: Vec<Io>,
}

pub fn parse(b: &[u8]) -> Result<Model> {
    parse_with(b, false)
}

/// The same, allowing inputs and outputs whose sizes change from run to run (0 in their dims).
pub fn parse_dynamic(b: &[u8]) -> Result<Model> {
    parse_with(b, true)
}

fn parse_with(b: &[u8], dynamic: bool) -> Result<Model> {
    let mut graph = None;
    for f in fields(b) {
        if let (7, Field::Bytes(g)) = f? {
            graph = Some(g);
        }
    }
    let g = graph.ok_or_else(|| anyhow!("no network in model file"))?;
    let mut m = Model::default();
    for f in fields(g) {
        match f? {
            (1, Field::Bytes(b)) => m.nodes.push(node(b)?),
            (5, Field::Bytes(b)) => m.weights.push(tensor(b)?),
            (11, Field::Bytes(b)) => m.inputs.push(io(b, dynamic)?),
            (12, Field::Bytes(b)) => m.outputs.push(io(b, dynamic)?),
            _ => {}
        }
    }
    // Older exports list weights among the inputs too.
    let names: std::collections::HashSet<String> = m.weights.iter().map(|w| w.name.clone()).collect();
    m.inputs.retain(|i| !names.contains(&i.name));
    Ok(m)
}
