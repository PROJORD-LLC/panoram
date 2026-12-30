//! Maths signs said as words, in the sentence's language, before each language's own pronunciation
//! step: "12 × 4 = 48" is "12 times 4 equals 48", "10 ÷ 2" is "10 divided by 2". A sign is read
//! only where it sits between two things it can join (numbers, brackets, or single letters with
//! spaces round the sign), so "Ctrl+C", "well-known", "C++" and "3/4" keep their own readings.
//! English "1920×1080" with nothing else of a sum in the sentence stays a size ("1920 by 1080",
//! normalize.rs).

/// The words for each sign in one language; None leaves the sign to the language's own step.
struct Words {
    times: &'static str,
    divided: &'static str,
    plus: &'static str,
    minus: &'static str,
    equals: &'static str,
    not_equal: Option<&'static str>,
    less: Option<&'static str>,
    more: Option<&'static str>,
    at_most: Option<&'static str>,
    at_least: Option<&'static str>,
    plus_minus: Option<&'static str>,
    power: Option<&'static str>,
    root: Option<&'static str>,
    squared: Option<&'static str>,
    cubed: Option<&'static str>,
}

/// The word for sign `c` in `lang`, from the same table sentences use; None where the language
/// says it in another order or the sign isn't in the table.
pub(crate) fn sign_word(lang: &str, c: char) -> Option<&'static str> {
    let w = words(lang)?;
    match c {
        '×' | '·' => Some(w.times),
        '÷' => Some(w.divided),
        '+' => Some(w.plus),
        '−' | '-' => Some(w.minus),
        '=' => Some(w.equals),
        '≠' => w.not_equal,
        '<' => w.less,
        '>' => w.more,
        '≤' => w.at_most,
        '≥' => w.at_least,
        '±' => w.plus_minus,
        _ => None,
    }
}

/// "to the power of", "the square root of", "squared" and "cubed" in `lang`, where the language
/// puts them where the sign is.
pub(crate) fn power_words(lang: &str) -> [Option<&'static str>; 4] {
    words(lang).map(|w| [w.power, w.root, w.squared, w.cubed]).unwrap_or([None; 4])
}

fn words(lang: &str) -> Option<Words> {
    Some(match lang {
        "en" => Words {
            times: "times",
            divided: "divided by",
            plus: "plus",
            minus: "minus",
            equals: "equals",
            not_equal: Some("is not equal to"),
            less: Some("is less than"),
            more: Some("is greater than"),
            at_most: Some("is less than or equal to"),
            at_least: Some("is greater than or equal to"),
            plus_minus: Some("plus or minus"),
            power: Some("to the power of"),
            root: Some("the square root of"),
            squared: Some("squared"),
            cubed: Some("cubed"),
        },
        "es" => Words {
            times: "por",
            divided: "dividido entre",
            plus: "más",
            minus: "menos",
            equals: "es igual a",
            not_equal: Some("no es igual a"),
            less: Some("es menor que"),
            more: Some("es mayor que"),
            at_most: Some("es menor o igual que"),
            at_least: Some("es mayor o igual que"),
            plus_minus: Some("más o menos"),
            power: Some("elevado a"),
            root: Some("la raíz cuadrada de"),
            squared: Some("al cuadrado"),
            cubed: Some("al cubo"),
        },
        "fr" => Words {
            times: "fois",
            divided: "divisé par",
            plus: "plus",
            minus: "moins",
            equals: "égale",
            not_equal: Some("n'est pas égal à"),
            less: Some("est inférieur à"),
            more: Some("est supérieur à"),
            at_most: Some("est inférieur ou égal à"),
            at_least: Some("est supérieur ou égal à"),
            plus_minus: Some("plus ou moins"),
            power: Some("puissance"),
            root: Some("la racine carrée de"),
            squared: Some("au carré"),
            cubed: Some("au cube"),
        },
        "it" => Words {
            times: "per",
            divided: "diviso",
            plus: "più",
            minus: "meno",
            equals: "uguale a",
            not_equal: Some("è diverso da"),
            less: Some("è minore di"),
            more: Some("è maggiore di"),
            at_most: Some("è minore o uguale a"),
            at_least: Some("è maggiore o uguale a"),
            plus_minus: Some("più o meno"),
            power: Some("elevato alla"),
            root: Some("la radice quadrata di"),
            squared: Some("al quadrato"),
            cubed: Some("al cubo"),
        },
        "pt-BR" => Words {
            times: "vezes",
            divided: "dividido por",
            plus: "mais",
            minus: "menos",
            equals: "é igual a",
            not_equal: Some("é diferente de"),
            less: Some("é menor que"),
            more: Some("é maior que"),
            at_most: Some("é menor ou igual a"),
            at_least: Some("é maior ou igual a"),
            plus_minus: Some("mais ou menos"),
            power: Some("elevado a"),
            root: Some("a raiz quadrada de"),
            squared: Some("ao quadrado"),
            cubed: Some("ao cubo"),
        },
        // Hindi, Japanese and Mandarin put comparisons and powers in another order than the sign's,
        // so only the signs read in place are said here.
        "hi" => Words {
            times: "गुणा",
            divided: "भाग",
            plus: "जमा",
            minus: "घटा",
            equals: "बराबर",
            not_equal: None,
            less: None,
            more: None,
            at_most: None,
            at_least: None,
            plus_minus: None,
            power: None,
            root: None,
            squared: None,
            cubed: None,
        },
        "ja" => Words {
            times: "かける",
            divided: "わる",
            plus: "たす",
            minus: "ひく",
            equals: "イコール",
            not_equal: None,
            less: None,
            more: None,
            at_most: None,
            at_least: None,
            plus_minus: None,
            power: None,
            root: None,
            squared: None,
            cubed: None,
        },
        "zh" => Words {
            times: "乘以",
            divided: "除以",
            plus: "加",
            minus: "减",
            equals: "等于",
            not_equal: None,
            less: None,
            more: None,
            at_most: None,
            at_least: None,
            plus_minus: None,
            power: None,
            root: None,
            squared: None,
            cubed: None,
        },
        _ => return None,
    })
}

/// What a sign has round it: the nearest other characters on each side, and whether a space
/// separates it from each.
struct Around {
    left: Option<char>,
    right: Option<char>,
    spaced: bool,
}

fn around(chars: &[char], i: usize) -> Around {
    let left_space = i > 0 && chars[i - 1].is_whitespace();
    let right_space = i + 1 < chars.len() && chars[i + 1].is_whitespace();
    let left = chars[..i].iter().rev().find(|c| !c.is_whitespace()).copied();
    let right = chars[i + 1..].iter().find(|c| !c.is_whitespace()).copied();
    Around { left, right, spaced: left_space && right_space }
}

fn number_end(c: Option<char>) -> bool {
    c.is_some_and(|c| c.is_ascii_digit() || c == ')' || c == '²' || c == '³')
}

fn number_start(c: Option<char>) -> bool {
    c.is_some_and(|c| c.is_ascii_digit() || c == '(' || c == '√' || c == '−')
}

fn letter(c: Option<char>) -> bool {
    c.is_some_and(|c| c.is_alphabetic())
}

/// Whether a sign joins what's round it: numbers on both sides, or with spaces round the sign,
/// numbers or letters ("2x + 3 = 7", "a = b").
fn joins(a: &Around) -> bool {
    (number_end(a.left) && number_start(a.right)) || (a.spaced && (number_end(a.left) || letter(a.left)) && (number_start(a.right) || letter(a.right)))
}

/// The sentence with its maths signs as words in `lang` (a voice's language code); unchanged for
/// a language with no words here.
pub fn say(text: &str, lang: &str) -> String {
    let Some(w) = words(lang) else { return text.to_string() };
    if !text.chars().any(|c| "×÷*·⋅+−-=≠≤≥<>±/^²³√".contains(c)) {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    // A sum: an equals sign, or a sign only sums use. Then "×" between numbers is times, not a size.
    let sum = chars.iter().any(|&c| "=÷−±√".contains(c));
    let mut out = String::with_capacity(text.len() + 16);
    let word = |out: &mut String, w: &str| {
        let trimmed = out.trim_end().len();
        out.truncate(trimmed);
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(w);
        out.push(' ');
    };
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let a = around(&chars, i);
        let said: Option<&str> = match c {
            '÷' if a.left.is_some() && a.right.is_some() => Some(w.divided),
            '×' if joins(&a) => {
                let size = lang == "en" && !sum && !a.spaced;
                if size { None } else { Some(w.times) }
            }
            '*' | '·' | '⋅' if joins(&a) => Some(w.times),
            '+' if joins(&a) && chars.get(i + 1) != Some(&'+') => Some(w.plus),
            '−' if joins(&a) || (number_start(a.right) && !number_end(a.left)) => Some(w.minus),
            '-' if a.spaced && number_end(a.left) && number_start(a.right) => Some(w.minus),
            '=' if joins(&a) && chars.get(i + 1) != Some(&'=') && (i == 0 || chars[i - 1] != '=') => Some(w.equals),
            '≠' if joins(&a) => w.not_equal,
            '≤' if joins(&a) => w.at_most,
            '≥' if joins(&a) => w.at_least,
            '<' if a.spaced && number_end(a.left) && number_start(a.right) => w.less,
            '>' if a.spaced && number_end(a.left) && number_start(a.right) => w.more,
            '±' if number_start(a.right) => w.plus_minus,
            '/' if a.spaced && number_end(a.left) && number_start(a.right) => Some(w.divided),
            '^' if joins(&a) => w.power,
            '²' if number_end(a.left) || letter(a.left) => w.squared,
            '³' if number_end(a.left) || letter(a.left) => w.cubed,
            '√' if number_start(a.right) || letter(a.right) => w.root,
            _ => None,
        };
        match said {
            Some(s) => {
                word(&mut out, s);
                // The spaces after the sign are the one already added.
                while i + 1 < chars.len() && chars[i + 1].is_whitespace() {
                    i += 1;
                }
            }
            None => out.push(c),
        }
        i += 1;
    }
    out.trim_end().to_string() + &text[text.trim_end().len()..]
}

#[cfg(test)]
mod tests {
    use super::say;

    #[test]
    fn maths_signs_are_said_as_words() {
        for (written, said) in [
            ("12 × 4 = 48", "12 times 4 equals 48"),
            ("10 ÷ 2 = 5.", "10 divided by 2 equals 5."),
            ("That's 100÷4.", "That's 100 divided by 4."),
            ("7 − 3 is 4", "7 minus 3 is 4"),
            ("It's −5 outside.", "It's minus 5 outside."),
            ("12 - 4 = 8", "12 minus 4 equals 8"),
            ("2 + 2 = 4", "2 plus 2 equals 4"),
            ("3 * 7 = 21", "3 times 7 equals 21"),
            ("2x + 3 = 7", "2x plus 3 equals 7"),
            ("12 / 4 = 3", "12 divided by 4 equals 3"),
            ("2^10 = 1024", "2 to the power of 10 equals 1024"),
            ("5² = 25", "5 squared equals 25"),
            ("√16 = 4", "the square root of 16 equals 4"),
            ("3 ≠ 4", "3 is not equal to 4"),
            ("3 < 4", "3 is less than 4"),
            ("±2", "plus or minus 2"),
            ("(2 + 3) × 4 = 20", "(2 plus 3) times 4 equals 20"),
        ] {
            assert_eq!(say(written, "en"), said, "{written}");
        }
    }

    #[test]
    fn signs_that_arent_maths_keep_their_own_reading() {
        for text in [
            "A 1920×1080 screen.",
            "Press Ctrl+C to copy.",
            "A well-known 3-4 day trip.",
            "Learn C++ today.",
            "Mix 3/4 cup.",
            "Use a == b in code.",
            "Pages 1-2",
            "Call +1 555 0100.",
            "x < y",
        ] {
            assert_eq!(say(text, "en"), text, "{text}");
        }
    }

    #[test]
    fn each_language_says_its_own_words() {
        assert_eq!(say("12 × 4 = 48", "es"), "12 por 4 es igual a 48");
        assert_eq!(say("10 ÷ 2 = 5", "fr"), "10 divisé par 2 égale 5");
        assert_eq!(say("7 − 3 = 4", "it"), "7 meno 3 uguale a 4");
        assert_eq!(say("6 × 7 = 42", "pt-BR"), "6 vezes 7 é igual a 42");
        assert_eq!(say("6 × 7 = 42", "hi"), "6 गुणा 7 बराबर 42");
        assert_eq!(say("6 × 7 = 42", "ja"), "6 かける 7 イコール 42");
        assert_eq!(say("6 ÷ 3 = 2", "zh"), "6 除以 3 等于 2");
        assert_eq!(say("1920×1080", "es"), "1920 por 1080");
        assert_eq!(say("6 × 7", "xx"), "6 × 7");
    }
}
