//! Weights, tanks and loading conditions (spec WT-01 to WT-06), as `shipshape.loading`.
//!
//! The data is the plugin's main document in the design (storage@0.1). It has the same JSON as
//! a Python loading file: `items`, `tanks`, `conditions`, `downflooding` and `weather`. Units:
//! t, m, m³, t/m³; positions in the ship frame.
//!
//! A tank is a closed body, or the hull's inside cut by a box of ship planes. A fill is a
//! percentage of the tank's volume, or `{"volume": m³}`. The fill plane is level, with the ship
//! upright. The free-surface moment is the content density times the second moment of the fill
//! plane about its own longitudinal axis. A full or empty tank has none.
//!
//! Moved from Shipshape in Shipshape 0.8.0. The note texts of the loading data stay in the plugin.

use serde_json::{Map, Value, json};

use crate::PluginError;
use crate::frame::{V3, dot, scale, sub};
use crate::host::{self, Body, call, num};
use crate::hydro::{Hull, ON_PLANE, SLAB};

/// A fill this close to empty or full (part of the volume) has no free surface.
const FULL: f64 = 1e-6;
/// A face is on the fill plane within this distance (mm).
const CUT_TOL: f64 = 0.01 + ON_PLANE;

// -- the document ---------------------------------------------------------------------------------

/// The plugin's document in the design, or an empty one.
pub fn load() -> Result<Value, PluginError> {
    let r = call("storage.get", json!({}))?;
    let mut doc = if r["document"].is_object() { r["document"].clone() } else { json!({}) };
    for k in ["items", "tanks", "conditions", "compartments", "damage_cases"] {
        if !doc[k].is_array() {
            doc[k] = json!([]);
        }
    }
    for k in ["downflooding", "weather"] {
        if !doc[k].is_object() {
            doc[k] = json!({});
        }
    }
    Ok(doc)
}

pub fn save(doc: &Value) -> Result<(), PluginError> {
    call("storage.set", json!({"document": doc}))?;
    Ok(())
}

/// Puts `entry` in the list `key` in place of the entry of the same name, or at the end.
pub fn upsert(doc: &mut Value, key: &str, entry: Value) {
    let list = doc[key].as_array_mut().expect("a list");
    match list.iter().position(|e| e["name"] == entry["name"]) {
        Some(i) => list[i] = entry,
        None => list.push(entry),
    }
}

/// Takes the entry `name` out of the list `key`. True when there was one.
pub fn remove(doc: &mut Value, key: &str, name: &str) -> bool {
    let list = doc[key].as_array_mut().expect("a list");
    let n = list.len();
    list.retain(|e| e["name"] != name);
    list.len() != n
}

/// Merges a loading file into the document: items, tanks and conditions by name; downflooding
/// points and weather inputs by key. `extra` checks and merges the plugin's own keys (Shipshape:
/// `iso12217`); it runs after the lists and before the downflooding points.
pub fn merge_with(doc: &mut Value, add: &Value, extra: impl FnOnce(&mut Value, &Value) -> Result<(), String>)
                  -> Result<(), String> {
    if !add.is_object() {
        return Err("the loading data must be a JSON object".into());
    }
    for k in ["items", "tanks", "conditions", "compartments", "damage_cases"] {
        if let Some(v) = add.get(k) {
            let list = v.as_array().ok_or(format!("`{k}` must be a list"))?;
            if !doc[k].is_array() {
                doc[k] = json!([]);
            }
            for e in list {
                if !e["name"].is_string() {
                    return Err(format!("each entry of `{k}` needs a name"));
                }
                upsert(doc, k, e.clone());
            }
        }
    }
    extra(doc, add)?;
    for k in ["downflooding", "weather"] {
        if let Some(v) = add.get(k) {
            let m = v.as_object().ok_or(format!("`{k}` must be an object"))?;
            for (kk, vv) in m {
                doc[k][kk] = vv.clone();
            }
        }
    }
    Ok(())
}

/// Checks the document: each item has a body or all of mass, lcg, tcg, vcg; each tank has a
/// body or a box; each condition names items and tanks that are there.
pub fn check(doc: &Value) -> Result<(), String> {
    for i in doc["items"].as_array().into_iter().flatten() {
        let has = |k: &str| i[k].is_number();
        if !i["body"].is_string() && !(has("mass") && has("lcg") && has("tcg") && has("vcg")) {
            return Err(format!("item {}: give mass, lcg, tcg and vcg, or a body", i["name"]));
        }
    }
    for t in doc["tanks"].as_array().into_iter().flatten() {
        if t["body"].is_string() == t["box"].is_object() {
            return Err(format!("tank {}: give a body or a box, not both", t["name"]));
        }
    }
    let names = |k: &str| -> Vec<String> {
        doc[k].as_array().into_iter().flatten().filter_map(|e| e["name"].as_str().map(str::to_string)).collect()
    };
    for c in doc["compartments"].as_array().into_iter().flatten() {
        crate::damage::check_compartment(c)?;
    }
    let comps = names("compartments");
    for dc in doc["damage_cases"].as_array().into_iter().flatten() {
        for c in dc["compartments"].as_array().into_iter().flatten() {
            let n = c.as_str().unwrap_or_default();
            if !comps.iter().any(|x| x == n) {
                return Err(format!("damage case {}: no compartment {n:?}", dc["name"]));
            }
        }
    }
    let (items, tanks) = (names("items"), names("tanks"));
    for c in doc["conditions"].as_array().into_iter().flatten() {
        for i in c["items"].as_array().into_iter().flatten() {
            let n = i.as_str().unwrap_or_default();
            if !items.iter().any(|x| x == n) {
                return Err(format!("condition {}: no item {n:?}", c["name"]));
            }
        }
        for t in c["fills"].as_object().into_iter().flatten().map(|(k, _)| k) {
            if !tanks.iter().any(|x| x == t) {
                return Err(format!("condition {}: no tank {t:?}", c["name"]));
            }
        }
    }
    Ok(())
}

/// The fills of a condition from text: `name percent` or `name volume m3`, with `;` between.
pub fn parse_fills(text: &str) -> Result<Map<String, Value>, String> {
    let mut out = Map::new();
    for part in text.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        let mut words: Vec<&str> = part.split_whitespace().collect();
        let mut volume = false;
        if let Some(last) = words.last().copied() {
            if matches!(last, "m3" | "m³") {
                volume = true;
                words.pop();
            }
        }
        let Some(last) = words.pop() else { return Err(format!("`{part}`: give a tank name and a fill")) };
        let (num_s, vol2) = if let Some(s) = last.strip_suffix("m3").or_else(|| last.strip_suffix("m³")) {
            (s, true)
        } else {
            (last.trim_end_matches('%'), false)
        };
        let v: f64 = num_s.replace(',', ".").parse().map_err(|_| format!("`{part}`: the fill is not a number"))?;
        if words.is_empty() {
            return Err(format!("`{part}`: give the tank name before the fill"));
        }
        let name = words.join(" ");
        out.insert(name, if volume || vol2 { json!({"volume": v}) } else { json!(v) });
    }
    Ok(out)
}

// -- tanks ----------------------------------------------------------------------------------------

/// A tank made ready for level cuts: its bodies, its capacity and its extent (mm).
struct TankBody {
    name: String,
    bodies: Vec<String>,
    capacity: f64,
    z0: f64,
    z1: f64,
    cp: Value,
}

fn z_range(hull: &Hull, b: &Body) -> (f64, f64) {
    hull.frame.extent(b.lo, b.hi, 2)
}

impl TankBody {
    fn new(hull: &Hull, tank: &Value) -> Result<TankBody, PluginError> {
        let name = tank["name"].as_str().unwrap_or_default().to_string();
        let bodies = match tank["body"].as_str() {
            Some(b) => vec![b.to_string()],
            None => cut_from_hull(hull, &name, &tank["box"])?,
        };
        let m = host::measure(&bodies)?;
        let capacity: f64 = m.iter().map(|b| b.volume).sum();
        if !(capacity > 0.0) {
            return Err(crate::invalid("tanks", format!("tank {name} has no volume")));
        }
        let z0 = m.iter().map(|b| z_range(hull, b).0).fold(f64::INFINITY, f64::min);
        let z1 = m.iter().map(|b| z_range(hull, b).1).fold(f64::NEG_INFINITY, f64::max);
        let cp = host::checkpoint()?;
        Ok(TankBody { name, bodies, capacity, z0, z1, cp })
    }

    /// Volume (mm³), centroid (mm, ship) and the fill plane's transverse second moment about its
    /// centroid (mm⁴) below the level plane z (mm).
    fn at_height(&self, hull: &Hull, z: f64, moments: bool) -> Result<(f64, V3, f64), PluginError> {
        let fr = hull.frame;
        host::restore(&self.cp, true)?;
        let centroid = |bs: &[Body]| -> (f64, V3) {
            let v: f64 = bs.iter().map(|b| b.volume).sum();
            let mut c = [0.0; 3];
            for b in bs {
                for k in 0..3 {
                    c[k] += b.volume * b.center[k] / v;
                }
            }
            (v, fr.to_ship(c))
        };
        if z >= self.z1 - ON_PLANE {
            let (v, c) = centroid(&host::measure(&self.bodies)?);
            return Ok((v, c, 0.0));
        }
        if z <= self.z0 + ON_PLANE {
            return Ok((0.0, [f64::NAN; 3], 0.0));
        }
        let mut below = Vec::new();
        for b in host::measure(&self.bodies)? {
            let (lo, hi) = z_range(hull, &b);
            if hi <= z {
                below.push(b.name);
            } else if lo < z {
                below.extend(host::split(&b.name, fr.to_model([0.0, 0.0, z]), fr.up)?);
            }
        }
        let sub_: Vec<Body> = host::measure(&below)?.into_iter()
            .filter(|b| z_range(hull, b).1 <= z + CUT_TOL && b.volume > 0.0).collect();
        let (v, c) = centroid(&sub_);
        let mut it = 0.0;
        if moments && v > 0.0 {
            let mut faces = Vec::new();
            for b in &sub_ {
                for f in host::faces(&b.name)? {
                    let Some(n) = f.normal else { continue };
                    if dot(n, fr.up) > 1.0 - 1e-9 && (fr.to_ship(f.centroid)[2] - z).abs() <= CUT_TOL {
                        faces.push((b.name.clone(), f));
                    }
                }
            }
            let mut slabs = Vec::new();
            for (i, (body, f)) in faces.iter().enumerate() {
                slabs.push(host::extrude_face(body, &f.point, SLAB, &format!("__ss_fs_{i}"))?);
            }
            let props = host::inertia(&slabs)?;
            let area: f64 = faces.iter().map(|(_, f)| f.area).sum();
            let mut parts = Vec::new();
            for ((_, f), (mass, com, inertia)) in faces.iter().zip(&props) {
                let tr = inertia[0][0] + inertia[1][1] + inertia[2][2];
                let mut cov = [[0.0; 3]; 3];
                for a in 0..3 {
                    for b in 0..3 {
                        cov[a][b] = if a == b { 0.5 * tr } else { 0.0 } - inertia[a][b];
                    }
                }
                let m = fr.tensor_to_ship(cov);
                let cy = fr.to_ship(sub(*com, scale(fr.up, 0.5 * SLAB)))[1];
                parts.push((f.area, cy, m[1][1] * f.area / mass));
            }
            let cy: f64 = parts.iter().map(|(a, y, _)| a * y).sum::<f64>() / area.max(1e-300);
            it = parts.iter().map(|(a, y, m)| m + a * (y - cy).powi(2)).sum();
        }
        Ok((v, c, it))
    }

    /// The level (mm) that holds `volume` mm³: Illinois steps in a bracket.
    fn height_for(&self, hull: &Hull, volume: f64) -> Result<f64, PluginError> {
        let (mut lo, mut hi) = (self.z0, self.z1);
        let (mut f_lo, mut f_hi) = (-volume, self.capacity - volume);
        let mut z = lo + (hi - lo) * volume / self.capacity;
        let mut side = 0;
        for _ in 0..80 {
            let f = self.at_height(hull, z, false)?.0 - volume;
            if f.abs() <= 1e-9 * self.capacity {
                return Ok(z);
            }
            if f < 0.0 {
                lo = z;
                f_lo = f;
                if side == -1 {
                    f_hi /= 2.0;
                }
                side = -1;
            } else {
                hi = z;
                f_hi = f;
                if side == 1 {
                    f_lo /= 2.0;
                }
                side = 1;
            }
            z = lo + (hi - lo) * (-f_lo) / (f_hi - f_lo);
        }
        Err(PluginError::Trap(format!("tank {}: no level for {:.4} m³", self.name, volume * 1e-9)))
    }
}

/// The hull's inside cut by a box `{"x": [a, b], "y": [c, d], "z": [e, f]}` (m, ship planes).
fn cut_from_hull(hull: &Hull, name: &str, bx: &Value) -> Result<Vec<String>, PluginError> {
    let fr = hull.frame;
    // The hull in two on the centreplane first. A box plane near the keel can be almost
    // tangent to the bottom (the 100 ft hull at z = 0), and SolidCraft 0.62 then refuses the
    // cut of the whole hull but not of its halves (R-03, second retry of the Python code). The
    // plugin cannot retry a failed cut, so it always cuts in two first.
    let mut pieces = Vec::new();
    for b in host::measure(&hull.bodies)? {
        let (y0, y1) = fr.extent(b.lo, b.hi, 1);
        if y0 + ON_PLANE < 0.0 && 0.0 < y1 - ON_PLANE {
            pieces.extend(host::split(&b.name, fr.to_model([0.0, 0.0, 0.0]), fr.port)?);
        } else {
            pieces.push(b.name.clone());
        }
    }
    for (key, axis, dir) in [("x", 0, fr.fwd), ("y", 1, fr.port), ("z", 2, fr.up)] {
        let Some(r) = bx[key].as_array() else { continue };
        let (lo, hi) = (num(&r[0]) * 1e3, num(&r[1]) * 1e3);
        for (value, keep_above) in [(lo, true), (hi, false)] {
            if !value.is_finite() {
                continue;
            }
            let mut p = [0.0; 3];
            p[axis] = value;
            let origin = fr.to_model(p);
            let mut kept = Vec::new();
            for b in host::measure(&pieces)? {
                let (lo_b, hi_b) = fr.extent(b.lo, b.hi, axis);
                let inside = if keep_above { lo_b >= value - ON_PLANE } else { hi_b <= value + ON_PLANE };
                let outside = if keep_above { hi_b <= value + ON_PLANE } else { lo_b >= value - ON_PLANE };
                if inside {
                    kept.push(b.name);
                } else if !outside {
                    let parts = host::split(&b.name, origin, dir)?;
                    for q in host::measure(&parts)? {
                        if (dot(sub(q.center, origin), dir) > 0.0) == keep_above {
                            kept.push(q.name);
                        }
                    }
                }
            }
            pieces = kept;
        }
    }
    if pieces.is_empty() {
        return Err(crate::invalid("tanks", format!("tank {name}: the box does not cut the hull")));
    }
    Ok(pieces)
}

/// One tank at a fill (WT-04): the keys of `loading.TankState`. Leaves the design as it found it,
/// also when it fails (`host::guarded`).
fn fill(hull: &Hull, tank: &Value, how: &Value) -> Result<Value, PluginError> {
    host::guarded(|| fill_tank(hull, tank, how))
}

fn fill_tank(hull: &Hull, tank: &Value, how: &Value) -> Result<Value, PluginError> {
    let cp0 = host::checkpoint()?;
    let tb = TankBody::new(hull, tank)?;
    let name = &tb.name;
    let v = match how {
        Value::Object(o) => num(&o["volume"]) * 1e9,
        _ => tb.capacity * num(how) / 100.0,
    };
    if !(0.0 <= v && v <= tb.capacity * (1.0 + 1e-9)) {
        return Err(crate::invalid("conditions", format!(
            "tank {name}: fill {how} is outside 0 to {:.3} m³", tb.capacity * 1e-9)));
    }
    let z = if v <= FULL * tb.capacity { tb.z0 } else if v >= (1.0 - FULL) * tb.capacity { tb.z1 } else { tb.height_for(hull, v)? };
    let rho = tank["density"].as_f64().unwrap_or(1.0);
    let out = state(&tb, hull, z, rho)?;
    // Drop the tank's checkpoint, then go back to the design as it was.
    call("edit.restore_checkpoint", json!({"checkpoint": tb.cp, "forget": true}))?;
    host::restore(&cp0, false)?;
    Ok(out)
}

/// The tank's content below the level z (mm): the keys of `loading.TankState`.
fn state(tb: &TankBody, hull: &Hull, z: f64, rho: f64) -> Result<Value, PluginError> {
    let (vol, c, it) = tb.at_height(hull, z, true)?;
    let frac = vol / tb.capacity;
    let it = if frac <= FULL || frac >= 1.0 - FULL { 0.0 } else { it };
    let g = |k: usize| if vol > 0.0 { json!(c[k] * 1e-3) } else { Value::Null };
    Ok(json!({
        "name": tb.name, "sounding": (z - tb.z0) * 1e-3, "ullage": (tb.z1 - z) * 1e-3, "fill_height": z * 1e-3,
        "volume": vol * 1e-9, "percent": 100.0 * frac, "mass": rho * vol * 1e-9,
        "lcg": g(0), "tcg": g(1), "vcg": g(2), "fsm": rho * it * 1e-12, "it": it * 1e-12,
        "capacity": tb.capacity * 1e-9,
    }))
}

/// A tank calibration table (WT-05): the tank at `n` equal steps of the sounding from empty to
/// full, as `loading.calibration`. Leaves the design as it found it, also when it fails
/// (`host::guarded`).
pub fn calibration(hull: &Hull, tank: &Value, n: usize) -> Result<Vec<Value>, PluginError> {
    host::guarded(|| calibrate(hull, tank, n))
}

fn calibrate(hull: &Hull, tank: &Value, n: usize) -> Result<Vec<Value>, PluginError> {
    let cp0 = host::checkpoint()?;
    let tb = TankBody::new(hull, tank)?;
    let rho = tank["density"].as_f64().unwrap_or(1.0);
    let mut rows = Vec::with_capacity(n + 1);
    for i in 0..=n {
        rows.push(state(&tb, hull, tb.z0 + (tb.z1 - tb.z0) * i as f64 / n as f64, rho)?);
    }
    call("edit.restore_checkpoint", json!({"checkpoint": tb.cp, "forget": true}))?;
    host::restore(&cp0, false)?;
    Ok(rows)
}

// -- conditions -----------------------------------------------------------------------------------

/// The mass (t) and centre (m, ship frame) of a weight item: its numbers, or its body.
pub fn item_mass(hull: &Hull, it: &Value) -> Result<(f64, V3), PluginError> {
    Ok(match it["body"].as_str() {
        Some(body) => {
            let (mass_g, com, _) = host::inertia(&[body.to_string()])?.remove(0);
            let c = scale(hull.frame.to_ship(com), 1e-3);
            (it["mass"].as_f64().unwrap_or(mass_g * 1e-6), c)
        }
        None => (num(&it["mass"]), [num(&it["lcg"]), num(&it["tcg"]), num(&it["vcg"])]),
    })
}

/// Displacement, centre of gravity and free-surface moment of a condition (WT-06): the keys of
/// `loading.ConditionResult`.
pub fn evaluate(doc: &Value, hull: &Hull, name: &str) -> Result<Value, PluginError> {
    let cond = doc["conditions"].as_array().into_iter().flatten().find(|c| c["name"] == name)
        .ok_or_else(|| {
            let names: Vec<&str> = doc["conditions"].as_array().into_iter().flatten().filter_map(|c| c["name"].as_str()).collect();
            crate::invalid("condition", format!("no condition {name:?}; there are {names:?}"))
        })?;
    let find = |k: &str, n: &str| doc[k].as_array().into_iter().flatten().find(|e| e["name"] == n).cloned();
    let mut lines = Vec::new();
    for i in cond["items"].as_array().into_iter().flatten() {
        let n = i.as_str().unwrap_or_default();
        let it = find("items", n).ok_or_else(|| crate::invalid("condition", format!("condition {name}: no item {n:?}")))?;
        let (mass, c) = item_mass(hull, &it)?;
        let mut line = json!({"name": n, "group": it["group"].as_str().unwrap_or("lightship"), "mass": mass,
                              "lcg": c[0], "tcg": c[1], "vcg": c[2], "fsm": 0.0});
        if is_battery(&it) {
            line["battery"] = json!(true);
        }
        lines.push(line);
    }
    for (t, how) in cond["fills"].as_object().into_iter().flatten() {
        let tank = find("tanks", t).ok_or_else(|| crate::invalid("condition", format!("condition {name}: no tank {t:?}")))?;
        let st = fill(hull, &tank, how)?;
        if num(&st["mass"]) > 0.0 {
            lines.push(json!({"name": t, "group": "tank", "mass": st["mass"], "lcg": st["lcg"], "tcg": st["tcg"],
                              "vcg": st["vcg"], "fsm": st["fsm"], "percent": st["percent"]}));
        }
    }
    let mass: f64 = lines.iter().map(|l| num(&l["mass"])).sum();
    if !(mass > 0.0) {
        return Err(crate::invalid("condition", format!("condition {name} has no mass")));
    }
    let m = |k: &str| lines.iter().map(|l| num(&l["mass"]) * num(&l[k])).sum::<f64>() / mass;
    let (lcg, tcg, kg) = (m("lcg"), m("tcg"), m("vcg"));
    let fsm: f64 = lines.iter().map(|l| num(&l["fsm"])).sum();
    let mut out = json!({"name": name, "displacement": mass, "lcg": lcg, "tcg": tcg, "kg": kg, "fsm": fsm,
                         "kg_fluid": kg + fsm / mass, "lines": lines});
    if let Some(n) = arrival_note(doc, name, None) {
        out["notes"] = json!([n]);
    }
    Ok(out)
}

/// The downflooding points of the document, as (name, ship-frame point in m).
pub fn downflooding(doc: &Value) -> Vec<(String, V3)> {
    doc["downflooding"].as_object().into_iter().flatten()
        .filter_map(|(k, v)| Some((k.clone(), [v[0].as_f64()?, v[1].as_f64()?, v[2].as_f64()?])))
        .collect()
}

// --- EL4: battery items -------------------------------------------------------------------------

/// The weight group of a battery item.
pub const BATTERY: &str = "battery";
/// The note for the arrival condition of a battery craft, as `loading.ARRIVAL_NOTE`.
pub const ARRIVAL_NOTE: &str = "battery craft: the arrival condition has the same battery mass as departure";

/// True for a tank named FO..., or with "fuel" in its name, as `loading.is_fuel_tank`.
pub fn is_fuel_tank(name: &str) -> bool {
    let n = name.trim().to_lowercase();
    let b = n.as_bytes();
    (n.starts_with("fo") && (b.len() == 2 || !b[2].is_ascii_alphabetic())) || n.contains("fuel")
}

/// True for an item with the weight group battery.
pub fn is_battery(item: &Value) -> bool {
    item["weight_group"].as_str().is_some_and(|g| g.eq_ignore_ascii_case(BATTERY))
}

/// The battery items of the document, or of one condition, as `loading.battery_items`.
pub fn battery_items(doc: &Value, condition: Option<&str>) -> Vec<Value> {
    let names: Option<Vec<String>> = condition.map(|c| {
        doc["conditions"].as_array().into_iter().flatten().filter(|x| x["name"] == c)
            .flat_map(|x| x["items"].as_array().cloned().unwrap_or_default())
            .filter_map(|v| v.as_str().map(str::to_string)).collect()
    });
    doc["items"].as_array().into_iter().flatten()
        .filter(|i| is_battery(i))
        .filter(|i| names.as_ref().is_none_or(|n| n.iter().any(|x| i["name"] == x.as_str())))
        .cloned().collect()
}

/// The arrival note of a battery craft (battery items in the condition, no fuel tanks), as
/// `loading.arrival_note`. `arrival` None: the condition name says "arrival".
pub fn arrival_note(doc: &Value, condition: &str, arrival: Option<bool>) -> Option<String> {
    let arrival = arrival.unwrap_or_else(|| condition.to_lowercase().contains("arrival"));
    if !arrival || battery_items(doc, Some(condition)).is_empty() {
        return None;
    }
    let fuel = doc["tanks"].as_array().into_iter().flatten()
        .any(|t| is_fuel_tank(t["name"].as_str().unwrap_or_default()));
    (!fuel).then(|| ARRIVAL_NOTE.to_string())
}
