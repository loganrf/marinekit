//! Analysis of an assembly (phase 6, step A2): a port of `shipshape.assembly`.
//!
//! The role of a component is its property `shipshape.role` (or its parent's). The hull is the
//! `envelope` and `appendage` bodies. The lightship is a weight line for each body with mass
//! (`weight` and `appendage` bodies at their material's density, `mass-item` components at
//! `shipshape.mass_kg`), grouped by top-level sub-assembly. `make_envelope` makes a closed
//! envelope from plates and frames with two boolean cuts (AS-11).

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::PluginError;
use crate::frame::{Frame, V3};
use crate::host::{call, num, v3};
use crate::invalid;

pub const ROLE_KEY: &str = "shipshape.role";
pub const MASS_KEY: &str = "shipshape.mass_kg";
pub const CG_KEY: &str = "shipshape.cg_mm";
pub const ROLES: [&str; 8] = ["envelope", "weight", "mass-item", "appendage", "tank", "opening", "windage", "ignore"];
/// The roles of the bodies in the windage silhouette (AS-10).
pub const WINDAGE_ROLES: [&str; 5] = ["envelope", "weight", "mass-item", "appendage", "windage"];
/// The names of the assembly's weight items in the loading data start with this.
pub const PREFIX: &str = "Assembly: ";
/// The name prefix of the weight items of the Shipshape lightship estimate (they leave the
/// conditions when an assembly gives the lightship).
pub const LIGHTSHIP_PREFIX: &str = "Estimate: ";
pub const CONDITION: &str = "Lightship (assembly)";
const DEFAULT_MATERIAL: &str = "Default";

pub struct Part {
    pub id: i64,
    pub name: String,
    pub parent: Option<i64>,
    pub bodies: Vec<String>,
    pub occurrences: Vec<Value>,
    pub role: Vec<String>,
    pub mass_kg: Option<f64>,
    pub cg_mm: Option<V3>,
}

pub struct BodyRef {
    pub name: String,
    pub component: i64,
    pub placement: String,
    pub group: String,
    pub roles: Vec<String>,
    pub closed: bool,
}

pub struct Assembly {
    pub parts: BTreeMap<i64, Part>,
    pub bodies: Vec<BodyRef>,
    /// name, group, source, material, mass (t), lcg, tcg, vcg (m)
    pub lines: Vec<Value>,
    pub warnings: Vec<String>,
}

fn roles(text: &str, at: &str) -> Result<Vec<String>, PluginError> {
    let out: Vec<String> = text.split(',').map(|r| r.trim().to_ascii_lowercase()).filter(|r| !r.is_empty()).collect();
    if let Some(bad) = out.iter().find(|r| !ROLES.contains(&r.as_str())) {
        return Err(PluginError::Trap(format!("{at}: unknown role {bad}; the roles are {}", ROLES.join(", "))));
    }
    Ok(out)
}

fn text_of(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// The components with their roles and mass properties (AS-01, AS-02).
pub fn read_parts() -> Result<BTreeMap<i64, Part>, PluginError> {
    let lst = call("component.list", json!({"compact": true, "bodies": true}))?;
    let mut parts = BTreeMap::new();
    for c in lst["components"].as_array().into_iter().flatten() {
        let id = c["id"].as_i64().unwrap_or(0);
        let md = call("component.metadata", json!({"component": id}))?;
        let props = &md["properties"];
        let name = c["name"].as_str().unwrap_or_default().to_string();
        let at = format!("component {name}");
        let role = match text_of(&props[ROLE_KEY]) { Some(t) => roles(&t, &at)?, None => vec![] };
        let mass_kg = match text_of(&props[MASS_KEY]) {
            Some(t) => Some(t.parse::<f64>().map_err(|_| PluginError::Trap(format!("{at}, {MASS_KEY}: {t:?} is not a number")))?),
            None => None,
        };
        let cg_mm = match text_of(&props[CG_KEY]) {
            Some(t) => {
                let v: Vec<f64> = t.split(',').filter_map(|s| s.trim().parse().ok()).collect();
                if v.len() != 3 {
                    return Err(PluginError::Trap(format!("{at}, {CG_KEY}: give x,y,z in mm, not {t:?}")));
                }
                Some([v[0], v[1], v[2]])
            }
            None => None,
        };
        parts.insert(id, Part {
            id, name, parent: c["parent"].as_i64(),
            bodies: c["bodies"].as_array().into_iter().flatten().filter_map(|b| b.as_str().map(str::to_string)).collect(),
            occurrences: c["occurrences"].as_array().cloned().unwrap_or_default(),
            role, mass_kg, cg_mm,
        });
    }
    Ok(parts)
}

fn root(parts: &BTreeMap<i64, Part>) -> i64 {
    parts.values().find(|p| p.parent.is_none()).map(|p| p.id).unwrap_or(0)
}

/// The role of a component (its own, else its parent's), and the component that sets it.
fn effective(parts: &BTreeMap<i64, Part>, mut cid: i64) -> (Vec<String>, Option<i64>) {
    for _ in 0..256 {
        let Some(p) = parts.get(&cid) else { break };
        if !p.role.is_empty() {
            return (p.role.clone(), Some(cid));
        }
        match p.parent { Some(q) => cid = q, None => break }
    }
    (vec![], None)
}

fn top(parts: &BTreeMap<i64, Part>, mut cid: i64) -> String {
    let r = root(parts);
    if cid == r {
        return parts[&r].name.clone();
    }
    for _ in 0..256 {
        match parts[&cid].parent {
            Some(q) if q != r => cid = q,
            _ => break,
        }
    }
    parts[&cid].name.clone()
}

type M4 = [[f64; 4]; 4];

fn eye() -> M4 {
    let mut m = [[0.0; 4]; 4];
    for (i, row) in m.iter_mut().enumerate() {
        row[i] = 1.0;
    }
    m
}

fn mul(a: &M4, b: &M4) -> M4 {
    let mut m = [[0.0; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            m[i][j] = (0..4).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    m
}

/// An occurrence's transform: column-major in the reply.
fn transform(occ: &Value) -> M4 {
    let Some(t) = occ["transform"].as_array() else { return eye() };
    let mut m = eye();
    for (c, col) in t.iter().enumerate().take(4) {
        for r in 0..4 {
            m[r][c] = num(&col[r]);
        }
    }
    m
}

fn placement_matrix(parts: &BTreeMap<i64, Part>, cid: i64, path: &str) -> M4 {
    let mut m = eye();
    if !path.is_empty() {
        for seg in path.split('/') {
            if let Some(o) = parts.values().flat_map(|p| p.occurrences.iter()).find(|o| o["name"] == seg) {
                m = mul(&m, &transform(o));
            }
        }
        return m;
    }
    let r = root(parts);
    let mut chain = Vec::new();
    let mut c = cid;
    for _ in 0..256 {
        if c == r {
            break;
        }
        let Some(o) = parts[&c].occurrences.first() else { break };
        chain.push(o.clone());
        c = o["parent"].as_i64().unwrap_or(r);
    }
    for o in chain.iter().rev() {
        m = mul(&m, &transform(o));
    }
    m
}

fn apply(m: &M4, p: V3) -> V3 {
    let mut out = [0.0; 3];
    for (i, o) in out.iter_mut().enumerate() {
        *o = m[i][0] * p[0] + m[i][1] * p[1] + m[i][2] * p[2] + m[i][3];
    }
    out
}

/// "Battery (Electronics:2/Sensors:1)" → ("Electronics:2/Sensors:1"), when each part names an occurrence.
fn suffix(name: &str, occ: &BTreeMap<String, i64>) -> Option<String> {
    let name = name.strip_suffix(')')?;
    let i = name.rfind(" (")?;
    let path = &name[i + 2..];
    path.split('/').all(|s| occ.contains_key(s)).then(|| path.to_string())
}

/// Read the assembly (AS-01 to AS-06). `body_roles`: body name → role, in place of the
/// component's role.
type T3 = [[f64; 3]; 3];

fn t3(v: &Value) -> Option<T3> {
    let r = |i: usize| -> Option<[f64; 3]> {
        let row = v.get(i)?;
        Some([row.get(0)?.as_f64()?, row.get(1)?.as_f64()?, row.get(2)?.as_f64()?])
    };
    Some([r(0)?, r(1)?, r(2)?])
}

/// The inertia tensor (g·mm², model axes, about the body's own centre) of each placed body, by
/// the name that `inspect.measure` gives it (AS-07), as `assembly._inertia_map`.
fn inertia_map(parts: &BTreeMap<i64, Part>, names: &BTreeMap<String, Value>) -> Result<BTreeMap<String, T3>, PluginError> {
    let occ_name: BTreeMap<i64, String> = parts.values().flat_map(|p| p.occurrences.iter())
        .filter_map(|o| Some((o["id"].as_i64()?, o["name"].as_str()?.to_string()))).collect();
    let r = call("component.properties", json!({"component": 0, "descendants": true}))?;
    let mut out = BTreeMap::new();
    for b in r["bodies"].as_array().into_iter().flatten() {
        let Some(t) = t3(&b["inertia_g_mm2"]) else { continue };
        let name = b["name"].as_str().unwrap_or_default();
        let path: Vec<String> = b["path"].as_array().into_iter().flatten()
            .map(|i| occ_name.get(&i.as_i64().unwrap_or(-1)).cloned().unwrap_or_default()).collect();
        let long = format!("{name} ({})", path.join("/"));
        let key = if names.contains_key(&long) { long } else { name.to_string() };
        if names.contains_key(&key) && !out.contains_key(&key) {
            out.insert(key, t);
        }
    }
    Ok(out)
}

/// A tensor in model axes (g·mm²) in the ship axes (t·m²), as JSON.
fn ship_tensor(frame: &Frame, t: &T3) -> Value {
    let s = frame.tensor_to_ship(*t);
    json!(s.iter().map(|r| r.iter().map(|v| v * 1e-12).collect::<Vec<_>>()).collect::<Vec<_>>())
}

/// The parallel-axis term m·(|d|²·E − d·dᵀ).
fn shift(m: f64, d: V3) -> T3 {
    let dd = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
    let mut t = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            t[i][j] = m * (if i == j { dd } else { 0.0 } - d[i] * d[j]);
        }
    }
    t
}

fn add(a: &mut T3, b: &T3, k: f64) {
    for i in 0..3 {
        for j in 0..3 {
            a[i][j] += k * b[i][j];
        }
    }
}

pub fn read(frame: &Frame, body_roles: &BTreeMap<String, String>) -> Result<Assembly, PluginError> {
    let parts = read_parts()?;
    let r = root(&parts);
    let owner: BTreeMap<String, i64> = parts.values().flat_map(|p| p.bodies.iter().map(move |b| (b.clone(), p.id))).collect();
    let occ: BTreeMap<String, i64> = parts.values()
        .flat_map(|p| p.occurrences.iter().map(move |o| (o["name"].as_str().unwrap_or_default().to_string(), p.id))).collect();
    let measured = call("inspect.measure", json!({}))?;
    let mut warnings = Vec::new();
    let mut bodies = Vec::new();
    let mut info: BTreeMap<String, Value> = BTreeMap::new();
    for b in measured["bodies"].as_array().into_iter().flatten() {
        let name = b["name"].as_str().unwrap_or_default().to_string();
        let closed = b["closed"].as_bool().unwrap_or(false);
        let (cid, path, group) = match suffix(&name, &occ) {
            Some(path) => {
                let first = path.split('/').next().unwrap_or_default().to_string();
                let last = path.split('/').last().unwrap_or_default().to_string();
                (occ[&last], path.clone(), parts[&occ[&first]].name.clone())
            }
            None => {
                let cid = owner.get(&name).copied().unwrap_or(r);
                (cid, String::new(), top(&parts, cid))
            }
        };
        let mut role = effective(&parts, cid).0;
        if let Some(t) = body_roles.get(&name) {
            role = roles(t, &format!("body {name}"))?;
        }
        if role.is_empty() {
            if closed {
                role = vec!["weight".into()];
                warnings.push(format!("{name}: no role (in {}); taken as weight", parts[&cid].name));
            } else {
                role = vec!["ignore".into()];
                warnings.push(format!("{name}: an open body with no role; not used"));
            }
        }
        info.insert(name.clone(), b.clone());
        bodies.push(BodyRef { name, component: cid, placement: path, group, roles: role, closed });
    }

    let tensors = inertia_map(&parts, &info)?;
    let ship = |p: V3| { let s = frame.to_ship(p); [s[0] / 1e3, s[1] / 1e3, s[2] / 1e3] };
    let own = |name: &str| tensors.get(name).map(|t| ship_tensor(frame, t)).unwrap_or(Value::Null);
    let line = |name: &str, group: &str, source: &str, material: &str, mass: f64, c: V3, inertia: Value| json!({
        "name": name, "group": group, "source": source, "material": material, "mass": mass,
        "lcg": c[0], "tcg": c[1], "vcg": c[2], "inertia": inertia});
    let mut lines = Vec::new();
    let mut items: BTreeMap<(i64, String), Vec<usize>> = BTreeMap::new();
    for (i, b) in bodies.iter().enumerate() {
        if b.roles.iter().any(|r| r == "mass-item") {
            let setter = effective(&parts, b.component).1.unwrap_or(b.component);
            items.entry((setter, b.placement.clone())).or_default().push(i);
            continue;
        }
        if !b.roles.iter().any(|r| r == "weight" || r == "appendage") {
            continue;
        }
        let d = &info[&b.name];
        if !b.closed {
            warnings.push(format!("{}: an open body has no mass; not in the lightship", b.name));
            continue;
        }
        let material = d["material"].as_str().unwrap_or(DEFAULT_MATERIAL);
        if material == DEFAULT_MATERIAL {
            warnings.push(format!("{}: no material (SolidCraft's Default, {} g/cm³)", b.name, num(&d["density_g_cm3"])));
        }
        let mass = d["mass_g"].as_f64().unwrap_or(0.0) * 1e-6;
        if !(mass > 0.0) || !(num(&d["volume_mm3"]) > 0.0) {
            warnings.push(format!("{}: no measured mass; not in the lightship", b.name));
            continue;
        }
        lines.push(line(&b.name, &b.group, "material", material, mass, ship(v3(&d["center_of_mass"])), own(&b.name)));
    }
    for ((cid, path), members) in &items {
        let p = &parts[cid];
        let label = if path.is_empty() { p.name.clone() } else { format!("{} ({path})", p.name) };
        let group = bodies[members[0]].group.clone();
        let Some(kg) = p.mass_kg else {
            warnings.push(format!("{label}: mass-item with no {MASS_KEY}; the material mass is used"));
            for &i in members {
                let d = &info[&bodies[i].name];
                let mass = d["mass_g"].as_f64().unwrap_or(0.0) * 1e-6;
                if mass > 0.0 {
                    lines.push(line(&bodies[i].name, &group, "material", d["material"].as_str().unwrap_or(DEFAULT_MATERIAL), mass,
                                    ship(v3(&d["center_of_mass"])), own(&bodies[i].name)));
                }
            }
            continue;
        };
        let world = match p.cg_mm {
            Some(cg) => apply(&placement_matrix(&parts, *cid, path), cg),
            None => {
                let mut v = 0.0;
                let mut s = [0.0; 3];
                for &i in members {
                    let d = &info[&bodies[i].name];
                    let w = num(&d["volume_mm3"]);
                    if w > 0.0 {
                        let c = v3(&d["center_of_mass"]);
                        v += w;
                        for k in 0..3 { s[k] += w * c[k]; }
                    }
                }
                if !(v > 0.0) {
                    warnings.push(format!("{label}: mass-item with no closed body and no {CG_KEY}; not in the lightship"));
                    continue;
                }
                [s[0] / v, s[1] / v, s[2] / v]
            }
        };
        // Its inertia: that of its bodies about their common centre, scaled to the item's mass.
        let have: Vec<(f64, V3, &T3)> = members.iter().filter_map(|&i| {
            let n = &bodies[i].name;
            let m = info[n]["mass_g"].as_f64().unwrap_or(0.0);
            tensors.get(n).filter(|_| m > 0.0).map(|t| (m, v3(&info[n]["center_of_mass"]), t))
        }).collect();
        let total: f64 = have.iter().map(|h| h.0).sum();
        let inertia = if total > 0.0 {
            let c = [0, 1, 2].map(|k| have.iter().map(|h| h.0 * h.1[k]).sum::<f64>() / total);
            let mut t = [[0.0; 3]; 3];
            for (m, x, own_t) in &have {
                add(&mut t, own_t, 1.0);
                add(&mut t, &shift(*m, [x[0] - c[0], x[1] - c[1], x[2] - c[2]]), 1.0);
            }
            let k = kg * 1e3 / total;
            for r in t.iter_mut() {
                for v in r.iter_mut() {
                    *v *= k;
                }
            }
            ship_tensor(frame, &t)
        } else {
            Value::Null
        };
        lines.push(line(&label, &group, "mass-item", "", kg * 1e-3, ship(world), inertia));
    }
    for p in parts.values() {
        if p.role.iter().any(|r| r == "mass-item") && p.mass_kg.is_some() && !items.keys().any(|k| k.0 == p.id) {
            let Some(cg) = p.cg_mm else {
                warnings.push(format!("{}: mass-item with no body and no {CG_KEY}; not in the lightship", p.name));
                continue;
            };
            let world = apply(&placement_matrix(&parts, p.id, ""), cg);
            lines.push(line(&p.name, &top(&parts, p.id), "mass-item", "", p.mass_kg.unwrap_or(0.0) * 1e-3, ship(world), Value::Null));
        }
    }
    if lines.is_empty() {
        warnings.push("the assembly has no mass: give components the role weight or mass-item".into());
    }
    Ok(Assembly { parts, bodies, lines, warnings })
}

fn group_of(name: &str, lines: &[&Value]) -> Value {
    let mass: f64 = lines.iter().map(|l| num(&l["mass"])).sum();
    let c = |k: &str| if mass > 0.0 { lines.iter().map(|l| num(&l["mass"]) * num(&l[k])).sum::<f64>() / mass } else { 0.0 };
    json!({"name": name, "mass": mass, "lcg": c("lcg"), "tcg": c("tcg"), "vcg": c("vcg"), "lines": lines.len()})
}

impl Assembly {
    pub fn with_role(&self, role: &str) -> Vec<String> {
        self.bodies.iter().filter(|b| b.roles.iter().any(|r| r == role)).map(|b| b.name.clone()).collect()
    }

    /// The hull bodies: envelope and appendage (AS-03).
    pub fn hull_bodies(&self) -> Vec<String> {
        self.bodies.iter().filter(|b| b.roles.iter().any(|r| r == "envelope" || r == "appendage")).map(|b| b.name.clone()).collect()
    }

    /// The weight groups, in the order of the design.
    pub fn groups(&self) -> Vec<Value> {
        let mut order: Vec<String> = Vec::new();
        for l in &self.lines {
            let g = l["group"].as_str().unwrap_or_default().to_string();
            if !order.contains(&g) {
                order.push(g);
            }
        }
        order.iter().map(|g| {
            let ls: Vec<&Value> = self.lines.iter().filter(|l| l["group"] == g.as_str()).collect();
            group_of(g, &ls)
        }).collect()
    }

    pub fn total(&self) -> Value {
        group_of(CONDITION, &self.lines.iter().collect::<Vec<_>>())
    }

    /// The bodies that the wind sees (AS-10): all but the roles tank, opening and ignore.
    pub fn windage_bodies(&self) -> Vec<String> {
        self.bodies.iter().filter(|b| b.roles.iter().any(|r| WINDAGE_ROLES.contains(&r.as_str())))
            .map(|b| b.name.clone()).collect()
    }

    /// The lightship inertia about G (t·m², ship axes) and the radii of gyration (m), as
    /// `Assembly.inertia` (AS-07). A line with no inertia of its own is a point mass.
    pub fn inertia(&self) -> Value {
        let tot = self.total();
        let m = num(&tot["mass"]);
        let g = [num(&tot["lcg"]), num(&tot["tcg"]), num(&tot["vcg"])];
        let mut t = [[0.0; 3]; 3];
        let mut points = Vec::new();
        for l in &self.lines {
            let d = [num(&l["lcg"]) - g[0], num(&l["tcg"]) - g[1], num(&l["vcg"]) - g[2]];
            add(&mut t, &shift(num(&l["mass"]), d), 1.0);
            match t3(&l["inertia"]) {
                Some(own) => add(&mut t, &own, 1.0),
                None => points.push(l["name"].clone()),
            }
        }
        let k = |i: usize| if m > 0.0 { json!((t[i][i] / m).sqrt()) } else { Value::Null };
        json!({"mass": m, "centre": g, "inertia": t, "kxx": k(0), "kyy": k(1), "kzz": k(2), "point_masses": points})
    }

    pub fn to_json(&self) -> Value {
        json!({"groups": self.groups(), "total": self.total(), "inertia": self.inertia(), "lines": self.lines, "warnings": self.warnings,
               "bodies": self.bodies.iter().map(|b| json!({"name": b.name, "group": b.group, "roles": b.roles,
                   "placement": b.placement, "closed": b.closed})).collect::<Vec<_>>()})
    }
}

/// The loading data with the weight groups as lightship items. Items of an earlier assembly go
/// out; the items of the lightship estimate go out of the conditions (they stay in the list).
pub fn with_assembly(doc: &mut Value, groups: &[Value]) {
    let ours = |n: &Value| n.as_str().unwrap_or_default().starts_with(PREFIX);
    let gone = |n: &Value| ours(n) || n.as_str().unwrap_or_default().starts_with(LIGHTSHIP_PREFIX);
    let mut items: Vec<Value> = doc["items"].as_array().into_iter().flatten().filter(|i| !ours(&i["name"])).cloned().collect();
    let mut new = Vec::new();
    for g in groups.iter().filter(|g| num(&g["mass"]) > 0.0) {
        let r = |k: &str| (num(&g[k]) * 1e6).round() / 1e6;
        let name = json!(format!("{PREFIX}{}", g["name"].as_str().unwrap_or_default()));
        items.push(json!({"name": name, "group": "lightship", "mass": r("mass"), "lcg": r("lcg"), "tcg": r("tcg"), "vcg": r("vcg"),
                          "weight_group": g["name"]}));
        new.push(name);
    }
    let mut conds = Vec::new();
    for c in doc["conditions"].as_array().into_iter().flatten().filter(|c| c["name"] != CONDITION) {
        let mut c = c.clone();
        let mut on: Vec<Value> = c["items"].as_array().into_iter().flatten().filter(|n| !gone(n)).cloned().collect();
        on.extend(new.iter().cloned());
        c["items"] = json!(on);
        conds.push(c);
    }
    conds.push(json!({"name": CONDITION, "items": new, "fills": {}}));
    doc["items"] = json!(items);
    doc["conditions"] = json!(conds);
}

/// Sets the role (and the mass and centre of a mass item) of a component (AS-02).
pub fn set_role(component: &str, role: &str, mass_kg: Option<f64>, cg_mm: Option<&str>) -> Result<Value, PluginError> {
    let role = roles(role, "role").map_err(|e| invalid("role", match e { PluginError::Trap(t) => t, _ => "bad role".into() }))?;
    let md = call("component.metadata", json!({"component": component}))?;
    let mut props: Map<String, Value> = md["properties"].as_object().cloned().unwrap_or_default();
    if role.is_empty() {
        props.remove(ROLE_KEY);
    } else {
        props.insert(ROLE_KEY.into(), json!(role.join(",")));
    }
    if let Some(m) = mass_kg {
        props.insert(MASS_KEY.into(), json!(m.to_string()));
    }
    if let Some(cg) = cg_mm.map(str::trim).filter(|s| !s.is_empty()) {
        let v: Vec<f64> = cg.split(',').filter_map(|s| s.trim().parse().ok()).collect();
        if v.len() != 3 {
            return Err(invalid("cg_mm", "give x,y,z in mm"));
        }
        props.insert(CG_KEY.into(), json!(cg));
    }
    call("component.metadata.set", json!({"component": md["component"], "properties": props}))?;
    Ok(json!({"component": md["name"], "properties": props}))
}

// -- envelope from plates (AS-11) ------------------------------------------------------------

fn free_name(stem: &str) -> Result<String, PluginError> {
    let r = call("inspect.measure", json!({"names_only": true}))?;
    let names: Vec<String> = r["bodies"].as_array().into_iter().flatten().filter_map(|b| b["name"].as_str().map(str::to_string)).collect();
    Ok((1..).map(|n| format!("{stem}_{n}")).find(|n| !names.contains(n)).unwrap_or_default())
}

fn measure_raw(names: &[String]) -> Result<Vec<Value>, PluginError> {
    let r = call("inspect.measure", json!({"bodies": names}))?;
    Ok(r["bodies"].as_array().cloned().unwrap_or_default())
}

fn air_box(frame: &Frame, lo: V3, hi: V3, name: &str, cap_mm: Option<f64>) -> Result<String, PluginError> {
    call("solid.box", json!({"length": hi[0] - lo[0], "width": hi[1] - lo[1], "height": hi[2] - lo[2],
                             "corner": lo, "body_name": name}))?;
    let Some(cap) = cap_mm else { return Ok(name.to_string()) };
    let origin = frame.to_model([0.0, 0.0, cap]);
    let r = call("solid.split_body", json!({"body": name, "plane": {"origin": origin, "normal": frame.up}}))?;
    let mut pieces = vec![name.to_string()];
    pieces.extend(r["created_bodies"].as_array().into_iter().flatten().filter_map(|b| b.as_str().map(str::to_string)).filter(|b| b != name));
    let m = measure_raw(&pieces)?;
    let above: Vec<String> = m.iter().filter(|b| frame.to_ship(v3(&b["center_of_mass"]))[2] > cap)
        .filter_map(|b| b["name"].as_str().map(str::to_string)).collect();
    if !above.is_empty() {
        call("solid.remove", json!({"bodies": above}))?;
    }
    let keep: Vec<String> = pieces.into_iter().filter(|p| !above.contains(p)).collect();
    if keep.len() != 1 {
        return Err(PluginError::Trap(format!("the cap plane did not cut the air box in two ({keep:?})")));
    }
    if keep[0] != name {
        call("body.rename", json!({"body": keep[0], "name": name}))?;
    }
    Ok(name.to_string())
}

/// A closed envelope from plates and frames (AS-11). `cap_mm`: the top of an open deck, mm above
/// the baseline. The envelope stays in the design; the work bodies are removed.
pub fn make_envelope(plates: &[String], frame: &Frame, cap_mm: Option<f64>, name: &str) -> Result<Value, PluginError> {
    let margin = 200.0;
    let m = measure_raw(plates)?;
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    let mut plate_vol = 0.0;
    for b in &m {
        let (a, z) = (v3(&b["bbox"]["min"]), v3(&b["bbox"]["max"]));
        for k in 0..3 {
            lo[k] = lo[k].min(a[k] - margin);
            hi[k] = hi[k].max(z[k] + margin);
        }
        plate_vol += num(&b["volume_mm3"]);
    }
    let air = air_box(frame, lo, hi, &free_name("__ss_air")?, cap_mm)?;
    let bm = measure_raw(&[air.clone()])?;
    let ext: Vec<(f64, f64)> = (0..3).map(|k| frame.extent(v3(&bm[0]["bbox"]["min"]), v3(&bm[0]["bbox"]["max"]), k)).collect();
    let r = call("solid.combine", json!({"target": air, "tools": plates, "operation": "cut", "keep_tools": true}))?;
    let mut lumps = vec![air.clone()];
    lumps.extend(r["created_bodies"].as_array().into_iter().flatten().filter_map(|b| b.as_str().map(str::to_string)).filter(|b| *b != air));
    let lm = measure_raw(&lumps)?;
    let tol = 1.0;
    let outside = |b: &Value| (0..3).any(|k| {
        let e = frame.extent(v3(&b["bbox"]["min"]), v3(&b["bbox"]["max"]), k);
        e.0 < ext[k].0 + tol || ((k < 2 || cap_mm.is_none()) && e.1 > ext[k].1 - tol)
    });
    let out: Vec<String> = lm.iter().filter(|b| outside(b)).filter_map(|b| b["name"].as_str().map(str::to_string)).collect();
    let mut inner: Vec<&Value> = lm.iter().filter(|b| !outside(b)).collect();
    if out.is_empty() {
        return Err(PluginError::Trap("no outside air: the box round the plates is not larger than the plates".into()));
    }
    let env = air_box(frame, lo, hi, name, cap_mm)?;
    call("solid.combine", json!({"target": env, "tools": out, "operation": "cut"}))?;
    let e = measure_raw(&[env.clone()])?;
    inner.sort_by(|a, b| frame.to_ship(v3(&a["center_of_mass"]))[0].total_cmp(&frame.to_ship(v3(&b["center_of_mass"]))[0]));
    let comps: Vec<Value> = inner.iter().enumerate().map(|(i, b)| {
        let c = frame.to_ship(v3(&b["center_of_mass"]));
        json!({"name": format!("Compartment {}", i + 1), "volume": num(&b["volume_mm3"]) * 1e-9,
               "lcg": c[0] / 1e3, "tcg": c[1] / 1e3, "vcg": c[2] / 1e3})
    }).collect();
    let inner_names: Vec<String> = inner.iter().filter_map(|b| b["name"].as_str().map(str::to_string)).collect();
    if !inner_names.is_empty() {
        call("solid.remove", json!({"bodies": inner_names}))?;
    }
    let mut notes = Vec::new();
    if comps.is_empty() {
        notes.push("no closed compartment: the plates do not close a volume. Look for gaps at the joints, or give a cap height for an open deck");
    }
    Ok(json!({"body": env, "volume": num(&e[0]["volume_mm3"]) * 1e-9, "plates": plate_vol * 1e-9,
              "compartments": comps, "notes": notes}))
}

/// The note: weight groups, total, floating position, compartments and warnings.
pub fn text(title: &str, asm: &Value, floating: Option<&Value>, envelope: Option<&Value>, saved: bool) -> String {
    let mut t = format!("{title}\n");
    t.push_str("Group: mass t, LCG, TCG, VCG m\n");
    for g in asm["groups"].as_array().into_iter().flatten().chain(std::iter::once(&asm["total"])) {
        t.push_str(&format!("{}: {:.3}, {:.3}, {:.3}, {:.3}\n", g["name"].as_str().unwrap_or_default(),
                            num(&g["mass"]), num(&g["lcg"]), num(&g["tcg"]), num(&g["vcg"])));
    }
    if let Some(f) = floating {
        t.push_str(&format!("Afloat: draft {:.3} m, trim {:.3} m, heel {:.2}°, GMt {:.3} m\n",
                            num(&f["draft"]), num(&f["trim"]), num(&f["heel"]), num(&f["gmt"])));
    }
    let gy = &asm["inertia"];
    if gy["kxx"].as_f64().is_some_and(|k| k > 0.0) {
        t.push_str(&format!("Radii of gyration: kxx {:.3}, kyy {:.3}, kzz {:.3} m", num(&gy["kxx"]), num(&gy["kyy"]), num(&gy["kzz"])));
        if let Some(r) = gy["roll_period"].as_f64() {
            t.push_str(&format!("; roll period {r:.2} s (no added mass)"));
        }
        t.push('\n');
        if let Some(n) = gy["point_masses"].as_array().filter(|a| !a.is_empty()) {
            t.push_str(&format!("Warning: point masses (no body inertia): {}\n",
                                n.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>().join(", ")));
        }
    }
    if let Some(e) = envelope {
        t.push_str(&format!("Envelope from plates: {:.3} m³ ({} compartments)\n", num(&e["volume"]),
                            e["compartments"].as_array().map(|a| a.len()).unwrap_or(0)));
        for c in e["compartments"].as_array().into_iter().flatten() {
            t.push_str(&format!("  {}: {:.3} m³ at LCG {:.3} m\n", c["name"].as_str().unwrap_or_default(), num(&c["volume"]), num(&c["lcg"])));
        }
        for n in e["notes"].as_array().into_iter().flatten() {
            t.push_str(&format!("Warning: {}\n", n.as_str().unwrap_or_default()));
        }
    }
    for w in asm["warnings"].as_array().into_iter().flatten() {
        t.push_str(&format!("Warning: {}\n", w.as_str().unwrap_or_default()));
    }
    if saved {
        t.push_str(&format!("The groups are lightship items ({PREFIX}...) and the condition \"{CONDITION}\" in the loading data.\n"));
    }
    t
}

/// The drawing of `assembly-weights` (step A5).
pub const DRAWING: &str = "Shipshape assembly";

/// A text cut to `n` characters, with "..." at the end if it was longer.
pub fn cut(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        return s.to_string();
    }
    let mut out: String = s.chars().take(n.saturating_sub(3)).collect();
    out.push_str("...");
    out
}

/// The weight table by group (A5): one row for each top-level sub-assembly and the lightship,
/// then the floating position, the radii of gyration, the envelope and the warnings. The
/// drawing units apply. Returns the drawing and the rows of the table.
pub fn drawing(asm: &Value, floating: Option<&Value>, envelope: Option<&Value>, hull: &str) -> Result<Value, PluginError> {
    use crate::draw::{self, Art, CAP_SMALL, Rect, table};
    use crate::units::Q;
    let u = crate::units::load()?;
    let mut rows: Vec<Value> = asm["groups"].as_array().cloned().unwrap_or_default();
    let mut total = asm["total"].clone();
    total["name"] = json!("Lightship");
    rows.push(total);
    let light = num(&asm["total"]["mass"]);
    let names: Vec<String> = rows.iter().map(|r| cut(r["name"].as_str().unwrap_or_default(), 40)).collect();
    let lines: Vec<String> = rows.iter().map(|r| r["lines"].as_u64().map(|n| n.to_string()).unwrap_or_else(|| "-".into())).collect();
    let share: Vec<String> = rows.iter().map(|r| if light > 0.0 { format!("{:.1}", 100.0 * num(&r["mass"]) / light) } else { "-".into() }).collect();
    let c = |h: &str, key: &str, q: Q, dp: usize| (u.head(h, q), u.col(&rows, key, q, dp));
    let mut art = Art::default();
    let used = table(&mut art, Rect { x: 18.0, y: 100.0, w: 390.0, h: 165.0 }, "Weight groups (one for each top-level sub-assembly)", &[
        ("Group".into(), names), ("Bodies and items".into(), lines), c("Mass", "mass", Q::Mass, 3),
        ("% of lightship".into(), share), c("LCG", "lcg", Q::Len, 3), c("TCG", "tcg", Q::Len, 3), c("VCG", "vcg", Q::Len, 3),
    ]);
    let mut notes: Vec<String> = Vec::new();
    let l = |v: &Value| u.with(num(v), Q::Len, 3);
    if let Some(f) = floating {
        notes.push(format!("Lightship afloat: T {}, T AP {}, T FP {}, trim {}, heel {:.2}°, GMt {}.", l(&f["draft"]),
                           l(&f["draft_ap"]), l(&f["draft_fp"]), l(&f["trim"]), num(&f["heel"]), l(&f["gmt"])));
    }
    let gy = &asm["inertia"];
    if gy["kxx"].as_f64().is_some_and(|k| k > 0.0) {
        let roll = gy["roll_period"].as_f64().map(|r| format!(" Roll period {r:.2} s (no added mass of the water).")).unwrap_or_default();
        notes.push(format!("Radii of gyration about the lightship centre: kxx {}, kyy {}, kzz {}.{roll}", l(&gy["kxx"]), l(&gy["kyy"]), l(&gy["kzz"])));
    }
    if let Some(e) = envelope {
        notes.push(format!("Envelope from plates: {} ({} closed compartments).", u.with(num(&e["volume"]), Q::Volume, 3),
                           e["compartments"].as_array().map(|a| a.len()).unwrap_or(0)));
    }
    let warnings: Vec<String> = asm["warnings"].as_array().into_iter().flatten()
        .chain(envelope.and_then(|e| e["notes"].as_array()).into_iter().flatten())
        .filter_map(|w| w.as_str().map(str::to_string)).collect();
    // A line at the left of the title block is shorter (it must stay clear of the block).
    let chars = |y: f64, cap: f64| (if y < draw::TITLE_BLOCK[1] + 6.0 { 190.0 } else { 385.0 } / (0.7 * cap)) as usize;
    let mut y = 265.0 - used - 8.0;
    for n in &notes {
        art.text([18.0, y], &cut(n, chars(y, draw::CAP)), draw::CAP, "left");
        y -= 6.0;
    }
    let room = ((y - 16.0) / 5.0).floor().max(0.0) as usize;
    for (i, w) in warnings.iter().enumerate() {
        if i + 1 == room && warnings.len() > room {
            art.text([18.0, y], &format!("{} more warnings: see the note.", warnings.len() - i), CAP_SMALL, "left");
            break;
        }
        art.text([18.0, y], &cut(&format!("Warning: {w}"), chars(y, CAP_SMALL)), CAP_SMALL, "left");
        y -= 5.0;
    }
    let title = format!("Weights from assembly: {}. The masses come from the materials of the bodies and the masses of the mass items.",
                        if hull.is_empty() { "no hull" } else { hull });
    let mut out = draw::publish(DRAWING, &title, art)?;
    out["rows"] = json!(rows.iter().map(|r| r["name"].clone()).collect::<Vec<_>>());
    out["warnings"] = json!(warnings.len());
    Ok(out)
}
