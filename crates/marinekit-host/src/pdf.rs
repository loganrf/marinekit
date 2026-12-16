//! A PDF from the SVG of drawing sheets (step B1). A plugin cannot give `drawing.export` a file
//! path (the command has no folder grant), but it can get each sheet as SVG text. The SVG of a
//! SolidCraft sheet is paths only (the text is outlines): `<path d fill stroke stroke-width
//! stroke-dasharray stroke-dashoffset>` in `<g>` groups, in paper mm, with the commands M, L, Q,
//! A and Z (absolute). This module turns each sheet into a page of vector paths.

use std::fmt::Write;

/// Points per mm.
const PT: f64 = 72.0 / 25.4;

#[derive(Clone)]
struct Style {
    fill: Option<[f64; 3]>,
    stroke: Option<[f64; 3]>,
    width: f64,
    dash: Option<(Vec<f64>, f64)>,
}

impl Default for Style {
    fn default() -> Style {
        // SVG: fill black, no stroke, stroke width 1.
        Style { fill: Some([0.0; 3]), stroke: None, width: 1.0, dash: None }
    }
}

fn colour(v: &str) -> Result<Option<[f64; 3]>, String> {
    let v = v.trim();
    if v == "none" || v == "transparent" {
        return Ok(None);
    }
    let hex = v.strip_prefix('#').ok_or_else(|| format!("colour {v:?}: only #rgb and #rrggbb"))?;
    let full: String = match hex.len() {
        3 => hex.chars().flat_map(|c| [c, c]).collect(),
        6 => hex.to_string(),
        _ => return Err(format!("colour {v:?}")),
    };
    let ch = |i: usize| u8::from_str_radix(&full[i..i + 2], 16).map(|x| x as f64 / 255.0).map_err(|e| e.to_string());
    Ok(Some([ch(0)?, ch(2)?, ch(4)?]))
}

/// The attributes of a start tag: (name, value).
fn attrs(tag: &str) -> Vec<(&str, &str)> {
    let mut out = Vec::new();
    let mut rest = tag;
    while let Some(eq) = rest.find("=\"") {
        let name = rest[..eq].rsplit(|c: char| c.is_whitespace()).next().unwrap_or("");
        let after = &rest[eq + 2..];
        let Some(end) = after.find('"') else { break };
        out.push((name, &after[..end]));
        rest = &after[end + 1..];
    }
    out
}

fn apply(style: &mut Style, tag: &str) -> Result<(), String> {
    for (k, v) in attrs(tag) {
        match k {
            "fill" => style.fill = colour(v)?,
            "stroke" => style.stroke = colour(v)?,
            "stroke-width" => style.width = v.trim().parse().map_err(|_| format!("stroke-width {v:?}"))?,
            "stroke-dasharray" => {
                let a: Vec<f64> = v.split([' ', ',']).filter(|s| !s.is_empty()).filter_map(|s| s.parse().ok()).collect();
                style.dash = if a.is_empty() || v.trim() == "none" { None } else { Some((a, style.dash.as_ref().map_or(0.0, |d| d.1))) };
            }
            "stroke-dashoffset" => {
                let o: f64 = v.trim().parse().unwrap_or(0.0);
                if let Some(d) = style.dash.as_mut() {
                    d.1 = o;
                }
            }
            _ => {}
        }
    }
    // stroke-dashoffset may come before stroke-dasharray.
    if let (Some(d), Some((_, o))) = (style.dash.as_mut(), attrs(tag).into_iter().find(|(k, _)| *k == "stroke-dashoffset")) {
        d.1 = o.trim().parse().unwrap_or(0.0);
    }
    Ok(())
}

/// The numbers and command letters of a path.
fn tokens(d: &str) -> Result<Vec<Tok>, String> {
    let b = d.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_alphabetic() && c != b'e' && c != b'E' {
            out.push(Tok::Cmd(c as char));
            i += 1;
        } else if c == b'-' || c == b'+' || c == b'.' || c.is_ascii_digit() {
            let start = i;
            i += 1;
            let mut dot = c == b'.';
            while i < b.len() {
                let x = b[i];
                if x.is_ascii_digit() {
                    i += 1;
                } else if x == b'.' && !dot {
                    dot = true;
                    i += 1;
                } else if (x == b'e' || x == b'E') && i + 1 < b.len() {
                    i += 1;
                    if b[i] == b'-' || b[i] == b'+' {
                        i += 1;
                    }
                } else {
                    break;
                }
            }
            out.push(Tok::Num(d[start..i].parse().map_err(|_| format!("number {:?}", &d[start..i]))?));
        } else {
            i += 1;
        }
    }
    Ok(out)
}

enum Tok {
    Cmd(char),
    Num(f64),
}

/// The content streams draw in units of 1/K of a viewBox unit (0.01 mm on a sheet), as integers:
/// short numbers, so that a booklet stays under the 1 MiB of a plugin's file write.
const K: f64 = 100.0;

/// A coordinate or a length, in stream units.
fn n(x: f64) -> String {
    let v = (x * K).round() as i64;
    v.to_string()
}

/// A plain number (colours, matrix values).
fn r(x: f64) -> String {
    let s = format!("{x:.5}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" || s.is_empty() { "0".into() } else { s.to_string() }
}

#[derive(Clone, Copy)]
enum Seg {
    M([f64; 2]),
    L([f64; 2]),
    C([f64; 2], [f64; 2], [f64; 2]),
    Z,
}

/// An SVG arc (endpoint form) as cubic Béziers, after the SVG implementation notes.
#[allow(clippy::too_many_arguments)]
fn arc(out: &mut Vec<Seg>, p0: [f64; 2], rx: f64, ry: f64, phi_deg: f64, large: bool, sweep: bool, p1: [f64; 2]) {
    let (mut rx, mut ry) = (rx.abs(), ry.abs());
    if rx == 0.0 || ry == 0.0 || (p0[0] == p1[0] && p0[1] == p1[1]) {
        out.push(Seg::L(p1));
        return;
    }
    let phi = phi_deg.to_radians();
    let (c, s) = (phi.cos(), phi.sin());
    let dx = (p0[0] - p1[0]) / 2.0;
    let dy = (p0[1] - p1[1]) / 2.0;
    let x1 = c * dx + s * dy;
    let y1 = -s * dx + c * dy;
    let lam = x1 * x1 / (rx * rx) + y1 * y1 / (ry * ry);
    if lam > 1.0 {
        rx *= lam.sqrt();
        ry *= lam.sqrt();
    }
    let num = rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1;
    let den = rx * rx * y1 * y1 + ry * ry * x1 * x1;
    let mut k = (num / den).max(0.0).sqrt();
    if large == sweep {
        k = -k;
    }
    let cx1 = k * rx * y1 / ry;
    let cy1 = -k * ry * x1 / rx;
    let cx = c * cx1 - s * cy1 + (p0[0] + p1[0]) / 2.0;
    let cy = s * cx1 + c * cy1 + (p0[1] + p1[1]) / 2.0;
    let ang = |ux: f64, uy: f64, vx: f64, vy: f64| (ux * vy - uy * vx).atan2(ux * vx + uy * vy);
    let t1 = ang(1.0, 0.0, (x1 - cx1) / rx, (y1 - cy1) / ry);
    let mut dt = ang((x1 - cx1) / rx, (y1 - cy1) / ry, (-x1 - cx1) / rx, (-y1 - cy1) / ry);
    if !sweep && dt > 0.0 {
        dt -= std::f64::consts::TAU;
    } else if sweep && dt < 0.0 {
        dt += std::f64::consts::TAU;
    }
    let segs = (dt.abs() / std::f64::consts::FRAC_PI_2).ceil().max(1.0) as usize;
    let h = dt / segs as f64;
    let kk = 4.0 / 3.0 * (h / 4.0).tan();
    let pt = |t: f64| {
        let (x, y) = (rx * t.cos(), ry * t.sin());
        [c * x - s * y + cx, s * x + c * y + cy]
    };
    let dpt = |t: f64| {
        let (x, y) = (-rx * t.sin(), ry * t.cos());
        [c * x - s * y, s * x + c * y]
    };
    for i in 0..segs {
        let (a, b) = (t1 + h * i as f64, t1 + h * (i + 1) as f64);
        let (pa, pb, da, db) = (pt(a), pt(b), dpt(a), dpt(b));
        out.push(Seg::C([pa[0] + kk * da[0], pa[1] + kk * da[1]], [pb[0] - kk * db[0], pb[1] - kk * db[1]], pb));
    }
}

/// The path data as segments (absolute coordinates; Q, H, V and A become C and L).
fn segments(d: &str) -> Result<Vec<Seg>, String> {
    let toks = tokens(d)?;
    let mut out = Vec::new();
    let mut i = 0;
    let (mut cur, mut start) = ([0.0, 0.0], [0.0, 0.0]);
    let mut cmd = ' ';
    let num = |i: &mut usize| -> Result<f64, String> {
        match toks.get(*i) {
            Some(Tok::Num(x)) => {
                *i += 1;
                Ok(*x)
            }
            _ => Err("a path needs a number".into()),
        }
    };
    while i < toks.len() {
        if let Tok::Cmd(c) = toks[i] {
            cmd = c;
            i += 1;
            if c == 'Z' || c == 'z' {
                out.push(Seg::Z);
                cur = start;
                continue;
            }
        }
        match cmd {
            'M' => {
                let p = [num(&mut i)?, num(&mut i)?];
                out.push(Seg::M(p));
                cur = p;
                start = p;
                cmd = 'L';
            }
            'L' => {
                let p = [num(&mut i)?, num(&mut i)?];
                out.push(Seg::L(p));
                cur = p;
            }
            'H' => {
                cur[0] = num(&mut i)?;
                out.push(Seg::L(cur));
            }
            'V' => {
                cur[1] = num(&mut i)?;
                out.push(Seg::L(cur));
            }
            'Q' => {
                let q = [num(&mut i)?, num(&mut i)?];
                let p = [num(&mut i)?, num(&mut i)?];
                let c1 = [cur[0] + 2.0 / 3.0 * (q[0] - cur[0]), cur[1] + 2.0 / 3.0 * (q[1] - cur[1])];
                let c2 = [p[0] + 2.0 / 3.0 * (q[0] - p[0]), p[1] + 2.0 / 3.0 * (q[1] - p[1])];
                out.push(Seg::C(c1, c2, p));
                cur = p;
            }
            'C' => {
                let v: Vec<f64> = (0..6).map(|_| num(&mut i)).collect::<Result<_, _>>()?;
                out.push(Seg::C([v[0], v[1]], [v[2], v[3]], [v[4], v[5]]));
                cur = [v[4], v[5]];
            }
            'A' => {
                let v: Vec<f64> = (0..7).map(|_| num(&mut i)).collect::<Result<_, _>>()?;
                let p = [v[5], v[6]];
                arc(&mut out, cur, v[0], v[1], v[2], v[3] != 0.0, v[4] != 0.0, p);
                cur = p;
            }
            c => return Err(format!("path command {c:?} is not supported")),
        }
    }
    Ok(out)
}

/// The segments as PDF path operators, less `o` (in stream units).
fn ops(segs: &[Seg], o: [f64; 2], out: &mut String) {
    let q = |p: [f64; 2]| format!("{} {}", n(p[0] - o[0]), n(p[1] - o[1]));
    for s in segs {
        let _ = match s {
            Seg::M(p) => writeln!(out, "{} m", q(*p)),
            Seg::L(p) => writeln!(out, "{} l", q(*p)),
            Seg::C(a, b, p) => writeln!(out, "{} {} {} c", q(*a), q(*b), q(*p)),
            Seg::Z => writeln!(out, "h"),
        };
    }
}

fn bbox(segs: &[Seg]) -> [f64; 4] {
    let mut b = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
    let mut add = |p: &[f64; 2]| {
        b = [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])];
    };
    for s in segs {
        match s {
            Seg::M(p) | Seg::L(p) => add(p),
            Seg::C(a, c, p) => {
                add(a);
                add(c);
                add(p);
            }
            Seg::Z => {}
        }
    }
    b
}

/// The filled shapes (glyphs of the text) that repeat: each is a form XObject, drawn where it is.
#[derive(Default)]
pub struct Glyphs {
    keys: std::collections::HashMap<String, usize>,
    /// (BBox in stream units, the operators).
    forms: Vec<([i64; 4], String)>,
}

/// A filled path: each group of subpaths (an outer contour and the contours in it) as a glyph.
fn glyphs(segs: &[Seg], g: &mut Glyphs, out: &mut String) {
    // The subpaths.
    let mut subs: Vec<&[Seg]> = Vec::new();
    let mut s0 = 0;
    for (i, s) in segs.iter().enumerate() {
        if matches!(s, Seg::M(_)) && i > s0 {
            subs.push(&segs[s0..i]);
            s0 = i;
        }
    }
    if s0 < segs.len() {
        subs.push(&segs[s0..]);
    }
    let mut i = 0;
    while i < subs.len() {
        let outer = bbox(subs[i]);
        let mut j = i + 1;
        while j < subs.len() {
            let b = bbox(subs[j]);
            if b[0] >= outer[0] - 1e-6 && b[1] >= outer[1] - 1e-6 && b[2] <= outer[2] + 1e-6 && b[3] <= outer[3] + 1e-6 {
                j += 1;
            } else {
                break;
            }
        }
        let group: Vec<Seg> = subs[i..j].iter().flat_map(|s| s.iter().copied()).collect();
        let Some(Seg::M(o)) = group.first().copied() else { i = j; continue };
        let mut body = String::new();
        ops(&group, o, &mut body);
        let next = g.forms.len();
        let k = *g.keys.entry(body.clone()).or_insert(next);
        if k == next {
            let b = bbox(&group);
            let r = |v: f64| (v * K).round() as i64;
            g.forms.push(([r(b[0] - o[0]) - 1, r(b[1] - o[1]) - 1, r(b[2] - o[0]) + 1, r(b[3] - o[1]) + 1], body));
        }
        let _ = writeln!(out, "q 1 0 0 1 {} {} cm /G{k} Do Q", n(o[0]), n(o[1]));
        i = j;
    }
}

/// A character in a base font: (font: 1 Helvetica or 2 Symbol, code, width in 1/1000 em).
fn base_char(c: char) -> (u8, u8, u16) {
    let u = c as u32;
    if let Some(&(_, code, w)) = crate::fonts::SYMBOL.iter().find(|x| x.0 == u) {
        return (2, code, w);
    }
    let mut buf = [0u8; 4];
    let code = match u {
        0x20..=0x7E | 0xA0..=0xFF => Some(u as u8),
        _ => WIN_ANSI.iter().find(|x| x.0 == u).map(|x| x.1),
    };
    let _ = c.encode_utf8(&mut buf);
    match code {
        Some(k) if crate::fonts::HELVETICA[(k - 32) as usize] > 0 => (1, k, crate::fonts::HELVETICA[(k - 32) as usize]),
        _ => (1, b'?', crate::fonts::HELVETICA[(b'?' - 32) as usize]),
    }
}

/// The WinAnsi codes 128 to 159 that are not Latin-1.
const WIN_ANSI: [(u32, u8); 27] = [
    (0x20AC, 128), (0x201A, 130), (0x0192, 131), (0x201E, 132), (0x2026, 133), (0x2020, 134), (0x2021, 135),
    (0x02C6, 136), (0x2030, 137), (0x0160, 138), (0x2039, 139), (0x0152, 140), (0x017D, 142), (0x2018, 145),
    (0x2019, 146), (0x201C, 147), (0x201D, 148), (0x2022, 149), (0x2013, 150), (0x2014, 151), (0x02DC, 152),
    (0x2122, 153), (0x0161, 154), (0x203A, 155), (0x0153, 156), (0x017E, 158), (0x0178, 159),
];

/// Cap height of Helvetica (1/1000 em).
const CAP_HEIGHT: f64 = 718.0;
/// Line pitch of a SolidCraft drawing text, in cap heights.
const PITCH: f64 = 1.671;

/// The texts of a sheet (the `text` pieces of drawing symbols, in paper mm, y up) as PDF text
/// in Helvetica (and Symbol for Greek and some signs). As SolidCraft sets them: the block of
/// lines is centred on `at` in height; `align` left, centre or right of `at`.
fn text_ops(pieces: &[serde_json::Value], out: &mut String) {
    for p in pieces {
        let t = &p["text"];
        let (Some(x), Some(y), Some(cap)) = (t["at"][0].as_f64(), t["at"][1].as_f64(), t["cap_mm"].as_f64()) else { continue };
        let content: String = t["content"].as_array().into_iter().flatten().filter_map(|c| c["text"].as_str()).collect();
        let align = t["align"].as_str().unwrap_or("left");
        let size = cap / CAP_HEIGHT * 1000.0 * PT;
        let lines: Vec<&str> = content.split('\n').collect();
        let pitch = PITCH * cap;
        for (i, line) in lines.iter().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let centre = y + (lines.len() as f64 - 1.0) / 2.0 * pitch - i as f64 * pitch;
            let chars: Vec<(u8, u8, u16)> = line.chars().map(base_char).collect();
            let width = chars.iter().map(|c| c.2 as f64).sum::<f64>() / 1000.0 * size;
            let x0 = x * PT - match align { "right" => width, "centre" | "center" => width / 2.0, _ => 0.0 };
            let base = (centre - cap / 2.0) * PT;
            let _ = write!(out, "BT {} {} Td", r(x0), r(base));
            let mut font = 0;
            let mut run: Vec<u8> = Vec::new();
            let flush = |out: &mut String, run: &mut Vec<u8>| {
                if !run.is_empty() {
                    out.push_str(" (");
                    for &b in run.iter() {
                        match b {
                            b'(' | b')' | b'\\' => { out.push('\\'); out.push(b as char); }
                            0x20..=0x7E => out.push(b as char),
                            _ => { let _ = write!(out, "\\{b:03o}"); }
                        }
                    }
                    out.push_str(") Tj");
                    run.clear();
                }
            };
            for (f, code, _) in chars {
                if f != font {
                    flush(out, &mut run);
                    let _ = write!(out, " /F{f} {} Tf", r(size));
                    font = f;
                }
                run.push(code);
            }
            flush(out, &mut run);
            out.push_str(" ET\n");
        }
    }
}

/// One sheet's SVG as a PDF page: (width pt, height pt, content stream), with the text pieces
/// `texts` as PDF text. The glyphs of the SVG go in `g`.
pub fn page(svg: &str, g: &mut Glyphs, texts: &[serde_json::Value]) -> Result<(f64, f64, String), String> {
    let root_at = svg.find("<svg").ok_or("no <svg> element")?;
    let root_end = svg[root_at..].find('>').ok_or("bad <svg> element")? + root_at;
    let root = &svg[root_at..root_end];
    let a = attrs(root);
    let get = |k: &str| a.iter().find(|(n, _)| *n == k).map(|(_, v)| *v);
    let vb: Vec<f64> = get("viewBox").ok_or("the <svg> needs a viewBox")?.split_whitespace().filter_map(|s| s.parse().ok()).collect();
    if vb.len() != 4 {
        return Err("bad viewBox".into());
    }
    let mm = |v: &str| v.trim_end_matches("mm").parse::<f64>().map_err(|_| format!("size {v:?}: only mm"));
    let (w_mm, h_mm) = (mm(get("width").ok_or("no width")?)?, mm(get("height").ok_or("no height")?)?);
    let (sx, sy) = (w_mm / vb[2] * PT, h_mm / vb[3] * PT);
    let mut out = String::from("q\n");
    // SVG y goes down: flip it, and draw in stream units.
    let _ = writeln!(out, "{} 0 0 {} {} {} cm 1 J 1 j", r(sx / K), r(-sy / K), r(-vb[0] * sx), r(h_mm * PT + vb[1] * sy));
    let mut stack = vec![Style::default()];
    apply(stack.last_mut().unwrap(), root)?;
    let mut rest = &svg[root_end + 1..];
    while let Some(lt) = rest.find('<') {
        rest = &rest[lt..];
        let gt = rest.find('>').ok_or("an element has no end")?;
        let tag = &rest[..=gt];
        rest = &rest[gt + 1..];
        let self_closing = tag.ends_with("/>");
        if tag.starts_with("</g") {
            if stack.len() > 1 {
                stack.pop();
            }
        } else if tag.starts_with("<g") {
            let mut s = stack.last().unwrap().clone();
            apply(&mut s, tag)?;
            if !self_closing {
                stack.push(s);
            }
        } else if tag.starts_with("<path") {
            let mut s = stack.last().unwrap().clone();
            apply(&mut s, tag)?;
            let Some((_, d)) = attrs(tag).into_iter().find(|(k, _)| *k == "d") else { continue };
            if s.fill.is_none() && s.stroke.is_none() {
                continue;
            }
            let segs = segments(d)?;
            out.push_str("q\n");
            if let Some(c) = s.fill {
                let _ = writeln!(out, "{} {} {} rg", r(c[0]), r(c[1]), r(c[2]));
            }
            match s.stroke {
                None => glyphs(&segs, g, &mut out),
                Some(c) => {
                    let _ = writeln!(out, "{} {} {} RG {} w", r(c[0]), r(c[1]), r(c[2]), n(s.width));
                    if let Some((arr, off)) = &s.dash {
                        let v: Vec<String> = arr.iter().map(|x| n(*x)).collect();
                        let _ = writeln!(out, "[{}] {} d", v.join(" "), n(*off));
                    }
                    ops(&segs, [0.0, 0.0], &mut out);
                    out.push_str(if s.fill.is_some() { "B\n" } else { "S\n" });
                }
            }
            out.push_str("Q\n");
        }
    }
    out.push_str("Q\n0 0 0 rg\n");
    text_ops(texts, &mut out);
    Ok((w_mm * PT, h_mm * PT, out))
}

/// The PDF of the pages (width pt, height pt, content stream) and the glyphs, each stream
/// compressed.
pub fn document(pages: &[(f64, f64, String)], g: &Glyphs, title: &str) -> Vec<u8> {
    let stream = |dict: &str, content: &[u8]| -> Vec<u8> {
        let z = miniz_oxide::deflate::compress_to_vec_zlib(content, 10);
        let mut o = format!("<< {dict} /Length {} /Filter /FlateDecode >>\nstream\n", z.len()).into_bytes();
        o.extend_from_slice(&z);
        o.extend_from_slice(b"\nendstream");
        o
    };
    // 1 catalog, 2 pages, 3 info, 4 resources, then the glyphs, then each page and its content.
    let first_glyph = 5;
    let first_page = first_glyph + g.forms.len();
    let kids: Vec<String> = (0..pages.len()).map(|i| format!("{} 0 R", first_page + 2 * i)).collect();
    let mut objs: Vec<Vec<u8>> = Vec::new();
    objs.push(b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
    objs.push(format!("<< /Type /Pages /Kids [{}] /Count {} >>", kids.join(" "), pages.len()).into_bytes());
    let esc: String = title.chars().filter(|c| c.is_ascii() && !c.is_ascii_control())
        .map(|c| if matches!(c, '(' | ')' | '\\') { format!("\\{c}") } else { c.to_string() }).collect();
    objs.push(format!("<< /Title ({esc}) /Producer (Shipshape) >>").into_bytes());
    let xo: Vec<String> = (0..g.forms.len()).map(|k| format!("/G{k} {} 0 R", first_glyph + k)).collect();
    objs.push(format!("<< /XObject << {} >> /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica \
                       /Encoding /WinAnsiEncoding >> /F2 << /Type /Font /Subtype /Type1 /BaseFont /Symbol >> >> >>",
                      xo.join(" ")).into_bytes());
    for (b, body) in &g.forms {
        let mut c = body.clone();
        c.push_str("f\n");
        objs.push(stream(&format!("/Type /XObject /Subtype /Form /BBox [{} {} {} {}]", b[0], b[1], b[2], b[3]), c.as_bytes()));
    }
    for (i, (w, h, content)) in pages.iter().enumerate() {
        objs.push(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] /Contents {} 0 R /Resources 4 0 R >>",
                          r(*w), r(*h), first_page + 2 * i + 1).into_bytes());
        objs.push(stream("", content.as_bytes()));
    }
    let mut out: Vec<u8> = b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(o);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    let mut x = format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1);
    for o in offsets {
        let _ = write!(x, "{o:010} 00000 n \n");
    }
    let _ = write!(x, "trailer\n<< /Size {} /Root 1 0 R /Info 3 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1);
    out.extend_from_slice(x.as_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_of_a_square_and_glyphs() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="420mm" height="297mm" viewBox="0 0 420 297" fill="none" stroke="#000"><g><path stroke-width="0.5" d="M10 10L20 10L20 20Z"/><path fill="#f00" stroke="none" d="M0 0L4 0L4 4ZM1 1L2 1L2 2ZM10 0L14 0L14 4ZM11 1L12 1L12 2ZM20 0Q25 5 30 0A5 5 0 0 1 40 0Z"/></g></svg>"##;
        let mut g = Glyphs::default();
        let texts = vec![serde_json::json!({"text": {"at": [100.0, 100.0], "content": [{"text": "GZ (m)\nΔ 2°"}], "cap_mm": 2.5, "align": "right"}})];
        let (w, h, c) = page(svg, &mut g, &texts).unwrap();
        assert!(c.contains("/F1 ") && c.contains("(GZ \\(m\\)) Tj") && c.contains("/F2 ") && c.contains("(D) Tj"), "{c}");
        assert!(c.contains("( 2\\260) Tj"), "{c}");
        assert!((w - 420.0 * PT).abs() < 1e-9 && (h - 297.0 * PT).abs() < 1e-9);
        assert!(c.contains("1000 1000 m\n2000 1000 l\n2000 2000 l\nh\nS"), "{c}");
        // The two squares with a hole are one glyph, drawn twice; the curve is another.
        assert_eq!(g.forms.len(), 2, "{c}");
        assert!(c.contains("q 1 0 0 1 0 0 cm /G0 Do Q") && c.contains("q 1 0 0 1 1000 0 cm /G0 Do Q"), "{c}");
        assert!(g.forms[1].1.contains(" c\n"));
        let pdf = document(&[(w, h, c)], &g, "Test");
        assert!(pdf.starts_with(b"%PDF-1.4") && pdf.ends_with(b"%%EOF\n"));
    }
}
