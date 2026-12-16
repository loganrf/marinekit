//! Results on the design: a note above the hull. The app does not show the reply of an entry
//! (Shipshape docs/plugin-spike.md rule 10). A new run replaces the note of the same kind.
//!
//! Each plugin keeps the titles and the texts of its own notes (Shipshape 0.8.0 took its texts
//! out of this module).

use serde_json::{Value, json};

use crate::PluginError;
use crate::frame::V3;
use crate::host::call;

/// The most characters that a note holds (SolidCraft 0.62: 4000), with some room.
pub const ROOM: usize = 3900;

/// The text if a note can hold it. If not, the first lines that fit and a line that says how
/// many lines are not there: a long result must not make the run fail.
pub fn fit(text: &str) -> String {
    if text.chars().count() <= ROOM {
        return text.to_string();
    }
    let lines: Vec<&str> = text.lines().collect();
    let (mut out, mut used, mut kept) = (String::new(), 0, 0);
    for l in &lines {
        let n = l.chars().count() + 1;
        if used + n > ROOM - 80 {
            break;
        }
        out.push_str(l);
        out.push('\n');
        used += n;
        kept += 1;
    }
    out.push_str(&format!("(The note is full: {} more lines are not shown. Use the drawing of the entry for the full result.)", lines.len() - kept));
    out
}

/// Puts the text in a note at the top of the box `lo`..`hi`, in place of an earlier note that
/// starts with `title`. A new note goes at the fraction `t` (0 to 1) of the way from `lo` to `hi`,
/// so that the kinds of note of a plugin do not cover each other.
pub fn show_at(title: &str, text: &str, lo: V3, hi: V3, t: f64) -> Result<(), PluginError> {
    let text = &fit(text);
    let notes = call("note.list", json!({}))?;
    let old = notes["notes"].as_array().into_iter().flatten()
        .find(|n| n["text"].as_str().is_some_and(|t| t.starts_with(title)))
        .map(|n| n["id"].clone());
    match old {
        Some(id) => call("note.update", json!({"note": id, "text": text, "hidden": false}))?,
        None => {
            let at = [lo[0] + t * (hi[0] - lo[0]), lo[1] + t * (hi[1] - lo[1]), hi[2]];
            call("note.add", json!({"anchor": at, "text": text}))?
        }
    };
    Ok(())
}

/// `show_at` the middle of the box.
pub fn show(title: &str, text: &str, lo: V3, hi: V3) -> Result<(), PluginError> {
    show_at(title, text, lo, hi, 0.5)
}

/// The result of a check: "pass", "FAIL", with " (n/a)" when its value is not defined and " (at
/// the last heel)" when its value is a lower limit.
pub fn result(k: &Value) -> String {
    let r = if k["passed"].as_bool() == Some(true) { "pass" } else { "FAIL" };
    match k["flag"].as_str() {
        Some("undefined") => format!("{r} (n/a)"),
        Some("edge") => format!("{r} (last heel)"),
        _ => r.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_text_is_cut() {
        let text: String = (0..1000).map(|i| format!("line {i}\n")).collect();
        let out = fit(&text);
        // The cut text leaves room for the last line within the 4000 characters of a note.
        assert!(out.chars().count() < 4000);
        assert!(out.ends_with("for the full result.)"));
        assert_eq!(fit("short"), "short");
    }

    #[test]
    fn check_results() {
        assert_eq!(result(&json!({"passed": true})), "pass");
        assert_eq!(result(&json!({"passed": false, "flag": "edge"})), "FAIL (last heel)");
        assert_eq!(result(&json!({"passed": false, "flag": "undefined"})), "FAIL (n/a)");
    }
}
