//! The one check before Panoram contacts Projord: until Projord has confirmed the person's
//! agreement to the terms (agreement.rs), nothing goes to Projord or its services except the
//! agreement itself. Every request to a Projord host calls [`check`] with its address first; the
//! test below fails if one doesn't.
//!
//! Allowed before confirmation, because they send nothing about the person:
//! - the agreement itself (the agreement service's /v1/agreement);
//! - public downloads: files from builds.projord.com;
//! - requests to delete or end what Projord already holds, which the person asked for: "Delete my
//!   data", leaving the Training Program, deleting a sent Training Program clip, signing out.
//!
//! Update checks and downloads go to GitHub and Hugging Face, not to Projord, so they aren't
//! held. Update and copy counts, usage data, logs, skills, sign-in and the
//! account, and the Training Program's joining and uploads all wait for confirmation.

use anyhow::{bail, Result};

/// Hosts that are Projord's, by the end of their name.
const PROJORD_HOSTS: &[&str] = &[
    "projord.com",
    // Projord's Cloudflare Workers: the agreement and Training Program services.
    ".jmiller-08c.workers.dev",
    // Panoram's Supabase project, and the one it used before.
    "asjkxwosqbjttagtycwv.supabase.co",
    "tuyfiqsyndamkxosggzh.supabase.co",
];

/// What's said when something has to wait.
pub const WAITING: &str = "Projord hasn't confirmed your agreement to the terms yet";

fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let host = &rest[..end];
    // No user info or port in a Projord address; strip them so they can't hide one.
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
    host.split(':').next().unwrap_or(host)
}

/// Whether `url` is one of Projord's hosts.
pub fn is_projord(url: &str) -> bool {
    let h = host(url).to_ascii_lowercase();
    PROJORD_HOSTS.iter().any(|p| if p.starts_with('.') { h.ends_with(p) } else { h == *p || h.ends_with(&format!(".{p}")) })
}

/// Allowed before Projord confirms the agreement (see the module's notes).
fn allowed_before(url: &str) -> bool {
    let path = url.split_once("://").map_or(url, |(_, r)| r);
    let path = path.find('/').map_or("", |i| &path[i..]);
    let path = path.split(['?', '#']).next().unwrap_or("");
    let h = host(url).to_ascii_lowercase();
    if h == "builds.projord.com" {
        return true;
    }
    if url.starts_with(crate::agreement::SERVICE) {
        return path == "/v1/agreement";
    }
    if url.starts_with(crate::tester::SERVICE) {
        return path == "/v1/me" || path.starts_with("/v1/recording/");
    }
    if url.starts_with(crate::account::ACCOUNTS_URL) {
        return path == "/api/sign-out";
    }
    path.ends_with("/rpc/panoram_forget")
}

/// Ok to contact `url` now: it isn't Projord's, it's allowed before confirmation, or Projord has
/// confirmed the agreement.
pub fn check(url: &str) -> Result<()> {
    #[cfg(test)]
    if OPEN_HERE.with(|o| o.get()) {
        return Ok(());
    }
    if !is_projord(url) || allowed_before(url) || crate::agreement::confirmed() {
        return Ok(());
    }
    bail!("{WAITING}")
}

#[cfg(test)]
thread_local! {
    static OPEN_HERE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Tests that only build requests to Projord (never send them): the gate lets them through on
/// this thread, without touching the agreement other tests check.
#[cfg(test)]
pub fn open_on_this_thread() {
    OPEN_HERE.with(|o| o.set(true));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_projords_hosts() {
        for yes in [
            "https://accounts.projord.com/api/me",
            "https://www.projord.com/panoram",
            "https://builds.projord.com/x",
            "https://panoram-tester.jmiller-08c.workers.dev/v1/join",
            "https://asjkxwosqbjttagtycwv.supabase.co/rest/v1/panoram_events",
            "https://user@ACCOUNTS.projord.com:443/x",
        ] {
            assert!(is_projord(yes), "{yes}");
        }
        for no in ["https://api.github.com/repos", "https://notprojord.com/", "https://projord.com.evil.net/", "https://huggingface.co/projord/x"] {
            assert!(!is_projord(no), "{no}");
        }
    }

    #[test]
    fn holds_everything_but_the_agreement_until_confirmed() {
        crate::agreement::set_confirmed(false);
        for ok in [
            format!("{}/v1/agreement", crate::agreement::SERVICE),
            "https://builds.projord.com/models/kokoro.bin".to_string(),
            format!("{}/v1/me", crate::tester::SERVICE),
            "https://asjkxwosqbjttagtycwv.supabase.co/rest/v1/rpc/panoram_forget".to_string(),
            "https://api.anthropic.com/v1/messages".to_string(),
        ] {
            assert!(check(&ok).is_ok(), "{ok}");
        }
        for held in [
            format!("{}/v1/join", crate::tester::SERVICE),
            format!("{}/v1/agreement/extra", crate::agreement::SERVICE),
            format!("{}/v1/skills/excel", crate::tester::SERVICE),
            format!("{}/api/sign-in", crate::account::ACCOUNTS_URL),
            "https://asjkxwosqbjttagtycwv.supabase.co/rest/v1/panoram_events".to_string(),
            "https://asjkxwosqbjttagtycwv.supabase.co/rest/v1/panoram_starts".to_string(),
        ] {
            assert!(check(&held).is_err(), "{held}");
        }
    }

    /// Every function in Panoram's code that names a Projord service address must call
    /// `gate::check` (or the line must say why it's no request: `// gate:`). Finds the addresses
    /// itself: string literals with a Projord host, and the constants (and `rest!` paths) holding
    /// them, used in their own file or as `module::NAME` elsewhere.
    #[test]
    fn every_projord_call_is_gated() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        // (module name, code before its tests)
        let mut files: Vec<(String, String)> = vec![];
        let mut stack = vec![src];
        while let Some(dir) = stack.pop() {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x == "rs") && !p.ends_with("gate.rs") {
                    let text = std::fs::read_to_string(&p).unwrap().replace("\r\n", "\n");
                    // Tests may call services directly (live tests, run by hand).
                    let code = text.split("#[cfg(test)]\nmod tests").next().unwrap().to_string();
                    files.push((p.file_stem().unwrap().to_string_lossy().to_string(), code));
                }
            }
        }
        let is_comment = |l: &str| l.trim_start().starts_with("//");
        let literal_host = |l: &str| {
            l.match_indices("https://").any(|(i, _)| {
                let url: String = l[i..].chars().take_while(|c| !matches!(c, '"' | ' ' | ')' | '`')).collect();
                is_projord(&url) && !host(&url).starts_with("www.")
            })
        };
        // Constants holding a service address (pages on www.projord.com are only shown as links).
        let mut names: Vec<(String, String)> = vec![];
        for (module, code) in &files {
            for l in code.lines().filter(|l| !is_comment(l)) {
                let t = l.trim_start().trim_start_matches("pub ");
                if let Some(rest) = t.strip_prefix("const ") {
                    let name: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
                    if literal_host(l) || l.contains("rest!(") {
                        names.push((module.clone(), name));
                    }
                }
            }
        }
        assert!(names.len() >= 8, "found only {names:?}");
        let word = |l: &str, w: &str| {
            l.match_indices(w).any(|(i, _)| {
                let before = l[..i].chars().last();
                let after = l[i + w.len()..].chars().next();
                !before.is_some_and(|c| c.is_alphanumeric() || c == '_') && !after.is_some_and(|c| c.is_alphanumeric() || c == '_')
            })
        };
        let is_fn = |l: &str| {
            let t = l.trim_start();
            let t = t.strip_prefix("pub(crate) ").or_else(|| t.strip_prefix("pub ")).unwrap_or(t);
            t.starts_with("fn ") || t.starts_with("async fn ")
        };
        let mut missing = vec![];
        for (module, code) in &files {
            let lines: Vec<&str> = code.lines().collect();
            for (n, l) in lines.iter().enumerate() {
                if is_comment(l) || l.contains("// gate:") {
                    continue;
                }
                let t = l.trim_start().trim_start_matches("pub ");
                if t.starts_with("const ") || t.starts_with("static ") || t.contains("concat!(") {
                    continue;
                }
                let named = names.iter().any(|(m, w)| if m == module { word(l, w) } else { l.contains(&format!("{m}::{w}")) });
                if !(literal_host(l) || named) {
                    continue;
                }
                // The function this line is in, whole.
                let start = (0..=n).rev().find(|&i| is_fn(lines[i])).unwrap_or(0);
                let end = (n + 1..lines.len()).find(|&i| is_fn(lines[i])).unwrap_or(lines.len());
                if !lines[start..end].iter().any(|l| l.contains("gate::check(")) {
                    missing.push(format!("src/{module}.rs:{}: {}", n + 1, l.trim()));
                }
            }
        }
        assert!(missing.is_empty(), "calls to Projord without gate::check:\n{}", missing.join("\n"));
    }
}
