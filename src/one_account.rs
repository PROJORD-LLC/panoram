//! One Projord account across a person's computers, with nothing to ask or approve
//! (projord-accounts docs/DESIGN.md, "One account across devices").
//!
//! - **A download made while signed in** on projord.com carries a code that works once, for about
//!   ten minutes ([`downloaded_code`]). Panoram sends it with this computer's key once the terms
//!   are agreed to (nothing goes to Projord before that, gate.rs), and starts on that account: no
//!   second one is made.
//! - **A page Pano opens in the browser** ([`return_port`]): when the browser is signed in to the
//!   person's own account and this computer made one by itself, the page sends a code back here,
//!   to a port open for that minute. Only this computer's key can use it, so neither a web page
//!   nor another computer can move this one to an account.
//! - **What the old account held sealed** ([`carry`]): its connections' sign-ins and secret
//!   settings are bound to it, and only this computer can open them. They're sealed again for the
//!   account it joined, wherever that one has none of its own.

use crate::account::{api, ApiError, Method, User};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
#[cfg(any(windows, target_os = "macos", test))]
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;

/// The code's characters: digits and lowercase letters with no look-alikes (worker/join-codes.js).
fn is_code(s: &str) -> bool {
    s.len() == 16 && s.bytes().all(|b| matches!(b, b'2'..=b'9' | b'a'..=b'k' | b'm' | b'n' | b'p'..=b'z'))
}

// ───────────────────────────── The code a download came with ─────────────────────────────

/// The code in the program's own name: `Panoram-<code>.exe`, also as a browser numbers a second
/// download (`Panoram-<code> (1).exe`).
#[cfg(any(windows, test))]
fn code_in_name(exe: &Path) -> Option<String> {
    let name = exe.file_stem()?.to_str()?.strip_prefix("Panoram-")?;
    let (code, rest) = name.split_at_checked(16)?;
    let numbered = rest.is_empty() || (rest.trim_start().starts_with('(') && rest.ends_with(')'));
    (is_code(code) && numbered).then(|| code.to_string())
}

/// Windows: in the file's name.
#[cfg(windows)]
#[cfg_attr(test, allow(dead_code))]
fn read_code() -> Option<String> {
    code_in_name(&std::env::current_exe().ok()?)
}

/// macOS: an attribute of Panoram.app, which unpacking the download sets.
#[cfg(target_os = "macos")]
#[cfg_attr(test, allow(dead_code))]
fn read_code() -> Option<String> {
    attribute(&crate::updater::app_bundle()?)
}

#[cfg(target_os = "macos")]
fn attribute(path: &Path) -> Option<String> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut value = [0u8; 64];
    let n = unsafe { libc::getxattr(path.as_ptr(), c"com.projord.download-code".as_ptr(), value.as_mut_ptr().cast(), value.len(), 0, 0) };
    text_code(value.get(..usize::try_from(n).ok()?)?)
}

/// Linux: a file beside the program, which install.sh keeps in Panoram's folder.
#[cfg(all(unix, not(target_os = "macos")))]
#[cfg_attr(test, allow(dead_code))]
fn read_code() -> Option<String> {
    let beside = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.join(".download-code")));
    beside.into_iter().chain([crate::config::app_dir().join(".download-code")]).find_map(|p| text_code(&std::fs::read(p).ok()?))
}

#[cfg(unix)]
fn text_code(bytes: &[u8]) -> Option<String> {
    let code = std::str::from_utf8(bytes).ok()?.trim();
    is_code(code).then(|| code.to_string())
}

fn used_path() -> PathBuf {
    crate::config::app_dir().join("download-code-used")
}

/// The code this copy of Panoram was downloaded with, until it has been sent once.
fn downloaded_code() -> Option<String> {
    #[cfg(test)]
    let code = tests::CODE.with(|c| c.borrow().clone());
    #[cfg(not(test))]
    let code = read_code();
    code.filter(|c| std::fs::read_to_string(used_path()).map_or(true, |used| used != *c))
}

/// What sending a code did.
#[derive(Debug, PartialEq)]
pub(crate) enum Claimed {
    /// This computer has no account yet: the code's is held for its key, and is what its account
    /// step gives.
    Held,
    /// This computer's account joined the code's, and it's signed in there.
    Joined(User),
    /// No code, or no good any more: everything goes on as without one.
    No,
}

/// Sends the download's code, if there's one unsent. Not marked as sent while Projord can't be
/// reached, so it's tried again.
pub(crate) fn claim_download() -> Claimed {
    let Some(code) = downloaded_code() else { return Claimed::No };
    let (claimed, answered) = claim(&code);
    if answered {
        let _ = std::fs::write(used_path(), &code);
    }
    claimed
}

/// Sends a code, and whether Projord answered.
fn claim(code: &str) -> (Claimed, bool) {
    let before = crate::account::signed_in().map(|u| u.id);
    match crate::account::claim(code) {
        Ok(None) => (Claimed::Held, true),
        Ok(Some(user)) => {
            if before.is_some_and(|b| b != user.id) {
                crate::logs::append("account", "this computer's account joined the person's own");
                crate::connectors::in_account::sync_soon();
            }
            (Claimed::Joined(user), true)
        }
        Err(e) => {
            crate::logs::append("account", &format!("a code to join an account wasn't taken: {e}"));
            (Claimed::No, e.downcast_ref::<ApiError>().is_some_and(|a| a.status < 500))
        }
    }
}

/// At start, for a computer that already has an account: a fresh download made while signed in
/// brings it to that account. Off the main thread.
pub fn at_start() {
    let before = crate::account::signed_in().map(|u| u.id);
    if before.is_none() {
        return;
    }
    if let Claimed::Joined(user) = claim_download() {
        if before != Some(user.id.clone()) {
            crate::e2e::say_soon(joined_line(&whose(&user)));
        }
    }
}

/// Whose account it is, as Pano says it: the profile's name, else the email.
pub fn whose(user: &User) -> String {
    crate::account::profile_name().ok().flatten().filter(|n| !n.trim().is_empty()).unwrap_or_else(|| user.email.clone())
}

/// Said in setup, when the download brought the person's account.
pub fn yours_line(who: &str) -> String {
    format!("You're signed in to Projord as {who}. If that isn't you, I can use a different account.")
}

/// Said when an account this computer made has joined the person's own.
pub fn joined_line(who: &str) -> String {
    format!("This computer now uses your Projord account, {who}. Your plan and credits moved with it.")
}

// ───────────────────────────── The browser, on the person's own account ─────────────────────────────

/// How long the browser has to come back: the page's link works for a minute.
const RETURN_WAIT: Duration = Duration::from_secs(75);

/// Opens a port on this computer for the page Pano is about to open, which sends a code back when
/// the browser is on another account. `page`: where the browser goes on to. None when this
/// computer's account has an email (it's the person's own, and stays) or no port opens.
pub fn return_port(page: &str) -> Option<u16> {
    if !crate::account::signed_in()?.email.is_empty() {
        return None;
    }
    let listener = std::net::TcpListener::bind("127.0.0.1:0").ok()?;
    let port = listener.local_addr().ok()?.port();
    let page = page.to_string();
    std::thread::Builder::new().name("account-return".into()).spawn(move || wait_for_browser(&listener, &page, RETURN_WAIT)).ok()?;
    Some(port)
}

/// Waits for the browser, joins the account it's on, and sends the browser to the page. At the
/// time limit a connection of Panoram's own ends the wait; finishing first ends that timer.
fn wait_for_browser(listener: &std::net::TcpListener, page: &str, wait: Duration) {
    let Ok(address) = listener.local_addr() else { return };
    let started = std::time::Instant::now();
    let (_finished, limit) = std::sync::mpsc::channel::<()>();
    let _ = std::thread::Builder::new().name("account-return-limit".into()).spawn(move || {
        if let Err(std::sync::mpsc::RecvTimeoutError::Timeout) = limit.recv_timeout(wait) {
            let _ = std::net::TcpStream::connect(address);
        }
    });
    while let Ok((mut stream, _)) = listener.accept() {
        if started.elapsed() >= wait {
            return;
        }
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let mut line = String::new();
        let _ = BufReader::new(&stream).read_line(&mut line);
        let Some(code) = returned_code(&line) else {
            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            continue;
        };
        let (claimed, _) = claim(&code);
        // Joined or not, the browser goes on to the page, on its own sign-in.
        let _ = write!(stream, "HTTP/1.1 302 Found\r\nLocation: {page}\r\nCache-Control: no-store\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        drop(stream);
        if let Claimed::Joined(user) = claimed {
            crate::e2e::say_soon(joined_line(&whose(&user)));
        }
        return;
    }
}

/// The code in the browser's request line, `GET /joined?code=... HTTP/1.1`.
fn returned_code(line: &str) -> Option<String> {
    let code = line.strip_prefix("GET /joined?code=")?.split([' ', '&']).next()?;
    is_code(code).then(|| code.to_string())
}

// ───────────────────────────── What the old account held sealed ─────────────────────────────

/// Accounts this computer was on before, whose sealed records may still have to move.
#[derive(Serialize, Deserialize, Default)]
struct Before {
    accounts: Vec<String>,
}

fn before_path() -> PathBuf {
    crate::config::app_dir().join("accounts-before.json")
}

fn load_before() -> Before {
    std::fs::read_to_string(before_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save_before(b: &Before) {
    if b.accounts.is_empty() {
        let _ = std::fs::remove_file(before_path());
    } else if let Ok(t) = serde_json::to_string(b) {
        let _ = std::fs::write(before_path(), t);
    }
}

/// Called when this computer signs in (account.rs `keep`): an account it leaves, and holds the key
/// of, is noted for [`carry`].
pub fn signed_in_as(account: &str, last: Option<&str>) {
    let Some(last) = last.filter(|l| *l != account && crate::e2e::has_key(l)) else { return };
    let mut b = load_before();
    if !b.accounts.iter().any(|a| a == last) {
        b.accounts.push(last.to_string());
        save_before(&b);
    }
}

/// Seals what the joined accounts held for the account signed in now. Called before the account's
/// connections are read (in_account.rs `sync`), so it's tried again until it's done. An account
/// that was only left, not joined, isn't in Projord's answer and is dropped here.
pub fn carry(account: &str) -> Result<()> {
    let mut before = load_before();
    if before.accounts.is_empty() {
        return Ok(());
    }
    let Some(waiting) = api(Method::Get, "/api/joined/sealed", None).json()? else { return Ok(()) };
    let waiting = waiting["accounts"].as_array().cloned().unwrap_or_default();
    for old in before.accounts.clone() {
        if let Some(held) = waiting.iter().find(|a| a["account_id"].as_str() == Some(old.as_str())) {
            let Some(old_key) = crate::e2e::device_key(&old, held["key_id"].as_str().unwrap_or_default()) else { continue };
            // The key of the account it joined: asked of the person's other devices when it's there.
            let Some(key) = crate::e2e::ensure_key(account)? else { return Ok(()) };
            let moved = move_records(held, (&old, &old_key), (account, &key))?;
            api(Method::Post, "/api/joined/sealed/done", Some(&json!({ "account_id": old }))).json()?;
            crate::e2e::drop_key(&old);
            crate::logs::append("account", &format!("{moved} sealed records moved from this computer's old account"));
        }
        before.accounts.retain(|a| *a != old);
        save_before(&before);
    }
    Ok(())
}

fn move_records(held: &Value, (old, old_key): (&str, &[u8; 32]), (account, key): (&str, &[u8; 32])) -> Result<usize> {
    let listed = api(Method::Get, "/api/connections", None).json()?.unwrap_or_default();
    // One the other account has, and that works, stays as it is.
    let has = |id: &str| listed["connections"].as_array().into_iter().flatten().any(|c| c["id"].as_str() == Some(id) && c["needs_sign_in"].as_bool() != Some(true));
    let mut moved = 0;
    for r in held["records"].as_array().into_iter().flatten() {
        let (Some(kind), Some(sealed)) = (r["kind"].as_str(), r["ciphertext"].as_str()) else { continue };
        // Sealed with a key from before the last: nobody can open it.
        let Ok(value) = crate::e2e::open_record(old_key, old, kind, sealed) else { continue };
        let ciphertext = crate::e2e::seal_record(key, account, kind, &value)?;
        let key_id = crate::e2e::key_id(key);
        if let Some(id) = kind.strip_prefix("connection.") {
            let Some(c) = held["connections"].as_array().into_iter().flatten().find(|c| c["id"].as_str() == Some(id)) else { continue };
            if has(id) {
                continue;
            }
            let body = json!({
                "kind": c["kind"], "id": id, "name": c["name"], "url": c["url"], "checked": c["checked"],
                "sealed": { "ciphertext": ciphertext, "key_id": key_id },
            });
            api(Method::Post, "/api/connections/save", Some(&body)).json()?;
        } else if kind.starts_with("ai_key.") {
            // People's own AI keys aren't used any more (in_account.rs).
            continue;
        } else {
            let body = json!({ "kind": kind, "ciphertext": ciphertext, "key_id": key_id, "version": 0 });
            match api(Method::Post, "/api/e2e/records/put", Some(&body)).json() {
                Ok(_) => {}
                // The other account has its own.
                Err(e) if e.downcast_ref::<ApiError>().is_some_and(|a| a.code == "changed") => continue,
                Err(e) => return Err(e),
            }
        }
        moved += 1;
    }
    Ok(moved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::fake;
    use std::cell::RefCell;

    thread_local! {
        /// The code this copy came with, in tests.
        pub(super) static CODE: RefCell<Option<String>> = const { RefCell::new(None) };
    }
    const GOOD: &str = "abcdefghijk23456";

    #[test]
    fn finds_the_code_in_a_downloaded_name_only() {
        for name in ["Panoram-abcdefghijk23456.exe", "Panoram-abcdefghijk23456 (1).exe", "Panoram-abcdefghijk23456(2).exe"] {
            assert_eq!(code_in_name(Path::new(name)).as_deref(), Some(GOOD), "{name}");
        }
        for name in ["Panoram.exe", "Panoram (1).exe", "Panoram-update.exe", "Panoram-abcdefghijk23456x.exe", "Panoram-ABCDEFGHIJK23456.exe", "Panoram-éééééééé.exe"] {
            assert_eq!(code_in_name(Path::new(name)), None, "{name}");
        }
    }

    #[test]
    fn takes_a_code_only_from_the_browsers_own_request() {
        assert_eq!(returned_code("GET /joined?code=abcdefghijk23456 HTTP/1.1\r\n").as_deref(), Some(GOOD));
        for line in ["GET /favicon.ico HTTP/1.1", "POST /joined?code=abcdefghijk23456 HTTP/1.1", "GET /joined?code=../x HTTP/1.1", ""] {
            assert_eq!(returned_code(line), None, "{line}");
        }
    }

    /// macOS: unpacking a zip as the download server makes one gives the app its attribute, and
    /// the app's signature still holds.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_mac_download_carries_its_code() {
        let run = |cmd: &str, args: &[&str]| {
            let out = crate::child::command(cmd).args(args).output().unwrap();
            assert!(out.status.success(), "{cmd} {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        let dir = std::env::temp_dir().join(format!("panoram-code-{}", std::process::id()));
        let app = dir.join("in/Panoram.app");
        std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        std::fs::copy("/usr/bin/true", app.join("Contents/MacOS/Panoram")).unwrap();
        std::fs::write(app.join("Contents/Info.plist"), "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>CFBundleExecutable</key><string>Panoram</string><key>CFBundleIdentifier</key><string>com.projord.test</string></dict></plist>").unwrap();
        let s = |p: &Path| p.to_string_lossy().into_owned();
        run("codesign", &["--force", "--sign", "-", &s(&app)]);
        let zip = dir.join("Panoram.zip");
        run("ditto", &["-c", "-k", "--keepParent", &s(&app), &s(&zip)]);
        let made = add_attribute(&std::fs::read(&zip).unwrap(), &apple_double(GOOD));
        std::fs::write(&zip, made).unwrap();
        run("ditto", &["-x", "-k", &s(&zip), &s(&dir.join("ditto"))]);
        // What a double-click on the zip runs; -W waits for it to finish.
        run("open", &["-W", "-a", "Archive Utility", &s(&zip)]);
        for (how, out) in [("ditto", dir.join("ditto/Panoram.app")), ("Archive Utility", dir.join("Panoram.app"))] {
            assert_eq!(attribute(&out).as_deref(), Some(GOOD), "{how}");
            run("codesign", &["--verify", "--deep", "--strict", &s(&out)]);
            // Moved to Applications, as people do.
            let moved = dir.join(format!("moved {how}.app"));
            run("mv", &[&s(&out), &s(&moved)]);
            assert_eq!(attribute(&moved).as_deref(), Some(GOOD), "{how}, moved");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// As worker/download.js `appleDouble` lays it out.
    #[cfg(target_os = "macos")]
    fn apple_double(value: &str) -> Vec<u8> {
        let name = b"com.projord.download-code\0";
        let start = 120 + ((11 + name.len() + 3) & !3);
        let total = start + value.len();
        let mut d = vec![0u8; total];
        let mut put = |at: usize, b: &[u8]| d[at..at + b.len()].copy_from_slice(b);
        let n = |v: usize| (v as u32).to_be_bytes();
        put(0, &0x0005_1607u32.to_be_bytes());
        put(4, &0x0002_0000u32.to_be_bytes());
        put(8, b"Mac OS X        ");
        put(24, &2u16.to_be_bytes());
        for (i, v) in [9, 50, total - 50, 2, total, 0].into_iter().enumerate() {
            put(26 + 4 * i, &n(v));
        }
        put(84, b"ATTR");
        put(92, &n(total));
        put(96, &n(start));
        put(100, &n(value.len()));
        put(118, &1u16.to_be_bytes());
        put(120, &n(start));
        put(124, &n(value.len()));
        put(130, &[name.len() as u8]);
        put(131, name);
        put(start, value.as_bytes());
        d
    }

    /// As worker/download.js `zipWith` adds the file.
    #[cfg(target_os = "macos")]
    fn add_attribute(zip: &[u8], data: &[u8]) -> Vec<u8> {
        let end = zip.windows(4).rposition(|w| w == b"PK\x05\x06").unwrap();
        let u32_at = |i: usize| u32::from_le_bytes(zip[i..i + 4].try_into().unwrap());
        let (count, dir_size, dir_at) = (u16::from_le_bytes([zip[end + 10], zip[end + 11]]) + 1, u32_at(end + 12), u32_at(end + 16));
        let name = b"__MACOSX/._Panoram.app";
        let mut crc = flate2::Crc::new();
        crc.update(data);
        let size = (data.len() as u32).to_le_bytes();
        let shared: Vec<u8> = [&[20u8, 0, 0, 0, 0, 0, 0, 0, 0x21, 0][..], &crc.sum().to_le_bytes(), &size, &size, &(name.len() as u16).to_le_bytes()].concat();
        let local = [b"PK\x03\x04", &shared[..], &[0, 0], name, data].concat();
        let listed = [b"PK\x01\x02", &[20u8, 3][..], &shared, &[0; 8], &(0o100644u32 << 16).to_le_bytes(), &dir_at.to_le_bytes(), name].concat();
        let mut last = zip[end..].to_vec();
        last[8..10].copy_from_slice(&count.to_le_bytes());
        last[10..12].copy_from_slice(&count.to_le_bytes());
        last[12..16].copy_from_slice(&(dir_size + listed.len() as u32).to_le_bytes());
        last[16..20].copy_from_slice(&(dir_at + local.len() as u32).to_le_bytes());
        [&zip[..dir_at as usize], &local, &zip[dir_at as usize..end], &listed, &last].concat()
    }

    fn with_code<T>(code: Option<&str>, f: impl FnOnce() -> T) -> T {
        CODE.with(|c| *c.borrow_mut() = code.map(str::to_string));
        let _ = std::fs::remove_file(used_path());
        let out = f();
        CODE.with(|c| *c.borrow_mut() = None);
        let _ = std::fs::remove_file(used_path());
        out
    }

    #[test]
    fn a_code_is_sent_once_and_again_only_when_projord_was_unreachable() {
        let _one = crate::account::TEST_TURN.lock().unwrap_or_else(|e| e.into_inner());
        with_code(Some(GOOD), || {
            fake::set(|path, _| {
                assert_eq!(path, "/api/computer/claim");
                Err(fake::error(503, "unavailable", "Later.", None))
            });
            assert_eq!(claim_download(), Claimed::No);
            fake::set(|_, body| {
                assert_eq!(body["code"], GOOD);
                Ok((200, json!({ "held": true })))
            });
            assert_eq!(claim_download(), Claimed::Held);
            assert_eq!(claim_download(), Claimed::No, "once");
            assert_eq!(fake::calls().len(), 1);
            fake::clear();
        });
    }

    #[test]
    fn what_was_sealed_for_the_old_account_opens_under_the_new_one() {
        let (old_key, key) = ([1u8; 32], [2u8; 32]);
        let kind = "connection.notion";
        let sealed = crate::e2e::seal_record(&old_key, "old", kind, &json!({ "access": "x" })).unwrap();
        assert!(crate::e2e::open_record(&key, "new", kind, &sealed).is_err());
        let value = crate::e2e::open_record(&old_key, "old", kind, &sealed).unwrap();
        let again = crate::e2e::seal_record(&key, "new", kind, &value).unwrap();
        assert_eq!(crate::e2e::open_record(&key, "new", kind, &again).unwrap()["access"], "x");
    }

    #[test]
    fn the_browser_comes_back_with_a_code_and_goes_on_to_its_page() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = listener.local_addr().unwrap();
        let browser = std::thread::spawn(move || {
            let ask = |line: &str| {
                let mut s = std::net::TcpStream::connect(at).unwrap();
                write!(s, "{line}\r\n\r\n").unwrap();
                let mut first = String::new();
                let mut r = BufReader::new(&s);
                r.read_line(&mut first).unwrap();
                let mut second = String::new();
                r.read_line(&mut second).unwrap();
                first + &second
            };
            (ask("GET /favicon.ico HTTP/1.1"), ask("GET /joined?code=abcdefghijk23456 HTTP/1.1"))
        });
        fake::set(|_, _| Err(fake::error(404, "code_expired", "Gone.", None)));
        wait_for_browser(&listener, "https://accounts.projord.com/plans", Duration::from_secs(20));
        fake::clear();
        let (other, back) = browser.join().unwrap();
        assert!(other.contains("404"));
        assert!(back.contains("302") && back.contains("Location: https://accounts.projord.com/plans"), "{back}");
    }
}
