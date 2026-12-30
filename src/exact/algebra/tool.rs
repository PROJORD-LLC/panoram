//! The `calculate` tool: the main model hands over an expression or equations (plain or
//! LaTeX, as typed, said or read off the screen) and what to do with them, and gets back how
//! the expression was read, the exact result and a decimal, for it to explain in words.

use super::simplify::{cancel, expand, simplify};
use super::*;
use serde_json::{json, Value};

/// The tool's name. Its description is the open model's (descriptions.rs), [`UNWRITTEN`]
/// until then.
pub const TOOL: &str = "calculate";

/// Until the open model's description is approved (projord-ai `python -m describe calculate`,
/// kept in descriptions/), the tool goes with this mark: descriptions steer the model, so they
/// aren't written here.
pub const UNWRITTEN: &str = "(description not written yet)";

pub const ACTIONS: [&str; 12] = ["evaluate", "simplify", "expand", "factor", "solve", "derivative", "integral", "limit", "sum", "product", "convert", "read_aloud"];

/// The tool's inputs, kept to names, types and limits: words describing them steer the model.
pub fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "expression": { "type": "string" },
            "action": { "type": "string", "enum": ACTIONS },
            "variables": { "type": "array", "items": { "type": "string" } },
            "lower": { "type": "string" },
            "upper": { "type": "string" },
            "at": { "type": "string" },
            "side": { "type": "string", "enum": ["both", "left", "right"] },
            "order": { "type": "integer", "minimum": 1, "maximum": 20 },
            "digits": { "type": "integer", "minimum": 1, "maximum": 1000 },
            "from": { "type": "string" },
            "to": { "type": "string" }
        },
        "required": ["expression"]
    })
}

/// The name of a function an equation is for: one letter used as a function, F(x), at least twice
/// with different arguments (G(x) and G(t)), in a text with an "=".
fn unknown_function(plain: &str) -> Option<char> {
    if !plain.contains('=') {
        return None;
    }
    let c: Vec<char> = plain.chars().collect();
    let mut seen: Vec<(char, String)> = vec![];
    for i in 0..c.len() {
        let alone = i == 0 || !c[i - 1].is_alphanumeric() && c[i - 1] != '_';
        if !(alone && c[i].is_ascii_alphabetic() && c.get(i + 1) == Some(&'(')) || matches!(c[i], 'e' | 'i') {
            continue;
        }
        let close = c[i + 2..].iter().position(|&x| x == ')').map(|k| i + 2 + k)?;
        let arg: String = c[i + 2..close].iter().collect::<String>().replace(' ', "");
        if arg.chars().count() == 1 && arg.chars().all(|x| x.is_ascii_alphabetic()) {
            seen.push((c[i], arg));
        }
    }
    seen.iter().find(|(f, a)| seen.iter().any(|(g, b)| g == f && b != a)).map(|(f, _)| *f)
}

/// Splits at `sep` outside brackets.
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

fn parse_piece(s: &str) -> Result<E, String> {
    parse::parse(s)
}

fn shortest(cands: Vec<E>) -> E {
    cands.into_iter().min_by_key(|c| c.to_string().chars().count()).unwrap_or(E::Undef)
}

/// The simplest form of `e` among simplified, multiplied out and cancelled.
pub fn simplest(e: &E) -> E {
    let s = simplify(e);
    if s.has_undef() {
        return E::Undef;
    }
    let ex = simplify(&expand(&s));
    let c = cancel(&s);
    shortest(vec![s, ex, c])
}

/// Carries out a call. Ok is the result for the model; Err an error to send back as one.
pub fn run(input: &Value) -> Result<String, String> {
    run_shown(input).map(|(text, _)| text)
}

/// [`run`], and the formula with its result as LaTeX for the maths widget ("left = result"),
/// when the call worked out one value.
pub fn run_shown(input: &Value) -> Result<(String, Option<String>), String> {
    let text = input.get("expression").and_then(Value::as_str).unwrap_or("").trim().to_string();
    if text.is_empty() {
        return Err("Give the expression to work out.".into());
    }
    let s = |k: &str| input.get(k).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
    // The formula said in words, in Pano's language, for someone who asked to hear it. Nothing
    // is worked out, so a formula the engine can't read is still said.
    if s("action").as_deref() == Some("read_aloud") {
        let latex = if latex::looks_like(&text) || text.contains('=') {
            text.trim_matches('$').trim().to_string()
        } else {
            parse::parse(&text).map(|e| tex::tex(&e)).unwrap_or_else(|_| text.clone())
        };
        let words = crate::widgets::maths::speech::say(&latex, crate::lang::current().code);
        return Ok((format!("Read aloud: {words}"), Some(latex)));
    }
    let digits = input.get("digits").and_then(Value::as_u64).unwrap_or(15).clamp(1, 1000) as usize;
    let plain = if latex::looks_like(&text) { latex::to_plain(&text)? } else { text.clone() };
    // An equation whose unknown is a function, G(x) on one side and G(t) under an integral:
    // the engine works out numbers and expressions, so it says it found no exact solution
    // rather than read G(x) as G times x.
    if let Some(f) = unknown_function(&plain) {
        let shown = latex::looks_like(&text).then(|| text.trim_matches('$').trim().to_string());
        return Ok((format!("Read as: an equation for an unknown function {f}.\nResult: no exact solution was found; this works out numbers and expressions, not unknown functions."), shown));
    }
    let pieces = split_top(&plain, &[';', '\n']);
    let mut exprs = vec![];
    let mut equations = false;
    for p in &pieces {
        let sides = split_top(p, &['=']);
        match sides.len() {
            1 => exprs.push(parse_piece(&sides[0])?),
            2 => {
                equations = true;
                exprs.push(sub(parse_piece(&sides[0])?, parse_piece(&sides[1])?));
            }
            _ => return Err("An equation can have only one \"=\".".into()),
        }
    }
    let action = s("action").unwrap_or_else(|| if equations { "solve".into() } else { "evaluate".into() });
    if !ACTIONS.contains(&action.as_str()) {
        return Err(format!("Unknown action \"{action}\": {}.", ACTIONS.join(", ")));
    }
    // γ in a value to work out, with nothing else unknown, is Euler's constant, as maths writes it.
    let mut notes = vec![];
    if matches!(action.as_str(), "evaluate" | "simplify") && !equations {
        let mut free = BTreeSet::new();
        exprs.iter().for_each(|e| e.symbols(&mut free));
        if free.len() == 1 && free.contains("gamma") {
            exprs = exprs.iter().map(|e| e.subst("gamma", &sym("euler_gamma"))).collect();
            notes.push("γ was read as Euler's constant, 0.5772156649...".to_string());
        }
    }
    let read: Vec<String> = pieces
        .iter()
        .zip(&exprs)
        .map(|(p, e)| {
            let sides = split_top(p, &['=']);
            if sides.len() == 2 {
                format!("{} = {}", parse_piece(&sides[0]).map(|x| x.to_string()).unwrap_or_default(), parse_piece(&sides[1]).map(|x| x.to_string()).unwrap_or_default())
            } else {
                e.to_string()
            }
        })
        .collect();
    let mut out = vec![format!("Read as: {}", read.join("; "))];
    out.extend(notes);
    let named: Vec<String> = match input.get("variables").and_then(Value::as_array) {
        Some(v) => v.iter().filter_map(Value::as_str).map(str::to_string).collect(),
        None => vec![],
    };
    let first = exprs[0].clone();
    let var = || main_var(&first, named.first().map(String::as_str));
    let bound = |k: &str| -> Result<Option<E>, String> { s(k).map(|v| parse::parse(&v)).transpose() };
    let result: E = match action.as_str() {
        "evaluate" | "simplify" => {
            if exprs.len() > 1 || equations {
                return solve_out(&exprs, &named, digits, out).map(|t| (t, None));
            }
            simplest(&first)
        }
        "expand" => simplify(&expand(&first)),
        "factor" => factor(&first),
        "solve" => return solve_out(&exprs, &named, digits, out).map(|t| (t, None)),
        "derivative" => {
            let v = var().ok_or("There's no variable to differentiate by.")?;
            let k = input.get("order").and_then(Value::as_i64).unwrap_or(1).clamp(1, 20);
            simplest(&calculus::call("diff", &[first.clone(), sym(&v), n(k)]))
        }
        "integral" => {
            let v = var().ok_or("There's no variable to integrate by.")?;
            match (bound("lower")?, bound("upper")?) {
                (Some(a), Some(b)) => calculus::call("integrate", &[first.clone(), sym(&v), a, b]),
                (None, None) => match calculus::integrate(&first, &v) {
                    Some(f) => {
                        out.push(format!("Result: {} + C", simplest(&f)));
                        return Ok((out.join("\n"), None));
                    }
                    None => return Err("No closed form was found for this integral; give lower and upper limits for its value as a decimal.".into()),
                },
                _ => return Err("Give both limits, lower and upper, or neither.".into()),
            }
        }
        "limit" => {
            let v = var().ok_or("There's no variable for the limit.")?;
            let at = bound("at")?.ok_or("Give the point the limit approaches in \"at\".")?;
            let side = match s("side").as_deref() {
                Some("left") => -1,
                Some("right") => 1,
                _ => 0,
            };
            calculus::limit(&first, &v, &simplify(&at), side)
        }
        "sum" | "product" => {
            let v = named.first().cloned().or_else(|| ["n", "k", "i", "j"].iter().find(|c| first.has(c)).map(|c| c.to_string())).or_else(var).ok_or("There's no variable to sum over.")?;
            let a = bound("lower")?.ok_or("Give where it starts in \"lower\".")?;
            let b = bound("upper")?.ok_or("Give where it ends in \"upper\" (oo for infinity).")?;
            let f = if action == "sum" { "sum" } else { "product" };
            calculus::call(f, &[first.clone(), sym(&v), simplify(&a), simplify(&b)])
        }
        "convert" => return convert(&first, s("from"), s("to"), out).map(|t| (t, None)),
        _ => unreachable!(),
    };
    out.extend(describe(&result, digits));
    // What the widget shows: the formula as it was written (else as read), and its result.
    let as_written = if latex::looks_like(&text) && matches!(action.as_str(), "evaluate" | "simplify" | "expand" | "factor") {
        text.trim().trim_matches('$').trim().to_string()
    } else {
        let v = || var().map(|x| sym(&x)).unwrap_or_else(|| sym("x"));
        match action.as_str() {
            "derivative" => format!(r"\frac{{d}}{{d{}}}\left({}\right)", tex::tex(&v()), tex::tex(&first)),
            "limit" => format!(r"\lim_{{{} \to {}}} {}", tex::tex(&v()), bound("at").ok().flatten().map(|a| tex::tex(&a)).unwrap_or_default(), tex::tex(&first)),
            "integral" => format!(r"\int_{{{}}}^{{{}}} {} \, d{}", bound("lower").ok().flatten().map(|a| tex::tex(&a)).unwrap_or_default(), bound("upper").ok().flatten().map(|a| tex::tex(&a)).unwrap_or_default(), tex::tex(&first), tex::tex(&v())),
            _ => tex::tex(&first),
        }
    };
    let shown = match &result {
        _ if result.has_undef() => None,
        E::Fun(f, _) if f == "approx" => Some(format!("{as_written} {}", tex::tex(&result))),
        E::Fun(f, a) if f == "diverges" && a.is_empty() => Some(format!(r"{as_written} \text{{ diverges}}")),
        E::Fun(f, _) if matches!(f.as_str(), "one_sided" | "values") => None,
        _ => Some(format!("{as_written} = {}", tex::tex(&result))),
    };
    Ok((out.join("\n"), shown))
}

/// "Result:" and "Decimal:" lines, with a note for what was found numerically.
fn describe(result: &E, digits: usize) -> Vec<String> {
    let mut out = vec![];
    if result.has_undef() {
        out.push("Result: undefined (it divides by zero or has no value there).".into());
        return out;
    }
    match result {
        E::Fun(f, a) if f == "diverges" && a.is_empty() => {
            out.push("Result: it diverges (no finite value).".into());
            return out;
        }
        E::Fun(f, a) if f == "one_sided" && a.len() == 2 => {
            out.push(format!("Result: no limit; from the left it's {}, from the right {}.", show_value(&a[0]), show_value(&a[1])));
            return out;
        }
        E::Fun(f, _) if f == "values" => {
            out.push(format!("Result: {}", result.to_string().trim_start_matches("values(").trim_end_matches(')')));
            return out;
        }
        _ => {}
    }
    let open = |e: &E| matches!(e, E::Fun(f, _) if calculus::BINDS.contains(&f.as_str()));
    if open(result) {
        out.push(format!("Result: no closed form was found ({result})."));
        if let Some(d) = digits::decimal(result, digits) {
            out.push(format!("Decimal: ≈ {d} (numerical)"));
        }
        return out;
    }
    let shown = show_value(result);
    out.push(format!("Result: {shown}"));
    let is_plain = matches!(result, E::Num(v) if v.is_integer()) || matches!(result, E::Fun(f, _) if f == "approx");
    if !is_plain && result.vars().is_empty() {
        if let Some(d) = digits::decimal(result, digits) {
            if d != shown {
                out.push(format!("Decimal: {d}"));
            }
        }
    }
    if matches!(result, E::Fun(f, _) if f == "approx") {
        out.push("(Worked out numerically.)".into());
    }
    out
}

fn show_value(e: &E) -> String {
    match e {
        E::Fun(f, _) if f == "approx" => digits::decimal(e, 15).unwrap_or_else(|| e.to_string()),
        _ => e.to_string(),
    }
}

fn solve_out(exprs: &[E], named: &[String], digits: usize, mut out: Vec<String>) -> Result<String, String> {
    let mut vars: Vec<String> = named.to_vec();
    if vars.is_empty() {
        let mut all = std::collections::BTreeSet::new();
        for e in exprs {
            e.symbols(&mut all);
        }
        vars = all.into_iter().collect();
        if exprs.len() == 1 && vars.len() > 1 {
            vars = vec![main_var(&exprs[0], None).unwrap_or_default()];
        }
    }
    if vars.is_empty() {
        let e = simplify(&exprs[0]);
        out.push(if simplify::is_zero(&e) { "Result: true for every value.".into() } else { "Result: false; there's nothing to solve for.".into() });
        return Ok(out.join("\n"));
    }
    let value = |e: &E| -> String {
        let shown = show_value(e);
        match digits::decimal(e, digits) {
            Some(d) if e.vars().is_empty() && d != shown && !matches!(e, E::Num(v) if v.is_integer()) && !matches!(e, E::Fun(f, _) if f == "approx") => format!("{shown} (≈ {})", d.trim_start_matches("≈ ")),
            _ => shown,
        }
    };
    if exprs.len() == 1 && vars.len() == 1 {
        let x = &vars[0];
        let sols = solve::solve_one(&exprs[0], x)?;
        let mut lines: Vec<String> = sols.exact.iter().map(|r| format!("{x} = {}", value(r))).collect();
        lines.extend(sols.approx.iter().map(|c| format!("{x} ≈ {}", digits::decimal(&digits::complex_e(*c), 15).unwrap_or_default())));
        if lines.is_empty() {
            out.push("Result: no solution.".into());
        } else {
            out.push(format!("Solutions: {}", lines.join("; ")));
        }
        out.extend(sols.notes);
        return Ok(out.join("\n"));
    }
    let (sols, notes) = solve::solve_system(exprs, &vars)?;
    if sols.is_empty() {
        out.push("Result: no solution.".into());
    }
    for (i, a) in sols.iter().enumerate() {
        let line = a
            .iter()
            .map(|(v, e)| if v == "free" { format!("({e} can be anything)") } else { format!("{v} = {}", value(e)) })
            .collect::<Vec<_>>()
            .join(", ");
        out.push(if sols.len() > 1 { format!("Solution {}: {line}", i + 1) } else { format!("Solution: {line}") });
    }
    out.extend(notes);
    Ok(out.join("\n"))
}

/// Factored over the rationals; for several variables, the common factor taken out.
pub fn factor(e: &E) -> E {
    let e = simplify(&expand(e));
    let vars = e.vars();
    if vars.len() == 1 {
        let x = vars.iter().next().cloned().unwrap_or_default();
        if let Some(p) = poly::to_poly(&e, &x) {
            return poly::factored(&p, &x);
        }
    }
    // Several variables: try each as the main one with the rest as numbers would need more;
    // take out what every term shares.
    let terms = match &e {
        E::Add(v) => v.clone(),
        _ => return e,
    };
    let mut common: Option<std::collections::BTreeMap<E, Q>> = None;
    let mut coef_gcd: Option<Q> = None;
    for t in &terms {
        let (c, rest) = simplify::split_coef(t);
        coef_gcd = Some(match coef_gcd {
            None => c.abs_q(),
            Some(g) => gcd_q(&g, &c),
        });
        let mut powers = std::collections::BTreeMap::new();
        for f in match rest {
            E::Mul(v) => v,
            r => vec![r],
        } {
            match f {
                E::Pow(b, x) if x.num().is_some_and(|k| k.is_integer() && *k > q(0)) => {
                    powers.insert(*b, x.num().cloned().unwrap_or_else(|| q(1)));
                }
                E::Num(_) => {}
                f => {
                    powers.insert(f, q(1));
                }
            }
        }
        common = Some(match common {
            None => powers,
            Some(c) => c.into_iter().filter_map(|(b, k)| powers.get(&b).map(|k2| (b, if *k2 < k { k2.clone() } else { k }))).collect(),
        });
    }
    let g = coef_gcd.unwrap_or_else(|| q(1));
    let mut shared: Vec<E> = vec![E::Num(g)];
    for (b, k) in common.unwrap_or_default() {
        shared.push(simplify(&pow(b, E::Num(k))));
    }
    let s = simplify(&mul(shared));
    if s.is_one() {
        return e;
    }
    let inner = simplify(&expand(&div(e.clone(), s.clone())));
    E::Mul(vec![s, inner])
}

trait AbsQ {
    fn abs_q(&self) -> Q;
}

impl AbsQ for Q {
    fn abs_q(&self) -> Q {
        if *self < q(0) {
            -self.clone()
        } else {
            self.clone()
        }
    }
}

fn gcd_q(a: &Q, b: &Q) -> Q {
    use num_integer::Integer;
    Q::new(a.numer().gcd(b.numer()), a.denom().lcm(b.denom()))
}

fn convert(e: &E, from: Option<String>, to: Option<String>, mut out: Vec<String>) -> Result<String, String> {
    let (from, to) = (from.ok_or("Give the unit to convert from in \"from\".")?, to.ok_or("Give the unit to convert to in \"to\".")?);
    let (a, b) = super::super::units::pair(&from.to_lowercase(), &to.to_lowercase()).ok_or_else(|| format!("Can't convert {from} to {to}: the units are unknown or measure different things."))?;
    let v = simplify(e).value().filter(|c| c.im == 0.0).ok_or("The amount to convert must be a number.")?.re;
    let r = super::super::units::convert(v, a, b);
    let d = digits::decimal(&digits::complex_e(C::new(r, 0.0)), 15).unwrap_or_else(|| r.to_string());
    out.push(format!("Result: {} {from} = {d} {to}", digits::decimal(&digits::complex_e(C::new(v, 0.0)), 15).unwrap_or_default()));
    Ok(out.join("\n"))
}
