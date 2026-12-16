//! Battery energy, endurance and range of a battery-electric craft (EL1, EL-01 to EL-07). The
//! same calculation as `src/marinekit/energy.py`; the two must agree (tests in both).
//!
//! The input is the power at each speed: the brake power PB of the motors from a propeller
//! calculation, or the electrical power of thrusters from a data sheet (`Drive::electrical`).
//! The result is the power from the battery, the current, the C-rate, the endurance, the range,
//! the energy per distance and the speed of maximum range.
//!
//! ```text
//! L      = PB (1 + m) / P_rated
//! P_dc   = PB (1 + m) / (eta_motor(L) eta_ctrl) + P_hotel
//! P_draw = P_dc / eta_bus
//! I      = 1000 P_draw / U,   I_r = 1000 E / (U H)
//! f      = DoD SoH k_T (1 - reserve)
//! t      = f H min(I_r / I, (I_r / I)^k)
//! R      = t V,   e = P_draw / V
//! ```
//!
//! Units: kW, kWh, V, A, h, kn, nm. Percent inputs are in %.

use serde_json::{Value, json};

/// The defaults of one chemistry. Typical values from general practice, not from one source.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Preset {
    pub dod: f64,
    pub c_rate: f64,
    pub peukert: f64,
    pub rated_hours: f64,
    /// Wh/kg at pack level (battery sizing, EL3).
    pub specific_energy: f64,
    /// Wh/L at pack level (battery sizing, EL3).
    pub energy_density: f64,
}

pub const CHEMISTRIES: [&str; 3] = ["lfp", "nmc", "lead"];

pub fn preset(chemistry: &str) -> Option<Preset> {
    match chemistry {
        "lfp" => Some(Preset { dod: 90.0, c_rate: 1.0, peukert: 1.03, rated_hours: 1.0, specific_energy: 120.0, energy_density: 200.0 }),
        "nmc" => Some(Preset { dod: 80.0, c_rate: 1.0, peukert: 1.03, rated_hours: 1.0, specific_energy: 160.0, energy_density: 300.0 }),
        "lead" => Some(Preset { dod: 50.0, c_rate: 0.2, peukert: 1.2, rated_hours: 20.0, specific_energy: 35.0, energy_density: 80.0 }),
        _ => None,
    }
}

/// The limits of an input (inclusive), or None for an unknown name.
pub fn limits(name: &str) -> Option<(f64, f64)> {
    Some(match name {
        "energy" => (1e-6, f64::INFINITY),
        "voltage" => (6.0, 1500.0),
        "dod" => (10.0, 100.0),
        "soh" => (50.0, 100.0),
        "temp_factor" => (0.5, 1.0),
        "eta_bus" => (0.7, 1.0),
        "c_rate" => (0.05, 20.0),
        "peukert" => (1.0, 1.5),
        "rated_hours" => (1.0, 100.0),
        "reserve" => (0.0, 50.0),
        "motor_eta" => (0.5, 0.99),
        "ctrl_eta" => (0.8, 1.0),
        "hotel" => (0.0, f64::INFINITY),
        "margin" => (0.0, 50.0),
        _ => return None,
    })
}

/// An input error: the field name and the reason.
#[derive(Clone, Debug, PartialEq)]
pub struct InputError {
    pub field: &'static str,
    pub reason: String,
}

impl std::fmt::Display for InputError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.field, self.reason)
    }
}

fn check(field: &'static str, v: f64) -> Result<(), InputError> {
    let (lo, hi) = limits(field).expect("known field");
    if v.is_nan() || v < lo || v > hi {
        return Err(InputError { field, reason: format!("{v} is outside {lo} to {hi}") });
    }
    Ok(())
}

/// The battery pack (all packs together). `None` values take the chemistry default.
#[derive(Clone, Debug)]
pub struct Battery {
    pub energy: f64,
    pub voltage: f64,
    pub chemistry: String,
    pub dod: f64,
    pub soh: f64,
    pub temp_factor: f64,
    pub eta_bus: f64,
    pub c_rate: f64,
    pub peukert: f64,
    pub rated_hours: f64,
    pub reserve: f64,
    /// The fields filled from the chemistry.
    pub defaults: Vec<&'static str>,
}

/// The inputs of a battery, with the defaults of `Battery::new` when a field is `None`.
#[derive(Clone, Debug, Default)]
pub struct BatteryInput {
    pub energy: f64,
    pub voltage: Option<f64>,
    pub chemistry: Option<String>,
    pub dod: Option<f64>,
    pub soh: Option<f64>,
    pub temp_factor: Option<f64>,
    pub eta_bus: Option<f64>,
    pub c_rate: Option<f64>,
    pub peukert: Option<f64>,
    pub rated_hours: Option<f64>,
    pub reserve: Option<f64>,
}

impl Battery {
    pub fn new(i: &BatteryInput) -> Result<Battery, InputError> {
        let chemistry = i.chemistry.as_deref().unwrap_or("lfp").trim().to_lowercase();
        let p = preset(&chemistry).ok_or_else(|| InputError {
            field: "chemistry",
            reason: format!("{chemistry:?}: use {}", CHEMISTRIES.join(", ")),
        })?;
        let mut defaults = Vec::new();
        let mut pick = |v: Option<f64>, d: f64, name: &'static str| {
            v.unwrap_or_else(|| {
                defaults.push(name);
                d
            })
        };
        let dod = pick(i.dod, p.dod, "dod");
        let c_rate = pick(i.c_rate, p.c_rate, "c_rate");
        let peukert = pick(i.peukert, p.peukert, "peukert");
        let rated_hours = pick(i.rated_hours, p.rated_hours, "rated_hours");
        let b = Battery {
            energy: i.energy,
            voltage: i.voltage.unwrap_or(48.0),
            chemistry,
            dod,
            soh: i.soh.unwrap_or(100.0),
            temp_factor: i.temp_factor.unwrap_or(1.0),
            eta_bus: i.eta_bus.unwrap_or(0.98),
            c_rate,
            peukert,
            rated_hours,
            reserve: i.reserve.unwrap_or(10.0),
            defaults,
        };
        for (name, v) in [("energy", b.energy), ("voltage", b.voltage), ("dod", b.dod), ("soh", b.soh),
                          ("temp_factor", b.temp_factor), ("eta_bus", b.eta_bus), ("c_rate", b.c_rate),
                          ("peukert", b.peukert), ("rated_hours", b.rated_hours), ("reserve", b.reserve)] {
            check(name, v)?;
        }
        Ok(b)
    }

    /// f = DoD SoH k_T (1 - reserve).
    pub fn usable_fraction(&self) -> f64 {
        self.dod / 100.0 * self.soh / 100.0 * self.temp_factor * (1.0 - self.reserve / 100.0)
    }

    pub fn usable_energy(&self) -> f64 {
        self.energy * self.usable_fraction()
    }

    /// A, the current that empties the rated energy in `rated_hours`.
    pub fn rated_current(&self) -> f64 {
        1000.0 * self.energy / (self.voltage * self.rated_hours)
    }

    /// h at a constant power `p_draw` (kW) from the battery.
    pub fn endurance(&self, p_draw: f64) -> f64 {
        if p_draw <= 0.0 {
            return f64::INFINITY;
        }
        let ratio = self.rated_current() / (1000.0 * p_draw / self.voltage);
        self.usable_fraction() * self.rated_hours * ratio.min(ratio.powf(self.peukert))
    }

    pub fn to_json(&self) -> Value {
        json!({"energy": self.energy, "voltage": self.voltage, "chemistry": self.chemistry, "dod": self.dod,
               "soh": self.soh, "temp_factor": self.temp_factor, "eta_bus": self.eta_bus, "c_rate": self.c_rate,
               "peukert": self.peukert, "rated_hours": self.rated_hours, "reserve": self.reserve,
               "defaults": self.defaults, "usable_energy": self.usable_energy(),
               "usable_fraction": self.usable_fraction()})
    }
}

/// A motor efficiency: a constant, or (load %, efficiency) pairs sorted by load.
#[derive(Clone, Debug, PartialEq)]
pub enum MotorEta {
    Constant(f64),
    Pairs(Vec<(f64, f64)>),
}

impl MotorEta {
    /// `0.92`, or `10:0.80, 25:0.88, 100:0.92` (`;` also separates pairs).
    pub fn parse(text: &str) -> Result<MotorEta, InputError> {
        let err = |reason: String| InputError { field: "motor_eta", reason };
        let s = text.trim();
        if !s.contains(':') {
            let v: f64 = s.parse().map_err(|_| err(format!("{s:?} is not a number")))?;
            check("motor_eta", v)?;
            return Ok(MotorEta::Constant(v));
        }
        let mut pairs = Vec::new();
        for part in s.split([',', ';']).map(str::trim).filter(|p| !p.is_empty()) {
            let (a, b) = part.split_once(':').filter(|(_, b)| !b.contains(':'))
                .ok_or_else(|| err(format!("{part:?}: write load %:efficiency, for example 50:0.92")))?;
            let load: f64 = a.trim().parse().map_err(|_| err(format!("{part:?}: the load is not a number")))?;
            let eta: f64 = b.trim().parse().map_err(|_| err(format!("{part:?}: the efficiency is not a number")))?;
            pairs.push((load, eta));
        }
        MotorEta::from_pairs(pairs)
    }

    pub fn from_pairs(mut pairs: Vec<(f64, f64)>) -> Result<MotorEta, InputError> {
        let err = |reason: String| InputError { field: "motor_eta", reason };
        if pairs.is_empty() {
            return Err(err("no value".into()));
        }
        pairs.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
        for (i, &(load, eta)) in pairs.iter().enumerate() {
            if load < 0.0 {
                return Err(err(format!("load {load} % is below 0")));
            }
            if i > 0 && load == pairs[i - 1].0 {
                return Err(err(format!("load {load} % is given two times")));
            }
            check("motor_eta", eta)?;
        }
        Ok(if pairs.len() == 1 { MotorEta::Constant(pairs[0].1) } else { MotorEta::Pairs(pairs) })
    }

    pub fn to_json(&self) -> Value {
        match self {
            MotorEta::Constant(v) => json!(v),
            MotorEta::Pairs(p) => json!(p.iter().map(|(a, b)| [*a, *b]).collect::<Vec<_>>()),
        }
    }
}

/// The motors and controllers (all of them), the other loads and the sea margin.
#[derive(Clone, Debug)]
pub struct Drive {
    /// kW, rated shaft power of all motors. None: constant efficiency, no rating check.
    pub motor_rated: Option<f64>,
    pub motor_eta: MotorEta,
    pub ctrl_eta: f64,
    /// kW
    pub hotel: f64,
    /// %, on PB
    pub margin: f64,
    /// The power is already electrical (thrusters from a data sheet).
    pub electrical: bool,
}

impl Default for Drive {
    fn default() -> Drive {
        Drive { motor_rated: None, motor_eta: MotorEta::Constant(0.92), ctrl_eta: 0.97, hotel: 0.0, margin: 15.0,
                electrical: false }
    }
}

impl Drive {
    pub fn check(&self) -> Result<(), InputError> {
        if self.motor_rated.is_some_and(|m| !(m > 0.0)) {
            return Err(InputError { field: "motor_rated", reason: "must be above 0".into() });
        }
        check("ctrl_eta", self.ctrl_eta)?;
        check("hotel", self.hotel)?;
        check("margin", self.margin)?;
        match &self.motor_eta {
            MotorEta::Constant(v) => check("motor_eta", *v)?,
            MotorEta::Pairs(p) => {
                MotorEta::from_pairs(p.clone())?;
                if self.motor_rated.is_none() {
                    return Err(InputError { field: "motor_eta", reason: "efficiency pairs need the motor rated power".into() });
                }
            }
        }
        Ok(())
    }

    /// The motor efficiency at a load (%), and a note when the load is outside the pairs.
    pub fn eta_at(&self, load_pct: Option<f64>) -> (f64, Option<String>) {
        let pairs = match &self.motor_eta {
            MotorEta::Constant(v) => return (*v, None),
            MotorEta::Pairs(p) => p,
        };
        let load = load_pct.expect("a load is necessary for efficiency pairs");
        let (first, last) = (pairs[0], pairs[pairs.len() - 1]);
        if load < first.0 {
            return (first.1, Some(format!("motor efficiency held at {:.2} below load {} %", first.1, first.0)));
        }
        if load > last.0 {
            return (last.1, Some(format!("motor efficiency held at {:.2} above load {} %", last.1, last.0)));
        }
        for w in pairs.windows(2) {
            let ((l0, e0), (l1, e1)) = (w[0], w[1]);
            if l0 <= load && load <= l1 {
                return (e0 + (e1 - e0) * (load - l0) / (l1 - l0), None);
            }
        }
        (last.1, None)
    }

    pub fn to_json(&self) -> Value {
        json!({"motor_rated": self.motor_rated, "motor_eta": self.motor_eta.to_json(), "ctrl_eta": self.ctrl_eta,
               "hotel": self.hotel, "margin": self.margin, "electrical": self.electrical})
    }
}

/// The battery result at one speed.
#[derive(Clone, Debug)]
pub struct EnergyPoint {
    pub speed: f64,
    pub pb_kw: f64,
    pub motor_load_pct: Option<f64>,
    pub eta_motor: f64,
    pub p_draw_kw: f64,
    pub current_a: f64,
    pub c_rate: f64,
    pub endurance_h: f64,
    pub range_nm: f64,
    /// kWh/nm
    pub energy_per_nm: f64,
    pub notes: Vec<String>,
}

pub const COLUMNS: [&str; 10] = ["speed", "pb_kw", "motor_load_pct", "eta_motor", "p_draw_kw", "current_a", "c_rate",
                                  "endurance_h", "range_nm", "energy_per_nm"];

impl EnergyPoint {
    pub fn to_json(&self) -> Value {
        json!({"speed": self.speed, "pb_kw": self.pb_kw, "motor_load_pct": self.motor_load_pct,
               "eta_motor": self.eta_motor, "p_draw_kw": self.p_draw_kw, "current_a": self.current_a,
               "c_rate": self.c_rate, "endurance_h": self.endurance_h, "range_nm": self.range_nm,
               "energy_per_nm": self.energy_per_nm, "notes": self.notes})
    }
}

/// The speed of the smallest energy per nm.
#[derive(Clone, Debug, PartialEq)]
pub struct BestRange {
    pub speed_kn: f64,
    pub range_nm: f64,
    pub energy_per_nm: f64,
    pub from_fit: bool,
}

#[derive(Clone, Debug)]
pub struct EnergyResult {
    pub battery: Battery,
    pub drive: Drive,
    pub points: Vec<EnergyPoint>,
    pub best_range: Option<BestRange>,
    pub notes: Vec<String>,
}

impl EnergyResult {
    pub fn to_json(&self) -> Value {
        let best = self.best_range.as_ref().map(|b| json!({"speed_kn": b.speed_kn, "range_nm": b.range_nm,
            "energy_per_nm": b.energy_per_nm, "from_fit": b.from_fit}));
        json!({"battery": self.battery.to_json(), "drive": self.drive.to_json(),
               "points": self.points.iter().map(EnergyPoint::to_json).collect::<Vec<_>>(),
               "best_range": best, "notes": self.notes})
    }
}

/// The battery result at one speed (kn) and power (kW).
pub fn energy_point(speed: f64, pb_kw: f64, battery: &Battery, drive: &Drive) -> Result<EnergyPoint, InputError> {
    if !(speed > 0.0) {
        return Err(InputError { field: "speed", reason: "must be above 0".into() });
    }
    if !(pb_kw >= 0.0) {
        return Err(InputError { field: "pb_kw", reason: "must not be below 0".into() });
    }
    let mut notes = Vec::new();
    let (load, eta_m, p_dc) = if drive.electrical {
        (None, 1.0, pb_kw + drive.hotel)
    } else {
        let pbm = pb_kw * (1.0 + drive.margin / 100.0);
        let load = drive.motor_rated.map(|r| 100.0 * pbm / r);
        let (eta_m, note) = drive.eta_at(load);
        notes.extend(note);
        if let (Some(l), Some(r)) = (load, drive.motor_rated) {
            if l > 100.0 + 1e-9 {
                notes.push(format!("PB with margin {pbm:.4} kW is above the motor rated power {r:.4} kW"));
            }
        }
        (load, eta_m, pbm / (eta_m * drive.ctrl_eta) + drive.hotel)
    };
    let p_draw = p_dc / battery.eta_bus;
    let c = p_draw / battery.energy;
    if c > battery.c_rate + 1e-12 {
        notes.push(format!("above the battery's continuous discharge limit (C-rate {c:.2} > {:.2})", battery.c_rate));
    }
    let t = battery.endurance(p_draw);
    Ok(EnergyPoint { speed, pb_kw, motor_load_pct: load, eta_motor: eta_m, p_draw_kw: p_draw,
                     current_a: 1000.0 * p_draw / battery.voltage, c_rate: c, endurance_h: t, range_nm: t * speed,
                     energy_per_nm: p_draw / speed, notes })
}

fn best(points: &[EnergyPoint]) -> (Option<BestRange>, Option<String>) {
    if points.is_empty() {
        return (None, None);
    }
    let i = (0..points.len()).min_by(|&a, &b| points[a].energy_per_nm.total_cmp(&points[b].energy_per_nm)).unwrap();
    let p = &points[i];
    let row = BestRange { speed_kn: p.speed, range_nm: p.range_nm, energy_per_nm: p.energy_per_nm, from_fit: false };
    if i == 0 || i == points.len() - 1 {
        return (Some(row), Some("the best-range speed is at the end of the speed range: give a wider range".into()));
    }
    let (x0, y0) = (points[i - 1].speed, points[i - 1].energy_per_nm);
    let (x1, y1) = (p.speed, p.energy_per_nm);
    let (x2, y2) = (points[i + 1].speed, points[i + 1].energy_per_nm);
    let den = (x0 - x1) * (x0 - x2) * (x1 - x2);
    let a = (x2 * (y1 - y0) + x1 * (y0 - y2) + x0 * (y2 - y1)) / den;
    let b = (x2 * x2 * (y0 - y1) + x1 * x1 * (y2 - y0) + x0 * x0 * (y1 - y2)) / den;
    if !(a > 0.0) {
        return (Some(row), None);
    }
    let xv = -b / (2.0 * a);
    if !(x0 <= xv && xv <= x2) {
        return (Some(row), None);
    }
    let c = y0 - a * x0 * x0 - b * x0;
    let ev = a * xv * xv + b * xv + c;
    (Some(BestRange { speed_kn: xv, range_nm: p.range_nm * p.energy_per_nm / ev, energy_per_nm: ev, from_fit: true }), None)
}

/// The battery result at each (speed kn, power kW) row. Rows with no power are skipped; the
/// result is sorted by speed.
pub fn battery_range(rows: &[(f64, Option<f64>)], battery: &Battery, drive: &Drive) -> Result<EnergyResult, InputError> {
    drive.check()?;
    let mut points = Vec::new();
    for &(v, pb) in rows {
        if let Some(pb) = pb.filter(|_| v > 0.0) {
            points.push(energy_point(v, pb, battery, drive)?);
        }
    }
    if points.is_empty() {
        return Err(InputError { field: "speed", reason: "no speed with a power".into() });
    }
    points.sort_by(|a, b| a.speed.total_cmp(&b.speed));
    let mut notes = Vec::new();
    let (best_range, note) = best(&points);
    notes.extend(note);
    if battery.chemistry == "lead" && battery.dod > 50.0 + 1e-9 {
        notes.push("lead-acid at DoD above 50 % has a short cycle life".into());
    }
    Ok(EnergyResult { battery: battery.clone(), drive: drive.clone(), points, best_range, notes })
}

// -- battery sizing (EL3) -----------------------------------------------------------------------

/// The battery for a target range at one speed (as Python `Sizing`).
#[derive(Clone, Debug)]
pub struct Sizing {
    pub speed: f64,
    pub target_range_nm: f64,
    pub pb_kw: f64,
    pub p_draw_kw: f64,
    pub energy_kwh: f64,
    pub mass_kg: f64,
    pub volume_l: f64,
    pub specific_energy: f64,
    pub energy_density: f64,
    pub endurance_h: f64,
    pub range_nm: f64,
    pub c_rate_sets_size: bool,
    pub notes: Vec<String>,
}

impl Sizing {
    pub fn to_json(&self) -> Value {
        json!({"speed": self.speed, "target_range_nm": self.target_range_nm, "pb_kw": self.pb_kw,
               "p_draw_kw": self.p_draw_kw, "energy_kwh": self.energy_kwh, "mass_kg": self.mass_kg,
               "volume_l": self.volume_l, "specific_energy": self.specific_energy,
               "energy_density": self.energy_density, "endurance_h": self.endurance_h, "range_nm": self.range_nm,
               "c_rate_sets_size": self.c_rate_sets_size, "notes": self.notes})
    }
}

/// The nominal battery energy that gives `target_range_nm` at `speed` (kn) and `pb_kw` (as Python
/// `size_battery`). `battery` gives the chemistry and the factors; its energy is not used.
pub fn size_battery(speed: f64, pb_kw: f64, target_range_nm: f64, battery: &Battery, drive: &Drive,
                    specific_energy: Option<f64>, energy_density: Option<f64>) -> Result<Sizing, InputError> {
    if !(target_range_nm > 0.0) {
        return Err(InputError { field: "target_range", reason: "must be above 0".into() });
    }
    let pre = preset(&battery.chemistry).expect("chemistry");
    let se = specific_energy.unwrap_or(pre.specific_energy);
    let ed = energy_density.unwrap_or(pre.energy_density);
    if !(se > 0.0 && ed > 0.0) {
        return Err(InputError { field: "specific_energy", reason: "specific energy and energy density must be above 0".into() });
    }
    let p = energy_point(speed, pb_kw, battery, drive)?.p_draw_kw;
    let t = target_range_nm / speed;
    let (f, h, k) = (battery.usable_fraction(), battery.rated_hours, battery.peukert);
    let mut energy = if t >= f * h { t * p / f } else { (t / (f * h)).powf(1.0 / k) * p * h };
    let mut notes = Vec::new();
    let c_set = p / energy > battery.c_rate + 1e-12;
    if c_set {
        energy = p / battery.c_rate;
        notes.push(format!("the C-rate limit ({}/h) sets the battery size: the range is more than the target", battery.c_rate));
    }
    let sized = Battery { energy, ..battery.clone() };
    let pt = energy_point(speed, pb_kw, &sized, drive)?;
    notes.extend(pt.notes.iter().cloned());
    Ok(Sizing { speed, target_range_nm, pb_kw, p_draw_kw: p, energy_kwh: energy, mass_kg: 1000.0 * energy / se,
                volume_l: 1000.0 * energy / ed, specific_energy: se, energy_density: ed, endurance_h: pt.endurance_h,
                range_nm: pt.range_nm, c_rate_sets_size: c_set, notes })
}

#[cfg(test)]
mod sizing_tests {
    use super::*;

    fn battery(chem: &str, c_rate: Option<f64>) -> Battery {
        Battery::new(&BatteryInput { energy: 1.0, voltage: Some(48.0), chemistry: Some(chem.into()), c_rate, ..Default::default() }).unwrap()
    }

    #[test]
    fn v13_round_trip() {
        let d = Drive { motor_eta: MotorEta::Constant(0.9), ctrl_eta: 0.95, hotel: 0.3, ..Default::default() };
        for (chem, target) in [("lfp", 20.0), ("nmc", 60.0), ("lead", 5.0), ("lead", 200.0)] {
            let s = size_battery(4.0, 2.0, target, &battery(chem, Some(20.0)), &d, None, None).unwrap();
            assert!(!s.c_rate_sets_size);
            assert!((s.range_nm - target).abs() < 1e-9 * target, "{chem} {target} {}", s.range_nm);
        }
    }

    #[test]
    fn sizing_matches_python() {
        let d = Drive { hotel: 0.2, ..Default::default() };
        let s = size_battery(5.0, 3.0, 30.0, &battery("lfp", None), &d, None, None).unwrap();
        assert!((s.energy_kwh - 30.733026314764157).abs() < 1e-9 * 30.7, "{}", s.energy_kwh);
        let s = size_battery(4.0, 2.0, 1.0, &battery("lead", None), &Drive::default(), Some(40.0), None).unwrap();
        assert!(s.c_rate_sets_size && s.range_nm > 1.0);
        assert!(size_battery(4.0, 2.0, 0.0, &battery("lfp", None), &Drive::default(), None, None).is_err());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64, rel: f64) -> bool {
        (a - b).abs() <= rel * b.abs().max(1e-300)
    }

    fn bat(energy: f64) -> BatteryInput {
        BatteryInput { energy, ..Default::default() }
    }

    #[test]
    fn v10_hand_calculation() {
        let b = Battery::new(&BatteryInput { voltage: Some(48.0), dod: Some(80.0), reserve: Some(0.0), peukert: Some(1.0),
                                             eta_bus: Some(1.0), ..bat(10.0) }).unwrap();
        let d = Drive { motor_eta: MotorEta::Constant(0.9), ctrl_eta: 0.95, hotel: 0.3, margin: 0.0, ..Drive::default() };
        let rows = [(1.0, Some(0.03)), (2.0, Some(0.2)), (4.0, Some(0.8))];
        let r = battery_range(&rows, &b, &d).unwrap();
        for (&(v, pb), q) in rows.iter().zip(&r.points) {
            let p = pb.unwrap() / (0.9 * 0.95) + 0.3;
            assert!(close(q.p_draw_kw, p, 1e-12));
            assert!(close(q.endurance_h, 8.0 / p, 1e-12));
            assert!(close(q.range_nm, 8.0 / p * v, 1e-12));
            assert!(close(q.current_a, 1000.0 * p / 48.0, 1e-12));
        }
        let best = r.best_range.unwrap();
        assert!(best.from_fit && best.speed_kn > 1.0 && best.speed_kn < 4.0);
        assert!(close(best.range_nm, 8.0 / best.energy_per_nm, 1e-12));
        // Same numbers as the Python test (python and rust must agree).
        assert!(close(best.speed_kn, 2.6468417, 1e-6), "{}", best.speed_kn);
    }

    #[test]
    fn presets_and_errors() {
        let b = Battery::new(&BatteryInput { chemistry: Some("NMC".into()), dod: Some(70.0), ..bat(5.0) }).unwrap();
        assert_eq!(b.dod, 70.0);
        assert_eq!(b.defaults, vec!["c_rate", "peukert", "rated_hours"]);
        assert!(Battery::new(&BatteryInput { chemistry: Some("nicd".into()), ..bat(5.0) }).is_err());
        assert!(Battery::new(&BatteryInput { soh: Some(40.0), ..bat(5.0) }).is_err());
    }

    #[test]
    fn lead_acid_peukert() {
        let b = Battery::new(&BatteryInput { voltage: Some(12.0), chemistry: Some("lead".into()), dod: Some(100.0),
                                             reserve: Some(0.0), ..bat(1.2) }).unwrap();
        assert!(close(b.endurance(0.06), 20.0, 1e-12));
        assert!(close(b.endurance(0.03), 40.0, 1e-12));
        assert!(close(b.endurance(0.24), 20.0 * 0.25f64.powf(1.2), 1e-12));
    }

    #[test]
    fn efficiency_pairs() {
        let e = MotorEta::parse("100:0.92, 10:0.80, 50:0.92").unwrap();
        assert_eq!(e, MotorEta::Pairs(vec![(10.0, 0.8), (50.0, 0.92), (100.0, 0.92)]));
        let d = Drive { motor_rated: Some(10.0), motor_eta: e, ctrl_eta: 1.0, margin: 0.0, ..Drive::default() };
        assert!(close(d.eta_at(Some(30.0)).0, 0.86, 1e-12));
        assert!(d.eta_at(Some(5.0)).1.unwrap().contains("below load 10"));
        assert!(d.eta_at(Some(120.0)).1.unwrap().contains("above load 100"));
        let no_rating = Drive { motor_eta: MotorEta::parse("10:0.8,50:0.9").unwrap(), ..Drive::default() };
        assert!(no_rating.check().is_err());
        assert!(MotorEta::parse("10:0.8, 10:0.9").is_err());
        assert!(MotorEta::parse("50:1.2").is_err());
        assert_eq!(MotorEta::parse(" 0.9 ").unwrap(), MotorEta::Constant(0.9));
    }

    #[test]
    fn notes_and_electrical() {
        let b = Battery::new(&BatteryInput { c_rate: Some(1.0), ..bat(1.0) }).unwrap();
        let d = Drive { motor_rated: Some(1.0), ..Drive::default() };
        let q = energy_point(5.0, 1.0, &b, &d).unwrap();
        assert!(q.notes.iter().any(|n| n.contains("motor rated power")));
        assert!(q.notes.iter().any(|n| n.contains("continuous discharge limit")));
        let b1 = Battery::new(&BatteryInput { eta_bus: Some(1.0), ..bat(1.0) }).unwrap();
        let e = Drive { electrical: true, hotel: 0.01, ..Drive::default() };
        let q = energy_point(2.0, 0.1, &b1, &e).unwrap();
        assert!(close(q.p_draw_kw, 0.11, 1e-12) && q.eta_motor == 1.0 && q.motor_load_pct.is_none());
    }

    #[test]
    fn best_range_end_and_hotel() {
        let b = Battery::new(&bat(1.0)).unwrap();
        let rows: Vec<_> = [1.0, 2.0, 3.0].iter().map(|&v: &f64| (v, Some(0.01 * v.powi(3)))).collect();
        let r = battery_range(&rows, &b, &Drive::default()).unwrap();
        assert!(!r.best_range.unwrap().from_fit && r.notes[0].contains("end of the speed range"));
        let rows: Vec<_> = (1..=200).map(|i| { let v = i as f64 / 20.0; (v, Some(0.02 * v.powi(3))) }).collect();
        let b5 = Battery::new(&bat(5.0)).unwrap();
        let lo = battery_range(&rows, &b5, &Drive { hotel: 0.02, ..Drive::default() }).unwrap().best_range.unwrap().speed_kn;
        let hi = battery_range(&rows, &b5, &Drive { hotel: 0.2, ..Drive::default() }).unwrap().best_range.unwrap().speed_kn;
        assert!(hi > lo);
        let a: f64 = 0.02 * 1.15 / (0.92 * 0.97);
        assert!(close(lo, (0.02 / (2.0 * a)).powf(1.0 / 3.0), 0.005));
    }
}
