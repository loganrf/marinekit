//! Results drawings: charts and tables on one A3 sheet.
//!
//! The drawing is one drawing symbol on the sheet, in paper mm (docs/plugin-spike.md rule 12):
//! a sheet sketch needs the app's Drawing workspace, and a plugin cannot switch to it. Each
//! entry has a drawing of its own name; a new run replaces it.

use serde_json::{Value, json};

use std::cell::RefCell;

use crate::PluginError;
use crate::host::{call, num};

/// Text heights on the sheet (mm).
pub const CAP: f64 = 2.5;
pub const CAP_SMALL: f64 = 2.0;
/// The A3 landscape sheet (mm).
const SHEET: [f64; 2] = [420.0, 297.0];

/// The pieces of a drawing symbol, in paper mm: lines and texts.
#[derive(Default)]
pub struct Art {
    pub pieces: Vec<Value>,
    texts: usize,
}

impl Art {
    /// A polyline. `kind`: visible, thin, hidden or centre. Zero-length segments and points
    /// that are not finite are left out.
    pub fn line(&mut self, pts: &[[f64; 2]], kind: &str) {
        let path: Vec<Value> = pts.windows(2)
            .filter(|w| w.iter().all(|p| p[0].is_finite() && p[1].is_finite()))
            .filter(|w| (w[0][0] - w[1][0]).abs() > 1e-6 || (w[0][1] - w[1][1]).abs() > 1e-6)
            .map(|w| json!({"type": "line", "a": w[0], "b": w[1]}))
            .collect();
        if !path.is_empty() {
            self.pieces.push(json!({"stroke": {"path": path, "line": kind}}));
        }
    }

    /// A text, its lines split at "\n". `align`: left, centre or right of `at`.
    pub fn text(&mut self, at: [f64; 2], text: &str, cap: f64, align: &str) {
        self.texts += 1;
        self.pieces.push(json!({"text": {"at": at, "content": [{"text": text}], "cap_mm": cap, "align": align}}));
    }
}

/// A round step (1, 2 or 5 times a power of 10) near `x`.
pub fn nice_step(x: f64) -> f64 {
    if !(x > 0.0) {
        return 1.0;
    }
    let p = 10f64.powf(x.log10().floor());
    let m = x / p;
    p * if m < 1.5 { 1.0 } else if m < 3.5 { 2.0 } else if m < 7.5 { 5.0 } else { 10.0 }
}

/// An axis range with round ends and about `n` steps.
fn axis(lo: f64, hi: f64, n: f64) -> (f64, f64, f64) {
    let (lo, hi) = if (hi - lo).abs() < 1e-12 { (lo - 0.5 * lo.abs().max(1.0), hi + 0.5 * hi.abs().max(1.0)) } else { (lo, hi) };
    let step = nice_step((hi - lo) / n);
    ((lo / step + 1e-9).floor() * step, (hi / step - 1e-9).ceil() * step, step)
}

fn fmt_tick(v: f64, step: f64) -> String {
    let dp = if step >= 1.0 { 0 } else { (-step.log10()).ceil() as usize };
    let v = if v.abs() < step * 1e-6 { 0.0 } else { v };
    format!("{v:.dp$}")
}

/// A rectangle on the sheet (mm): x, y of the lower-left corner, width, height.
#[derive(Clone, Copy)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// One curve of a chart: a label at its last point, and its points (x, y) in data units.
pub struct Series {
    pub label: String,
    pub points: Vec<[f64; 2]>,
    pub kind: &'static str,
    /// Where the label goes, as a part of the way along the curve (0 to 1). None: at the end.
    pub label_at: Option<f64>,
}

/// A chart in `r`: a frame, a grid at round values, tick labels, the axis titles and the curves.
/// Returns a map from data to paper, for marks.
pub fn chart(art: &mut Art, r: Rect, title: &str, x_title: &str, y_title: &str, series: &[Series],
             x_range: Option<(f64, f64)>, y_range: Option<(f64, f64)>) -> impl Fn(f64, f64) -> [f64; 2] + use<> {
    let all: Vec<[f64; 2]> = series.iter().flat_map(|s| s.points.iter().copied()).filter(|p| p[0].is_finite() && p[1].is_finite()).collect();
    let ext = |k: usize| all.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |a, p| (a.0.min(p[k]), a.1.max(p[k])));
    let (xl, xh) = x_range.unwrap_or_else(|| ext(0));
    let (yl, yh) = y_range.unwrap_or_else(|| ext(1));
    let (xl, xh) = if xl.is_finite() { (xl, xh) } else { (0.0, 1.0) };
    let (yl, yh) = if yl.is_finite() { (yl, yh) } else { (0.0, 1.0) };
    let (x0, x1, xs) = axis(xl, xh, 6.0);
    let (y0, y1, ys) = axis(yl.min(if y_range.is_none() && yl > 0.0 && yl < 0.3 * yh { 0.0 } else { yl }), yh, 5.0);
    // Room for the tick labels on the left and below, and for the title above.
    let p = Rect { x: r.x + 14.0, y: r.y + 12.0, w: r.w - 18.0, h: r.h - 20.0 };
    let map = move |x: f64, y: f64| [p.x + (x - x0) / (x1 - x0) * p.w, p.y + (y - y0) / (y1 - y0) * p.h];
    art.text([r.x, r.y + r.h - CAP], title, CAP, "left");
    art.line(&[[p.x, p.y], [p.x + p.w, p.y], [p.x + p.w, p.y + p.h], [p.x, p.y + p.h], [p.x, p.y]], "visible");
    let mut v = x0;
    while v <= x1 + xs * 1e-6 {
        let a = map(v, y0);
        if v > x0 + xs * 1e-6 && v < x1 - xs * 1e-6 {
            art.line(&[a, [a[0], p.y + p.h]], "thin");
        }
        art.text([a[0], p.y - 4.0], &fmt_tick(v, xs), CAP_SMALL, "centre");
        v += xs;
    }
    let mut v = y0;
    while v <= y1 + ys * 1e-6 {
        let a = map(x0, v);
        if v > y0 + ys * 1e-6 && v < y1 - ys * 1e-6 {
            art.line(&[a, [p.x + p.w, a[1]]], "thin");
        }
        art.text([p.x - 1.5, a[1] - CAP_SMALL / 2.0], &fmt_tick(v, ys), CAP_SMALL, "right");
        v += ys;
    }
    art.text([p.x + p.w / 2.0, p.y - 9.0], x_title, CAP_SMALL, "centre");
    art.text([p.x + 1.0, p.y + p.h + 1.5], y_title, CAP_SMALL, "left");
    let mut end_labels: Vec<([f64; 2], &str)> = Vec::new();
    for s in series {
        let pts: Vec<[f64; 2]> = s.points.iter().map(|q| map(q[0], q[1])).collect();
        art.line(&pts, s.kind);
        if pts.is_empty() || s.label.is_empty() {
            continue;
        }
        if s.label_at.is_none() {
            end_labels.push((*pts.last().unwrap(), &s.label));
            continue;
        }
        let at = match s.label_at {
            Some(t) if pts.len() >= 2 => {
                let u = t.clamp(0.0, 1.0) * (pts.len() - 1) as f64;
                let i = (u.floor() as usize).min(pts.len() - 2);
                let k = u - i as f64;
                [pts[i][0] + k * (pts[i + 1][0] - pts[i][0]), pts[i][1] + k * (pts[i + 1][1] - pts[i][1])]
            }
            _ => *pts.last().unwrap(),
        };
        art.text([at[0] + 1.0, at[1] - CAP_SMALL / 2.0], &s.label, CAP_SMALL, "left");
    }
    // Labels at the ends of the curves: spread so that they do not cover each other, with a
    // short leader when a label moves.
    end_labels.sort_by(|a, b| a.0[1].total_cmp(&b.0[1]));
    let want: Vec<f64> = end_labels.iter().map(|l| l.0[1]).collect();
    let ys = spread(&want, CAP_SMALL * 1.5);
    for ((p, label), y) in end_labels.iter().zip(&ys) {
        if (y - p[1]).abs() > 0.3 {
            art.line(&[*p, [p[0] + 3.0, *y]], "thin");
        }
        art.text([p[0] + 3.5, *y], label, CAP_SMALL, "left");
    }
    map
}

/// Callouts on a chart: a small diamond at each point (data units, through `map`) and its text
/// up and to the left, with a thin leader. Texts do not cover each other.
pub fn callouts(art: &mut Art, map: &dyn Fn(f64, f64) -> [f64; 2], marks: &[(String, f64, f64)]) {
    let mut labels = Labels::default();
    let d = 1.0;
    for (_, x, y) in marks {
        if x.is_finite() && y.is_finite() {
            let p = map(*x, *y);
            labels.keep([p[0] - d, p[1] - d, p[0] + d, p[1] + d]);
        }
    }
    for (text, x, y) in marks {
        if !(x.is_finite() && y.is_finite()) {
            continue;
        }
        let p = map(*x, *y);
        art.line(&[[p[0] - d, p[1]], [p[0], p[1] + d], [p[0] + d, p[1]], [p[0], p[1] - d], [p[0] - d, p[1]]], "visible");
        let at = [p[0] - 2.5, p[1] + 5.0];
        art.line(&[[p[0] - 0.7, p[1] + 0.7], [at[0] + 0.3, at[1] - CAP_SMALL * 0.5]], "thin");
        labels.put(art, [at[0] + 0.3, at[1] - CAP_SMALL * 0.5], at, text, CAP_SMALL, "right");
    }
}

/// Names placed on a view so that they do not overlap: each name goes at its point or, if that
/// place is taken, at the nearest free place above or below it, with a thin leader line back to
/// the point. A text is centred vertically on its `at`.
#[derive(Default)]
pub struct Labels {
    /// The boxes that are taken: [x0, y0, x1, y1] on paper (mm).
    taken: Vec<[f64; 4]>,
}

/// The width (mm) of a text of `n` characters at the cap height `cap` (an upper limit for the
/// built-in font).
pub fn text_width(n: usize, cap: f64) -> f64 {
    0.7 * cap * n as f64
}

impl Labels {
    /// Marks a box on paper as taken, for example a cross or a name that must stay where it is.
    pub fn keep(&mut self, b: [f64; 4]) {
        self.taken.push(b);
    }

    fn free(&self, b: [f64; 4]) -> bool {
        self.taken.iter().all(|t| b[2] <= t[0] || b[0] >= t[2] || b[3] <= t[1] || b[1] >= t[3])
    }

    /// Puts `text` at `at` (`align` left or centre), or as near to it as it can go: up or down in
    /// steps of the line pitch, then on the other side of the point. A name that moved gets a
    /// leader line from `point`. Returns where the text went.
    pub fn put(&mut self, art: &mut Art, point: [f64; 2], at: [f64; 2], text: &str, cap: f64, align: &str) -> [f64; 2] {
        let wid = text_width(text.chars().count(), cap);
        let bx = |q: [f64; 2], al: &str| {
            let x0 = match al { "centre" => q[0] - wid / 2.0, "right" => q[0] - wid, _ => q[0] };
            [x0 - 0.3, q[1] - cap * 0.8, x0 + wid + 0.3, q[1] + cap * 0.8]
        };
        let pitch = cap * LINE_PITCH;
        let other = [2.0 * point[0] - at[0], at[1]];
        let mut tries: Vec<([f64; 2], &str)> = vec![(at, align)];
        for k in 1..=24 {
            let d = k as f64 * pitch;
            tries.push(([at[0], at[1] + d], align));
            tries.push(([at[0], at[1] - d], align));
            if align == "left" && k <= 2 {
                tries.push(([other[0], at[1] + (k - 1) as f64 * pitch], "right"));
            }
        }
        let (q, al) = tries.iter().copied().find(|(q, al)| self.free(bx(*q, al))).unwrap_or((at, align));
        let b = bx(q, al);
        self.taken.push(b);
        if (q[1] - at[1]).abs() > 1e-6 {
            // The leader goes from the point to the near end of the name.
            let end = if q[0] >= point[0] { [b[0], q[1]] } else { [b[2], q[1]] };
            art.line(&[point, end], "thin");
        }
        art.text(q, text, cap, al);
        q
    }
}

/// Heights (mm, rising) moved apart to at least `gap`, as near to the wanted heights as can be.
pub fn spread(want: &[f64], gap: f64) -> Vec<f64> {
    let mut ys = want.to_vec();
    for i in 1..ys.len() {
        ys[i] = ys[i].max(ys[i - 1] + gap);
    }
    if !ys.is_empty() {
        let shift = (ys.iter().sum::<f64>() - want.iter().sum::<f64>()) / ys.len() as f64;
        ys.iter_mut().for_each(|y| *y -= shift);
    }
    ys
}

/// The line pitch of a text with several lines, as a part of its cap height (measured on a PNG
/// export of 0.62: 3.4 mm at 2 mm and 5.8 mm at 3.5 mm).
const LINE_PITCH: f64 = 1.67;

/// The text heights that a table can use (mm), from ISO 3098: the smallest first.
const TABLE_CAPS: [f64; 4] = [CAP_SMALL, 2.5, 3.5, 5.0];

/// The width (mm) of a table at the text height `cap`.
fn table_width(cols: &[(String, Vec<String>)], cap: f64) -> f64 {
    cols.iter().map(|(head, vals)| {
        let chars = vals.iter().map(|v| v.chars().count()).chain([head.chars().count()]).max().unwrap_or(4);
        chars as f64 * cap * 0.7 + 1.5 * cap
    }).sum()
}

/// The height (mm) of a table with all its rows at the text height `cap`: the title, the head
/// and the rows.
pub fn table_height(rows: usize, cap: f64) -> f64 {
    2.0 * cap.max(CAP) + 3.0 + (rows + 1) as f64 * cap * LINE_PITCH + 2.0
}

/// The largest standard text height, not more than `max_cap`, at which the table fits in `r`
/// with all its rows (2 mm if it does not fit at all). Use it to give tables the same height.
pub fn table_cap(r: Rect, cols: &[(String, Vec<String>)], max_cap: f64) -> f64 {
    let rows = cols.first().map(|c| c.1.len()).unwrap_or(0);
    TABLE_CAPS.into_iter().rev()
        .filter(|c| *c <= max_cap.max(CAP_SMALL))
        .find(|c| table_width(cols, *c) <= r.w && table_height(rows, *c) <= r.h)
        .unwrap_or(CAP_SMALL)
}

/// A table in `r`, at the text height that fills `r` best (2 mm to 3.5 mm). See `table_up_to`.
pub fn table(art: &mut Art, r: Rect, title: &str, cols: &[(String, Vec<String>)]) -> f64 {
    table_up_to(art, r, title, cols, 3.5)
}

/// A table in `r`: one text for each column, the head on the first line. The text height is
/// the largest standard height, not more than `max_cap`, at which all the rows fit in `r`.
/// If all the rows do not fit at 2 mm, the table shows every n-th row. SolidCraft centres a
/// text of several lines on its `at` point, so each column's point is at the middle of its
/// block. Returns the height (mm) that the table uses, from the top of `r`.
pub fn table_up_to(art: &mut Art, r: Rect, title: &str, cols: &[(String, Vec<String>)], max_cap: f64) -> f64 {
    let rows = cols.first().map(|c| c.1.len()).unwrap_or(0);
    let cap = table_cap(r, cols, max_cap);
    let title_cap = cap.max(CAP);
    art.text([r.x, r.y + r.h - title_cap], title, title_cap, "left");
    let top = r.y + r.h - 2.0 * title_cap - 3.0;
    let fit = (((top - r.y - 5.0) / (cap * LINE_PITCH)).floor() as usize).saturating_sub(1).max(1);
    let step = rows.div_ceil(fit).max(1);
    let lines = rows.div_ceil(step) + 1;
    let mid = top - 0.5 * lines as f64 * cap * LINE_PITCH;
    let mut x = r.x;
    let gap = 1.5 * cap;
    for (head, vals) in cols {
        let chars = vals.iter().map(|v| v.chars().count()).chain([head.chars().count()]).max().unwrap_or(4);
        let w = chars as f64 * cap * 0.7;
        // SolidCraft drops an empty line of a text, and the rows below it then move up: an
        // empty cell shows "-".
        let shown: Vec<&str> = vals.iter().step_by(step).map(|v| if v.trim().is_empty() { "-" } else { v.as_str() }).collect();
        art.text([x + w, mid], &format!("{head}\n{}", shown.join("\n")), cap, "right");
        x += w + gap;
    }
    if step > 1 {
        art.text([r.x, r.y], &format!("One row in {step} of {rows} is shown; the reply has all rows."), CAP_SMALL, "left");
        return r.h;
    }
    (r.y + r.h - top) + lines as f64 * cap * LINE_PITCH
}

/// The places of up to 3 panels on the A3 sheet, under the title. The title block is in the
/// lower right corner (x > 226 mm, y < 74 mm), so a panel on the right starts above it.
/// - 1 panel: all the width above the title block.
/// - 2 panels: the left half, full height, and the right half above the title block.
/// - 3 panels: top left, the right half above the title block, and bottom left (in this order).
pub fn panels(n: usize) -> Vec<Rect> {
    let right = Rect { x: 226.0, y: 80.0, w: 182.0, h: 185.0 };
    match n {
        0 => Vec::new(),
        1 => vec![Rect { x: 18.0, y: 80.0, w: 390.0, h: 185.0 }],
        2 => vec![Rect { x: 18.0, y: 14.0, w: 200.0, h: 251.0 }, right],
        _ => vec![Rect { x: 18.0, y: 145.0, w: 200.0, h: 120.0 }, right, Rect { x: 18.0, y: 14.0, w: 200.0, h: 124.0 }],
    }
}

/// Makes a new drawing `name`, in place of an earlier one. Returns the drawing and its sheet.
pub fn start(name: &str) -> Result<(Value, Value), PluginError> {
    start_on(name, "a3")
}

/// The width and height (mm) of a landscape sheet: a3, a2 or a1.
pub fn paper_size(paper: &str) -> Option<[f64; 2]> {
    match paper {
        "a3" => Some(SHEET),
        "a2" => Some([594.0, 420.0]),
        "a1" => Some([841.0, 594.0]),
        _ => None,
    }
}

/// The title block is in the lower right corner of the sheet: its width and height with a
/// margin (mm), as seen on the built-in sheets of 0.62.
pub const TITLE_BLOCK: [f64; 2] = [194.0, 74.0];

thread_local! {
    /// The booklet being made (`book_begin` to `book_end`): every drawing goes onto its sheets.
    static BOOK: RefCell<Option<Book>> = const { RefCell::new(None) };
    /// The document type of the drawing that `start_on` made last, for the sheets added to it.
    static DOC_TYPE: RefCell<String> = RefCell::new(String::new());
}

/// The document type in the title block of the drawing `name` (24 characters at most).
pub fn doc_type(name: &str) -> String {
    let short = name.trim_start_matches("Shipshape").trim().to_lowercase();
    let known = match short.as_str() {
        "lines" => "Lines plan",
        "arrangement" => "General arrangement",
        "tanks" => "Tank calibration tables",
        "hydrostatics" => "Hydrostatic curves",
        "stability" => "Stability (GZ curves)",
        "kn" => "KN cross curves",
        "loading" => "Loading conditions",
        "resistance" => "Resistance and power",
        "lightship" => "Lightship estimate",
        "bonjean" => "Bonjean curves",
        _ => "",
    };
    let t = if known.is_empty() {
        let mut c = short.chars();
        c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_else(|| "Drawing".into())
    } else {
        known.to_string()
    };
    t.chars().take(24).collect()
}

/// Puts the document type in the title block of a sheet, and clears the cells of the part
/// template that do not apply to a ship drawing: material, mass (of the model with its default
/// material) and the general tolerances of a machined part.
fn title_block(sheet: &Value, kind: &str) -> Result<(), PluginError> {
    call("drawing.sheet.set", json!({"sheet": sheet, "title_block_overrides": {
        "document_type": kind, "material": "", "mass": "", "general_tolerances": ""}}))?;
    Ok(())
}

/// A booklet: one drawing that collects the drawings of many entries, one sheet (or more) each.
struct Book {
    drawing: Value,
    /// The sheets so far, for unique sheet and symbol names.
    count: usize,
    sheets: Vec<Value>,
    /// The texts of the sheets: each in a symbol of its own, so that the PDF can show them as
    /// text (`booklet`). (sheet, symbol, placement, text pieces).
    texts: Vec<BookText>,
}

/// The text symbol of a booklet sheet.
pub struct BookText {
    pub sheet: Value,
    pub symbol: Value,
    pub placement: Value,
    pub pieces: Vec<Value>,
}

/// Starts a booklet drawing `name` (in place of an earlier one) and returns it with its first
/// sheet. Until `book_end`, `start`, `start_on` and `add_sheet` add sheets to it in place of new
/// drawings.
pub fn book_begin(name: &str) -> Result<(Value, Value), PluginError> {
    book_end();
    let (dr, sheet) = start_on(name, "a3")?;
    BOOK.with(|b| *b.borrow_mut() = Some(Book { drawing: dr.clone(), count: 1, sheets: vec![sheet.clone()], texts: Vec::new() }));
    Ok((dr, sheet))
}

/// Ends the booklet: later drawings are drawings of their own again. Returns its sheets, in
/// order, and the text symbols.
pub fn book_end() -> (Vec<Value>, Vec<BookText>) {
    BOOK.with(|b| b.borrow_mut().take().map(|book| (book.sheets, book.texts)).unwrap_or_default())
}

fn in_book() -> bool {
    BOOK.with(|b| b.borrow().is_some())
}

/// In a booklet, a name with the sheet number (sheet and symbol names must not repeat).
fn book_name(name: &str) -> String {
    BOOK.with(|b| match &*b.borrow() {
        Some(book) => format!("{name} ({})", book.count),
        None => name.to_string(),
    })
}

/// In a booklet: the next sheet, with the title block of the drawing `name`.
fn book_sheet(name: &str) -> Result<Option<(Value, Value)>, PluginError> {
    let dr = BOOK.with(|b| b.borrow_mut().as_mut().map(|book| {
        book.count += 1;
        book.drawing.clone()
    }));
    let Some(dr) = dr else { return Ok(None) };
    let sheet = call("drawing.sheet.add", json!({"name": book_name(name)}))?["sheet"].clone();
    BOOK.with(|b| if let Some(book) = b.borrow_mut().as_mut() { book.sheets.push(sheet.clone()) });
    let kind = doc_type(name);
    title_block(&sheet, &kind)?;
    DOC_TYPE.with(|d| *d.borrow_mut() = kind);
    Ok(Some((dr, sheet)))
}

/// As `start`, on a landscape sheet of the size `paper` (a3, a2 or a1).
pub fn start_on(name: &str, paper: &str) -> Result<(Value, Value), PluginError> {
    if let Some(found) = book_sheet(name)? {
        return Ok(found);
    }
    for d in call("drawing.list", json!({}))?["drawings"].as_array().cloned().unwrap_or_default() {
        if d["name"] == name {
            call("drawing.delete", json!({"drawing": d["id"]}))?;
        }
    }
    let dr = call("drawing.create", json!({"name": name, "first_sheet_paper": {"size": {"standard": paper}, "orientation": "landscape"}}))?;
    let sheet = dr["sheets"][0]["id"].clone();
    // Symbols are defined in the open drawing. In the app, a drawing that is open from an
    // earlier run stays open after drawing.create, so open the new one.
    call("drawing.open", json!({"drawing": dr["id"]}))?;
    let kind = doc_type(name);
    title_block(&sheet, &kind)?;
    DOC_TYPE.with(|d| *d.borrow_mut() = kind);
    Ok((dr["id"].clone(), sheet))
}

/// Puts the title and the art on the sheet of a drawing from `start`.
pub fn finish(name: &str, drawing: Value, sheet: Value, title: &str, mut art: Art) -> Result<Value, PluginError> {
    art.text([18.0, SHEET[1] - 16.0], title, CAP, "left");
    if in_book() {
        place(name, &sheet, art)?;
        return Ok(json!({"drawing": drawing, "sheet": sheet, "name": name}));
    }
    if art.texts > 64 || art.pieces.len() > 1000 {
        return Err(PluginError::Trap(format!("the drawing has too many pieces ({} texts, {} pieces)", art.texts, art.pieces.len())));
    }
    let sym = call("drawing.symbol.define", json!({"name": book_name(name), "pieces": art.pieces}))?;
    call("drawing.symbol.place", json!({"symbol": sym["symbol"], "anchor": {"sheet": sheet}, "at": [0.0, 0.0]}))?;
    Ok(json!({"drawing": drawing, "sheet": sheet, "name": name}))
}

/// Puts the art on a sheet as drawing symbols `name`, `name 2`, ...: a symbol takes 64 texts
/// and 1000 pieces at most, so a large art goes into more than one. Returns the number of symbols.
pub fn place(name: &str, sheet: &Value, mut art: Art) -> Result<usize, PluginError> {
    // In a booklet, the texts go in symbols of their own.
    let mut n = 0;
    if in_book() {
        let (texts, rest): (Vec<Value>, Vec<Value>) = art.pieces.into_iter().partition(|p| p.get("text").is_some());
        art.pieces = rest;
        for (k, chunk) in texts.chunks(60).enumerate() {
            let sym = call("drawing.symbol.define", json!({"name": book_name(&format!("{name} text {}", k + 1)), "pieces": chunk}))?;
            let pl = call("drawing.symbol.place", json!({"symbol": sym["symbol"], "anchor": {"sheet": sheet}, "at": [0.0, 0.0]}))?;
            BOOK.with(|b| if let Some(book) = b.borrow_mut().as_mut() {
                book.texts.push(BookText { sheet: sheet.clone(), symbol: sym["symbol"].clone(), placement: pl["placement"].clone(),
                                           pieces: chunk.to_vec() });
            });
            n += 1;
        }
    }
    let mut chunks: Vec<Vec<Value>> = vec![Vec::new()];
    let mut texts = 0;
    for piece in art.pieces {
        let is_text = piece.get("text").is_some();
        if chunks.last().unwrap().len() >= 900 || (is_text && texts >= 60) {
            chunks.push(Vec::new());
            texts = 0;
        }
        texts += is_text as usize;
        chunks.last_mut().unwrap().push(piece);
    }
    for chunk in chunks.into_iter().filter(|c| !c.is_empty()) {
        n += 1;
        let sym_name = book_name(&if n == 1 { name.to_string() } else { format!("{name} {n}") });
        let sym = call("drawing.symbol.define", json!({"name": sym_name, "pieces": chunk}))?;
        call("drawing.symbol.place", json!({"symbol": sym["symbol"], "anchor": {"sheet": sheet}, "at": [0.0, 0.0]}))?;
    }
    Ok(n)
}

/// A new sheet at the end of the open drawing, with the paper of the sheet before it.
pub fn add_sheet(name: &str) -> Result<Value, PluginError> {
    BOOK.with(|b| if let Some(book) = b.borrow_mut().as_mut() { book.count += 1 });
    let sheet = call("drawing.sheet.add", json!({"name": book_name(name)}))?["sheet"].clone();
    BOOK.with(|b| if let Some(book) = b.borrow_mut().as_mut() { book.sheets.push(sheet.clone()) });
    title_block(&sheet, &DOC_TYPE.with(|d| d.borrow().clone()))?;
    Ok(sheet)
}

/// A polyline on paper without the points that are nearer than `gap` mm to the point before.
pub fn thin(pts: &[[f64; 2]], gap: f64) -> Vec<[f64; 2]> {
    let mut out: Vec<[f64; 2]> = Vec::with_capacity(pts.len());
    for (i, p) in pts.iter().enumerate() {
        match out.last() {
            Some(q) if i + 1 < pts.len() && (p[0] - q[0]).hypot(p[1] - q[1]) < gap => {}
            _ => out.push(*p),
        }
    }
    out
}

/// Makes the drawing `name` (in place of an earlier one) with the title and the art.
pub fn publish(name: &str, title: &str, art: Art) -> Result<Value, PluginError> {
    let (dr, sheet) = start(name)?;
    finish(name, dr, sheet, title, art)
}

/// The scales 1:n that a drawing can use. ISO 5455 recommends 1:2, 1:5 and 1:10 times a power
/// of 10. Ship drawings also use the intermediate scales that ISO 5455 permits (1:25, 1:75,
/// 1:150, ...), so that a hull can fill more of the sheet.
pub const SCALES: [f64; 24] = [1.0, 2.0, 2.5, 5.0, 10.0, 15.0, 20.0, 25.0, 30.0, 40.0, 50.0, 75.0, 100.0, 150.0, 200.0,
                               250.0, 300.0, 400.0, 500.0, 750.0, 1000.0, 1500.0, 2000.0, 5000.0];

/// The largest scale 1:n of `SCALES` at which a model size (mm) fits a paper size (mm).
pub fn preset_scale(model: [f64; 2], paper: [f64; 2]) -> f64 {
    let need = (model[0] / paper[0]).max(model[1] / paper[1]);
    SCALES.into_iter().find(|n| *n >= need).unwrap_or(10000.0)
}

/// A number from a JSON value, for the tables.
pub fn cell(v: &Value, dp: usize) -> String {
    v.as_f64().map(|x| format!("{:.dp$}", if x.abs() < 0.5 * 10f64.powi(-(dp as i32)) { 0.0 } else { x }))
        .unwrap_or_else(|| "-".into())
}

pub fn col(rows: &[Value], key: &str, dp: usize) -> Vec<String> {
    rows.iter().map(|r| cell(&r[key], dp)).collect()
}

pub fn f(v: &Value) -> f64 {
    num(v)
}
