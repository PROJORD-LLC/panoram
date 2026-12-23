//! Days and times named in each of Pano's languages, for "how many days until…" and "how long
//! since…": a date ("December 31", "el 25 de diciembre", "12月25日"), a holiday on a fixed date
//! (Christmas, New Year's Day, Halloween), a day of the week, or a time of day ("5 pm").
//! Holidays that move (Easter, Thanksgiving, Lunar New Year) aren't here: they're the AI's.

use chrono::{Datelike, NaiveDate, NaiveTime, Weekday};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Target {
    /// A month and day, and the year when it was said.
    Day { month: u32, day: u32, year: Option<i32> },
    Weekday(Weekday),
    /// A time of day.
    Clock(NaiveTime),
}

impl Target {
    /// The date meant, from `today`: the next one (or today) looking ahead, the last one (or
    /// today) looking back. None for a time of day.
    pub fn date(self, today: NaiveDate, ahead: bool) -> Option<NaiveDate> {
        match self {
            Target::Day { month, day, year: Some(y) } => NaiveDate::from_ymd_opt(y, month, day),
            Target::Day { month, day, year: None } => {
                let this = NaiveDate::from_ymd_opt(today.year(), month, day);
                let other = NaiveDate::from_ymd_opt(today.year() + if ahead { 1 } else { -1 }, month, day);
                match this {
                    Some(d) if (ahead && d >= today) || (!ahead && d <= today) => Some(d),
                    // February 29th in a year without one: the next (or last) leap year's.
                    _ => other.or_else(|| (2..=8).map(|k| today.year() + if ahead { k } else { -k }).find_map(|y| NaiveDate::from_ymd_opt(y, month, day))),
                }
            }
            Target::Weekday(w) => {
                let diff = (w.num_days_from_monday() as i64 - today.weekday().num_days_from_monday() as i64).rem_euclid(7);
                if ahead {
                    // "Until Friday" on a Friday: a week.
                    Some(today + chrono::Duration::days(if diff == 0 { 7 } else { diff }))
                } else {
                    let back = (7 - diff) % 7;
                    Some(today - chrono::Duration::days(if back == 0 { 7 } else { back }))
                }
            }
            Target::Clock(_) => None,
        }
    }
}

/// Month names by language (lower case), January first.
fn months(code: &str) -> &'static [&'static [&'static str]] {
    match code {
        "en" => &[&["january", "jan"], &["february", "feb"], &["march", "mar"], &["april", "apr"], &["may"], &["june", "jun"], &["july", "jul"], &["august", "aug"], &["september", "sept", "sep"], &["october", "oct"], &["november", "nov"], &["december", "dec"]],
        "es" => &[&["enero"], &["febrero"], &["marzo"], &["abril"], &["mayo"], &["junio"], &["julio"], &["agosto"], &["septiembre", "setiembre"], &["octubre"], &["noviembre"], &["diciembre"]],
        "fr" => &[&["janvier"], &["février", "fevrier"], &["mars"], &["avril"], &["mai"], &["juin"], &["juillet"], &["août", "aout"], &["septembre"], &["octobre"], &["novembre"], &["décembre", "decembre"]],
        "it" => &[&["gennaio"], &["febbraio"], &["marzo"], &["aprile"], &["maggio"], &["giugno"], &["luglio"], &["agosto"], &["settembre"], &["ottobre"], &["novembre"], &["dicembre"]],
        "pt-BR" => &[&["janeiro"], &["fevereiro"], &["março", "marco"], &["abril"], &["maio"], &["junho"], &["julho"], &["agosto"], &["setembro"], &["outubro"], &["novembro"], &["dezembro"]],
        "hi" => &[&["जनवरी"], &["फ़रवरी", "फरवरी"], &["मार्च"], &["अप्रैल"], &["मई"], &["जून"], &["जुलाई"], &["अगस्त"], &["सितंबर", "सितम्बर"], &["अक्टूबर"], &["नवंबर", "नवम्बर"], &["दिसंबर", "दिसम्बर"]],
        _ => &[],
    }
}

/// Weekday names by language, Monday first.
pub fn weekdays(code: &str) -> &'static [&'static [&'static str]] {
    match code {
        "en" => &[&["monday"], &["tuesday"], &["wednesday"], &["thursday"], &["friday"], &["saturday"], &["sunday"]],
        "es" => &[&["lunes"], &["martes"], &["miércoles", "miercoles"], &["jueves"], &["viernes"], &["sábado", "sabado"], &["domingo"]],
        "fr" => &[&["lundi"], &["mardi"], &["mercredi"], &["jeudi"], &["vendredi"], &["samedi"], &["dimanche"]],
        "it" => &[&["lunedì", "lunedi"], &["martedì", "martedi"], &["mercoledì", "mercoledi"], &["giovedì", "giovedi"], &["venerdì", "venerdi"], &["sabato"], &["domenica"]],
        "pt-BR" => &[&["segunda-feira", "segunda feira", "segunda"], &["terça-feira", "terça feira", "terça", "terca"], &["quarta-feira", "quarta feira", "quarta"], &["quinta-feira", "quinta feira", "quinta"], &["sexta-feira", "sexta feira", "sexta"], &["sábado", "sabado"], &["domingo"]],
        "hi" => &[&["सोमवार"], &["मंगलवार"], &["बुधवार"], &["गुरुवार", "बृहस्पतिवार"], &["शुक्रवार"], &["शनिवार"], &["रविवार", "इतवार"]],
        "ja" => &[&["月曜日", "月曜"], &["火曜日", "火曜"], &["水曜日", "水曜"], &["木曜日", "木曜"], &["金曜日", "金曜"], &["土曜日", "土曜"], &["日曜日", "日曜"]],
        "zh" => &[&["星期一", "周一", "礼拜一"], &["星期二", "周二", "礼拜二"], &["星期三", "周三", "礼拜三"], &["星期四", "周四", "礼拜四"], &["星期五", "周五", "礼拜五"], &["星期六", "周六", "礼拜六"], &["星期日", "星期天", "周日", "礼拜天", "礼拜日"]],
        _ => &[],
    }
}

/// Holidays on a fixed date, by language: (names, month, day).
fn holidays(code: &str) -> &'static [(&'static [&'static str], u32, u32)] {
    match code {
        "en" => &[
            (&["christmas", "christmas day", "xmas"], 12, 25), (&["christmas eve"], 12, 24), (&["new year's eve", "new years eve", "new year eve"], 12, 31),
            (&["new year's", "new years", "new year's day", "new years day", "new year", "the new year"], 1, 1), (&["halloween"], 10, 31),
            (&["valentine's day", "valentines day", "valentine's", "valentines"], 2, 14), (&["the fourth of july", "fourth of july", "independence day", "july 4th"], 7, 4),
            (&["st patrick's day", "saint patrick's day", "st patricks day", "st. patrick's day"], 3, 17), (&["boxing day"], 12, 26), (&["the end of the year", "the end of the year"], 12, 31),
        ],
        "es" => &[
            (&["navidad", "la navidad", "el día de navidad"], 12, 25), (&["nochebuena", "la nochebuena"], 12, 24), (&["nochevieja", "la nochevieja", "fin de año", "fin de año"], 12, 31),
            (&["año nuevo", "el año nuevo", "el día de año nuevo"], 1, 1), (&["halloween"], 10, 31), (&["san valentín", "san valentin", "el día de san valentín", "el día de los enamorados"], 2, 14),
            (&["el día de reyes", "día de reyes", "reyes"], 1, 6),
        ],
        "fr" => &[
            (&["noël", "noel"], 12, 25), (&["le réveillon de noël", "la veille de noël"], 12, 24), (&["la saint-sylvestre", "la saint sylvestre", "le réveillon du nouvel an", "la fin de l'année"], 12, 31),
            (&["le nouvel an", "nouvel an", "le jour de l'an", "jour de l'an"], 1, 1), (&["halloween"], 10, 31), (&["la saint-valentin", "la saint valentin", "saint-valentin", "saint valentin"], 2, 14),
            (&["le 14 juillet", "la fête nationale"], 7, 14),
        ],
        "it" => &[
            (&["natale"], 12, 25), (&["la vigilia di natale", "vigilia di natale"], 12, 24), (&["capodanno"], 1, 1), (&["san silvestro", "la fine dell'anno"], 12, 31),
            (&["halloween"], 10, 31), (&["san valentino"], 2, 14), (&["l'epifania", "epifania", "la befana"], 1, 6), (&["ferragosto"], 8, 15),
        ],
        "pt-BR" => &[
            (&["natal", "o natal"], 12, 25), (&["véspera de natal", "a véspera de natal"], 12, 24), (&["réveillon", "o réveillon", "o fim do ano", "fim do ano"], 12, 31),
            (&["ano novo", "o ano novo"], 1, 1), (&["halloween", "dia das bruxas", "o dia das bruxas"], 10, 31), (&["dia dos namorados", "o dia dos namorados"], 6, 12),
        ],
        "hi" => &[(&["क्रिसमस"], 12, 25), (&["नया साल", "नए साल", "नये साल"], 1, 1), (&["हैलोवीन"], 10, 31), (&["वैलेंटाइन डे"], 2, 14), (&["स्वतंत्रता दिवस"], 8, 15), (&["गणतंत्र दिवस"], 1, 26)],
        "ja" => &[(&["クリスマス"], 12, 25), (&["クリスマスイブ", "クリスマス・イブ"], 12, 24), (&["大晦日", "おおみそか"], 12, 31), (&["元日", "元旦", "お正月", "正月"], 1, 1), (&["ハロウィン", "ハロウィーン"], 10, 31), (&["バレンタインデー", "バレンタイン"], 2, 14)],
        "zh" => &[(&["圣诞节", "圣诞"], 12, 25), (&["平安夜"], 12, 24), (&["元旦"], 1, 1), (&["万圣节"], 10, 31), (&["跨年"], 12, 31), (&["国庆节", "国庆"], 10, 1)],
        _ => &[],
    }
}

/// Whether this is a holiday's name in this language ("christmas", "la navidad").
pub fn is_holiday(code: &str, s: &str) -> bool {
    let s = s.trim().to_lowercase();
    holidays(code).iter().any(|(names, _, _)| names.contains(&s.as_str()))
}

fn index_of(list: &[&[&str]], w: &str) -> Option<u32> {
    list.iter().position(|names| names.contains(&w)).map(|i| i as u32)
}

/// A day number: "25", "25th", "1er", "1º", or its words (English ordinals up to 31).
fn day_number(code: &str, s: &str) -> Option<u32> {
    let s = s.trim().trim_start_matches("the ");
    let core = s
        .trim_end_matches("st")
        .trim_end_matches("nd")
        .trim_end_matches("rd")
        .trim_end_matches("th")
        .trim_end_matches("er")
        .trim_end_matches(['º', '°', 'o']);
    let n = core.parse::<u32>().ok().or_else(|| {
        const ORD: &[&str] = &[
            "first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth", "tenth", "eleventh", "twelfth", "thirteenth", "fourteenth",
            "fifteenth", "sixteenth", "seventeenth", "eighteenth", "nineteenth", "twentieth",
        ];
        if code == "en" {
            if let Some(i) = ORD.iter().position(|o| *o == s) {
                return Some(i as u32 + 1);
            }
            if let Some(r) = s.strip_prefix("twenty ").or_else(|| s.strip_prefix("twenty-")) {
                return ORD.iter().position(|o| *o == r).filter(|i| *i < 9).map(|i| 21 + i as u32);
            }
            if s == "thirtieth" {
                return Some(30);
            }
            if s == "thirty first" || s == "thirty-first" {
                return Some(31);
            }
        }
        if matches!(code, "fr") && s == "premier" {
            return Some(1);
        }
        if matches!(code, "es" | "pt-BR") && (s == "primero" || s == "primeiro") {
            return Some(1);
        }
        super::num::number(code, s).filter(|v| v.fract() == 0.0 && *v >= 1.0).map(|v| v as u32)
    })?;
    (1..=31).contains(&n).then_some(n)
}

fn year(s: &str) -> Option<i32> {
    let y: i32 = s.trim().parse().ok()?;
    (1900..=2200).contains(&y).then_some(y)
}

/// A day, holiday, weekday or time of day said in this language.
pub fn target(code: &str, s: &str) -> Option<Target> {
    let s = s.trim().trim_end_matches(['?', '.', '!', '？', '。']).trim();
    let lower = s.to_lowercase();
    let s = lower.as_str();
    for (names, m, d) in holidays(code) {
        if names.contains(&s) {
            return Some(Target::Day { month: *m, day: *d, year: None });
        }
    }
    if let Some(t) = clock(code, s) {
        return Some(Target::Clock(t));
    }
    match code {
        "ja" | "zh" => cjk_day(code, s),
        _ => spaced_day(code, s),
    }
}

fn spaced_day(code: &str, s: &str) -> Option<Target> {
    // Articles and "next"/"this" before a weekday ("el viernes", "next friday", "ce vendredi").
    let words: Vec<&str> = s.split_whitespace().collect();
    let skip: &[&str] = match code {
        "en" => &["the", "this", "next", "on"],
        "es" => &["el", "este", "próximo", "proximo", "la"],
        "fr" => &["le", "ce", "prochain", "la"],
        "it" => &["il", "lo", "la", "questo", "prossimo", "l'"],
        "pt-BR" => &["o", "a", "este", "esta", "próximo", "próxima", "proximo", "proxima"],
        "hi" => &["अगले", "इस", "अगला"],
        _ => &[],
    };
    let core: Vec<&str> = words.iter().copied().filter(|w| !skip.contains(w)).collect();
    let joined = core.join(" ");
    if let Some(i) = index_of(weekdays(code), &joined) {
        return Some(Target::Weekday(Weekday::try_from(i as u8).ok()?));
    }
    // Dates: "december 25", "december 25th 2027", "25 december", "the 25th of december",
    // "25 de diciembre", "25 de diciembre de 2027", "le 25 décembre", "25 दिसंबर".
    let filler: &[&str] = match code {
        "en" => &["of", ","],
        "es" | "pt-BR" => &["de", "del"],
        "fr" => &[],
        "it" => &[],
        _ => &[],
    };
    let parts: Vec<&str> = core.iter().map(|w| w.trim_end_matches(',')).filter(|w| !filler.contains(w) && !w.is_empty()).collect();
    let mlist = months(code);
    let mi = parts.iter().position(|w| index_of(mlist, w).is_some())?;
    let month = index_of(mlist, parts[mi])? + 1;
    let (day, rest): (u32, Vec<&str>) = if mi == 0 {
        // Month first ("december 25 2027").
        let d = day_number(code, parts.get(1)?)?;
        (d, parts[2..].to_vec())
    } else {
        let d = day_number(code, &parts[..mi].join(" "))?;
        (d, parts[mi + 1..].to_vec())
    };
    let year = match rest.as_slice() {
        [] => None,
        [y] => Some(year(y)?),
        _ => return None,
    };
    // A date that doesn't exist ("February 30") isn't one.
    NaiveDate::from_ymd_opt(year.unwrap_or(2024), month, day)?;
    Some(Target::Day { month, day, year })
}

/// "12月25日", "2027年1月1日", "星期五", "金曜日", "下周五".
fn cjk_day(code: &str, s: &str) -> Option<Target> {
    let s = s.trim_start_matches("这个").trim_start_matches("下个").trim_start_matches("下").trim_start_matches("今度の").trim_start_matches("次の").trim_start_matches("今週の").trim_start_matches("来週の");
    if let Some(i) = index_of(weekdays(code), s) {
        return Some(Target::Weekday(Weekday::try_from(i as u8).ok()?));
    }
    let (year, rest) = match s.split_once('年') {
        Some((y, r)) => (Some(super::num::number(code, y).filter(|v| (1900.0..=2200.0).contains(v))? as i32), r),
        None => (None, s),
    };
    let (m, rest) = rest.split_once('月')?;
    let d = rest.strip_suffix('日').or_else(|| rest.strip_suffix('号')).or_else(|| rest.strip_suffix('號'))?;
    let month = super::num::number(code, m)? as u32;
    let day = super::num::number(code, d)? as u32;
    NaiveDate::from_ymd_opt(year.unwrap_or(2024), month, day)?;
    Some(Target::Day { month, day, year })
}

/// A time of day: "5 pm", "5:30 pm", "17:30", "noon", "midnight", "las 5", "17h30", "5時".
pub fn clock(code: &str, s: &str) -> Option<NaiveTime> {
    let s = s.trim();
    let named = match (code, s) {
        ("en", "noon" | "midday") | ("es", "mediodía" | "el mediodía") | ("fr", "midi") | ("it", "mezzogiorno") | ("pt-BR", "meio-dia" | "meio dia") => Some(12),
        ("en", "midnight") | ("es", "medianoche" | "la medianoche") | ("fr", "minuit") | ("it", "mezzanotte") | ("pt-BR", "meia-noite" | "meia noite") => Some(0),
        _ => None,
    };
    if let Some(h) = named {
        return NaiveTime::from_hms_opt(h, 0, 0);
    }
    match code {
        "ja" | "zh" => {
            let (h, rest) = s.split_once('時').or_else(|| s.split_once('点'))?;
            let mut h = super::num::number(code, h.trim_start_matches("午後").trim_start_matches("下午").trim_start_matches("晚上"))? as u32;
            if (s.starts_with("午後") || s.starts_with("下午") || s.starts_with("晚上")) && h < 12 {
                h += 12;
            }
            let m = match rest.trim_end_matches('分').trim_end_matches("钟") {
                "" => 0,
                "半" => 30,
                r => super::num::number(code, r)? as u32,
            };
            NaiveTime::from_hms_opt(h, m, 0)
        }
        _ => {
            let words: Vec<&str> = s.split_whitespace().collect();
            let words: Vec<&str> = words.into_iter().filter(|w| !["at", "las", "la", "à", "alle", "le", "às", "as", "a"].contains(w)).collect();
            let (time, half) = match words.as_slice() {
                [t] if t.len() > 2 && t.ends_with("am") => (*t, Some(false)),
                [t] if t.len() > 2 && t.ends_with("pm") => (*t, Some(true)),
                [t] => (*t, None),
                [t, ap] if ["am", "a.m.", "a m"].contains(ap) => (*t, Some(false)),
                [t, ap] if ["pm", "p.m.", "p m"].contains(ap) => (*t, Some(true)),
                [t, a, m] if (*a == "a" || *a == "p") && *m == "m" => (*t, Some(*a == "p")),
                _ => return None,
            };
            let time = time.trim_end_matches("am").trim_end_matches("pm");
            let (h, m) = match time.split_once([':', 'h', '.']) {
                Some((h, m)) => (h.parse::<u32>().ok()?, if m.is_empty() { 0 } else { m.parse::<u32>().ok()? }),
                // A bare number is a time only with am or pm ("5 pm"), or "17h".
                None if half.is_some() => (time.parse::<u32>().ok()?, 0),
                None => return None,
            };
            let h = match half {
                Some(pm) if (1..=12).contains(&h) => (h % 12) + if pm { 12 } else { 0 },
                Some(_) => return None,
                None => h,
            };
            NaiveTime::from_hms_opt(h, m, 0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(m: u32, d: u32) -> Option<Target> {
        Some(Target::Day { month: m, day: d, year: None })
    }

    #[test]
    fn days_in_every_language() {
        assert_eq!(target("en", "christmas"), day(12, 25));
        assert_eq!(target("en", "December 31st"), day(12, 31));
        assert_eq!(target("en", "the 4th of July"), day(7, 4));
        assert_eq!(target("en", "march 3 2027"), Some(Target::Day { month: 3, day: 3, year: Some(2027) }));
        assert_eq!(target("en", "friday"), Some(Target::Weekday(Weekday::Fri)));
        assert_eq!(target("en", "next friday"), Some(Target::Weekday(Weekday::Fri)));
        assert_eq!(target("en", "february 30"), None);
        assert_eq!(target("en", "my birthday"), None);
        assert_eq!(target("es", "navidad"), day(12, 25));
        assert_eq!(target("es", "el 6 de enero"), day(1, 6));
        assert_eq!(target("fr", "le 14 juillet"), day(7, 14));
        assert_eq!(target("fr", "1er mai"), day(5, 1));
        assert_eq!(target("it", "25 dicembre"), day(12, 25));
        assert_eq!(target("pt-BR", "25 de dezembro"), day(12, 25));
        assert_eq!(target("hi", "25 दिसंबर"), day(12, 25));
        assert_eq!(target("ja", "12月25日"), day(12, 25));
        assert_eq!(target("ja", "クリスマス"), day(12, 25));
        assert_eq!(target("zh", "十二月二十五日"), day(12, 25));
        assert_eq!(target("zh", "1月1号"), day(1, 1));
        assert_eq!(target("en", "5 pm"), Some(Target::Clock(NaiveTime::from_hms_opt(17, 0, 0).unwrap())));
        assert_eq!(target("en", "5:30pm"), Some(Target::Clock(NaiveTime::from_hms_opt(17, 30, 0).unwrap())));
        assert_eq!(target("en", "noon"), Some(Target::Clock(NaiveTime::from_hms_opt(12, 0, 0).unwrap())));
        assert_eq!(target("fr", "17h30"), Some(Target::Clock(NaiveTime::from_hms_opt(17, 30, 0).unwrap())));
        assert_eq!(target("en", "5"), None);
    }

    #[test]
    fn next_and_last() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 23).unwrap();
        let xmas = Target::Day { month: 12, day: 25, year: None };
        assert_eq!(xmas.date(today, true), NaiveDate::from_ymd_opt(2026, 12, 25));
        assert_eq!(xmas.date(today, false), NaiveDate::from_ymd_opt(2025, 12, 25));
        let halloween = Target::Day { month: 10, day: 31, year: None };
        assert_eq!(halloween.date(today, true), NaiveDate::from_ymd_opt(2027, 10, 31));
        // Wednesday the 23rd: Friday is in 2 days, last Friday was 5 days ago, Wednesday is a week.
        assert_eq!(Target::Weekday(Weekday::Fri).date(today, true), NaiveDate::from_ymd_opt(2026, 12, 25));
        assert_eq!(Target::Weekday(Weekday::Fri).date(today, false), NaiveDate::from_ymd_opt(2026, 12, 18));
        assert_eq!(Target::Weekday(Weekday::Wed).date(today, true), NaiveDate::from_ymd_opt(2026, 12, 30));
        // February 29th comes in 2028.
        let leap = Target::Day { month: 2, day: 29, year: None };
        assert_eq!(leap.date(today, true), NaiveDate::from_ymd_opt(2028, 2, 29));
    }
}
