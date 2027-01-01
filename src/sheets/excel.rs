//! Excel through its automation (Windows).

use super::*;

#[derive(Debug, Clone)]
pub struct Book {
    pub name: String,
    pub full: String,
    pub active: String,
    pub sheets: Vec<Sheet>,
    pub tables: Vec<ListTable>,
}

#[derive(Debug, Clone)]
pub struct Sheet {
    pub name: String,
    pub r0: u32,
    pub c0: u32,
    pub rows: Vec<Vec<String>>,
}

#[derive(Debug, Clone)]
pub struct ListTable {
    pub name: String,
    pub sheet: String,
    pub headers: Vec<String>,
    pub header_row: u32,
    pub first_col: u32,
    pub data_rows: u32,
}

/// The workbook open in Excel with this path, opening it in Excel when it isn't (Windows
/// with Excel installed). None means: edit the file directly.
pub fn find_or_open(path: &Path) -> Result<Option<Book>> {
    if !cfg!(windows) {
        return Ok(None);
    }
    #[cfg(test)]
    if super::FILES_ONLY.with(|f| f.get()) {
        return Ok(None);
    }
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    if !["xlsx", "xlsm", "xls", "xlsb"].contains(&ext.as_str()) {
        return Ok(None);
    }
    let full = std::fs::canonicalize(path).map(|p| p.display().to_string().trim_start_matches(r"\\?\").to_string()).unwrap_or_else(|_| path.display().to_string());
    match list(None, Some(&full)) {
        Ok(mut books) => Ok(books.iter().position(|b| b.full.eq_ignore_ascii_case(&full)).map(|i| books.remove(i))),
        // No Excel on this computer: edit the file.
        Err(e) if e.to_string().contains("NO_EXCEL") => Ok(None),
        Err(e) => Err(e),
    }
}

/// Open workbooks whose name contains `want` (all when None); `open` is a file to open in
/// Excel first if it isn't open.
pub fn list(want: Option<&str>, open: Option<&str>) -> Result<Vec<Book>> {
    if !cfg!(windows) {
        bail!("Excel automation is only on Windows here; give the file path instead");
    }
    let v = run_ps(INSPECT_PS, &[want.unwrap_or(""), open.unwrap_or("")])?;
    if v["running"] == false {
        return Ok(Vec::new());
    }
    let mut books = Vec::new();
    for b in list_of(&v["workbooks"]) {
        let sheets = list_of(&b["sheets"])
            .iter()
            .map(|s| Sheet {
                name: text(&s["name"]),
                r0: s["r0"].as_u64().unwrap_or(1) as u32,
                c0: s["c0"].as_u64().unwrap_or(1) as u32,
                rows: grid(&s["rows"]),
            })
            .collect();
        let tables = list_of(&b["tables"])
            .iter()
            .map(|t| ListTable {
                name: text(&t["name"]),
                sheet: text(&t["sheet"]),
                headers: grid(&t["headers"]).into_iter().next().unwrap_or_default(),
                header_row: t["header_row"].as_u64().unwrap_or(1) as u32,
                first_col: t["first_col"].as_u64().unwrap_or(1) as u32,
                data_rows: t["data_rows"].as_u64().unwrap_or(0) as u32,
            })
            .collect();
        books.push(Book { name: text(&b["name"]), full: text(&b["full"]), active: text(&b["active"]), sheets, tables });
    }
    Ok(books)
}

/// Write rows; returns (first row, first column) written.
pub fn write(workbook: &str, dest: &Dest, rows: &[Vec<Cell>], new_headers: Option<&[String]>, backup: Option<&Path>) -> Result<(u32, u32)> {
    let values: Vec<Vec<Value>> = rows.iter().map(|r| r.iter().map(excel_value).collect()).collect();
    let job = json!({
        "workbook": workbook,
        "sheet": dest.sheet,
        "table": dest.table,
        "header_row": dest.header_row,
        "first_col": dest.first_col,
        "ncols": rows.first().map_or(0, |r| r.len()),
        "headers": new_headers,
        "values": values,
        "backup": backup.map(|b| b.display().to_string()),
    });
    let v = run_ps_json(WRITE_PS, &job)?;
    Ok((v["row"].as_u64().unwrap_or(0) as u32, v["first_col"].as_u64().unwrap_or(dest.first_col as u64) as u32))
}

pub fn undo(workbook: &str, dest: &Dest, row: u32, first_col: u32, rows: u32, cols: u32, headers_written: bool) -> Result<()> {
    let job = json!({
        "workbook": workbook, "sheet": dest.sheet, "row": row, "first_col": first_col,
        "rows": rows, "cols": cols, "header_row": if headers_written { Some(dest.header_row) } else { None },
    });
    run_ps_json(UNDO_PS, &job).map(|_| ())
}

/// A whole sheet as Excel holds it: each cell's value, and its formula (or value) to put back.
pub struct SheetRead {
    pub values: Vec<Vec<String>>,
    pub formulas: Vec<Vec<String>>,
    pub r0: u32,
    pub c0: u32,
}

/// Reads the used part of a sheet of an open workbook.
pub fn read_sheet(workbook: &str, sheet: &str) -> Result<SheetRead> {
    let v = run_ps_json(READ_PS, &json!({ "workbook": workbook, "sheet": sheet }))?;
    Ok(SheetRead { values: grid(&v["values"]), formulas: grid(&v["formulas"]), r0: v["r0"].as_u64().unwrap_or(1) as u32, c0: v["c0"].as_u64().unwrap_or(1) as u32 })
}

/// Writes `values` (headers first) at (`r0`, `c0`) on `sheet`, a new sheet when `create` (named
/// like it, numbered when taken). `clear` empties a block first: (row, column, width, height).
/// Returns the sheet written and what reading the written block back found.
pub fn write_sheet(workbook: &str, sheet: &str, create: bool, r0: u32, c0: u32, values: &[Vec<Value>], clear: Option<(u32, u32, u32, u32)>) -> Result<(String, Vec<Vec<String>>)> {
    let job = json!({
        "workbook": workbook, "sheet": sheet, "create": create, "r0": r0, "c0": c0,
        "ncols": values.iter().map(Vec::len).max().unwrap_or(0), "values": values,
        "clear": clear.map(|(r, c, w, h)| json!({ "r": r, "c": c, "w": w, "h": h })),
    });
    let v = run_ps_json(WRITE_SHEET_PS, &job)?;
    Ok((text(&v["sheet"]), grid(&v["back"])))
}

/// Removes a sheet Panoram added (and the query it loaded), without Excel's own question.
pub fn remove_sheet(workbook: &str, sheet: &str, query: Option<&str>) -> Result<()> {
    run_ps_json(REMOVE_SHEET_PS, &json!({ "workbook": workbook, "sheet": sheet, "query": query })).map(|_| ())
}

/// A Power Query loaded onto a new sheet.
pub struct Loaded {
    pub sheet: String,
    pub rows: usize,
    pub headers: Vec<String>,
    pub first: Vec<Vec<String>>,
}

/// Adds the query `name` with the M code `m`, loads it onto a new sheet as a table and refreshes
/// it. On an error nothing is left behind.
pub fn load_query(workbook: &str, name: &str, m: &str) -> Result<Loaded> {
    let v = run_ps_json(QUERY_PS, &json!({ "workbook": workbook, "name": name, "m": m }))?;
    Ok(Loaded { sheet: text(&v["sheet"]), rows: v["rows"].as_u64().unwrap_or(0) as usize, headers: grid(&v["headers"]).into_iter().next().unwrap_or_default(), first: grid(&v["first"]) })
}

fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// PowerShell's JSON turns one-item arrays into the item; take either.
fn list_of(v: &Value) -> Vec<Value> {
    match v {
        Value::Array(a) => a.clone(),
        Value::Null => Vec::new(),
        other => vec![other.clone()],
    }
}

fn grid(v: &Value) -> Vec<Vec<String>> {
    match v {
        Value::Array(a) if a.iter().all(|x| x.is_array()) => a.iter().map(|r| list_of(r).iter().map(text).collect()).collect(),
        Value::Array(a) => vec![a.iter().map(text).collect()],
        Value::Null => Vec::new(),
        other => vec![vec![text(other)]],
    }
}

fn run_ps_json(script: &str, input: &Value) -> Result<Value> {
    let file = std::env::temp_dir().join(format!("panoram-excel-{}.json", uuid::Uuid::new_v4()));
    std::fs::write(&file, serde_json::to_vec(input)?)?;
    let r = run_ps(script, &[&file.display().to_string()]);
    let _ = std::fs::remove_file(&file);
    r
}

#[cfg(windows)]
pub(super) fn run_ps(script: &str, args: &[&str]) -> Result<Value> {
    use std::process::Stdio;
    let path = std::env::temp_dir().join(format!("panoram-excel-{}.ps1", uuid::Uuid::new_v4()));
    // A BOM so Windows PowerShell reads the script as UTF-8.
    // param(...) has to come first in a script, before the shared helpers.
    let script = script.trim_start();
    let (params, body) = match script.strip_prefix("param(") {
        Some(_) => script.split_once('\n').unwrap_or((script, "")),
        None => ("", script),
    };
    std::fs::write(&path, format!("\u{feff}{params}\n{PS_COMMON}\n{body}"))?;
    let mut cmd = crate::child::command("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"]).arg(&path).args(args);
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let child = cmd.spawn().context("can't start PowerShell")?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });
    let result = rx.recv_timeout(std::time::Duration::from_secs(120));
    let _ = std::fs::remove_file(&path);
    let output = match result {
        Ok(o) => o.context("PowerShell failed")?,
        Err(_) => bail!("Excel didn't answer within 2 minutes; it may be showing a dialog or a cell may be in edit mode"),
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    let line = stdout.lines().rev().find(|l| l.trim_start().starts_with('{')).unwrap_or("").trim();
    let v: Value = serde_json::from_str(line).unwrap_or(Value::Null);
    if let Some(err) = v["error"].as_str() {
        if err.contains("0x800AC472") || err.contains("0x8001010A") || err.contains("rejected") {
            bail!("Excel is busy (a cell may be in edit mode or a dialog is open); press Escape in Excel and try again");
        }
        bail!("{err}");
    }
    if v.is_null() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("Excel automation failed: {}", stderr.lines().find(|l| !l.trim().is_empty()).unwrap_or("no answer"));
    }
    Ok(v)
}

#[cfg(not(windows))]
pub(super) fn run_ps(_script: &str, _args: &[&str]) -> Result<Value> {
    bail!("Excel automation is only on Windows")
}

const PS_COMMON: &str = r#"
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
trap { @{ error = "$($_.Exception.Message) $('0x{0:X8}' -f $_.Exception.HResult)" } | ConvertTo-Json -Compress; exit 0 }
function Txt($x) {
  if ($null -eq $x) { return '' }
  if ($x -is [double]) { return $x.ToString('R', [Globalization.CultureInfo]::InvariantCulture) }
  return [string]$x
}
function Grid($rng) {
  $v = $rng.Value2
  $rows = New-Object System.Collections.ArrayList
  if ($v -is [System.Array]) {
    for ($i = 1; $i -le $v.GetLength(0); $i++) {
      $r = New-Object System.Collections.ArrayList
      for ($k = 1; $k -le $v.GetLength(1); $k++) { [void]$r.Add((Txt $v[$i, $k])) }
      [void]$rows.Add(@($r.ToArray()))
    }
  } else { [void]$rows.Add(@((Txt $v))) }
  return ,($rows.ToArray())
}
function Book($want) {
  $xl = [Runtime.InteropServices.Marshal]::GetActiveObject('Excel.Application')
  foreach ($w in $xl.Workbooks) { if ($w.FullName -eq $want) { return $w } }
  throw "The workbook isn't open in Excel any more."
}
"#;

const INSPECT_PS: &str = r#"
param([string]$Want, [string]$Open)
$xl = $null
try { $xl = [Runtime.InteropServices.Marshal]::GetActiveObject('Excel.Application') } catch { }
if ($Open) {
  $isOpen = $false
  if ($xl) { foreach ($w in $xl.Workbooks) { if ($w.FullName -eq $Open) { $isOpen = $true } } }
  if (-not $isOpen) {
    if (-not $xl) {
      try { $xl = New-Object -ComObject Excel.Application } catch { @{ error = 'NO_EXCEL' } | ConvertTo-Json -Compress; exit 0 }
      $xl.Visible = $true
    }
    [void]$xl.Workbooks.Open($Open)
  }
}
if (-not $xl) { '{"running":false}'; exit 0 }
$books = New-Object System.Collections.ArrayList
foreach ($wb in $xl.Workbooks) {
  if ($Open -and $wb.FullName -ne $Open) { continue }
  if ($Want -and $wb.Name -notlike "*$Want*") { continue }
  $sheets = New-Object System.Collections.ArrayList
  $tables = New-Object System.Collections.ArrayList
  $n = 0
  foreach ($ws in $wb.Worksheets) {
    $n++; if ($n -gt 20) { break }
    $ur = $ws.UsedRange
    $nr = [Math]::Min($ur.Rows.Count, 12); $nc = [Math]::Min($ur.Columns.Count, 60)
    $top = $ws.Range($ws.Cells($ur.Row, $ur.Column), $ws.Cells($ur.Row + $nr - 1, $ur.Column + $nc - 1))
    [void]$sheets.Add(@{ name = $ws.Name; r0 = $ur.Row; c0 = $ur.Column; rows = (Grid $top) })
    foreach ($lo in $ws.ListObjects) {
      [void]$tables.Add(@{ name = $lo.Name; sheet = $ws.Name; headers = (Grid $lo.HeaderRowRange); header_row = $lo.HeaderRowRange.Row; first_col = $lo.Range.Column; data_rows = $lo.ListRows.Count })
    }
  }
  $active = ''
  try { $active = $wb.ActiveSheet.Name } catch { }
  [void]$books.Add(@{ name = $wb.Name; full = $wb.FullName; active = $active; sheets = @($sheets.ToArray()); tables = @($tables.ToArray()) })
}
@{ running = $true; workbooks = @($books.ToArray()) } | ConvertTo-Json -Depth 8 -Compress
"#;

const WRITE_PS: &str = r#"
param([string]$In)
$j = Get-Content -Raw -Encoding UTF8 $In | ConvertFrom-Json
$wb = Book $j.workbook
$xl = $wb.Application
if ($j.backup) { $wb.SaveCopyAs($j.backup) }
$ws = $wb.Worksheets.Item($j.sheet)
$vals = @($j.values)
$n = $vals.Count
$m = [int]$j.ncols
$c0 = [int]$j.first_col
$hr = [int]$j.header_row
if ($j.headers) {
  $h = @($j.headers)
  for ($k = 0; $k -lt $h.Count; $k++) { $ws.Cells($hr, $c0 + $k).Value2 = [string]$h[$k] }
}
$lo = $null
if ($j.table) {
  $lo = $ws.ListObjects.Item($j.table)
  $c0 = $lo.Range.Column
  $body = $lo.DataBodyRange
  if ($null -eq $body) { $row = $lo.HeaderRowRange.Row + 1 }
  elseif ($lo.ListRows.Count -eq 1 -and $xl.WorksheetFunction.CountA($body) -eq 0) { $row = $body.Row }
  else { $row = $body.Row + $body.Rows.Count }
  $last = $row + $n - 1
  $below = $ws.Range($ws.Cells($row, $c0), $ws.Cells($last, $c0 + $m - 1))
  if ($lo.ShowTotals -or $xl.WorksheetFunction.CountA($below) -gt 0) {
    # Something sits under the table: let Excel make room, one table row at a time.
    $have = 0
    if ($null -ne $body -and -not ($lo.ListRows.Count -eq 1 -and $xl.WorksheetFunction.CountA($body) -eq 0)) { $have = $lo.ListRows.Count }
    $need = $have + $n - $lo.ListRows.Count
    for ($i = 0; $i -lt $need; $i++) { [void]$lo.ListRows.Add() }
  }
} else {
  $row = $hr + 1
  if ($j.headers) { $row = $hr + 1 }
  else {
    for ($k = 0; $k -lt $m; $k++) {
      $r = $ws.Cells($ws.Rows.Count, $c0 + $k).End(-4162).Row
      if ($r + 1 -gt $row) { $row = $r + 1 }
    }
  }
}
$arr = New-Object 'object[,]' $n, $m
for ($i = 0; $i -lt $n; $i++) {
  $r = @($vals[$i])
  for ($k = 0; $k -lt $m; $k++) { $arr[$i, $k] = $r[$k] }
}
$rng = $ws.Range($ws.Cells($row, $c0), $ws.Cells($row + $n - 1, $c0 + $m - 1))
$rng.Value2 = $arr
if ($lo) {
  $bottom = $lo.Range.Row + $lo.Range.Rows.Count - 1
  if ($lo.ShowTotals) { $bottom = $bottom - 1 }
  if ($row + $n - 1 -gt $bottom) {
    $lo.Resize($ws.Range($lo.HeaderRowRange.Cells(1, 1), $ws.Cells($row + $n - 1, $lo.Range.Column + $lo.Range.Columns.Count - 1)))
  }
}
@{ row = $row; first_col = $c0 } | ConvertTo-Json -Compress
"#;

const UNDO_PS: &str = r#"
param([string]$In)
$j = Get-Content -Raw -Encoding UTF8 $In | ConvertFrom-Json
$wb = Book $j.workbook
$ws = $wb.Worksheets.Item($j.sheet)
$r = [int]$j.row; $c = [int]$j.first_col
$rng = $ws.Range($ws.Cells($r, $c), $ws.Cells($r + [int]$j.rows - 1, $c + [int]$j.cols - 1))
[void]$rng.Delete(-4162)
if ($j.header_row) {
  [void]$ws.Range($ws.Cells([int]$j.header_row, $c), $ws.Cells([int]$j.header_row, $c + [int]$j.cols - 1)).ClearContents()
}
'{"ok":true}'
"#;

const READ_PS: &str = r#"
param([string]$In)
$j = Get-Content -Raw -Encoding UTF8 $In | ConvertFrom-Json
$wb = Book $j.workbook
$ws = $wb.Worksheets.Item($j.sheet)
$ur = $ws.UsedRange
$f = $ur.Formula
$forms = New-Object System.Collections.ArrayList
if ($f -is [System.Array]) {
  for ($i = 1; $i -le $f.GetLength(0); $i++) {
    $r = New-Object System.Collections.ArrayList
    for ($k = 1; $k -le $f.GetLength(1); $k++) { [void]$r.Add((Txt $f[$i, $k])) }
    [void]$forms.Add(@($r.ToArray()))
  }
} else { [void]$forms.Add(@((Txt $f))) }
@{ r0 = $ur.Row; c0 = $ur.Column; values = (Grid $ur); formulas = @($forms.ToArray()) } | ConvertTo-Json -Depth 6 -Compress
"#;

const WRITE_SHEET_PS: &str = r#"
param([string]$In)
$j = Get-Content -Raw -Encoding UTF8 $In | ConvertFrom-Json
$wb = Book $j.workbook
if ($j.create) {
  $name = [string]$j.sheet
  if ($name.Length -gt 31) { $name = $name.Substring(0, 31) }
  $base = $name; $n = 2
  $taken = @{}; foreach ($s in $wb.Worksheets) { $taken[$s.Name.ToLower()] = $true }
  while ($taken.ContainsKey($name.ToLower())) { $name = "$($base.Substring(0, [Math]::Min($base.Length, 28))) $n"; $n++ }
  $ws = $wb.Worksheets.Add([Type]::Missing, $wb.Worksheets.Item($wb.Worksheets.Count))
  $ws.Name = $name
} else { $ws = $wb.Worksheets.Item($j.sheet) }
if ($j.clear) {
  $c = $j.clear
  if ([int]$c.w -gt 0 -and [int]$c.h -gt 0) {
    [void]$ws.Range($ws.Cells([int]$c.r, [int]$c.c), $ws.Cells([int]$c.r + [int]$c.h - 1, [int]$c.c + [int]$c.w - 1)).ClearContents()
  }
}
$vals = @($j.values)
$n = $vals.Count; $m = [int]$j.ncols
$r0 = [int]$j.r0; $c0 = [int]$j.c0
$back = @()
if ($n -gt 0 -and $m -gt 0) {
  $arr = New-Object 'object[,]' $n, $m
  for ($i = 0; $i -lt $n; $i++) {
    $r = @($vals[$i])
    for ($k = 0; $k -lt $m; $k++) { if ($k -lt $r.Count) { $arr[$i, $k] = $r[$k] } }
  }
  $rng = $ws.Range($ws.Cells($r0, $c0), $ws.Cells($r0 + $n - 1, $c0 + $m - 1))
  $rng.Formula = $arr
  $back = Grid $rng
}
@{ sheet = $ws.Name; back = $back } | ConvertTo-Json -Depth 6 -Compress
"#;

const REMOVE_SHEET_PS: &str = r#"
param([string]$In)
$j = Get-Content -Raw -Encoding UTF8 $In | ConvertFrom-Json
$wb = Book $j.workbook
$xl = $wb.Application
$alerts = $xl.DisplayAlerts
$xl.DisplayAlerts = $false
try {
  foreach ($s in $wb.Worksheets) { if ($s.Name -eq $j.sheet) { $s.Delete() } }
  if ($j.query) { foreach ($q in $wb.Queries) { if ($q.Name -eq $j.query) { $q.Delete() } } }
} finally { $xl.DisplayAlerts = $alerts }
'{"ok":true}'
"#;

const QUERY_PS: &str = r#"
param([string]$In)
$j = Get-Content -Raw -Encoding UTF8 $In | ConvertFrom-Json
$wb = Book $j.workbook
$xl = $wb.Application
$q = $null; $ws = $null
try {
  $q = $wb.Queries.Add([string]$j.name, [string]$j.m)
  $ws = $wb.Worksheets.Add([Type]::Missing, $wb.Worksheets.Item($wb.Worksheets.Count))
  $sheet = [string]$j.name
  if ($sheet.Length -gt 31) { $sheet = $sheet.Substring(0, 31) }
  try { $ws.Name = $sheet } catch { }
  $conn = "OLEDB;Provider=Microsoft.Mashup.OleDb.1;Data Source=`$Workbook`$;Location=`"$($j.name)`";Extended Properties=`"`""
  $lo = $ws.ListObjects.Add(0, $conn, [Type]::Missing, 1, $ws.Range('A1'))
  $lo.QueryTable.CommandType = 2
  $lo.QueryTable.CommandText = @("SELECT * FROM [$($j.name)]")
  $lo.QueryTable.BackgroundQuery = $false
  [void]$lo.QueryTable.Refresh($false)
  $rows = $lo.ListRows.Count
  $first = @()
  if ($rows -gt 0) { $first = Grid $lo.DataBodyRange.Resize([Math]::Min($rows, 5)) }
  @{ sheet = $ws.Name; rows = $rows; headers = (Grid $lo.HeaderRowRange); first = $first } | ConvertTo-Json -Depth 6 -Compress
} catch {
  $msg = "$($_.Exception.Message)"
  $alerts = $xl.DisplayAlerts; $xl.DisplayAlerts = $false
  try { if ($ws) { $ws.Delete() } } catch { }
  try { if ($q) { $q.Delete() } } catch { }
  $xl.DisplayAlerts = $alerts
  @{ error = "The query didn't load: $msg" } | ConvertTo-Json -Compress
}
"#;
