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

## What is here (Shipshape 0.7.0, phase S0a)

| Module | Layer | From |
|---|---|---|
| Rust `marinekit-host`: `frame`, `host`, `mesh`, `store`, `units`, `note`, `draw`, `fonts`, `pdf`, `assembly`, `invalid`, WIT bindings | 2 | Shipshape 0.6.0 plugin |
| Python `marinekit.units`, `marinekit.frame` | 1 | Shipshape 0.6.0 |
| Python `marinekit.cad` | 2 | Shipshape 0.6.0 |
| `energy` (Rust and Python) | 1 | New (EL1, battery thread) |

Rust `units` is in layer 2 because it reads the Drawing units from the design and formats table
cells. Planned for Shipshape 0.8.0: `extents`, `tables`, `dialog`, `sheets`, `plots`, `cfd`, the
waterplane cut, equilibrium and GZ core, criteria, loading, damage core, booklet, compare, and the
Python `assembly`. See the Subshape specification.

The plugin that uses `marinekit-host` keeps the features for SolidCraft versions (`host-0-65`) in
its own crate. No module here needs one yet.
