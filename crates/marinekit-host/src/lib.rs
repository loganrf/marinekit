//! marinekit layer 2: the SolidCraft host layer that the Shipshape and Subshape plugins share.
//! See docs/layout.md.
//!
//! The WIT bindings of the world `marine-plugin` are made here. A plugin crate implements the
//! entry and dialog guests and exports them with
//! `marinekit_host::export!(Plugin with_types_in marinekit_host);`.
//!
//! Modules (moved from Shipshape 0.6.0 in phase S0a):
//! - `frame`: the ship frame (x forward, y to port, z up) and 3D vector helpers.
//! - `host`: SolidCraft command calls, the call count, number and vector readers.
//! - `mesh`: tessellated bodies.
//! - `store`: the plugin's main document in the design.
//! - `units`: the units of results and dialogs (Drawing units).
//! - `note`: design notes.
//! - `draw`, `fonts`, `pdf`: the drawing kit and PDF output.
//! - `assembly`: component roles, mass properties and inertia of an assembly (AS-01 to AS-07).
pub use marinekit_core as core;

wit_bindgen::generate!({
    path: "wit",
    world: "marine-plugin",
    generate_all,
    pub_export_macro: true,
    default_bindings_module: "marinekit_host",
});

pub use craft::plugin::commands;
pub use craft::plugin::types::{FieldFailure, PluginError};

pub mod assembly;
pub mod draw;
pub mod fonts;
pub mod frame;
pub mod host;
pub mod mesh;
pub mod note;
pub mod pdf;
pub mod store;
pub mod units;

/// An `invalid-input` error for one field.
pub fn invalid(field: &str, reason: impl ToString) -> PluginError {
    PluginError::InvalidInput(FieldFailure { field: field.into(), reason: reason.to_string() })
}
