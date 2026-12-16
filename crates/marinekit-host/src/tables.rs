//! EX-10: the tables of the analysis entries as CSV and JSON files.
//!
//! Each analysis entry keeps the tables of its last reply in the design (a plugin file
//! `tables/<entry>.json`, storage@0.1). The entry `export-tables` writes them as CSV and JSON
//! files in the folder that the user approved for the plugin (the grant `exports`).
//!
//! A table is an array of objects in the reply: its columns are the keys with a number, a text,
//! a true/false value or null. The values are the values of the reply: SI units (m, t, kN, kW,
//! degrees), as the reply gives them. The top-level numbers and texts of the reply are the
//! table `values` (key, value).
//!
//! Moved from Shipshape 0.5.0 in Shipshape 0.8.0. Each plugin gives its own list of analysis
//! entries and file name stem.

use serde_json::{Map, Value, json};

use crate::craft::plugin::storage;
use crate::host::call;
use crate::{PluginError, files, invalid};

/// The folder of the kept tables among the plugin's files.
const DIR: &str = "tables/";

/// The reply keys that are not results.
const SKIP: [&str; 4] = ["budget", "note", "drawing", "frame"];

/// One table: its name (the path in the reply), its columns and its rows.
pub struct Table {
    pub name: String,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
}

fn scalar(v: &Value) -> bool {
    !(v.is_array() || v.is_object())
}

/// The tables in a reply, in the order of its keys.
pub fn find(reply: &Value) -> Vec<Table> {
    let mut out = Vec::new();
    if let Some(top) = reply.as_object() {
        let values: Vec<Vec<Value>> = top.iter()
            .filter(|(k, v)| scalar(v) && !SKIP.contains(&k.as_str()))
            .map(|(k, v)| vec![json!(k), v.clone()])
            .collect();
        if !values.is_empty() {
            out.push(Table { name: "values".into(), columns: vec!["key".into(), "value".into()], rows: values });
        }
        let kept: Map<String, Value> = top.iter().filter(|(k, _)| !SKIP.contains(&k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone())).collect();
        object("", &kept, &mut out);
    }
    out
}

fn join(path: &str, key: &str) -> String {
    if path.is_empty() { key.to_string() } else { format!("{path}.{key}") }
}

/// An array of scalars (numbers, texts).
fn column(v: &Value) -> Option<&Vec<Value>> {
    v.as_array().filter(|a| !a.is_empty() && a.iter().all(scalar))
}

/// A matrix: an array of rows of scalars, all of one length.
fn matrix(v: &Value) -> Option<(usize, usize)> {
    let a = v.as_array().filter(|a| !a.is_empty())?;
    let m = column(&a[0])?.len();
    a.iter().all(|r| column(r).is_some_and(|c| c.len() == m)).then_some((a.len(), m))
}

/// The tables of an object: its arrays of scalars of one length side by side (one table for
/// each length), its matrices (the rows and columns named by an array of their length, when
/// there is one), and the tables inside its other values.
fn object(path: &str, m: &Map<String, Value>, out: &mut Vec<Table>) {
    let mut by_len: Vec<(usize, Vec<&String>)> = Vec::new();
    for (k, v) in m {
        if matrix(v).is_some() {
            continue;
        }
        if let Some(c) = column(v) {
            match by_len.iter_mut().find(|(n, _)| *n == c.len()) {
                Some((_, keys)) => keys.push(k),
                None => by_len.push((c.len(), vec![k])),
            }
        }
    }
    let one = by_len.len() == 1;
    for (n, keys) in &by_len {
        let name = if one && !path.is_empty() { path.to_string() } else { join(path, keys[0]) };
        let rows = (0..*n).map(|i| keys.iter().map(|k| m[*k][i].clone()).collect()).collect();
        out.push(Table { name, columns: keys.iter().map(|k| k.to_string()).collect(), rows });
    }
    for (k, v) in m {
        let Some((r, c)) = matrix(v) else { continue };
        // The rows are named by the first array of their length, the columns by the next one.
        let named = |n: usize| by_len.iter().find(|(len, _)| *len == n).map(|(_, keys)| keys.clone()).unwrap_or_default();
        let row_key = named(r).first().copied();
        let col_key = named(c).into_iter().find(|ck| Some(*ck) != row_key);
        let mut columns = vec![row_key.cloned().unwrap_or_else(|| "row".into())];
        for j in 0..c {
            columns.push(match col_key {
                Some(ck) => format!("{k} at {ck} {}", field(&m[ck][j])),
                None => format!("{k} {j}"),
            });
        }
        let rows = (0..r).map(|i| {
            let mut row = vec![row_key.map(|rk| m[rk][i].clone()).unwrap_or(json!(i))];
            row.extend(v[i].as_array().unwrap().iter().cloned());
            row
        }).collect();
        out.push(Table { name: join(path, k), columns, rows });
    }
    for (k, v) in m {
        if column(v).is_none() && matrix(v).is_none() {
            walk(&join(path, k), v, out);
        }
    }
}

fn walk(path: &str, v: &Value, out: &mut Vec<Table>) {
    match v {
        Value::Array(items) if !items.is_empty() && items.iter().all(Value::is_object) => {
            let mut columns: Vec<String> = Vec::new();
            for it in items {
                for (k, x) in it.as_object().unwrap() {
                    if scalar(x) && !columns.contains(k) {
                        columns.push(k.clone());
                    }
                }
            }
            if !columns.is_empty() {
                let rows = items.iter().map(|it| columns.iter().map(|c| it.get(c).cloned().unwrap_or(Value::Null)).collect()).collect();
                out.push(Table { name: path.to_string(), columns, rows });
            }
            // Tables inside the rows: named by the row's name, or its index.
            for (i, it) in items.iter().enumerate() {
                let tag = it["name"].as_str().map(str::to_string).unwrap_or_else(|| i.to_string());
                let inner: Map<String, Value> = it.as_object().unwrap().iter()
                    .filter(|(_, x)| !scalar(x)).map(|(k, x)| (k.clone(), x.clone())).collect();
                object(&format!("{path}[{tag}]"), &inner, out);
            }
        }
        Value::Object(m) => object(path, m, out),
        _ => {}
    }
}

/// A CSV field: quoted when it has a comma, a quote or a line break.
fn field(v: &Value) -> String {
    let s = match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    if s.contains([',', '"', '\n', '\r']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s }
}

/// The table as CSV: a head line with the column names, then one line for each row.
pub fn csv(t: &Table) -> String {
    let mut s = t.columns.iter().map(|c| field(&json!(c))).collect::<Vec<_>>().join(",");
    s.push('\n');
    for r in &t.rows {
        s.push_str(&r.iter().map(field).collect::<Vec<_>>().join(","));
        s.push('\n');
    }
    s
}

fn as_json(t: &Table) -> Value {
    let rows: Vec<Value> = t.rows.iter()
        .map(|r| Value::Object(t.columns.iter().cloned().zip(r.iter().cloned()).collect::<Map<_, _>>()))
        .collect();
    json!({"name": t.name, "columns": t.columns, "rows": rows})
}

/// Keeps the tables of an analysis reply in the design, in place of the earlier ones of that
/// entry. `analyses`: the entries whose tables are kept (not the edit, drawing and export
/// entries); other entries: nothing. A run with no note and no drawing does not change the design
/// (spec Q-01), so it keeps no tables either.
pub fn keep(analyses: &[&str], entry: &str, p: &Value, reply: &Value) -> Result<(), PluginError> {
    let shown = p["note"].as_bool().unwrap_or(true) || reply.get("drawing").is_some_and(|d| !d.is_null());
    if !analyses.contains(&entry) || !shown {
        return Ok(());
    }
    let tables = find(reply);
    if tables.is_empty() {
        return Ok(());
    }
    let doc = json!({"entry": entry, "tables": tables.iter().map(as_json).collect::<Vec<_>>()});
    storage::put_blob(&format!("{DIR}{entry}.json"), doc.to_string().as_bytes(), false, false)?;
    Ok(())
}

/// The entries that have kept tables, in the order of `analyses`.
fn kept(analyses: &[&str]) -> Result<Vec<String>, PluginError> {
    let r = call("storage.get", json!({}))?;
    let names: Vec<String> = r["blobs"].as_array().into_iter().flatten()
        .filter_map(|b| b["name"].as_str())
        .filter_map(|n| n.strip_prefix(DIR).and_then(|n| n.strip_suffix(".json")).map(str::to_string))
        .collect();
    Ok(analyses.iter().filter(|a| names.iter().any(|n| n == *a)).map(|a| a.to_string()).collect())
}

fn read(entry: &str) -> Result<Value, PluginError> {
    let name = format!("{DIR}{entry}.json");
    let mut bytes = Vec::new();
    loop {
        let part = storage::get_blob(None, &name, bytes.len() as u64, 1 << 20)?;
        if part.is_empty() {
            break;
        }
        bytes.extend(part);
    }
    serde_json::from_slice(&bytes).map_err(|e| invalid("entries", format!("the kept tables of {entry}: {e}")))
}

/// A file name part from a table name: letters, digits, `-` and `_`.
fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        let c = if c.is_ascii_alphanumeric() || c == '-' { c.to_ascii_lowercase() } else { '_' };
        if !(c == '_' && out.ends_with('_')) {
            out.push(c);
        }
    }
    out.trim_matches('_').chars().take(60).collect()
}

/// `export-tables`: writes the kept tables of the analyses as CSV files (one for each table) and
/// JSON files (one for each entry). `entries`: names of analysis entries, blank for all that
/// have tables. `format`: csv, json or both. `analyses`: as `keep`; `default_stem`: the file name
/// stem when the form gives no `name` (Shipshape: `shipshape`).
pub fn export_tables(analyses: &[&str], default_stem: &str, p: &Value) -> Result<Value, PluginError> {
    let stem = files::stem(p, default_stem)?;
    let format = p["format"].as_str().unwrap_or("both");
    if !["csv", "json", "both"].contains(&format) {
        return Err(invalid("format", "use csv, json or both"));
    }
    let have = kept(analyses)?;
    let text = p["entries"].as_str().unwrap_or("").trim().to_string();
    let wanted: Vec<String> = if text.is_empty() {
        have.clone()
    } else {
        text.split(|c: char| c.is_whitespace() || c == ',' || c == ';').filter(|s| !s.is_empty()).map(str::to_string).collect()
    };
    for w in &wanted {
        if !analyses.contains(&w.as_str()) {
            return Err(invalid("entries", format!("`{w}` is not an analysis entry; use {}", analyses.join(", "))));
        }
        if !have.contains(w) {
            return Err(invalid("entries", format!("`{w}` has no tables in this design: run it first")));
        }
    }
    if wanted.is_empty() {
        return Err(invalid("entries", "no analysis has tables in this design: run an analysis first"));
    }
    let write_files = p["write_files"].as_bool().unwrap_or(true);
    let mut files = Vec::new();
    let mut count = 0;
    for e in &wanted {
        let doc = read(e)?;
        if format != "csv" {
            let path = format!("{stem}-{e}.json");
            if write_files {
                files::write(&path, serde_json::to_string_pretty(&doc).unwrap_or_default().as_bytes())?;
            }
            files.push(json!({"path": path, "entry": e}));
        }
        for t in doc["tables"].as_array().into_iter().flatten() {
            count += 1;
            if format == "json" {
                continue;
            }
            let columns: Vec<String> = t["columns"].as_array().into_iter().flatten().filter_map(|c| c.as_str().map(str::to_string)).collect();
            let rows = t["rows"].as_array().into_iter().flatten()
                .map(|r| columns.iter().map(|c| r.get(c).cloned().unwrap_or(Value::Null)).collect())
                .collect();
            let table = Table { name: t["name"].as_str().unwrap_or("table").to_string(), columns, rows };
            let path = format!("{stem}-{e}-{}.csv", slug(&table.name));
            if write_files {
                files::write(&path, csv(&table).as_bytes())?;
            }
            files.push(json!({"path": path, "entry": e, "table": table.name, "rows": table.rows.len()}));
        }
    }
    Ok(json!({"files": files, "written": write_files, "entries": wanted, "tables": count}))
}

/// The note text of `export-tables`.
pub fn tables_text(title: &str, out: &Value) -> String {
    let files: Vec<String> = out["files"].as_array().into_iter().flatten()
        .filter_map(|f| f["path"].as_str().map(str::to_string)).collect();
    format!("{title}\n{} tables of {} written to the exports folder:\n{}",
            out["tables"], out["entries"].as_array().map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_default(),
            files.join("\n"))
}
