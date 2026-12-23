//! Pano's answers in each of its languages: short spoken lines, with numbers, times and dates
//! written the way each language writes them. These are what the person hears and reads; none of
//! them is sent to an AI as an instruction.

use super::units::{self, Unit};
use super::battery::Power;
use chrono::{Datelike, NaiveDate, NaiveTime, Timelike};
use std::time::Duration;

/// A number as this language writes it: a decimal comma in Spanish, French, Italian and
/// Portuguese, a thousands comma in English. `decimals` at most, trailing zeros dropped.
pub fn number(code: &str, v: f64, decimals: usize) -> String {
    let v = if v == 0.0 { 0.0 } else { v };
    let s = format!("{:.*}", decimals, v);
    let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s };
    let s = if s == "-0" { "0".to_string() } else { s };
    let (int, frac) = match s.split_once('.') {
        Some((i, f)) => (i.to_string(), Some(f.to_string())),
        None => (s.clone(), None),
    };
    let comma = matches!(code, "es" | "fr" | "it" | "pt-BR");
    let int = if code == "en" { group(&int) } else { int };
    match frac {
        Some(f) => format!("{int}{}{f}", if comma { ',' } else { '.' }),
        None => int,
    }
}

fn group(int: &str) -> String {
    let (sign, digits) = int.strip_prefix('-').map(|d| ("-", d)).unwrap_or(("", int));
    if digits.len() <= 4 {
        return int.to_string();
    }
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    format!("{sign}{out}")
}

/// A sum's answer: whole numbers as they are, others to four decimal places; whether it was
/// rounded (then it's said as "about").
pub fn sum_value(code: &str, v: f64) -> (String, bool) {
    let r = (v * 1e4).round() / 1e4;
    let approx = (r - v).abs() > 1e-9 * v.abs().max(1.0);
    (number(code, r, 4), approx)
}

/// A measurement: three significant figures, but never fewer than its whole digits ("8.05",
/// "37.8", "6214", "0.0254"); whether it was rounded.
pub fn measure(code: &str, v: f64) -> (String, bool) {
    let a = v.abs();
    if a == 0.0 {
        return ("0".into(), false);
    }
    let whole_digits = if a >= 1.0 { a.log10().floor() as i32 + 1 } else { 0 };
    let decimals = if a >= 1.0 { (3 - whole_digits).max(0) } else { 2 - a.log10().floor() as i32 }.clamp(0, 12) as usize;
    let p = 10f64.powi(decimals as i32);
    let r = (v * p).round() / p;
    let approx = (r - v).abs() > 1e-9 * a.max(1.0);
    (number(code, r, decimals), approx)
}

pub(crate) fn month_name(code: &str, m: u32) -> &'static str {
    let i = (m as usize).clamp(1, 12) - 1;
    match code {
        "es" => ["enero", "febrero", "marzo", "abril", "mayo", "junio", "julio", "agosto", "septiembre", "octubre", "noviembre", "diciembre"][i],
        "fr" => ["janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre", "octobre", "novembre", "décembre"][i],
        "it" => ["gennaio", "febbraio", "marzo", "aprile", "maggio", "giugno", "luglio", "agosto", "settembre", "ottobre", "novembre", "dicembre"][i],
        "pt-BR" => ["janeiro", "fevereiro", "março", "abril", "maio", "junho", "julho", "agosto", "setembro", "outubro", "novembro", "dezembro"][i],
        "hi" => ["जनवरी", "फ़रवरी", "मार्च", "अप्रैल", "मई", "जून", "जुलाई", "अगस्त", "सितंबर", "अक्टूबर", "नवंबर", "दिसंबर"][i],
        _ => ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"][i],
    }
}

pub fn weekday_name(code: &str, d: NaiveDate) -> &'static str {
    let i = d.weekday().num_days_from_monday() as usize;
    match code {
        "es" => ["lunes", "martes", "miércoles", "jueves", "viernes", "sábado", "domingo"][i],
        "fr" => ["lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi", "dimanche"][i],
        "it" => ["lunedì", "martedì", "mercoledì", "giovedì", "venerdì", "sabato", "domenica"][i],
        "pt-BR" => ["segunda-feira", "terça-feira", "quarta-feira", "quinta-feira", "sexta-feira", "sábado", "domingo"][i],
        "hi" => ["सोमवार", "मंगलवार", "बुधवार", "गुरुवार", "शुक्रवार", "शनिवार", "रविवार"][i],
        "ja" => ["月曜日", "火曜日", "水曜日", "木曜日", "金曜日", "土曜日", "日曜日"][i],
        "zh" => ["星期一", "星期二", "星期三", "星期四", "星期五", "星期六", "星期日"][i],
        _ => ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"][i],
    }
}

/// "December 23", "23 de diciembre", "23 décembre", "12月23日".
pub fn day_month(code: &str, d: NaiveDate) -> String {
    let (m, n) = (d.month(), d.day());
    match code {
        "en" => format!("{} {n}", month_name(code, m)),
        "es" | "pt-BR" => format!("{n} de {}", month_name(code, m)),
        "fr" if n == 1 => format!("1er {}", month_name(code, m)),
        "fr" | "it" | "hi" => format!("{n} {}", month_name(code, m)),
        _ => format!("{m}月{n}日"),
    }
}

/// The time of day as a phrase that goes after the verb: "4:30 pm", "16:30", "16時30分".
pub(crate) fn clock_words(code: &str, t: NaiveTime) -> String {
    let (h, m) = (t.hour(), t.minute());
    match code {
        "en" => match (h, m) {
            (0, 0) => "midnight".into(),
            (12, 0) => "noon".into(),
            _ => {
                let h12 = if h % 12 == 0 { 12 } else { h % 12 };
                let half = if h < 12 { "am" } else { "pm" };
                if m == 0 { format!("{h12} {half}") } else { format!("{h12}:{m:02} {half}") }
            }
        },
        "ja" => if m == 0 { format!("{h}時") } else { format!("{h}時{m}分") },
        "zh" => if m == 0 { format!("{h}点整") } else { format!("{h}点{m:02}分") },
        "fr" => if m == 0 { format!("{h} heure{}", if h > 1 { "s" } else { "" }) } else { format!("{h}:{m:02}") },
        "pt-BR" => if m == 0 { format!("{h} hora{}", if h > 1 { "s" } else { "" }) } else { format!("{h}:{m:02}") },
        _ => if m == 0 { format!("{h}") } else { format!("{h}:{m:02}") },
    }
}

/// "It's 4:30 pm." and the like, for the time here.
pub fn time(code: &str, t: NaiveTime) -> String {
    let c = clock_words(code, t);
    let (h, m) = (t.hour(), t.minute());
    match code {
        "en" => format!("It's {c}."),
        "es" => match (h, m) {
            (0, 0) => "Es medianoche.".into(),
            (1, _) => format!("Es la {c}."),
            _ => format!("Son las {c}."),
        },
        "fr" => match (h, m) {
            (0, 0) => "Il est minuit.".into(),
            (12, 0) => "Il est midi.".into(),
            _ => format!("Il est {c}."),
        },
        "it" => match (h, m) {
            (0, 0) => "È mezzanotte.".into(),
            (12, 0) => "È mezzogiorno.".into(),
            (1, 0) => "È l'una.".into(),
            (1, _) => format!("È l'una e {m}."),
            _ => format!("Sono le {c}."),
        },
        "pt-BR" => match (h, m) {
            (0, 0) => "É meia-noite.".into(),
            (12, 0) => "É meio-dia.".into(),
            (0 | 1, _) => format!("É {c}."),
            _ => format!("São {c}."),
        },
        "hi" => format!("अभी {h}:{m:02} बजे हैं।"),
        "ja" => format!("今は{c}です。"),
        "zh" => format!("现在是{c}。"),
        _ => format!("It's {c}."),
    }
}

/// The time in another place: `day` is -1, 0 or 1 against the date here, with that day's
/// weekday said when it differs.
pub fn time_in(code: &str, place: &str, t: NaiveTime, date: NaiveDate, day: i64) -> String {
    let c = clock_words(code, t);
    let wd = weekday_name(code, date);
    let other = day != 0;
    let (h, m) = (t.hour(), t.minute());
    match code {
        "en" if other => format!("It's {c} on {wd} in {place}."),
        "en" => format!("It's {c} in {place}."),
        "es" => {
            let verb = if h == 1 { "es la" } else { "son las" };
            if other { format!("En {place} {verb} {c} del {wd}.") } else { format!("En {place} {verb} {c}.") }
        }
        "fr" if other => format!("À {place}, il est {c}, {wd}."),
        "fr" => format!("À {place}, il est {c}."),
        "it" => {
            let clause = if h == 1 { if m == 0 { "è l'una".to_string() } else { format!("è l'una e {m}") } } else { format!("sono le {c}") };
            if other { format!("A {place} {clause} di {wd}.") } else { format!("A {place} {clause}.") }
        }
        "pt-BR" => {
            let verb = if h <= 1 { "é" } else { "são" };
            if other { format!("Em {place} {verb} {c} de {wd}.") } else { format!("Em {place} {verb} {c}.") }
        }
        "hi" if other => format!("{place} में अभी {wd}, {h}:{m:02} बजे हैं।"),
        "hi" => format!("{place} में अभी {h}:{m:02} बजे हैं।"),
        "ja" if other => format!("{place}は今、{wd}の{c}です。"),
        "ja" => format!("{place}は今{c}です。"),
        "zh" if other => format!("{place}现在是{wd}{c}。"),
        "zh" => format!("{place}现在是{c}。"),
        _ => format!("It's {c} in {place}."),
    }
}

pub fn date(code: &str, d: NaiveDate) -> String {
    let wd = weekday_name(code, d);
    let dm = day_month(code, d);
    match code {
        "en" => format!("It's {wd}, {dm}."),
        "es" => format!("Hoy es {wd}, {dm}."),
        "fr" => format!("Nous sommes le {wd} {dm}."),
        "it" => format!("Oggi è {wd} {dm}."),
        "pt-BR" => format!("Hoje é {wd}, {dm}."),
        "hi" => format!("आज {wd}, {dm} है।"),
        "ja" => format!("今日は{dm}、{wd}です。"),
        "zh" => format!("今天是{dm}，{wd}。"),
        _ => format!("It's {wd}, {dm}."),
    }
}

pub fn weekday(code: &str, d: NaiveDate) -> String {
    let wd = weekday_name(code, d);
    match code {
        "en" => format!("It's {wd}."),
        "es" => format!("Hoy es {wd}."),
        "fr" => format!("Nous sommes {wd}."),
        "it" => format!("Oggi è {wd}."),
        "pt-BR" => format!("Hoje é {wd}."),
        "hi" => format!("आज {wd} है।"),
        "ja" => format!("今日は{wd}です。"),
        "zh" => format!("今天是{wd}。"),
        _ => format!("It's {wd}."),
    }
}

pub fn year(code: &str, d: NaiveDate) -> String {
    let y = d.year();
    match code {
        "es" => format!("Estamos en {y}."),
        "fr" => format!("Nous sommes en {y}."),
        "it" => format!("Siamo nel {y}."),
        "pt-BR" => format!("Estamos em {y}."),
        "hi" => format!("अभी {y} चल रहा है।"),
        "ja" => format!("今は{y}年です。"),
        "zh" => format!("现在是{y}年。"),
        _ => format!("It's {y}."),
    }
}

pub fn month(code: &str, d: NaiveDate) -> String {
    let m = month_name(code, d.month());
    match code {
        "es" => format!("Estamos en {m}."),
        "fr" => format!("Nous sommes en {m}."),
        "it" => format!("Siamo a {m}."),
        "pt-BR" => format!("Estamos em {m}."),
        "hi" => format!("अभी {m} चल रहा है।"),
        "ja" => format!("今は{}月です。", d.month()),
        "zh" => format!("现在是{}月。", d.month()),
        _ => format!("It's {m}."),
    }
}

/// Days until a day (`what` is how it's said back).
pub fn until(code: &str, what: &str, days: i64) -> String {
    let n = days;
    match (code, n) {
        ("es", 0) => format!("{what} es hoy."),
        ("es", 1) => format!("{what} es mañana."),
        ("es", _) => format!("Faltan {n} días para {what}."),
        ("fr", 0) => format!("{what}, c'est aujourd'hui."),
        ("fr", 1) => format!("{what}, c'est demain."),
        ("fr", _) => format!("{what}, c'est dans {n} jours."),
        ("it", 0) => format!("{what} è oggi."),
        ("it", 1) => format!("{what} è domani."),
        ("it", _) => format!("Mancano {n} giorni a {what}."),
        ("pt-BR", 0) => format!("{what} é hoje."),
        ("pt-BR", 1) => format!("{what} é amanhã."),
        ("pt-BR", _) => format!("Faltam {n} dias para {what}."),
        ("hi", 0) => format!("{what} आज है।"),
        ("hi", 1) => format!("{what} कल है।"),
        ("hi", _) => format!("{what} में {n} दिन बाकी हैं।"),
        ("ja", 0) => format!("{what}は今日です。"),
        ("ja", 1) => format!("{what}は明日です。"),
        ("ja", _) => format!("{what}まであと{n}日です。"),
        ("zh", 0) => format!("{what}就是今天。"),
        ("zh", 1) => format!("{what}是明天。"),
        ("zh", _) => format!("离{what}还有{n}天。"),
        (_, 0) => format!("{what} is today."),
        (_, 1) => format!("{what} is tomorrow."),
        _ => format!("{what} is in {n} days."),
    }
}

/// Days since a day.
pub fn since(code: &str, what: &str, days: i64) -> String {
    let n = days;
    match (code, n) {
        ("es", 0) => format!("{what} es hoy."),
        ("es", 1) => format!("{what} fue ayer."),
        ("es", _) => format!("{what} fue hace {n} días."),
        ("fr", 0) => format!("{what}, c'est aujourd'hui."),
        ("fr", 1) => format!("{what}, c'était hier."),
        ("fr", _) => format!("{what}, c'était il y a {n} jours."),
        ("it", 0) => format!("{what} è oggi."),
        ("it", 1) => format!("{what} è stato ieri."),
        ("it", _) => format!("{what} è stato {n} giorni fa."),
        ("pt-BR", 0) => format!("{what} é hoje."),
        ("pt-BR", 1) => format!("{what} foi ontem."),
        ("pt-BR", _) => format!("{what} foi há {n} dias."),
        ("hi", 0) => format!("{what} आज है।"),
        ("hi", 1) => format!("{what} कल था।"),
        ("hi", _) => format!("{what} को {n} दिन हो गए।"),
        ("ja", 0) => format!("{what}は今日です。"),
        ("ja", 1) => format!("{what}は昨日でした。"),
        ("ja", _) => format!("{what}から{n}日経ちました。"),
        ("zh", 0) => format!("{what}就是今天。"),
        ("zh", 1) => format!("{what}是昨天。"),
        ("zh", _) => format!("{what}已经过去{n}天了。"),
        (_, 0) => format!("{what} is today."),
        (_, 1) => format!("{what} was yesterday."),
        _ => format!("{what} was {n} days ago."),
    }
}

/// How long until a time of day: "That's in 2 hours and 15 minutes."
pub fn until_clock(code: &str, left: Duration) -> String {
    let d = span(code, round_minutes(left));
    match code {
        "es" => format!("Faltan {d}."),
        "fr" => format!("C'est dans {d}."),
        "it" => format!("Mancano {d}."),
        "pt-BR" => format!("Faltam {d}."),
        "hi" => format!("{d} बाकी हैं।"),
        "ja" => format!("あと{d}です。"),
        "zh" => format!("还有{d}。"),
        _ => format!("That's in {d}."),
    }
}

fn round_minutes(d: Duration) -> Duration {
    Duration::from_secs((d.as_secs() + 59) / 60 * 60)
}

/// A length of time in words: "1 hour and 30 minutes", "1 hora y 30 minutos", "1時間30分".
pub fn span(code: &str, d: Duration) -> String {
    let s = d.as_secs();
    let (h, m, sec) = (s / 3600, s / 60 % 60, s % 60);
    let unit = |n: u64, which: usize| -> String {
        let (one, many) = match (code, which) {
            ("es" | "pt-BR", 0) => ("hora", "horas"),
            ("es" | "pt-BR", 1) => ("minuto", "minutos"),
            ("es" | "pt-BR", _) => ("segundo", "segundos"),
            ("fr", 0) => ("heure", "heures"),
            ("fr", 1) => ("minute", "minutes"),
            ("fr", _) => ("seconde", "secondes"),
            ("it", 0) => ("ora", "ore"),
            ("it", 1) => ("minuto", "minuti"),
            ("it", _) => ("secondo", "secondi"),
            ("hi", 0) => ("घंटा", "घंटे"),
            ("hi", 1) => ("मिनट", "मिनट"),
            ("hi", _) => ("सेकंड", "सेकंड"),
            ("ja", 0) => ("時間", "時間"),
            ("ja", 1) => ("分", "分"),
            ("ja", _) => ("秒", "秒"),
            ("zh", 0) => ("小时", "小时"),
            ("zh", 1) => ("分钟", "分钟"),
            ("zh", _) => ("秒", "秒"),
            (_, 0) => ("hour", "hours"),
            (_, 1) => ("minute", "minutes"),
            _ => ("second", "seconds"),
        };
        let w = if n == 1 { one } else { many };
        if matches!(code, "ja" | "zh") { format!("{n}{w}") } else { format!("{n} {w}") }
    };
    let parts: Vec<String> = [(h, 0), (m, 1), (sec, 2)].iter().filter(|(n, _)| *n > 0).map(|(n, w)| unit(*n, *w)).collect();
    if parts.is_empty() {
        return unit(0, 2);
    }
    let and = match code {
        "es" => " y ",
        "fr" => " et ",
        "it" | "pt-BR" => " e ",
        "hi" => " ",
        "ja" | "zh" => "",
        _ => " and ",
    };
    match parts.len() {
        1 => parts[0].clone(),
        _ if matches!(code, "ja" | "zh" | "hi") => parts.join(and),
        n => format!("{}{and}{}", parts[..n - 1].join(", "), parts[n - 1]),
    }
}

pub fn calc(code: &str, v: f64) -> String {
    let (n, about) = sum_value(code, v);
    match (code, about) {
        ("es", false) => format!("Da {n}."),
        ("es", true) => format!("Da aproximadamente {n}."),
        ("fr", false) => format!("Ça fait {n}."),
        ("fr", true) => format!("Ça fait environ {n}."),
        ("it", false) => format!("Fa {n}."),
        ("it", true) => format!("Fa circa {n}."),
        ("pt-BR", false) => format!("Dá {n}."),
        ("pt-BR", true) => format!("Dá aproximadamente {n}."),
        ("hi", false) => format!("जवाब {n} है।"),
        ("hi", true) => format!("जवाब लगभग {n} है।"),
        ("ja", false) => format!("{n}です。"),
        ("ja", true) => format!("約{n}です。"),
        ("zh", false) => format!("等于{n}。"),
        ("zh", true) => format!("约等于{n}。"),
        (_, false) => format!("That's {n}."),
        _ => format!("That's about {n}."),
    }
}

/// "That's 25%." (English only asks this way.)
pub fn percent(code: &str, v: f64) -> String {
    let (n, about) = sum_value(code, v);
    if about { format!("That's about {n}%.") } else { format!("That's {n}%.") }
}

fn money(code: &str, v: f64, sym: Option<&str>) -> String {
    let n = if (v - v.round()).abs() < 1e-9 { number(code, v.round(), 0) } else { format!("{}", number(code, v, 2)) };
    // Two decimals when there are any ("6.80", not "6.8").
    let n = match n.split_once(['.', ',']) {
        Some((_, f)) if f.len() == 1 => format!("{n}0"),
        _ => n,
    };
    match sym {
        Some("€") if code != "en" => format!("{n} €"),
        Some(s) => format!("{s}{n}"),
        None => n,
    }
}

fn pct_words(code: &str, p: f64) -> String {
    let n = number(code, p, 2);
    match code {
        "es" => format!("{n} por ciento"),
        "fr" => format!("{n} pour cent"),
        "it" => format!("{n} per cento"),
        "pt-BR" => format!("{n} por cento"),
        "hi" => format!("{n} प्रतिशत"),
        "ja" => format!("{n}パーセント"),
        "zh" => format!("百分之{n}"),
        _ => format!("{n}%"),
    }
}

pub fn tip(code: &str, pct: f64, amount: f64, sym: Option<&str>) -> String {
    let t = (amount * pct / 100.0 * 100.0).round() / 100.0;
    let total = ((amount + t) * 100.0).round() / 100.0;
    let (p, a, t, total) = (pct_words(code, pct), money(code, amount, sym), money(code, t, sym), money(code, total, sym));
    match code {
        "es" => format!("Una propina del {p} sobre {a} son {t}; en total, {total}."),
        "fr" => format!("Un pourboire de {p} sur {a}, c'est {t}, donc {total} au total."),
        "it" => format!("Una mancia del {p} su {a} è {t}, quindi {total} in totale."),
        "pt-BR" => format!("Uma gorjeta de {p} sobre {a} dá {t}, então {total} no total."),
        _ => format!("A {p} tip on {a} is {t}, so {total} in total."),
    }
}

pub fn convert(code: &str, n: f64, from: &Unit, v: f64, to: &Unit) -> Option<String> {
    let (an, a_about) = measure(code, n);
    let a = units::with_number(from, code, &an, an == "1" && !a_about)?;
    let (bn, about) = measure(code, v);
    let b = units::with_number(to, code, &bn, bn == "1" && !about)?;
    let one = an == "1";
    Some(match (code, about) {
        ("es", false) => format!("{a} {} {b}.", if one { "es" } else { "son" }),
        ("es", true) => format!("{a} {} aproximadamente {b}.", if one { "es" } else { "son" }),
        ("fr", false) => format!("{a}, ça fait {b}."),
        ("fr", true) => format!("{a}, ça fait environ {b}."),
        ("it", false) => format!("{a} {} {b}.", if one { "è" } else { "sono" }),
        ("it", true) => format!("{a} {} circa {b}.", if one { "è" } else { "sono" }),
        ("pt-BR", false) => format!("{a} {} {b}.", if one { "é" } else { "são" }),
        ("pt-BR", true) => format!("{a} {} cerca de {b}.", if one { "é" } else { "são" }),
        ("hi", false) => format!("{a} {b} के बराबर है।"),
        ("hi", true) => format!("{a} लगभग {b} के बराबर है।"),
        ("ja", false) => format!("{a}は{b}です。"),
        ("ja", true) => format!("{a}は約{b}です。"),
        ("zh", false) => format!("{a}等于{b}。"),
        ("zh", true) => format!("{a}约等于{b}。"),
        (_, false) => format!("{a} is {b}."),
        _ => format!("{a} is about {b}."),
    })
}

pub fn timer_set(code: &str, d: Duration) -> String {
    let s = span(code, d);
    match code {
        "es" => format!("Temporizador de {s} en marcha."),
        "fr" => format!("Minuteur de {s} lancé."),
        "it" => format!("Timer di {s} avviato."),
        "pt-BR" => format!("Timer de {s} iniciado."),
        "hi" => format!("{s} का टाइमर शुरू।"),
        "ja" => format!("{s}のタイマーをセットしました。"),
        "zh" => format!("已设置{s}的计时器。"),
        _ => format!("Timer set for {s}."),
    }
}

/// Time left, rounded to the second under ten minutes and to the minute above.
fn left_span(code: &str, d: Duration) -> String {
    let secs = d.as_secs() + u64::from(d.subsec_nanos() > 0);
    let d = if secs >= 600 { Duration::from_secs((secs + 30) / 60 * 60) } else { Duration::from_secs(secs) };
    span(code, d)
}

/// The time left on the timers (soonest first).
pub fn timer_left(code: &str, left: &[(Duration, Duration)]) -> String {
    let Some((next, _)) = left.first() else { return no_timer(code) };
    let d = left_span(code, *next);
    let one = d.starts_with("1 ") && !d.contains(',') && !d.contains(" and ") && !d.contains(" y ") && !d.contains(" e ") && !d.contains(" et ");
    let n = left.len();
    match (code, n) {
        ("es", 1) => format!("{} {d}.", if one { "Queda" } else { "Quedan" }),
        ("es", _) => format!("Hay {n} temporizadores; el próximo termina en {d}."),
        ("fr", 1) => format!("Il reste {d}."),
        ("fr", _) => format!("Il y a {n} minuteurs ; le prochain se termine dans {d}."),
        ("it", 1) => format!("{} {d}.", if one { "Manca" } else { "Mancano" }),
        ("it", _) => format!("Ci sono {n} timer; il prossimo finisce tra {d}."),
        ("pt-BR", 1) => format!("{} {d}.", if one { "Falta" } else { "Faltam" }),
        ("pt-BR", _) => format!("Há {n} timers; o próximo termina em {d}."),
        ("hi", 1) => format!("{d} बाकी हैं।"),
        ("hi", _) => format!("{n} टाइमर चल रहे हैं; अगला {d} में खत्म होगा।"),
        ("ja", 1) => format!("残り{d}です。"),
        ("ja", _) => format!("タイマーは{n}個です。次は残り{d}です。"),
        ("zh", 1) => format!("还剩{d}。"),
        ("zh", _) => format!("有{n}个计时器，下一个还剩{d}。"),
        (_, 1) => format!("{d} left."),
        _ => format!("You have {n} timers. The next one ends in {d}."),
    }
}

pub fn no_timer(code: &str) -> String {
    match code {
        "es" => "No hay ningún temporizador en marcha.",
        "fr" => "Aucun minuteur n'est en cours.",
        "it" => "Non c'è nessun timer attivo.",
        "pt-BR" => "Não há nenhum timer ativo.",
        "hi" => "कोई टाइमर नहीं चल रहा है।",
        "ja" => "動いているタイマーはありません。",
        "zh" => "现在没有计时器。",
        _ => "There's no timer running.",
    }
    .to_string()
}

pub fn timer_cancelled(code: &str, n: usize) -> String {
    if n == 0 {
        return no_timer(code);
    }
    match (code, n) {
        ("es", 1) => "Temporizador cancelado.".into(),
        ("es", _) => format!("Cancelados los {n} temporizadores."),
        ("fr", 1) => "Minuteur annulé.".into(),
        ("fr", _) => format!("Les {n} minuteurs sont annulés."),
        ("it", 1) => "Timer annullato.".into(),
        ("it", _) => format!("Annullati tutti i {n} timer."),
        ("pt-BR", 1) => "Timer cancelado.".into(),
        ("pt-BR", _) => format!("Os {n} timers foram cancelados."),
        ("hi", 1) => "टाइमर बंद कर दिया।".into(),
        ("hi", _) => format!("सभी {n} टाइमर बंद कर दिए।"),
        ("ja", 1) => "タイマーをキャンセルしました。".into(),
        ("ja", _) => format!("{n}個のタイマーをすべてキャンセルしました。"),
        ("zh", 1) => "计时器已取消。".into(),
        ("zh", _) => format!("{n}个计时器都已取消。"),
        (_, 1) => "Timer cancelled.".into(),
        _ => format!("All {n} timers cancelled."),
    }
}

/// A timer's end, then what it was for when it has a label ("Call mom.").
pub fn timer_done(code: &str, d: Duration, label: Option<&str>) -> String {
    let done = timer_ended(code, d);
    match label.map(str::trim).filter(|l| !l.is_empty()) {
        Some(l) => {
            let l = super::cap_first(l.to_string());
            let end = if l.ends_with(['.', '!', '?', '。', '！', '？', '।']) { "" } else if matches!(code, "ja" | "zh") { "。" } else if code == "hi" { "।" } else { "." };
            let gap = if matches!(code, "ja" | "zh") { "" } else { " " };
            format!("{done}{gap}{l}{end}")
        }
        None => done,
    }
}

fn timer_ended(code: &str, d: Duration) -> String {
    let s = span(code, d);
    match code {
        "es" => format!("Se acabó el temporizador de {s}."),
        "fr" => format!("Le minuteur de {s} est terminé."),
        "it" => format!("Il timer di {s} è finito."),
        "pt-BR" => format!("O timer de {s} terminou."),
        "hi" => format!("{s} का टाइमर पूरा हुआ।"),
        "ja" => format!("{s}のタイマーが終わりました。"),
        "zh" => format!("{s}的计时器时间到了。"),
        _ => format!("Your timer for {s} is done."),
    }
}

/// The bar's word for a timer.
pub fn timer_label(code: &str) -> &'static str {
    match code {
        "es" => "Temporizador",
        "fr" => "Minuteur",
        "hi" => "टाइमर",
        "ja" => "タイマー",
        "zh" => "计时器",
        _ => "Timer",
    }
}

pub fn battery(code: &str, p: Option<Power>) -> String {
    match p {
        None => cant_read(code),
        Some(Power::NoBattery) => no_battery(code),
        Some(Power::Battery { percent, charging, plugged }) => {
            let pc = pct_words(code, percent as f64);
            match code {
                "es" => format!("La batería está al {pc}{}.", if charging { " y cargando" } else if plugged { " y enchufada" } else { "" }),
                "fr" => format!("La batterie est à {pc}{}.", if charging { ", en charge" } else if plugged { ", branchée" } else { "" }),
                "it" => format!("La batteria è al {pc}{}.", if charging { " e in carica" } else if plugged { " ed è collegata" } else { "" }),
                "pt-BR" => format!("A bateria está em {pc}{}.", if charging { " e carregando" } else if plugged { " e na tomada" } else { "" }),
                "hi" => format!("बैटरी {pc} है{}।", if charging { " और चार्ज हो रही है" } else { "" }),
                "ja" => format!("バッテリーは{pc}です{}。", if charging { "。充電中です" } else { "" }),
                "zh" => format!("电池电量{pc}{}。", if charging { "，正在充电" } else { "" }),
                _ => format!("Your battery is at {pc}{}.", if charging { " and charging" } else if plugged { " and plugged in" } else { "" }),
            }
        }
    }
}

pub fn charging(code: &str, p: Option<Power>) -> String {
    match p {
        None => cant_read(code),
        Some(Power::NoBattery) => no_battery(code),
        Some(Power::Battery { percent, charging, plugged }) => {
            let pc = pct_words(code, percent as f64);
            match (code, charging, plugged) {
                ("es", true, _) => format!("Sí, se está cargando. Está al {pc}."),
                ("es", false, true) => format!("Está enchufado, al {pc}."),
                ("es", _, _) => format!("No, no se está cargando. Está al {pc}."),
                ("fr", true, _) => format!("Oui, il est en charge, à {pc}."),
                ("fr", false, true) => format!("Il est branché, à {pc}."),
                ("fr", _, _) => format!("Non, il n'est pas en charge. Il est à {pc}."),
                ("it", true, _) => format!("Sì, è in carica, al {pc}."),
                ("it", false, true) => format!("È collegato, al {pc}."),
                ("it", _, _) => format!("No, non è in carica. È al {pc}."),
                ("pt-BR", true, _) => format!("Sim, está carregando, em {pc}."),
                ("pt-BR", false, true) => format!("Está na tomada, em {pc}."),
                ("pt-BR", _, _) => format!("Não, não está carregando. Está em {pc}."),
                ("hi", true, _) => format!("हाँ, चार्ज हो रहा है। बैटरी {pc} है।"),
                ("hi", false, true) => format!("चार्जर लगा है, बैटरी {pc} है।"),
                ("hi", _, _) => format!("नहीं, चार्ज नहीं हो रहा। बैटरी {pc} है।"),
                ("ja", true, _) => format!("はい、充電中です。今{pc}です。"),
                ("ja", false, true) => format!("電源につながっていて、{pc}です。"),
                ("ja", _, _) => format!("いいえ、充電していません。今{pc}です。"),
                ("zh", true, _) => format!("是的，正在充电，电量{pc}。"),
                ("zh", false, true) => format!("已接通电源，电量{pc}。"),
                ("zh", _, _) => format!("没有在充电，电量{pc}。"),
                (_, true, _) => format!("Yes, it's charging. It's at {pc}."),
                (_, false, true) => format!("It's plugged in, at {pc}."),
                _ => format!("No, it's not charging. It's at {pc}."),
            }
        }
    }
}

fn no_battery(code: &str) -> String {
    match code {
        "es" => "Este equipo no tiene batería.",
        "fr" => "Cet ordinateur n'a pas de batterie.",
        "it" => "Questo computer non ha una batteria.",
        "pt-BR" => "Este computador não tem bateria.",
        "hi" => "इस कंप्यूटर में बैटरी नहीं है।",
        "ja" => "このコンピューターにはバッテリーがありません。",
        "zh" => "这台电脑没有电池。",
        _ => "This computer doesn't have a battery.",
    }
    .to_string()
}

fn cant_read(code: &str) -> String {
    match code {
        "es" => "No puedo leer la batería de este equipo.",
        "fr" => "Je n'arrive pas à lire la batterie de cet ordinateur.",
        "it" => "Non riesco a leggere la batteria di questo computer.",
        "pt-BR" => "Não consigo ler a bateria deste computador.",
        "hi" => "मैं इस कंप्यूटर की बैटरी नहीं पढ़ पा रही।",
        "ja" => "このコンピューターのバッテリーを読み取れません。",
        "zh" => "我读不到这台电脑的电池信息。",
        _ => "I can't read the battery on this computer.",
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_follow_each_language() {
        assert_eq!(number("en", 1234567.5, 2), "1,234,567.5");
        assert_eq!(number("en", 1000.0, 0), "1000");
        assert_eq!(number("en", 10000.0, 0), "10,000");
        assert_eq!(number("es", 8.05, 2), "8,05");
        assert_eq!(number("fr", 12000.0, 0), "12000");
        assert_eq!(number("ja", 2.5, 1), "2.5");
        assert_eq!(number("en", -0.0, 0), "0");
    }

    /// Measurements keep three significant figures, never losing whole digits, and say when
    /// they're rounded.
    #[test]
    fn measurement_precision() {
        assert_eq!(measure("en", 8.04672), ("8.05".into(), true));
        assert_eq!(measure("en", 2.54), ("2.54".into(), false));
        assert_eq!(measure("en", 6213.71), ("6214".into(), true));
        assert_eq!(measure("en", 37.7778), ("37.8".into(), true));
        assert_eq!(measure("en", 0.0254), ("0.0254".into(), false));
        assert_eq!(measure("en", 100.0), ("100".into(), false));
        assert_eq!(measure("en", 1609.344), ("1609".into(), true));
        assert_eq!(measure("en", -40.0), ("-40".into(), false));
        assert_eq!(sum_value("en", 0.1 + 0.2), ("0.3".into(), false));
        assert_eq!(sum_value("en", 1.0 / 3.0), ("0.3333".into(), true));
    }

    #[test]
    fn spans_in_every_language() {
        let d = Duration::from_secs(5400);
        assert_eq!(span("en", d), "1 hour and 30 minutes");
        assert_eq!(span("en", Duration::from_secs(3725)), "1 hour, 2 minutes and 5 seconds");
        assert_eq!(span("es", d), "1 hora y 30 minutos");
        assert_eq!(span("fr", d), "1 heure et 30 minutes");
        assert_eq!(span("it", d), "1 ora e 30 minuti");
        assert_eq!(span("pt-BR", Duration::from_secs(300)), "5 minutos");
        assert_eq!(span("hi", d), "1 घंटा 30 मिनट");
        assert_eq!(span("ja", d), "1時間30分");
        assert_eq!(span("zh", d), "1小时30分钟");
    }
}
