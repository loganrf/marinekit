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
//!
//! Moved from Shipshape in Shipshape 0.8.0, step 1:
//! - `files`: files in the folder that the user approved (the grant `exports`).
//! - `extents`: the analysis extents (the origin of the ship frame and the box of percent inputs).
//! - `tables`: the tables of the analysis entries, kept in the design and written as CSV and JSON.
//! - `dialog`: the unit choices of the entry dialogs and the remembered inputs.
//! - `cfd`: the OpenFOAM case writer and the import of its forces.
//!
//! Moved from Shipshape in Shipshape 0.8.0, step 2 (the floating core):
//! - `hydro`: the hull and the upright waterplane cut (volume, centres, waterplane moments).
//! - `stab`: the inclined waterplane cut, the floating position (equilibrium) and GZ curves.
//! - `criteria`: the GZ spline and the criteria engine (each plugin keeps its own sets).
//! - `loading`: weight items, tanks and loading conditions in the plugin document.
//! - `damage`: compartments, the flooded hull, the damaged GZ curve and the floodable length.
//!
//! Moved from Shipshape in Shipshape 0.8.0, step 3 (reports):
//! - `booklet`: the sheets of a booklet drawing as one PDF.
//! - `compare`: baselines and the compare of an assembly with a baseline.
//! - `plots`: the stability and loading result drawings.
//! - `sheets`: the tank calibration tables drawing.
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
pub mod booklet;
pub mod cfd;
pub mod compare;
pub mod criteria;
pub mod damage;
pub mod dialog;
pub mod draw;
pub mod extents;
pub mod files;
pub mod fonts;
pub mod frame;
pub mod host;
pub mod hydro;
pub mod loading;
pub mod mesh;
pub mod note;
pub mod pdf;
pub mod plots;
pub mod sheets;
pub mod stab;
pub mod store;
pub mod tables;
pub mod units;

/// An `invalid-input` error for one field.
pub fn invalid(field: &str, reason: impl ToString) -> PluginError {
    PluginError::InvalidInput(FieldFailure { field: field.into(), reason: reason.to_string() })
}
