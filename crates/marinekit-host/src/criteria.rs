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
    let end = *heels.last().unwrap();
    let rad = std::f64::consts::PI / 180.0;
    let mut checks = Vec::new();
    let mut all = true;
    for &(id, text, kind, from, to, to_flooding, limit, unit) in set {
        let mut detail = String::new();
        let mut flag = "";
        let stop = match flooding_angle {
            Some(f) if to_flooding => end.min(f),
            _ => end,
        };
        let value = match kind {
            "area" => {
                let mut hi = to;
                if let Some(f) = flooding_angle.filter(|f| to_flooding && *f < hi) {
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
            _ => gm0,
        };
        let passed = !value.is_nan() && value >= limit;
        all &= passed;
        checks.push(json!({"id": id, "text": text, "value": value, "limit": limit, "unit": unit,
                           "margin": value - limit, "passed": passed, "detail": detail, "flag": flag}));
    }
    Ok((checks, all))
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
}
