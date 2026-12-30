//! Infinite products with an exact value: ∏ f(k) for k from a whole number to infinity, where f
//! is a rational function of k whose roots and poles are fractions, times e^(c/k).
//!
//! Written as ∏ (k + aᵢ)^mᵢ · e^(c/k), from k = 1, it converges exactly when the powers cancel
//! (Σ mᵢ = 0), what's left of the leading coefficients is 1, and the 1/k terms cancel
//! (c + Σ mᵢ·aᵢ = 0). Its value then follows from the Weierstrass product of the Gamma function,
//! 1/Γ(1+a) = e^(γa) ∏ (1 + a/k) e^(−a/k):
//!
//! ∏ (k + aᵢ)^mᵢ · e^(c/k) = e^(γc) · ∏ Γ(1 + aᵢ)^(−mᵢ)
//!
//! with γ Euler's constant. Γ of a whole number is a factorial and of a half a multiple of √π;
//! any other stays Γ.

use super::simplify::{s_mul, simplify};
use super::*;
use num_integer::Integer;
use num_traits::{Signed, Zero};

/// ∏ e for k from `lo` to infinity, when it has an exact value: Some(diverges) when it has
/// none, None when this rule doesn't apply.
pub fn infinite(e: &E, k: &str, lo: i64) -> Option<E> {
    if lo < 1 {
        return None;
    }
    // From a later start: counted again from 1, or the product from 1 less its first terms.
    if lo > 1 {
        if let Some(v) = from_one(&e.subst(k, &add(vec![sym(k), n(lo - 1)])), k) {
            return Some(v);
        }
    }
    let full = from_one(e, k)?;
    if lo == 1 || matches!(&full, E::Fun(f, _) if f == "diverges") {
        return Some(full);
    }
    let first = simplify(&s_mul((1..lo).map(|i| simplify(&e.subst(k, &n(i)))).collect()));
    if first.is_zero() || first.has_undef() {
        return None;
    }
    Some(simplify(&div(full, first)))
}

fn diverges() -> E {
    E::Fun("diverges".into(), vec![])
}

fn from_one(e: &E, k: &str) -> Option<E> {
    let e = simplify(e);
    let factors = match &e {
        E::Mul(v) => v.clone(),
        t => vec![t.clone()],
    };
    // e^(c/k)'s c; the rest is a rational function of k.
    let mut c = q(0);
    let mut rest = vec![];
    for f in factors {
        match &f {
            E::Pow(b, x) if b.is_sym("e") && x.has(k) => c += over_k(x, k)?,
            _ => rest.push(f),
        }
    }
    // What's left of the leading coefficients, and each (k + a)^m.
    let (top, bottom) = simplify::num_den(&simplify(&mul(rest)));
    let mut lead = q(1);
    let mut roots: Vec<(Q, i64)> = vec![];
    for (side, sign) in [(top, 1i64), (bottom, -1i64)] {
        let p = poly::to_poly(&side, k)?;
        let (content, fs) = poly::factor(&p);
        lead *= power(&content, sign)?;
        for (lin, mult) in fs {
            // a·k + b = a·(k + b/a)
            let [b, a] = lin.as_slice() else { return None };
            let (a, b) = (Q::from_integer(a.clone()), Q::from_integer(b.clone()));
            let times = sign * mult as i64;
            lead *= power(&a, times)?;
            roots.push((b / a, times));
        }
    }
    // Repeated roots counted together; one that cancels goes.
    let mut merged: Vec<(Q, i64)> = vec![];
    for (a, m) in roots {
        match merged.iter_mut().find(|(b, _)| *b == a) {
            Some(x) => x.1 += m,
            None => merged.push((a, m)),
        }
    }
    merged.retain(|(_, m)| *m != 0);
    // A factor that's 0 or has no value at some k ≥ 1 isn't handled here.
    if merged.iter().any(|(a, _)| a.is_integer() && a <= &q(-1)) {
        return None;
    }
    let powers: i64 = merged.iter().map(|(_, m)| m).sum();
    let tail = merged.iter().fold(c.clone(), |s, (a, m)| s + a * q(*m));
    if powers != 0 || lead != q(1) || !tail.is_zero() {
        return Some(diverges());
    }
    let mut parts = vec![pow(sym("e"), mul(vec![E::Num(c), sym("euler_gamma")]))];
    for (a, m) in merged {
        parts.push(pow(gamma(&(a + q(1)))?, n(-m)));
    }
    Some(simplify(&mul(parts)))
}

/// c when x is c/k.
fn over_k(x: &E, k: &str) -> Option<Q> {
    let r = simplify(&mul(vec![x.clone(), sym(k)]));
    if r.has(k) {
        return None;
    }
    r.num().cloned()
}

/// v^m, for powers small enough to work out.
fn power(v: &Q, m: i64) -> Option<Q> {
    if m.abs() > 64 || (v.is_zero() && m < 0) {
        return None;
    }
    let mut out = q(1);
    for _ in 0..m.abs() {
        out *= v.clone();
    }
    Some(if m < 0 { q(1) / out } else { out })
}

/// Γ(x) for x > 0: (x−1)! for a whole number, a multiple of √π for a half, else Γ(x) itself.
fn gamma(x: &Q) -> Option<E> {
    if !x.is_positive() {
        return None;
    }
    if x.is_integer() {
        let top = x.to_integer().to_i64()?;
        if top > 200 {
            return None;
        }
        let f = (1..top).fold(BigInt::from(1), |a, i| a * BigInt::from(i));
        return Some(E::Num(Q::from_integer(f)));
    }
    if x.denom() == &BigInt::from(2) {
        // Γ(m + ½) = (2m)! / (4^m · m!) · √π
        let m = (x.numer() - BigInt::from(1)).div_floor(&BigInt::from(2)).to_i64()?;
        if m > 100 {
            return None;
        }
        let fact = |t: i64| (1..=t).fold(BigInt::from(1), |a, i| a * BigInt::from(i));
        let coef = Q::new(fact(2 * m), BigInt::from(4).pow(m as u32) * fact(m));
        return Some(mul(vec![E::Num(coef), pow(sym("pi"), frac(1, 2))]));
    }
    Some(E::Fun("gamma".into(), vec![E::Num(x.clone())]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(text: &str) -> E {
        let plain = latex::to_plain(text).unwrap();
        simplify(&parse::parse(&plain).unwrap())
    }

    #[test]
    fn the_weierstrass_product_comes_out_exact() {
        // ∏ e^(4/k)·k/(k+4) = 4·e^(4γ)·Γ(4) = 24·e^(4γ)
        let p = run(r"\prod_{k=1}^{\infty} e^{4/k}\frac{k}{k+4}");
        assert_eq!(p, simplify(&mul(vec![n(24), pow(sym("e"), mul(vec![n(4), sym("euler_gamma")]))])), "{p}");
        // and so the whole of it, with e^(−4γ) and less 2, is exactly 22
        let whole = run(r"\left(\prod_{k=1}^{\infty} e^{4/k}\frac{k}{k+4}\right) \cdot e^{-4 \cdot euler_gamma} - 2");
        assert_eq!(whole, n(22), "{whole}");
    }

    /// The calculate tool, given the owner's formula as LaTeX with γ: exactly 22.
    #[test]
    fn the_tool_reads_gamma_as_eulers_constant() {
        let out = tool::run(&serde_json::json!({ "expression": r"\left(\prod_{k=1}^{\infty} e^{4/k}\frac{k}{k+4}\right) e^{-4\gamma} - 2" })).unwrap();
        assert!(out.contains("Euler's constant") && out.contains("Result: 22"), "{out}");
    }

    /// An equation for an unknown function is solved as one, never as if G(x) were G times x,
    /// and the widget shows it with its answer.
    #[test]
    fn an_equation_for_a_function_is_solved_as_one() {
        let e = r"G(x) = 1 + \int_0^x t \, G(t) \, dt";
        let (out, shown) = tool::run_shown(&serde_json::json!({ "expression": e })).unwrap();
        assert!(out.contains("Result: G(x) = e^(x^2/2)") && out.contains("Checked") && !out.contains("Solutions"), "{out}");
        assert!(shown.as_deref().is_some_and(|s| s.starts_with(e) && s.contains(r"\Rightarrow")), "{shown:?}");
        let out = tool::run(&serde_json::json!({ "expression": r"G(x) = x + \lambda \int_0^1 x t \, G(t) \, dt" })).unwrap();
        assert!(out.contains("Result: G(x) =") && out.contains("lambda") && out.contains("Checked"), "{out}");
        // A product of letters, or a number in brackets, is worked out as before.
        let out = tool::run(&serde_json::json!({ "expression": "2(x) = 4" })).unwrap();
        assert!(out.contains("x = 2"), "{out}");
        let out = tool::run(&serde_json::json!({ "expression": "a(b+1) = a", "variables": ["b"] })).unwrap();
        assert!(!out.contains("unknown function"), "{out}");
    }

    /// Read aloud on request: the formula in words, in Pano's language, and shown.
    #[test]
    fn a_formula_is_read_aloud_when_asked() {
        let (out, shown) = tool::run_shown(&serde_json::json!({ "expression": r"\frac{1}{2}", "action": "read_aloud" })).unwrap();
        assert!(out.starts_with("Read aloud: ") && out.contains("over"), "{out}");
        assert_eq!(shown.as_deref(), Some(r"\frac{1}{2}"));
        // Other actions give results, never the words.
        let out = tool::run(&serde_json::json!({ "expression": r"\frac{1}{2} + \frac{1}{2}" })).unwrap();
        assert!(!out.contains("Read aloud"), "{out}");
    }

    #[test]
    fn eulers_constant_to_many_digits() {
        // γ's first 60 digits, as published (OEIS A001620).
        let d = digits::decimal(&sym("euler_gamma"), 60).unwrap();
        assert!(d.starts_with("0.57721566490153286060651209008240243104215933593992359880576"), "{d}");
    }

    #[test]
    fn wallis_and_friends() {
        // ∏ (1 − 1/(4k²)) from 1 = 2/π (Wallis); (k² − ¼)/k² = (k−½)(k+½)/k²
        let w = run(r"\prod_{k=1}^{\infty} \left(1 - \frac{1}{4k^2}\right)");
        assert_eq!(w, simplify(&div(n(2), sym("pi"))), "{w}");
        // ∏ (1 − 1/k²) from 2 = ½
        assert_eq!(run(r"\prod_{k=2}^{\infty} \left(1 - \frac{1}{k^2}\right)"), frac(1, 2));
        // a product that doesn't settle
        assert_eq!(run(r"\prod_{k=1}^{\infty} \frac{k+1}{k}"), diverges());
    }
}
