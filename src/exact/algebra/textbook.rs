//! Formulas as textbooks and the web write them, across the areas of school and university maths,
//! each with its known answer. One test runs them all and lists every one the engine gets wrong
//! or can't read, so a gap shows as a whole area, not one formula at a time.
//!
//! Answers are compared by value: the engine's result and the known one are both worked out at a
//! few points for any letters in them, so equal forms written differently pass.

use super::*;
use serde_json::{json, Value};

enum Want {
    /// The result, as an expression.
    Is(&'static str),
    /// Every solution, in any order.
    Solves(&'static [&'static str]),
    /// An equation that always holds.
    True,
    /// A line in the reply contains this.
    Says(&'static str),
}
use Want::*;

struct Case {
    area: &'static str,
    input: Value,
    want: Want,
}

fn c(area: &'static str, e: &str, want: Want) -> Case {
    Case { area, input: json!({ "expression": e }), want }
}

fn with(area: &'static str, mut input: Value, e: &str, want: Want) -> Case {
    input["expression"] = json!(e);
    Case { area, input, want }
}

fn cases() -> Vec<Case> {
    vec![
        // Arithmetic and notation.
        c("notation", r"\frac{3}{4} + \frac{5}{6}", Is("19/12")),
        c("notation", r"\dfrac{1}{2} \cdot \tfrac{2}{3}", Is("1/3")),
        c("notation", r"12 \div 4 \times 3", Is("9")),
        c("notation", r"2^{10}", Is("1024")),
        c("notation", r"\sqrt[3]{27}", Is("3")),
        c("notation", r"\sqrt{50}", Is("5*sqrt(2)")),
        c("notation", r"\left( \frac{2}{3} \right)^{-2}", Is("9/4")),
        c("notation", r"\lfloor 3.7 \rfloor + \lceil 2.1 \rceil", Is("6")),
        c("notation", r"|{-7}|", Is("7")),
        c("notation", r"5!", Is("120")),
        c("notation", r"\binom{10}{3}", Is("120")),
        c("notation", r"\log_2 8", Is("3")),
        c("notation", r"\log_{10} 1000", Is("3")),
        c("notation", r"\ln e^{5}", Is("5")),
        c("notation", r"\exp(0)", Is("1")),
        c("notation", r"10 \bmod 3", Is("1")),
        c("notation", r"17 \mod 5", Is("2")),
        c("notation", r"2 \times 10^{3}", Is("2000")),
        c("notation", r"3.5 \times 10^{-2}", Is("7/200")),
        c("notation", "√16 + ∛8", Is("6")),
        c("notation", "2³ × 3²", Is("72")),
        c("notation", r"\pi r^2", Is("pi*r^2")),
        c("notation", r"e^{i\pi} + 1", Is("0")),
        // Algebra.
        c("algebra", r"x^2 - 5x + 6 = 0", Solves(&["2", "3"])),
        c("algebra", r"2x + 3 = 11", Solves(&["4"])),
        c("algebra", r"x^2 = 2", Solves(&["sqrt(2)", "-sqrt(2)"])),
        c("algebra", r"x^2 + 1 = 0", Solves(&["i", "-i"])),
        c("algebra", r"x^3 - 6x^2 + 11x - 6 = 0", Solves(&["1", "2", "3"])),
        c("algebra", r"2^x = 32", Solves(&["5"])),
        c("algebra", r"e^{x} = 1", Solves(&["0"])),
        c("algebra", r"\ln x = 2", Solves(&["e^2"])),
        c("algebra", r"|x - 3| = 5", Solves(&["-2", "8"])),
        c("algebra", r"\sqrt{x + 3} = 4", Solves(&["13"])),
        c("algebra", r"\frac{1}{x} + \frac{1}{2} = 1", Solves(&["2"])),
        c("algebra", r"x^2 = x + 1", Solves(&["(1+sqrt(5))/2", "(1-sqrt(5))/2"])),
        with("algebra", json!({"action": "factor"}), r"x^2 - 9", Is("(x-3)*(x+3)")),
        with("algebra", json!({"action": "expand"}), r"(a + b)^3", Is("a^3 + 3*a^2*b + 3*a*b^2 + b^3")),
        with("algebra", json!({"action": "simplify"}), r"\frac{x^2 - 1}{x - 1}", Is("x + 1")),
        c("algebra", r"x + y = 10; x - y = 2", Says("x = 6, y = 4")),
        c("algebra", r"(a+b)^2 = a^2 + 2ab + b^2", True),
        c("algebra", r"a^2 - b^2 = (a-b)(a+b)", True),
        c("algebra", r"x = \frac{-b \pm \sqrt{b^2 - 4ac}}{2a}", Says("x")),
        // Trigonometry.
        c("trig", r"\sin\left(\frac{\pi}{6}\right)", Is("1/2")),
        c("trig", r"\cos \frac{\pi}{3}", Is("1/2")),
        c("trig", r"\tan(\pi/4)", Is("1")),
        c("trig", r"\sin 30^\circ", Is("1/2")),
        c("trig", r"\cos(60°)", Is("1/2")),
        c("trig", r"\sin^2 x + \cos^2 x = 1", True),
        c("trig", r"\sin 2x = 2 \sin x \cos x", True),
        c("trig", r"\cos 2x = \cos^2 x - \sin^2 x", True),
        c("trig", r"1 + \tan^2 x = \sec^2 x", True),
        c("trig", r"\sin^{-1}(1)", Is("pi/2")),
        c("trig", r"\arctan 1", Is("pi/4")),
        c("trig", r"\cosh^2 x - \sinh^2 x = 1", True),
        // Calculus: derivatives.
        with("derivative", json!({"action": "derivative"}), r"x^3", Is("3*x^2")),
        with("derivative", json!({"action": "derivative"}), r"\sin x \cos x", Is("cos(2*x)")),
        with("derivative", json!({"action": "derivative"}), r"e^{x^2}", Is("2*x*e^(x^2)")),
        with("derivative", json!({"action": "derivative"}), r"\ln(\sin x)", Is("cos(x)/sin(x)")),
        with("derivative", json!({"action": "derivative"}), r"x^x", Is("x^x*(ln(x)+1)")),
        c("derivative", r"\frac{d}{dx} x^4", Is("4*x^3")),
        c("derivative", r"\frac{d}{dx}\left(\sin x\right)", Is("cos(x)")),
        c("derivative", r"\frac{\partial}{\partial x} (x^2 y)", Is("2*x*y")),
        c("derivative", r"\frac{d^2}{dx^2} x^5", Is("20*x^3")),
        // Calculus: integrals.
        c("integral", r"\int_0^1 x^2 \, dx", Is("1/3")),
        c("integral", r"\int_{0}^{\pi} \sin x \, dx", Is("2")),
        c("integral", r"\int_{-\infty}^{\infty} e^{-x^2} \, dx", Is("sqrt(pi)")),
        c("integral", r"\int_0^\infty \frac{\sin x}{x} \, dx", Is("pi/2")),
        c("integral", r"\int_{-\infty}^{\infty} \frac{1}{1+x^2} \, dx", Is("pi")),
        c("integral", r"\int_0^1 \frac{1}{\sqrt{1-x^2}} \, dx", Is("pi/2")),
        c("integral", r"\int_1^e \frac{1}{x} \, \mathrm{d}x", Is("1")),
        c("integral", r"\int_0^\infty x e^{-x} \, dx", Is("1")),
        c("integral", r"\int_0^1 \int_0^1 xy \, dx \, dy", Is("1/4")),
        c("integral", r"\int_0^1 \int_0^2 (x+y) \, dx \, dy", Is("3")),
        with("integral", json!({"action": "integral"}), r"x e^{x}", Says("x*e^x - e^x")),
        c("integral", r"\int x^2 \, dx", Says("x^3/3")),
        c("integral", r"\int \frac{1}{x} dx", Says("ln")),
        // Limits.
        c("limit", r"\lim_{x \to 0} \frac{\sin x}{x}", Is("1")),
        c("limit", r"\lim_{n \to \infty} \left(1 + \frac{1}{n}\right)^n", Is("e")),
        c("limit", r"\lim_{x \to \infty} \frac{3x^2 + 1}{x^2 - 4}", Is("3")),
        c("limit", r"\lim_{x \to 0^+} x \ln x", Is("0")),
        c("limit", r"\lim_{x \to 0} \frac{e^x - 1}{x}", Is("1")),
        c("limit", r"\lim_{h \to 0} \frac{(x+h)^2 - x^2}{h}", Is("2*x")),
        // Series and products.
        c("series", r"\sum_{n=1}^{\infty} \frac{1}{2^n}", Is("1")),
        c("series", r"\sum_{n=1}^{\infty} \frac{1}{n^2}", Is("pi^2/6")),
        c("series", r"\sum_{n=1}^{\infty} \frac{(-1)^{n+1}}{n}", Is("ln(2)")),
        c("series", r"\sum_{n=0}^{\infty} \frac{(-1)^n}{2n+1}", Is("pi/4")),
        c("series", r"\sum_{n=0}^{\infty} \frac{1}{n!}", Is("e")),
        c("series", r"\sum_{n=0}^{\infty} \frac{x^n}{n!}", Is("e^x")),
        c("series", r"\sum_{k=1}^{n} k", Is("n*(n+1)/2")),
        c("series", r"\sum_{k=1}^{n} k^2", Is("n*(n+1)*(2*n+1)/6")),
        c("series", r"\sum_{k=0}^{n} \binom{n}{k}", Is("2^n")),
        c("series", r"\sum_{i=1}^{100} i", Is("5050")),
        c("series", r"\prod_{n=2}^{\infty} \left(1 - \frac{1}{n^2}\right)", Is("1/2")),
        c("series", r"\prod_{k=1}^{5} k", Is("120")),
        c("series", r"\zeta(s) = \sum_{n=1}^{\infty} \frac{1}{n^s}", Says("true wherever the sum adds up")),
        c("series", r"\zeta(4)", Is("pi^4/90")),
        // Special functions and constants.
        c("special", r"\Gamma(5)", Is("24")),
        c("special", r"\Gamma\left(\frac{1}{2}\right)", Is("sqrt(pi)")),
        c("special", r"\Gamma(n+1) = n!", True),
        c("special", r"\operatorname{erf}(0)", Is("0")),
        c("special", r"\varphi = \frac{1 + \sqrt{5}}{2}", Says("1.618")),
        c("special", r"e^{i x} = \cos x + i \sin x", True),
        c("special", r"\int_0^\infty \frac{x^3}{e^x - 1} \, dx", Is("pi^4/15")),
        // Complex numbers.
        c("complex", r"|3 + 4i|", Is("5")),
        c("complex", r"(1 + i)^2", Is("2*i")),
        c("complex", r"i^i", Is("e^(-pi/2)")),
        c("complex", r"\frac{1}{i}", Is("-i")),
        c("complex", r"\overline{2 + 3i}", Is("2 - 3*i")),
        c("complex", r"\operatorname{Re}(3+4i) + \operatorname{Im}(3+4i)", Is("7")),
        c("complex", r"\sqrt{-4}", Is("2*i")),
        // Number theory.
        c("number theory", r"\gcd(48, 18)", Is("6")),
        c("number theory", r"\operatorname{lcm}(4, 6)", Is("12")),
        c("number theory", r"\varphi(12)", Is("4")),
        c("number theory", r"\phi(9)", Is("6")),
        c("number theory", r"2^{100}", Is("1267650600228229401496703205376")),
        c("number theory", r"7^{222} \bmod 10", Is("9")),
        c("number theory", r"x \equiv 2 \pmod{3}", Says("x")),
        c("number theory", r"\sigma(6)", Is("12")),
        // Linear algebra.
        c("linear algebra", r"\det\begin{pmatrix} 1 & 2 \\ 3 & 4 \end{pmatrix}", Is("-2")),
        c("linear algebra", r"\begin{vmatrix} 2 & 0 \\ 0 & 3 \end{vmatrix}", Is("6")),
        c("linear algebra", r"\begin{bmatrix} 1 & 2 \\ 3 & 4 \end{bmatrix}^{-1}", Says("-2")),
        c("linear algebra", r"\begin{pmatrix} 1 & 2 \\ 3 & 4 \end{pmatrix} \begin{pmatrix} 5 \\ 6 \end{pmatrix}", Says("17")),
        c("linear algebra", r"(1, 2, 3) \cdot (4, 5, 6)", Is("32")),
        c("linear algebra", r"\vec{a} \cdot \vec{b}", Says("a*b")),
        c("linear algebra", r"(1, 0, 0) \times (0, 1, 0)", Says("1")),
        c("linear algebra", r"\|(3, 4)\|", Is("5")),
        c("linear algebra", r"eigenvalues([[2, 1], [1, 2]])", Says("3")),
        c("linear algebra", r"\operatorname{tr}\begin{pmatrix} 1 & 2 \\ 3 & 4 \end{pmatrix}", Is("5")),
        // Vector calculus.
        c("vector calculus", r"\nabla (x^2 + y^2)", Says("2*x")),
        c("vector calculus", r"\nabla \cdot (x, y, z)", Is("3")),
        c("vector calculus", r"\nabla^2 (x^2 + y^2 + z^2)", Is("6")),
        // Probability and combinatorics.
        c("probability", r"\frac{\binom{4}{2}\binom{48}{3}}{\binom{52}{5}}", Is("2162/54145")),
        c("probability", r"{}^{5}P_{2}", Is("20")),
        c("probability", r"\frac{10!}{3!\,7!}", Is("120")),
        c("probability", r"\int_{-\infty}^{\infty} \frac{1}{\sqrt{2\pi}} e^{-x^2/2} \, dx", Is("1")),
        c("probability", r"\sum_{k=0}^{3} \binom{3}{k} \left(\frac{1}{2}\right)^3", Is("1")),
        c("probability", r"\binom{n}{k} = \frac{n!}{k!(n-k)!}", True),
        // Physics formulas with numbers.
        c("physics", r"E = mc^2", Says("E")),
        c("physics", r"\frac{1}{2} \cdot 2 \cdot 3^2", Is("9")),
        c("physics", r"\sqrt{2 \cdot 9.8 \cdot 5}", Is("sqrt(98)")),
        c("physics", r"F = ma, \; m = 2, \; a = 3", Says("F = 6")),
        // Differential equations.
        c("ode", r"y'' + y = 0, \; y(0) = 0, \; y'(0) = 1", Says("sin(x)")),
        c("ode", r"\frac{dy}{dx} = y, \; y(0) = 1", Says("e^x")),
        c("ode", r"y' = 2x", Says("x^2")),
        // Sets and logic: shown, and worked out where they're finite.
        c("sets", r"\{1, 2, 3\} \cup \{3, 4\}", Says("4")),
        c("sets", r"\{1, 2, 3\} \cap \{2, 3, 4\}", Says("2")),
        c("sets", r"|\{a, b, c\}|", Is("3")),
        // Second round.
        c("notation", r"\frac{2^{5}}{2^{3}}", Is("4")),
        c("notation", r"0.1 + 0.2", Is("3/10")),
        c("notation", r"\sqrt{2}\sqrt{8}", Is("4")),
        c("notation", r"e^{\ln 7}", Is("7")),
        c("notation", r"\log_3 81", Is("4")),
        c("notation", r"\sqrt{12}", Is("2*sqrt(3)")),
        c("notation", r"\lceil -2.5 \rceil + \lfloor -2.5 \rfloor", Is("-5")),
        c("notation", r"\dfrac{\frac{1}{2}}{\frac{3}{4}}", Is("2/3")),
        c("notation", r"\max(3, 7) + \min(3, 7)", Is("10")),
        c("algebra", r"x^4 - 16 = 0", Solves(&["2", "-2", "2*i", "-2*i"])),
        c("algebra", r"\frac{x+1}{x-1} = 3", Solves(&["2"])),
        c("algebra", r"3^{2x} = 81", Solves(&["2"])),
        c("algebra", r"\log_2 x = 5", Solves(&["32"])),
        c("algebra", r"x^2 + 2x + 5 = 0", Solves(&["-1+2*i", "-1-2*i"])),
        c("algebra", r"x + y + z = 6; x - y = 1; y - z = 1", Says("x = 3, y = 2, z = 1")),
        c("algebra", r"\sqrt{x} + 2 = x", Solves(&["4"])),
        c("trig", r"\sin(\pi/4)", Is("sqrt(2)/2")),
        c("trig", r"\cos\left(\frac{5\pi}{6}\right)", Is("-sqrt(3)/2")),
        c("trig", r"\tan\frac{\pi}{3}", Is("sqrt(3)")),
        c("trig", r"\tan x = \frac{\sin x}{\cos x}", True),
        c("trig", r"\sin(a+b) = \sin a \cos b + \cos a \sin b", True),
        c("trig", r"\cos^{-1}(0)", Is("pi/2")),
        c("trig", r"\arcsin\left(\frac{1}{2}\right)", Is("pi/6")),
        c("derivative", r"\frac{d}{dx} \arctan x", Is("1/(1+x^2)")),
        c("derivative", r"\frac{d}{dx} \tan x", Is("1/cos(x)^2")),
        c("derivative", r"\frac{d}{dt} \left(t^2 e^t\right)", Is("(t^2+2*t)*e^t")),
        c("derivative", r"\frac{\partial^2}{\partial y^2} \left(x y^3\right)", Is("6*x*y")),
        c("derivative", r"\frac{d}{dx}\sqrt{x}", Is("1/(2*sqrt(x))")),
        c("integral", r"\int_0^{\pi/2} \sin^2 x \, dx", Is("pi/4")),
        c("integral", r"\int_1^2 \ln x \, dx", Is("2*ln(2) - 1")),
        c("integral", r"\int_0^1 x e^{x^2} \, dx", Is("(e-1)/2")),
        c("integral", r"\int_0^\infty e^{-2x} \, dx", Is("1/2")),
        c("integral", r"\int_0^1 \sqrt{x} \, dx", Is("2/3")),
        c("integral", r"\int \sec^2 x \, dx", Says("tan(x)")),
        c("integral", r"\int_0^\infty \frac{1}{(1+x)^2} \, dx", Is("1")),
        c("integral", r"\int_0^{2\pi} \cos^2 x \, dx", Is("pi")),
        c("integral", r"\int_{-1}^{1} |x| \, dx", Is("1")),
        c("integral", r"\int_0^1 \ln x \, dx", Is("-1")),
        c("integral", r"\int_0^\infty x^2 e^{-x} \, dx", Is("2")),
        c("integral", r"\int_0^\infty e^{-x^2} \, dx", Is("sqrt(pi)/2")),
        c("integral", r"\int_0^1 \frac{1}{1+x^2} \, dx", Is("pi/4")),
        c("limit", r"\lim_{x\to\infty} \frac{\ln x}{x}", Is("0")),
        c("limit", r"\lim_{x \to 0} \frac{1 - \cos x}{x^2}", Is("1/2")),
        c("limit", r"\lim_{x\to 0} (1+x)^{1/x}", Is("e")),
        c("limit", r"\lim_{x \to 1} \frac{x^3 - 1}{x - 1}", Is("3")),
        c("limit", r"\lim_{x\to\infty} x \sin(1/x)", Is("1")),
        c("limit", r"\lim_{x \to 0^-} \frac{|x|}{x}", Is("-1")),
        c("limit", r"\lim_{x\to\infty} \left(1 + \frac{a}{x}\right)^x", Is("e^a")),
        c("limit", r"\lim_{x \to 2} (x^2 + 1)", Is("5")),
        c("limit", r"\lim_{x\to\infty} \left(\sqrt{x^2+x} - x\right)", Is("1/2")),
        c("series", r"\sum_{n=0}^{\infty} \frac{1}{3^n}", Is("3/2")),
        c("series", r"\sum_{n=1}^{\infty} \frac{1}{n(n+1)}", Is("1")),
        c("series", r"\sum_{n=1}^{\infty} \frac{1}{n}", Says("diverges")),
        c("series", r"\sum_{n=1}^{\infty} \frac{n}{2^n}", Is("2")),
        c("series", r"\sum_{n=0}^{\infty} \frac{(-1)^n x^{2n}}{(2n)!}", Is("cos(x)")),
        c("series", r"\sum_{k=1}^{n} k^3", Is("(n*(n+1)/2)^2")),
        c("series", r"\sum_{n=1}^{\infty} \frac{1}{n^4}", Is("pi^4/90")),
        c("series", r"\sum_{n=0}^{\infty} \frac{2^n}{n!}", Is("e^2")),
        c("series", r"\sum_{n=1}^{\infty} \frac{(-1)^{n+1}}{n^2}", Is("pi^2/12")),
        c("series", r"\prod_{n=1}^{\infty} \frac{4n^2}{4n^2-1}", Is("pi/2")),
        c("special", r"\Gamma(3/2)", Is("sqrt(pi)/2")),
        c("special", r"\zeta(-3)", Is("1/120")),
        c("special", r"\operatorname{erf}(\infty)", Is("1")),
        c("complex", r"e^{i\pi/2}", Is("i")),
        c("complex", r"|1 + i|", Is("sqrt(2)")),
        c("complex", r"\arg(i)", Is("pi/2")),
        c("complex", r"(2+3i)(2-3i)", Is("13")),
        c("complex", r"\frac{1+i}{1-i}", Is("i")),
        c("number theory", r"\gcd(1071, 462)", Is("21")),
        c("number theory", r"\varphi(97)", Is("96")),
        c("number theory", r"2^{10} \bmod 7", Is("2")),
        c("number theory", r"3x \equiv 4 \pmod{7}", Says("x ≡ 6 (mod 7)")),
        c("number theory", r"x^2 \equiv 1 \pmod{8}", Says("x ≡ 1, 3, 5, 7 (mod 8)")),
        c("number theory", r"\operatorname{lcm}(12, 18)", Is("36")),
        c("number theory", r"\binom{52}{5}", Is("2598960")),
        c("number theory", r"\sigma(28)", Is("56")),
        c("linear algebra", r"\det\begin{pmatrix}2&0&1\\1&3&2\\1&1&1\end{pmatrix}", Is("0")),
        c("linear algebra", r"\begin{pmatrix}1&2\\3&4\end{pmatrix}\begin{pmatrix}0&1\\1&0\end{pmatrix}", Says("[[2, 1], [4, 3]]")),
        c("linear algebra", r"\|(1, 2, 2)\|", Is("3")),
        c("linear algebra", r"(1,2,3) \times (4,5,6)", Says("[[-3, 6, -3]]")),
        c("linear algebra", r"\operatorname{rank}\begin{pmatrix}1&2\\2&4\end{pmatrix}", Is("1")),
        c("linear algebra", r"\begin{vmatrix} a & b \\ c & d \end{vmatrix}", Is("a*d - b*c")),
        c("vector calculus", r"\nabla \times (-y, x, 0)", Says("[[0, 0, 2]]")),
        c("vector calculus", r"\nabla (xyz)", Says("[[y*z, x*z, x*y]]")),
        c("probability", r"1 - \left(\frac{5}{6}\right)^4", Is("671/1296")),
        c("probability", r"\binom{10}{2} (0.5)^{10}", Is("45/1024")),
        c("probability", r"\sum_{k=0}^{\infty} k \frac{e^{-2} 2^k}{k!}", Is("2")),
        c("physics", r"K = \frac{1}{2} m v^2, m = 2, v = 3", Says("K = 9")),
        c("physics", r"v = \sqrt{2 g h}, g = 9.8, h = 5", Says("v = 7*sqrt(2)")),
        c("physics", r"\frac{G M m}{r^2}", Is("G*M*m/r^2")),
        c("ode", r"y'' - 3y' + 2y = 0", Says("e^(2*x)")),
        c("ode", r"y' + 2y = 0, \; y(0) = 3", Says("3*e^(-2*x)")),
        c("sets", r"\{1, 2\} \setminus \{2\}", Says("{1}")),
        c("sets", r"|\{1,2,3\} \cup \{3,4,5\}|", Is("5")),
        c("statistics", r"\frac{1+2+3+4}{4}", Is("5/2")),
    ]
}

/// The values a reply gives: its "Result:" or each solution.
fn values(text: &str) -> Vec<String> {
    let mut out = vec![];
    for line in text.lines() {
        let line = line.trim();
        let strip = |v: &str| {
            let v = v.trim().trim_end_matches('.').trim_end_matches(" + C").trim_start_matches("≈ ");
            let v = v.split(" (").next().unwrap_or(v);
            v.trim().to_string()
        };
        if let Some(r) = line.strip_prefix("Result: ") {
            out.push(strip(r));
        } else if let Some(r) = line.strip_prefix("Solutions: ") {
            for s in r.split("; ") {
                if let Some((_, v)) = s.split_once(['=', '≈']) {
                    out.push(strip(v.trim_start_matches(['=', '≈'])));
                }
            }
        }
    }
    out
}

/// Whether two expressions have the same value at a few points for their letters.
fn same(a: &str, b: &str) -> bool {
    let (Ok(a), Ok(b)) = (parse::parse(a), parse::parse(b)) else { return false };
    let (a, b) = (simplify::simplify(&a), simplify::simplify(&b));
    let points = [0.7, 1.3, 2.1];
    (0..3).all(|i| {
        let env = |s: &str| match s {
            "pi" | "e" | "i" | "oo" | "euler_gamma" => None,
            _ => Some(C::new(points[(i + s.len()) % 3] + s.bytes().map(f64::from).sum::<f64>() * 0.001, 0.0)),
        };
        match (a.eval(&env), b.eval(&env)) {
            (Some(x), Some(y)) => (x - y).norm() <= 1e-7 * y.norm().max(1.0),
            _ => false,
        }
    })
}

fn check(case: &Case) -> Result<(), String> {
    let text = tool::run(&case.input).map_err(|e| format!("error: {e}"))?;
    let ok = match &case.want {
        Is(want) => values(&text).iter().any(|v| same(v, want)),
        Solves(want) => {
            let got = values(&text);
            got.len() == want.len() && want.iter().all(|w| got.iter().any(|g| same(g, w)))
        }
        True => text.contains("Result: true"),
        Says(part) => text.contains(part),
    };
    if ok {
        Ok(())
    } else {
        Err(text.replace('\n', " | "))
    }
}

#[test]
fn textbook_formulas_are_worked_out() {
    let mut failed = vec![];
    let all = cases();
    for case in &all {
        if let Err(why) = check(case) {
            failed.push(format!("[{}] {} => {}", case.area, case.input, why));
        }
    }
    assert!(failed.is_empty(), "{} of {} failed:\n{}", failed.len(), all.len(), failed.join("\n"));
}
