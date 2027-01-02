//! Spreadsheet operations carried out in code on a whole sheet: the AI writes the list of
//! operations once, and this runs it on every row (sorting, filtering, removing duplicates,
//! cleaning, splitting and merging columns, joining another sheet on a column, calculated
//! columns and pivots). Nothing here reads or writes a file: `work.rs` does that, and checks
//! what it wrote against [`Summary`].

use crate::data::{self, Cell, Filter, Table};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// One operation, in the order given.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    Sort { by: Vec<SortKey> },
    Filter { keep: Vec<Filter> },
    RemoveDuplicates {
        #[serde(default)]
        columns: Vec<String>,
    },
    Clean { column: String, steps: Vec<String> },
    Split {
        column: String,
        sep: String,
        into: Vec<String>,
        #[serde(default)]
        keep: bool,
    },
    Merge {
        columns: Vec<String>,
        #[serde(default)]
        sep: Option<String>,
        into: String,
        #[serde(default)]
        keep: bool,
    },
    Rename { column: String, to: String },
    Remove { columns: Vec<String> },
    Keep { columns: Vec<String> },
    Join {
        file: String,
        #[serde(default)]
        sheet: Option<String>,
        on: String,
        #[serde(default)]
        other_on: Option<String>,
        take: Vec<String>,
        #[serde(default)]
        only_matched: bool,
    },
    Calc { into: String, expr: String },
    Pivot {
        rows: Vec<String>,
        #[serde(default)]
        columns: Option<String>,
        values: String,
        agg: Agg,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SortKey {
    pub column: String,
    #[serde(default)]
    pub descending: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Agg {
    Sum,
    Count,
    Average,
    Min,
    Max,
}

/// The sheet after the operations.
#[derive(Clone, Debug, Default)]
pub struct Out {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<Cell>>,
    /// Calculated columns that can stay live formulas: column index and expression.
    pub formulas: Vec<(usize, String)>,
    /// What happened on the way, for the preview ("12 rows filtered out").
    pub notes: Vec<String>,
    /// Rows in the source.
    pub source_rows: usize,
}

/// What code compares after writing: the row count and each numeric column's total.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub rows: usize,
    pub totals: Vec<(String, f64)>,
}

impl Summary {
    pub fn of(headers: &[String], rows: &[Vec<Cell>]) -> Summary {
        let mut totals = Vec::new();
        for (i, h) in headers.iter().enumerate() {
            let mut sum = 0.0;
            let mut any = false;
            for r in rows {
                let n = match r.get(i) {
                    Some(Cell::Num(n)) => Some(*n),
                    Some(Cell::Text(t)) => data::parse_number(t),
                    None => None,
                };
                if let Some(n) = n {
                    sum += n;
                    any = true;
                }
            }
            if any {
                totals.push((h.clone(), sum));
            }
        }
        Summary { rows: rows.len(), totals }
    }

    /// The first way `got` differs from this, or None when they agree.
    pub fn differs(&self, got: &Summary) -> Option<String> {
        if self.rows != got.rows {
            return Some(format!("expected {} rows, found {}", self.rows, got.rows));
        }
        for (h, want) in &self.totals {
            let have = got.totals.iter().find(|(g, _)| data::norm(g) == data::norm(h)).map_or(0.0, |(_, v)| *v);
            if (want - have).abs() > 1e-6 * want.abs().max(1.0) {
                return Some(format!("column {h} totals {} instead of {}", data::fmt_num(have), data::fmt_num(*want)));
            }
        }
        None
    }
}

/// Reads another sheet for a join: (file, sheet).
pub type Loader<'a> = &'a dyn Fn(&str, Option<&str>) -> Result<Table>;

/// Runs `ops` in order on `t`.
pub fn run(ops: &[Op], t: &Table, load: Loader) -> Result<Out> {
    if ops.is_empty() {
        bail!("there are no operations");
    }
    let mut out = Out {
        headers: t.headers.clone(),
        rows: t.rows.iter().filter(|r| r.iter().any(|v| !v.trim().is_empty())).map(|r| r.iter().map(|v| Cell::Text(v.clone())).collect()).collect(),
        source_rows: t.rows.len(),
        ..Default::default()
    };
    for (n, op) in ops.iter().enumerate() {
        apply(op, &mut out, load).with_context(|| format!("operation {} ({})", n + 1, name(op)))?;
    }
    Ok(out)
}

fn name(op: &Op) -> &'static str {
    match op {
        Op::Sort { .. } => "sort",
        Op::Filter { .. } => "filter",
        Op::RemoveDuplicates { .. } => "remove_duplicates",
        Op::Clean { .. } => "clean",
        Op::Split { .. } => "split",
        Op::Merge { .. } => "merge",
        Op::Rename { .. } => "rename",
        Op::Remove { .. } => "remove",
        Op::Keep { .. } => "keep",
        Op::Join { .. } => "join",
        Op::Calc { .. } => "calc",
        Op::Pivot { .. } => "pivot",
    }
}

fn col(headers: &[String], name: &str) -> Result<usize> {
    let want = data::norm(name);
    headers.iter().position(|h| data::norm(h) == want).with_context(|| format!("there's no column \"{name}\"; the columns are: {}", headers.join(", ")))
}

fn apply(op: &Op, o: &mut Out, load: Loader) -> Result<()> {
    match op {
        Op::Sort { by } => {
            let keys: Vec<(usize, bool)> = by.iter().map(|k| Ok((col(&o.headers, &k.column)?, k.descending))).collect::<Result<_>>()?;
            o.rows.sort_by(|a, b| {
                for &(i, desc) in &keys {
                    let c = data::compare(&a[i], &b[i]);
                    let c = if desc { c.reverse() } else { c };
                    if c != std::cmp::Ordering::Equal {
                        return c;
                    }
                }
                std::cmp::Ordering::Equal
            });
        }
        Op::Filter { keep } => {
            let at: Vec<usize> = keep.iter().map(|f| col(&o.headers, &f.column)).collect::<Result<_>>()?;
            let before = o.rows.len();
            o.rows.retain(|r| keep.iter().zip(&at).all(|(f, &i)| data::passes(&r[i].text(), f)));
            o.notes.push(format!("{} rows filtered out", before - o.rows.len()));
        }
        Op::RemoveDuplicates { columns } => {
            let at: Vec<usize> = if columns.is_empty() { (0..o.headers.len()).collect() } else { columns.iter().map(|c| col(&o.headers, c)).collect::<Result<_>>()? };
            let mut seen = std::collections::HashSet::new();
            let before = o.rows.len();
            o.rows.retain(|r| seen.insert(at.iter().map(|&i| r[i].text().trim().to_lowercase()).collect::<Vec<_>>()));
            o.notes.push(format!("{} duplicate rows removed", before - o.rows.len()));
        }
        Op::Clean { column, steps } => {
            let i = col(&o.headers, column)?;
            for s in steps {
                data::check_step(s)?;
            }
            let mut failed = 0;
            for r in &mut o.rows {
                let mut cell = r[i].clone();
                for s in steps {
                    match data::run_step(s, cell.clone()) {
                        Ok(v) => cell = v,
                        Err(_) => {
                            failed += 1;
                            break;
                        }
                    }
                }
                r[i] = cell;
            }
            if failed > 0 {
                o.notes.push(format!("{failed} values in {column} couldn't be cleaned and were left as they were"));
            }
            o.formulas.retain(|(c, _)| *c != i);
        }
        Op::Split { column, sep, into, keep } => {
            let i = col(&o.headers, column)?;
            if into.is_empty() || sep.is_empty() {
                bail!("split needs a separator and the new columns' names");
            }
            let n = into.len();
            let mut new_cols: Vec<Vec<Cell>> = Vec::with_capacity(o.rows.len());
            for r in &o.rows {
                let v = r[i].text();
                let mut parts: Vec<String> = v.splitn(n, sep.as_str()).map(|p| p.trim().to_string()).collect();
                parts.resize(n, String::new());
                new_cols.push(parts.into_iter().map(Cell::Text).collect());
            }
            insert_columns(o, i + 1, into, new_cols);
            if !keep {
                remove_columns(o, &[i]);
            }
        }
        Op::Merge { columns, sep, into, keep } => {
            let at: Vec<usize> = columns.iter().map(|c| col(&o.headers, c)).collect::<Result<_>>()?;
            let sep = sep.clone().unwrap_or_else(|| " ".into());
            let first = *at.iter().min().context("merge needs columns")?;
            let cells: Vec<Vec<Cell>> = o.rows.iter().map(|r| vec![Cell::Text(at.iter().map(|&i| r[i].text().trim().to_string()).filter(|v| !v.is_empty()).collect::<Vec<_>>().join(&sep))]).collect();
            insert_columns(o, first, std::slice::from_ref(into), cells);
            if !keep {
                let shifted: Vec<usize> = at.iter().map(|&i| if i >= first { i + 1 } else { i }).collect();
                remove_columns(o, &shifted);
            }
        }
        Op::Rename { column, to } => {
            let i = col(&o.headers, column)?;
            o.headers[i] = to.clone();
        }
        Op::Remove { columns } => {
            let at: Vec<usize> = columns.iter().map(|c| col(&o.headers, c)).collect::<Result<_>>()?;
            remove_columns(o, &at);
        }
        Op::Keep { columns } => {
            let at: Vec<usize> = columns.iter().map(|c| col(&o.headers, c)).collect::<Result<_>>()?;
            o.headers = at.iter().map(|&i| o.headers[i].clone()).collect();
            for r in &mut o.rows {
                *r = at.iter().map(|&i| r[i].clone()).collect();
            }
            o.formulas = o.formulas.iter().filter_map(|(c, e)| at.iter().position(|i| i == c).map(|p| (p, e.clone()))).collect();
        }
        Op::Join { file, sheet, on, other_on, take, only_matched } => {
            let other = load(file, sheet.as_deref())?;
            let i = col(&o.headers, on)?;
            let j = col(&other.headers, other_on.as_deref().unwrap_or(on))?;
            let took: Vec<usize> = take.iter().map(|c| col(&other.headers, c)).collect::<Result<_>>()?;
            let mut index: HashMap<String, usize> = HashMap::new();
            for (k, r) in other.rows.iter().enumerate() {
                index.entry(key(r.get(j).map(String::as_str).unwrap_or(""))).or_insert(k);
            }
            let mut matched = 0;
            let mut cells = Vec::with_capacity(o.rows.len());
            let mut keep_row = Vec::with_capacity(o.rows.len());
            for r in &o.rows {
                match index.get(&key(&r[i].text())) {
                    Some(&k) => {
                        matched += 1;
                        keep_row.push(true);
                        cells.push(took.iter().map(|&c| Cell::Text(other.rows[k].get(c).cloned().unwrap_or_default())).collect());
                    }
                    None => {
                        keep_row.push(!only_matched);
                        cells.push(vec![Cell::Text(String::new()); took.len()]);
                    }
                }
            }
            let names: Vec<String> = took.iter().map(|&c| other.headers[c].clone()).collect();
            let end = o.headers.len();
            insert_columns(o, end, &names, cells);
            let before = o.rows.len();
            let mut flags = keep_row.into_iter();
            o.rows.retain(|_| flags.next().unwrap_or(true));
            o.notes.push(format!("{matched} of {before} rows matched in {}", file_label(file)));
            if before > o.rows.len() {
                o.notes.push(format!("{} unmatched rows left out", before - o.rows.len()));
            }
        }
        Op::Calc { into, expr } => {
            let e = Expr::parse(expr)?;
            for c in e.refs() {
                col(&o.headers, &c)?;
            }
            let mut empty = 0;
            let mut cells = Vec::with_capacity(o.rows.len());
            for r in &o.rows {
                match e.eval(&|name| col(&o.headers, name).ok().and_then(|i| number(&r[i]))) {
                    Some(v) if v.is_finite() => cells.push(vec![Cell::Num(v)]),
                    _ => {
                        empty += 1;
                        cells.push(vec![Cell::Text(String::new())]);
                    }
                }
            }
            let at = match col(&o.headers, into) {
                Ok(i) => {
                    for (r, c) in o.rows.iter_mut().zip(cells) {
                        r[i] = c.into_iter().next().unwrap_or(Cell::Text(String::new()));
                    }
                    o.formulas.retain(|(c, _)| *c != i);
                    i
                }
                Err(_) => {
                    let end = o.headers.len();
                    insert_columns(o, end, std::slice::from_ref(into), cells);
                    end
                }
            };
            o.formulas.push((at, expr.clone()));
            if empty > 0 {
                o.notes.push(format!("{empty} rows had no number for {into} and were left blank"));
            }
        }
        Op::Pivot { rows, columns, values, agg } => {
            let keys: Vec<usize> = rows.iter().map(|c| col(&o.headers, c)).collect::<Result<_>>()?;
            let across = columns.as_deref().map(|c| col(&o.headers, c)).transpose()?;
            let v = col(&o.headers, values)?;
            let mut groups: Vec<(Vec<String>, HashMap<String, Acc>)> = Vec::new();
            let mut at: HashMap<Vec<String>, usize> = HashMap::new();
            let mut across_vals: Vec<String> = Vec::new();
            for r in &o.rows {
                let k: Vec<String> = keys.iter().map(|&i| r[i].text().trim().to_string()).collect();
                let a = across.map(|i| r[i].text().trim().to_string()).unwrap_or_default();
                if across.is_some() && !across_vals.contains(&a) {
                    across_vals.push(a.clone());
                }
                let g = *at.entry(k.clone()).or_insert_with(|| {
                    groups.push((k, HashMap::new()));
                    groups.len() - 1
                });
                groups[g].1.entry(a).or_default().add(&r[v], *agg);
            }
            across_vals.sort_by(|x, y| data::compare(&Cell::Text(x.clone()), &Cell::Text(y.clone())));
            let mut headers: Vec<String> = keys.iter().map(|&i| o.headers[i].clone()).collect();
            let label = format!("{} of {}", agg_name(*agg), o.headers[v]);
            let cols: Vec<String> = if across.is_some() { across_vals.clone() } else { vec![String::new()] };
            headers.extend(if across.is_some() { cols.iter().map(|c| if c.is_empty() { "(blank)".to_string() } else { c.clone() }).collect() } else { vec![label] });
            groups.sort_by(|a, b| {
                for (x, y) in a.0.iter().zip(&b.0) {
                    let c = data::compare(&Cell::Text(x.clone()), &Cell::Text(y.clone()));
                    if c != std::cmp::Ordering::Equal {
                        return c;
                    }
                }
                std::cmp::Ordering::Equal
            });
            let n = groups.len();
            o.rows = groups
                .into_iter()
                .map(|(k, accs)| {
                    let mut row: Vec<Cell> = k.into_iter().map(Cell::Text).collect();
                    row.extend(cols.iter().map(|c| accs.get(c).and_then(|a| a.value(*agg)).map_or(Cell::Text(String::new()), Cell::Num)));
                    row
                })
                .collect();
            o.headers = headers;
            o.formulas.clear();
            o.notes.push(format!("{n} groups"));
        }
    }
    Ok(())
}

fn file_label(file: &str) -> String {
    std::path::Path::new(file).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| file.to_string())
}

fn key(v: &str) -> String {
    v.trim().to_lowercase()
}

fn number(c: &Cell) -> Option<f64> {
    match c {
        Cell::Num(n) => Some(*n),
        Cell::Text(t) => data::parse_number(t),
    }
}

fn agg_name(a: Agg) -> &'static str {
    match a {
        Agg::Sum => "Sum",
        Agg::Count => "Count",
        Agg::Average => "Average",
        Agg::Min => "Min",
        Agg::Max => "Max",
    }
}

#[derive(Default)]
struct Acc {
    sum: f64,
    nums: usize,
    count: usize,
    min: Option<f64>,
    max: Option<f64>,
}

impl Acc {
    fn add(&mut self, c: &Cell, _agg: Agg) {
        if !c.is_empty() {
            self.count += 1;
        }
        if let Some(n) = number(c) {
            self.sum += n;
            self.nums += 1;
            self.min = Some(self.min.map_or(n, |m| m.min(n)));
            self.max = Some(self.max.map_or(n, |m| m.max(n)));
        }
    }

    fn value(&self, agg: Agg) -> Option<f64> {
        match agg {
            Agg::Sum => (self.nums > 0).then_some(self.sum),
            Agg::Count => Some(self.count as f64),
            Agg::Average => (self.nums > 0).then(|| self.sum / self.nums as f64),
            Agg::Min => self.min,
            Agg::Max => self.max,
        }
    }
}

fn insert_columns(o: &mut Out, at: usize, names: &[String], cells: Vec<Vec<Cell>>) {
    let n = names.len();
    for (k, name) in names.iter().enumerate() {
        o.headers.insert(at + k, name.clone());
    }
    for (r, new) in o.rows.iter_mut().zip(cells) {
        for (k, c) in new.into_iter().enumerate() {
            r.insert(at + k, c);
        }
    }
    for (c, _) in &mut o.formulas {
        if *c >= at {
            *c += n;
        }
    }
}

fn remove_columns(o: &mut Out, at: &[usize]) {
    let mut at: Vec<usize> = at.to_vec();
    at.sort_unstable();
    at.dedup();
    for &i in at.iter().rev() {
        o.headers.remove(i);
        for r in &mut o.rows {
            if i < r.len() {
                r.remove(i);
            }
        }
        o.formulas.retain(|(c, _)| *c != i);
        for (c, _) in &mut o.formulas {
            if *c > i {
                *c -= 1;
            }
        }
    }
}

// ---------- calculated columns ----------

/// Arithmetic over columns: `[Price] * [Qty] - 2.5`, with + - * / and brackets.
#[derive(Clone, Debug)]
pub enum Expr {
    Num(f64),
    Col(String),
    Neg(Box<Expr>),
    Bin(Box<Expr>, char, Box<Expr>),
}

impl Expr {
    pub fn parse(s: &str) -> Result<Expr> {
        let toks = tokens(s)?;
        let mut p = 0;
        let e = sum(&toks, &mut p)?;
        if p != toks.len() {
            bail!("couldn't read \"{s}\" past {:?}", toks[p]);
        }
        Ok(e)
    }

    /// The columns it names.
    pub fn refs(&self) -> Vec<String> {
        match self {
            Expr::Num(_) => vec![],
            Expr::Col(c) => vec![c.clone()],
            Expr::Neg(e) => e.refs(),
            Expr::Bin(a, _, b) => {
                let mut v = a.refs();
                v.extend(b.refs());
                v
            }
        }
    }

    pub fn eval(&self, get: &dyn Fn(&str) -> Option<f64>) -> Option<f64> {
        Some(match self {
            Expr::Num(n) => *n,
            Expr::Col(c) => get(c)?,
            Expr::Neg(e) => -e.eval(get)?,
            Expr::Bin(a, op, b) => {
                let (x, y) = (a.eval(get)?, b.eval(get)?);
                match op {
                    '+' => x + y,
                    '-' => x - y,
                    '*' => x * y,
                    _ => {
                        if y == 0.0 {
                            return None;
                        }
                        x / y
                    }
                }
            }
        })
    }

    /// The same as an Excel formula on row `row`, with `headers` starting in column `c0`, or None
    /// when a column it names isn't in `headers`.
    pub fn excel_at(&self, headers: &[String], row: u32, c0: u32) -> Option<String> {
        Some(match self {
            Expr::Num(n) => data::fmt_num(*n),
            Expr::Col(c) => format!("{}{row}", letter(col(headers, c).ok()? as u32 + c0)),
            Expr::Neg(e) => format!("-({})", e.excel_at(headers, row, c0)?),
            Expr::Bin(a, op, b) => format!("({}{op}{})", a.excel_at(headers, row, c0)?, b.excel_at(headers, row, c0)?),
        })
    }
}

/// Column 1 is A, 27 is AA.
pub fn letter(mut n: u32) -> String {
    let mut s = Vec::new();
    while n > 0 {
        let r = (n - 1) % 26;
        s.push(b'A' + r as u8);
        n = (n - 1) / 26;
    }
    s.reverse();
    String::from_utf8(s).unwrap_or_default()
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Num(f64),
    Col(String),
    Op(char),
    Open,
    Close,
}

fn tokens(s: &str) -> Result<Vec<Tok>> {
    let mut out = Vec::new();
    let cs: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < cs.len() {
        let c = cs[i];
        match c {
            ' ' | '\t' => i += 1,
            '+' | '-' | '*' | '/' => {
                out.push(Tok::Op(c));
                i += 1;
            }
            '(' => {
                out.push(Tok::Open);
                i += 1;
            }
            ')' => {
                out.push(Tok::Close);
                i += 1;
            }
            '[' => {
                let end = cs[i..].iter().position(|&x| x == ']').context("a column name in [ ] isn't closed")?;
                out.push(Tok::Col(cs[i + 1..i + end].iter().collect::<String>().trim().to_string()));
                i += end + 1;
            }
            d if d.is_ascii_digit() || d == '.' => {
                let start = i;
                while i < cs.len() && (cs[i].is_ascii_digit() || cs[i] == '.') {
                    i += 1;
                }
                let t: String = cs[start..i].iter().collect();
                out.push(Tok::Num(t.parse().with_context(|| format!("\"{t}\" isn't a number"))?));
            }
            other => bail!("\"{other}\" can't be used here: use numbers, [Column] names, + - * / and brackets"),
        }
    }
    Ok(out)
}

fn sum(t: &[Tok], p: &mut usize) -> Result<Expr> {
    let mut e = product(t, p)?;
    while let Some(Tok::Op(op @ ('+' | '-'))) = t.get(*p) {
        *p += 1;
        e = Expr::Bin(Box::new(e), *op, Box::new(product(t, p)?));
    }
    Ok(e)
}

fn product(t: &[Tok], p: &mut usize) -> Result<Expr> {
    let mut e = unary(t, p)?;
    while let Some(Tok::Op(op @ ('*' | '/'))) = t.get(*p) {
        *p += 1;
        e = Expr::Bin(Box::new(e), *op, Box::new(unary(t, p)?));
    }
    Ok(e)
}

fn unary(t: &[Tok], p: &mut usize) -> Result<Expr> {
    match t.get(*p) {
        Some(Tok::Op('-')) => {
            *p += 1;
            Ok(Expr::Neg(Box::new(unary(t, p)?)))
        }
        Some(Tok::Num(n)) => {
            *p += 1;
            Ok(Expr::Num(*n))
        }
        Some(Tok::Col(c)) => {
            *p += 1;
            Ok(Expr::Col(c.clone()))
        }
        Some(Tok::Open) => {
            *p += 1;
            let e = sum(t, p)?;
            if t.get(*p) != Some(&Tok::Close) {
                bail!("a bracket isn't closed");
            }
            *p += 1;
            Ok(e)
        }
        other => bail!("expected a number or a [Column], found {other:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(rows: &[&[&str]]) -> Table {
        Table { headers: rows[0].iter().map(|s| s.to_string()).collect(), rows: rows[1..].iter().map(|r| r.iter().map(|s| s.to_string()).collect()).collect(), ..Default::default() }
    }

    fn no_files(_: &str, _: Option<&str>) -> Result<Table> {
        bail!("no files here")
    }

    fn ops(json: &str) -> Vec<Op> {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn sorts_filters_dedupes_and_calculates() {
        let t = table(&[&["Name", "Region", "Price", "Qty"], &["Ann", "East", "$10.00", "2"], &["Bob", "West", "5", "4"], &["ann", "east", "10", "2"], &["Cy", "East", "1,000", "1"]]);
        let o = run(
            &ops(r#"[{"op":"remove_duplicates","columns":["Name","Region"]},{"op":"filter","keep":[{"column":"Region","op":"equals","value":"east"}]},{"op":"calc","into":"Total","expr":"[Price] * [Qty]"},{"op":"sort","by":[{"column":"Total","descending":true}]}]"#),
            &t,
            &no_files,
        )
        .unwrap();
        assert_eq!(o.headers, ["Name", "Region", "Price", "Qty", "Total"]);
        assert_eq!(o.rows.len(), 2);
        assert_eq!(o.rows[0][0], Cell::Text("Cy".into()));
        assert_eq!(o.rows[0][4], Cell::Num(1000.0));
        assert_eq!(o.rows[1][4], Cell::Num(20.0));
        assert_eq!(o.formulas, vec![(4, "[Price] * [Qty]".to_string())]);
        assert_eq!(Expr::parse("[Price] * [Qty]").unwrap().excel_at(&o.headers, 2, 1).unwrap(), "(C2*D2)");
        assert!(o.notes.iter().any(|n| n == "1 duplicate rows removed"));
        assert_eq!(Summary::of(&o.headers, &o.rows).totals.iter().find(|(h, _)| h == "Total").unwrap().1, 1020.0);
    }

    #[test]
    fn splits_merges_and_pivots() {
        let t = table(&[&["Full name", "Team", "Month", "Sales"], &["Ann Lee", "A", "Jan", "10"], &["Bob Ray", "B", "Jan", "5"], &["Ann Lee", "A", "Feb", "7"], &["Cy Dee", "A", "Jan", "3"]]);
        let o = run(&ops(r#"[{"op":"split","column":"Full name","sep":" ","into":["First","Last"]},{"op":"merge","columns":["Last","First"],"sep":", ","into":"Sort name"}]"#), &t, &no_files).unwrap();
        assert_eq!(o.headers, ["Sort name", "Team", "Month", "Sales"]);
        assert_eq!(o.rows[0][0], Cell::Text("Lee, Ann".into()));
        let p = run(&ops(r#"[{"op":"pivot","rows":["Team"],"columns":"Month","values":"Sales","agg":"sum"}]"#), &t, &no_files).unwrap();
        assert_eq!(p.headers, ["Team", "Feb", "Jan"]);
        assert_eq!(p.rows, vec![vec![Cell::Text("A".into()), Cell::Num(7.0), Cell::Num(13.0)], vec![Cell::Text("B".into()), Cell::Text(String::new()), Cell::Num(5.0)]]);
        let c = run(&ops(r#"[{"op":"pivot","rows":["Team"],"values":"Sales","agg":"count"}]"#), &t, &no_files).unwrap();
        assert_eq!(c.headers, ["Team", "Count of Sales"]);
    }

    #[test]
    fn joins_another_sheet_on_a_column() {
        let t = table(&[&["Order", "Customer"], &["1", "c1"], &["2", "c9"], &["3", "C2"]]);
        let other = table(&[&["ID", "Email", "City"], &["c1", "a@x.com", "Oslo"], &["c2", "b@x.com", "Rome"]]);
        let load = move |f: &str, _: Option<&str>| if f == "customers.csv" { Ok(other.clone()) } else { bail!("no {f}") };
        let o = run(&ops(r#"[{"op":"join","file":"customers.csv","on":"Customer","other_on":"ID","take":["Email"]}]"#), &t, &load).unwrap();
        assert_eq!(o.headers, ["Order", "Customer", "Email"]);
        assert_eq!(o.rows[2][2], Cell::Text("b@x.com".into()));
        assert_eq!(o.rows[1][2], Cell::Text(String::new()));
        let m = run(&ops(r#"[{"op":"join","file":"customers.csv","on":"Customer","other_on":"ID","take":["City"],"only_matched":true}]"#), &t, &load).unwrap();
        assert_eq!(m.rows.len(), 2);
    }

    #[test]
    fn a_wrong_column_fails_before_anything_is_written() {
        let t = table(&[&["A"], &["1"]]);
        let e = run(&ops(r#"[{"op":"sort","by":[{"column":"B"}]}]"#), &t, &no_files).unwrap_err();
        assert!(format!("{e:#}").contains("there's no column \"B\""));
        assert!(Expr::parse("[A] ** 2").is_err());
        assert_eq!(letter(28), "AB");
    }

    #[test]
    fn summaries_catch_a_mismatch() {
        let h = vec!["N".to_string()];
        let a = Summary::of(&h, &[vec![Cell::Num(1.0)], vec![Cell::Text("2".into())]]);
        assert_eq!(a.totals, vec![("N".to_string(), 3.0)]);
        assert!(a.differs(&Summary::of(&h, &[vec![Cell::Num(3.0)]])).unwrap().contains("expected 2 rows"));
        assert!(a.differs(&Summary::of(&h, &[vec![Cell::Num(1.0)], vec![Cell::Num(5.0)]])).unwrap().contains("totals 6"));
        assert_eq!(a.differs(&a.clone()), None);
    }
}
