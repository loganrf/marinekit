//! Baseline and compare (phase 6, step A3; spec AS-08, AS-09), as `shipshape.compare`.
//!
//! A baseline keeps the inputs of a design (the loading data, the criteria, the heel angles) and
//! the result of each loading condition. The plugin keeps each baseline as a file of its own in
//! the design (`baselines/<name>.json`, storage@0.1). The JSON is the same as the Python
//! `Baseline.as_dict`, so a baseline can go from one front end to the other.
//!
//! The compare runs the conditions of the baseline again on the hull of the assembly. In each
//! condition, a weight group of the assembly replaces the baseline items of that group. A group
//! with no sub-assembly is "not modelled": its baseline value stays. The flag limits are user
//! settings; the defaults have no reference.
//!
//! Moved from Shipshape in Shipshape 0.8.0. The plugin gives the name of the compare drawing.

use std::collections::BTreeSet;

use serde_json::{Value, json};

use crate::craft::plugin::{clock, storage};
use crate::host::{self, call, num};
use crate::hydro::Hull;
use crate::{PluginError, invalid};

pub const FORMAT: i64 = 1;
const DIR: &str = "baselines/";
pub const NO_REFERENCE: &str = "The default limits (5 % lightship mass, 0.05 m draft, 10 % GMt) have no reference.";
/// The default flag limits: mass (% of the baseline lightship), draft (m), GMt (%).
pub const LIMITS: (f64, f64, f64) = (5.0, 0.05, 10.0);
/// The quantities of a condition that the compare shows, in order.
const QUANTITIES: [&str; 8] = ["displacement", "kg_fluid", "draft", "trim", "heel", "gmt", "gz_max", "heel_gz_max"];

/// The weight group of a lightship item: its `weight_group`, else its name without the prefix
/// of the estimate or of the assembly.
pub fn group_name(item: &Value) -> String {
    if let Some(g) = item["weight_group"].as_str().filter(|s| !s.is_empty()) {
        return g.to_string();
    }
    let name = item["name"].as_str().unwrap_or_default();
    for p in [crate::assembly::PREFIX, crate::assembly::LIGHTSHIP_PREFIX] {
        if let Some(rest) = name.strip_prefix(p) {
            return rest.to_string();
        }
    }
    name.to_string()
}

/// A baseline name: it is also a file name in the design.
pub fn check_name(name: &str) -> Result<String, PluginError> {
    let n = name.trim();
    if n.is_empty() || n.len() > 64 || n.contains(['/', '\\']) || n.starts_with('.') {
        return Err(invalid("name", "give a baseline name: at most 64 characters, no / or \\"));
    }
    Ok(n.to_string())
}

/// Today as YYYY-MM-DD (UTC), from the host clock.
pub fn today() -> String {
    let t = clock::now();
    // The clock gives ms or s since 1970: take s.
    let secs = if t > 100_000_000_000 { t / 1000 } else { t } as i64;
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}")
}

// -- storage ----------------------------------------------------------------------------------

/// The file of a baseline in the design. A file name takes only letters, digits, `-` and `_`:
/// any other byte of the name is `.` and two hex digits.
fn blob(name: &str) -> String {
    let mut s = String::from(DIR);
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b == b'-' || b == b'_' {
            s.push(b as char);
        } else {
            s += &format!(".{b:02X}");
        }
    }
    s + ".json"
}

/// The baseline name of a file name (without the folder and `.json`).
fn unblob(file: &str) -> Option<String> {
    let mut out = Vec::new();
    let b = file.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'.' {
            out.push(u8::from_str_radix(file.get(i + 1..i + 3)?, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The names of the baselines in the design, in order.
pub fn names() -> Result<Vec<String>, PluginError> {
    let r = call("storage.get", json!({}))?;
    let mut out: Vec<String> = r["blobs"].as_array().into_iter().flatten()
        .filter_map(|b| b["name"].as_str())
        .filter_map(|n| n.strip_prefix(DIR).and_then(|n| n.strip_suffix(".json")).and_then(unblob))
        .collect();
    out.sort();
    Ok(out)
}

pub fn put(base: &Value) -> Result<(), PluginError> {
    let name = base["name"].as_str().unwrap_or_default();
    storage::put_blob(&blob(name), base.to_string().as_bytes(), false, false)?;
    Ok(())
}

/// The baseline `name`, or the only one when `name` is empty.
pub fn get(name: &str) -> Result<Value, PluginError> {
    let all = names()?;
    let name = if name.trim().is_empty() {
        match all.as_slice() {
            [one] => one.clone(),
            [] => return Err(invalid("baseline", "the design has no baseline: save one with Baseline")),
            _ => return Err(invalid("baseline", format!("give the baseline name; there are {all:?}"))),
        }
    } else {
        name.trim().to_string()
    };
    if !all.contains(&name) {
        return Err(invalid("baseline", format!("no baseline {name:?}; there are {all:?}")));
    }
    let mut bytes = Vec::new();
    loop {
        let part = storage::get_blob(None, &blob(&name), bytes.len() as u64, 1 << 20)?;
        if part.is_empty() {
            break;
        }
        bytes.extend(part);
    }
    let v: Value = serde_json::from_slice(&bytes).map_err(|e| invalid("baseline", format!("baseline {name}: {e}")))?;
    check(&v)?;
    Ok(v)
}

pub fn remove(name: &str) -> Result<bool, PluginError> {
    if !names()?.iter().any(|n| n == name) {
        return Ok(false);
    }
    call("storage.delete_blob", json!({"name": blob(name)}))?;
    Ok(true)
}

/// A baseline from JSON (Python or plugin): the format and the keys.
pub fn check(v: &Value) -> Result<(), PluginError> {
    if v["format"].as_i64().unwrap_or(FORMAT) != FORMAT {
        return Err(invalid("data", format!("baseline format {} is not {FORMAT}", v["format"])));
    }
    for k in ["name", "hull", "criteria", "heels", "loading", "groups", "conditions"] {
        if v.get(k).is_none() {
            return Err(invalid("data", format!("a baseline needs `{k}`")));
        }
    }
    // A built-in set by its name, or a user set itself (a Python baseline with a criteria file).
    match &v["criteria"] {
        Value::Object(_) => crate::criteria::set_criteria(&v["criteria"]).map(|_| ()).map_err(|e| invalid("data", e))?,
        c if matches!(c.as_str(), Some("is2008-2.2" | "is2008-general")) => {}
        _ => return Err(invalid("data", "the plugin compares with the criteria is2008-2.2, is2008-general or a criteria set")),
    }
    Ok(())
}

// -- the baseline -----------------------------------------------------------------------------

/// Volume (m³), area (m²) and ship-frame extents (m) of the hull bodies.
pub fn hull_signature(hull: &Hull) -> Result<Value, PluginError> {
    let bodies = host::measure(&hull.bodies)?;
    let ext: Vec<Value> = (0..3).map(|k| {
        let (lo, hi) = bodies.iter().map(|b| hull.frame.extent(b.lo, b.hi, k))
            .fold((f64::INFINITY, f64::NEG_INFINITY), |a, e| (a.0.min(e.0), a.1.max(e.1)));
        json!([lo * 1e-3, hi * 1e-3])
    }).collect();
    Ok(json!({"bodies": hull.bodies, "volume": bodies.iter().map(|b| b.volume).sum::<f64>() * 1e-9,
              "area": bodies.iter().map(|b| b.area).sum::<f64>() * 1e-6, "extent": ext}))
}

/// The lightship weight groups of the items that the conditions `names` use.
pub fn groups(doc: &Value, hull: &Hull, names: &[String]) -> Result<Vec<Value>, PluginError> {
    let used: BTreeSet<String> = doc["conditions"].as_array().into_iter().flatten()
        .filter(|c| names.iter().any(|n| c["name"] == n.as_str()))
        .flat_map(|c| c["items"].as_array().into_iter().flatten().filter_map(|n| n.as_str().map(str::to_string)))
        .collect();
    let mut out: Vec<(String, Vec<(String, f64, [f64; 3])>)> = Vec::new();
    for it in doc["items"].as_array().into_iter().flatten() {
        let name = it["name"].as_str().unwrap_or_default();
        if !used.contains(name) || it["group"].as_str().unwrap_or("lightship") != "lightship" {
            continue;
        }
        let (mass, c) = crate::loading::item_mass(hull, it)?;
        let g = group_name(it);
        match out.iter_mut().find(|(n, _)| *n == g) {
            Some((_, v)) => v.push((name.to_string(), mass, c)),
            None => out.push((g, vec![(name.to_string(), mass, c)])),
        }
    }
    Ok(out.into_iter().map(|(name, its)| {
        let m: f64 = its.iter().map(|i| i.1).sum();
        let c = |k: usize| if m > 0.0 { its.iter().map(|i| i.1 * i.2[k]).sum::<f64>() / m } else { 0.0 };
        json!({"name": name, "mass": m, "lcg": c(0), "tcg": c(1), "vcg": c(2),
               "items": its.iter().map(|i| i.0.clone()).collect::<Vec<_>>()})
    }).collect())
}

/// The short record of one condition, from the result of `stab-gz`.
pub fn record(name: &str, out: &Value) -> Value {
    let (c, f) = (&out["condition"], &out["equilibrium"]);
    let pts = out["curve"]["points"].as_array().cloned().unwrap_or_default();
    let mut best = (f64::NEG_INFINITY, f64::NAN);
    for q in &pts {
        if num(&q["gz"]) > best.0 {
            best = (num(&q["gz"]), num(&q["heel"]));
        }
    }
    let a = &out["assessment"];
    let crit: Vec<Value> = a["checks"].as_array().into_iter().flatten().map(|k| json!({
        "id": k["id"], "text": k["text"], "value": k["value"], "limit": k["limit"], "unit": k["unit"], "passed": k["passed"],
    })).collect();
    json!({
        "name": name, "displacement": c["displacement"], "lcg": c["lcg"], "kg": c["kg"], "kg_fluid": c["kg_fluid"],
        "draft": f["draft"], "draft_ap": f["draft_ap"], "draft_fp": f["draft_fp"], "trim": f["trim"], "heel": f["heel"],
        "gmt": f["gmt"], "gz_max": best.0, "heel_gz_max": best.1, "criteria": crit,
        "passed": a["passed"].as_bool().unwrap_or(true),
    })
}

/// The names of the conditions to run: all, or the ones given (`;` between).
pub fn condition_names(doc: &Value, text: &str) -> Result<Vec<String>, PluginError> {
    let all: Vec<String> = doc["conditions"].as_array().into_iter().flatten()
        .filter_map(|c| c["name"].as_str().map(str::to_string)).collect();
    let want: Vec<String> = text.split(';').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect();
    if want.is_empty() {
        if all.is_empty() {
            return Err(invalid("conditions", "the loading data has no condition: add one with Loading condition"));
        }
        return Ok(all);
    }
    let missing: Vec<&String> = want.iter().filter(|w| !all.contains(w)).collect();
    if !missing.is_empty() {
        return Err(invalid("conditions", format!("no condition {missing:?}; there are {all:?}")));
    }
    Ok(want)
}

// -- the compare ------------------------------------------------------------------------------

/// The baseline's loading data with the assembly's weight groups in place of the baseline groups
/// of the same name; the modelled group names; the names of the groups not modelled yet.
pub fn assembly_loading(base: &Value, asm_groups: &[Value]) -> (Value, Vec<String>, Vec<String>) {
    let mut data = base["loading"].clone();
    let asm: Vec<&Value> = asm_groups.iter().filter(|g| num(&g["mass"]) > 0.0).collect();
    let has = |n: &str| asm.iter().any(|g| g["name"] == n);
    let bgroups = base["groups"].as_array().cloned().unwrap_or_default();
    let gname = |g: &Value| g["name"].as_str().unwrap_or_default().to_string();
    let modelled: Vec<String> = bgroups.iter().map(gname).filter(|n| has(n)).collect();
    let missing: Vec<String> = bgroups.iter().map(gname).filter(|n| !has(n)).collect();
    let names_of = |g: &Value| -> Vec<String> {
        g["items"].as_array().into_iter().flatten().filter_map(|n| n.as_str().map(str::to_string)).collect()
    };
    let mut gone: BTreeSet<String> = bgroups.iter().filter(|g| has(&gname(g))).flat_map(names_of).collect();
    for i in data["items"].as_array().into_iter().flatten() {
        if let Some(n) = i["name"].as_str().filter(|n| n.starts_with(crate::assembly::PREFIX)) {
            gone.insert(n.to_string());
        }
    }
    let mut items: Vec<Value> = data["items"].as_array().into_iter().flatten()
        .filter(|i| !gone.contains(i["name"].as_str().unwrap_or_default())).cloned().collect();
    let new: Vec<Value> = asm.iter().map(|g| json!({
        "name": format!("{}{}", crate::assembly::PREFIX, g["name"].as_str().unwrap_or_default()), "group": "lightship",
        "weight_group": g["name"], "mass": g["mass"], "lcg": g["lcg"], "tcg": g["tcg"], "vcg": g["vcg"],
    })).collect();
    items.extend(new.iter().cloned());
    data["items"] = json!(items);
    let light: BTreeSet<String> = bgroups.iter().flat_map(names_of).collect();
    if let Some(conds) = data["conditions"].as_array_mut() {
        for c in conds {
            let on: Vec<String> = c["items"].as_array().into_iter().flatten().filter_map(|n| n.as_str().map(str::to_string)).collect();
            let had = on.iter().any(|n| light.contains(n));
            let mut keep: Vec<Value> = on.into_iter().filter(|n| !gone.contains(n)).map(Value::from).collect();
            if had {
                keep.extend(new.iter().map(|i| i["name"].clone()));
            }
            c["items"] = json!(keep);
        }
    }
    (data, modelled, missing)
}

fn opt(v: &Value) -> Option<f64> {
    v.as_f64().filter(|x| !x.is_nan())
}

fn centre(rows: &[(f64, &Value)]) -> Value {
    let m: f64 = rows.iter().map(|r| r.0).sum();
    let c = |k: &str| if m > 0.0 { rows.iter().map(|r| r.0 * num(&r.1[k])).sum::<f64>() / m } else { 0.0 };
    json!({"mass": m, "lcg": c("lcg"), "tcg": c("tcg"), "vcg": c("vcg")})
}

/// Compare the assembly (its weight groups, the conditions run again, its hull signature) with
/// the baseline. `limits`: (mass %, draft m, GMt %). The keys are those of `Comparison.as_dict`.
pub fn compare(base: &Value, asm_groups: &[Value], now: &[Value], sig: &Value, limits: (f64, f64, f64),
               missing: &[String]) -> Value {
    let (mass_pct, draft_m, gmt_pct) = limits;
    let bgroups = base["groups"].as_array().cloned().unwrap_or_default();
    let light0: f64 = bgroups.iter().map(|g| num(&g["mass"])).sum();
    let mut notes: Vec<String> = Vec::new();
    if limits == LIMITS {
        notes.push(NO_REFERENCE.into());
    }
    let asm: Vec<&Value> = asm_groups.iter().filter(|g| num(&g["mass"]) > 0.0).collect();
    let short = |g: &Value| json!({"mass": g["mass"], "lcg": g["lcg"], "tcg": g["tcg"], "vcg": g["vcg"]});
    let mut groups: Vec<Value> = Vec::new();
    for g in &bgroups {
        let a = asm.iter().find(|x| x["name"] == g["name"]);
        groups.push(json!({"name": g["name"], "status": if a.is_some() { "modelled" } else { "not modelled" },
                           "baseline": short(g), "assembly": a.map(|x| short(x))}));
    }
    for a in &asm {
        if !bgroups.iter().any(|g| g["name"] == a["name"]) {
            groups.push(json!({"name": a["name"], "status": "new", "baseline": null, "assembly": short(a)}));
        }
    }
    for row in &mut groups {
        let m0 = if row["baseline"].is_object() { num(&row["baseline"]["mass"]) } else { 0.0 };
        let m1 = if row["assembly"].is_object() { num(&row["assembly"]["mass"]) } else { m0 };
        row["change"] = json!(m1 - m0);
        row["change_pct"] = if m0 > 0.0 { json!(100.0 * (m1 - m0) / m0) } else { Value::Null };
        row["flag"] = json!(light0 > 0.0 && (m1 - m0).abs() > mass_pct / 100.0 * light0);
    }
    let used: Vec<(f64, &Value)> = groups.iter().map(|r| {
        let c = if r["assembly"].is_object() { &r["assembly"] } else { &r["baseline"] };
        (num(&c["mass"]), c)
    }).collect();
    let after = centre(&used);
    let before = centre(&bgroups.iter().map(|g| (num(&g["mass"]), g)).collect::<Vec<_>>());
    let m1 = num(&after["mass"]);
    let modelled: Vec<Value> = groups.iter().filter(|g| g["status"] == "modelled").map(|g| g["name"].clone()).collect();
    let lightship = json!({"baseline": before, "assembly": after, "change": m1 - light0,
        "change_pct": if light0 > 0.0 { json!(100.0 * (m1 - light0) / light0) } else { Value::Null },
        "flag": light0 > 0.0 && (m1 - light0).abs() > mass_pct / 100.0 * light0,
        "modelled": modelled, "not_modelled": missing});

    let mut conds = Vec::new();
    let mut crit = Vec::new();
    for (b, a) in base["conditions"].as_array().into_iter().flatten().zip(now) {
        let mut rows = Vec::new();
        for q in QUANTITIES {
            let ch = match (opt(&b[q]), opt(&a[q])) {
                (Some(x), Some(y)) => Some(y - x),
                _ => None,
            };
            let flag = match (q, ch) {
                ("draft", Some(c)) => c.abs() > draft_m,
                ("gmt", Some(c)) => opt(&b[q]).is_some_and(|g| g != 0.0 && c.abs() > gmt_pct / 100.0 * g.abs()),
                _ => false,
            };
            rows.push(json!({"quantity": q, "baseline": b[q], "assembly": a[q], "change": ch, "flag": flag}));
        }
        conds.push(json!({"name": b["name"], "rows": rows,
                          "passed": {"baseline": b["passed"], "assembly": a["passed"]}}));
        let after: Vec<Value> = a["criteria"].as_array().cloned().unwrap_or_default();
        for c in b["criteria"].as_array().into_iter().flatten() {
            let n = after.iter().find(|x| x["id"] == c["id"]);
            let flag = c["passed"] == true && n.is_some_and(|n| n["passed"] == false);
            crit.push(json!({"condition": b["name"], "id": c["id"], "text": c["text"], "unit": c["unit"],
                             "limit": c["limit"], "baseline": c["value"], "baseline_passed": c["passed"],
                             "assembly": n.map(|n| n["value"].clone()), "assembly_passed": n.map(|n| n["passed"].clone()),
                             "flag": flag}));
        }
    }
    let (v0, v1, a0, a1) = (num(&base["hull"]["volume"]), num(&sig["volume"]), num(&base["hull"]["area"]), num(&sig["area"]));
    let changed = (v1 - v0).abs() > 1e-6 * v0.max(1.0) || (a1 - a0).abs() > 1e-6 * a0.max(1.0);
    if changed {
        notes.push(format!("The hull changed: volume {v0:.3} → {v1:.3} m³, area {a0:.3} → {a1:.3} m²."));
    }
    if !missing.is_empty() {
        notes.push(format!("Not modelled yet (the baseline value is used): {}.", missing.join(", ")));
    }
    let count = |v: &[Value]| v.iter().filter(|r| r["flag"] == true).count();
    let flags = count(&groups) + usize::from(lightship["flag"] == true)
        + conds.iter().map(|c| count(c["rows"].as_array().unwrap())).sum::<usize>() + count(&crit);
    json!({"baseline": base["name"], "date": base["date"],
           "limits": {"mass_pct": mass_pct, "draft_m": draft_m, "gmt_pct": gmt_pct},
           "hull_changed": changed, "hull": sig, "groups": groups, "lightship": lightship,
           "conditions": conds, "criteria": crit, "flags": flags, "notes": notes})
}

fn f(v: &Value, nd: usize) -> String {
    match v {
        Value::Bool(b) => if *b { "pass".into() } else { "FAIL".into() },
        Value::Number(_) => match v.as_f64() {
            Some(x) if x.is_finite() => format!("{x:.nd$}"),
            _ => "-".into(),
        },
        _ => "-".into(),
    }
}

fn flag(v: &Value) -> &'static str {
    if v["flag"] == true { "FLAG" } else { "" }
}

/// The compare as Markdown, as `compare.report`.
pub fn report(c: &Value) -> String {
    let l = &c["limits"];
    let mut out = vec![
        format!("# Compare with baseline \"{}\" ({})", c["baseline"].as_str().unwrap_or(""), c["date"].as_str().unwrap_or("")),
        String::new(),
        format!("Flags: {}. Limits: lightship mass {} %, draft {} m, GMt {} %.", c["flags"], num(&l["mass_pct"]),
                num(&l["draft_m"]), num(&l["gmt_pct"])),
        String::new(),
    ];
    let notes: Vec<&str> = c["notes"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    out.extend(notes.iter().map(|n| format!("- {n}")));
    if !notes.is_empty() {
        out.push(String::new());
    }
    out.push("## Weight groups (t, m)".into());
    out.push(String::new());
    out.push("| Group | Status | Baseline t | Assembly t | Change t | Change % | VCG baseline | VCG assembly | Flag |".into());
    out.push("| --- | --- | --- | --- | --- | --- | --- | --- | --- |".into());
    let mut rows: Vec<Value> = c["groups"].as_array().cloned().unwrap_or_default();
    let mut ls = c["lightship"].clone();
    ls["name"] = json!("Lightship");
    ls["status"] = json!("");
    rows.push(ls);
    for g in &rows {
        let (b, a) = (&g["baseline"], &g["assembly"]);
        out.push(format!("| {} | {} | {} | {} | {} | {} | {} | {} | {} |", g["name"].as_str().unwrap_or(""),
                         g["status"].as_str().unwrap_or(""), f(&b["mass"], 3), f(&a["mass"], 3), f(&g["change"], 3),
                         f(&g["change_pct"], 1), f(&b["vcg"], 3), f(&a["vcg"], 3), flag(g)));
    }
    out.push(String::new());
    out.push("## Conditions".into());
    out.push(String::new());
    for cond in c["conditions"].as_array().into_iter().flatten() {
        out.push(format!("### {}", cond["name"].as_str().unwrap_or("")));
        out.push(String::new());
        out.push("| Quantity | Baseline | Assembly | Change | Flag |".into());
        out.push("| --- | --- | --- | --- | --- |".into());
        for r in cond["rows"].as_array().into_iter().flatten() {
            out.push(format!("| {} | {} | {} | {} | {} |", r["quantity"].as_str().unwrap_or(""), f(&r["baseline"], 3),
                             f(&r["assembly"], 3), f(&r["change"], 3), flag(r)));
        }
        out.push(String::new());
    }
    out.push("## Criteria".into());
    out.push(String::new());
    out.push("| Condition | Criterion | Limit | Baseline | Result | Assembly | Result | Flag |".into());
    out.push("| --- | --- | --- | --- | --- | --- | --- | --- |".into());
    for r in c["criteria"].as_array().into_iter().flatten() {
        out.push(format!("| {} | {} {} | {} {} | {} | {} | {} | {} | {} |", r["condition"].as_str().unwrap_or(""),
                         r["id"].as_str().unwrap_or(""), r["text"].as_str().unwrap_or(""), f(&r["limit"], 3),
                         r["unit"].as_str().unwrap_or(""), f(&r["baseline"], 3), f(&r["baseline_passed"], 0),
                         f(&r["assembly"], 3), f(&r["assembly_passed"], 0), flag(r)));
    }
    out.join("\n") + "\n"
}

/// The compare as a short text for the note.
pub fn note_text(title: &str, c: &Value) -> String {
    let l = &c["limits"];
    let mut s = format!("{title} \"{}\" ({})\nFlags: {}. Limits: mass {} %, draft {} m, GMt {} %\n",
                        c["baseline"].as_str().unwrap_or(""), c["date"].as_str().unwrap_or(""), c["flags"],
                        num(&l["mass_pct"]), num(&l["draft_m"]), num(&l["gmt_pct"]));
    s += "\nWeight group (t): baseline, assembly, change\n";
    let mut rows: Vec<Value> = c["groups"].as_array().cloned().unwrap_or_default();
    let mut ls = c["lightship"].clone();
    ls["name"] = json!("Lightship");
    ls["status"] = json!("");
    rows.push(ls);
    for g in &rows {
        let st = match g["status"].as_str() {
            Some("not modelled") => " (not modelled)",
            Some("new") => " (new)",
            _ => "",
        };
        s += &format!("{}{st}: {}, {}, {:+.3} {}\n", g["name"].as_str().unwrap_or(""), f(&g["baseline"]["mass"], 3),
                      f(&g["assembly"]["mass"], 3), num(&g["change"]), flag(g));
    }
    for cond in c["conditions"].as_array().into_iter().flatten() {
        s += &format!("\n{}: baseline, assembly, change\n", cond["name"].as_str().unwrap_or(""));
        for r in cond["rows"].as_array().into_iter().flatten() {
            s += &format!("{}: {}, {}, {} {}\n", r["quantity"].as_str().unwrap_or(""), f(&r["baseline"], 3),
                          f(&r["assembly"], 3), f(&r["change"], 3), flag(r));
        }
    }
    let changed: Vec<&Value> = c["criteria"].as_array().into_iter().flatten()
        .filter(|r| r["baseline_passed"] != r["assembly_passed"]).collect();
    if !changed.is_empty() {
        s += "\nCriteria with a new result:\n";
        for r in changed {
            s += &format!("{} {} {}: {} -> {} {}\n", r["condition"].as_str().unwrap_or(""), r["id"].as_str().unwrap_or(""),
                          r["text"].as_str().unwrap_or(""), f(&r["baseline_passed"], 0), f(&r["assembly_passed"], 0), flag(r));
        }
    }
    for n in c["notes"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        s += &format!("\n{n}");
    }
    s
}

/// A baseline as a short text for the note.
pub fn baseline_text(title: &str, b: &Value, all: &[String]) -> String {
    let mut s = format!("{title} \"{}\" ({}), criteria {}\nHull: {} ({:.3} m³)\n", b["name"].as_str().unwrap_or(""),
                        b["date"].as_str().unwrap_or(""), b["criteria"].as_str().or(b["criteria"]["name"].as_str()).unwrap_or(""),
                        b["hull"]["bodies"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join(", "),
                        num(&b["hull"]["volume"]));
    s += "\nWeight group (t, VCG m)\n";
    for g in b["groups"].as_array().into_iter().flatten() {
        s += &format!("{}: {:.3}, {:.3}\n", g["name"].as_str().unwrap_or(""), num(&g["mass"]), num(&g["vcg"]));
    }
    s += "\nCondition: displacement t, draft m, trim m, GMt m, GZ max m, criteria\n";
    for c in b["conditions"].as_array().into_iter().flatten() {
        s += &format!("{}: {}, {}, {}, {}, {}, {}\n", c["name"].as_str().unwrap_or(""), f(&c["displacement"], 3),
                      f(&c["draft"], 3), f(&c["trim"], 3), f(&c["gmt"], 3), f(&c["gz_max"], 3), f(&c["passed"], 0));
    }
    s += &format!("\nBaselines in the design: {}", all.join(", "));
    s
}

/// A quantity of a condition: its name on the sheet, its unit, and the decimals.
fn quantity(q: &str) -> (&'static str, Option<crate::units::Q>, usize) {
    use crate::units::Q;
    match q {
        "displacement" => ("Displacement", Some(Q::Mass), 3),
        "kg_fluid" => ("KG (fluid)", Some(Q::Len), 3),
        "draft" => ("Draft", Some(Q::Len), 3),
        "trim" => ("Trim", Some(Q::Len), 3),
        "heel" => ("Heel", None, 2),
        "gmt" => ("GMt", Some(Q::Len), 3),
        "gz_max" => ("GZ max", Some(Q::Len), 3),
        "heel_gz_max" => ("Angle of GZ max", None, 1),
        _ => ("?", None, 3),
    }
}

/// The compare sheet (A5): the weight groups and the conditions on the left, the criteria on
/// the right, the notes under the tables. The drawing units apply to masses and lengths; the
/// criteria keep their own units. Returns the drawing and the number of rows of each table.
/// `name`: the name of the drawing (Shipshape: "Shipshape compare").
pub fn drawing(name: &str, c: &Value) -> Result<Value, PluginError> {
    use crate::assembly::cut;
    use crate::draw::{self, Art, CAP_SMALL, Rect, table_up_to};
    use crate::units::Q;
    let u = crate::units::load()?;
    let mark = |v: &Value| if v["flag"] == true { "FLAG".to_string() } else { "-".to_string() };
    let mut art = Art::default();

    // Weight groups, then the lightship.
    let mut rows: Vec<Value> = c["groups"].as_array().cloned().unwrap_or_default();
    let mut ls = c["lightship"].clone();
    ls["name"] = json!("Lightship");
    ls["status"] = json!("-");
    rows.push(ls);
    let m = |v: &Value| u.cell(v, Q::Mass, 3);
    let gcols = vec![
        ("Group".to_string(), rows.iter().map(|g| cut(g["name"].as_str().unwrap_or(""), 28)).collect::<Vec<_>>()),
        ("Status".to_string(), rows.iter().map(|g| g["status"].as_str().unwrap_or("-").to_string()).collect()),
        (u.head("Baseline", Q::Mass), rows.iter().map(|g| m(&g["baseline"]["mass"])).collect()),
        (u.head("Assembly", Q::Mass), rows.iter().map(|g| m(&g["assembly"]["mass"])).collect()),
        (u.head("Change", Q::Mass), rows.iter().map(|g| m(&g["change"])).collect()),
        ("Change (%)".to_string(), rows.iter().map(|g| draw::cell(&g["change_pct"], 1)).collect()),
        (u.head("VCG base", Q::Len), rows.iter().map(|g| u.cell(&g["baseline"]["vcg"], Q::Len, 3)).collect()),
        (u.head("VCG asm", Q::Len), rows.iter().map(|g| u.cell(&g["assembly"]["vcg"], Q::Len, 3)).collect()),
        ("Flag".to_string(), rows.iter().map(&mark).collect()),
    ];
    // The weight groups use all the width at the top. Under them: the conditions at the left
    // and the criteria at the right (above the title block).
    let used_g = table_up_to(&mut art, Rect { x: 18.0, y: 180.0, w: 390.0, h: 85.0 }, "Weight groups", &gcols, 2.5);
    let top = 265.0 - used_g - 8.0;
    let left = Rect { x: 18.0, y: 14.0, w: 200.0, h: top - 14.0 };

    // Conditions: one row for each quantity.
    let (mut cname, mut qname, mut b, mut a, mut ch, mut fl) = (vec![], vec![], vec![], vec![], vec![], vec![]);
    for cond in c["conditions"].as_array().into_iter().flatten() {
        for r in cond["rows"].as_array().into_iter().flatten() {
            let (label, q, dp) = quantity(r["quantity"].as_str().unwrap_or(""));
            let show = |v: &Value| match q {
                Some(q) => u.cell(v, q, dp),
                None => draw::cell(v, dp),
            };
            cname.push(cut(cond["name"].as_str().unwrap_or(""), 22));
            qname.push(match q {
                Some(q) => format!("{label} ({})", u.name(q)),
                None => format!("{label} (°)"),
            });
            b.push(show(&r["baseline"]));
            a.push(show(&r["assembly"]));
            ch.push(show(&r["change"]));
            fl.push(mark(r));
        }
    }
    let n_cond = cname.len();
    let ccols = vec![("Condition".to_string(), cname), ("Quantity".to_string(), qname), ("Baseline".to_string(), b),
                     ("Assembly".to_string(), a), ("Change".to_string(), ch), ("Flag".to_string(), fl)];
    // Room for 4 lines of notes under the conditions.
    let rest = Rect { x: left.x, y: left.y + 24.0, w: left.w, h: left.h - 24.0 };
    let used_c = table_up_to(&mut art, rest, "Loading conditions", &ccols, 2.5);

    // Criteria.
    let crit: Vec<Value> = c["criteria"].as_array().cloned().unwrap_or_default();
    let res = |v: &Value| match v {
        Value::Bool(true) => "pass".to_string(),
        Value::Bool(false) => "FAIL".to_string(),
        _ => "-".to_string(),
    };
    let kcols = vec![
        ("Condition".to_string(), crit.iter().map(|r| cut(r["condition"].as_str().unwrap_or(""), 16)).collect::<Vec<_>>()),
        ("Criterion".to_string(), crit.iter().map(|r| cut(&format!("{} {}", r["id"].as_str().unwrap_or(""),
                                                                   r["text"].as_str().unwrap_or("")), 30)).collect()),
        ("Unit".to_string(), crit.iter().map(|r| r["unit"].as_str().filter(|s| !s.is_empty()).unwrap_or("-").to_string()).collect()),
        ("Baseline".to_string(), crit.iter().map(|r| draw::cell(&r["baseline"], 3)).collect()),
        // A head must not be empty: SolidCraft drops an empty line of a text.
        ("Result".to_string(), crit.iter().map(|r| res(&r["baseline_passed"])).collect()),
        ("Assembly".to_string(), crit.iter().map(|r| draw::cell(&r["assembly"], 3)).collect()),
        ("Result".to_string(), crit.iter().map(|r| res(&r["assembly_passed"])).collect()),
        ("Flag".to_string(), crit.iter().map(&mark).collect()),
    ];
    let right = Rect { x: 226.0, y: draw::TITLE_BLOCK[1] + 6.0, w: 182.0, h: top - draw::TITLE_BLOCK[1] - 6.0 };
    table_up_to(&mut art, right, "Criteria", &kcols, 2.5);

    // The notes under the conditions.
    let mut y = top - used_c - 6.0;
    for n in c["notes"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        if y < left.y + 2.0 {
            break;
        }
        art.text([left.x, y], &cut(n, 140), CAP_SMALL, "left");
        y -= 5.0;
    }
    let l = &c["limits"];
    let title = format!("Compare with baseline \"{}\" ({}): {} flags. Limits: lightship mass {} %, draft {}, GMt {} %.",
                        c["baseline"].as_str().unwrap_or(""), c["date"].as_str().unwrap_or(""), c["flags"],
                        num(&l["mass_pct"]), u.with(num(&l["draft_m"]), Q::Len, 3), num(&l["gmt_pct"]));
    let mut out = draw::publish(name, &title, art)?;
    out["rows"] = json!({"groups": rows.len(), "conditions": n_cond, "criteria": crit.len()});
    Ok(out)
}
