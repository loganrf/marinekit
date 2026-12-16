# marinekit layout and rules

marinekit holds the code that two SolidCraft plugins share:
[Shipshape](https://github.com/loganrf/shipshape) (surface craft) and
[Subshape](https://github.com/loganrf/subshape) (submerged craft).

## Two layers

| Layer | What | Rust | Python |
|---|---|---|---|
| 1 | Code with no SolidCraft host calls: units, number format, ITTC-1957 friction, energy (battery, drive, thruster, endurance), seawater, vectors and inertia | crate `marinekit-core`, `crates/marinekit-core/src/<module>.rs` | `src/marinekit/<module>.py`, no `solidcraft` import |
| 2 | The SolidCraft host layer: WIT bindings, host calls, SolidCraft version features, frame, extents, mesh, assembly roles and mass, notes, dialogs, drawing kit | crate `marinekit-host`, `crates/marinekit-host/src/<module>.rs` | `src/marinekit/<module>.py`, listed in `LAYER2` in `tests/test_layout.py` |

Rules:

1. A layer 1 module must not call SolidCraft or use a layer 2 module. `tests/test_layout.py` checks the Python side. The Rust side is checked by the crate split: `marinekit-core` has no WIT bindings.
2. Each layer 1 module has unit tests that run with `cargo test -p marinekit-core` and `pytest`, with no SolidCraft.
3. A module that one plugin only uses stays in that plugin.

## How the plugins use it

- Rust: `marinekit-core = { git = "https://github.com/loganrf/marinekit", tag = "v0.1.0" }` (and `marinekit-host` the same way).
- Python: `marinekit @ git+https://github.com/loganrf/marinekit@v0.1.0`.

A plugin moves to a new marinekit tag in a normal PR.
