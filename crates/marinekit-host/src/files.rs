//! Files in the folder that the user approved for the plugin (the folder grant `exports` of the
//! manifest). Moved from Shipshape's `export` module in Shipshape 0.8.0.

use serde_json::Value;

use crate::craft::plugin::files;
use crate::{PluginError, invalid};

/// The name of the folder grant in the manifest.
pub const GRANT: &str = "exports";

/// Writes a file in the approved folder. `path` is relative to it.
pub fn write(path: &str, data: &[u8]) -> Result<(), PluginError> {
    files::write_file(GRANT, path, data)
}

/// A file name stem from the form: letters, digits, `-` and `_` only.
pub fn stem(p: &Value, default: &str) -> Result<String, PluginError> {
    let s = p["name"].as_str().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(default);
    if s.len() > 64 || !s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err(invalid("name", "use at most 64 letters, digits, - and _ for the file name"));
    }
    Ok(s.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn stems() {
        assert_eq!(stem(&json!({}), "shipshape").unwrap(), "shipshape");
        assert_eq!(stem(&json!({"name": " hull_1 "}), "x").unwrap(), "hull_1");
        assert!(stem(&json!({"name": "a/b"}), "x").is_err());
    }
}
