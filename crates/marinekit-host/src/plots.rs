//! Result drawings that the plugins share: the stability of a condition (GZ curve, GZ table,
//! criteria) and the loading conditions. Each drawing has the charts and tables that the user
//! picks with the `draw_*` check boxes; the plugin gives the drawing name.
//!
//! Moved from Shipshape's `plots` in Shipshape 0.8.0. The GZ chart marks the largest GZ from the
//! check `2.2.3` of a criteria set (the IS Code angle of maximum GZ) when the set has it.

use serde_json::Value;

use crate::PluginError;

use crate::draw::{self, Art, CAP_SMALL, Rect, Series, chart, col, f, table};
use crate::units::{self, Q};

/// True when the check box `key` is on.
pub fn on(p: &Value, key: &str) -> bool {
    p[key].as_bool().unwrap_or(false)
}

/// The array `v`, or an empty one.
pub fn arr(v: &Value) -> Vec<Value> {
    v.as_array().cloned().unwrap_or_default()
}

/// `stab-gz`: the GZ curve, the GZ table and the criteria table.
pub fn stab(name: &str, p: &Value, out: &Value, hull: &str) -> Result<Option<Value>, PluginError> {
    let picks = [on(p, "draw_gz"), on(p, "draw_gz_table"), on(p, "draw_criteria") && out["assessment"].is_object()];
    let n = picks.iter().filter(|b| **b).count();
    if n == 0 {
        return Ok(None);
    }
    let (fl, c, a) = (&out["equilibrium"], &out["curve"], &out["assessment"]);
    let pts = arr(&c["points"]);
    let u = units::load()?;
    let kl = u.k(Q::Len);
    let mut art = Art::default();
    let mut slots = draw::panels(n).into_iter();
    if picks[0] {
        let r = slots.next().unwrap();
        let gz: Vec<[f64; 2]> = pts.iter().map(|q| [f(&q["heel"]), f(&q["gz"]) * kl]).collect();
        let heel_end = gz.last().map(|q| q[0]).unwrap_or(0.0);
        let gm = f(&fl["gmt"]) * kl;
        let mut series = vec![Series { label: String::new(), points: gz.clone(), kind: "visible", label_at: None }];
        // GM: the slope at 0°, drawn to 57.3° (1 rad).
        let gm_ok = gm.is_finite() && gm > 0.0;
        let ymax = gz.iter().map(|q| q[1]).fold(0.0, f64::max);
        let ymin = gz.iter().map(|q| q[1]).fold(0.0, f64::min);
        let rad_deg = 180.0 / std::f64::consts::PI;
        let gm_top = if gm_ok { gm * rad_deg.min(heel_end).to_radians() } else { 0.0 };
        let ytop = ymax.max(gm_top.min(ymax * 1.6));
        // The line stops at 1 rad, at the end of the curve, or at the top of the chart.
        let gm_end = if gm_ok { rad_deg.min(heel_end).min((ytop / gm).to_degrees()) } else { 0.0 };
        if gm_ok {
            series.push(Series { label: String::new(), points: vec![[0.0, 0.0], [gm_end, gm * gm_end.to_radians()]], kind: "hidden", label_at: None });
        }
        let map = chart(&mut art, r, "GZ curve (free trim)", "Heel (°)", &u.head("GZ", Q::Len), &series, Some((0.0, heel_end)), Some((ymin, ytop)));
        // The frame of the chart (as draw::chart): the labels stay inside it.
        let (frame_r, frame_t) = (r.x + r.w - 4.0, r.y + r.h - 8.0);
        // No "-0.000" for a GM of about 0.
        let gm_text = format!("GM {:.3} {}", if gm.abs() < 5e-4 { 0.0 } else { gm }, u.length);
        let o = map(0.0, 0.0);
        let q = map(gm_end, gm * gm_end.to_radians());
        if gm_ok && (q[0] - o[0]).hypot(q[1] - o[1]) >= 8.0 {
            // Above and to the left of the end of the line (the line and the curve are under
            // it), or to the right when the line stops at the top of the chart.
            if q[1] + 1.0 + CAP_SMALL > frame_t {
                art.text([q[0] + 1.5, q[1] - 1.0 - CAP_SMALL], &gm_text, CAP_SMALL, "left");
            } else {
                art.text([q[0] - 1.0, q[1] + 1.0], &gm_text, CAP_SMALL, "right");
            }
        } else if gm.is_finite() {
            // No room for the line (GM is about 0 or less): the value goes at the top left,
            // clear of the tick labels.
            art.text([o[0] + 2.0, frame_t - 2.0 - CAP_SMALL], &gm_text, CAP_SMALL, "left");
        }
        if let Some(phi) = c["flooding_angle"].as_f64() {
            let (b, t) = (map(phi, ymin), map(phi, ytop));
            art.line(&[b, t], "centre");
            art.text([t[0] + 1.0, t[1] - 3.0], &format!("φf {phi:.1}°"), CAP_SMALL, "left");
        }
        // The largest GZ, from the criteria when there are some.
        // No mark when the angle is not defined (no positive GZ).
        if let Some(k) = arr(&a["checks"]).iter().find(|k| k["id"] == "2.2.3" && k["value"].as_f64().is_some_and(f64::is_finite)) {
            let at = f(&k["value"]);
            let top = pts.iter().map(|q| f(&q["gz"]) * kl).fold(f64::NEG_INFINITY, f64::max);
            let m = map(at, top);
            art.line(&[[m[0], m[1] - 2.0], [m[0], m[1] + 2.0]], "visible");
            let text = if k["flag"] == "edge" { format!("max at {at:.1}° (last heel)") } else { format!("max at {at:.1}°") };
            let w = draw::text_width(text.chars().count(), CAP_SMALL);
            // Centred over the mark, else against it on the side away from the right of the frame;
            // under the mark when there is no room above it.
            let (x, anchor) = if m[0] + w / 2.0 > frame_r - 1.0 { (m[0] - 1.0, "right") } else { (m[0], "centre") };
            let y = if m[1] + 3.0 + CAP_SMALL > frame_t { m[1] - 3.0 - CAP_SMALL } else { m[1] + 3.0 };
            art.text([x, y], &text, CAP_SMALL, anchor);
        }
    }
    if picks[1] {
        let r = slots.next().unwrap();
        let c = |h: &str, k: &str| (u.head(h, Q::Len), u.col(&pts, k, Q::Len, 3));
        table(&mut art, r, "GZ curve", &[
            ("Heel (°)".to_string(), col(&pts, "heel", 1)), c("GZ", "gz"), c("Draft", "draft"), c("Trim", "trim"),
            c("LCB", "lcb"), c("TCB", "tcb"), c("VCB", "vcb"),
        ]);
    }
    if picks[2] {
        let r = slots.next().unwrap();
        let checks = arr(&a["checks"]);
        let txt = |k: &str| checks.iter().map(|x| x[k].as_str().unwrap_or_default().to_string()).collect::<Vec<_>>();
        let res: Vec<String> = checks.iter().map(crate::note::result).collect();
        let verdict = if a["passed"].as_bool() == Some(true) { "PASS" } else { "FAIL" };
        table(&mut art, r, &format!("{}: {verdict}", a["set_name"].as_str().unwrap_or_default()), &[
            ("Item".into(), txt("id")), ("Criterion".into(), txt("text")), ("Value".into(), col(&checks, "value", 3)),
            ("Limit".into(), col(&checks, "limit", 3)), ("Unit".into(), txt("unit")), ("Result".into(), res),
        ]);
        art.text([r.x, r.y + 2.0], a["note"].as_str().unwrap_or_default(), CAP_SMALL, "left");
    }
    // The first three warnings, in short, under the two lines of the title (the design note has
    // them in full).
    for (i, w) in arr(&out["warnings"]).iter().filter_map(|w| w.as_str()).take(3).enumerate() {
        let first = w.split(". ").next().unwrap_or(w).trim_end_matches('.');
        art.text([18.0, 274.0 - 3.2 * i as f64], &format!("Warning: {first}."), CAP_SMALL, "left");
    }
    let l = |v: &Value| u.with(f(v), Q::Len, 3);
    let mut title = format!("Stability: {hull}. Δ {}, KG {} (with free surface), LCG {}, TCG {}.",
                            u.with(f(&c["displacement"]), Q::Mass, 2), l(&c["kg"]), l(&c["lcg"]), l(&c["tcg"]));
    title.push_str(&format!("\nEquilibrium: T {}, T AP {}, T FP {}, heel {:.2}°, GMt {} {}.",
                            l(&fl["draft"]), l(&fl["draft_ap"]), l(&fl["draft_fp"]), f(&fl["heel"]), u.cell(&fl["gmt"], Q::Len, 3), u.length));
    draw::publish(name, &title, art).map(Some)
}

/// `loading-report`: a table of the conditions and, for the first one, a table of its weights.
pub fn loading(name: &str, p: &Value, out: &Value, hull: &str) -> Result<Option<Value>, PluginError> {
    if !on(p, "draw_table") {
        return Ok(None);
    }
    let conds = arr(&out["conditions"]);
    let u = units::load()?;
    let mut art = Art::default();
    let txt = |rows: &[Value], k: &str| rows.iter().map(|r| r[k].as_str().unwrap_or_default().to_string()).collect::<Vec<_>>();
    let c = |rows: &[Value], h: &str, k: &str, q: Q, dp: usize| (u.head(h, q), u.col(rows, k, q, dp));
    // The table of the conditions is at the top, and the table of the weights is under it.
    let top = Rect { x: 18.0, y: 145.0, w: 390.0, h: 120.0 };
    let used = table(&mut art, top, "Loading conditions", &[
        ("Condition".into(), txt(&conds, "name")), c(&conds, "Δ", "displacement", Q::Mass, 2), c(&conds, "LCG", "lcg", Q::Len, 3),
        c(&conds, "TCG", "tcg", Q::Len, 3), c(&conds, "KG", "kg", Q::Len, 3), c(&conds, "FSM", "fsm", Q::Moment, 2),
        c(&conds, "KG fluid", "kg_fluid", Q::Len, 3),
    ]);
    if let Some(first) = conds.first() {
        let lines = arr(&first["lines"]);
        let pct: Vec<String> = lines.iter().map(|l| l["percent"].as_f64().map(|v| format!("{v:.0}")).unwrap_or_default()).collect();
        let y = top.y + top.h - used - 6.0;
        table(&mut art, Rect { x: 18.0, y: 80.0, w: 390.0, h: (y - 80.0).max(40.0) }, &format!("Weights: {}", first["name"].as_str().unwrap_or_default()), &[
            ("Item or tank".into(), txt(&lines, "name")), ("Group".into(), txt(&lines, "group")), ("Fill (%)".into(), pct),
            c(&lines, "Mass", "mass", Q::Mass, 2), c(&lines, "LCG", "lcg", Q::Len, 3), c(&lines, "TCG", "tcg", Q::Len, 3),
            c(&lines, "VCG", "vcg", Q::Len, 3), c(&lines, "FSM", "fsm", Q::Moment, 2),
        ]);
    }
    let title = format!("Loading conditions: {hull}. Masses in {}, centres in {} in the ship frame. KG fluid = KG + FSM / Δ.", u.mass, u.length);
    draw::publish(name, &title, art).map(Some)
}
