//! Polynomials in one variable with exact fraction coefficients: reading one out of an
//! expression, dividing, greatest common divisors, and factoring over the rationals (rational
//! roots, then quadratic factors by Kronecker's method).

use super::simplify::{expand, s_add, s_mul, s_pow, simplify};
use super::*;
use num_integer::Integer;
use num_traits::{Signed, Zero};

/// Coefficients, lowest power first.
pub type P = Vec<Q>;

/// Coefficients that may hold other variables, lowest power first: a·x² + b·x + c is [c, b, a].
pub fn to_poly_e(e: &E, x: &str) -> Option<Vec<E>> {
    let e = expand(e);
    let terms = match &e {
        E::Add(v) => v.clone(),
        t => vec![t.clone()],
    };
    let mut coefs: Vec<Vec<E>> = vec![];
    for t in terms {
        let factors = match &t {
            E::Mul(v) => v.clone(),
            f => vec![f.clone()],
        };
        let mut k = 0usize;
        let mut rest = vec![];
        for f in factors {
            if f.is_sym(x) {
                k += 1;
            } else if let E::Pow(b, p) = &f {
                if b.is_sym(x) {
                    let d = p.int().filter(|d| (0..=1000).contains(d))?;
                    k += d as usize;
                } else if f.has(x) {
                    return None;
                } else {
                    rest.push(f);
                }
            } else if f.has(x) {
                return None;
            } else {
                rest.push(f);
            }
        }
        if coefs.len() <= k {
            coefs.resize(k + 1, vec![]);
        }
        coefs[k].push(s_mul(rest));
    }
    let mut out: Vec<E> = coefs.into_iter().map(s_add).collect();
    while out.len() > 1 && out.last().is_some_and(E::is_zero) {
        out.pop();
    }
    Some(out)
}

pub fn to_poly(e: &E, x: &str) -> Option<P> {
    to_poly_e(e, x)?.into_iter().map(|c| c.num().cloned()).collect()
}

pub fn from_poly_e(p: &[E], x: &str) -> E {
    s_add(p.iter().enumerate().map(|(k, c)| s_mul(vec![c.clone(), s_pow(sym(x), n(k as i64))])).collect())
}

pub fn from_poly(p: &P, x: &str) -> E {
    from_poly_e(&p.iter().map(|c| E::Num(c.clone())).collect::<Vec<_>>(), x)
}

pub fn trim(mut p: P) -> P {
    while p.len() > 1 && p.last().is_some_and(Zero::is_zero) {
        p.pop();
    }
    if p.is_empty() {
        p.push(q(0));
    }
    p
}

pub fn degree(p: &P) -> usize {
    trim(p.clone()).len() - 1
}

pub fn is_zero(p: &P) -> bool {
    p.iter().all(Zero::is_zero)
}

/// Quotient and remainder.
pub fn divmod(a: &P, b: &P) -> (P, P) {
    let b = trim(b.clone());
    let mut r = trim(a.clone());
    if is_zero(&b) {
        return (vec![q(0)], r);
    }
    let db = b.len() - 1;
    let lead = b[db].clone();
    if r.len() < b.len() {
        return (vec![q(0)], r);
    }
    let mut quo = vec![q(0); r.len() - db];
    while r.len() >= b.len() && !is_zero(&r) {
        let k = r.len() - 1 - db;
        let c = &r[r.len() - 1] / &lead;
        for (i, bc) in b.iter().enumerate() {
            let v = &r[i + k] - &c * bc;
            r[i + k] = v;
        }
        quo[k] = c;
        r.pop();
        r = trim(r);
        if r.len() == 1 && r[0].is_zero() {
            break;
        }
    }
    (trim(quo), r)
}

/// The monic greatest common divisor.
pub fn gcd(a: &P, b: &P) -> P {
    let (mut a, mut b) = (trim(a.clone()), trim(b.clone()));
    while !is_zero(&b) {
        let (_, r) = divmod(&a, &b);
        a = b;
        b = r;
    }
    let lead = a.last().cloned().unwrap_or_else(|| q(1));
    if lead.is_zero() {
        return vec![q(1)];
    }
    a.iter().map(|c| c / &lead).collect()
}

pub fn eval(p: &P, v: &Q) -> Q {
    p.iter().rev().fold(q(0), |acc, c| acc * v + c)
}

pub fn deriv(p: &P) -> P {
    trim(p.iter().enumerate().skip(1).map(|(k, c)| c * q(k as i64)).collect())
}

fn mul_p(a: &P, b: &P) -> P {
    let mut out = vec![q(0); a.len() + b.len() - 1];
    for (i, x) in a.iter().enumerate() {
        for (j, y) in b.iter().enumerate() {
            out[i + j] += x * y;
        }
    }
    trim(out)
}

/// The rational content and the primitive polynomial with whole coefficients: p = c·prim.
pub fn primitive(p: &P) -> (Q, Vec<BigInt>) {
    let p = trim(p.clone());
    let den = p.iter().fold(BigInt::from(1), |l, c| l.lcm(c.denom()));
    let ints: Vec<BigInt> = p.iter().map(|c| (c * Q::from_integer(den.clone())).to_integer()).collect();
    let mut g = ints.iter().fold(BigInt::from(0), |g, c| g.gcd(c));
    if g.is_zero() {
        g = BigInt::from(1);
    }
    if ints.last().is_some_and(|c| c.is_negative()) {
        g = -g;
    }
    let prim = ints.iter().map(|c| c / &g).collect();
    (Q::new(g, den), prim)
}

/// The divisors of |v|, when it's small enough to factor.
fn divisors(v: &BigInt) -> Option<Vec<BigInt>> {
    let v = v.abs();
    if v.is_zero() {
        return None;
    }
    let mut primes: Vec<(BigInt, u32)> = vec![];
    let mut rest = v.clone();
    let mut p = BigInt::from(2);
    let mut steps = 0u64;
    while &p * &p <= rest {
        steps += 1;
        if steps > 2_000_000 {
            return None;
        }
        let mut k = 0;
        while (&rest % &p).is_zero() {
            rest /= &p;
            k += 1;
        }
        if k > 0 {
            primes.push((p.clone(), k));
        }
        p += 1;
    }
    if rest > BigInt::from(1) {
        primes.push((rest, 1));
    }
    let mut out = vec![BigInt::from(1)];
    for (p, k) in primes {
        let mut next = vec![];
        for d in &out {
            let mut m = d.clone();
            for _ in 0..=k {
                next.push(m.clone());
                m *= &p;
            }
        }
        out = next;
        if out.len() > 5_000 {
            return None;
        }
    }
    Some(out)
}

/// Factors over the rationals: p = content · Π factor^multiplicity, factors primitive with
/// whole coefficients. Factors of degree 3 or more that it can't split are left whole.
pub fn factor(p: &P) -> (Q, Vec<(Vec<BigInt>, usize)>) {
    let (content, prim) = primitive(p);
    let mut f: P = prim.iter().map(|c| Q::from_integer(c.clone())).collect();
    let mut out: Vec<(Vec<BigInt>, usize)> = vec![];
    // Powers of x.
    let zeros = f.iter().take_while(|c| c.is_zero()).count();
    if zeros > 0 && f.len() > 1 {
        out.push((vec![BigInt::from(0), BigInt::from(1)], zeros));
        f.drain(..zeros);
    }
    // Rational roots p/q: p divides the constant, q the leading coefficient.
    if f.len() > 2 {
        let (_, ints) = primitive(&f);
        if let (Some(ps), Some(qs)) = (divisors(&ints[0]), divisors(ints.last().unwrap_or(&BigInt::from(1)))) {
            let mut tried = 0;
            'outer: for qd in &qs {
                for pd in &ps {
                    for sign in [1, -1] {
                        tried += 1;
                        if tried > 40_000 || f.len() <= 2 {
                            break 'outer;
                        }
                        let r = Q::new(pd * sign, qd.clone());
                        let mut mult = 0;
                        while f.len() > 1 && eval(&f, &r).is_zero() {
                            let lin = vec![-r.clone(), q(1)];
                            f = divmod(&f, &lin).0;
                            mult += 1;
                        }
                        if mult > 0 {
                            // As q·x - p, with whole coefficients.
                            out.push((vec![-r.numer().clone(), r.denom().clone()], mult));
                        }
                    }
                }
            }
        }
    }
    // Quadratic factors of what's left, by Kronecker's method.
    while f.len() > 4 {
        match quadratic_factor(&f) {
            Some(qf) => {
                let qp: P = qf.iter().map(|c| Q::from_integer(c.clone())).collect();
                let mut mult = 0;
                loop {
                    let (quo, rem) = divmod(&f, &qp);
                    if !is_zero(&rem) {
                        break;
                    }
                    f = quo;
                    mult += 1;
                }
                out.push((qf, mult));
            }
            None => break,
        }
    }
    let (c2, rest) = primitive(&f);
    if !(rest.len() == 1) {
        out.push((rest, 1));
    }
    let mut content = content * c2;
    // Each linear factor's whole coefficients carry their own scale: keep the product right.
    let mut check = vec![q(1)];
    for (fac, m) in &out {
        let fp: P = fac.iter().map(|c| Q::from_integer(c.clone())).collect();
        for _ in 0..*m {
            check = mul_p(&check, &fp);
        }
    }
    let lead_p = trim(p.clone()).last().cloned().unwrap_or_else(|| q(1));
    let lead_c = check.last().cloned().unwrap_or_else(|| q(1));
    if !lead_c.is_zero() {
        content = lead_p / lead_c;
    }
    (content, out)
}

/// A quadratic with whole coefficients dividing `f`, found from f's values at 0, 1 and -1.
fn quadratic_factor(f: &P) -> Option<Vec<BigInt>> {
    let pts = [q(0), q(1), q(-1)];
    let vals: Vec<BigInt> = pts.iter().map(|x| eval(f, x)).map(|v| v.to_integer()).collect();
    if vals.iter().any(Zero::is_zero) {
        return None;
    }
    let ds: Vec<Vec<BigInt>> = vals.iter().map(divisors).collect::<Option<_>>()?;
    let signed = |v: &Vec<BigInt>| v.iter().flat_map(|d| [d.clone(), -d.clone()]).collect::<Vec<_>>();
    let (d0, d1, d2) = (signed(&ds[0]), signed(&ds[1]), signed(&ds[2]));
    if d0.len() * d1.len() * d2.len() > 400_000 {
        return None;
    }
    for a0 in &d0 {
        for a1 in &d1 {
            for a2 in &d2 {
                // g(0) = c, g(1) = a + b + c, g(-1) = a - b + c.
                let two = BigInt::from(2);
                let s = a1 + a2 - a0 * &two;
                let t = a1 - a2;
                if !(&s % &two).is_zero() || !(&t % &two).is_zero() {
                    continue;
                }
                let (a, b, c) = (&s / &two, &t / &two, a0.clone());
                if a.is_zero() || a.is_negative() {
                    continue;
                }
                let g: P = vec![Q::from_integer(c.clone()), Q::from_integer(b.clone()), Q::from_integer(a.clone())];
                if is_zero(&divmod(f, &g).1) {
                    return Some(vec![c, b, a]);
                }
            }
        }
    }
    None
}

/// The factored form as an expression.
pub fn factored(p: &P, x: &str) -> E {
    let (c, fs) = factor(p);
    let mut parts = vec![E::Num(c)];
    for (f, m) in fs {
        let fp: P = f.iter().map(|c| Q::from_integer(c.clone())).collect();
        parts.push(E::Pow(Box::new(from_poly(&fp, x)), Box::new(n(m as i64))));
    }
    // Kept as written (not re-simplified, which would spread the number over a sum).
    let parts: Vec<E> = parts.into_iter().map(|p| match p {
        E::Pow(b, k) if k.is_one() => *b,
        p => p,
    }).filter(|p| !p.is_one()).collect();
    match parts.len() {
        0 => n(1),
        1 => parts.into_iter().next().unwrap_or_else(|| n(1)),
        _ => E::Mul(parts),
    }
}

/// Every root of a polynomial with number coefficients: exact ones (rational, and from
/// quadratic factors by the formula), then the rest found numerically.
pub fn roots(p: &P, x: &str) -> (Vec<E>, Vec<C>) {
    let _ = x;
    let (_, fs) = factor(p);
    let mut exact = vec![];
    let mut approx = vec![];
    for (f, _) in fs {
        let fp: P = f.iter().map(|c| Q::from_integer(c.clone())).collect();
        match fp.len() - 1 {
            0 => {}
            1 => exact.push(E::Num(-fp[0].clone() / fp[1].clone())),
            2 => {
                let (a, b, c) = (E::Num(fp[2].clone()), E::Num(fp[1].clone()), E::Num(fp[0].clone()));
                exact.extend(quadratic(&a, &b, &c));
            }
            _ => approx.extend(numeric_roots(&fp)),
        }
    }
    (exact, approx)
}

/// The two roots of a·x² + b·x + c by the formula.
pub fn quadratic(a: &E, b: &E, c: &E) -> Vec<E> {
    let disc = simplify(&sub(mul(vec![b.clone(), b.clone()]), mul(vec![n(4), a.clone(), c.clone()])));
    let root = simplify(&pow(disc.clone(), frac(1, 2)));
    let two_a = mul(vec![n(2), a.clone()]);
    let r1 = simplify(&expand(&div(add(vec![neg(b.clone()), root.clone()]), two_a.clone())));
    let r2 = simplify(&expand(&div(sub(neg(b.clone()), root), two_a)));
    if r1 == r2 {
        vec![r1]
    } else {
        vec![r1, r2]
    }
}

/// Roots found numerically (Durand-Kerner), then polished with Newton's method.
pub fn numeric_roots(p: &P) -> Vec<C> {
    let p = trim(p.clone());
    let d = p.len() - 1;
    if d == 0 {
        return vec![];
    }
    let lead = to_f64(&p[d]);
    let cs: Vec<C> = p.iter().map(|c| C::new(to_f64(c) / lead, 0.0)).collect();
    let f = |z: C| cs.iter().rev().fold(C::new(0.0, 0.0), |acc, c| acc * z + c);
    let df = |z: C| cs.iter().enumerate().skip(1).rev().fold(C::new(0.0, 0.0), |acc, (k, c)| acc * z + c * k as f64);
    let mut z: Vec<C> = (0..d).map(|k| C::from_polar(1.0, 0.4 + 2.0 * std::f64::consts::PI * k as f64 / d as f64) * 0.9).collect();
    for _ in 0..500 {
        let mut moved: f64 = 0.0;
        for i in 0..d {
            let mut den = C::new(1.0, 0.0);
            for j in 0..d {
                if i != j {
                    den *= z[i] - z[j];
                }
            }
            let step = f(z[i]) / den;
            z[i] -= step;
            moved = moved.max(step.norm());
        }
        if moved < 1e-15 {
            break;
        }
    }
    for r in z.iter_mut() {
        for _ in 0..5 {
            let d = df(*r);
            if d.norm() > 0.0 {
                *r -= f(*r) / d;
            }
        }
        if r.im.abs() < 1e-10 * r.re.abs().max(1.0) {
            r.im = 0.0;
        }
    }
    z.sort_by(|a, b| a.re.partial_cmp(&b.re).unwrap_or(std::cmp::Ordering::Equal).then(a.im.partial_cmp(&b.im).unwrap_or(std::cmp::Ordering::Equal)));
    z
}
