//! Decimals: exact fractions to as many digits as asked; roots, π and e to as many digits by
//! whole-number arithmetic; anything else from the processor's numbers (15 digits). Also exact
//! complex numbers (a + b·i with fractions) and recognising a decimal as a simple fraction.

use super::*;
use num_integer::Roots;
use num_traits::{Signed, Zero};

/// A decimal found numerically, as an expression (shown with ≈).
pub fn complex_e(c: C) -> E {
    let part = |v: f64| match super::parse::decimal(&format!("{:e}", v.abs()).replace('e', "E")) {
        Some(r) => E::Num(if v < 0.0 { -r } else { r }),
        None => E::Undef,
    };
    let re = part(if c.re.abs() < 1e-14 * c.norm().max(1e-300) { 0.0 } else { c.re });
    if c.im.abs() <= 1e-12 * c.re.abs().max(1e-300) || c.im == 0.0 {
        return re;
    }
    simplify::s_add(vec![re, simplify::s_mul(vec![part(c.im), sym("i")])])
}

/// a + b·i, when the expression is built from fractions and i alone.
pub fn exact_complex(e: &E) -> Option<(Q, Q)> {
    match e {
        E::Num(v) => Some((v.clone(), q(0))),
        E::Sym(s) if s == "i" => Some((q(0), q(1))),
        E::Add(v) => v.iter().try_fold((q(0), q(0)), |(a, b), t| {
            let (c, d) = exact_complex(t)?;
            Some((a + c, b + d))
        }),
        E::Mul(v) => v.iter().try_fold((q(1), q(0)), |(a, b), t| {
            let (c, d) = exact_complex(t)?;
            Some((&a * &c - &b * &d, &a * &d + &b * &c))
        }),
        E::Pow(b, x) => {
            let k = x.int().filter(|k| k.abs() <= 1000)?;
            let (a, bb) = exact_complex(b)?;
            let (mut ra, mut rb) = (q(1), q(0));
            for _ in 0..k.abs() {
                let (na, nb) = (&ra * &a - &rb * &bb, &ra * &bb + &rb * &a);
                ra = na;
                rb = nb;
            }
            if k < 0 {
                let d = &ra * &ra + &rb * &rb;
                if d.is_zero() {
                    return None;
                }
                Some((&ra / &d, -&rb / &d))
            } else {
                Some((ra, rb))
            }
        }
        _ => None,
    }
}

/// A fraction exactly to `digits` significant digits (rounded), trailing zeros dropped; "…"
/// marks where it was cut.
pub fn rational(v: &Q, digits: usize) -> String {
    if v.is_zero() {
        return "0".into();
    }
    let neg = v.is_negative();
    let a = v.abs();
    // Position of the first significant digit.
    let mut exp10: i64 = (a.numer().to_string().len() as i64) - (a.denom().to_string().len() as i64);
    let ten = Q::from_integer(BigInt::from(10));
    if simplify::qpow(&ten, exp10) > a {
        exp10 -= 1;
    }
    let shift = digits as i64 - 1 - exp10;
    let scaled = &a * simplify::qpow(&ten, shift);
    let exact = scaled.is_integer();
    let int = scaled.round().to_integer();
    let s = int.to_string();
    // Put the point back.
    let point = s.len() as i64 - shift;
    let mut out = if point <= 0 {
        format!("0.{}{}", "0".repeat((-point) as usize), s)
    } else if point as usize >= s.len() {
        format!("{}{}", s, "0".repeat(point as usize - s.len()))
    } else {
        format!("{}.{}", &s[..point as usize], &s[point as usize..])
    };
    if out.contains('.') {
        out = out.trim_end_matches('0').trim_end_matches('.').to_string();
    }
    if !exact {
        out.push('…');
    }
    if neg {
        format!("-{out}")
    } else {
        out
    }
}

/// The value as a decimal, to `digits` significant digits where the arithmetic allows it.
/// None when it isn't a number.
pub fn decimal(e: &E, digits: usize) -> Option<String> {
    if let E::Num(v) = e {
        return Some(rational(v, digits));
    }
    if let E::Fun(f, a) = e {
        if f == "approx" {
            return Some(format!("≈ {}", decimal(&a[0], 15)?.trim_end_matches('…')));
        }
    }
    if digits > 15 {
        if let Some(v) = fixed(e, digits + 10) {
            let scale = BigInt::from(10).pow((digits + 10) as u32);
            return Some(rational(&Q::new(v, scale), digits));
        }
    }
    let c = e.value()?;
    let f = |v: f64| {
        if v == 0.0 {
            return "0".to_string();
        }
        let s = format!("{:.*e}", 14, v);
        let (m, x) = s.split_once('e').unwrap_or((&s, "0"));
        let x: i32 = x.parse().unwrap_or(0);
        if (-6..=15).contains(&x) {
            let d = (14 - x).clamp(0, 20) as usize;
            let t = format!("{:.*}", d, v);
            if t.contains('.') {
                t.trim_end_matches('0').trim_end_matches('.').to_string()
            } else {
                t
            }
        } else {
            format!("{}e{}", m.trim_end_matches('0').trim_end_matches('.'), x)
        }
    };
    if !c.re.is_finite() || !c.im.is_finite() {
        return None;
    }
    let digits_note = if digits > 15 { " (15 digits)" } else { "" };
    let text = if c.im.abs() < 1e-14 * c.re.abs().max(1e-300) {
        f(c.re)
    } else if c.re.abs() < 1e-14 * c.im.abs() {
        format!("{}*i", f(c.im))
    } else {
        format!("{} {} {}*i", f(c.re), if c.im < 0.0 { "-" } else { "+" }, f(c.im.abs()))
    };
    Some(format!("{text}{digits_note}"))
}

/// The value times 10^places as a whole number, worked out with whole-number arithmetic: for
/// fractions, roots, π, e and their sums, products and whole powers. None for anything else.
fn fixed(e: &E, places: usize) -> Option<BigInt> {
    let one = BigInt::from(10).pow(places as u32);
    let mulf = |a: &BigInt, b: &BigInt| a * b / &one;
    match e {
        E::Num(v) => Some(v.numer() * &one / v.denom()),
        E::Sym(s) if s == "pi" => Some(pi(places)),
        E::Sym(s) if s == "e" => Some(euler(places)),
        E::Sym(s) if s == "euler_gamma" => Some(euler_gamma(places)),
        E::Add(v) => v.iter().try_fold(BigInt::zero(), |acc, t| Some(acc + fixed(t, places)?)),
        E::Mul(v) => v.iter().try_fold(one.clone(), |acc, t| Some(mulf(&acc, &fixed(t, places)?))),
        E::Pow(b, x) => {
            let k = x.num()?;
            let (p, r) = (k.numer().to_i64()?, k.denom().to_u32()?);
            if p.abs() > 10_000 || r > 64 {
                return None;
            }
            let base = fixed(b, places)?;
            let mut out = one.clone();
            for _ in 0..p.abs() {
                out = mulf(&out, &base);
            }
            if p < 0 {
                if out.is_zero() {
                    return None;
                }
                out = &one * &one / out;
            }
            if r > 1 {
                if out.is_negative() {
                    return None;
                }
                // (out/one)^(1/r)·one = (out·one^(r-1))^(1/r)
                out = (out * one.pow(r - 1)).nth_root(r);
            }
            Some(out)
        }
        _ => None,
    }
}

fn atan_inv(x: i64, one: &BigInt) -> BigInt {
    let x = BigInt::from(x);
    let x2 = &x * &x;
    let mut term = one / &x;
    let mut sum = term.clone();
    let mut k = 1i64;
    loop {
        term = term / &x2;
        if term.is_zero() {
            break;
        }
        let t = &term / BigInt::from(2 * k + 1);
        if k % 2 == 1 {
            sum -= t;
        } else {
            sum += t;
        }
        k += 1;
    }
    sum
}

fn pi(places: usize) -> BigInt {
    let guard = 10usize;
    let one = BigInt::from(10).pow((places + guard) as u32);
    let v = atan_inv(5, &one) * 16 - atan_inv(239, &one) * 4;
    v / BigInt::from(10).pow(guard as u32)
}

fn euler(places: usize) -> BigInt {
    let guard = 10usize;
    let one = BigInt::from(10).pow((places + guard) as u32);
    let mut term = one.clone();
    let mut sum = one.clone();
    let mut k = 1u64;
    while !term.is_zero() {
        term /= k;
        sum += &term;
        k += 1;
    }
    sum / BigInt::from(10).pow(guard as u32)
}

/// ln 2 times 10^places: 2·atanh(1/3) = Σ 2 / ((2j+1)·3^(2j+1)).
fn ln2(places: usize) -> BigInt {
    let one = BigInt::from(10).pow(places as u32);
    let mut power: BigInt = &one * 2 / 3;
    let mut sum = BigInt::zero();
    let mut j = 0u64;
    while !power.is_zero() {
        sum += &power / BigInt::from(2 * j + 1);
        power /= 9;
        j += 1;
    }
    sum
}

/// Euler's constant γ times 10^places, by Brent and McMillan's method: with n = 2^m,
/// γ ≈ U/V − ln n, where V = Σ (n^j/j!)² and U = Σ (n^j/j!)²·H_j, wrong by about e^(−4n).
fn euler_gamma(places: usize) -> BigInt {
    let guard = 12usize;
    let p = places + guard;
    let one = BigInt::from(10).pow(p as u32);
    // The error e^(−4n) is under 10^(−p) once n ≥ p·ln 10 / 4.
    let m = (p as f64 * std::f64::consts::LN_10 / 4.0 + 1.0).log2().ceil() as u32;
    let n = BigInt::from(1u8) << m;
    let n2 = &n * &n;
    let ln_n = ln2(p) * BigInt::from(m);
    // A_0 = −ln n, B_0 = 1; B_j = B_{j−1}·n²/j², A_j = (A_{j−1}·n²/j + B_j)/j.
    let (mut a, mut b) = (-ln_n.clone(), one.clone());
    let (mut u, mut v) = (a.clone(), b.clone());
    let mut j = 1u64;
    while !b.is_zero() || !a.is_zero() {
        let jj = BigInt::from(j);
        b = &b * &n2 / (&jj * &jj);
        a = (&a * &n2 / &jj + &b) / &jj;
        u += &a;
        v += &b;
        j += 1;
    }
    (u * &one / v) / BigInt::from(10).pow(guard as u32)
}

/// The closest fraction with a denominator up to `max_den` (continued fractions).
pub fn simple_fraction(v: f64, max_den: i64) -> Option<Q> {
    if !v.is_finite() {
        return None;
    }
    let (mut h0, mut h1, mut k0, mut k1) = (0i64, 1i64, 1i64, 0i64);
    let mut x = v;
    for _ in 0..40 {
        let a = x.floor();
        if a.abs() > 1e12 {
            return None;
        }
        let a = a as i64;
        let (h2, k2) = (a.checked_mul(h1)?.checked_add(h0)?, a.checked_mul(k1)?.checked_add(k0)?);
        if k2 > max_den {
            break;
        }
        (h0, h1, k0, k1) = (h1, h2, k1, k2);
        let f = x - a as f64;
        if f.abs() < 1e-12 {
            break;
        }
        x = 1.0 / f;
    }
    (k1 != 0).then(|| Q::new(BigInt::from(h1), BigInt::from(k1)))
}
