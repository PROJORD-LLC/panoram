//! Reading maths typed the usual ways: `2x^2 + 3x - 1`, `sin(pi/6)`, `sqrt 8`, `5!`, `|x - 3|`,
//! `[[1, 2], [3, 4]]`, `integrate(x^2, x, 0, 1)`, Unicode symbols (π, √, ², ×, ÷) and LaTeX
//! (`\frac{1}{2}`, `\int_0^1 x^2\,dx`, read by [`super::latex`]). Decimals are read exactly:
//! 0.1 is 1/10. Letters next to each other multiply (`xy` is x·y) unless they're a known name.

use super::*;
use num_traits::Zero;

/// Known functions, with the names they go by.
pub const FUNCTIONS: &[&str] = &[
    "sin", "cos", "tan", "sec", "csc", "cot", "asin", "acos", "atan", "arcsin", "arccos", "arctan", "sinh", "cosh", "tanh", "exp", "ln",
    "log", "log10", "log2", "lg", "sqrt", "cbrt", "root", "abs", "floor", "ceil", "round", "sign", "factorial", "binomial", "choose",
    "nCr", "gcd", "lcm", "mod", "re", "im", "conj", "arg", "det", "inv", "inverse", "transpose", "trace", "rank", "eigenvalues",
    "eigenvals", "diff", "derivative", "integrate", "integral", "limit", "lim", "sum", "product", "prod", "identity", "erf", "erfc",
    "Si", "Ci", "Gamma", "gradient", "divergence", "curl", "laplacian", "set", "totient", "divisor_sigma", "permutations", "max", "min",
];

/// Names that stay one symbol.
const NAMES: &[&str] = &[
    "pi", "oo", "inf", "infinity", "alpha", "beta", "gamma", "delta", "epsilon", "varepsilon", "zeta", "eta", "theta", "vartheta",
    "iota", "kappa", "lambda", "mu", "nu", "xi", "rho", "sigma", "tau", "upsilon", "phi", "varphi", "chi", "psi", "omega",
];

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Num(Q),
    Name(String),
    Op(char),
}

pub fn parse(text: &str) -> Result<E, String> {
    let plain = if super::latex::looks_like(text) { super::latex::to_plain(text)? } else { text.to_string() };
    let toks = tokens(&plain)?;
    if toks.is_empty() {
        return Err("There's no expression to read.".into());
    }
    let mut p = Parser { toks, at: 0, abs: 0 };
    let e = p.sum()?;
    if p.at < p.toks.len() {
        return Err(format!("Couldn't read the expression from \"{}\" on.", p.rest()));
    }
    Ok(e)
}

fn superscript(c: char) -> Option<char> {
    Some(match c {
        '⁰' => '0',
        '¹' => '1',
        '²' => '2',
        '³' => '3',
        '⁴' => '4',
        '⁵' => '5',
        '⁶' => '6',
        '⁷' => '7',
        '⁸' => '8',
        '⁹' => '9',
        _ => return None,
    })
}

fn tokens(s: &str) -> Result<Vec<Tok>, String> {
    let chars: Vec<char> = s.chars().collect();
    let mut out = vec![];
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c.is_ascii_digit() || (c == '.' && chars.get(i + 1).is_some_and(|d| d.is_ascii_digit())) {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.' || (chars[i] == ',' && is_grouping(&chars, i))) {
                i += 1;
            }
            let mut text: String = chars[start..i].iter().filter(|c| **c != ',').collect();
            // Scientific notation: 1.5e-3 or 2E8.
            if i < chars.len() && (chars[i] == 'e' || chars[i] == 'E') {
                let mut j = i + 1;
                if j < chars.len() && (chars[j] == '-' || chars[j] == '+') {
                    j += 1;
                }
                if j < chars.len() && chars[j].is_ascii_digit() && !chars.get(i + 1).is_some_and(|c| c.is_alphabetic()) {
                    while j < chars.len() && chars[j].is_ascii_digit() {
                        j += 1;
                    }
                    text.push_str(&chars[i..j].iter().collect::<String>());
                    i = j;
                }
            }
            out.push(Tok::Num(decimal(&text).ok_or_else(|| format!("\"{text}\" isn't a number."))?));
            continue;
        }
        if c.is_alphabetic() && superscript(c).is_none() && !matches!(c, '√' | 'π' | '∞') {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() && superscript(chars[i]).is_none() && !matches!(chars[i], 'π' | '∞') || chars[i] == '_') {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            for w in split_name(&word) {
                out.push(Tok::Name(w));
            }
            continue;
        }
        if let Some(d) = superscript(c) {
            let mut digits = String::from(d);
            i += 1;
            while i < chars.len() {
                match superscript(chars[i]) {
                    Some(d) => digits.push(d),
                    None => break,
                }
                i += 1;
            }
            out.push(Tok::Op('^'));
            out.push(Tok::Num(decimal(&digits).unwrap_or_else(|| q(1))));
            continue;
        }
        let op = match c {
            '+' | '-' | '*' | '/' | '^' | '(' | ')' | '[' | ']' | ',' | ';' | '!' | '|' | '=' => c,
            '−' | '–' => '-',
            '·' | '⋅' | '∙' => '*',
            // × is the cross product between two vectors, else a product.
            '×' => '×',
            '°' | '∛' | '∜' | '∪' | '∩' | '∖' => c,
            '≡' => '=',
            '÷' | '∕' => '/',
            '√' => '√',
            '{' => '(',
            '}' => ')',
            'π' => {
                out.push(Tok::Name("pi".into()));
                i += 1;
                continue;
            }
            '∞' => {
                out.push(Tok::Name("oo".into()));
                i += 1;
                continue;
            }
            '<' | '>' | '≤' | '≥' | '≠' => return Err("Inequalities can't be worked out by this tool; give an equation or an expression.".into()),
            '±' => return Err("\"±\" stands for two values; give each one separately.".into()),
            _ => return Err(format!("Couldn't read \"{c}\".")),
        };
        // "**" is a power, as in many programming languages.
        if op == '*' && chars.get(i + 1) == Some(&'*') {
            out.push(Tok::Op('^'));
            i += 2;
            continue;
        }
        out.push(Tok::Op(op));
        i += 1;
    }
    Ok(out)
}

/// A comma between digits that groups thousands (1,000,000), not one between arguments.
fn is_grouping(chars: &[char], i: usize) -> bool {
    let after: String = chars[i + 1..].iter().take(4).collect();
    let three = after.chars().take(3).all(|c| c.is_ascii_digit()) && after.chars().count() >= 3;
    let fourth = after.chars().nth(3);
    let before_ok = {
        let mut j = i;
        let mut k = 0;
        while j > 0 && chars[j - 1].is_ascii_digit() {
            j -= 1;
            k += 1;
        }
        (1..=3).contains(&k) && (j == 0 || chars[j - 1] != '.')
    };
    three && !fourth.is_some_and(|c| c.is_ascii_digit()) && before_ok && false_unless_grouped(chars, i)
}

/// Thousands grouping only when every group after the first has three digits, and something
/// other than an argument list is around it (inside a function's brackets, "f(1,000)" is ambiguous;
/// it's read as grouping only outside brackets).
fn false_unless_grouped(chars: &[char], i: usize) -> bool {
    let depth: i32 = chars[..i].iter().map(|c| match c {
        '(' | '[' => 1,
        ')' | ']' => -1,
        _ => 0,
    }).sum();
    depth == 0
}

/// A decimal written out, exactly: "0.1" is 1/10, "1.5e-3" is 3/2000.
pub fn decimal(text: &str) -> Option<Q> {
    let (mant, exp) = match text.find(['e', 'E']) {
        Some(k) => (&text[..k], text[k + 1..].parse::<i64>().ok()?),
        None => (text, 0),
    };
    let (whole, part) = mant.split_once('.').unwrap_or((mant, ""));
    if whole.is_empty() && part.is_empty() || !whole.chars().chain(part.chars()).all(|c| c.is_ascii_digit()) {
        return None;
    }
    let digits: BigInt = format!("{whole}{part}").trim_start_matches('0').parse().unwrap_or_else(|_| BigInt::zero());
    let scale = exp - part.len() as i64;
    if scale.abs() > 10_000 {
        return None;
    }
    let ten = Q::from_integer(BigInt::from(10));
    Some(Q::from_integer(digits) * simplify::qpow(&ten, scale))
}

/// A run of letters as names: known names whole, letters with digits or "_" as one symbol
/// (x1, x_1), any other run letter by letter.
fn split_name(word: &str) -> Vec<String> {
    let lower = word.to_string();
    if FUNCTIONS.contains(&lower.as_str()) || NAMES.contains(&lower.as_str()) || word.contains('_') || word.chars().count() == 1 {
        return vec![canon(word)];
    }
    if word.chars().last().is_some_and(|c| c.is_ascii_digit()) && word.chars().next().is_some_and(char::is_alphabetic) {
        let letters: String = word.chars().take_while(|c| c.is_alphabetic()).collect();
        if letters.chars().count() == 1 {
            return vec![word.to_string()];
        }
    }
    // A known name at the start, then the rest: "sinx" is sin x, "pix" is pi·x.
    for name in FUNCTIONS.iter().chain(NAMES.iter()) {
        if name.len() >= 2 && word.starts_with(name) && word.len() > name.len() {
            let mut v = vec![canon(name)];
            v.extend(split_name(&word[name.len()..]));
            return v;
        }
    }
    word.chars().map(|c| canon(&c.to_string())).collect()
}

fn canon(w: &str) -> String {
    match w {
        "inf" | "infinity" => "oo".into(),
        "arcsin" => "asin".into(),
        "arccos" => "acos".into(),
        "arctan" => "atan".into(),
        "varphi" => "phi".into(),
        "varepsilon" => "epsilon".into(),
        "vartheta" => "theta".into(),
        "derivative" => "diff".into(),
        "integral" => "integrate".into(),
        "lim" => "limit".into(),
        "prod" => "product".into(),
        "inverse" => "inv".into(),
        "eigenvals" => "eigenvalues".into(),
        "choose" | "nCr" => "binomial".into(),
        "lg" => "log10".into(),
        _ => w.to_string(),
    }
}

/// The entries of a one-row or one-column matrix.
pub fn vector(m: &[Vec<E>]) -> Option<Vec<E>> {
    match m {
        [row] => Some(row.clone()),
        rows if rows.iter().all(|r| r.len() == 1) => Some(rows.iter().map(|r| r[0].clone()).collect()),
        _ => None,
    }
}

struct Parser {
    toks: Vec<Tok>,
    at: usize,
    abs: usize,
}

impl Parser {
    fn rest(&self) -> String {
        self.toks[self.at..]
            .iter()
            .take(8)
            .map(|t| match t {
                Tok::Num(v) => v.to_string(),
                Tok::Name(s) => s.clone(),
                Tok::Op(c) => c.to_string(),
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.at)
    }

    fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(&Tok::Op(c)) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, c: char) -> Result<(), String> {
        if self.eat(c) {
            Ok(())
        } else {
            Err(format!("Expected \"{c}\"{}.", if self.at < self.toks.len() { format!(" before \"{}\"", self.rest()) } else { " at the end".into() }))
        }
    }

    fn sum(&mut self) -> Result<E, String> {
        let mut terms = vec![self.product()?];
        loop {
            // Sets: A ∪ B, A ∩ B, A ∖ B.
            let set_op = [('∪', "union"), ('∩', "intersection"), ('∖', "difference")].into_iter().find(|(c, _)| self.peek() == Some(&Tok::Op(*c)));
            if let Some((_, f)) = set_op {
                self.at += 1;
                let left = if terms.len() == 1 { terms.pop().unwrap_or_else(|| n(0)) } else { add(std::mem::take(&mut terms)) };
                let right = self.product()?;
                terms = vec![fun(f, vec![left, right])];
                continue;
            }
            if self.eat('+') {
                terms.push(self.product()?);
            } else if self.eat('-') {
                terms.push(neg(self.product()?));
            } else {
                break;
            }
        }
        Ok(if terms.len() == 1 { terms.pop().unwrap_or_else(|| n(0)) } else { add(terms) })
    }

    /// Whether the next token starts a factor written right after another (2x, 3(x+1)).
    fn starts_factor(&self) -> bool {
        match self.peek() {
            Some(Tok::Num(_)) | Some(Tok::Name(_)) => true,
            Some(Tok::Op('(')) | Some(Tok::Op('[')) | Some(Tok::Op('√')) => true,
            Some(Tok::Op('|')) => self.abs == 0,
            _ => false,
        }
    }

    fn product(&mut self) -> Result<E, String> {
        let mut factors = vec![self.unary()?];
        loop {
            // a mod b: the product so far, modulo what follows.
            if matches!(self.peek(), Some(Tok::Name(s)) if s == "mod") && self.toks.get(self.at + 1) != Some(&Tok::Op('(')) {
                self.at += 1;
                let left = if factors.len() == 1 { factors.pop().unwrap_or_else(|| n(1)) } else { mul(std::mem::take(&mut factors)) };
                let right = self.unary()?;
                factors = vec![fun("mod", vec![left, right])];
                continue;
            }
            if self.eat('×') {
                let right = self.unary()?;
                match (factors.last(), &right) {
                    (Some(E::Mat(a)), E::Mat(b)) if vector(a).is_some_and(|v| v.len() == 3) && vector(b).is_some_and(|v| v.len() == 3) => {
                        let (a, b) = (vector(a).unwrap_or_default(), vector(b).unwrap_or_default());
                        factors.pop();
                        let c = |i: usize, j: usize| sub(mul(vec![a[i].clone(), b[j].clone()]), mul(vec![a[j].clone(), b[i].clone()]));
                        factors.push(E::Mat(vec![vec![c(1, 2), c(2, 0), c(0, 1)]]));
                    }
                    _ => factors.push(right),
                }
                continue;
            }
            if self.eat('*') {
                let right = self.unary()?;
                // A vector times a vector of the same length is their dot product.
                match (factors.last(), &right) {
                    (Some(E::Mat(a)), E::Mat(b)) if vector(a).zip(vector(b)).is_some_and(|(a, b)| a.len() == b.len() && a.len() > 1) => {
                        let (a, b) = (vector(a).unwrap_or_default(), vector(b).unwrap_or_default());
                        factors.pop();
                        factors.push(add(a.into_iter().zip(b).map(|(x, y)| mul(vec![x, y])).collect()));
                    }
                    _ => factors.push(right),
                }
            } else if self.eat('/') {
                factors.push(pow(self.unary()?, n(-1)));
            } else if self.starts_factor() {
                factors.push(self.power()?);
            } else {
                break;
            }
        }
        Ok(if factors.len() == 1 { factors.pop().unwrap_or_else(|| n(1)) } else { mul(factors) })
    }

    fn unary(&mut self) -> Result<E, String> {
        if self.eat('-') {
            return Ok(neg(self.unary()?));
        }
        if self.eat('+') {
            return self.unary();
        }
        self.power()
    }

    fn power(&mut self) -> Result<E, String> {
        if self.eat('√') {
            let inner = self.power()?;
            return Ok(pow(inner, frac(1, 2)));
        }
        if self.eat('∛') {
            let inner = self.power()?;
            return Ok(fun("root", vec![inner, n(3)]));
        }
        if self.eat('∜') {
            let inner = self.power()?;
            return Ok(fun("root", vec![inner, n(4)]));
        }
        let base = self.postfix()?;
        if self.eat('^') {
            let e = self.unary()?;
            return Ok(pow(base, e));
        }
        Ok(base)
    }

    fn postfix(&mut self) -> Result<E, String> {
        let mut e = self.primary()?;
        loop {
            if self.eat('!') {
                e = fun("factorial", vec![e]);
            } else if self.eat('°') {
                // Degrees, in radians.
                e = mul(vec![e, div(sym("pi"), n(180))]);
            } else {
                break;
            }
        }
        Ok(e)
    }

    fn primary(&mut self) -> Result<E, String> {
        match self.peek().cloned() {
            Some(Tok::Num(v)) => {
                self.at += 1;
                Ok(E::Num(v))
            }
            Some(Tok::Op('(')) => {
                self.at += 1;
                let saved = self.abs;
                self.abs = 0;
                let e = self.sum()?;
                // (1, 2, 3) is a vector.
                if self.eat(',') {
                    let mut items = vec![e];
                    loop {
                        items.push(self.sum()?);
                        if !self.eat(',') {
                            break;
                        }
                    }
                    self.abs = saved;
                    self.expect(')')?;
                    return Ok(E::Mat(vec![items]));
                }
                self.abs = saved;
                self.expect(')')?;
                Ok(e)
            }
            Some(Tok::Op('|')) => {
                self.at += 1;
                self.abs += 1;
                let e = self.sum()?;
                self.abs -= 1;
                self.expect('|')?;
                Ok(fun("abs", vec![e]))
            }
            Some(Tok::Op('[')) => {
                self.at += 1;
                self.matrix()
            }
            Some(Tok::Name(name)) => {
                self.at += 1;
                // φ(12) and σ(6), at a whole number: Euler's totient and the sum of divisors.
                if matches!(name.as_str(), "phi" | "sigma") && self.peek() == Some(&Tok::Op('(')) {
                    if let (Some(Tok::Num(v)), Some(Tok::Op(')'))) = (self.toks.get(self.at + 1).cloned(), self.toks.get(self.at + 2)) {
                        if v.is_integer() {
                            self.at += 3;
                            return Ok(fun(if name == "phi" { "totient" } else { "divisor_sigma" }, vec![E::Num(v)]));
                        }
                    }
                }
                // ζ( is the Riemann zeta function, as maths writes it; ζ alone stays a letter.
                if FUNCTIONS.contains(&name.as_str()) || (name == "zeta" && self.peek() == Some(&Tok::Op('('))) {
                    return self.call(&name);
                }
                Ok(E::Sym(name))
            }
            Some(Tok::Op(c)) => Err(format!("Didn't expect \"{c}\" there.")),
            None => Err("The expression ends too early.".into()),
        }
    }

    /// A function: with brackets and arguments, or applied to what follows ("sin x", "ln 2").
    fn call(&mut self, name: &str) -> Result<E, String> {
        if self.eat('(') {
            let saved = self.abs;
            self.abs = 0;
            let mut args = vec![];
            if !self.eat(')') {
                loop {
                    args.push(self.sum()?);
                    if self.eat(',') {
                        continue;
                    }
                    self.expect(')')?;
                    break;
                }
            }
            self.abs = saved;
            // "sin(x)^2" is the square of sin(x).
            let name = if name == "Gamma" { "gamma" } else { name };
            let f = fun(name, args);
            if self.eat('^') {
                let e = self.unary()?;
                return Ok(pow(f, e));
            }
            return Ok(f);
        }
        // sin^2 x is (sin x)^2.
        let mut outer = None;
        if self.eat('^') {
            outer = Some(self.unary()?);
        }
        let mut factors = vec![self.power()?];
        while matches!(self.peek(), Some(Tok::Num(_))) || matches!(self.peek(), Some(Tok::Name(s)) if !FUNCTIONS.contains(&s.as_str())) {
            factors.push(self.power()?);
        }
        let arg = if factors.len() == 1 { factors.pop().unwrap_or_else(|| n(0)) } else { mul(factors) };
        let f = fun(name, vec![arg]);
        Ok(match outer {
            Some(e) => pow(f, e),
            None => f,
        })
    }

    /// `[[1, 2], [3, 4]]`, `[1, 2; 3, 4]` or a row `[1, 2, 3]`.
    fn matrix(&mut self) -> Result<E, String> {
        let saved = self.abs;
        self.abs = 0;
        let mut rows: Vec<Vec<E>> = vec![];
        if matches!(self.peek(), Some(Tok::Op('['))) {
            loop {
                self.expect('[')?;
                let mut row = vec![self.sum()?];
                while self.eat(',') {
                    row.push(self.sum()?);
                }
                self.expect(']')?;
                rows.push(row);
                if !self.eat(',') && !self.eat(';') {
                    break;
                }
            }
        } else {
            let mut row = vec![self.sum()?];
            loop {
                if self.eat(',') {
                    row.push(self.sum()?);
                } else if self.eat(';') {
                    rows.push(std::mem::take(&mut row));
                    row.push(self.sum()?);
                } else {
                    break;
                }
            }
            rows.push(row);
        }
        self.expect(']')?;
        self.abs = saved;
        let w = rows[0].len();
        if rows.iter().any(|r| r.len() != w) {
            return Err("Every row of a matrix needs the same number of entries.".into());
        }
        Ok(E::Mat(rows))
    }
}
