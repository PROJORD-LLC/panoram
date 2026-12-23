//! Links on the names of terms and privacy policies in Pano's messages (Dec 21, 2026): "Privacy
//! Policy" in a reply about Panoram opens Panoram's; in an answer from a web search about another
//! company, it opens the policy page the search found, when it found one. A name with no page to
//! open stays plain text.

use crate::ui_state::Links;
use std::collections::HashMap;
use std::sync::Mutex;

/// The names that get a link, and which of Panoram's pages each opens.
const NAMES: &[(&str, Kind)] = &[
    ("Terms of Use", Kind::Terms),
    ("Terms of Service", Kind::Terms),
    ("Privacy Policy", Kind::Privacy),
    ("Training Terms", Kind::Training),
];

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Terms,
    Privacy,
    Training,
}

fn panoram_page(k: Kind) -> &'static str {
    match k {
        Kind::Terms => crate::config::TERMS_URL,
        Kind::Privacy => crate::config::PRIVACY_URL,
        Kind::Training => crate::tester::TERMS_URL,
    }
}

/// Whether a page's address looks like that kind of page.
fn looks_like(url: &str, k: Kind) -> bool {
    let u = url.to_lowercase();
    match k {
        Kind::Terms | Kind::Training => ["terms", "/tos", "conditions"].iter().any(|w| u.contains(w)),
        Kind::Privacy => u.contains("privacy"),
    }
}

/// The names `text` mentions (any capitals), each once.
fn named(text: &str) -> Vec<(&'static str, Kind)> {
    let t = text.to_lowercase();
    NAMES.iter().filter(|(n, _)| t.contains(&n.to_lowercase())).copied().collect()
}

/// Links for a reply about Panoram itself: its own pages. A name only ever said as someone
/// else's ("Spotify's Privacy Policy") isn't Panoram's, so it stays plain.
pub fn panoram(text: &str) -> Links {
    let mut links: Vec<(String, String)> = named(text).into_iter().filter(|(n, _)| !only_someone_elses(text, n)).map(|(n, k)| (n.to_string(), panoram_page(k).to_string())).collect();
    // A Projord connector's own terms ("the Ad Skipper Terms"): its version this copy asks for.
    links.extend(crate::connectors::terms::links_in(text).into_iter().map(|(n, u)| (n.to_string(), u.to_string())));
    keep(links)
}

/// Every mention of `name` follows another company's name with "'s".
fn only_someone_elses(text: &str, name: &str) -> bool {
    let t = text.to_lowercase().replace('\u{2019}', "'");
    let n = name.to_lowercase();
    let mut any = false;
    for (at, _) in t.match_indices(&n) {
        any = true;
        let before = t[..at].trim_end();
        let owner = before.rsplit(|c: char| c.is_whitespace()).next().unwrap_or("");
        let other = owner.strip_suffix("'s").is_some_and(|o| !["panoram", "projord", "pano"].contains(&o.trim_matches(|c: char| !c.is_alphanumeric())));
        if !other {
            return false;
        }
    }
    any
}

/// Links for an answer from a web search: each name opens the first page found that looks like it
/// (`pages`: the addresses the answer drew on). Names with no such page stay plain.
pub fn from_pages(text: &str, pages: &[&str]) -> Links {
    keep(
        named(text)
            .into_iter()
            .filter_map(|(n, k)| pages.iter().find(|u| u.starts_with("https://") && looks_like(u, k)).map(|u| (n.to_string(), u.to_string())))
            .collect(),
    )
}

/// The same set of links is made once and kept: messages take links that last.
fn keep(links: Vec<(String, String)>) -> Links {
    if links.is_empty() {
        return &[];
    }
    static KEPT: Mutex<Option<HashMap<Vec<(String, String)>, Links>>> = Mutex::new(None);
    let Ok(mut kept) = KEPT.lock() else { return &[] };
    let map = kept.get_or_insert_with(HashMap::new);
    if let Some(l) = map.get(&links) {
        return l;
    }
    let made: Vec<(&'static str, &'static str)> =
        links.iter().map(|(n, u)| (&*Box::leak(n.clone().into_boxed_str()), &*Box::leak(u.clone().into_boxed_str()))).collect();
    let l: Links = Box::leak(made.into_boxed_slice());
    map.insert(links, l);
    l
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panorams_own_pages() {
        let l = panoram("It's all in the privacy policy, and the Terms of Use cover the rest.");
        assert_eq!(l, &[("Terms of Use", crate::config::TERMS_URL), ("Privacy Policy", crate::config::PRIVACY_URL)]);
        assert!(panoram("Nothing legal here.").is_empty());
        // Someone else's stays plain; Panoram's own still links.
        assert!(panoram("Spotify\u{2019}s privacy policy says it keeps your history.").is_empty());
        assert_eq!(panoram("Panoram's Privacy Policy explains it.").len(), 1);
        // The same set comes back as the same links, not made again.
        assert!(std::ptr::eq(panoram("privacy policy"), panoram("Privacy Policy.")));
    }

    #[test]
    fn another_companys_pages_from_the_search() {
        let pages = ["https://www.spotify.com/us/legal/privacy-policy/", "https://www.spotify.com/us/legal/end-user-agreement/", "https://news.example.com/x"];
        let l = from_pages("Spotify's Privacy Policy says it keeps it; its Terms of Service don't say.", &pages);
        // Only the privacy page was found: the terms stay plain.
        assert_eq!(l, &[("Privacy Policy", "https://www.spotify.com/us/legal/privacy-policy/")]);
        assert!(from_pages("Its Privacy Policy says so.", &["https://news.example.com/x"]).is_empty());
    }
}
