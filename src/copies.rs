//! Moving heavy data between files and folders (plan V, desktop step 3): the AI plans which files
//! go where once; code copies them with the system's own copy, several at a time, shows the
//! progress bar (transfers.rs), checks that each file arrived whole (its size, and a SHA-256 of
//! both sides when asked), picks up after an interruption by skipping files already there whole,
//! and reports what moved and what didn't.
//!
//! A move removes each source only after its copy checked out. Moving (which removes the
//! sources) and replacing files already at the destination ask through the door first, with how
//! many files (door.rs `files`).

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;

pub const PLAN_TOOL: &str = "files_plan";
pub const APPLY_TOOL: &str = "files_apply";
pub const TOOL_NAMES: &[&str] = &[PLAN_TOOL, APPLY_TOOL];

/// Until the open model writes these tools' descriptions (descriptions.rs), they go with this
/// mark: descriptions steer the model, so they aren't written here.
pub const UNWRITTEN: &str = "(description not written yet)";

/// How many files are copied at once.
const AT_ONCE: usize = 4;

/// The previewed plan, its task's (lanes.rs).
static PENDING: crate::lanes::Handed<Planned> = crate::lanes::Handed::new();

/// What to move, as the AI gives it and as a saved task keeps it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FilesPlan {
    /// Files, folders (everything in them, keeping their folders), or a folder with a name
    /// pattern ("C:/Exports/*.csv").
    pub sources: Vec<String>,
    pub to: String,
    #[serde(default)]
    pub mode: Move,
    /// Compare a SHA-256 of each copy with its source, not only the size.
    #[serde(default)]
    pub checksum: bool,
    /// Replace files already at the destination that differ; otherwise they're left and reported.
    #[serde(default)]
    pub replace: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Move {
    #[default]
    Copy,
    Move,
}

/// One file to copy.
#[derive(Clone, Debug)]
struct Item {
    from: PathBuf,
    to: PathBuf,
    size: u64,
    /// Already at the destination whole: skipped (picking up after an interruption).
    there: bool,
    /// Something different is at the destination.
    clash: bool,
}

struct Planned {
    plan: FilesPlan,
    items: Vec<Item>,
}

pub fn tools() -> Vec<(&'static str, String, Value)> {
    vec![
        (PLAN_TOOL, UNWRITTEN.into(), json!({ "type": "object", "properties": {
            "sources": { "type": "array", "items": { "type": "string" } },
            "to": { "type": "string" },
            "mode": { "type": "string", "enum": ["copy", "move"] },
            "checksum": { "type": "boolean" },
            "replace": { "type": "boolean" }
        }, "required": ["sources", "to"] })),
        (APPLY_TOOL, UNWRITTEN.into(), json!({ "type": "object", "properties": {} })),
    ]
}

pub fn run_tool(name: &str, input: &Value) -> Result<crate::sheets::Outcome> {
    let text = match name {
        PLAN_TOOL => {
            let plan: FilesPlan = serde_json::from_value(input.clone()).context("the plan isn't in the expected shape")?;
            let (p, text) = prepare(plan)?;
            PENDING.put(p);
            text
        }
        APPLY_TOOL => {
            let p = PENDING.with(|p| p.map(|p| (p.plan.clone(), p.items.clone()))).context("there's no previewed plan; call files_plan first")?;
            let report = carry_out(&p.0, &p.1, &crate::door::files)?;
            let _ = PENDING.take();
            crate::saved::record(crate::saved::Step::Files(p.0.clone()));
            report.text()
        }
        _ => bail!("unknown tool {name}"),
    };
    let log = text.lines().next().map(str::to_string);
    Ok(crate::sheets::Outcome { text, log, caption: None })
}

/// Runs a saved plan again with no AI. Err when anything failed or differs.
pub fn run_saved(plan: &FilesPlan, ask: &dyn Fn(u64, u64, &str) -> Result<()>) -> Result<String> {
    let (p, _) = prepare(plan.clone())?;
    let r = carry_out(&p.plan, &p.items, ask)?;
    if !r.failed.is_empty() {
        bail!("{}", r.text());
    }
    Ok(r.text())
}

/// Lists what would be copied. Nothing is copied.
fn prepare(plan: FilesPlan) -> Result<(Planned, String)> {
    let to = PathBuf::from(&plan.to);
    if plan.sources.is_empty() {
        bail!("give the files or folders to move");
    }
    let mut items = Vec::new();
    for s in &plan.sources {
        let found = expand(s)?;
        if found.is_empty() {
            bail!("nothing matches {s}");
        }
        for (from, rel) in found {
            if plan.mode == Move::Move && crate::stop_signs::never::system_folder(&from.to_string_lossy()) {
                bail!("{} is in a system folder; Panoram never moves files out of those", from.display());
            }
            let dest = to.join(&rel);
            if dest == from {
                bail!("{} would be copied onto itself", from.display());
            }
            let size = std::fs::metadata(&from).map(|m| m.len()).with_context(|| format!("can't read {}", from.display()))?;
            let (there, clash) = match std::fs::metadata(&dest) {
                Ok(m) if m.len() == size && (!plan.checksum || same_hash(&from, &dest)) => (true, false),
                Ok(_) => (false, true),
                Err(_) => (false, false),
            };
            items.push(Item { from, to: dest, size, there, clash });
        }
    }
    let todo: Vec<&Item> = items.iter().filter(|i| !i.there).collect();
    let bytes: u64 = todo.iter().map(|i| i.size).sum();
    let clashes = items.iter().filter(|i| i.clash).count();
    let mut text = format!(
        "Preview, nothing {} yet: {} files ({}) to {} {}.",
        if plan.mode == Move::Move { "moved" } else { "copied" },
        todo.len(),
        size_text(bytes),
        if plan.mode == Move::Move { "move into" } else { "copy into" },
        to.display()
    );
    let there = items.len() - todo.len();
    if there > 0 {
        text.push_str(&format!(" {there} already there whole, skipped."));
    }
    if clashes > 0 {
        text.push_str(&format!(" {clashes} files with the same name and different content are at the destination: {}.", if plan.replace { "they'd be replaced, which asks the user first" } else { "they're left as they are" }));
    }
    if plan.mode == Move::Move {
        text.push_str(" Moving removes each source after its copy checks out, which asks the user first.");
    }
    for i in todo.iter().take(5) {
        text.push_str(&format!("\n{} → {}", i.from.display(), i.to.display()));
    }
    Ok((Planned { plan, items }, text))
}

/// Files a source names, each with its path under the destination.
fn expand(s: &str) -> Result<Vec<(PathBuf, PathBuf)>> {
    let p = PathBuf::from(s);
    if p.is_file() {
        return Ok(vec![(p.clone(), PathBuf::from(p.file_name().context("no file name")?))]);
    }
    if p.is_dir() {
        let top = PathBuf::from(p.file_name().map(|n| n.to_os_string()).unwrap_or_default());
        let mut out = Vec::new();
        walk(&p, &top, &mut out)?;
        return Ok(out);
    }
    // A folder and a name pattern.
    let (dir, pat) = (p.parent().map(Path::to_path_buf).unwrap_or_default(), p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default());
    if !pat.contains(['*', '?']) || !dir.is_dir() {
        bail!("{s} doesn't exist");
    }
    let mut out = Vec::new();
    for e in std::fs::read_dir(&dir)?.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if e.path().is_file() && matches(&pat.to_lowercase(), &name.to_lowercase()) {
            out.push((e.path(), PathBuf::from(name)));
        }
    }
    out.sort();
    Ok(out)
}

fn walk(dir: &Path, rel: &Path, out: &mut Vec<(PathBuf, PathBuf)>) -> Result<()> {
    let mut entries: Vec<_> = std::fs::read_dir(dir).with_context(|| format!("can't read {}", dir.display()))?.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let p = e.path();
        let r = rel.join(e.file_name());
        let kind = e.file_type()?;
        if kind.is_symlink() {
            continue;
        }
        if kind.is_dir() {
            walk(&p, &r, out)?;
        } else {
            out.push((p, r));
        }
    }
    Ok(())
}

/// `*` any run of characters, `?` one.
pub fn matches(pat: &str, name: &str) -> bool {
    let (p, n): (Vec<char>, Vec<char>) = (pat.chars().collect(), name.chars().collect());
    let (mut i, mut j, mut star, mut mark) = (0, 0, None, 0);
    while j < n.len() {
        if i < p.len() && (p[i] == '?' || p[i] == n[j]) {
            i += 1;
            j += 1;
        } else if i < p.len() && p[i] == '*' {
            star = Some(i);
            mark = j;
            i += 1;
        } else if let Some(s) = star {
            i = s + 1;
            mark += 1;
            j = mark;
        } else {
            return false;
        }
    }
    p[i..].iter().all(|&c| c == '*')
}

fn same_hash(a: &Path, b: &Path) -> bool {
    matches!((hash(a), hash(b)), (Ok(x), Ok(y)) if x == y)
}

fn hash(p: &Path) -> Result<[u8; 32]> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut f = std::fs::File::open(p)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().into())
}

pub fn size_text(b: u64) -> String {
    const MB: f64 = 1_000_000.0;
    match b {
        0..1_000 => format!("{b} bytes"),
        1_000..1_000_000 => format!("{} KB", b.div_ceil(1_000)),
        1_000_000..1_000_000_000 => format!("{:.1} MB", b as f64 / MB),
        _ => format!("{:.2} GB", b as f64 / 1_000.0 / MB),
    }
}

/// What happened.
#[derive(Debug, Default)]
pub struct Report {
    pub done: usize,
    pub bytes: u64,
    pub skipped: usize,
    pub left: usize,
    pub failed: Vec<String>,
    pub moved: bool,
    pub stopped: bool,
    pub to: String,
}

impl Report {
    pub fn text(&self) -> String {
        let mut t = format!("{} {} files ({}) into {}.", if self.moved { "Moved" } else { "Copied" }, self.done, size_text(self.bytes), self.to);
        t.push_str(" Each copy was checked against its source.");
        if self.skipped > 0 {
            t.push_str(&format!(" {} were already there whole.", self.skipped));
        }
        if self.left > 0 {
            t.push_str(&format!(" {} with different content at the destination were left as they were.", self.left));
        }
        if self.stopped {
            t.push_str(" Stopped before the rest; running it again picks up where it stopped.");
        }
        if !self.failed.is_empty() {
            t.push_str(&format!(" {} didn't copy: {}.", self.failed.len(), self.failed.iter().take(5).cloned().collect::<Vec<_>>().join("; ")));
        }
        t
    }
}

/// Copies (or moves) the listed files. `ask` is the door's question for removing sources and
/// replacing files: (files removed, files replaced, place).
fn carry_out(plan: &FilesPlan, items: &[Item], ask: &dyn Fn(u64, u64, &str) -> Result<()>) -> Result<Report> {
    let todo: Vec<&Item> = items.iter().filter(|i| !i.there && (!i.clash || plan.replace)).collect();
    let removes = if plan.mode == Move::Move { todo.len() as u64 } else { 0 };
    let replaces = todo.iter().filter(|i| i.clash).count() as u64;
    ask(removes, replaces, &plan.to)?;
    let bar = crate::transfers::start(&format!("Copying {} files", todo.len()));
    bar.add_total(todo.iter().map(|i| i.size).sum());
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let bytes = AtomicU64::new(0);
    let stop = AtomicBool::new(false);
    let failed: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let stopped_here = crate::lanes::here().is_some();
    let lane = crate::lanes::here();
    std::thread::scope(|s| {
        for _ in 0..AT_ONCE.min(todo.len().max(1)) {
            s.spawn(|| {
                crate::lanes::as_lane(lane, || loop {
                    if stopped_here && crate::lanes::stopped_here() {
                        stop.store(true, Ordering::Relaxed);
                    }
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    let k = next.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = todo.get(k) else { break };
                    match copy_one(item, plan) {
                        Ok(()) => {
                            done.fetch_add(1, Ordering::Relaxed);
                            bytes.fetch_add(item.size, Ordering::Relaxed);
                        }
                        Err(e) => failed.lock().unwrap_or_else(|e| e.into_inner()).push(format!("{}: {e:#}", item.from.display())),
                    }
                    bar.add(item.size);
                })
            });
        }
    });
    let failed = failed.into_inner().unwrap_or_default();
    if failed.is_empty() {
        bar.finish();
    } else {
        bar.fail();
    }
    Ok(Report {
        done: done.into_inner(),
        bytes: bytes.into_inner(),
        skipped: items.iter().filter(|i| i.there).count(),
        left: items.iter().filter(|i| i.clash && !plan.replace).count(),
        failed,
        moved: plan.mode == Move::Move,
        stopped: stop.into_inner(),
        to: plan.to.clone(),
    })
}

/// One file: copied beside its place under a temporary name, checked, then renamed into place;
/// for a move, the source goes only after that.
fn copy_one(i: &Item, plan: &FilesPlan) -> Result<()> {
    if let Some(dir) = i.to.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("can't make {}", dir.display()))?;
    }
    let part = i.to.with_file_name(format!("{}.panoram-part", i.to.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()));
    std::fs::copy(&i.from, &part).context("the copy failed")?;
    let got = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(u64::MAX);
    let whole = got == i.size && (!plan.checksum || same_hash(&i.from, &part));
    if !whole {
        let _ = std::fs::remove_file(&part);
        bail!("the copy didn't match the source");
    }
    if i.clash {
        std::fs::remove_file(&i.to).context("can't replace the file at the destination")?;
    }
    std::fs::rename(&part, &i.to).context("can't put the copy in place")?;
    if plan.mode == Move::Move {
        std::fs::remove_file(&i.from).context("copied, but the source couldn't be removed")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> PathBuf {
        let d = std::env::temp_dir().join(format!("panoram-copies-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn no_ask(_: u64, _: u64, _: &str) -> Result<()> {
        Ok(())
    }

    #[test]
    fn copies_a_folder_checks_it_and_picks_up_where_it_stopped() {
        let d = dir();
        let src = d.join("Exports");
        std::fs::create_dir_all(src.join("old")).unwrap();
        std::fs::write(src.join("a.csv"), "1,2,3").unwrap();
        std::fs::write(src.join("b.txt"), "hello").unwrap();
        std::fs::write(src.join("old").join("c.csv"), "x").unwrap();
        let to = d.join("Backup");
        let plan = FilesPlan { sources: vec![src.display().to_string()], to: to.display().to_string(), mode: Move::Copy, checksum: true, replace: false };
        let (p, text) = prepare(plan.clone()).unwrap();
        assert!(text.contains("3 files (11 bytes)"), "{text}");
        let r = carry_out(&p.plan, &p.items, &no_ask).unwrap();
        assert_eq!((r.done, r.failed.len()), (3, 0), "{}", r.text());
        assert_eq!(std::fs::read_to_string(to.join("Exports").join("old").join("c.csv")).unwrap(), "x");
        // A second run finds everything there whole.
        let (p, text) = prepare(plan).unwrap();
        assert!(text.contains("3 already there whole"), "{text}");
        assert_eq!(carry_out(&p.plan, &p.items, &no_ask).unwrap().done, 0);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_move_asks_first_and_removes_sources_only_after_the_copy() {
        let d = dir();
        std::fs::write(d.join("r1.csv"), "a").unwrap();
        std::fs::write(d.join("r2.csv"), "bb").unwrap();
        std::fs::write(d.join("keep.txt"), "c").unwrap();
        let to = d.join("out");
        std::fs::create_dir_all(&to).unwrap();
        std::fs::write(to.join("r2.csv"), "different").unwrap();
        let plan = FilesPlan { sources: vec![d.join("*.csv").display().to_string()], to: to.display().to_string(), mode: Move::Move, checksum: false, replace: false };
        let (p, _) = prepare(plan).unwrap();
        let asked = Mutex::new(None);
        let refuse = |rm: u64, rep: u64, _: &str| -> Result<()> {
            *asked.lock().unwrap() = Some((rm, rep));
            bail!("no")
        };
        assert!(carry_out(&p.plan, &p.items, &refuse).is_err());
        assert_eq!(*asked.lock().unwrap(), Some((1, 0)), "one file moves; the clash is left");
        assert!(d.join("r1.csv").exists(), "a no moves nothing");
        let r = carry_out(&p.plan, &p.items, &no_ask).unwrap();
        assert_eq!((r.done, r.left), (1, 1), "{}", r.text());
        assert!(!d.join("r1.csv").exists() && to.join("r1.csv").exists());
        assert_eq!(std::fs::read_to_string(to.join("r2.csv")).unwrap(), "different");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn patterns_match_names() {
        assert!(matches("*.csv", "orders 2026.csv"));
        assert!(matches("r?.csv", "r1.csv"));
        assert!(!matches("*.csv", "orders.csv.bak"));
        assert_eq!(size_text(1_500_000), "1.5 MB");
    }
}
