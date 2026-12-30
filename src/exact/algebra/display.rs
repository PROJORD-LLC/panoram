//! Expressions written out plainly, the way the parser reads them back: `2*x^2 - 3*x + 1`,
//! `sqrt(2)/2`, `[[1, 2], [3, 4]]`. Sums put the highest powers first.

use super::*;
use num_traits::Signed;
use std::fmt;

impl fmt::Display for E {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&show(self, 0))
    }
}

/// How tightly an expression binds: sums 1, products 2, powers 3, atoms 4.
fn prec(e: &E) -> u8 {
    match e {
        E::Add(_) => 1,
        E::Mul(_) => 2,
        E::Num(v) if v.is_negative() || !v.is_integer() => 2,
        E::Pow(..) => 3,
        _ => 4,
    }
}

fn wrap(e: &E, min: u8) -> String {
    let s = show(e, min);
    if prec(e) < min || (matches!(e, E::Mul(_)) && s.starts_with('-') && min > 2) {
        format!("({s})")
    } else {
        s
    }
}

/// Degree used to order a sum's terms: the total power of its variables.
pub(super) fn degree(e: &E) -> f64 {
    match e {
        E::Num(_) => -1.0,
        // An imaginary part goes after the real part: 5 + 5*i.
        E::Sym(s) if s == "i" => -2.0,
        E::Sym(s) if CONSTANTS.contains(&s.as_str()) => -0.5,
        E::Sym(_) => 1.0,
        E::Pow(b, x) => degree(b).max(0.0) * x.value().map(|v| v.re).unwrap_or(1.0),
        E::Mul(v) => {
            let pos: f64 = v.iter().map(|t| degree(t).max(0.0)).sum();
            if pos > 0.0 {
                pos
            } else {
                v.iter().map(degree).fold(f64::INFINITY, f64::min).max(-2.0)
            }
        }
        _ => 0.5,
    }
}

fn show(e: &E, _min: u8) -> String {
    match e {
        E::Num(v) => {
            if v.is_integer() {
                v.numer().to_string()
            } else {
                format!("{}/{}", v.numer(), v.denom())
            }
        }
        E::Sym(s) => s.clone(),
        E::Undef => "undefined".into(),
        E::Add(v) => {
            let mut terms: Vec<&E> = v.iter().collect();
            // Highest power first; at the same power, added terms before subtracted ones.
            let negative = |t: &E| show(t, 1).starts_with('-');
            terms.sort_by(|a, b| degree(b).partial_cmp(&degree(a)).unwrap_or(std::cmp::Ordering::Equal).then(negative(a).cmp(&negative(b))));
            let mut out = String::new();
            for (i, t) in terms.iter().enumerate() {
                let s = show(t, 1);
                if i == 0 {
                    out.push_str(&s);
                } else if let Some(rest) = s.strip_prefix('-') {
                    out.push_str(" - ");
                    out.push_str(rest);
                } else {
                    out.push_str(" + ");
                    out.push_str(&s);
                }
            }
            out
        }
        E::Mul(v) => show_mul(v),
        E::Pow(b, x) => {
            if let Some(k) = x.num() {
                if k.is_negative() {
                    let flipped = if k == &-Q::from_integer(1.into()) { (**b).clone() } else { pow((**b).clone(), E::Num(-k.clone())) };
                    return format!("1/{}", wrap(&flipped, 3));
                }
                if *k == Q::new(1.into(), 2.into()) {
                    return format!("sqrt({})", show(b, 0));
                }
            }
            let base = if matches!(**b, E::Num(ref v) if v.is_negative() || !v.is_integer()) || prec(b) < 4 { format!("({})", show(b, 0)) } else { show(b, 0) };
            let exp = if prec(x) < 4 || matches!(**x, E::Num(ref v) if v.is_negative()) { format!("({})", show(x, 0)) } else { show(x, 0) };
            format!("{base}^{exp}")
        }
        E::Fun(name, _) if name == "approx" => super::digits::decimal(e, 15).unwrap_or_else(|| "approx".into()),
        E::Fun(name, a) if name == "set" => format!("{{{}}}", a.iter().map(|x| show(x, 0)).collect::<Vec<_>>().join(", ")),
        E::Fun(name, a) => format!("{name}({})", a.iter().map(|x| show(x, 0)).collect::<Vec<_>>().join(", ")),
        E::Mat(rows) => format!("[{}]", rows.iter().map(|r| format!("[{}]", r.iter().map(|x| show(x, 0)).collect::<Vec<_>>().join(", "))).collect::<Vec<_>>().join(", ")),
    }
}

fn show_mul(v: &[E]) -> String {
    let mut coef = q(1);
    let mut top: Vec<E> = vec![];
    let mut bottom: Vec<E> = vec![];
    for f in v {
        match f {
            E::Num(c) => coef *= c,
            E::Pow(b, x) if x.num().is_some_and(Signed::is_negative) => {
                let k = -x.num().cloned().unwrap_or_else(|| q(1));
                bottom.push(if k.is_one() { (**b).clone() } else { pow((**b).clone(), E::Num(k)) });
            }
            f => top.push(f.clone()),
        }
    }
    let neg = coef.is_negative();
    let coef = coef.abs();
    let (cn, cd) = (coef.numer().clone(), coef.denom().clone());
    let mut tops: Vec<String> = vec![];
    if cn != 1.into() || top.is_empty() {
        tops.push(cn.to_string());
    }
    tops.extend(top.iter().map(|t| wrap(t, 3)));
    let mut bots: Vec<String> = vec![];
    if cd != 1.into() {
        bots.push(cd.to_string());
    }
    bots.extend(bottom.iter().map(|t| wrap(t, 3)));
    let mut s = tops.join("*");
    if !bots.is_empty() {
        let b = bots.join("*");
        s = if bots.len() > 1 { format!("{s}/({b})") } else { format!("{s}/{b}") };
    }
    if neg {
        format!("-{s}")
    } else {
        s
    }
}
