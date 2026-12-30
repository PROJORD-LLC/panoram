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
    // ± is two values: each worked out.
    // \pm and \mp, not the start of \pmod or \mpmath-like names.
    let sign_cmd = regex::Regex::new(r"\\(pm|mp)([^a-zA-Z]|$)").ok();
    let has = |c: &str| sign_cmd.as_ref().is_some_and(|r| r.captures_iter(&text).any(|m| &m[1] == c));
    if text.contains(['±', '∓']) || has("pm") || has("mp") {
        let flip = text.contains('∓') || has("mp");
        let mut out = vec!["Read as: two cases, one for each sign of ±.".to_string()];
        for (label, sign) in [("+", '+'), ("−", '-')] {
            let s = if flip { if sign == '+' { '-' } else { '+' } } else { sign };
            let one = sign_cmd.as_ref().map(|r| r.replace_all(&text, |m: &regex::Captures| format!("{s}{}", &m[2])).to_string()).unwrap_or_else(|| text.clone()).replace(['±', '∓'], &s.to_string());
            let mut input = input.clone();
            input["expression"] = json!(one);
            match run_shown(&input) {
                Ok((t, _)) => out.push(format!("With {label}: {}", t.lines().filter(|l| !l.starts_with("Read as:")).collect::<Vec<_>>().join(" "))),
                Err(e) => out.push(format!("With {label}: {e}")),
            }
        }
        return Ok((out.join("\n"), None));
    }
    if let Some(r) = congruence(&text) {
        return r;
    }
    // An equation for an unknown function (G(x) and G(t) under an integral, y'' + y = 0):
    // solved as one, never with G(x) read as G times x (functional.rs).
    if let Some(u) = functional::unknown(&text) {
        return Ok(functional::solve(&text, &u, s("upper").as_deref()));
    }
    let digits = input.get("digits").and_then(Value::as_u64).unwrap_or(15).clamp(1, 1000) as usize;
    let plain = if latex::looks_like(&text) { latex::to_plain(&text)? } else { text.clone() };
    // "F = ma, m = 2, a = 3": equations side by side are a system.
    let pieces: Vec<String> = split_top(&plain, &[';', '\n'])
        .into_iter()
        .flat_map(|p| {
            let parts = split_top(&p, &[',']);
            if parts.len() > 1 && parts.iter().all(|q| q.contains('=')) {
                parts
            } else {
                vec![p]
            }
        })
        .collect();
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
    // One equation that holds whatever its letters are (ζ(s) = Σ 1/n^s, ζ(2) = π²/6): true, and
    // for a sum that became ζ, only where the sum adds up.
    if equations && exprs.len() == 1 && matches!(action.as_str(), "solve" | "evaluate" | "simplify") && simplify::is_zero(&simplify(&exprs[0])) {
        let sides = split_top(&pieces[0], &['=']);
        let mut letters: Vec<String> = vec![];
        if plain.contains("sum") {
            for e in sides.iter().filter_map(|p| parse_piece(p).ok()) {
                for s in zeta_letters(&simplify(&e)) {
                    if !letters.contains(&s) {
                        letters.push(s);
                    }
                }
            }
        }
        let written = if latex::looks_like(&text) {
            text.trim().trim_matches('$').trim().to_string()
        } else {
            sides.iter().filter_map(|p| parse_piece(p).ok()).map(|e| tex::tex(&e)).collect::<Vec<_>>().join(" = ")
        };
        let (line, mark) = match letters.as_slice() {
            [] if exprs[0].vars().is_empty() => ("Result: true.".to_string(), r"\text{true}".to_string()),
            [] => ("Result: true for every value.".to_string(), r"\text{true}".to_string()),
            ls => (
                format!("Result: true wherever the sum adds up: {}.", ls.iter().map(|s| format!("{s} > 1 (the real part of {s}, for a complex {s})")).collect::<Vec<_>>().join(" and ")),
                format!(r"\text{{true for }} {}", ls.iter().map(|s| parse::parse(s).map(|e| format!("{} > 1", tex::tex(&e))).unwrap_or_default()).collect::<Vec<_>>().join(r",\; ")),
            ),
        };
        out.push(line);
        return Ok((out.join("\n"), Some(format!(r"{written} \quad {mark}"))));
    }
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
    // A decimal matched to a constant (π⁴/15) is said as such, and as not proved.
    let (result, guessed) = unwrap_recognised(&result);
    let result = if guessed { simplify(&result) } else { result };
    out.extend(describe(&result, digits));
    if guessed {
        out.push("(Found numerically and matched to this exact form to 10 digits; not proved.)".into());
    }
    // A power series in a letter holds only inside its radius: ln(1 ± X) and arctan X for |X| ≤ 1.
    if first.to_string().contains("sum(") && first.to_string().contains("oo") {
        let shown = result.to_string();
        for (start, end) in [("ln(1 + ", ")"), ("ln(1 - ", ")"), ("ln(-", " + 1)"), ("atan(", ")")] {
            if let Some(at) = shown.find(start) {
                let inner: String = shown[at + start.len()..].split(end).next().unwrap_or("").to_string();
                if inner.chars().any(char::is_alphabetic) {
                    out.push(format!("This holds where the series converges: |{inner}| < 1."));
                    break;
                }
            }
        }
    }
    // Σ 1/n^s is ζ(s) only where it adds up.
    if first.to_string().contains("sum(") {
        for s in zeta_letters(&result) {
            out.push(format!("The sum adds up only for {s} > 1 (the real part of {s}, for a complex {s}); it diverges otherwise."));
        }
    }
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
    // A value the engine keeps as it is (ζ(3)) shows its decimal rather than itself again; one
    // with ζ in it shows both.
    let decimal = || {
        // Below rounding error (ζ at one of its zeros) is 0.
        if result.vars().is_empty() && result.value().is_some_and(|v| v.norm() < 1e-12) {
            return Some("0".to_string());
        }
        digits::decimal(&result, 15).filter(|_| result.vars().is_empty()).map(|d| d.trim_start_matches("≈ ").trim_end_matches('…').replace("*i", r"\,i"))
    };
    let kept = result == simplify(&first) && !matches!(result, E::Num(_)) && !first.to_string().contains("sum(");
    let shown = match &result {
        _ if result.has_undef() => None,
        _ if guessed => Some(format!(r"{as_written} \approx {}", tex::tex(&result))),
        _ if kept && decimal().is_some() => decimal().map(|d| format!(r"{as_written} \approx {d}")),
        _ if zeta_in(&result) && decimal().is_some() => decimal().map(|d| format!(r"{as_written} = {} \approx {d}", tex::tex(&result))),
        E::Fun(f, _) if f == "approx" => Some(format!("{as_written} {}", tex::tex(&result))),
        E::Fun(f, a) if f == "diverges" && a.is_empty() => Some(format!(r"{as_written} \text{{ diverges}}")),
        E::Fun(f, _) if matches!(f.as_str(), "one_sided" | "values") => None,
        _ => Some(format!("{as_written} = {}", tex::tex(&result))),
    };
    Ok((out.join("\n"), shown))
}

/// `e` without the marks of a recognised constant, and whether there were any.
fn unwrap_recognised(e: &E) -> (E, bool) {
    match e {
        E::Fun(f, a) if f == "recognised" && a.len() == 1 => (unwrap_recognised(&a[0]).0, true),
        E::Fun(f, a) => {
            let parts: Vec<(E, bool)> = a.iter().map(unwrap_recognised).collect();
            (E::Fun(f.clone(), parts.iter().map(|p| p.0.clone()).collect()), parts.iter().any(|p| p.1))
        }
        E::Add(a) | E::Mul(a) => {
            let parts: Vec<(E, bool)> = a.iter().map(unwrap_recognised).collect();
            let v = parts.iter().map(|p| p.0.clone()).collect();
            (if matches!(e, E::Add(_)) { E::Add(v) } else { E::Mul(v) }, parts.iter().any(|p| p.1))
        }
        E::Pow(b, p) => {
            let (b, x) = unwrap_recognised(b);
            let (p, y) = unwrap_recognised(p);
            (E::Pow(Box::new(b), Box::new(p)), x || y)
        }
        other => (other.clone(), false),
    }
}

/// x ≡ a (mod n): every solution from 0 to n - 1, tried one by one.
fn congruence(text: &str) -> Option<Result<(String, Option<String>), String>> {
    let re = regex::Regex::new(r"^(?s)(.*?)(?:\\equiv|≡)(.*?)\\?\(?\s*(?:\\pmod|\\bmod|\\mod|mod)\s*\{?\s*(\d+)\s*\}?\s*\)?\s*\.?$").ok()?;
    let c = re.captures(text.trim().trim_matches('$'))?;
    let m: i64 = c[3].parse().ok()?;
    let parsed = parse::parse(c[1].trim()).and_then(|l| Ok((l, parse::parse(c[2].trim().trim_end_matches(['(', '\\']).trim())?)));
    let (l, r) = match parsed {
        Ok(v) => v,
        Err(e) => return Some(Err(e)),
    };
    if !(1..=1_000_000).contains(&m) {
        return Some(Err("The modulus has to be a whole number from 1 to 1,000,000.".into()));
    }
    let d = simplify(&sub(l, r));
    let vars: Vec<String> = d.vars().into_iter().collect();
    let [x] = vars.as_slice() else {
        return Some(Err("A congruence needs exactly one unknown.".into()));
    };
    let mut sols = vec![];
    for i in 0..m {
        let v = simplify(&d.subst(x, &n(i)));
        let Some(v) = v.num().filter(|v| v.is_integer()).map(|v| v.to_integer()) else {
            return Some(Err("A congruence needs whole-number values.".into()));
        };
        if (v % m).is_zero() {
            sols.push(i);
        }
    }
    let read = format!("Read as: {} ≡ 0 (mod {m})", d);
    if sols.is_empty() {
        return Some(Ok((format!("{read}\nResult: no solution (mod {m})."), None)));
    }
    let list = sols.iter().map(|s| s.to_string()).collect::<Vec<_>>().join(", ");
    let forms = sols.iter().map(|s| format!("{x} = {m}k + {s}")).collect::<Vec<_>>().join(", ");
    let shown = format!(r"{} \;\Rightarrow\; {x} \equiv {} \pmod{{{m}}}", text.trim().trim_matches('$'), list);
    Some(Ok((format!("{read}\nSolutions: {x} ≡ {list} (mod {m}); that is {forms}, for any whole number k."), Some(shown))))
}

/// Whether ζ appears in `e`.
fn zeta_in(e: &E) -> bool {
    e.to_string().contains("zeta(")
}

/// What ζ is taken at in `e`, where that has a letter in it.
fn zeta_letters(e: &E) -> Vec<String> {
    let mut out = vec![];
    fn walk(e: &E, out: &mut Vec<String>) {
        match e {
            E::Fun(f, a) if f == "zeta" && a.len() == 1 && !a[0].vars().is_empty() => {
                let s = a[0].to_string();
                if !out.contains(&s) {
                    out.push(s);
                }
            }
            E::Fun(_, a) | E::Add(a) | E::Mul(a) => a.iter().for_each(|x| walk(x, out)),
            E::Pow(b, p) => {
                walk(b, out);
                walk(p, out);
            }
            _ => {}
        }
    }
    walk(e, &mut out);
    out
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
