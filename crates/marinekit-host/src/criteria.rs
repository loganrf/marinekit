//! The criteria engine for GZ curves (spec ST-04 to ST-06), as `marinekit.criteria`: a natural
//! cubic spline through the computed heels, and the checks of a set of criteria on it. Moved from
//! Shipshape in Shipshape 0.8.0. The sets themselves (IS Code, 46 CFR, ISO 12217) stay in the
//! plugin that uses them.

use serde_json::{Value, json};

/// A natural cubic spline through (x, y).
pub struct Spline {
    x: Vec<f64>,
    y: Vec<f64>,
    m: Vec<f64>,
}

impl Spline {
    pub fn new(x: &[f64], y: &[f64]) -> Result<Spline, String> {
        let n = x.len();
        if n < 2 || x.windows(2).any(|w| w[1] <= w[0]) {
            return Err("the heels must rise".into());
        }
        let h: Vec<f64> = x.windows(2).map(|w| w[1] - w[0]).collect();
        let mut m = vec![0.0; n];
        if n > 2 {
            // The tridiagonal system for the inside points (m = 0 at the ends), by the Thomas method.
            let k = n - 2;
            let (mut c, mut d) = (vec![0.0; k], vec![0.0; k]);
            for j in 0..k {
                let i = j + 1;
                let a = h[i - 1];
                let b = 2.0 * (h[i - 1] + h[i]);
                let cc = h[i];
                let r = 6.0 * ((y[i + 1] - y[i]) / h[i] - (y[i] - y[i - 1]) / h[i - 1]);
                let (cp, dp) = if j == 0 { (0.0, 0.0) } else { (c[j - 1], d[j - 1]) };
                let den = b - if j == 0 { 0.0 } else { a * cp };
                c[j] = cc / den;
                d[j] = (r - if j == 0 { 0.0 } else { a * dp }) / den;
            }
            for j in (0..k).rev() {
                m[j + 1] = d[j] - if j + 1 < k { c[j] * m[j + 2] } else { 0.0 };
            }
        }
        Ok(Spline { x: x.to_vec(), y: y.to_vec(), m })
    }

    fn seg(&self, t: f64) -> usize {
        let first_ge = self.x.iter().position(|&v| v >= t).unwrap_or(self.x.len());
        (first_ge as isize - 1).clamp(0, self.x.len() as isize - 2) as usize
    }

    pub fn at(&self, t: f64) -> f64 {
        let i = self.seg(t);
        let (x, y, m) = (&self.x, &self.y, &self.m);
        let h = x[i + 1] - x[i];
        let (a, b) = (x[i + 1] - t, t - x[i]);
        m[i] * a.powi(3) / (6.0 * h) + m[i + 1] * b.powi(3) / (6.0 * h)
            + (y[i] / h - m[i] * h / 6.0) * a + (y[i + 1] / h - m[i + 1] * h / 6.0) * b
    }

    /// ∫ from lo to hi, exact for the spline (Simpson's rule on each cubic piece).
    pub fn integral(&self, lo: f64, hi: f64) -> f64 {
        if hi <= lo {
            return 0.0;
        }
        let mut cuts = vec![lo];
        cuts.extend(self.x.iter().copied().filter(|&v| lo < v && v < hi));
        cuts.push(hi);
        cuts.windows(2).map(|w| (w[1] - w[0]) / 6.0 * (self.at(w[0]) + 4.0 * self.at((w[0] + w[1]) / 2.0) + self.at(w[1]))).sum()
    }

    /// The largest value on [lo, hi] and where it is (dense search, then golden section).
    pub fn maximum(&self, lo: f64, hi: f64) -> (f64, f64) {
        let n = 2001;
        let ts: Vec<f64> = (0..n).map(|i| lo + (hi - lo) * i as f64 / (n - 1) as f64).collect();
        let mut k = 0;
        let mut best = f64::NEG_INFINITY;
        for (i, &t) in ts.iter().enumerate() {
            let v = self.at(t);
            if v > best {
                best = v;
                k = i;
            }
        }
        let (mut a, mut b) = (ts[k.saturating_sub(1)], ts[(k + 1).min(n - 1)]);
        let g = (5f64.sqrt() - 1.0) / 2.0;
        for _ in 0..60 {
            let (c, d) = (b - g * (b - a), a + g * (b - a));
            if self.at(c) > self.at(d) {
                b = d;
            } else {
                a = c;
            }
        }
        let t = (a + b) / 2.0;
        (self.at(t), t)
    }
}

/// One criterion: (id, text, kind, from, to, to_flooding, min, unit).

/// One criterion of a set: (id, text, kind, from, to, to_flooding, minimum, unit). Kinds: `area`
/// (the area under GZ from `from` to `to` degrees, or to the downflooding angle when
/// `to_flooding`), `gz_max_from` (the largest GZ at `from` degrees or more), `angle_of_max_gz`
/// and `gm0`. A check passes when its value is the minimum or more.
pub type Criterion = (&'static str, &'static str, &'static str, f64, f64, bool, f64, &'static str);

/// Checks a GZ curve (degrees, m) against the criteria of a set. Returns the checks (the keys of
/// `criteria.Check.as_dict`) and true when all pass. `gz_tol` (m): a largest GZ of this value or
/// less is not positive (the angle of maximum GZ is then not defined). Each check has a `flag`:
/// "", "edge" (the largest GZ is at the last heel, so the value is a lower limit) or "undefined".
pub fn check_set(set: &[Criterion], heels: &[f64], gz: &[f64], gm0: f64, flooding_angle: Option<f64>, gz_tol: f64)
                 -> Result<(Vec<Value>, bool), String> {
    let sp = Spline::new(heels, gz)?;
    let mut checks = Vec::new();
    let mut all = true;
    for &(id, text, kind, from, to, to_flooding, limit, unit) in set {
        let c = check_one(&Check { id, text, kind, from, to, at: 0.0, to_flooding, limit, unit }, &sp, heels, gm0,
                          flooding_angle, gz_tol)?;
        all &= c["passed"] == true;
        checks.push(c);
    }
    Ok((checks, all))
}

/// The kinds of criteria that `check_json` knows, as `marinekit.criteria.assess`.
pub const KINDS: [&str; 5] = ["area", "gz_max_from", "angle_of_max_gz", "gm0", "gz_at"];

/// Checks a GZ curve against a criteria set in its JSON form (a user set, as the JSON file of
/// `marinekit.criteria.load_set`: `name`, `note`, `criteria` with `id`, `text`, `kind`, `from`,
/// `to`, `to_flooding`, `at`, `min`, `unit`). Returns the checks and true when all pass. A
/// kind that is not in `KINDS`, or a missing limit, is an error.
pub fn check_json(set: &Value, heels: &[f64], gz: &[f64], gm0: f64, flooding_angle: Option<f64>, gz_tol: f64)
                  -> Result<(Vec<Value>, bool), String> {
    let list = set_criteria(set)?;
    let sp = Spline::new(heels, gz)?;
    let mut checks = Vec::new();
    let mut all = true;
    for c in list {
        let id = c["id"].as_str().unwrap_or("");
        let f = |k: &str| c[k].as_f64().unwrap_or(0.0);
        let one = Check { id, text: c["text"].as_str().unwrap_or(id), kind: c["kind"].as_str().unwrap_or(""),
                          from: f("from"), to: f("to"), at: f("at"), to_flooding: c["to_flooding"].as_bool().unwrap_or(false),
                          limit: c["min"].as_f64().unwrap_or(f64::NAN), unit: c["unit"].as_str().unwrap_or("") };
        let v = check_one(&one, &sp, heels, gm0, flooding_angle, gz_tol)?;
        all &= v["passed"] == true;
        checks.push(v);
    }
    Ok((checks, all))
}

/// The criteria of a set in its JSON form, checked: each has an `id`, a kind of `KINDS`, a number
/// `min`, `to` for `area` and `at` for `gz_at`.
pub fn set_criteria(set: &Value) -> Result<&Vec<Value>, String> {
    if !set["name"].is_string() {
        return Err("a criteria set needs a name".into());
    }
    let list = set["criteria"].as_array().filter(|a| !a.is_empty())
        .ok_or("a criteria set needs a list \"criteria\" with one criterion or more")?;
    for (i, c) in list.iter().enumerate() {
        let id = c["id"].as_str().ok_or(format!("criterion {} has no id", i + 1))?;
        let kind = c["kind"].as_str().unwrap_or("");
        if !KINDS.contains(&kind) {
            return Err(format!("criterion {id}: unknown kind {kind:?}; use {}", KINDS.join(", ")));
        }
        if !c["min"].is_number() {
            return Err(format!("criterion {id}: give the limit \"min\" as a number"));
        }
        for (k, needs) in [("to", kind == "area"), ("at", kind == "gz_at")] {
            if needs && !c[k].is_number() {
                return Err(format!("criterion {id}: give \"{k}\" (degrees)"));
            }
        }
    }
    Ok(list)
}

/// The largest heel (degrees) that a set in its JSON form needs on the GZ curve: the end of each
/// area (with `to_flooding`, φf can stop it before) and each `gz_at` angle.
pub fn json_needs_heel(set: &Value) -> f64 {
    set["criteria"].as_array().into_iter().flatten().map(|c| match c["kind"].as_str() {
        Some("area") if !c["to_flooding"].as_bool().unwrap_or(false) => c["to"].as_f64().unwrap_or(0.0),
        Some("gz_at") => c["at"].as_f64().unwrap_or(0.0),
        _ => 0.0,
    }).fold(0.0, f64::max)
}

/// One criterion.
struct Check<'a> {
    id: &'a str,
    text: &'a str,
    kind: &'a str,
    from: f64,
    to: f64,
    at: f64,
    to_flooding: bool,
    limit: f64,
    unit: &'a str,
}

fn check_one(c: &Check, sp: &Spline, heels: &[f64], gm0: f64, flooding_angle: Option<f64>, gz_tol: f64) -> Result<Value, String> {
    let (id, from, to) = (c.id, c.from, c.to);
    let end = *heels.last().unwrap();
    let rad = std::f64::consts::PI / 180.0;
    let mut detail = String::new();
    let mut flag = "";
    let stop = match flooding_angle {
        Some(f) if c.to_flooding => end.min(f),
        _ => end,
    };
    let value = match c.kind {
        "area" => {
            let mut hi = to;
            if let Some(f) = flooding_angle.filter(|f| c.to_flooding && *f < hi) {
                hi = f;
                detail = format!("to φf = {f:.2}°");
            }
            if hi > end {
                return Err(format!("criterion {id} needs the GZ curve to {hi}°; it ends at {end}°"));
            }
            sp.integral(from, hi) * rad
        }
        "gz_max_from" => {
            if stop > from {
                let (v, at) = sp.maximum(from, stop);
                detail = format!("at {at:.1}°");
                if at_edge(at, stop, end) {
                    flag = "edge";
                    detail.push_str(" (the last heel: GZ can be larger at a larger heel)");
                }
                v
            } else {
                detail = "at nan°".into();
                f64::NAN
            }
        }
        "angle_of_max_gz" => {
            let (top, at) = sp.maximum(heels[0], stop);
            if !(top > gz_tol) {
                flag = "undefined";
                detail = "GZ is not positive at any heel: the angle of maximum GZ is not defined".into();
                f64::NAN
            } else {
                if at_edge(at, stop, end) {
                    flag = "edge";
                    detail = format!("the last heel: the true angle is {end:.1}° or more");
                }
                at
            }
        }
        "gm0" => gm0,
        "gz_at" => {
            if c.at > end {
                return Err(format!("criterion {id} needs the GZ curve to {}°; it ends at {end}°", c.at));
            }
            sp.at(c.at)
        }
        k => return Err(format!("criterion {id}: unknown kind {k:?}")),
    };
    let passed = !value.is_nan() && value >= c.limit;
    Ok(json!({"id": id, "text": c.text, "value": value, "limit": c.limit, "unit": c.unit,
              "margin": value - c.limit, "passed": passed, "detail": detail, "flag": flag}))
}

/// True when a maximum at `at` is at the last computed heel `end` (not at a stop before it, such
/// as the downflooding angle), as `criteria._at_edge`.
pub fn at_edge(at: f64, stop: f64, end: f64) -> bool {
    at.is_finite() && stop >= end && at >= end - 1e-3
}

#[cfg(test)]
mod tests {
    use super::*;

    /// GZ = 0.5 sin φ: the area 0° to 30° is 0.5 (1 - cos 30°) m·rad, the largest GZ is at 90°.
    #[test]
    fn spline_and_a_small_set() {
        let heels: Vec<f64> = (0..=18).map(|i| i as f64 * 5.0).collect();
        let gz: Vec<f64> = heels.iter().map(|h| 0.5 * h.to_radians().sin()).collect();
        let sp = Spline::new(&heels, &gz).unwrap();
        assert!((sp.at(32.5) - 0.5 * 32.5f64.to_radians().sin()).abs() < 1e-4);
        let set: [Criterion; 3] = [
            ("a", "Area 0° to 30°", "area", 0.0, 30.0, false, 0.055, "m·rad"),
            ("b", "Angle of maximum GZ", "angle_of_max_gz", 0.0, 0.0, false, 25.0, "°"),
            ("c", "Initial GM0", "gm0", 0.0, 0.0, false, 0.6, "m"),
        ];
        let (checks, all) = check_set(&set, &heels, &gz, 0.5, None, 1e-6).unwrap();
        let area = checks[0]["value"].as_f64().unwrap();
        assert!((area - 0.5 * (1.0 - 30f64.to_radians().cos())).abs() < 1e-4, "{area}");
        assert!((checks[1]["value"].as_f64().unwrap() - 90.0).abs() < 0.2);
        assert_eq!(checks[1]["flag"], "edge");
        assert_eq!(checks[2]["passed"], false);
        assert!(!all);
        assert!(check_set(&[("x", "Area to 100°", "area", 0.0, 100.0, false, 0.1, "m·rad")], &heels, &gz, 0.5, None, 1e-6).is_err());
    }

    /// A user set in its JSON form gives the same checks as the built-in form, and `gz_at`.
    #[test]
    fn json_set() {
        let heels: Vec<f64> = (0..=12).map(|i| i as f64 * 5.0).collect();
        let gz: Vec<f64> = heels.iter().map(|h| 0.5 * h.to_radians().sin()).collect();
        let set = json!({"name": "Mine", "criteria": [
            {"id": "a", "text": "Area 0° to 30°", "kind": "area", "from": 0, "to": 30, "min": 0.055, "unit": "m·rad"},
            {"id": "g", "kind": "gz_at", "at": 30, "min": 0.2, "unit": "m"},
            {"id": "m", "kind": "gm0", "min": 0.6}]});
        let (checks, all) = check_json(&set, &heels, &gz, 0.5, None, 1e-6).unwrap();
        let (fixed, _) = check_set(&[("a", "Area 0° to 30°", "area", 0.0, 30.0, false, 0.055, "m·rad")], &heels, &gz, 0.5,
                                   None, 1e-6).unwrap();
        assert_eq!(checks[0], fixed[0]);
        assert!((checks[1]["value"].as_f64().unwrap() - 0.25).abs() < 1e-4);
        assert_eq!(checks[1]["text"], "g");
        assert!(!all && checks[2]["passed"] == false);
        assert_eq!(json_needs_heel(&set), 30.0);
        for (bad, msg) in [(json!({"criteria": []}), "needs a name"),
                           (json!({"name": "x", "criteria": [{"id": "z", "kind": "rolls", "min": 1}]}), "unknown kind"),
                           (json!({"name": "x", "criteria": [{"id": "z", "kind": "gz_at", "min": 1}]}), "give \"at\""),
                           (json!({"name": "x", "criteria": [{"id": "z", "kind": "gm0"}]}), "\"min\"")] {
            assert!(set_criteria(&bad).unwrap_err().contains(msg), "{msg}");
        }
        let far = json!({"name": "x", "criteria": [{"id": "z", "kind": "gz_at", "at": 70, "min": 0}]});
        assert!(check_json(&far, &heels, &gz, 0.5, None, 1e-6).unwrap_err().contains("to 70°"));
    }
}
