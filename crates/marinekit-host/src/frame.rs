//! The ship frame and its map to the model axes (as `shipshape.frame.AxisMap`).
//!
//! Ship frame: x forward from the aft perpendicular (AP), y to port, z up from the baseline.
//! SolidCraft lengths are in mm, so the map works in mm.

use serde_json::Value;

pub type V3 = [f64; 3];

pub fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

pub fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub fn scale(a: V3, s: f64) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}

/// A model axis from its name: "+X", "-X", "+Y", "-Y", "+Z" or "-Z".
pub fn axis(name: &str) -> Option<V3> {
    let v = match name.trim().to_ascii_uppercase().as_str() {
        "+X" | "X" => [1.0, 0.0, 0.0],
        "-X" => [-1.0, 0.0, 0.0],
        "+Y" | "Y" => [0.0, 1.0, 0.0],
        "-Y" => [0.0, -1.0, 0.0],
        "+Z" | "Z" => [0.0, 0.0, 1.0],
        "-Z" => [0.0, 0.0, -1.0],
        _ => return None,
    };
    Some(v)
}

/// Where the ship frame sits in the model. `origin` is the model point (mm) of AP, the
/// centreplane and the baseline. Port follows from the right-hand rule: port = up x forward.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub origin: V3,
    pub fwd: V3,
    pub port: V3,
    pub up: V3,
}

impl Frame {
    pub fn new(origin: V3, fwd: V3, up: V3) -> Result<Frame, String> {
        if dot(fwd, up).abs() > 1e-9 {
            return Err("forward and up must be at right angles".into());
        }
        Ok(Frame { origin, fwd, port: cross(up, fwd), up })
    }

    /// A ship-frame point (mm) in model coordinates (mm).
    pub fn to_model(&self, p: V3) -> V3 {
        let mut out = self.origin;
        for k in 0..3 {
            out[k] += self.fwd[k] * p[0] + self.port[k] * p[1] + self.up[k] * p[2];
        }
        out
    }

    /// A model point (mm) in the ship frame (mm).
    pub fn to_ship(&self, p: V3) -> V3 {
        let d = sub(p, self.origin);
        [dot(d, self.fwd), dot(d, self.port), dot(d, self.up)]
    }

    /// A model direction in the ship frame.
    pub fn dir_to_ship(&self, v: V3) -> V3 {
        [dot(v, self.fwd), dot(v, self.port), dot(v, self.up)]
    }

    /// A second-order tensor (inertia, covariance) from model axes to ship axes: Rᵀ T R.
    pub fn tensor_to_ship(&self, t: [[f64; 3]; 3]) -> [[f64; 3]; 3] {
        let r = [self.fwd, self.port, self.up]; // rows: the ship axes in model coordinates
        let mut out = [[0.0; 3]; 3];
        for i in 0..3 {
            for j in 0..3 {
                let mut s = 0.0;
                for a in 0..3 {
                    for b in 0..3 {
                        s += r[i][a] * t[a][b] * r[j][b];
                    }
                }
                out[i][j] = s;
            }
        }
        out
    }

    /// The range of a model bounding box along a ship axis (0 x, 1 y, 2 z): exact when the
    /// ship axes are model axes.
    pub fn extent(&self, lo: V3, hi: V3, k: usize) -> (f64, f64) {
        let mut out = (f64::INFINITY, f64::NEG_INFINITY);
        for x in [lo[0], hi[0]] {
            for y in [lo[1], hi[1]] {
                for z in [lo[2], hi[2]] {
                    let v = self.to_ship([x, y, z])[k];
                    out = (out.0.min(v), out.1.max(v));
                }
            }
        }
        out
    }

    pub fn to_json(&self) -> Value {
        serde_json::json!({"origin": self.origin, "forward": self.fwd, "up": self.up})
    }
}
