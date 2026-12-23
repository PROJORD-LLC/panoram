//! What Pano says about alarms, and the snooze, in each of its languages. Timers' lines are in
//! exact/say.rs with the other exact answers.

use super::alarm::{Alarm, Repeat, WEEKDAYS, WEEKENDS};
use crate::exact::say::{clock_words, day_month, month_name, span, weekday_name};
use crate::exact::Now;
use chrono::{NaiveDate, NaiveTime};
use std::time::Duration;

/// A weekday's name by its number, Monday 0.
fn day_name(code: &str, i: u32) -> &'static str {
    // December 21, 2026 was a Monday.
    weekday_name(code, NaiveDate::from_ymd_opt(2026, 12, 21).unwrap() + chrono::Duration::days(i64::from(i)))
}

/// "and" between the last two of a list.
fn and(code: &str) -> &'static str {
    match code {
        "es" => " y ",
        "fr" => " et ",
        "it" | "pt-BR" => " e ",
        "hi" => " और ",
        "ja" => "と",
        "zh" => "和",
        _ => " and ",
    }
}

fn listed(code: &str, items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [one] => one.to_string(),
        [rest @ .., last] => {
            let sep = if matches!(code, "ja" | "zh") { "、" } else { ", " };
            format!("{}{}{last}", rest.join(sep), and(code))
        }
    }
}

/// When it rings, in words: "7 am tomorrow", "9 am on Wednesday, March 3", "7 am every weekday".
pub fn when(code: &str, a: &Alarm, now: Now) -> String {
    let c = clock_words(code, a.at);
    let today = now.local().date();
    match a.repeat {
        Repeat::Once(d) => {
            let day = (d - today).num_days();
            let dm = format!("{}{}", weekday_name(code, d), match code {
                "en" | "es" | "pt-BR" | "hi" => format!(", {}", day_month(code, d)),
                "ja" | "zh" => String::new(),
                _ => format!(" {}", day_month(code, d)),
            });
            let dm = if matches!(code, "ja" | "zh") { format!("{}（{}）", day_month(code, d), weekday_name(code, d)) } else { dm };
            match (code, day) {
                ("es", 0) => format!("hoy a las {c}"),
                ("es", 1) => format!("mañana a las {c}"),
                ("es", _) => format!("el {dm} a las {c}"),
                ("fr", 0) => format!("aujourd'hui à {c}"),
                ("fr", 1) => format!("demain à {c}"),
                ("fr", _) => format!("le {dm} à {c}"),
                ("it", 0) => format!("oggi alle {c}"),
                ("it", 1) => format!("domani alle {c}"),
                ("it", _) => format!("{dm} alle {c}"),
                ("pt-BR", 0) => format!("hoje às {c}"),
                ("pt-BR", 1) => format!("amanhã às {c}"),
                ("pt-BR", _) => format!("{dm} às {c}"),
                ("hi", 0) => format!("आज {c} बजे"),
                ("hi", 1) => format!("कल {c} बजे"),
                ("hi", _) => format!("{dm} को {c} बजे"),
                ("ja", 0) => format!("今日の{c}"),
                ("ja", 1) => format!("明日の{c}"),
                ("ja", _) => format!("{dm}の{c}"),
                ("zh", 0) => format!("今天{c}"),
                ("zh", 1) => format!("明天{c}"),
                ("zh", _) => format!("{dm}{c}"),
                (_, 0) => format!("{c} today"),
                (_, 1) => format!("{c} tomorrow"),
                _ => format!("{c} on {dm}"),
            }
        }
        Repeat::Daily => match code {
            "es" => format!("todos los días a las {c}"),
            "fr" => format!("tous les jours à {c}"),
            "it" => format!("tutti i giorni alle {c}"),
            "pt-BR" => format!("todos os dias às {c}"),
            "hi" => format!("हर दिन {c} बजे"),
            "ja" => format!("毎日{c}"),
            "zh" => format!("每天{c}"),
            _ => format!("{c} every day"),
        },
        Repeat::Days(WEEKDAYS) => match code {
            "es" => format!("de lunes a viernes a las {c}"),
            "fr" => format!("du lundi au vendredi à {c}"),
            "it" => format!("dal lunedì al venerdì alle {c}"),
            "pt-BR" => format!("de segunda a sexta às {c}"),
            "hi" => format!("सोमवार से शुक्रवार {c} बजे"),
            "ja" => format!("平日の{c}"),
            "zh" => format!("工作日{c}"),
            _ => format!("{c} every weekday"),
        },
        Repeat::Days(WEEKENDS) => match code {
            "es" => format!("los fines de semana a las {c}"),
            "fr" => format!("le week-end à {c}"),
            "it" => format!("nel fine settimana alle {c}"),
            "pt-BR" => format!("nos fins de semana às {c}"),
            "hi" => format!("सप्ताहांत में {c} बजे"),
            "ja" => format!("週末の{c}"),
            "zh" => format!("周末{c}"),
            _ => format!("{c} on weekends"),
        },
        Repeat::Days(mask) => {
            let names: Vec<&str> = (0..7).filter(|i| mask & (1 << i) != 0).map(|i| day_name(code, i)).collect();
            let days = listed(code, &names);
            match code {
                "es" => format!("cada {days} a las {c}"),
                "fr" => format!("chaque {days} à {c}"),
                "it" => format!("ogni {days} alle {c}"),
                "pt-BR" => format!("toda {days} às {c}"),
                "hi" => format!("हर {days} {c} बजे"),
                "ja" => format!("毎週{days}の{c}"),
                "zh" => format!("每{days}{c}"),
                _ => format!("{c} every {days}"),
            }
        }
        Repeat::Monthly(day) => match code {
            "es" => format!("el día {day} de cada mes a las {c}"),
            "fr" => format!("le {} de chaque mois à {c}", if day == 1 { "1er".to_string() } else { day.to_string() }),
            "it" => format!("il giorno {day} di ogni mese alle {c}"),
            "pt-BR" => format!("todo dia {day} às {c}"),
            "hi" => format!("हर महीने की {day} तारीख को {c} बजे"),
            "ja" => format!("毎月{day}日の{c}"),
            "zh" => format!("每月{day}日{c}"),
            _ => format!("{c} on the {} of every month", ordinal(day)),
        },
        Repeat::Yearly(m, d) => {
            // A date with that day in a leap year, to say it.
            let dm = NaiveDate::from_ymd_opt(2028, m, d).map(|x| day_month(code, x)).unwrap_or_else(|| month_name(code, m).to_string());
            match code {
                "es" => format!("cada año el {dm} a las {c}"),
                "fr" => format!("chaque année le {dm} à {c}"),
                "it" => format!("ogni anno il {dm} alle {c}"),
                "pt-BR" => format!("todo ano em {dm} às {c}"),
                "hi" => format!("हर साल {dm} को {c} बजे"),
                "ja" => format!("毎年{dm}の{c}"),
                "zh" => format!("每年{dm}{c}"),
                _ => format!("{c} every year on {dm}"),
            }
        }
    }
}

fn ordinal(n: u32) -> String {
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

/// A day past what some months have: when it rings in those.
fn short_months(code: &str, a: &Alarm) -> Option<&'static str> {
    let past = match a.repeat {
        Repeat::Monthly(d) => d > 28,
        Repeat::Yearly(2, 29) => true,
        _ => false,
    };
    past.then(|| match code {
        "es" => " En los meses más cortos, suena el último día.",
        "fr" => " Les mois plus courts, elle sonne le dernier jour.",
        "it" => " Nei mesi più corti suona l'ultimo giorno.",
        "pt-BR" => " Nos meses mais curtos, toca no último dia.",
        "hi" => " छोटे महीनों में यह आखिरी दिन बजेगा।",
        "ja" => "短い月は末日に鳴ります。",
        "zh" => "较短的月份在最后一天响。",
        _ => " In shorter months, it rings on the last day.",
    })
}

pub fn set(code: &str, a: &Alarm, now: Now) -> String {
    let w = when(code, a, now);
    let line = match code {
        "es" => format!("Alarma puesta {w}."),
        "fr" => format!("Alarme réglée {w}."),
        "it" => format!("Sveglia impostata {w}."),
        "pt-BR" => format!("Alarme definido para {w}."),
        "hi" => format!("अलार्म {w} के लिए लगा दिया।"),
        "ja" => format!("{w}にアラームをセットしました。"),
        "zh" => format!("已设置{w}的闹钟。"),
        _ => format!("Alarm set for {w}."),
    };
    let label = a.label.as_deref().map(|l| match code {
        "ja" | "zh" => format!("「{l}」"),
        _ => format!(" \u{201c}{l}\u{201d}"),
    });
    let line = match label {
        Some(l) => format!("{}{l}{}", line.trim_end_matches(['.', '。', '।']), if matches!(code, "ja" | "zh") { "。" } else if code == "hi" { "।" } else { "." }),
        None => line,
    };
    crate::exact::cap_first(format!("{line}{}", short_months(code, a).unwrap_or("")))
}

/// Said once a run, when an alarm is set: Panoram rings only while it's running.
pub fn must_run(code: &str, starts_with_computer: bool) -> &'static str {
    match (code, starts_with_computer) {
        ("es", true) => "Panoram tiene que estar abierto para que suene.",
        ("es", false) => "Panoram tiene que estar abierto para que suene, y no se abre al encender el ordenador.",
        ("fr", true) => "Panoram doit être ouvert pour qu'elle sonne.",
        ("fr", false) => "Panoram doit être ouvert pour qu'elle sonne, et il ne s'ouvre pas au démarrage de l'ordinateur.",
        ("it", true) => "Panoram deve essere aperto perché suoni.",
        ("it", false) => "Panoram deve essere aperto perché suoni, e non si apre all'avvio del computer.",
        ("pt-BR", true) => "O Panoram precisa estar aberto para tocar.",
        ("pt-BR", false) => "O Panoram precisa estar aberto para tocar, e ele não abre quando o computador liga.",
        ("hi", true) => "बजने के लिए Panoram चालू होना चाहिए।",
        ("hi", false) => "बजने के लिए Panoram चालू होना चाहिए, और यह कंप्यूटर के साथ शुरू नहीं होता।",
        ("ja", true) => "鳴らすにはPanoramが起動している必要があります。",
        ("ja", false) => "鳴らすにはPanoramが起動している必要があります。パソコンの起動時には開きません。",
        ("zh", true) => "Panoram 需要开着才能响。",
        ("zh", false) => "Panoram 需要开着才能响，而它不会随电脑启动。",
        (_, true) => "Panoram has to be running for it to ring.",
        (_, false) => "Panoram has to be running for it to ring, and it doesn't start with your computer.",
    }
}

/// A date and time that has passed, as said back.
pub fn past(code: &str, at: NaiveTime, d: NaiveDate) -> String {
    let c = clock_words(code, at);
    let dm = day_month(code, d);
    match code {
        "es" => format!("El {dm} a las {c} ya pasó."),
        "fr" => format!("Le {dm} à {c}, c'est déjà passé."),
        "it" => format!("Il {dm} alle {c} è già passato."),
        "pt-BR" => format!("{dm} às {c} já passou."),
        "hi" => format!("{dm} {c} बजे का समय निकल चुका है।"),
        "ja" => format!("{dm}の{c}はもう過ぎています。"),
        "zh" => format!("{dm}{c}已经过去了。"),
        _ => format!("{dm} at {c} has already passed."),
    }
}

pub fn too_many(code: &str) -> String {
    let n = super::alarm::MOST;
    match code {
        "es" => format!("Ya hay {n} alarmas, el máximo."),
        "fr" => format!("Il y a déjà {n} alarmes, le maximum."),
        "it" => format!("Ci sono già {n} sveglie, il massimo."),
        "pt-BR" => format!("Já há {n} alarmes, o máximo."),
        "hi" => format!("पहले से {n} अलार्म हैं, जो सबसे ज़्यादा है।"),
        "ja" => format!("アラームはすでに上限の{n}個です。"),
        "zh" => format!("闹钟已经有{n}个了，这是上限。"),
        _ => format!("There are already {n} alarms, the most there can be."),
    }
}

pub fn none(code: &str) -> &'static str {
    match code {
        "es" => "No hay alarmas.",
        "fr" => "Il n'y a aucune alarme.",
        "it" => "Non ci sono sveglie.",
        "pt-BR" => "Não há alarmes.",
        "hi" => "कोई अलार्म नहीं है।",
        "ja" => "アラームはありません。",
        "zh" => "没有闹钟。",
        _ => "You have no alarms.",
    }
}

/// The list said aloud (the list widget shows each): how many, and the next.
pub fn list(code: &str, all: &[Alarm], now: Now) -> String {
    let Some(next) = all.first() else { return none(code).into() };
    let w = when(code, next, now);
    let n = all.len();
    match (code, n) {
        ("es", 1) => format!("Tienes una alarma: {w}."),
        ("es", _) => format!("Tienes {n} alarmas. La próxima: {w}."),
        ("fr", 1) => format!("Tu as une alarme : {w}."),
        ("fr", _) => format!("Tu as {n} alarmes. La prochaine : {w}."),
        ("it", 1) => format!("Hai una sveglia: {w}."),
        ("it", _) => format!("Hai {n} sveglie. La prossima: {w}."),
        ("pt-BR", 1) => format!("Você tem um alarme: {w}."),
        ("pt-BR", _) => format!("Você tem {n} alarmes. O próximo: {w}."),
        ("hi", 1) => format!("एक अलार्म है: {w}।"),
        ("hi", _) => format!("{n} अलार्म हैं। अगला: {w}।"),
        ("ja", 1) => format!("アラームは1つ、{w}です。"),
        ("ja", _) => format!("アラームは{n}個です。次は{w}です。"),
        ("zh", 1) => format!("有一个闹钟：{w}。"),
        ("zh", _) => format!("有{n}个闹钟，下一个是{w}。"),
        (_, 1) => format!("You have one alarm, {w}."),
        _ => format!("You have {n} alarms. The next is {w}."),
    }
}

pub fn cancelled(code: &str, n: usize) -> String {
    if n == 0 {
        return none(code).into();
    }
    match (code, n) {
        ("es", 1) => "Alarma borrada.".into(),
        ("es", _) => format!("Borradas las {n} alarmas."),
        ("fr", 1) => "Alarme supprimée.".into(),
        ("fr", _) => format!("Les {n} alarmes sont supprimées."),
        ("it", 1) => "Sveglia eliminata.".into(),
        ("it", _) => format!("Eliminate tutte le {n} sveglie."),
        ("pt-BR", 1) => "Alarme apagado.".into(),
        ("pt-BR", _) => format!("Os {n} alarmes foram apagados."),
        ("hi", 1) => "अलार्म हटा दिया।".into(),
        ("hi", _) => format!("सभी {n} अलार्म हटा दिए।"),
        ("ja", 1) => "アラームを削除しました。".into(),
        ("ja", _) => format!("{n}個のアラームをすべて削除しました。"),
        ("zh", 1) => "闹钟已删除。".into(),
        ("zh", _) => format!("{n}个闹钟都已删除。"),
        (_, 1) => "Alarm deleted.".into(),
        _ => format!("All {n} alarms deleted."),
    }
}

/// An alarm ringing, then what it's for.
pub fn rang(code: &str, at: NaiveTime, label: Option<&str>) -> String {
    let c = clock_words(code, at);
    let line = match code {
        "es" => format!("Tu alarma de las {c}."),
        "fr" => format!("Ton alarme de {c}."),
        "it" => format!("La sveglia delle {c}."),
        "pt-BR" => format!("Seu alarme das {c}."),
        "hi" => format!("{c} बजे का अलार्म।"),
        "ja" => format!("{c}のアラームです。"),
        "zh" => format!("{c}的闹钟。"),
        _ => format!("Your {c} alarm."),
    };
    with_label(code, line, label)
}

/// A line, then a label as its own sentence ("Call mom.").
pub fn with_label(code: &str, line: String, label: Option<&str>) -> String {
    match label.map(str::trim).filter(|l| !l.is_empty()) {
        Some(l) => {
            let l = crate::exact::cap_first(l.to_string());
            let end = if l.ends_with(['.', '!', '?', '。', '！', '？', '।']) { "" } else if matches!(code, "ja" | "zh") { "。" } else if code == "hi" { "।" } else { "." };
            let gap = if matches!(code, "ja" | "zh") { "" } else { " " };
            format!("{line}{gap}{l}{end}")
        }
        None => line,
    }
}

pub fn snoozed(code: &str, d: Duration) -> String {
    let s = span(code, d);
    match code {
        "es" => format!("Vuelve a sonar en {s}."),
        "fr" => format!("Ça sonne de nouveau dans {s}."),
        "it" => format!("Suona di nuovo tra {s}."),
        "pt-BR" => format!("Toca de novo em {s}."),
        "hi" => format!("{s} में फिर बजेगा।"),
        "ja" => format!("{s}後にもう一度鳴ります。"),
        "zh" => format!("{s}后再响。"),
        _ => format!("Ringing again in {s}."),
    }
}

/// A time of day in this language's words ("7 am", "7:30", "7時").
pub fn clock(code: &str, t: NaiveTime) -> String {
    clock_words(code, t)
}

/// A row's second line in the list: when it rings, without the time (the row shows it).
pub fn repeat_words(code: &str, a: &Alarm, now: Now) -> String {
    let full = when(code, a, now);
    let c = clock_words(code, a.at);
    // The time taken out of the phrase, with the little word before it.
    let mut s = full.replace(&c, "");
    for w in [" a las", " à", " alle", " às", " बजे", "の", " at"] {
        s = s.replace(&format!("{w} "), " ").replace(&format!("{w}"), "");
    }
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let s = s.trim_start_matches("on ").to_string();
    crate::exact::cap_first(if s.is_empty() { full } else { s })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};

    fn now() -> Now {
        let tz = chrono_tz::America::New_York;
        Now { utc: tz.with_ymd_and_hms(2026, 12, 23, 10, 0, 0).unwrap().with_timezone(&Utc), here: Some(tz) }
    }

    fn alarm(h: u32, m: u32, repeat: Repeat, label: Option<&str>) -> Alarm {
        let at = NaiveTime::from_hms_opt(h, m, 0).unwrap();
        Alarm { id: 1, at, repeat, label: label.map(str::to_string), lang: "en", next: super::super::alarm::next_ring(at, &repeat, now()).unwrap() }
    }

    #[test]
    fn said_back_in_words() {
        let d = |m, d| NaiveDate::from_ymd_opt(2027, m, d).unwrap();
        assert_eq!(set("en", &alarm(7, 0, Repeat::Once(NaiveDate::from_ymd_opt(2026, 12, 24).unwrap()), None), now()), "Alarm set for 7 am tomorrow.");
        assert_eq!(set("en", &alarm(9, 0, Repeat::Once(d(3, 3)), Some("dentist")), now()), "Alarm set for 9 am on Wednesday, March 3 \u{201c}dentist\u{201d}.");
        assert_eq!(set("en", &alarm(7, 0, Repeat::Days(WEEKDAYS), None), now()), "Alarm set for 7 am every weekday.");
        assert_eq!(set("en", &alarm(7, 0, Repeat::Days(0b101), None), now()), "Alarm set for 7 am every Monday and Wednesday.");
        assert_eq!(set("en", &alarm(9, 0, Repeat::Monthly(31), None), now()), "Alarm set for 9 am on the 31st of every month. In shorter months, it rings on the last day.");
        assert_eq!(set("en", &alarm(8, 0, Repeat::Yearly(6, 4), None), now()), "Alarm set for 8 am every year on June 4.");
        assert_eq!(set("es", &alarm(7, 0, Repeat::Once(d(3, 3)), None), now()), "Alarma puesta el miércoles, 3 de marzo a las 7.");
        assert_eq!(set("fr", &alarm(7, 30, Repeat::Daily, None), now()), "Alarme réglée tous les jours à 7:30.");
        assert_eq!(set("ja", &alarm(7, 0, Repeat::Once(d(3, 3)), None), now()), "3月3日（水曜日）の7時にアラームをセットしました。");
        assert_eq!(set("zh", &alarm(7, 0, Repeat::Days(WEEKDAYS), None), now()), "已设置工作日7点整的闹钟。");
        assert_eq!(rang("en", NaiveTime::from_hms_opt(7, 0, 0).unwrap(), Some("take pills")), "Your 7 am alarm. Take pills.");
        assert_eq!(past("en", NaiveTime::from_hms_opt(9, 0, 0).unwrap(), d(3, 3)), "March 3 at 9 am has already passed.");
        assert_eq!(snoozed("en", Duration::from_secs(600)), "Ringing again in 10 minutes.");
        assert_eq!(repeat_words("en", &alarm(7, 0, Repeat::Days(WEEKDAYS), None), now()), "Every weekday");
        assert_eq!(repeat_words("en", &alarm(9, 0, Repeat::Once(d(3, 3)), None), now()), "Wednesday, March 3");
    }
}
