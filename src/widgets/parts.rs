//! A widget's heavy parts install the first time it's used, the way a connector does, so Panoram
//! itself stays small (owner, Dec 23, 2026). Heavy parts are textures, pictures, sound files and
//! large data. A widget's code, and anything needed offline or for a core flow (the list, the
//! Wallet card, the checkout), stay built in.
//!
//! Parts come from Projord's download server ([`SOURCE`], R2 behind builds.projord.com), through the
//! one downloader (fetch.rs): each part's SHA-256 is fixed in the widget's code ([`Kind::parts`]),
//! so only that exact file is used, a cut-off download carries on, and a part is fetched again only
//! when the SHA-256 the code wants changes. They're kept in the app's folder, under
//! `widgets/<widget>/`.
//!
//! Before it shows, a widget asks [`ready`]. The first time, that starts the download and answers
//! [`Ready::Getting`]: the widget isn't shown yet, and Pano says [`GETTING_READY`] (the orb shows
//! the download meanwhile, fetch.rs). Once the parts are here, and from then on, it answers
//! [`Ready::Yes`].

use super::Kind;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;

/// One heavy part of a widget: its file name on the download server and its SHA-256.
#[derive(Clone, Copy, Debug)]
pub struct Part {
    pub name: &'static str,
    pub sha256: &'static str,
}

/// Projord's download server's folder for widgets' parts: each widget's are under
/// `<SOURCE>/<widget>/`.
pub const SOURCE: &str = "https://builds.projord.com/widgets"; // gate: an address; fetch::get checks each file

/// What Pano says while a widget's parts download the first time.
pub const GETTING_READY: &str = "Getting that ready.";

/// Whether a widget can show now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ready {
    /// Its parts are here (or it has none).
    Yes,
    /// Its parts are downloading; Pano says this line.
    Getting(&'static str),
    /// The download failed; the widget isn't shown. Asking again tries again.
    Failed,
}


/// Whether `kind` can show now; the first time, starts downloading its parts.
// Called by the first widget with parts (games); the standard's tests use it now.
#[cfg_attr(not(test), allow(dead_code))]
pub fn ready(kind: Kind) -> Ready {
    if kind.parts().is_empty() {
        return Ready::Yes;
    }
    // Its parts are an item of their own (items.rs): recorded before anything is written.
    let id = format!("pack:{}", kind.name());
    let Ok(dir) = crate::items::path(&id, crate::items::Kind::Pack, &format!("the {} widget's parts", kind.name()), &format!("widgets/{}", kind.name())) else { return Ready::Failed };
    ready_from(kind.name(), kind.parts(), &dir, &[format!("{SOURCE}/{}", kind.name())]) // gate: an address; fetch::get checks each file
}

/// [`ready`] for a widget that has several packs by name (the games: one per game). Its parts
/// are an item of their own (items.rs), recorded before anything is written.
pub fn ready_named(name: &str, parts: &[Part]) -> Ready {
    if parts.is_empty() {
        return Ready::Yes;
    }
    let id = format!("pack:{name}");
    let Ok(dir) = crate::items::path(&id, crate::items::Kind::Pack, &format!("{name}'s sounds"), &format!("widgets/{name}")) else { return Ready::Failed };
    ready_from(name, parts, &dir, &[format!("{SOURCE}/{name}")]) // gate: an address; fetch::get checks each file
}

/// The widgets whose parts are downloading now, and those whose last download failed.
static GETTING: Mutex<Vec<String>> = Mutex::new(Vec::new());
static FAILED: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn files(parts: &[Part], dir: &Path) -> Vec<crate::fetch::File> {
    parts.iter().map(|p| crate::fetch::File::new(p.name, dir.join(p.name), p.sha256)).collect()
}

/// [`ready`] for any parts, folder and sources (the tests' own server).
pub(crate) fn ready_from(key: &str, parts: &[Part], dir: &Path, sources: &[String]) -> Ready {
    let files = files(parts, dir);
    if files.iter().all(crate::fetch::is_checked) {
        return Ready::Yes;
    }
    if GETTING.lock().map(|g| g.iter().any(|k| k == key)).unwrap_or(false) {
        return Ready::Getting(GETTING_READY);
    }
    if FAILED.lock().map(|mut f| {
        let was = f.iter().any(|k| k == key);
        f.retain(|k| k != key);
        was
    }).unwrap_or(false) {
        return Ready::Failed;
    }
    if let Ok(mut g) = GETTING.lock() {
        g.push(key.to_string());
    }
    let (key, sources) = (key.to_string(), sources.to_vec());
    let what = format!("the {key} widget");
    let started = std::thread::Builder::new().name("widget parts".into()).spawn(move || {
        let srcs: Vec<&str> = sources.iter().map(String::as_str).collect();
        let res = crate::fetch::get(&what, &srcs, &files, &AtomicBool::new(false), &|_| {});
        if let Err(e) = &res {
            crate::logs::append("widgets", &format!("{key}: parts didn't download: {e:#}"));
            if let Ok(mut f) = FAILED.lock() {
                f.push(key.clone());
            }
        }
        if let Ok(mut g) = GETTING.lock() {
            g.retain(|k| *k != key);
        }
        crate::overlay::wake();
    });
    if started.is_err() {
        return Ready::Failed;
    }
    Ready::Getting(GETTING_READY)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fetch::tests::{serve, sha, temp};
    use std::collections::HashMap;
    use std::time::{Duration, Instant};

    fn settle(key: &str) {
        let until = Instant::now() + Duration::from_secs(20);
        while GETTING.lock().unwrap().iter().any(|k| k == key) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// A widget with a downloadable part says it isn't ready (and why) before the part is here,
    /// downloads it once, then shows from then on, with no more downloads.
    #[test]
    fn a_widget_with_parts_works_after_its_download() {
        let felt = b"a felt texture".to_vec();
        let server = serve(HashMap::from([("/w/felt.png".to_string(), felt.clone())]));
        let dir = temp();
        let leaked: &'static str = Box::leak(sha(&felt).into_boxed_str());
        let parts = [Part { name: "felt.png", sha256: leaked }];
        let src = [format!("{}/w", server.url)];
        assert_eq!(ready_from("test-pool", &parts, &dir, &src), Ready::Getting(GETTING_READY));
        settle("test-pool");
        assert_eq!(ready_from("test-pool", &parts, &dir, &src), Ready::Yes);
        assert_eq!(std::fs::read(dir.join("felt.png")).unwrap(), felt);
        let hits = server.hits.lock().unwrap().iter().filter(|h| h.ends_with("felt.png")).count();
        assert_eq!(ready_from("test-pool", &parts, &dir, &src), Ready::Yes);
        assert_eq!(server.hits.lock().unwrap().iter().filter(|h| h.ends_with("felt.png")).count(), hits, "downloaded once");
    }

    /// A wrong file (its SHA-256 isn't the one in the code) is never used: the widget isn't shown,
    /// and asking again tries again.
    #[test]
    fn a_wrong_part_is_never_used() {
        let server = serve(HashMap::from([("/w/felt.png".to_string(), b"something else".to_vec())]));
        let dir = temp();
        let parts = [Part { name: "felt.png", sha256: "0000000000000000000000000000000000000000000000000000000000000000" }];
        let src = [format!("{}/w", server.url)];
        assert!(matches!(ready_from("test-wrong", &parts, &dir, &src), Ready::Getting(_)));
        settle("test-wrong");
        assert_eq!(ready_from("test-wrong", &parts, &dir, &src), Ready::Failed);
        assert!(matches!(ready_from("test-wrong", &parts, &dir, &src), Ready::Getting(_)), "tries again");
        settle("test-wrong");
    }

    /// The widgets built in have nothing to download: they're ready offline.
    #[test]
    fn built_in_widgets_are_ready_offline() {
        for k in super::super::ALL {
            assert_eq!(ready(*k), Ready::Yes, "{k:?}");
        }
    }
}
