//! The Riemann zeta function ζ(s) and the gamma function Γ(z). Exact where maths knows the
//! value: ζ at an even number is a fraction times a power of π (from the Bernoulli numbers), at
//! zero and the negative whole numbers a fraction, and Γ at a whole number a factorial. Anywhere
//! else, a decimal, complex numbers included.

use super::*;
use std::f64::consts::PI;

/// The Bernoulli numbers B₀ to B_m (B₁ = -1/2).
fn bernoulli(m: usize) -> Vec<Q> {
    let mut b: Vec<Q> = Vec::with_capacity(m + 1);
    for j in 0..=m {
        if j == 0 {
            b.push(Q::one());
            continue;
        }
        // B_j = -1/(j+1) · Σ_{k<j} C(j+1, k) B_k.
        let mut total = Q::zero();
        let mut choose = BigInt::one();
        for (k, bk) in b.iter().enumerate() {
            total += Q::from_integer(choose.clone()) * bk;
            choose = choose * BigInt::from(j + 1 - k) / BigInt::from(k + 1);
        }
        b.push(-total / Q::from_integer(BigInt::from(j + 1)));
    }
    b
}

/// The largest whole number ζ is worked out exactly at, so a huge one stays quick.
const EXACT_UP_TO: i64 = 400;

/// ζ(k) exactly, for a whole number k: None where it has no known exact form (3, 5, 7, …).
/// ζ(1) is the pole: undefined.
pub fn zeta_exact(k: i64) -> Option<E> {
    if k.abs() > EXACT_UP_TO {
        return None;
    }
    match k {
        1 => Some(E::Undef),
        0 => Some(frac(-1, 2)),
        // ζ(-m) = -B_{m+1}/(m+1): zero at the negative even numbers.
        k if k < 0 => {
            let m = (-k) as usize;
            let b = bernoulli(m + 1).pop()?;
            Some(E::Num(-b / Q::from_integer(BigInt::from(m + 1))))
        }
        // ζ(2m) = (-1)^(m+1) B_{2m} (2π)^{2m} / (2 (2m)!).
        k if k % 2 == 0 => {
            let m = k as usize;
            let b = bernoulli(m).pop()?;
            let factorial: BigInt = (1..=m).map(BigInt::from).product();
            let sign = if (m / 2) % 2 == 1 { Q::one() } else { -Q::one() };
            let c = sign * b * Q::from_integer(BigInt::from(2).pow(m as u32)) / Q::from_integer(factorial * 2);
            Some(mul(vec![E::Num(c), pow(sym("pi"), n(k))]))
        }
        _ => None,
    }
}

/// erf(x) for a real x: its series near 0, a continued fraction for erfc further out.
pub fn erf(x: f64) -> f64 {
    if x.is_infinite() {
        return x.signum();
    }
    if x.abs() < 3.0 {
        let (mut term, mut total, x2) = (x, x, x * x);
        for n in 1..200 {
            term *= -x2 / n as f64;
            let add = term / (2 * n + 1) as f64;
            total += add;
            if add.abs() < 1e-17 * total.abs() {
                break;
            }
        }
        return 2.0 / PI.sqrt() * total;
    }
    let a = x.abs();
    let mut k = a;
    for n in (1..80).rev() {
        k = a + (n as f64 / 2.0) / k;
    }
    let erfc = (-a * a).exp() / (PI.sqrt() * k);
    x.signum() * (1.0 - erfc)
}

/// Γ(z) as a decimal (Lanczos, g = 7), the left half-plane by reflection. None at its poles.
pub fn gamma(z: C) -> Option<C> {
    if z.im == 0.0 && z.re <= 0.0 && z.re.fract() == 0.0 {
        return None;
    }
    if z.re < 0.5 {
        let s = (z * PI).sin();
        return Some(C::new(PI, 0.0) / (s * gamma(C::new(1.0, 0.0) - z)?));
    }
    const G: [f64; 9] = [
        0.999_999_999_999_809_9,
        676.520_368_121_885_1,
        -1_259.139_216_722_402_8,
        771.323_428_777_653_1,
        -176.615_029_162_140_6,
        12.507_343_278_686_905,
        -0.138_571_095_265_720_12,
        9.984_369_578_019_572e-6,
        1.505_632_735_149_311_6e-7,
    ];
    let z = z - 1.0;
    let mut x = C::new(G[0], 0.0);
    for (i, g) in G.iter().enumerate().skip(1) {
        x += *g / (z + i as f64);
    }
    let t = z + 7.5;
    Some((2.0 * PI).sqrt() * t.powc(z + 0.5) * (-t).exp() * x)
}

/// ζ(s) as a decimal: Borwein's series for Re s ≥ 1/2, the functional equation below it. None at
/// the pole s = 1 and where the series would need too many terms (|Im s| over about 140).
pub fn zeta(s: C) -> Option<C> {
    if (s - 1.0).norm() < 1e-12 {
        return None;
    }
    if s.re < 0.5 {
        // ζ(s) = 2^s π^(s-1) sin(πs/2) Γ(1-s) ζ(1-s).
        let one = C::new(1.0, 0.0);
        return Some(C::new(2.0, 0.0).powc(s) * C::new(PI, 0.0).powc(s - 1.0) * (s * PI / 2.0).sin() * gamma(one - s)? * zeta(one - s)?);
    }
    let n = 40 + (2.2 * s.im.abs()) as usize;
    if n > 350 {
        return None;
    }
    // d_k = n Σ_{i≤k} (n+i-1)! 4^i / ((n-i)! (2i)!), each term from the last.
    let mut d = Vec::with_capacity(n + 1);
    let (mut term, mut sum) = (1.0f64, 0.0f64);
    for i in 0..=n {
        sum += term;
        d.push(sum);
        let (nf, i) = (n as f64, i as f64);
        term *= 4.0 * (nf + i) * (nf - i) / ((2.0 * i + 1.0) * (2.0 * i + 2.0));
    }
    let dn = d[n];
    let mut total = C::new(0.0, 0.0);
    for (k, dk) in d.iter().take(n).enumerate() {
        let sign = if k % 2 == 0 { 1.0 } else { -1.0 };
        total += sign * (dk - dn) / C::new(k as f64 + 1.0, 0.0).powc(s);
    }
    let v = -total / (dn * (C::new(1.0, 0.0) - C::new(2.0, 0.0).powc(C::new(1.0, 0.0) - s)));
    v.is_finite().then_some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: C, b: f64) -> bool {
        (a.re - b).abs() < 1e-12 * b.abs().max(1.0) && a.im.abs() < 1e-12
    }

    #[test]
    fn zeta_has_its_known_values() {
        assert_eq!(simplify::simplify(&zeta_exact(2).unwrap()), simplify::simplify(&mul(vec![frac(1, 6), pow(sym("pi"), n(2))])));
        assert_eq!(simplify::simplify(&zeta_exact(6).unwrap()), simplify::simplify(&mul(vec![frac(1, 945), pow(sym("pi"), n(6))])));
        assert_eq!(zeta_exact(-1), Some(frac(-1, 12)));
        assert_eq!(zeta_exact(-2), Some(n(0)));
        assert_eq!(zeta_exact(0), Some(frac(-1, 2)));
        assert_eq!(zeta_exact(3), None);
        assert!(close(zeta(C::new(3.0, 0.0)).unwrap(), 1.202_056_903_159_594_3));
        assert!(close(zeta(C::new(2.0, 0.0)).unwrap(), PI * PI / 6.0));
        assert!(close(zeta(C::new(0.5, 0.0)).unwrap(), -1.460_354_508_809_586_8));
        assert!(close(zeta(C::new(-1.0, 0.0)).unwrap(), -1.0 / 12.0));
        // The first zero on the critical line.
        assert!(zeta(C::new(0.5, 14.134_725_141_734_693)).unwrap().norm() < 1e-9);
        assert!(close(gamma(C::new(5.0, 0.0)).unwrap(), 24.0));
        assert!(close(gamma(C::new(0.5, 0.0)).unwrap(), PI.sqrt()));
        assert!(zeta(C::new(1.0, 0.0)).is_none());
        assert!((erf(0.5) - 0.520_499_877_813_046_5).abs() < 1e-14);
        assert!((erf(3.5) - 0.999_999_256_901_627_7).abs() < 1e-14);
    }
}
