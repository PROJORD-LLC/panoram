//! HTTP clients for Projord's servers. Each request says which Panoram sent it
//! (`User-Agent: Panoram/<version>`), so a server can refuse a copy too old for it. A server does
//! that with 426 (Upgrade Required); on that answer Panoram checks for an update at once
//! ([`on_too_old`]), outside the updater's hourly limit.
//!
//! Build clients for Projord's servers with [`builder`]. `tests::clients_say_their_version` fails
//! when code builds a client anywhere else, unless `ALLOWED` gives the reason that client needs
//! none (another company's server, a device on this network, static files).

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use ureq::http::{Request, Response};
use ureq::middleware::MiddlewareNext;
use ureq::{Body, SendBody};

/// What every request to Projord's servers says about the app.
pub const USER_AGENT: &str = concat!("Panoram/", env!("CARGO_PKG_VERSION"));

/// The least time between update checks a 426 starts, however many requests get one.
const TOO_OLD_GAP: Duration = Duration::from_secs(10 * 60);

/// What runs when a Projord server says this copy is too old: set once, by main.
static ON_TOO_OLD: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();
static LAST_TOO_OLD: Mutex<Option<Instant>> = Mutex::new(None);

/// A client builder for Projord's servers: says this Panoram's version and watches for 426.
pub fn builder() -> ureq::config::ConfigBuilder<ureq::typestate::AgentScope> {
    ureq::Agent::config_builder().user_agent(USER_AGENT).middleware(watch)
}

/// Sets what a 426 from a Projord server starts (an update check).
pub fn on_too_old(f: impl Fn() + Send + Sync + 'static) {
    let _ = ON_TOO_OLD.set(Box::new(f));
}

/// Projord's own servers: only their 426 means "this Panoram is too old".
fn projord_host(host: &str) -> bool {
    let h = host.to_ascii_lowercase();
    h == "projord.com" || h.ends_with(".projord.com") || h.ends_with(".jmiller-08c.workers.dev")
}

fn watch(req: Request<SendBody>, next: MiddlewareNext) -> Result<Response<Body>, ureq::Error> {
    let ours = req.uri().host().is_some_and(projord_host);
    let res = next.handle(req);
    let too_old = match &res {
        Ok(r) => r.status().as_u16() == 426,
        Err(ureq::Error::StatusCode(s)) => *s == 426,
        Err(_) => false,
    };
    if ours && too_old {
        too_old_now(Instant::now());
    }
    res
}

/// Starts an update check, at most once in [`TOO_OLD_GAP`]. Returns whether it started one.
fn too_old_now(now: Instant) -> bool {
    {
        let mut last = LAST_TOO_OLD.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|t| now.duration_since(t) < TOO_OLD_GAP) {
            return false;
        }
        *last = Some(now);
    }
    if let Some(f) = ON_TOO_OLD.get() {
        f();
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// (file, the call as written, why that client doesn't need to say Panoram's version)
    const ALLOWED: &[(&str, &str, &str)] = &[
        ("agreement.rs", "ureq::Agent::config_builder()", "internet_works asks Cloudflare's public page and sends nothing about the person"),
        ("clip/player.rs", "ureq::Agent::config_builder()", "plays a link another company's service gave"),
        ("connectors/mod.rs", "ureq::Agent::config_builder()", "a connector's icon, from its own site"),
        ("fetch.rs", "ureq::Agent::config_builder()", "static files on builds.projord.com or Hugging Face: nothing there checks a version"),
        ("home/discover.rs", "ureq::Agent::config_builder()", "devices on this network"),
        ("updates.rs", "ureq::Agent::config_builder()", "static files on builds.projord.com: nothing there checks a version"),
        ("updater.rs", "ureq::Agent::config_builder()", "static files on builds.projord.com or GitHub's releases: the updater must work however old the copy is"),
        ("updater.rs", "ureq::get(", "a test, run by hand, against GitHub"),
        ("widgets/addon/mod.rs", "ureq::Agent::config_builder()", "static files on builds.projord.com: nothing there checks a version"),
        ("widgets/picture.rs", "ureq::Agent::config_builder()", "a picture from another company's site"),
        ("song_find/services.rs", "ureq::Agent::config_builder()", "ACRCloud's identify API, for the bench on the owner's computer: another company's service"),
    ];
    const CALLS: &[&str] = &["ureq::Agent::config_builder()", "ureq::get(", "ureq::post(", "ureq::agent()", "ureq::Agent::new_with_defaults("];

    fn sources() -> Vec<(String, String)> {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut out = vec![];
        let mut stack = vec![src.clone()];
        while let Some(dir) = stack.pop() {
            for e in std::fs::read_dir(&dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    let rel = p.strip_prefix(&src).unwrap().to_string_lossy().replace('\\', "/");
                    out.push((rel, std::fs::read_to_string(&p).unwrap()));
                }
            }
        }
        out
    }

    /// Every client for Projord's servers comes from `net::builder`, or has its reason in `ALLOWED`.
    #[test]
    fn clients_say_their_version() {
        let mut bad = vec![];
        for (rel, text) in sources() {
            if rel == "net.rs" {
                continue;
            }
            for (i, line) in text.lines().enumerate() {
                let t = line.trim_start();
                if t.starts_with("//") || t.starts_with("(\"") {
                    continue;
                }
                for call in CALLS {
                    if line.contains(call) && !ALLOWED.iter().any(|(f, c, _)| *f == rel && c == call) {
                        bad.push(format!("{rel}:{}: {}", i + 1, t));
                    }
                }
            }
        }
        assert!(bad.is_empty(), "build these clients with net::builder(), or add the reason to ALLOWED:\n{}", bad.join("\n"));
    }

    #[test]
    fn only_projord_hosts_count() {
        for h in ["projord.com", "accounts.projord.com", "ACCOUNTS.projord.com", "panoram-tester.jmiller-08c.workers.dev"] {
            assert!(projord_host(h), "{h}");
        }
        for h in ["projord.com.evil.example", "evilprojord.com", "huggingface.co", "jmiller-08c.workers.dev.evil.example"] {
            assert!(!projord_host(h), "{h}");
        }
    }

    #[test]
    fn a_426_starts_one_check_per_gap() {
        let t = Instant::now() + Duration::from_secs(1_000_000);
        assert!(too_old_now(t));
        assert!(!too_old_now(t + Duration::from_secs(60)));
        assert!(too_old_now(t + TOO_OLD_GAP));
    }

    #[test]
    fn says_its_version() {
        assert_eq!(USER_AGENT, format!("Panoram/{}", env!("CARGO_PKG_VERSION")));
    }
}
