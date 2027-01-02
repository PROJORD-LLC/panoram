//! Spreadsheet tools for the AI: find and read data files, look at a destination sheet, preview a
//! fill, write it after the user confirms, undo it, and save it as a job to run again on next
//! week's file. Rows are mapped and cleaned in code (see `data`); the AI writes the plan and
//! only ever sees headers and a few rows.
//!
//! Writing goes through Excel itself on Windows (the user sees rows appear, and Excel keeps
//! everything it understands). Elsewhere, or without Excel, .xlsx and .csv files are edited
//! directly after a backup copy is made.

use crate::data::{self, Cell, Plan, Table};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The previewed fill waiting for the user's yes, and the last fill written. Each is its task's
/// while that task runs, so two tasks side by side never confirm or undo each other's fills
/// (lanes.rs); once a task ends, the next one takes them over ("yes, add them", "undo that").
static PENDING: crate::lanes::Handed<Pending> = crate::lanes::Handed::new();
static LAST: crate::lanes::Handed<Done> = crate::lanes::Handed::new();

/// Where rows go: a file, or a workbook open in Excel by name; optionally a sheet and a table.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Target {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workbook: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sheet: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<String>,
}

/// A resolved destination with its header row.
#[derive(Clone, Debug)]
struct Dest {
    kind: Kind,
    /// "Budget.xlsx › Orders (table Orders)".
    label: String,
    sheet: String,
    table: Option<String>,
    headers: Vec<String>,
    header_row: u32,
    first_col: u32,
}

#[derive(Clone, Debug)]
enum Kind {
    /// A workbook open in Excel, by its full name.
    Excel { workbook: String, saved: bool },
    Xlsx(PathBuf),
    Csv(PathBuf),
}

struct Pending {
    dest: Dest,
    rows: Vec<Vec<Cell>>,
    /// The headers to write first when the destination sheet is empty.
    new_headers: Option<Vec<String>>,
    job: JobSpec,
}

struct Done {
    dest: Dest,
    row: u32,
    first_col: u32,
    rows: u32,
    cols: u32,
    headers_written: bool,
    backup: Option<PathBuf>,
    job: JobSpec,
    at: chrono::DateTime<chrono::Local>,
}

/// What a saved job repeats.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct JobSpec {
    pub source: String,
    #[serde(default)]
    pub source_sheet: Option<String>,
    pub plan: Plan,
    pub target: Target,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Job {
    name: String,
    spec: JobSpec,
    /// Folder and file-name pattern for finding the next file: digits and dates dropped.
    folder: String,
    pattern: String,
    ext: String,
    #[serde(default)]
    last_source: Option<String>,
}

// ---------- tool descriptions ----------

pub const TOOL_NAMES: &[&str] = &["find_files", "read_file", "inspect_sheet", "fill_preview", "fill_confirm", "undo_fill", "save_job", "run_job"];

const FIND_DESC: &str = "Find data files (CSV, Excel, JSON, TXT) in the user's Downloads, Desktop and Documents, newest first. Optional query words must all appear in the file name. Use it to locate an export or report the user mentions instead of browsing folders on screen.";
const READ_DESC: &str = "Read a data file (csv, tsv, txt, xlsx, xlsm, xls, xlsb, ods, json) and get its sheets, headers, row count and the first rows. Use it instead of scrolling through the file on screen.";
const INSPECT_DESC: &str = "Look at where rows would go: the sheets, tables and header row of a workbook open in Excel (give workbook, part of its name) or of a spreadsheet file (give file). With neither, lists the workbooks open in Excel. On Windows a file that isn't open is opened in Excel.";
const PREVIEW_DESC: &str = "Prepare a fill: read every row of the source file, build destination rows with the plan (done in code, so it works for thousands of rows) and line them up under the destination's headers. Nothing is written. Returns a preview: row count, the first rows, columns left blank, rows dropped. Tell the user the preview in a short sentence and ask them to confirm; then finish. Plan columns' `to` must match destination headers (case and punctuation ignored); if the destination sheet is empty, they become its headers. Cleaning steps: STEPS.";
const CONFIRM_DESC: &str = "Write the previewed rows, only after the user said yes in a new request. Rows are added below the existing ones (inside the table when there is one).";
const UNDO_DESC: &str = "Undo the last spreadsheet fill (fill_confirm or run_job) and nothing else: removes the rows it added (or restores the file from the backup copy made before writing). Never for undoing clicks, keys or anything else on the screen.";
const SAVE_JOB_DESC: &str = "Save the last fill as a named job, so the user can later ask for it again by name, or on a newer file. Use it when the user asks to save or reuse a fill.";
const RUN_JOB_DESC: &str = "Repeat a saved job on the newest matching file (or the file given): it prepares a preview like fill_preview, then ask the user to confirm.";

pub fn tools() -> Vec<(&'static str, String, Value)> {
    let target = json!({
        "type": "object",
        "description": "The destination.",
        "properties": {
            "file": { "type": "string", "description": "Path of an .xlsx or .csv file." },
            "workbook": { "type": "string", "description": "Name, or part of it, of a workbook open in Excel." },
            "sheet": { "type": "string" },
            "table": { "type": "string", "description": "An Excel table (ListObject) on the sheet." }
        }
    });
    let plan = json!({
        "type": "object",
        "properties": {
            "columns": {
                "type": "array",
                "description": "One per destination column, in any order.",
                "items": {
                    "type": "object",
                    "properties": {
                        "to": { "type": "string", "description": "Destination header." },
                        "from": { "type": "string", "description": "Source header." },
                        "join": { "type": "array", "items": { "type": "string" }, "description": "Source headers joined with sep (default a space)." },
                        "sep": { "type": "string" },
                        "value": { "type": "string", "description": "Fixed value for every row." },
                        "clean": { "type": "array", "items": { "type": "string" }, "description": "Cleaning steps in order." }
                    },
                    "required": ["to"]
                }
            },
            "filter": {
                "type": "array",
                "description": "Keep only rows passing all of these. column is a destination or source header.",
                "items": {
                    "type": "object",
                    "properties": {
                        "column": { "type": "string" },
                        "op": { "type": "string", "enum": ["equals", "not_equals", "contains", "not_contains", "empty", "not_empty", "gt", "lt", "gte", "lte", "after", "before", "on_or_after", "on_or_before"] },
                        "value": { "type": "string" }
                    },
                    "required": ["column", "op"]
                }
            },
            "dedupe": { "type": "array", "items": { "type": "string" }, "description": "Destination headers that identify a duplicate; later duplicates are dropped." },
            "required": { "type": "array", "items": { "type": "string" }, "description": "Destination headers that must not be empty; rows missing them are skipped." },
            "sort": { "type": "object", "properties": { "column": { "type": "string" }, "descending": { "type": "boolean" } }, "required": ["column"] }
        },
        "required": ["columns"]
    });
    vec![
        ("find_files", FIND_DESC.into(), json!({ "type": "object", "properties": {
            "query": { "type": "string" },
            "extensions": { "type": "array", "items": { "type": "string" } }
        } })),
        ("read_file", READ_DESC.into(), json!({ "type": "object", "properties": {
            "path": { "type": "string" },
            "sheet": { "type": "string" }
        }, "required": ["path"] })),
        ("inspect_sheet", INSPECT_DESC.into(), json!({ "type": "object", "properties": {
            "workbook": { "type": "string" },
            "file": { "type": "string" }
        } })),
        ("fill_preview", PREVIEW_DESC.replace("STEPS", data::CLEAN_STEPS), json!({ "type": "object", "properties": {
            "source": { "type": "string", "description": "Path of the source data file." },
            "source_sheet": { "type": "string" },
            "plan": plan,
            "target": target
        }, "required": ["source", "plan", "target"] })),
        ("fill_confirm", CONFIRM_DESC.into(), json!({ "type": "object", "properties": {} })),
        ("undo_fill", UNDO_DESC.into(), json!({ "type": "object", "properties": {} })),
        ("save_job", SAVE_JOB_DESC.into(), json!({ "type": "object", "properties": {
            "name": { "type": "string", "description": "A short name the user can say, like \"weekly orders\"." }
        }, "required": ["name"] })),
        ("run_job", RUN_JOB_DESC.into(), json!({ "type": "object", "properties": {
            "name": { "type": "string" },
            "file": { "type": "string", "description": "Use this source file instead of the newest match." }
        }, "required": ["name"] })),
    ]
}

/// What a tool call produced: text for the AI, and a line for the activity log.
pub struct Outcome {
    pub text: String,
    pub log: Option<String>,
    pub caption: Option<String>,
}

fn out(text: String) -> Outcome {
    Outcome { text, log: None, caption: None }
}

/// Run one of the spreadsheet tools.
pub fn run_tool(name: &str, input: &Value) -> Result<Outcome> {
    let s = |k: &str| input[k].as_str().map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
    match name {
        "find_files" => {
            let exts: Vec<String> = input["extensions"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default();
            let found = crate::read_ahead::find_files(&s("query").unwrap_or_default(), &exts);
            if found.is_empty() {
                return Ok(out("No matching data files in Downloads, Desktop or Documents.".into()));
            }
            let mut t = String::new();
            for f in found {
                let when: chrono::DateTime<chrono::Local> = f.modified.into();
                t.push_str(&format!("{} ({} KB, modified {})\n", f.path.display(), f.size.div_ceil(1024), when.format("%Y-%m-%d %H:%M")));
            }
            Ok(out(t))
        }
        "read_file" => {
            let path = PathBuf::from(s("path").context("give path")?);
            // A file that holds passwords or keys: only on the user's spoken yes (door.rs).
            if crate::guard::secret_path(&path.to_string_lossy()) {
                let name = file_name(&path);
                crate::door::ask_for_call(&format!("Should I open {name}? It may hold passwords or keys."), &format!("read {name}"))?;
            }
            let t = crate::read_ahead::read_table(&path, s("sheet").as_deref())?;
            let mut text = format!("{}", path.display());
            if let Some(sheet) = &t.sheet {
                text.push_str(&format!(", sheet \"{sheet}\" (sheets: {})", t.sheets.join(", ")));
            }
            text.push_str(&format!("\n{} rows. Headers: {}\nFirst rows:\n{}", t.rows.len(), t.headers.join(", "), data::sample_text(&t.headers, &t.rows, 5)));
            // What the AI now knows from the file, for the door's check on pages it opens.
            crate::door::note_read(&text);
            Ok(Outcome { log: Some(format!("Read {} ({} rows)", file_name(&path), t.rows.len())), ..out(text) })
        }
        "inspect_sheet" => inspect(s("workbook"), s("file")),
        "fill_preview" => {
            let spec = JobSpec {
                source: s("source").context("give source")?,
                source_sheet: s("source_sheet"),
                plan: serde_json::from_value(input["plan"].clone()).context("plan isn't in the expected shape")?,
                target: serde_json::from_value(input["target"].clone()).unwrap_or_default(),
            };
            preview(spec)
        }
        "fill_confirm" => confirm(),
        "undo_fill" => undo(),
        "save_job" => save_job(&s("name").context("give name")?),
        "run_job" => run_job(&s("name").context("give name")?, s("file")),
        _ => bail!("unknown tool {name}"),
    }
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| p.display().to_string())
}

// ---------- destinations ----------

fn inspect(workbook: Option<String>, file: Option<String>) -> Result<Outcome> {
    if workbook.is_none() && file.is_none() {
        let books = excel::list(None, None)?;
        if books.is_empty() {
            return Ok(out("No workbooks are open in Excel. Give a file to look at a spreadsheet file.".into()));
        }
        return Ok(out(books.iter().map(describe_book).collect::<Vec<_>>().join("\n")));
    }
    if let Some(f) = &file {
        let path = PathBuf::from(f);
        if let Some(book) = excel::find_or_open(&path)? {
            return Ok(out(describe_book(&book)));
        }
        let t = data::read_table(&path, None)?;
        let mut text = format!("{}", path.display());
        if !t.sheets.is_empty() {
            text.push_str(&format!(", sheets: {}", t.sheets.join(", ")));
            for sheet in &t.sheets {
                let st = data::read_table(&path, Some(sheet))?;
                text.push_str(&format!("\n- {sheet}: headers in row {}: {} ({} rows under them)", st.header_row, st.headers.join(", "), st.rows.len()));
            }
        } else {
            text.push_str(&format!("\nHeaders: {} ({} rows)", t.headers.join(", "), t.rows.len()));
        }
        return Ok(out(text));
    }
    let books = excel::list(workbook.as_deref(), None)?;
    if books.is_empty() {
        bail!("no workbook open in Excel matches \"{}\"", workbook.unwrap_or_default());
    }
    Ok(out(books.iter().map(describe_book).collect::<Vec<_>>().join("\n")))
}

fn describe_book(b: &excel::Book) -> String {
    let mut t = format!("Workbook \"{}\" ({}), active sheet {}", b.name, if b.full.contains(['\\', '/']) { b.full.as_str() } else { "not saved yet" }, b.active);
    for s in &b.sheets {
        let g = sheet_table(s);
        if g.headers.is_empty() {
            t.push_str(&format!("\n- sheet {}: empty", s.name));
        } else {
            t.push_str(&format!("\n- sheet {}: headers in row {}: {}", s.name, g.header_row, g.headers.join(", ")));
        }
    }
    for tb in &b.tables {
        t.push_str(&format!("\n- table {} on sheet {}: {} ({} rows)", tb.name, tb.sheet, tb.headers.join(", "), tb.data_rows));
    }
    t
}

fn sheet_table(s: &excel::Sheet) -> Table {
    data::table_from_grid(s.rows.clone(), s.r0, s.c0)
}

/// Resolve a target to a destination with headers.
fn resolve(target: &Target) -> Result<Dest> {
    let book = match (&target.file, &target.workbook) {
        (Some(f), _) => excel::find_or_open(Path::new(f))?,
        (None, Some(w)) => {
            let mut books = excel::list(Some(w), None)?;
            if books.is_empty() {
                bail!("no workbook open in Excel matches \"{w}\"");
            }
            if books.len() > 1 {
                bail!("several open workbooks match \"{w}\": {}", books.iter().map(|b| b.name.as_str()).collect::<Vec<_>>().join(", "));
            }
            Some(books.remove(0))
        }
        (None, None) => bail!("target needs a file or a workbook"),
    };
    if let Some(b) = book {
        return excel_dest(&b, target);
    }
    let path = PathBuf::from(target.file.clone().unwrap_or_default());
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    match ext.as_str() {
        "xlsx" => {
            if !path.exists() {
                bail!("{} doesn't exist", path.display());
            }
            let t = data::read_table(&path, target.sheet.as_deref())?;
            let sheet = t.sheet.clone().unwrap_or_default();
            let table = xlsx_table(&path, &sheet, target.table.as_deref(), t.header_row)?;
            Ok(Dest {
                label: format!("{} › {sheet}", file_name(&path)),
                kind: Kind::Xlsx(path),
                sheet,
                table,
                headers: t.headers,
                header_row: t.header_row.max(1),
                first_col: t.first_col.max(1),
            })
        }
        "csv" | "tsv" | "txt" => {
            let t = if path.exists() { data::read_table(&path, None)? } else { Table::default() };
            Ok(Dest { label: file_name(&path), kind: Kind::Csv(path), sheet: String::new(), table: None, headers: t.headers, header_row: 1, first_col: 1 })
        }
        "xlsm" | "xls" | "xlsb" | "ods" => bail!("Panoram can only change .{ext} files through Excel; open it in Excel and try again"),
        _ => bail!("Panoram can write to .xlsx and .csv files, or a workbook open in Excel"),
    }
}

fn excel_dest(b: &excel::Book, target: &Target) -> Result<Dest> {
    let kind = Kind::Excel { workbook: b.full.clone(), saved: b.full.contains(['\\', '/']) };
    // A table named in the target, or the only table on the chosen sheet.
    let table = match &target.table {
        Some(want) => Some(
            b.tables
                .iter()
                .find(|t| data::norm(&t.name) == data::norm(want))
                .with_context(|| format!("no table named \"{want}\"; tables: {}", b.tables.iter().map(|t| t.name.as_str()).collect::<Vec<_>>().join(", ")))?,
        ),
        None => {
            let on: Vec<&excel::ListTable> = b.tables.iter().filter(|t| target.sheet.as_ref().is_none_or(|s| data::norm(&t.sheet) == data::norm(s))).collect();
            let sheet_named = target.sheet.is_some();
            if on.len() == 1 && (sheet_named || b.tables.len() == 1) { Some(on[0]) } else { None }
        }
    };
    if let Some(t) = table {
        return Ok(Dest {
            label: format!("{} › {} (table {})", b.name, t.sheet, t.name),
            kind,
            sheet: t.sheet.clone(),
            table: Some(t.name.clone()),
            headers: t.headers.clone(),
            header_row: t.header_row,
            first_col: t.first_col,
        });
    }
    let sheet = match &target.sheet {
        Some(want) => b
            .sheets
            .iter()
            .find(|s| data::norm(&s.name) == data::norm(want))
            .with_context(|| format!("no sheet named \"{want}\"; sheets: {}", b.sheets.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", ")))?,
        None => b.sheets.iter().find(|s| s.name == b.active).or(b.sheets.first()).context("the workbook has no sheets")?,
    };
    let g = sheet_table(sheet);
    Ok(Dest {
        label: format!("{} › {}", b.name, sheet.name),
        kind,
        sheet: sheet.name.clone(),
        table: None,
        headers: g.headers,
        header_row: g.header_row.max(1),
        first_col: g.first_col.max(1),
    })
}

/// The table on an .xlsx sheet whose header row is `header_row` (or the named one).
fn xlsx_table(path: &Path, sheet: &str, want: Option<&str>, header_row: u32) -> Result<Option<String>> {
    let book = umya_spreadsheet::reader::xlsx::read(path).map_err(|e| anyhow::anyhow!("can't open {}: {e:?}", path.display()))?;
    let Some(ws) = book.get_sheet_by_name(sheet) else { return Ok(None) };
    let tables = ws.get_tables();
    if let Some(w) = want {
        return tables
            .iter()
            .find(|t| data::norm(t.get_name()) == data::norm(w))
            .map(|t| Some(t.get_name().to_string()))
            .with_context(|| format!("no table named \"{w}\" on {sheet}"));
    }
    Ok(tables.iter().find(|t| *t.get_area().0.get_row_num() == header_row).map(|t| t.get_name().to_string()))
}

// ---------- preview, write, undo ----------

fn preview(spec: JobSpec) -> Result<Outcome> {
    let src_path = PathBuf::from(&spec.source);
    let src = data::read_table(&src_path, spec.source_sheet.as_deref())?;
    let applied = data::apply(&spec.plan, &src)?;
    let dest = resolve(&spec.target)?;
    // Line the plan's columns up under the destination's headers.
    let (rows, new_headers, blank) = if dest.headers.is_empty() {
        (applied.rows.clone(), Some(applied.headers.clone()), Vec::new())
    } else {
        let mut at = Vec::new();
        for h in &applied.headers {
            let i = dest
                .headers
                .iter()
                .position(|d| data::norm(d) == data::norm(h))
                .with_context(|| format!("the destination has no column \"{h}\"; its headers are: {}", dest.headers.join(", ")))?;
            at.push(i);
        }
        let blank: Vec<String> = dest.headers.iter().enumerate().filter(|(i, _)| !at.contains(i)).map(|(_, h)| h.clone()).collect();
        let rows = applied
            .rows
            .iter()
            .map(|r| {
                let mut out = vec![Cell::Text(String::new()); dest.headers.len()];
                for (v, &i) in r.iter().zip(&at) {
                    out[i] = v.clone();
                }
                out
            })
            .collect();
        (rows, None, blank)
    };
    if rows.is_empty() {
        bail!("no rows are left after the plan ({} filtered out, {} duplicates, {} missing a required value)", applied.filtered, applied.duplicates, applied.missing_required);
    }
    let headers = new_headers.clone().unwrap_or_else(|| dest.headers.clone());
    let shown: Vec<Vec<String>> = rows.iter().take(5).map(|r| r.iter().map(Cell::text).collect()).collect();
    let mut text = format!("Preview, nothing written yet: {} rows from {} into {}", rows.len(), file_name(&src_path), dest.label);
    match &dest.kind {
        Kind::Excel { .. } => text.push_str(", below the last filled row."),
        Kind::Xlsx(_) | Kind::Csv(_) => text.push_str(" (the file is edited directly after a backup copy is made; it must not be open in another program)."),
    }
    if new_headers.is_some() {
        text.push_str(" The sheet is empty, so the plan's column names become its headers.");
    }
    if !blank.is_empty() {
        text.push_str(&format!(" Left blank: {}.", blank.join(", ")));
    }
    let mut dropped = Vec::new();
    if applied.filtered > 0 {
        dropped.push(format!("{} by the filter", applied.filtered));
    }
    if applied.duplicates > 0 {
        dropped.push(format!("{} duplicates", applied.duplicates));
    }
    if applied.missing_required > 0 {
        dropped.push(format!("{} missing a required value", applied.missing_required));
    }
    if !dropped.is_empty() {
        text.push_str(&format!(" Dropped: {}.", dropped.join(", ")));
    }
    if !applied.problems.is_empty() {
        text.push_str(&format!(" Values left as they were because a step couldn't read them: {}.", applied.problems.join("; ")));
    }
    text.push_str(&format!("\nFirst rows:\n{}", data::sample_text(&headers, &shown, 5)));
    text.push_str("Tell the user what will be added and ask them to confirm; call fill_confirm only after they say yes.");
    let n = rows.len();
    let label = dest.label.clone();
    PENDING.put(Pending { dest, rows, new_headers, job: spec });
    Ok(Outcome {
        text,
        log: Some(format!("Ready to add {n} rows to {label}")),
        caption: Some(format!("Ready to add {n} rows to {label}. Should I go ahead?")),
    })
}

fn confirm() -> Result<Outcome> {
    let Some((backup, adds, label, excel)) = PENDING.with(|p| p.map(|p| (backup_path(&p.dest), p.rows.len() as u64, p.dest.label.clone(), matches!(p.dest.kind, Kind::Excel { .. })))) else {
        bail!("there is no previewed fill; call fill_preview first")
    };
    // Through the door, judged by what the write does (docs/ACTIONS.md, "Judged in context"): a
    // fill only adds rows below the existing ones, so it's ordinary while it can be undone
    // (Excel removes the rows; a file is restored from its backup copy). Without a backup copy of
    // a file it can't be, and the user is asked first.
    let can_undo = excel || backup.is_some();
    let write = crate::door::Write { adds, overwrites: 0, removes: 0, can_undo };
    crate::door::write(&write, &label)?;
    let p = PENDING.take().context("the previewed fill was taken while waiting for the yes")?;
    let n = p.rows.len() as u32;
    let cols = p.rows.first().map_or(0, |r| r.len()) as u32;
    let (row, first_col) = match &p.dest.kind {
        Kind::Excel { workbook, saved } => {
            let at = excel::write(workbook, &p.dest, &p.rows, p.new_headers.as_deref(), if *saved { backup.as_deref() } else { None })?;
            (at.0, at.1)
        }
        Kind::Xlsx(path) => {
            copy_backup(path, backup.as_deref())?;
            (xlsx_write(path, &p.dest, &p.rows, p.new_headers.as_deref())?, p.dest.first_col)
        }
        Kind::Csv(path) => {
            copy_backup(path, backup.as_deref())?;
            csv_write(path, &p.rows, p.new_headers.as_deref())?;
            (0, 1)
        }
    };
    crate::saved::record(crate::saved::Step::Fill(p.job.clone()));
    let label = p.dest.label.clone();
    let saved_note = if matches!(p.dest.kind, Kind::Excel { .. }) { " The workbook isn't saved; the user can review and save it." } else { "" };
    LAST.put(Done { dest: p.dest, row, first_col, rows: n, cols, headers_written: p.new_headers.is_some(), backup, job: p.job, at: chrono::Local::now() });
    Ok(Outcome {
        text: format!("Added {n} rows to {label}{}.{saved_note} undo_fill reverses it; save_job saves it to repeat later.", if row > 0 { format!(" (rows {row} to {})", row + n - 1) } else { String::new() }),
        log: Some(format!("Added {n} rows to {label}")),
        caption: None,
    })
}

fn undo() -> Result<Outcome> {
    let Some(d) = LAST.take() else { bail!("there is no fill to undo") };
    let undone = match &d.dest.kind {
        Kind::Excel { workbook, .. } => excel::undo(workbook, &d.dest, d.row, d.first_col, d.rows, d.cols, d.headers_written),
        Kind::Xlsx(path) | Kind::Csv(path) => d
            .backup
            .as_ref()
            .context("no backup copy was made")
            .and_then(|b| std::fs::copy(b, path).map(|_| ()).with_context(|| format!("can't restore {}; is it open in another program?", path.display()))),
    };
    // Not undone: it stays to undo later.
    if let Err(e) = undone {
        LAST.put(d);
        return Err(e);
    }
    let label = d.dest.label.clone();
    let n = d.rows;
    // The job stays saveable, but there's nothing left to undo.
    let job = d.job.clone();
    UNDONE.lock().unwrap().replace(job);
    Ok(Outcome { text: format!("Removed the {n} rows added to {label}."), log: Some(format!("Undid the fill of {label}")), caption: None })
}

/// The last fill's job after an undo, so "save that as a job" still works.
static UNDONE: Mutex<Option<JobSpec>> = Mutex::new(None);

fn backup_path(dest: &Dest) -> Option<PathBuf> {
    let name = match &dest.kind {
        Kind::Excel { workbook, .. } => file_name(Path::new(workbook)),
        Kind::Xlsx(p) | Kind::Csv(p) => file_name(p),
    };
    let dir = crate::config::app_dir().join("backups");
    std::fs::create_dir_all(&dir).ok()?;
    prune_backups(&dir);
    Some(dir.join(format!("{} {}", chrono::Local::now().format("%Y-%m-%d %H%M%S"), name)))
}

/// Keep the 30 newest backup copies.
fn prune_backups(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    files.sort();
    let extra = files.len().saturating_sub(30);
    for f in files.into_iter().take(extra) {
        let _ = std::fs::remove_file(f);
    }
}

fn copy_backup(path: &Path, backup: Option<&Path>) -> Result<()> {
    if let (Some(b), true) = (backup, path.exists()) {
        std::fs::copy(path, b).with_context(|| format!("can't make a backup copy of {}", path.display()))?;
    }
    Ok(())
}

/// Append to an .xlsx sheet below the last row under the headers; returns the first row written.
fn xlsx_write(path: &Path, dest: &Dest, rows: &[Vec<Cell>], new_headers: Option<&[String]>) -> Result<u32> {
    let current = data::read_table(path, Some(&dest.sheet))?;
    let mut book = umya_spreadsheet::reader::xlsx::read(path).map_err(|e| anyhow::anyhow!("can't open {}: {e:?}", path.display()))?;
    let ws = book.get_sheet_by_name_mut(&dest.sheet).with_context(|| format!("no sheet {}", dest.sheet))?;
    let c0 = dest.first_col;
    let mut row = if current.headers.is_empty() { dest.header_row } else { current.next_row.max(dest.header_row + 1) };
    if let Some(h) = new_headers {
        for (k, v) in h.iter().enumerate() {
            ws.get_cell_mut((c0 + k as u32, row)).set_value_string(v.clone());
        }
        row += 1;
    }
    let first = row;
    for r in rows {
        for (k, v) in r.iter().enumerate() {
            let cell = ws.get_cell_mut((c0 + k as u32, row));
            match v {
                Cell::Num(n) => {
                    cell.set_value_number(*n);
                }
                Cell::Text(t) if !t.is_empty() => {
                    cell.set_value_string(t.clone());
                }
                _ => {}
            }
        }
        row += 1;
    }
    let last = row - 1;
    if let Some(name) = &dest.table {
        if let Some(t) = ws.get_tables_mut().iter_mut().find(|t| t.get_name() == name) {
            let (a, b) = t.get_area().clone();
            if last > *b.get_row_num() {
                t.set_area(((*a.get_col_num(), *a.get_row_num()), (*b.get_col_num(), last)));
            }
        }
    }
    let tmp = path.with_extension("panoram-tmp.xlsx");
    umya_spreadsheet::writer::xlsx::write(&book, &tmp).map_err(|e| anyhow::anyhow!("can't write the workbook: {e:?}"))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        anyhow::anyhow!("can't replace {} ({e}); is it open in another program?", path.display())
    })?;
    Ok(first)
}

fn csv_write(path: &Path, rows: &[Vec<Cell>], new_headers: Option<&[String]>) -> Result<()> {
    let existing = std::fs::read(path).unwrap_or_default();
    let text = String::from_utf8_lossy(&existing);
    let delim = if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("tsv")) || text.lines().next().is_some_and(|l| l.contains('\t') && !l.contains(',')) {
        b'\t'
    } else if text.lines().next().is_some_and(|l| l.matches(';').count() > l.matches(',').count()) {
        b';'
    } else {
        b','
    };
    let mut buf = Vec::new();
    if !existing.is_empty() && !existing.ends_with(b"\n") {
        buf.extend_from_slice(b"\r\n");
    }
    {
        let mut w = csv::WriterBuilder::new().delimiter(delim).terminator(csv::Terminator::CRLF).from_writer(&mut buf);
        if let Some(h) = new_headers {
            w.write_record(h)?;
        }
        for r in rows {
            w.write_record(r.iter().map(Cell::text))?;
        }
        w.flush()?;
    }
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path).with_context(|| format!("can't open {}; is it open in another program?", path.display()))?;
    f.write_all(&buf)?;
    Ok(())
}

/// A cell as Excel should receive it: numbers as numbers, empty as nothing, and text that Excel
/// would turn into something else (a formula, a number losing its leading zeros) kept as text.
fn excel_value(c: &Cell) -> Value {
    match c {
        Cell::Num(n) => json!(n),
        Cell::Text(t) if t.is_empty() => Value::Null,
        Cell::Text(t) => {
            let formula = t.starts_with(['=', '+', '@']) || (t.starts_with('-') && !t[1..].starts_with(|c: char| c.is_ascii_digit()));
            let zeros = t.len() > 1 && t.starts_with('0') && !t.starts_with("0.") && t.chars().all(|c| c.is_ascii_digit());
            if formula || zeros { json!(format!("'{t}")) } else { json!(t) }
        }
    }
}

// ---------- saved jobs ----------

fn jobs_dir() -> PathBuf {
    crate::config::app_dir().join("jobs")
}

/// "Orders 2026-12-14 (2).csv" → "orders": the part that stays the same from week to week.
fn file_pattern(name: &str) -> String {
    let stem = Path::new(name).file_stem().and_then(|s| s.to_str()).unwrap_or(name).to_lowercase();
    let mut out = String::new();
    for w in stem.split(|c: char| !c.is_alphanumeric()) {
        if w.is_empty() || w.chars().any(|c| c.is_ascii_digit()) || MONTH_WORDS.contains(&w) {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(w);
    }
    out
}

const MONTH_WORDS: &[&str] = &[
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "sept", "oct", "nov", "dec", "january", "february", "march", "april", "june", "july", "august", "september", "october", "november", "december", "copy",
];

fn job_key(name: &str) -> String {
    let k: String = name.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect();
    k.split('-').filter(|s| !s.is_empty() && *s != "job").collect::<Vec<_>>().join("-")
}

fn save_job(name: &str) -> Result<Outcome> {
    let spec = LAST.with(|d| d.map(|d| d.job.clone())).or_else(|| UNDONE.lock().unwrap().clone());
    let spec = spec.context("there is no finished fill to save; do a fill first")?;
    let src = PathBuf::from(&spec.source);
    let job = Job {
        name: name.to_string(),
        folder: src.parent().map(|p| p.display().to_string()).unwrap_or_default(),
        pattern: file_pattern(&file_name(&src)),
        ext: src.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase(),
        last_source: Some(spec.source.clone()),
        spec,
    };
    let key = job_key(name);
    if key.is_empty() {
        bail!("give the job a name with letters in it");
    }
    std::fs::create_dir_all(jobs_dir())?;
    std::fs::write(jobs_dir().join(format!("{key}.json")), serde_json::to_string_pretty(&job)?)?;
    Ok(Outcome {
        text: format!("Saved the job \"{name}\". Next time the user can ask for the {name} job in any words, and it uses the newest file like {}.", file_name(&src)),
        log: Some(format!("Saved job \"{name}\"")),
        caption: None,
    })
}

fn load_jobs() -> Vec<Job> {
    let Ok(rd) = std::fs::read_dir(jobs_dir()) else { return Vec::new() };
    rd.flatten().filter_map(|e| serde_json::from_str(&std::fs::read_to_string(e.path()).ok()?).ok()).collect()
}

/// What the spreadsheet tools have done this session, for the AI's request text: a fill waiting
/// for a yes, and the last fill written. Without it, a task that was interrupted right after a
/// write leaves the next one believing nothing was written.
pub fn state_note() -> Option<String> {
    let mut parts = Vec::new();
    if let Some(p) = PENDING.with(|p| p.map(|p| (p.rows.len(), p.dest.label.clone()))) {
        parts.push(format!("A previewed fill is waiting for the user's yes: {} rows into {}. fill_confirm writes it.", p.0, p.1));
    }
    if let Some(d) = LAST.with(|d| d.map(|d| (d.rows, d.dest.label.clone(), d.row, d.at))) {
        let rows = if d.2 > 0 { format!(" (rows {} to {})", d.2, d.2 + d.0 - 1) } else { String::new() };
        parts.push(format!(
            "The last fill was written at {}: {} rows added to {}{rows}. undo_fill removes them; save_job saves it as a job.",
            d.3.format("%H:%M"),
            d.0,
            d.1
        ));
    }
    if parts.is_empty() { None } else { Some(parts.join(" ")) }
}

/// Leaves a previewed fill of `rows` rows into `label` for this thread's task (lanes tests).
#[cfg(test)]
pub fn preview_for_test(label: &str, rows: usize) {
    let dest = Dest { kind: Kind::Csv(PathBuf::from(label)), label: label.into(), sheet: String::new(), table: None, headers: vec![], header_row: 1, first_col: 1 };
    let job = JobSpec { source: String::new(), source_sheet: None, plan: Plan::default(), target: Target::default() };
    PENDING.put(Pending { dest, rows: vec![vec![]; rows], new_headers: None, job });
}

/// Takes every fill left by tasks that ended (lanes tests).
#[cfg(test)]
pub fn clear_for_test() {
    while PENDING.take().is_some() {}
}

/// Saved job names, for the AI's request text.
pub fn job_names() -> Vec<String> {
    let mut v: Vec<String> = load_jobs().into_iter().map(|j| j.name).collect();
    v.sort();
    v
}

fn run_job(name: &str, file: Option<String>) -> Result<Outcome> {
    let jobs = load_jobs();
    let key = job_key(name);
    let job = jobs
        .iter()
        .find(|j| job_key(&j.name) == key)
        .or_else(|| jobs.iter().find(|j| job_key(&j.name).contains(&key) || key.contains(&job_key(&j.name))))
        .with_context(|| format!("no saved job called \"{name}\"; saved jobs: {}", jobs.iter().map(|j| j.name.as_str()).collect::<Vec<_>>().join(", ")))?;
    let source = match file {
        Some(f) => f,
        None => newest_match(job).with_context(|| format!("no file like \"{}\" in {}", job.pattern, job.folder))?,
    };
    let mut spec = job.spec.clone();
    spec.source = source.clone();
    let mut o = preview(spec)?;
    if job.last_source.as_deref() == Some(source.as_str()) {
        o.text.push_str(&format!("\nNote: this is the same file the job used last time ({}); check with the user that it isn't a repeat.", file_name(Path::new(&source))));
    }
    // Remember which file the job used, so the next run can tell a new file from a repeat.
    let mut updated = job.clone();
    updated.last_source = Some(source);
    let _ = std::fs::write(jobs_dir().join(format!("{}.json", job_key(&job.name))), serde_json::to_string_pretty(&updated).unwrap_or_default());
    Ok(o)
}

/// The newest file like `path` (the same name once dates, numbers and copies are dropped, the same
/// extension) in its folder or in Downloads: next week's export in place of this week's. None when
/// nothing like it is there.
pub fn newest_like(path: &str) -> Option<String> {
    let p = Path::new(path);
    let job = Job {
        name: String::new(),
        spec: JobSpec { source: path.to_string(), source_sheet: None, plan: Plan::default(), target: Target::default() },
        folder: p.parent().map(|d| d.display().to_string()).unwrap_or_default(),
        pattern: file_pattern(&file_name(p)),
        ext: p.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase(),
        last_source: None,
    };
    if job.pattern.is_empty() {
        return p.exists().then(|| path.to_string());
    }
    newest_match(&job)
}

/// Repeats a fill a saved task keeps, with no AI: on the newest file like its source, previewed
/// and written, asking through the door only if the write needs it.
pub fn run_fill_saved(spec: &JobSpec) -> Result<String> {
    let mut spec = spec.clone();
    if let Some(newer) = newest_like(&spec.source) {
        spec.source = newer;
    }
    preview(spec)?;
    confirm().map(|o| o.log.unwrap_or(o.text))
}

/// The newest file in the job's folder whose name matches its pattern (then Downloads, where
/// a new export usually lands).
fn newest_match(job: &Job) -> Option<String> {
    let mut dirs: Vec<PathBuf> = vec![PathBuf::from(&job.folder)];
    if let Some(d) = crate::user_dirs::download_dir() {
        dirs.push(d);
    }
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    for d in dirs {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            let name = file_name(&p);
            let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
            if ext != job.ext || name.starts_with("~$") || file_pattern(&name) != job.pattern {
                continue;
            }
            let Ok(t) = e.metadata().and_then(|m| m.modified()) else { continue };
            if best.as_ref().is_none_or(|(bt, _)| t > *bt) {
                best = Some((t, p));
            }
        }
    }
    best.map(|(_, p)| p.display().to_string())
}

mod excel;
pub mod ops;
pub mod work;

/// `panoram --sheets-test`: fill a sheet and a table through real Excel, check what landed, undo
/// both, then close the test workbook (and Excel, if the test started it).
pub fn excel_selftest() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("panoram-excel-test-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir)?;
    let src = dir.join("export.csv");
    std::fs::write(&src, "Customer,Total,Date\nann lee,\"$1,200\",12/1/2026\nbob ray,15,12/2/2026\n")?;
    let dest = dir.join("panoram-fill-test.xlsx");
    let mut book = umya_spreadsheet::new_file();
    let ws = book.get_sheet_mut(&0).context("no sheet")?;
    for (i, h) in ["Name", "Amount", "Day"].iter().enumerate() {
        ws.get_cell_mut((i as u32 + 1, 1)).set_value_string(*h);
    }
    ws.get_cell_mut((1, 2)).set_value_string("Existing");
    umya_spreadsheet::writer::xlsx::write(&book, &dest).map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let full = std::fs::canonicalize(&dest)?.display().to_string().trim_start_matches(r"\\?\").to_string();
    let excel_was_running = excel::run_ps("try { [void][Runtime.InteropServices.Marshal]::GetActiveObject('Excel.Application'); '{\"r\":true}' } catch { '{\"r\":false}' }", &[])?["r"] == true;
    let plan = json!({ "columns": [
        { "to": "Name", "from": "Customer", "clean": ["title"] },
        { "to": "Amount", "from": "Total", "clean": ["number"] },
        { "to": "Day", "from": "Date", "clean": ["date:MM/DD/YYYY"] }
    ] });
    let spec = |table: Option<&str>| JobSpec {
        source: src.display().to_string(),
        source_sheet: None,
        plan: serde_json::from_value(plan.clone()).unwrap(),
        target: Target { file: Some(dest.display().to_string()), table: table.map(String::from), sheet: table.map(|_| "T".into()), ..Default::default() },
    };
    let result = (|| -> Result<()> {
        // A plain sheet.
        let o = preview(spec(None))?;
        println!("preview: {}", o.text.lines().next().unwrap_or(""));
        let o = confirm()?;
        println!("confirm: {}", o.text);
        anyhow::ensure!(o.text.contains("rows 3 to 4"), "wrote somewhere unexpected");
        let b = excel::list(Some("panoram-fill-test"), None)?.pop().context("test workbook not open")?;
        let rows = &b.sheets[0].rows;
        println!("sheet now: {rows:?}");
        anyhow::ensure!(rows.len() >= 4 && rows[2][0] == "Ann Lee" && rows[2][1] == "1200", "unexpected values");
        undo()?;
        let b = excel::list(Some("panoram-fill-test"), None)?.pop().context("test workbook not open")?;
        anyhow::ensure!(b.sheets[0].rows.len() == 2, "undo left rows: {:?}", b.sheets[0].rows);
        println!("sheet undo: ok");

        // A table with something right below it, so rows must be inserted.
        excel::run_ps(
            r#"param([string]$F)
$wb = Book $F
$ws = $wb.Worksheets.Add()
$ws.Name = 'T'
$ws.Cells(1,1).Value2 = 'Name'; $ws.Cells(1,2).Value2 = 'Amount'; $ws.Cells(1,3).Value2 = 'Day'; $ws.Cells(2,1).Value2 = 'Existing'
$lo = $ws.ListObjects.Add(1, $ws.Range('A1:C2'), $null, 1)
$lo.Name = 'Orders'
$ws.Cells(4,1).Value2 = 'Notes below the table'
'{"ok":true}'"#,
            &[&full],
        )?;
        preview(spec(Some("Orders")))?;
        println!("table confirm: {}", confirm()?.text);
        let b = excel::list(Some("panoram-fill-test"), None)?.pop().context("test workbook not open")?;
        let t = b.tables.iter().find(|t| t.name == "Orders").context("table gone")?;
        let sheet = b.sheets.iter().find(|s| s.name == "T").context("sheet T gone")?;
        println!("table rows: {}, sheet: {:?}", t.data_rows, sheet.rows);
        anyhow::ensure!(t.data_rows == 3, "table has {} rows", t.data_rows);
        anyhow::ensure!(sheet.rows.iter().any(|r| r[0] == "Notes below the table"), "the note under the table was overwritten");
        undo()?;
        let b = excel::list(Some("panoram-fill-test"), None)?.pop().context("test workbook not open")?;
        let t = b.tables.iter().find(|t| t.name == "Orders").context("table gone")?;
        anyhow::ensure!(t.data_rows == 1, "undo left {} table rows", t.data_rows);
        println!("table undo: ok");
        Ok(())
    })();
    let quit = if excel_was_running { "" } else { "if ($xl.Workbooks.Count -eq 0) { $xl.Quit() }" };
    let _ = excel::run_ps(&format!("param([string]$F)\n$wb = Book $F\n$xl = $wb.Application\n$wb.Close($false)\n{quit}\n'{{\"ok\":true}}'"), &[&full]);
    let _ = std::fs::remove_dir_all(&dir);
    result?;
    println!("sheets test passed");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_patterns_ignore_dates_and_copies() {
        assert_eq!(file_pattern("Orders 2026-12-14 (2).csv"), "orders");
        assert_eq!(file_pattern("orders_export_Dec_2026.xlsx"), "orders export");
        assert_eq!(file_pattern("Weekly Sales Report - Copy.xlsx"), "weekly sales report");
        assert_eq!(job_key("Weekly Orders job"), "weekly-orders");
    }

    #[test]
    fn excel_values_keep_text_as_text() {
        assert_eq!(excel_value(&Cell::Text("=cmd()".into())), json!("'=cmd()"));
        assert_eq!(excel_value(&Cell::Text("02134".into())), json!("'02134"));
        assert_eq!(excel_value(&Cell::Text("-5".into())), json!("-5"));
        assert_eq!(excel_value(&Cell::Text("- note".into())), json!("'- note"));
        assert_eq!(excel_value(&Cell::Text(String::new())), Value::Null);
        assert_eq!(excel_value(&Cell::Num(2.5)), json!(2.5));
    }

    /// Preview, confirm in a later task, undo and save a job against .xlsx and .csv files.
    #[test]
    fn fill_files_end_to_end() {
        let dir = std::env::temp_dir().join(format!("panoram-sheets-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("export 2026-12-14.csv");
        std::fs::write(&src, "Customer,Total,Date\nann lee,\"$1,200\",12/1/2026\nbob ray,15,12/2/2026\n").unwrap();

        // The destination: an .xlsx with a title and headers in row 3, one existing row.
        let dest = dir.join("tracker.xlsx");
        let mut book = umya_spreadsheet::new_file();
        let ws = book.get_sheet_mut(&0).unwrap();
        ws.get_cell_mut((1, 1)).set_value_string("Sales tracker");
        for (i, h) in ["Name", "Amount", "Day", "Notes"].iter().enumerate() {
            ws.get_cell_mut((i as u32 + 1, 3)).set_value_string(*h);
        }
        ws.get_cell_mut((1, 4)).set_value_string("Existing");
        umya_spreadsheet::writer::xlsx::write(&book, &dest).unwrap();

        let input = json!({
            "source": src.display().to_string(),
            "plan": { "columns": [
                { "to": "Name", "from": "Customer", "clean": ["title"] },
                { "to": "Amount", "from": "Total", "clean": ["number"] },
                { "to": "Day", "from": "Date", "clean": ["date"] }
            ] },
            "target": { "file": dest.display().to_string() }
        });
        // .xlsx files are opened in Excel on Windows when it's installed; test the file path
        // directly instead.
        let spec: JobSpec = JobSpec {
            source: input["source"].as_str().unwrap().into(),
            source_sheet: None,
            plan: serde_json::from_value(input["plan"].clone()).unwrap(),
            target: serde_json::from_value(input["target"].clone()).unwrap(),
        };
        let o = preview_file(spec).unwrap();
        assert!(o.text.contains("2 rows"), "{}", o.text);
        assert!(o.text.contains("Left blank: Notes"), "{}", o.text);
        // Adding rows that can be undone is ordinary (door.rs `write`): no second request.
        let o = confirm().unwrap();
        assert!(o.text.contains("rows 5 to 6"), "{}", o.text);
        let t = data::read_table(&dest, None).unwrap();
        assert_eq!(t.headers, ["Name", "Amount", "Day", "Notes"]);
        assert_eq!(t.rows.len(), 3);
        assert_eq!(t.rows[1][..3], ["Ann Lee", "1200", "2026-12-01"]);

        undo().unwrap();
        assert_eq!(data::read_table(&dest, None).unwrap().rows.len(), 1);

        // A .csv destination with no file yet gets headers.
        let out_csv = dir.join("out.csv");
        let spec = JobSpec {
            source: src.display().to_string(),
            source_sheet: None,
            plan: serde_json::from_value(json!({ "columns": [{ "to": "Who", "from": "Customer" }] })).unwrap(),
            target: Target { file: Some(out_csv.display().to_string()), ..Default::default() },
        };
        preview_file(spec).unwrap();
        confirm().unwrap();
        assert_eq!(std::fs::read_to_string(&out_csv).unwrap(), "Who\r\nann lee\r\nbob ray\r\n");

        let _ = std::fs::remove_dir_all(dir);
    }

    /// The preview path for files, skipping Excel.
    fn preview_file(spec: JobSpec) -> Result<Outcome> {
        FILES_ONLY.with(|f| f.set(true));
        let r = preview(spec);
        FILES_ONLY.with(|f| f.set(false));
        r
    }
}

#[cfg(test)]
thread_local! {
    static FILES_ONLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
