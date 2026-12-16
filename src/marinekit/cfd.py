"""An OpenFOAM resistance case for the hull (spec CF-01 to CF-11), and the import of its results.

The case is for openfoam.org 13 (also 11 and 12): the solver module ``incompressibleVoF`` of
``foamRun``, with local time stepping (LTS) to a steady state, k-ω SST and wall functions.
It follows the DTCHull tutorial of openfoam.org.

- The hull is fixed at the floating position of the condition (draft and trim). Free sinkage
  and trim are not in this version: the case gives the vertical force and the pitch moment.
- The case frame: x forward, y to port, z up. The origin is AP on the waterplane, so the free
  surface is at z = 0. The water flows from the bow to the stern (U = -V in x).
- The domain is the port half (y ≥ 0, a symmetry plane at y = 0) or the full width. The STL
  is the full hull; snappyHexMesh keeps the part in the domain.
- The background mesh has cubes of size h0 = LWL / n. snappyHexMesh refines boxes for the
  Kelvin wake, the near field and the free surface, and the hull surface.
- One mesh, and one run for each speed. The mesh study (CF-11) adds a coarse and a fine mesh
  (h0 ratio √2) and runs the design speed on them.

``case_files`` gives the files as text (the STL as bytes). ``read_results`` reads the forces
of the runs and gives RT and CT. :func:`mesh_study` gives the convergence ratio of the study.

The Rust crate ``marinekit-host`` (module ``cfd``) writes the same files; the Shipshape plugin
entry ``export-cfd`` uses it. Moved from ``shipshape.cfd`` (Shipshape 0.4.0) in Shipshape 0.8.0.
Results are not from approved software. Check them before design use.
"""

from __future__ import annotations

import json
import math
from dataclasses import asdict, dataclass, field  # noqa: F401 (asdict: also for callers)
from pathlib import Path
from typing import Sequence

import numpy as np

KNOT = 1852 / 3600
G = 9.81
FORMAT = "shipshape-openfoam/1"
#: The mesh study: background cells per LWL of the coarse and fine meshes, relative to the base.
STUDY = (("coarse", 1 / math.sqrt(2)), ("fine", math.sqrt(2)))
#: The domain, in LWL: astern of the waterline, ahead of it, to the side, below and above.
AFT, FWD, SIDE, DEPTH, ABOVE = 2.5, 1.0, 1.5, 1.5, 0.5


def fmt(v: float) -> str:
    """A number for the dictionaries: at most 6 decimals, no trailing zeros (the plugin does the same)."""
    s = f"{v:.6f}".rstrip("0").rstrip(".")
    return "0" if s in ("-0", "") else s


def vec(v: Sequence[float]) -> str:
    return "(" + " ".join(fmt(x) for x in v) + ")"


@dataclass
class Setup:
    """The inputs of the case (m, m², kg/m³, m²/s, knots). x_ap and x_fp are the ends of the
    waterline in the case frame."""

    name: str
    L: float
    B: float
    T: float
    S: float
    x_ap: float
    x_fp: float
    speeds: list[float]
    rho: float = 1025.0
    nu: float = 1.1883e-6
    half: bool = True
    cells: float = 16.0        # background cells per LWL
    hull_level: int = 4        # refinement level of the hull surface
    layers: int = 3            # prism layers on the hull (0: none)
    iterations: int = 2000     # LTS iterations
    processors: int = 1
    mesh_study: bool = False
    design_speed: float | None = None  # knots, for the mesh study; None: the middle speed
    cofr: float | None = None  # x of the moment centre; None: middle of the waterline

    def __post_init__(self) -> None:
        if not self.speeds:
            raise ValueError("give at least one speed")
        if min(self.speeds) <= 0:
            raise ValueError("the speeds must be more than 0")
        if not 4 <= self.cells <= 200:
            raise ValueError("give 4 to 200 background cells per LWL")
        if not 0 <= self.hull_level <= 8 or not 0 <= self.layers <= 10:
            raise ValueError("give a hull level from 0 to 8 and 0 to 10 layers")
        if self.iterations < 10 or self.processors < 1:
            raise ValueError("give at least 10 iterations and 1 processor")

    @property
    def design(self) -> float:
        if self.design_speed is not None:
            return self.design_speed
        s = sorted(self.speeds)
        return s[(len(s) - 1) // 2]


# -- geometry ----------------------------------------------------------------------------------

def to_case(points: np.ndarray, draft_ap: float, draft_fp: float, lpp: float) -> np.ndarray:
    """Ship-frame points (m) in the case frame: the waterplane through the drafts at AP (x = 0)
    and FP (x = lpp) becomes z = 0, and x stays along the ship's x axis."""
    th = math.atan2(draft_ap - draft_fp, lpp)   # trim by the stern > 0
    c, s = math.cos(th), math.sin(th)
    p = np.asarray(points, dtype=float) - np.array([0.0, 0.0, draft_ap])
    return np.column_stack([p[:, 0] * c - p[:, 2] * s, p[:, 1], p[:, 0] * s + p[:, 2] * c])


def stl_ascii(name: str, points: np.ndarray, tris: np.ndarray) -> bytes:
    """An ASCII STL of a triangle mesh (m)."""
    P = np.asarray(points, dtype=float)
    out = [f"solid {name}"]
    for a, b, c in np.asarray(tris, dtype=int):
        n = np.cross(P[b] - P[a], P[c] - P[a])
        ln = float(np.linalg.norm(n))
        n = n / ln if ln > 0 else n
        out.append(f"facet normal {n[0]:.6e} {n[1]:.6e} {n[2]:.6e}\n outer loop")
        for v in (P[a], P[b], P[c]):
            out.append(f"  vertex {v[0]:.6e} {v[1]:.6e} {v[2]:.6e}")
        out.append(" endloop\nendfacet")
    out.append(f"endsolid {name}\n")
    return "\n".join(out).encode()


# -- the dictionaries --------------------------------------------------------------------------

def header(cls: str, obj: str, location: str = "") -> str:
    loc = f"    location    \"{location}\";\n" if location else ""
    return ("/*--------------------------------*- C++ -*----------------------------------*\\\n"
            "  Written by Shipshape for openfoam.org 13 (foamRun, incompressibleVoF)\n"
            "\\*---------------------------------------------------------------------------*/\n"
            f"FoamFile\n{{\n    format      ascii;\n    class       {cls};\n{loc}    object      {obj};\n}}\n\n")


@dataclass
class Domain:
    lo: list[float]
    hi: list[float]
    n: list[int]           # cells in x, y, z below and z above the free surface
    h0: float

    def as_dict(self) -> dict:
        return asdict(self) | {"cells": self.n[0] * self.n[1] * (self.n[2] + self.n[3])}


def domain(s: Setup, cells: float) -> Domain:
    L = s.L
    lo = [s.x_ap - AFT * L, 0.0 if s.half else -SIDE * L, -DEPTH * L]
    hi = [s.x_fp + FWD * L, SIDE * L, ABOVE * L]
    h0 = L / cells
    n = [max(1, round((hi[0] - lo[0]) / h0)), max(1, round((hi[1] - lo[1]) / h0)),
         max(1, round(-lo[2] / h0)), max(1, round(hi[2] / h0))]
    return Domain(lo, hi, n, h0)


def block_mesh(d: Domain, half: bool) -> str:
    (x0, y0, z0), (x1, y1, z2) = d.lo, d.hi
    v = [(x0, y0, z0), (x1, y0, z0), (x1, y1, z0), (x0, y1, z0),
         (x0, y0, 0.0), (x1, y0, 0.0), (x1, y1, 0.0), (x0, y1, 0.0),
         (x0, y0, z2), (x1, y0, z2), (x1, y1, z2), (x0, y1, z2)]
    verts = "\n".join(f"    {vec(p)}" for p in v)
    nx, ny, nb, na = d.n
    y0_faces = "(0 1 5 4) (4 5 9 8)"
    y1_faces = "(3 7 6 2) (7 11 10 6)"
    if half:
        sides = (f"    side\n    {{\n        type symmetryPlane;\n        faces ({y1_faces});\n    }}\n"
                 f"    midPlane\n    {{\n        type symmetryPlane;\n        faces ({y0_faces});\n    }}\n")
    else:
        sides = f"    side\n    {{\n        type symmetryPlane;\n        faces ({y0_faces} {y1_faces});\n    }}\n"
    return (header("dictionary", "blockMeshDict", "system") +
            "convertToMeters 1;\n\nvertices\n(\n" + verts + "\n);\n\nblocks\n(\n"
            f"    hex (0 1 2 3 4 5 6 7) ({nx} {ny} {nb}) simpleGrading (1 1 1)\n"
            f"    hex (4 5 6 7 8 9 10 11) ({nx} {ny} {na}) simpleGrading (1 1 1)\n);\n\nboundary\n(\n"
            "    inlet\n    {\n        type patch;\n        faces ((1 2 6 5) (5 6 10 9));\n    }\n"
            "    outlet\n    {\n        type patch;\n        faces ((0 4 7 3) (4 8 11 7));\n    }\n"
            "    bottom\n    {\n        type symmetryPlane;\n        faces ((0 3 2 1));\n    }\n"
            "    atmosphere\n    {\n        type patch;\n        faces ((8 9 10 11));\n    }\n"
            + sides + ");\n")


def boxes(s: Setup) -> list[tuple[str, int, list[float], list[float]]]:
    """The refinement boxes: name, level, min and max corners."""
    L, a, f = s.L, s.x_ap, s.x_fp
    ylo = (lambda w: 0.0 if s.half else -w)
    wy = max(0.3 * L, s.B)
    return [
        ("kelvin", 1, [a - 1.5 * L, ylo(0.75 * L), -0.3 * L], [f + 0.3 * L, 0.75 * L, 0.15 * L]),
        ("near", 2, [a - 0.5 * L, ylo(wy), -(s.T + 0.1 * L)], [f + 0.15 * L, wy, 0.1 * L]),
        ("surface", 3, [a - 1.0 * L, ylo(0.4 * L), -0.015 * L], [f + 0.2 * L, 0.4 * L, 0.015 * L]),
    ]


def inside_point(d: Domain) -> list[float]:
    """A point in the water, far from the hull and not on a cell face."""
    h = d.h0
    return [d.lo[0] + 0.1 * (d.hi[0] - d.lo[0]) + 0.37 * h, d.hi[1] * 0.8 + 0.31 * h, d.lo[2] * 0.6 + 0.29 * h]


def snappy(s: Setup, d: Domain) -> str:
    geo = ["    hull\n    {\n        type triSurfaceMesh;\n        file \"hull.stl\";\n    }"]
    regions = []
    for name, level, lo, hi in boxes(s):
        geo.append(f"    {name}\n    {{\n        type searchableBox;\n        min {vec(lo)};\n        max {vec(hi)};\n    }}")
        regions.append(f"        {name}\n        {{\n            mode inside;\n            level {level};\n        }}")
    lv = s.hull_level
    return (header("dictionary", "snappyHexMeshDict", "system") +
            f"castellatedMesh true;\nsnap            true;\naddLayers       {'true' if s.layers else 'false'};\n\n"
            "geometry\n{\n" + "\n".join(geo) + "\n}\n\n"
            "castellatedMeshControls\n{\n    maxLocalCells 2000000;\n    maxGlobalCells 20000000;\n"
            "    minRefinementCells 0;\n    nCellsBetweenLevels 3;\n"
            f"    features\n    (\n        {{\n            file \"hull.eMesh\";\n            level {lv};\n        }}\n    );\n"
            f"    refinementSurfaces\n    {{\n        hull\n        {{\n            level ({lv} {lv});\n"
            "            patchInfo\n            {\n                type wall;\n            }\n        }\n    }\n"
            "    refinementRegions\n    {\n" + "\n".join(regions) + "\n    }\n"
            f"    resolveFeatureAngle 30;\n    insidePoint {vec(inside_point(d))};\n"
            "    allowFreeStandingZoneFaces true;\n}\n\n"
            "snapControls\n{\n    nSmoothPatch 3;\n    tolerance 2.0;\n    nSolveIter 100;\n    nRelaxIter 5;\n"
            "    nFeatureSnapIter 10;\n    explicitFeatureSnap true;\n    implicitFeatureSnap false;\n}\n\n"
            "addLayersControls\n{\n    relativeSizes true;\n"
            f"    layers\n    {{\n        hull\n        {{\n            nSurfaceLayers {max(s.layers, 1)};\n        }}\n    }}\n"
            "    expansionRatio 1.3;\n    finalLayerThickness 0.5;\n    minThickness 0.1;\n    nGrow 0;\n"
            "    featureAngle 60;\n    nRelaxIter 5;\n    nSmoothSurfaceNormals 1;\n    nSmoothNormals 3;\n"
            "    nSmoothThickness 10;\n    maxFaceThicknessRatio 0.5;\n    maxThicknessToMedialRatio 0.3;\n"
            "    minMedianAxisAngle 90;\n    nBufferCellsNoExtrude 0;\n    nLayerIter 50;\n    nRelaxedIter 20;\n}\n\n"
            "meshQualityControls\n{\n    #includeEtc \"caseDicts/mesh/generation/meshQualityDict.cfg\"\n}\n\n"
            "debug 0;\nmergeTolerance 1e-6;\n")


SURFACE_FEATURES = (header("dictionary", "surfaceFeaturesDict", "system") +
                    "surfaces (\"hull.stl\");\n\nincludedAngle   150;\n\nsubsetFeatures\n{\n"
                    "    nonManifoldEdges yes;\n    openEdges       yes;\n}\n")

FV_SCHEMES = (header("dictionary", "fvSchemes", "system") +
              "ddtSchemes\n{\n    default         localEuler;\n}\n\n"
              "gradSchemes\n{\n    default         Gauss linear;\n    limitedGrad     cellLimited Gauss linear 1;\n}\n\n"
              "divSchemes\n{\n    default         none;\n"
              "    div(rhoPhi,U)   Gauss linearUpwind grad(U);\n"
              "    div(phi,alpha)  Gauss interfaceCompression vanLeer 1;\n"
              "    div(phi,k)      Gauss linearUpwind limitedGrad;\n"
              "    div(phi,omega)  Gauss linearUpwind limitedGrad;\n"
              "    div(((rho*nuEff)*dev2(T(grad(U))))) Gauss linear;\n}\n\n"
              "laplacianSchemes\n{\n    default         Gauss linear corrected;\n}\n\n"
              "interpolationSchemes\n{\n    default         linear;\n}\n\n"
              "snGradSchemes\n{\n    default         corrected;\n}\n\n"
              "wallDist\n{\n    method meshWave;\n}\n")

FV_SOLUTION = (header("dictionary", "fvSolution", "system") +
               "solvers\n{\n"
               "    \"alpha.water.*\"\n    {\n        nCorrectors     2;\n        nSubCycles      1;\n"
               "        MULESCorr       yes;\n        alphaApplyPrevCorr yes;\n        MULES\n        {\n            nIter 1;\n        }\n"
               "        // the same for openfoam.org 11 and 12\n        nAlphaCorr      2;\n        nAlphaSubCycles 1;\n        nLimiterIter    5;\n"
               "        solver          smoothSolver;\n        smoother        symGaussSeidel;\n"
               "        tolerance       1e-8;\n        relTol          0;\n        minIter         1;\n    }\n\n"
               "    \"pcorr.*\"\n    {\n        solver          PCG;\n        preconditioner\n        {\n"
               "            preconditioner  GAMG;\n            smoother        GaussSeidel;\n"
               "            tolerance       1e-5;\n            relTol          0;\n        }\n"
               "        tolerance       1e-5;\n        relTol          0;\n    }\n\n"
               "    p_rgh\n    {\n        solver          GAMG;\n        smoother        DIC;\n"
               "        tolerance       1e-7;\n        relTol          0.01;\n    }\n\n"
               "    p_rghFinal\n    {\n        $p_rgh;\n        relTol          0;\n    }\n\n"
               "    \"(U|k|omega).*\"\n    {\n        solver          smoothSolver;\n        smoother        symGaussSeidel;\n"
               "        nSweeps         1;\n        tolerance       1e-7;\n        relTol          0.1;\n        minIter         1;\n    }\n}\n\n"
               "PIMPLE\n{\n    momentumPredictor   no;\n    nOuterCorrectors    1;\n    nCorrectors         2;\n"
               "    nNonOrthogonalCorrectors 0;\n    maxCo               10;\n    maxAlphaCo          1;\n"
               "    rDeltaTSmoothingCoeff 0.05;\n    rDeltaTDampingCoeff 0.5;\n    nAlphaSpreadIter    0;\n"
               "    nAlphaSweepIter     0;\n    maxDeltaT           1;\n}\n\n"
               "relaxationFactors\n{\n    equations\n    {\n        \".*\" 1;\n    }\n}\n\n"
               "cache\n{\n    grad(U);\n}\n")


def decompose(n: int) -> str:
    return header("dictionary", "decomposeParDict", "system") + f"numberOfSubdomains {n};\n\nmethod          scotch;\n"


def mesh_control() -> str:
    return (header("dictionary", "controlDict", "system") +
            "solver          incompressibleVoF;\n\nstartFrom       startTime;\n\n"
            "startTime       0;\n\nstopAt          endTime;\n\nendTime         1;\n\ndeltaT          1;\n\n"
            "writeControl    timeStep;\n\nwriteInterval   1;\n\nwriteFormat     ascii;\n\n"
            "writePrecision  8;\n\ntimeFormat      general;\n\nrunTimeModifiable false;\n")


def run_control(s: Setup) -> str:
    n = 25
    x0, x1 = s.x_ap - 0.5 * s.L, s.x_fp + 0.2 * s.L
    y = 0.5 * s.B + 0.05 * s.L
    locs = "\n".join(f"            {vec([x0 + (x1 - x0) * i / (n - 1), y, 0.0])}" for i in range(n))
    cofr = s.cofr if s.cofr is not None else 0.5 * (s.x_ap + s.x_fp)
    write = max(1, s.iterations // 4)
    return (header("dictionary", "controlDict", "system") +
            "solver          incompressibleVoF;\n\nstartFrom       latestTime;\n\n"
            f"startTime       0;\n\nstopAt          endTime;\n\nendTime         {s.iterations};\n\ndeltaT          1;\n\n"
            f"writeControl    timeStep;\n\nwriteInterval   {write};\n\npurgeWrite      2;\n\nwriteFormat     binary;\n\n"
            "writePrecision  8;\n\nwriteCompression off;\n\ntimeFormat      general;\n\ntimePrecision   8;\n\n"
            "runTimeModifiable yes;\n\nfunctions\n{\n"
            "    forces\n    {\n        type            forces;\n        libs            (\"libforces.so\");\n"
            "        patches         (hull);\n        log             on;\n        writeControl    timeStep;\n"
            f"        writeInterval   1;\n        CofR            {vec([cofr, 0.0, 0.0])};\n    }}\n\n"
            "    waveCut\n    {\n        type            interfaceHeight;\n        libs            (\"libfieldFunctionObjects.so\");\n"
            f"        alpha           alpha.water;\n        writeControl    timeStep;\n        writeInterval   {write};\n"
            "        locations\n        (\n" + locs + "\n        );\n    }\n}\n")


def fields(s: Setup, v: float) -> dict[str, str]:
    """The files in 0/ for a speed v (m/s)."""
    k = 1.5 * (0.01 * v) ** 2
    om = k / (50 * s.nu)
    hull_u = "    hull\n    {\n        type            movingWallVelocity;\n        value           uniform (0 0 0);\n    }\n"
    cons = "    #includeEtc \"caseDicts/setConstraintTypes\"\n"

    def f(cls, obj, dims, internal, body):
        return (header(cls, obj, "0") + f"dimensions      {dims};\n\ninternalField   uniform {internal};\n\n"
                "boundaryField\n{\n" + cons + "\n" + body + "}\n")

    u = vec([-v, 0.0, 0.0])
    return {
        "U": f("volVectorField", "U", "[0 1 -1 0 0 0 0]", u,
               f"    inlet\n    {{\n        type            fixedValue;\n        value           uniform {u};\n    }}\n"
               f"    outlet\n    {{\n        type            outletPhaseMeanVelocity;\n        alpha           alpha.water;\n"
               f"        UnMean          {fmt(v)};\n        value           uniform {u};\n    }}\n"
               "    atmosphere\n    {\n        type            pressureInletOutletVelocity;\n"
               "        tangentialVelocity uniform (0 0 0);\n        value           uniform (0 0 0);\n    }\n" + hull_u),
        "p_rgh": f("volScalarField", "p_rgh", "[1 -1 -2 0 0 0 0]", "0",
                   "    inlet\n    {\n        type            fixedFluxPressure;\n        value           uniform 0;\n    }\n"
                   "    outlet\n    {\n        type            zeroGradient;\n    }\n"
                   "    atmosphere\n    {\n        type            prghTotalPressure;\n        p0              uniform 0;\n    }\n"
                   "    hull\n    {\n        type            fixedFluxPressure;\n        value           uniform 0;\n    }\n"),
        "alpha.water.orig": f("volScalarField", "alpha.water", "[0 0 0 0 0 0 0]", "0",
                              "    inlet\n    {\n        type            fixedValue;\n        value           uniform 0;\n    }\n"
                              "    outlet\n    {\n        type            variableHeightFlowRate;\n        lowerBound      0;\n"
                              "        upperBound      1;\n        value           uniform 0;\n    }\n"
                              "    atmosphere\n    {\n        type            inletOutlet;\n        inletValue      uniform 0;\n"
                              "        value           uniform 0;\n    }\n"
                              "    hull\n    {\n        type            zeroGradient;\n    }\n"),
        "k": f("volScalarField", "k", "[0 2 -2 0 0 0 0]", fmt(k),
               f"    inlet\n    {{\n        type            fixedValue;\n        value           uniform {fmt(k)};\n    }}\n"
               f"    outlet\n    {{\n        type            inletOutlet;\n        inletValue      uniform {fmt(k)};\n        value           uniform {fmt(k)};\n    }}\n"
               f"    atmosphere\n    {{\n        type            inletOutlet;\n        inletValue      uniform {fmt(k)};\n        value           uniform {fmt(k)};\n    }}\n"
               f"    hull\n    {{\n        type            kqRWallFunction;\n        value           uniform {fmt(k)};\n    }}\n"),
        "omega": f("volScalarField", "omega", "[0 0 -1 0 0 0 0]", fmt(om),
                   f"    inlet\n    {{\n        type            fixedValue;\n        value           uniform {fmt(om)};\n    }}\n"
                   f"    outlet\n    {{\n        type            inletOutlet;\n        inletValue      uniform {fmt(om)};\n        value           uniform {fmt(om)};\n    }}\n"
                   f"    atmosphere\n    {{\n        type            inletOutlet;\n        inletValue      uniform {fmt(om)};\n        value           uniform {fmt(om)};\n    }}\n"
                   f"    hull\n    {{\n        type            omegaWallFunction;\n        value           uniform {fmt(om)};\n    }}\n"),
        "nut": f("volScalarField", "nut", "[0 2 -1 0 0 0 0]", "0",
                 "    inlet\n    {\n        type            calculated;\n        value           uniform 0;\n    }\n"
                 "    outlet\n    {\n        type            calculated;\n        value           uniform 0;\n    }\n"
                 "    atmosphere\n    {\n        type            calculated;\n        value           uniform 0;\n    }\n"
                 "    hull\n    {\n        type            nutUSpaldingWallFunction;\n        value           uniform 0;\n    }\n"),
    }


def constant(s: Setup) -> dict[str, str]:
    return {
        "g": header("uniformDimensionedVectorField", "g", "constant") +
             f"dimensions      [0 1 -2 0 0 0 0];\nvalue           (0 0 -{fmt(G)});\n",
        "hRef": header("uniformDimensionedScalarField", "hRef", "constant") +
                "dimensions      [0 1 0 0 0 0 0];\nvalue           0;\n",
        "momentumTransport": header("dictionary", "momentumTransport", "constant") +
                             "simulationType  RAS;\n\nRAS\n{\n    model           kOmegaSST;\n    turbulence      on;\n    printCoeffs     on;\n}\n",
        "phaseProperties": header("dictionary", "phaseProperties", "constant") + "phases          (water air);\n\nsigma           0;\n",
        "physicalProperties.water": header("dictionary", "physicalProperties.water", "constant") +
                                    f"viscosityModel  constant;\n\nnu              {s.nu:.6e};\n\nrho             {fmt(s.rho)};\n",
        "physicalProperties.air": header("dictionary", "physicalProperties.air", "constant") +
                                  "viscosityModel  constant;\n\nnu              1.48e-05;\n\nrho             1;\n",
    }


SET_FIELDS = (header("dictionary", "setFieldsDict", "system") +
              "defaultFieldValues\n(\n    volScalarFieldValue alpha.water 0\n);\n\nregions\n(\n"
              "    boxToCell\n    {\n        box (-1e6 -1e6 -1e6) (1e6 1e6 0);\n"
              "        fieldValues\n        (\n            volScalarFieldValue alpha.water 1\n        );\n    }\n"
              "    boxToFace\n    {\n        box (-1e6 -1e6 -1e6) (1e6 1e6 0);\n"
              "        fieldValues\n        (\n            volScalarFieldValue alpha.water 1\n        );\n    }\n);\n")

ALLMESH = """#!/bin/sh
# Makes the mesh. Run from this folder, with the OpenFOAM environment loaded.
cd "${0%/*}" || exit 1
. "$WM_PROJECT_DIR/bin/tools/RunFunctions"

runApplication surfaceFeatures
runApplication blockMesh
runApplication snappyHexMesh -overwrite
runApplication checkMesh
"""


#: The end of a run's Allrun: the forces of all its time folders in one file, for cfd-import.
COPY_FORCES = ("for t in $(ls postProcessing/forces | sort -g); do cat \"postProcessing/forces/$t/forces.dat\"; done > forces.dat\n")
#: A run's forces.dat before the run.
NO_FORCES = "# The forces of this run. Allrun copies them here at its end (from postProcessing/forces).\n"


def allrun_run(mesh: str, np_: int) -> str:
    solve = ("runApplication decomposePar\nrunParallel foamRun\nrunApplication reconstructPar -latestTime\n"
             if np_ > 1 else "runApplication foamRun\n") + COPY_FORCES
    return f"""#!/bin/sh
# Runs one speed. The mesh comes from ../{mesh}. Run from this folder, with the OpenFOAM environment loaded.
cd "${{0%/*}}" || exit 1
. "$WM_PROJECT_DIR/bin/tools/RunFunctions"

[ -f ../{mesh}/constant/polyMesh/faces ] || {{ echo "make the mesh first: ../{mesh}/Allmesh"; exit 1; }}
rm -rf constant/polyMesh
cp -r ../{mesh}/constant/polyMesh constant/
cp 0/alpha.water.orig 0/alpha.water
runApplication setFields
{solve}"""


def allrun_top(meshes: list[str], runs: list[str]) -> str:
    m = "\n".join(f"(cd {d} && ./Allmesh) || exit 1" for d in meshes)
    r = "\n".join(f"(cd {d} && ./Allrun)" for d in runs)
    return f"""#!/bin/sh
# Makes the meshes, then runs each speed. Load the OpenFOAM environment first
# (for example: . /opt/openfoam13/etc/bashrc). Then: shipshape cfd-import on this folder.
cd "${{0%/*}}" || exit 1

{m}
{r}
"""


ALLCLEAN = """#!/bin/sh
# Removes the meshes and the results. Keeps the inputs.
cd "${0%/*}" || exit 1
for d in */; do
    (cd "$d" && rm -rf constant/polyMesh constant/extendedFeatureEdgeMesh constant/geometry/*.eMesh \\
        processor* postProcessing log.* [1-9]* 0/alpha.water)
done
"""


@dataclass
class Plan:
    meshes: list[dict] = field(default_factory=list)   # dir, cells, domain
    runs: list[dict] = field(default_factory=list)     # dir, mesh, speed_kn, U, Fn, Rn


def plan(s: Setup) -> Plan:
    p = Plan()
    levels = [("mesh", 1.0)] + ([(f"mesh-{t}", f) for t, f in STUDY] if s.mesh_study else [])
    for d, f in levels:
        p.meshes.append({"dir": d, "cells_per_length": s.cells * f, "domain": domain(s, s.cells * f).as_dict()})

    def run(kn, mesh, tag=""):
        v = kn * KNOT
        p.runs.append({"dir": f"run-{kn:05.2f}kn{tag}", "mesh": mesh, "speed_kn": kn, "U": v,
                       "Fn": v / math.sqrt(G * s.L), "Rn": v * s.L / s.nu})

    for kn in s.speeds:
        run(kn, "mesh")
    if s.mesh_study:
        for t, _ in STUDY:
            run(s.design, f"mesh-{t}", f"-{t}")
    return p


def readme(s: Setup, p: Plan) -> str:
    lines = [f"OpenFOAM resistance case for {s.name}, written by Shipshape.", "",
             "Solver: openfoam.org 13 (also 11 and 12), foamRun with the solver module incompressibleVoF,",
             "local time stepping to a steady state, k-omega SST, wall functions.",
             "",
             f"Hull fixed at the condition: LWL {s.L:.3f} m, draft {s.T:.3f} m, wetted area {s.S:.2f} m2.",
             "Case frame: x forward, y to port, z up; origin AP on the waterplane (free surface z = 0).",
             f"Domain: {'port half, symmetry plane at y = 0' if s.half else 'full width'}.", "",
             "Meshes:"]
    for m in p.meshes:
        lines.append(f"  {m['dir']:12s} h0 = LWL/{m['cells_per_length']:.1f}, {m['domain']['cells']} background cells")
    lines += ["", "Runs:"]
    for r in p.runs:
        lines.append(f"  {r['dir']:22s} {r['speed_kn']:.2f} kn, U {r['U']:.3f} m/s, Fn {r['Fn']:.3f} on {r['mesh']}")
    lines += ["", "To run all: ./Allrun (meshes, then each speed; a run writes log.* in its folder).",
              f"Each run does {s.iterations} LTS iterations. Check that the force in",
              "run-*/postProcessing/forces/0/forces.dat is steady at the end.",
              "Then: shipshape cfd-import <this folder> (or the plugin entry cfd, step import).", "",
              "Results are not from approved software. Check them before design use.", ""]
    return "\n".join(lines)


def case_files(s: Setup, stl: bytes) -> dict[str, str | bytes]:
    """The files of the case, by path relative to the case folder."""
    p = plan(s)
    out: dict[str, str | bytes] = {}
    for m in p.meshes:
        d = m["dir"]
        dom = domain(s, m["cells_per_length"])
        out[f"{d}/constant/geometry/hull.stl"] = stl
        out[f"{d}/system/controlDict"] = mesh_control()
        out[f"{d}/system/blockMeshDict"] = block_mesh(dom, s.half)
        out[f"{d}/system/snappyHexMeshDict"] = snappy(s, dom)
        out[f"{d}/system/surfaceFeaturesDict"] = SURFACE_FEATURES
        out[f"{d}/system/fvSchemes"] = FV_SCHEMES
        out[f"{d}/system/fvSolution"] = FV_SOLUTION
        out[f"{d}/system/decomposeParDict"] = decompose(s.processors)
        out[f"{d}/Allmesh"] = ALLMESH
    for r in p.runs:
        d = r["dir"]
        for k, v in fields(s, r["U"]).items():
            out[f"{d}/0/{k}"] = v
        for k, v in constant(s).items():
            out[f"{d}/constant/{k}"] = v
        out[f"{d}/system/controlDict"] = run_control(s)
        out[f"{d}/system/fvSchemes"] = FV_SCHEMES
        out[f"{d}/system/fvSolution"] = FV_SOLUTION
        out[f"{d}/system/setFieldsDict"] = SET_FIELDS
        out[f"{d}/system/decomposeParDict"] = decompose(s.processors)
        out[f"{d}/Allrun"] = allrun_run(r["mesh"], s.processors)
        out[f"{d}/forces.dat"] = NO_FORCES
    out["Allrun"] = allrun_top([m["dir"] for m in p.meshes], [r["dir"] for r in p.runs])
    out["Allclean"] = ALLCLEAN
    out["README.txt"] = readme(s, p)
    desc = {"format": FORMAT, "name": s.name, "setup": asdict(s), "meshes": p.meshes, "runs": p.runs,
            "frame": "x forward, y to port, z up; origin AP on the waterplane",
            "note": "Results are not from approved software. Check them before design use."}
    out["shipshape-cfd.json"] = json.dumps(desc, indent=2) + "\n"
    return out


def write_case(folder: str | Path, files: dict[str, str | bytes]) -> list[str]:
    root = Path(folder)
    for rel, data in files.items():
        path = root / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        if isinstance(data, bytes):
            path.write_bytes(data)
        else:
            path.write_text(data)
        if path.name in ("Allrun", "Allmesh", "Allclean"):
            path.chmod(0o755)
    return sorted(files)


# -- import (CF-10) ----------------------------------------------------------------------------

#: The mean of the forces over the last part of the run (fraction of the iterations).
AVERAGE = 0.1


def read_forces(text: str) -> np.ndarray:
    """The rows of a forces.dat of openfoam.org 11 to 13, as columns: time, pressure force (3),
    viscous force (3), pressure moment (3), viscous moment (3). A file with porous forces (19
    numbers in a row) also reads; the porous parts are left out."""
    rows = []
    for line in text.splitlines():
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        try:
            v = [float(x) for x in line.replace("(", " ").replace(")", " ").split()]
        except ValueError:
            continue
        if len(v) == 13:
            rows.append(v)
        elif len(v) == 19:
            rows.append(v[0:7] + v[10:16])
    return np.array(rows, dtype=float).reshape(-1, 13)


@dataclass
class RunResult:
    dir: str
    mesh: str
    speed_kn: float
    U: float
    Fn: float
    iterations: int
    RT: float          # kN, whole hull
    RP: float          # kN, pressure part
    RV: float          # kN, viscous part
    CT: float
    CF_ittc: float
    Fz: float          # kN, whole hull, vertical force
    spread: float      # %, (max - min) / mean of RT over the averaged iterations
    PE: float          # kW
    notes: list[str] = field(default_factory=list)

    def as_dict(self) -> dict:
        return asdict(self)


def _forces_file(run: Path) -> Path | None:
    base = run / "postProcessing" / "forces"
    if not base.is_dir():
        return None
    files = sorted(base.glob("*/forces.dat"), key=lambda p: float(p.parent.name) if p.parent.name.replace('.', '', 1).isdigit() else 0)
    return files[-1] if files else None


def result(setup: dict, run: dict, rows: np.ndarray) -> RunResult:
    """RT and CT of a run from its force rows (N, on the meshed part of the hull)."""
    s = setup
    k = 2.0 if s["half"] else 1.0
    n = len(rows)
    tail = rows[max(0, n - max(1, int(round(n * AVERAGE)))):]
    fx = -(tail[:, 1] + tail[:, 4]) * k
    rt = float(fx.mean())
    rp, rv = float(-tail[:, 1].mean() * k), float(-tail[:, 4].mean() * k)
    fz = float((tail[:, 3] + tail[:, 6]).mean() * k)
    v = run["U"]
    q = 0.5 * s["rho"] * v * v * s["S"]
    rn = v * s["L"] / s["nu"]
    cf = 0.075 / (math.log10(rn) - 2) ** 2
    spread = float((fx.max() - fx.min()) / abs(rt) * 100) if rt else 0.0
    notes = []
    if n < s["iterations"]:
        notes.append(f"{run['dir']}: {n} of {s['iterations']} iterations")
    if spread > 2:
        notes.append(f"{run['dir']}: RT changes {spread:.1f} % over the last {len(tail)} iterations; run longer")
    return RunResult(run["dir"], run["mesh"], run["speed_kn"], v, run["Fn"], n, rt / 1e3, rp / 1e3, rv / 1e3,
                     rt / q, cf, fz / 1e3, spread, rt * v / 1e3, notes)


def read_results(folder: str | Path) -> tuple[dict, list[RunResult], list[str]]:
    """The case description and the results of the runs that have forces."""
    root = Path(folder)
    desc = json.loads((root / "shipshape-cfd.json").read_text())
    if desc.get("format") != FORMAT:
        raise ValueError(f"{root}: not a Shipshape OpenFOAM case")
    out, notes = [], []
    for r in desc["runs"]:
        # forces.dat from Allrun; else the solver's own file (a run started by hand).
        own = root / r["dir"] / "forces.dat"
        rows = read_forces(own.read_text()) if own.is_file() else np.zeros((0, 13))
        if not len(rows):
            f = _forces_file(root / r["dir"])
            rows = read_forces(f.read_text()) if f else rows
        if not len(rows):
            notes.append(f"{r['dir']}: no forces yet")
            continue
        res = result(desc["setup"], r, rows)
        out.append(res)
        notes += res.notes
    return desc, out, notes


def mesh_study(results: Sequence[RunResult], design: float) -> dict | None:
    """The convergence of CT on the three meshes at the design speed (ITTC 7.5-03-01-01):
    R = (S2 - S1) / (S3 - S2) with 1 fine, 2 medium, 3 coarse. 0 < R < 1: monotonic convergence;
    then the Richardson estimate of the error of the fine mesh is δ = ε21 / (r^p - 1)."""
    at = {r.mesh: r for r in results if abs(r.speed_kn - design) < 1e-9}
    if not all(m in at for m in ("mesh-fine", "mesh", "mesh-coarse")):
        return None
    s1, s2, s3 = at["mesh-fine"].CT, at["mesh"].CT, at["mesh-coarse"].CT
    e21, e32 = s2 - s1, s3 - s2
    out = {"speed_kn": design, "CT_fine": s1, "CT_medium": s2, "CT_coarse": s3, "R": None,
           "kind": "", "order": None, "error_fine_pct": None, "CT_extrapolated": None}
    if e32 == 0:
        out["kind"] = "no change from coarse to medium"
        return out
    R = e21 / e32
    out["R"] = R
    if 0 < R < 1:
        r = math.sqrt(2)
        p = math.log(1 / R) / math.log(r)
        d = e21 / (r ** p - 1)
        out.update(kind="monotonic convergence", order=p, error_fine_pct=abs(d / s1) * 100, CT_extrapolated=s1 - d)
    elif -1 < R < 0:
        out["kind"] = "oscillating convergence"
    else:
        out["kind"] = "divergence"
    return out


COLUMNS = ["speed_kn", "Fn", "RT", "RP", "RV", "CT", "CF_ittc", "Fz", "PE", "spread", "mesh", "iterations"]
