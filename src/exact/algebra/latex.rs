//! LaTeX, as pages, PDFs and the maths reader write it, turned into the plain form the parser
//! reads: `\frac{a}{b}` is `((a)/(b))`, `\int_0^1 x^2\,dx` is `integrate((x^2),x,0,1)`,
//! `\sum_{n=1}^{10} n` is `sum((n),n,1,10)`, `\lim_{x\to 0}` a limit, matrices become
//! `[[a,b],[c,d]]` (a vmatrix its determinant), and spacing and sizing commands go.

/// A piece of LaTeX: a command, a {group} or one character (the maths widget reads these too).
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum T {
    Cmd(String),
    Group(Vec<T>),
    Ch(char),
}

/// Whether the text is LaTeX rather than plain maths.
pub fn looks_like(s: &str) -> bool {
    s.contains('\\') || s.contains("^{") || s.contains("_{") || s.trim_start().starts_with('$')
}

/// The pieces of LaTeX, without the $ or \[ \] around it.
pub(crate) fn tokens(s: &str) -> Vec<T> {
    let s = s.trim().trim_matches('$').trim();
    let s = s.strip_prefix("\\[").and_then(|r| r.strip_suffix("\\]")).unwrap_or(s);
    let s = s.strip_prefix("\\(").and_then(|r| r.strip_suffix("\\)")).unwrap_or(s);
    let chars: Vec<char> = s.chars().collect();
    let mut at = 0;
    seq(&chars, &mut at)
}

pub fn to_plain(s: &str) -> Result<String, String> {
    let items = tokens(s);
    let out = emit(&items)?;
    // A trailing full stop or comma ends a sentence, not the maths.
    Ok(out.trim().trim_end_matches(['.', ',']).trim().to_string())
}

fn seq(c: &[char], at: &mut usize) -> Vec<T> {
    let mut out = vec![];
    while *at < c.len() {
        let ch = c[*at];
        match ch {
            '{' => {
                *at += 1;
                out.push(T::Group(seq(c, at)));
            }
            '}' => {
                *at += 1;
                return out;
            }
            '\\' => {
                *at += 1;
                let start = *at;
                while *at < c.len() && c[*at].is_ascii_alphabetic() {
                    *at += 1;
                }
                if *at == start && *at < c.len() {
                    *at += 1;
                }
                let name: String = c[start..*at].iter().collect();
                // \operatorname*{...}: the star changes only where limits go.
                if *at < c.len() && c[*at] == '*' && matches!(name.as_str(), "operatorname" | "mathop") {
                    *at += 1;
                }
                out.push(T::Cmd(name));
            }
            '%' => {
                while *at < c.len() && c[*at] != '\n' {
                    *at += 1;
                }
            }
            _ => {
                *at += 1;
                out.push(T::Ch(ch));
            }
        }
    }
    out
}

/// Letters of a group joined: `{ l i m }` is "lim".
fn word(t: &T) -> String {
    match t {
        T::Group(v) => v.iter().map(word).collect(),
        T::Ch(c) if !c.is_whitespace() => c.to_string(),
        T::Cmd(name) if name.len() > 1 => name.clone(),
        _ => String::new(),
    }
}

fn is_space(t: &T) -> bool {
    matches!(t, T::Ch(c) if c.is_whitespace()) || matches!(t, T::Cmd(n) if SPACES.contains(&n.as_str()))
}

const SPACES: &[&str] = &[",", ";", ":", "!", " ", "quad", "qquad", "displaystyle", "textstyle", "scriptstyle", "limits", "nolimits", "left", "right", "big", "Big", "bigg", "Bigg", "bigl", "bigr", "Bigl", "Bigr", "biggl", "biggr", "Biggl", "Biggr", "middle", "thinspace", "enspace"];

const FUNCS: &[&str] = &["sin", "cos", "tan", "sec", "csc", "cot", "arcsin", "arccos", "arctan", "sinh", "cosh", "tanh", "exp", "ln", "log", "det", "max", "min", "gcd", "lim", "arg"];

const GREEK: &[&str] = &["alpha", "beta", "gamma", "delta", "epsilon", "varepsilon", "zeta", "eta", "theta", "vartheta", "iota", "kappa", "lambda", "mu", "nu", "xi", "pi", "rho", "sigma", "tau", "upsilon", "phi", "varphi", "chi", "psi", "omega"];

/// The next argument from `i`: a group, or one token. Spaces before it are skipped.
fn arg(items: &[T], i: &mut usize) -> Option<T> {
    while *i < items.len() && is_space(&items[*i]) {
        *i += 1;
    }
    let t = items.get(*i).cloned();
    *i += 1;
    t
}

fn emit_one(t: &T) -> Result<String, String> {
    emit(std::slice::from_ref(t))
}

fn group_text(t: &T) -> Result<String, String> {
    match t {
        T::Group(v) => emit(v),
        other => emit_one(other),
    }
}

/// Where a term ends: the next "+", "-" or "=" at this level, outside brackets, after something
/// was taken.
fn term_end(items: &[T], from: usize, stop_at_sign: bool) -> usize {
    let mut j = from;
    let mut taken = false;
    let mut depth = 0usize;
    while j < items.len() {
        match &items[j] {
            T::Ch('(' | '[') => {
                depth += 1;
                taken = true;
            }
            // A bracket closing one opened before the term: the term ends with it.
            T::Ch(')' | ']') if depth == 0 => return j,
            T::Ch(')' | ']') => depth -= 1,
            _ if depth > 0 => {}
            T::Ch('=') => return j,
            T::Ch('+') | T::Ch('-') if stop_at_sign && taken => return j,
            t if is_space(t) => {}
            _ => taken = true,
        }
        j += 1;
    }
    j
}

/// Bounds after \int, \sum or \lim: (lower, upper), each optional, in either order.
fn bounds(items: &[T], i: &mut usize) -> (Option<T>, Option<T>) {
    let (mut lo, mut hi) = (None, None);
    loop {
        let mut j = *i;
        while j < items.len() && is_space(&items[j]) {
            j += 1;
        }
        match items.get(j) {
            Some(T::Ch('_')) if lo.is_none() => {
                *i = j + 1;
                lo = arg(items, i);
            }
            Some(T::Ch('^')) if hi.is_none() => {
                *i = j + 1;
                hi = arg(items, i);
            }
            _ => return (lo, hi),
        }
    }
}

fn emit(items: &[T]) -> Result<String, String> {
    let mut out = String::new();
    let mut i = 0;
    while i < items.len() {
        let t = &items[i];
        i += 1;
        match t {
            T::Ch('&') => out.push(' '),
            T::Ch(c) if c.is_whitespace() => {}
            T::Ch('_') => {
                // A subscript names a symbol: c_{1} is c_1.
                let a = arg(items, &mut i).map(|a| word(&a)).unwrap_or_default();
                out.push('_');
                out.push_str(&a);
            }
            T::Ch('^') => {
                let a = arg(items, &mut i).ok_or("A power has nothing after \"^\".")?;
                // 30^\circ is 30 degrees.
                if matches!(&a, T::Cmd(c) if c == "circ") || matches!(&a, T::Group(g) if matches!(g.as_slice(), [T::Cmd(c)] if c == "circ")) {
                    out.push('°');
                    continue;
                }
                out.push_str(&format!("^({})", group_text(&a)?));
            }
            T::Ch('\'') => return Err("A derivative written with a prime (f') needs the function itself; give it as an expression.".into()),
            T::Ch(c) => out.push(*c),
            // {}^{n}P_{k} and {}^{n}C_{k}: permutations and combinations.
            T::Group(v) if v.is_empty() && items.get(i) == Some(&T::Ch('^')) && matches!(items.get(i + 2), Some(T::Ch('P' | 'C'))) && items.get(i + 3) == Some(&T::Ch('_')) => {
                let mut j = i + 1;
                let top = arg(items, &mut j).ok_or("A permutation is missing its top.")?;
                let kind = items[j].clone();
                j += 2;
                let bottom = arg(items, &mut j).ok_or("A permutation is missing its bottom.")?;
                i = j;
                let f = if kind == T::Ch('P') { "permutations" } else { "binomial" };
                out.push_str(&format!("{f}(({}),({}))", group_text(&top)?, group_text(&bottom)?));
            }
            T::Group(v) if derivative_op(v).is_some() => {
                let (k, var) = derivative_op(v).unwrap_or((1, "x".into()));
                let end = term_end(items, i, false);
                let body = emit(&items[i..end])?;
                i = end;
                out.push_str(&format!("diff(({body}),{var},{k})"));
            }
            T::Group(v) => {
                out.push('(');
                out.push_str(&emit(v)?);
                out.push(')');
            }
            T::Cmd(name) => {
                let name = name.as_str();
                match name {
                    n if SPACES.contains(&n) => out.push(' '),
                    // \{1, 2, 3\} is a set.
                    "{" | "lbrace" => out.push_str(" set("),
                    "}" | "rbrace" => out.push(')'),
                    "langle" => out.push('('),
                    "rangle" => out.push(')'),
                    "cup" => out.push('∪'),
                    "cap" => out.push('∩'),
                    "setminus" => out.push('∖'),
                    "lfloor" => out.push_str(" floor("),
                    "lceil" => out.push_str(" ceil("),
                    "rfloor" | "rceil" => out.push(')'),
                    // a mod b; x ≡ a (mod n) is read by the tool before this.
                    "bmod" | "mod" => out.push_str(" mod "),
                    "pmod" => {
                        let a = arg(items, &mut i).ok_or("\\pmod has nothing after it.")?;
                        out.push_str(&format!(" mod ({})", group_text(&a)?));
                    }
                    "binom" | "dbinom" | "tbinom" => {
                        let a = arg(items, &mut i).ok_or("A binomial is missing its top.")?;
                        let b = arg(items, &mut i).ok_or("A binomial is missing its bottom.")?;
                        out.push_str(&format!("binomial(({}),({}))", group_text(&a)?, group_text(&b)?));
                    }
                    "overline" => {
                        let a = arg(items, &mut i).ok_or("A bar has nothing under it.")?;
                        out.push_str(&format!("conj({})", group_text(&a)?));
                    }
                    // \vec{v}, \hat{x}: the letter itself.
                    "vec" | "hat" | "tilde" | "bar" | "dot" | "ddot" => {
                        let a = arg(items, &mut i).ok_or("An accent has nothing under it.")?;
                        out.push_str(&format!(" {} ", group_text(&a)?));
                    }
                    // ∇f, ∇·F, ∇×F and ∇²f.
                    "nabla" => {
                        let mut j = i;
                        while j < items.len() && is_space(&items[j]) {
                            j += 1;
                        }
                        let op = match items.get(j) {
                            Some(T::Cmd(c)) if c == "cdot" => {
                                i = j + 1;
                                "divergence"
                            }
                            Some(T::Cmd(c)) if c == "times" => {
                                i = j + 1;
                                "curl"
                            }
                            Some(T::Ch('^')) if items.get(j + 1).map(word).as_deref() == Some("2") => {
                                i = j + 2;
                                "laplacian"
                            }
                            _ => "gradient",
                        };
                        let end = term_end(items, i, false);
                        let body = emit(&items[i..end])?;
                        i = end;
                        out.push_str(&format!(" {op}({body})"));
                    }
                    "circ" | "degree" => out.push('°'),
                    "|" | "vert" | "lvert" | "rvert" | "Vert" => out.push('|'),
                    "\\" => out.push(';'),
                    "cdot" | "ast" | "bullet" => out.push('*'),
                    // × between vectors is the cross product; elsewhere it multiplies.
                    "times" => out.push('×'),
                    "div" => out.push('/'),
                    "infty" => out.push_str(" oo "),
                    "pm" | "mp" => out.push('±'),
                    "le" | "leq" | "ge" | "geq" | "neq" | "ne" | "lt" | "gt" | "leqslant" | "geqslant" => out.push('<'),
                    "equiv" => out.push('='),
                    "approx" | "simeq" => return Err("The text states an approximation (≈), not something to work out; give only the part to calculate.".into()),
                    "cdots" | "ldots" | "dots" | "vdots" | "ddots" => return Err("The text has \"…\" in it: give the sum or sequence as a sum (\\sum) or in full.".into()),
                    "to" | "rightarrow" | "longrightarrow" | "mapsto" => out.push_str(" -> "),
                    "text" | "mbox" | "textrm" => {
                        let a = arg(items, &mut i).map(|a| word(&a)).unwrap_or_default();
                        if !a.trim().is_empty() {
                            return Err(format!("The text \"{}\" isn't maths; give only the expression.", a.trim()));
                        }
                    }
                    "mathrm" | "mathit" | "mathbf" | "boldsymbol" | "mathsf" | "mathtt" | "mathbb" | "mathcal" | "bm" | "operatorname" | "mathop" => {
                        let a = arg(items, &mut i).ok_or("A name command has nothing after it.")?;
                        let w = word(&a);
                        let w = w.trim_matches('~').trim();
                        let w = match w {
                            "Re" => "re",
                            "Im" => "im",
                            "tr" | "Tr" => "trace",
                            "sgn" => "sign",
                            "Var" | "var" => "variance",
                            w => w,
                        };
                        match w {
                            "lim" => out.push_str(&limit(items, &mut i)?),
                            "d" => out.push('d'),
                            w if FUNCS.contains(&w) || super::parse::FUNCTIONS.contains(&w) => out.push_str(&format!(" {w} ")),
                            w if w.chars().all(char::is_alphabetic) && w.len() > 1 => return Err(format!("The text \"{w}\" isn't maths; give only the expression.")),
                            _ => out.push_str(&group_text(&a)?),
                        }
                    }
                    "frac" | "dfrac" | "tfrac" | "cfrac" => {
                        let a = arg(items, &mut i).ok_or("A fraction is missing its top.")?;
                        let b = arg(items, &mut i).ok_or("A fraction is missing its bottom.")?;
                        let (top, bottom) = (word(&a), word(&b));
                        // d/dx, d^2/dx^2: a derivative of what follows.
                        let (top, bottom) = (top.replace("partial", "d"), bottom.replace("partial", "d"));
                        let order = if top == "d" { Some(1) } else { top.strip_prefix("d^").and_then(|k| k.parse::<u32>().ok()) };
                        if let (Some(k), Some(var)) = (order, bottom.strip_prefix('d')) {
                            let var = var.split('^').next().unwrap_or("x").to_string();
                            if !var.is_empty() && var.chars().all(char::is_alphabetic) {
                                let end = term_end(items, i, false);
                                let body = emit(&items[i..end])?;
                                i = end;
                                out.push_str(&format!("diff(({body}),{var},{k})"));
                                continue;
                            }
                        }
                        out.push_str(&format!("(({})/({}))", group_text(&a)?, group_text(&b)?));
                    }
                    "sqrt" => {
                        let mut index = None;
                        let mut j = i;
                        while j < items.len() && is_space(&items[j]) {
                            j += 1;
                        }
                        if items.get(j) == Some(&T::Ch('[')) {
                            let close = items[j..].iter().position(|t| *t == T::Ch(']')).map(|k| j + k).ok_or("A root's index isn't closed.")?;
                            index = Some(emit(&items[j + 1..close])?);
                            i = close + 1;
                        }
                        let a = arg(items, &mut i).ok_or("A root has nothing under it.")?;
                        match index {
                            Some(k) => out.push_str(&format!("root(({}),({k}))", group_text(&a)?)),
                            None => out.push_str(&format!("sqrt({})", group_text(&a)?)),
                        }
                    }
                    "int" | "iint" | "oint" => {
                        let (lo, hi) = bounds(items, &mut i);
                        // The integrand runs to "dx" (d and a letter) at this level.
                        let mut j = i;
                        let mut found = None;
                        // An integral inside this one takes the first d·x after it.
                        let mut inner = 0;
                        while j < items.len() {
                            if matches!(&items[j], T::Cmd(c) if c == "int") {
                                inner += 1;
                            }
                            let is_d = matches!(&items[j], T::Ch('d')) || matches!(&items[j], T::Cmd(n) if n == "mathrm" || n == "operatorname") && items.get(j + 1).is_some_and(|g| word(g) == "d");
                            if is_d {
                                let skip = if matches!(&items[j], T::Ch('d')) { 1 } else { 2 };
                                let mut k = j + skip;
                                while k < items.len() && is_space(&items[k]) {
                                    k += 1;
                                }
                                if let Some(T::Ch(v)) = items.get(k) {
                                    if v.is_alphabetic() && (k + 1 >= items.len() || !matches!(items[k + 1], T::Ch(c) if c.is_alphabetic())) {
                                        if inner > 0 {
                                            inner -= 1;
                                            j = k + 1;
                                            continue;
                                        }
                                        found = Some((j, k + 1, *v));
                                        break;
                                    }
                                }
                            }
                            j += 1;
                        }
                        let (body_end, next, var) = match found {
                            Some((a, b, v)) => (a, b, v.to_string()),
                            None => (items.len(), items.len(), "x".to_string()),
                        };
                        let body = emit(&items[i..body_end])?;
                        i = next;
                        match (lo, hi) {
                            (Some(a), Some(b)) => out.push_str(&format!("integrate(({body}),{var},({}),({}))", group_text(&a)?, group_text(&b)?)),
                            (None, None) => out.push_str(&format!("integrate(({body}),{var})")),
                            _ => return Err("An integral has only one of its limits.".into()),
                        }
                    }
                    "sum" | "prod" => {
                        let (lo, hi) = bounds(items, &mut i);
                        let lo = lo.ok_or("A sum needs where it starts, such as n=1.")?;
                        let hi = hi.ok_or("A sum needs where it ends.")?;
                        let lo_text = group_text(&lo)?;
                        let (var, start) = lo_text.trim_matches(['(', ')']).split_once('=').ok_or("A sum's start needs its variable, such as n=1.")?;
                        let end = term_end(items, i, true);
                        let body = emit(&items[i..end])?;
                        i = end;
                        let f = if name == "sum" { "sum" } else { "product" };
                        out.push_str(&format!("{f}(({body}),{},({}),({}))", var.trim(), start.trim(), group_text(&hi)?));
                    }
                    "lim" => out.push_str(&limit(items, &mut i)?),
                    "log" => {
                        let (lo, _) = {
                            let mut j = i;
                            while j < items.len() && is_space(&items[j]) {
                                j += 1;
                            }
                            if items.get(j) == Some(&T::Ch('_')) {
                                i = j + 1;
                                (arg(items, &mut i), ())
                            } else {
                                (None, ())
                            }
                        };
                        match lo {
                            Some(base) => {
                                while i < items.len() && is_space(&items[i]) {
                                    i += 1;
                                }
                                // \log_{10} 1000: the whole number, not its first digit.
                                let mut j = i;
                                while matches!(items.get(j), Some(T::Ch(c)) if c.is_ascii_digit() || *c == '.') {
                                    j += 1;
                                }
                                let a = if j > i + 1 {
                                    let s = T::Group(items[i..j].to_vec());
                                    i = j;
                                    s
                                } else {
                                    arg(items, &mut i).ok_or("A logarithm has nothing after it.")?
                                };
                                out.push_str(&format!("log(({}),({}))", group_text(&a)?, group_text(&base)?));
                            }
                            None => out.push_str(" log "),
                        }
                    }
                    "arcsin" => out.push_str(" asin "),
                    "arccos" => out.push_str(" acos "),
                    "arctan" => out.push_str(" atan "),
                    "boxed" => {
                        let a = arg(items, &mut i).ok_or("A box has nothing in it.")?;
                        out.push_str(&format!("({})", group_text(&a)?));
                    }
                    "begin" => {
                        let env = arg(items, &mut i).map(|a| word(&a)).unwrap_or_default();
                        if env == "array" {
                            arg(items, &mut i); // the column layout
                        }
                        // To the matching \end.
                        let mut depth = 1;
                        let start = i;
                        while i < items.len() {
                            match &items[i] {
                                T::Cmd(n) if n == "begin" => depth += 1,
                                T::Cmd(n) if n == "end" => {
                                    depth -= 1;
                                    if depth == 0 {
                                        break;
                                    }
                                }
                                _ => {}
                            }
                            i += 1;
                        }
                        let inner = &items[start..i.min(items.len())];
                        i += 1;
                        arg(items, &mut i); // the \end's name
                        out.push_str(&environment(&env, inner)?);
                    }
                    "end" => {
                        arg(items, &mut i);
                    }
                    // sin^{-1} x is arcsin x.
                    n if matches!(n, "sin" | "cos" | "tan") && {
                        let mut j = i;
                        while j < items.len() && is_space(&items[j]) {
                            j += 1;
                        }
                        items.get(j) == Some(&T::Ch('^')) && items.get(j + 1).map(word).as_deref() == Some("-1")
                    } =>
                    {
                        while is_space(&items[i]) {
                            i += 1;
                        }
                        i += 2;
                        out.push_str(&format!(" a{n} "));
                    }
                    n if FUNCS.contains(&n) => out.push_str(&format!(" {n} ")),
                    n if GREEK.contains(&n) => out.push_str(&format!(" {n} ")),
                    // Γ(x) is the gamma function.
                    "Gamma" if {
                        let mut j = i;
                        while j < items.len() && (is_space(&items[j]) && !matches!(&items[j], T::Cmd(c) if c == "left") || matches!(&items[j], T::Cmd(c) if c == "left")) {
                            j += 1;
                        }
                        matches!(items.get(j), Some(T::Ch('(')))
                    } =>
                    {
                        out.push_str(" Gamma ")
                    }
                    "Delta" | "Sigma" | "Omega" | "Gamma" | "Lambda" | "Phi" | "Theta" | "Pi" | "Psi" | "Xi" => out.push_str(&format!(" {} ", name.to_lowercase() + "_upper")),
                    "%" => out.push_str("/100"),
                    "," | "." => {}
                    other => return Err(format!("The LaTeX command \\{other} can't be worked out by this tool.")),
                }
            }
        }
    }
    Ok(out)
}

/// (order, variable) when the items are only a d/dx fraction.
fn derivative_op(v: &[T]) -> Option<(u32, String)> {
    let parts: Vec<&T> = v.iter().filter(|t| !is_space(t)).collect();
    let [T::Cmd(f), a, b] = parts.as_slice() else { return None };
    if !matches!(f.as_str(), "frac" | "dfrac" | "tfrac") {
        return None;
    }
    let (top, bottom) = (word(a).replace("partial", "d"), word(b).replace("partial", "d"));
    let k = if top == "d" { 1 } else { top.strip_prefix("d^")?.parse().ok()? };
    let var = bottom.strip_prefix('d')?.split('^').next()?.to_string();
    (!var.is_empty() && var.chars().all(char::is_alphabetic)).then_some((k, var))
}

fn limit(items: &[T], i: &mut usize) -> Result<String, String> {
    let (lo, _) = bounds(items, i);
    let lo = lo.ok_or("A limit needs what it approaches, such as x \\to 0.")?;
    let under = group_text(&lo)?;
    let (var, to) = under.split_once("->").ok_or("A limit needs what it approaches, such as x \\to 0.")?;
    let to = to.trim();
    let (to, side) = if let Some(t) = to.strip_suffix("^(+)").or_else(|| to.strip_suffix("^+")) {
        (t, ",\"+\"")
    } else if let Some(t) = to.strip_suffix("^(-)").or_else(|| to.strip_suffix("^-")) {
        (t, ",\"-\"")
    } else {
        (to, "")
    };
    let side = match side {
        ",\"+\"" => ",1",
        ",\"-\"" => ",-1",
        _ => "",
    };
    let end = term_end(items, *i, false);
    let body = emit(&items[*i..end])?;
    *i = end;
    Ok(format!("limit(({body}),{},({to}){side})", var.trim()))
}

fn environment(env: &str, inner: &[T]) -> Result<String, String> {
    // Rows split at \\, entries at &.
    let mut rows: Vec<Vec<String>> = vec![];
    let mut row: Vec<String> = vec![];
    let mut cell: Vec<T> = vec![];
    for t in inner {
        match t {
            T::Cmd(n) if n == "\\" => {
                row.push(emit(&cell)?);
                cell.clear();
                rows.push(std::mem::take(&mut row));
            }
            T::Ch('&') => {
                row.push(emit(&cell)?);
                cell.clear();
            }
            t => cell.push(t.clone()),
        }
    }
    if !cell.iter().all(is_space) || !row.is_empty() {
        row.push(emit(&cell)?);
        rows.push(row);
    }
    rows.retain(|r| !(r.len() == 1 && r[0].trim().is_empty()));
    match env {
        "matrix" | "pmatrix" | "bmatrix" | "Bmatrix" | "smallmatrix" | "array" => {
            let m = format!("[{}]", rows.iter().map(|r| format!("[{}]", r.iter().map(|c| c.trim().to_string()).collect::<Vec<_>>().join(","))).collect::<Vec<_>>().join(","));
            Ok(m)
        }
        "vmatrix" | "Vmatrix" => Ok(format!("det({})", environment("matrix", inner)?)),
        // Equations one per line: a system.
        _ => Ok(rows.iter().map(|r| r.concat()).collect::<Vec<_>>().join(";")),
    }
}
