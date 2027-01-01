//! Reports (plan V, item 10): data the AI gathered, written by code to a new workbook (one sheet
//! per table, numbers stored as numbers, a bold header row) or a .csv file, then read back and
//! checked. It only ever makes a new file beside nothing else: a taken name gets a number.

use crate::data::{self, Cell};
use crate::sheets::ops::Summary;
use anyhow::{bail, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub const TOOL: &str = "report";

/// Until the open model writes this tool's description (descriptions.rs), it goes with this mark:
/// descriptions steer the model, so it isn't written here.
pub const UNWRITTEN: &str = "(description not written yet)";

#[derive(Debug, Deserialize)]
struct Sheet {
    #[serde(default)]
    name: Option<String>,
    headers: Vec<String>,
    rows: Vec<Vec<Value>>,
}

#[derive(Debug, Deserialize)]
struct Report {
    file: String,
    sheets: Vec<Sheet>,
}

pub fn schema() -> Value {
    json!({ "type": "object", "properties": {
        "file": { "type": "string" },
        "sheets": { "type": "array", "items": { "type": "object", "properties": {
            "name": { "type": "string" },
            "headers": { "type": "array", "items": { "type": "string" } },
            "rows": { "type": "array", "items": { "type": "array" } }
        }, "required": ["headers", "rows"] } }
    }, "required": ["file", "sheets"] })
}

pub fn run(input: &Value) -> Result<String> {
    let r: Report = serde_json::from_value(input.clone()).context("the report isn't in the expected shape")?;
    if r.sheets.is_empty() {
        bail!("the report has no tables");
    }
    let path = free_name(&PathBuf::from(&r.file));
    let tables: Vec<(String, Vec<String>, Vec<Vec<Cell>>)> = r
        .sheets
        .iter()
        .enumerate()
        .map(|(i, s)| (s.name.clone().unwrap_or_else(|| format!("Sheet{}", i + 1)), s.headers.clone(), s.rows.iter().map(|row| row.iter().map(cell).collect()).collect()))
        .collect();
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    match ext.as_str() {
        "csv" => {
            if tables.len() > 1 {
                bail!("a .csv file holds one table; use .xlsx for several");
            }
            let (_, h, rows) = &tables[0];
            let mut w = csv::WriterBuilder::new().terminator(csv::Terminator::CRLF).from_path(&path).with_context(|| format!("can't write {}", path.display()))?;
            w.write_record(h)?;
            for row in rows {
                w.write_record(row.iter().map(Cell::text))?;
            }
            w.flush()?;
        }
        "xlsx" => write_xlsx(&path, &tables)?,
        _ => bail!("reports are written as .xlsx or .csv"),
    }
    // Read back and checked, table by table.
    for (name, h, rows) in &tables {
        let sheet = (ext == "xlsx").then_some(name.as_str());
        let t = data::read_table(&path, sheet)?;
        let back: Vec<Vec<Cell>> = t.rows.into_iter().map(|r| r.into_iter().map(Cell::Text).collect()).collect();
        if let Some(why) = Summary::of(h, rows).differs(&Summary::of(&t.headers, &back)) {
            bail!("{} was written but the check of {name} found a difference: {why}", path.display());
        }
    }
    let rows: usize = tables.iter().map(|t| t.2.len()).sum();
    Ok(format!("Wrote {} ({} table{}, {rows} rows), read back and checked.", path.display(), tables.len(), if tables.len() == 1 { "" } else { "s" }))
}

fn cell(v: &Value) -> Cell {
    match v {
        Value::Number(n) => n.as_f64().map(Cell::Num).unwrap_or_else(|| Cell::Text(n.to_string())),
        Value::String(s) => Cell::Text(s.clone()),
        Value::Null => Cell::Text(String::new()),
        other => Cell::Text(other.to_string()),
    }
}

fn free_name(p: &Path) -> PathBuf {
    if !p.exists() {
        return p.to_path_buf();
    }
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("Report").to_string();
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("xlsx").to_string();
    (2..).map(|n| p.with_file_name(format!("{stem} {n}.{ext}"))).find(|c| !c.exists()).unwrap_or_else(|| p.to_path_buf())
}

fn write_xlsx(path: &Path, tables: &[(String, Vec<String>, Vec<Vec<Cell>>)]) -> Result<()> {
    let mut book = umya_spreadsheet::new_file_empty_worksheet();
    for (name, h, rows) in tables {
        let name: String = name.chars().filter(|c| !"[]:*?/\\".contains(*c)).take(31).collect();
        let ws = book.new_sheet(&name).map_err(|e| anyhow::anyhow!("can't add the sheet {name}: {e}"))?;
        for (k, v) in h.iter().enumerate() {
            let c = ws.get_cell_mut((k as u32 + 1, 1));
            c.set_value_string(v.clone());
            c.get_style_mut().get_font_mut().set_bold(true);
        }
        for (i, r) in rows.iter().enumerate() {
            for (k, v) in r.iter().enumerate() {
                let c = ws.get_cell_mut((k as u32 + 1, i as u32 + 2));
                match v {
                    Cell::Num(n) => {
                        c.set_value_number(*n);
                    }
                    Cell::Text(t) if !t.is_empty() => {
                        c.set_value_string(t.clone());
                    }
                    _ => {}
                }
            }
        }
    }
    umya_spreadsheet::writer::xlsx::write(&book, path).map_err(|e| anyhow::anyhow!("can't write {}: {e:?}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_a_workbook_and_checks_it() {
        let d = std::env::temp_dir().join(format!("panoram-report-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("Sales.xlsx");
        let input = json!({ "file": f.display().to_string(), "sheets": [
            { "name": "By region", "headers": ["Region", "Sales"], "rows": [["East", 120.5], ["West", 80]] },
            { "name": "Notes", "headers": ["Note"], "rows": [["From the CRM"]] }
        ] });
        let t = run(&input).unwrap();
        assert!(t.contains("2 tables, 3 rows"), "{t}");
        assert!(run(&input).unwrap().contains("Sales 2.xlsx"), "a taken name gets a number");
        let back = data::read_table(&f, Some("By region")).unwrap();
        assert_eq!(back.rows[0], vec!["East", "120.5"]);
        let _ = std::fs::remove_dir_all(d);
    }
}
