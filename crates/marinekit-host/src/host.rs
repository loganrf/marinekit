//! Calls to SolidCraft commands, with a count of host calls, and the model data that the
//! solvers use.

use std::cell::Cell;

use serde_json::{Value, json};

use crate::frame::V3;
use crate::{PluginError, commands};

thread_local! {
    static CALLS: Cell<u32> = const { Cell::new(0) };
}

pub fn reset_calls() {
    CALLS.with(|c| c.set(0));
}

pub fn calls() -> u32 {
    CALLS.with(|c| c.get())
}

/// Runs one SolidCraft command. In SolidCraft 0.62 a failed command fails the whole run, also
/// when the plugin handles the error (docs/plugin-spike.md rule 8), so there are no retries.
pub fn call(command: &str, args: Value) -> Result<Value, PluginError> {
    CALLS.with(|c| c.set(c.get() + 1));
    let reply = commands::run(command, &args.to_string())?;
    serde_json::from_str(&reply).map_err(|e| PluginError::Trap(format!("{command}: reply is not JSON: {e}")))
}

pub fn num(v: &Value) -> f64 {
    v.as_f64().unwrap_or(f64::NAN)
}

pub fn v3(v: &Value) -> V3 {
    [num(&v[0]), num(&v[1]), num(&v[2])]
}

/// A body as `inspect.measure` gives it.
#[derive(Clone, Debug)]
pub struct Body {
    pub name: String,
    pub volume: f64,
    pub area: f64,
    pub center: V3,
    pub lo: V3,
    pub hi: V3,
}

pub fn measure(names: &[String]) -> Result<Vec<Body>, PluginError> {
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let r = call("inspect.measure", json!({"bodies": names}))?;
    if let Some(missing) = r["unmeasured_bodies"].as_array().filter(|a| !a.is_empty()) {
        return Err(PluginError::Trap(format!("SolidCraft could not measure {missing:?}")));
    }
    Ok(r["bodies"].as_array().into_iter().flatten().map(|b| Body {
        name: b["name"].as_str().unwrap_or_default().to_string(),
        volume: num(&b["volume_mm3"]),
        area: num(&b["area_mm2"]),
        center: v3(&b["center_of_mass"]),
        lo: v3(&b["bbox"]["min"]),
        hi: v3(&b["bbox"]["max"]),
    }).collect())
}

/// A face as `model.faces` gives it.
#[derive(Clone, Debug)]
pub struct Face {
    pub area: f64,
    pub centroid: V3,
    pub normal: Option<V3>,
    pub point: Value,
}

pub fn faces(body: &str) -> Result<Vec<Face>, PluginError> {
    let r = call("model.faces", json!({"body": body}))?;
    Ok(r["faces"].as_array().into_iter().flatten().map(|f| Face {
        area: num(&f["area"]),
        centroid: v3(&f["centroid"]),
        normal: if f["surface_type"] == "plane" && f["plane_normal"].is_array() { Some(v3(&f["plane_normal"])) } else { None },
        point: f["point"].clone(),
    }).collect())
}

/// Splits a body by a plane. Returns the names of all pieces, the original name first.
pub fn split(body: &str, origin: V3, normal: V3) -> Result<Vec<String>, PluginError> {
    let r = call("solid.split_body", json!({"body": body, "plane": {"origin": origin, "normal": normal}}))?;
    let mut out = vec![body.to_string()];
    for b in r["created_bodies"].as_array().into_iter().flatten() {
        if let Some(n) = b.as_str() {
            if n != body {
                out.push(n.to_string());
            }
        }
    }
    Ok(out)
}

/// A new body: the planar face at `point` extruded along its outward normal.
pub fn extrude_face(body: &str, point: &Value, distance: f64, name: &str) -> Result<String, PluginError> {
    let r = call("solid.extrude", json!({"face": point, "face_body": body, "distance": distance,
                                         "operation": "new", "body_name": name}))?;
    Ok(r["created_bodies"][0].as_str().unwrap_or(name).to_string())
}

/// Mass (g), centre of mass (mm) and inertia tensor about it (g·mm², model axes) of bodies.
pub fn inertia(names: &[String]) -> Result<Vec<(f64, V3, [[f64; 3]; 3])>, PluginError> {
    let r = call("component.properties", json!({"component": 0, "descendants": true}))?;
    let all = r["bodies"].as_array().cloned().unwrap_or_default();
    names.iter().map(|n| {
        let b = all.iter().find(|b| b["name"] == n.as_str())
            .ok_or_else(|| PluginError::Trap(format!("no mass properties for {n}")))?;
        let i = &b["inertia_g_mm2"];
        let t = [v3(&i[0]), v3(&i[1]), v3(&i[2])];
        Ok((num(&b["mass_g"]), v3(&b["center_of_mass"]), t))
    }).collect()
}

pub fn checkpoint() -> Result<Value, PluginError> {
    Ok(call("edit.checkpoint", json!({}))?["checkpoint"].clone())
}

pub fn restore(cp: &Value, keep: bool) -> Result<(), PluginError> {
    call("edit.restore_checkpoint", json!({"checkpoint": cp, "keep": keep}))?;
    Ok(())
}

/// Drops a checkpoint without a change to the design. SolidCraft keeps only the last 16
/// checkpoints (0.62 and 0.68 both; the oldest goes first), so a checkpoint that is not used must be dropped:
/// otherwise an older checkpoint of the caller can be dropped.
pub fn forget(cp: &Value) -> Result<(), PluginError> {
    call("edit.restore_checkpoint", json!({"checkpoint": cp, "forget": true}))?;
    Ok(())
}

/// Runs an analysis that cuts the model and, when it fails, puts the model back as it was before
/// it. Without this, a failed search (for example a craft that is nearly awash) stops with the
/// hull cut, and the next analysis of the same run measures the cut pieces. On success the
/// analysis has already undone its own cuts, and the checkpoint is dropped (see `forget`).
pub fn guarded<T>(f: impl FnOnce() -> Result<T, PluginError>) -> Result<T, PluginError> {
    guard_with(checkpoint, |cp| restore(cp, false), forget, f)
}

/// `guarded` with the checkpoint calls given, for the tests.
fn guard_with<C, T>(save: impl FnOnce() -> Result<C, PluginError>, back: impl FnOnce(&C) -> Result<(), PluginError>,
                    drop: impl FnOnce(&C) -> Result<(), PluginError>,
                    f: impl FnOnce() -> Result<T, PluginError>) -> Result<T, PluginError> {
    let cp = save()?;
    let r = f();
    if r.is_err() {
        back(&cp)?;
    } else {
        drop(&cp)?;
    }
    r
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    /// A model of the design: the bodies, and the checkpoints as copies of them.
    #[derive(Default)]
    struct Model {
        bodies: RefCell<Vec<String>>,
        restores: RefCell<u32>,
        forgotten: RefCell<u32>,
    }

    impl Model {
        fn save(&self) -> Result<Vec<String>, PluginError> {
            Ok(self.bodies.borrow().clone())
        }
        fn back(&self, cp: &[String]) -> Result<(), PluginError> {
            *self.bodies.borrow_mut() = cp.to_vec();
            *self.restores.borrow_mut() += 1;
            Ok(())
        }
        fn forget(&self, _cp: &[String]) -> Result<(), PluginError> {
            *self.forgotten.borrow_mut() += 1;
            Ok(())
        }
        /// A cut search that cuts the hull and then fails, as near awash (Subshape UW-89).
        fn failed_search(&self) -> Result<f64, PluginError> {
            self.bodies.borrow_mut().retain(|b| b != "Hull");
            self.bodies.borrow_mut().extend(["Hull (1)".to_string(), "Hull (2)".to_string()]);
            Err(PluginError::Trap("no draft after 60 cuts".into()))
        }
    }

    fn model() -> Model {
        Model { bodies: RefCell::new(vec!["Hull".into(), "Drop weight".into()]), ..Default::default() }
    }

    #[test]
    fn a_failed_analysis_leaves_no_cut() {
        let m = model();
        let r = guard_with(|| m.save(), |cp| m.back(cp), |cp| m.forget(cp), || m.failed_search());
        assert!(matches!(r, Err(PluginError::Trap(_))));
        assert_eq!(*m.bodies.borrow(), ["Hull", "Drop weight"]);
        assert_eq!(*m.restores.borrow(), 1);
        assert_eq!(*m.forgotten.borrow(), 0);
        // Without the guard the next analysis would see the cut pieces.
        let m = model();
        assert!(m.failed_search().is_err());
        assert!(!m.bodies.borrow().contains(&"Hull".to_string()));
    }

    #[test]
    fn a_good_analysis_is_not_restored() {
        let m = model();
        let r = guard_with(|| m.save(), |cp| m.back(cp), |cp| m.forget(cp), || Ok(2.5));
        assert_eq!(r.unwrap(), 2.5);
        assert_eq!(*m.restores.borrow(), 0);
        // Its checkpoint is dropped, so that it does not push out an older one of the caller.
        assert_eq!(*m.forgotten.borrow(), 1);
    }
}
