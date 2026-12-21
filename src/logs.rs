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
    out
}

/// Adds one line: local time to the millisecond, a short tag, the text (API keys taken out).
pub fn append(tag: &str, text: &str) {
    let text = &scrub(text);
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
