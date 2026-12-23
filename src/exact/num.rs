//! Numbers as people say them in each of Pano's languages: digits as speech recognition writes
//! them ("1,250.5", "1.250,5", "२५", "２５"), and number words ("twenty-five", "veinticinco",
//! "quatre-vingt-dix", "trentacinque", "二十五"). Only a number read whole counts: anything left
//! over makes it not a number.

/// A number written in digits, with this language's separators: in English, Hindi, Japanese and
/// Mandarin a comma groups thousands and a point is the decimal point; in Spanish, French,
/// Italian and Portuguese a comma is the decimal point and a point groups thousands when three
/// digits follow it. A leading minus counts.
pub fn digits(code: &str, s: &str) -> Option<f64> {
    let s: String = s.trim().chars().map(ascii_digit).collect();
    let s = s.replace(['\u{a0}', '\u{202f}'], "");
    let (neg, body) = match s.strip_prefix('-').or_else(|| s.strip_prefix('\u{2212}')) {
        Some(r) => (true, r.trim_start().to_string()),
        None => (false, s.clone()),
    };
    if body.is_empty() || !body.chars().all(|c| c.is_ascii_digit() || c == '.' || c == ',') {
        return None;
    }
    if !body.starts_with(|c: char| c.is_ascii_digit() || c == '.') {
        return None;
    }
    let comma_decimal = matches!(code, "es" | "fr" | "it" | "pt-BR");
    let (group, point) = if comma_decimal { ('.', ',') } else { (',', '.') };
    // Grouping marks only between groups of three digits.
    let parts: Vec<&str> = body.split(point).collect();
    if parts.len() > 2 {
        // "1.5.3" or "1,5,3": not one number. A point in a comma-decimal language that isn't
        // grouping is a decimal point too ("2.5" as speech recognition often writes it).
        return None;
    }
    let whole = parts[0];
    let groups: Vec<&str> = whole.split(group).collect();
    let mut int = String::new();
    if groups.len() > 1 {
        let grouped = !groups[0].is_empty() && groups[0].len() <= 3 && groups[1..].iter().all(|g| g.len() == 3);
        if !grouped {
            // One point or comma that isn't grouping, in a language where it's the other mark:
            // speech recognition wrote the decimal the other way ("2.5" in Spanish).
            if comma_decimal && groups.len() == 2 && parts.len() == 1 && !groups[1].is_empty() {
                let v: f64 = format!("{}.{}", groups[0], groups[1]).parse().ok()?;
                return Some(if neg { -v } else { v });
            }
            return None;
        }
    }
    for g in &groups {
        int.push_str(g);
    }
    let text = match parts.get(1) {
        Some(frac) if frac.chars().all(|c| c.is_ascii_digit()) && !frac.is_empty() => format!("{int}.{frac}"),
        Some(_) => return None,
        None => int,
    };
    let v: f64 = text.parse().ok()?;
    Some(if neg { -v } else { v })
}

/// Devanagari and full-width digits as ASCII ones; anything else as it is.
pub fn ascii_digit(c: char) -> char {
    match c as u32 {
        0x0966..=0x096F => char::from_digit(c as u32 - 0x0966, 10).unwrap_or(c),
        0xFF10..=0xFF19 => char::from_digit(c as u32 - 0xFF10, 10).unwrap_or(c),
        0xFF0E => '.',
        0xFF0C => ',',
        _ => c,
    }
}

/// A number in digits or words in this language ("25", "twenty-five", "a" for one before a
/// unit is the caller's).
pub fn number(code: &str, s: &str) -> Option<f64> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(v) = digits(code, s) {
        return Some(v);
    }
    match code {
        "ja" | "zh" => cjk(s),
        "hi" => hindi(s),
        "it" => italian(s),
        _ => spaced_words(code, s),
    }
}

/// A word's value: a number below a hundred, or a multiplier (a hundred, a thousand).
enum W {
    N(f64),
    Hundred,
    Thousand,
    Million,
    /// French "vingt" after "quatre": eighty.
    Vingt,
    /// Words that join ("and", "y", "et", "e"): nothing.
    Join,
}

fn word(code: &str, w: &str) -> Option<W> {
    let n = |v: f64| Some(W::N(v));
    match code {
        "en" => match w {
            "zero" => n(0.0),
            "one" => n(1.0),
            "two" => n(2.0),
            "three" => n(3.0),
            "four" => n(4.0),
            "five" => n(5.0),
            "six" => n(6.0),
            "seven" => n(7.0),
            "eight" => n(8.0),
            "nine" => n(9.0),
            "ten" => n(10.0),
            "eleven" => n(11.0),
            "twelve" => n(12.0),
            "thirteen" => n(13.0),
            "fourteen" => n(14.0),
            "fifteen" => n(15.0),
            "sixteen" => n(16.0),
            "seventeen" => n(17.0),
            "eighteen" => n(18.0),
            "nineteen" => n(19.0),
            "twenty" => n(20.0),
            "thirty" => n(30.0),
            "forty" => n(40.0),
            "fifty" => n(50.0),
            "sixty" => n(60.0),
            "seventy" => n(70.0),
            "eighty" => n(80.0),
            "ninety" => n(90.0),
            "hundred" => Some(W::Hundred),
            "thousand" => Some(W::Thousand),
            "million" => Some(W::Million),
            "and" => Some(W::Join),
            _ => None,
        },
        "es" => match w {
            "cero" => n(0.0),
            "uno" | "un" | "una" => n(1.0),
            "dos" => n(2.0),
            "tres" => n(3.0),
            "cuatro" => n(4.0),
            "cinco" => n(5.0),
            "seis" => n(6.0),
            "siete" => n(7.0),
            "ocho" => n(8.0),
            "nueve" => n(9.0),
            "diez" => n(10.0),
            "once" => n(11.0),
            "doce" => n(12.0),
            "trece" => n(13.0),
            "catorce" => n(14.0),
            "quince" => n(15.0),
            "dieciséis" | "dieciseis" => n(16.0),
            "diecisiete" => n(17.0),
            "dieciocho" => n(18.0),
            "diecinueve" => n(19.0),
            "veinte" => n(20.0),
            "veintiuno" | "veintiún" | "veintiun" | "veintiuna" => n(21.0),
            "veintidós" | "veintidos" => n(22.0),
            "veintitrés" | "veintitres" => n(23.0),
            "veinticuatro" => n(24.0),
            "veinticinco" => n(25.0),
            "veintiséis" | "veintiseis" => n(26.0),
            "veintisiete" => n(27.0),
            "veintiocho" => n(28.0),
            "veintinueve" => n(29.0),
            "treinta" => n(30.0),
            "cuarenta" => n(40.0),
            "cincuenta" => n(50.0),
            "sesenta" => n(60.0),
            "setenta" => n(70.0),
            "ochenta" => n(80.0),
            "noventa" => n(90.0),
            "cien" | "ciento" => Some(W::Hundred),
            "doscientos" | "doscientas" => n(200.0),
            "trescientos" | "trescientas" => n(300.0),
            "cuatrocientos" | "cuatrocientas" => n(400.0),
            "quinientos" | "quinientas" => n(500.0),
            "seiscientos" | "seiscientas" => n(600.0),
            "setecientos" | "setecientas" => n(700.0),
            "ochocientos" | "ochocientas" => n(800.0),
            "novecientos" | "novecientas" => n(900.0),
            "mil" => Some(W::Thousand),
            "millón" | "millon" | "millones" => Some(W::Million),
            "y" => Some(W::Join),
            _ => None,
        },
        "fr" => match w {
            "zéro" | "zero" => n(0.0),
            "un" | "une" => n(1.0),
            "deux" => n(2.0),
            "trois" => n(3.0),
            "quatre" => n(4.0),
            "cinq" => n(5.0),
            "six" => n(6.0),
            "sept" => n(7.0),
            "huit" => n(8.0),
            "neuf" => n(9.0),
            "dix" => n(10.0),
            "onze" => n(11.0),
            "douze" => n(12.0),
            "treize" => n(13.0),
            "quatorze" => n(14.0),
            "quinze" => n(15.0),
            "seize" => n(16.0),
            "vingt" | "vingts" => Some(W::Vingt),
            "trente" => n(30.0),
            "quarante" => n(40.0),
            "cinquante" => n(50.0),
            "soixante" => n(60.0),
            "cent" | "cents" => Some(W::Hundred),
            "mille" => Some(W::Thousand),
            "million" | "millions" => Some(W::Million),
            "et" => Some(W::Join),
            _ => None,
        },
        "pt-BR" => match w {
            "zero" => n(0.0),
            "um" | "uma" => n(1.0),
            "dois" | "duas" => n(2.0),
            "três" | "tres" => n(3.0),
            "quatro" => n(4.0),
            "cinco" => n(5.0),
            "seis" => n(6.0),
            "sete" => n(7.0),
            "oito" => n(8.0),
            "nove" => n(9.0),
            "dez" => n(10.0),
            "onze" => n(11.0),
            "doze" => n(12.0),
            "treze" => n(13.0),
            "catorze" | "quatorze" => n(14.0),
            "quinze" => n(15.0),
            "dezesseis" => n(16.0),
            "dezessete" => n(17.0),
            "dezoito" => n(18.0),
            "dezenove" => n(19.0),
            "vinte" => n(20.0),
            "trinta" => n(30.0),
            "quarenta" => n(40.0),
            "cinquenta" => n(50.0),
            "sessenta" => n(60.0),
            "setenta" => n(70.0),
            "oitenta" => n(80.0),
            "noventa" => n(90.0),
            "cem" | "cento" => Some(W::Hundred),
            "duzentos" | "duzentas" => n(200.0),
            "trezentos" | "trezentas" => n(300.0),
            "quatrocentos" | "quatrocentas" => n(400.0),
            "quinhentos" | "quinhentas" => n(500.0),
            "seiscentos" | "seiscentas" => n(600.0),
            "setecentos" | "setecentas" => n(700.0),
            "oitocentos" | "oitocentas" => n(800.0),
            "novecentos" | "novecentas" => n(900.0),
            "mil" => Some(W::Thousand),
            "milhão" | "milhao" | "milhões" | "milhoes" => Some(W::Million),
            "e" => Some(W::Join),
            _ => None,
        },
        _ => None,
    }
}

/// Number words in English, Spanish, French or Portuguese, written with spaces or hyphens
/// between them ("twenty-five", "treinta y cinco", "quatre-vingt-dix-sept", "cento e vinte").
fn spaced_words(code: &str, s: &str) -> Option<f64> {
    let words: Vec<&str> = s.split([' ', '-']).filter(|w| !w.is_empty()).collect();
    if words.is_empty() {
        return None;
    }
    let (mut total, mut cur, mut any) = (0.0f64, 0.0f64, false);
    let mut prev_four = false;
    for (i, w) in words.iter().enumerate() {
        let last = i + 1 == words.len();
        match word(code, w)? {
            W::N(v) => {
                cur += v;
                any = true;
                prev_four = v == 4.0 && code == "fr";
                continue;
            }
            W::Vingt => {
                // "quatre-vingt(s)" is 80; otherwise "vingt" is 20.
                if prev_four && cur % 100.0 == 4.0 {
                    cur += 76.0;
                } else {
                    cur += 20.0;
                }
                any = true;
            }
            W::Hundred => {
                cur = if cur == 0.0 { 100.0 } else { cur * 100.0 };
                any = true;
            }
            W::Thousand => {
                total += if cur == 0.0 { 1000.0 } else { cur * 1000.0 };
                cur = 0.0;
                any = true;
            }
            W::Million => {
                total += if cur == 0.0 { 1e6 } else { cur * 1e6 };
                cur = 0.0;
                any = true;
            }
            W::Join => {
                // A joining word only between number words.
                if i == 0 || last {
                    return None;
                }
            }
        }
        prev_four = false;
    }
    any.then_some(total + cur)
}

/// Italian writes a number as one word ("trentacinque", "centoventi", "duemila"): read in pieces,
/// the longest piece first.
fn italian(s: &str) -> Option<f64> {
    const PIECES: &[(&str, f64)] = &[
        ("diciassette", 17.0), ("diciannove", 19.0), ("quattordici", 14.0), ("diciotto", 18.0), ("cinquanta", 50.0), ("cinquant", 50.0),
        ("quaranta", 40.0), ("quarant", 40.0), ("sessanta", 60.0), ("sessant", 60.0), ("settanta", 70.0), ("settant", 70.0),
        ("ottanta", 80.0), ("ottant", 80.0), ("novanta", 90.0), ("novant", 90.0), ("quindici", 15.0), ("tredici", 13.0),
        ("quattro", 4.0), ("cinque", 5.0), ("undici", 11.0), ("dodici", 12.0), ("trenta", 30.0), ("trent", 30.0), ("sedici", 16.0),
        ("dieci", 10.0), ("venti", 20.0), ("vent", 20.0), ("sette", 7.0), ("nove", 9.0), ("otto", 8.0), ("zero", 0.0), ("uno", 1.0),
        ("una", 1.0), ("due", 2.0), ("tre", 3.0), ("tré", 3.0), ("sei", 6.0), ("un", 1.0),
    ];
    let words: Vec<&str> = s.split([' ', '-']).filter(|w| !w.is_empty()).collect();
    if words.is_empty() {
        return None;
    }
    let (mut total, mut cur, mut any) = (0.0f64, 0.0f64, false);
    for (i, w) in words.iter().enumerate() {
        if *w == "e" {
            if i == 0 || i + 1 == words.len() {
                return None;
            }
            continue;
        }
        let mut rest: &str = w;
        while !rest.is_empty() {
            if let Some(r) = rest.strip_prefix("mila").or_else(|| rest.strip_prefix("mille")) {
                total += if cur == 0.0 { 1000.0 } else { cur * 1000.0 };
                cur = 0.0;
                any = true;
                rest = r;
                continue;
            }
            // "centottanta" is cento + ottanta; otherwise "cento".
            let hundred = rest.strip_prefix("cent").filter(|r| r.starts_with("ott")).or_else(|| rest.strip_prefix("cento"));
            if let Some(r) = hundred {
                cur = if cur == 0.0 { 100.0 } else { cur * 100.0 };
                any = true;
                rest = r;
                continue;
            }
            let (p, v) = PIECES.iter().find(|(p, _)| rest.starts_with(p))?;
            cur += v;
            any = true;
            rest = &rest[p.len()..];
        }
    }
    any.then_some(total + cur)
}

/// Hindi's number words up to a hundred are each their own word: the common ones here (anything
/// else is written in digits by speech recognition, or goes to the AI).
fn hindi(s: &str) -> Option<f64> {
    const WORDS: &[(&str, f64)] = &[
        ("शून्य", 0.0), ("एक", 1.0), ("दो", 2.0), ("तीन", 3.0), ("चार", 4.0), ("पांच", 5.0), ("पाँच", 5.0), ("छह", 6.0), ("छः", 6.0),
        ("सात", 7.0), ("आठ", 8.0), ("नौ", 9.0), ("दस", 10.0), ("ग्यारह", 11.0), ("बारह", 12.0), ("तेरह", 13.0), ("चौदह", 14.0),
        ("पंद्रह", 15.0), ("पन्द्रह", 15.0), ("सोलह", 16.0), ("सत्रह", 17.0), ("अठारह", 18.0), ("उन्नीस", 19.0), ("बीस", 20.0),
        ("पच्चीस", 25.0), ("तीस", 30.0), ("पैंतीस", 35.0), ("चालीस", 40.0), ("पैंतालीस", 45.0), ("पचास", 50.0), ("साठ", 60.0),
        ("सत्तर", 70.0), ("अस्सी", 80.0), ("नब्बे", 90.0), ("सौ", 100.0), ("डेढ़", 1.5), ("डेढ", 1.5), ("ढाई", 2.5), ("आधा", 0.5),
        ("आधे", 0.5),
    ];
    let words: Vec<&str> = s.split_whitespace().collect();
    match words.as_slice() {
        [w] => WORDS.iter().find(|(x, _)| x == w).map(|(_, v)| *v),
        // "दो सौ", "एक हज़ार", "दो हजार".
        [a, b] => {
            let n = WORDS.iter().find(|(x, _)| x == a).map(|(_, v)| *v).or_else(|| digits("hi", a))?;
            match *b {
                "सौ" => Some(n * 100.0),
                "हज़ार" | "हजार" => Some(n * 1000.0),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Japanese and Mandarin numerals ("二十五", "三百", "一万二千", "两", "〇"), or digits mixed with
/// a multiplier ("3万").
fn cjk(s: &str) -> Option<f64> {
    let digit = |c: char| -> Option<f64> {
        Some(match c {
            '〇' | '零' => 0.0,
            '一' | '壱' => 1.0,
            '二' | '两' | '兩' | '弐' => 2.0,
            '三' => 3.0,
            '四' => 4.0,
            '五' => 5.0,
            '六' => 6.0,
            '七' => 7.0,
            '八' => 8.0,
            '九' => 9.0,
            _ => return None,
        })
    };
    let chars: Vec<char> = s.chars().filter(|c| !c.is_whitespace()).collect();
    if chars.is_empty() {
        return None;
    }
    let (mut total, mut section, mut cur): (f64, f64, Option<f64>) = (0.0, 0.0, None);
    let mut i = 0;
    let mut any = false;
    while i < chars.len() {
        let c = chars[i];
        if let Some(d) = digit(c) {
            // A run of digits ("二〇二六") reads as digits.
            cur = Some(cur.map_or(d, |v| v * 10.0 + d));
            any = true;
        } else if c.is_ascii_digit() {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            let t: String = chars[start..i].iter().collect();
            cur = Some(t.parse().ok()?);
            any = true;
            continue;
        } else {
            let unit = match c {
                '十' | '拾' => 10.0,
                '百' => 100.0,
                '千' => 1000.0,
                '万' | '萬' => 10_000.0,
                '亿' | '億' => 100_000_000.0,
                _ => return None,
            };
            if unit >= 10_000.0 {
                total += (section + cur.unwrap_or(0.0)).max(if section == 0.0 && cur.is_none() { 1.0 } else { 0.0 }) * unit;
                section = 0.0;
            } else {
                section += cur.unwrap_or(1.0) * unit;
            }
            cur = None;
            any = true;
        }
        i += 1;
    }
    any.then_some(total + section + cur.unwrap_or(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digits_follow_each_language() {
        assert_eq!(digits("en", "1,250.5"), Some(1250.5));
        assert_eq!(digits("en", "2.54"), Some(2.54));
        assert_eq!(digits("en", "1,25"), None);
        assert_eq!(digits("es", "1.250,5"), Some(1250.5));
        assert_eq!(digits("es", "2,5"), Some(2.5));
        assert_eq!(digits("es", "2.5"), Some(2.5));
        assert_eq!(digits("fr", "1500"), Some(1500.0));
        assert_eq!(digits("hi", "२५"), Some(25.0));
        assert_eq!(digits("ja", "２５"), Some(25.0));
        assert_eq!(digits("en", "-4"), Some(-4.0));
        assert_eq!(digits("en", "4a"), None);
    }

    #[test]
    fn words_in_each_language() {
        assert_eq!(number("en", "twenty-five"), Some(25.0));
        assert_eq!(number("en", "one hundred and five"), Some(105.0));
        assert_eq!(number("en", "two thousand"), Some(2000.0));
        assert_eq!(number("en", "and"), None);
        assert_eq!(number("en", "five apples"), None);
        assert_eq!(number("es", "treinta y cinco"), Some(35.0));
        assert_eq!(number("es", "ciento veinte"), Some(120.0));
        assert_eq!(number("es", "doscientos"), Some(200.0));
        assert_eq!(number("fr", "quatre-vingt-dix-sept"), Some(97.0));
        assert_eq!(number("fr", "soixante-dix"), Some(70.0));
        assert_eq!(number("fr", "vingt et un"), Some(21.0));
        assert_eq!(number("fr", "deux cents"), Some(200.0));
        assert_eq!(number("it", "trentacinque"), Some(35.0));
        assert_eq!(number("it", "ventuno"), Some(21.0));
        assert_eq!(number("it", "centoventi"), Some(120.0));
        assert_eq!(number("it", "duemila"), Some(2000.0));
        assert_eq!(number("pt-BR", "cento e vinte"), Some(120.0));
        assert_eq!(number("pt-BR", "duas"), Some(2.0));
        assert_eq!(number("hi", "पंद्रह"), Some(15.0));
        assert_eq!(number("hi", "दो सौ"), Some(200.0));
        assert_eq!(number("ja", "二十五"), Some(25.0));
        assert_eq!(number("ja", "三百"), Some(300.0));
        assert_eq!(number("zh", "一万二千"), Some(12000.0));
        assert_eq!(number("zh", "两"), Some(2.0));
        assert_eq!(number("zh", "十五"), Some(15.0));
    }
}
