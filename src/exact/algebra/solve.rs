//! Solving: one equation in one unknown exactly where it can be (polynomials by factoring and
//! the quadratic formula, with letters as coefficients up to degree two; an unknown inside one
//! function by undoing it), numerically where it can't; systems of linear equations exactly,
//! others by substitution or numerically.

use super::poly::{self, to_poly, to_poly_e};
use super::simplify::{expand, is_zero, num_den, s_add, simplify};
use super::*;

#[derive(Debug, Default)]
pub struct Solutions {
    pub exact: Vec<E>,
    /// Roots found numerically.
    pub approx: Vec<C>,
    /// Said with the answer: "k is any whole number", "found numerically".
    pub notes: Vec<String>,
}

/// Solves `e = 0` for `x`.
pub fn solve_one(e: &E, x: &str) -> Result<Solutions, String> {
    let e = simplify(e);
    if !e.has(x) {
        return Err(if is_zero(&e) { "That's true for every value.".into() } else { "That's never true: there's no solution.".into() });
    }
    let (top, bottom) = num_den(&e);
    let bad = |r: &E| bottom.has(x) && is_zero(&simplify(&bottom.subst(x, r)));
    let mut out = Solutions::default();
    if let Some(p) = to_poly(&top, x) {
        let (exact, approx) = poly::roots(&p, x);
        out.exact = exact.into_iter().filter(|r| !bad(r)).collect();
        out.approx = approx;
        if !out.approx.is_empty() {
            out.notes.push("Some roots were found numerically.".into());
        }
        dedupe(&mut out.exact);
        order(&mut out.exact);
        return Ok(out);
    }
    if let Some(c) = to_poly_e(&top, x) {
        match c.len() - 1 {
            1 => {
                out.exact.push(simplify(&neg(div(c[0].clone(), c[1].clone()))));
                out.notes.push(format!("Assuming {} isn't 0.", c[1]));
                return Ok(out);
            }
            2 => {
                out.exact = poly::quadratic(&c[2], &c[1], &c[0]);
                out.notes.push(format!("Assuming {} isn't 0.", c[2]));
                return Ok(out);
            }
            _ => {}
        }
    }
    // The unknown inside one function: undo it.
    if let Some(rs) = isolate(&top, x, 0) {
        let mut periodic = false;
        for r in rs {
            periodic |= r.has("k");
            let ok = if r.has("k") { true } else { holds(&e, x, &r) };
            if ok && !bad(&r) {
                out.exact.push(r);
            }
        }
        if periodic {
            out.notes.push("k is any whole number.".into());
        }
        dedupe(&mut out.exact);
        if !out.exact.is_empty() {
            return Ok(out);
        }
    }
    // Numerically, on the real line.
    out.approx = numeric_real_roots(&e, x).into_iter().map(|v| C::new(v, 0.0)).collect();
    if out.approx.is_empty() {
        return Err("No solution was found (searched from -1000 to 1000 numerically).".into());
    }
    out.notes.push("Found numerically between -1000 and 1000; there may be others.".into());
    Ok(out)
}

/// Real roots first, smallest first; then the rest.
fn order(v: &mut [E]) {
    let key = |e: &E| e.value().map(|c| (c.im.abs() > 1e-12, c.re, c.im)).unwrap_or((true, f64::MAX, 0.0));
    v.sort_by(|a, b| key(a).partial_cmp(&key(b)).unwrap_or(std::cmp::Ordering::Equal));
}

fn dedupe(v: &mut Vec<E>) {
    let mut seen: Vec<E> = vec![];
    v.retain(|e| {
        if seen.contains(e) {
            false
        } else {
            seen.push(e.clone());
            true
        }
    });
}

/// Whether `x = r` satisfies `e = 0`, checked numerically.
fn holds(e: &E, x: &str, r: &E) -> bool {
    let Some(rv) = r.value() else { return true };
    match e.eval(&|s| (s == x).then_some(rv)) {
        Some(v) => v.norm() < 1e-8 * (1.0 + rv.norm()),
        None => r.vars().len() > 0,
    }
}

/// Roots of `lhs = 0` when the unknown is inside one term, found by undoing each function.
fn isolate(lhs: &E, x: &str, depth: usize) -> Option<Vec<E>> {
    if depth > 6 {
        return None;
    }
    let terms = match lhs {
        E::Add(v) => v.clone(),
        t => vec![t.clone()],
    };
    let (with, without): (Vec<E>, Vec<E>) = terms.into_iter().partition(|t| t.has(x));
    if with.len() != 1 {
        return None;
    }
    let f = with.into_iter().next()?;
    let rhs = simplify(&neg(s_add(without)));
    invert(&f, rhs, x, depth)
}

/// Solutions of f = rhs.
fn invert(f: &E, rhs: E, x: &str, depth: usize) -> Option<Vec<E>> {
    if f.is_sym(x) {
        return Some(vec![simplify(&rhs)]);
    }
    let again = |inner: &E, v: E| -> Option<Vec<E>> {
        let r = simplify(&sub(inner.clone(), v));
        if let Some(p) = to_poly(&r, x) {
            let (exact, _) = poly::roots(&p, x);
            return Some(exact);
        }
        isolate(&r, x, depth + 1)
    };
    match f {
        E::Mul(v) => {
            let (with, without): (Vec<E>, Vec<E>) = v.iter().cloned().partition(|t| t.has(x));
            if with.len() != 1 {
                return None;
            }
            let c = simplify(&mul(without));
            invert(&with[0], simplify(&div(rhs, c)), x, depth)
        }
        E::Pow(b, p) if !p.has(x) => {
            let k = p.int();
            match k {
                Some(k) if k % 2 == 0 && k != 0 => {
                    let r = simplify(&pow(rhs, E::Num(Q::new(1.into(), k.into()))));
                    let mut out = again(b, r.clone())?;
                    out.extend(again(b, simplify(&neg(r)))?);
                    Some(out)
                }
                _ => again(b, simplify(&pow(rhs, simplify(&pow((**p).clone(), n(-1)))))),
            }
        }
        E::Pow(b, p) if !b.has(x) => again(p, simplify(&div(fun("ln", vec![rhs]), fun("ln", vec![(**b).clone()])))),
        E::Fun(name, a) if a.len() == 1 => {
            let u = &a[0];
            let k = sym("k");
            let two_pi_k = mul(vec![n(2), sym("pi"), k.clone()]);
            match name.as_str() {
                "ln" => again(u, simplify(&pow(sym("e"), rhs))),
                "sqrt" => again(u, simplify(&pow(rhs, n(2)))),
                "abs" => {
                    let mut out = again(u, rhs.clone())?;
                    out.extend(again(u, simplify(&neg(rhs)))?);
                    Some(out)
                }
                "sin" => {
                    let base = simplify(&fun("asin", vec![rhs]));
                    let mut out = again(u, simplify(&add(vec![base.clone(), two_pi_k.clone()])))?;
                    out.extend(again(u, simplify(&add(vec![sub(sym("pi"), base), two_pi_k])))?);
                    Some(out)
                }
                "cos" => {
                    let base = simplify(&fun("acos", vec![rhs]));
                    let mut out = again(u, simplify(&add(vec![base.clone(), two_pi_k.clone()])))?;
                    out.extend(again(u, simplify(&add(vec![neg(base), two_pi_k])))?);
                    Some(out)
                }
                "tan" => again(u, simplify(&add(vec![fun("atan", vec![rhs]), mul(vec![sym("pi"), k])]))),
                "asin" => again(u, simplify(&fun("sin", vec![rhs]))),
                "acos" => again(u, simplify(&fun("cos", vec![rhs]))),
                "atan" => again(u, simplify(&fun("tan", vec![rhs]))),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Real roots of e(x) = 0 on [-1000, 1000]: sign changes on a fine grid, refined by bisection.
pub fn numeric_real_roots(e: &E, x: &str) -> Vec<f64> {
    let f = |v: f64| e.eval(&|s| (s == x).then_some(C::new(v, 0.0))).filter(|c| c.im.abs() < 1e-9 * (1.0 + c.re.abs())).map(|c| c.re);
    let mut roots: Vec<f64> = vec![];
    // Denser near zero, where most answers are.
    let mut grid: Vec<f64> = vec![];
    let mut v = -1000.0;
    while v <= 1000.0 {
        grid.push(v);
        v += if v.abs() < 20.0 { 0.01 } else { 0.5 };
    }
    for w in grid.windows(2) {
        let (a, b) = (w[0], w[1]);
        let (Some(fa), Some(fb)) = (f(a), f(b)) else { continue };
        if fa == 0.0 {
            roots.push(a);
            continue;
        }
        if fa.signum() != fb.signum() {
            let (mut lo, mut hi, mut flo) = (a, b, fa);
            for _ in 0..200 {
                let mid = 0.5 * (lo + hi);
                let Some(fm) = f(mid) else { break };
                if fm.signum() == flo.signum() {
                    lo = mid;
                    flo = fm;
                } else {
                    hi = mid;
                }
            }
            let r = 0.5 * (lo + hi);
            // A sign change across a pole isn't a root.
            if f(r).is_some_and(|v| v.abs() < 1e-6 * (1.0 + fa.abs().min(fb.abs()))) {
                roots.push(r);
            }
        }
        if roots.len() > 50 {
            break;
        }
    }
    roots.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
    roots
}

/// One solution of a system: each unknown's value.
pub type Assignment = Vec<(String, E)>;

/// Solves the equations `eqs` (each `= 0`) for `vars`.
pub fn solve_system(eqs: &[E], vars: &[String]) -> Result<(Vec<Assignment>, Vec<String>), String> {
    let eqs: Vec<E> = eqs.iter().map(|e| simplify(&expand(e))).collect();
    // Linear: exact elimination.
    if let Some(rows) = linear_rows(&eqs, vars) {
        return linear(&rows, vars).map(|a| (vec![a], vec![]));
    }
    // Substitution: an unknown that appears linearly in some equation.
    for (i, eq) in eqs.iter().enumerate() {
        for v in vars {
            let Some(c) = to_poly_e(eq, v) else { continue };
            if c.len() != 2 || c[1].vars().iter().any(|s| vars.contains(s)) {
                continue;
            }
            let value = simplify(&neg(div(c[0].clone(), c[1].clone())));
            let rest: Vec<E> = eqs.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, e)| simplify(&e.subst(v, &value))).collect();
            let others: Vec<String> = vars.iter().filter(|w| *w != v).cloned().collect();
            if others.is_empty() {
                return Ok((vec![vec![(v.clone(), value)]], vec![]));
            }
            let (subs, notes) = if rest.len() == 1 && others.len() == 1 {
                let s = solve_one(&rest[0], &others[0])?;
                let mut list: Vec<Assignment> = s.exact.into_iter().map(|r| vec![(others[0].clone(), r)]).collect();
                list.extend(s.approx.into_iter().filter(|c| c.im == 0.0).map(|c| vec![(others[0].clone(), digits::complex_e(c))]));
                (list, s.notes)
            } else {
                solve_system(&rest, &others)?
            };
            let mut out = vec![];
            for a in subs {
                let mut val = value.clone();
                for (w, r) in &a {
                    val = val.subst(w, r);
                }
                let mut full = vec![(v.clone(), simplify(&expand(&val)))];
                full.extend(a);
                full.sort_by_key(|(w, _)| vars.iter().position(|x| x == w));
                out.push(full);
            }
            return Ok((out, notes));
        }
    }
    // Numerically: Newton's method from several starting points.
    let found = newton(&eqs, vars);
    if found.is_empty() {
        return Err("No solution was found for the system.".into());
    }
    Ok((found.into_iter().map(|vals| vars.iter().cloned().zip(vals.into_iter().map(|v| digits::complex_e(C::new(v, 0.0)))).collect()).collect(), vec!["Found numerically; there may be others.".into()]))
}

fn linear_rows(eqs: &[E], vars: &[String]) -> Option<Vec<Vec<E>>> {
    let mut rows = vec![];
    for eq in eqs {
        let mut row = vec![];
        let mut rest = eq.clone();
        for v in vars {
            let c = to_poly_e(eq, v)?;
            if c.len() > 2 {
                return None;
            }
            let coef = c.get(1).cloned().unwrap_or_else(|| n(0));
            if coef.vars().iter().any(|s| vars.contains(s)) {
                return None;
            }
            rest = simplify(&expand(&sub(rest, mul(vec![coef.clone(), sym(v)]))));
            row.push(coef);
        }
        if rest.vars().iter().any(|s| vars.contains(s)) {
            return None;
        }
        row.push(simplify(&neg(rest)));
        rows.push(row);
    }
    Some(rows)
}

fn linear(rows: &[Vec<E>], vars: &[String]) -> Result<Assignment, String> {
    let E::Mat(red) = rref(rows.to_vec()) else { return Err("Couldn't solve the system.".into()) };
    let k = vars.len();
    let mut out = vec![];
    let mut used = vec![false; k];
    for row in &red {
        let lead = row[..k].iter().position(|c| !is_zero(c));
        match lead {
            None if !is_zero(&row[k]) => return Err("The equations contradict each other: there's no solution.".into()),
            None => {}
            Some(j) => {
                // Free unknowns stay as themselves.
                let mut val = row[k].clone();
                for (jj, c) in row[..k].iter().enumerate().skip(j + 1) {
                    if !is_zero(c) {
                        val = sub(val, mul(vec![c.clone(), sym(&vars[jj])]));
                    }
                }
                used[j] = true;
                out.push((vars[j].clone(), simplify(&expand(&val))));
            }
        }
    }
    let free: Vec<&String> = vars.iter().zip(&used).filter(|(_, u)| !**u).map(|(v, _)| v).collect();
    if !free.is_empty() {
        out.push(("free".into(), E::Sym(free.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "))));
    }
    Ok(out)
}

fn rref(m: Vec<Vec<E>>) -> E {
    // Gauss-Jordan on the augmented rows (the last column isn't a pivot column).
    let rows = m.len();
    let cols = m.first().map_or(0, Vec::len);
    let mut m = m;
    let mut r = 0;
    for c in 0..cols.saturating_sub(1) {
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
        r += 1;
    }
    E::Mat(m)
}

fn newton(eqs: &[E], vars: &[String]) -> Vec<Vec<f64>> {
    let k = vars.len();
    if k == 0 || eqs.len() != k || k > 6 {
        return vec![];
    }
    let jac: Vec<Vec<E>> = eqs.iter().map(|e| vars.iter().map(|v| super::calculus::diff(e, v)).collect()).collect();
    let at = |e: &E, p: &[f64]| e.eval(&|s| vars.iter().position(|v| v == s).map(|i| C::new(p[i], 0.0))).map(|c| c.re);
    let mut found: Vec<Vec<f64>> = vec![];
    let starts = [-3.0, -1.0, -0.5, 0.5, 1.0, 2.0, 5.0, 10.0];
    for s in 0..40usize {
        let mut p: Vec<f64> = (0..k).map(|i| starts[(s * (i + 3) + i) % starts.len()]).collect();
        let mut ok = false;
        for _ in 0..100 {
            let Some(fv) = eqs.iter().map(|e| at(e, &p)).collect::<Option<Vec<f64>>>() else { break };
            if fv.iter().all(|v| v.abs() < 1e-12) {
                ok = true;
                break;
            }
            let Some(j) = jac.iter().map(|row| row.iter().map(|e| at(e, &p)).collect::<Option<Vec<f64>>>()).collect::<Option<Vec<_>>>() else { break };
            let Some(step) = gauss(j, fv) else { break };
            for i in 0..k {
                p[i] -= step[i];
            }
        }
        if ok && !found.iter().any(|f| f.iter().zip(&p).all(|(a, b)| (a - b).abs() < 1e-7)) {
            found.push(p);
        }
    }
    found
}

fn gauss(mut a: Vec<Vec<f64>>, mut b: Vec<f64>) -> Option<Vec<f64>> {
    let k = b.len();
    for c in 0..k {
        let p = (c..k).max_by(|&i, &j| a[i][c].abs().partial_cmp(&a[j][c].abs()).unwrap_or(std::cmp::Ordering::Equal))?;
        if a[p][c].abs() < 1e-14 {
            return None;
        }
        a.swap(c, p);
        b.swap(c, p);
        for i in c + 1..k {
            let f = a[i][c] / a[c][c];
            for j in c..k {
                a[i][j] -= f * a[c][j];
            }
            b[i] -= f * b[c];
        }
    }
    let mut x = vec![0.0; k];
    for i in (0..k).rev() {
        let s: f64 = (i + 1..k).map(|j| a[i][j] * x[j]).sum();
        x[i] = (b[i] - s) / a[i][i];
    }
    Some(x)
}
