//! Putting an expression in its simplest canonical form: like terms collected, powers of the
//! same base joined, numbers worked out exactly, roots of numbers taken out where they're
//! whole ("√8" is "2·√2"), and the values of functions that are known exactly (sin(π/6) is
//! 1/2). [`expand`] multiplies out; [`num_den`] and [`cancel`] work with fractions.

use super::*;
use num_integer::{Integer, Roots};
use num_traits::{Signed, Zero};
use std::collections::BTreeMap;

/// Largest exponent worked out exactly (beyond it the power stays as it is).
const MAX_EXP: i64 = 100_000;
/// Largest number of bits a worked-out power may have.
const MAX_BITS: u64 = 400_000;

pub fn simplify(e: &E) -> E {
    match e {
        E::Num(_) | E::Sym(_) | E::Undef => e.clone(),
        E::Add(v) => s_add(v.iter().map(simplify).collect()),
        E::Mul(v) => s_mul(v.iter().map(simplify).collect()),
        E::Pow(b, x) => s_pow(simplify(b), simplify(x)),
        E::Fun(f, a) if super::calculus::BINDS.contains(&f.as_str()) => super::calculus::call(f, a),
        E::Fun(f, a) => s_fun(f, a.iter().map(simplify).collect()),
        E::Mat(r) => E::Mat(r.iter().map(|row| row.iter().map(simplify).collect()).collect()),
    }
}

/// The coefficient and the rest of a term: 3·x² is (3, x²).
pub fn split_coef(t: &E) -> (Q, E) {
    match t {
        E::Num(v) => (v.clone(), n(1)),
        E::Mul(v) if matches!(v.first(), Some(E::Num(_))) => {
            let c = v[0].num().cloned().unwrap_or_else(|| q(1));
            let rest: Vec<E> = v[1..].to_vec();
            (c, if rest.len() == 1 { rest[0].clone() } else { E::Mul(rest) })
        }
        _ => (q(1), t.clone()),
    }
}

fn with_coef(c: Q, rest: E) -> E {
    if c.is_one() {
        return rest;
    }
    if rest.is_one() {
        return E::Num(c);
    }
    match rest {
        E::Mul(mut v) => {
            v.insert(0, E::Num(c));
            E::Mul(v)
        }
        r => E::Mul(vec![E::Num(c), r]),
    }
}

/// A sum of simplified terms, simplified.
pub fn s_add(terms: Vec<E>) -> E {
    let mut flat = Vec::new();
    for t in terms {
        match t {
            E::Add(v) => flat.extend(v),
            E::Undef => return E::Undef,
            t => flat.push(t),
        }
    }
    if flat.iter().any(|t| matches!(t, E::Mat(_))) {
        return super::matrix::add_all(flat);
    }
    let mut constant = q(0);
    let mut like: BTreeMap<E, Q> = BTreeMap::new();
    for t in flat {
        if let E::Num(v) = &t {
            constant += v;
            continue;
        }
        let (c, rest) = split_coef(&t);
        *like.entry(rest).or_insert_with(|| q(0)) += c;
    }
    let mut out: Vec<E> = like.into_iter().filter(|(_, c)| !c.is_zero()).map(|(r, c)| with_coef(c, r)).collect();
    if !constant.is_zero() {
        out.insert(0, E::Num(constant));
    }
    match out.len() {
        0 => n(0),
        1 => out.pop().unwrap_or_else(|| n(0)),
        _ => {
            out.sort();
            E::Add(out)
        }
    }
}

/// A product of simplified factors, simplified.
pub fn s_mul(factors: Vec<E>) -> E {
    let mut flat = Vec::new();
    for f in factors {
        match f {
            E::Mul(v) => flat.extend(v),
            f => flat.push(f),
        }
    }
    if flat.iter().any(|f| matches!(f, E::Undef)) {
        return E::Undef;
    }
    if flat.iter().any(|f| matches!(f, E::Mat(_))) {
        return super::matrix::mul_all(flat);
    }
    let mut c = q(1);
    let mut bases: BTreeMap<E, Vec<E>> = BTreeMap::new();
    for f in flat {
        match f {
            E::Num(v) => c *= v,
            E::Pow(b, x) => bases.entry(*b).or_default().push(*x),
            f => bases.entry(f).or_default().push(n(1)),
        }
    }
    if c.is_zero() {
        return n(0);
    }
    let mut out = Vec::new();
    let mut again = false;
    for (b, xs) in bases {
        let p = s_pow(b, s_add(xs));
        match p {
            E::Num(v) => c *= v,
            E::Undef => return E::Undef,
            E::Mul(_) => {
                again = true;
                out.push(p);
            }
            p => out.push(p),
        }
    }
    if again {
        out.push(E::Num(c));
        return s_mul(out);
    }
    if c.is_zero() {
        return n(0);
    }
    out.sort();
    // A number times a sum is spread over it, so like terms meet: 2·(x + 1) is 2·x + 2.
    if out.len() == 1 && !c.is_one() {
        if let E::Add(ts) = &out[0] {
            return s_add(ts.iter().map(|t| s_mul(vec![E::Num(c.clone()), t.clone()])).collect());
        }
    }
    match out.len() {
        0 => E::Num(c),
        1 if c.is_one() => out.pop().unwrap_or_else(|| n(1)),
        _ => with_coef(c, if out.len() == 1 { out.pop().unwrap_or_else(|| n(1)) } else { E::Mul(out) }),
    }
}

/// `b` to the power `x`, both simplified.
pub fn s_pow(b: E, x: E) -> E {
    if matches!(b, E::Undef) || matches!(x, E::Undef) {
        return E::Undef;
    }
    if x.is_zero() {
        return n(1);
    }
    if x.is_one() {
        return b;
    }
    if b.is_one() {
        return n(1);
    }
    if b.is_zero() {
        return match x.num() {
            Some(v) if v.is_positive() => n(0),
            Some(_) => E::Undef,
            None => E::Pow(Box::new(b), Box::new(x)),
        };
    }
    if let E::Mat(_) = b {
        return match x.int() {
            Some(k) => super::matrix::power(&b, k),
            None => E::Undef,
        };
    }
    if let (E::Num(bv), E::Num(xv)) = (&b, &x) {
        if let Some(r) = num_pow(bv, xv) {
            return r;
        }
    }
    if b.is_sym("i") {
        if let Some(k) = x.int() {
            return match k.rem_euclid(4) {
                0 => n(1),
                1 => sym("i"),
                2 => n(-1),
                _ => E::Mul(vec![n(-1), sym("i")]),
            };
        }
    }
    if b.is_sym("e") {
        // Euler: e^(i·k·π) is cos(kπ) + i·sin(kπ), exactly where those are known.
        if let Some(k) = imag_pi_multiple(&x) {
            let angle = s_mul(vec![E::Num(k), sym("pi")]);
            let (c, s) = (s_fun("cos", vec![angle.clone()]), s_fun("sin", vec![angle]));
            if !matches!(c, E::Fun(..)) && !matches!(s, E::Fun(..)) {
                return s_add(vec![c, s_mul(vec![sym("i"), s])]);
            }
        }
        if let E::Fun(f, a) = &x {
            if f == "ln" && a.len() == 1 {
                return a[0].clone();
            }
        }
    }
    if b.is_sym("oo") {
        return match x.num() {
            Some(v) if v.is_positive() => sym("oo"),
            Some(_) => n(0),
            None => E::Pow(Box::new(b), Box::new(x)),
        };
    }
    match b {
        E::Pow(bb, y) => {
            let positive = matches!(bb.as_ref(), E::Num(v) if v.is_positive()) || bb.is_sym("e") || bb.is_sym("pi");
            if x.int().is_some() || positive || y.int().is_some_and(|k| k % 2 != 0) && x.num().is_some() {
                return s_pow(*bb, s_mul(vec![*y, x]));
            }
            E::Pow(Box::new(E::Pow(bb, y)), Box::new(x))
        }
        E::Mul(fs) if x.int().is_some() => s_mul(fs.into_iter().map(|f| s_pow(f, x.clone())).collect()),
        E::Mul(fs) if matches!(fs.first(), Some(E::Num(v)) if v.is_positive()) => {
            // A positive number's power can be taken apart: √(4·x) is 2·√x.
            let mut it = fs.into_iter();
            let c = it.next().unwrap_or_else(|| n(1));
            let rest: Vec<E> = it.collect();
            let rest = if rest.len() == 1 { rest.into_iter().next().unwrap_or_else(|| n(1)) } else { E::Mul(rest) };
            s_mul(vec![s_pow(c, x.clone()), E::Pow(Box::new(rest), Box::new(x))])
        }
        b => E::Pow(Box::new(b), Box::new(x)),
    }
}

/// A number to a number's power, when it can be written exactly.
fn num_pow(b: &Q, x: &Q) -> Option<E> {
    let p = x.numer().to_i64()?;
    let r = x.denom().to_i64()?;
    if p.abs() > MAX_EXP || (b.numer().bits().max(b.denom().bits())).saturating_mul(p.unsigned_abs()) > MAX_BITS {
        return None;
    }
    let raised = qpow(b, p);
    if r == 1 {
        return Some(E::Num(raised));
    }
    if r > 64 {
        return None;
    }
    // raised^(1/r): take out what's a whole r-th power, with the denominator made whole.
    let neg = raised.is_negative();
    let a = raised.abs();
    let d = a.denom().clone();
    let top = a.numer() * d.pow((r - 1) as u32);
    let (out, inside) = take_root(&top, r as u32);
    let coef = Q::new(out, d);
    let mut parts = vec![E::Num(coef)];
    if !inside.is_one() {
        parts.push(E::Pow(Box::new(E::Num(Q::from_integer(inside))), Box::new(frac(1, r))));
    }
    if neg {
        if r % 2 == 1 {
            parts.push(n(-1));
        } else if r == 2 {
            parts.push(sym("i"));
        } else {
            return None;
        }
    }
    Some(s_mul_plain(parts))
}

/// Multiplies parts that are already in their simplest form, without collecting them again.
fn s_mul_plain(parts: Vec<E>) -> E {
    let mut c = q(1);
    let mut rest = vec![];
    for p in parts {
        match p {
            E::Num(v) => c *= v,
            p => rest.push(p),
        }
    }
    rest.sort();
    match rest.len() {
        0 => E::Num(c),
        1 if c.is_one() => rest.pop().unwrap_or_else(|| n(1)),
        _ => with_coef(c, if rest.len() == 1 { rest.pop().unwrap_or_else(|| n(1)) } else { E::Mul(rest) }),
    }
}

pub fn qpow(b: &Q, p: i64) -> Q {
    let base = if p < 0 { b.recip() } else { b.clone() };
    let mut out = q(1);
    let mut sq = base;
    let mut k = p.unsigned_abs();
    while k > 0 {
        if k & 1 == 1 {
            out *= &sq;
        }
        k >>= 1;
        if k > 0 {
            sq = &sq * &sq;
        }
    }
    out
}

/// `v` as out^r · inside, with as much as can be found taken out.
pub fn take_root(v: &BigInt, r: u32) -> (BigInt, BigInt) {
    let mut out = BigInt::from(1);
    let mut inside = BigInt::from(1);
    let mut rest = v.clone();
    if rest.is_zero() {
        return (BigInt::from(0), BigInt::from(1));
    }
    let mut p = BigInt::from(2);
    let limit = BigInt::from(20_000);
    while p <= limit && &p * &p <= rest {
        let mut k = 0u32;
        while (&rest % &p).is_zero() {
            rest /= &p;
            k += 1;
        }
        if k > 0 {
            out *= p.pow(k / r);
            inside *= p.pow(k % r);
        }
        p += if p == BigInt::from(2) { 1 } else { 2 };
    }
    // What's left may still be a perfect power.
    let root = rest.nth_root(r);
    if root.pow(r) == rest {
        out *= root;
    } else {
        inside *= rest;
    }
    (out, inside)
}

/// A function of simplified arguments, with values known exactly worked out.
pub fn s_fun(f: &str, a: Vec<E>) -> E {
    if a.iter().any(|x| matches!(x, E::Undef)) {
        return E::Undef;
    }
    let one = a.len() == 1;
    let x = a.first().cloned().unwrap_or(E::Undef);
    match f {
        "sqrt" if one => return s_pow(x, frac(1, 2)),
        "cbrt" if one => return s_pow(x, frac(1, 3)),
        "root" if a.len() == 2 => return s_pow(x, s_pow(a[1].clone(), n(-1))),
        "exp" if one => return s_pow(sym("e"), x),
        "log" if a.len() == 2 => return s_mul(vec![s_fun("ln", vec![x]), s_pow(s_fun("ln", vec![a[1].clone()]), n(-1))]),
        "log10" | "lg" if one => return s_fun("log", vec![x, n(10)]),
        "log2" if one => return s_fun("log", vec![x, n(2)]),
        "log" if one => return s_fun("ln", vec![x]),
        _ => {}
    }
    if let Some(v) = super::matrix::fun(f, &a) {
        return v;
    }
    if let Some(v) = exact_fun(f, &a) {
        return v;
    }
    E::Fun(f.to_string(), a)
}

fn exact_fun(f: &str, a: &[E]) -> Option<E> {
    let x = a.first()?;
    let int = |e: &E| e.num().filter(|v| v.is_integer()).map(|v| v.to_integer());
    match (f, a.len()) {
        ("zeta", 1) => return x.num().filter(|v| v.is_integer()).and_then(|v| v.to_integer().to_i64()).and_then(super::special::zeta_exact),
        ("ln", 1) => {
            if x.is_one() {
                return Some(n(0));
            }
            if x.is_zero() {
                return Some(E::Undef);
            }
            if x.is_sym("e") {
                return Some(n(1));
            }
            if let E::Pow(b, p) = x {
                if b.is_sym("e") && p.value().is_some_and(|v| v.im == 0.0) {
                    return Some((**p).clone());
                }
            }
            None
        }
        ("abs", 1) => {
            if let Some(v) = x.num() {
                return Some(E::Num(v.abs()));
            }
            if x.is_sym("pi") || x.is_sym("e") {
                return Some(x.clone());
            }
            let (re, im) = super::digits::exact_complex(x)?;
            Some(s_pow(E::Num(&re * &re + &im * &im), frac(1, 2)))
        }
        ("re" | "im" | "conj", 1) => {
            let (re, im) = super::digits::exact_complex(x)?;
            Some(match f {
                "re" => E::Num(re),
                "im" => E::Num(im),
                _ => s_add(vec![E::Num(re), s_mul(vec![E::Num(-im), sym("i")])]),
            })
        }
        ("floor" | "ceil" | "round" | "sign", 1) => {
            let v = x.num()?;
            Some(E::Num(match f {
                "floor" => v.floor(),
                "ceil" => v.ceil(),
                "round" => v.round(),
                _ => q(v.signum().to_integer().to_i64().unwrap_or(0)),
            }))
        }
        ("factorial", 1) => {
            let k = int(x)?.to_u64()?;
            if k > 5000 {
                return None;
            }
            Some(E::Num(Q::from_integer((1..=k).fold(BigInt::from(1), |acc, i| acc * i))))
        }
        ("binomial" | "choose" | "nCr", 2) => {
            let (nn, k) = (int(x)?.to_i64()?, int(&a[1])?.to_i64()?);
            if k < 0 || nn < 0 || k > nn || nn > 100_000 {
                return Some(n(0));
            }
            let k = k.min(nn - k);
            let mut v = BigInt::from(1);
            for i in 0..k {
                v = v * (nn - i) / (i + 1);
            }
            Some(E::Num(Q::from_integer(v)))
        }
        ("gcd" | "lcm" | "mod", 2) => {
            let (p, r) = (int(x)?, int(&a[1])?);
            if r.is_zero() && f == "mod" {
                return Some(E::Undef);
            }
            Some(E::Num(Q::from_integer(match f {
                "gcd" => p.gcd(&r),
                "lcm" => p.lcm(&r),
                _ => p.mod_floor(&r),
            })))
        }
        ("sin" | "cos" | "tan" | "sec" | "csc" | "cot", 1) => {
            let k = pi_multiple(x)?;
            let s = |k: &Q| sin_pi(k);
            let half = Q::new(BigInt::from(1), BigInt::from(2));
            let (sv, cv) = (s(&k)?, s(&(&k + &half))?);
            let ratio = |a: E, b: E| if b.is_zero() { E::Undef } else { simplify(&div(a, b)) };
            Some(match f {
                "sin" => sv,
                "cos" => cv,
                "tan" => ratio(sv, cv),
                "sec" => ratio(n(1), cv),
                "csc" => ratio(n(1), sv),
                _ => ratio(cv, sv),
            })
        }
        ("asin" | "acos" | "atan", 1) => {
            let v = x.num()?;
            let table: &[(Q, Q)] = &[];
            let _ = table;
            let pi_times = |a: i64, b: i64| simplify(&mul(vec![frac(a, b), sym("pi")]));
            let h = Q::new(BigInt::from(1), BigInt::from(2));
            let found = if v.is_zero() {
                Some((0, 1))
            } else if v.is_one() {
                Some((1, if f == "atan" { 4 } else { 2 }))
            } else if *v == -q(1) {
                Some((-1, if f == "atan" { 4 } else { 2 }))
            } else if *v == h && f != "atan" {
                Some((1, 6))
            } else if *v == -h.clone() && f != "atan" {
                Some((-1, 6))
            } else {
                None
            }?;
            let asin = pi_times(found.0, found.1);
            Some(if f == "acos" { simplify(&sub(pi_times(1, 2), asin)) } else { asin })
        }
        ("sinh" | "cosh" | "tanh", 1) if x.is_zero() => Some(n(if f == "cosh" { 1 } else { 0 })),
        _ => None,
    }
}

/// k when `x` is k·i·π with k a number.
fn imag_pi_multiple(x: &E) -> Option<Q> {
    let E::Mul(v) = x else { return None };
    let mut k = q(1);
    let (mut i, mut p) = (false, false);
    for f in v {
        match f {
            E::Num(c) => k *= c,
            E::Sym(s) if s == "i" && !i => i = true,
            E::Sym(s) if s == "pi" && !p => p = true,
            _ => return None,
        }
    }
    (i && p).then_some(k)
}

/// k when `x` is k·π with k a number.
fn pi_multiple(x: &E) -> Option<Q> {
    if x.is_zero() {
        return Some(q(0));
    }
    if x.is_sym("pi") {
        return Some(q(1));
    }
    if let E::Mul(v) = x {
        if v.len() == 2 && v[1].is_sym("pi") {
            return v[0].num().cloned();
        }
    }
    None
}

/// sin(k·π) for the k whose value is known exactly.
fn sin_pi(k: &Q) -> Option<E> {
    let two = q(2);
    let k = k - (k / &two).floor() * &two; // into [0, 2)
    let (neg, k) = if k >= q(1) { (true, k - q(1)) } else { (false, k) };
    let k = if k > Q::new(1.into(), 2.into()) { q(1) - k } else { k }; // sin(π - t) = sin t
    let d = k.denom().to_i64()?;
    let nn = k.numer().to_i64()?;
    let v = match (nn, d) {
        (0, _) => n(0),
        (1, 6) => frac(1, 2),
        (1, 4) => s_pow(n(2), frac(-1, 2)),
        (1, 3) => s_mul(vec![frac(1, 2), s_pow(n(3), frac(1, 2))]),
        (1, 2) => n(1),
        _ => return None,
    };
    Some(if neg { s_mul(vec![n(-1), v]) } else { v })
}

/// Multiplied out: products of sums and whole powers of sums become sums.
pub fn expand(e: &E) -> E {
    let e = match e {
        E::Add(v) => s_add(v.iter().map(expand).collect()),
        E::Mul(v) => s_mul(v.iter().map(expand).collect()),
        E::Pow(b, x) => s_pow(expand(b), simplify(x)),
        E::Fun(f, a) => s_fun(f, a.iter().map(expand).collect()),
        other => simplify(other),
    };
    match &e {
        E::Mul(v) => {
            let mut acc: Vec<E> = vec![n(1)];
            for f in v {
                let terms: Vec<E> = match f {
                    E::Add(ts) => ts.clone(),
                    E::Pow(b, x) if matches!(**b, E::Add(_)) && x.int().is_some_and(|k| (2..=40).contains(&k)) => match expand(f) {
                        E::Add(ts) => ts,
                        o => vec![o],
                    },
                    f => vec![f.clone()],
                };
                if acc.len() * terms.len() > 20_000 {
                    return e;
                }
                acc = acc.iter().flat_map(|a| terms.iter().map(move |t| s_mul(vec![a.clone(), t.clone()]))).collect();
            }
            s_add(acc)
        }
        E::Pow(b, x) if matches!(**b, E::Add(_)) => match x.int() {
            Some(k) if (2..=40).contains(&k) => {
                // Multiplied term by term (s_mul would join the factors back into a power).
                let terms = |x: &E| match x {
                    E::Add(t) => t.clone(),
                    o => vec![o.clone()],
                };
                let base = terms(b);
                let mut out = base.clone();
                for _ in 1..k {
                    if out.len() * base.len() > 20_000 {
                        return e;
                    }
                    out = terms(&s_add(out.iter().flat_map(|x| base.iter().map(move |y| expand(&s_mul(vec![x.clone(), y.clone()])))).collect()));
                }
                s_add(out)
            }
            Some(k) if (-40..=-2).contains(&k) => s_pow(expand(&s_pow((**b).clone(), n(-k))), n(-1)),
            _ => e,
        },
        _ => e,
    }
}

/// The expression as numerator over denominator, both expanded: x + 1/x is (x² + 1, x).
pub fn num_den(e: &E) -> (E, E) {
    let (a, b) = nd(e);
    (expand(&a), expand(&b))
}

fn nd(e: &E) -> (E, E) {
    match e {
        E::Num(v) => (E::Num(Q::from_integer(v.numer().clone())), E::Num(Q::from_integer(v.denom().clone()))),
        E::Mul(v) => {
            let parts: Vec<(E, E)> = v.iter().map(nd).collect();
            (s_mul(parts.iter().map(|p| p.0.clone()).collect()), s_mul(parts.into_iter().map(|p| p.1).collect()))
        }
        E::Add(v) => {
            let parts: Vec<(E, E)> = v.iter().map(nd).collect();
            // Over the product of the distinct denominators.
            let mut dens: Vec<E> = vec![];
            for (_, d) in &parts {
                if !d.is_one() && !dens.contains(d) {
                    dens.push(d.clone());
                }
            }
            let den = s_mul(dens.clone());
            let top = s_add(parts.into_iter().map(|(a, d)| s_mul(vec![a, simplify(&div(den.clone(), d))])).collect());
            (expand(&top), den)
        }
        E::Pow(b, x) => match x.num() {
            Some(k) if k.is_negative() => {
                let (a, d) = nd(b);
                let k = -k.clone();
                if k.is_integer() {
                    (s_pow(d, E::Num(k.clone())), s_pow(a, E::Num(k)))
                } else {
                    (n(1), s_pow((**b).clone(), E::Num(k)))
                }
            }
            Some(k) if k.is_integer() => {
                let (a, d) = nd(b);
                (s_pow(a, (**x).clone()), s_pow(d, (**x).clone()))
            }
            _ => (e.clone(), n(1)),
        },
        _ => (e.clone(), n(1)),
    }
}

/// A fraction of polynomials in one variable with common factors cancelled:
/// (x² - 1)/(x - 1) is x + 1. Other expressions come back simplified.
pub fn cancel(e: &E) -> E {
    let e = simplify(e);
    let Some(x) = main_var(&e, None) else { return e };
    if e.vars().len() != 1 {
        return e;
    }
    let (top, bottom) = num_den(&e);
    let (Some(p), Some(d)) = (super::poly::to_poly(&top, &x), super::poly::to_poly(&bottom, &x)) else { return e };
    let g = super::poly::gcd(&p, &d);
    let (p, _) = super::poly::divmod(&p, &g);
    let (d, _) = super::poly::divmod(&d, &g);
    simplify(&div(super::poly::from_poly(&p, &x), super::poly::from_poly(&d, &x)))
}

/// Whether `e` is zero: worked out exactly, or failing that checked at several points.
pub fn is_zero(e: &E) -> bool {
    let s = simplify(&expand(e));
    if s.is_zero() {
        return true;
    }
    if !s.vars().is_empty() || s.value().is_none() {
        return super::calculus::zero_at_points(&s);
    }
    s.value().is_some_and(|v| v.norm() < 1e-12)
}
