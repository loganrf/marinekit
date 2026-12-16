//! Thrusters from a maker's data sheet (EL2, EL-08 and EL-09). The same calculation as
//! `src/marinekit/thruster.py`; the two must agree (tests in both).
//!
//! The data sheet gives bollard rows: electrical power, thrust and often rpm. The thrust at the
//! advance speed VA and power P drops linearly to zero at the pitch speed:
//!
//! ```text
//! T(VA, P) = T0(P) (1 - VA / Vmax(P))
//! Vmax(P)  = v_max n(P) / n_max            (rpm in the table)
//!          = v_max sqrt(T0(P) / T0_max)    (no rpm: T0 ~ n^2)
//! ```
//!
//! Rows are sorted by power, rows with the same power give their mean, and the thrust and rpm are
//! made to rise with power (pool-adjacent-violators). A row at 0 W is added. With a speed table,
//! the power comes from linear interpolation in thrust at the two nearest speeds, then in speed.
//!
//! Units: W, N, m/s; speeds in kn on input and output.

use serde_json::{Value, json};

use crate::energy::InputError;

pub const KGF: f64 = 9.80665;
pub const KNOT: f64 = 1852.0 / 3600.0;
pub const SAFE_SIDE_NOTE: &str = "thruster power at speed uses the bollard power at the same rpm: on the safe side";

fn err(field: &'static str, reason: impl Into<String>) -> InputError {
    InputError { field, reason: reason.into() }
}

/// The closest non-decreasing sequence (weighted least squares).
fn increasing(values: &[f64], weights: &[f64]) -> Vec<f64> {
    let mut blocks: Vec<(f64, f64, usize)> = Vec::new();
    for (&v, &w) in values.iter().zip(weights) {
        blocks.push((v, w, 1));
        while blocks.len() > 1 && blocks[blocks.len() - 2].0 > blocks[blocks.len() - 1].0 {
            let (m2, w2, c2) = blocks.pop().unwrap();
            let (m1, w1, c1) = blocks.pop().unwrap();
            blocks.push(((m1 * w1 + m2 * w2) / (w1 + w2), w1 + w2, c1 + c2));
        }
    }
    blocks.iter().flat_map(|&(m, _, c)| std::iter::repeat_n(m, c)).collect()
}

/// Linear interpolation; the end values outside `xs`.
fn interp(x: f64, xs: &[f64], ys: &[f64]) -> f64 {
    let n = xs.len();
    if x <= xs[0] {
        return ys[0];
    }
    if x >= xs[n - 1] {
        return ys[n - 1];
    }
    let (mut lo, mut hi) = (0, n - 1);
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        if xs[mid] <= x { lo = mid } else { hi = mid }
    }
    if xs[hi] == xs[lo] { ys[lo] } else { ys[lo] + (ys[hi] - ys[lo]) * (x - xs[lo]) / (xs[hi] - xs[lo]) }
}

struct Csv {
    cols: Vec<String>,
    rows: Vec<Vec<String>>,
}

fn csv(text: &str) -> Csv {
    let mut lines = text.trim().lines().map(str::trim).filter(|l| !l.is_empty() && l.split(',').any(|c| !c.trim().is_empty()));
    let cols = lines.next().unwrap_or("").split(',').map(|h| h.trim().to_lowercase().replace(' ', "_")).collect();
    let rows = lines.map(|l| l.split(',').map(|c| c.trim().to_string()).collect()).collect();
    Csv { cols, rows }
}

fn col(c: &Csv, names: &[(&str, f64)]) -> Option<(usize, f64)> {
    names.iter().find_map(|(n, k)| c.cols.iter().position(|h| h == n).map(|i| (i, *k)))
}

const POWER: [(&str, f64); 2] = [("power_w", 1.0), ("power_kw", 1000.0)];
const THRUST: [(&str, f64); 3] = [("thrust_n", 1.0), ("thrust_kgf", KGF), ("thrust_kn", 1000.0)];

/// (power W, thrust N, rpm) rows from CSV text with a header, and notes.
pub fn read_rows(text: &str) -> Result<(Vec<(f64, f64, Option<f64>)>, Vec<String>), InputError> {
    let c = csv(text);
    if c.rows.is_empty() {
        return Err(err("thruster_table", "give a header row and at least 3 rows"));
    }
    let (Some((pi, pk)), Some((ti, tk))) = (col(&c, &POWER), col(&c, &THRUST)) else {
        return Err(err("thruster_table", "the header must name a power column (power_w or power_kw) and a thrust \
                                          column (thrust_n, thrust_kgf or thrust_kn)"));
    };
    let ri = c.cols.iter().position(|h| h == "rpm");
    let (mut out, mut skipped) = (Vec::new(), 0);
    for (i, r) in c.rows.iter().enumerate() {
        let bad = || err("thruster_table", format!("row {} is not numbers", i + 2));
        let p = r.get(pi).and_then(|s| s.parse::<f64>().ok()).ok_or_else(bad)? * pk;
        let t = r.get(ti).and_then(|s| s.parse::<f64>().ok()).ok_or_else(bad)? * tk;
        let n = match ri.and_then(|k| r.get(k)).filter(|s| !s.is_empty()) {
            Some(s) => Some(s.parse::<f64>().map_err(|_| bad())?),
            None => None,
        };
        if !p.is_finite() || !t.is_finite() || p < 0.0 {
            return Err(err("thruster_table", format!("row {} has a bad value", i + 2)));
        }
        if t <= 0.0 {
            skipped += 1;
            continue;
        }
        out.push((p, t, n));
    }
    let notes = if skipped > 0 { vec![format!("thruster table: {skipped} rows with no forward thrust are not used")] } else { vec![] };
    Ok((out, notes))
}

/// (speed kn, power W, thrust N) rows of a maker's speed table.
pub fn read_speed_table(text: &str) -> Result<Vec<(f64, f64, f64)>, InputError> {
    let c = csv(text);
    let si = c.cols.iter().position(|h| h == "speed_kn");
    let (Some(si), Some((pi, pk)), Some((ti, tk))) = (si, col(&c, &POWER), col(&c, &THRUST)) else {
        return Err(err("thruster_speed_table", "the header must name speed_kn, a power column and a thrust column"));
    };
    let mut out = Vec::new();
    for (i, r) in c.rows.iter().enumerate() {
        let get = |k: usize| r.get(k).and_then(|s| s.parse::<f64>().ok())
            .ok_or_else(|| err("thruster_speed_table", format!("row {} is not numbers", i + 2)));
        out.push((get(si)?, get(pi)? * pk, get(ti)? * tk));
    }
    out.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let mut speeds: Vec<f64> = out.iter().map(|r| r.0).collect();
    speeds.dedup();
    if speeds.len() < 2 {
        return Err(err("thruster_speed_table", "give rows at 2 or more speeds"));
    }
    Ok(out)
}

/// W at `speed_kn` for `t_req` N from a speed table, or None.
pub fn speed_table_power(table: &[(f64, f64, f64)], speed_kn: f64, t_req: f64) -> Option<f64> {
    let mut speeds: Vec<f64> = table.iter().map(|r| r.0).collect();
    speeds.dedup();
    let at = |s: f64| -> Option<f64> {
        let mut rows: Vec<(f64, f64)> = table.iter().filter(|r| r.0 == s).map(|r| (r.2, r.1)).collect();
        rows.sort_by(|a, b| a.partial_cmp(b).unwrap());
        if t_req > rows.last()?.0 {
            return None;
        }
        let ts: Vec<f64> = rows.iter().map(|r| r.0).collect();
        let ps: Vec<f64> = rows.iter().map(|r| r.1).collect();
        Some(interp(t_req, &ts, &ps))
    };
    let (first, last) = (speeds[0], speeds[speeds.len() - 1]);
    if speed_kn <= first {
        return at(first);
    }
    if speed_kn >= last {
        return at(last);
    }
    let i = (1..speeds.len()).find(|&k| speeds[k] >= speed_kn).unwrap();
    let (s0, s1) = (speeds[i - 1], speeds[i]);
    let (a, b) = (at(s0)?, at(s1)?);
    Some(a + (b - a) * (speed_kn - s0) / (s1 - s0))
}

/// One thruster type, `count` equal thrusters that push in the travel direction.
#[derive(Clone, Debug)]
pub struct Thruster {
    pub power: Vec<f64>,
    pub thrust: Vec<f64>,
    /// kn, advance speed of zero thrust at full power (pitch speed).
    pub v_max: f64,
    pub rpm: Option<Vec<f64>>,
    pub count: u32,
    pub voltage: Option<f64>,
    pub speed_table: Option<Vec<(f64, f64, f64)>>,
    pub notes: Vec<String>,
}

impl Thruster {
    pub fn from_rows(mut rows: Vec<(f64, f64, Option<f64>)>, v_max: f64, count: u32, voltage: Option<f64>,
                     mut notes: Vec<String>) -> Result<Thruster, InputError> {
        if !(1..=8).contains(&count) {
            return Err(err("thruster_count", "1 to 8"));
        }
        if !(v_max > 0.0) {
            return Err(err("thruster_vmax_kn", "the thruster v_max must be above 0"));
        }
        if rows.len() < 3 {
            return Err(err("thruster_table", "at least 3 rows with forward thrust"));
        }
        rows.sort_by(|a, b| a.0.total_cmp(&b.0));
        // (power, mean thrust, mean rpm, count)
        let mut merged: Vec<(f64, f64, Option<f64>, f64)> = Vec::new();
        for (p, t, n) in rows {
            match merged.last_mut() {
                Some(m) if (m.0 - p).abs() < 1e-12 => {
                    m.3 += 1.0;
                    m.1 += (t - m.1) / m.3;
                    if let (Some(a), Some(b)) = (m.2.as_mut(), n) {
                        *a += (b - *a) / m.3;
                    }
                }
                _ => merged.push((p, t, n, 1.0)),
            }
        }
        let w: Vec<f64> = merged.iter().map(|m| m.3).collect();
        let mut power: Vec<f64> = merged.iter().map(|m| m.0).collect();
        let raw: Vec<f64> = merged.iter().map(|m| m.1).collect();
        let mut thrust = increasing(&raw, &w);
        let changed = raw.iter().zip(&thrust).filter(|(a, b)| (*a - *b).abs() > 1e-9 * a.abs().max(1.0)).count();
        let mut rpm = merged.iter().all(|m| m.2.is_some())
            .then(|| increasing(&merged.iter().map(|m| m.2.unwrap()).collect::<Vec<_>>(), &w));
        if changed > 0 {
            notes.push(format!("thruster table: {changed} of {} thrust values were smoothed to rise with power", raw.len()));
        }
        if power[0] > 0.0 {
            power.insert(0, 0.0);
            thrust.insert(0, 0.0);
            if let Some(r) = rpm.as_mut() {
                r.insert(0, 0.0);
            }
        }
        Ok(Thruster { power, thrust, v_max, rpm, count, voltage, speed_table: None, notes })
    }

    pub fn from_csv(text: &str, v_max: f64, count: u32, voltage: Option<f64>, speed_table: Option<&str>) -> Result<Thruster, InputError> {
        let (rows, notes) = read_rows(text)?;
        let mut th = Thruster::from_rows(rows, v_max, count, voltage, notes)?;
        if let Some(st) = speed_table.filter(|s| !s.trim().is_empty()) {
            th.speed_table = Some(read_speed_table(st)?);
        }
        Ok(th)
    }

    pub fn max_power(&self) -> f64 {
        *self.power.last().unwrap()
    }

    pub fn max_thrust(&self) -> f64 {
        *self.thrust.last().unwrap()
    }

    pub fn t0(&self, p: f64) -> f64 {
        interp(p, &self.power, &self.thrust)
    }

    pub fn rpm_at(&self, p: f64) -> Option<f64> {
        self.rpm.as_ref().map(|r| interp(p, &self.power, r))
    }

    /// m/s, the advance speed of zero thrust at power `p`.
    pub fn vmax_at(&self, p: f64) -> f64 {
        let k = match &self.rpm {
            Some(r) if *r.last().unwrap() > 0.0 => self.rpm_at(p).unwrap() / r.last().unwrap(),
            _ => (self.t0(p).max(0.0) / self.max_thrust()).sqrt(),
        };
        self.v_max * KNOT * k
    }

    /// N, one thruster at the advance speed `va` (m/s) and power `p` (W).
    pub fn thrust_at(&self, va: f64, p: f64) -> f64 {
        let (t0, vm) = (self.t0(p), self.vmax_at(p));
        if t0 <= 0.0 || vm <= 0.0 {
            return 0.0;
        }
        (t0 * (1.0 - va / vm)).max(0.0)
    }

    /// W, one thruster, for the thrust `t_req` (N) at `va` (m/s); None if it cannot.
    pub fn power_for(&self, t_req: f64, va: f64) -> Option<f64> {
        if t_req <= 0.0 {
            return Some(0.0);
        }
        if let Some(st) = &self.speed_table {
            return speed_table_power(st, va / KNOT, t_req);
        }
        if self.thrust_at(va, self.max_power()) < t_req {
            return None;
        }
        let (mut lo, mut hi) = (0.0, self.max_power());
        for _ in 0..100 {
            let mid = 0.5 * (lo + hi);
            if self.thrust_at(va, mid) < t_req { lo = mid } else { hi = mid }
            if hi - lo < 1e-9 * self.max_power() {
                break;
            }
        }
        Some(hi)
    }

    pub fn to_json(&self) -> Value {
        json!({"power": self.power, "thrust": self.thrust, "v_max": self.v_max, "rpm": self.rpm, "count": self.count,
               "voltage": self.voltage, "speed_table": self.speed_table.as_ref().map(|t| t.iter().map(|r| [r.0, r.1, r.2]).collect::<Vec<_>>()),
               "notes": self.notes, "points": self.power.len()})
    }
}

/// The thrusters at one speed. Thrust and power: one thruster; pb_kw: all thrusters.
#[derive(Clone, Debug)]
pub struct ThrusterPoint {
    pub speed: f64,
    pub rt: f64,
    pub pe: f64,
    pub w: f64,
    pub t: f64,
    /// kN, one thruster (with the margin)
    pub thrust: f64,
    pub power_w: Option<f64>,
    pub pb_kw: Option<f64>,
    pub rpm: Option<f64>,
    pub load_pct: Option<f64>,
    pub notes: Vec<String>,
}

pub const COLUMNS: [&str; 10] = ["speed", "rt", "pe", "w", "t", "thrust", "power_w", "pb_kw", "rpm", "load_pct"];

impl ThrusterPoint {
    pub fn to_json(&self) -> Value {
        json!({"speed": self.speed, "rt": self.rt, "pe": self.pe, "w": self.w, "t": self.t, "thrust": self.thrust,
               "power_w": self.power_w, "pb_kw": self.pb_kw, "rpm": self.rpm, "load_pct": self.load_pct, "notes": self.notes})
    }
}

/// The thrusters at each (speed kn, RT kN, PE kW) row. The sea margin (%) goes on the thrust.
pub fn thruster_points(rows: &[(f64, f64, f64)], th: &Thruster, w: f64, t: f64, margin: f64) -> Result<Vec<ThrusterPoint>, InputError> {
    if !(0.0..1.0).contains(&w) || !(0.0..1.0).contains(&t) {
        return Err(err("thruster_wake", "wake fraction w and thrust deduction t: 0 to below 1"));
    }
    let mut out = Vec::new();
    for &(v, rt, pe) in rows {
        if !(v > 0.0) {
            continue;
        }
        let treq = rt * 1e3 * (1.0 + margin / 100.0) / ((1.0 - t) * th.count as f64);
        let p = th.power_for(treq, v * KNOT * (1.0 - w));
        let notes = if p.is_none() { vec![format!("the thrusters cannot give the thrust at {v} kn")] } else { vec![] };
        out.push(ThrusterPoint { speed: v, rt, pe, w, t, thrust: treq / 1e3, power_w: p,
                                 pb_kw: p.map(|p| p * th.count as f64 / 1e3), rpm: p.and_then(|p| th.rpm_at(p)),
                                 load_pct: p.map(|p| 100.0 * p / th.max_power()), notes });
    }
    out.sort_by(|a, b| a.speed.total_cmp(&b.speed));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const T200_20V: &str = include_str!("../../../tests/data/t200-20v.csv");
    const T200_16V: &str = include_str!("../../../tests/data/t200-16v.csv");

    fn close(a: f64, b: f64, rel: f64) -> bool {
        (a - b).abs() <= rel * b.abs().max(1e-300)
    }

    #[test]
    fn v12_bollard_points_and_python_agreement() {
        let th = Thruster::from_csv(T200_20V, 8.0, 1, Some(20.0), None).unwrap();
        assert!(!th.notes.iter().any(|n| n.contains("smoothed")));
        assert!(close(th.max_thrust(), 6.72223344 * KGF, 1e-5));
        let (rows, _) = read_rows(T200_20V).unwrap();
        let unique: Vec<_> = rows.iter().filter(|r| rows.iter().filter(|q| q.0 == r.0).count() == 1).collect();
        assert!(unique.len() > 60);
        for r in unique {
            assert!(close(th.thrust_at(0.0, r.0), r.1, 1e-12));
        }
        // Same numbers as the Python test_rust_agreement.
        let p = th.power_for(40.0, 1.5).unwrap();
        assert!(close(p, 583.37596136, 1e-6), "{p}");
    }

    #[test]
    fn smoothing_sweep_and_limits() {
        let th = Thruster::from_csv(T200_16V, 7.0, 1, None, None).unwrap();
        assert!(th.thrust.windows(2).all(|w| w[1] >= w[0]));
        assert!(th.power[0] == 0.0 && th.thrust[0] == 0.0);
        let rows: Vec<_> = (5..=40).map(|i| { let v = i as f64 / 10.0; (v, 0.004 * v * v, 0.0) }).collect();
        let pts = thruster_points(&rows, &th, 0.0, 0.0, 0.0).unwrap();
        let ps: Vec<f64> = pts.iter().filter_map(|q| q.power_w).collect();
        assert!(ps.len() >= 20 && ps.windows(2).all(|w| w[1] > w[0]));
        let q = &thruster_points(&[(6.9, 0.05, 0.0)], &th, 0.0, 0.0, 15.0).unwrap()[0];
        assert!(q.power_w.is_none() && q.notes[0].contains("cannot give"));
        assert!(thruster_points(&rows, &th, 1.2, 0.0, 0.0).is_err());
    }

    #[test]
    fn speed_table_and_bad_tables() {
        let st = "speed_kn,power_w,thrust_n\n0,0,0\n0,100,20\n0,400,50\n4,0,0\n4,100,10\n4,400,40\n";
        let th = Thruster::from_csv("power_w,thrust_n\n50,10\n100,20\n400,50\n", 8.0, 1, None, Some(st)).unwrap();
        assert!(close(th.power_for(15.0, 2.0 * KNOT).unwrap(), 0.5 * 75.0 + 0.5 * 150.0, 1e-12));
        assert!(th.power_for(45.0, 4.0 * KNOT).is_none());
        assert!(Thruster::from_csv("watts,newtons\n1,2\n2,3\n3,4\n", 5.0, 1, None, None).is_err());
        assert!(Thruster::from_csv("power_w,thrust_n\n1,2\n", 5.0, 1, None, None).is_err());
        assert!(Thruster::from_csv("power_w,thrust_n\n1,2\nx,3\n3,4\n", 5.0, 1, None, None).is_err());
        let kw = Thruster::from_csv("power_kw,thrust_kn\n0.1,0.02\n0.2,0.03\n0.4,0.05\n", 5.0, 1, None, None).unwrap();
        assert!(close(kw.max_power(), 400.0, 1e-12) && close(kw.vmax_at(400.0), 5.0 * KNOT, 1e-12));
    }
}
