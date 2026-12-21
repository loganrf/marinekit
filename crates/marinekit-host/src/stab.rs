//! Floating position and large-angle stability on the exact B-rep (spec HS-05, ST-01 to ST-03),
//! as `shipshape.stability`. Moved from Shipshape in Shipshape 0.8.0.
//!
//! Method: cut the hull with an inclined waterplane and measure the submerged pieces. A Newton
//! solver with Broyden updates finds the waterplane that gives the target volume and puts the
//! centre of buoyancy B on the vertical through the centre of gravity G. A checkpoint undoes all
//! the temporary geometry at the end.
//!
//! The conventions are those of the Python code. The attitude is a level, a trim angle θ and a
//! heel angle φ. The earth's up direction in the ship frame is
//! u = (sin θ, cos θ sin φ, cos θ cos φ). The waterplane goes through (x_ref, 0, 0) + level·u.
//! θ > 0 is trim by the stern; φ > 0 is heel to starboard. GZ = (B − G)·h, with h the horizontal
//! direction across the ship, to the low side.
//!
//! One difference from the Python code: there are no R-03 retries (a failed command fails the
//! whole run). The hull is cut in two at x_ref first, and each half is cut by the waterplane.

use serde_json::{Value, json};

use crate::PluginError;
use crate::criteria::Spline;
use crate::frame::{Frame, V3, cross, dot, scale, sub};
use crate::host::{self, Body};
use crate::hydro::{Hull, ON_PLANE, SLAB};

/// The volume residual limit (part of the target) and the lever limit (mm).
pub const VOL_TOL: f64 = 1e-8;
pub const LEVER_TOL: f64 = 1e-3;
/// Finite-difference probe steps: level (mm) and angles (degrees).
pub const STEP_T: f64 = 1.0;
pub const STEP_ANGLE: f64 = 0.05;
/// A face is on the waterplane within this distance (mm), as `hydrostatics.CUT_TOL`.
const CUT_TOL: f64 = 0.01 + ON_PLANE;

pub fn up_vector(trim_deg: f64, heel_deg: f64) -> V3 {
    let (t, p) = (trim_deg.to_radians(), heel_deg.to_radians());
    [t.sin(), t.cos() * p.sin(), t.cos() * p.cos()]
}

fn norm(v: V3) -> f64 {
    dot(v, v).sqrt()
}

/// The horizontal axes for an up direction u (ship frame): `a` along the ship, `h` across it, to
/// the low side when heeled to starboard.
pub fn earth_axes(u: V3) -> (V3, V3) {
    let ex = [1.0, 0.0, 0.0];
    let a = sub(ex, scale(u, dot(ex, u)));
    let a = scale(a, 1.0 / norm(a));
    (a, cross(a, u))
}

/// The submerged part of the hull below one waterplane (ship frame, mm).
#[derive(Clone, Debug)]
pub struct Immersion {
    pub level: f64,
    pub t: f64,
    pub trim: f64,
    pub heel: f64,
    pub volume: f64,
    pub cob: V3,
    pub u: V3,
    pub origin: V3,
    /// The pieces below the waterplane, with their buoyancy weights.
    below: Vec<(String, f64)>,
}

impl Immersion {
    /// The height (mm) of a ship-frame point above this waterplane.
    pub fn height(&self, p: V3) -> f64 {
        dot(sub(p, self.origin), self.u)
    }
}

/// A hull ready for inclined cuts. Each `immerse` undoes the cuts of the one before.
pub struct Floater<'a> {
    hull: &'a Hull,
    parts: Vec<Body>,
    /// The buoyancy weight of each part: 1, 1 − μ in a flooded box, −μ for a compartment body.
    weights: Vec<f64>,
    cp0: Value,
    cp: Value,
    pub x0: f64,
    pub x1: f64,
    y0: f64,
    y1: f64,
    z0: f64,
    z1: f64,
    pub x_ref: f64,
    pub total: f64,
    pub evaluations: u32,
    dirty: bool,
    /// The exact extent of each part along a waterplane normal: (normal, min, max) about the
    /// centre of the part's box (`extent_along`), kept for the next waterplanes.
    support: Vec<Option<(V3, f64, f64)>>,
}

/// Cut the hull in two at x_ref before the waterplane cuts (the plugin's stand-in for the R-03
/// retries of the Python code). SolidCraft 0.65 refuses some inclined cuts of such a half
/// (`BSplineCurve::trim: parameter 0 is outside the domain`, the 100 ft hull at 15° heel) but
/// cuts the whole hull, so its package cuts the whole hull.
const PRE_SPLIT: bool = !cfg!(feature = "host-0-65");

impl<'a> Floater<'a> {
    /// Measures the hull and cuts it in two at x_ref (mm; None: the middle of its length).
    pub fn new(hull: &'a Hull, x_ref: Option<f64>) -> Result<Floater<'a>, PluginError> {
        Floater::flooded(hull, x_ref, &[])
    }

    /// As `new`, with the compartments `flooded` open to the sea (DS-03, lost buoyancy; see
    /// `damage::flood_parts`).
    pub fn flooded(hull: &'a Hull, x_ref: Option<f64>, flooded: &[Value]) -> Result<Floater<'a>, PluginError> {
        let fr = hull.frame;
        let whole = host::measure(&hull.bodies)?;
        let ext = |k: usize| whole.iter().map(|b| fr.extent(b.lo, b.hi, k))
            .fold((f64::INFINITY, f64::NEG_INFINITY), |a, e| (a.0.min(e.0), a.1.max(e.1)));
        let ((x0, x1), (y0, y1), (z0, z1)) = (ext(0), ext(1), ext(2));
        let x_ref = x_ref.unwrap_or((x0 + x1) / 2.0);
        let cp0 = host::checkpoint()?;
        let start: Vec<(String, f64)> = if flooded.is_empty() {
            hull.bodies.iter().map(|b| (b.clone(), 1.0)).collect()
        } else {
            crate::damage::flood_parts(hull, flooded)?
        };
        let mut names = Vec::new();
        let mut weights = Vec::new();
        let start_names: Vec<String> = start.iter().map(|(n, _)| n.clone()).collect();
        let wt: std::collections::HashMap<String, f64> = start.iter().cloned().collect();
        for b in host::measure(&start_names)?.iter() {
            let w = &wt[&b.name];
            let x = fr.extent(b.lo, b.hi, 0);
            if PRE_SPLIT && x.0 + ON_PLANE < x_ref && x_ref < x.1 - ON_PLANE {
                for piece in host::split(&b.name, fr.to_model([x_ref, 0.0, 0.0]), fr.fwd)? {
                    names.push(piece);
                    weights.push(*w);
                }
            } else {
                names.push(b.name.clone());
                weights.push(*w);
            }
        }
        let wt: std::collections::HashMap<String, f64> = names.iter().cloned().zip(weights).collect();
        let parts = host::measure(&names)?;
        let weights: Vec<f64> = parts.iter().map(|b| wt[&b.name]).collect();
        let total = parts.iter().zip(&weights).map(|(b, w)| w * b.volume).sum();
        let cp = host::checkpoint()?;
        Ok(Floater { hull, parts, weights, cp0, cp, x0, x1, y0, y1, z0, z1, x_ref, total, evaluations: 0, dirty: false,
                     support: Vec::new() })
    }

    /// Undoes all the cuts.
    pub fn finish(self) -> Result<(), PluginError> {
        host::restore(&self.cp0, false)
    }

    /// Cuts at the waterplane (level in mm, trim and heel in degrees) and measures what is below.
    pub fn immerse(&mut self, level: f64, trim: f64, heel: f64) -> Result<Immersion, PluginError> {
        if self.dirty {
            host::restore(&self.cp, true)?;
            self.dirty = false;
        }
        self.evaluations += 1;
        let fr = self.hull.frame;
        let u = up_vector(trim, heel);
        let origin = [self.x_ref + level * u[0], level * u[1], level * u[2]];
        let t = if u[2] > 1e-9 { level / u[2] } else { f64::INFINITY };
        let n = model_dir(&fr, u);
        let o = fr.to_model(origin);
        let mut cand = Vec::new();
        let mut cand_w = Vec::new();
        self.support.resize(self.parts.len(), None);
        for (i, (b, &w)) in self.parts.iter().zip(&self.weights).enumerate() {
            let (mut dmin, mut dmax) = (f64::INFINITY, f64::NEG_INFINITY);
            for x in [b.lo[0], b.hi[0]] {
                for y in [b.lo[1], b.hi[1]] {
                    for z in [b.lo[2], b.hi[2]] {
                        let d = dot(sub([x, y, z], o), n);
                        dmin = dmin.min(d);
                        dmax = dmax.max(d);
                    }
                }
            }
            if dmax <= ON_PLANE {
                cand.push(b.name.clone());
                cand_w.push(w);
            } else if dmin < -ON_PLANE {
                self.dirty = true;
                // The box is conservative: a body of a multihull (the windward hull of a
                // catamaran) can be all on one side of a heeled plane while its box crosses
                // it, and a split that does not cut fails the run. The exact extent decides.
                let (lo, hi) = if dmax > ON_PLANE { part_extent(&mut self.support[i], b, o, n)? } else { (dmin, dmax) };
                if hi <= ON_PLANE {
                    cand.push(b.name.clone());
                    cand_w.push(w);
                } else if lo < -ON_PLANE {
                    for piece in host::split(&b.name, o, n)? {
                        cand.push(piece);
                        cand_w.push(w);
                    }
                }
            }
        }
        let (mut vol, mut m) = (0.0, [0.0; 3]);
        let mut below = Vec::new();
        let wt: std::collections::HashMap<String, f64> = cand.iter().cloned().zip(cand_w).collect();
        for b in host::measure(&cand)? {
            let w = wt[&b.name];
            // A piece on one side of the plane has its centroid on that side.
            if b.volume <= 0.0 || dot(sub(b.center, o), n) >= 0.0 {
                continue;
            }
            vol += w * b.volume;
            let c = fr.to_ship(b.center);
            for k in 0..3 {
                m[k] += w * b.volume * c[k];
            }
            below.push((b.name, w));
        }
        let cob = if vol > 0.0 { scale(m, 1.0 / vol) } else { [f64::NAN; 3] };
        Ok(Immersion { level, t, trim, heel, volume: vol, cob, u, origin, below })
    }

    /// Drafts (mm) at AP (x = 0) and FP (x = lpp, else the hull's forward end) on the centreplane.
    pub fn drafts(&self, im: &Immersion) -> (f64, f64) {
        let l = self.hull.lpp.unwrap_or(self.x1);
        let z = |x: f64| im.t - im.u[0] / im.u[2] * (x - self.x_ref);
        (z(0.0), z(l))
    }

    /// The second moment (mm⁴) of the waterplane of `im` about its own longitudinal axis through
    /// its centroid (for GM at a trimmed attitude). Cuts again at `im`.
    pub fn waterplane_it(&mut self, im: &Immersion) -> Result<f64, PluginError> {
        let im = self.immerse(im.level, im.trim, im.heel)?;
        let fr = self.hull.frame;
        let n = model_dir(&fr, im.u);
        let o = fr.to_model(im.origin);
        let mut faces = Vec::new();
        let mut fw = Vec::new();
        for (body, w) in &im.below {
            for f in host::faces(body)? {
                let Some(fnorm) = f.normal else { continue };
                if dot(fnorm, n) >= 1.0 - 1e-9 && dot(sub(f.centroid, o), n).abs() <= CUT_TOL {
                    faces.push((body.clone(), f));
                    fw.push(*w);
                }
            }
        }
        if faces.is_empty() {
            return Err(PluginError::Trap("no waterplane face".into()));
        }
        let mut slabs = Vec::new();
        for (i, (body, f)) in faces.iter().enumerate() {
            slabs.push(host::extrude_face(body, &f.point, SLAB, &format!("__ss_wp_{i}"))?);
        }
        self.dirty = true;
        let props = host::inertia(&slabs)?;
        let (_, h) = earth_axes(im.u);
        let area: f64 = faces.iter().zip(&fw).map(|((_, f), w)| w * f.area).sum();
        let mut parts = Vec::new();
        let mut cf = [0.0; 3];
        for (((_, f), (mass, com, inertia)), w) in faces.iter().zip(&props).zip(&fw) {
            let tr = inertia[0][0] + inertia[1][1] + inertia[2][2];
            let mut cov = [[0.0; 3]; 3];
            for a in 0..3 {
                for b in 0..3 {
                    cov[a][b] = if a == b { 0.5 * tr } else { 0.0 } - inertia[a][b];
                }
            }
            let mm = fr.tensor_to_ship(cov);
            let rho_t = mass / f.area;
            let c = fr.to_ship(sub(*com, scale(f.normal.unwrap(), 0.5 * SLAB)));
            let mut hmh = 0.0;
            for a in 0..3 {
                for b in 0..3 {
                    hmh += h[a] * mm[a][b] * h[b];
                }
            }
            for k in 0..3 {
                cf[k] += w * f.area * c[k] / area;
            }
            parts.push((*w, f.area, c, hmh / rho_t));
        }
        Ok(parts.iter().map(|(w, a, c, hmh)| w * (hmh + a * dot(sub(*c, cf), h).powi(2))).sum())
    }

    /// The level (mm) that gives `volume` (mm³) at a fixed trim and heel: a bracketed secant
    /// method (Illinois), which always converges because the volume grows with the level.
    pub fn upright_draft(&mut self, volume: f64, trim: f64, heel: f64) -> Result<Immersion, PluginError> {
        if !(0.0 < volume && volume < self.total) {
            return Err(crate::invalid("displacement_t", format!(
                "the volume {:.3} m³ is not between 0 and the hull's {:.3} m³", volume * 1e-9, self.total * 1e-9)));
        }
        let mut reach: f64 = 0.0;
        for x in [self.x0, self.x1] {
            for y in [self.y0, self.y1] {
                for z in [self.z0, self.z1] {
                    reach = reach.max(norm([x - self.x_ref, y, z]));
                }
            }
        }
        let (mut lo, mut hi) = (-reach, reach);
        let (mut f_lo, mut f_hi) = (-volume, self.total - volume);
        let mut t = self.z0 + (self.z1 - self.z0) * volume / self.total;
        let mut side = 0;
        for _ in 0..60 {
            let im = self.immerse(t, trim, heel)?;
            let f = im.volume - volume;
            if f.abs() <= VOL_TOL * volume {
                return Ok(im);
            }
            if f < 0.0 {
                lo = t;
                f_lo = f;
                if side == -1 {
                    f_hi /= 2.0;
                }
                side = -1;
            } else {
                hi = t;
                f_hi = f;
                if side == 1 {
                    f_lo /= 2.0;
                }
                side = 1;
            }
            t = lo + (hi - lo) * (-f_lo) / (f_hi - f_lo);
        }
        Err(PluginError::Trap(format!("no draft for {:.4} m³ after 60 cuts", volume * 1e-9)))
    }
}

/// A ship-frame direction in model coordinates.
fn model_dir(fr: &Frame, v: V3) -> V3 {
    let mut out = [0.0; 3];
    for k in 0..3 {
        out[k] = fr.fwd[k] * v[0] + fr.port[k] * v[1] + fr.up[k] * v[2];
    }
    out
}

// -- the solver ---------------------------------------------------------------------------------

pub struct Solve {
    pub x: Vec<f64>,
    pub value: Immersion,
    pub jacobian: Vec<Vec<f64>>,
}

/// Solves J dx = -r (least squares when J is singular).
fn solve(j: &[Vec<f64>], r: &[f64]) -> Vec<f64> {
    let n = r.len();
    let gauss = |a: Vec<Vec<f64>>, b: Vec<f64>| -> Option<Vec<f64>> {
        let mut a: Vec<Vec<f64>> = a.into_iter().zip(b).map(|(mut row, bi)| { row.push(bi); row }).collect();
        let scale = a.iter().flatten().fold(0.0f64, |m, v| m.max(v.abs())).max(1e-300);
        for c in 0..n {
            let p = (c..n).max_by(|&x, &y| a[x][c].abs().total_cmp(&a[y][c].abs()))?;
            if a[p][c].abs() <= 1e-14 * scale {
                return None;
            }
            a.swap(c, p);
            for rr in 0..n {
                if rr != c {
                    let f = a[rr][c] / a[c][c];
                    for k in c..=n {
                        a[rr][k] -= f * a[c][k];
                    }
                }
            }
        }
        Some((0..n).map(|i| a[i][n] / a[i][i]).collect())
    };
    let neg: Vec<f64> = r.iter().map(|v| -v).collect();
    if let Some(x) = gauss(j.to_vec(), neg.clone()) {
        return x;
    }
    // Least squares with a small damping: (JᵀJ + εI) dx = Jᵀ(-r).
    let mut jtj = vec![vec![0.0; n]; n];
    let mut jtr = vec![0.0; n];
    for a in 0..n {
        for b in 0..n {
            jtj[a][b] = (0..n).map(|k| j[k][a] * j[k][b]).sum();
        }
        jtr[a] = (0..n).map(|k| j[k][a] * neg[k]).sum();
    }
    let eps = 1e-12 * (0..n).map(|a| jtj[a][a]).fold(0.0, f64::max).max(1e-300);
    for a in 0..n {
        jtj[a][a] += eps;
    }
    gauss(jtj, jtr).unwrap_or(vec![0.0; n])
}

/// Newton's method with a finite-difference Jacobian and Broyden updates, as
/// `stability._newton`. `fun` gives residuals scaled so that `tol` is a fair limit for each.
pub fn newton(fun: &mut dyn FnMut(&[f64]) -> Result<(Vec<f64>, Immersion), PluginError>, x0: &[f64], steps: &[f64],
              tol: &[f64], jac: Option<&Vec<Vec<f64>>>, max_eval: u32) -> Result<Solve, PluginError> {
    let n = x0.len();
    let mut x = x0.to_vec();
    let (mut r, mut value) = fun(&x)?;
    let mut n_eval = 1;
    let fd = |x: &[f64], r: &[f64], n_eval: &mut u32, fun: &mut dyn FnMut(&[f64]) -> Result<(Vec<f64>, Immersion), PluginError>| -> Result<Vec<Vec<f64>>, PluginError> {
        let mut j = vec![vec![0.0; n]; r.len()];
        for k in 0..n {
            let mut xk = x.to_vec();
            xk[k] += steps[k];
            let (rk, _) = fun(&xk)?;
            *n_eval += 1;
            for i in 0..r.len() {
                j[i][k] = (rk[i] - r[i]) / steps[k];
            }
        }
        Ok(j)
    };
    let mut j = match jac {
        Some(j) => j.clone(),
        None => fd(&x, &r, &mut n_eval, fun)?,
    };
    let mut fresh = jac.is_none();
    let scaled = |r: &[f64]| r.iter().zip(tol).map(|(a, t)| (a / t).powi(2)).sum::<f64>().sqrt();
    while !r.iter().zip(tol).all(|(a, t)| a.abs() <= *t) {
        if n_eval >= max_eval {
            return Err(PluginError::Trap(format!("no equilibrium after {n_eval} cuts: residuals {r:?}")));
        }
        let mut dx = solve(&j, &r);
        // Keep each step inside a sensible box: at most 200 times the probe step.
        let s = dx.iter().zip(steps).map(|(d, st)| d.abs() / (200.0 * st)).fold(1.0, f64::max);
        for d in dx.iter_mut() {
            *d /= s;
        }
        let x_new: Vec<f64> = x.iter().zip(&dx).map(|(a, d)| a + d).collect();
        let (r_new, value_new) = fun(&x_new)?;
        n_eval += 1;
        if scaled(&r_new) > scaled(&r) && !fresh {
            // Broyden went wrong: take a new Jacobian here and try again.
            j = fd(&x, &r, &mut n_eval, fun)?;
            fresh = true;
            continue;
        }
        let dd: f64 = dx.iter().map(|d| d * d).sum();
        let jdx: Vec<f64> = (0..r.len()).map(|i| (0..n).map(|k| j[i][k] * dx[k]).sum()).collect();
        for i in 0..r.len() {
            let y = r_new[i] - r[i] - jdx[i];
            for k in 0..n {
                j[i][k] += y * dx[k] / dd;
            }
        }
        fresh = false;
        x = x_new;
        r = r_new;
        value = value_new;
    }
    Ok(Solve { x, value, jacobian: j })
}

// -- equilibrium, GZ and KN ----------------------------------------------------------------------

fn target_volume(hull: &Hull, displacement_t: f64) -> f64 {
    displacement_t / hull.density * 1e9
}

/// Free-floating equilibrium (HS-05) for a displacement (t) and a centre of gravity (m, ship
/// frame). The result has the keys of `stability.Floating`.
pub fn equilibrium(hull: &Hull, displacement: f64, g_m: V3, x_ref: Option<f64>, gm: bool) -> Result<Value, PluginError> {
    equilibrium_flooded(hull, displacement, g_m, x_ref, gm, &[])
}

/// `equilibrium` with the compartments `flooded` open to the sea (DS-03).
/// If it fails, the model is as it was before (`host::guarded`).
pub fn equilibrium_flooded(hull: &Hull, displacement: f64, g_m: V3, x_ref: Option<f64>, gm: bool, flooded: &[Value])
                           -> Result<Value, PluginError> {
    host::guarded(|| solve_equilibrium(hull, displacement, g_m, x_ref, gm, flooded))
}

fn solve_equilibrium(hull: &Hull, displacement: f64, g_m: V3, x_ref: Option<f64>, gm: bool, flooded: &[Value])
                     -> Result<Value, PluginError> {
    let g = scale(g_m, 1e3);
    let mut fl = Floater::flooded(hull, x_ref, flooded)?;
    let v0 = target_volume(hull, displacement);
    let start = fl.upright_draft(v0, 0.0, 0.0)?;
    let sol = {
        let fl = &mut fl;
        let mut fun = |x: &[f64]| -> Result<(Vec<f64>, Immersion), PluginError> {
            let im = fl.immerse(x[0], x[1], x[2])?;
            let (a, h) = earth_axes(im.u);
            let d = sub(im.cob, g);
            Ok((vec![(im.volume - v0) / v0, dot(d, a), dot(d, h)], im))
        };
        newton(&mut fun, &[start.level, 0.0, 0.0], &[STEP_T, STEP_ANGLE, STEP_ANGLE], &[VOL_TOL, LEVER_TOL, LEVER_TOL], None, 30)?
    };
    let im = sol.value;
    let gmt = if gm {
        let it = fl.waterplane_it(&im)?;
        Some((it / im.volume + dot(sub(im.cob, g), im.u)) * 1e-3)
    } else {
        None
    };
    let (ap, fp) = fl.drafts(&im);
    let evaluations = fl.evaluations;
    fl.finish()?;
    Ok(json!({
        "displacement": im.volume * 1e-9 * hull.density, "volume": im.volume * 1e-9,
        "draft": im.t * 1e-3, "draft_ap": ap * 1e-3, "draft_fp": fp * 1e-3, "trim": (ap - fp) * 1e-3,
        "trim_angle": im.trim, "heel": im.heel,
        "lcb": im.cob[0] * 1e-3, "tcb": im.cob[1] * 1e-3, "vcb": im.cob[2] * 1e-3,
        "gmt": gmt, "evaluations": evaluations, "notes": [],
    }))
}

/// One point of a GZ curve, with the keys of `stability.GzPoint`.
#[derive(Clone, Debug)]
pub struct GzPoint {
    pub heel: f64,
    pub gz: f64,
    /// mm
    pub level: f64,
    pub trim_angle: f64,
    pub json: Value,
}

pub struct GzCurve {
    pub points: Vec<GzPoint>,
    pub evaluations: u32,
    /// mm
    pub x_ref: f64,
    /// name → the heel (degrees) at which the point goes under, or None.
    pub flooding: Vec<(String, Option<f64>)>,
}

/// The GZ curve (ST-01) for a displacement (t) and a centre of gravity (m), at each heel
/// (degrees, to starboard), with free trim. `points` are named ship-frame points (m): the curve
/// gives the heel at which each goes under (ST-03).
pub fn gz_curve(hull: &Hull, displacement: f64, g_m: V3, heels: &[f64], points: &[(String, V3)], x_ref: Option<f64>,
                free_trim: bool, progress: impl FnMut(f64)) -> Result<GzCurve, PluginError> {
    gz_curve_flooded(hull, displacement, g_m, heels, points, x_ref, free_trim, &[], progress)
}

/// `gz_curve` with the compartments `flooded` open to the sea (DS-04). If it fails, the model is
/// as it was before (`host::guarded`).
#[allow(clippy::too_many_arguments)]
pub fn gz_curve_flooded(hull: &Hull, displacement: f64, g_m: V3, heels: &[f64], points: &[(String, V3)],
                        x_ref: Option<f64>, free_trim: bool, flooded: &[Value], progress: impl FnMut(f64))
                        -> Result<GzCurve, PluginError> {
    host::guarded(|| solve_gz_curve(hull, displacement, g_m, heels, points, x_ref, free_trim, flooded, progress))
}

#[allow(clippy::too_many_arguments)]
fn solve_gz_curve(hull: &Hull, displacement: f64, g_m: V3, heels: &[f64], points: &[(String, V3)],
                  x_ref: Option<f64>, free_trim: bool, flooded: &[Value], mut progress: impl FnMut(f64))
                  -> Result<GzCurve, PluginError> {
    let g = scale(g_m, 1e3);
    let pts: Vec<(String, V3)> = points.iter().map(|(k, p)| (k.clone(), scale(*p, 1e3))).collect();
    let mut fl = Floater::flooded(hull, x_ref, flooded)?;
    let v0 = target_volume(hull, displacement);
    let start = fl.upright_draft(v0, 0.0, heels.first().copied().unwrap_or(0.0))?;
    let mut x = vec![start.level, 0.0];
    let mut jac: Option<Vec<Vec<f64>>> = None;
    let mut prev: Vec<Vec<f64>> = Vec::new();
    let mut out = Vec::new();
    let nvar = if free_trim { 2 } else { 1 };
    for (i, &heel) in heels.iter().enumerate() {
        let sol = {
            let fl = &mut fl;
            let mut fun = |xx: &[f64]| -> Result<(Vec<f64>, Immersion), PluginError> {
                let im = fl.immerse(xx[0], if free_trim { xx[1] } else { 0.0 }, heel)?;
                let (a, _) = earth_axes(im.u);
                let mut r = vec![(im.volume - v0) / v0];
                if free_trim {
                    r.push(dot(sub(im.cob, g), a));
                }
                Ok((r, im))
            };
            // Start from a straight-line guess through the last two solutions.
            let guess: Vec<f64> = if prev.len() >= 2 {
                let (p1, p2) = (&prev[prev.len() - 1], &prev[prev.len() - 2]);
                (0..2).map(|k| 2.0 * p1[k] - p2[k]).collect()
            } else {
                x.clone()
            };
            newton(&mut fun, &guess[..nvar], &[STEP_T, STEP_ANGLE][..nvar], &[VOL_TOL, LEVER_TOL][..nvar], jac.as_ref(), 30)?
        };
        jac = Some(sol.jacobian.clone());
        x = if free_trim { sol.x.clone() } else { vec![sol.x[0], 0.0] };
        prev.push(x.clone());
        let im = sol.value;
        let (_, h) = earth_axes(im.u);
        let (ap, fp) = fl.drafts(&im);
        let gz = dot(sub(im.cob, g), h) * 1e-3;
        let heights: serde_json::Map<String, Value> = pts.iter().map(|(k, p)| (k.clone(), json!(im.height(*p) * 1e-3))).collect();
        out.push(GzPoint {
            heel, gz, level: im.level, trim_angle: im.trim,
            json: json!({"heel": heel, "gz": gz, "level": im.level * 1e-3, "draft": im.t * 1e-3,
                         "trim": (ap - fp) * 1e-3, "trim_angle": im.trim,
                         "lcb": im.cob[0] * 1e-3, "tcb": im.cob[1] * 1e-3, "vcb": im.cob[2] * 1e-3,
                         "heights": heights, "notes": []}),
        });
        progress((i + 1) as f64 / heels.len() as f64);
    }
    let evaluations = fl.evaluations;
    let x_ref = fl.x_ref;
    fl.finish()?;
    let flooding = pts.iter().map(|(k, p)| (k.clone(), first_under(&out, x_ref, *p))).collect();
    Ok(GzCurve { points: out, evaluations, x_ref, flooding })
}

/// The heel (degrees) at which a ship-frame point (mm) first goes under the water. Between the
/// solved heels, the level and the trim angle are natural cubic splines of the heel.
fn first_under(points: &[GzPoint], x_ref: f64, p: V3) -> Option<f64> {
    let first = points.first()?;
    let rel = [p[0] - x_ref, p[1], p[2]];
    if dot(rel, up_vector(first.trim_angle, first.heel)) - first.level <= 0.0 {
        return Some(first.heel);
    }
    if points.len() < 2 {
        return None;
    }
    let mut ordered: Vec<&GzPoint> = points.iter().collect();
    ordered.sort_by(|a, b| a.heel.total_cmp(&b.heel));
    let heels: Vec<f64> = ordered.iter().map(|q| q.heel).collect();
    let level_s = Spline::new(&heels, &ordered.iter().map(|q| q.level).collect::<Vec<_>>()).ok()?;
    let trim_s = Spline::new(&heels, &ordered.iter().map(|q| q.trim_angle).collect::<Vec<_>>()).ok()?;
    let height = |phi: f64| dot(rel, up_vector(trim_s.at(phi), phi)) - level_s.at(phi);
    for k in 1..points.len() {
        let (mut lo, mut hi) = (points[k - 1].heel, points[k].heel);
        if height(hi) > 0.0 {
            continue;
        }
        for _ in 0..60 {
            let mid = (lo + hi) / 2.0;
            if height(mid) > 0.0 {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        return Some((lo + hi) / 2.0);
    }
    None
}

/// The upright, even-keel LCB (m) for a displacement (t).
pub fn upright_lcb(hull: &Hull, displacement: f64, x_ref: Option<f64>) -> Result<f64, PluginError> {
    host::guarded(|| {
        let mut fl = Floater::new(hull, x_ref)?;
        let im = fl.upright_draft(target_volume(hull, displacement), 0.0, 0.0)?;
        fl.finish()?;
        Ok(im.cob[0] * 1e-3)
    })
}

/// The exact extent (mm) of a body along the unit direction `n` (model), from the point `o`: the
/// box of a copy turned about `o` so that `n` is the model's z axis. (A box of the body itself is
/// exact only along the model axes.)
fn extent_along(body: &str, o: V3, n: V3) -> Result<(f64, f64), PluginError> {
    let axis = cross(n, [0.0, 0.0, 1.0]);
    let s = dot(axis, axis).sqrt();
    let angle = s.atan2(n[2]).to_degrees();
    if s <= 1e-12 {
        // n is the z axis (or its opposite): the box is exact.
        let b = host::measure(&[body.to_string()])?.remove(0);
        let (lo, hi) = (b.lo[2] - o[2], b.hi[2] - o[2]);
        return Ok(if n[2] > 0.0 { (lo, hi) } else { (-hi, -lo) });
    }
    let r = host::call("solid.move", json!({"bodies": [body], "copy": true, "axis": scale(axis, 1.0 / s), "angle": angle,
                                            "origin": o}))?;
    let copy: Vec<String> = r["created_bodies"].as_array().into_iter().flatten()
        .filter_map(|v| v.as_str().map(str::to_string)).collect();
    let b = host::measure(&copy)?.into_iter().next()
        .ok_or_else(|| PluginError::Trap(format!("solid.move made no copy of {body}")))?;
    host::call("solid.remove", json!({"bodies": copy}))?;
    Ok((b.lo[2] - o[2], b.hi[2] - o[2]))
}

/// Bounds (mm) of the extent of a part along `n` from `o`: from the extent `kept` for a near
/// normal when the bounds decide the side, else exact (`extent_along`). The extent about the
/// box centre c changes by at most ρ·|n − n0| (ρ: half the box diagonal).
fn part_extent(kept: &mut Option<(V3, f64, f64)>, b: &Body, o: V3, n: V3) -> Result<(f64, f64), PluginError> {
    let c = scale([b.lo[0] + b.hi[0], b.lo[1] + b.hi[1], b.lo[2] + b.hi[2]], 0.5);
    let d = sub(b.hi, b.lo);
    let rho = 0.5 * dot(d, d).sqrt();
    let off = dot(sub(c, o), n);
    if let Some((n0, lo0, hi0)) = *kept {
        let dn = sub(n, n0);
        let e = rho * dot(dn, dn).sqrt();
        let (lo, hi) = (lo0 + off, hi0 + off);
        if hi + e <= ON_PLANE {
            return Ok((lo - e, hi + e));          // all below
        }
        if lo - e >= -ON_PLANE {
            return Ok((lo - e, hi + e));          // all above
        }
        if lo + e < -ON_PLANE && hi - e > ON_PLANE {
            return Ok((lo + e, hi - e));          // the plane cuts it
        }
    }
    let (lo, hi) = extent_along(&b.name, o, n)?;
    *kept = Some((n, lo - off, hi - off));
    Ok((lo, hi))
}
