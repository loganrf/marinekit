//! The units of the drawing reports. The entry `drawing-units` keeps them in the plugin's
//! document in the design (`drawing_units`), and each drawing reads them.
//!
//! The calculations stay in SI (m, t, mm, kN, kW). Only the numbers and the unit names on the
//! sheets change. The notes on the design stay in SI: their lengths stay in m, and their forces
//! and powers follow the power unit (kN and kW, or N and W).

use serde_json::{Value, json};

use crate::draw::cell;
use crate::{PluginError, invalid, store};

/// m in a foot, and t in a long ton (2240 lb).
pub const FT: f64 = 0.3048;
pub const LONG_TON: f64 = 1.016_046_908_8;

/// A quantity on a sheet.
#[derive(Clone, Copy, PartialEq)]
pub enum Q {
    /// Lengths, heights and centres (base: m).
    Len,
    /// Offsets, plate thicknesses and waterline names (base: mm).
    Small,
    /// Mass and displacement (base: t).
    Mass,
    Area,
    Volume,
    /// Mass times length: FSM (base: t·m).
    Moment,
    /// Mass per volume (base: t/m³).
    Density,
    /// Mass for each unit of immersion: TPC in t/cm, or TPI in mass/in with feet.
    Immersion,
    /// Moment to change trim: t·m/cm, or mass·ft/in with feet.
    Mct,
}

#[derive(Clone, Copy)]
pub struct Units {
    pub length: &'static str,
    pub mass: &'static str,
    pub small: &'static str,
    /// Forces and powers: "kW" (kN and kW), "W" (N and W), or "auto" (N and W for a small craft).
    pub power: &'static str,
}

impl Default for Units {
    fn default() -> Self {
        Units { length: "m", mass: "t", small: "mm", power: "auto" }
    }
}

/// cm is for small craft (USV, ROV and models): lengths, areas, volumes and moments in cm.
const LENGTHS: [&str; 3] = ["m", "cm", "ft"];
const POWERS: [&str; 3] = ["auto", "kW", "W"];
const MASSES: [&str; 3] = ["t", "kg", "LT"];
const SMALLS: [&str; 5] = ["mm", "cm", "m", "in", "ft"];

fn pick(v: &Value, key: &str, all: &[&'static str], default: &'static str) -> Result<&'static str, PluginError> {
    match v[key].as_str() {
        None | Some("") => Ok(default),
        Some(s) => all.iter().copied().find(|a| a.eq_ignore_ascii_case(s))
            .ok_or_else(|| invalid(key, format!("use one of {}", all.join(", ")))),
    }
}

impl Units {
    /// Units from a JSON object with `length`, `mass` and `small_length`. A missing key gives SI.
    pub fn from_json(v: &Value) -> Result<Units, PluginError> {
        Ok(Units {
            length: pick(v, "length", &LENGTHS, "m")?,
            mass: pick(v, "mass", &MASSES, "t")?,
            small: pick(v, "small_length", &SMALLS, "mm")?,
            power: pick(v, "power", &POWERS, "auto")?,
        })
    }

    pub fn to_json(self) -> Value {
        json!({"length": self.length, "mass": self.mass, "small_length": self.small, "power": self.power})
    }

    /// The factor on values in kN and kW, and the names of the force and power units. `small`
    /// is the choice of "auto": true for a small craft (for example, the largest force is below
    /// 1 kN), which gets N and W.
    pub fn force_power(self, small: bool) -> (f64, &'static str, &'static str) {
        match self.power {
            "W" => (1e3, "N", "W"),
            "kW" => (1.0, "kN", "kW"),
            _ if small => (1e3, "N", "W"),
            _ => (1.0, "kN", "kW"),
        }
    }

    fn imperial(self) -> bool {
        self.length == "ft"
    }

    /// Length units in a m, mass units in a t, small units in a mm.
    fn kl(self) -> f64 {
        match self.length { "ft" => 1.0 / FT, "cm" => 100.0, _ => 1.0 }
    }
    fn km(self) -> f64 {
        match self.mass { "kg" => 1000.0, "LT" => 1.0 / LONG_TON, _ => 1.0 }
    }
    fn ks(self) -> f64 {
        match self.small { "cm" => 0.1, "m" => 1e-3, "in" => 1.0 / 25.4, "ft" => 1e-3 / FT, _ => 1.0 }
    }

    /// The factor from the base unit of `q` to the unit on the sheet.
    pub fn k(self, q: Q) -> f64 {
        let (l, m) = (self.kl(), self.km());
        match q {
            Q::Len => l,
            Q::Small => self.ks(),
            Q::Mass => m,
            Q::Area => l * l,
            Q::Volume => l * l * l,
            Q::Moment => m * l,
            // In cm, a density stays per m³ (1025 kg/m³, not 0.001025 kg/cm³).
            Q::Density => if self.length == "cm" { m } else { m / (l * l * l) },
            // A cm is 1/2.54 in: the mass for 1 in is 2.54 times the mass for 1 cm.
            Q::Immersion => if self.imperial() { m * 2.54 } else { m },
            // With cm: the moment in mass·cm (100 times the value in mass·m).
            Q::Mct => if self.imperial() { m * l * 2.54 } else { m * l },
        }
    }

    /// The name of the unit of `q` on the sheet.
    pub fn name(self, q: Q) -> String {
        let (l, m) = (self.length, self.mass);
        match q {
            Q::Len => l.into(),
            Q::Small => self.small.into(),
            Q::Mass => m.into(),
            Q::Area => format!("{l}²"),
            Q::Volume => format!("{l}³"),
            Q::Moment => format!("{m}·{l}"),
            Q::Density => if self.length == "cm" { format!("{m}/m³") } else { format!("{m}/{l}³") },
            Q::Immersion => if self.imperial() { format!("{m}/in") } else { format!("{m}/cm") },
            Q::Mct => if self.imperial() { format!("{m}·ft/in") } else { format!("{m}·{l}/cm") },
        }
    }

    /// The decimal places for `q`, from the places `dp` in the base unit.
    pub fn dp(self, q: Q, dp: usize) -> usize {
        // A cm is 1/100 m: 2 decimal places less for each power of the length.
        let dp = match q {
            Q::Len | Q::Moment | Q::Mct if self.length == "cm" => dp.saturating_sub(2),
            Q::Area if self.length == "cm" => dp.saturating_sub(4),
            Q::Volume if self.length == "cm" => dp.saturating_sub(6),
            _ => dp,
        };
        match q {
            Q::Small => match self.small { "mm" => dp, "cm" => dp + 1, "in" => dp + 2, _ => dp + 3 },
            Q::Mass | Q::Moment | Q::Immersion | Q::Mct | Q::Density if self.mass == "kg" => dp.saturating_sub(3),
            // A density in mass/ft³ is about 35 times smaller than in mass/m³.
            Q::Density if self.imperial() => dp + 1,
            _ => dp,
        }
    }

    /// A column head with its unit: "LCB (m)".
    pub fn head(self, label: &str, q: Q) -> String {
        format!("{label} ({})", self.name(q))
    }

    /// A value of base unit in the unit of the sheet, as a number.
    pub fn num(self, v: f64, q: Q) -> f64 {
        v * self.k(q)
    }

    /// A value of base unit as text, without the unit name.
    pub fn val(self, v: f64, q: Q, dp: usize) -> String {
        cell(&json!(v * self.k(q)), self.dp(q, dp))
    }

    /// A value of base unit as text, with the unit name: "1.200 m".
    pub fn with(self, v: f64, q: Q, dp: usize) -> String {
        format!("{} {}", self.val(v, q, dp), self.name(q))
    }

    /// A JSON value of base unit as text (a dash when it is not a number).
    pub fn cell(self, v: &Value, q: Q, dp: usize) -> String {
        match v.as_f64() {
            Some(x) => self.val(x, q, dp),
            None => cell(v, dp),
        }
    }

    /// A column of a table: the key of each row, in the unit of the sheet. The decimal places
    /// are at least `dp` (in the base unit), and enough to show the largest value of the column
    /// with 3 significant figures: on a small craft, Δ in t or MCT in t·m/cm is a small number
    /// and a fixed format shows only zeros.
    pub fn col(self, rows: &[Value], key: &str, q: Q, dp: usize) -> Vec<String> {
        let d = col_dp(rows.iter().filter_map(|r| r[key].as_f64()).map(|v| v * self.k(q)), self.dp(q, dp));
        rows.iter().map(|r| match r[key].as_f64() {
            Some(x) => cell(&json!(x * self.k(q)), d),
            None => cell(&r[key], d),
        }).collect()
    }

    /// As `with`, with enough decimal places to show 3 significant figures.
    pub fn with_sig(self, v: f64, q: Q, dp: usize) -> String {
        let x = v * self.k(q);
        format!("{} {}", cell(&json!(x), sig_dp(x.abs(), self.dp(q, dp))), self.name(q))
    }
}

/// The decimal places for a column of values: at least `dp`, enough to show the largest value
/// with 3 significant figures and the smallest value that is not 0 with 2, at most `MAX_DP`.
pub fn col_dp(values: impl Iterator<Item = f64>, dp: usize) -> usize {
    let (lo, hi) = values.map(f64::abs).filter(|v| v.is_finite() && *v > 0.0)
        .fold((f64::INFINITY, 0.0f64), |a, v| (a.0.min(v), a.1.max(v)));
    // 2 figures for the smallest: as 3 figures for a value 10 times larger.
    sig_dp(hi, dp).max(if lo.is_finite() { sig_dp(lo * 10.0, dp) } else { dp })
}

/// The most decimal places that `sig_dp` gives.
pub const MAX_DP: usize = 6;

/// The decimal places to show `v` (not below 0) with 3 significant figures, at least `dp`, at
/// most `MAX_DP`. A value of 0 (or not a number) keeps `dp`.
pub fn sig_dp(v: f64, dp: usize) -> usize {
    if !(v.is_finite() && v > 0.0) {
        return dp;
    }
    let need = 2 - v.log10().floor() as i64;
    dp.max(need.clamp(0, MAX_DP as i64) as usize).min(MAX_DP.max(dp))
}

/// The units in the design (SI if there are none).
pub fn load() -> Result<Units, PluginError> {
    Units::from_json(&store::load()?["drawing_units"])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_values_keep_three_figures() {
        assert_eq!(sig_dp(0.025, 2), 4);
        assert_eq!(sig_dp(5.43, 2), 2);
        assert_eq!(sig_dp(1234.0, 2), 2);
        assert_eq!(sig_dp(0.0, 3), 3);
        assert_eq!(sig_dp(1e-12, 2), MAX_DP);
        let u = Units::default();
        // The drone hull: Δ 0.025 t and MCT 0.0008 t·m/cm gave 0.03 and 0.000.
        let rows = vec![json!({"d": 0.0005, "mct": 0.0}), json!({"d": 0.025, "mct": 0.0008})];
        assert_eq!(u.col(&rows, "d", Q::Mass, 2), ["0.00050", "0.02500"]);
        // BMl: a large value at a shallow draft does not hide the small ones.
        assert_eq!(col_dp([210.0, 0.21, 0.06].into_iter(), 2), 3);
        assert_eq!(u.col(&rows, "mct", Q::Mct, 3), ["0.000000", "0.000800"]);
        // kg: TPC 0.51 and 2.26 kg/cm were 1 and 2 (no decimals).
        let kg = Units { mass: "kg", ..u };
        assert_eq!(kg.col(&[json!({"t": 0.000513}), json!({"t": 0.00226})], "t", Q::Immersion, 3), ["0.51", "2.26"]);
        assert_eq!(kg.with_sig(0.025, Q::Mass, 0), "25.0 kg");
    }

    #[test]
    fn cm_and_watts() {
        let u = Units::from_json(&json!({"length": "cm", "mass": "kg", "power": "W"})).unwrap();
        assert_eq!(u.with(0.2, Q::Len, 3), "20.0 cm");
        assert_eq!(u.name(Q::Area), "cm²");
        assert_eq!(u.val(0.0244, Q::Volume, 3), "24400");
        assert_eq!(u.name(Q::Density), "kg/m³");
        assert_eq!(u.val(1.025, Q::Density, 3), "1025");
        assert_eq!(u.name(Q::Immersion), "kg/cm");
        assert_eq!(u.name(Q::Moment), "kg·cm");
        assert_eq!(u.name(Q::Mct), "kg·cm/cm");
        assert!((u.num(0.000021, Q::Mct) - 2.1).abs() < 1e-9);
        assert_eq!(u.force_power(false), (1e3, "N", "W"));
        let kw = Units { power: "kW", ..u };
        assert_eq!(kw.force_power(true), (1.0, "kN", "kW"));
        let auto = Units::default();
        assert_eq!(auto.force_power(true), (1e3, "N", "W"));
        assert_eq!(auto.force_power(false), (1.0, "kN", "kW"));
        assert_eq!(auto.to_json()["power"], "auto");
        assert!(Units::from_json(&json!({"power": "hp"})).is_err());
    }
}
