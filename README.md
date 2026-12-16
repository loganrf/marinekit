# marinekit

**Human Note: This is AI slop, full stop. I started this project to assist with my other personal projects, but do not take it as a polished product or trust it implicitly for any use-case.**

**Provenance:** an AI model (Claude, from Anthropic, through Claude Code) writes almost all of the
code, tests and documents in this repository. Logan gives the requirements and the decisions, and
reviews and merges the pull requests. Do not use the results for design approval, class, flag or
safety decisions without an independent check.

The code that two SolidCraft plugins share:
[Shipshape](https://github.com/loganrf/shipshape) (naval architecture of surface craft) and
[Subshape](https://github.com/loganrf/subshape) (submerged craft: AUVs, ROVs, submarines).

marinekit has two layers. Layer 1 makes no SolidCraft calls (units, energy, friction, seawater).
Layer 2 is the SolidCraft host layer (WIT bindings, host calls, frame, mesh, assembly, drawing
kit). See [docs/layout.md](docs/layout.md).

Status (16 Dec 2026): phase S0a. The host layer (WIT bindings, host calls, frame, mesh, units,
notes, drawing kit, assembly) moved here from Shipshape 0.6.0. Shipshape 0.7.0 uses it.
Shipshape 0.8.0 moves more shared code here: the extents, table export, dialog units, the OpenFOAM
case writer and the plugin tools (`marinekit.tools`, the reusable release workflow) in step 1;
the floating core (waterplane cut, equilibrium and GZ, criteria engine, loading, damage) in step 2;
the booklet PDF, compare and the shared drawings in step 3.
