//! The log files: what was heard and done, one file per session in `%LOCALAPPDATA%\Panoram\logs`
//! (the same folder as config.json on macOS and Linux), to see afterwards why a command was slow or
//! didn't happen. They stay on this computer. Files older than [`KEEP_DAYS`] go, and the oldest go
//! first once all of them pass [`MAX_TOTAL`].
//!
//! A log leaves the computer only when the user presses "Send log" in settings, or, for a developer's
//! own copy, when `dev_upload_logs` is set by hand in config.json (no setting in the window).

use chrono::Local;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

const KEEP_DAYS: u64 = 30;
const MAX_TOTAL: u64 = 100 * 1024 * 1024;
/// The most of one log sent at once (its end, the part that matters after a problem).
pub const MAX_SEND: usize = 1_000_000;

/// The file being written to, once there is one.
static CURRENT: Mutex<Option<PathBuf>> = Mutex::new(None);

pub fn dir() -> PathBuf {
    // Tests log to a folder of their own, never into the person's real logs.
    if cfg!(test) {
        return std::env::temp_dir().join("panoram-test-logs");
    }
    crate::config::config_path().with_file_name("logs")
}

/// Starts a new log file for a new session (reusing the current one if nothing was written to it
/// yet), and clears out old ones.
pub fn new_session() {
    let Ok(mut cur) = CURRENT.lock() else { return };
    if cur.as_ref().is_some_and(|p| std::fs::metadata(p).map(|m| m.len() == 0).unwrap_or(true)) {
        return;
    }
    *cur = Some(create());
    drop(cur);
    std::thread::spawn(prune);
}

fn create() -> PathBuf {
    let dir = dir();
    let _ = std::fs::create_dir_all(&dir);
    let stamp = Local::now().format("%Y-%m-%d_%H-%M-%S").to_string();
    let mut path = dir.join(format!("{stamp}.log"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{stamp}_{n}.log"));
        n += 1;
    }
    let _ = std::fs::write(&path, "");
    path
}

/// The current log file, if one was started.
pub fn current() -> Option<PathBuf> {
    CURRENT.lock().ok()?.clone()
}

/// Keys Panoram has been given this session, kept out of the log (see [`hide`]).
static SECRETS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Keeps `secret` (an API key) out of every log line from now on.
pub fn hide(secret: &str) {
    let s = secret.trim();
    if s.len() < 8 {
        return;
    }
    if let Ok(mut v) = SECRETS.lock() {
        if !v.iter().any(|x| x == s) {
            v.push(s.to_string());
        }
    }
}

/// Whether a word looks like an AI service's key: Anthropic (`sk-ant-`), OpenAI (`sk-`,
/// `sk-proj-`), OpenRouter (`sk-or-`) or Google (`AIza`), long enough not to be a word.
fn looks_like_key(word: &str) -> bool {
    let ok_chars = word.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    ok_chars && ((word.starts_with("sk-") && word.len() >= 20) || (word.starts_with("AIza") && word.len() >= 30))
}

/// `text` with every API key taken out: the ones Panoram was given, and anything shaped like one
/// (a key just pasted, or one inside an error's web address).
pub fn scrub(text: &str) -> String {
    let mut out = text.to_string();
    if let Ok(v) = SECRETS.lock() {
        for k in v.iter() {
            if out.contains(k.as_str()) {
                out = out.replace(k.as_str(), "[api key]");
            }
        }
    }
    let mut found: Vec<String> = Vec::new();
    for w in out.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_')) {
        if looks_like_key(w) && !found.iter().any(|f| f == w) {
            found.push(w.to_string());
        }
    }
    for w in found {
        out = out.replace(&w, "[api key]");
    }
    scrub_sign_ins(&out)
}

/// The names of web-address and form fields that carry a sign-in.
const SIGN_IN_FIELDS: [&str; 6] = ["access_token", "refresh_token", "id_token", "client_secret", "code_verifier", "token"];

/// Whether a word looks like a service's sign-in token: a JSON Web Token (`eyJ...` in three
/// dotted parts), Google's (`ya29.`, `1//`), GitHub's (`ghp_`, `gho_`, `github_pat_`...),
/// Slack's (`xoxb-`...), Stripe's (`sk_live_`, `rk_test_`, `whsec_`...) or Notion's (`ntn_`),
/// long enough not to be a word.
fn looks_like_token(w: &str) -> bool {
    let long = |n: usize| w.len() >= n;
    (w.starts_with("eyJ") && w.matches('.').count() == 2 && long(30))
        || ((w.starts_with("ya29.") || w.starts_with("1//")) && long(20))
        || (["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_"].iter().any(|p| w.starts_with(p)) && long(30))
        || (w.len() > 5 && w.starts_with("xox") && w.as_bytes()[4] == b'-' && long(20))
        || (["sk_live_", "sk_test_", "rk_live_", "rk_test_", "whsec_", "ntn_"].iter().any(|p| w.starts_with(p)) && long(20))
}

/// `text` with services' sign-ins taken out: tokens by their shape, whatever follows "Bearer ",
/// and the values of fields such as `access_token=` or `"refresh_token":"..."`.
fn scrub_sign_ins(text: &str) -> String {
    let in_word = |c: char| c.is_ascii_alphanumeric() || "-_.~+/=".contains(c);
    let mut found: Vec<String> = Vec::new();
    let mut add = |w: &str| {
        let w = w.trim_end_matches(['.', '=']);
        if w.len() >= 8 && !found.iter().any(|f| f == w) {
            found.push(w.to_string());
        }
    };
    let words: Vec<&str> = text.split(|c: char| !in_word(c)).filter(|w| !w.is_empty()).collect();
    for (i, w) in words.iter().enumerate() {
        let bare = w.trim_end_matches('.');
        if looks_like_token(bare) {
            add(bare);
        }
        if let Some((name, value)) = w.split_once('=') {
            if SIGN_IN_FIELDS.iter().any(|f| name.eq_ignore_ascii_case(f)) && !value.is_empty() {
                add(value);
            }
        }
        // `"access_token": "..."` (JSON) or `Bearer ...`: the value is the next word. Only one
        // with a digit in it, so "bearer of news" or "token refreshed" stay.
        let field = SIGN_IN_FIELDS.iter().any(|f| f.contains('_') && w.eq_ignore_ascii_case(f));
        if field || w.eq_ignore_ascii_case("bearer") {
            if let Some(next) = words.get(i + 1).filter(|n| n.chars().any(|c| c.is_ascii_digit())) {
                add(next);
            }
        }
    }
    let mut out = text.to_string();
    for w in found {
        out = out.replace(&w, "[sign-in]");
    }
    out
}

/// Tags whose lines are what was said: what Pano heard and what it said back (ui_state.rs).
const SPEECH: &[&str] = &["heard", "said"];

/// A line as it may be kept, given whether the terms are agreed (consent before collection,
/// owner's rule): before them, nothing said is kept. What was heard and Pano's replies (which can
/// repeat it) aren't written at all, and words in quotes in any other line ("couldn't speak
/// \"...\"", "Heard a clear no: \"...\"") become [speech]. Steps, timings and errors stay, for
/// finding faults.
fn kept(tag: &str, text: &str, agreed: bool) -> Option<String> {
    if agreed {
        return Some(text.to_string());
    }
    if SPEECH.contains(&tag) {
        return None;
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        let Some((at, open)) = rest.char_indices().find(|(_, c)| matches!(c, '"' | '\u{201c}')) else { break };
        let close = if open == '"' { '"' } else { '\u{201d}' };
        let after = &rest[at + open.len_utf8()..];
        let Some(end) = after.find(close) else { break };
        out.push_str(&rest[..at]);
        out.push_str("[speech]");
        rest = &after[end + close.len_utf8()..];
    }
    out.push_str(rest);
    Some(out)
}

#[cfg(test)]
thread_local! {
    /// A test's own answer to "are the terms agreed?", on its thread only, whatever other tests
    /// set in the shared agreement state.
    static AGREED_FOR_TEST: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Whether the terms are agreed (agreement.rs), or a test's own answer on its thread.
fn agreed() -> bool {
    #[cfg(test)]
    if let Some(a) = AGREED_FOR_TEST.with(|c| c.get()) {
        return a;
    }
    crate::agreement::accepted()
}

/// Adds one line: local time to the millisecond, a short tag, the text (API keys taken out).
/// Before the terms are agreed, nothing said is kept ([`kept`]).
pub fn append(tag: &str, text: &str) {
    let Some(text) = kept(tag, text, agreed()) else { return };
    // The one redaction step (redact.rs): keys, sign-ins, card numbers, codes and passwords out.
    let text = &crate::redact::text(&text);
    let Ok(mut cur) = CURRENT.lock() else { return };
    let path = cur.get_or_insert_with(create).clone();
    drop(cur);
    let time = Local::now().format("%H:%M:%S%.3f");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{time}  {tag:5}  {text}");
    }
}

/// Deletes logs older than [`KEEP_DAYS`], then the oldest until the rest fit in [`MAX_TOTAL`].
fn prune() {
    // Before 0.3.1 there was one log, overwritten every session.
    if !cfg!(test) {
        let _ = std::fs::remove_file(crate::config::config_path().with_file_name("panoram.log"));
    }
    let Ok(entries) = std::fs::read_dir(dir()) else { return };
    let current = current();
    let mut files: Vec<(PathBuf, SystemTime, u64)> = entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "log"))
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((e.path(), m.modified().ok()?, m.len()))
        })
        .collect();
    // Newest first.
    files.sort_by(|a, b| b.1.cmp(&a.1));
    let cutoff = SystemTime::now() - Duration::from_secs(KEEP_DAYS * 24 * 3600);
    let mut total = 0u64;
    for (path, modified, len) in files {
        if Some(&path) == current.as_ref() {
            total += len;
            continue;
        }
        total += len;
        if modified < cutoff || total > MAX_TOTAL {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// The text to send from `path`, from byte `from` on: at most [`MAX_SEND`] bytes (the newest),
/// with the API keys taken out. Also returns the file's length, the `from` for next time.
pub fn read_from(path: &PathBuf, from: u64, keys: &[String]) -> Option<(String, u64)> {
    let bytes = std::fs::read(path).ok()?;
    let len = bytes.len() as u64;
    let start = (from.min(len) as usize).max(bytes.len().saturating_sub(MAX_SEND));
    let mut text = scrub(&String::from_utf8_lossy(&bytes[start..]));
    for k in keys.iter().filter(|k| k.len() >= 8) {
        text = text.replace(k.as_str(), "[api key]");
    }
    Some((text, len))
}

/// The log's file name (its start time), which ties together the parts of one session.
pub fn file_name(path: &std::path::Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Sends the current log, for "Send log". Blocks: call it off the UI thread.
pub fn send_current(install_id: &str, keys: &[String]) -> anyhow::Result<()> {
    // Only this session's log goes, and only once the terms are agreed: a log from before them
    // (an older version's, or an earlier session's) is never sent.
    if !agreed() {
        anyhow::bail!("the terms aren't agreed yet");
    }
    let path = current().ok_or_else(|| anyhow::anyhow!("nothing logged yet"))?;
    let (body, _) = read_from(&path, 0, keys).ok_or_else(|| anyhow::anyhow!("couldn't read the log"))?;
    if body.trim().is_empty() {
        anyhow::bail!("nothing logged yet");
    }
    // Device details (part C) at the top of a sent log.
    let device = crate::device::report();
    let body = if device.is_empty() { body } else { format!("{device}\n\n{body}") };
    crate::telemetry::upload_log(install_id, &file_name(&path), 0, "sent", &body)
}

/// For a developer's own copy (`dev_upload_logs` in config.json): every 30 seconds, uploads what
/// was added to the log since the last upload.
pub fn start_dev_upload(install_id: String, keys: Vec<String>) {
    let _ = std::thread::Builder::new().name("log-upload".into()).spawn(move || {
        let mut sent: Option<(PathBuf, u64, i32)> = None;
        loop {
            std::thread::sleep(Duration::from_secs(30));
            let Some(path) = current() else { continue };
            let (from, part) = match &sent {
                Some((p, n, part)) if *p == path => (*n, *part + 1),
                _ => (0, 0),
            };
            let Some((body, len)) = read_from(&path, from, &keys) else { continue };
            if body.trim().is_empty() {
                continue;
            }
            if crate::telemetry::upload_log(&install_id, &file_name(&path), part, "dev", &body).is_ok() {
                sent = Some((path, len, part));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    /// Before the terms nothing said reaches the log: not what was heard, not Pano's replies, not
    /// words quoted in an event. After them, as before.
    #[test]
    fn nothing_said_before_the_terms_is_kept() {
        use super::kept;
        assert_eq!(kept("heard", "qx zz", false), None);
        assert_eq!(kept("said", "Happy to help with qx once an AI is connected.", false), None);
        assert_eq!(kept("event", "Heard a clear no to the terms: \"qx zz\". Closing Panoram.", false).as_deref(), Some("Heard a clear no to the terms: [speech]. Closing Panoram."));
        assert_eq!(kept("voice", "couldn't speak \u{201c}qx\u{201d}: no device", false).as_deref(), Some("couldn't speak [speech]: no device"));
        assert_eq!(kept("event", "setup: step key reached, 3 ms", false).as_deref(), Some("setup: step key reached, 3 ms"));
        assert_eq!(kept("heard", "qx zz", true).as_deref(), Some("qx zz"));
        // The whole path, with the terms not agreed on this thread whatever other tests set:
        // speech never reaches the file, and no log goes out through "Send log".
        super::AGREED_FOR_TEST.with(|c| c.set(Some(false)));
        super::append("event", "pre-terms check starts");
        super::append("heard", "qxpretermsmarker");
        super::append("event", "Heard \"qxpretermsmarker2\"");
        let text = std::fs::read_to_string(super::current().expect("a log file")).unwrap();
        assert!(text.contains("Heard [speech]") && !text.contains("qxpretermsmarker"), "{text}");
        let sent = super::send_current("test", &[]);
        assert!(sent.as_ref().is_err_and(|e| e.to_string().contains("terms")), "{sent:?}");
        super::AGREED_FOR_TEST.with(|c| c.set(None));
    }

    #[test]
    fn keeps_keys_out_of_the_log() {
        super::hide("my-custom-key-12345");
        let t = super::scrub("tried my-custom-key-12345 then sk-ant-api03-abcdefghijklmnop and https://x/v1beta/models?key=AIzaSyA1234567890abcdefghijklmnopq failed");
        assert!(!t.contains("my-custom-key") && !t.contains("sk-ant") && !t.contains("AIza"), "{t}");
        assert_eq!(t.matches("[api key]").count(), 3);
        // Ordinary words and short dashed names stay.
        assert_eq!(super::scrub("Ask Pano to open sk-learn docs"), "Ask Pano to open sk-learn docs");
    }

    #[test]
    fn keeps_sign_ins_out_of_the_log() {
        let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U";
        let text = format!(
            "GET https://x.example/cb?code=abc&access_token=ya29.a0AfH6SMBx1234567890abcdef&state=1 \
             Authorization: Bearer opaque-token-value-123 {{\"refresh_token\": \"1//0gLongRefreshToken1234\"}} \
             {jwt} ghp_abcdefghijklmnopqrstuvwxyz0123456789 xoxb-1234567890-abcdefghij sk_live_51Habcdefghijklmnop"
        );
        let t = super::scrub(&text);
        for secret in ["ya29.", "opaque-token-value", "1//0gLong", "eyJhbGci", "ghp_", "xoxb-", "sk_live_"] {
            assert!(!t.contains(secret), "{secret} left in: {t}");
        }
        assert!(t.contains("code=abc") && t.contains("state=1"), "{t}");
        // Ordinary words stay.
        let plain = "the token refreshed fine. Open eyJ docs and the ghp_ page; bearer of news.";
        assert_eq!(super::scrub(plain), plain);
    }

    #[test]
    fn sends_only_new_text_without_keys() {
        let path = std::env::temp_dir().join(format!("panoram-log-test-{}.log", std::process::id()));
        std::fs::write(&path, "first line\nkey sk-ant-abcdefgh123 used\n").unwrap();
        let keys = vec!["sk-ant-abcdefgh123".to_string()];
        let (all, len) = super::read_from(&path, 0, &keys).unwrap();
        assert_eq!(all, "first line\nkey [api key] used\n");
        std::fs::write(&path, format!("{}more\n", std::fs::read_to_string(&path).unwrap())).unwrap();
        let (rest, _) = super::read_from(&path, len, &keys).unwrap();
        assert_eq!(rest, "more\n");
        let _ = std::fs::remove_file(&path);
    }
}
