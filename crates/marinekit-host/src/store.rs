//! The plugin's main document in the open design (capability storage@0.1), as JSON.

use serde_json::{Value, json};

use crate::PluginError;
use crate::host::call;

/// The plugin's main document, or `{}` when the design has none yet. The plugin adds its own
/// defaults (Shipshape: `loading::load`).
pub fn load() -> Result<Value, PluginError> {
    let r = call("storage.get", json!({}))?;
    Ok(if r["document"].is_object() { r["document"].clone() } else { json!({}) })
}
