//! Data files read and cleaned in code, not by the AI: find recent exports, read CSV, Excel and
//! JSON into rows, and apply a mapping plan (which source column goes where, how each value is
//! cleaned, which rows are kept) to every row. The AI only sees headers and a few sample rows.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// File types Panoram can read as rows.
pub const DATA_EXTENSIONS: &[&str] = &["csv", "tsv", "txt", "xlsx", "xlsm", "xls", "xlsb", "ods", "json"];

/// Biggest source Panoram reads whole.
const MAX_ROWS: usize = 500_000;

/// One value in a row to write: text, or a number Excel should store as a number.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Cell {
    Text(String),
    Num(f64),
}

impl Cell {
    pub fn text(&self) -> String {
        match self {
            Cell::Text(s) => s.clone(),
            Cell::Num(n) => fmt_num(*n),
        }
    }
    pub fn is_empty(&self) -> bool {
        matches!(self, Cell::Text(s) if s.trim().is_empty())
    }
}

/// A sheet of text values with a header row.
#[derive(Clone, Debug, Default)]
pub struct Table {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
    /// Worksheet names when the file is a workbook.
    pub sheets: Vec<String>,
    /// The sheet these rows came from.
    pub sheet: Option<String>,
    /// 1-based worksheet row of the headers (workbooks), for writing below them.
    pub header_row: u32,
    /// 1-based worksheet column of the first header.
    pub first_col: u32,
    /// 1-based worksheet row after the last row with a value under the headers.
    pub next_row: u32,
}

impl Table {
    pub fn column(&self, name: &str) -> Option<usize> {
        let want = norm(name);
        self.headers.iter().position(|h| norm(h) == want)
    }
}

/// Header names compare without case, spacing and punctuation: "Order #" matches "order".
pub fn norm(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

// ---------- finding files ----------

#[derive(Clone, Debug)]
pub struct Found {
    pub path: PathBuf,
    pub size: u64,
    pub modified: std::time::SystemTime,
}

/// Data files in Downloads, Desktop and Documents (two folders deep), newest first. Every word
/// of `query` must appear in the file name.
pub fn find_files(query: &str, extensions: &[String]) -> Vec<Found> {
    let words: Vec<String> = query.split_whitespace().map(|w| w.to_lowercase()).collect();
    let exts: Vec<String> = if extensions.is_empty() {
        DATA_EXTENSIONS.iter().map(|s| s.to_string()).collect()
    } else {
        extensions.iter().map(|e| e.trim_start_matches('.').to_lowercase()).collect()
    };
    let mut roots: Vec<PathBuf> = [crate::user_dirs::download_dir(), crate::user_dirs::desktop_dir(), crate::user_dirs::document_dir()].into_iter().flatten().collect();
    roots.dedup();
    let mut found = Vec::new();
    let mut budget = 0usize;
    for root in roots {
        walk(&root, 0, &mut |p, md| {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("").to_lowercase();
            let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
            if name.starts_with("~$") || !exts.contains(&ext) || !words.iter().all(|w| name.contains(w.as_str())) {
                return;
            }
            found.push(Found { path: p.to_path_buf(), size: md.len(), modified: md.modified().unwrap_or(std::time::UNIX_EPOCH) });
        }, &mut budget);
    }
    found.sort_by(|a, b| b.modified.cmp(&a.modified));
    found.dedup_by(|a, b| a.path == b.path);
    found.truncate(15);
    found
}

fn walk(dir: &Path, depth: usize, f: &mut dyn FnMut(&Path, &std::fs::Metadata), budget: &mut usize) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        if *budget > 20_000 {
            return;
        }
        *budget += 1;
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name == "node_modules" {
            continue;
        }
        let Ok(md) = e.metadata() else { continue };
        if md.is_dir() {
            if depth < 2 {
                walk(&p, depth + 1, f, budget);
            }
        } else {
            f(&p, &md);
        }
    }
}

// ---------- reading ----------

/// Read a data file into a table. For a workbook, `sheet` picks the worksheet (default: the first
/// one with data).
pub fn read_table(path: &Path, sheet: Option<&str>) -> Result<Table> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    match ext.as_str() {
        "xlsx" | "xlsm" | "xls" | "xlsb" | "ods" => read_workbook(path, sheet),
        "json" => read_json(path),
        _ => read_delimited(path),
    }
}

fn read_delimited(path: &Path) -> Result<Table> {
    let bytes = std::fs::read(path).with_context(|| format!("can't open {}", path.display()))?;
    let text = String::from_utf8(bytes).unwrap_or_else(|e| e.into_bytes().iter().map(|&b| b as char).collect());
    let text = text.trim_start_matches('\u{feff}');
    let delim = sniff_delimiter(text);
    let mut rdr = csv::ReaderBuilder::new().delimiter(delim).has_headers(false).flexible(true).from_reader(text.as_bytes());
    let mut grid: Vec<Vec<String>> = Vec::new();
    for rec in rdr.records() {
        let rec = rec.context("the file isn't valid CSV")?;
        grid.push(rec.iter().map(|s| s.to_string()).collect());
        if grid.len() > MAX_ROWS {
            bail!("the file has more than {MAX_ROWS} rows");
        }
    }
    let mut t = from_grid(grid, 1, 1);
    t.next_row = 0;
    Ok(t)
}

/// The delimiter that splits the first lines most consistently.
fn sniff_delimiter(text: &str) -> u8 {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).take(10).collect();
    let mut best = (b',', 0usize);
    for d in [b',', b'\t', b';', b'|'] {
        // The most common non-zero count, and how many lines have it (title lines have none).
        let counts: Vec<usize> = lines.iter().map(|l| l.bytes().filter(|&b| b == d).count()).filter(|&c| c > 0).collect();
        let Some((steady, common)) = counts.iter().map(|&c| (counts.iter().filter(|&&x| x == c).count(), c)).max() else { continue };
        let score = steady * 100 + common;
        if score > best.1 {
            best = (d, score);
        }
    }
    best.0
}

fn read_json(path: &Path) -> Result<Table> {
    let text = std::fs::read_to_string(path).with_context(|| format!("can't open {}", path.display()))?;
    let v: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).context("the file isn't valid JSON")?;
    let list = find_record_list(&v).context("the JSON has no list of records")?;
    let mut headers: Vec<String> = Vec::new();
    for item in list {
        if let Some(obj) = item.as_object() {
            for k in obj.keys() {
                if !headers.contains(k) {
                    headers.push(k.clone());
                }
            }
        }
    }
    let rows = list
        .iter()
        .filter_map(|item| item.as_object())
        .map(|obj| headers.iter().map(|h| json_text(obj.get(h).unwrap_or(&serde_json::Value::Null))).collect())
        .collect();
    Ok(Table { headers, rows, ..Default::default() })
}

fn find_record_list(v: &serde_json::Value) -> Option<&Vec<serde_json::Value>> {
    match v {
        serde_json::Value::Array(a) if a.iter().any(|x| x.is_object()) => Some(a),
        serde_json::Value::Object(o) => o.values().find_map(find_record_list),
        _ => None,
    }
}

fn json_text(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::Null => String::new(),
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Number(n) => n.as_f64().map(fmt_num).unwrap_or_else(|| n.to_string()),
        other => other.to_string(),
    }
}

fn read_workbook(path: &Path, sheet: Option<&str>) -> Result<Table> {
    use calamine::Reader;
    let mut wb = calamine::open_workbook_auto(path).with_context(|| format!("can't open {}", path.display()))?;
    let names = wb.sheet_names().to_vec();
    if names.is_empty() {
        bail!("the workbook has no sheets");
    }
    let candidates: Vec<String> = match sheet {
        Some(want) => {
            let found = names.iter().find(|n| n.eq_ignore_ascii_case(want)).or_else(|| names.iter().find(|n| norm(n).contains(&norm(want))));
            vec![found.cloned().with_context(|| format!("no sheet named \"{want}\"; sheets: {}", names.join(", ")))?]
        }
        None => names.clone(),
    };
    let mut last_empty = None;
    for name in candidates {
        let range = wb.worksheet_range(&name).with_context(|| format!("can't read sheet {name}"))?;
        let (r0, c0) = range.start().unwrap_or((0, 0));
        let grid: Vec<Vec<String>> = range.rows().take(MAX_ROWS + 1).map(|r| r.iter().map(cell_text).collect()).collect();
        let mut t = from_grid(grid, r0 + 1, c0 + 1);
        t.sheets = names.clone();
        t.sheet = Some(name.clone());
        if !t.headers.is_empty() || sheet.is_some() {
            return Ok(t);
        }
        last_empty = Some(t);
    }
    Ok(last_empty.unwrap_or_default())
}

fn cell_text(d: &calamine::Data) -> String {
    use calamine::Data;
    match d {
        Data::Empty | Data::Error(_) => String::new(),
        Data::String(s) => s.clone(),
        Data::Int(i) => i.to_string(),
        Data::Float(f) => fmt_num(*f),
        Data::Bool(b) => if *b { "TRUE".into() } else { "FALSE".into() },
        Data::DateTime(dt) => excel_serial_text(dt.as_f64()),
        Data::DateTimeIso(s) | Data::DurationIso(s) => s.clone(),
    }
}

/// An Excel date serial as YYYY-MM-DD, with HH:MM when it has a time of day.
pub fn excel_serial_text(serial: f64) -> String {
    let base = chrono::NaiveDate::from_ymd_opt(1899, 12, 30).unwrap();
    let days = serial.floor();
    let Some(date) = base.checked_add_days(chrono::Days::new(days.max(0.0) as u64)) else { return fmt_num(serial) };
    let mins = ((serial - days) * 1440.0).round() as u32;
    if mins == 0 || mins >= 1440 {
        date.format("%Y-%m-%d").to_string()
    } else {
        format!("{} {:02}:{:02}", date.format("%Y-%m-%d"), mins / 60, mins % 60)
    }
}

/// Numbers without float noise: 3 not 3.0, 0.3 not 0.30000000000000004.
pub fn fmt_num(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        return format!("{}", n as i64);
    }
    let s = format!("{n:.10}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// Turn a grid into a table: the header row is the first of the top rows that is about as wide
/// as the data (title lines and notes above a report are skipped). `row0`/`col0` are the
/// worksheet position of the grid's first cell.
pub fn table_from_grid(grid: Vec<Vec<String>>, row0: u32, col0: u32) -> Table {
    from_grid(grid, row0, col0)
}

fn from_grid(mut grid: Vec<Vec<String>>, row0: u32, col0: u32) -> Table {
    let filled = |r: &Vec<String>| r.iter().filter(|c| !c.trim().is_empty()).count();
    let widest = grid.iter().take(30).map(filled).max().unwrap_or(0);
    if widest == 0 {
        return Table { header_row: row0, first_col: col0, next_row: row0, ..Default::default() };
    }
    let need = if widest <= 2 { widest } else { (widest * 6).div_ceil(10).max(2) };
    let h = grid.iter().take(30).position(|r| filled(r) >= need).unwrap_or(0);
    let body: Vec<Vec<String>> = grid.split_off(h + 1);
    let mut headers: Vec<String> = grid.pop().unwrap_or_default().into_iter().map(|s| s.trim().to_string()).collect();
    // Columns are as wide as the widest of the header row and the data.
    let width = body.iter().map(|r| r.len()).max().unwrap_or(0).max(headers.len());
    let last_used = (0..width).rev().find(|&c| headers.get(c).is_some_and(|h| !h.is_empty()) || body.iter().any(|r| r.get(c).is_some_and(|v| !v.trim().is_empty())));
    let width = last_used.map_or(0, |c| c + 1);
    headers.resize(width, String::new());
    for (i, h) in headers.iter_mut().enumerate() {
        if h.is_empty() {
            *h = format!("Column {}", i + 1);
        }
    }
    let last_data = body.iter().rposition(|r| filled(r) > 0);
    let rows: Vec<Vec<String>> = body
        .into_iter()
        .take(last_data.map_or(0, |i| i + 1))
        .map(|mut r| {
            r.resize(width, String::new());
            r
        })
        .collect();
    let header_row = row0 + h as u32;
    Table {
        next_row: header_row + rows.len() as u32 + 1,
        headers,
        rows,
        header_row,
        first_col: col0,
        ..Default::default()
    }
}

// ---------- the mapping plan ----------

/// How to build the destination rows from the source rows. The AI writes it; Rust runs it on
/// every row.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Plan {
    pub columns: Vec<ColumnPlan>,
    #[serde(default)]
    pub filter: Vec<Filter>,
    /// Output columns that together identify a duplicate row; later duplicates are dropped.
    #[serde(default)]
    pub dedupe: Vec<String>,
    #[serde(default)]
    pub sort: Option<SortBy>,
    /// Skip a row when any of these output columns ends up empty.
    #[serde(default)]
    pub required: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ColumnPlan {
    /// The destination column's header.
    pub to: String,
    /// The source column.
    #[serde(default)]
    pub from: Option<String>,
    /// Several source columns joined with `sep` (e.g. first and last name).
    #[serde(default)]
    pub join: Vec<String>,
    #[serde(default)]
    pub sep: Option<String>,
    /// A fixed value for every row.
    #[serde(default)]
    pub value: Option<String>,
    /// Cleaning steps, in order.
    #[serde(default)]
    pub clean: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Filter {
    pub column: String,
    /// equals, not_equals, contains, not_contains, empty, not_empty, gt, lt, gte, lte, after, before
    pub op: String,
    #[serde(default)]
    pub value: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SortBy {
    pub column: String,
    #[serde(default)]
    pub descending: bool,
}

/// The cleaning steps a plan may use, for the tool description and error messages.
pub const CLEAN_STEPS: &str = "trim, upper, lower, title, number (strips $, commas, %, (negatives)), integer, digits (keep only digits), date or date:FORMAT (FORMAT uses YYYY YY MM M DD D MMM MMMM, default YYYY-MM-DD; US month-first input), date_dmy or date_dmy:FORMAT (day-first input), replace:OLD=>NEW, default:VALUE (when empty), prefix:TEXT, suffix:TEXT, before:TEXT, after:TEXT, first_word, last_word, left:N, right:N";

pub struct Applied {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<Cell>>,
    pub filtered: usize,
    pub duplicates: usize,
    pub missing_required: usize,
    /// Values a step couldn't parse (a "date" that isn't a date), with an example.
    pub problems: Vec<String>,
}

/// Run a plan over every source row.
pub fn apply(plan: &Plan, src: &Table) -> Result<Applied> {
    if plan.columns.is_empty() {
        bail!("the plan has no columns");
    }
    // Resolve every source column up front so a typo fails before anything runs.
    let col = |name: &str| -> Result<usize> {
        src.column(name).with_context(|| format!("the source has no column \"{name}\"; its columns are: {}", src.headers.join(", ")))
    };
    enum Source {
        From(usize),
        Join(Vec<usize>, String),
        Value(String),
        Blank,
    }
    let mut sources = Vec::new();
    for c in &plan.columns {
        sources.push(if let Some(v) = &c.value {
            Source::Value(v.clone())
        } else if !c.join.is_empty() {
            Source::Join(c.join.iter().map(|n| col(n)).collect::<Result<_>>()?, c.sep.clone().unwrap_or_else(|| " ".into()))
        } else if let Some(f) = &c.from {
            Source::From(col(f)?)
        } else {
            Source::Blank
        });
        for step in &c.clean {
            check_step(step)?;
        }
    }
    let headers: Vec<String> = plan.columns.iter().map(|c| c.to.clone()).collect();
    let out_col = |name: &str| headers.iter().position(|h| norm(h) == norm(name));
    // Filters look at the output first, then the source.
    let mut filters = Vec::new();
    for f in &plan.filter {
        let at = match out_col(&f.column) {
            Some(i) => (true, i),
            None => (false, col(&f.column)?),
        };
        filters.push((at, f));
    }
    let required: Vec<usize> = plan
        .required
        .iter()
        .map(|r| out_col(r).with_context(|| format!("\"{r}\" in required isn't one of the plan's columns")))
        .collect::<Result<_>>()?;
    let dedupe: Vec<usize> = plan
        .dedupe
        .iter()
        .map(|r| out_col(r).with_context(|| format!("\"{r}\" in dedupe isn't one of the plan's columns")))
        .collect::<Result<_>>()?;

    let mut problems: Vec<String> = Vec::new();
    let mut out = Vec::with_capacity(src.rows.len());
    let (mut filtered, mut missing_required) = (0, 0);
    for row in &src.rows {
        if row.iter().all(|v| v.trim().is_empty()) {
            continue;
        }
        let get = |i: usize| row.get(i).map(String::as_str).unwrap_or("");
        let mut cells = Vec::with_capacity(plan.columns.len());
        for (c, s) in plan.columns.iter().zip(&sources) {
            let raw = match s {
                Source::From(i) => get(*i).to_string(),
                Source::Join(ix, sep) => ix.iter().map(|&i| get(i).trim()).filter(|v| !v.is_empty()).collect::<Vec<_>>().join(sep),
                Source::Value(v) => v.clone(),
                Source::Blank => String::new(),
            };
            let mut cell = Cell::Text(raw);
            for step in &c.clean {
                match run_step(step, cell.clone()) {
                    Ok(v) => cell = v,
                    Err(e) => {
                        if problems.len() < 5 && !problems.iter().any(|p| p.starts_with(&format!("{}:", c.to))) {
                            problems.push(format!("{}: {e}", c.to));
                        }
                        break;
                    }
                }
            }
            cells.push(cell);
        }
        let keep = filters.iter().all(|((is_out, i), f)| {
            let v = if *is_out { cells[*i].text() } else { get(*i).to_string() };
            passes(&v, f)
        });
        if !keep {
            filtered += 1;
            continue;
        }
        if required.iter().any(|&i| cells[i].is_empty()) {
            missing_required += 1;
            continue;
        }
        out.push(cells);
    }
    let mut duplicates = 0;
    if !dedupe.is_empty() {
        let mut seen = std::collections::HashSet::new();
        let before = out.len();
        out.retain(|r| seen.insert(dedupe.iter().map(|&i| r[i].text().trim().to_lowercase()).collect::<Vec<_>>()));
        duplicates = before - out.len();
    }
    if let Some(s) = &plan.sort {
        let i = out_col(&s.column).with_context(|| format!("sort column \"{}\" isn't one of the plan's columns", s.column))?;
        out.sort_by(|a, b| {
            let o = compare(&a[i], &b[i]);
            if s.descending { o.reverse() } else { o }
        });
    }
    Ok(Applied { headers, rows: out, filtered, duplicates, missing_required, problems })
}

pub(crate) fn compare(a: &Cell, b: &Cell) -> std::cmp::Ordering {
    match (a, b) {
        (Cell::Num(x), Cell::Num(y)) => x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal),
        _ => {
            let (x, y) = (a.text(), b.text());
            match (parse_number(&x), parse_number(&y)) {
                (Some(p), Some(q)) => p.partial_cmp(&q).unwrap_or(std::cmp::Ordering::Equal),
                _ => x.to_lowercase().cmp(&y.to_lowercase()),
            }
        }
    }
}

pub(crate) fn passes(v: &str, f: &Filter) -> bool {
    let want = f.value.clone().unwrap_or_default();
    let (lv, lw) = (v.trim().to_lowercase(), want.trim().to_lowercase());
    let num = |s: &str| parse_number(s);
    let date = |s: &str| parse_date(s, false);
    match f.op.as_str() {
        "equals" | "eq" | "=" => lv == lw,
        "not_equals" | "ne" | "!=" => lv != lw,
        "contains" => lv.contains(&lw),
        "not_contains" => !lv.contains(&lw),
        "empty" => lv.is_empty(),
        "not_empty" => !lv.is_empty(),
        "gt" | ">" => matches!((num(v), num(&want)), (Some(a), Some(b)) if a > b),
        "lt" | "<" => matches!((num(v), num(&want)), (Some(a), Some(b)) if a < b),
        "gte" | ">=" => matches!((num(v), num(&want)), (Some(a), Some(b)) if a >= b),
        "lte" | "<=" => matches!((num(v), num(&want)), (Some(a), Some(b)) if a <= b),
        "after" => matches!((date(v), date(&want)), (Some(a), Some(b)) if a > b),
        "before" => matches!((date(v), date(&want)), (Some(a), Some(b)) if a < b),
        "on_or_after" => matches!((date(v), date(&want)), (Some(a), Some(b)) if a >= b),
        "on_or_before" => matches!((date(v), date(&want)), (Some(a), Some(b)) if a <= b),
        _ => true,
    }
}

pub(crate) fn check_step(step: &str) -> Result<()> {
    let (name, _) = step.split_once(':').unwrap_or((step, ""));
    const KNOWN: &[&str] = &[
        "trim", "upper", "lower", "title", "number", "integer", "digits", "date", "date_dmy", "replace", "default", "prefix", "suffix", "before", "after", "first_word", "last_word", "left", "right",
    ];
    if !KNOWN.contains(&name.trim()) {
        bail!("unknown cleaning step \"{step}\"; use: {CLEAN_STEPS}");
    }
    Ok(())
}

pub(crate) fn run_step(step: &str, cell: Cell) -> Result<Cell> {
    let (name, arg) = match step.split_once(':') {
        Some((n, a)) => (n.trim(), Some(a)),
        None => (step.trim(), None),
    };
    let s = cell.text();
    let text = |v: String| Ok(Cell::Text(v));
    // Steps other than default leave empty values empty.
    if s.trim().is_empty() && name != "default" {
        return Ok(Cell::Text(String::new()));
    }
    match name {
        "trim" => text(s.split_whitespace().collect::<Vec<_>>().join(" ")),
        "upper" => text(s.to_uppercase()),
        "lower" => text(s.to_lowercase()),
        "title" => text(title_case(&s)),
        "number" => parse_number(&s).map(Cell::Num).with_context(|| format!("\"{s}\" isn't a number")),
        "integer" => parse_number(&s).map(|n| Cell::Num(n.round())).with_context(|| format!("\"{s}\" isn't a number")),
        "digits" => text(s.chars().filter(char::is_ascii_digit).collect()),
        "date" | "date_dmy" => {
            let d = parse_date(&s, name == "date_dmy").with_context(|| format!("\"{s}\" isn't a date"))?;
            text(format_date(d, arg.unwrap_or("YYYY-MM-DD")))
        }
        "replace" => {
            let (from, to) = arg.and_then(|a| a.split_once("=>")).context("replace needs OLD=>NEW")?;
            text(s.replace(from, to))
        }
        "default" => text(if s.trim().is_empty() { arg.unwrap_or("").to_string() } else { s }),
        "prefix" => text(format!("{}{s}", arg.unwrap_or(""))),
        "suffix" => text(format!("{s}{}", arg.unwrap_or(""))),
        "before" => text(s.split(arg.unwrap_or("")).next().unwrap_or("").trim().to_string()),
        "after" => text(s.split_once(arg.unwrap_or("")).map(|(_, b)| b.trim().to_string()).unwrap_or_default()),
        "first_word" => text(s.split_whitespace().next().unwrap_or("").to_string()),
        "last_word" => text(s.split_whitespace().last().unwrap_or("").to_string()),
        "left" | "right" => {
            let n: usize = arg.and_then(|a| a.trim().parse().ok()).context("left and right need a count, like left:5")?;
            let chars: Vec<char> = s.chars().collect();
            let n = n.min(chars.len());
            text(if name == "left" { chars[..n].iter().collect() } else { chars[chars.len() - n..].iter().collect() })
        }
        _ => bail!("unknown step {name}"),
    }
}

fn title_case(s: &str) -> String {
    s.split(' ')
        .map(|w| {
            let mut out = String::new();
            let mut start = true;
            for ch in w.chars() {
                if start {
                    out.extend(ch.to_uppercase());
                } else {
                    out.extend(ch.to_lowercase());
                }
                start = matches!(ch, '-' | '\'' | '(' | '/');
            }
            out
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// "$1,234.50", "(12.00)", "12%", "1.234,56", "1 234" → a number.
pub fn parse_number(s: &str) -> Option<f64> {
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    let negative = (t.starts_with('(') && t.ends_with(')')) || t.ends_with('-') || t.starts_with('-') || t.starts_with("−");
    let mut body: String = t.chars().filter(|c| c.is_ascii_digit() || matches!(c, '.' | ',')).collect();
    if body.is_empty() || !body.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    // Anything else in it besides currency signs, spaces, signs and % means it isn't a number.
    let junk = t.chars().any(|c| !(c.is_ascii_digit() || matches!(c, '.' | ',' | ' ' | '\u{a0}' | '(' | ')' | '-' | '+' | '%' | '$' | '€' | '£' | '¥' | '−')));
    if junk {
        // Allow a currency code: "USD 12.00", "12.00 EUR".
        let letters: String = t.chars().filter(|c| c.is_alphabetic()).collect();
        if !(letters.len() == 3 && letters.chars().all(|c| c.is_ascii_uppercase())) {
            return None;
        }
    }
    let (dot, comma) = (body.rfind('.'), body.rfind(','));
    body = match (dot, comma) {
        (Some(d), Some(c)) if c > d => body.replace('.', "").replace(',', "."),
        (Some(_), Some(_)) => body.replace(',', ""),
        (None, Some(c)) => {
            let after = body.len() - c - 1;
            if body.matches(',').count() == 1 && after != 3 { body.replace(',', ".") } else { body.replace(',', "") }
        }
        _ => body,
    };
    if body.matches('.').count() > 1 {
        return None;
    }
    let n: f64 = body.parse().ok()?;
    Some(if negative { -n } else { n })
}

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];

/// Common date spellings → a date. Month-first unless `day_first` (or the first number is over 12).
pub fn parse_date(s: &str, day_first: bool) -> Option<chrono::NaiveDate> {
    use chrono::NaiveDate;
    let t = s.trim();
    // Drop a time of day: "2026-12-16T14:03:00Z", "12/16/2026 2:03 PM".
    let t = match t.find('T') {
        Some(i) if i >= 8 && t[..i].ends_with(|c: char| c.is_ascii_digit()) => &t[..i],
        _ => t,
    };
    let words: Vec<&str> = t.split(|c: char| c.is_whitespace() || c == ',').filter(|w| !w.is_empty()).collect();
    let t = if words.len() > 1 && words.iter().skip(1).any(|w| w.contains(':')) {
        words.iter().take_while(|w| !w.contains(':')).cloned().collect::<Vec<_>>().join(" ")
    } else {
        t.to_string()
    };
    // An Excel serial number.
    if let Ok(n) = t.parse::<f64>() {
        if (20000.0..80000.0).contains(&n) {
            return NaiveDate::from_ymd_opt(1899, 12, 30)?.checked_add_days(chrono::Days::new(n as u64));
        }
        if t.len() == 8 {
            return NaiveDate::parse_from_str(&t, "%Y%m%d").ok();
        }
        return None;
    }
    let lower = t.to_lowercase();
    let parts: Vec<&str> = lower.split(|c: char| !c.is_alphanumeric()).filter(|p| !p.is_empty()).collect();
    let month_word = |p: &str| -> Option<u32> {
        if p.len() < 3 {
            return None;
        }
        MONTHS.iter().position(|m| p.starts_with(m)).map(|i| i as u32 + 1)
    };
    let num = |p: &str| -> Option<u32> {
        let digits: String = p.trim_end_matches(|c: char| c.is_alphabetic()).to_string();
        digits.parse().ok()
    };
    let year = |y: u32| if y < 100 { 2000 + y as i32 } else { y as i32 };
    let parts: Vec<&str> = parts.into_iter().filter(|p| month_word(p).is_some() || num(p).is_some()).collect();
    if parts.len() < 3 {
        return None;
    }
    let (a, b, c) = (parts[0], parts[1], parts[2]);
    // With a month name: "Dec 16 2026", "16 Dec 2026", "Wednesday, December 16, 2026".
    if let Some(m) = month_word(a) {
        return NaiveDate::from_ymd_opt(year(num(c)?), m, num(b)?);
    }
    if let Some(m) = month_word(b) {
        return NaiveDate::from_ymd_opt(year(num(c)?), m, num(a)?);
    }
    if parts.len() >= 4 {
        if let Some(m) = month_word(parts[1]).or_else(|| month_word(parts[2])) {
            // "Wed Dec 16 2026"
            let rest: Vec<u32> = parts.iter().filter_map(|p| num(p)).collect();
            if rest.len() >= 2 {
                return NaiveDate::from_ymd_opt(year(rest[1]), m, rest[0]);
            }
        }
    }
    let (x, y, z) = (num(a)?, num(b)?, num(c)?);
    if a.len() == 4 {
        return NaiveDate::from_ymd_opt(x as i32, y, z);
    }
    let (d, m) = if day_first || x > 12 { (x, y) } else { (y, x) };
    NaiveDate::from_ymd_opt(year(z), m, d)
}

/// Format with YYYY, YY, MMMM, MMM, MM, M, DD, D.
pub fn format_date(d: chrono::NaiveDate, fmt: &str) -> String {
    use chrono::Datelike;
    const NAMES: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    let mut out = String::new();
    let mut rest = fmt;
    while !rest.is_empty() {
        let (piece, n) = if rest.starts_with("YYYY") {
            (format!("{:04}", d.year()), 4)
        } else if rest.starts_with("YY") {
            (format!("{:02}", d.year() % 100), 2)
        } else if rest.starts_with("MMMM") {
            (NAMES[d.month0() as usize].to_string(), 4)
        } else if rest.starts_with("MMM") {
            (NAMES[d.month0() as usize][..3].to_string(), 3)
        } else if rest.starts_with("MM") {
            (format!("{:02}", d.month()), 2)
        } else if rest.starts_with('M') {
            (d.month().to_string(), 1)
        } else if rest.starts_with("DD") {
            (format!("{:02}", d.day()), 2)
        } else if rest.starts_with('D') {
            (d.day().to_string(), 1)
        } else {
            let ch = rest.chars().next().unwrap();
            (ch.to_string(), ch.len_utf8())
        };
        out.push_str(&piece);
        rest = &rest[n..];
    }
    out
}

/// A short text table for the AI or the log: headers and up to `n` rows, long values cut.
pub fn sample_text(headers: &[String], rows: &[Vec<String>], n: usize) -> String {
    let cut = |s: &str| {
        let s = s.replace(['\n', '\r', '|'], " ");
        if s.chars().count() > 40 { format!("{}…", s.chars().take(39).collect::<String>()) } else { s }
    };
    let mut out = format!("| {} |\n", headers.iter().map(|h| cut(h)).collect::<Vec<_>>().join(" | "));
    for r in rows.iter().take(n) {
        out.push_str(&format!("| {} |\n", r.iter().map(|v| cut(v)).collect::<Vec<_>>().join(" | ")));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(csv: &str) -> Table {
        let dir = std::env::temp_dir().join(format!("panoram-data-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("t.csv");
        std::fs::write(&p, csv).unwrap();
        let t = read_table(&p, None).unwrap();
        let _ = std::fs::remove_dir_all(dir);
        t
    }

    #[test]
    fn reads_csv_with_a_title_line_and_semicolons() {
        let t = table("Orders export\n\nOrder;Date;Total\n1;12/16/2026;$1,200.50\n2;12/17/2026;(15)\n\n");
        assert_eq!(t.headers, ["Order", "Date", "Total"]);
        assert_eq!(t.rows.len(), 2);
        assert_eq!(t.rows[1][2], "(15)");
    }

    #[test]
    fn numbers() {
        assert_eq!(parse_number("$1,234.50"), Some(1234.5));
        assert_eq!(parse_number("(12.00)"), Some(-12.0));
        assert_eq!(parse_number("1.234,56"), Some(1234.56));
        assert_eq!(parse_number("12,5"), Some(12.5));
        assert_eq!(parse_number("USD 40"), Some(40.0));
        assert_eq!(parse_number("12%"), Some(12.0));
        assert_eq!(parse_number("abc"), None);
        assert_eq!(parse_number("12 apples"), None);
        assert_eq!(fmt_num(3.0), "3");
        assert_eq!(fmt_num(0.1 + 0.2), "0.3");
    }

    #[test]
    fn dates() {
        let d = chrono::NaiveDate::from_ymd_opt(2026, 12, 6).unwrap();
        for s in ["12/6/2026", "2026-12-06", "Dec 6, 2026", "6 December 2026", "12/06/26", "2026-12-06T10:00:00Z", "12/6/2026 2:03 PM", "Sunday, December 6, 2026", "46362"] {
            assert_eq!(parse_date(s, false), Some(d), "{s}");
        }
        assert_eq!(parse_date("6/12/2026", true), Some(d));
        assert_eq!(parse_date("25/12/2026", false), chrono::NaiveDate::from_ymd_opt(2026, 12, 25));
        assert_eq!(parse_date("hello", false), None);
        assert_eq!(format_date(d, "MM/DD/YYYY"), "12/06/2026");
        assert_eq!(format_date(d, "MMM D, YYYY"), "Dec 6, 2026");
        assert_eq!(excel_serial_text(46362.5), "2026-12-06 12:00");
    }

    #[test]
    fn plan_maps_cleans_filters_dedupes_and_sorts() {
        let t = table("First,Last,Email,Amount,Status,When\n ann ,lee,A@x.com,\"$1,000\",Paid,12/2/2026\nbob,ray,b@x.com,20,Refunded,12/1/2026\nAnn,Lee,a@x.com,5,paid,12/3/2026\ncy,,c@x.com,7,Paid,12/1/2026\n");
        let plan: Plan = serde_json::from_value(serde_json::json!({
            "columns": [
                {"to": "Name", "join": ["First", "Last"], "clean": ["trim", "title"]},
                {"to": "Email", "from": "email", "clean": ["lower"]},
                {"to": "Total", "from": "Amount", "clean": ["number"]},
                {"to": "Date", "from": "When", "clean": ["date:MM/DD/YYYY"]},
                {"to": "Source", "value": "Shop"}
            ],
            "filter": [{"column": "Status", "op": "equals", "value": "paid"}],
            "dedupe": ["Email"],
            "sort": {"column": "Date"}
        }))
        .unwrap();
        let a = apply(&plan, &t).unwrap();
        assert_eq!(a.filtered, 1);
        assert_eq!(a.duplicates, 1);
        assert_eq!(a.rows.len(), 2);
        assert_eq!(a.rows[0][0], Cell::Text("Cy".into()));
        assert_eq!(a.rows[1], vec![Cell::Text("Ann Lee".into()), Cell::Text("a@x.com".into()), Cell::Num(1000.0), Cell::Text("12/02/2026".into()), Cell::Text("Shop".into())]);
    }

    #[test]
    fn plan_errors_name_the_columns() {
        let t = table("A,B\n1,2\n");
        let plan: Plan = serde_json::from_value(serde_json::json!({"columns": [{"to": "X", "from": "Nope"}]})).unwrap();
        let e = apply(&plan, &t).err().unwrap().to_string();
        assert!(e.contains("A, B"), "{e}");
        let plan: Plan = serde_json::from_value(serde_json::json!({"columns": [{"to": "X", "from": "A", "clean": ["shout"]}]})).unwrap();
        assert!(apply(&plan, &t).is_err());
    }

    #[test]
    fn bad_values_are_reported_not_fatal() {
        let t = table("D\n12/1/2026\nsoon\n");
        let plan: Plan = serde_json::from_value(serde_json::json!({"columns": [{"to": "D", "from": "D", "clean": ["date"]}]})).unwrap();
        let a = apply(&plan, &t).unwrap();
        assert_eq!(a.rows.len(), 2);
        assert_eq!(a.problems.len(), 1);
        assert_eq!(a.rows[1][0], Cell::Text("soon".into()));
    }

    #[test]
    fn reads_json_records() {
        let dir = std::env::temp_dir().join(format!("panoram-json-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("t.json");
        std::fs::write(&p, r#"{"data": [{"id": 1, "name": "a"}, {"id": 2.5, "tag": "x"}]}"#).unwrap();
        let t = read_table(&p, None).unwrap();
        assert_eq!(t.headers, ["id", "name", "tag"]);
        assert_eq!(t.rows[1], ["2.5", "", "x"]);
        let _ = std::fs::remove_dir_all(dir);
    }
}
