//! The public catalog of MCP servers (the MCP Registry, registry.modelcontextprotocol.io): how a
//! service Projord hasn't checked is found by its name, so "connect Linear" works without anyone
//! knowing its server's address.
//!
//! Only the service's name is sent to the catalog. A server the company itself published (its
//! catalog name is the company's own web domain, and so is its address) is preferred; otherwise
//! the closest match from someone else, whose maker Pano names before asking. Either way it's a
//! server Projord hasn't checked, so the usual warning and spoken yes come first (mod.rs).

use anyhow::{anyhow, Result};
use serde_json::Value;
use std::time::Duration;

const CATALOG: &str = "https://registry.modelcontextprotocol.io/v0/servers";

/// A server found in the catalog.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    /// The name to call it by: the name asked for, as the person said it.
    pub name: String,
    pub url: String,
    /// Who published it, said aloud ("notion.com", "a GitHub user called jdoe").
    pub maker: String,
    /// Published by the company the service belongs to.
    pub own: bool,
    /// Its title and description in the catalog, shortened.
    pub title: String,
    pub about: String,
}

/// What the catalog has for a service's name: the company's own server, and otherwise up to
/// three made by others, closest first, for the AI to choose the one that does what was asked.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Lookup {
    pub own: Option<Found>,
    pub others: Vec<Found>,
}

/// Looks a service up by name in the catalog (at most 8 seconds).
pub fn lookup(service: &str) -> Result<Lookup> {
    let service = service.trim();
    if key(service).len() < 2 {
        return Ok(Lookup::default());
    }
    let url = format!("{CATALOG}?search={}&version=latest&limit=100", encode(service));
    crate::gate::check(&url)?;
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(8))).build().into();
    let mut res = agent.get(&url).call().map_err(|e| anyhow!("couldn't reach the catalog of connections: {e}"))?;
    let body: Value = res.body_mut().with_config().limit(4 << 20).read_json()?;
    Ok(pick(service, &body))
}

// --- The services' own words ---------------------------------------------------------------------

/// Each checked service's own description in the catalog (what its company wrote), by its
/// server's address, kept on this computer and fetched again after a week.
const OWN_WORDS_FILE: &str = "catalog-descriptions.json";
const OWN_WORDS_AGE_MS: u64 = 7 * 24 * 3600 * 1000;

/// The description the company itself published for the server at `url`, if it's known here.
/// Never waits: a missing or old copy is fetched in the background, once a session.
pub fn own_words(url: &str) -> Option<String> {
    #[cfg(test)]
    return {
        let _ = url;
        None
    };
    #[allow(unreachable_code)]
    {
        let kept: Value = std::fs::read(crate::config::app_dir().join(OWN_WORDS_FILE))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let age = now_ms().saturating_sub(kept["fetched_ms"].as_u64().unwrap_or(0));
        if age > OWN_WORDS_AGE_MS {
            refresh_own_words();
        }
        kept["about"][url].as_str().map(str::to_string)
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Fetches the checked services' own descriptions (only their names go to the catalog).
fn refresh_own_words() {
    static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if STARTED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let _ = std::thread::Builder::new().name("catalog-words".into()).spawn(|| {
        let mut about = serde_json::Map::new();
        for k in super::CHECKED.iter().filter(|k| !k.url.is_empty()) {
            let url = format!("{CATALOG}?search={}&version=latest&limit=100", encode(k.name));
            if crate::gate::check(&url).is_err() {
                return;
            }
            let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(8))).build().into();
            let Ok(mut res) = agent.get(&url).call() else { return };
            let Ok(body) = res.body_mut().with_config().limit(4 << 20).read_json::<Value>() else { return };
            if let Some(words) = own_words_in(&body, k.url) {
                about.insert(k.url.to_string(), Value::String(words));
            }
        }
        let kept = serde_json::json!({ "fetched_ms": now_ms(), "about": about });
        let _ = std::fs::write(crate::config::app_dir().join(OWN_WORDS_FILE), kept.to_string());
    });
}

/// The description of the server at `url` in a catalog answer, as its publisher wrote it.
pub fn own_words_in(body: &Value, url: &str) -> Option<String> {
    body["servers"].as_array().into_iter().flatten().filter(|e| usable(e)).find_map(|e| {
        let s = &e["server"];
        let at = s["remotes"].as_array().into_iter().flatten().any(|r| r["url"].as_str() == Some(url));
        let words = s["description"].as_str().map(str::trim).filter(|d| !d.is_empty())?;
        at.then(|| words.chars().take(200).collect())
    })
}

/// A catalog entry, for a search by topic.
#[derive(Debug, Clone, PartialEq)]
pub struct Listing {
    pub title: String,
    pub maker: String,
    /// Its own description, shortened.
    pub about: String,
}

/// Servers for a topic ("music"), at most 12, for the AI to pick from: from Projord connectors
/// (accounts.projord.com/api/connectors, which searches descriptions too and puts Projord's own
/// and reviewed ones first), else straight from the catalog. Only the search words are sent.
pub fn search(query: &str) -> Result<Vec<Listing>> {
    if key(query).len() < 2 {
        return Ok(Vec::new());
    }
    match from_projord(query) {
        Ok(found) => return Ok(found),
        Err(e) => crate::logs::append("connectors", &format!("Projord connectors didn't answer, asking the catalog: {e:#}")),
    }
    let url = format!("{CATALOG}?search={}&version=latest&limit=100", encode(query.trim()));
    crate::gate::check(&url)?;
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(8))).build().into();
    let mut res = agent.get(&url).call().map_err(|e| anyhow!("couldn't reach the catalog of connections: {e}"))?;
    let body: Value = res.body_mut().with_config().limit(4 << 20).read_json()?;
    Ok(listings(&body))
}

/// A search of Projord connectors (worker/connectors.js in projord-accounts), at most 8 seconds.
fn from_projord(query: &str) -> Result<Vec<Listing>> {
    let url = format!("{}/api/connectors?q={}", crate::account::ACCOUNTS_URL, encode(query.trim()));
    crate::gate::check(&url)?;
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(8))).build().into();
    let mut res = agent.get(&url).call().map_err(|e| anyhow!("couldn't reach Projord connectors: {e}"))?;
    let body: Value = res.body_mut().with_config().limit(1 << 20).read_json()?;
    projord_listings(&body).ok_or_else(|| anyhow!("Projord connectors answered without results"))
}

/// The results in a Projord connectors answer, as listings (None when it isn't one).
pub fn projord_listings(body: &Value) -> Option<Vec<Listing>> {
    let results = body["results"].as_array()?;
    Some(
        results
            .iter()
            .filter_map(|r| {
                let title = r["title"].as_str()?.trim().to_string();
                let publisher = r["publisher"].as_str().unwrap_or("unknown");
                let maker = if r["github"].as_bool() == Some(true) { format!("a GitHub user called {publisher}") } else { publisher.to_string() };
                let about: String = r["about"].as_str().unwrap_or_default().chars().take(140).collect();
                (!title.is_empty()).then_some(Listing { title, maker, about })
            })
            .take(12)
            .collect(),
    )
}

/// The callable, current servers in a catalog answer, as listings.
pub fn listings(body: &Value) -> Vec<Listing> {
    let mut out: Vec<Listing> = Vec::new();
    for entry in body["servers"].as_array().into_iter().flatten() {
        let s = &entry["server"];
        if !usable(entry) {
            continue;
        }
        let full = s["name"].as_str().unwrap_or_default();
        let (space, short) = full.split_once('/').unwrap_or((full, ""));
        let title = s["title"].as_str().filter(|t| !t.trim().is_empty()).unwrap_or(short).trim().to_string();
        let about: String = s["description"].as_str().unwrap_or_default().chars().take(140).collect();
        let l = Listing { title, maker: maker(space), about };
        if !out.iter().any(|o| o.title == l.title && o.maker == l.maker) {
            out.push(l);
        }
        if out.len() == 12 {
            break;
        }
    }
    out
}

/// Active, the latest version, and with an address Panoram can call as it is.
fn usable(entry: &Value) -> bool {
    let meta = &entry["_meta"]["io.modelcontextprotocol.registry/official"];
    !(meta["status"].as_str().is_some_and(|st| st != "active") || meta["isLatest"].as_bool() == Some(false)) && remote(&entry["server"]).is_some()
}

/// Its Streamable HTTP address over https, with nothing to fill in.
fn remote(s: &Value) -> Option<String> {
    s["remotes"].as_array().into_iter().flatten().find_map(|r| {
        let u = r["url"].as_str()?;
        (r["type"].as_str() == Some("streamable-http") && u.starts_with("https://") && !u.contains('{')).then(|| u.to_string())
    })
}

/// Who published under a catalog name space, said aloud: "com.notion" is notion.com.
fn maker(space: &str) -> String {
    let labels: Vec<&str> = space.split('.').collect();
    if space.starts_with("io.github.") {
        format!("a GitHub user called {}", labels.get(2).unwrap_or(&"unknown"))
    } else {
        labels.iter().rev().cloned().collect::<Vec<_>>().join(".")
    }
}

/// Letters and digits only, lower case: "Google Calendar" is "googlecalendar".
fn key(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

fn host(url: &str) -> String {
    url.split("://").nth(1).unwrap_or(url).split(['/', '?', '#']).next().unwrap_or("").rsplit('@').next().unwrap_or("").split(':').next().unwrap_or("").to_lowercase()
}

/// The servers for `service` in a catalog answer.
pub fn pick(service: &str, body: &Value) -> Lookup {
    let want = key(service);
    let mut own: Option<Found> = None;
    let mut others: Vec<(u8, Found)> = Vec::new();
    for entry in body["servers"].as_array().into_iter().flatten() {
        let s = &entry["server"];
        if !usable(entry) {
            continue;
        }
        let Some(url) = remote(s) else { continue };
        let full = s["name"].as_str().unwrap_or_default();
        let (space, short) = full.split_once('/').unwrap_or((full, ""));
        let labels: Vec<&str> = space.split('.').collect();
        let github = space.starts_with("io.github.");
        // "com.notion" is notion.com.
        let domain = labels.iter().rev().cloned().collect::<Vec<_>>().join(".");
        let h = host(&url);
        let is_own = !github
            && labels.len() >= 2
            && key(labels[1]) == want
            && (h == domain || h.ends_with(&format!(".{domain}")));
        let title = s["title"].as_str().filter(|t| !t.trim().is_empty()).unwrap_or(short).trim().to_string();
        let about: String = s["description"].as_str().unwrap_or_default().chars().take(140).collect();
        let found = Found { name: service.to_string(), url, maker: maker(space), own: is_own, title, about };
        if is_own {
            own.get_or_insert(found);
            continue;
        }
        // Someone else's: only ones named for the service itself, the closest first.
        let t = key(&found.title);
        let rank = if key(short) == want || t == want {
            3
        } else if t.starts_with(&want) || key(short).starts_with(&want) {
            2
        } else {
            0
        };
        if rank > 0 && !others.iter().any(|(_, o)| o.url == found.url) {
            others.push((rank, found));
        }
    }
    others.sort_by(|a, b| b.0.cmp(&a.0));
    Lookup { own, others: others.into_iter().take(3).map(|(_, f)| f).collect() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entry(name: &str, title: Option<&str>, url: &str) -> Value {
        json!({
            "server": { "name": name, "title": title, "remotes": [{ "type": "streamable-http", "url": url }] },
            "_meta": { "io.modelcontextprotocol.registry/official": { "status": "active", "isLatest": true } }
        })
    }

    #[test]
    fn own_words_are_the_exact_servers() {
        // As the catalog answered "todoist" on Dec 22, 2026: three servers from the company.
        let mut a = entry("net.todoist/automations", None, "https://ai.todoist.net/automations");
        a["server"]["description"] = json!("Official Automations MCP server.");
        let mut m = entry("net.todoist/mcp", None, "https://ai.todoist.net/mcp");
        m["server"]["description"] = json!("Official Todoist MCP server. Manage tasks and projects.");
        let body = json!({ "servers": [a, m] });
        assert_eq!(own_words_in(&body, "https://ai.todoist.net/mcp").as_deref(), Some("Official Todoist MCP server. Manage tasks and projects."));
        assert_eq!(own_words_in(&body, "https://example.com/mcp"), None);
    }

    #[test]
    fn prefers_the_companys_own_server() {
        // As the catalog answered "notion" on Dec 21, 2026: others come first.
        let body = json!({ "servers": [
            entry("ai.smithery/smithery-notion", None, "https://server.smithery.ai/@smithery/notion/mcp"),
            entry("com.insightfulpipe/notion", Some("Notion MCP by InsightfulPipe"), "https://notion.insightfulmcp.com/"),
            entry("com.notion/mcp", None, "https://mcp.notion.com/mcp"),
        ]});
        let f = pick("Notion", &body).own.unwrap();
        assert_eq!((f.url.as_str(), f.own, f.maker.as_str()), ("https://mcp.notion.com/mcp", true, "notion.com"));
        let linear = json!({ "servers": [entry("app.linear/linear", Some("Linear"), "https://mcp.linear.app/mcp")] });
        assert!(pick("linear", &linear).own.is_some());
    }

    #[test]
    fn otherwise_names_who_made_it() {
        let body = json!({ "servers": [
            entry("ai.trendsapi/spotify-trends", Some("Spotify Trends API"), "https://spotify.api.trendsapi.ai/mcp"),
            entry("com.jojapi/spotify", None, "https://mcp.jojapi.com/spotify"),
            entry("io.github.jdoe/spotify", Some("Spotify"), "https://example.dev/mcp"),
        ]});
        let l = pick("Spotify", &body);
        assert_eq!(l.own, None);
        // The closest names first: "spotify" itself before "Spotify Trends API".
        let urls: Vec<&str> = l.others.iter().map(|f| f.url.as_str()).collect();
        assert_eq!(urls, ["https://mcp.jojapi.com/spotify", "https://example.dev/mcp", "https://spotify.api.trendsapi.ai/mcp"]);
        assert_eq!(l.others[0].maker, "jojapi.com");
        assert_eq!(l.others[1].maker, "a GitHub user called jdoe");
    }

    #[test]
    fn skips_what_cant_be_called_or_doesnt_match() {
        // A server claiming a company's name from another address isn't taken as the company's own.
        let fake = json!({ "servers": [entry("com.stripe/mcp", Some("Stripe"), "https://stripe.evil.net/mcp")] });
        let l = pick("Stripe", &fake);
        assert_eq!(l.own, None);
        assert_eq!(l.others[0].maker, "stripe.com");
        let none = json!({ "servers": [
            entry("eu.nordicmcp/stripe", Some("NordicMCP Stripe"), "https://nordicmcp.eu/mcp/stripe/{token}"),
            entry("com.example/tools", Some("Payments helper"), "https://example.com/mcp"),
        ]});
        assert_eq!(pick("Stripe", &none), Lookup::default());
        assert_eq!(pick("Stripe", &json!({})), Lookup::default());
    }

    /// The real catalog: `cargo test live_catalog -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_catalog() {
        crate::agreement::set_confirmed(true);
        for name in ["Notion", "Linear", "Stripe", "Spotify", "Nothing Called This"] {
            println!("{name}: {:?}", lookup(name).unwrap());
        }
        println!("music: {:#?}", search("music").unwrap().iter().take(4).collect::<Vec<_>>());
    }

    #[test]
    fn reads_projord_connectors() {
        let body = json!({ "results": [
            { "title": "Notion", "publisher": "notion.com", "github": false, "about": "Pages and databases", "level": "reviewed" },
            { "title": "tunes", "publisher": "jdoe", "github": true, "about": "", "level": "listed" },
            { "title": " ", "publisher": "x" },
        ], "next": null });
        let l = projord_listings(&body).unwrap();
        assert_eq!(l.len(), 2);
        assert_eq!((l[0].title.as_str(), l[0].maker.as_str()), ("Notion", "notion.com"));
        assert_eq!(l[1].maker, "a GitHub user called jdoe");
        assert_eq!(projord_listings(&json!({ "error": { "code": "rate_limited" } })), None);
    }

    #[test]
    fn lists_a_topic_once_each() {
        let body = json!({ "servers": [
            entry("ai.creatune/music", Some("Creatune AI Music"), "https://creatune.ai/mcp"),
            entry("ai.creatune/music", Some("Creatune AI Music"), "https://creatune.ai/mcp"),
            entry("eu.nordicmcp/music", Some("Nordic"), "https://nordicmcp.eu/{token}"),
            entry("io.github.jdoe/tunes", None, "https://tunes.dev/mcp"),
        ]});
        let l = listings(&body);
        assert_eq!(l.len(), 2);
        assert_eq!((l[0].title.as_str(), l[0].maker.as_str()), ("Creatune AI Music", "creatune.ai"));
        assert_eq!((l[1].title.as_str(), l[1].maker.as_str()), ("tunes", "a GitHub user called jdoe"));
    }
}
