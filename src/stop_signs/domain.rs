//! Whether a sign-in page's address belongs to the site it looks like (the fifth stop sign). Only
//! the address is judged, never the page's look: a page asking for a password whose domain is a
//! lookalike of a well-known brand's, or isn't the site the person asked to sign in to.
//!
//! The registrable domain ("paypal.co.uk" in "www.paypal.co.uk") comes from the public suffix
//! list (the `psl` crate, compiled in and updated with each release). A domain is a lookalike when
//! it isn't one of the brand's own and:
//!
//! - it's written in other alphabets and reads as the brand's name ("раураl", in Cyrillic);
//! - it reads as the brand's name once look-alike characters are folded together ("paypa1",
//!   "rnicrosoft", "g00gle");
//! - it's one typing slip from a longer brand name ("amazom", "netfilx"; names of 6 letters or
//!   more, since shorter ones sit one slip from ordinary words);
//! - its name joins the brand's to other words ("paypal-secure", "secureamazon");
//! - the brand's own address sits in front of another domain ("paypal.com.account-check.net").
//!
//! False alarms cost a "yes" and teach people to ignore the sign, so each rule is narrow: a
//! domain that's any listed brand's own is never flagged, and words that are near a brand's name
//! but are a different thing ("finance" next to "binance") are left out by not matching that
//! brand loosely.

/// A well-known brand people are asked to sign in to, and the domains that are its own.
pub struct Brand {
    /// How Pano says it.
    pub name: &'static str,
    /// Names its own registrable domains have before the public suffix, on any suffix
    /// ("amazon" for amazon.com, amazon.co.uk, amazon.de).
    labels: &'static [&'static str],
    /// Other registrable domains that are its own, in full.
    domains: &'static [&'static str],
    /// The names phishing pages imitate. Ordinary words among its own names ("office", "live",
    /// "outlook", "cash") aren't here: imitating them can't be told from using the word.
    marks: &'static [&'static str],
    /// Whether one typing slip from a mark counts: off where that lands on ordinary words
    /// ("finance" next to "binance").
    loose: bool,
}

const fn b(name: &'static str, labels: &'static [&'static str], domains: &'static [&'static str], marks: &'static [&'static str], loose: bool) -> Brand {
    Brand { name, labels, domains, marks, loose }
}

/// The brands phishing pages most often copy, with their sign-in domains.
pub const BRANDS: &[Brand] = &[
    b("PayPal", &["paypal"], &["paypal.me", "paypalobjects.com"], &["paypal"], true),
    b("Google", &["google", "gmail", "youtube"], &["googleapis.com", "googleusercontent.com", "gstatic.com", "withgoogle.com", "google-analytics.com", "googlemail.com"], &["google", "gmail", "youtube"], true),
    b("Apple", &["apple", "icloud"], &["apple.co"], &["apple", "icloud"], false),
    b("Microsoft", &["microsoft", "microsoftonline", "outlook", "office", "office365", "live", "hotmail", "xbox", "skype", "onedrive", "sharepoint", "msn", "bing"], &["windows.net", "azure.com", "msauth.net", "msftauth.net"], &["microsoft", "microsoftonline", "office365", "hotmail", "onedrive", "sharepoint"], true),
    b("Amazon", &["amazon"], &["amazonaws.com", "a2z.com", "primevideo.com", "aws.com", "awsapps.com"], &["amazon"], true),
    b("Facebook", &["facebook", "fb", "meta", "messenger"], &["fbcdn.net"], &["facebook"], true),
    b("Instagram", &["instagram"], &[], &["instagram"], true),
    b("WhatsApp", &["whatsapp"], &[], &["whatsapp"], true),
    b("Netflix", &["netflix"], &[], &["netflix"], true),
    b("eBay", &["ebay"], &[], &[], false),
    b("Chase", &["chase"], &["jpmorganchase.com"], &[], false),
    b("Bank of America", &["bankofamerica"], &["bofa.com"], &["bankofamerica"], true),
    b("Wells Fargo", &["wellsfargo"], &["wf.com"], &["wellsfargo"], true),
    b("Coinbase", &["coinbase"], &[], &["coinbase"], true),
    b("Binance", &["binance"], &[], &["binance"], false),
    b("Steam", &["steampowered", "steamcommunity"], &[], &["steampowered", "steamcommunity"], true),
    b("Discord", &["discord", "discordapp"], &["discord.gg"], &["discord", "discordapp"], true),
    b("LinkedIn", &["linkedin"], &[], &["linkedin"], true),
    b("Dropbox", &["dropbox"], &[], &["dropbox"], true),
    b("GitHub", &["github", "githubusercontent"], &[], &["github"], true),
    b("Yahoo", &["yahoo"], &[], &["yahoo"], false),
    b("X", &["twitter"], &["x.com"], &["twitter"], true),
    b("Roblox", &["roblox"], &[], &["roblox"], true),
    b("Epic Games", &["epicgames"], &[], &["epicgames"], true),
    b("Venmo", &["venmo"], &[], &["venmo"], false),
    b("Cash App", &[], &["cash.app", "squareup.com"], &["cashapp"], false),
    b("DocuSign", &["docusign"], &[], &["docusign"], true),
    b("Adobe", &["adobe"], &[], &["adobe"], false),
];

/// Sign-in services other sites send people to: never flagged as "not the site you asked for".
const SIGN_IN_SERVICES: &[&str] = &["okta.com", "auth0.com", "onelogin.com", "duosecurity.com", "pingidentity.com", "login.gov", "id.me", "clerk.com", "clerk.accounts.dev", "stytch.com", "workos.com", "accounts.dev"];

/// The companies whose accounts other sites sign people in with ("Continue with Google"), by the
/// domains their sign-in pages are on. Exact: a brand's name on another suffix isn't here.
const SIGN_IN_COMPANIES: &[&str] = &["google.com", "apple.com", "microsoft.com", "microsoftonline.com", "live.com", "facebook.com", "github.com"];

/// Whether a site signs people in for other sites, so a sign-in started elsewhere passes through
/// it. `site`: a registrable domain.
pub fn signs_in_for_others(site: &str) -> bool {
    SIGN_IN_COMPANIES.contains(&site) || SIGN_IN_SERVICES.contains(&site)
}

/// Why a sign-in page stopped Pano.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The domain looks like this brand's but isn't.
    Lookalike { brand: &'static str, domain: String },
    /// The person asked to sign in to this brand, and the page is on another site.
    NotAsked { brand: &'static str, domain: String },
}

impl Verdict {
    pub fn domain(&self) -> &str {
        match self {
            Verdict::Lookalike { domain, .. } | Verdict::NotAsked { domain, .. } => domain,
        }
    }
}

/// The host in what a browser's address bar shows ("https://www.paypal.com/signin" or
/// "paypal.com/signin"), lowercase, in its ASCII form. None for anything that isn't a web address.
pub fn host_of(address: &str) -> Option<String> {
    let a = address.trim();
    if a.is_empty() || a.contains(char::is_whitespace) {
        return None;
    }
    let rest = match a.split_once("://") {
        Some((scheme, rest)) => {
            if !matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https") {
                return None;
            }
            rest
        }
        None => a,
    };
    let host = rest.split(['/', '?', '#']).next()?;
    // user:password@host
    let host = host.rsplit('@').next()?;
    let host = if host.starts_with('[') { return None } else { host.split(':').next()? };
    let host = host.trim_end_matches('.');
    if host.is_empty() || !host.contains('.') && host != "localhost" {
        return None;
    }
    let ascii = idna::domain_to_ascii(host).ok()?;
    (!ascii.is_empty()).then_some(ascii)
}

/// "www.paypal.co.uk" → "paypal.co.uk". None for an IP address or a bare suffix.
pub fn registrable(host: &str) -> Option<String> {
    if host.parse::<std::net::IpAddr>().is_ok() {
        return None;
    }
    psl::domain_str(host).map(str::to_string)
}

/// The registrable domain's own name: "paypal" for "paypal.co.uk".
fn label_of(registrable: &str) -> &str {
    registrable.split('.').next().unwrap_or(registrable)
}

/// Whether `registrable` is one of the brand's own domains.
fn owns(brand: &Brand, registrable: &str) -> bool {
    brand.domains.contains(&registrable) || brand.labels.contains(&label_of(registrable))
}

/// Whether any listed brand owns the domain.
fn any_owns(registrable: &str) -> bool {
    BRANDS.iter().any(|b| owns(b, registrable))
}

/// Letters from other alphabets that look like Latin ones, and Latin letters with marks.
fn fold_char(c: char) -> Option<char> {
    Some(match c {
        'а' | 'α' | 'ɑ' | 'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' => 'a',
        'Ь' | 'ь' | 'ƅ' => 'b',
        'с' | 'ϲ' | 'ç' | 'ć' => 'c',
        'ԁ' | 'ɗ' => 'd',
        'е' | 'ε' | 'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ė' => 'e',
        'ɡ' | 'ց' => 'g',
        'һ' => 'h',
        'і' | 'ι' | 'ı' | 'ì' | 'í' | 'î' | 'ï' | 'ӏ' | 'ⅼ' | 'ł' => 'l',
        'ј' => 'j',
        'κ' | 'к' => 'k',
        'ո' => 'n',
        'о' | 'ο' | 'ö' | 'ò' | 'ó' | 'ô' | 'õ' | 'ø' | 'ō' | 'ө' => 'o',
        'р' | 'ρ' => 'p',
        'ԛ' => 'q',
        'ѕ' | 'ś' | 'š' => 's',
        'т' | 'τ' => 't',
        'υ' | 'ü' | 'ù' | 'ú' | 'û' | 'ū' => 'u',
        'ν' | 'ѵ' => 'v',
        'ԝ' | 'ѡ' => 'w',
        'х' | 'χ' => 'x',
        'у' | 'ý' | 'ÿ' => 'y',
        'ᴢ' | 'ż' | 'ž' => 'z',
        c if c.is_ascii_alphanumeric() => c,
        _ => return None,
    })
}

/// A name with look-alike characters folded together, so "paypa1", "pаypal" (Cyrillic а) and
/// "paypal" read the same. Characters that look like nothing Latin are dropped. Applied to both
/// sides of a comparison, so folding "i" and "l" together is safe.
pub fn skeleton(name: &str) -> String {
    let s: String = name.to_lowercase().chars().filter_map(fold_char).collect();
    let s = s.replace('0', "o").replace('1', "l").replace('i', "l").replace("rn", "m").replace("vv", "w");
    s
}

/// Edits (insert, delete, change, swap two neighbours) between two short names.
fn slips(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let (n, m) = (a.len(), b.len());
    let mut d = vec![vec![0usize; m + 1]; n + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for j in 0..=m {
        d[0][j] = j;
    }
    for i in 1..=n {
        for j in 1..=m {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            d[i][j] = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[n][m]
}

/// The brand a domain imitates, if any. `host` is ASCII (as [`host_of`] gives it).
pub fn lookalike(host: &str) -> Option<&'static Brand> {
    let reg = registrable(host)?;
    if any_owns(&reg) {
        return None;
    }
    let label = label_of(&reg);
    let unicode = idna::domain_to_unicode(label).0;
    let shown = skeleton(&unicode);
    let plain = shown.replace('-', "");
    let parts: Vec<&str> = shown.split('-').filter(|p| !p.is_empty()).collect();
    // The labels in front of the registrable domain ("paypal", "com" in "paypal.com.evil.net").
    let front: Vec<&str> = host.strip_suffix(reg.as_str()).unwrap_or("").split('.').filter(|p| !p.is_empty()).collect();
    for brand in BRANDS {
        for own in brand.marks {
            let own_sk = skeleton(own);
            // Too short to tell apart from ordinary words ("fb", "live", "cash", "msn").
            let long = own.len() >= 5;
            if own_sk == shown || own_sk == plain {
                return Some(brand);
            }
            // Written in another alphabet, reading close to the brand.
            if unicode != label && long && slips(&own_sk, &plain) <= 1 {
                return Some(brand);
            }
            if brand.loose && own.len() >= 6 && plain.len() >= 5 {
                let allowed = if own.len() >= 10 { 2 } else { 1 };
                if slips(own, &plain) <= allowed {
                    return Some(brand);
                }
            }
            if long && parts.len() > 1 && parts.iter().any(|p| *p == own_sk) {
                return Some(brand);
            }
            // The brand's name run together with other words ("paypalsecure", "secureamazon").
            if own.len() >= 6 && plain.len() > own.len() && (plain.starts_with(&own_sk) || plain.ends_with(&own_sk)) {
                return Some(brand);
            }
            // "paypal.com.evil.net": the brand's name followed by a suffix, in front.
            if long && front.windows(2).any(|w| skeleton(w[0]) == own_sk && psl::suffix_str(w[1]).is_some_and(|s| s == w[1]) && w[1].len() <= 3) {
                return Some(brand);
            }
        }
    }
    None
}

/// The brands the person's words ask to sign in to ("log in to my PayPal", "check my Amazon
/// account"), or none when they don't ask to sign in.
pub fn asked_brands(words: &str) -> Vec<&'static Brand> {
    let w = format!(" {} ", words.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" "));
    let signing_in = [" sign in", " sign into", " signin", " log in", " login", " log into", " logon", " log on", " password", " account", " sign me in", " log me in"]
        .iter()
        .any(|p| w.contains(p));
    if !signing_in {
        return vec![];
    }
    BRANDS
        .iter()
        .filter(|b| {
            let name = format!(" {} ", b.name.to_lowercase());
            let joined = format!(" {} ", b.name.to_lowercase().replace(' ', ""));
            // One-letter names ("X") would match any "x" in speech.
            b.name.len() > 1 && (w.contains(&name) || w.contains(&joined) || b.labels.iter().any(|l| l.len() >= 5 && w.contains(&format!(" {l} "))))
        })
        .collect()
}

/// The verdict on a page asking for a password at `host`, given what the person asked for in
/// this task (`asked`, their own words). None: nothing wrong with the address.
pub fn judge(host: &str, asked: &str) -> Option<Verdict> {
    let reg = registrable(host)?;
    if let Some(brand) = lookalike(host) {
        return Some(Verdict::Lookalike { brand: brand.name, domain: reg });
    }
    let named = asked_brands(asked);
    if named.is_empty() || any_owns(&reg) || SIGN_IN_SERVICES.iter().any(|s| reg == *s || host.ends_with(&format!(".{s}"))) {
        return None;
    }
    Some(Verdict::NotAsked { brand: named[0].name, domain: reg })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flags(host: &str) -> Option<&'static str> {
        lookalike(host).map(|b| b.name)
    }

    #[test]
    fn reads_hosts_from_the_address_bar() {
        assert_eq!(host_of("https://www.PayPal.com/signin?x=1").as_deref(), Some("www.paypal.com"));
        assert_eq!(host_of("paypal.com/signin").as_deref(), Some("paypal.com"));
        assert_eq!(host_of("http://user:pw@login.example.co.uk:8080/a").as_deref(), Some("login.example.co.uk"));
        assert!(host_of("https://раураl.com/").unwrap().starts_with("xn--"));
        assert_eq!(host_of("how do I reset my password"), None);
        assert_eq!(host_of("file:///C:/x.html"), None);
        assert_eq!(host_of("chrome://settings"), None);
        assert_eq!(host_of("search terms"), None);
    }

    #[test]
    fn finds_the_registrable_domain() {
        assert_eq!(registrable("www.paypal.co.uk").as_deref(), Some("paypal.co.uk"));
        assert_eq!(registrable("accounts.google.com").as_deref(), Some("google.com"));
        assert_eq!(registrable("login.microsoftonline.com").as_deref(), Some("microsoftonline.com"));
        assert_eq!(registrable("someone.github.io").as_deref(), Some("someone.github.io"));
        assert_eq!(registrable("192.168.1.1"), None);
    }

    #[test]
    fn real_sign_in_pages_are_never_flagged() {
        for host in [
            "www.paypal.com", "paypal.com", "www.paypal.co.uk", "accounts.google.com", "mail.google.com", "appleid.apple.com",
            "www.icloud.com", "login.microsoftonline.com", "login.live.com", "outlook.office.com", "www.amazon.com", "www.amazon.co.uk",
            "www.amazon.de", "signin.aws.amazon.com", "www.facebook.com", "www.instagram.com", "www.netflix.com", "signin.ebay.com",
            "secure.chase.com", "www.bankofamerica.com", "connect.secure.wellsfargo.com", "login.coinbase.com", "accounts.binance.com",
            "store.steampowered.com", "steamcommunity.com", "discord.com", "www.linkedin.com", "www.dropbox.com", "github.com",
            "login.yahoo.com", "x.com", "twitter.com", "www.roblox.com", "www.epicgames.com", "account.venmo.com", "cash.app",
            "account.docusign.com", "auth.services.adobe.com", "web.whatsapp.com",
        ] {
            assert_eq!(flags(host), None, "{host}");
        }
    }

    #[test]
    fn ordinary_sites_with_sign_ins_are_never_flagged() {
        for host in [
            "www.reddit.com", "news.ycombinator.com", "stackoverflow.com", "apple.stackexchange.com", "www.wikipedia.org", "www.bbc.co.uk",
            "www.finance.com", "www.goggles.com", "www.amazing.com", "www.office-depot.com", "www.officedepot.com", "chaseparkinglot.com",
            "www.cloud.com", "www.applebees.com", "www.live-nation.com", "www.cashbackforex.com", "www.steam.co", "www.discogs.com",
            "www.netlify.com", "www.gitlab.com", "www.yahooligans.org", "projord.com", "accounts.projord.com", "www.outlook-weather.com",
            "www.metacritic.com", "www.bing-crosby.org", "www.messengerbags.com", "www.adobe-bricks.com.example",
        ] {
            assert_eq!(flags(host), None, "{host}");
        }
    }

    #[test]
    fn lookalikes_are_flagged() {
        let cases = [
            ("paypa1.com", "PayPal"),
            ("www.paypai.com", "PayPal"),
            ("rnicrosoft.com", "Microsoft"),
            ("g00gle.com", "Google"),
            ("gooogle.com", "Google"),
            ("amazom.com", "Amazon"),
            ("netfilx.com", "Netflix"),
            ("paypal-secure.com", "PayPal"),
            ("secure-paypal.net", "PayPal"),
            ("paypalsecure.info", "PayPal"),
            ("account-amazon.co", "Amazon"),
            ("paypal.com.account-check.net", "PayPal"),
            ("www.apple.com.verify-id.ru", "Apple"),
            ("steamcommunlty.com", "Steam"),
            ("steamcornmunity.com", "Steam"),
            ("dlscord.com", "Discord"),
            ("micros0ft-login.com", "Microsoft"),
            ("bankofamerlca.com", "Bank of America"),
            ("cashapp-support.com", "Cash App"),
        ];
        // A brand's own name on any suffix is taken as its own (amazon.de, paypal.co.uk), so
        // "paypal.co" isn't flagged: the rule keeps false alarms rare.
        assert_eq!(flags("paypal.co"), None);
        for (host, brand) in cases {
            assert_eq!(flags(host), Some(brand), "{host}");
        }
    }

    #[test]
    fn other_alphabets_are_flagged() {
        // "раураl" with Cyrillic р, а, у; "аpple" with a Cyrillic а; "gооgle" with Greek ο.
        for (shown, brand) in [("раураl.com", "PayPal"), ("аpple.com", "Apple"), ("gοοgle.com", "Google"), ("faceboоk.com", "Facebook")] {
            let host = host_of(&format!("https://{shown}/")).unwrap();
            assert!(host.contains("xn--"), "{host}");
            assert_eq!(flags(&host), Some(brand), "{shown}");
        }
        // A real name in another alphabet that isn't any brand: clean.
        let host = host_of("https://пример.рф/").unwrap();
        assert_eq!(flags(&host), None);
    }

    #[test]
    fn skeletons_fold_lookalike_letters() {
        assert_eq!(skeleton("paypa1"), skeleton("paypal"));
        assert_eq!(skeleton("rnicrosoft"), skeleton("microsoft"));
        assert_eq!(skeleton("vvhatsapp"), skeleton("whatsapp"));
        assert_eq!(skeleton("раураl"), skeleton("paypal"));
        assert_ne!(skeleton("finance"), skeleton("binance"));
    }

    #[test]
    fn hears_what_the_person_asked_to_sign_in_to() {
        let names = |w: &str| asked_brands(w).iter().map(|b| b.name).collect::<Vec<_>>();
        assert_eq!(names("log in to my PayPal"), vec!["PayPal"]);
        assert_eq!(names("sign into bank of america and check my balance"), vec!["Bank of America"]);
        assert_eq!(names("check my amazon account"), vec!["Amazon"]);
        assert!(names("search google for pancake recipes").is_empty());
        assert!(names("log in to the recipe site").is_empty());
        assert!(names("sign in to x").is_empty());
    }

    #[test]
    fn a_page_not_on_the_asked_site_is_flagged() {
        assert_eq!(
            judge("paypal-help-center.support", "log in to my PayPal"),
            Some(Verdict::Lookalike { brand: "PayPal", domain: "paypal-help-center.support".into() })
        );
        assert_eq!(
            judge("login.secure-billing.net", "log in to my PayPal"),
            Some(Verdict::NotAsked { brand: "PayPal", domain: "secure-billing.net".into() })
        );
        // Signing in through another listed company (Google for a Spotify sign-in) or a sign-in
        // service is fine.
        assert_eq!(judge("accounts.google.com", "log in to my PayPal"), None);
        assert_eq!(judge("mycompany.okta.com", "log in to my PayPal"), None);
        assert_eq!(judge("www.paypal.com", "log in to my PayPal"), None);
        // Nothing asked: an ordinary site is fine.
        assert_eq!(judge("login.secure-billing.net", "find a recipe"), None);
        assert_eq!(judge("192.168.0.1", "log in to my PayPal"), None);
    }

    #[test]
    fn slips_counts_edits() {
        assert_eq!(slips("paypal", "paypal"), 0);
        assert_eq!(slips("paypal", "paypla"), 1);
        assert_eq!(slips("paypal", "paypall"), 1);
        assert_eq!(slips("netflix", "netfilx"), 1);
        assert_eq!(slips("amazon", "amzaon"), 1);
        assert_eq!(slips("abc", "xyz"), 3);
    }
}
