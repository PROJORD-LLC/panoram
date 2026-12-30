//! Exact maths on the computer, with no model: the main model's `calculate` tool and the spoken
//! sums of [`super::math`] share it, so there's one maths core. Numbers are exact fractions of
//! any size (`num-rational`), roots and pi stay symbols until a decimal is asked for, and the
//! expression tree carries algebra (simplify, expand, factor, solve), calculus (derivatives,
//! integrals, limits, sums), matrices, complex numbers and units.
//!
//! What it can't do exactly it says: an integral with no closed form found is worked out as a
//! decimal and marked as one, and so is a limit or a root found by searching.

pub mod calculus;
pub mod digits;
pub mod display;
pub mod functional;
pub mod latex;
pub mod matrix;
pub mod parse;
pub mod poly;
pub mod products;
pub mod simplify;
pub mod solve;
pub mod special;
pub mod tex;
pub mod tool;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod textbook;

use num_bigint::BigInt;
use num_complex::Complex64;
use num_rational::BigRational;
use num_traits::{One, ToPrimitive, Zero};
use std::collections::BTreeSet;

pub type Q = BigRational;
pub type C = Complex64;

/// An expression. Kept in a canonical order by [`simplify`], so equal things compare equal.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum E {
    Num(Q),
    /// A variable, or one of the constants pi, e, i and oo (infinity).
    Sym(String),
    Add(Vec<E>),
    Mul(Vec<E>),
    Pow(Box<E>, Box<E>),
    Fun(String, Vec<E>),
    /// Rows of a matrix.
    Mat(Vec<Vec<E>>),
    /// A value that isn't defined, such as 1/0.
    Undef,
}

/// The constants: pi, e, i, infinity and Euler's constant γ (euler_gamma).
pub const CONSTANTS: [&str; 5] = ["pi", "e", "i", "oo", "euler_gamma"];

pub fn q(n: i64) -> Q {
    Q::from_integer(BigInt::from(n))
}

pub fn n(v: i64) -> E {
    E::Num(q(v))
}

pub fn frac(a: i64, b: i64) -> E {
    E::Num(Q::new(BigInt::from(a), BigInt::from(b)))
}

pub fn sym(s: &str) -> E {
    E::Sym(s.to_string())
}

pub fn add(v: Vec<E>) -> E {
    E::Add(v)
}

pub fn mul(v: Vec<E>) -> E {
    E::Mul(v)
}

pub fn pow(b: E, x: E) -> E {
    E::Pow(Box::new(b), Box::new(x))
}

pub fn fun(f: &str, a: Vec<E>) -> E {
    E::Fun(f.to_string(), a)
}

pub fn neg(x: E) -> E {
    mul(vec![n(-1), x])
}

pub fn sub(a: E, b: E) -> E {
    add(vec![a, neg(b)])
}

pub fn div(a: E, b: E) -> E {
    mul(vec![a, pow(b, n(-1))])
}

impl E {
    pub fn num(&self) -> Option<&Q> {
        match self {
            E::Num(v) => Some(v),
            _ => None,
        }
    }

    pub fn is_zero(&self) -> bool {
        self.num().is_some_and(Zero::is_zero)
    }

    pub fn is_one(&self) -> bool {
        self.num().is_some_and(One::is_one)
    }

    /// An integer that fits in an i64.
    pub fn int(&self) -> Option<i64> {
        self.num().filter(|v| v.is_integer()).and_then(|v| v.to_integer().to_i64())
    }

    pub fn is_sym(&self, s: &str) -> bool {
        matches!(self, E::Sym(x) if x == s)
    }

    /// Whether the symbol `x` appears in it.
    pub fn has(&self, x: &str) -> bool {
        match self {
            E::Sym(s) => s == x,
            E::Num(_) | E::Undef => false,
            E::Add(v) | E::Mul(v) | E::Fun(_, v) => v.iter().any(|e| e.has(x)),
            E::Pow(b, e) => b.has(x) || e.has(x),
            E::Mat(r) => r.iter().flatten().any(|e| e.has(x)),
        }
    }

    pub fn has_undef(&self) -> bool {
        match self {
            E::Undef => true,
            E::Num(_) | E::Sym(_) => false,
            E::Add(v) | E::Mul(v) | E::Fun(_, v) => v.iter().any(E::has_undef),
            E::Pow(b, e) => b.has_undef() || e.has_undef(),
            E::Mat(r) => r.iter().flatten().any(E::has_undef),
        }
    }

    /// `x` replaced by `v` everywhere (not simplified).
    pub fn subst(&self, x: &str, v: &E) -> E {
        match self {
            E::Sym(s) if s == x => v.clone(),
            E::Num(_) | E::Sym(_) | E::Undef => self.clone(),
            E::Add(a) => E::Add(a.iter().map(|e| e.subst(x, v)).collect()),
            E::Mul(a) => E::Mul(a.iter().map(|e| e.subst(x, v)).collect()),
            E::Fun(f, a) => E::Fun(f.clone(), a.iter().map(|e| e.subst(x, v)).collect()),
            E::Pow(b, e) => pow(b.subst(x, v), e.subst(x, v)),
            E::Mat(r) => E::Mat(r.iter().map(|row| row.iter().map(|e| e.subst(x, v)).collect()).collect()),
        }
    }

    /// The variables in it, constants left out. Bound variables of sums, integrals and limits
    /// are left out too.
    pub fn symbols(&self, out: &mut BTreeSet<String>) {
        match self {
            E::Sym(s) if !CONSTANTS.contains(&s.as_str()) => {
                out.insert(s.clone());
            }
            E::Num(_) | E::Sym(_) | E::Undef => {}
            E::Fun(f, a) if calculus::BINDS.contains(&f.as_str()) && a.len() >= 2 => {
                let mut inner = BTreeSet::new();
                a[0].symbols(&mut inner);
                if let E::Sym(b) = &a[1] {
                    inner.remove(b);
                }
                out.extend(inner);
                for e in &a[2..] {
                    e.symbols(out);
                }
            }
            E::Add(v) | E::Mul(v) | E::Fun(_, v) => v.iter().for_each(|e| e.symbols(out)),
            E::Pow(b, e) => {
                b.symbols(out);
                e.symbols(out);
            }
            E::Mat(r) => r.iter().flatten().for_each(|e| e.symbols(out)),
        }
    }

    pub fn vars(&self) -> BTreeSet<String> {
        let mut s = BTreeSet::new();
        self.symbols(&mut s);
        s
    }

    /// Its value as a complex number, with `env` giving each variable's; None when a variable
    /// has none or it isn't a number.
    pub fn eval(&self, env: &dyn Fn(&str) -> Option<C>) -> Option<C> {
        numeric(self, env)
    }

    /// Its value with no variables.
    pub fn value(&self) -> Option<C> {
        numeric(self, &|_| None)
    }
}

pub fn to_f64(v: &Q) -> f64 {
    v.to_f64().unwrap_or_else(|| {
        // Very large numerator and denominator: scale both down by the same power of two.
        let (a, b) = (v.numer().bits() as i64, v.denom().bits() as i64);
        let shift = (a.min(b) - 60).max(0) as usize;
        let (na, nb) = (v.numer() >> shift, v.denom() >> shift);
        na.to_f64().unwrap_or(f64::NAN) / nb.to_f64().unwrap_or(f64::NAN)
    })
}

fn numeric(e: &E, env: &dyn Fn(&str) -> Option<C>) -> Option<C> {
    let c = |re: f64| Some(C::new(re, 0.0));
    let r = match e {
        E::Num(v) => c(to_f64(v)),
        E::Sym(s) => match s.as_str() {
            "pi" => c(std::f64::consts::PI),
            "e" => c(std::f64::consts::E),
            "euler_gamma" => c(0.577_215_664_901_532_9),
            "i" => Some(C::new(0.0, 1.0)),
            "oo" => c(f64::INFINITY),
            _ => env(s),
        },
        E::Undef | E::Mat(_) => None,
        E::Add(v) => v.iter().try_fold(C::new(0.0, 0.0), |a, x| Some(a + numeric(x, env)?)),
        E::Mul(v) => v.iter().try_fold(C::new(1.0, 0.0), |a, x| Some(a * numeric(x, env)?)),
        E::Pow(b, x) => {
            let (bv, xv) = (numeric(b, env)?, numeric(x, env)?);
            if bv.im == 0.0 && xv.im == 0.0 && (bv.re >= 0.0 || xv.re.fract() == 0.0) {
                c(bv.re.powf(xv.re))
            } else if bv.im == 0.0 && bv.re < 0.0 && xv.im == 0.0 && x.num().is_some_and(|q| q.denom() % 2u32 == BigInt::from(1)) {
                // An odd root of a negative number is real (the cube root of -8 is -2).
                c(-(-bv.re).powf(xv.re))
            } else if bv == C::new(0.0, 0.0) {
                c(if xv.re > 0.0 { 0.0 } else { f64::NAN })
            } else {
                Some(bv.powc(xv))
            }
        }
        E::Fun(f, a) => calculus::numeric_fun(f, a, env)?,
    };
    r.filter(|v| !v.re.is_nan() && !v.im.is_nan())
}

/// The variable an operation is about: the one named, else x, else the only one, else the
/// first.
pub fn main_var(e: &E, named: Option<&str>) -> Option<String> {
    if let Some(v) = named.filter(|v| !v.trim().is_empty()) {
        return Some(v.trim().to_string());
    }
    let vars = e.vars();
    if vars.contains("x") {
        return Some("x".into());
    }
    vars.into_iter().next()
}
