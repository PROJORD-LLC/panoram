use super::*;
use serde_json::json;

fn calc(v: serde_json::Value) -> String {
    tool::run(&v).unwrap_or_else(|e| format!("ERR {e}"))
}

fn result(expr: &str) -> String {
    let out = calc(json!({ "expression": expr }));
    out.lines().find_map(|l| l.strip_prefix("Result: ").or_else(|| l.strip_prefix("Solutions: ")).or_else(|| l.strip_prefix("Solution: "))).unwrap_or(&out).to_string()
}

fn act(expr: &str, action: &str) -> String {
    let out = calc(json!({ "expression": expr, "action": action }));
    out.lines().find_map(|l| l.strip_prefix("Result: ").or_else(|| l.strip_prefix("Solutions: ")).or_else(|| l.strip_prefix("Solution: "))).unwrap_or(&out).to_string()
}

#[test]
fn one_plus_two_is_three() {
    // The owner's case (Dec 26, 2026): "what's one plus two" came back as 2² = 4.
    assert_eq!(result("1+2"), "3");
    assert_eq!(result("1 + 2"), "3");
}

#[test]
fn arithmetic_is_exact() {
    assert_eq!(result("0.1 + 0.2"), "3/10");
    assert_eq!(result("3/4 + 5/6"), "19/12");
    assert_eq!(result("2^100"), "1267650600228229401496703205376");
    assert_eq!(result("25!"), "15511210043330985984000000");
    assert_eq!(result("sqrt(50)*sqrt(2)"), "10");
    assert_eq!(result("sqrt(8)"), "2*sqrt(2)");
    assert_eq!(result("15 × 7 - 4"), "101");
    assert_eq!(result("-2^2"), "-4");
    assert_eq!(result("2(3+4)"), "14");
    assert!(calc(json!({ "expression": "1/0" })).contains("undefined"));
}

#[test]
fn decimals_to_many_digits() {
    let out = calc(json!({ "expression": "pi", "digits": 50 }));
    assert!(out.contains("3.1415926535897932384626433832795028841971693993751"), "{out}");
    let out = calc(json!({ "expression": "sqrt(2)", "digits": 30 }));
    assert!(out.contains("1.41421356237309504880168872421"), "{out}");
    let out = calc(json!({ "expression": "1/7", "digits": 20 }));
    assert!(out.contains("0.14285714285714285714"), "{out}");
}

#[test]
fn complex_numbers() {
    assert_eq!(result("(1+2i)(3-i)"), "5 + 5*i");
    assert_eq!(result("i^2"), "-1");
    assert_eq!(result("e^(i*pi) + 1"), "0");
    assert_eq!(result("sqrt(-4)"), "2*i");
    assert_eq!(result("abs(3+4i)"), "5");
}

#[test]
fn trig_values_known_exactly() {
    assert_eq!(result("sin(pi/6)"), "1/2");
    assert_eq!(result("cos(pi)"), "-1");
    assert_eq!(result("tan(pi/4)"), "1");
    assert_eq!(result("sin(pi/3)"), "sqrt(3)/2");
}

#[test]
fn simplify_expand_factor() {
    assert_eq!(act("(x^2 - 1)/(x - 1)", "simplify"), "x + 1");
    assert_eq!(act("(x + 1)^2", "expand"), "x^2 + 2*x + 1");
    assert_eq!(act("x^2 - 5x + 6", "factor"), "(x - 3)*(x - 2)");
    assert_eq!(act("2x^2 - 8", "factor"), "2*(x - 2)*(x + 2)");
    assert_eq!(act("x^4 + 4", "factor"), "(x^2 - 2*x + 2)*(x^2 + 2*x + 2)");
    assert_eq!(act("x + x + 3x", "simplify"), "5*x");
}

#[test]
fn solves_equations() {
    assert_eq!(result("x^2 - 5x + 6 = 0"), "x = 2; x = 3");
    assert_eq!(result("2x + 3 = 11"), "x = 4");
    assert_eq!(result("x/2 + 7 = 10"), "x = 6");
    let out = result("x^2 = 2");
    assert!(out.contains("x = sqrt(2)") && out.contains("x = -sqrt(2)"), "{out}");
    let out = result("x^2 + 1 = 0");
    assert!(out.contains("x = i") && out.contains("x = -i"), "{out}");
    assert!(result("e^x = 5").contains("x = ln(5)"));
    // Letters as coefficients.
    let out = calc(json!({ "expression": "a*x^2 + b*x + c = 0", "variables": ["x"] }));
    assert!(out.contains("sqrt(b^2 - 4*a*c)"), "{out}");
    // A root with no closed form is found numerically.
    assert!(result("cos(x) = x").contains("0.739085133215"), "{}", result("cos(x) = x"));
}

#[test]
fn solves_systems() {
    assert_eq!(result("x + y = 5; x - y = 1"), "x = 3, y = 2");
    let out = calc(json!({ "expression": "x + y = 5; x*y = 6" }));
    assert!(out.contains("x = 2") && out.contains("x = 3"), "{out}");
}

#[test]
fn derivatives() {
    assert_eq!(calc(json!({ "expression": "sin(x^2)", "action": "derivative" })).lines().nth(1).unwrap_or(""), "Result: 2*x*cos(x^2)");
    assert_eq!(act("x^3", "derivative"), "3*x^2");
    assert_eq!(result("diff(x*e^x, x)"), "x*e^x + e^x");
}

#[test]
fn integrals() {
    assert_eq!(act("x^2", "integral"), "x^3/3 + C");
    assert_eq!(calc(json!({ "expression": "x^2", "action": "integral", "lower": "0", "upper": "1" })).lines().nth(1).unwrap_or(""), "Result: 1/3");
    assert_eq!(act("x*e^(x^2)", "integral"), "e^(x^2)/2 + C");
    assert_eq!(act("1/(x^2+1)", "integral"), "atan(x) + C");
    assert_eq!(act("x*sin(x)", "integral"), "-x*cos(x) + sin(x) + C");
    assert_eq!(result("integrate(1/x, x, 1, e)"), "1");
    // No closed form: worked out numerically, and said so.
    let out = calc(json!({ "expression": "e^(-x^2)", "action": "integral", "lower": "0", "upper": "oo" }));
    assert!(out.contains("0.886226925452"), "{out}");
}

#[test]
fn limits_and_sums() {
    assert_eq!(calc(json!({ "expression": "sin(x)/x", "action": "limit", "at": "0" })).lines().nth(1).unwrap_or(""), "Result: 1");
    assert_eq!(calc(json!({ "expression": "(1 + 1/x)^x", "action": "limit", "at": "oo" })).lines().nth(1).unwrap_or(""), "Result: e");
    assert_eq!(calc(json!({ "expression": "n", "action": "sum", "lower": "1", "upper": "100" })).lines().nth(1).unwrap_or(""), "Result: 5050");
    assert!(calc(json!({ "expression": "k^2", "action": "sum", "lower": "1", "upper": "n" })).contains("n*(n + 1)*(2*n + 1)/6") || calc(json!({ "expression": "k^2", "action": "sum", "lower": "1", "upper": "n" })).contains("(2*n + 1)"));
    assert_eq!(calc(json!({ "expression": "1/2^n", "action": "sum", "lower": "1", "upper": "oo" })).lines().nth(1).unwrap_or(""), "Result: 1");
    assert_eq!(calc(json!({ "expression": "1/n^2", "action": "sum", "lower": "1", "upper": "oo" })).lines().nth(1).unwrap_or(""), "Result: pi^2/6");
}

#[test]
fn matrices() {
    assert_eq!(result("det([[1, 2], [3, 4]])"), "-2");
    assert_eq!(result("[[1, 2], [3, 4]] * [[0, 1], [1, 0]]"), "[[2, 1], [4, 3]]");
    assert_eq!(result("inv([[1, 2], [3, 4]])"), "[[-2, 1], [3/2, -1/2]]");
    assert_eq!(result("eigenvalues([[2, 0], [0, 3]])"), "2, 3");
}

#[test]
fn latex_from_the_screen() {
    // The maths reader's own output for these, read off rendered screenshots.
    assert_eq!(result(r"\int _ { 0 } ^ { \, 1 } \! x ^ { \, 2 } \, d x"), "1/3");
    assert_eq!(result(r"\frac { 3 } { 4 } + \frac { 5 } { 6 }"), "19/12");
    assert_eq!(result(r"\sum _ { n = 1 } ^ { 1 0 0 } \! n"), "5050");
    assert_eq!(result(r"\operatorname* { l i m } _ { x \to 0 } { \frac { \sin x } { x } }"), "1");
    assert_eq!(result(r"{ \frac { d } { d x } } { \operatorname { s i n } ( x ^ { \, 2 } ) }"), "2*x*cos(x^2)");
    assert_eq!(result(r"x ^ { 2 } - 5 x + 6 = 0"), "x = 2; x = 3");
    assert_eq!(result(r"e ^ { \, i \pi } + 1"), "0");
    assert_eq!(result(r"\left( \begin{array} { c c } { 1 } & { 2 } \\ { 3 } & { 4 } \\ \end{array} \right) ^ { - 1 }"), "[[-2, 1], [3/2, -1/2]]");
    assert_eq!(result(r"\begin{vmatrix} 1 & 2 \\ 3 & 4 \end{vmatrix}"), "-2");
    assert_eq!(result(r"\sqrt { 5 0 } \cdot \sqrt { 2 }"), "10");
}

#[test]
fn units_convert() {
    let out = calc(json!({ "expression": "5", "action": "convert", "from": "km", "to": "mi" }));
    assert!(out.contains("3.10685596"), "{out}");
}

#[test]
fn spoken_sums_use_the_same_core() {
    assert_eq!(super::super::math::eval("en", "one plus two"), Some(3.0));
    assert_eq!(super::super::math::eval("en", "0.1 plus 0.2"), Some(0.3));
}

#[test]
fn zeta_is_a_function_and_its_series() {
    let run = |e: &str| super::tool::run_shown(&serde_json::json!({ "expression": e })).unwrap();
    let (text, shown) = run(r"\zeta(s) = \sum_{n=1}^{\infty} \frac{1}{n^s}");
    assert!(text.contains("Result: true wherever the sum adds up: s > 1"), "{text}");
    assert!(shown.unwrap().ends_with(r"\text{true for } s > 1"));
    let (text, _) = run(r"\sum_{n=1}^{\infty} \frac{1}{n^s}");
    assert!(text.contains("Result: zeta(s)") && text.contains("only for s > 1"), "{text}");
    assert!(run(r"\sum_{n=1}^{\infty} \frac{1}{n^6}").0.contains("Result: pi^6/945"));
    assert_eq!(run(r"\zeta(3)").1.as_deref(), Some(r"\zeta(3) \approx 1.20205690315959"));
    assert!(run(r"\zeta(-1)").0.contains("Result: -1/12"));
    assert!(run(r"\zeta(1)").0.contains("undefined"));
    assert_eq!(run(r"\zeta(1/2 + 14.134725141734693 i)").1.as_deref(), Some(r"\zeta(1/2 + 14.134725141734693 i) \approx 0"));
    assert!(run(r"\zeta(2) = \frac{\pi^2}{6}").0.contains("Result: true."));
    // ζ with no bracket after it stays a letter.
    assert!(run(r"\zeta \cdot 2 + 1").0.contains("Result: 2*zeta + 1"));
    // The widget shows one ≈, not two.
    assert!(!run(r"\sum_{n=1}^{\infty} \frac{(-1)^n}{n^3}").1.unwrap_or_default().contains("≈"));
}
