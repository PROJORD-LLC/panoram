//! The user's own folders: where Panoram keeps its data (config::app_dir is under
//! [`data_local_dir`]), and the home, Downloads, Documents and other folders it looks in.
//!
//! Every path into them comes from here, never from `dirs::` or an environment variable such as
//! LOCALAPPDATA or HOME directly (`tests::every_root_is_here` fails otherwise).
//!
//! Under `cargo test` each of them is a folder of this test run's own, in the system's temporary
//! folder (`panoram-test-<process id>`), and the credential store is one in memory: no test reads
//! or writes the person's real Panoram folder, other folders or saved credentials. The Training
//! Program's token was lost so on Dec 23, 2026, when a test met the real tester.json. Tests that
//! use the downloaded models read them from the folder `PANORAM_TEST_DOWNLOADS_DIR` names
//! (config::models_dir): without it, they find none, as on GitHub.

// Each system's code uses some of these.
#![allow(dead_code)]

use std::path::PathBuf;

#[cfg(not(test))]
mod real {
    use std::path::PathBuf;

    pub fn data_local_dir() -> Option<PathBuf> {
        dirs::data_local_dir()
    }
    pub fn data_dir() -> Option<PathBuf> {
        dirs::data_dir()
    }
    pub fn cache_dir() -> Option<PathBuf> {
        dirs::cache_dir()
    }
    pub fn home_dir() -> Option<PathBuf> {
        dirs::home_dir()
    }
    pub fn download_dir() -> Option<PathBuf> {
        dirs::download_dir()
    }
    pub fn desktop_dir() -> Option<PathBuf> {
        dirs::desktop_dir()
    }
    pub fn document_dir() -> Option<PathBuf> {
        dirs::document_dir()
    }
    pub fn picture_dir() -> Option<PathBuf> {
        dirs::picture_dir()
    }
    pub fn audio_dir() -> Option<PathBuf> {
        dirs::audio_dir()
    }
    pub fn video_dir() -> Option<PathBuf> {
        dirs::video_dir()
    }
    /// Variables that name one of the user's folders ($XDG_CONFIG_HOME, $XDG_RUNTIME_DIR).
    pub fn folder_var(name: &str) -> Option<std::ffi::OsString> {
        std::env::var_os(name).filter(|v| !v.is_empty())
    }
}

#[cfg(test)]
mod real {
    use super::test_root;
    use std::path::PathBuf;

    pub fn data_local_dir() -> Option<PathBuf> {
        Some(test_root().join("local"))
    }
    pub fn data_dir() -> Option<PathBuf> {
        Some(test_root().join("data"))
    }
    pub fn cache_dir() -> Option<PathBuf> {
        Some(test_root().join("cache"))
    }
    pub fn home_dir() -> Option<PathBuf> {
        Some(test_root().join("home"))
    }
    pub fn download_dir() -> Option<PathBuf> {
        Some(test_root().join("home").join("Downloads"))
    }
    pub fn desktop_dir() -> Option<PathBuf> {
        Some(test_root().join("home").join("Desktop"))
    }
    pub fn document_dir() -> Option<PathBuf> {
        Some(test_root().join("home").join("Documents"))
    }
    pub fn picture_dir() -> Option<PathBuf> {
        Some(test_root().join("home").join("Pictures"))
    }
    pub fn audio_dir() -> Option<PathBuf> {
        Some(test_root().join("home").join("Music"))
    }
    pub fn video_dir() -> Option<PathBuf> {
        Some(test_root().join("home").join("Videos"))
    }
    /// Tests see none of them set, so the folder comes from the test home.
    pub fn folder_var(_name: &str) -> Option<std::ffi::OsString> {
        None
    }
}

/// %LOCALAPPDATA% on Windows, ~/Library/Application Support on macOS, ~/.local/share on Linux.
pub fn data_local_dir() -> Option<PathBuf> {
    real::data_local_dir()
}

/// %APPDATA% (Roaming) on Windows; the same as [`data_local_dir`] elsewhere.
pub fn data_dir() -> Option<PathBuf> {
    real::data_dir()
}

pub fn cache_dir() -> Option<PathBuf> {
    real::cache_dir()
}

pub fn home_dir() -> Option<PathBuf> {
    real::home_dir()
}

pub fn download_dir() -> Option<PathBuf> {
    real::download_dir()
}

pub fn desktop_dir() -> Option<PathBuf> {
    real::desktop_dir()
}

pub fn document_dir() -> Option<PathBuf> {
    real::document_dir()
}

pub fn picture_dir() -> Option<PathBuf> {
    real::picture_dir()
}

pub fn audio_dir() -> Option<PathBuf> {
    real::audio_dir()
}

pub fn video_dir() -> Option<PathBuf> {
    real::video_dir()
}

/// An environment variable naming one of the user's folders, when it's set and not empty
/// ($XDG_CONFIG_HOME, $XDG_RUNTIME_DIR). Never set under tests.
pub fn folder_var(name: &str) -> Option<std::ffi::OsString> {
    real::folder_var(name)
}

// ---------------------------------------------------------------------------------------------
// Tests' own folders and credential store

/// This test run's folder: every user folder above is inside it.
#[cfg(test)]
pub fn test_root() -> PathBuf {
    static SWEPT: std::sync::Once = std::sync::Once::new();
    SWEPT.call_once(sweep);
    std::env::temp_dir().join(format!("{TEST_PREFIX}{}", std::process::id()))
}

#[cfg(test)]
const TEST_PREFIX: &str = "panoram-test-";

/// A new empty folder of a test's own, inside this run's folder.
#[cfg(test)]
pub fn fresh(name: &str) -> PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = test_root().join("fresh").join(format!("{name}-{}", N.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("making a test folder");
    dir
}

/// Before any test runs: the credential store becomes one in memory, for every
/// `keyring::Entry` (account.rs, sign.rs, home, connectors; vault.rs has its own per thread).
#[cfg(test)]
#[ctor::ctor(unsafe)]
fn before_tests() {
    keyring::set_default_credential_builder(Box::new(memory::Builder));
}

/// Removes earlier test runs' folders, once a run: those older than a day (their process has
/// ended; checking the process id on every system would take more code).
#[cfg(test)]
fn sweep() {
    let Ok(list) = std::fs::read_dir(std::env::temp_dir()) else { return };
    let day = std::time::Duration::from_secs(24 * 3600);
    let mine = std::env::temp_dir().join(format!("{TEST_PREFIX}{}", std::process::id()));
    for e in list.flatten() {
        let path = e.path();
        let ours = e.file_name().to_str().is_some_and(|n| n.strip_prefix(TEST_PREFIX).is_some_and(|id| id.parse::<u32>().is_ok()));
        let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > day);
        if ours && old && path != mine {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

#[cfg(test)]
pub mod memory {
    //! The tests' credential store: in memory, shared by the whole test run, gone when it ends.
    use keyring::credential::{Credential, CredentialApi, CredentialBuilderApi};
    use std::collections::HashMap;
    use std::sync::Mutex;

    type Key = (Option<String>, String, String);
    static STORE: Mutex<Option<HashMap<Key, Vec<u8>>>> = Mutex::new(None);

    fn with<R>(f: impl FnOnce(&mut HashMap<Key, Vec<u8>>) -> R) -> R {
        let mut g = STORE.lock().unwrap_or_else(|e| e.into_inner());
        f(g.get_or_insert_with(HashMap::new))
    }

    #[derive(Debug)]
    pub struct Entry(Key);

    impl CredentialApi for Entry {
        fn set_secret(&self, secret: &[u8]) -> keyring::Result<()> {
            with(|m| m.insert(self.0.clone(), secret.to_vec()));
            Ok(())
        }
        fn get_secret(&self) -> keyring::Result<Vec<u8>> {
            with(|m| m.get(&self.0).cloned()).ok_or(keyring::Error::NoEntry)
        }
        fn delete_credential(&self) -> keyring::Result<()> {
            with(|m| m.remove(&self.0)).map(|_| ()).ok_or(keyring::Error::NoEntry)
        }
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
    }

    pub struct Builder;

    impl CredentialBuilderApi for Builder {
        fn build(&self, target: Option<&str>, service: &str, user: &str) -> keyring::Result<Box<Credential>> {
            Ok(Box::new(Entry((target.map(str::to_string), service.to_string(), user.to_string()))))
        }
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    /// The real folders, as Panoram outside tests would find them.
    fn real_roots() -> Vec<PathBuf> {
        let mut r: Vec<PathBuf> = [
            dirs::data_local_dir(),
            dirs::data_dir(),
            dirs::cache_dir(),
            dirs::config_dir(),
            dirs::home_dir(),
            dirs::download_dir(),
            dirs::desktop_dir(),
            dirs::document_dir(),
        ]
        .into_iter()
        .flatten()
        .collect();
        for var in ["XDG_CONFIG_HOME", "XDG_RUNTIME_DIR", "XDG_DATA_HOME", "XDG_CACHE_HOME"] {
            r.extend(std::env::var_os(var).filter(|v| !v.is_empty()).map(PathBuf::from));
        }
        r
    }

    /// Every Panoram folder a test could write: the app folder (also the local test copy's name)
    /// for each root it could be under.
    fn real_panoram_folders() -> Vec<PathBuf> {
        // The local test copy's folder (local_servers::APP_NAME) too.
        let names = ["Panoram", "Panoram-local"];
        [dirs::data_local_dir(), dirs::data_dir()].into_iter().flatten().flat_map(|d| names.map(|n| d.join(n))).collect()
    }

    fn inside(p: &Path, real: &Path) -> bool {
        p.starts_with(real)
    }

    /// Every root a test reaches resolves inside this run's own folder, never inside or onto the
    /// real ones; the credential store is the tests' own.
    #[test]
    fn no_root_is_real_under_tests() {
        let root = test_root();
        let ours: Vec<(&str, PathBuf)> = vec![
            ("data_local_dir", data_local_dir().unwrap()),
            ("data_dir", data_dir().unwrap()),
            ("cache_dir", cache_dir().unwrap()),
            ("home_dir", home_dir().unwrap()),
            ("download_dir", download_dir().unwrap()),
            ("desktop_dir", desktop_dir().unwrap()),
            ("document_dir", document_dir().unwrap()),
            ("config::app_dir", crate::config::app_dir()),
            ("config::config_path", crate::config::config_path()),
            ("logs::dir", crate::logs::dir()),
            ("fresh", fresh("check")),
        ];
        let panoram = real_panoram_folders();
        let reals = real_roots();
        for (name, p) in &ours {
            assert!(p.starts_with(&root), "{name} is {}, outside this test run's folder {}", p.display(), root.display());
            for real in &panoram {
                assert!(!inside(p, real), "{name} is {}, inside the real {}", p.display(), real.display());
            }
            for real in &reals {
                assert!(p != real, "{name} is the real {}", real.display());
            }
        }
        for var in ["XDG_CONFIG_HOME", "XDG_RUNTIME_DIR"] {
            assert!(folder_var(var).is_none(), "{var} is the real one under tests");
        }
        // The models: the test folder's, or those of the folder named for reading.
        let models = crate::config::models_dir();
        match std::env::var_os(crate::config::TEST_DOWNLOADS) {
            Some(d) => assert_eq!(models, PathBuf::from(d).join("models")),
            None => assert!(models.starts_with(&root), "models_dir is {}", models.display()),
        }
        // Every keyring entry, wherever it's made, is the tests' memory store.
        let e = keyring::Entry::new("Panoram", "tests-own-store-check").unwrap();
        assert!(e.get_credential().downcast_ref::<memory::Entry>().is_some(), "keyring uses the real credential store under tests");
        e.set_password("x").unwrap();
        assert_eq!(keyring::Entry::new("Panoram", "tests-own-store-check").unwrap().get_password().unwrap(), "x");
        e.delete_credential().unwrap();
        assert!(matches!(e.get_password(), Err(keyring::Error::NoEntry)));
    }

    /// No code finds the user's folders except through this file: `dirs::` and the environment
    /// variables that name them appear nowhere else in src. Each exception says why.
    #[test]
    fn every_root_is_here() {
        // (file, what it may contain, why)
        const ALLOWED: &[(&str, &str, &str)] = &[
            ("clip/os_windows.rs", "var_os(\"LOCALAPPDATA\"", "a test finds ffmpeg.exe where winget installs it, and only runs it"),
            ("tester/thin.rs", "var_os(\"LOCALAPPDATA\"", "a test finds ffprobe.exe where winget installs it, and only runs it"),
        ];
        let vars = ["LOCALAPPDATA", "APPDATA", "USERPROFILE", "HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_RUNTIME_DIR"];
        let mut patterns = vec!["dirs::".to_string()];
        for v in vars {
            patterns.push(format!("var(\"{v}\""));
            patterns.push(format!("var_os(\"{v}\""));
        }
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut bad = vec![];
        let mut stack = vec![src.clone()];
        while let Some(dir) = stack.pop() {
            for e in std::fs::read_dir(&dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                    continue;
                }
                if p.extension().is_none_or(|x| x != "rs") {
                    continue;
                }
                let rel = p.strip_prefix(&src).unwrap().to_string_lossy().replace('\\', "/");
                if rel == "user_dirs.rs" {
                    continue;
                }
                let text = std::fs::read_to_string(&p).unwrap();
                for (i, line) in text.lines().enumerate() {
                    for pat in patterns.iter().map(String::as_str) {
                        // Not user_dirs:: itself, nor its folder_var("...").
                        let hit = line.match_indices(pat).any(|(at, _)| !line[..at].ends_with('_'));
                        if hit && !ALLOWED.iter().any(|(f, what, _)| *f == rel && *what == pat) {
                            bad.push(format!("{rel}:{}: {}", i + 1, line.trim()));
                        }
                    }
                }
            }
        }
        assert!(bad.is_empty(), "find the user's folders through user_dirs.rs, so tests get their own:\n{}", bad.join("\n"));
    }
}
