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
