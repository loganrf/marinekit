//! Triangle meshes of bodies (`model.mesh`), for the exporters (spec EX-01 to EX-09).
//!
//! `model.mesh` gives at most 16384 triangles for one body, and a call that fails stops the
//! run (docs/plugin-spike.md rule 8). So `fit` starts with a coarse mesh and makes the chord
//! tolerance smaller in steps that it predicts to be safe.

use std::collections::HashMap;

use serde_json::json;

use crate::PluginError;
use crate::frame::{Frame, V3, cross, dot, sub};
use crate::host;

/// The most triangles that `model.mesh` gives for one body.
pub const BUDGET: usize = 16384;

#[derive(Clone, Debug, Default)]
pub struct Mesh {
    pub p: Vec<V3>,
    pub t: Vec<[u32; 3]>,
}

/// The mesh of one body at a chord tolerance (mm), in model coordinates (mm).
pub fn read(body: &str, tolerance: f64) -> Result<Mesh, PluginError> {
    let r = host::call("model.mesh", json!({"body": body, "tolerance": tolerance}))?;
    let p = r["positions"].as_array().into_iter().flatten().map(host::v3).collect();
    let t = r["triangles"].as_array().into_iter().flatten()
        .map(|t| [t[0].as_u64().unwrap_or(0) as u32, t[1].as_u64().unwrap_or(0) as u32, t[2].as_u64().unwrap_or(0) as u32])
        .collect();
    Ok(Mesh { p, t })
}

/// The mesh of one body with a chord tolerance as near to `want` (mm) as the triangle budget
/// permits, and the tolerance used. `size` is the length of the body's box diagonal (mm).
pub fn fit(body: &str, want: f64, size: f64) -> Result<(Mesh, f64), PluginError> {
    let t0 = want.max(size / 1500.0);
    let m0 = read(body, t0)?;
    let n0 = m0.t.len().max(1) as f64;
    if t0 <= want || n0 >= 8000.0 {
        return Ok((m0, t0));
    }
    // Triangles grow approximately as 1 / tolerance. Aim at half of the budget.
    let t1 = want.max(t0 * (n0 / 8000.0).powf(1.0 / 1.15));
    let m1 = read(body, t1)?;
    let n1 = m1.t.len().max(1) as f64;
    if t1 <= want || n1 >= 9000.0 {
        return Ok((m1, t1));
    }
    // The measured growth, with a margin, for one more step to 3/4 of the budget.
    let e = ((n1 / n0).ln() / (t0 / t1).ln() * 1.15).max(1.1);
    let t2 = want.max(t1 * (n1 / 12000.0).powf(1.0 / e));
    if t2 >= t1 * 0.98 {
        return Ok((m1, t1));
    }
    Ok((read(body, t2)?, t2))
}

impl Mesh {
    /// Adds the triangles of another mesh.
    pub fn add(&mut self, other: &Mesh) {
        let k = self.p.len() as u32;
        self.p.extend_from_slice(&other.p);
        self.t.extend(other.t.iter().map(|t| [t[0] + k, t[1] + k, t[2] + k]));
    }

    /// The points moved to the ship frame and multiplied by `scale`.
    pub fn to_ship(&self, fr: &Frame, scale: f64) -> Mesh {
        let p = self.p.iter().map(|&q| { let s = fr.to_ship(q); [s[0] * scale, s[1] * scale, s[2] * scale] }).collect();
        Mesh { p, t: self.t.clone() }
    }

    pub fn scaled(&self, scale: f64) -> Mesh {
        Mesh { p: self.p.iter().map(|q| [q[0] * scale, q[1] * scale, q[2] * scale]).collect(), t: self.t.clone() }
    }

    fn tri(&self, t: &[u32; 3]) -> (V3, V3, V3) {
        (self.p[t[0] as usize], self.p[t[1] as usize], self.p[t[2] as usize])
    }

    /// The volume that the triangles close, positive when the normals point out.
    pub fn signed_volume(&self) -> f64 {
        self.t.iter().map(|t| { let (a, b, c) = self.tri(t); dot(a, cross(b, c)) }).sum::<f64>() / 6.0
    }

    pub fn area(&self) -> f64 {
        self.t.iter().map(|t| {
            let (a, b, c) = self.tri(t);
            let n = cross(sub(b, a), sub(c, a));
            dot(n, n).sqrt() / 2.0
        }).sum()
    }

    /// Turns each triangle over, when the normals point in.
    pub fn flip(&mut self) {
        for t in &mut self.t {
            t.swap(1, 2);
        }
    }

    /// The number of triangle edges that have no opposite edge. 0 for a closed mesh.
    /// Points at the same position count as one point.
    pub fn open_edges(&self) -> usize {
        let mut ids: HashMap<[u64; 3], u32> = HashMap::new();
        let id: Vec<u32> = self.p.iter().map(|q| {
            let key = [q[0].to_bits(), q[1].to_bits(), q[2].to_bits()];
            let n = ids.len() as u32;
            *ids.entry(key).or_insert(n)
        }).collect();
        let mut edges: HashMap<(u32, u32), i32> = HashMap::new();
        for t in &self.t {
            for k in 0..3 {
                let (a, b) = (id[t[k] as usize], id[t[(k + 1) % 3] as usize]);
                if a == b {
                    continue;
                }
                if a < b { *edges.entry((a, b)).or_insert(0) += 1 } else { *edges.entry((b, a)).or_insert(0) -= 1 }
            }
        }
        edges.values().filter(|&&v| v != 0).count()
    }

    /// The box of the points.
    pub fn bounds(&self) -> (V3, V3) {
        let mut lo = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        for q in &self.p {
            for k in 0..3 {
                lo[k] = lo[k].min(q[k]);
                hi[k] = hi[k].max(q[k]);
            }
        }
        (lo, hi)
    }

    /// A binary STL file. The header has 80 bytes; `title` is its start.
    pub fn stl(&self, title: &str) -> Vec<u8> {
        let mut out = Vec::with_capacity(84 + 50 * self.t.len());
        let mut head = [b' '; 80];
        // A binary STL must not start with "solid".
        let text = format!("binary STL: {title}");
        for (i, b) in text.bytes().filter(u8::is_ascii).take(80).enumerate() {
            head[i] = b;
        }
        out.extend_from_slice(&head);
        out.extend_from_slice(&(self.t.len() as u32).to_le_bytes());
        for t in &self.t {
            let (a, b, c) = self.tri(t);
            let n = cross(sub(b, a), sub(c, a));
            let l = dot(n, n).sqrt();
            let n = if l > 0.0 { [n[0] / l, n[1] / l, n[2] / l] } else { [0.0; 3] };
            for v in [n, a, b, c] {
                for x in v {
                    out.extend_from_slice(&(x as f32).to_le_bytes());
                }
            }
            out.extend_from_slice(&[0, 0]);
        }
        out
    }
}
