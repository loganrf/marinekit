//! marinekit layer 1: code that Shipshape and Subshape share and that makes no SolidCraft host
//! calls. A module here must build and test on the host machine with `cargo test` (no
//! WebAssembly, no SolidCraft). See docs/layout.md.
//!
//! Modules (one file each in this folder):
//! - `seawater`, `friction` (planned, S1 and S2).
//! - `energy` (EL1, EL2): battery, drive, thruster data, endurance and range.
pub mod energy;
pub mod thruster;
