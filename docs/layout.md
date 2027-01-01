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

## Release

The version is in 3 places: `pyproject.toml` (`[project]`), `Cargo.toml` (`[workspace.package]`)
and `marinekit.__version__`. Before you push the tag `vX.Y.Z`, set all 3 to `X.Y.Z` in a PR.
`tests/test_version.py` fails if the 3 do not agree, if the version is older than a tag, or if
the commit with the tag has a different version. The versions before 0.4.3 stayed at 0.1.0 (the
tags v0.1.0 to v0.4.2 do not agree with the package).

## What is here (Shipshape 0.7.0, phase S0a)

| Module | Layer | From |
|---|---|---|
| Rust `marinekit-host`: `frame`, `host`, `mesh`, `store`, `units`, `note`, `draw`, `fonts`, `pdf`, `assembly`, `invalid`, WIT bindings | 2 | Shipshape 0.6.0 plugin |
| Python `marinekit.units`, `marinekit.frame` | 1 | Shipshape 0.6.0 |
| Python `marinekit.cad` | 2 | Shipshape 0.6.0 |
| `energy` (Rust and Python) | 1 | New (EL1, battery thread) |

## What moved in Shipshape 0.8.0, step 1

| Module | Layer | From |
|---|---|---|
| Rust `marinekit-host`: `files` (the `exports` grant, `write`, `stem`), `extents`, `tables`, `dialog`, `cfd` | 2 | Shipshape 0.7.0 plugin |
| Python `marinekit.cfd` (OpenFOAM case writer and forces import) | 1 (no SolidCraft calls) | `shipshape.cfd` |
| Python `marinekit.tools`: `hosts`, `workshop`, `package` | tools | Shipshape `plugin/hosts.py`, `plugin/workshop.py`, `plugin/build.sh`, `plugin/package.sh` |
| Reusable workflow `.github/workflows/plugin-release.yml` | tools | Shipshape `.github/workflows/release.yml` |

Each plugin gives its own names to the moved code: the extents box names (`extents::BoxNames`),
the list of analysis entries (`tables::keep`, `tables::export_tables`), the dialog table and
entry lists (`dialog::Dialogs`), and the note titles and texts. `note` keeps only the note kit
(`fit`, `show_at`, `show`, `result`); the Shipshape note texts went back to Shipshape. The CFD
case writer still writes the Shipshape names (`shipshape-openfoam/1`, `shipshape-cfd.json`):
Subshape S3a adds the one-phase case and the names of each plugin.

## What moved in Shipshape 0.8.0, step 2 (the floating core)

| Module | Layer | From |
|---|---|---|
| Rust `marinekit-host`: `hydro` (the hull and the upright waterplane cut), `stab` (the inclined cut, equilibrium, GZ), `criteria` (spline and engine), `loading`, `damage` (core) | 2 | Shipshape 0.7.0 plugin |
| Python `marinekit.hydrostatics` (the hull and the cut helpers), `marinekit.stability` (equilibrium, GZ, deck edge), `marinekit.loading`, `marinekit.damage` (core), `marinekit.assembly` | 2 | `shipshape.hydrostatics`, `.stability`, `.loading`, `.damage`, `.assembly` |
| Python `marinekit.criteria` (spline, checks, engine) | 1 | `shipshape.criteria` |

What stays in Shipshape: the upright hydrostatic table and its notes, the Bonjean curves, the KN
table, the stability of a condition against a set, the criteria sets (IS Code 2.2 and 2.3 with the
weather kinds, 46 CFR 42.20-12, ISO 12217) and the note texts. `criteria::check_set` (Rust) and
`criteria.assess(..., sets=, other=)` (Python) take the plugin's set and its own kinds.
`loading::merge_with` takes the plugin's own keys of a loading file (Shipshape: `iso12217`).

The Rust `stab` module always cuts the whole hull with the inclined waterplane. SolidCraft 0.65 and
newer refuse some cuts of a half hull. Until v0.4.2, SolidCraft 0.62 got the half-hull cut, and the
host feature `host-0-65` changed to the whole-hull cut. SolidCraft 0.62 left the supported versions
on 31 Dec 2026, so the feature is gone. **A plugin must remove `host-0-65` from its `Cargo.toml` and
its `plugin/hosts.json` when it pins a marinekit with this change**: Cargo refuses a feature that
marinekit does not have.

SolidCraft keeps only the last 16 checkpoints and drops the oldest first (seen on 0.62 and 0.68).
`host::guarded` drops its checkpoint after a good run (`host::forget`). In v0.4.2 it left it, and
a run with many analyses (the Subshape report) lost its own first checkpoint.

`marinekit.cad.SOLIDCRAFT_VERSIONS` is the SolidCraft versions that marinekit is tested with
(0.68, 0.75 and 0.79 since 31 Dec 2026). The `plugin/hosts.json` of each plugin must name the same
versions (`tests/test_hosts.py` of the plugin checks it).

The role keys of `assembly` (Rust and Python) are still `shipshape.role`, `shipshape.mass_kg` and
`shipshape.cg_mm`. Subshape reads its own roles.

## What moved in Shipshape 0.8.0, step 3 (reports)

| Module | Layer | From |
|---|---|---|
| Rust `marinekit-host`: `booklet` (`book_pdf`: the sheets of a booklet drawing as one PDF; `wrap`), `compare` (baselines, the compare and its drawing), `plots` (the stability and loading result drawings), `sheets` (the tank calibration tables drawing) | 2 | Shipshape 0.7.0 plugin |
| Python `marinekit.compare` (records, weight groups, the loading data of an assembly, the report) | 2 | `shipshape.compare` |

Each drawing takes its name from the plugin (Shipshape: "Shipshape stability", "Shipshape
loading", "Shipshape tanks", "Shipshape compare"). What stays in Shipshape: the booklet's
contents (which entries make its sheets, the cover and the instructions to the master), the runs
of the conditions of a baseline (they need a criteria set), the other result drawings, the lines
plan and the arrangement.

### The tools in a plugin repository

The plugin keeps `plugin/hosts.py`, `plugin/workshop.py`, `plugin/build.sh` and
`plugin/package.sh` as short files that call `marinekit.tools` with the plugin's id, so the
commands do not change. Its `release.yml` keeps the triggers and calls
`loganrf/marinekit/.github/workflows/plugin-release.yml@<tag>` (the same tag as the pin). A CI job
that runs `plugin/hosts.py` before the plugin's install installs the pinned marinekit alone
(`pip install --no-deps`): the tools use no third-party package.

Rust `units` is in layer 2 because it reads the Drawing units from the design and formats table
cells. With step 3, the move of Shipshape 0.8.0 is complete (see the Subshape specification).

A plugin that uses `marinekit-host` lists the features for SolidCraft versions in its own crate
and plugin/hosts.json, and passes on the ones that marinekit has (none now; `host-0-65` until v0.4.2).

A cut analysis that fails puts the model back as it was before it (`host::guarded`):
`stab::equilibrium_flooded`, `stab::gz_curve_flooded`, `stab::upright_lcb`, `damage::upright_gm`,
`hydro::upright` and the tank fills of `loading` (`evaluate`, `calibration`). Before, a failed
cut search (for example a craft that is nearly awash) left the hull cut, and the next analysis of
the same run measured the cut pieces (found by Subshape, UW-89). A run that fails is undone by
SolidCraft, so this matters only when a plugin goes on after a failed analysis in the same run.
