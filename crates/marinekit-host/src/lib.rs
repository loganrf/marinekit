//! marinekit layer 2: the SolidCraft host layer that the Shipshape and Subshape plugins share
//! (WIT bindings, host calls, frame, mesh, assembly roles and mass, drawing kit). See
//! docs/layout.md.
//!
//! The WIT bindings of the world `marine-plugin` are made here. A plugin crate implements the
//! entry and dialog guests and exports them with
//! `marinekit_host::export!(Plugin with_types_in marinekit_host);`.
pub use marinekit_core as core;

wit_bindgen::generate!({
    path: "wit",
    world: "marine-plugin",
    generate_all,
    pub_export_macro: true,
    default_bindings_module: "marinekit_host",
});
