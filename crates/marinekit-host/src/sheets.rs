//! Drawing sheets that the plugins share: the tank calibration tables (WT-05, EX-11). The plugin
//! gives the drawing name.
//!
//! Moved from Shipshape's `sheets` in Shipshape 0.8.0. The lines plan and the arrangement stay
//! in Shipshape.

use serde_json::{Value, json};

use crate::PluginError;
use crate::draw::{self, Art, CAP, Rect, cell, col};
use crate::units::{self, Q};

/// The places of the tank tables on A3 sheets, as many as fit on a sheet. There are two columns:
/// the left one (full height) and the right one (above the title block). Each table goes in the
/// column with the larger part of its height free, so that the two columns fill equally. A sheet
/// with 3 tables or less uses the panels of `draw::panels`, so that the tables are larger.
fn tank_places(tanks: &[Value]) -> Vec<Vec<Rect>> {
    let columns = [Rect { x: 18.0, y: 14.0, w: 200.0, h: 251.0 }, Rect { x: 226.0, y: 80.0, w: 182.0, h: 185.0 }];
    let mut sheets: Vec<Vec<Rect>> = vec![Vec::new()];
    let mut used = [0.0f64; 2];
    for t in tanks {
        let rows = t["rows"].as_array().map_or(0, Vec::len);
        // The height at 2.5 mm, but not more than a full column (a long table shows every n-th row).
        let need = (draw::table_height(rows, 2.5) + 4.0).min(columns[1].h);
        let free = |c: usize, used: &[f64; 2]| (columns[c].h - used[c]) / columns[c].h;
        let pick = |used: &[f64; 2]| [0, 1].into_iter().filter(|c| used[*c] + need <= columns[*c].h)
            .max_by(|a, b| free(*a, used).total_cmp(&free(*b, used)));
        let c = match pick(&used) {
            Some(c) => c,
            None => {
                sheets.push(Vec::new());
                used = [0.0; 2];
                0
            }
        };
        let col = columns[c];
        sheets.last_mut().unwrap().push(Rect { x: col.x, y: col.y + col.h - used[c] - need, w: col.w, h: need });
        used[c] += need;
    }
    sheets.into_iter().filter(|s| !s.is_empty())
        .map(|s| if s.len() <= 3 { draw::panels(s.len()) } else { s })
        .collect()
}

/// `tank-table`: the calibration table of each tank, as many tables on an A3 sheet as fit.
pub fn tank_tables(name: &str, tanks: &[Value], hull: &str) -> Result<Value, PluginError> {
    let u = units::load()?;
    let (dr, first) = draw::start(name)?;
    let mut sheets = Vec::new();
    let mut rest = tanks;
    for (i, places) in tank_places(tanks).into_iter().enumerate() {
        let (group, next) = rest.split_at(places.len().min(rest.len()));
        rest = next;
        let sheet = if i == 0 { first.clone() } else { draw::add_sheet(&format!("Tanks {}", i + 1))? };
        let mut art = Art::default();
        // All the tables on a sheet have the same text height.
        let tables: Vec<(Rect, String, Vec<(String, Vec<String>)>)> = group.iter().zip(places).map(|(t, r)| {
            let rows = t["rows"].as_array().cloned().unwrap_or_default();
            let c = |h: &str, key: &str, q: Q| (u.head(h, q), u.col(&rows, key, q, 3));
            (r, format!(
                "Tank {}: capacity {} {}, content {} {}", t["name"].as_str().unwrap_or_default(), u.cell(&t["capacity"], Q::Volume, 3), u.name(Q::Volume),
                u.cell(&t["density"], Q::Density, 3), u.name(Q::Density)),
             vec![c("Sounding", "sounding", Q::Len), c("Ullage", "ullage", Q::Len), c("Volume", "volume", Q::Volume),
                  ("Fill (%)".to_string(), col(&rows, "percent", 1)),
                  c("Mass", "mass", Q::Mass), c("LCG", "lcg", Q::Len), c("TCG", "tcg", Q::Len), c("VCG", "vcg", Q::Len), c("FSM", "fsm", Q::Moment)])
        }).collect();
        let cap = tables.iter().map(|(r, _, cols)| draw::table_cap(*r, cols, 3.5)).fold(f64::INFINITY, f64::min);
        for (r, title, cols) in &tables {
            draw::table_up_to(&mut art, *r, title, cols, cap);
        }
        art.text([18.0, 297.0 - 16.0], &format!(
            "Tank calibration tables: {hull}. Sounding from the lowest point of the tank; ullage from its highest point. Centres in {} in the ship frame.", u.length), CAP, "left");
        draw::place(&if i == 0 { name.to_string() } else { format!("{name} sheet {}", i + 1) }, &sheet, art)?;
        sheets.push(sheet);
    }
    Ok(json!({"drawing": dr, "sheets": sheets, "name": name}))
}

/// The tank tables as text for the note. A note holds a limited number of characters: if all
/// the rows do not fit, each table shows every 2nd, 3rd, ... row (and always the last row).
pub fn tank_text(title: &str, tanks: &[Value]) -> String {
    let most = tanks.iter().map(|t| t["rows"].as_array().map_or(0, Vec::len)).max().unwrap_or(0).max(2);
    let mut text = String::new();
    for every in 1..most {
        text = tank_text_every(title, tanks, every);
        if text.chars().count() <= crate::note::ROOM {
            break;
        }
    }
    text
}

fn tank_text_every(title: &str, tanks: &[Value], every: usize) -> String {
    let mut t = format!("{title}\n");
    if every > 1 {
        t.push_str(&format!("The note shows one row of each {every}. The drawing and a table of one tank have all the rows.\n"));
    }
    for tank in tanks {
        t.push_str(&format!("Tank {}: capacity {} m³, content {} t/m³\n", tank["name"].as_str().unwrap_or_default(),
                            cell(&tank["capacity"], 3), cell(&tank["density"], 3)));
        t.push_str("Sound. (m)  Ullage (m)  Vol. (m³)  Fill (%)  Mass (t)  LCG (m)  TCG (m)  VCG (m)  FSM (t·m)\n");
        let rows: Vec<&Value> = tank["rows"].as_array().into_iter().flatten().collect();
        for (i, r) in rows.iter().enumerate() {
            if i % every != 0 && i + 1 != rows.len() {
                continue;
            }
            t.push_str(&format!("{:>10}  {:>10}  {:>9}  {:>8}  {:>8}  {:>7}  {:>7}  {:>7}  {:>9}\n",
                                cell(&r["sounding"], 3), cell(&r["ullage"], 3), cell(&r["volume"], 3), cell(&r["percent"], 1),
                                cell(&r["mass"], 3), cell(&r["lcg"], 3), cell(&r["tcg"], 3), cell(&r["vcg"], 3), cell(&r["fsm"], 3)));
        }
    }
    t.trim_end().to_string()
}
