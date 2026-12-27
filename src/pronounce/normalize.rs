//! Panoram's own step before pronunciation: turns what's written into what's said, for the
//! things AI replies are full of and misaki leaves unread ("8×8", "1–2 ms", "projord.com",
//! "Ctrl+C", "Dec 20", "3:45 pm", "~5"). Runs on the text; the result goes to [`super::G2P`].

use regex::{Captures, Regex};
use std::sync::OnceLock;

struct Rules {
    url: Regex,
    site: Regex,
    email: Regex,
    file: Regex,
    time: Regex,
    by: Regex,
    times: Regex,
    range: Regex,
    about: Regex,
    arrow: Regex,
    degrees: Regex,
    unit: Regex,
    month: Regex,
    day_month: Regex,
    month_alone: Regex,
    weekday: Regex,
    keys: Regex,
    per: Regex,
    slash: Regex,
}

fn rules() -> &'static Rules {
    static R: OnceLock<Rules> = OnceLock::new();
    R.get_or_init(|| Rules {
        url: Regex::new(r"\bhttps?://([^\s<>()]+[^\s<>().,;:!?'\x22])").unwrap(),
        // A site with a path and no scheme: "projord.com/panoram/terms".
        site: Regex::new(r"\b([A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,4}/[^\s<>()]*[^\s<>().,;:!?'\x22])").unwrap(),
        email: Regex::new(r"\b([A-Za-z0-9._%+-]+)@([A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)+)\b").unwrap(),
        // A word, a dot and a short ending: "projord.com", "Budget.xlsx", "main.rs".
        file: Regex::new(r"\b([A-Za-z0-9_-]+(?:\.[A-Za-z0-9_-]+)*)\.([A-Za-z]{2,4})\b").unwrap(),
        time: Regex::new(r"\b(\d{1,2}):(\d{2})\b(\s*[ap]\.?m\.?\b)?").unwrap(),
        by: Regex::new(r"(\d)\s*[×x]\s*(\d)").unwrap(),
        times: Regex::new(r"(\d)\s*×").unwrap(),
        range: Regex::new(r"(\d)\s*[–—]\s*(\d)").unwrap(),
        about: Regex::new(r"(?:~|≈)\s*(\d)").unwrap(),
        arrow: Regex::new(r"\s*(?:→|⇒|->)\s*").unwrap(),
        degrees: Regex::new(r"(\d)\s*°\s*([CF])?\b").unwrap(),
        unit: Regex::new(r"(\d)\s*(km/h|ms|px|fps|kHz|MHz|GHz|Hz|KB|MB|GB|TB|kb|km|kg|cm|mm|mph|kbps|Mbps)\b").unwrap(),
        month: Regex::new(r"\b(Jan|Feb|Mar|Apr|Jun|Jul|Aug|Sep|Sept|Oct|Nov|Dec)\.?(\s+\d)").unwrap(),
        // "27 Dec", "27th Dec." (day first).
        day_month: Regex::new(r"(\d(?:st|nd|rd|th)?\s+)(Jan|Feb|Mar|Apr|Jun|Jul|Aug|Sep|Sept|Oct|Nov|Dec)\b\.?").unwrap(),
        // "since Dec." with its dot; without one, "Jan" and "Mar" are also a name and a word.
        month_alone: Regex::new(r"\b(Feb|Apr|Jun|Jul|Aug|Sep|Sept|Oct|Nov|Dec)\.").unwrap(),
        // "Mon, Dec 27", "Fri. 3".
        weekday: Regex::new(r"\b(Mon|Tue|Tues|Wed|Thu|Thur|Thurs|Fri|Sat|Sun)\.?(,?\s+)(\d|Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec)").unwrap(),
        keys: Regex::new(r"\b(Ctrl|Alt|Shift|Cmd|Win|Fn|Option|Esc|Del)\s*\+\s*").unwrap(),
        per: Regex::new(r"(\d[^\s/]*)\s*/\s*(month|mo|year|yr|week|day|hour|hr|minute|min)\b").unwrap(),
        // Words with slashes between them: "brown/gray", "TCP/IP", "red/green/blue".
        slash: Regex::new(r"[A-Za-z][A-Za-z'-]*(?:/[A-Za-z][A-Za-z'-]*)+").unwrap(),
    })
}

/// Endings read as words; anything else is spelled out ("xlsx" → X L S X).
const SAID_ENDINGS: &[&str] = &["com", "org", "net", "app", "dev", "html", "edu", "gov"];

fn ending(e: &str) -> String {
    let l = e.to_lowercase();
    if SAID_ENDINGS.contains(&l.as_str()) {
        l
    } else {
        l.to_uppercase()
    }
}

/// "example.com/page" → "example dot com slash page".
fn address(s: &str) -> String {
    let mut out = String::new();
    for (i, part) in s.split('/').filter(|p| !p.is_empty()).enumerate() {
        if i > 0 {
            out.push_str(" slash ");
        }
        let pieces: Vec<&str> = part.split('.').collect();
        for (j, p) in pieces.iter().enumerate() {
            if j > 0 {
                out.push_str(" dot ");
            }
            if j > 0 && j == pieces.len() - 1 && i == 0 {
                out.push_str(&ending(p));
            } else {
                out.push_str(p);
            }
        }
    }
    out
}

fn unit_word(u: &str, one: bool) -> &'static str {
    let (s, p) = match u {
        "ms" => ("millisecond", "milliseconds"),
        "px" => ("pixel", "pixels"),
        "fps" => ("frame per second", "frames per second"),
        "Hz" => ("hertz", "hertz"),
        "kHz" => ("kilohertz", "kilohertz"),
        "MHz" => ("megahertz", "megahertz"),
        "GHz" => ("gigahertz", "gigahertz"),
        "KB" | "kb" => ("kilobyte", "kilobytes"),
        "MB" => ("megabyte", "megabytes"),
        "GB" => ("gigabyte", "gigabytes"),
        "TB" => ("terabyte", "terabytes"),
        "km" => ("kilometer", "kilometers"),
        "km/h" => ("kilometer per hour", "kilometers per hour"),
        "kg" => ("kilogram", "kilograms"),
        "cm" => ("centimeter", "centimeters"),
        "mm" => ("millimeter", "millimeters"),
        "mph" => ("mile per hour", "miles per hour"),
        "kbps" => ("kilobit per second", "kilobits per second"),
        "Mbps" => ("megabit per second", "megabits per second"),
        _ => ("", ""),
    };
    if one { s } else { p }
}

fn month(m: &str) -> &'static str {
    match m {
        "Jan" => "January",
        "Feb" => "February",
        "Mar" => "March",
        "Apr" => "April",
        "Jun" => "June",
        "Jul" => "July",
        "Aug" => "August",
        "Sep" | "Sept" => "September",
        "Oct" => "October",
        "Nov" => "November",
        _ => "December",
    }
}

fn weekday(d: &str) -> &'static str {
    match d {
        "Mon" => "Monday",
        "Tue" | "Tues" => "Tuesday",
        "Wed" => "Wednesday",
        "Thu" | "Thur" | "Thurs" => "Thursday",
        "Fri" => "Friday",
        "Sat" => "Saturday",
        _ => "Sunday",
    }
}

/// Words joined by slashes, as a person reads them: choices are "or" ("brown/gray" → "brown or
/// gray", "red/green/blue" → "red, green or blue"), "and/or" stays both words, and short
/// capitals read as letters with no word between ("TCP/IP", "I/O").
fn slashed(words: &str) -> String {
    let parts: Vec<&str> = words.split('/').collect();
    if parts.iter().all(|p| p.len() <= 4 && p.chars().all(|c| c.is_ascii_uppercase())) {
        return parts.join(" ");
    }
    if parts.len() == 2 && parts[0].eq_ignore_ascii_case("and") && parts[1].eq_ignore_ascii_case("or") {
        return format!("{} {}", parts[0], parts[1]);
    }
    let (last, rest) = parts.split_last().unwrap();
    format!("{} or {last}", rest.join(", "))
}

fn key(k: &str) -> &'static str {
    match k {
        "Ctrl" => "Control",
        "Alt" => "Alt",
        "Shift" => "Shift",
        "Cmd" => "Command",
        "Win" => "Windows",
        "Fn" => "Function",
        "Option" => "Option",
        "Esc" => "Escape",
        _ => "Delete",
    }
}

/// What's written, as it's said.
pub fn normalize(text: &str) -> String {
    let r = rules();
    let mut t = text.replace("e.g.", "for example").replace("i.e.", "that is");
    t = r.url.replace_all(&t, |c: &Captures| address(&c[1])).into_owned();
    t = r.site.replace_all(&t, |c: &Captures| address(&c[1])).into_owned();
    t = r.email.replace_all(&t, |c: &Captures| format!("{} at {}", address(&c[1]), address(&c[2]))).into_owned();
    // After the time and number rules would be too late: "3.5" must not become "3 dot 5", so the
    // file rule only takes a name that starts with a letter.
    t = r
        .file
        .replace_all(&t, |c: &Captures| {
            if c[1].chars().next().is_some_and(|ch| ch.is_ascii_digit()) {
                c[0].to_string()
            } else {
                format!("{} dot {}", address(&c[1]), ending(&c[2]))
            }
        })
        .into_owned();
    t = r
        .time
        .replace_all(&t, |c: &Captures| {
            let ampm = c.get(3).map(|m| m.as_str().trim().replace('.', "").to_lowercase());
            match (&c[2], ampm) {
                ("00", Some(a)) => format!("{} {a}", &c[1]),
                ("00", None) => format!("{} o'clock", &c[1]),
                (m, Some(a)) if m.starts_with('0') => format!("{} oh {} {a}", &c[1], &m[1..]),
                (m, None) if m.starts_with('0') => format!("{} oh {}", &c[1], &m[1..]),
                (m, Some(a)) => format!("{} {m} {a}", &c[1]),
                (m, None) => format!("{} {m}", &c[1]),
            }
        })
        .into_owned();
    t = r.by.replace_all(&t, "$1 by $2").into_owned();
    t = r.times.replace_all(&t, "$1 times").into_owned();
    t = r.range.replace_all(&t, "$1 to $2").into_owned();
    t = r.about.replace_all(&t, "about $1").into_owned();
    t = r.arrow.replace_all(&t, ", then ").into_owned();
    t = r
        .degrees
        .replace_all(&t, |c: &Captures| {
            let scale = match c.get(2).map(|m| m.as_str()) {
                Some("F") => " Fahrenheit",
                Some("C") => " Celsius",
                _ => "",
            };
            format!("{} degrees{scale}", &c[1])
        })
        .into_owned();
    t = r
        .unit
        .replace_all(&t, |c: &Captures| {
            // "1 ms" is one millisecond; "1.5 ms" and "21 ms" are milliseconds.
            let start = c.get(0).unwrap().start();
            let before = &t[..start + 1];
            let number: String = before.chars().rev().take_while(|ch| ch.is_ascii_digit() || *ch == '.' || *ch == ',').collect();
            let one = number == "1";
            format!("{} {}", &c[1], unit_word(&c[2], one))
        })
        .into_owned();
    t = r.weekday.replace_all(&t, |c: &Captures| format!("{}{}{}", weekday(&c[1]), &c[2], &c[3])).into_owned();
    t = r.month.replace_all(&t, |c: &Captures| format!("{}{}", month(&c[1]), &c[2])).into_owned();
    t = r.day_month.replace_all(&t, |c: &Captures| format!("{}{}", &c[1], month(&c[2]))).into_owned();
    t = r.month_alone.replace_all(&t, |c: &Captures| month(&c[1]).to_string()).into_owned();
    t = r.keys.replace_all(&t, |c: &Captures| format!("{} ", key(&c[1]))).into_owned();
    t = r.per.replace_all(&t, |c: &Captures| {
        let unit = match &c[2] {
            "mo" => "month",
            "yr" => "year",
            "hr" => "hour",
            "min" => "minute",
            u => u,
        };
        format!("{} a {unit}", &c[1])
    })
    .into_owned();
    // A path such as "/home/user" or "src/main" isn't a choice: only words with nothing joined
    // before them.
    let text = t.clone();
    r.slash
        .replace_all(&text, |c: &Captures| {
            let m = c.get(0).unwrap();
            match text[..m.start()].chars().next_back() {
                Some('/' | '.' | '\\') => m.as_str().to_string(),
                _ => slashed(m.as_str()),
            }
        })
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::normalize;

    #[test]
    fn says_what_is_written() {
        for (written, said) in [
            ("It is 8×8 pixels.", "It is 8 by 8 pixels."),
            ("About 3.5× faster.", "About 3.5 times faster."),
            ("It takes 1–2 ms.", "It takes 1 to 2 milliseconds."),
            ("It takes 1 ms.", "It takes 1 millisecond."),
            ("Wait ~5 seconds.", "Wait about 5 seconds."),
            ("Click File → Save.", "Click File, then Save."),
            ("Go to projord.com today.", "Go to projord dot com today."),
            ("Open Budget.xlsx now.", "Open Budget dot XLSX now."),
            ("On Dec 20, 2026.", "On December 20, 2026."),
            ("On Dec. 20.", "On December 20."),
            ("A 10 GB file at 60 fps.", "A 10 gigabytes file at 60 frames per second."),
            ("Use 16 kHz audio.", "Use 16 kilohertz audio."),
            ("Press Ctrl+C.", "Press Control C."),
            ("Email me at jo@example.com.", "Email me at jo at example dot com."),
            ("It is 72°F.", "It is 72 degrees Fahrenheit."),
            ("Visit https://example.com/page now.", "Visit example dot com slash page now."),
            ("It costs $5/month.", "It costs $5 a month."),
            ("It is 3:45 pm.", "It is 3 45 pm."),
            ("Meet at 9:00.", "Meet at 9 o'clock."),
            ("Meet at 9:05 am.", "Meet at 9 oh 5 am."),
            ("Use e.g. this.", "Use for example this."),
            ("Version 2.1.3 is out.", "Version 2.1.3 is out."),
            ("It costs $4.99 a month.", "It costs $4.99 a month."),
            ("Use Vulkan/Metal.", "Use Vulkan or Metal."),
            ("Light brown/gray stone.", "Light brown or gray stone."),
            ("It looks orange/green/speckled.", "It looks orange, green or speckled."),
            ("Check the TCP/IP and I/O settings.", "Check the TCP IP and I O settings."),
            ("Email and/or call.", "Email and or call."),
            ("Since Dec. it rained.", "Since December it rained."),
            ("On 27 Dec. we left.", "On 27 December we left."),
            ("On 27th Dec we left.", "On 27th December we left."),
            ("It's Mon, Dec 27.", "It's Monday, December 27."),
            ("It ends Fri. 3 pm.", "It ends Friday 3 pm."),
            ("Going 60 km/h.", "Going 60 kilometers per hour."),
            ("Jan said hi.", "Jan said hi."),
            ("See projord.com/panoram/terms.", "See projord dot com slash panoram slash terms."),
            ("It costs $5/month.", "It costs $5 a month."),
        ] {
            assert_eq!(normalize(written), said, "{written}");
        }
    }
}
