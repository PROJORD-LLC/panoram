//! Projord's own web search for questions (plan part A2). When the router marks a question as
//! needing the web, Panoram asks accounts.projord.com/api/search straight away (no AI call to
//! decide), gets back only the lines of the results that answer it (about 1,500 tokens, grouped
//! by site), and one fast-model call answers from them.
//!
//! - **Who uses it.** A model on this computer, when the person is signed in to Projord: it had
//!   no search before (A1 said "I couldn't check the web"). Projord's AI only once it measures at
//!   least as accurate as the AI companies' own search and faster on the question set
//!   ([`ON_PROJORD_AI`]); until then Projord's AI keeps its built-in search. Someone using their
//!   own AI key keeps their service's search, which Projord doesn't pay for.
//! - **Counted** against the person's Projord usage like Projord's AI (each answer carries
//!   what's left, for the ring), and refused with the usual line when it's out. A question asked
//!   again soon is answered from Projord's cache and isn't counted.
//! - **When it fails** (Projord or the search companies unreachable), the question is answered
//!   the way it was before: the built-in search on Projord's AI, or from what the local model
//!   knows.
//!
//! The service: projord-accounts repo, worker/search.js.

use crate::account::ACCOUNTS_URL; // gate: an import
use crate::config::{Provider, RunSettings};
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::time::Duration;

/// Projord's AI uses Projord's search instead of the AI companies' own when this is true. Off
/// until the question set measures it at least as accurate and faster (plan part A2, step 5).
/// `PANORAM_SEARCH=projord` turns it on for that measurement; `PANORAM_SEARCH=own` turns it off.
const ON_PROJORD_AI: bool = false;

/// The search gets this long. Its companies answer in about a second; past this the question is
/// answered the old way rather than wait.
const TIMEOUT: Duration = Duration::from_secs(8);

/// A page the search found, with the lines kept from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    /// "reuters.com"
    pub site: String,
    pub title: String,
    pub url: String,
    /// "2026-12-01", or empty when the page has no date.
    pub date: String,
    pub lines: Vec<String>,
}

/// What a search found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub pages: Vec<Page>,
    /// Answered from Projord's cache (not counted).
    pub cached: bool,
}

impl Found {
    /// The pages for naming the source: (address, title).
    pub fn sources(&self) -> impl Iterator<Item = (&str, &str)> {
        self.pages.iter().map(|p| (p.url.as_str(), p.title.as_str()))
    }

    /// The results as the model reads them: one block per page, its site and date, then its lines.
    pub fn for_prompt(&self) -> String {
        let mut out = String::new();
        for (i, p) in self.pages.iter().enumerate() {
            let date = if p.date.is_empty() { String::new() } else { format!(", {}", p.date) };
            out.push_str(&format!("[{}] {}{date}: {}\n", i + 1, p.site, p.title));
            for l in &p.lines {
                out.push_str(l);
                out.push('\n');
            }
            out.push('\n');
        }
        out.trim_end().to_string()
    }
}

/// Whether a web question goes to Projord's search with these settings: a model on this computer
/// with a Projord sign-in, or Projord's AI once [`ON_PROJORD_AI`] (or `PANORAM_SEARCH`) says so.
pub fn used_for(s: &RunSettings) -> bool {
    let set = std::env::var("PANORAM_SEARCH").unwrap_or_default().to_lowercase();
    if s.projord {
        return match set.as_str() {
            "projord" => true,
            "own" => false,
            _ => ON_PROJORD_AI,
        };
    }
    s.provider == Provider::Local && set != "own" && crate::account::signed_in().is_some()
}

/// Searches the web for a question through Projord. Errors: out of usage
/// ([`crate::projord::OutOfUsage`]), terms to agree to first, signed out, or the search couldn't
/// be done (the caller then answers the old way).
pub fn search(question: &str) -> Result<Found> {
    crate::agreement::require()?;
    let url = format!("{ACCOUNTS_URL}/api/search");
    crate::gate::check(&url)?;
    let body = json!({ "query": question.chars().take(400).collect::<String>() });
    let t = std::time::Instant::now();
    let mut v = None;
    for attempt in 0..2 {
        let token = crate::account::access_token()?
            .ok_or_else(|| anyhow!("You're no longer signed in to your Projord account. Sign in again to search the web."))?;
        let res = crate::llm::agent()
            .post(&url)
            .config()
            .timeout_global(Some(TIMEOUT))
            .build()
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "application/json")
            .send_json(&body);
        let mut res = res.map_err(|e| anyhow!("Projord's search didn't answer: {e}"))?;
        let status = res.status().as_u16();
        let header = |name: &str| res.headers().get(name).and_then(|h| h.to_str().ok()).map(str::to_string);
        crate::projord::read_headers(header("x-projord-usage-left").as_deref(), header("x-projord-usage-resets").as_deref());
        let text = res.body_mut().read_to_string().unwrap_or_default();
        match status {
            200..=299 => {
                v = Some(serde_json::from_str::<Value>(&text).map_err(|e| anyhow!("Projord's search sent back bad JSON: {e}"))?);
                break;
            }
            // The sign-in was refused: refreshed once.
            401 if attempt == 0 => crate::account::drop_access_token(),
            403 if crate::account::note_agreement_body(&text) => return Err(crate::account::NeedsAgreement.into()),
            429 => {
                if let Some(out) = crate::projord::out_of_usage(&text) {
                    return Err(out.into());
                }
                bail!("Projord's search is busy (HTTP 429)");
            }
            _ => bail!("Projord's search failed (HTTP {status}): {}", text.chars().take(200).collect::<String>()),
        }
    }
    let v = v.ok_or_else(|| anyhow!("Projord's search refused the sign-in"))?;
    let found = read(&v);
    crate::logs::append(
        "search",
        &format!(
            "{} pages, {} lines{} in {} ms",
            found.pages.len(),
            found.pages.iter().map(|p| p.lines.len()).sum::<usize>(),
            if found.cached { " (cached)" } else { "" },
            t.elapsed().as_millis()
        ),
    );
    Ok(found)
}

/// The service's answer: `{ pages: [{ site, title, url, date, lines }], cached }`.
fn read(v: &Value) -> Found {
    let s = |x: &Value| x.as_str().unwrap_or("").to_string();
    let pages = v["pages"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| Page {
            site: s(&p["site"]),
            title: s(&p["title"]),
            url: s(&p["url"]),
            date: s(&p["date"]),
            lines: p["lines"].as_array().into_iter().flatten().filter_map(|l| l.as_str().map(String::from)).collect(),
        })
        .filter(|p| !p.lines.is_empty())
        .collect();
    Found { pages, cached: v["cached"].as_bool().unwrap_or(false) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found() -> Found {
        read(&json!({
            "query": "who owns hugging face", "fresh": "stable", "provider": "parallel", "cached": false,
            "pages": [
                { "site": "wikipedia.org", "title": "Hugging Face - Wikipedia", "url": "https://en.wikipedia.org/wiki/Hugging_Face", "date": "",
                  "lines": ["Hugging Face was founded in 2016 by Clément Delangue, Julien Chaumond and Thomas Wolf.", "It is a privately held company."] },
                { "site": "reuters.com", "title": "Hugging Face valued at $4.5 billion", "url": "https://www.reuters.com/x", "date": "2023-08-24",
                  "lines": ["Investors include Google, Amazon and Nvidia."] },
                { "site": "empty.example", "title": "Nothing", "url": "https://empty.example", "date": "", "lines": [] }
            ]
        }))
    }

    #[test]
    fn reads_the_service_answer() {
        let f = found();
        assert_eq!(f.pages.len(), 2, "a page with no lines is dropped");
        assert!(!f.cached);
        assert_eq!(f.pages[1].site, "reuters.com");
        assert_eq!(f.sources().next(), Some(("https://en.wikipedia.org/wiki/Hugging_Face", "Hugging Face - Wikipedia")));
        assert_eq!(read(&json!({})).pages.len(), 0);
        assert!(read(&json!({"pages": [], "cached": true})).cached);
    }

    #[test]
    fn results_for_the_model_name_each_site_and_date() {
        let p = found().for_prompt();
        assert!(p.starts_with("[1] wikipedia.org: Hugging Face - Wikipedia\nHugging Face was founded"), "{p}");
        assert!(p.contains("[2] reuters.com, 2023-08-24: Hugging Face valued"), "{p}");
        assert!(!p.contains("http"), "no addresses for the model to read out");
    }

    #[test]
    fn who_uses_it() {
        let mut s = crate::projord::settings_for(crate::projord::route(crate::projord::Level::Everyday));
        // Projord's AI keeps its built-in search until Projord's measures better.
        if std::env::var("PANORAM_SEARCH").is_err() {
            assert_eq!(used_for(&s), ON_PROJORD_AI);
        }
        // Someone's own key never uses it.
        s.projord = false;
        s.provider = Provider::Anthropic;
        assert!(!used_for(&s));
        s.provider = Provider::OpenRouter;
        assert!(!used_for(&s));
    }
}
