//! LaTeX read into the shape it's drawn in: rows of characters and signs, fractions, scripts,
//! roots, big operators, brackets that grow, matrices. Anything it doesn't know is shown as its
//! name, so a formula is never dropped.

use crate::exact::algebra::latex::{tokens, T};

#[derive(Clone, Debug, PartialEq)]
pub enum N {
    Row(Vec<N>),
    /// Characters set as they are: digits, letters, names such as sin.
    Text(String),
    /// A sign with room around it: + − = ≤ → ×. One at the start of a row, or after another
    /// sign or an opening bracket, is set close (−x).
    Sign(char),
    Frac(Box<N>, Box<N>),
    /// A base with what's under it (subscript) and over it (superscript).
    Scripts(Box<N>, Option<Box<N>>, Option<Box<N>>),
    /// A root, with its index when it's not a square root.
    Root(Option<Box<N>>, Box<N>),
    /// ∑ ∏ ∫ ∮ ⋃, or a named limit (lim, max): its scripts go under and over it (beside an
    /// integral).
    Big(String),
    /// Brackets grown to what's inside; ' ' for none.
    Fence(char, Box<N>, char),
    /// Rows of cells, in brackets (' ' for none).
    Matrix(Vec<Vec<N>>, char, char),
    /// Room, in ems.
    Space(f32),
    /// A line over it.
    Over(Box<N>),
}

/// The formula in `latex`.
pub fn read(latex: &str) -> N {
    let items = tokens(latex);
    let mut i = 0;
    N::Row(row(&items, &mut i, None))
}

const GREEK: &[(&str, char)] = &[
    ("alpha", 'α'), ("beta", 'β'), ("gamma", 'γ'), ("delta", 'δ'), ("epsilon", 'ε'), ("varepsilon", 'ε'), ("zeta", 'ζ'), ("eta", 'η'),
    ("theta", 'θ'), ("vartheta", 'ϑ'), ("iota", 'ι'), ("kappa", 'κ'), ("lambda", 'λ'), ("mu", 'μ'), ("nu", 'ν'), ("xi", 'ξ'), ("pi", 'π'),
    ("varpi", 'ϖ'), ("rho", 'ρ'), ("sigma", 'σ'), ("tau", 'τ'), ("upsilon", 'υ'), ("phi", 'φ'), ("varphi", 'φ'), ("chi", 'χ'), ("psi", 'ψ'),
    ("omega", 'ω'), ("Gamma", 'Γ'), ("Delta", 'Δ'), ("Theta", 'Θ'), ("Lambda", 'Λ'), ("Xi", 'Ξ'), ("Pi", 'Π'), ("Sigma", 'Σ'), ("Upsilon", 'Υ'),
    ("Phi", 'Φ'), ("Psi", 'Ψ'), ("Omega", 'Ω'),
];

/// Signs set with room around them.
const SIGNS: &[(&str, char)] = &[
    ("cdot", '·'), ("times", '×'), ("div", '÷'), ("pm", '±'), ("mp", '∓'), ("le", '≤'), ("leq", '≤'), ("ge", '≥'), ("geq", '≥'),
    ("ne", '≠'), ("neq", '≠'), ("approx", '≈'), ("equiv", '≡'), ("sim", '∼'), ("to", '→'), ("rightarrow", '→'), ("leftarrow", '←'),
    ("mapsto", '↦'), ("Rightarrow", '⇒'), ("implies", '⇒'), ("Leftarrow", '⇐'), ("iff", '⇔'), ("Leftrightarrow", '⇔'), ("in", '∈'),
    ("notin", '∉'), ("subset", '⊂'), ("subseteq", '⊆'), ("supset", '⊃'), ("cup", '∪'), ("cap", '∩'), ("land", '∧'), ("wedge", '∧'),
    ("lor", '∨'), ("vee", '∨'), ("circ", '∘'), ("setminus", '∖'), ("mid", '|'), ("propto", '∝'), ("ll", '≪'), ("gg", '≫'),
];

/// Characters set as they are.
const SYMBOLS: &[(&str, &str)] = &[
    ("infty", "∞"), ("partial", "∂"), ("nabla", "∇"), ("forall", "∀"), ("exists", "∃"), ("neg", "¬"), ("lnot", "¬"), ("emptyset", "∅"),
    ("varnothing", "∅"), ("ldots", "…"), ("dots", "…"), ("cdots", "⋯"), ("prime", "′"), ("langle", "⟨"), ("rangle", "⟩"), ("lfloor", "⌊"),
    ("rfloor", "⌋"), ("lceil", "⌈"), ("rceil", "⌉"), ("{", "{"), ("}", "}"), ("|", "‖"), ("%", "%"), ("$", "$"), ("#", "#"), ("&", "&"),
    ("_", "_"), ("hbar", "ħ"), ("ell", "ℓ"), ("aleph", "ℵ"), ("angle", "∠"), ("degree", "°"), ("triangle", "△"), ("perp", "⊥"),
];

const BIG: &[(&str, &str)] = &[
    ("sum", "∑"), ("prod", "∏"), ("coprod", "∐"), ("int", "∫"), ("iint", "∬"), ("iiint", "∭"), ("oint", "∮"), ("bigcup", "⋃"),
    ("bigcap", "⋂"), ("lim", "lim"), ("limsup", "lim sup"), ("liminf", "lim inf"), ("max", "max"), ("min", "min"), ("sup", "sup"),
    ("inf", "inf"), ("argmax", "arg max"), ("argmin", "arg min"),
];

const NAMED: &[&str] = &[
    "sin", "cos", "tan", "sec", "csc", "cot", "arcsin", "arccos", "arctan", "sinh", "cosh", "tanh", "exp", "ln", "log", "lg", "det", "gcd",
    "deg", "dim", "ker", "arg", "Pr", "hom",
];

const SPACES: &[(&str, f32)] = &[(",", 0.17), (":", 0.22), (">", 0.22), (";", 0.28), (" ", 0.25), ("quad", 1.0), ("qquad", 2.0), ("!", -0.17), ("thinspace", 0.17), ("enspace", 0.5)];

/// Commands that change only size or style here: skipped.
const SKIPPED: &[&str] = &[
    "displaystyle", "textstyle", "scriptstyle", "limits", "nolimits", "big", "Big", "bigg", "Bigg", "bigl", "bigr", "Bigl", "Bigr", "biggl",
    "biggr", "Biggl", "Biggr", "middle", "mathit", "mathbf", "boldsymbol", "mathsf", "mathtt", "mathcal", "mathscr", "mathfrak", "bm",
];

/// Blackboard letters: ℝ ℕ ℤ ℚ ℂ.
fn blackboard(t: &str) -> String {
    t.chars()
        .map(|c| match c {
            'R' => 'ℝ',
            'N' => 'ℕ',
            'Z' => 'ℤ',
            'Q' => 'ℚ',
            'C' => 'ℂ',
            'P' => 'ℙ',
            c => c,
        })
        .collect()
}

/// A group's or token's plain text: `{x y}` is "xy".
fn text_of(t: &T) -> String {
    match t {
        T::Group(v) => v.iter().map(text_of).collect(),
        T::Ch(c) => c.to_string(),
        T::Cmd(n) if n == " " => " ".into(),
        T::Cmd(n) => n.clone(),
    }
}

fn skip_space(items: &[T], i: &mut usize) {
    while matches!(items.get(*i), Some(T::Ch(c)) if c.is_whitespace()) {
        *i += 1;
    }
}

/// The next argument: a group's row, or one piece.
fn arg(items: &[T], i: &mut usize) -> N {
    skip_space(items, i);
    let Some(t) = items.get(*i) else { return N::Row(vec![]) };
    *i += 1;
    match t {
        T::Group(v) => {
            let mut j = 0;
            N::Row(row(v, &mut j, None))
        }
        other => {
            let one = [other.clone()];
            let mut j = 0;
            N::Row(row(&one, &mut j, None))
        }
    }
}

/// A delimiter after \left or \right: a character or a command naming one.
fn delimiter(items: &[T], i: &mut usize) -> char {
    skip_space(items, i);
    let d = match items.get(*i) {
        Some(T::Ch('.')) => ' ',
        Some(T::Ch(c)) => *c,
        Some(T::Cmd(n)) => match n.as_str() {
            "{" | "lbrace" => '{',
            "}" | "rbrace" => '}',
            "langle" => '⟨',
            "rangle" => '⟩',
            "lfloor" => '⌊',
            "rfloor" => '⌋',
            "lceil" => '⌈',
            "rceil" => '⌉',
            "|" | "Vert" | "lVert" | "rVert" => '‖',
            "vert" | "lvert" | "rvert" => '|',
            _ => ' ',
        },
        _ => ' ',
    };
    *i += 1;
    d
}

/// Reads pieces until the end, or until `stop` (a \right or \end) is next.
fn row(items: &[T], i: &mut usize, stop: Option<&str>) -> Vec<N> {
    let mut out: Vec<N> = vec![];
    while *i < items.len() {
        if let (Some(s), T::Cmd(n)) = (stop, &items[*i]) {
            if n == s {
                break;
            }
        }
        let t = items[*i].clone();
        *i += 1;
        match t {
            T::Ch(c) if c.is_whitespace() => {}
            T::Ch(c) if c.is_ascii_digit() || c == '.' => {
                // A number in one piece: 3.14
                let mut s = c.to_string();
                while let Some(T::Ch(d)) = items.get(*i) {
                    if d.is_ascii_digit() || (*d == '.' && items.get(*i + 1).is_some_and(|n| matches!(n, T::Ch(x) if x.is_ascii_digit()))) {
                        s.push(*d);
                        *i += 1;
                    } else {
                        break;
                    }
                }
                out.push(N::Text(s));
            }
            T::Ch('^') | T::Ch('_') => {
                let script = arg(items, i);
                let base = out.pop().unwrap_or(N::Text(String::new()));
                let up = matches!(t, T::Ch('^'));
                out.push(match base {
                    N::Scripts(b, sub, sup) if (up && sup.is_none()) || (!up && sub.is_none()) => {
                        if up {
                            N::Scripts(b, sub, Some(Box::new(script)))
                        } else {
                            N::Scripts(b, Some(Box::new(script)), sup)
                        }
                    }
                    b if up => N::Scripts(Box::new(b), None, Some(Box::new(script))),
                    b => N::Scripts(Box::new(b), Some(Box::new(script)), None),
                });
            }
            T::Ch('\'') => out.push(N::Text("′".into())),
            T::Ch('-') => out.push(N::Sign('−')),
            T::Ch(c @ ('+' | '=' | '<' | '>' | '*' | ':')) => out.push(N::Sign(if c == '*' { '·' } else { c })),
            T::Ch(',') => {
                out.push(N::Text(",".into()));
                out.push(N::Space(0.17));
            }
            T::Ch(c) => out.push(N::Text(c.to_string())),
            T::Group(v) => {
                let mut j = 0;
                out.push(N::Row(row(&v, &mut j, None)));
            }
            T::Cmd(name) => command(&name, items, i, &mut out),
        }
    }
    out
}

fn command(name: &str, items: &[T], i: &mut usize, out: &mut Vec<N>) {
    let name = name.trim_end_matches('*');
    if let Some((_, c)) = GREEK.iter().find(|(n, _)| *n == name) {
        return out.push(N::Text(c.to_string()));
    }
    if let Some((_, c)) = SIGNS.iter().find(|(n, _)| *n == name) {
        return out.push(N::Sign(*c));
    }
    if let Some((_, s)) = SYMBOLS.iter().find(|(n, _)| *n == name) {
        return out.push(N::Text(s.to_string()));
    }
    if let Some((_, s)) = BIG.iter().find(|(n, _)| *n == name) {
        return out.push(N::Big(s.to_string()));
    }
    if let Some((_, em)) = SPACES.iter().find(|(n, _)| *n == name) {
        return out.push(N::Space(*em));
    }
    if NAMED.contains(&name) {
        out.push(N::Text(name.to_string()));
        return out.push(N::Space(0.17));
    }
    if SKIPPED.contains(&name) {
        return;
    }
    match name {
        "frac" | "dfrac" | "tfrac" | "cfrac" => {
            let top = arg(items, i);
            let bottom = arg(items, i);
            out.push(N::Frac(Box::new(top), Box::new(bottom)));
        }
        "binom" | "dbinom" | "tbinom" | "choose" => {
            let top = arg(items, i);
            let bottom = arg(items, i);
            out.push(N::Matrix(vec![vec![top], vec![bottom]], '(', ')'));
        }
        "sqrt" => {
            skip_space(items, i);
            let index = if matches!(items.get(*i), Some(T::Ch('['))) {
                *i += 1;
                let start = *i;
                while *i < items.len() && !matches!(items[*i], T::Ch(']')) {
                    *i += 1;
                }
                let mut j = 0;
                let inner = items[start..*i].to_vec();
                *i += 1;
                Some(Box::new(N::Row(row(&inner, &mut j, None))))
            } else {
                None
            };
            let body = arg(items, i);
            out.push(N::Root(index, Box::new(body)));
        }
        "left" => {
            let open = delimiter(items, i);
            let inner = row(items, i, Some("right"));
            *i += 1;
            let close = delimiter(items, i);
            out.push(N::Fence(open, Box::new(N::Row(inner)), close));
        }
        "right" => {
            delimiter(items, i);
        }
        "overline" | "bar" | "widebar" | "hat" | "widehat" | "vec" | "tilde" | "widetilde" | "dot" | "ddot" => {
            let body = arg(items, i);
            out.push(N::Over(Box::new(body)));
        }
        "mathbb" => {
            let t = text_of(&items.get(*i).cloned().unwrap_or(T::Group(vec![])));
            *i += 1;
            out.push(N::Text(blackboard(&t)));
        }
        // x ≡ 2 (mod 3) and 10 mod 3.
        "pmod" => {
            skip_space(items, i);
            let t = items.get(*i).map(text_of).unwrap_or_default();
            *i += 1;
            out.push(N::Text(format!(" (mod {t})")));
        }
        "bmod" | "mod" => out.push(N::Text(" mod ".into())),
        "text" | "textrm" | "mathrm" | "operatorname" | "mbox" | "textbf" | "textit" => {
            skip_space(items, i);
            let t = items.get(*i).map(text_of).unwrap_or_default();
            *i += 1;
            out.push(N::Text(t));
        }
        "begin" => {
            skip_space(items, i);
            let env = items.get(*i).map(text_of).unwrap_or_default();
            *i += 1;
            let mut cells: Vec<Vec<N>> = vec![vec![]];
            let mut cell: Vec<T> = vec![];
            let mut depth = 0;
            while *i < items.len() {
                let t = items[*i].clone();
                *i += 1;
                match &t {
                    T::Cmd(n) if n == "begin" => depth += 1,
                    T::Cmd(n) if n == "end" && depth == 0 => {
                        *i += 1;
                        break;
                    }
                    T::Cmd(n) if n == "end" => depth -= 1,
                    _ => {}
                }
                match &t {
                    T::Ch('&') if depth == 0 => {
                        let mut j = 0;
                        cells.last_mut().unwrap().push(N::Row(row(&std::mem::take(&mut cell), &mut j, None)));
                    }
                    T::Cmd(n) if n == "\\" && depth == 0 => {
                        let mut j = 0;
                        cells.last_mut().unwrap().push(N::Row(row(&std::mem::take(&mut cell), &mut j, None)));
                        cells.push(vec![]);
                    }
                    _ => cell.push(t),
                }
            }
            let mut j = 0;
            let last = row(&cell, &mut j, None);
            if !last.is_empty() || cells.last().is_some_and(|r| !r.is_empty()) {
                cells.last_mut().unwrap().push(N::Row(last));
            }
            cells.retain(|r| !r.is_empty());
            let (open, close) = match env.trim_end_matches('*') {
                "pmatrix" => ('(', ')'),
                "bmatrix" => ('[', ']'),
                "Bmatrix" => ('{', '}'),
                "vmatrix" => ('|', '|'),
                "Vmatrix" => ('‖', '‖'),
                "cases" => ('{', ' '),
                _ => (' ', ' '),
            };
            out.push(N::Matrix(cells, open, close));
        }
        "\\" => out.push(N::Space(1.0)),
        // Anything else: its name, so nothing is lost.
        other => out.push(N::Text(other.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> N {
        N::Text(s.into())
    }

    #[test]
    fn reads_the_shapes() {
        assert_eq!(read(r"\frac{1}{2}"), N::Row(vec![N::Frac(Box::new(N::Row(vec![t("1")])), Box::new(N::Row(vec![t("2")])))]));
        assert_eq!(read("x^2"), N::Row(vec![N::Scripts(Box::new(t("x")), None, Some(Box::new(N::Row(vec![t("2")]))))]));
        assert_eq!(read(r"a_n^2"), N::Row(vec![N::Scripts(Box::new(t("a")), Some(Box::new(N::Row(vec![t("n")]))), Some(Box::new(N::Row(vec![t("2")]))))]));
        assert_eq!(read("3.14 - x"), N::Row(vec![t("3.14"), N::Sign('−'), t("x")]));
        let N::Row(v) = read(r"\sum_{k=1}^{\infty} \frac{1}{k^2}") else { panic!() };
        assert!(matches!(&v[0], N::Scripts(b, Some(_), Some(_)) if **b == N::Big("∑".into())));
        let N::Row(v) = read(r"\left( \frac{a}{b} \right)") else { panic!() };
        assert!(matches!(&v[0], N::Fence('(', _, ')')));
        let N::Row(v) = read(r"\begin{pmatrix} 1 & 2 \\ 3 & 4 \end{pmatrix}") else { panic!() };
        assert!(matches!(&v[0], N::Matrix(rows, '(', ')') if rows.len() == 2 && rows[0].len() == 2));
        let N::Row(v) = read(r"\sqrt[3]{x}") else { panic!() };
        assert!(matches!(&v[0], N::Root(Some(_), _)));
        assert_eq!(read(r"\alpha \le \pi"), N::Row(vec![t("α"), N::Sign('≤'), t("π")]));
        // An unknown command is kept by name.
        assert_eq!(read(r"\foo"), N::Row(vec![t("foo")]));
    }
}
