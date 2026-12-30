//! Expressions written as LaTeX, for the maths widget to draw: fractions stacked, roots under a
//! radical, constants as maths writes them (π, γ, ∞). Terms go in the order the plain form
//! writes them (display.rs).

use super::display::degree;
use super::*;
use num_traits::Signed;

const GREEK: &[&str] = &["alpha", "beta", "gamma", "delta", "epsilon", "zeta", "eta", "theta", "iota", "kappa", "lambda", "mu", "nu", "xi", "rho", "sigma", "tau", "upsilon", "phi", "chi", "psi", "omega"];
const NAMED: &[&str] = &["sin", "cos", "tan", "sec", "csc", "cot", "arcsin", "arccos", "arctan", "sinh", "cosh", "tanh", "exp", "ln", "log", "det", "gcd"];

pub fn tex(e: &E) -> String {
    match e {
        E::Num(v) => number(v),
        E::Sym(s) => match s.as_str() {
            "pi" => r"\pi".into(),
            "oo" => r"\infty".into(),
            "euler_gamma" => r"\gamma".into(),
            g if GREEK.contains(&g) => format!(r"\{g}"),
            other => other.into(),
        },
        E::Undef => r"\text{undefined}".into(),
        E::Add(v) => {
            let mut terms: Vec<&E> = v.iter().collect();
            terms.sort_by(|a, b| degree(b).partial_cmp(&degree(a)).unwrap_or(std::cmp::Ordering::Equal));
            let mut out = String::new();
            for (i, t) in terms.iter().enumerate() {
                let s = tex(t);
                match (i, s.strip_prefix('-')) {
                    (0, _) => out.push_str(&s),
                    (_, Some(rest)) => out.push_str(&format!(" - {rest}")),
                    _ => out.push_str(&format!(" + {s}")),
                }
            }
            out
        }
        E::Mul(v) => product(v),
        E::Pow(b, x) => {
            if let Some(k) = x.num() {
                if k.is_negative() {
                    return format!(r"\frac{{1}}{{{}}}", tex(&pow((**b).clone(), E::Num(-k.clone()))));
                }
                if k.numer() == &BigInt::from(1) && k.denom() > &BigInt::from(1) {
                    return if k.denom() == &BigInt::from(2) { format!(r"\sqrt{{{}}}", tex(b)) } else { format!(r"\sqrt[{}]{{{}}}", k.denom(), tex(b)) };
                }
            }
            format!("{}^{{{}}}", atom(b), tex(x))
        }
        E::Fun(name, a) => function(e, name, a),
        E::Mat(rows) => format!(r"\begin{{pmatrix}} {} \end{{pmatrix}}", rows.iter().map(|r| r.iter().map(tex).collect::<Vec<_>>().join(" & ")).collect::<Vec<_>>().join(r" \\ ")),
    }
}

fn number(v: &Q) -> String {
    if v.is_integer() {
        return v.numer().to_string();
    }
    let sign = if v.is_negative() { "-" } else { "" };
    format!(r"{sign}\frac{{{}}}{{{}}}", v.numer().abs(), v.denom())
}

/// A base or factor, in brackets unless it's one piece.
fn atom(e: &E) -> String {
    match e {
        E::Num(v) if v.is_integer() && !v.is_negative() => tex(e),
        E::Sym(_) | E::Fun(..) => tex(e),
        _ => format!(r"\left({}\right)", tex(e)),
    }
}

fn product(v: &[E]) -> String {
    let mut coef = q(1);
    let (mut top, mut bottom): (Vec<E>, Vec<E>) = (vec![], vec![]);
    for f in v {
        match f {
            E::Num(c) => coef *= c,
            E::Pow(b, x) if x.num().is_some_and(Signed::is_negative) => {
                let k = -x.num().cloned().unwrap_or_else(|| q(1));
                bottom.push(if k == q(1) { (**b).clone() } else { pow((**b).clone(), E::Num(k)) });
            }
            f => top.push(f.clone()),
        }
    }
    let sign = if coef.is_negative() { "-" } else { "" };
    let coef = coef.abs();
    let factor = |f: &E| if matches!(f, E::Add(_)) { format!(r"\left({}\right)", tex(f)) } else { tex(f) };
    let mut tops: Vec<String> = vec![];
    if coef.numer() != &BigInt::from(1) || top.is_empty() {
        tops.push(coef.numer().to_string());
    }
    tops.extend(top.iter().map(factor));
    let mut bots: Vec<String> = vec![];
    if coef.denom() != &BigInt::from(1) {
        bots.push(coef.denom().to_string());
    }
    bots.extend(bottom.iter().map(factor));
    // Numbers side by side get a dot between them: 2 \cdot 3^{x}.
    let join = |parts: &[String]| {
        let mut out = String::new();
        for (i, p) in parts.iter().enumerate() {
            if i > 0 {
                let digit_next = p.starts_with(|c: char| c.is_ascii_digit());
                out.push_str(if digit_next { r" \cdot " } else { " " });
            }
            out.push_str(p);
        }
        out
    };
    if bots.is_empty() {
        format!("{sign}{}", join(&tops))
    } else {
        format!(r"{sign}\frac{{{}}}{{{}}}", join(&tops), join(&bots))
    }
}

fn function(e: &E, name: &str, a: &[E]) -> String {
    let args = || a.iter().map(tex).collect::<Vec<_>>().join(", ");
    match (name, a) {
        ("sqrt", [x]) => format!(r"\sqrt{{{}}}", tex(x)),
        ("abs", [x]) => format!(r"\left|{}\right|", tex(x)),
        ("recognised", [x]) => tex(x),
        ("set", items) => format!(r"\left\{{{}\right\}}", items.iter().map(tex).collect::<Vec<_>>().join(", ")),
        ("union", [a, b]) => format!(r"{} \cup {}", tex(a), tex(b)),
        ("intersection", [a, b]) => format!(r"{} \cap {}", tex(a), tex(b)),
        ("difference", [a, b]) => format!(r"{} \setminus {}", tex(a), tex(b)),
        ("totient", [x]) => format!(r"\varphi\left({}\right)", tex(x)),
        ("divisor_sigma", [x]) => format!(r"\sigma\left({}\right)", tex(x)),
        ("gradient", [x]) => format!(r"\nabla {}", atom(x)),
        ("divergence", [x]) => format!(r"\nabla \cdot {}", atom(x)),
        ("curl", [x]) => format!(r"\nabla \times {}", atom(x)),
        ("laplacian", [x]) => format!(r"\nabla^2 {}", atom(x)),
        ("zeta", [x]) => format!(r"\zeta\left({}\right)", tex(x)),
        ("gamma", [x]) => format!(r"\Gamma\left({}\right)", tex(x)),
        ("factorial", [x]) => format!("{}!", atom(x)),
        ("diverges", []) => r"\text{diverges}".into(),
        ("approx", _) => format!(r"\approx {}", digits::decimal(e, 15).unwrap_or_default().trim_start_matches("≈ ")),
        ("sum" | "product", [body, k, lo, hi]) => {
            let op = if name == "sum" { r"\sum" } else { r"\prod" };
            format!(r"{op}_{{{}={}}}^{{{}}} {}", tex(k), tex(lo), tex(hi), atom(body))
        }
        ("integrate", [body, x, lo, hi]) => format!(r"\int_{{{}}}^{{{}}} {} \, d{}", tex(lo), tex(hi), atom(body), tex(x)),
        ("integrate", [body, x]) => format!(r"\int {} \, d{}", atom(body), tex(x)),
        (n, [x]) if NAMED.contains(&n) => format!(r"\{n}\left({}\right)", tex(x)),
        _ => format!(r"\operatorname{{{name}}}\left({}\right)", args()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(plain: &str) -> String {
        tex(&simplify::simplify(&parse::parse(plain).unwrap()))
    }

    #[test]
    fn writes_maths_as_latex() {
        assert_eq!(t("1/2"), r"\frac{1}{2}");
        assert_eq!(t("sqrt(2)/2"), r"\frac{\sqrt{2}}{2}");
        assert_eq!(t("x^2 - 3*x + 1"), "x^{2} - 3 x + 1");
        assert_eq!(t("24*e^(4*euler_gamma)"), r"24 e^{4 \gamma}");
        assert_eq!(t("2*pi"), r"2 \pi");
    }
}
