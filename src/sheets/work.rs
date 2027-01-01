//! Spreadsheet plans beyond adding rows (plan V, desktop step 3): the AI gives the operations
//! once ([`ops`]), code runs them on every row, shows a preview, writes on the go-ahead, reads
//! what it wrote back and compares it with the plan, and can undo it.
//!
//! - A workbook open in Excel (Windows) is read and written through Excel, so nothing the person
//!   has unsaved is lost; anything else is read from the file and written into it (.xlsx, .xlsm,
//!   .csv) or into a new file beside it, after a backup copy.
//! - The result goes on a new sheet (the default for workbooks), into a new file (the default for
//!   other files), or replaces the sheet it came from. Replacing asks through the door first,
//!   with how many cells it replaces (door.rs `write`).
//! - Power Query (Windows, Excel 2016 or later): the main model writes the M query, Excel loads
//!   and refreshes it onto a new sheet, and code checks the rows that came out.

use super::ops::{self, Op, Summary};
use super::{excel, file_name, prune_backups, Outcome};
use crate::data::{self, Cell, Table};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// The plan waiting for the go-ahead, and the last one written, each its task's (lanes.rs).
static PENDING: crate::lanes::Handed<Pending> = crate::lanes::Handed::new();
static LAST: crate::lanes::Handed<Done> = crate::lanes::Handed::new();

pub const PLAN_TOOL: &str = "sheet_plan";
pub const APPLY_TOOL: &str = "sheet_apply";
pub const UNDO_TOOL: &str = "sheet_undo";
pub const QUERY_TOOL: &str = "power_query";
pub const TOOL_NAMES: &[&str] = &[PLAN_TOOL, APPLY_TOOL, UNDO_TOOL, QUERY_TOOL];

/// Until the open model writes these tools' descriptions (descriptions.rs), they go with this
/// mark: descriptions steer the model, so they aren't written here.
pub const UNWRITTEN: &str = "(description not written yet)";

/// What a sheet plan does, as the AI gives it and as a saved task keeps it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SheetPlan {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workbook: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sheet: Option<String>,
    pub ops: Vec<Op>,
    #[serde(default)]
    pub output: Output,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Output {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<Mode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    NewSheet,
    NewFile,
    Replace,
}

/// A Power Query the main model wrote, as a saved task keeps it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Query {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workbook: Option<String>,
    pub name: String,
    pub m: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect_rows: Option<usize>,
}

pub fn tools() -> Vec<(&'static str, String, Value)> {
    vec![
        (PLAN_TOOL, UNWRITTEN.into(), plan_schema()),
        (APPLY_TOOL, UNWRITTEN.into(), json!({ "type": "object", "properties": {} })),
        (UNDO_TOOL, UNWRITTEN.into(), json!({ "type": "object", "properties": {} })),
        (QUERY_TOOL, UNWRITTEN.into(), json!({ "type": "object", "properties": {
            "file": { "type": "string" },
            "workbook": { "type": "string" },
            "name": { "type": "string" },
            "m": { "type": "string" },
            "expect_rows": { "type": "integer", "minimum": 0 }
        }, "required": ["name", "m"] })),
    ]
}

/// The plan's inputs, kept to names, types and choices: words describing them steer the model.
pub fn plan_schema() -> Value {
    let strings = json!({ "type": "array", "items": { "type": "string" } });
    let filter = json!({ "type": "object", "properties": {
        "column": { "type": "string" },
        "op": { "type": "string", "enum": ["equals", "not_equals", "contains", "not_contains", "empty", "not_empty", "gt", "lt", "gte", "lte", "after", "before", "on_or_after", "on_or_before"] },
        "value": { "type": "string" }
    }, "required": ["column", "op"] });
    json!({ "type": "object", "properties": {
        "file": { "type": "string" },
        "workbook": { "type": "string" },
        "sheet": { "type": "string" },
        "ops": { "type": "array", "items": { "type": "object", "properties": {
            "op": { "type": "string", "enum": ["sort", "filter", "remove_duplicates", "clean", "split", "merge", "rename", "remove", "keep", "join", "calc", "pivot"] },
            "by": { "type": "array", "items": { "type": "object", "properties": { "column": { "type": "string" }, "descending": { "type": "boolean" } }, "required": ["column"] } },
            "keep": { "type": "array", "items": filter },
            "columns": { "oneOf": [strings, { "type": "string" }] },
            "column": { "type": "string" },
            "steps": strings,
            "sep": { "type": "string" },
            "into": { "oneOf": [strings, { "type": "string" }] },
            "to": { "type": "string" },
            "file": { "type": "string" },
            "sheet": { "type": "string" },
            "on": { "type": "string" },
            "other_on": { "type": "string" },
            "take": strings,
            "only_matched": { "type": "boolean" },
            "expr": { "type": "string" },
            "rows": strings,
            "values": { "type": "string" },
            "agg": { "type": "string", "enum": ["sum", "count", "average", "min", "max"] }
        }, "required": ["op"] } },
        "output": { "type": "object", "properties": {
            "mode": { "type": "string", "enum": ["new_sheet", "new_file", "replace"] },
            "name": { "type": "string" }
        } }
    }, "required": ["ops"] })
}

/// Where the data is.
#[derive(Clone, Debug)]
enum Place {
    /// A workbook open in Excel, by its full name.
    Excel { workbook: String },
    File(PathBuf),
}

/// The sheet as read, with what undoing a replace needs.
struct Source {
    place: Place,
    sheet: Option<String>,
    table: Table,
    /// Excel: each cell's formula or value, to put back on undo.
    formulas: Vec<Vec<String>>,
    r0: u32,
    c0: u32,
    width: u32,
    height: u32,
}

struct Pending {
    plan: SheetPlan,
    src: Source,
    out: ops::Out,
    mode: Mode,
    label: String,
    write: crate::door::Write,
}

enum Undo {
    /// Put the file back from its backup copy.
    Restore { path: PathBuf, backup: PathBuf },
    /// Remove the file the plan made.
    RemoveFile(PathBuf),
    /// Remove the sheet (and query) the plan made in Excel.
    ExcelSheet { workbook: String, sheet: String, query: Option<String> },
    /// Put the sheet's cells back in Excel.
    ExcelCells { workbook: String, sheet: String, r0: u32, c0: u32, width: u32, height: u32, cells: Vec<Vec<String>> },
}

struct Done {
    undo: Undo,
    label: String,
}

// ---------- running ----------

pub fn run_tool(name: &str, input: &Value) -> Result<Outcome> {
    match name {
        PLAN_TOOL => {
            let plan: SheetPlan = serde_json::from_value(normalise(input.clone())).context("the plan isn't in the expected shape")?;
            preview(plan)
        }
        APPLY_TOOL => apply(),
        UNDO_TOOL => undo(),
        QUERY_TOOL => {
            let q: Query = serde_json::from_value(input.clone()).context("the query isn't in the expected shape")?;
            query(&q)
        }
        _ => bail!("unknown tool {name}"),
    }
}

/// `columns` and `into` may come as one string where a list is expected, and the other way round.
fn normalise(mut v: Value) -> Value {
    if let Some(list) = v.get_mut("ops").and_then(Value::as_array_mut) {
        for op in list {
            let kind = op["op"].as_str().unwrap_or("").to_string();
            for key in ["columns", "into"] {
                let wants_list = match key {
                    "columns" => kind != "pivot",
                    _ => kind == "split",
                };
                match (&op[key], wants_list) {
                    (Value::String(s), true) => op[key] = json!([s]),
                    (Value::Array(a), false) if a.len() == 1 => op[key] = a[0].clone(),
                    _ => {}
                }
            }
        }
    }
    v
}

/// Reads the sheet, runs the plan and keeps it for the go-ahead. Nothing is written.
pub fn preview(plan: SheetPlan) -> Result<Outcome> {
    let (p, text) = prepare(plan)?;
    let caption = format!("Ready: {}. Should I go ahead?", p.label);
    let log = format!("Ready: {}", p.label);
    PENDING.put(p);
    Ok(Outcome { text, log: Some(log), caption: Some(caption) })
}

fn prepare(plan: SheetPlan) -> Result<(Pending, String)> {
    let src = read_source(plan.file.as_deref(), plan.workbook.as_deref(), plan.sheet.as_deref())?;
    let here = match &src.place {
        Place::File(p) => p.parent().map(Path::to_path_buf),
        Place::Excel { workbook } => Path::new(workbook).parent().map(Path::to_path_buf),
    };
    let load = move |f: &str, sheet: Option<&str>| -> Result<Table> {
        let p = PathBuf::from(f);
        let p = if p.is_relative() { here.as_ref().map(|h| h.join(&p)).unwrap_or(p) } else { p };
        data::read_table(&p, sheet)
    };
    let o = ops::run(&plan.ops, &src.table, &load)?;
    let mode = plan.output.mode.unwrap_or(match &src.place {
        Place::Excel { .. } => Mode::NewSheet,
        Place::File(p) if is_workbook(p) => Mode::NewSheet,
        Place::File(_) => Mode::NewFile,
    });
    if mode == Mode::NewSheet && matches!(&src.place, Place::File(p) if !is_workbook(p)) {
        bail!("{} has no sheets; the result can go into a new file or replace it", place_name(&src.place));
    }
    let cells = |rows: usize, cols: usize| (rows * cols) as u64;
    let new_cells = cells(o.rows.len() + 1, o.headers.len());
    let write = match mode {
        Mode::Replace => {
            let old = cells(src.table.rows.len() + 1, src.table.headers.len());
            let removes = src.table.rows.len().saturating_sub(o.rows.len()) as u64;
            crate::door::Write { adds: new_cells.saturating_sub(old), overwrites: old.min(new_cells), removes, can_undo: true }
        }
        _ => crate::door::Write { adds: new_cells, overwrites: 0, removes: 0, can_undo: true },
    };
    let from = match &src.sheet {
        Some(s) => format!("{} › {s}", place_name(&src.place)),
        None => place_name(&src.place),
    };
    let label = match mode {
        Mode::NewSheet => format!("{} rows from {from} onto a new sheet", o.rows.len()),
        Mode::NewFile => format!("{} rows from {from} into a new file", o.rows.len()),
        Mode::Replace => format!("{} rows replacing {from}", o.rows.len()),
    };
    let shown: Vec<Vec<String>> = o.rows.iter().take(5).map(|r| r.iter().map(Cell::text).collect()).collect();
    let mut text = format!("Preview, nothing written yet: {label} (from {} rows). Columns: {}.", o.source_rows, o.headers.join(", "));
    if !o.notes.is_empty() {
        text.push_str(&format!(" {}.", o.notes.join("; ")));
    }
    if mode == Mode::Replace {
        text.push_str(&format!(" Replacing asks the user first: {} cells replaced.", write.overwrites));
    }
    text.push_str(&format!("\nFirst rows:\n{}", data::sample_text(&o.headers, &shown, 5)));
    Ok((Pending { plan, src, out: o, mode, label, write }, text))
}

fn is_workbook(p: &Path) -> bool {
    matches!(ext(p).as_str(), "xlsx" | "xlsm")
}

fn ext(p: &Path) -> String {
    p.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase()
}

fn place_name(p: &Place) -> String {
    match p {
        Place::Excel { workbook } => file_name(Path::new(workbook)),
        Place::File(f) => file_name(f),
    }
}

fn read_source(file: Option<&str>, workbook: Option<&str>, sheet: Option<&str>) -> Result<Source> {
    let open = |want: Option<&str>, full: Option<&str>| -> Option<excel::Book> {
        if !cfg!(windows) || cfg!(test) {
            return None;
        }
        let books = excel::list(want, None).ok()?;
        books.into_iter().find(|b| full.is_none_or(|f| b.full.eq_ignore_ascii_case(f)))
    };
    let book = match (workbook, file) {
        (Some(w), _) => Some(open(Some(w), None).with_context(|| format!("no workbook like \"{w}\" is open in Excel"))?),
        (None, Some(f)) => {
            let full = std::fs::canonicalize(f).map(|p| p.display().to_string().trim_start_matches(r"\\?\").to_string()).unwrap_or_else(|_| f.to_string());
            open(None, Some(&full))
        }
        (None, None) => bail!("give the file or the workbook"),
    };
    if let Some(b) = book {
        let sheet = sheet.map(str::to_string).unwrap_or_else(|| b.active.clone());
        let r = excel::read_sheet(&b.full, &sheet)?;
        let table = data::table_from_grid(r.values, r.r0, r.c0);
        return Ok(Source {
            place: Place::Excel { workbook: b.full },
            sheet: Some(sheet),
            table,
            width: r.formulas.first().map_or(0, |x| x.len()) as u32,
            height: r.formulas.len() as u32,
            formulas: r.formulas,
            r0: r.r0,
            c0: r.c0,
        });
    }
    let path = PathBuf::from(file.context("give the file")?);
    let table = data::read_table(&path, sheet)?;
    Ok(Source { place: Place::File(path), sheet: table.sheet.clone(), width: table.headers.len() as u32, height: table.rows.len() as u32 + 1, r0: table.header_row.max(1), c0: table.first_col.max(1), table, formulas: vec![] })
}

/// Writes the previewed plan, checks it and keeps how to undo it.
pub fn apply() -> Result<Outcome> {
    let Some((write, label)) = PENDING.with(|p| p.map(|p| (p.write.clone(), p.label.clone()))) else { bail!("there's no previewed plan; call sheet_plan first") };
    crate::door::write(&write, &label)?;
    let p = PENDING.take().context("the previewed plan was taken while waiting for the yes")?;
    let (undo, check) = write_out(&p)?;
    let want = Summary::of(&p.out.headers, &p.out.rows);
    let done_label = p.label.clone();
    let mut text = format!("Done: {done_label}.");
    let mut log = format!("Done: {done_label}");
    match check.differs(&want) {
        None => text.push_str(&format!(" Read back and checked: {} rows{}.", want.rows, if want.totals.is_empty() { String::new() } else { ", column totals match".into() })),
        Some(why) => {
            text.push_str(&format!(" The check after writing found a difference: {why}. sheet_undo puts it back."));
            log = format!("{log} (check: {why})");
        }
    }
    crate::saved::record(crate::saved::Step::Sheet(p.plan.clone()));
    LAST.put(Done { undo, label: done_label });
    Ok(Outcome { text, log: Some(log), caption: None })
}

/// Writes the result where the plan says; returns how to undo it and what reading it back found.
fn write_out(p: &Pending) -> Result<(Undo, Summary)> {
    let o = &p.out;
    match (&p.src.place, p.mode) {
        (Place::Excel { workbook }, mode) => {
            let sheet = p.src.sheet.clone().unwrap_or_default();
            let (target, r0, c0) = match mode {
                Mode::Replace => (sheet.clone(), p.src.table.header_row.max(1), p.src.table.first_col.max(1)),
                _ => (p.plan.output.name.clone().unwrap_or_else(|| format!("{sheet} result")), 1, 1),
            };
            let values = grid_for_excel(o, r0, c0);
            let clear = (mode == Mode::Replace).then_some((p.src.r0, p.src.c0, p.src.width, p.src.height));
            let (written, back) = excel::write_sheet(workbook, &target, mode != Mode::Replace, r0, c0, &values, clear)?;
            let undo = match mode {
                Mode::Replace => Undo::ExcelCells { workbook: workbook.clone(), sheet, r0: p.src.r0, c0: p.src.c0, width: p.src.width, height: p.src.height, cells: p.src.formulas.clone() },
                _ => Undo::ExcelSheet { workbook: workbook.clone(), sheet: written, query: None },
            };
            Ok((undo, summary_of_grid(back)))
        }
        (Place::File(path), Mode::NewFile) => {
            let dest = new_file_path(path, p.plan.output.name.as_deref());
            write_new_file(&dest, o)?;
            let back = read_back(&dest, None)?;
            Ok((Undo::RemoveFile(dest), back))
        }
        (Place::File(path), mode) => {
            let backup = backup_of(path)?;
            let sheet = if is_workbook(path) {
                let sheet = p.src.sheet.clone().unwrap_or_default();
                let target = match mode {
                    Mode::Replace => sheet.clone(),
                    _ => p.plan.output.name.clone().unwrap_or_else(|| format!("{sheet} result")),
                };
                Some(write_xlsx(path, &p.src, &target, mode == Mode::Replace, o)?)
            } else {
                write_csv(path, o)?;
                None
            };
            let back = read_back(path, sheet.as_deref())?;
            Ok((Undo::Restore { path: path.clone(), backup }, back))
        }
    }
}

fn read_back(path: &Path, sheet: Option<&str>) -> Result<Summary> {
    let t = data::read_table(path, sheet)?;
    let rows: Vec<Vec<Cell>> = t.rows.into_iter().map(|r| r.into_iter().map(Cell::Text).collect()).collect();
    Ok(Summary::of(&t.headers, &rows))
}

fn summary_of_grid(mut grid: Vec<Vec<String>>) -> Summary {
    if grid.is_empty() {
        return Summary { rows: 0, totals: vec![] };
    }
    let headers = grid.remove(0);
    let rows: Vec<Vec<Cell>> = grid.into_iter().filter(|r| r.iter().any(|v| !v.trim().is_empty())).map(|r| r.into_iter().map(Cell::Text).collect()).collect();
    Summary::of(&headers, &rows)
}

/// Headers then rows for Excel, with each calculated column as a live formula where it can be.
fn grid_for_excel(o: &ops::Out, r0: u32, c0: u32) -> Vec<Vec<Value>> {
    let mut g = vec![o.headers.iter().map(|h| json!(h)).collect::<Vec<_>>()];
    let formulas: Vec<(usize, ops::Expr)> = o.formulas.iter().filter_map(|(c, e)| ops::Expr::parse(e).ok().map(|x| (*c, x))).collect();
    for (i, r) in o.rows.iter().enumerate() {
        let row = r0 + 1 + i as u32;
        g.push(
            r.iter()
                .enumerate()
                .map(|(c, v)| match formulas.iter().find(|(fc, _)| *fc == c).and_then(|(_, e)| e.excel_at(&o.headers, row, c0)) {
                    Some(f) if !v.is_empty() => json!(format!("={f}")),
                    _ => super::excel_value(v),
                })
                .collect(),
        );
    }
    g
}

fn backup_of(path: &Path) -> Result<PathBuf> {
    let dir = crate::config::app_dir().join("backups");
    std::fs::create_dir_all(&dir)?;
    prune_backups(&dir);
    let b = dir.join(format!("{} {}", chrono::Local::now().format("%Y-%m-%d %H%M%S%3f"), file_name(path)));
    std::fs::copy(path, &b).with_context(|| format!("can't make a backup copy of {}", path.display()))?;
    Ok(b)
}

/// "Orders.csv" → "Orders result.csv" beside it, numbered when taken. A workbook that can't be
/// written in place (.xls, .ods) gives an .xlsx.
fn new_file_path(src: &Path, name: Option<&str>) -> PathBuf {
    let dir = src.parent().map(Path::to_path_buf).unwrap_or_default();
    let stem = src.file_stem().and_then(|s| s.to_str()).unwrap_or("data");
    let e = match ext(src).as_str() {
        "csv" | "tsv" | "txt" | "json" => "csv",
        _ => "xlsx",
    };
    let base = name.map(|n| n.trim_end_matches(&format!(".{e}")).to_string()).unwrap_or_else(|| format!("{stem} result"));
    let mut p = dir.join(format!("{base}.{e}"));
    let mut n = 2;
    while p.exists() {
        p = dir.join(format!("{base} {n}.{e}"));
        n += 1;
    }
    p
}

fn write_new_file(dest: &Path, o: &ops::Out) -> Result<()> {
    if ext(dest) == "csv" {
        return write_csv(dest, o);
    }
    let mut book = umya_spreadsheet::new_file();
    let ws = book.get_sheet_mut(&0).context("a new workbook has no sheet")?;
    put_cells(ws, o, 1, 1);
    save_book(&book, dest)
}

fn write_csv(path: &Path, o: &ops::Out) -> Result<()> {
    let delim = if ext(path) == "tsv" { b'\t' } else { b',' };
    let mut buf = Vec::new();
    {
        let mut w = csv::WriterBuilder::new().delimiter(delim).terminator(csv::Terminator::CRLF).from_writer(&mut buf);
        w.write_record(&o.headers)?;
        for r in &o.rows {
            w.write_record(r.iter().map(Cell::text))?;
        }
        w.flush()?;
    }
    let tmp = path.with_extension("panoram-tmp");
    std::fs::write(&tmp, &buf)?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        anyhow::anyhow!("can't write {} ({e}); is it open in another program?", path.display())
    })
}

/// Writes into an .xlsx: onto a new sheet, or over the source's cells. Returns the sheet written.
fn write_xlsx(path: &Path, src: &Source, target: &str, replace: bool, o: &ops::Out) -> Result<String> {
    let mut book = umya_spreadsheet::reader::xlsx::read(path).map_err(|e| anyhow::anyhow!("can't open {}: {e:?}", path.display()))?;
    let name = if replace {
        let ws = book.get_sheet_by_name_mut(target).with_context(|| format!("no sheet {target}"))?;
        for r in 0..src.height {
            for c in 0..src.width {
                ws.remove_cell((src.c0 + c, src.r0 + r));
            }
        }
        put_cells(ws, o, src.r0, src.c0);
        target.to_string()
    } else {
        let mut name = target.chars().take(31).collect::<String>();
        let mut n = 2;
        while book.get_sheet_by_name(&name).is_some() {
            name = format!("{} {n}", target.chars().take(28).collect::<String>());
            n += 1;
        }
        let ws = book.new_sheet(&name).map_err(|e| anyhow::anyhow!("can't add the sheet {name}: {e}"))?;
        put_cells(ws, o, 1, 1);
        name
    };
    save_book(&book, path)?;
    Ok(name)
}

fn put_cells(ws: &mut umya_spreadsheet::Worksheet, o: &ops::Out, r0: u32, c0: u32) {
    for (k, h) in o.headers.iter().enumerate() {
        ws.get_cell_mut((c0 + k as u32, r0)).set_value_string(h.clone());
    }
    let formulas: Vec<(usize, ops::Expr)> = o.formulas.iter().filter_map(|(c, e)| ops::Expr::parse(e).ok().map(|x| (*c, x))).collect();
    for (i, r) in o.rows.iter().enumerate() {
        let row = r0 + 1 + i as u32;
        for (k, v) in r.iter().enumerate() {
            let cell = ws.get_cell_mut((c0 + k as u32, row));
            let f = formulas.iter().find(|(fc, _)| *fc == k).and_then(|(_, e)| e.excel_at(&o.headers, row, c0));
            match (v, f) {
                (Cell::Num(n), Some(f)) => {
                    cell.set_formula(f);
                    cell.set_formula_result_default(data::fmt_num(*n));
                }
                (Cell::Num(n), None) => {
                    cell.set_value_number(*n);
                }
                (Cell::Text(t), _) if !t.is_empty() => {
                    cell.set_value_string(t.clone());
                }
                _ => {}
            }
        }
    }
}

fn save_book(book: &umya_spreadsheet::Spreadsheet, path: &Path) -> Result<()> {
    let tmp = path.with_extension("panoram-tmp.xlsx");
    umya_spreadsheet::writer::xlsx::write(book, &tmp).map_err(|e| anyhow::anyhow!("can't write the workbook: {e:?}"))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        anyhow::anyhow!("can't replace {} ({e}); is it open in another program?", path.display())
    })
}

/// Undoes the last plan written (or Power Query loaded).
pub fn undo() -> Result<Outcome> {
    let d = LAST.take().context("there's no sheet plan to undo")?;
    let r = match &d.undo {
        Undo::Restore { path, backup } => std::fs::copy(backup, path).map(|_| ()).with_context(|| format!("can't restore {}; is it open in another program?", path.display())),
        Undo::RemoveFile(p) => std::fs::remove_file(p).with_context(|| format!("can't remove {}", p.display())),
        Undo::ExcelSheet { workbook, sheet, query } => excel::remove_sheet(workbook, sheet, query.as_deref()),
        Undo::ExcelCells { workbook, sheet, r0, c0, width, height, cells } => {
            let values: Vec<Vec<Value>> = cells.iter().map(|r| r.iter().map(|v| if v.is_empty() { Value::Null } else { json!(v) }).collect()).collect();
            excel::write_sheet(workbook, sheet, false, *r0, *c0, &values, Some((*r0, *c0, *width, *height))).map(|_| ())
        }
    };
    if let Err(e) = r {
        LAST.put(d);
        return Err(e);
    }
    Ok(Outcome { text: format!("Undone: {}.", d.label), log: Some(format!("Undid: {}", d.label)), caption: None })
}

/// What's waiting or was last done, for the AI's request text.
pub fn state_note() -> Option<String> {
    let mut parts = Vec::new();
    if let Some(l) = PENDING.with(|p| p.map(|p| p.label.clone())) {
        parts.push(format!("A previewed sheet plan is waiting for the user's yes: {l}."));
    }
    if let Some(l) = LAST.with(|d| d.map(|d| d.label.clone())) {
        parts.push(format!("The last sheet plan written: {l}."));
    }
    (!parts.is_empty()).then(|| parts.join(" "))
}

/// Runs a saved plan again with no AI: preview, the door's question if it replaces anything,
/// write and check. Err when anything differs from what was saved (a missing file or column).
pub fn run_saved_with(plan: &SheetPlan, ask: &dyn Fn(&crate::door::Write, &str) -> Result<()>) -> Result<String> {
    let (p, _) = prepare(plan.clone())?;
    ask(&p.write, &p.label)?;
    let (undo, check) = write_out(&p)?;
    let want = Summary::of(&p.out.headers, &p.out.rows);
    if let Some(why) = check.differs(&want) {
        LAST.put(Done { undo, label: p.label.clone() });
        bail!("{}: the check after writing found a difference: {why}", p.label);
    }
    LAST.put(Done { undo, label: p.label.clone() });
    Ok(p.label)
}

// ---------- Power Query ----------

fn query(q: &Query) -> Result<Outcome> {
    let done = run_query(q)?;
    crate::saved::record(crate::saved::Step::Query(q.clone()));
    Ok(Outcome { text: done.0, log: Some(done.1), caption: None })
}

/// Loads a Power Query onto a new sheet through Excel and checks its rows. (text for the AI, log line)
pub fn run_query(q: &Query) -> Result<(String, String)> {
    if !cfg!(windows) {
        bail!("Power Query runs through Excel, which Panoram can drive only on Windows");
    }
    let workbook = match (&q.workbook, &q.file) {
        (Some(w), _) => excel::list(Some(w), None)?.into_iter().next().with_context(|| format!("no workbook like \"{w}\" is open in Excel"))?.full,
        (None, Some(f)) => excel::find_or_open(Path::new(f))?.context("Excel isn't on this computer")?.full,
        (None, None) => bail!("give the file or the workbook"),
    };
    let r = excel::load_query(&workbook, &q.name, &q.m)?;
    let label = format!("the query {} on the sheet {} of {}", q.name, r.sheet, file_name(Path::new(&workbook)));
    let wrong = match q.expect_rows {
        Some(n) if n != r.rows => Some(format!("it gave {} rows, not the {n} expected", r.rows)),
        _ => None,
    };
    LAST.put(Done { undo: Undo::ExcelSheet { workbook: workbook.clone(), sheet: r.sheet.clone(), query: Some(q.name.clone()) }, label: label.clone() });
    let mut text = format!("Loaded {label}: {} rows. Columns: {}.", r.rows, r.headers.join(", "));
    if let Some(w) = &wrong {
        text.push_str(&format!(" The check found a difference: {w}. sheet_undo removes it."));
    }
    text.push_str(&format!("\nFirst rows:\n{}", data::sample_text(&r.headers, &r.first, 5)));
    Ok((text, format!("Loaded {label} ({} rows)", r.rows)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> PathBuf {
        let d = std::env::temp_dir().join(format!("panoram-sheet-plan-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn plan(v: Value) -> SheetPlan {
        serde_json::from_value(normalise(v)).unwrap()
    }

    #[test]
    fn a_csv_plan_goes_into_a_new_file_and_undoes() {
        let d = dir();
        let src = d.join("Orders.csv");
        std::fs::write(&src, "Name,Price,Qty\nAnn,10,2\nBob,5,4\nAnn,10,2\n").unwrap();
        let p = plan(json!({ "file": src.display().to_string(), "ops": [
            { "op": "remove_duplicates" },
            { "op": "calc", "into": "Total", "expr": "[Price]*[Qty]" },
            { "op": "sort", "by": [{ "column": "Total" }] }
        ] }));
        let o = preview(p).unwrap();
        assert!(o.text.contains("2 rows from Orders.csv into a new file"), "{}", o.text);
        let a = apply().unwrap();
        assert!(a.text.contains("Read back and checked: 2 rows"), "{}", a.text);
        let made = d.join("Orders result.csv");
        assert_eq!(std::fs::read_to_string(&made).unwrap(), "Name,Price,Qty,Total\r\nAnn,10,2,20\r\nBob,5,4,20\r\n");
        undo().unwrap();
        assert!(!made.exists());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn an_xlsx_plan_adds_a_sheet_with_live_formulas() {
        let d = dir();
        let src = d.join("Sales.xlsx");
        let mut book = umya_spreadsheet::new_file();
        {
            let ws = book.get_sheet_mut(&0).unwrap();
            for (c, h) in ["Team", "Price", "Qty"].iter().enumerate() {
                ws.get_cell_mut((c as u32 + 1, 1)).set_value_string(*h);
            }
            for (r, row) in [["A", "2", "3"], ["B", "4", "5"], ["A", "1", "1"]].iter().enumerate() {
                for (c, v) in row.iter().enumerate() {
                    ws.get_cell_mut((c as u32 + 1, r as u32 + 2)).set_value(*v);
                }
            }
        }
        umya_spreadsheet::writer::xlsx::write(&book, &src).unwrap();
        preview(plan(json!({ "file": src.display().to_string(), "ops": [{ "op": "calc", "into": "Total", "expr": "[Price]*[Qty]" }], "output": { "name": "Totals" } }))).unwrap();
        let a = apply().unwrap();
        assert!(a.text.contains("checked: 3 rows, column totals match"), "{}", a.text);
        let book = umya_spreadsheet::reader::xlsx::read(&src).unwrap();
        let ws = book.get_sheet_by_name("Totals").unwrap();
        assert_eq!(ws.get_cell((4, 2)).unwrap().get_formula(), "(B2*C2)");
        // A pivot replacing the first sheet asks through the door first: refused here with no one to answer.
        let p = plan(json!({ "file": src.display().to_string(), "sheet": "Sheet1", "ops": [{ "op": "pivot", "rows": ["Team"], "values": "Qty", "agg": "sum" }], "output": { "mode": "replace" } }));
        let (pending, text) = prepare(p).unwrap();
        assert!(pending.write.overwrites > 0, "{text}");
        assert!(crate::door::write_question(&pending.write, "Sales.xlsx").unwrap().contains("replaces"));
        undo().unwrap();
        let book = umya_spreadsheet::reader::xlsx::read(&src).unwrap();
        assert!(book.get_sheet_by_name("Totals").is_none());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn one_string_where_a_list_goes_is_taken() {
        let p = plan(json!({ "file": "x.csv", "ops": [{ "op": "remove", "columns": "B" }, { "op": "merge", "columns": ["A", "C"], "into": ["AC"] }] }));
        assert!(matches!(&p.ops[0], Op::Remove { columns } if columns == &["B"]));
        assert!(matches!(&p.ops[1], Op::Merge { into, .. } if into == "AC"));
    }
}
