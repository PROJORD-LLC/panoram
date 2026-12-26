//! Secrets in the system's credential store: Windows Credential Manager, the macOS Keychain, the
//! Secret Service on Linux.
//!
//! Kept here: the Projord sign-in (`projord-account`, account.rs), connectors' sign-ins
//! (`connector-<id>-<n>`, connectors/oauth.rs), the person's own AI keys (one entry per service,
//! `api-key-<service>`), and the key the voice print is locked with (`voiceprint-key`). Each is
//! read from the store at most once a session and kept in memory after that.
//!
//! Some Linux setups have no Secret Service running. Then [`available`] is false for the session,
//! one line says so in the log, and callers fall back (keys.rs keeps AI keys in config.json as
//! before; the voice print isn't kept).
//!
//! Tests use an in-memory store of their own (per test thread), never the real one.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

/// The credential store's service name: "Panoram", or the local test copy's own name
/// (local_servers.rs), so that copy never reads or writes the installed Panoram's entries.
#[cfg(not(feature = "local-servers"))]
#[cfg_attr(test, allow(dead_code))]
const SERVICE: &str = "Panoram";
#[cfg(feature = "local-servers")]
#[cfg_attr(test, allow(dead_code))]
const SERVICE: &str = crate::local_servers::APP_NAME;

/// The store couldn't be used.
#[derive(Debug, Clone)]
pub struct Unavailable(pub String);

impl std::fmt::Display for Unavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the credential store isn't available ({})", self.0)
    }
}

impl std::error::Error for Unavailable {}

// ---------------------------------------------------------------------------------------------
// The store itself: the real one, or the tests' own.

#[cfg(not(test))]
mod store {
    use super::{Unavailable, SERVICE};

    fn entry(name: &str) -> Result<keyring::Entry, Unavailable> {
        keyring::Entry::new(SERVICE, name).map_err(|e| Unavailable(e.to_string()))
    }

    pub fn get(name: &str) -> Result<Option<String>, Unavailable> {
        match entry(name)?.get_password() {
            Ok(v) => Ok(Some(v)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(Unavailable(e.to_string())),
        }
    }

    pub fn set(name: &str, value: &str) -> Result<(), Unavailable> {
        entry(name)?.set_password(value).map_err(|e| Unavailable(e.to_string()))
    }

    pub fn delete(name: &str) -> Result<(), Unavailable> {
        match entry(name)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(Unavailable(e.to_string())),
        }
    }
}

#[cfg(test)]
pub mod store {
    //! The tests' store: in memory, one per test thread, and can be made unavailable.
    use super::Unavailable;
    use std::cell::RefCell;
    use std::collections::HashMap;

    thread_local! {
        static MOCK: RefCell<(bool, HashMap<String, String>)> = RefCell::new((true, HashMap::new()));
    }

    /// Makes this thread's store reachable or not (some Linux setups have none).
    pub fn set_available(on: bool) {
        MOCK.with(|m| m.borrow_mut().0 = on);
        super::reset_session();
    }

    /// What's in this thread's store, as the next session would find it.
    pub fn peek(name: &str) -> Option<String> {
        MOCK.with(|m| m.borrow().1.get(name).cloned())
    }

    fn up() -> Result<(), Unavailable> {
        if MOCK.with(|m| m.borrow().0) {
            Ok(())
        } else {
            Err(Unavailable("no Secret Service".into()))
        }
    }

    pub fn get(name: &str) -> Result<Option<String>, Unavailable> {
        up()?;
        Ok(peek(name))
    }

    pub fn set(name: &str, value: &str) -> Result<(), Unavailable> {
        up()?;
        MOCK.with(|m| m.borrow_mut().1.insert(name.to_string(), value.to_string()));
        Ok(())
    }

    pub fn delete(name: &str) -> Result<(), Unavailable> {
        up()?;
        MOCK.with(|m| m.borrow_mut().1.remove(name));
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------
// The session's memory of it

/// What's been read or written this session (None: no entry). Per test thread in tests.
#[cfg(not(test))]
fn with_cache<R>(f: impl FnOnce(&mut HashMap<String, Option<String>>) -> R) -> R {
    static CACHE: std::sync::Mutex<Option<HashMap<String, Option<String>>>> = std::sync::Mutex::new(None);
    let mut g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(HashMap::new))
}

#[cfg(test)]
fn with_cache<R>(f: impl FnOnce(&mut HashMap<String, Option<String>>) -> R) -> R {
    thread_local! {
        static CACHE: std::cell::RefCell<HashMap<String, Option<String>>> = std::cell::RefCell::new(HashMap::new());
    }
    CACHE.with(|c| f(&mut c.borrow_mut()))
}

/// Seen unavailable this session: not tried again until Panoram restarts.
#[cfg(not(test))]
fn down_flag() -> &'static AtomicBool {
    static DOWN: AtomicBool = AtomicBool::new(false);
    &DOWN
}

#[cfg(test)]
fn down_flag() -> &'static AtomicBool {
    thread_local! {
        static DOWN: &'static AtomicBool = Box::leak(Box::new(AtomicBool::new(false)));
    }
    DOWN.with(|d| *d)
}

/// Forgets what this session read (tests: a new session).
#[cfg(test)]
pub fn reset_session() {
    with_cache(|c| c.clear());
    down_flag().store(false, Ordering::Relaxed);
}

fn went_down(e: &Unavailable) {
    if !down_flag().swap(true, Ordering::Relaxed) {
        note(&format!("{e}: sign-ins and keys can't be kept in it this session"));
    }
}

fn note(text: &str) {
    if cfg!(test) {
        return;
    }
    crate::logs::append("vault", text);
}

/// Whether the credential store works this session. Cheap after the first call.
pub fn available() -> bool {
    if down_flag().load(Ordering::Relaxed) {
        return false;
    }
    // Reading an entry that may not exist is the cheapest real check.
    get("panoram-probe").is_ok()
}

/// The secret named `name`: Ok(None) if there's none. Read from the store once a session.
pub fn get(name: &str) -> Result<Option<String>, Unavailable> {
    if let Some(v) = with_cache(|c| c.get(name).cloned()) {
        return Ok(v);
    }
    if down_flag().load(Ordering::Relaxed) {
        return Err(Unavailable("not reachable this session".into()));
    }
    match store::get(name) {
        Ok(v) => {
            with_cache(|c| c.insert(name.to_string(), v.clone()));
            Ok(v)
        }
        Err(e) => {
            went_down(&e);
            Err(e)
        }
    }
}

/// Keeps `value` under `name`, then reads it back from the store to make sure it's there.
pub fn set(name: &str, value: &str) -> Result<(), Unavailable> {
    if with_cache(|c| c.get(name).is_some_and(|v| v.as_deref() == Some(value))) {
        return Ok(());
    }
    if down_flag().load(Ordering::Relaxed) {
        return Err(Unavailable("not reachable this session".into()));
    }
    let checked = store::set(name, value).and_then(|_| store::get(name));
    match checked {
        Ok(Some(v)) if v == value => {
            with_cache(|c| c.insert(name.to_string(), Some(v)));
            Ok(())
        }
        Ok(_) => {
            with_cache(|c| c.remove(name));
            Err(Unavailable("it didn't read back the same".into()))
        }
        Err(e) => {
            with_cache(|c| c.remove(name));
            went_down(&e);
            Err(e)
        }
    }
}

/// Deletes `name` from the store (fine if it isn't there).
pub fn delete(name: &str) -> Result<(), Unavailable> {
    if with_cache(|c| matches!(c.get(name), Some(None))) {
        return Ok(());
    }
    if down_flag().load(Ordering::Relaxed) {
        return Err(Unavailable("not reachable this session".into()));
    }
    match store::delete(name) {
        Ok(()) => {
            with_cache(|c| c.insert(name.to_string(), None));
            Ok(())
        }
        Err(e) => {
            went_down(&e);
            Err(e)
        }
    }
}
