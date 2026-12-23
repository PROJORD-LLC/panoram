//! An alarm said in words, in each of Pano's languages: the time ("7", "6:30 pm", "7時半", "सुबह 7
//! बजे"), the day (today, tomorrow, a weekday, "March 3", "el 3 de marzo", "3/4" in the order the
//! computer's region writes dates), how it repeats (every day, weekdays, weekends, some days of
//! the week, the 1st of every month, every year) and what it's for ("to take my pills"). The
//! whole of it must be understood; anything more goes to the main model, which has the same
//! alarms through its `alarm` tool.

use super::alarm::{Repeat, Spec, WEEKDAYS, WEEKENDS};
use crate::exact::dates::{self, Target};
use crate::exact::Now;
use chrono::{Datelike, NaiveDate, NaiveTime, Weekday};
use regex::Regex;
use std::sync::OnceLock;

/// The day said, before it's put on the calendar.
#[derive(Clone, Debug, PartialEq)]
pub enum Day {
    Any,
    Today,
    Tomorrow,
    On(Target),
    /// Two numbers and maybe a year ("3/4", "3/4/2027"), in the computer's date order.
    Numeric(u32, u32, Option<i32>),
    /// A day of the month alone ("the 1st"), for a monthly alarm.
    Nth(u32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Every {
    No,
    Daily,
    Days(u8),
    Monthly,
    Yearly,
}

/// An alarm as it was said.
#[derive(Clone, Debug, PartialEq)]
pub struct Said {
    pub hour: u32,
    pub minute: u32,
    /// After noon (Some(true)), before (Some(false)), or not said.
    pub pm: Option<bool>,
    pub day: Day,
    pub every: Every,
    pub label: Option<String>,
}

/// Why it can't be set as said.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Refused {
    /// That date and time have passed.
    Past(NaiveTime, NaiveDate),
}

fn re(p: &str) -> Regex {
    Regex::new(p).expect("an alarm pattern")
}

/// Words that say how it repeats, by language, and what each means (`Every::Days(0)` for "every"
/// before day names, which say which days).
fn repeats(code: &str) -> &'static [(Regex, Every)] {
    static ALL: OnceLock<Vec<(&'static str, Vec<(Regex, Every)>)>> = OnceLock::new();
    let all = ALL.get_or_init(|| {
        let table: &[(&str, &[(&str, Every)])] = &[
            ("en", &[
                (r"\b(?:every ?day|each day|daily)\b", Every::Daily),
                (r"\b(?:every weekday|each weekday|on weekdays|weekdays|every work ?day|on work ?days|monday (?:to|through|thru) friday)\b", Every::Days(WEEKDAYS)),
                (r"\b(?:every weekend|on weekends|weekends|on the weekend)\b", Every::Days(WEEKENDS)),
                (r"\b(?:of every month|of each month|every month|each month|monthly)\b", Every::Monthly),
                (r"\b(?:every year|each year|yearly|annually)\b", Every::Yearly),
                (r"\b(?:every|each)\b", Every::Days(0)),
            ]),
            ("es", &[
                (r"(?:todos los d[ií]as|cada d[ií]a|a diario|diariamente)", Every::Daily),
                (r"(?:entre semana|de lunes a viernes|los d[ií]as laborables|d[ií]as laborables|cada d[ií]a laborable)", Every::Days(WEEKDAYS)),
                (r"(?:los fines de semana|cada fin de semana|el fin de semana)", Every::Days(WEEKENDS)),
                (r"(?:de cada mes|de todos los meses|cada mes|todos los meses|mensualmente)", Every::Monthly),
                (r"(?:cada a[nñ]o|todos los a[nñ]os|anualmente)", Every::Yearly),
                (r"\b(?:todos los|cada|los)\b", Every::Days(0)),
            ]),
            ("fr", &[
                (r"(?:tous les jours|chaque jour|quotidiennement)", Every::Daily),
                (r"(?:en semaine|du lundi au vendredi|les jours de semaine|chaque jour de semaine)", Every::Days(WEEKDAYS)),
                (r"(?:le week-end|les week-ends|chaque week-end|le weekend|les weekends)", Every::Days(WEEKENDS)),
                (r"(?:de chaque mois|de tous les mois|chaque mois|tous les mois)", Every::Monthly),
                (r"(?:chaque année|tous les ans|chaque annee)", Every::Yearly),
                (r"\b(?:tous les|chaque)\b", Every::Days(0)),
            ]),
            ("it", &[
                (r"(?:ogni giorno|tutti i giorni|quotidianamente)", Every::Daily),
                (r"(?:nei giorni feriali|i giorni feriali|giorni feriali|dal lunedì al venerdì|dal lunedi al venerdi)", Every::Days(WEEKDAYS)),
                (r"(?:nel fine settimana|nei fine settimana|ogni fine settimana|nel weekend|nei weekend)", Every::Days(WEEKENDS)),
                (r"(?:di ogni mese|di tutti i mesi|ogni mese|tutti i mesi)", Every::Monthly),
                (r"(?:ogni anno|tutti gli anni)", Every::Yearly),
                (r"\b(?:ogni|tutti i|tutte le)\b", Every::Days(0)),
            ]),
            ("pt-BR", &[
                (r"(?:todos os dias|todo dia|diariamente)", Every::Daily),
                (r"(?:nos dias úteis|em dias úteis|dias úteis|nos dias de semana|de segunda a sexta)", Every::Days(WEEKDAYS)),
                (r"(?:nos fins de semana|todo fim de semana|no fim de semana)", Every::Days(WEEKENDS)),
                (r"(?:de cada mês|de todo mês|todo mês|todos os meses|mensalmente)", Every::Monthly),
                (r"(?:todo ano|todos os anos|anualmente)", Every::Yearly),
                (r"\b(?:todas as|todos os|toda|todo|nas|nos)\b", Every::Days(0)),
            ]),
            ("hi", &[
                (r"(?:हर दिन|रोज़ाना|रोजाना|रोज़|रोज|प्रतिदिन)", Every::Daily),
                (r"(?:सोमवार से शुक्रवार|हफ़्ते के दिनों में|कामकाजी दिनों में)", Every::Days(WEEKDAYS)),
                (r"(?:हर सप्ताहांत|सप्ताहांत में|वीकेंड पर|हर वीकेंड)", Every::Days(WEEKENDS)),
                (r"(?:हर महीने|हर माह)", Every::Monthly),
                (r"(?:हर साल|हर वर्ष)", Every::Yearly),
                (r"हर", Every::Days(0)),
            ]),
            ("ja", &[
                (r"毎日", Every::Daily),
                (r"平日", Every::Days(WEEKDAYS)),
                (r"(?:毎週末|週末)", Every::Days(WEEKENDS)),
                (r"毎月", Every::Monthly),
                (r"毎年", Every::Yearly),
                (r"毎週", Every::Days(0)),
            ]),
            ("zh", &[
                (r"每天", Every::Daily),
                (r"(?:每个工作日|工作日)", Every::Days(WEEKDAYS)),
                (r"(?:每个周末|每周末|周末)", Every::Days(WEEKENDS)),
                (r"(?:每个月|每月)", Every::Monthly),
                (r"每年", Every::Yearly),
                (r"(?:每个|每)", Every::Days(0)),
            ]),
        ];
        table.iter().map(|(c, rs)| (*c, rs.iter().map(|(p, e)| (re(p), *e)).collect())).collect()
    });
    all.iter().find(|(c, _)| *c == code).map(|(_, v)| v.as_slice()).unwrap_or(&[])
}

/// "today" and "tomorrow", with the part of the day they may carry.
fn days(code: &str) -> &'static [(&'static str, Day, Option<bool>)] {
    match code {
        "en" => &[("tomorrow morning", Day::Tomorrow, Some(false)), ("tomorrow night", Day::Tomorrow, Some(true)), ("tomorrow evening", Day::Tomorrow, Some(true)), ("tomorrow", Day::Tomorrow, None), ("tonight", Day::Today, Some(true)), ("this evening", Day::Today, Some(true)), ("this afternoon", Day::Today, Some(true)), ("this morning", Day::Today, Some(false)), ("today", Day::Today, None)],
        "es" => &[("mañana por la mañana", Day::Tomorrow, Some(false)), ("mañana por la tarde", Day::Tomorrow, Some(true)), ("mañana por la noche", Day::Tomorrow, Some(true)), ("pasado mañana", Day::Any, None), ("esta noche", Day::Today, Some(true)), ("esta tarde", Day::Today, Some(true)), ("hoy", Day::Today, None), ("mañana", Day::Tomorrow, None)],
        "fr" => &[("demain matin", Day::Tomorrow, Some(false)), ("demain soir", Day::Tomorrow, Some(true)), ("demain", Day::Tomorrow, None), ("ce soir", Day::Today, Some(true)), ("cet après-midi", Day::Today, Some(true)), ("ce matin", Day::Today, Some(false)), ("aujourd'hui", Day::Today, None)],
        "it" => &[("domani mattina", Day::Tomorrow, Some(false)), ("domattina", Day::Tomorrow, Some(false)), ("domani sera", Day::Tomorrow, Some(true)), ("domani", Day::Tomorrow, None), ("stasera", Day::Today, Some(true)), ("oggi pomeriggio", Day::Today, Some(true)), ("oggi", Day::Today, None)],
        "pt-BR" => &[("amanhã de manhã", Day::Tomorrow, Some(false)), ("amanhã à noite", Day::Tomorrow, Some(true)), ("amanhã à tarde", Day::Tomorrow, Some(true)), ("amanhã", Day::Tomorrow, None), ("hoje à noite", Day::Today, Some(true)), ("hoje à tarde", Day::Today, Some(true)), ("hoje", Day::Today, None)],
        "hi" => &[("कल सुबह", Day::Tomorrow, Some(false)), ("कल शाम", Day::Tomorrow, Some(true)), ("कल रात", Day::Tomorrow, Some(true)), ("कल", Day::Tomorrow, None), ("आज शाम", Day::Today, Some(true)), ("आज रात", Day::Today, Some(true)), ("आज", Day::Today, None)],
        "ja" => &[("明日の朝", Day::Tomorrow, Some(false)), ("明日の夜", Day::Tomorrow, Some(true)), ("明日", Day::Tomorrow, None), ("あした", Day::Tomorrow, None), ("今夜", Day::Today, Some(true)), ("今晩", Day::Today, Some(true)), ("今日", Day::Today, None)],
        "zh" => &[("明天早上", Day::Tomorrow, Some(false)), ("明早", Day::Tomorrow, Some(false)), ("明天晚上", Day::Tomorrow, Some(true)), ("明天", Day::Tomorrow, None), ("今晚", Day::Today, Some(true)), ("今天晚上", Day::Today, Some(true)), ("今天", Day::Today, None)],
        _ => &[],
    }
}

/// Words for the part of the day: before noon (false) or after (true).
fn halves(code: &str) -> &'static [(&'static str, bool)] {
    match code {
        "en" => &[("in the morning", false), ("in the afternoon", true), ("in the evening", true), ("at night", true), ("morning", false), ("evening", true), ("afternoon", true)],
        "es" => &[("de la mañana", false), ("de la tarde", true), ("de la noche", true), ("por la mañana", false), ("por la tarde", true), ("por la noche", true)],
        "fr" => &[("du matin", false), ("du soir", true), ("de l'après-midi", true)],
        "it" => &[("di mattina", false), ("del mattino", false), ("di sera", true), ("del pomeriggio", true), ("di notte", true)],
        "pt-BR" => &[("da manhã", false), ("da tarde", true), ("da noite", true), ("de manhã", false), ("à tarde", true), ("à noite", true)],
        "hi" => &[("सुबह", false), ("दोपहर", true), ("शाम", true), ("रात", true)],
        "ja" => &[("午前", false), ("朝", false), ("午後", true), ("夕方", true), ("夜", true)],
        "zh" => &[("早上", false), ("上午", false), ("早晨", false), ("下午", true), ("晚上", true), ("傍晚", true)],
        _ => &[],
    }
}

/// Words that may be left once everything said is understood ("set", "an", "at").
fn filler(code: &str) -> &'static [&'static str] {
    match code {
        "en" => &["at", "for", "on", "the", "an", "a", "me", "up", "my", "alarm", "please", "set", "of", "o'clock", "oclock", "clock", "and", "starting", "from", "to"],
        "es" => &["a", "las", "la", "el", "de", "del", "para", "en", "me", "una", "alarma", "por", "favor", "y", "los"],
        "fr" => &["à", "a", "le", "la", "l'", "les", "pour", "de", "du", "me", "moi", "une", "alarme", "réveil", "et", "heures", "heure", "h"],
        "it" => &["alle", "alla", "all'", "a", "il", "la", "le", "di", "per", "mi", "una", "sveglia", "e", "del"],
        "pt-BR" => &["às", "as", "à", "a", "o", "os", "de", "do", "da", "para", "pra", "me", "um", "uma", "alarme", "no", "na", "em", "e", "horas", "hora"],
        "hi" => &["को", "के", "का", "लिए", "बजे", "पर", "मुझे", "की", "में", "और"],
        _ => &[],
    }
}

/// Before a bare hour, a word that makes it a time ("at 7", "a las 7", "à 7", "alle 7", "às 7").
fn at_words(code: &str) -> &'static [&'static str] {
    match code {
        "en" => &["at", "for"],
        "es" => &["a las", "a la", "para las", "para la"],
        "fr" => &["à", "pour"],
        "it" => &["alle", "all'", "per le", "alla"],
        "pt-BR" => &["às", "as", "para as", "pras", "à"],
        _ => &[],
    }
}

/// Words before a label ("to take my pills", "para tomar las pastillas").
fn label_words(code: &str) -> &'static [&'static str] {
    match code {
        "en" => &[" to ", " for ", " called ", " labeled ", " labelled ", " named ", " that says "],
        "es" => &[" para ", " que diga ", " llamada "],
        "fr" => &[" pour ", " intitulée ", " appelée "],
        "it" => &[" per ", " chiamata "],
        "pt-BR" => &[" para ", " pra ", " chamado "],
        _ => &[],
    }
}

/// Whether the computer's region writes the month first ("3/4" is March 4) or the year first.
fn month_first() -> bool {
    static FIRST: OnceLock<bool> = OnceLock::new();
    *FIRST.get_or_init(|| month_first_in(&crate::device::locale().unwrap_or_default()))
}

/// The month comes first in the United States and a few places that write dates its way; the
/// year comes first in Chinese, Japanese and Korean, where "3/4" still reads month then day.
fn month_first_in(locale: &str) -> bool {
    let l = locale.replace('_', "-").to_lowercase();
    let region = l.split(['-', '.']).nth(1).unwrap_or("");
    matches!(region, "us" | "ph" | "fm" | "mh" | "pw" | "um" | "vi" | "as" | "gu" | "mp" | "pr") || l.starts_with("zh") || l.starts_with("ja") || l.starts_with("ko")
}

/// Takes the first match of `r` out of `s`.
fn take(s: &mut String, r: &Regex) -> Option<String> {
    let m = r.find(s)?;
    let found = m.as_str().to_string();
    s.replace_range(m.range(), " ");
    Some(found)
}

/// The alarm in `a` (what's left of the sentence once its alarm words are out).
pub fn said(code: &str, a: &str) -> Option<Said> {
    let a = a.trim();
    if let Some(s) = core(code, a, None) {
        return Some(s);
    }
    // With a label: the first point where what comes before is a whole alarm.
    let padded = format!(" {a} ");
    for w in label_words(code) {
        let mut from = 0;
        while let Some(i) = padded[from..].find(w) {
            let at = from + i;
            let (before, after) = (&padded[..at], padded[at + w.len()..].trim());
            if !after.is_empty() {
                if let Some(s) = core(code, before, Some(after)) {
                    return Some(s);
                }
            }
            from = at + 1;
        }
    }
    None
}

fn core(code: &str, a: &str, label: Option<&str>) -> Option<Said> {
    let cjk = matches!(code, "ja" | "zh");
    let mut s = format!(" {} ", a.trim());
    let mut pm = None;
    let mut day = Day::Any;
    let mut every = Every::No;
    // The part of the day ("in the morning", "de la mañana"), before "today" and "tomorrow",
    // since "mañana" is both.
    for (w, half) in halves(code) {
        let found = if cjk { s.contains(w) } else { s.contains(&format!(" {w} ")) };
        if found {
            s = s.replacen(w, " ", 1);
            pm = Some(*half);
            break;
        }
    }
    // Today, tomorrow.
    for (w, d, half) in days(code) {
        let found = if cjk { s.contains(w) } else { s.contains(&format!(" {w} ")) };
        if found {
            if *d == Day::Any {
                return None;
            }
            s = s.replacen(w, " ", 1);
            day = d.clone();
            pm = pm.or(*half);
            break;
        }
    }
    // How it repeats: whole phrases first ("every weekday", "de lunes a viernes")...
    for (r, e) in repeats(code) {
        if *e != Every::Days(0) && every == Every::No && take(&mut s, r).is_some() {
            every = *e;
        }
    }
    // ...then the days of the week named, longest names first ("segunda-feira" before
    // "segunda"), English plurals too ("mondays"), and "every" before them.
    let names = dates::weekdays(code);
    let mut mask = 0u8;
    let mut plural = false;
    for (i, list) in names.iter().enumerate() {
        let mut list: Vec<&str> = list.to_vec();
        list.sort_by_key(|n| std::cmp::Reverse(n.chars().count()));
        for n in list {
            let pats = if cjk { vec![(n.to_string(), false)] } else { vec![(format!(" {n}s "), true), (format!(" {n} "), false)] };
            for (p, many) in pats {
                while s.contains(&p) {
                    s = s.replacen(&p, " ", 1);
                    mask |= 1 << i;
                    plural |= many;
                }
            }
        }
    }
    if mask != 0 && every == Every::No {
        if let Some((r, _)) = repeats(code).iter().find(|(_, e)| *e == Every::Days(0)) {
            if take(&mut s, r).is_some() || (plural && code == "en") {
                every = Every::Days(mask);
            }
        }
    }
    if mask != 0 && every == Every::No {
        // One day of the week, once: the next one.
        if mask.count_ones() != 1 || day != Day::Any {
            return None;
        }
        day = Day::On(Target::Weekday(Weekday::try_from(mask.trailing_zeros() as u8).ok()?));
    } else if mask != 0 && !matches!(every, Every::Days(_)) {
        return None;
    }
    // A numeric date: "3/4", "3/4/2027", "3-4", "03.04.2027".
    static NUMERIC: OnceLock<Regex> = OnceLock::new();
    let numeric = NUMERIC.get_or_init(|| re(r"(?:^|\s)(\d{1,4})[/\-](\d{1,2})(?:[/\-](\d{2,4}))?(?:\s|$)|(?:^|\s)(\d{1,2})\.(\d{1,2})\.(\d{2,4})(?:\s|$)"));
    if let Some(c) = numeric.captures(&s.clone()) {
        let n = |i: usize| c.get(i).and_then(|m| m.as_str().parse::<i32>().ok());
        let (x, y, z) = if c.get(1).is_some() { (n(1)?, n(2)?, n(3)) } else { (n(4)?, n(5)?, n(6)) };
        let year = |v: i32| if v < 100 { 2000 + v } else { v };
        day = if x > 31 {
            // The year first: "2027/3/4".
            Day::Numeric(y as u32, z? as u32, Some(x))
        } else {
            Day::Numeric(x as u32, y as u32, z.map(year))
        };
        s = s.replacen(c.get(0)?.as_str().trim(), " ", 1);
    }
    // A day of the month alone, for a monthly alarm: "the 1st", "el 15", "le 1er", "1日", "1号".
    if every == Every::Monthly && day == Day::Any {
        static NTH: OnceLock<Regex> = OnceLock::new();
        let nth = NTH.get_or_init(|| re(r"(?:^|\s)(?:(?:the|el|el día|le|il|il giorno|o dia|dia|no dia) (\d{1,2})(?:st|nd|rd|th|er|º|°)?|(\d{1,2})(?:st|nd|rd|th|er|º|°)|(\d{1,2}) तारीख(?: को)?)(?:\s|$)|(\d{1,2})(?:日|号)"));
        if let Some(c) = nth.captures(&s.clone()) {
            let d: u32 = c.get(1).or_else(|| c.get(2)).or_else(|| c.get(3)).or_else(|| c.get(4))?.as_str().parse().ok()?;
            if (1..=31).contains(&d) {
                day = Day::Nth(d);
                s = s.replacen(c.get(0)?.as_str().trim(), " ", 1);
            }
        }
    }
    // The time.
    let (hour, minute, half) = time(code, &mut s)?;
    let pm = half.or(pm);
    // A date in words: the longest run of words that's one.
    if day == Day::Any {
        if let Some((t, rest)) = date_in(code, &s) {
            day = Day::On(t);
            s = rest;
        }
    }
    // Everything else must be little words.
    let fill = filler(code);
    let left = if cjk {
        let mut l = s.clone();
        for w in ["に", "の", "で", "を", "は", "から", "的", "在", "到", "号", "日"] {
            l = l.replace(w, "");
        }
        l.trim().to_string()
    } else {
        s.split_whitespace().filter(|w| !fill.contains(&w.trim_matches(','))).collect::<Vec<_>>().join(" ")
    };
    if !left.is_empty() {
        return None;
    }
    if hour > 23 || minute > 59 || (pm.is_some() && hour > 12 && pm == Some(false)) {
        return None;
    }
    Some(Said { hour, minute, pm, day, every, label: label.map(|l| l.trim().to_string()).filter(|l| !l.is_empty()) })
}

/// The first run of words in `s` that's a day ("march 3", "el 3 de marzo", "3月3日"), and `s`
/// without it.
fn date_in(code: &str, s: &str) -> Option<(Target, String)> {
    if matches!(code, "ja" | "zh") {
        static CJK: OnceLock<Regex> = OnceLock::new();
        let r = CJK.get_or_init(|| re(r"(?:\d{4}年)?\d{1,2}月\d{1,2}(?:日|号|號)"));
        let m = r.find(s)?;
        let t = dates::target(code, m.as_str()).filter(|t| matches!(t, Target::Day { .. }))?;
        return Some((t, s.replacen(m.as_str(), " ", 1)));
    }
    let words: Vec<&str> = s.split_whitespace().collect();
    for len in (1..=words.len().min(6)).rev() {
        for i in 0..=words.len() - len {
            let span = words[i..i + len].join(" ");
            if let Some(t) = dates::target(code, &span).filter(|t| matches!(t, Target::Day { .. })) {
                let rest = words[..i].iter().chain(&words[i + len..]).copied().collect::<Vec<_>>().join(" ");
                return Some((t, format!(" {rest} ")));
            }
        }
    }
    None
}

/// Takes the time of day out of `s`: hour, minute, and the half of the day when it was said.
fn time(code: &str, s: &mut String) -> Option<(u32, u32, Option<bool>)> {
    match code {
        "ja" | "zh" => {
            static CJK: OnceLock<Regex> = OnceLock::new();
            let r = CJK.get_or_init(|| re(r"(\d{1,2}|[〇零一二两三四五六七八九十]{1,3})(?:時|点|點)(?:(半)|(\d{1,2}|[〇零一二两三四五六七八九十]{1,3})分?|(整))?(?:钟)?"));
            let c = r.captures(s)?;
            let h = crate::exact::num::number(code, c.get(1)?.as_str())? as u32;
            let m = if c.get(2).is_some() { 30 } else { c.get(3).and_then(|m| crate::exact::num::number(code, m.as_str())).map_or(0, |v| v as u32) };
            let whole = c.get(0)?.as_str().to_string();
            *s = s.replacen(&whole, " ", 1);
            Some((h, m, None))
        }
        "hi" => {
            static HI: OnceLock<Regex> = OnceLock::new();
            let r = HI.get_or_init(|| re(r"(?:(साढ़े|सवा|पौने)\s*)?(\d{1,2})(?::(\d{2}))?\s*बजे"));
            let c = r.captures(s)?;
            let mut h: u32 = c.get(2)?.as_str().parse().ok()?;
            let mut m: u32 = c.get(3).map_or(Some(0), |m| m.as_str().parse().ok())?;
            match c.get(1).map(|m| m.as_str()) {
                Some("साढ़े") => m = 30,
                Some("सवा") => m = 15,
                Some("पौने") => {
                    h = (h + 23) % 24;
                    m = 45;
                }
                _ => {}
            }
            let whole = c.get(0)?.as_str().to_string();
            *s = s.replacen(&whole, " ", 1);
            Some((h, m, None))
        }
        _ => {
            // "7:30 pm", "7 pm", "7pm", "19:30", "17h30", "7.30", "noon", "midnight"...
            static SPACED: OnceLock<Regex> = OnceLock::new();
            let r = SPACED.get_or_init(|| re(r"(?:^|\s)(\d{1,2})(?:([:h.])(\d{2})?)?\s?(a\.? ?m\.?|p\.? ?m\.?)?(?:\s|$)"));
            let words: Vec<&str> = s.split_whitespace().collect();
            // Named times first ("noon", "midnight", "mediodía").
            for len in (1..=2).rev() {
                for i in 0..words.len().saturating_sub(len - 1) {
                    let span = words[i..i + len].join(" ");
                    if span.chars().any(|c| c.is_ascii_digit()) {
                        continue;
                    }
                    if let Some(t) = dates::clock(code, &span) {
                        *s = s.replacen(&span, " ", 1);
                        return Some((chrono::Timelike::hour(&t), chrono::Timelike::minute(&t), Some(chrono::Timelike::hour(&t) >= 12)));
                    }
                }
            }
            for c in r.captures_iter(&s.clone()) {
                let h: u32 = c.get(1)?.as_str().parse().ok()?;
                let sep = c.get(2).map(|m| m.as_str());
                let m: u32 = match c.get(3) {
                    Some(m) => m.as_str().parse().ok()?,
                    None if sep == Some("h") => 0,
                    None if sep.is_some() => continue,
                    None => 0,
                };
                let half = c.get(4).map(|m| m.as_str().starts_with('p'));
                let whole = c.get(0)?.as_str().trim().to_string();
                // A bare number is a time only after "at" ("at 7"), with "o'clock", or in a sentence
                // with a day or a repeat; a number of minutes ("in 5") isn't one.
                if sep.is_none() && half.is_none() {
                    let before = s.split(&whole).next().unwrap_or("").trim_end();
                    let after = s.split(&whole).nth(1).unwrap_or("").trim_start();
                    let marked = at_words(code).iter().any(|w| before.ends_with(&format!(" {w}")) || before == *w)
                        || after.starts_with("o'clock")
                        || after.starts_with("oclock")
                        || after.starts_with("heures")
                        || after.starts_with("horas")
                        || after.starts_with("in the")
                        || after.starts_with("de la")
                        || after.starts_with("du ")
                        || after.starts_with("di ")
                        || after.starts_with("da ");
                    if !marked {
                        continue;
                    }
                }
                *s = s.replacen(&whole, " ", 1);
                return Some((h, m, half));
            }
            None
        }
    }
}

/// Puts what was said on the calendar at `now`.
pub fn resolve(s: &Said, now: Now) -> Result<Spec, Refused> {
    let today = now.local().date();
    let local = now.local();
    // The hour in 24: with the half of the day said, or, for an alarm set once, the sooner of the
    // two (7 is 7:00 or 19:00, whichever comes first); repeating, it's as said.
    let fixed = |h: u32, pm: bool| -> u32 {
        match (h, pm) {
            (12, false) => 0,
            (h, true) if h < 12 => h + 12,
            (h, _) => h,
        }
    };
    let times: Vec<NaiveTime> = match s.pm {
        Some(pm) => vec![NaiveTime::from_hms_opt(fixed(s.hour, pm), s.minute, 0).unwrap_or_default()],
        None if s.hour >= 1 && s.hour <= 12 && s.every == Every::No => {
            vec![NaiveTime::from_hms_opt(s.hour % 12, s.minute, 0).unwrap_or_default(), NaiveTime::from_hms_opt(s.hour % 12 + 12, s.minute, 0).unwrap_or_default()]
        }
        None => vec![NaiveTime::from_hms_opt(s.hour, s.minute, 0).unwrap_or_default()],
    };
    let label = s.label.clone();
    // The date, when it's said once.
    let date: Option<NaiveDate> = match &s.day {
        Day::Today => Some(today),
        Day::Tomorrow => Some(today + chrono::Duration::days(1)),
        Day::On(t @ Target::Day { year: Some(_), .. }) => t.date(today, true),
        Day::On(Target::Day { month, day, year: None }) => {
            // This year's, unless its time has passed; then next year's.
            let this = NaiveDate::from_ymd_opt(today.year(), *month, *day);
            match this {
                Some(d) if times.iter().any(|t| d.and_time(*t) > local) => Some(d),
                _ => Target::Day { month: *month, day: *day, year: None }.date(today + chrono::Duration::days(1), true),
            }
        }
        Day::On(Target::Weekday(w)) => {
            let diff = (w.num_days_from_monday() as i64 - today.weekday().num_days_from_monday() as i64).rem_euclid(7);
            let d = today + chrono::Duration::days(diff);
            Some(if diff == 0 && !times.iter().any(|t| d.and_time(*t) > local) { d + chrono::Duration::days(7) } else { d })
        }
        Day::Numeric(a, b, y) => {
            let (m, d) = if month_first() { (*a, *b) } else { (*b, *a) };
            match y {
                Some(y) => NaiveDate::from_ymd_opt(*y, m, d),
                None => {
                    let this = NaiveDate::from_ymd_opt(today.year(), m, d);
                    match this {
                        Some(x) if times.iter().any(|t| x.and_time(*t) > local) => Some(x),
                        Some(_) => NaiveDate::from_ymd_opt(today.year() + 1, m, d),
                        None => None,
                    }
                }
            }
        }
        _ => None,
    };
    let repeat = match s.every {
        Every::Daily => Some(Repeat::Daily),
        Every::Days(m) if m != 0 => Some(Repeat::Days(m)),
        Every::Monthly => match (&s.day, date) {
            (Day::Nth(d), _) => Some(Repeat::Monthly(*d)),
            (_, Some(d)) => Some(Repeat::Monthly(d.day())),
            _ => None,
        },
        Every::Yearly => date.map(|d| Repeat::Yearly(d.month(), d.day())),
        _ => None,
    };
    if let Some(repeat) = repeat {
        return Ok(Spec { at: times[0], repeat, label });
    }
    // Once: on the date said, or the next time it comes.
    let dates: Vec<NaiveDate> = match date {
        Some(d) => vec![d],
        None => vec![today, today + chrono::Duration::days(1)],
    };
    let mut best: Option<(NaiveDate, NaiveTime)> = None;
    for d in &dates {
        for t in &times {
            if d.and_time(*t) > local && best.is_none_or(|(bd, bt)| d.and_time(*t) < bd.and_time(bt)) {
                best = Some((*d, *t));
            }
        }
    }
    match best {
        Some((d, t)) => Ok(Spec { at: t, repeat: Repeat::Once(d), label }),
        None => Err(Refused::Past(*times.last().unwrap_or(&NaiveTime::MIN), date.unwrap_or(today))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};

    fn now() -> Now {
        // Wednesday, December 23, 2026, 10:00 in New York.
        let tz = chrono_tz::America::New_York;
        Now { utc: tz.with_ymd_and_hms(2026, 12, 23, 10, 0, 0).unwrap().with_timezone(&Utc), here: Some(tz) }
    }

    fn hm(h: u32, m: u32) -> NaiveTime {
        NaiveTime::from_hms_opt(h, m, 0).unwrap()
    }

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    /// What the alarm words said resolve to, at Wednesday 10:00.
    fn spec(code: &str, a: &str) -> Option<Spec> {
        said(code, a).and_then(|s| resolve(&s, now()).ok())
    }

    fn once(h: u32, m: u32, d: NaiveDate) -> Option<Spec> {
        Some(Spec { at: hm(h, m), repeat: Repeat::Once(d), label: None })
    }

    #[test]
    fn english() {
        let tomorrow = date(2026, 12, 24);
        assert_eq!(spec("en", "at 7"), once(19, 0, date(2026, 12, 23)));
        assert_eq!(spec("en", "at 7 am"), once(7, 0, tomorrow));
        assert_eq!(spec("en", "for 6:30 tomorrow"), once(6, 30, tomorrow));
        assert_eq!(spec("en", "at 6:30 tomorrow morning"), once(6, 30, tomorrow));
        assert_eq!(spec("en", "at 7 in the morning"), once(7, 0, tomorrow));
        assert_eq!(spec("en", "on March 3 at 9"), once(9, 0, date(2027, 3, 3)));
        assert_eq!(spec("en", "december 31 at 11:55 pm"), once(23, 55, date(2026, 12, 31)));
        assert_eq!(spec("en", "at 7 on friday"), once(7, 0, date(2026, 12, 25)));
        assert_eq!(spec("en", "every weekday at 7"), Some(Spec { at: hm(7, 0), repeat: Repeat::Days(WEEKDAYS), label: None }));
        assert_eq!(spec("en", "at 7 every day"), Some(Spec { at: hm(7, 0), repeat: Repeat::Daily, label: None }));
        assert_eq!(spec("en", "every monday and wednesday at 6 pm"), Some(Spec { at: hm(18, 0), repeat: Repeat::Days(0b101), label: None }));
        assert_eq!(spec("en", "at 8 on mondays"), Some(Spec { at: hm(8, 0), repeat: Repeat::Days(0b1), label: None }));
        assert_eq!(spec("en", "june 4 at 8 every year"), Some(Spec { at: hm(8, 0), repeat: Repeat::Yearly(6, 4), label: None }));
        assert_eq!(spec("en", "for the 1st of every month at 9"), Some(Spec { at: hm(9, 0), repeat: Repeat::Monthly(1), label: None }));
        assert_eq!(spec("en", "at 9 am on the 31st of every month"), Some(Spec { at: hm(9, 0), repeat: Repeat::Monthly(31), label: None }));
        assert_eq!(spec("en", "at 7 am to take my pills"), Some(Spec { at: hm(7, 0), repeat: Repeat::Once(tomorrow), label: Some("take my pills".into()) }));
        assert_eq!(spec("en", "for 7 am for the dentist"), Some(Spec { at: hm(7, 0), repeat: Repeat::Once(tomorrow), label: Some("the dentist".into()) }));
        assert_eq!(spec("en", "at noon"), once(12, 0, date(2026, 12, 23)));
        // Not understood whole: left to the main model.
        assert_eq!(said("en", "in 5 minutes"), None);
        assert_eq!(said("en", ""), None);
        assert_eq!(said("en", "when the cake is done"), None);
        // A date that has passed is refused, with when it was.
        let s = said("en", "on december 3 2026 at 9 am").unwrap();
        assert_eq!(resolve(&s, now()), Err(Refused::Past(hm(9, 0), date(2026, 12, 3))));
    }

    #[test]
    fn numeric_dates_follow_the_region() {
        assert!(month_first_in("en-US") && month_first_in("en_US.UTF-8") && month_first_in("ja-JP"));
        assert!(!month_first_in("en-GB") && !month_first_in("fr-FR") && !month_first_in("es-MX") && !month_first_in("pt-BR"));
        assert_eq!(said("en", "on 3/4 at 9 am").unwrap().day, Day::Numeric(3, 4, None));
        assert_eq!(said("fr", "le 03/04/2027 à 9h").unwrap().day, Day::Numeric(3, 4, Some(2027)));
    }

    #[test]
    fn every_language() {
        let tomorrow = date(2026, 12, 24);
        assert_eq!(spec("es", "a las 7 de la mañana"), once(7, 0, tomorrow));
        assert_eq!(spec("es", "para mañana a las 6:30"), once(6, 30, tomorrow));
        assert_eq!(spec("es", "el 3 de marzo a las 9"), once(9, 0, date(2027, 3, 3)));
        assert_eq!(spec("es", "todos los días a las 7"), Some(Spec { at: hm(7, 0), repeat: Repeat::Daily, label: None }));
        assert_eq!(spec("es", "de lunes a viernes a las 7"), Some(Spec { at: hm(7, 0), repeat: Repeat::Days(WEEKDAYS), label: None }));
        assert_eq!(spec("fr", "à 7h demain"), once(7, 0, tomorrow));
        assert_eq!(spec("fr", "le 3 mars à 9h"), once(9, 0, date(2027, 3, 3)));
        assert_eq!(spec("fr", "tous les lundis à 8h"), Some(Spec { at: hm(8, 0), repeat: Repeat::Days(0b1), label: None }));
        assert_eq!(spec("it", "alle 7 domani"), once(7, 0, tomorrow));
        assert_eq!(spec("it", "ogni giorno alle 6:30"), Some(Spec { at: hm(6, 30), repeat: Repeat::Daily, label: None }));
        assert_eq!(spec("pt-BR", "às 7 da manhã"), once(7, 0, tomorrow));
        assert_eq!(spec("pt-BR", "todo dia às 6:30"), Some(Spec { at: hm(6, 30), repeat: Repeat::Daily, label: None }));
        assert_eq!(spec("hi", "कल सुबह 7 बजे"), once(7, 0, tomorrow));
        assert_eq!(spec("hi", "हर दिन साढ़े 6 बजे"), Some(Spec { at: hm(6, 30), repeat: Repeat::Daily, label: None }));
        assert_eq!(spec("ja", "明日の朝7時"), once(7, 0, tomorrow));
        assert_eq!(spec("ja", "毎日7時半"), Some(Spec { at: hm(7, 30), repeat: Repeat::Daily, label: None }));
        assert_eq!(spec("ja", "3月3日9時"), once(9, 0, date(2027, 3, 3)));
        assert_eq!(spec("zh", "明天早上7点"), once(7, 0, tomorrow));
        assert_eq!(spec("zh", "每天7点半"), Some(Spec { at: hm(7, 30), repeat: Repeat::Daily, label: None }));
        assert_eq!(spec("zh", "工作日早上7点"), Some(Spec { at: hm(7, 0), repeat: Repeat::Days(WEEKDAYS), label: None }));
    }
}
