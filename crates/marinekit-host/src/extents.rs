//! The analysis extents: where AP, the centreplane and the baseline are, and the box that
//! percent inputs refer to (moved from Shipshape 0.5.2 in Shipshape 0.8.0).
//!
//! Each entry takes the origin of the ship frame from `origin_from`:
//!
//! - `design` (the default): the extents that the plugin saved in the design (Shipshape: the
//!   entry `analysis-extents`); else the origin of a frame that the plugin saved (Shipshape:
//!   `hull-setup`); else the model's extents.
//! - `model`: the model's extents. AP is the aft end of the hull's bounding box, the baseline
//!   is its lowest point (the keel) and the centreplane is the middle of its beam.
//! - `given`: the point `origin_x_mm`, `origin_y_mm`, `origin_z_mm` of the form. A run that
//!   gives an origin and no `origin_from` (a script, an older baseline) is `given`.
//!
//! The box goes from AP to FP (the saved length, else the bow end of the hull), from the
//! baseline to the top (the saved height, else the top of the hull), and across the full beam.
//! A percent of the height, length or half-breadth is a percent of this box: with the model's
//! extents, 0 % of the height is the keel and 100 % is the top of the hull.

use serde_json::{Value, json};

use crate::frame::{Frame, V3, dot, sub};
use crate::host::{self, Body, call};
use crate::{PluginError, invalid};

/// The names of the extents box in the timeline: the name start of its construction sketches
/// and the timeline folder. Each plugin has its own (Shipshape: `SS_Extents_`, "Shipshape extents").
#[derive(Clone, Copy, Debug)]
pub struct BoxNames {
    pub sketch_prefix: &'static str,
    pub folder: &'static str,
}

/// The analysis box in the ship frame (mm): x from AP, y to port, z above the baseline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Box3 {
    pub lo: V3,
    pub hi: V3,
}

impl Box3 {
    /// The ship coordinate (mm) at `pct` % of the box along axis `k` (0 length, 2 height).
    /// Along y (1), a percent of the half-breadth from the centreplane.
    pub fn at(&self, k: usize, pct: f64) -> f64 {
        if k == 1 {
            return pct / 100.0 * self.hi[1].max(-self.lo[1]);
        }
        self.lo[k] + pct / 100.0 * (self.hi[k] - self.lo[k])
    }

    /// The size (mm) along axis `k`; along y, the half-breadth.
    pub fn size(&self, k: usize) -> f64 {
        if k == 1 { self.hi[1].max(-self.lo[1]) } else { self.hi[k] - self.lo[k] }
    }

    /// The percent of the box at ship coordinate `v` along axis `k`.
    pub fn pct(&self, k: usize, v: f64) -> f64 {
        let base = if k == 1 { 0.0 } else { self.lo[k] };
        (v - base) / self.size(k).max(1e-9) * 100.0
    }

    pub fn to_json(&self) -> Value {
        json!({"lo": self.lo, "hi": self.hi})
    }
}

/// Where the origin of the ship frame comes from: `design`, `model` or `given`.
pub fn origin_from(p: &Value) -> Result<&'static str, PluginError> {
    match p["origin_from"].as_str() {
        Some("design") => Ok("design"),
        Some("model") => Ok("model"),
        Some("given") => Ok("given"),
        Some(other) => Err(invalid("origin_from", format!("use design, model or given, not `{other}`"))),
        None if ["origin_x_mm", "origin_y_mm", "origin_z_mm"].iter().any(|k| p[*k].is_number()) => Ok("given"),
        None => Ok("design"),
    }
}

/// The extents that `analysis-extents` saved in the design: the origin (model mm; None: the
/// model's extents), the length and the height (mm, 0: from the hull).
pub struct Saved {
    pub origin: Option<V3>,
    pub length: f64,
    pub height: f64,
}

pub fn saved(doc: &Value) -> Option<Saved> {
    let e = &doc["extents"];
    if !e.is_object() {
        return None;
    }
    let origin = e["origin"].as_array().filter(|o| o.len() == 3).map(|_| host::v3(&e["origin"]));
    Some(Saved { origin, length: e["length_mm"].as_f64().unwrap_or(0.0), height: e["height_mm"].as_f64().unwrap_or(0.0) })
}

/// The ship frame and the analysis box for the axes `fwd` and `up` and the hull `whole`.
/// `design` is called only for `origin_from` `design`: it gives the extents that the design saved
/// (`saved` of the plugin document) and else the origin of a frame that the plugin saved
/// (Shipshape: the frame of `hull-setup`).
pub fn resolve(p: &Value, fwd: V3, up: V3, whole: &[Body],
               design: impl FnOnce() -> Result<(Option<Saved>, Option<V3>), PluginError>) -> Result<(Frame, Box3), PluginError> {
    let fr0 = Frame::new([0.0; 3], fwd, up).map_err(|e| invalid("up", e))?;
    let mode = origin_from(p)?;
    let (origin, length, height) = match mode {
        "given" => ([p["origin_x_mm"].as_f64().unwrap_or(0.0), p["origin_y_mm"].as_f64().unwrap_or(0.0),
                     p["origin_z_mm"].as_f64().unwrap_or(0.0)], 0.0, 0.0),
        "design" => {
            let (s, stored) = design()?;
            if let Some(s) = s {
                (s.origin.unwrap_or_else(|| model_origin(&fr0, whole)), s.length, s.height)
            } else if let Some(origin) = stored {
                (origin, 0.0, 0.0)
            } else {
                (model_origin(&fr0, whole), 0.0, 0.0)
            }
        }
        _ => (model_origin(&fr0, whole), 0.0, 0.0),
    };
    let fr = Frame::new(origin, fwd, up).map_err(|e| invalid("up", e))?;
    Ok((fr, box_of(&fr, whole, length, height)))
}

/// The model point of AP, the centreplane and the baseline from the hull's extents.
pub fn model_origin(fr0: &Frame, whole: &[Body]) -> V3 {
    let e = extent(fr0, whole);
    fr0.to_model([e.0[0], (e.0[1] + e.1[1]) / 2.0, e.0[2]])
}

/// The hull's bounding box in the frame `fr` (mm).
pub fn extent(fr: &Frame, whole: &[Body]) -> (V3, V3) {
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for b in whole {
        for k in 0..3 {
            let e = fr.extent(b.lo, b.hi, k);
            lo[k] = lo[k].min(e.0);
            hi[k] = hi[k].max(e.1);
        }
    }
    if whole.is_empty() {
        return ([0.0; 3], [0.0; 3]);
    }
    (lo, hi)
}

/// The box from AP to FP, the baseline to the top and across the beam. `length` and `height`
/// (mm) of 0 take the bow end and the top of the hull.
pub fn box_of(fr: &Frame, whole: &[Body], length: f64, height: f64) -> Box3 {
    let (lo, hi) = extent(fr, whole);
    let half = hi[1].max(-lo[1]);
    Box3 {
        lo: [0.0, -half, 0.0],
        hi: [if length > 0.0 { length } else { hi[0] }, half, if height > 0.0 { height } else { hi[2] }],
    }
}

/// Takes out the construction sketches of an earlier extents box.
pub fn remove_box(names: BoxNames) -> Result<usize, PluginError> {
    let r = call("document.inspect", json!({"bodies": false, "timeline": "summary"}))?;
    let ids: Vec<i64> = r["timeline"].as_array().into_iter().flatten()
        .filter(|f| f["name"].as_str().is_some_and(|n| n.starts_with(names.sketch_prefix)))
        .filter_map(|f| f["id"].as_i64()).collect();
    if !ids.is_empty() {
        call("timeline.delete", json!({"features": ids}))?;
    }
    Ok(ids.len())
}

/// The model plane normal to a model axis direction, as `sketch.create` names it.
fn model_plane(axis: V3) -> Result<&'static str, PluginError> {
    for (name, n) in [("YZ", [1.0, 0.0, 0.0]), ("XZ", [0.0, 1.0, 0.0]), ("XY", [0.0, 0.0, 1.0])] {
        if (dot(axis, n).abs() - 1.0).abs() < 1e-12 {
            return Ok(name);
        }
    }
    Err(invalid("forward", "the extents box needs a frame whose axes are model axes"))
}

fn mm(v: f64) -> String {
    format!("{} mm", (v * 1e6).round() / 1e6)
}

/// Draws the box as construction lines: a rectangle on each side (y = lo, y = hi) and on the
/// bottom and the top (z = lo, z = hi), so that all 12 edges show. The sketches go in the
/// timeline folder `names.folder`. An earlier box is taken out first.
pub fn draw_box(fr: &Frame, b: &Box3, names: BoxNames) -> Result<Vec<String>, PluginError> {
    remove_box(names)?;
    let sketch_prefix = names.sketch_prefix;
    let mut made = Vec::new();
    let mut out = Vec::new();
    // (name, ship axis normal to the sketch, its value, the two ship axes in the sketch)
    let sides = [("Side_stbd", 1, b.lo[1], 0, 2), ("Side_port", 1, b.hi[1], 0, 2),
                 ("Bottom", 2, b.lo[2], 0, 1), ("Top", 2, b.hi[2], 0, 1)];
    for (label, k, v, a, c) in sides {
        let axis = [fr.fwd, fr.port, fr.up][k];
        let plane = model_plane(axis)?;
        // The model coordinate of the plane along its normal (+ the model axis).
        let mut at = [0.0; 3];
        at[k] = v;
        let model_pt = fr.to_model(at);
        let n_model: V3 = match plane { "YZ" => [1.0, 0.0, 0.0], "XZ" => [0.0, 1.0, 0.0], _ => [0.0, 0.0, 1.0] };
        let name = format!("{sketch_prefix}{label}");
        let r = call("sketch.create", json!({"plane": plane, "name": name, "offset": mm(dot(model_pt, n_model))}))?;
        let id = r["sketch"].as_i64().or(r["feature"].as_i64()).or(r["id"].as_i64())
            .ok_or_else(|| PluginError::Trap(format!("no id for the sketch {name}")))?;
        let pl = call("sketch.inspect", json!({"sketch": id}))?["plane"].clone();
        let (so, sx, sy) = (host::v3(&pl["origin"]), host::v3(&pl["x_dir"]), host::v3(&pl["y_dir"]));
        let corner = |u: f64, w: f64| {
            let mut s = at;
            s[a] = u;
            s[c] = w;
            let d = sub(fr.to_model(s), so);
            json!([mm(dot(d, sx)), mm(dot(d, sy))])
        };
        let pts = json!([corner(b.lo[a], b.lo[c]), corner(b.hi[a], b.lo[c]), corner(b.hi[a], b.hi[c]), corner(b.lo[a], b.hi[c])]);
        call("sketch.line", json!({"points": pts, "closed": true, "construction": true, "sketch": id}))?;
        call("sketch.finish", json!({}))?;
        made.push(id);
        out.push(name);
    }
    call("timeline.group", json!({"name": names.folder, "features": made}))?;
    Ok(out)
}

/// The fields of the lines plan, offsets and Bonjean entries that can be a percent of the box
/// (`size_basis: percent`): (percent field, mm field, ship axis, a position (true) or a size).
const PCT_FIELDS: [(&str, &str, usize, bool); 5] = [
    ("lpp_pct", "lpp_mm", 0, false),
    ("waterline_spacing_pct", "waterline_spacing_mm", 2, false),
    ("buttock_spacing_pct", "buttock_spacing_mm", 1, false),
    ("dwl_pct", "dwl_mm", 2, true),
    ("top_pct", "top_mm", 2, true),
];

/// The inputs with each percent field changed to its mm field, when `size_basis` is `percent`.
/// A percent of 0 stays 0 (automatic, or none). A size along y is a percent of the half-breadth.
pub fn lengths(p: &Value, b: &Box3) -> Result<Value, PluginError> {
    match p["size_basis"].as_str().unwrap_or("length") {
        "length" => Ok(p.clone()),
        "percent" => {
            let mut q = p.clone();
            for (pct, mm, k, at) in PCT_FIELDS {
                let Some(v) = p[pct].as_f64() else { continue };
                if !(0.0..=100.0).contains(&v) && !(pct == "lpp_pct" && v > 0.0 && v <= 200.0) {
                    return Err(invalid(pct, format!("give a percent from 0 to 100, not {v}")));
                }
                q[mm] = if v == 0.0 { json!(0.0) } else if at { json!(b.at(k, v)) } else { json!(v / 100.0 * b.size(k)) };
            }
            Ok(q)
        }
        other => Err(invalid("size_basis", format!("use length or percent, not `{other}`"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const B: Box3 = Box3 { lo: [0.0, -3000.0, 0.0], hi: [20000.0, 3000.0, 2000.0] };

    #[test]
    fn percent_of_the_box() {
        assert_eq!(B.at(2, 25.0), 500.0);
        assert_eq!(B.at(0, 50.0), 10000.0);
        assert_eq!(B.at(1, 50.0), 1500.0); // a percent of the half-breadth
        assert_eq!(B.pct(2, 1500.0), 75.0);
    }

    #[test]
    fn lengths_in_percent() {
        let p = json!({"size_basis": "percent", "lpp_pct": 90, "waterline_spacing_pct": 10, "buttock_spacing_pct": 0,
                       "dwl_pct": 50, "lpp_mm": 1.0});
        let q = lengths(&p, &B).unwrap();
        assert_eq!(q["lpp_mm"], json!(18000.0));
        assert_eq!(q["waterline_spacing_mm"], json!(200.0));
        assert_eq!(q["buttock_spacing_mm"], json!(0.0));
        assert_eq!(q["dwl_mm"], json!(1000.0));
        // In lengths the mm fields stay.
        assert_eq!(lengths(&json!({"lpp_mm": 1.0}), &B).unwrap()["lpp_mm"], json!(1.0));
        assert!(lengths(&json!({"size_basis": "percent", "dwl_pct": 120}), &B).is_err());
    }
}
