//! Reading ahead (plan V, desktop step 2 and decision V2): when the router passes a request that
//! names a data file, workbook or export, code starts the safe read-only steps at once (finding
//! the file, reading its sheets and headers) while the main model starts thinking, so its
//! `find_files` and `read_file` calls are answered from what was already read.
//!
//! Read-only and on this computer only: nothing is changed, opened for the person or sent. What
//! was read stays here until the main model asks for it with those tools, and is dropped when the
//! file changes or after [`KEEP`].

use crate::data::{self, Found, Table};
use anyhow::Result;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

/// How long what was read ahead is kept.
const KEEP: Duration = Duration::from_secs(120);
/// At most this many names looked for per request.
const MOST: usize = 2;

struct Finds {
    query: String,
    at: Instant,
    found: Vec<Found>,
}

struct Read {
    path: PathBuf,
    sheet: Option<String>,
    stamp: (SystemTime, u64),
    at: Instant,
    table: Table,
}

static FINDS: Mutex<Vec<Finds>> = Mutex::new(Vec::new());
static READS: Mutex<Vec<Read>> = Mutex::new(Vec::new());

/// Starts reading what `request` names, in the background.
pub fn start(request: &str) {
    let names = named(request);
    if names.is_empty() {
        return;
    }
    let _ = std::thread::Builder::new().name("read ahead".into()).spawn(move || {
        for q in names {
            let found = find_files(&q, &[]);
            if let Some(f) = found.first() {
                let _ = read_table(&f.path, None);
            }
        }
    });
}

/// The data files a request names, as find_files queries: a file name with its extension, or
/// the words before "spreadsheet", "workbook", "export" and the like.
pub fn named(request: &str) -> Vec<String> {
    let lower = request.to_lowercase();
    let words: Vec<&str> = lower.split(|c: char| c.is_whitespace() || matches!(c, ',' | '"' | '\u{201c}' | '\u{201d}' | '?' | '!')).filter(|w| !w.is_empty()).collect();
    let mut out: Vec<String> = Vec::new();
    for (i, w) in words.iter().enumerate() {
        let w = w.trim_end_matches('.');
        if let Some((stem, ext)) = w.rsplit_once('.') {
            if data::DATA_EXTENSIONS.contains(&ext) && !stem.is_empty() {
                out.push(stem.replace(['_', '-'], " "));
                continue;
            }
        }
        const NOUNS: &[&str] = &["spreadsheet", "workbook", "sheet", "export", "csv", "excel", "report", "file", "list"];
        const SKIP: &[&str] = &["the", "my", "a", "an", "this", "that", "our", "new", "latest", "last", "in", "from", "to", "into", "of", "open"];
        if NOUNS.contains(&w) {
            let before: Vec<&str> = words[..i].iter().rev().take_while(|b| !SKIP.contains(b)).take(3).copied().collect();
            if !before.is_empty() {
                out.push(before.into_iter().rev().collect::<Vec<_>>().join(" "));
            }
        }
    }
    out.dedup();
    out.truncate(MOST);
    out
}

/// data::find_files, answered from what was found ahead when it's fresh.
pub fn find_files(query: &str, extensions: &[String]) -> Vec<Found> {
    let key = format!("{}|{}", query.trim().to_lowercase(), extensions.join(","));
    {
        let mut f = FINDS.lock().unwrap_or_else(|e| e.into_inner());
        f.retain(|x| x.at.elapsed() < KEEP);
        if let Some(x) = f.iter().find(|x| x.query == key) {
            if x.found.iter().all(|h| stamp(&h.path).is_some_and(|s| s.0 == h.modified)) {
                return x.found.clone();
            }
        }
    }
    let found = data::find_files(query, extensions);
    let mut f = FINDS.lock().unwrap_or_else(|e| e.into_inner());
    f.retain(|x| x.query != key);
    f.push(Finds { query: key, at: Instant::now(), found: found.clone() });
    found
}

/// data::read_table, answered from what was read ahead while the file is unchanged.
pub fn read_table(path: &Path, sheet: Option<&str>) -> Result<Table> {
    let now = stamp(path);
    {
        let mut r = READS.lock().unwrap_or_else(|e| e.into_inner());
        r.retain(|x| x.at.elapsed() < KEEP);
        if let Some(x) = r.iter().find(|x| x.path == path && (x.sheet.as_deref() == sheet || (sheet.is_none() && x.sheet.is_none())) && Some(x.stamp) == now) {
            return Ok(x.table.clone());
        }
    }
    let table = data::read_table(path, sheet)?;
    if let Some(stamp) = now {
        let mut r = READS.lock().unwrap_or_else(|e| e.into_inner());
        r.retain(|x| !(x.path == path && x.sheet.as_deref() == sheet));
        r.push(Read { path: path.to_path_buf(), sheet: sheet.map(str::to_string), stamp, at: Instant::now(), table: table.clone() });
        let extra = r.len().saturating_sub(8);
        r.drain(..extra);
    }
    Ok(table)
}

fn stamp(p: &Path) -> Option<(SystemTime, u64)> {
    let m = std::fs::metadata(p).ok()?;
    Some((m.modified().ok()?, m.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_in_requests() {
        assert_eq!(named("copy orders_2026.csv into the Budget workbook"), vec!["orders 2026", "budget"]);
        assert_eq!(named("make a pivot of the weekly sales export by region"), vec!["weekly sales"]);
        assert!(named("what's the weather").is_empty());
    }

    #[test]
    fn a_read_is_kept_until_the_file_changes() {
        let d = std::env::temp_dir().join(format!("panoram-read-ahead-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("a.csv");
        std::fs::write(&f, "A,B\n1,2\n").unwrap();
        assert_eq!(read_table(&f, None).unwrap().rows.len(), 1);
        std::fs::write(&f, "A,B\n1,2\n3,4\n").unwrap();
        assert_eq!(read_table(&f, None).unwrap().rows.len(), 2, "a changed file is read again");
        let _ = std::fs::remove_dir_all(d);
    }
}
