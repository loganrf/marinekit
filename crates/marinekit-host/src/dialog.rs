//! The units of the entry dialogs (docs/dialogs.md).
//!
//! A number in m, t, m², kW or kWh in a dialog follows a unit choice of the same dialog: `length_unit`
//! (m, cm, ft), `mass_unit` (t, kg, LT), `area_unit` (m², cm², ft²), `power_unit` (kW, W) or
//! `energy_unit` (kWh, Wh; it follows the power unit). `plugin/dialogs.py` writes these
//! fields into plugin.json, and the table `dialog_units.json` of the fields that follow each choice.
//!
//! - `update_fields` is the dialog hook: it gives each unit choice the units of the entry
//!   Drawing units as its default, and the inputs of the last run (kept by `remember`) as the
//!   defaults of the other fields. In Drawing units itself, it gives the settings of the design.
//! - `normalize` changes the numbers of a run back to m, t, m² and kW before the entry uses them.
//!   When a unit choice is not in the parameters, the numbers are already in m, t, m² and kW.
//!
//! Moved from Shipshape 0.5.0 in Shipshape 0.8.0. Each plugin gives its own `Dialogs`: its
//! table `dialog_units.json` and its lists of entries.

use serde_json::{Map, Value, json};

use crate::units::{FT, LONG_TON, Units};
use crate::{PluginError, invalid};

/// The dialogs of one plugin.
#[derive(Clone, Copy, Debug)]
pub struct Dialogs {
    /// The text of the plugin's `dialog_units.json`: for each entry, the number fields that
    /// follow each unit choice (`numbers`) and the text lists of lengths (`lists`).
    pub table: &'static str,
    /// The entries that remember their inputs, for the defaults of the next run.
    pub remember: &'static [&'static str],
    /// The entries that always change the design. Others keep the inputs only when the run shows
    /// a note or a drawing: a run with neither does not change the design (spec Q-01).
    pub edits: &'static [&'static str],
    /// The entry that sets the Drawing units of the design (its dialog shows the settings).
    pub units_entry: &'static str,
}

impl Dialogs {
    fn table(&self) -> Value {
        serde_json::from_str(self.table).expect("dialog_units.json is JSON")
    }
}

/// The factor from `unit` to the base unit of the choice `field`.
fn factor(field: &str, unit: &str) -> Option<f64> {
    match (field, unit) {
        ("length_unit", "m") | ("mass_unit", "t") | ("area_unit", "m²") | ("power_unit", "kW") | ("energy_unit", "kWh") => Some(1.0),
        ("length_unit", "ft") => Some(FT),
        ("length_unit", "cm") => Some(0.01),
        ("area_unit", "cm²") => Some(1e-4),
        ("power_unit", "W") | ("energy_unit", "Wh") => Some(1e-3),
        ("mass_unit", "kg") => Some(1e-3),
        ("mass_unit", "LT") => Some(LONG_TON),
        ("area_unit", "ft²") => Some(FT * FT),
        _ => None,
    }
}

/// The unit choices for the units of the drawings.
/// Energies (battery, EL1) follow the power unit: kW gives kWh, W gives Wh.
fn choices(u: Units) -> [(&'static str, &'static str); 5] {
    let area = match u.length { "ft" => "ft²", "cm" => "cm²", _ => "m²" };
    let w = u.power == "W";
    [("length_unit", u.length), ("mass_unit", u.mass), ("area_unit", area), ("power_unit", if w { "W" } else { "kW" }),
     ("energy_unit", if w { "Wh" } else { "kWh" })]
}

/// The settings of the entry Drawing units: the units, and if the dialogs remember the inputs.
/// The hook has a small budget, so it does not parse the whole plugin document (a baseline can
/// make it large): it finds the keys in the text.
fn settings() -> (Units, bool) {
    let Ok(reply) = crate::commands::run("storage.get", "{}") else { return (Units::default(), true) };
    let remember = !reply.contains("\"remember_inputs\":false");
    let Some(at) = reply.find("\"drawing_units\"") else { return (Units::default(), remember) };
    let rest = reply[at + "\"drawing_units\"".len()..].trim_start().strip_prefix(':').unwrap_or("").trim_start();
    let Some(close) = rest.starts_with('{').then(|| rest.find('}')).flatten() else { return (Units::default(), remember) };
    let units = serde_json::from_str::<Value>(&rest[..=close]).ok()
        .and_then(|v| Units::from_json(&v).ok())
        .unwrap_or_default();
    (units, remember)
}

/// Inputs that are never remembered: actions, and the unit choices (they follow Drawing units).
const FORGET: [&str; 6] = ["remove", "action", "mode", "data", "write_files", "write_report"];
const KEPT: &str = "inputs/";

/// Keeps the inputs `p` (in m, t, m² and kW) of a run of `entry` in the design, for the next dialog.
pub fn remember(d: &Dialogs, entry: &str, p: &Value, reply: &Value) -> Result<(), PluginError> {
    let shown = d.edits.contains(&entry) || p["note"].as_bool().unwrap_or(true)
        || reply.get("drawing").is_some_and(|d| !d.is_null());
    if !d.remember.contains(&entry) || !shown || !crate::store::load()?["remember_inputs"].as_bool().unwrap_or(true) {
        return Ok(());
    }
    let keep: Map<String, Value> = p.as_object().into_iter().flatten()
        .filter(|(k, v)| !FORGET.contains(&k.as_str()) && !k.ends_with("_unit") && !v.is_array() && !v.is_object() && !v.is_null())
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    crate::craft::plugin::storage::put_blob(&format!("{KEPT}{entry}.json"), Value::Object(keep).to_string().as_bytes(), false, false)?;
    Ok(())
}

/// The inputs of the last run of `entry` that the design keeps (none: an empty map).
fn remembered(entry: &str) -> Map<String, Value> {
    crate::craft::plugin::storage::get_blob(None, &format!("{KEPT}{entry}.json"), 0, 1 << 16).ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

/// The dialog hook: the default of each unit choice of `entry`, the inputs of its last run as
/// defaults, and a hint under each list.
pub fn update_fields(d: &Dialogs, entry: &str, values: &str) -> Result<String, PluginError> {
    let (units, remember) = settings();
    if entry == d.units_entry {
        // The dialog opens with the settings that the design has now.
        return Ok(json!({"length": {"default": units.length}, "mass": {"default": units.mass},
                         "small_length": {"default": units.small}, "power": {"default": units.power}, "remember_inputs": {"default": remember}}).to_string());
    }
    let t = d.table();
    let empty = json!({});
    let fields = t[entry].as_object().map_or(&empty, |_| &t[entry]);
    let values: Value = serde_json::from_str(values).unwrap_or(Value::Null);
    let mut out = Map::new();
    let numbers = fields["numbers"].as_object().cloned().unwrap_or_default();
    let lists: Vec<&str> = fields["lists"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    // The unit of each choice: the user's choice when it is not the base unit, else Drawing units.
    let unit = |choice: &str, drawing: &'static str| -> String {
        match values[choice].as_str().filter(|u| factor(choice, u).is_some_and(|k| k != 1.0)) {
            Some(u) => u.to_string(),
            None => drawing.to_string(),
        }
    };
    let mut used = Map::new();
    for (choice, drawing) in choices(units) {
        if numbers.contains_key(choice) || (choice == "length_unit" && !lists.is_empty()) {
            out.insert(choice.into(), json!({"default": drawing}));
            used.insert(choice.into(), json!(unit(choice, drawing)));
        }
    }
    if remember {
        for (k, v) in remembered(entry) {
            let mut v = v;
            for (choice, keys) in &numbers {
                if keys.as_array().is_some_and(|a| a.iter().any(|x| x == k.as_str())) {
                    let f = factor(choice, used[choice].as_str().unwrap_or_default()).unwrap_or(1.0);
                    if let Some(x) = v.as_f64() {
                        v = json!(round(x / f));
                    }
                }
            }
            if lists.contains(&k.as_str()) {
                let f = factor("length_unit", used["length_unit"].as_str().unwrap_or_default()).unwrap_or(1.0);
                if let Some(s) = v.as_str() {
                    v = json!(scale_list(s, 1.0 / f));
                }
            }
            out.entry(k).or_insert_with(|| json!({})).as_object_mut().expect("an object").insert("default".into(), v);
        }
    }
    let length = used.get("length_unit").and_then(Value::as_str).unwrap_or(units.length).to_string();
    for k in lists {
        let patch = out.entry(k.to_string()).or_insert_with(|| json!({}));
        patch["hint"] = json!(format!("Distances in {length}, with spaces between"));
    }
    Ok(Value::Object(out).to_string())
}

/// A number changed to another unit, without the noise of the change (10 significant digits).
fn round(x: f64) -> f64 {
    if x == 0.0 || !x.is_finite() {
        return x;
    }
    let k = 10f64.powi(9 - x.abs().log10().floor() as i32);
    (x * k).round() / k
}

/// Each number of a text list, multiplied by `k`. Words (`none`, `auto`) stay.
fn scale_list(text: &str, k: f64) -> String {
    text.split(|c: char| c.is_whitespace() || c == ',')
        .filter(|w| !w.is_empty())
        .map(|w| match w.parse::<f64>() {
            Ok(v) => format!("{}", v * k),
            Err(_) => w.to_string(),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The numbers of the run `p` of `entry` in m, t, m² and kW.
pub fn normalize(d: &Dialogs, entry: &str, p: &mut Value) -> Result<(), PluginError> {
    let t = d.table();
    let Some(fields) = t[entry].as_object() else { return Ok(()) };
    let unit_of = |p: &Value, choice: &str| -> Result<f64, PluginError> {
        match p[choice].as_str() {
            None | Some("") => Ok(1.0),
            Some(u) => factor(choice, u).ok_or_else(|| invalid(choice, format!("no unit `{u}`"))),
        }
    };
    for (choice, keys) in fields["numbers"].as_object().into_iter().flatten() {
        let k = unit_of(p, choice)?;
        if k == 1.0 {
            continue;
        }
        for key in keys.as_array().into_iter().flatten().filter_map(Value::as_str) {
            if let Some(v) = p[key].as_f64() {
                p[key] = json!(v * k);
            }
        }
    }
    let k = unit_of(p, "length_unit")?;
    if k != 1.0 {
        for key in fields["lists"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            if let Some(s) = p[key].as_str() {
                p[key] = json!(scale_list(s, k));
            }
        }
    }
    Ok(())
}
