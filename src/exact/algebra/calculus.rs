//! Calculus: derivatives by the rules, integrals by rules (powers, linear substitutions,
//! partial fractions, parts, and spotting a derivative times a function of it), each one
//! checked by differentiating it back; limits by substitution, L'Hôpital's rule and the
//! logarithm trick, then numerically; sums exactly when finite or polynomial or geometric,
//! numerically otherwise. Anything worked out numerically comes back marked `approx(...)`.

use super::poly::{self, to_poly, to_poly_e, P};
use super::simplify::{expand, is_zero, num_den, s_add, s_mul, s_pow, simplify};
use super::*;
use num_traits::Signed;

/// Functions whose second argument is a variable they bind.
pub const BINDS: &[&str] = &["diff", "integrate", "limit", "sum", "product"];

/// Works out a calculus function written in the expression: diff(f, x, n),
/// integrate(f, x[, a, b]), limit(f, x, a[, side]), sum(f, n, a, b), product(f, n, a, b).
pub fn call(f: &str, a: &[E]) -> E {
    let a: Vec<E> = a.iter().map(|x| if matches!(x, E::Sym(_)) { x.clone() } else { simplify(x) }).collect();
    let var = |i: usize| match a.get(i) {
        Some(E::Sym(s)) => Some(s.clone()),
        _ => None,
    };
    let body = a.first().cloned().unwrap_or(E::Undef);
    let v = var(1).or_else(|| main_var(&body, None));
    let Some(v) = v else {
        return match f {
            "diff" => n(0),
            _ => E::Fun(f.into(), a),
        };
    };
    match (f, a.len()) {
        ("diff", 1 | 2) => diff(&body, &v),
        ("diff", 3) => match a[2].int() {
            Some(k) if (0..=20).contains(&k) => (0..k).fold(body, |e, _| diff(&e, &v)),
            _ => E::Fun(f.into(), a),
        },
        ("integrate", 1 | 2) => integrate(&body, &v).unwrap_or_else(|| E::Fun(f.into(), vec![body, sym(&v)])),
        ("integrate", 4) => definite(&body, &v, &a[2], &a[3]),
        ("limit", 3 | 4) => limit(&body, &v, &a[2], a.get(3).and_then(E::int).unwrap_or(0)),
        ("sum", 4) => sum(&body, &v, &a[2], &a[3]),
        ("product", 4) => product(&body, &v, &a[2], &a[3]),
        _ => E::Fun(f.into(), a),
    }
}

/// A decimal result, marked as found numerically.
pub fn approx(v: C) -> E {
    E::Fun("approx".into(), vec![digits::complex_e(v)])
}

pub fn diff(e: &E, x: &str) -> E {
    simplify(&d(e, x))
}

fn d(e: &E, x: &str) -> E {
    if !e.has(x) {
        return n(0);
    }
    match e {
        E::Sym(_) => n(1),
        E::Add(v) => add(v.iter().map(|t| d(t, x)).collect()),
        E::Mul(v) => add(
            (0..v.len())
                .map(|i| mul(v.iter().enumerate().map(|(j, t)| if i == j { d(t, x) } else { t.clone() }).collect()))
                .collect(),
        ),
        E::Pow(b, p) => {
            let (b, p) = ((**b).clone(), (**p).clone());
            if !p.has(x) {
                mul(vec![p.clone(), pow(b.clone(), sub(p, n(1))), d(&b, x)])
            } else if !b.has(x) {
                mul(vec![pow(b.clone(), p.clone()), fun("ln", vec![b]), d(&p, x)])
            } else {
                mul(vec![pow(b.clone(), p.clone()), add(vec![mul(vec![d(&p, x), fun("ln", vec![b.clone()])]), mul(vec![p, d(&b, x), pow(b, n(-1))])])])
            }
        }
        E::Fun(f, a) if a.len() == 1 => {
            let u = a[0].clone();
            let du = d(&u, x);
            let outer = match f.as_str() {
                "sin" => fun("cos", vec![u]),
                "cos" => neg(fun("sin", vec![u])),
                "tan" => pow(fun("cos", vec![u]), n(-2)),
                "sec" => mul(vec![fun("sec", vec![u.clone()]), fun("tan", vec![u])]),
                "csc" => neg(mul(vec![fun("csc", vec![u.clone()]), fun("cot", vec![u])])),
                "cot" => neg(pow(fun("sin", vec![u]), n(-2))),
                "asin" => pow(sub(n(1), pow(u, n(2))), frac(-1, 2)),
                "acos" => neg(pow(sub(n(1), pow(u, n(2))), frac(-1, 2))),
                "atan" => pow(add(vec![n(1), pow(u, n(2))]), n(-1)),
                "sinh" => fun("cosh", vec![u]),
                "cosh" => fun("sinh", vec![u]),
                "tanh" => sub(n(1), pow(fun("tanh", vec![u]), n(2))),
                "ln" => pow(u, n(-1)),
                "abs" => mul(vec![u.clone(), pow(fun("abs", vec![u]), n(-1))]),
                _ => return fun("diff", vec![e.clone(), sym(x)]),
            };
            mul(vec![outer, du])
        }
        _ => fun("diff", vec![e.clone(), sym(x)]),
    }
}

/// An antiderivative, checked by differentiating it back; None when no rule finds one.
pub fn integrate(e: &E, x: &str) -> Option<E> {
    let e = simplify(e);
    let f = integ(&e, x, 0)?;
    let f = simplify(&f);
    let back = simplify(&sub(diff(&f, x), e.clone()));
    if is_zero(&back) {
        Some(f)
    } else {
        None
    }
}

fn linear(u: &E, x: &str) -> Option<(E, E)> {
    let c = to_poly_e(u, x)?;
    if c.len() == 2 && !c[1].is_zero() {
        Some((c[1].clone(), c[0].clone()))
    } else {
        None
    }
}

fn integ(e: &E, x: &str, depth: usize) -> Option<E> {
    if depth > 8 {
        return None;
    }
    if !e.has(x) {
        return Some(mul(vec![e.clone(), sym(x)]));
    }
    if let E::Add(v) = e {
        return Some(add(v.iter().map(|t| integ(t, x, depth + 1)).collect::<Option<Vec<_>>>()?));
    }
    if let E::Mul(v) = e {
        let (consts, rest): (Vec<E>, Vec<E>) = v.iter().cloned().partition(|t| !t.has(x));
        if !consts.is_empty() {
            let r = s_mul(rest);
            return Some(mul(vec![s_mul(consts), integ(&r, x, depth + 1)?]));
        }
    }
    if let Some(r) = basic(e, x) {
        return Some(r);
    }
    // A fraction of polynomials: partial fractions.
    let (top, bottom) = num_den(e);
    if bottom.has(x) {
        if let (Some(p), Some(d)) = (to_poly(&top, x), to_poly(&bottom, x)) {
            if let Some(r) = rational(&p, &d, x) {
                return Some(r);
            }
        }
    }
    if let Some(r) = substitution(e, x, depth) {
        return Some(r);
    }
    if let Some(r) = parts(e, x, depth) {
        return Some(r);
    }
    // Powers of sine and cosine: half-angle forms.
    if let E::Pow(b, p) = e {
        if let (E::Fun(f, a), Some(2)) = (&**b, p.int()) {
            if (f == "sin" || f == "cos") && linear(&a[0], x).is_some() {
                let sign = if f == "sin" { -1 } else { 1 };
                let rewritten = simplify(&mul(vec![frac(1, 2), add(vec![n(1), mul(vec![n(sign), fun("cos", vec![mul(vec![n(2), a[0].clone()])])])])]));
                return integ(&rewritten, x, depth + 1);
            }
        }
    }
    let ex = expand(e);
    if ex != *e {
        return integ(&ex, x, depth + 1);
    }
    None
}

/// Powers of x and functions of a linear a·x + b.
fn basic(e: &E, x: &str) -> Option<E> {
    let lin = |u: &E| linear(u, x);
    match e {
        E::Sym(_) => Some(mul(vec![frac(1, 2), pow(sym(x), n(2))])),
        E::Pow(b, p) if !p.has(x) => {
            let (a, _) = lin(b)?;
            if p.num().is_some_and(|k| *k == q(-1)) {
                Some(div(fun("ln", vec![fun("abs", vec![(**b).clone()])]), a))
            } else {
                let p1 = add(vec![(**p).clone(), n(1)]);
                Some(div(pow((**b).clone(), p1.clone()), mul(vec![p1, a])))
            }
        }
        E::Pow(b, p) if !b.has(x) => {
            let (a, _) = lin(p)?;
            Some(div(e.clone(), mul(vec![a, fun("ln", vec![(**b).clone()])])))
        }
        E::Pow(b, p) if p.int() == Some(-2) => {
            // sec² and csc² of a linear argument.
            let E::Fun(f, args) = &**b else { return None };
            let (a, _) = lin(&args[0])?;
            match f.as_str() {
                "cos" => Some(div(fun("tan", vec![args[0].clone()]), a)),
                "sin" => Some(neg(div(fun("cot", vec![args[0].clone()]), a))),
                _ => None,
            }
        }
        E::Fun(f, args) if args.len() == 1 => {
            let u = args[0].clone();
            let (a, _) = lin(&u)?;
            let r = match f.as_str() {
                "sin" => neg(fun("cos", vec![u])),
                "cos" => fun("sin", vec![u]),
                "tan" => neg(fun("ln", vec![fun("abs", vec![fun("cos", vec![u])])])),
                "sinh" => fun("cosh", vec![u]),
                "cosh" => fun("sinh", vec![u]),
                "ln" => sub(mul(vec![u.clone(), fun("ln", vec![u.clone()])]), u),
                "atan" => sub(mul(vec![u.clone(), fun("atan", vec![u.clone()])]), mul(vec![frac(1, 2), fun("ln", vec![add(vec![n(1), pow(u, n(2))])])])),
                _ => return None,
            };
            Some(div(r, a))
        }
        _ => None,
    }
}

/// A function of u times a constant multiple of u': ∫ g(u)·u' dx = G(u).
fn substitution(e: &E, x: &str, depth: usize) -> Option<E> {
    let factors = match e {
        E::Mul(v) => v.clone(),
        f => vec![f.clone()],
    };
    let t = "__t";
    for (i, f) in factors.iter().enumerate() {
        let rest = s_mul(factors.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, g)| g.clone()).collect());
        // Candidates for u: the inside of a function or power, and the factor itself.
        let mut cands: Vec<(E, E)> = vec![];
        match f {
            E::Fun(name, a) if a.len() == 1 => cands.push((a[0].clone(), fun(name, vec![sym(t)]))),
            E::Pow(b, p) if !p.has(x) => cands.push(((**b).clone(), pow(sym(t), (**p).clone()))),
            E::Pow(b, p) if !b.has(x) => cands.push(((**p).clone(), pow((**b).clone(), sym(t)))),
            _ => {}
        }
        if let E::Pow(b, p) = f {
            if let E::Fun(..) = &**b {
                cands.push(((**b).clone(), pow(sym(t), (**p).clone())));
            }
        }
        if matches!(f, E::Fun(..)) {
            cands.push((f.clone(), sym(t)));
        }
        for (u, g) in cands {
            if linear(&u, x).is_some() || !u.has(x) {
                continue;
            }
            let du = diff(&u, x);
            if du.is_zero() {
                continue;
            }
            let ratio = simplify(&expand(&div(rest.clone(), du)));
            if ratio.has(x) {
                continue;
            }
            let gi = integ(&simplify(&g), t, depth + 1)?;
            return Some(mul(vec![ratio, gi.subst(t, &u)]));
        }
    }
    None
}

/// Integration by parts: a polynomial times exp, sin or cos of a linear argument, and a
/// polynomial times ln.
fn parts(e: &E, x: &str, depth: usize) -> Option<E> {
    let E::Mul(v) = e else { return None };
    for (i, f) in v.iter().enumerate() {
        let rest = s_mul(v.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, g)| g.clone()).collect());
        if to_poly_e(&rest, x).is_none() {
            continue;
        }
        let is_ln = matches!(f, E::Fun(name, a) if (name == "ln" || name == "atan") && linear(&a[0], x).is_some());
        let is_cyclic = matches!(f, E::Fun(name, a) if (name == "sin" || name == "cos" || name == "sinh" || name == "cosh") && linear(&a[0], x).is_some())
            || matches!(f, E::Pow(b, p) if !b.has(x) && linear(p, x).is_some());
        if is_cyclic {
            // u = polynomial, dv = f.
            let g = basic(f, x)?;
            let du = diff(&rest, x);
            let inner = simplify(&mul(vec![du, g.clone()]));
            return Some(sub(mul(vec![rest, g]), integ(&inner, x, depth + 1)?));
        }
        if is_ln {
            // u = ln(...), dv = polynomial.
            let big = integ(&rest, x, depth + 1)?;
            let inner = simplify(&mul(vec![big.clone(), diff(f, x)]));
            return Some(sub(mul(vec![big, f.clone()]), integ(&inner, x, depth + 1)?));
        }
    }
    None
}

/// ∫ p/q dx by partial fractions over linear factors (any power) and quadratic ones (once).
fn rational(p: &P, den: &P, x: &str) -> Option<E> {
    let (quo, rem) = poly::divmod(p, den);
    let mut out = vec![];
    if !poly::is_zero(&quo) {
        out.push(integ(&poly::from_poly(&quo, x), x, 1)?);
    }
    if poly::is_zero(&rem) {
        return Some(add(out));
    }
    let lead = poly::trim(den.clone()).last().cloned()?;
    let qm: P = poly::trim(den.clone()).iter().map(|c| c / &lead).collect();
    let rm: P = rem.iter().map(|c| c / &lead).collect();
    let (_, facs) = poly::factor(&qm);
    // Each term's denominator, as a polynomial, and how it's integrated.
    enum Term {
        Lin(Q, usize),
        Quad(Q, Q),
    }
    let mut terms: Vec<(Term, P)> = vec![];
    for (f, m) in &facs {
        let fp: P = f.iter().map(|c| Q::from_integer(c.clone())).collect();
        let l = fp.last().cloned()?;
        let monic: P = fp.iter().map(|c| c / &l).collect();
        match monic.len() - 1 {
            1 => {
                for j in 1..=*m {
                    terms.push((Term::Lin(-monic[0].clone(), j), monic.clone()));
                }
            }
            2 if *m == 1 => terms.push((Term::Quad(monic[1].clone(), monic[0].clone()), monic.clone())),
            _ => return None,
        }
    }
    // Unknowns: A for each linear power, B and C for each quadratic; match coefficients.
    let deg = qm.len() - 1;
    let mut cols: Vec<P> = vec![];
    for (t, fp) in &terms {
        match t {
            Term::Lin(_, j) => {
                let mut den = vec![q(1)];
                for _ in 0..*j {
                    den = mulp(&den, fp);
                }
                cols.push(poly::divmod(&qm, &den).0);
            }
            Term::Quad(..) => {
                let co = poly::divmod(&qm, fp).0;
                cols.push(mulp(&co, &vec![q(0), q(1)]));
                cols.push(co);
            }
        }
    }
    if cols.len() != deg {
        return None;
    }
    let rows: Vec<Vec<E>> = (0..deg)
        .map(|k| cols.iter().map(|c| E::Num(c.get(k).cloned().unwrap_or_else(|| q(0)))).chain(std::iter::once(E::Num(rm.get(k).cloned().unwrap_or_else(|| q(0))))).collect())
        .collect();
    let vars: Vec<String> = (0..deg).map(|i| format!("__c{i}")).collect();
    let eqs: Vec<E> = rows.iter().map(|r| sub(add(r[..deg].iter().zip(&vars).map(|(c, v)| mul(vec![c.clone(), sym(v)])).collect()), r[deg].clone())).collect();
    let (sol, _) = solve::solve_system(&eqs, &vars).ok()?;
    let vals: Vec<E> = vars.iter().map(|v| sol.first()?.iter().find(|(w, _)| w == v).map(|(_, e)| e.clone())).collect::<Option<_>>()?;
    let mut k = 0;
    for (t, _) in &terms {
        match t {
            Term::Lin(r, j) => {
                let a = vals[k].clone();
                k += 1;
                let base = sub(sym(x), E::Num(r.clone()));
                out.push(if *j == 1 {
                    mul(vec![a, fun("ln", vec![fun("abs", vec![base])])])
                } else {
                    mul(vec![neg(a), frac(1, *j as i64 - 1), pow(base, n(1 - *j as i64))])
                });
            }
            Term::Quad(pc, qc) => {
                let (b, c) = (vals[k].clone(), vals[k + 1].clone());
                k += 2;
                let quad = add(vec![pow(sym(x), n(2)), mul(vec![E::Num(pc.clone()), sym(x)]), E::Num(qc.clone())]);
                let kk = simplify(&sub(E::Num(qc.clone()), mul(vec![frac(1, 4), E::Num(pc * pc)])));
                let root = simplify(&pow(kk, frac(1, 2)));
                out.push(mul(vec![frac(1, 2), b.clone(), fun("ln", vec![quad])]));
                let coef = simplify(&sub(c, mul(vec![b, frac(1, 2), E::Num(pc.clone())])));
                out.push(mul(vec![coef, pow(root.clone(), n(-1)), fun("atan", vec![div(add(vec![sym(x), mul(vec![frac(1, 2), E::Num(pc.clone())])]), root)])]));
            }
        }
    }
    Some(add(out))
}

fn mulp(a: &P, b: &P) -> P {
    let mut out = vec![q(0); a.len() + b.len() - 1];
    for (i, x) in a.iter().enumerate() {
        for (j, y) in b.iter().enumerate() {
            out[i + j] += x * y;
        }
    }
    out
}

/// ∫ from a to b: exactly by the antiderivative when one is found and agrees with the numbers,
/// else numerically.
fn definite(e: &E, x: &str, a: &E, b: &E) -> E {
    let num = quad(e, x, a, b);
    if let Some(big) = integrate(e, x) {
        let at = |v: &E| -> Option<E> {
            if v.is_sym("oo") || matches!(v, E::Mul(f) if f.iter().any(|t| t.is_sym("oo"))) {
                let sign = if v.is_sym("oo") { 1 } else { -1 };
                let r = limit(&big, x, &mul(vec![n(sign), sym("oo")]), 0);
                return (!r.has_undef() && !matches!(&r, E::Fun(f, _) if f == "approx" || f == "limit") && !r.has("oo")).then_some(r);
            }
            let r = simplify(&big.subst(x, v));
            (!r.has_undef()).then_some(r)
        };
        if let (Some(fb), Some(fa)) = (at(b), at(a)) {
            let exact = simplify(&expand(&sub(fb, fa)));
            // Trust it only where the numbers agree (an antiderivative can jump at a pole).
            match (exact.value(), num) {
                (Some(ev), Some(nv)) if (ev - nv).norm() <= 1e-6 * (1.0 + nv.norm()) => return exact,
                (Some(_), None) => return exact,
                (None, _) if !exact.vars().is_empty() => return exact,
                _ => {}
            }
        }
    }
    if !e.vars().iter().all(|v| v == x) || !a.vars().is_empty() || !b.vars().is_empty() {
        return E::Fun("integrate".into(), vec![e.clone(), sym(x), a.clone(), b.clone()]);
    }
    match num {
        Some(v) => approx(v),
        None => E::Undef,
    }
}

/// Numerical integral: adaptive Gauss-Kronrod, with infinite ends mapped to finite ones.
pub fn quad(e: &E, x: &str, a: &E, b: &E) -> Option<C> {
    let inf = |v: &E| -> Option<i8> {
        let val = v.value()?;
        if val.re.is_infinite() {
            Some(if val.re > 0.0 { 1 } else { -1 })
        } else {
            None
        }
    };
    let f = |t: f64| e.eval(&|s| (s == x).then_some(C::new(t, 0.0)));
    let (ia, ib) = (inf(a), inf(b));
    let av = a.value().map(|c| c.re);
    let bv = b.value().map(|c| c.re);
    let g: Box<dyn Fn(f64) -> Option<C>> = match (ia, ib) {
        (None, None) => {
            let (lo, hi) = (av?, bv?);
            return gk_adaptive(&|t| f(t), lo, hi, 0).map(|v| v);
        }
        (None, Some(1)) => {
            let lo = av?;
            Box::new(move |t: f64| f(lo + t / (1.0 - t)).map(|v| v / ((1.0 - t) * (1.0 - t))))
        }
        (Some(-1), None) => {
            let hi = bv?;
            Box::new(move |t: f64| f(hi - (1.0 - t) / t).map(|v| v / (t * t)))
        }
        (Some(-1), Some(1)) => Box::new(move |t: f64| {
            let u = t / (1.0 - t * t);
            f(u).map(|v| v * (1.0 + t * t) / ((1.0 - t * t) * (1.0 - t * t)))
        }),
        _ => return None,
    };
    match (ia, ib) {
        (None, Some(1)) => gk_adaptive(&*g, 0.0, 1.0, 0),
        (Some(-1), None) => gk_adaptive(&*g, 0.0, 1.0, 0),
        _ => gk_adaptive(&*g, -1.0, 1.0, 0),
    }
}

const XGK: [f64; 8] = [0.991455371120812639, 0.949107912342758525, 0.864864423359769073, 0.741531185599394440, 0.586087235467691130, 0.405845151377397167, 0.207784955007898468, 0.0];
const WGK: [f64; 8] = [0.022935322010529225, 0.063092092629978553, 0.104790010322250184, 0.140653259715525919, 0.169004726639267903, 0.190350578064785410, 0.204432940075298892, 0.209482141084727828];
const WG: [f64; 4] = [0.129484966168869693, 0.279705391489276668, 0.381830050505118945, 0.417959183673469388];

fn gk(f: &dyn Fn(f64) -> Option<C>, a: f64, b: f64) -> Option<(C, f64)> {
    let c = 0.5 * (a + b);
    let h = 0.5 * (b - a);
    // Points strictly inside, so ends where it isn't defined are never asked.
    let fc = f(c)?;
    let mut k = fc * WGK[7];
    let mut g = fc * WG[3];
    for j in 0..7 {
        let dx = h * XGK[j];
        let (f1, f2) = (f(c - dx)?, f(c + dx)?);
        k += (f1 + f2) * WGK[j];
        if j % 2 == 1 {
            g += (f1 + f2) * WG[j / 2];
        }
    }
    Some((k * h, ((k - g) * h).norm()))
}

fn gk_adaptive(f: &dyn Fn(f64) -> Option<C>, a: f64, b: f64, depth: u32) -> Option<C> {
    let (v, err) = gk(f, a, b)?;
    if err <= 1e-11 * v.norm().max(1e-9) || depth > 30 || (b - a).abs() < 1e-12 {
        return Some(v);
    }
    let m = 0.5 * (a + b);
    Some(gk_adaptive(f, a, m, depth + 1)? + gk_adaptive(f, m, b, depth + 1)?)
}

/// The limit of e as x goes to `a` (side: 1 from above, -1 from below, 0 both).
pub fn limit(e: &E, x: &str, a: &E, side: i64) -> E {
    let e = simplify(e);
    // At infinity: x = 1/t with t going to 0 from above.
    if a.is_sym("oo") || matches!(a, E::Mul(v) if v.len() == 2 && v[0].int() == Some(-1) && v[1].is_sym("oo")) {
        let sign = if a.is_sym("oo") { 1 } else { -1 };
        let t = "__u";
        let sub_e = simplify(&e.subst(x, &mul(vec![n(sign), pow(sym(t), n(-1))])));
        return limit(&sub_e, t, &n(0), 1);
    }
    if let Some(r) = exact_limit(&e, x, a, 0) {
        return r;
    }
    numeric_limit(&e, x, a, side)
}

fn finite(v: &E) -> bool {
    !v.has_undef() && !v.has("oo") && v.value().is_some_and(|c| c.re.is_finite() && c.im.is_finite())
}

fn exact_limit(e: &E, x: &str, a: &E, depth: usize) -> Option<E> {
    if depth > 6 {
        return None;
    }
    let direct = simplify(&e.subst(x, a));
    if finite(&direct) && e.vars().len() <= 1 {
        // Only trusted when the function is defined around a (a removable hole would show Undef).
        return Some(direct);
    }
    // f^g: e^(lim g·ln f).
    if let E::Pow(b, p) = e {
        if b.has(x) && p.has(x) {
            let inner = simplify(&mul(vec![(**p).clone(), fun("ln", vec![(**b).clone()])]));
            let l = exact_limit(&inner, x, a, depth + 1)?;
            return Some(simplify(&pow(sym("e"), l)));
        }
    }
    // 0/0: L'Hôpital.
    let (top, bottom) = split_fraction(e);
    if bottom.has(x) {
        let (t0, b0) = (simplify(&top.subst(x, a)), simplify(&bottom.subst(x, a)));
        if is_zero(&t0) && is_zero(&b0) {
            let next = simplify(&div(diff(&top, x), diff(&bottom, x)));
            return exact_limit(&next, x, a, depth + 1);
        }
    }
    None
}

/// The expression as top over bottom, keeping functions whole (sin(x)/x is (sin x, x)).
fn split_fraction(e: &E) -> (E, E) {
    let factors = match e {
        E::Mul(v) => v.clone(),
        f => vec![f.clone()],
    };
    let mut top = vec![];
    let mut bottom = vec![];
    for f in factors {
        match &f {
            E::Pow(b, p) if p.num().is_some_and(Signed::is_negative) => bottom.push(s_pow((**b).clone(), simplify(&neg((**p).clone())))),
            _ => top.push(f),
        }
    }
    let (t, b) = (s_mul(top), s_mul(bottom));
    if b.is_one() {
        let (nt, nb) = num_den(e);
        return (nt, nb);
    }
    (t, b)
}

fn numeric_limit(e: &E, x: &str, a: &E, side: i64) -> E {
    let Some(av) = a.value() else { return E::Fun("limit".into(), vec![e.clone(), sym(x), a.clone()]) };
    if !e.vars().iter().all(|v| v == x) {
        return E::Fun("limit".into(), vec![e.clone(), sym(x), a.clone()]);
    }
    let f = |h: f64| e.eval(&|s| (s == x).then_some(av + h));
    // Richardson extrapolation of f(a ± h) as h halves.
    let from = |dir: f64| -> Option<C> {
        let hs: Vec<f64> = (0..10).map(|k| dir * 0.1 / 2f64.powi(k)).collect();
        let vals: Vec<C> = hs.iter().map(|&h| f(h)).collect::<Option<_>>()?;
        if vals.iter().any(|v| !v.re.is_finite()) {
            return None;
        }
        let mut t = vals.clone();
        for k in 1..t.len() {
            for i in (k..t.len()).rev() {
                t[i] = t[i] + (t[i] - t[i - 1]) / (2f64.powi(k as i32) - 1.0);
            }
        }
        let last = t[t.len() - 1];
        // Growing without bound.
        if vals[vals.len() - 1].norm() > 1e6 && vals[vals.len() - 1].norm() > 4.0 * vals[vals.len() - 4].norm() {
            return Some(C::new(vals[vals.len() - 1].re.signum() * f64::INFINITY, 0.0));
        }
        Some(last)
    };
    let (up, down) = (if side >= 0 { from(1.0) } else { None }, if side <= 0 { from(-1.0) } else { None });
    let pick = match (side, up, down) {
        (1, Some(u), _) => Some(u),
        (-1, _, Some(d)) => Some(d),
        (_, Some(u), Some(d)) => {
            let close = if u.re.is_infinite() || d.re.is_infinite() { u == d } else { (u - d).norm() < 1e-5 * (1.0 + u.norm()) };
            if !close {
                return E::Fun("one_sided".into(), vec![lim_e(d), lim_e(u)]);
            }
            Some((u + d) * 0.5)
        }
        _ => None,
    };
    match pick {
        Some(v) if v.re.is_infinite() => {
            if v.re > 0.0 {
                sym("oo")
            } else {
                neg(sym("oo"))
            }
        }
        Some(v) => recognise(v),
        None => E::Undef,
    }
}

fn lim_e(v: C) -> E {
    if v.re.is_infinite() {
        if v.re > 0.0 {
            sym("oo")
        } else {
            simplify(&neg(sym("oo")))
        }
    } else {
        recognise(v)
    }
}

/// A numerical value given back as a simple fraction when it's one to 9 digits, else marked
/// as approximate.
fn recognise(v: C) -> E {
    if v.im.abs() < 1e-9 {
        if let Some(r) = digits::simple_fraction(v.re, 1000) {
            if (super::to_f64(&r) - v.re).abs() < 1e-9 * (1.0 + v.re.abs()) {
                return E::Num(r);
            }
        }
    }
    approx(v)
}

/// Σ e for k from a to b.
pub fn sum(e: &E, k: &str, a: &E, b: &E) -> E {
    let e = simplify(e);
    if let (Some(lo), Some(hi)) = (a.int(), b.int()) {
        if hi < lo {
            return n(0);
        }
        if hi - lo <= 100_000 && !e.has_undef() {
            let mut acc = vec![];
            for i in lo..=hi {
                acc.push(simplify(&e.subst(k, &n(i))));
                if acc.len() >= 64 {
                    let s = s_add(std::mem::take(&mut acc));
                    acc.push(s);
                }
            }
            return simplify(&expand(&s_add(acc)));
        }
    }
    let infinite = b.is_sym("oo");
    // A polynomial in k from a whole-number start: fit the closed form exactly.
    if let (Some(c), Some(lo)) = (to_poly_e(&e, k), a.int()) {
        if !infinite {
            let deg = c.len() - 1;
            let pts: Vec<i64> = (0..=deg as i64 + 1).map(|j| lo + j).collect();
            let mut ys = vec![];
            let mut run = n(0);
            for &p in &pts {
                run = simplify(&add(vec![run, e.subst(k, &n(p))]));
                ys.push(run.clone());
            }
            let m = "__m";
            let mut terms = vec![];
            for (i, &xi) in pts.iter().enumerate() {
                let mut t = vec![ys[i].clone()];
                for (j, &xj) in pts.iter().enumerate() {
                    if i != j {
                        t.push(div(sub(sym(m), n(xj)), n(xi - xj)));
                    }
                }
                terms.push(mul(t));
            }
            let closed = simplify(&expand(&add(terms)));
            let closed = match to_poly(&closed, m) {
                Some(p) => poly::factored(&p, m),
                None => closed,
            };
            return simplify(&closed.subst(m, b));
        }
        if !is_zero(&e) {
            return sym("oo");
        }
    }
    // Geometric: each term a fixed multiple of the last.
    let ratio = simplify(&expand(&div(e.subst(k, &add(vec![sym(k), n(1)])), e.clone())));
    if !ratio.has(k) && !ratio.vars().iter().any(|v| v == k) {
        let first = simplify(&e.subst(k, a));
        if infinite {
            return match ratio.value() {
                Some(r) if r.norm() < 1.0 => simplify(&div(first, sub(n(1), ratio))),
                Some(_) => E::Fun("diverges".into(), vec![]),
                None => E::Fun("sum".into(), vec![e, sym(k), a.clone(), b.clone()]),
            };
        }
        if !ratio.is_one() {
            let count = simplify(&add(vec![sub(b.clone(), a.clone()), n(1)]));
            return simplify(&div(mul(vec![first, sub(n(1), pow(ratio.clone(), count))]), sub(n(1), ratio)));
        }
    }
    if infinite {
        // c/k^2 and c/k^4 from 1: π²/6 and π⁴/90.
        if let Some(r) = zeta(&e, k, a) {
            return r;
        }
        if let Some(v) = numeric_series(&e, k, a) {
            return v;
        }
    }
    E::Fun("sum".into(), vec![e, sym(k), a.clone(), b.clone()])
}

/// c/k^s from k = a ≥ 1: c(ζ(s) minus the terms before a). Exact at even s (π²/6, π⁴/90, …), ζ(3)
/// and the other odd ones as themselves, and ζ(s) for a letter s, where the sum adds up (s > 1).
fn zeta(e: &E, k: &str, a: &E) -> Option<E> {
    let lo = a.int()?;
    if lo < 1 || lo > 10_000 {
        return None;
    }
    let (c, rest) = simplify::split_coef(e);
    let E::Pow(b, p) = rest else { return None };
    if !b.is_sym(k) || p.vars().iter().any(|v| v == k) {
        return None;
    }
    let s = simplify(&neg((*p).clone()));
    if s.int().is_some_and(|s| s <= 1) {
        return Some(E::Fun("diverges".into(), vec![]));
    }
    let below: Vec<E> = (1..lo).map(|i| pow(n(i), (*p).clone())).collect();
    Some(simplify(&mul(vec![E::Num(c), sub(simplify::s_fun("zeta", vec![s]), add(below))])))
}

fn numeric_series(e: &E, k: &str, a: &E) -> Option<E> {
    let lo = a.int()?;
    let term = |i: i64| e.eval(&|s| (s == k).then_some(C::new(i as f64, 0.0)));
    let mut s = C::new(0.0, 0.0);
    let n_terms = 200_000i64;
    let mut prev = C::new(0.0, 0.0);
    for i in lo..lo + n_terms {
        prev = s;
        s += term(i)?;
    }
    let last = term(lo + n_terms - 1)?;
    if last.norm() > 1e-6 * s.norm().max(1e-300) && last.norm() > 1e-9 {
        return Some(E::Fun("diverges".into(), vec![]));
    }
    // Alternating: the average of the last two partial sums; otherwise add the tail's integral.
    let alternating = term(lo + n_terms)?.re.signum() != last.re.signum();
    let v = if alternating {
        (s + prev) * 0.5
    } else {
        let tail = quad(e, k, &E::Num(Q::new(BigInt::from(2 * (lo + n_terms) - 1), BigInt::from(2))), &sym("oo")).unwrap_or_default();
        s + tail
    };
    Some(recognise(v))
}

pub fn product(e: &E, k: &str, a: &E, b: &E) -> E {
    let e = simplify(e);
    match (a.int(), b.int()) {
        (Some(lo), Some(hi)) if hi - lo <= 20_000 => {
            if hi < lo {
                return n(1);
            }
            simplify(&expand(&s_mul((lo..=hi).map(|i| simplify(&e.subst(k, &n(i)))).collect())))
        }
        (Some(lo), None) if b.is_sym("oo") => products::infinite(&e, k, lo).unwrap_or_else(|| E::Fun("product".into(), vec![e, sym(k), a.clone(), b.clone()])),
        _ => E::Fun("product".into(), vec![e, sym(k), a.clone(), b.clone()]),
    }
}

/// Whether e is zero at several points (for checks where exact simplification isn't enough).
pub fn zero_at_points(e: &E) -> bool {
    let vars: Vec<String> = e.vars().into_iter().collect();
    let pts = [0.37, 1.13, 1.71, 2.29, 0.83];
    let mut checked = 0;
    for (k, p) in pts.iter().enumerate() {
        let env = |s: &str| vars.iter().position(|v| v == s).map(|i| C::new(p + 0.31 * i as f64 + 0.07 * k as f64, 0.0));
        if let Some(v) = e.eval(&env) {
            checked += 1;
            if v.norm() > 1e-8 {
                return false;
            }
        }
    }
    checked >= 3
}

/// A function's value numerically.
pub fn numeric_fun(f: &str, a: &[E], env: &dyn Fn(&str) -> Option<C>) -> Option<Option<C>> {
    if BINDS.contains(&f) {
        // Integrals and sums left unevaluated are worked out numerically here.
        let body = a.first()?;
        let E::Sym(v) = a.get(1)? else { return Some(None) };
        let inner = |val: C| body.eval(&|s| if s == v { Some(val) } else { env(s) });
        return Some(match (f, a.len()) {
            ("integrate", 4) => {
                let (lo, hi) = (a[2].eval(env)?, a[3].eval(env)?);
                let g = |t: f64| inner(C::new(t, 0.0));
                if lo.re.is_finite() && hi.re.is_finite() {
                    gk_adaptive(&g, lo.re, hi.re, 0)
                } else {
                    None
                }
            }
            _ => None,
        });
    }
    let args: Vec<C> = a.iter().map(|x| x.eval(env)).collect::<Option<_>>()?;
    let x = *args.first()?;
    let real = |v: f64| Some(C::new(v, 0.0));
    Some(match (f, args.len()) {
        ("approx", 1) => Some(x),
        ("zeta", 1) => super::special::zeta(x),
        ("gamma", 1) => super::special::gamma(x),
        ("sin", 1) => Some(x.sin()),
        ("cos", 1) => Some(x.cos()),
        ("tan", 1) => Some(x.tan()),
        ("sec", 1) => Some(x.cos().inv()),
        ("csc", 1) => Some(x.sin().inv()),
        ("cot", 1) => Some(x.tan().inv()),
        ("asin", 1) => Some(x.asin()),
        ("acos", 1) => Some(x.acos()),
        ("atan", 1) => Some(x.atan()),
        ("sinh", 1) => Some(x.sinh()),
        ("cosh", 1) => Some(x.cosh()),
        ("tanh", 1) => Some(x.tanh()),
        ("ln", 1) => {
            if x.im == 0.0 && x.re > 0.0 {
                real(x.re.ln())
            } else {
                Some(x.ln())
            }
        }
        ("abs", 1) => real(x.norm()),
        ("arg", 1) => real(x.arg()),
        ("re", 1) => real(x.re),
        ("im", 1) => real(x.im),
        ("conj", 1) => Some(x.conj()),
        ("floor", 1) => real(x.re.floor()),
        ("ceil", 1) => real(x.re.ceil()),
        ("round", 1) => real(x.re.round()),
        ("sign", 1) => real(x.re.signum()),
        ("factorial", 1) if x.re >= 0.0 && x.re.fract() == 0.0 && x.re <= 170.0 => real((1..=x.re as u64).map(|i| i as f64).product()),
        _ => None,
    })
}
