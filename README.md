# marinekit

The code that two SolidCraft plugins share:
[Shipshape](https://github.com/loganrf/shipshape) (naval architecture of surface craft) and
[Subshape](https://github.com/loganrf/subshape) (submerged craft: AUVs, ROVs, submarines).

marinekit has two layers. Layer 1 makes no SolidCraft calls (units, energy, friction, seawater).
Layer 2 is the SolidCraft host layer (WIT bindings, host calls, frame, mesh, assembly, drawing
kit). See [docs/layout.md](docs/layout.md).

Status (16 Dec 2026): skeleton. The modules move here from Shipshape in phase S0a of the
Subshape specification; Shipshape 0.7.0 uses them.
