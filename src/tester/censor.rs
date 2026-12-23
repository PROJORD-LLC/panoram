//! Censoring what the Training Program records, before anything is written.
//!
//! Mail, chat and banking stay in the recordings, so Pano learns to use them, but what's in them
//! doesn't. Each picture is checked against what the window's accessibility interface says is
//! on screen (UI Automation on Windows, the accessibility interface on macOS, AT-SPI on Linux):
//! every element's text and where it is.
//!
//! - **Mail, chat and bank windows** ([`place_of_program`], [`place_of_host`], [`place_of_title`]):
//!   mail, messaging and money programs, and browsers showing a webmail, messaging or banking site (read from the
//!   page's address, or the window title when there's no address). The whole window is blacked
//!   out except the program's own controls: buttons, menu items, tabs, check boxes, links and
//!   labels whose every word is a common interface word ([`UI_WORDS`]), small, and with nothing
//!   from [`sensitive`] in them. Names, subjects, messages, balances, transactions and what's
//!   typed in fields stay black. Everything typed there is recorded as "typed", with Enter, Tab,
//!   Backspace, arrows and shortcuts kept.
//! - **Every window**: any element whose text looks like a card number (Luhn check), an account or
//!   ID number (8 or more digits), a Social Security number, an IBAN (checksum), a UK National
//!   Insurance number, an email address, a phone number or a one-time code is blacked out
//!   ([`sensitive`]). So is a password field. Typing into a field whose name asks for one of these,
//!   or whose text has one, is recorded as "typed".
//! - **Fails closed.** In a mail, chat or bank window, in a window where something sensitive was found,
//!   and in a browser page not read yet, a picture is recorded only when the window was read,
//!   completely, after the picture last changed. Until then nothing is recorded for that moment:
//!   no picture, close-up, keyframe or keys.
//!
//! The boxes are applied to the full-size picture, and the small picture and close-up are made
//! from it, so every file written (and every keyframe taken from it) is censored the same way.
//!
//! What it can't see: text a program draws without telling the accessibility interface (games,
//! some canvas-drawn pages, pictures of text such as a scanned check), outside mail, chat and bank
//! windows. In those windows it's covered anyway, as everything but the controls is.

use regex::Regex;
use std::sync::LazyLock;

/// A box in the window, as shares of its inside (0-1): left, top, right, bottom.
pub type Rect = [f32; 4];

/// A mail, chat or bank window: everything but the program's controls is blacked out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Mail,
    /// Messaging: chat apps, team chat, direct messages.
    Chat,
    Bank,
}

impl Place {
    pub fn name(self) -> &'static str {
        match self {
            Place::Mail => "mail",
            Place::Chat => "chat",
            Place::Bank => "bank",
        }
    }
}

// ─────────────────────────────────── Where: mail and banks ───────────────────────────────────

/// Mail programs, by program file name (lowercase, without .exe) or the program's own name.
const MAIL_PROGRAMS: &[&str] = &[
    "outlook", "olk", "hxoutlook", "hxmail", "microsoft outlook", "mail", "apple mail", "windows mail", "winmail", "thunderbird",
    "mozilla thunderbird", "betterbird", "spark", "spark desktop", "sparkdesktop", "readdle spark", "mailclient", "em client",
    "emclient", "mailbird", "postbox", "airmail", "mimestream", "canary mail", "canarymail", "mailspring", "evolution", "geary",
    "kmail", "claws-mail", "sylpheed", "bluemail", "edison mail", "superhuman", "missive", "hey", "proton mail", "protonmail",
    "proton mail bridge", "tutanota", "tuta mail", "foxmail", "the bat!", "thebat", "pegasus mail", "winmail32",
];
/// Money programs: banking, budgeting and accounts.
const MONEY_PROGRAMS: &[&str] = &[
    "qw", "quicken", "moneydance", "gnucash", "moneymoney", "banktivity", "kmymoney", "homebank", "msmoney", "microsoft money",
    "moneywiz", "ynab",
];
/// Messaging programs: chat apps, team chat, text messages from a phone.
const CHAT_PROGRAMS: &[&str] = &[
    "slack", "teams", "ms-teams", "msteams", "microsoft teams", "microsoft teams (work or school)", "microsoft teams classic",
    "discord", "discordptb", "discordcanary", "whatsapp", "whatsapp.root", "whatsapp beta", "telegram", "telegram desktop",
    "ayugram", "signal", "signal beta", "messenger", "facebook messenger", "skype", "skypeapp", "lync", "skype for business",
    "zoom", "zoom workplace", "google chat", "messages", "imessage", "element", "element-desktop", "viber", "line", "wechat",
    "weixin", "wechatapp", "kakaotalk", "mattermost", "rocket.chat", "wire", "threema", "beeper", "franz", "ferdium", "rambox",
    "zulip", "keybase", "jami", "pidgin", "hexchat", "mirc", "phoneexperiencehost", "phone link", "your phone", "groupme",
    "chatwork", "webex", "ciscocollabhost", "ringcentral", "dingtalk", "lark", "feishu", "qq", "zalo",
];
/// Parts of a program's own name that make it a mail or money program wherever they appear.
const PROGRAM_PARTS: &[(&str, Place)] = &[
    ("outlook", Place::Mail),
    ("thunderbird", Place::Mail),
    ("mailbird", Place::Mail),
    ("em client", Place::Mail),
    ("betterbird", Place::Mail),
    ("mailspring", Place::Mail),
    ("quicken", Place::Bank),
    ("slack", Place::Chat),
    ("microsoft teams", Place::Chat),
    ("discord", Place::Chat),
    ("whatsapp", Place::Chat),
    ("telegram", Place::Chat),
    ("skype", Place::Chat),
    ("messenger", Place::Chat),
];

/// A mail, messaging or money program, by its file name (`stem`) or own name (`program`).
pub fn place_of_program(stem: &str, program: &str) -> Option<Place> {
    let (stem, program) = (stem.trim().to_lowercase(), program.trim().to_lowercase());
    for name in [&stem, &program] {
        if MAIL_PROGRAMS.contains(&name.as_str()) {
            return Some(Place::Mail);
        }
        if MONEY_PROGRAMS.contains(&name.as_str()) {
            return Some(Place::Bank);
        }
        if CHAT_PROGRAMS.contains(&name.as_str()) {
            return Some(Place::Chat);
        }
    }
    PROGRAM_PARTS.iter().find(|(part, _)| program.contains(part) || stem.contains(part)).map(|(_, p)| *p)
}

/// Browsers, by program file name: their pages are told apart by address.
const BROWSERS: &[&str] = &[
    "chrome", "msedge", "firefox", "brave", "opera", "opera_gx", "vivaldi", "chromium", "arc", "safari", "iexplore", "waterfox",
    "librewolf", "floorp", "zen", "thorium", "browser", "yandex", "whale", "duckduckgo", "sidekick", "maxthon", "palemoon",
    "seamonkey", "epiphany", "falkon", "midori", "qutebrowser", "orion", "sigmaos", "comet", "dia",
];

pub fn is_browser(stem: &str) -> bool {
    BROWSERS.contains(&stem.trim().to_lowercase().as_str())
}

/// Webmail sites: the host, or any host ending in "." and it.
const MAIL_DOMAINS: &[&str] = &[
    "mail.google.com", "inbox.google.com", "outlook.live.com", "outlook.office.com", "outlook.office365.com",
    "outlook.cloud.microsoft", "outlook.com", "hotmail.com", "mail.yahoo.com", "mail.aol.com", "mail.proton.me", "proton.me",
    "protonmail.com", "fastmail.com", "fastmail.fm", "mail.zoho.com", "mail.zoho.eu", "mail.zoho.in", "gmx.com", "gmx.net",
    "gmx.de", "web.de", "mail.com", "mail.yandex.com", "mail.yandex.ru", "mail.ru", "tutanota.com", "tuta.com", "tuta.io",
    "hey.com", "posteo.de", "mailbox.org", "mail.superhuman.com", "missiveapp.com", "frontapp.com", "hushmail.com",
    "runbox.com", "startmail.com", "mail.163.com", "mail.126.com", "mail.qq.com", "exmail.qq.com", "mail.naver.com",
    "mail.daum.net", "laposte.net", "orange.fr", "libero.it", "seznam.cz", "email.t-online.de", "mail.lycos.com",
    "zohomail.com", "mailfence.com", "titan.email", "spacemail.com",
];
/// Webmail that lives under a path of a bigger site: (host, path start).
const MAIL_PATHS: &[(&str, &str)] = &[
    ("icloud.com", "/mail"),
    ("office.com", "/mail"),
    ("live.com", "/mail"),
    ("zoho.com", "/mail"),
    ("aol.com", "/webmail"),
];
/// Messaging sites: the host, or any host ending in "." and it.
const CHAT_DOMAINS: &[&str] = &[
    "slack.com", "teams.microsoft.com", "teams.live.com", "teams.cloud.microsoft", "web.whatsapp.com", "web.telegram.org",
    "messenger.com", "chat.google.com", "messages.google.com", "voice.google.com", "web.skype.com", "app.element.io",
    "web.wechat.com", "wx.qq.com", "cloud.mattermost.com", "rocket.chat", "zulipchat.com", "chat.zalo.me", "app.intercom.com",
    "web.groupme.com", "chat.reddit.com", "app.zoom.us", "discordapp.com", "app.chatwork.com", "web.webex.com",
    "app.ringcentral.com", "web.kakao.com", "app.beeper.com", "app.slack.com",
];
/// Messaging under a path of a bigger site: (host, path start).
const CHAT_PATHS: &[(&str, &str)] = &[
    ("discord.com", "/channels"),
    ("discord.com", "/app"),
    ("linkedin.com", "/messaging"),
    ("x.com", "/messages"),
    ("x.com", "/i/chat"),
    ("twitter.com", "/messages"),
    ("facebook.com", "/messages"),
    ("instagram.com", "/direct"),
    ("reddit.com", "/chat"),
    ("teams.microsoft.com", "/"),
];
/// Banks, payments, brokers, crypto exchanges, credit bureaus and tax sites: the host, or any host
/// ending in "." and it.
const BANK_DOMAINS: &[&str] = &[
    "paypal.com", "paypal.me", "venmo.com", "wise.com", "transferwise.com", "revolut.com", "cash.app", "chase.com",
    "wellsfargo.com", "wf.com", "citi.com", "capitalone.com", "pnc.com", "truist.com", "td.com", "ally.com", "schwab.com",
    "fidelity.com", "vanguard.com", "etrade.com", "robinhood.com", "coinbase.com", "kraken.com", "binance.com", "binance.us",
    "gemini.com", "crypto.com", "blockchain.com", "sofi.com", "chime.com", "discover.com", "americanexpress.com", "synchrony.com",
    "mysynchrony.com", "barclaycardus.com", "barclays.co.uk", "barclays.com", "natwest.com", "rbs.co.uk", "halifax.co.uk",
    "nationwide.co.uk", "monzo.com", "rbc.com", "rbcroyalbank.com", "bmo.com", "cibc.com", "desjardins.com", "tangerine.ca",
    "simplii.com", "commbank.com.au", "westpac.com.au", "anz.com", "anz.com.au", "nab.com.au", "societegenerale.fr",
    "credit-agricole.fr", "labanquepostale.fr", "n26.com", "bunq.com", "abnamro.nl", "ubs.com", "credit-suisse.com",
    "intesasanpaolo.com", "unicredit.it", "caixabank.es", "seb.se", "swedbank.se", "handelsbanken.se", "dnb.no",
    "navyfederal.org", "penfed.org", "usaa.com", "regions.com", "huntington.com", "53.com", "fifththird.com", "mtb.com",
    "firstcitizens.com", "morganstanley.com", "merrilledge.com", "ml.com", "tdameritrade.com", "interactivebrokers.com",
    "ibkr.com", "webull.com", "wealthfront.com", "betterment.com", "acorns.com", "stash.com", "public.com", "m1.com",
    "creditkarma.com", "experian.com", "equifax.com", "transunion.com", "mint.intuit.com", "turbotax.intuit.com",
    "hrblock.com", "irs.gov", "ssa.gov", "zellepay.com", "card.apple.com", "klarna.com", "affirm.com", "afterpay.com",
    "payoneer.com", "remitly.com", "westernunion.com", "xoom.com", "moneygram.com", "dashboard.stripe.com", "alipay.com",
    "paytm.com", "phonepe.com", "nubank.com.br", "itau.com.br", "bradesco.com.br", "mercadopago.com", "kotak.com",
    "sbi.co.in", "onlinesbi.sbi", "golden1.com", "alliantcreditunion.org", "secumd.org", "ncsecu.org", "americafirst.com",
    "mountainamerica.com", "ent.com", "psecu.com",
];
/// Bank brands that use many country domains: any part of the host equal to one.
const BANK_LABELS: &[&str] = &[
    "hsbc", "santander", "ing", "citi", "citibank", "barclays", "nordea", "bbva", "sparkasse", "raiffeisen", "postfinance",
    "bnpparibas", "creditmutuel", "lcl", "boursorama", "fortuneo", "n26", "revolut", "monzo", "paypal", "venmo", "chase",
    "schwab", "fidelity", "vanguard", "amex", "americanexpress", "capitalone", "wellsfargo", "truist", "usaa", "coinbase",
    "robinhood", "etrade", "danskebank", "rabobank", "abnamro", "commerzbank", "unicredit", "lloyds", "natwest", "scotiabank",
    "standardchartered", "dbs", "ocbc", "uob", "maybank", "icici", "hdfc", "westpac", "commbank", "netbank", "ebanking",
    "onlinebanking", "banking",
];
/// Hosts with "bank" in them that aren't banks (finance news and the like).
const NOT_BANKS: &[&str] = &["bankrate", "bankless", "bankmycell", "databank", "foodbank", "bloodbank"];

/// The host and path of an address ("https://mail.google.com/mail/u/0" or "chase.com"), lowercase.
pub fn host_of(address: &str) -> Option<(String, String)> {
    let a = address.trim().to_lowercase();
    if a.contains(' ') || a.is_empty() {
        return None;
    }
    let rest = match a.split_once("://") {
        Some((scheme, rest)) if scheme == "http" || scheme == "https" => rest,
        Some(_) => return None,
        None => a.as_str(),
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, path) = rest.split_at(end);
    let host = authority.rsplit('@').next().unwrap_or(authority);
    let host = host.split(':').next().unwrap_or(host).trim_end_matches('.');
    let ok = host.contains('.')
        && host.split('.').all(|l| !l.is_empty())
        && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        && host.rsplit('.').next().is_some_and(|tld| tld.chars().all(|c| c.is_ascii_alphabetic()));
    ok.then(|| (host.to_string(), if path.is_empty() { "/".to_string() } else { path.to_string() }))
}

fn under(host: &str, domain: &str) -> bool {
    host == domain || host.strip_suffix(domain).is_some_and(|h| h.ends_with('.'))
}

/// A webmail, messaging or banking site, by its host and path.
pub fn place_of_host(host: &str, path: &str) -> Option<Place> {
    let host = host.trim_start_matches("www.");
    if MAIL_DOMAINS.iter().any(|d| under(host, d))
        || MAIL_PATHS.iter().any(|(h, p)| host == *h && path.starts_with(p))
        || ["mail.", "webmail.", "email.", "inbox."].iter().any(|p| host.starts_with(p))
    {
        return Some(Place::Mail);
    }
    if CHAT_DOMAINS.iter().any(|d| under(host, d)) || CHAT_PATHS.iter().any(|(h, p)| host == *h && path.starts_with(p)) {
        return Some(Place::Chat);
    }
    if BANK_DOMAINS.iter().any(|d| under(host, d)) {
        return Some(Place::Bank);
    }
    let labels: Vec<&str> = host.split('.').collect();
    if labels.iter().any(|l| BANK_LABELS.contains(l)) {
        return Some(Place::Bank);
    }
    // The name the site registered: the part before the ending (and before "co.uk" and the like).
    let n = labels.len();
    let second = if n >= 3 && ["co", "com", "org", "net", "gov", "ac"].contains(&labels[n - 2]) { labels[n - 3] } else { labels[n.saturating_sub(2)] };
    let named = |l: &str| {
        (l.contains("bank") && !NOT_BANKS.iter().any(|x| l.contains(x)))
            || l.contains("creditunion")
            || l.contains("credit-union")
            || l.ends_with("fcu")
    };
    if labels.iter().any(|l| named(l))
        // Credit unions: "becu", "dcu", "mecu".
        || (second.ends_with("cu") && (3..=8).contains(&second.len()))
        || host.starts_with("cu.")
    {
        return Some(Place::Bank);
    }
    None
}

/// A whole part of a window title (between " - ", " | " and the like) that names a messaging app.
const CHAT_TITLE_PARTS: &[&str] = &[
    "Slack", "Discord", "WhatsApp", "Telegram", "Messenger", "Skype", "Microsoft Teams", "Teams", "Google Chat", "Signal",
    "Viber", "WeChat", "Element", "Messages", "Google Messages", "Mattermost", "Zoom", "Zoom Workplace", "LINE", "Phone Link",
];
/// Phrases in a window title that mean messaging.
const CHAT_TITLE: &[&str] = &["whatsapp", "microsoft teams", "google chat", "facebook messenger", "messenger.com", "telegram web"];
/// Phrases in a window title that mean mail or a bank, when there's no address to read.
const MAIL_TITLE: &[&str] = &[
    "gmail", "yahoo mail", "proton mail", "protonmail", "icloud mail", "zoho mail", "aol mail", "fastmail", "tuta mail",
    "tutanota", "webmail", "roundcube", "outlook web app", "inbox",
];
const BANK_TITLE: &[&str] = &[
    "online banking", "internet banking", "mobile banking", "digital banking", "personal banking", "business banking",
    "netbanking", "net banking", "e-banking", "ebanking", "bank of america", "wells fargo", "capital one", "credit union",
    "paypal", "venmo", "coinbase", "robinhood", "charles schwab", "fidelity investments", "american express", "citibank",
    "barclays", "hsbc", "santander", "revolut", "monzo", "credit karma", "navy federal", "us bank", "u.s. bank", "chase online",
    "chase.com", "td bank", "pnc bank", "truist", "usaa", "e*trade", "cash app",
];

/// Mail, messaging or a bank, by the window title alone. Conservative: only words that mean it ("Bankrate:
/// best savings rates" isn't a bank).
pub fn place_of_title(title: &str) -> Option<Place> {
    let lower = title.to_lowercase();
    let words = |p: &str| {
        lower.match_indices(p).any(|(i, _)| {
            let before = lower[..i].chars().next_back().is_none_or(|c| !c.is_alphanumeric());
            let after = lower[i + p.len()..].chars().next().is_none_or(|c| !c.is_alphanumeric());
            before && after
        })
    };
    // "Outlook" as one part of the title ("Mail - Jordan - Outlook"), not "the economic outlook".
    let outlook = title.split(['-', '|', '\u{2014}', '\u{2013}', '\u{00b7}']).map(str::trim).any(|p| p == "Outlook" || p == "Mail");
    if outlook || MAIL_TITLE.iter().any(|p| words(p)) {
        return Some(Place::Mail);
    }
    // A messaging app's name as a whole part ("general - Acme - Slack"), not "signal processing".
    let chat_part = title.split(['-', '|', '\u{2014}', '\u{2013}', '\u{00b7}']).map(str::trim).any(|p| CHAT_TITLE_PARTS.contains(&p));
    if chat_part || CHAT_TITLE.iter().any(|p| words(p)) {
        return Some(Place::Chat);
    }
    if BANK_TITLE.iter().any(|p| words(p)) {
        return Some(Place::Bank);
    }
    None
}

// ──────────────────────────────────── What: sensitive text ────────────────────────────────────

/// Why a text counts as sensitive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    Email,
    Card,
    Iban,
    Number,
    Phone,
    NationalId,
    Amount,
    Code,
}

static EMAIL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[A-Za-z0-9._%+\-]+@[A-Za-z0-9\-]+(?:\.[A-Za-z0-9\-]+)*\.[A-Za-z]{2,}").unwrap());
/// Digits, each group joined by at most one space or dash: "4111 1111 1111 1111", "123-45-6789".
static DIGITS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d(?:[ \-]?\d)+").unwrap());
static PHONE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:\+\d{1,3}[ .\-]?)?\(\d{3}\)[ .\-]?\d{3}[ .\-]?\d{4}|\b\d{3}\.\d{3}\.\d{4}\b").unwrap());
static IBAN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b[A-Z]{2}\d{2}(?: ?[A-Z0-9]){11,30}\b").unwrap());
/// UK National Insurance numbers.
static NINO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b[A-CEGHJ-PR-TW-Z]{2} ?\d{2} ?\d{2} ?\d{2} ?[A-D]\b").unwrap());
static AMOUNT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[$€£¥₹₩₽¢]\s?\d|\d\s?(?:USD|EUR|GBP|CAD|AUD|CHF|JPY|INR|MXN|BRL|SEK|NOK|DKK|NZD|kr)\b|\b(?:USD|EUR|GBP|CAD|AUD|CHF)\s?\d").unwrap()
});
static CODE_WORD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:code|otp|passcode|pin|verification|verify|one-time|one time|2fa|two-factor|security|token|confirmation)\b").unwrap()
});
static CODE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b\d{3}[ \-]\d{3,5}\b|\b\d{4,8}\b").unwrap());
/// A text that's only a 6 to 8 digit code ("482 913").
static ONLY_CODE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*(?:\d{6,8}|\d{3}[ \-]\d{3,5})\s*$").unwrap());
/// Dates and times written with dashes ("2026-12-21", "2026-11-24-08-17-25", "21-12-2026").
static DATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:\d{4}-\d{2}-\d{2}(?:[- ]\d{2}){0,3}|\d{2}-\d{2}-\d{4})$").unwrap());

/// A run of digits that stands alone: not part of a word or code like "id=1d8c332e", and not a
/// date.
fn standalone(text: &str, m: &regex::Match) -> bool {
    let before = text[..m.start()].chars().next_back().is_none_or(|c| !c.is_alphanumeric());
    let after = text[m.end()..].chars().next().is_none_or(|c| !c.is_alphanumeric());
    before && after && !DATE.is_match(m.as_str())
}

/// The Luhn check every payment card number passes.
pub fn luhn(digits: &[u8]) -> bool {
    if digits.len() < 13 || digits.len() > 19 {
        return false;
    }
    let sum: u32 = digits
        .iter()
        .rev()
        .enumerate()
        .map(|(i, d)| {
            let d = *d as u32;
            if i % 2 == 1 {
                let x = d * 2;
                if x > 9 { x - 9 } else { x }
            } else {
                d
            }
        })
        .sum();
    sum % 10 == 0
}

/// The IBAN check: moved and read as a number, it leaves 1 when divided by 97.
pub fn iban_ok(s: &str) -> bool {
    let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    if s.len() < 15 || s.len() > 34 || !s.is_ascii() {
        return false;
    }
    let moved = format!("{}{}", &s[4..], &s[..4]);
    let mut rem: u32 = 0;
    for c in moved.chars() {
        let v = match c {
            '0'..='9' => c as u32 - '0' as u32,
            'A'..='Z' => c as u32 - 'A' as u32 + 10,
            _ => return false,
        };
        rem = if v >= 10 { (rem * 100 + v) % 97 } else { (rem * 10 + v) % 97 };
    }
    rem == 1
}

/// Why `text` is sensitive, if it is. `bank`: also money amounts (on a bank page).
pub fn sensitive(text: &str, bank: bool) -> Option<Why> {
    if text.len() < 4 {
        return None;
    }
    if EMAIL.is_match(text) {
        return Some(Why::Email);
    }
    if IBAN.find_iter(text).any(|m| iban_ok(m.as_str())) {
        return Some(Why::Iban);
    }
    for m in DIGITS.find_iter(text) {
        if !standalone(text, &m) {
            continue;
        }
        let digits: Vec<u8> = m.as_str().bytes().filter(u8::is_ascii_digit).map(|b| b - b'0').collect();
        if luhn(&digits) {
            return Some(Why::Card);
        }
        if digits.len() >= 8 {
            return Some(Why::Number);
        }
    }
    if PHONE.is_match(text) {
        return Some(Why::Phone);
    }
    if NINO.is_match(text) {
        return Some(Why::NationalId);
    }
    if ONLY_CODE.is_match(text) || (CODE_WORD.is_match(text) && CODE.is_match(text)) {
        return Some(Why::Code);
    }
    if bank && AMOUNT.is_match(text) {
        return Some(Why::Amount);
    }
    None
}

/// The same text with anything sensitive replaced (for window titles kept with a recording).
pub fn scrub(text: &str) -> String {
    let t = EMAIL.replace_all(text, "[hidden]");
    let t = PHONE.replace_all(&t, "[hidden]");
    let t = NINO.replace_all(&t, "[hidden]");
    let mut out = String::with_capacity(t.len());
    let mut last = 0;
    for m in DIGITS.find_iter(&t) {
        if m.as_str().bytes().filter(u8::is_ascii_digit).count() >= 6 && standalone(&t, &m) {
            out.push_str(&t[last..m.start()]);
            out.push_str("[hidden]");
            last = m.end();
        }
    }
    out.push_str(&t[last..]);
    out
}

/// Names of fields that ask for something sensitive: typing there is hidden.
static SENSITIVE_FIELD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)card|cvv|cvc|csc|security code|expir|account|routing|iban|swift|\bbic\b|sort code|\bssn\b|social security|\btax\b|\btin\b|\bein\b|passport|licen[cs]e|national|\bid number|\bpin\b|otp|one-time|verification|passcode|\bcode\b|phone|mobile|birth|\bdob\b|e-?mail|salary|income",
    )
    .unwrap()
});

pub fn sensitive_field(name: &str) -> bool {
    SENSITIVE_FIELD.is_match(name)
}

// ─────────────────────────────── Which elements stay visible ────────────────────────────────

/// Words of a program's own controls: a control or label whose every word is here stays
/// visible on a mail, chat or bank page. Anything else there (a person's name, a payee, a subject) is
/// blacked out.
pub const UI_WORDS: &[&str] = &[
    "a", "about", "accept", "access", "account", "accounts", "action", "actions", "activity", "add", "address", "addresses",
    "advanced", "alerts", "all", "an", "and", "app", "apply", "apps", "archive", "archived", "as", "at", "attach", "attachment",
    "attachments", "autofill", "available", "back", "balance", "balances", "bar", "bcc", "bill", "bills", "block", "bold",
    "bookmark", "bookmarks", "browser", "by", "calendar", "cancel", "card", "cards", "categories", "category", "cc", "center",
    "change", "chat", "check", "checking", "choose", "chrome", "clear", "close", "collapse", "compose", "confirm", "connection",
    "contact", "contacts", "continue", "control", "controls", "conversation", "conversations", "copy", "create", "credit",
    "current", "customer", "customize", "date", "debit", "default", "delete", "deleted", "deposit", "deposits", "description",
    "details", "discard", "dismiss", "display", "document", "documents", "done", "down", "download", "downloads", "draft",
    "drafts", "edge", "edit", "email", "emails", "enter", "expand", "export", "extensions", "favorites", "file", "files",
    "filter", "filters", "find", "flag", "flagged", "folder", "folders", "font", "for", "format", "forward", "from", "get",
    "go", "google", "help", "hide", "history", "home", "important", "in", "inbox", "info", "information", "insert", "invest",
    "investments", "italic", "item", "items", "junk", "keyboard", "label", "labels", "language", "learn", "less", "link",
    "list", "load", "loans", "location", "lock", "log", "login", "logout", "mail", "main", "manage", "mark", "maximise",
    "maximize", "me", "menu", "message", "messages", "minimise", "minimize", "mobile", "more", "move", "my", "name",
    "navigation", "new", "newer", "next", "no", "not", "notes", "notifications", "of", "off", "offers", "ok", "older", "on",
    "open", "options", "or", "other", "out", "outbox", "overview", "page", "panel", "password", "passwords", "pay", "payee",
    "payees", "payment", "payments", "pending", "people", "pin", "plan", "plans", "pop", "preferences", "preview", "previous",
    "primary", "print", "priority", "privacy", "profile", "promotions", "read", "reading", "receive", "recent", "refresh",
    "reload", "remove", "reply", "report", "request", "required", "reset", "restore", "results", "rewards", "save", "saved",
    "savings", "schedule", "scheduled", "screen", "search", "secure", "security", "see", "select", "selected", "send", "sent",
    "service", "services", "settings", "share", "show", "side", "sign", "signature", "site", "snooze", "snoozed", "social",
    "sort", "spam", "split", "starred", "start", "statement", "statements", "status", "subject", "submit", "summary",
    "support", "switch", "sync", "tab", "tabs", "tasks", "the", "this", "to", "today", "toggle", "tools", "total",
    "transaction", "transactions", "transfer", "transfers", "translate", "trash", "type", "undo", "unread", "up", "update",
    "updates", "upload", "user", "verified", "channel", "channels", "thread", "threads", "dm", "dms", "direct", "huddle",
    "huddles", "call", "calls", "video", "mute", "unmute", "react", "reaction", "reactions", "emoji", "mention", "mentions",
    "pinned", "members", "member", "workspace", "server", "servers", "friends", "online", "offline", "away", "later", "chats",
    "group", "groups", "stories", "story", "camera", "microphone", "voice", "leave", "join", "invite", "gif", "sticker",
    "stickers", "meeting", "meetings", "meet", "camera", "screen", "raise", "hand", "participants", "people", "apps", "teams",
    "team", "posts", "files", "notes", "communities", "community", "updates", "archived", "starred", "drafts", "browse", "view", "views", "wallet", "window", "windows", "with", "yes", "you", "your",
    "zoom",
];

/// A control as the accessibility interface describes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Buttons, split buttons, column headers.
    Button,
    Link,
    MenuItem,
    Tab,
    /// Check boxes and radio buttons.
    Check,
    Text,
    /// Text fields and combo boxes (their value is what's shown).
    Edit,
    /// A web page or document: its value is the address.
    Document,
    Image,
    /// List, table, tree and grid items.
    Item,
    /// Groups, panes, lists, tables, toolbars: what holds other elements.
    Container,
    /// Scroll bars, sliders and the like.
    Other,
}

/// One element on screen.
#[derive(Clone, Debug)]
pub struct Element {
    pub kind: Kind,
    pub name: String,
    pub value: String,
    pub rect: Rect,
    pub password: bool,
    pub focused: bool,
}

/// What to black out of a picture: with `cover`, all of it except `keep`; then `hide`, always.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mask {
    pub cover: bool,
    pub keep: Vec<Rect>,
    pub hide: Vec<Rect>,
}

impl Mask {
    /// Nothing to black out.
    pub fn is_empty(&self) -> bool {
        !self.cover && self.hide.is_empty()
    }
}

/// What one reading of a window says.
#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub place: Option<Place>,
    /// The page's host, for a browser.
    pub host: Option<String>,
    pub mask: Mask,
    /// Enough of the window was read to trust the mask (mail and bank windows need it).
    pub complete: bool,
    /// Something sensitive was found outside a mail, chat or bank window.
    pub hot: bool,
    /// Typing goes into a field that's sensitive: record it as "typed".
    pub hide_typing: bool,
    /// Elements with text: almost none means a game or a picture, read less often.
    pub named: usize,
}

fn area(r: &Rect) -> f32 {
    (r[2] - r[0]).max(0.0) * (r[3] - r[1]).max(0.0)
}

fn inside(r: &Rect, of: &Rect) -> bool {
    let (cx, cy) = ((r[0] + r[2]) / 2.0, (r[1] + r[3]) / 2.0);
    cx >= of[0] && cx <= of[2] && cy >= of[1] && cy <= of[3]
}

/// Whether a label's or control's name is only interface words (and small numbers: "Inbox 3").
pub fn interface_words(name: &str) -> bool {
    let mut any = false;
    for w in name.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()) {
        if w.chars().all(|c| c.is_ascii_digit()) {
            if w.len() > 3 {
                return false;
            }
            continue;
        }
        if !UI_WORDS.contains(&w.to_lowercase().as_str()) {
            return false;
        }
        any = true;
    }
    any || name.trim().chars().count() <= 1
}

/// A control that stays visible on a mail, chat or bank page.
fn keepable(e: &Element, bank: bool) -> bool {
    let small = area(&e.rect) <= 0.04 && (e.rect[3] - e.rect[1]) <= 0.12;
    if !small || e.password {
        return false;
    }
    let name = e.name.trim();
    let named_ok = name.chars().count() <= 40 && name.split_whitespace().count() <= 6 && sensitive(name, bank).is_none() && interface_words(name);
    match e.kind {
        // An icon without a name shows no text.
        Kind::Button | Kind::MenuItem | Kind::Tab | Kind::Check | Kind::Other => name.is_empty() || named_ok,
        Kind::Link | Kind::Text => !name.is_empty() && named_ok,
        Kind::Edit => e.value.trim().is_empty() && (name.is_empty() || named_ok),
        Kind::Document | Kind::Image | Kind::Item | Kind::Container => false,
    }
}

/// What to black out, from the elements read: `hint` is the place known from the program or
/// title, `browser` whether it's a browser (its page's address decides).
pub fn plan(elements: &[Element], hint: Option<Place>, browser: bool) -> Plan {
    let docs: Vec<&Element> = elements.iter().filter(|e| e.kind == Kind::Document && area(&e.rect) > 0.0).collect();
    let in_page = |e: &Element| docs.iter().any(|d| inside(&e.rect, &d.rect));
    // The page's address: a document's value (Chromium, Firefox), else the address bar's.
    let host = if browser {
        docs.iter()
            .map(|d| d.value.as_str())
            .chain(elements.iter().filter(|e| e.kind == Kind::Edit && !in_page(e)).map(|e| e.value.as_str()))
            .find_map(host_of)
    } else {
        None
    };
    let place = hint.or_else(|| host.as_ref().and_then(|(h, p)| place_of_host(h, p)));
    let bank = place == Some(Place::Bank);
    let mut out = Plan { place, host: host.map(|(h, _)| h), ..Plan::default() };
    out.named = elements.iter().filter(|e| !e.name.trim().is_empty() || !e.value.trim().is_empty()).count();
    for e in elements {
        if area(&e.rect) <= 0.0 {
            continue;
        }
        let text = if e.value.is_empty() { e.name.clone() } else { format!("{} {}", e.name, e.value) };
        // A document's value is its address, shown in the address bar, not on the page.
        let found = if e.kind == Kind::Document { sensitive(&e.name, bank) } else { sensitive(&text, bank) };
        // Fields that take a secret (redact.rs, the rule every capture shares): a card's security
        // code or expiry is too short to look like anything on its own.
        let secret_field = e.kind == Kind::Edit && crate::redact::secret_field(&e.name, e.password);
        if e.password || found.is_some() || secret_field {
            out.mask.hide.push(e.rect);
            out.hot |= found.is_some();
        }
        let digits = e.value.chars().filter(char::is_ascii_digit).count();
        if e.focused && e.kind == Kind::Edit && (e.password || found.is_some() || sensitive_field(&e.name) || digits >= 4) {
            out.hide_typing = true;
        }
    }
    if place.is_some() {
        out.hot = false;
        out.hide_typing = true;
        out.mask.cover = true;
        for e in elements.iter().filter(|e| area(&e.rect) > 0.0) {
            let address_bar = browser && e.kind == Kind::Edit && !in_page(e) && host_of(&e.value).is_some() && sensitive(&e.value, false).is_none();
            if address_bar || keepable(e, bank) {
                out.mask.keep.push(e.rect);
            } else if matches!(e.kind, Kind::Text | Kind::Link | Kind::Edit | Kind::Image) && !(e.name.trim().is_empty() && e.value.trim().is_empty()) {
                // Covered already; hidden too, in case it lies over a control kept visible.
                out.mask.hide.push(e.rect);
            }
        }
        out.complete = if browser {
            docs.iter().any(|d| elements.iter().filter(|e| e.kind != Kind::Document && inside(&e.rect, &d.rect) && !e.name.trim().is_empty()).count() >= 3)
        } else {
            out.named >= 5
        };
    } else {
        out.complete = true;
    }
    out
}

/// The window title kept with a recording: on a mail, chat or bank page, only what kind of page it is
/// and its site; elsewhere, with anything sensitive replaced.
pub fn title_for_record(title: &str, place: Option<Place>, host: Option<&str>) -> String {
    match (place, host) {
        (Some(p), Some(h)) => format!("{} page ({h})", p.name()),
        (Some(p), None) => format!("{} window", p.name()),
        (None, _) => scrub(title),
    }
}

// ─────────────────────────────────────── Blacking out ───────────────────────────────────────

/// A box in pixels, made larger to whole pixels (and `pad` more) so nothing at its edge shows.
fn pixels_out(r: &Rect, w: u32, h: u32, pad: u32) -> (u32, u32, u32, u32) {
    let x0 = ((r[0] * w as f32).floor() as i64 - pad as i64).clamp(0, w as i64) as u32;
    let y0 = ((r[1] * h as f32).floor() as i64 - pad as i64).clamp(0, h as i64) as u32;
    let x1 = ((r[2] * w as f32).ceil() as i64 + pad as i64).clamp(0, w as i64) as u32;
    let y1 = ((r[3] * h as f32).ceil() as i64 + pad as i64).clamp(0, h as i64) as u32;
    (x0, y0, x1.max(x0), y1.max(y0))
}

/// A box in pixels, made smaller to whole pixels: what's kept never grows past the control.
fn pixels_in(r: &Rect, w: u32, h: u32) -> (u32, u32, u32, u32) {
    let x0 = ((r[0] * w as f32).ceil() as i64).clamp(0, w as i64) as u32;
    let y0 = ((r[1] * h as f32).ceil() as i64).clamp(0, h as i64) as u32;
    let x1 = ((r[2] * w as f32).floor() as i64).clamp(0, w as i64) as u32;
    let y1 = ((r[3] * h as f32).floor() as i64).clamp(0, h as i64) as u32;
    (x0, y0, x1.max(x0), y1.max(y0))
}

fn fill(buf: &mut [u8], w: u32, ch: usize, (x0, y0, x1, y1): (u32, u32, u32, u32)) {
    for y in y0..y1 {
        let row = (y * w) as usize * ch;
        for px in buf[row + x0 as usize * ch..row + x1 as usize * ch].chunks_exact_mut(ch) {
            px[..3].fill(0);
        }
    }
}

/// Blacks out `mask` in a picture of `w`x`h` pixels, `ch` bytes each (3 RGB or 4 RGBA; the
/// fourth byte stays).
pub fn apply(buf: &mut [u8], w: u32, h: u32, ch: usize, mask: &Mask) {
    if buf.len() < (w * h) as usize * ch {
        return;
    }
    if mask.cover {
        let kept: Vec<((u32, u32, u32, u32), Vec<u8>)> = mask
            .keep
            .iter()
            .map(|r| pixels_in(r, w, h))
            .filter(|(x0, y0, x1, y1)| x1 > x0 && y1 > y0)
            .map(|b| {
                let (x0, y0, x1, y1) = b;
                let mut px = Vec::with_capacity(((x1 - x0) * (y1 - y0)) as usize * ch);
                for y in y0..y1 {
                    let row = (y * w) as usize * ch;
                    px.extend_from_slice(&buf[row + x0 as usize * ch..row + x1 as usize * ch]);
                }
                (b, px)
            })
            .collect();
        fill(buf, w, ch, (0, 0, w, h));
        for ((x0, y0, x1, y1), px) in kept {
            let line = (x1 - x0) as usize * ch;
            for (i, y) in (y0..y1).enumerate() {
                let row = (y * w) as usize * ch;
                buf[row + x0 as usize * ch..row + x1 as usize * ch].copy_from_slice(&px[i * line..(i + 1) * line]);
            }
        }
    }
    for r in &mask.hide {
        fill(buf, w, ch, pixels_out(r, w, h, 1));
    }
}

// ─────────────────────────────── Deciding, for each picture ────────────────────────────────

/// What the reader last found for a window.
#[derive(Clone, Debug)]
pub struct Reading {
    pub hwnd: isize,
    pub title: String,
    /// The window's inside when read (screen pixels: left, top, width, height).
    pub rect: (i32, i32, u32, u32),
    pub started: std::time::Instant,
    /// The plan, or why the window couldn't be read.
    pub result: Result<Plan, String>,
}

/// For one picture: record it, with what to black out and whether typing is hidden, or wait.
#[derive(Clone, Debug, PartialEq)]
pub enum Decision {
    Record { mask: Option<Mask>, hide_typing: bool, place: Option<Place>, host: Option<String> },
    Wait(&'static str),
}

/// What's known about the window in front when a picture is taken.
pub struct Front<'a> {
    pub hwnd: isize,
    /// The window's program (macOS and Linux find its accessibility tree by it).
    pub pid: u32,
    pub title: &'a str,
    pub rect: (i32, i32, u32, u32),
    /// Mail, chat or bank, known from the program or title.
    pub hint: Option<Place>,
    pub browser: bool,
    /// When the picture last changed (or keys, clicks or the wheel were used).
    pub changed_at: std::time::Instant,
}

/// Whether to record this picture, given the latest reading. Fails closed: in a mail, chat or bank
/// window, a window where something sensitive was found, or a browser page not yet read, only
/// a complete reading made since the picture last changed lets it through.
pub fn decide(f: &Front, latest: Option<&Reading>) -> Decision {
    let same_window = latest.filter(|r| r.hwnd == f.hwnd);
    let current = same_window.filter(|r| r.title == f.title && r.rect.2 == f.rect.2 && r.rect.3 == f.rect.3);
    // Once sensitive, a window stays so until a reading of what it shows now says otherwise.
    let was_sensitive = same_window.is_some_and(|r| matches!(&r.result, Ok(p) if p.place.is_some() || p.hot));
    let strict = f.hint.is_some() || was_sensitive || (f.browser && current.is_none());
    let Some(r) = current else {
        return if strict { Decision::Wait("reading the window before recording it") } else { Decision::Record { mask: None, hide_typing: false, place: None, host: None } };
    };
    let plan = match &r.result {
        Ok(p) => p,
        Err(_) if strict || f.browser => return Decision::Wait("the window's text can't be read, so it isn't recorded"),
        Err(_) => return Decision::Record { mask: None, hide_typing: false, place: None, host: None },
    };
    let place = f.hint.or(plan.place);
    let strict = strict || plan.place.is_some() || plan.hot;
    if strict {
        if place.is_some() && !plan.complete {
            return Decision::Wait("a mail, chat or bank page isn't fully readable, so it isn't recorded");
        }
        if r.started < f.changed_at {
            return Decision::Wait("reading the changed window before recording it");
        }
    }
    let mut mask = plan.mask.clone();
    if place.is_some() && !mask.cover {
        // Known as mail, chat or a bank from its title only: covered all the same.
        mask.cover = true;
    }
    Decision::Record {
        mask: (!mask.is_empty()).then_some(mask),
        hide_typing: plan.hide_typing || place.is_some(),
        place,
        host: plan.host.clone(),
    }
}

/// Reads windows in front on its own thread, so asking a slow program never holds up recording.
pub mod live {
    use super::*;
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::{Duration, Instant};
    #[cfg(windows)]
    use uiautomation::types::{ControlType, ElementMode, Handle, TreeScope, UIProperty};

    #[derive(Clone)]
    pub(in crate::tester) struct Want {
        pub hwnd: isize,
        #[cfg_attr(windows, allow(dead_code))] // the Mac and Linux readers find the window by its program
        pub pid: u32,
        pub title: String,
        pub rect: (i32, i32, u32, u32),
        hint: Option<Place>,
        pub browser: bool,
        after: Instant,
    }

    #[derive(Default)]
    struct Shared {
        want: Option<Want>,
        latest: Option<Arc<Reading>>,
        stop: bool,
    }

    pub struct Censor {
        shared: Arc<(Mutex<Shared>, Condvar)>,
    }

    impl Drop for Censor {
        fn drop(&mut self) {
            if let Ok(mut s) = self.shared.0.lock() {
                s.stop = true;
            }
            self.shared.1.notify_all();
        }
    }

    impl Censor {
        pub fn start() -> Censor {
            let shared: Arc<(Mutex<Shared>, Condvar)> = Arc::default();
            let s = shared.clone();
            let _ = std::thread::Builder::new().name("tester-censor".into()).spawn(move || run(s));
            Censor { shared }
        }

        /// Whether to record this picture (see [`decide`]); asks for a new reading when the
        /// latest one doesn't fit it.
        pub fn decide(&self, f: &Front) -> Decision {
            let Ok(mut s) = self.shared.0.lock() else { return Decision::Wait("the window reader stopped") };
            let want = Want { hwnd: f.hwnd, pid: f.pid, title: f.title.to_string(), rect: f.rect, hint: f.hint, browser: f.browser, after: f.changed_at };
            let changed = s.want.as_ref().is_none_or(|w| w.hwnd != want.hwnd || w.title != want.title || w.rect != want.rect || w.after != want.after);
            s.want = Some(want);
            let latest = s.latest.clone();
            drop(s);
            if changed {
                self.shared.1.notify_all();
            }
            decide(f, latest.as_deref())
        }
    }

    /// Whether the window wanted needs reading again. A window that changed is read again at
    /// once if it's mail, chat or a bank, half a second after the last reading if something sensitive
    /// was found or it couldn't be read, at most once a second otherwise, and every ten seconds if
    /// it shows almost no text (a game).
    fn needs(w: &Want, latest: Option<&Reading>) -> bool {
        let Some(r) = latest else { return true };
        if r.hwnd != w.hwnd || r.title != w.title || r.rect.2 != w.rect.2 || r.rect.3 != w.rect.3 {
            return true;
        }
        if r.started >= w.after {
            return false;
        }
        let min = match &r.result {
            Err(_) => Duration::from_millis(500),
            Ok(p) if w.hint.is_some() || p.place.is_some() => Duration::ZERO,
            // Big windows can take a second or more to read: not back to back.
            Ok(p) if p.hot => Duration::from_millis(500),
            Ok(p) if p.named < 5 => Duration::from_secs(10),
            Ok(_) => Duration::from_secs(1),
        };
        r.started.elapsed() >= min
    }

    fn run(shared: Arc<(Mutex<Shared>, Condvar)>) {
        super::super::os::dpi_aware();
        #[cfg(windows)]
        let uia = uiautomation::UIAutomation::new().ok();
        #[cfg(windows)]
        let request = uia.as_ref().and_then(|u| cache_request(u).ok());
        loop {
            let want = {
                let Ok(mut s) = shared.0.lock() else { return };
                loop {
                    if s.stop {
                        return;
                    }
                    if let Some(w) = s.want.clone().filter(|w| needs(w, s.latest.as_deref())) {
                        break w;
                    }
                    s = match shared.1.wait_timeout(s, Duration::from_millis(250)) {
                        Ok((s, _)) => s,
                        Err(_) => return,
                    };
                }
            };
            let started = Instant::now();
            #[cfg(windows)]
            let result = match (uia.as_ref(), request.as_ref()) {
                (Some(u), Some(req)) => read(u, req, &want),
                _ => Err("UI Automation isn't available".to_string()),
            };
            // macOS and Linux read through os.rs; the plan is made the same way.
            #[cfg(not(windows))]
            let result = super::super::os::read(&want).map(|elements| plan(&elements, want.hint, want.browser));
            let reading = Reading { hwnd: want.hwnd, title: want.title, rect: want.rect, started, result };
            if let Ok(mut s) = shared.0.lock() {
                s.latest = Some(Arc::new(reading));
            }
        }
    }

    #[cfg(windows)]
    fn cache_request(uia: &uiautomation::UIAutomation) -> uiautomation::Result<uiautomation::core::UICacheRequest> {
        let req = uia.create_cache_request()?;
        for p in [
            UIProperty::Name,
            UIProperty::ControlType,
            UIProperty::BoundingRectangle,
            UIProperty::IsOffscreen,
            UIProperty::IsPassword,
            UIProperty::HasKeyboardFocus,
            UIProperty::ValueValue,
        ] {
            req.add_property(p)?;
        }
        // Only the properties, no live link to each element: one round trip for the whole window.
        req.set_element_mode(ElementMode::None)?;
        req.set_tree_scope(TreeScope::Element)?;
        Ok(req)
    }

    #[cfg(windows)]
    fn kind_of(t: Option<ControlType>) -> Kind {
        match t {
            Some(ControlType::Button | ControlType::SplitButton | ControlType::HeaderItem) => Kind::Button,
            Some(ControlType::Hyperlink) => Kind::Link,
            Some(ControlType::MenuItem) => Kind::MenuItem,
            Some(ControlType::TabItem) => Kind::Tab,
            Some(ControlType::CheckBox | ControlType::RadioButton) => Kind::Check,
            Some(ControlType::Text | ControlType::ToolTip) => Kind::Text,
            Some(ControlType::Edit | ControlType::ComboBox) => Kind::Edit,
            Some(ControlType::Document) => Kind::Document,
            Some(ControlType::Image) => Kind::Image,
            Some(ControlType::ListItem | ControlType::DataItem | ControlType::TreeItem) => Kind::Item,
            Some(
                ControlType::ScrollBar
                | ControlType::Slider
                | ControlType::Spinner
                | ControlType::Thumb
                | ControlType::ProgressBar
                | ControlType::Separator,
            ) => Kind::Other,
            _ => Kind::Container,
        }
    }

    #[cfg(windows)]
    fn read(uia: &uiautomation::UIAutomation, req: &uiautomation::core::UICacheRequest, w: &Want) -> Result<Plan, String> {
        read_elements(uia, req, w).map(|elements| plan(&elements, w.hint, w.browser))
    }

    /// Every element of a window, read once now (rects as shares of `rect`, the window's inside):
    /// for the shared redaction step (redact.rs, through tester.rs `front_secret_fields`).
    pub(in crate::tester) fn elements(hwnd: isize, pid: u32, title: &str, rect: (i32, i32, u32, u32)) -> Option<Vec<Element>> {
        let want = Want { hwnd, pid, title: title.to_string(), rect, hint: None, browser: false, after: Instant::now() };
        // On Windows only the fields: text boxes, combo boxes and password fields, in one request
        // (a whole window's elements took about 300 ms here, too long before every screenshot).
        #[cfg(windows)]
        {
            use uiautomation::variants::Variant;
            thread_local! {
                static UIA: Option<(uiautomation::UIAutomation, uiautomation::core::UICacheRequest)> =
                    uiautomation::UIAutomation::new().ok().and_then(|u| cache_request(&u).ok().map(|r| (u, r)));
            }
            UIA.with(|u| {
                let (u, req) = u.as_ref()?;
                let kind = |t: ControlType| u.create_property_condition(UIProperty::ControlType, Variant::from(t as i32), None).ok();
                let password = u.create_property_condition(UIProperty::IsPassword, Variant::from(true), None).ok()?;
                let fields = u.create_or_condition(kind(ControlType::Edit)?, kind(ControlType::ComboBox)?).ok()?;
                let cond = u.create_or_condition(fields, password).ok()?;
                read_matching(u, req, &want, &cond).ok()
            })
        }
        #[cfg(not(windows))]
        super::super::os::read(&want).ok()
    }

    #[cfg(windows)]
    /// Every element of the window, with its text and box, in one request.
    fn read_elements(uia: &uiautomation::UIAutomation, req: &uiautomation::core::UICacheRequest, w: &Want) -> Result<Vec<Element>, String> {
        let all = uia.create_true_condition().map_err(|e| e.to_string())?;
        read_matching(uia, req, w, &all)
    }

    #[cfg(windows)]
    /// The window's elements that meet `cond`, with their text and box, in one request.
    fn read_matching(uia: &uiautomation::UIAutomation, req: &uiautomation::core::UICacheRequest, w: &Want, cond: &uiautomation::core::UICondition) -> Result<Vec<Element>, String> {
        let window = uia.element_from_handle(Handle::from(w.hwnd)).map_err(|e| e.to_string())?;
        let found = window.find_all_build_cache(TreeScope::Subtree, cond, req).map_err(|e| e.to_string())?;
        let (x, y, cw, ch) = (w.rect.0 as f32, w.rect.1 as f32, w.rect.2.max(1) as f32, w.rect.3.max(1) as f32);
        let mut elements = Vec::with_capacity(found.len());
        for e in found {
            let Ok(r) = e.get_cached_bounding_rectangle() else { continue };
            let rect = [
                ((r.get_left() as f32 - x) / cw).clamp(0.0, 1.0),
                ((r.get_top() as f32 - y) / ch).clamp(0.0, 1.0),
                ((r.get_right() as f32 - x) / cw).clamp(0.0, 1.0),
                ((r.get_bottom() as f32 - y) / ch).clamp(0.0, 1.0),
            ];
            if rect[2] <= rect[0] || rect[3] <= rect[1] {
                continue;
            }
            // Something hidden is never kept visible (it isn't what's drawn there), but its text
            // is still checked.
            let kind = if e.is_cached_offscreen().unwrap_or(false) { Kind::Container } else { kind_of(e.get_cached_control_type().ok()) };
            elements.push(Element {
                kind,
                name: e.get_cached_name().unwrap_or_default(),
                value: e.get_cached_property_value(UIProperty::ValueValue).ok().and_then(|v| v.get_string().ok()).unwrap_or_default(),
                rect,
                password: e.is_cached_password().unwrap_or(false),
                focused: e.has_cached_keyboard_focus().unwrap_or(false),
            });
        }
        Ok(elements)
    }

    #[cfg(windows)]
    /// Reads a window once, the way the recorder does, and says what it found and how long it
    /// took (Panoram --check-bench).
    pub fn bench(hwnd: isize, title: &str, rect: (i32, i32, u32, u32), stem: &str, program: &str) -> String {
        let Ok(uia) = uiautomation::UIAutomation::new() else { return "no UI Automation".into() };
        let Ok(req) = cache_request(&uia) else { return "no cache request".into() };
        let hint = place_of_program(stem, program).or_else(|| place_of_title(title));
        let w = Want { hwnd, pid: 0, title: title.into(), rect, hint, browser: is_browser(stem), after: Instant::now() };
        let t = Instant::now();
        let got = read(&uia, &req, &w);
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        match got {
            Ok(p) => format!(
                "read {ms:.1} ms: {} elements with text, place {:?}, host {:?}, complete {}, sensitive {}, cover {}, {} kept, {} hidden",
                p.named, p.place, p.host, p.complete, p.hot, p.mask.cover, p.mask.keep.len(), p.mask.hide.len()
            ),
            Err(e) => format!("read {ms:.1} ms: can't read ({e})"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_numbers_pass_luhn() {
        let d = |s: &str| s.bytes().filter(u8::is_ascii_digit).map(|b| b - b'0').collect::<Vec<u8>>();
        assert!(luhn(&d("4111 1111 1111 1111")));
        assert!(luhn(&d("5555-5555-5555-4444")));
        assert!(luhn(&d("378282246310005")));
        assert!(!luhn(&d("4111 1111 1111 1112")));
        assert!(!luhn(&d("1234")));
        assert_eq!(sensitive("Card 4111 1111 1111 1111", false), Some(Why::Card));
    }

    #[test]
    fn finds_sensitive_text() {
        assert_eq!(sensitive("Write to jordan.m+news@example.co.uk today", false), Some(Why::Email));
        assert_eq!(sensitive("SSN 123-45-6789", false), Some(Why::Number));
        assert_eq!(sensitive("Account 000123456789", false), Some(Why::Number));
        assert_eq!(sensitive("Routing 021000021", false), Some(Why::Number));
        assert_eq!(sensitive("Call (555) 123-4567", false), Some(Why::Phone));
        assert_eq!(sensitive("Call +44 20 7946 0958", false), Some(Why::Number));
        assert_eq!(sensitive("IBAN GB82WEST12345698765432", false), Some(Why::Iban));
        assert_eq!(sensitive("NI number AB 12 34 56 C", false), Some(Why::NationalId));
        assert_eq!(sensitive("Your verification code is 4821", false), Some(Why::Code));
        assert_eq!(sensitive("482 913", false), Some(Why::Code));
        assert_eq!(sensitive("Balance $1,204.17", true), Some(Why::Amount));
        // Amounts count only on a bank page: a shop's prices stay.
        assert_eq!(sensitive("Price $19.99", false), None);
    }

    #[test]
    fn iban_checksum() {
        assert!(iban_ok("GB82 WEST 1234 5698 7654 32"));
        assert!(iban_ok("DE89370400440532013000"));
        assert!(!iban_ok("GB82 WEST 1234 5698 7654 33"));
    }

    #[test]
    fn leaves_everyday_text() {
        for t in [
            "Meeting on 2026-12-21",
            "Chapter 12, page 340",
            "Version 1.2.3",
            "Inbox",
            "Reply all",
            "Score 1200",
            "Bankrate: best savings rates",
            "Windows 11 Pro 10.0.26300",
            "PIN this tab",
            "kick-bass-2026-11-24-08-17-25-utc.wav",
            "https://www.google.com/search?q=agents&sca_esv=4017dcf67b51a99a&ei=1d8c332e",
            "vscode-webview://0mjnpa6s44ogemtnvmpt1rnn75k75u1n3ddeb51sslk6v2hd7ndv/index.html",
        ] {
            assert_eq!(sensitive(t, false), None, "{t}");
        }
    }

    #[test]
    fn scrubs_titles() {
        assert_eq!(scrub("Inbox (3) - jordan@gmail.com - Gmail"), "Inbox (3) - [hidden] - Gmail");
        assert_eq!(scrub("Statement 4111111111111111.pdf"), "Statement [hidden].pdf");
        assert_eq!(scrub("Notes 2026-12-21"), "Notes 2026-12-21");
        assert_eq!(title_for_record("Inbox (3) - jordan@gmail.com - Gmail", Some(Place::Mail), Some("mail.google.com")), "mail page (mail.google.com)");
    }

    #[test]
    fn mail_and_bank_hosts() {
        let p = |a: &str| host_of(a).and_then(|(h, path)| place_of_host(&h, &path));
        assert_eq!(p("https://mail.google.com/mail/u/0/#inbox"), Some(Place::Mail));
        assert_eq!(p("outlook.live.com/mail/0/"), Some(Place::Mail));
        assert_eq!(p("https://www.icloud.com/mail/"), Some(Place::Mail));
        assert_eq!(p("https://webmail.example.org/"), Some(Place::Mail));
        assert_eq!(p("https://secure.chase.com/web/auth/dashboard"), Some(Place::Bank));
        assert_eq!(p("www.bankofamerica.com"), Some(Place::Bank));
        assert_eq!(p("https://www.hsbc.co.uk/"), Some(Place::Bank));
        assert_eq!(p("https://www.becu.org/"), Some(Place::Bank));
        assert_eq!(p("https://online.lakesidefcu.org/"), Some(Place::Bank));
        assert_eq!(p("https://www.paypal.com/myaccount/summary"), Some(Place::Bank));
        assert_eq!(p("https://my.cityfirstcreditunion.com"), Some(Place::Bank));
        // Not mail or banks.
        assert_eq!(p("https://www.bankrate.com/banking/savings/"), None);
        assert_eq!(p("https://www.icloud.com/photos/"), None);
        assert_eq!(p("https://www.youtube.com/watch?v=1"), None);
        assert_eq!(p("https://docs.google.com/document/d/1"), None);
        assert_eq!(p("https://mailchimp.com/"), None);
        assert_eq!(p("https://gemini.google.com/app"), None);
        assert_eq!(host_of("search for chase"), None);
        assert_eq!(host_of("about:blank"), None);
    }

    #[test]
    fn mail_and_bank_titles() {
        assert_eq!(place_of_title("Inbox (3) - jordan@gmail.com - Gmail - Google Chrome"), Some(Place::Mail));
        assert_eq!(place_of_title("Mail - Jordan Miller - Outlook"), Some(Place::Mail));
        assert_eq!(place_of_title("Sign in to Online Banking | Chase"), Some(Place::Bank));
        assert_eq!(place_of_title("Bank of America | Online Banking | Accounts Overview"), Some(Place::Bank));
        assert_eq!(place_of_title("Summary - PayPal - Microsoft Edge"), Some(Place::Bank));
        // A news article about banks, or the word "outlook", isn't.
        assert_eq!(place_of_title("Best savings rates for December 2026 | Bankrate"), None);
        assert_eq!(place_of_title("The economic outlook for 2027 - The Times"), None);
        assert_eq!(place_of_title("mailing list archive - Mozilla Firefox"), None);
        assert_eq!(place_of_title("Visual Studio Code"), None);
    }

    #[test]
    fn messaging_is_covered_like_mail() {
        let p = |a: &str| host_of(a).and_then(|(h, path)| place_of_host(&h, &path));
        for a in [
            "https://app.slack.com/client/T01/C02",
            "https://acme.slack.com/archives/C02",
            "https://teams.microsoft.com/v2/",
            "https://teams.live.com/v2/",
            "https://discord.com/channels/@me",
            "https://web.whatsapp.com/",
            "https://web.telegram.org/k/",
            "https://www.messenger.com/t/1",
            "https://www.facebook.com/messages/t/1",
            "https://chat.google.com/room/A",
            "https://www.instagram.com/direct/inbox/",
            "https://x.com/messages",
            "https://www.linkedin.com/messaging/thread/1/",
            "https://messages.google.com/web/conversations",
        ] {
            assert_eq!(p(a), Some(Place::Chat), "{a}");
        }
        // The same sites' other pages aren't messaging.
        for a in ["https://discord.com/download", "https://x.com/home", "https://www.facebook.com/marketplace", "https://www.linkedin.com/feed/", "https://www.instagram.com/explore/"] {
            assert_eq!(p(a), None, "{a}");
        }
        for (stem, program) in [("slack", "Slack"), ("ms-teams", "Microsoft Teams"), ("discord", "Discord"), ("whatsapp", "WhatsApp"), ("telegram", "Telegram Desktop"), ("signal", "Signal"), ("zoom", "Zoom Workplace"), ("phoneexperiencehost", "Phone Link"), ("wechat", "WeChat")] {
            assert_eq!(place_of_program(stem, program), Some(Place::Chat), "{program}");
        }
        assert_eq!(place_of_title("general - Acme - Slack"), Some(Place::Chat));
        assert_eq!(place_of_title("Chat | Jordan Miller | Microsoft Teams"), Some(Place::Chat));
        assert_eq!(place_of_title("(3) WhatsApp - Google Chrome"), Some(Place::Chat));
        assert_eq!(place_of_title("Signal processing - Wikipedia"), None);
        assert_eq!(place_of_title("Slack off: the art of rest - Medium"), None);
        // On a chat page, only the app's controls stay visible.
        let els = vec![
            el(Kind::Document, "general | Acme | Slack", "https://app.slack.com/client/T01/C02", [0.0, 0.1, 1.0, 1.0]),
            el(Kind::Button, "Huddle", "", [0.8, 0.12, 0.85, 0.15]),
            el(Kind::Link, "Direct messages", "", [0.01, 0.3, 0.15, 0.33]),
            el(Kind::Text, "Jordan Miller", "", [0.2, 0.4, 0.3, 0.43]),
            el(Kind::Text, "lunch at noon?", "", [0.2, 0.44, 0.5, 0.47]),
        ];
        let plan = plan(&els, None, true);
        assert_eq!(plan.place, Some(Place::Chat));
        assert!(plan.complete && plan.mask.cover && plan.hide_typing);
        assert_eq!(plan.mask.keep, vec![[0.8, 0.12, 0.85, 0.15], [0.01, 0.3, 0.15, 0.33]]);
        assert_eq!(title_for_record("general | Acme | Slack", Some(Place::Chat), Some("app.slack.com")), "chat page (app.slack.com)");
    }

    #[test]
    fn mail_and_money_programs() {
        assert_eq!(place_of_program("olk", "Outlook"), Some(Place::Mail));
        assert_eq!(place_of_program("outlook", "Microsoft Outlook"), Some(Place::Mail));
        assert_eq!(place_of_program("thunderbird", "Thunderbird"), Some(Place::Mail));
        assert_eq!(place_of_program("mailclient", "eM Client"), Some(Place::Mail));
        assert_eq!(place_of_program("qw", "Quicken"), Some(Place::Bank));
        assert_eq!(place_of_program("chrome", "Google Chrome"), None);
        assert_eq!(place_of_program("code", "Visual Studio Code"), None);
    }

    fn el(kind: Kind, name: &str, value: &str, rect: Rect) -> Element {
        Element { kind, name: name.into(), value: value.into(), rect, password: false, focused: false }
    }

    #[test]
    fn mail_page_keeps_only_controls() {
        let doc = [0.0, 0.1, 1.0, 1.0];
        let els = vec![
            el(Kind::Document, "Inbox (3) - Gmail", "https://mail.google.com/mail/u/0/#inbox", doc),
            el(Kind::Edit, "Address and search bar", "mail.google.com/mail/u/0/#inbox", [0.1, 0.02, 0.8, 0.06]),
            el(Kind::Button, "Compose", "", [0.01, 0.12, 0.1, 0.16]),
            el(Kind::Button, "Archive", "", [0.3, 0.12, 0.33, 0.15]),
            el(Kind::Link, "Inbox 3 unread", "", [0.01, 0.2, 0.1, 0.23]),
            el(Kind::Text, "Jordan Miller", "", [0.2, 0.3, 0.3, 0.33]),
            el(Kind::Text, "Your statement is ready", "", [0.35, 0.3, 0.7, 0.33]),
            el(Kind::Button, "Jordan Miller", "", [0.9, 0.12, 0.95, 0.15]),
            el(Kind::Item, "unread, Jordan Miller, Your statement is ready", "", [0.2, 0.3, 0.9, 0.33]),
        ];
        let p = plan(&els, None, true);
        assert_eq!(p.place, Some(Place::Mail));
        assert_eq!(p.host.as_deref(), Some("mail.google.com"));
        assert!(p.complete && p.mask.cover && p.hide_typing);
        let kept = |r: Rect| p.mask.keep.contains(&r);
        assert!(kept([0.01, 0.12, 0.1, 0.16]) && kept([0.3, 0.12, 0.33, 0.15]) && kept([0.01, 0.2, 0.1, 0.23]));
        assert!(kept([0.1, 0.02, 0.8, 0.06]), "the address bar");
        assert!(!kept([0.2, 0.3, 0.3, 0.33]) && !kept([0.9, 0.12, 0.95, 0.15]) && !kept([0.2, 0.3, 0.9, 0.33]));
        assert!(p.mask.hide.contains(&[0.2, 0.3, 0.3, 0.33]));
    }

    #[test]
    fn unread_page_is_incomplete() {
        // Only the browser's own frame: the page's text wasn't read.
        let els = vec![
            el(Kind::Document, "Gmail", "https://mail.google.com/mail/u/0/", [0.0, 0.1, 1.0, 1.0]),
            el(Kind::Button, "Reload", "", [0.0, 0.0, 0.05, 0.05]),
        ];
        let p = plan(&els, None, true);
        assert_eq!(p.place, Some(Place::Mail));
        assert!(!p.complete);
    }

    #[test]
    fn other_windows_hide_only_what_matches() {
        let els = vec![
            el(Kind::Document, "Checkout", "https://shop.example.com/checkout", [0.0, 0.1, 1.0, 1.0]),
            el(Kind::Text, "Total $42.00", "", [0.1, 0.2, 0.3, 0.25]),
            el(Kind::Edit, "Card number", "4111 1111 1111 1111", [0.1, 0.3, 0.5, 0.35]),
            el(Kind::Text, "jordan@example.com", "", [0.1, 0.4, 0.4, 0.45]),
            Element { focused: true, ..el(Kind::Edit, "Security code", "", [0.1, 0.5, 0.2, 0.55]) },
        ];
        let p = plan(&els, None, true);
        assert_eq!(p.place, None);
        assert!(!p.mask.cover && p.hot && p.hide_typing && p.complete);
        // The security code field too: a field that takes a secret (redact.rs), whatever's in it.
        assert_eq!(p.mask.hide, vec![[0.1, 0.3, 0.5, 0.35], [0.1, 0.4, 0.4, 0.45], [0.1, 0.5, 0.2, 0.55]]);
    }

    #[test]
    fn boxes_scale_to_each_picture() {
        // The same box on the small frame and on a full-size picture: larger to whole pixels.
        let r: Rect = [0.1, 0.25, 0.375, 0.3125];
        assert_eq!(pixels_out(&r, 256, 144, 0), (25, 36, 96, 45));
        assert_eq!(pixels_out(&r, 1920, 1080, 1), (191, 269, 721, 339));
        assert_eq!(pixels_in(&r, 256, 144), (26, 36, 96, 45));
        let mut rgb = vec![200u8; 256 * 144 * 3];
        apply(&mut rgb, 256, 144, 3, &Mask { cover: false, keep: vec![], hide: vec![r] });
        let at = |x: u32, y: u32| rgb[((y * 256 + x) * 3) as usize];
        assert_eq!(at(25, 36), 0);
        assert_eq!(at(96, 45), 0, "a pixel's padding past the edge");
        assert_eq!(at(97, 46), 200);
        // Cover: all black but the kept control.
        let mut rgba = vec![200u8; 100 * 50 * 4];
        apply(&mut rgba, 100, 50, 4, &Mask { cover: true, keep: vec![[0.1, 0.1, 0.2, 0.3]], hide: vec![] });
        let px = |x: u32, y: u32| rgba[((y * 100 + x) * 4) as usize..((y * 100 + x) * 4 + 4) as usize].to_vec();
        assert_eq!(px(15, 10), vec![200, 200, 200, 200]);
        assert_eq!(px(50, 25), vec![0, 0, 0, 200]);
    }

    fn reading(started: std::time::Instant, result: Result<Plan, String>) -> Reading {
        Reading { hwnd: 7, title: "Inbox - Gmail".into(), rect: (0, 0, 1000, 800), started, result }
    }

    #[test]
    fn fails_closed() {
        use std::time::{Duration, Instant};
        let t0 = Instant::now();
        let later = t0 + Duration::from_millis(100);
        let front = |hint, browser, changed_at| Front { hwnd: 7, pid: 0, title: "Inbox - Gmail", rect: (0, 0, 1000, 800), hint, browser, changed_at };
        let gmail = vec![
            el(Kind::Document, "Gmail", "https://mail.google.com/mail/u/0/", [0.0, 0.1, 1.0, 1.0]),
            el(Kind::Text, "Jordan Miller", "", [0.2, 0.3, 0.3, 0.33]),
            el(Kind::Text, "Statement ready", "", [0.4, 0.3, 0.6, 0.33]),
            el(Kind::Button, "Archive", "", [0.3, 0.12, 0.33, 0.15]),
        ];
        let ok = plan(&gmail, None, true);
        let waits = |d: Decision| matches!(d, Decision::Wait(_));
        // A browser page not read yet: nothing until it is.
        assert!(waits(decide(&front(None, true, t0), None)));
        // Read before the picture changed: wait for a new reading.
        assert!(waits(decide(&front(None, true, later), Some(&reading(t0, Ok(ok.clone()))))));
        // Read after: recorded, covered but for the controls, typing hidden.
        match decide(&front(None, true, t0), Some(&reading(later, Ok(ok.clone())))) {
            Decision::Record { mask: Some(m), hide_typing: true, place: Some(Place::Mail), .. } => assert!(m.cover && m.keep.len() == 1),
            d => panic!("{d:?}"),
        }
        // Only the browser's frame was read, or nothing could be.
        let partial = plan(&gmail[..1], None, true);
        assert!(waits(decide(&front(None, true, t0), Some(&reading(later, Ok(partial))))));
        assert!(waits(decide(&front(Some(Place::Mail), false, t0), Some(&reading(later, Err("denied".into()))))));
        // A different window: mail by its title waits; anything else records as it is.
        let other = Reading { hwnd: 8, ..reading(later, Ok(ok.clone())) };
        assert!(waits(decide(&front(Some(Place::Mail), false, t0), Some(&other))));
        assert_eq!(decide(&front(None, false, t0), Some(&other)), Decision::Record { mask: None, hide_typing: false, place: None, host: None });
        // Once sensitive, a window's new title waits for a reading too.
        let renamed = Reading { title: "Old title".into(), ..reading(later, Ok(ok)) };
        assert!(waits(decide(&front(None, false, t0), Some(&renamed))));
    }

    /// What blacking out costs on a full-HD picture, with as many boxes as a busy mail page.
    #[test]
    fn censoring_is_fast() {
        let (w, h) = (1920u32, 1080u32);
        let mut img = vec![128u8; (w * h * 4) as usize];
        let rects: Vec<Rect> = (0..300)
            .map(|i| {
                let x = (i % 20) as f32 / 20.0;
                let y = (i / 20) as f32 / 15.0;
                [x, y, x + 0.04, y + 0.03]
            })
            .collect();
        let mask = Mask { cover: true, keep: rects[..100].to_vec(), hide: rects[100..].to_vec() };
        let t = std::time::Instant::now();
        for _ in 0..10 {
            apply(&mut img, w, h, 4, &mask);
        }
        let ms = t.elapsed().as_secs_f64() * 100.0;
        eprintln!("censoring a 1920x1080 picture: {ms:.2} ms");
        // Generous for slow test machines and debug builds; release is far faster.
        assert!(ms < 200.0, "{ms} ms");
    }
}
