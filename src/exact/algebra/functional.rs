//! Equations for an unknown function: integral equations, differential equations and both mixed,
//! G(x) = 1 + ∫₀ˣ t·G(t) dt or y'' + 3y' + 2y = sin x. Four kinds come out exact:
//!
//! 1. an integral with a variable limit (∫ from a to x): differentiated until no integral is
//!    left, which gives a differential equation and its starting values at a;
//! 2. integrals with fixed limits whose kernel splits into an x part and a t part (x·t, sin x·cos t):
//!    each integral is an unknown number, found from a system of equations;
//! 3. first-order differential equations that are linear or separable;
//! 4. linear differential equations with constant coefficients, by the characteristic polynomial,
//!    trial solutions matched to the right side, else variation of parameters.
//!
//! Every exact answer is put back into the equation and kept only when it holds. What none of
//! these solve is worked out numerically where it can be: an integral equation on a grid (two
//! grids, combined for accuracy), a differential equation with its starting values step by step.

use super::calculus::{self, diff};
use super::poly;
use super::simplify::{expand, is_zero, simplify};
use super::solve::{solve_one, solve_system};
use super::*;
use regex::Regex;
use std::collections::BTreeMap;

/// The highest derivative followed.
const MAX_ORDER: usize = 6;

/// The function an equation is for, and the variable it's a function of.
#[derive(Debug, Clone, PartialEq)]
pub struct Unknown {
    pub f: char,
    pub v: String,
}

/// Names maths uses for itself, never read as the unknown or split into letters.
const WORDS: &[&str] = &[
    "sin", "cos", "tan", "sec", "csc", "cot", "sinh", "cosh", "tanh", "arcsin", "arccos", "arctan", "asin", "acos", "atan", "exp", "ln",
    "log", "sqrt", "abs", "integrate", "diff", "limit", "sum", "product", "pi", "oo", "gamma", "floor", "ceil", "sign",
];

fn re(p: &str) -> Regex {
    Regex::new(p).expect("a fixed pattern")
}

/// Whether `raw` is an equation for an unknown function, and which: a letter with a prime (y'),
/// written as dy/dx, or used as a function at two different arguments (G(x) and G(t)).
pub fn unknown(raw: &str) -> Option<Unknown> {
    if !raw.contains('=') {
        return None;
    }
    let ok = |c: char| c.is_ascii_alphabetic() && !matches!(c, 'e' | 'i' | 'd');
    // dy/dx and \frac{dy}{dx}
    for p in [
        r"\\frac\{\s*(?:\\mathrm\{d\}|d)\s*(?:\^\{?\d\}?)?\s*([A-Za-z])\s*\}\{\s*(?:\\mathrm\{d\}|d)\s*([A-Za-z])",
        r"(?:^|[^A-Za-z])d(?:\^\(?\d\)?)?([A-Za-z])\s*/\s*d([A-Za-z])",
    ] {
        if let Some(m) = re(p).captures(raw) {
            let f = m[1].chars().next()?;
            if ok(f) {
                return Some(Unknown { f, v: m[2].to_string() });
            }
        }
    }
    let args = applications(raw);
    // y'
    if let Some(m) = re(r"(?:^|[^A-Za-z\\])([A-Za-z])(?:'|′)").captures(raw) {
        let f = m[1].chars().next()?;
        if ok(f) {
            let v = args.iter().find(|(g, a)| *g == f && a.len() == 1 && a.chars().all(|c| c.is_ascii_alphabetic())).map(|(_, a)| a.clone()).unwrap_or_else(|| if f == 'x' { "t".into() } else { "x".into() });
            return Some(Unknown { f, v });
        }
    }
    // G(x) and G(t), or G(t) under an integral over t
    let single: Vec<&(char, String)> = args.iter().filter(|(f, a)| ok(*f) && a.len() == 1 && a.chars().all(|c| c.is_ascii_alphabetic())).collect();
    let bound = integration_vars(raw);
    let (f, _) = single.iter().find(|(f, a)| single.iter().any(|(g, b)| g == f && b != a) || (bound.contains(a) && raw.contains("int")))?;
    let v = single.iter().filter(|(g, a)| g == f && !bound.contains(a)).map(|(_, a)| a.clone()).next().unwrap_or_else(|| "x".into());
    Some(Unknown { f: *f, v })
}

/// Every letter written as a function, with what's in its brackets: G(x) → ('G', "x").
fn applications(s: &str) -> Vec<(char, String)> {
    let c: Vec<char> = s.chars().collect();
    let mut out = vec![];
    for i in 0..c.len() {
        let alone = i == 0 || !(c[i - 1].is_alphanumeric() || c[i - 1] == '\\' || c[i - 1] == '_');
        let mut j = i + 1;
        while matches!(c.get(j), Some('\'' | '′')) {
            j += 1;
        }
        if alone && c[i].is_ascii_alphabetic() && c.get(j) == Some(&'(') {
            if let Some(k) = c[j + 1..].iter().position(|&x| x == ')') {
                out.push((c[i], c[j + 1..j + 1 + k].iter().collect::<String>().replace(' ', "")));
            }
        }
    }
    out
}

/// The variables integrals run over (the t of dt).
fn integration_vars(s: &str) -> Vec<String> {
    re(r"(?:\\,|\s|\)|^)d([A-Za-z])\b").captures_iter(s).map(|m| m[1].to_string()).collect()
}

/// A value the answer must meet: the k-th derivative at `at` is `value`.
#[derive(Debug, Clone)]
struct Condition {
    k: usize,
    at: E,
    value: E,
}

/// An integral kept out of the engine's way: worked out by itself it would take G(t) for a
/// constant. The equation holds `I__j` in its place.
#[derive(Debug, Clone)]
struct Integral {
    body: E,
    t: String,
    lo: E,
    hi: E,
}

/// One solution: a formula for the function, or a relation between it and the variable when it
/// couldn't be solved for the function.
#[derive(Debug, Clone)]
enum Sol {
    Explicit(E),
    Implicit(E),
}

struct Problem {
    u: Unknown,
    phi: E,
    ints: Vec<Integral>,
    conds: Vec<Condition>,
}

impl Problem {
    fn f(&self, k: usize, at: &str) -> String {
        format!("{}{k}__{at}", self.u.f)
    }

    fn fv(&self, k: usize) -> String {
        self.f(k, &self.u.v)
    }

    fn order(&self, e: &E) -> Option<usize> {
        (0..=MAX_ORDER).rev().find(|&k| e.has(&self.fv(k)))
    }

    fn int_name(j: usize) -> String {
        format!("I__{j}")
    }

    fn has_ints(&self, e: &E) -> bool {
        (0..self.ints.len()).any(|j| e.has(&Self::int_name(j)))
    }

    /// The derivative by the variable, the function's own derivatives followed by the chain
    /// rule and each integral's by Leibniz's rule. None when a limit isn't the variable itself.
    fn total_d(&mut self, e: &E) -> Option<E> {
        let v = self.u.v.clone();
        let mut out = vec![diff(e, &v)];
        for k in 0..MAX_ORDER {
            let s = self.fv(k);
            if e.has(&s) {
                out.push(mul(vec![diff(e, &s), sym(&self.fv(k + 1))]));
            }
        }
        for j in 0..self.ints.len() {
            let name = Self::int_name(j);
            if !e.has(&name) {
                continue;
            }
            let outer = diff(e, &name);
            let it = self.ints[j].clone();
            let mut d = vec![];
            for (end, sign) in [(&it.hi, 1), (&it.lo, -1)] {
                if !end.has(&v) {
                    continue;
                }
                if !end.is_sym(&v) {
                    return None;
                }
                let mut b = it.body.subst(&it.t, &sym(&v));
                for k in 0..=MAX_ORDER {
                    b = b.subst(&self.f(k, &it.t), &sym(&self.fv(k)));
                }
                d.push(mul(vec![n(sign), b]));
            }
            let inner = diff(&it.body, &v);
            if !is_zero(&inner) {
                self.ints.push(Integral { body: inner, t: it.t.clone(), lo: it.lo.clone(), hi: it.hi.clone() });
                d.push(sym(&Self::int_name(self.ints.len() - 1)));
            }
            out.push(mul(vec![outer, add(d)]));
        }
        Some(simplify(&add(out)))
    }
}

/// Replaces integrals in a freshly read expression (not yet simplified) with `I__j`.
fn hide(e: &E, ints: &mut Vec<Integral>) -> Result<E, String> {
    Ok(match e {
        E::Fun(f, a) if f == "integrate" => match a.as_slice() {
            [body, E::Sym(t), lo, hi] => {
                ints.push(Integral { body: simplify(&hide(body, &mut vec![])?), t: t.clone(), lo: simplify(lo), hi: simplify(hi) });
                sym(&Problem::int_name(ints.len() - 1))
            }
            _ => return Err("An integral in an equation for a function needs both its limits.".into()),
        },
        E::Add(v) => E::Add(v.iter().map(|x| hide(x, ints)).collect::<Result<_, _>>()?),
        E::Mul(v) => E::Mul(v.iter().map(|x| hide(x, ints)).collect::<Result<_, _>>()?),
        E::Pow(b, x) => E::Pow(Box::new(hide(b, ints)?), Box::new(hide(x, ints)?)),
        E::Fun(f, a) => E::Fun(f.clone(), a.iter().map(|x| hide(x, ints)).collect::<Result<_, _>>()?),
        other => other.clone(),
    })
}

/// Splits at any of `seps` outside brackets.
fn split_top(s: &str, seps: &[char]) -> Vec<String> {
    let mut out = vec![];
    let mut depth = 0i32;
    let mut cur = String::new();
    for c in s.chars() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            _ => {}
        }
        if depth == 0 && seps.contains(&c) {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    out.push(cur);
    out.into_iter().map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect()
}

/// Derivatives written as primes or dy/dx, as marks that survive reading LaTeX: ZZDbZy is y''.
fn mark_derivatives(raw: &str, u: &Unknown) -> String {
    let f = regex::escape(&u.f.to_string());
    let v = regex::escape(&u.v);
    let mark = |k: usize| format!(" ZZD{}Z{} ", (b'a' + k as u8 - 1) as char, u.f);
    let mut s = raw.to_string();
    let frac = re(&format!(r"\\frac\{{\s*(?:\\mathrm\{{d\}}|d)\s*(?:\^\{{?(\d)\}}?)?\s*{f}\s*\}}\{{\s*(?:\\mathrm\{{d\}}|d)\s*{v}\s*(?:\^\{{?\d\}}?)?\s*\}}"));
    s = frac.replace_all(&s, |m: &regex::Captures| mark(m.get(1).map_or(1, |k| k.as_str().parse().unwrap_or(1)))).into_owned();
    let slash = re(&format!(r"(^|[^A-Za-z])d(?:\^\(?(\d)\)?)?{f}\s*/\s*d{v}(?:\^\(?\d\)?)?"));
    s = slash.replace_all(&s, |m: &regex::Captures| format!("{}{}", &m[1], mark(m.get(2).map_or(1, |k| k.as_str().parse().unwrap_or(1))))).into_owned();
    let prime = re(&format!(r"(^|[^A-Za-z\\]){f}((?:'|′)+)"));
    s = prime.replace_all(&s, |m: &regex::Captures| format!("{}{}", &m[1], mark(m[2].chars().count()))).into_owned();
    s
}

impl Unknown {
    /// The function and its derivatives in `plain` as symbols: y'(t) → y1__t, bare y → y0__x.
    fn symbols(&self, plain: &str) -> String {
        let f = self.f;
        // Marked derivatives and plain applications, with what's in their brackets.
        let app = re(&format!(r"(?:ZZD([a-z])Z)?{f}\s*\(\s*([A-Za-z])\s*\)"));
        let mut s = String::new();
        let mut last = 0;
        for m in app.captures_iter(plain) {
            let whole = m.get(0).unwrap();
            let before = plain[..whole.start()].chars().last();
            if m.get(1).is_none() && before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                continue;
            }
            let k = m.get(1).map_or(0, |k| (k.as_str().as_bytes()[0] - b'a' + 1) as usize);
            s.push_str(&plain[last..whole.start()]);
            s.push_str(&format!(" ({f}{k}__{}) ", &m[2]));
            last = whole.end();
        }
        s.push_str(&plain[last..]);
        let marks = re(&format!(r"ZZD([a-z])Z{f}"));
        let s = marks.replace_all(&s, |m: &regex::Captures| format!(" ({f}{}__{}) ", (m[1].as_bytes()[0] - b'a' + 1), self.v)).into_owned();
        // Bare letters: in a run of letters that isn't a name maths uses, each letter is a factor.
        let run = re(r"[A-Za-z][A-Za-z0-9_]*");
        run.replace_all(&s, |m: &regex::Captures| {
            let w = &m[0];
            if w.contains('_') || WORDS.contains(&w) || !w.contains(f) {
                return w.to_string();
            }
            w.chars().map(|c| if c == f { format!(" ({f}0__{}) ", self.v) } else { c.to_string() }).collect()
        })
        .into_owned()
    }
}

/// Reads the equation and its conditions. Err when it can't be read.
fn read(raw: &str, u: &Unknown) -> Result<Problem, String> {
    let marked = mark_derivatives(raw.trim().trim_matches('$'), u);
    let plain = if latex::looks_like(&marked) { latex::to_plain(&marked)? } else { marked };
    let f = u.f;
    let cond = re(&format!(r"^\s*(?:ZZD([a-z])Z)?\s*{f}\s*\(([^()]*)\)\s*=\s*(.+)$"));
    let mut conds = vec![];
    let mut eqs = vec![];
    for piece in split_top(&plain, &[';', ',', '\n']) {
        if let Some(m) = cond.captures(&piece) {
            if let Ok(at) = parse::parse(&m[2]) {
                if at.vars().is_empty() {
                    let k = m.get(1).map_or(0, |k| (k.as_str().as_bytes()[0] - b'a' + 1) as usize);
                    conds.push(Condition { k, at: simplify(&at), value: simplify(&parse::parse(&m[3])?) });
                    continue;
                }
            }
        }
        if piece.contains('=') {
            eqs.push(piece);
        }
    }
    let [eq] = eqs.as_slice() else {
        return Err(format!("Give one equation for {f}, with any starting values such as {f}(0) = 1."));
    };
    let sides = split_top(eq, &['=']);
    let [l, r] = sides.as_slice() else {
        return Err("An equation can have only one \"=\".".into());
    };
    let (l, r) = (parse::parse(&u.symbols(l))?, parse::parse(&u.symbols(r))?);
    let mut ints = vec![];
    let phi = simplify(&sub(hide(&l, &mut ints)?, hide(&r, &mut ints)?));
    Ok(Problem { u: u.clone(), phi, ints, conds })
}

/// What a solved equation says, for the tool's answer.
struct Found {
    kind: &'static str,
    sols: Vec<Sol>,
    constants: usize,
    checked: &'static str,
    notes: Vec<String>,
}

fn constant(i: usize) -> E {
    sym(&format!("C{i}"))
}

/// Solves the equation exactly, by the four kinds.
fn exact(p: &mut Problem) -> Option<Found> {
    let v = p.u.v.clone();
    if p.ints.is_empty() {
        let order = p.order(&p.phi)?;
        let (kind, general, notes) = ode(p, &p.phi.clone(), order)?;
        return finish(p, kind, general, order, &p.conds.clone(), notes);
    }
    let variable = p.ints.iter().all(|i| i.hi.is_sym(&v) && !i.lo.has(&v));
    let fixed = p.ints.iter().all(|i| !i.hi.has(&v) && !i.lo.has(&v));
    if variable {
        let lo = p.ints[0].lo.clone();
        if p.ints.iter().any(|i| i.lo != lo) {
            return None;
        }
        // Differentiate until no integral is left; each step before gives a starting value at lo.
        let mut steps = vec![p.phi.clone()];
        while p.has_ints(steps.last()?) {
            if steps.len() > MAX_ORDER {
                return None;
            }
            let d = p.total_d(steps.last()?)?;
            steps.push(d);
        }
        let ode_eq = steps.pop()?;
        let order = p.order(&ode_eq).unwrap_or(0);
        // At lo every integral is 0: the earlier steps say what the function and its
        // derivatives are there.
        let mut known: Vec<E> = vec![];
        let mut conds = p.conds.clone();
        let cs: Vec<String> = (0..=MAX_ORDER).map(|k| format!("c__{k}")).collect();
        let mut eqs = vec![];
        for s in &steps {
            let mut e = s.subst(&v, &lo);
            for j in 0..p.ints.len() {
                e = e.subst(&Problem::int_name(j), &n(0));
            }
            for k in 0..=MAX_ORDER {
                e = e.subst(&p.fv(k), &sym(&cs[k]));
            }
            let e = simplify(&e);
            if !is_zero(&e) {
                eqs.push(e);
            }
        }
        let used: Vec<String> = cs.iter().filter(|c| eqs.iter().any(|e| e.has(c))).cloned().collect();
        if !used.is_empty() {
            let (sols, _) = solve_system(&eqs, &used).ok()?;
            for (name, value) in sols.first()? {
                let k: usize = name.trim_start_matches("c__").parse().ok()?;
                known.push(value.clone());
                conds.push(Condition { k, at: lo.clone(), value: value.clone() });
            }
        }
        let (_, general, notes) = if order == 0 {
            ("", algebraic(p, &ode_eq)?, vec![])
        } else {
            ode(p, &ode_eq, order)?
        };
        return finish(p, "an integral equation with a variable limit, turned into a differential equation by differentiating", general, order, &conds, notes);
    }
    if fixed {
        return separable_kernel(p);
    }
    None
}

/// The equation solved for the function where nothing is differentiated or integrated.
fn algebraic(p: &Problem, e: &E) -> Option<Vec<Sol>> {
    let s = solve_one(e, &p.fv(0)).ok()?;
    (!s.exact.is_empty()).then(|| s.exact.into_iter().map(Sol::Explicit).collect())
}

/// Applies the conditions to the general solutions, checks each, and says what was found.
fn finish(p: &Problem, kind: &'static str, general: Vec<Sol>, order: usize, conds: &[Condition], mut notes: Vec<String>) -> Option<Found> {
    let v = p.u.v.clone();
    let names: Vec<String> = (1..=order).map(|i| format!("C{i}")).collect();
    let mut sols = vec![];
    let mut free = order;
    for g in general {
        let used: Vec<String> = names.iter().filter(|c| match &g {
            Sol::Explicit(e) | Sol::Implicit(e) => e.has(c),
        }).cloned().collect();
        if conds.is_empty() || used.is_empty() {
            sols.push(g);
            continue;
        }
        let eqs: Vec<E> = match &g {
            Sol::Explicit(e) => conds.iter().map(|c| sub((0..c.k).fold(e.clone(), |d, _| diff(&d, &v)).subst(&v, &c.at), c.value.clone())).collect(),
            Sol::Implicit(e) => conds.iter().filter(|c| c.k == 0).map(|c| e.subst(&v, &c.at).subst(&p.fv(0), &c.value)).collect(),
        };
        let eqs: Vec<E> = eqs.iter().map(simplify).filter(|e| !is_zero(e)).collect();
        if eqs.is_empty() {
            sols.push(g);
            continue;
        }
        let Ok((found, _)) = solve_system(&eqs, &used) else { continue };
        for a in found {
            let mut e = match &g {
                Sol::Explicit(e) | Sol::Implicit(e) => e.clone(),
            };
            for (name, value) in &a {
                e = e.subst(name, value);
            }
            let e = simplify(&e);
            free = names.iter().filter(|c| e.has(c)).count();
            sols.push(match g {
                Sol::Explicit(_) => Sol::Explicit(e),
                Sol::Implicit(_) => Sol::Implicit(e),
            });
        }
    }
    // Kept only where they hold.
    let mut checked = "it satisfies the equation exactly";
    sols.retain(|s| match s {
        Sol::Explicit(e) => match holds(p, e) {
            Check::Exact => true,
            Check::Numeric => {
                checked = "it satisfies the equation, checked numerically at several points";
                true
            }
            Check::Fails => false,
        },
        Sol::Implicit(_) => {
            checked = "the relation comes straight from integrating both sides";
            true
        }
    });
    if sols.is_empty() {
        return None;
    }
    // The shortest of its simplified, multiplied-out and cancelled forms.
    let sols: Vec<Sol> = sols.into_iter().map(|s| match s {
        Sol::Explicit(e) => Sol::Explicit(shortest(&e)),
        other => other,
    }).collect();
    if conds.iter().any(|c| c.k >= order.max(1)) && order > 0 {
        notes.push("A starting value past the equation's order was used as a check only.".into());
    }
    Some(Found { kind, sols, constants: free, checked, notes })
}

enum Check {
    Exact,
    Numeric,
    Fails,
}

/// Whether `s` solves the equation: exactly where the engine can work it out, else at points.
fn holds(p: &Problem, s: &E) -> Check {
    let v = p.u.v.clone();
    // Constants still free are given test values, so the check covers every choice of them.
    let s = &(1..=MAX_ORDER).fold(s.clone(), |e, i| e.subst(&format!("C{i}"), &frac(3 + 4 * i as i64, 10)));
    let at = |k: usize, var: &str| -> E { (0..k).fold(s.subst(&v, &sym(var)), |d, _| simplify(&diff(&d, var))) };
    let put = |e: &E, var: &str| -> E { (0..=MAX_ORDER).fold(e.clone(), |e, k| if e.has(&p.f(k, var)) { e.subst(&p.f(k, var), &at(k, var)) } else { e }) };
    let mut e = put(&p.phi, &v);
    let mut exact_ints = true;
    let mut bodies = vec![];
    for (j, it) in p.ints.iter().enumerate() {
        let body = simplify(&put(&it.body, &it.t));
        let value = calculus::call("integrate", &[body.clone(), sym(&it.t), it.lo.clone(), it.hi.clone()]);
        if value.has_undef() || contains_fun(&value, &["integrate", "approx"]) {
            exact_ints = false;
        } else {
            e = e.subst(&Problem::int_name(j), &value);
        }
        bodies.push(body);
    }
    if exact_ints && !p.has_ints(&e) {
        return if is_zero(&simplify(&e)) { Check::Exact } else { Check::Fails };
    }
    // Numerically, at a few points of the variable, every letter but it set to a test value.
    let mut tried = 0;
    for x0 in [0.31, 0.67, 0.93, 1.37] {
        let env = |name: &str| -> Option<C> { if name == v { Some(C::new(x0, 0.0)) } else { None } };
        let mut vals = vec![];
        for (it, body) in p.ints.iter().zip(&bodies) {
            let (Some(a), Some(b)) = (it.lo.eval(&env), it.hi.eval(&env)) else { return Check::Fails };
            let body_x = body.subst(&v, &digits::complex_e(C::new(x0, 0.0)));
            let Some(q) = calculus::quad(&body_x, &it.t, &digits::complex_e(a), &digits::complex_e(b)) else { return Check::Fails };
            vals.push(q);
        }
        let env2 = |name: &str| -> Option<C> {
            if name == v {
                return Some(C::new(x0, 0.0));
            }
            name.strip_prefix("I__").and_then(|j| j.parse::<usize>().ok()).and_then(|j| vals.get(j).copied())
        };
        let Some(r) = e.eval(&env2) else { return Check::Fails };
        let scale = 1.0 + s.eval(&env).map_or(0.0, |x| x.norm());
        if r.norm() > 1e-7 * scale {
            return Check::Fails;
        }
        tried += 1;
    }
    if tried > 0 {
        Check::Numeric
    } else {
        Check::Fails
    }
}

/// The shortest form of `e`: simplified, multiplied out, cancelled, or over one denominator.
fn shortest(e: &E) -> E {
    let a = super::tool::simplest(e);
    let (top, bottom) = super::simplify::num_den(e);
    let b = simplify(&div(simplify(&expand(&top)), simplify(&expand(&bottom))));
    let len = |x: &E| x.to_string().chars().count();
    if !b.has_undef() && len(&b) < len(&a) { b } else { a }
}

fn contains_fun(e: &E, names: &[&str]) -> bool {
    match e {
        E::Fun(f, a) => names.contains(&f.as_str()) || a.iter().any(|x| contains_fun(x, names)),
        E::Add(v) | E::Mul(v) => v.iter().any(|x| contains_fun(x, names)),
        E::Pow(b, x) => contains_fun(b, names) || contains_fun(x, names),
        _ => false,
    }
}

/// A differential equation's general solutions, with constants C1, C2, ...: kind 4, then kind 3.
fn ode(p: &Problem, e: &E, order: usize) -> Option<(&'static str, Vec<Sol>, Vec<String>)> {
    if order == 0 {
        return Some(("an equation with no derivatives or integrals left", algebraic(p, e)?, vec![]));
    }
    if let Some((s, notes)) = constant_coefficients(p, e, order) {
        return Some(("a linear differential equation with constant coefficients", vec![Sol::Explicit(s)], notes));
    }
    if order == 1 {
        return first_order(p, e);
    }
    None
}

/// Kind 3: y' = F(x, y), linear in y or separable.
fn first_order(p: &Problem, e: &E) -> Option<(&'static str, Vec<Sol>, Vec<String>)> {
    let v = p.u.v.clone();
    let (y, y1) = (p.fv(0), p.fv(1));
    let rhs = solve_one(e, &y1).ok()?.exact;
    let mut out = vec![];
    let mut kind = "a first-order differential equation";
    for f in rhs {
        if !f.has(&y) {
            out.push(Sol::Explicit(simplify(&add(vec![calculus::integrate(&f, &v)?, constant(1)]))));
            kind = "a first-order differential equation that integrates directly";
            continue;
        }
        if let Some(c) = poly::to_poly_e(&f, &y).filter(|c| c.len() == 2 && !c[1].has(&y)) {
            // y' = a·y + b: y = (∫ μ·b + C1) / μ with μ = e^(−∫a).
            let big = calculus::integrate(&c[1], &v)?;
            let mu = simplify(&pow(sym("e"), neg(big)));
            let inner = calculus::integrate(&simplify(&mul(vec![mu.clone(), c[0].clone()])), &v)?;
            out.push(Sol::Explicit(simplify(&expand(&div(add(vec![inner, constant(1)]), mu)))));
            kind = "a linear first-order differential equation";
            continue;
        }
        // y' = A(x)·B(y): ∫ dy/B = ∫ A dx + C1.
        let a = [n(1), n(2), n(3)].iter().map(|y0| simplify(&f.subst(&y, y0))).find(|a| !is_zero(a))?;
        let b = simplify(&div(f.clone(), a.clone()));
        if b.has(&v) {
            return None;
        }
        let left = calculus::integrate(&simplify(&div(n(1), b)), &y)?;
        let right = calculus::integrate(&a, &v)?;
        let rel = simplify(&sub(left, add(vec![right, constant(1)])));
        kind = "a separable first-order differential equation";
        match solve_one(&rel, &y) {
            Ok(s) if !s.exact.is_empty() => out.extend(s.exact.into_iter().map(Sol::Explicit)),
            _ => out.push(Sol::Implicit(rel)),
        }
    }
    (!out.is_empty()).then_some((kind, out, vec![]))
}

/// A root of the characteristic polynomial: re ± i·im, `mult` times.
struct Root {
    re: E,
    im: E,
    mult: usize,
}

/// Kind 4: Σ aₖ·y⁽ᵏ⁾ = r(x), each aₖ a number (or, at order 2, letters).
fn constant_coefficients(p: &Problem, e: &E, order: usize) -> Option<(E, Vec<String>)> {
    let v = p.u.v.clone();
    let ys: Vec<String> = (0..=order).map(|k| p.fv(k)).collect();
    let free_of_y = |x: &E| !ys.iter().any(|y| x.has(y));
    let a: Vec<E> = ys.iter().map(|y| diff(e, y)).collect();
    if a.iter().any(|c| c.has(&v) || !free_of_y(c)) {
        return None;
    }
    let mut rest = e.clone();
    for y in &ys {
        rest = rest.subst(y, &n(0));
    }
    let r = simplify(&neg(rest));
    let lin = simplify(&sub(e.clone(), add(ys.iter().zip(&a).map(|(y, c)| mul(vec![c.clone(), sym(y)])).chain([neg(r.clone())]).collect())));
    if !is_zero(&lin) || a[order].is_zero() {
        return None;
    }
    let mut notes = vec![];
    let roots = if a.iter().all(|c| c.num().is_some()) {
        numeric_roots(&a)?
    } else if order == 2 {
        let disc = simplify(&sub(mul(vec![a[1].clone(), a[1].clone()]), mul(vec![n(4), a[2].clone(), a[0].clone()])));
        if a[1].is_zero() {
            // y'' + k·y = 0 with a letter k: taken as an oscillation.
            let k = simplify(&div(a[0].clone(), a[2].clone()));
            // k = ω² (assumed positive) oscillates at ω itself.
            let w = match &k {
                E::Pow(b, two) if two.int() == Some(2) => (**b).clone(),
                _ => simplify(&pow(k.clone(), frac(1, 2))),
            };
            notes.push(format!("Assuming {k} is positive."));
            vec![Root { re: n(0), im: w, mult: 1 }]
        } else {
            notes.push(format!("Assuming {disc} isn't 0."));
            poly::quadratic(&a[2], &a[1], &a[0]).into_iter().map(|re| Root { re, im: n(0), mult: 1 }).collect()
        }
    } else {
        return None;
    };
    let x = sym(&v);
    let mut basis = vec![];
    for root in &roots {
        for j in 0..root.mult {
            let xj = pow(x.clone(), n(j as i64));
            let ex = pow(sym("e"), mul(vec![root.re.clone(), x.clone()]));
            if root.im.is_zero() {
                basis.push(simplify(&mul(vec![xj, ex])));
            } else {
                let wx = mul(vec![root.im.clone(), x.clone()]);
                basis.push(simplify(&mul(vec![xj.clone(), ex.clone(), fun("cos", vec![wx.clone()])])));
                basis.push(simplify(&mul(vec![xj, ex, fun("sin", vec![wx])])));
            }
        }
    }
    if basis.len() != order {
        return None;
    }
    let operator = |y: &E| -> E { simplify(&add((0..=order).map(|k| mul(vec![a[k].clone(), (0..k).fold(y.clone(), |d, _| diff(&d, &v))])).collect())) };
    let particular = if is_zero(&r) {
        n(0)
    } else {
        trial(&r, &v, &roots, &operator).or_else(|| (order == 2).then(|| variation(&basis, &simplify(&div(r.clone(), a[2].clone())), &v)).flatten())?
    };
    let general = add(basis.iter().enumerate().map(|(i, b)| mul(vec![constant(i + 1), b.clone()])).chain([particular]).collect());
    Some((simplify(&general), notes))
}

/// The characteristic polynomial's roots, exact where its factors are of degree 1 or 2.
fn numeric_roots(a: &[E]) -> Option<Vec<Root>> {
    let p: poly::P = a.iter().map(|c| c.num().cloned()).collect::<Option<_>>()?;
    let (_, factors) = poly::factor(&p);
    let mut out = vec![];
    for (f, mult) in factors {
        let f: Vec<Q> = f.iter().map(|c| Q::from_integer(c.clone())).collect();
        match f.len() {
            1 => {}
            2 => out.push(Root { re: E::Num(-f[0].clone() / f[1].clone()), im: n(0), mult }),
            3 => {
                let (aa, b, c) = (f[2].clone(), f[1].clone(), f[0].clone());
                let disc = b.clone() * b.clone() - q(4) * aa.clone() * c.clone();
                if disc < q(0) {
                    let re = E::Num(-b / (q(2) * aa.clone()));
                    let im = simplify(&div(pow(E::Num(-disc), frac(1, 2)), E::Num(q(2) * aa)));
                    out.push(Root { re, im, mult });
                } else {
                    for re in poly::quadratic(&E::Num(aa.clone()), &E::Num(b.clone()), &E::Num(c.clone())) {
                        out.push(Root { re, im: n(0), mult });
                    }
                }
            }
            _ => return None,
        }
    }
    Some(out)
}

/// A term of the right side as x^p·e^(a·x)·cos or sin(b·x); None for anything else.
fn shape(t: &E, v: &str) -> Option<(E, E, usize)> {
    let factors = match t {
        E::Mul(f) => f.clone(),
        other => vec![other.clone()],
    };
    let (mut a, mut b, mut p) = (n(0), n(0), 0usize);
    let lin = |e: &E| -> Option<E> {
        let c = poly::to_poly_e(e, v)?;
        (c.len() == 2 && c[0].is_zero()).then(|| c[1].clone())
    };
    for f in factors {
        if !f.has(v) {
            continue;
        }
        match &f {
            E::Sym(s) if s == v => p += 1,
            E::Pow(base, k) if base.is_sym(v) => p += usize::try_from(k.int()?).ok()?,
            E::Pow(base, k) if base.is_sym("e") => a = simplify(&add(vec![a, lin(k)?])),
            E::Fun(name, args) if (name == "sin" || name == "cos") && args.len() == 1 => {
                if !b.is_zero() {
                    return None;
                }
                b = lin(&args[0])?;
            }
            _ => return None,
        }
    }
    Some((a, b, p))
}

/// Trial solutions matched to the right side (undetermined coefficients).
fn trial(r: &E, v: &str, roots: &[Root], operator: &dyn Fn(&E) -> E) -> Option<E> {
    let r = simplify(&expand(r));
    let terms = match &r {
        E::Add(t) => t.clone(),
        other => vec![other.clone()],
    };
    // Each family (a, |b|) with its highest power of x.
    let mut families: Vec<(E, E, usize)> = vec![];
    for t in &terms {
        let (a, b, p) = shape(t, v)?;
        let b = if b.value().is_some_and(|x| x.re < 0.0) { simplify(&neg(b)) } else { b };
        match families.iter_mut().find(|(fa, fb, _)| *fa == a && *fb == b) {
            Some(f) => f.2 = f.2.max(p),
            None => families.push((a, b, p)),
        }
    }
    let x = sym(v);
    let mut guess = vec![];
    let mut unknowns = vec![];
    for (a, b, p) in &families {
        let s = roots.iter().find(|rt| is_zero(&sub(rt.re.clone(), a.clone())) && is_zero(&sub(rt.im.clone(), b.clone()))).map_or(0, |rt| rt.mult);
        for j in 0..=*p {
            let base = mul(vec![pow(x.clone(), n((j + s) as i64)), pow(sym("e"), mul(vec![a.clone(), x.clone()]))]);
            let parts = if b.is_zero() {
                vec![base]
            } else {
                let bx = mul(vec![b.clone(), x.clone()]);
                vec![mul(vec![base.clone(), fun("cos", vec![bx.clone()])]), mul(vec![base, fun("sin", vec![bx])])]
            };
            for part in parts {
                let name = format!("A__{}", unknowns.len());
                guess.push(mul(vec![sym(&name), part]));
                unknowns.push(name);
            }
        }
    }
    let guess = simplify(&add(guess));
    let residual = simplify(&expand(&sub(operator(&guess), r.clone())));
    let eqs = coefficients(&residual, v);
    let (found, _) = solve_system(&eqs, &unknowns).ok()?;
    let mut out = guess;
    for (name, value) in found.first()? {
        out = out.subst(name, value);
    }
    let out = simplify(&out);
    (!unknowns.iter().any(|u| out.has(u))).then_some(out)
}

/// The coefficient of each function of `v` in a sum, each set to 0.
fn coefficients(e: &E, v: &str) -> Vec<E> {
    let terms = match e {
        E::Add(t) => t.clone(),
        other => vec![other.clone()],
    };
    let mut groups: BTreeMap<E, Vec<E>> = BTreeMap::new();
    for t in terms {
        let factors = match &t {
            E::Mul(f) => f.clone(),
            other => vec![other.clone()],
        };
        let (with, without): (Vec<E>, Vec<E>) = factors.into_iter().partition(|f| f.has(v));
        groups.entry(simplify(&mul(with))).or_default().push(mul(without));
    }
    groups.into_values().map(|c| simplify(&add(c))).collect()
}

/// Variation of parameters for second order, with y'' + … = g.
fn variation(basis: &[E], g: &E, v: &str) -> Option<E> {
    let [y1, y2] = basis else { return None };
    let w = simplify(&sub(mul(vec![y1.clone(), diff(y2, v)]), mul(vec![diff(y1, v), y2.clone()])));
    if is_zero(&w) {
        return None;
    }
    let u1 = calculus::integrate(&simplify(&neg(div(mul(vec![y2.clone(), g.clone()]), w.clone()))), v)?;
    let u2 = calculus::integrate(&simplify(&div(mul(vec![y1.clone(), g.clone()]), w)), v)?;
    Some(simplify(&add(vec![mul(vec![u1, y1.clone()]), mul(vec![u2, y2.clone()])])))
}

/// Kind 2: fixed limits, a kernel that splits. Each integral is Σ α(x)·Kᵢ with Kᵢ unknown numbers.
fn separable_kernel(p: &mut Problem) -> Option<Found> {
    let v = p.u.v.clone();
    if p.order(&p.phi).is_some_and(|k| k > 0) {
        return None;
    }
    let mut ks: Vec<(E, Integral)> = vec![];
    let mut phi = p.phi.clone();
    for (j, it) in p.ints.clone().iter().enumerate() {
        let body = simplify(&expand(&it.body));
        let terms = match &body {
            E::Add(t) => t.clone(),
            other => vec![other.clone()],
        };
        let mut sum = vec![];
        for t in terms {
            let factors = match &t {
                E::Mul(f) => f.clone(),
                other => vec![other.clone()],
            };
            let mut outer = vec![];
            let mut inner = vec![];
            for f in factors {
                let inside = f.has(&it.t) || (0..=MAX_ORDER).any(|k| f.has(&p.f(k, &it.t)));
                match (f.has(&v), inside) {
                    (true, true) => return None,
                    (_, true) => inner.push(f),
                    _ => outer.push(f),
                }
            }
            let inner = simplify(&mul(inner));
            let i = match ks.iter().position(|(b, k)| *b == inner && k.lo == it.lo && k.hi == it.hi && k.t == it.t) {
                Some(i) => i,
                None => {
                    ks.push((inner.clone(), Integral { body: inner, t: it.t.clone(), lo: it.lo.clone(), hi: it.hi.clone() }));
                    ks.len() - 1
                }
            };
            sum.push(mul(vec![simplify(&mul(outer)), sym(&format!("K__{i}"))]));
        }
        phi = phi.subst(&Problem::int_name(j), &add(sum));
    }
    let phi = simplify(&phi);
    let names: Vec<String> = (0..ks.len()).map(|i| format!("K__{i}")).collect();
    let g_all = solve_one(&phi, &p.fv(0)).ok()?.exact;
    let mut sols = vec![];
    for g in g_all {
        let mut eqs = vec![];
        for (i, (_, it)) in ks.iter().enumerate() {
            let at_t = g.subst(&v, &sym(&it.t));
            let body = simplify(&it.body.subst(&p.f(0, &it.t), &at_t));
            eqs.push(sub(sym(&names[i]), integral_with(&body, &it.t, &it.lo, &it.hi, &names)?));
        }
        let Ok((found, _)) = solve_system(&eqs, &names) else { continue };
        for a in found {
            let mut e = g.clone();
            for (name, value) in &a {
                e = e.subst(name, value);
            }
            sols.push(Sol::Explicit(simplify(&e)));
        }
    }
    if sols.is_empty() {
        return None;
    }
    finish(p, "an integral equation whose kernel separates into a part in each variable", sols, 0, &[], vec![])
}

/// ∫ e dt from lo to hi, where e also holds the unknown numbers `params`: each term's part
/// without them is integrated exactly.
fn integral_with(e: &E, t: &str, lo: &E, hi: &E, params: &[String]) -> Option<E> {
    let e = simplify(&expand(e));
    let terms = match &e {
        E::Add(v) => v.clone(),
        other => vec![other.clone()],
    };
    let mut out = vec![];
    for term in terms {
        let factors = match &term {
            E::Mul(f) => f.clone(),
            other => vec![other.clone()],
        };
        let (with, without): (Vec<E>, Vec<E>) = factors.into_iter().partition(|f| params.iter().any(|p| f.has(p)));
        let value = calculus::call("integrate", &[simplify(&mul(without)), sym(t), lo.clone(), hi.clone()]);
        if value.has_undef() || contains_fun(&value, &["integrate", "approx"]) {
            return None;
        }
        out.push(mul(vec![mul(with), value]));
    }
    Some(simplify(&add(out)))
}

/// The answer for the `calculate` tool, and the formula for the maths widget.
pub fn solve(raw: &str, u: &Unknown, upper: Option<&str>) -> (String, Option<String>) {
    let written = raw.trim().trim_matches('$').trim().to_string();
    let shown_raw = latex::looks_like(&written).then(|| written.clone());
    let f = u.f;
    let v = &u.v;
    let mut p = match read(raw, u) {
        Ok(p) => p,
        Err(e) => return (format!("Read as: an equation for an unknown function {f} of {v}.\nResult: {e}"), shown_raw),
    };
    let mut out = vec![];
    if let Some(found) = exact(&mut p) {
        out.push(format!("Read as: an equation for an unknown function {f} of {v} ({}).", found.kind));
        let shown: Vec<String> = found
            .sols
            .iter()
            .map(|s| match s {
                Sol::Explicit(e) => format!("{f}({v}) = {e}"),
                Sol::Implicit(e) => format!("{e} = 0, with {f} written {}", p.fv(0)),
            })
            .collect();
        out.push(format!("Result: {}", shown.join(", or ")));
        if found.constants > 0 {
            let cs: Vec<String> = (1..=found.constants).map(|i| format!("C{i}")).collect();
            let list = match cs.split_last() {
                Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
                _ => cs.join(""),
            };
            out.push(format!("{} {} any constant{}; starting values such as {f}(0) = 1 fix {}.", list, if cs.len() == 1 { "is" } else { "are" }, if cs.len() == 1 { "" } else { "s" }, if cs.len() == 1 { "it" } else { "them" }));
        }
        out.push(format!("Checked: {}.", found.checked));
        out.extend(found.notes);
        let widget = found.sols.iter().find_map(|s| match s {
            Sol::Explicit(e) => Some(format!(r"{f}({v}) = {}", tex::tex(e))),
            _ => None,
        });
        let shown = match (shown_raw, widget) {
            (Some(w), Some(a)) => Some(format!(r"{w} \;\Rightarrow\; {a}")),
            (None, Some(a)) => Some(a),
            (w, None) => w,
        };
        return (out.join("\n"), shown);
    }
    out.push(format!("Read as: an equation for an unknown function {f} of {v}."));
    out.push("Result: no exact solution was found.".into());
    match numerical(&p, upper) {
        Ok(lines) => out.extend(lines),
        Err(why) => out.push(format!("No numerical answer: {why}")),
    }
    (out.join("\n"), shown_raw)
}

/// Six significant figures, without trailing zeros.
fn figures(x: f64) -> String {
    if x == 0.0 || !x.is_finite() {
        return format!("{x}");
    }
    let mag = x.abs().log10().floor() as i32;
    let decimals = (5 - mag).clamp(0, 12) as usize;
    let s = format!("{x:.decimals$}");
    let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s };
    if s == "-0" { "0".into() } else { s }
}

fn bound(s: Option<&str>) -> Option<f64> {
    let e = parse::parse(s?).ok()?;
    simplify(&e).value().map(|c| c.re)
}

/// The function worked out numerically, where the equation allows it.
fn numerical(p: &Problem, upper: Option<&str>) -> Result<Vec<String>, String> {
    let v = p.u.v.clone();
    let f = p.u.f;
    let letters: Vec<String> = {
        let mut all = p.phi.vars();
        for it in &p.ints {
            all.extend(it.body.vars());
        }
        all.into_iter().filter(|s| *s != v && !s.contains("__") && !p.ints.iter().any(|i| i.t == *s)).collect()
    };
    if !letters.is_empty() {
        return Err(format!("give a value for {} first.", letters.join(" and ")));
    }
    if p.ints.is_empty() {
        return ode_numeric(p, upper);
    }
    if p.order(&p.phi).is_some_and(|k| k > 0) || p.ints.iter().any(|it| (1..=MAX_ORDER).any(|k| it.body.has(&p.f(k, &it.t)))) {
        return Err("an equation with both derivatives and integrals is only solved exactly.".into());
    }
    let num = |e: &E| simplify(e).value().map(|c| c.re);
    let variable = p.ints.iter().all(|i| i.hi.is_sym(&v));
    let (a, b) = if variable {
        let a = num(&p.ints[0].lo).ok_or("its lower limit isn't a number.")?;
        (a, bound(upper).unwrap_or(a + 1.0))
    } else if p.ints.iter().all(|i| !i.hi.has(&v) && !i.lo.has(&v)) {
        let (a, b) = (num(&p.ints[0].lo).ok_or("its limits aren't numbers.")?, num(&p.ints[0].hi).ok_or("its limits aren't numbers.")?);
        if p.ints.iter().any(|i| num(&i.lo) != Some(a) || num(&i.hi) != Some(b)) {
            return Err("its integrals run over different ranges.".into());
        }
        (a, b)
    } else {
        return Err("its integrals' limits mix the variable and fixed numbers.".into());
    };
    if !(a.is_finite() && b.is_finite()) || a == b {
        return Err("it needs a finite range to work on.".into());
    }
    let coarse = grid_solve(p, a, b, 31, variable).ok_or("the grid method didn't settle on an answer.")?;
    let fine = grid_solve(p, a, b, 61, variable).ok_or("the grid method didn't settle on an answer.")?;
    // The trapezoid rule's error falls with the square of the step: combining the two grids
    // cancels most of it.
    let lines: Vec<String> = (0..=10)
        .map(|i| {
            let (c, fv) = (coarse[i * 3], fine[i * 6]);
            let x = a + (b - a) * i as f64 / 10.0;
            format!("{f}({}) ≈ {}", figures(x), figures((4.0 * fv - c) / 3.0))
        })
        .collect();
    Ok(vec![format!("Numerical (worked out on a grid from {} to {}): {}.", figures(a), figures(b), lines.join(", "))])
}

/// The integral equation on `m` evenly spaced points, by the trapezoid rule and Newton's method.
fn grid_solve(p: &Problem, a: f64, b: f64, m: usize, variable: bool) -> Option<Vec<f64>> {
    let v = p.u.v.clone();
    let h = (b - a) / (m - 1) as f64;
    let xs: Vec<f64> = (0..m).map(|i| a + h * i as f64).collect();
    let f0v = p.fv(0);
    let residual = |g: &[f64]| -> Option<Vec<f64>> {
        let mut r = vec![0.0; m];
        for i in 0..m {
            let mut ivals = vec![];
            for it in &p.ints {
                let f0t = p.f(0, &it.t);
                let last = if variable { i } else { m - 1 };
                let mut s = 0.0;
                for k in 0..=last {
                    if last == 0 {
                        break;
                    }
                    let w = if k == 0 || k == last { h / 2.0 } else { h };
                    let env = |name: &str| -> Option<C> {
                        if name == v {
                            Some(C::new(xs[i], 0.0))
                        } else if name == it.t {
                            Some(C::new(xs[k], 0.0))
                        } else if name == f0t {
                            Some(C::new(g[k], 0.0))
                        } else {
                            None
                        }
                    };
                    s += w * it.body.eval(&env)?.re;
                }
                ivals.push(s);
            }
            let env = |name: &str| -> Option<C> {
                if name == v {
                    Some(C::new(xs[i], 0.0))
                } else if name == f0v {
                    Some(C::new(g[i], 0.0))
                } else {
                    name.strip_prefix("I__").and_then(|j| j.parse::<usize>().ok()).and_then(|j| ivals.get(j)).map(|x| C::new(*x, 0.0))
                }
            };
            r[i] = p.phi.eval(&env)?.re;
        }
        Some(r)
    };
    let mut g = vec![0.0; m];
    for _ in 0..40 {
        let r = residual(&g)?;
        let size = r.iter().map(|x| x.abs()).fold(0.0, f64::max);
        if size < 1e-11 {
            return Some(g);
        }
        let mut jac = vec![vec![0.0; m]; m];
        for k in 0..m {
            let eps = 1e-7 * (1.0 + g[k].abs());
            let mut gk = g.clone();
            gk[k] += eps;
            let rk = residual(&gk)?;
            for i in 0..m {
                jac[i][k] = (rk[i] - r[i]) / eps;
            }
        }
        let step = gauss(jac, r.iter().map(|x| -x).collect())?;
        let biggest = step.iter().map(|x| x.abs()).fold(0.0, f64::max);
        for k in 0..m {
            g[k] += step[k];
        }
        if biggest < 1e-12 {
            return Some(g);
        }
    }
    let r = residual(&g)?;
    (r.iter().map(|x| x.abs()).fold(0.0, f64::max) < 1e-8).then_some(g)
}

/// Solves a·x = b by elimination with partial pivoting; None when singular.
fn gauss(mut a: Vec<Vec<f64>>, mut b: Vec<f64>) -> Option<Vec<f64>> {
    let m = b.len();
    for c in 0..m {
        let pivot = (c..m).max_by(|&i, &j| a[i][c].abs().total_cmp(&a[j][c].abs()))?;
        if a[pivot][c].abs() < 1e-13 {
            return None;
        }
        a.swap(c, pivot);
        b.swap(c, pivot);
        for i in c + 1..m {
            let f = a[i][c] / a[c][c];
            if f != 0.0 {
                for k in c..m {
                    a[i][k] -= f * a[c][k];
                }
                b[i] -= f * b[c];
            }
        }
    }
    let mut x = vec![0.0; m];
    for i in (0..m).rev() {
        let s: f64 = (i + 1..m).map(|k| a[i][k] * x[k]).sum();
        x[i] = (b[i] - s) / a[i][i];
    }
    x.iter().all(|v| v.is_finite()).then_some(x)
}

/// A differential equation from its starting values, step by step (fourth-order Runge-Kutta).
fn ode_numeric(p: &Problem, upper: Option<&str>) -> Result<Vec<String>, String> {
    let v = p.u.v.clone();
    let f = p.u.f;
    let order = p.order(&p.phi).ok_or("there's nothing to solve.")?;
    if order == 0 {
        return Err("the equation has no derivatives to follow.".into());
    }
    let at = p.conds.first().map(|c| c.at.clone()).ok_or_else(|| format!("it needs starting values, such as {f}(0) = 1."))?;
    let mut start = vec![None; order];
    for c in &p.conds {
        if c.at == at && c.k < order {
            start[c.k] = c.value.value().map(|x| x.re);
        }
    }
    let start: Vec<f64> = start.into_iter().collect::<Option<_>>().ok_or_else(|| {
        let need: Vec<String> = (0..order).map(|k| format!("{f}{}({})", "'".repeat(k), at)).collect();
        format!("it needs {} all given at one point.", need.join(", "))
    })?;
    let top = solve_one(&p.phi, &p.fv(order)).ok().and_then(|s| s.exact.into_iter().next()).ok_or("the highest derivative couldn't be written on its own.")?;
    let a = at.value().map(|c| c.re).ok_or("the starting point isn't a number.")?;
    let b = bound(upper).unwrap_or(a + 1.0);
    let rhs = |x: f64, y: &[f64]| -> Option<Vec<f64>> {
        let env = |name: &str| -> Option<C> {
            if name == v {
                return Some(C::new(x, 0.0));
            }
            (0..order).find(|&k| name == p.fv(k)).map(|k| C::new(y[k], 0.0))
        };
        let top_v = top.eval(&env)?.re;
        let mut d: Vec<f64> = y[1..].to_vec();
        d.push(top_v);
        Some(d)
    };
    let steps = 2000;
    let h = (b - a) / steps as f64;
    let mut y = start;
    let mut x = a;
    let mut lines = vec![format!("{f}({}) ≈ {}", figures(a), figures(y[0]))];
    for s in 1..=steps {
        let k1 = rhs(x, &y).ok_or("the equation has no value along the way.")?;
        let y2: Vec<f64> = y.iter().zip(&k1).map(|(a, k)| a + h / 2.0 * k).collect();
        let k2 = rhs(x + h / 2.0, &y2).ok_or("the equation has no value along the way.")?;
        let y3: Vec<f64> = y.iter().zip(&k2).map(|(a, k)| a + h / 2.0 * k).collect();
        let k3 = rhs(x + h / 2.0, &y3).ok_or("the equation has no value along the way.")?;
        let y4: Vec<f64> = y.iter().zip(&k3).map(|(a, k)| a + h * k).collect();
        let k4 = rhs(x + h, &y4).ok_or("the equation has no value along the way.")?;
        for i in 0..order {
            y[i] += h / 6.0 * (k1[i] + 2.0 * k2[i] + 2.0 * k3[i] + k4[i]);
        }
        x = a + h * s as f64;
        if !y.iter().all(|v| v.is_finite()) {
            return Err(format!("{f} grows without bound before {}.", figures(b)));
        }
        if s % (steps / 10) == 0 {
            lines.push(format!("{f}({}) ≈ {}", figures(x), figures(y[0])));
        }
    }
    Ok(vec![format!("Numerical (step by step from {} to {}): {}.", figures(a), figures(b), lines.join(", "))])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(raw: &str) -> String {
        let u = unknown(raw).unwrap_or_else(|| panic!("{raw} is for a function"));
        solve(raw, &u, None).0
    }

    fn result(raw: &str) -> String {
        let out = run(raw);
        out.lines().find(|l| l.starts_with("Result:")).unwrap_or_else(|| panic!("{out}")).to_string()
    }

    #[test]
    fn what_counts_as_an_equation_for_a_function() {
        assert_eq!(unknown(r"G(x) = 1 + \int_0^x t \, G(t) \, dt"), Some(Unknown { f: 'G', v: "x".into() }));
        assert_eq!(unknown("y'' + y = 0"), Some(Unknown { f: 'y', v: "x".into() }));
        assert_eq!(unknown(r"\frac{dy}{dt} = -y"), Some(Unknown { f: 'y', v: "t".into() }));
        assert_eq!(unknown("dy/dx = x*y"), Some(Unknown { f: 'y', v: "x".into() }));
        for not in ["2(x) = 4", "a(b+1) = a", "x^2 = 4", "f(x) = x^2", "sin(x) = cos(x)"] {
            assert_eq!(unknown(not), None, "{not}");
        }
    }

    /// Kind 1: a variable limit.
    #[test]
    fn variable_limits_become_differential_equations() {
        let out = run(r"G(x) = 1 + \int_0^x t \, G(t) \, dt");
        assert!(out.contains("variable limit") && out.contains("Checked"), "{out}");
        let r = result(r"G(x) = 1 + \int_0^x t \, G(t) \, dt");
        assert!(r.contains("e^(x^2/2)") || r.contains("e^((1/2)*x^2)") || r.contains("e^(1/2*x^2)"), "{r}");
        // A convolution kernel needs two steps: G'' = G with G(0) = 1, G'(0) = 0.
        let r = result(r"G(x) = 1 + \int_0^x (x - t) G(t) \, dt");
        assert!(r.contains("e^x") && r.contains("e^(-x)"), "{r}");
        // The first kind: ∫ G = x² gives G = 2x.
        assert_eq!(result(r"\int_0^x G(t) \, dt = x^2"), "Result: G(x) = 2*x");
    }

    /// Kind 2: a kernel that splits.
    #[test]
    fn separable_kernels_become_a_few_numbers() {
        let r = result(r"G(x) = x + \int_0^1 x t \, G(t) \, dt");
        assert_eq!(r, "Result: G(x) = 3*x/2", "{r}");
        let out = run(r"G(x) = x + \lambda \int_0^1 x t \, G(t) \, dt");
        assert!(out.contains("lambda") && out.contains("Checked"), "{out}");
        let r = result(r"G(x) = 1 + \int_0^1 (x + t) G(t) \, dt");
        assert!(r.contains("G(x) ="), "{r}");
    }

    /// Kind 3: first order, linear or separable.
    #[test]
    fn first_order_equations() {
        let r = result("y' = x*y; y(0) = 1");
        assert!(r.contains("e^"), "{r}");
        let out = run("y' + y = x");
        assert!(out.contains("C1") && out.contains("linear"), "{out}");
        let r = result("dy/dx = y^2; y(0) = 1");
        assert!(r.contains("1/(1-x)") || r.contains("-1/(x-1)") || r.contains("(1-x)^(-1)") || r.contains("1/(-x + 1)"), "{r}");
    }

    /// Kind 4: constant coefficients.
    #[test]
    fn constant_coefficient_equations() {
        let out = run("y'' + 3y' + 2y = 0");
        assert!(out.contains("C1") && out.contains("C2") && out.contains("e^(-x)") && out.contains("e^(-2*x)"), "{out}");
        let r = result("y'' + y = 0; y(0) = 0; y'(0) = 1");
        assert_eq!(r, "Result: y(x) = sin(x)");
        // A right side, resonant with a root.
        let out = run("y'' - y = e^x");
        assert!(out.contains("Checked: it satisfies the equation exactly"), "{out}");
        let out = run(r"y'' + 3y' + 2y = \sin x");
        assert!(out.contains("sin(x)") && out.contains("cos(x)") && out.contains("Checked"), "{out}");
        // Letters as coefficients.
        let out = run(r"y'' + \omega^2 y = 0");
        assert!(out.contains("cos(omega*x)") || out.contains("cos(x*omega)"), "{out}");
    }

    /// What none of the four solve is worked out numerically, said as such.
    #[test]
    fn the_rest_is_worked_out_numerically() {
        // G(x) = 1 + ∫₀¹ sin(x·t)·G(t) dt has a kernel that doesn't split.
        let out = run(r"G(x) = 1 + \int_0^1 \frac{1}{2} \sin(x t) G(t) \, dt");
        assert!(out.contains("no exact solution") && out.contains("Numerical") && out.contains("G(0) ≈ 1"), "{out}");
        // A nonlinear differential equation from its starting value: y' = sin(y) + x.
        let out = run(r"y' = \sin(y) + x; y(0) = 1");
        assert!(out.contains("Numerical (step by step from 0 to 1)"), "{out}");
        // A Volterra equation against its exact answer: G = e^(x²/2), so G(1) ≈ 1.64872.
        let p = read(r"G(x) = 1 + \int_0^x t \, G(t) \, dt", &unknown(r"G(x) = 1 + \int_0^x t \, G(t) \, dt").unwrap()).unwrap();
        let lines = numerical(&p, None).unwrap().join(" ");
        assert!(lines.contains("G(1) ≈ 1.6487"), "{lines}");
        // Without starting values there's nothing to step from.
        let out = run(r"y' = \sin(y) + x");
        assert!(out.contains("needs starting values"), "{out}");
    }
}
