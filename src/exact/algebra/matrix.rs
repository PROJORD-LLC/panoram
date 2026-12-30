//! Matrices with exact entries (numbers or expressions): sums, products, whole powers, the
//! inverse, determinant, transpose, trace, rank and eigenvalues.

use super::simplify::{expand, is_zero, s_add, s_fun, s_mul, s_pow, simplify};
use super::*;

type M = Vec<Vec<E>>;

fn dims(m: &M) -> (usize, usize) {
    (m.len(), m.first().map_or(0, Vec::len))
}

/// A sum of terms where at least one is a matrix: all must be matrices of one size.
pub fn add_all(terms: Vec<E>) -> E {
    let mut acc: Option<M> = None;
    for t in terms {
        let E::Mat(m) = t else { return E::Undef };
        acc = Some(match acc {
            None => m,
            Some(a) => {
                if dims(&a) != dims(&m) {
                    return E::Undef;
                }
                a.iter().zip(&m).map(|(r, s)| r.iter().zip(s).map(|(x, y)| s_add(vec![x.clone(), y.clone()])).collect()).collect()
            }
        });
    }
    acc.map_or(E::Undef, E::Mat)
}

/// A product with at least one matrix: numbers and expressions scale, matrices multiply in order.
pub fn mul_all(factors: Vec<E>) -> E {
    let mut scale = vec![];
    let mut acc: Option<M> = None;
    for f in factors {
        match f {
            E::Mat(m) => {
                acc = Some(match acc {
                    None => m,
                    Some(a) => match matmul(&a, &m) {
                        Some(p) => p,
                        None => return E::Undef,
                    },
                })
            }
            f => scale.push(f),
        }
    }
    let s = s_mul(scale);
    match acc {
        Some(m) => E::Mat(m.iter().map(|r| r.iter().map(|x| s_mul(vec![s.clone(), x.clone()])).collect()).collect()),
        None => s,
    }
}

fn matmul(a: &M, b: &M) -> Option<M> {
    let ((ar, ac), (br, bc)) = (dims(a), dims(b));
    if ac != br {
        return None;
    }
    Some((0..ar).map(|i| (0..bc).map(|j| s_add((0..ac).map(|k| s_mul(vec![a[i][k].clone(), b[k][j].clone()])).collect())).collect()).collect())
}

fn identity(k: usize) -> M {
    (0..k).map(|i| (0..k).map(|j| n((i == j) as i64)).collect()).collect()
}

pub fn power(m: &E, k: i64) -> E {
    let E::Mat(a) = m else { return E::Undef };
    let (r, c) = dims(a);
    if r != c {
        return E::Undef;
    }
    let base = if k < 0 {
        match inverse(a) {
            Some(i) => i,
            None => return E::Undef,
        }
    } else {
        a.clone()
    };
    if k.unsigned_abs() > 10_000 {
        return E::Pow(Box::new(m.clone()), Box::new(n(k)));
    }
    let mut out = identity(r);
    let mut sq = base;
    let mut e = k.unsigned_abs();
    while e > 0 {
        if e & 1 == 1 {
            out = matmul(&out, &sq).unwrap_or_default();
        }
        e >>= 1;
        if e > 0 {
            sq = matmul(&sq, &sq).unwrap_or_default();
        }
    }
    E::Mat(out)
}

/// Row reduction with exact entries: the reduced rows and the pivot columns.
fn reduce(mut m: M) -> (M, Vec<usize>) {
    let (rows, cols) = dims(&m);
    let mut pivots = vec![];
    let mut r = 0;
    for c in 0..cols {
        if r >= rows {
            break;
        }
        let Some(p) = (r..rows).find(|&i| !is_zero(&m[i][c])) else { continue };
        m.swap(r, p);
        let lead = m[r][c].clone();
        m[r] = m[r].iter().map(|x| simplify(&div(x.clone(), lead.clone()))).collect();
        for i in 0..rows {
            if i != r && !is_zero(&m[i][c]) {
                let f = m[i][c].clone();
                m[i] = m[i].iter().zip(&m[r]).map(|(x, y)| simplify(&expand(&sub(x.clone(), mul(vec![f.clone(), y.clone()]))))).collect();
            }
        }
        pivots.push(c);
        r += 1;
    }
    (m, pivots)
}

fn inverse(a: &M) -> Option<M> {
    let (r, c) = dims(a);
    if r != c {
        return None;
    }
    let aug: M = a.iter().enumerate().map(|(i, row)| row.iter().cloned().chain((0..r).map(|j| n((i == j) as i64))).collect()).collect();
    let (red, piv) = reduce(aug);
    if piv.len() < r || piv.iter().enumerate().any(|(i, &p)| p != i) {
        return None;
    }
    Some(red.into_iter().map(|row| row[r..].to_vec()).collect())
}

fn det(a: &M) -> Option<E> {
    let (r, c) = dims(a);
    if r != c {
        return None;
    }
    if r == 1 {
        return Some(a[0][0].clone());
    }
    if r <= 4 {
        // Along the first row: exact for any entries.
        let mut terms = vec![];
        for j in 0..r {
            let minor: M = a[1..].iter().map(|row| row.iter().enumerate().filter(|(k, _)| *k != j).map(|(_, x)| x.clone()).collect()).collect();
            let sign = if j % 2 == 0 { 1 } else { -1 };
            terms.push(mul(vec![n(sign), a[0][j].clone(), det(&minor)?]));
        }
        return Some(simplify(&expand(&add(terms))));
    }
    // Larger: elimination, multiplying up the pivots.
    let mut m = a.clone();
    let mut out = n(1);
    for col in 0..r {
        let Some(p) = (col..r).find(|&i| !is_zero(&m[i][col])) else { return Some(n(0)) };
        if p != col {
            m.swap(p, col);
            out = neg(out);
        }
        let lead = m[col][col].clone();
        out = simplify(&mul(vec![out, lead.clone()]));
        for i in col + 1..r {
            let f = simplify(&div(m[i][col].clone(), lead.clone()));
            m[i] = m[i].iter().zip(&m[col]).map(|(x, y)| simplify(&expand(&sub(x.clone(), mul(vec![f.clone(), y.clone()]))))).collect();
        }
    }
    Some(simplify(&expand(&out)))
}

/// Matrix functions, when the argument is a matrix (or `identity(n)`).
pub fn fun(f: &str, a: &[E]) -> Option<E> {
    if f == "identity" {
        let k = a.first()?.int().filter(|k| (1..=50).contains(k))?;
        return Some(E::Mat(identity(k as usize)));
    }
    let Some(E::Mat(m)) = a.first() else { return None };
    let (r, c) = dims(m);
    Some(match f {
        // The length of a vector; the determinant of a square matrix.
        "abs" if (r == 1 || c == 1) && r * c > 1 => s_pow(s_add(m.iter().flatten().map(|x| if x.has("i") { s_pow(s_fun("abs", vec![x.clone()]), n(2)) } else { s_pow(x.clone(), n(2)) }).collect()), frac(1, 2)),
        "det" | "abs" => det(m).unwrap_or(E::Undef),
        "inv" => inverse(m).map_or(E::Undef, E::Mat),
        "transpose" => E::Mat((0..c).map(|j| (0..r).map(|i| m[i][j].clone()).collect()).collect()),
        "trace" if r == c => s_add((0..r).map(|i| m[i][i].clone()).collect()),
        "rank" => n(reduce(m.clone()).1.len() as i64),
        "eigenvalues" if r == c => {
            let lambda = "lambda";
            let shifted: M = (0..r).map(|i| (0..r).map(|j| if i == j { sub(m[i][j].clone(), sym(lambda)) } else { m[i][j].clone() }).collect()).collect();
            let shifted: M = shifted.iter().map(|row| row.iter().map(simplify).collect()).collect();
            let charpoly = det(&shifted)?;
            let sols = super::solve::solve_one(&charpoly, lambda).ok()?;
            E::Fun("values".into(), sols.exact.into_iter().chain(sols.approx.into_iter().map(|c| super::digits::complex_e(c))).collect())
        }
        _ => return None,
    })
}
