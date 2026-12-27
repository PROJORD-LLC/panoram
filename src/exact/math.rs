//! Sums said in words or symbols ("15 times 7", "veinte entre cuatro", "2 to the power of 10",
//! "the square root of 81", "十五乘以七"): each language's operator words become symbols, every
//! number between them must read as a number, and the whole must parse. At least one operator:
//! a number alone isn't a sum.

use super::num;

/// Operator words, longest first within each language so "multiplied by" wins over "by".
fn ops(code: &str) -> &'static [(&'static str, &'static str)] {
    match code {
        "en" => &[
            ("to the power of", "^"), ("multiplied by", "*"), ("the square root of", "√"), ("square root of", "√"), ("percent of", "%of"),
            ("per cent of", "%of"), ("divided by", "/"), ("raised to", "^"), ("% of", "%of"), ("squared", "²"), ("cubed", "³"),
            ("times", "*"), ("plus", "+"), ("minus", "-"), ("over", "/"), ("x", "*"),
        ],
        "es" => &[
            ("la raíz cuadrada de", "√"), ("raíz cuadrada de", "√"), ("raiz cuadrada de", "√"), ("multiplicado por", "*"), ("dividido entre", "/"),
            ("dividido por", "/"), ("por ciento de", "%of"), ("elevado a la", "^"), ("elevado a", "^"), ("al cuadrado", "²"), ("al cubo", "³"),
            ("% de", "%of"), ("dividido", "/"), ("entre", "/"), ("menos", "-"), ("veces", "*"), ("más", "+"), ("mas", "+"), ("por", "*"),
            ("x", "*"),
        ],
        "fr" => &[
            ("la racine carrée de", "√"), ("racine carrée de", "√"), ("à la puissance", "^"), ("multiplié par", "*"), ("pour cent de", "%of"),
            ("divisé par", "/"), ("puissance", "^"), ("au carré", "²"), ("au cube", "³"), ("% de", "%of"), ("moins", "-"), ("fois", "*"),
            ("plus", "+"), ("sur", "/"), ("x", "*"),
        ],
        "it" => &[
            ("la radice quadrata di", "√"), ("radice quadrata di", "√"), ("moltiplicato per", "*"), ("per cento di", "%of"), ("percento di", "%of"),
            ("elevato alla", "^"), ("elevato a", "^"), ("al quadrato", "²"), ("al cubo", "³"), ("diviso per", "/"), ("% di", "%of"),
            ("diviso", "/"), ("volte", "*"), ("meno", "-"), ("più", "+"), ("piu", "+"), ("per", "*"), ("x", "*"),
        ],
        "pt-BR" => &[
            ("a raiz quadrada de", "√"), ("raiz quadrada de", "√"), ("multiplicado por", "*"), ("por cento de", "%of"), ("dividido por", "/"),
            ("elevado a", "^"), ("ao quadrado", "²"), ("ao cubo", "³"), ("% de", "%of"), ("vezes", "*"), ("menos", "-"), ("mais", "+"),
            ("sobre", "/"), ("x", "*"),
        ],
        "hi" => &[
            ("डिवाइडेड बाय", "/"), ("का वर्ग", "²"), ("का घन", "³"), ("प्लस", "+"), ("जोड़", "+"), ("माइनस", "-"), ("घटा", "-"),
            ("गुणा", "*"), ("गुणे", "*"), ("टाइम्स", "*"), ("भाग", "/"), ("बटा", "/"), ("x", "*"),
        ],
        "ja" => &[
            ("の二乗", "²"), ("の2乗", "²"), ("の三乗", "³"), ("の3乗", "³"), ("足す", "+"), ("たす", "+"), ("プラス", "+"), ("引く", "-"),
            ("ひく", "-"), ("マイナス", "-"), ("掛ける", "*"), ("かける", "*"), ("割る", "/"), ("わる", "/"),
        ],
        "zh" => &[
            ("的平方", "²"), ("的立方", "³"), ("加上", "+"), ("减去", "-"), ("乘以", "*"), ("除以", "/"), ("加", "+"), ("减", "-"),
            ("乘", "*"),
        ],
        _ => &[],
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Num(f64),
    Op(char),
}

/// The symbols people type or speech recognition writes, as the parser's.
fn symbol(c: char) -> Option<char> {
    Some(match c {
        '+' => '+',
        '-' | '\u{2212}' => '-',
        '*' | '×' | '·' => '*',
        '/' | '÷' => '/',
        '^' => '^',
        '(' | '（' => '(',
        ')' | '）' => ')',
        '²' => '²',
        '³' => '³',
        '√' => '√',
        _ => return None,
    })
}

/// The tokens of `s` in this language, or None when a piece isn't a number or an operator.
fn tokens(code: &str, s: &str) -> Option<Vec<Tok>> {
    let spaced = !matches!(code, "ja" | "zh");
    // Operator words become marked symbols ("%of" is one: '%').
    let mut t = s.to_lowercase();
    for (w, sym) in ops(code) {
        let mark = format!(" \u{1}{} ", if *sym == "%of" { "%" } else { sym });
        t = if spaced && w.chars().all(|c| c.is_alphabetic() || c == ' ' || is_mark(c)) {
            replace_words(&t, w, &mark)
        } else {
            t.replace(w, &mark)
        };
    }
    let mut out = Vec::new();
    let mut piece = String::new();
    let flush = |piece: &mut String, out: &mut Vec<Tok>| -> Option<()> {
        let p = piece.trim();
        if !p.is_empty() {
            out.push(Tok::Num(num::number(code, p)?));
        }
        piece.clear();
        Some(())
    };
    let chars: Vec<char> = t.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\u{1}' {
            flush(&mut piece, &mut out)?;
            let op = *chars.get(i + 1)?;
            out.push(Tok::Op(op));
            i += 2;
            continue;
        }
        // A minus right before a digit with nothing before it is the number's sign; anywhere
        // else it's an operator, as are the other symbols.
        if let Some(sym) = symbol(c) {
            let sign = sym == '-' && piece.trim().is_empty() && !matches!(out.last(), Some(Tok::Num(_)) | Some(Tok::Op(')')) | Some(Tok::Op('²')) | Some(Tok::Op('³')));
            if !sign {
                flush(&mut piece, &mut out)?;
                out.push(Tok::Op(sym));
                i += 1;
                continue;
            }
        }
        piece.push(c);
        i += 1;
    }
    flush(&mut piece, &mut out)?;
    Some(out)
}

fn is_mark(c: char) -> bool {
    matches!(c as u32, 0x0900..=0x097F)
}

/// `text` with every whole-word `word` replaced.
fn replace_words(text: &str, word: &str, with: &str) -> String {
    let padded = format!(" {text} ");
    let needle = format!(" {word} ");
    padded.replace(&needle, &format!(" {with} ")).trim().to_string()
}

/// The value of a sum said in this language, when the whole of it is one.
pub fn eval(code: &str, s: &str) -> Option<f64> {
    let toks = tokens(code, s)?;
    if !toks.iter().any(|t| matches!(t, Tok::Op(c) if *c != '(' && *c != ')')) {
        return None;
    }
    // Worked out by the one maths core (algebra), exactly: 0.1 + 0.2 is 0.3.
    let mut text = String::new();
    let mut prev_value = false;
    for t in &toks {
        match t {
            Tok::Num(v) => {
                // Two numbers in a row aren't a sum ("5 10").
                if prev_value {
                    return None;
                }
                text.push_str(&format!(" ({v}) "));
                prev_value = true;
            }
            Tok::Op(c) => {
                text.push_str(match c {
                    '%' => "/100*",
                    '²' => "^2",
                    '³' => "^3",
                    '+' => "+",
                    '-' => "-",
                    '*' => "*",
                    '/' => "/",
                    '^' => "^",
                    '(' => "(",
                    ')' => ")",
                    '√' => "√",
                    _ => return None,
                });
                prev_value = matches!(c, ')' | '²' | '³');
            }
        }
    }
    let e = super::algebra::parse::parse(&text).ok()?;
    let v = super::algebra::simplify::simplify(&e);
    if v.has_undef() {
        return None;
    }
    let c = v.value()?;
    (c.im == 0.0 && c.re.is_finite()).then_some(c.re)
}
