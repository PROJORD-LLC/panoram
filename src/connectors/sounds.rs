//! Sound Search, one of Projord's own connectors, part of Panoram and always on (connectors
//! `ALWAYS_ON`): finds sound effects that are
//! free to use ("a fart", "a drum roll", "rain") through Openverse's audio search, and hands back
//! what it found as data. It never downloads, plays or does
//! anything else in Panoram: Panoram decides what to play (found_sounds.rs), the same way it
//! decides what any connector's answer leads to (owner, Dec 23, 2026: "the connector does not
//! decide which actions our program takes").
//!
//! **What's sent.** The sound's name ("fart"), and nothing about the person: no account, no
//! install id, a plain user agent. It goes to Projord's Sound Search server ([`SERVICE`],
//! cloud/sounds), which searches Openverse with Panoram's registered Openverse client (owner,
//! Dec 23, 2026): Openverse lets an app without one search only about ten times a day per address
//! (its `x-ratelimit-limit-anon_search` header), and the client's secret has to stay on a server.
//! So Openverse sees Projord's server, not this computer. Results for a name are kept for a day
//! in this connector's own folder ([`DIR`], recorded in the installed-items list the first time it's
//! written, items.rs), so
//! "more gassy" or "shorter" after a fart ranks the same results again instead of searching again.
//!
//! **Licences.** Only results whose licence lets anyone play them for any purpose, commercial
//! included, and that ask at most for credit: CC0 1.0, the Public Domain Mark, CC BY and CC BY-SA
//! ([`LICENCES`]). NonCommercial ones are left out (Panoram is sold), and so are NoDerivatives and
//! Sampling+ ones. Each result carries the credit its licence asks for ([`Found::credit`]), which
//! the player shows while it plays.
//!
//! **Ranking (stage 1).** Openverse finds the kind of sound; [`rank`] orders the results by how
//! well their title, tags and length fit the qualities the main model asked for ("wet",
//! "sputtering", "without echo", at most 3 seconds). Ranking by how the sound itself sounds (an
//! audio model, or measured pitch, echo and attack) is planned, not built: docs/STATUS.md.

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::{Duration, SystemTime};

pub const ID: &str = "sounds";
/// Its folder in Panoram's data folder, and its item in the installed-items list.
pub const DIR: &str = "sounds";
pub const ITEM: &str = "connector:sounds";
pub const NAME: &str = "Sound Search";

/// Projord's Sound Search server (cloud/sounds): searches Openverse for Panoram.
pub const SERVICE: &str = "https://panoram-sounds.jmiller-08c.workers.dev/v1/search";
/// The licences asked for (Openverse's codes): free to use for any purpose, at most with credit.
pub const LICENCES: &[&str] = &["cc0", "pdm", "by", "by-sa"];
/// Where a found sound's file may come from: the hosts of Openverse's audio sources that serve
/// files directly (Wikimedia Commons, Jamendo, ccMixter). Anything else is left out of the
/// results, so Panoram never downloads from an address a result made up.
pub const HOSTS: &[&str] = &["upload.wikimedia.org", "prod-1.storage.jamendo.com", "mp3d.jamendo.com", "ccmixter.org"];
/// Sources left out. Freesound stays off until it grants commercial terms (owner, Dec 23, 2026):
/// its site terms forbid commercial use without a written agreement, and Panoram is sold. Its
/// results are dropped here and by the server, and its file host isn't in [`HOSTS`].
pub const EXCLUDED: &[&str] = &["freesound"];
/// A file bigger than this isn't offered (a sound effect is far smaller).
pub const MAX_BYTES: u64 = 10 * 1024 * 1024;
/// Results for a sound's name are kept this long.
const KEPT: Duration = Duration::from_secs(24 * 3600);

/// One sound found: everything Panoram needs to choose it, fetch it and credit it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Found {
    /// Openverse's id.
    pub id: String,
    pub title: String,
    pub tags: Vec<String>,
    /// Seconds, 0 when unknown.
    pub seconds: f32,
    /// The file (https, from one of [`HOSTS`]), its size in bytes (0 when unknown) and type.
    pub url: String,
    pub bytes: u64,
    pub filetype: String,
    /// Licence code and version ("by", "4.0"), and the licence's own page.
    pub licence: String,
    pub licence_version: String,
    pub licence_url: String,
    pub creator: String,
    /// Where it's from ("wikimedia_audio") and its page there.
    pub source: String,
    pub page: String,
}

impl Found {
    /// The licence as people write it: "CC0 1.0", "CC BY 4.0", "Public Domain Mark".
    pub fn licence_name(&self) -> String {
        let v = self.licence_version.trim();
        let with = |n: &str| if v.is_empty() { n.to_string() } else { format!("{n} {v}") };
        match self.licence.as_str() {
            "cc0" => with("CC0"),
            "pdm" => "Public Domain Mark".into(),
            l => with(&format!("CC {}", l.to_uppercase())),
        }
    }

    /// Where it's from, as its site names itself.
    pub fn source_name(&self) -> String {
        match self.source.as_str() {
            "freesound" => "Freesound".into(),
            "wikimedia_audio" => "Wikimedia Commons".into(),
            "jamendo" => "Jamendo".into(),
            "ccmixter" => "ccMixter".into(),
            s => s.replace('_', " "),
        }
    }

    /// The credit shown while it plays (CC BY 4.0 §3(a): creator, licence, source; shown in a
    /// reasonable manner for a player that's read, not clicked): "Ezcah, CC0 1.0, Wikimedia
    /// Commons via Openverse". Openverse's terms (§4) ask apps to say they use it.
    pub fn credit(&self) -> String {
        let by = if self.creator.trim().is_empty() { "Unknown creator".to_string() } else { self.creator.trim().to_string() };
        format!("{by}, {}, {} via Openverse", self.licence_name(), self.source_name())
    }
}

/// The host of an https address, or None for anything else.
pub fn https_host(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://")?;
    let host = rest.split(['/', '?', '#']).next()?;
    // No user info or port tricks: a plain host name only.
    if host.is_empty() || host.contains(['@', ':', '\\']) {
        return None;
    }
    Some(host)
}

/// Whether Panoram may fetch a found sound's file from this address.
pub fn allowed(url: &str) -> bool {
    https_host(url).is_some_and(|h| HOSTS.iter().any(|a| h.eq_ignore_ascii_case(a)))
}

/// One Openverse result as data, or None when it can't be used (licence, host, size, damaged).
fn found_of(r: &Value) -> Option<Found> {
    let s = |k: &str| r[k].as_str().unwrap_or("").trim().to_string();
    let f = Found {
        id: s("id"),
        title: s("title"),
        tags: r["tags"].as_array().map(|t| t.iter().filter_map(|t| t["name"].as_str()).map(|t| t.trim().to_lowercase()).filter(|t| !t.is_empty()).collect()).unwrap_or_default(),
        seconds: r["duration"].as_f64().map_or(0.0, |ms| (ms / 1000.0) as f32),
        url: s("url"),
        bytes: r["filesize"].as_u64().unwrap_or(0),
        filetype: s("filetype").to_lowercase(),
        licence: s("license").to_lowercase(),
        licence_version: s("license_version"),
        licence_url: s("license_url"),
        creator: s("creator"),
        source: s("source"),
        page: s("foreign_landing_url"),
    };
    let ok = !f.id.is_empty()
        && LICENCES.contains(&f.licence.as_str())
        && !EXCLUDED.iter().any(|x| f.source.eq_ignore_ascii_case(x))
        && allowed(&f.url)
        && f.bytes <= MAX_BYTES
        && r["mature"].as_bool() != Some(true);
    ok.then_some(f)
}

/// Reads Openverse's answer.
pub fn parse(body: &Value) -> Vec<Found> {
    body["results"].as_array().map(|a| a.iter().filter_map(found_of).collect()).unwrap_or_default()
}

/// The search words for a sound's name: lower case, letters, digits and spaces only.
pub fn words(sound: &str) -> String {
    let s: String = sound.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
    s.split_whitespace().take(6).collect::<Vec<_>>().join(" ")
}

/// Its folder, recorded as its own in the installed-items list first (items.rs), so nothing it
/// writes strays.
pub fn dir() -> Result<std::path::PathBuf> {
    crate::items::path(ITEM, crate::items::Kind::Connector, NAME, DIR)
}

fn kept_path(words: &str) -> Option<std::path::PathBuf> {
    let name: String = words.chars().map(|c| if c == ' ' { '-' } else { c }).take(60).collect();
    Some(dir().ok()?.join("search").join(format!("{name}.json")))
}

fn read_kept(words: &str) -> Option<Vec<Found>> {
    let p = kept_path(words)?;
    let age = std::fs::metadata(&p).ok()?.modified().ok()?.elapsed().unwrap_or(KEPT);
    if age >= KEPT {
        return None;
    }
    serde_json::from_slice(&std::fs::read(p).ok()?).ok()
}

/// The search said no: a limit is used up, or the server or Openverse is down.
#[derive(Debug)]
pub struct Refused(pub String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

/// What the AI reads when Sound Search can't answer (the server is down, missing or refuses):
/// the fact, and where found sounds play, so a website isn't taken for the same thing (Dec 23,
/// 2026: with the server not yet deployed, the AI opened openverse.org in the browser instead).
pub fn unavailable(why: &str) -> String {
    format!("Sound Search can't find sounds right now ({why}), so no sound was found or played. Found sounds play only inside Panoram, in its player; a sound website opened in the browser doesn't play them in Panoram.")
}

/// Finds sounds by their name ("fart", "drum roll"): the day's kept results, or a search.
pub fn search(sound: &str) -> Result<Vec<Found>> {
    let words = words(sound);
    if words.is_empty() {
        bail!("say which sound to look for");
    }
    if let Some(kept) = read_kept(&words) {
        return Ok(kept);
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(15)))
        .user_agent(concat!("Panoram/", env!("CARGO_PKG_VERSION")))
        .build()
        .into();
    crate::gate::check(SERVICE)?;
    let refused = |why: String| -> anyhow::Error { Refused(unavailable(&why)).into() };
    let mut res = agent.post(SERVICE).send_json(serde_json::json!({ "q": words })).map_err(|e| refused(format!("Projord's Sound Search server couldn't be reached: {e}")))?;
    let status = res.status().as_u16();
    if status == 429 {
        return Err(refused("the limit on sound searches is used up for about a minute".into()));
    }
    if status != 200 {
        return Err(refused(format!("Projord's Sound Search server answered {status}")));
    }
    let body: Value = res.body_mut().with_config().limit(2 * 1024 * 1024).read_json().map_err(|e| refused(format!("its answer couldn't be read: {e}")))?;
    let found = parse(&body);
    if let Some(p) = kept_path(&words) {
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(t) = serde_json::to_vec(&found) {
            let _ = std::fs::write(&p, t);
        }
    }
    Ok(found)
}

/// What the main model asked for, beyond the sound's name.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Wish {
    /// Qualities it should have ("wet", "sputtering", "long"), and ones it shouldn't ("echo").
    pub want: Vec<String>,
    pub avoid: Vec<String>,
    /// Its length in seconds, when asked for.
    pub min_seconds: Option<f32>,
    pub max_seconds: Option<f32>,
}

/// Lower case words of a phrase, each cut to a simple stem ("sputtering" → "sputter",
/// "farts" → "fart", "echoes" → "echo"), so a quality matches a tag however it's written.
fn stems(text: &str) -> Vec<String> {
    text.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() > 1).map(stem).collect()
}

fn stem(w: &str) -> String {
    let w = w.to_lowercase();
    for end in ["ing", "ers", "er", "es", "ed", "y", "s"] {
        if let Some(s) = w.strip_suffix(end) {
            if s.len() >= 3 {
                return s.to_string();
            }
        }
    }
    w
}

/// How well one result fits: each wanted quality in its tags counts 2 and in its title 1.5, each
/// unwanted one takes 3 away, and a length outside what was asked takes away by how far.
pub fn score(f: &Found, wish: &Wish) -> f32 {
    let tags: Vec<String> = f.tags.iter().flat_map(|t| stems(t)).collect();
    let title = stems(&f.title);
    let has = |q: &str| -> (bool, bool) {
        let q = stems(q);
        let in_tags = !q.is_empty() && q.iter().all(|w| tags.contains(w));
        let in_title = !q.is_empty() && q.iter().all(|w| title.contains(w));
        (in_tags, in_title)
    };
    let mut s = 0.0;
    for q in &wish.want {
        let (t, n) = has(q);
        s += if t { 2.0 } else { 0.0 } + if n { 1.5 } else { 0.0 };
    }
    for q in &wish.avoid {
        let (t, n) = has(q);
        if t || n {
            s -= 3.0;
        }
    }
    if f.seconds > 0.0 {
        if let Some(max) = wish.max_seconds {
            if f.seconds > max {
                s -= 1.0 + (f.seconds - max) / max.max(0.5);
            }
        }
        if let Some(min) = wish.min_seconds {
            if f.seconds < min {
                s -= 1.0 + (min - f.seconds) / min.max(0.5);
            }
        }
    }
    s
}

/// The results best first; equal scores keep Openverse's order (its own relevance).
pub fn rank(found: Vec<Found>, wish: &Wish) -> Vec<(f32, Found)> {
    let mut scored: Vec<(f32, usize, Found)> = found.into_iter().enumerate().map(|(i, f)| (score(&f, wish), i, f)).collect();
    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal).then(a.1.cmp(&b.1)));
    scored.into_iter().map(|(s, _, f)| (s, f)).collect()
}

/// Where its folder is, without recording anything: only for tidying and deleting, never for
/// writing (that goes through [`dir`], which records the folder as this item's first).
fn folder() -> std::path::PathBuf {
    let data = crate::config::app_dir();
    data.join(DIR)
}

/// Deletes everything it kept (disconnected or removed).
pub fn forget_all() {
    let _ = std::fs::remove_dir_all(folder());
}

/// Keeps its folder small: kept results and sounds older than a day go, then the oldest until it
/// takes at most `cap` bytes.
pub fn tidy(cap: u64) {
    let root = folder();
    let mut files: Vec<(SystemTime, u64, std::path::PathBuf)> = vec![];
    for sub in ["search", "clips"] {
        for e in std::fs::read_dir(root.join(sub)).into_iter().flatten().flatten() {
            let Ok(m) = e.metadata() else { continue };
            if !m.is_file() {
                continue;
            }
            let at = m.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            if at.elapsed().unwrap_or(KEPT) >= KEPT {
                let _ = std::fs::remove_file(e.path());
            } else {
                files.push((at, m.len(), e.path()));
            }
        }
    }
    files.sort_by_key(|f| f.0);
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    for (_, len, p) in files {
        if total <= cap {
            break;
        }
        if std::fs::remove_file(&p).is_ok() {
            total -= len;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// When the server can't answer, the AI reads why and that sounds play only inside Panoram.
    #[test]
    fn unavailable_says_why_and_where_sounds_play() {
        let e = Refused(unavailable("Projord's Sound Search server answered 404"));
        let t = format!("{:#}", anyhow::Error::from(e));
        assert!(t.starts_with("Sound Search can't find sounds right now (Projord's Sound Search server answered 404)"), "{t}");
        assert!(t.contains("only inside Panoram"), "{t}");
    }

    fn result(id: &str, licence: &str, url: &str, title: &str, tags: &[&str], ms: u64) -> Value {
        json!({
            "id": id, "title": title, "url": url, "filesize": 56685, "filetype": "mp3",
            "license": licence, "license_version": "4.0", "license_url": "https://creativecommons.org/licenses/by/4.0/",
            "creator": "Ezcah", "source": "wikimedia_audio", "foreign_landing_url": "https://commons.wikimedia.org/wiki/File:Fart.ogg",
            "tags": tags.iter().map(|t| json!({ "name": t })).collect::<Vec<_>>(), "duration": ms, "mature": false
        })
    }

    const FS: &str = "https://upload.wikimedia.org/wikipedia/commons/2/24/Fart.ogg";

    #[test]
    fn keeps_only_free_licences_from_known_hosts() {
        let body = json!({ "results": [
            result("a", "cc0", FS, "Fart 01", &["fart"], 1977),
            result("b", "by-nc", FS, "Fart nc", &["fart"], 1000),
            result("c", "by-nd", FS, "Fart nd", &["fart"], 1000),
            result("d", "by", "https://evil.example.com/f.mp3", "Fart elsewhere", &["fart"], 1000),
            result("e", "by", "http://upload.wikimedia.org/f.mp3", "Fart plain http", &["fart"], 1000),
            result("f", "by-sa", "https://upload.wikimedia.org/wikipedia/commons/f.ogg", "Fart", &[], 1436),
            result("g", "sampling+", FS, "Fart sampling", &["fart"], 1000),
        ]});
        let ids: Vec<String> = parse(&body).into_iter().map(|f| f.id).collect();
        assert_eq!(ids, vec!["a", "f"]);
    }

    /// Freesound stays off until it grants commercial terms: its results and its file host.
    #[test]
    fn freesound_is_left_out() {
        let mut r = result("a", "cc0", FS, "Fart", &["fart"], 1000);
        r["source"] = json!("freesound");
        let mut cdn = result("b", "cc0", "https://cdn.freesound.org/previews/242/242004_1900515-hq.mp3", "Fart", &["fart"], 1000);
        cdn["source"] = json!("wikimedia_audio");
        assert!(parse(&json!({ "results": [r, cdn] })).is_empty());
        assert!(!allowed("https://cdn.freesound.org/x.mp3"));
    }

    #[test]
    fn refuses_tricky_addresses() {
        assert!(allowed(FS));
        assert!(!allowed("https://upload.wikimedia.org.evil.com/x.mp3"));
        assert!(!allowed("https://user@upload.wikimedia.org/x.mp3"));
        assert!(!allowed("https://upload.wikimedia.org:8443/x.mp3"));
        assert!(!allowed("ftp://upload.wikimedia.org/x.mp3"));
        assert!(!allowed("https://evil.com/?u=https://upload.wikimedia.org/x.mp3"));
    }

    #[test]
    fn too_big_or_mature_is_left_out() {
        let mut big = result("a", "cc0", FS, "Rain", &["rain"], 60_000);
        big["filesize"] = json!(MAX_BYTES + 1);
        let mut mature = result("b", "cc0", FS, "Rain", &["rain"], 60_000);
        mature["mature"] = json!(true);
        assert!(parse(&json!({ "results": [big, mature] })).is_empty());
    }

    #[test]
    fn credits_as_the_licence_asks() {
        let f = parse(&json!({ "results": [result("a", "by", FS, "FART 24.mp3", &["fart"], 2574)] })).remove(0);
        assert_eq!(f.credit(), "Ezcah, CC BY 4.0, Wikimedia Commons via Openverse");
        assert_eq!(f.seconds, 2.574);
        let mut z = f.clone();
        z.licence = "cc0".into();
        z.licence_version = "1.0".into();
        z.creator = String::new();
        assert_eq!(z.credit(), "Unknown creator, CC0 1.0, Wikimedia Commons via Openverse");
    }

    #[test]
    fn search_words_are_plain() {
        assert_eq!(words("  a Fart!! (wet) "), "a fart wet");
        assert_eq!(words("../../etc"), "etc");
    }

    fn f(id: &str, title: &str, tags: &[&str], secs: f32) -> Found {
        Found {
            id: id.into(),
            title: title.into(),
            tags: tags.iter().map(|t| t.to_string()).collect(),
            seconds: secs,
            url: FS.into(),
            bytes: 1000,
            filetype: "mp3".into(),
            licence: "cc0".into(),
            licence_version: "1.0".into(),
            licence_url: String::new(),
            creator: "x".into(),
            source: "wikimedia_audio".into(),
            page: String::new(),
        }
    }

    /// "More gassy" after a fart: the main model asks for a wet, long, sputtering one.
    #[test]
    fn ranks_by_the_qualities_asked_for() {
        let found = vec![
            f("short", "Short, definite fart", &["fart", "short"], 0.2),
            f("wet", "Wet sputtering fart", &["fart", "wet", "sputter"], 3.0),
            f("reverb", "Fart With Reverb", &["fart", "reverb"], 3.4),
        ];
        let wish = Wish { want: vec!["wet".into(), "sputtering".into()], min_seconds: Some(1.5), ..Default::default() };
        assert_eq!(rank(found.clone(), &wish)[0].1.id, "wet");
        // "Less echo": the one with reverb goes last.
        let wish = Wish { avoid: vec!["echo".into(), "reverb".into()], ..Default::default() };
        assert_eq!(rank(found.clone(), &wish).last().unwrap().1.id, "reverb");
        // "Shorter" than a 3-second one.
        let wish = Wish { max_seconds: Some(1.0), ..Default::default() };
        assert_eq!(rank(found, &wish)[0].1.id, "short");
    }

    #[test]
    fn equal_scores_keep_openverses_order() {
        let found = vec![f("1", "A", &[], 1.0), f("2", "B", &[], 1.0)];
        let ids: Vec<String> = rank(found, &Wish::default()).into_iter().map(|(_, f)| f.id).collect();
        assert_eq!(ids, vec!["1", "2"]);
    }

    #[test]
    fn stems_match_however_its_written() {
        assert_eq!(stem("sputtering"), "sputter");
        assert_eq!(stem("farts"), "fart");
        assert_eq!(stem("echoes"), "echo");
        assert_eq!(stem("gassy"), "gass");
        assert_eq!(stem("gas"), "gas");
    }
}
