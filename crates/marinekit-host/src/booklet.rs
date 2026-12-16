//! A report or booklet as one PDF (spec SB-01; Subshape UW-89): the sheets of one booklet
//! drawing (`draw::book_begin` .. `draw::book_end`) written as PDF pages.
//!
//! Moved from Shipshape's `booklet` in Shipshape 0.8.0. The plugin makes the sheets (Shipshape:
//! the cover, the hydrostatic and KN tables, the tank tables, the conditions and the damage cases)
//! and writes the bytes (`files::write`).

use serde_json::{Value, json};

use crate::PluginError;
use crate::craft::plugin::control;
use crate::draw;
use crate::host::call;
use crate::pdf;

/// The PDF of the sheets of a booklet drawing (from `draw::book_end`), with `title` as its
/// document title. Each sheet goes out as SVG text with its texts taken off (a sheet's text
/// outlines can be more than the 1 MiB of a command result), and becomes a page with the texts
/// as PDF text. The run's progress goes from 0.95 to 1 as the pages are made. Returns the bytes
/// and the number of pages.
pub fn book_pdf(sheets: &[Value], texts: &[draw::BookText], title: &str) -> Result<(Vec<u8>, usize), PluginError> {
    let mut pages = Vec::new();
    let mut glyphs = pdf::Glyphs::default();
    for (i, sh) in sheets.iter().enumerate() {
        control::progress(0.95 + 0.05 * i as f32 / sheets.len() as f32, "PDF");
        let mine: Vec<&draw::BookText> = texts.iter().filter(|t| t.sheet == *sh).collect();
        for t in &mine {
            call("drawing.symbol.placed.delete", json!({"placement": t.placement}))?;
        }
        let r = call("drawing.export", json!({"sheet": sh, "format": "svg"}));
        for t in &mine {
            call("drawing.symbol.place", json!({"symbol": t.symbol, "anchor": {"sheet": sh}, "at": [0.0, 0.0]}))?;
        }
        let r = r?;
        let svg = r["svg"].as_str().ok_or_else(|| PluginError::Trap("drawing.export gave no SVG".into()))?;
        let pieces: Vec<Value> = mine.iter().flat_map(|t| t.pieces.iter().cloned()).collect();
        pages.push(pdf::page(svg, &mut glyphs, &pieces).map_err(|e| PluginError::Trap(format!("sheet {}: {e}", i + 1)))?);
    }
    let n = pages.len();
    Ok((pdf::document(&pages, &glyphs, title), n))
}

/// Words in lines of `width` characters at most.
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut out = vec![String::new()];
    for w in text.split_whitespace() {
        let last = out.last_mut().unwrap();
        if !last.is_empty() && last.chars().count() + 1 + w.chars().count() > width {
            out.push(w.to_string());
        } else {
            if !last.is_empty() {
                last.push(' ');
            }
            last.push_str(w);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_words() {
        assert_eq!(wrap("one two three four", 9), vec!["one two", "three", "four"]);
        assert_eq!(wrap("", 5), vec![String::new()]);
    }
}
