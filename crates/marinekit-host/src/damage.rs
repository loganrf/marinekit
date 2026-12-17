//! Damaged stability by lost buoyancy and the floodable length (spec DS-01 to DS-06), as
//! `shipshape.damage`.
//!
//! The compartments and the damage cases are in the loading data (`compartments`,
//! `damage_cases`), with the JSON of a Python loading file. A compartment is the hull's inside
//! cut by a box of ship planes, or a closed body, with a permeability μ (default 0.95).
//!
//! Method: the displacement and the centre of gravity do not change. Each piece of the hull has
//! a buoyancy weight: 1 − μ in a flooded box, −μ for a flooded compartment body, 1 for the rest
//! (`stab::Floater::flooded`).
//!
//! Moved from Shipshape in Shipshape 0.8.0: the damage core. The damage criteria (Shipshape:
//! 46 CFR 42.20-12) stay in the plugin that uses them.

use serde_json::{Value, json};

use crate::PluginError;
use crate::criteria::Spline;
use crate::frame::{V3, dot, sub};
use crate::host::{self, num};
use crate::hydro::{Hull, ON_PLANE};
use crate::stab::{self, up_vector};

pub const PERMEABILITY: f64 = 0.95;
/// The margin line is this far (m) below the bulkhead deck at the side.
pub const MARGIN: f64 = 0.076;

/// Checks a compartment of the loading data.
pub fn check_compartment(c: &Value) -> Result<(), String> {
    let name = &c["name"];
    if c["body"].is_string() == c["box"].is_object() {
        return Err(format!("compartment {name}: give a body or a box, not both"));
    }
    let mu = c["permeability"].as_f64().unwrap_or(PERMEABILITY);
    if !(mu > 0.0 && mu <= 1.0) {
        return Err(format!("compartment {name}: the permeability must be more than 0 and not more than 1"));
    }
    Ok(())
}

/// The compartments of a damage case.
pub fn flooded(doc: &Value, case: &str) -> Result<Vec<Value>, String> {
    let dc = doc["damage_cases"].as_array().into_iter().flatten().find(|c| c["name"] == case)
        .ok_or_else(|| format!("the loading data has no damage case {case:?}"))?;
    let names: Vec<&str> = dc["compartments"].as_array().into_iter().flatten().filter_map(|v| v.as_str()).collect();
    if names.is_empty() {
        return Err(format!("damage case {case} has no compartments"));
    }
    let mut out = Vec::new();
    for n in names {
        let c = doc["compartments"].as_array().into_iter().flatten().find(|c| c["name"] == n)
            .ok_or_else(|| format!("damage case {case}: no compartment {n:?}"))?;
        out.push(c.clone());
    }
    Ok(out)
}

/// Makes the flooded hull in the design: cuts the hull at the planes of each box compartment.
/// Returns each body with its buoyancy weight. Call it after a checkpoint.
pub fn flood_parts(hull: &Hull, compartments: &[Value]) -> Result<Vec<(String, f64)>, PluginError> {
    let fr = hull.frame;
    let mut parts: Vec<(String, f64)> = hull.bodies.iter().map(|b| (b.clone(), 1.0)).collect();
    // The hull in two on the centreplane first, as the tank boxes (`loading::cut_from_hull`).
    if compartments.iter().any(|c| c["box"].is_object()) {
        let mut halves = Vec::new();
        let names: Vec<String> = parts.iter().map(|p| p.0.clone()).collect();
        for b in host::measure(&names)? {
            let (y0, y1) = fr.extent(b.lo, b.hi, 1);
            if y0 + ON_PLANE < 0.0 && 0.0 < y1 - ON_PLANE {
                for piece in host::split(&b.name, fr.to_model([0.0, 0.0, 0.0]), fr.port)? {
                    halves.push((piece, 1.0));
                }
            } else {
                halves.push((b.name.clone(), 1.0));
            }
        }
        parts = halves;
    }
    for c in compartments {
        let mu = c["permeability"].as_f64().unwrap_or(PERMEABILITY);
        if let Some(body) = c["body"].as_str() {
            if parts.iter().any(|p| p.0 == body) {
                return Err(crate::invalid("case", format!("compartment {}: body {body} is a hull body or is in two compartments", c["name"])));
            }
            parts.push((body.to_string(), -mu));
            continue;
        }
        let bx = &c["box"];
        let mut inside: Vec<(String, f64)> = parts.iter().filter(|p| p.1 > 0.0).cloned().collect();
        let mut out: Vec<(String, f64)> = parts.iter().filter(|p| p.1 <= 0.0).cloned().collect();
        for (key, axis, dir) in [("x", 0, fr.fwd), ("y", 1, fr.port), ("z", 2, fr.up)] {
            let Some(r) = bx[key].as_array() else { continue };
            let (lo, hi) = (num(&r[0]) * 1e3, num(&r[1]) * 1e3);
            for (value, keep_above) in [(lo, true), (hi, false)] {
                let mut p = [0.0; 3];
                p[axis] = value;
                let origin = fr.to_model(p);
                let mut kept = Vec::new();
                let names: Vec<String> = inside.iter().map(|p| p.0.clone()).collect();
                let wt: std::collections::HashMap<String, f64> = inside.iter().cloned().collect();
                for b in host::measure(&names)?.iter() {
                    let w = &wt[&b.name];
                    let (lo_b, hi_b) = fr.extent(b.lo, b.hi, axis);
                    let is_in = if keep_above { lo_b >= value - ON_PLANE } else { hi_b <= value + ON_PLANE };
                    let is_out = if keep_above { hi_b <= value + ON_PLANE } else { lo_b >= value - ON_PLANE };
                    if is_in {
                        kept.push((b.name.clone(), *w));
                    } else if is_out {
                        out.push((b.name.clone(), *w));
                    } else {
                        let pieces = host::split(&b.name, origin, dir)?;
                        for q in host::measure(&pieces)? {
                            if (dot(sub(q.center, origin), dir) > 0.0) == keep_above {
                                kept.push((q.name, *w));
                            } else {
                                out.push((q.name, *w));
                            }
                        }
                    }
                }
                inside = kept;
            }
        }
        if inside.is_empty() {
            return Err(crate::invalid("case", format!("compartment {}: the box does not cut the hull", c["name"])));
        }
        out.extend(inside.into_iter().map(|(n, w)| (n, w * (1.0 - mu))));
        parts = out;
    }
    Ok(parts)
}

/// GM (m) of the damaged ship held upright (heel 0, free trim), as 46 CFR 42.20-12 (d).
/// If it fails, the model is as it was before (`host::guarded`).
pub fn upright_gm(hull: &Hull, flooded: &[Value], displacement: f64, g_m: V3, x_ref: Option<f64>) -> Result<f64, PluginError> {
    host::guarded(|| solve_upright_gm(hull, flooded, displacement, g_m, x_ref))
}

fn solve_upright_gm(hull: &Hull, flooded: &[Value], displacement: f64, g_m: V3, x_ref: Option<f64>) -> Result<f64, PluginError> {
    let g = [g_m[0] * 1e3, g_m[1] * 1e3, g_m[2] * 1e3];
    let mut fl = stab::Floater::flooded(hull, x_ref, flooded)?;
    let v0 = displacement / hull.density * 1e9;
    let start = fl.upright_draft(v0, 0.0, 0.0)?;
    let sol = {
        let fl = &mut fl;
        let mut fun = |x: &[f64]| -> Result<(Vec<f64>, stab::Immersion), PluginError> {
            let im = fl.immerse(x[0], x[1], 0.0)?;
            let (a, _) = stab::earth_axes(im.u);
            Ok((vec![(im.volume - v0) / v0, dot(sub(im.cob, g), a)], im))
        };
        stab::newton(&mut fun, &[start.level, 0.0], &[stab::STEP_T, stab::STEP_ANGLE], &[stab::VOL_TOL, stab::LEVER_TOL], None, 30)?
    };
    let im = sol.value;
    let it = fl.waterplane_it(&im)?;
    let gm = (it / im.volume + dot(sub(im.cob, g), im.u)) * 1e-3;
    fl.finish()?;
    Ok(gm)
}

/// Height (m) of a ship-frame point (m) above the waterplane of a floating position (the
/// JSON of `stab::equilibrium`), with x_ref in m.
pub fn height(fl: &Value, x_ref: f64, p: V3) -> f64 {
    let u = up_vector(num(&fl["trim_angle"]), num(&fl["heel"]));
    let level = num(&fl["draft"]) * u[2];
    dot([p[0] - x_ref, p[1], p[2]], u) - level
}

/// The middle (mm) of the hull's length: the default x_ref.
pub fn mid_x(hull: &Hull) -> Result<f64, PluginError> {
    let fr = hull.frame;
    let (x0, x1) = host::measure(&hull.bodies)?.iter().map(|b| fr.extent(b.lo, b.hi, 0))
        .fold((f64::INFINITY, f64::NEG_INFINITY), |a, e| (a.0.min(e.0), a.1.max(e.1)));
    Ok((x0 + x1) / 2.0)
}

/// The damaged GZ curve on the side of the list: φ' = s φ, GZ' = s GZ (s = +1 to starboard).
pub struct Side {
    pub side: &'static str,
    pub heels: Vec<f64>,
    pub gz: Vec<f64>,
    pub phi_e: f64,
    pub phi_v: Option<f64>,
    pub phi_f: Option<f64>,
}

pub fn side_curve(curve: &stab::GzCurve, sign: f64, phi_e: f64, flood: &[String]) -> Result<Side, String> {
    let mut pts: Vec<(f64, f64)> = curve.points.iter().map(|q| (sign * q.heel, sign * q.gz)).collect();
    pts.sort_by(|a, b| a.0.total_cmp(&b.0));
    let heels: Vec<f64> = pts.iter().map(|p| p.0).collect();
    let gz: Vec<f64> = pts.iter().map(|p| p.1).collect();
    let sp = Spline::new(&heels, &gz)?;
    let start = phi_e.max(heels[0]);
    let end = *heels.last().unwrap();
    let mut phi_v = None;
    let (mut prev_t, mut prev_v) = (start, sp.at(start));
    for i in 1..=4000 {
        let t = start + (end - start) * i as f64 / 4000.0;
        let v = sp.at(t);
        if prev_v > 0.0 && v <= 0.0 {
            let (mut a, mut b) = (prev_t, t);
            for _ in 0..60 {
                let m = (a + b) / 2.0;
                if sp.at(m) > 0.0 { a = m } else { b = m }
            }
            phi_v = Some((a + b) / 2.0);
            break;
        }
        prev_t = t;
        prev_v = v;
    }
    let phi_f = curve.flooding.iter().filter(|(k, _)| flood.contains(k)).filter_map(|(_, a)| a.map(|a| sign * a))
        .reduce(f64::min);
    Ok(Side { side: if sign > 0.0 { "starboard" } else { "port" }, heels, gz, phi_e, phi_v, phi_f })
}

/// The floodable length (m) at a centre x (m), as `damage.floodable_length`: the clearance of
/// the margin line `marg` (m) falls as the compartment grows; an Illinois search finds where it
/// is zero, to `tol` m. Returns (length, limited by an end of the hull, tries).
#[allow(clippy::too_many_arguments)]
pub fn floodable_at(hull: &Hull, displacement: f64, lcg: f64, kg: f64, xc: f64, mu: f64, marg: &[V3], x0: f64, x1: f64,
                    c0: f64, tol: f64) -> Result<(f64, bool, u32), PluginError> {
    let x_ref = (x0 + x1) / 2.0;
    let clearance = |length: f64| -> Result<f64, PluginError> {
        let c = json!({"name": "Floodable", "permeability": mu, "box": {"x": [xc - length / 2.0, xc + length / 2.0]}});
        // A failed solve leaves its cuts: go back to the checkpoint.
        let cp = host::checkpoint()?;
        match stab::equilibrium_flooded(hull, displacement, [lcg, 0.0, kg], Some(x_ref * 1e3), false, &[c]) {
            Ok(fl) => {
                host::restore(&cp, false)?;
                Ok(marg.iter().map(|p| height(&fl, x_ref, *p)).fold(f64::INFINITY, f64::min))
            }
            Err(PluginError::InvalidInput(_)) | Err(PluginError::Trap(_)) => {
                host::restore(&cp, false)?;
                Ok(-1.0)
            }
            Err(e) => Err(e),
        }
    };
    let lmax = 2.0 * (xc - x0).min(x1 - xc);
    if lmax <= 0.0 {
        return Err(crate::invalid("centres", format!("the centre {xc} m is not on the hull ({x0:.3} to {x1:.3} m)")));
    }
    let mut n = 1;
    let mut f_hi = clearance(lmax)?;
    if f_hi > 0.0 {
        return Ok((lmax, true, n));
    }
    let (mut lo, mut hi, mut f_lo) = (0.0, lmax, c0);
    let mut side = 0;
    let mut length = lmax * f_lo / (f_lo - f_hi);
    while hi - lo > tol {
        let f = clearance(length)?;
        n += 1;
        if f > 0.0 {
            lo = length;
            f_lo = f;
            if side == -1 {
                f_hi /= 2.0;
            }
            side = -1;
        } else {
            hi = length;
            f_hi = f;
            if side == 1 {
                f_lo /= 2.0;
            }
            side = 1;
        }
        if f.abs() < 1e-4 {
            lo = length;
            hi = length;
            break;
        }
        length = lo + (hi - lo) * f_lo / (f_lo - f_hi);
        if hi - lo > tol {
            length = length.max(lo + tol / 2.0).min(hi - tol / 2.0);
        }
        if n > 40 {
            return Err(PluginError::Trap(format!("floodable length at x = {xc} m: no result after 40 tries")));
        }
    }
    Ok(((lo + hi) / 2.0, false, n))
}

/// The flooded battery spaces of a damage case (EL4), as `damage.battery_spaces`: name, the height
/// (m) of the top of the space (box top, at the middle of the box) above the damaged waterline,
/// and a note. A space from a body has no top height.
pub fn battery_spaces(comps: &[Value], fl: &Value, x_ref: f64) -> Vec<Value> {
    comps.iter().filter(|c| c["battery"] == true).map(|c| {
        let name = c["name"].as_str().unwrap_or_default();
        let b = &c["box"];
        let mid = |k: &str, d: f64| b[k].as_array().map_or(d, |v| (num(&v[0]) + num(&v[1])) / 2.0);
        let top = b["z"].as_array().map(|z| height(fl, x_ref, [mid("x", x_ref), mid("y", 0.0), num(&z[1])]));
        let mut note = format!("battery space {name} is flooded");
        if let Some(t) = top.filter(|t| *t < 0.0) {
            note.push_str(&format!("; the top of the space is {:.3} m below the damaged waterline", -t));
        }
        json!({"name": name, "top_height": top, "below": top.map(|t| t < 0.0), "note": note})
    }).collect()
}
