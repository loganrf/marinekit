//! The OpenFOAM resistance case (spec CF-01 to CF-11) and the import of its results, as
//! `marinekit.cfd` (Python). The files are the same text as the Python ones (tests compare them).
//! Moved from Shipshape 0.4.0 in Shipshape 0.8.0.
//!
//! openfoam.org 13 (also 11 and 12): `foamRun` with the solver module `incompressibleVoF`, LTS,
//! k-ω SST, wall functions. The hull is fixed at the condition. The case frame: x forward, y to
//! port, z up, origin AP on the waterplane (free surface z = 0). The water flows from the bow.

use serde_json::{Value, json};

use crate::frame::V3;

pub const KNOT: f64 = 1852.0 / 3600.0;
pub const G: f64 = 9.81;
pub const FORMAT: &str = "shipshape-openfoam/1";
const AFT: f64 = 2.5;
const FWD: f64 = 1.0;
const SIDE: f64 = 1.5;
const DEPTH: f64 = 1.5;
const ABOVE: f64 = 0.5;
/// The mean of the forces over the last part of the run (fraction of the iterations).
const AVERAGE: f64 = 0.1;

/// At most 6 decimals, no trailing zeros, as `cfd.fmt`.
pub fn fmt(v: f64) -> String {
    let s = format!("{v:.6}");
    let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s };
    if s == "-0" || s.is_empty() { "0".into() } else { s }
}

pub fn vec(v: &[f64]) -> String {
    format!("({})", v.iter().map(|x| fmt(*x)).collect::<Vec<_>>().join(" "))
}

/// Python's `f"{v:.6e}"`: two exponent digits at least, with a sign.
pub fn sci(v: f64) -> String {
    let s = format!("{v:.6e}");
    let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
    let e: i32 = e.parse().unwrap_or(0);
    format!("{m}e{}{:02}", if e < 0 { '-' } else { '+' }, e.abs())
}

#[derive(Clone, Debug)]
pub struct Setup {
    pub name: String,
    pub l: f64,
    pub b: f64,
    pub t: f64,
    pub s: f64,
    pub x_ap: f64,
    pub x_fp: f64,
    pub speeds: Vec<f64>,
    pub rho: f64,
    pub nu: f64,
    pub half: bool,
    pub cells: f64,
    pub hull_level: u32,
    pub layers: u32,
    pub iterations: u32,
    pub processors: u32,
    pub mesh_study: bool,
    pub design_speed: Option<f64>,
    pub cofr: Option<f64>,
}

impl Setup {
    pub fn check(&self) -> Result<(), (&'static str, &'static str)> {
        if self.speeds.is_empty() {
            return Err(("speeds", "give at least one speed"));
        }
        if self.speeds.iter().any(|v| !(*v > 0.0)) {
            return Err(("speeds", "the speeds must be more than 0"));
        }
        if !(4.0..=200.0).contains(&self.cells) {
            return Err(("cells_per_length", "give 4 to 200 background cells per LWL"));
        }
        if self.hull_level > 8 || self.layers > 10 {
            return Err(("hull_level", "give a hull level from 0 to 8 and 0 to 10 layers"));
        }
        if self.iterations < 10 || self.processors < 1 {
            return Err(("iterations", "give at least 10 iterations and 1 processor"));
        }
        Ok(())
    }

    pub fn design(&self) -> f64 {
        self.design_speed.unwrap_or_else(|| {
            let mut s = self.speeds.clone();
            s.sort_by(|a, b| a.total_cmp(b));
            s[(s.len() - 1) / 2]
        })
    }

    pub fn to_json(&self) -> Value {
        json!({"name": self.name, "L": self.l, "B": self.b, "T": self.t, "S": self.s, "x_ap": self.x_ap, "x_fp": self.x_fp,
               "speeds": self.speeds, "rho": self.rho, "nu": self.nu, "half": self.half, "cells": self.cells,
               "hull_level": self.hull_level, "layers": self.layers, "iterations": self.iterations,
               "processors": self.processors, "mesh_study": self.mesh_study, "design_speed": self.design_speed,
               "cofr": self.cofr})
    }
}

/// Ship-frame points (m) in the case frame, as `cfd.to_case`.
pub fn to_case(p: V3, draft_ap: f64, draft_fp: f64, lpp: f64) -> V3 {
    let th = (draft_ap - draft_fp).atan2(lpp);
    let (c, s) = (th.cos(), th.sin());
    let q = [p[0], p[1], p[2] - draft_ap];
    [q[0] * c - q[2] * s, q[1], q[0] * s + q[2] * c]
}

fn header(cls: &str, obj: &str, location: &str) -> String {
    let loc = if location.is_empty() { String::new() } else { format!("    location    \"{location}\";\n") };
    format!("/*--------------------------------*- C++ -*----------------------------------*\\\n  Written by Shipshape for openfoam.org 13 (foamRun, incompressibleVoF)\n\\*---------------------------------------------------------------------------*/\nFoamFile\n{{\n    format      ascii;\n    class       {cls};\n{loc}    object      {obj};\n}}\n\n")
}

pub struct Domain {
    pub lo: V3,
    pub hi: V3,
    pub n: [i64; 4],
    pub h0: f64,
}

impl Domain {
    pub fn to_json(&self) -> Value {
        json!({"lo": self.lo, "hi": self.hi, "n": self.n, "h0": self.h0, "cells": self.n[0] * self.n[1] * (self.n[2] + self.n[3])})
    }
}

/// Python's round(): halves to even.
fn pyround(v: f64) -> i64 {
    let r = v.round();
    if (v - v.trunc()).abs() == 0.5 { (2.0 * (v / 2.0).round()) as i64 } else { r as i64 }
}

pub fn domain(s: &Setup, cells: f64) -> Domain {
    let l = s.l;
    let lo = [s.x_ap - AFT * l, if s.half { 0.0 } else { -SIDE * l }, -DEPTH * l];
    let hi = [s.x_fp + FWD * l, SIDE * l, ABOVE * l];
    let h0 = l / cells;
    let n = [pyround((hi[0] - lo[0]) / h0).max(1), pyround((hi[1] - lo[1]) / h0).max(1),
             pyround(-lo[2] / h0).max(1), pyround(hi[2] / h0).max(1)];
    Domain { lo, hi, n, h0 }
}

fn block_mesh(d: &Domain, half: bool) -> String {
    let ([x0, y0, z0], [x1, y1, z2]) = (d.lo, d.hi);
    let v = [[x0, y0, z0], [x1, y0, z0], [x1, y1, z0], [x0, y1, z0], [x0, y0, 0.0], [x1, y0, 0.0], [x1, y1, 0.0],
             [x0, y1, 0.0], [x0, y0, z2], [x1, y0, z2], [x1, y1, z2], [x0, y1, z2]];
    let verts = v.iter().map(|p| format!("    {}", vec(p))).collect::<Vec<_>>().join("\n");
    let [nx, ny, nb, na] = d.n;
    let y0f = "(0 1 5 4) (4 5 9 8)";
    let y1f = "(3 7 6 2) (7 11 10 6)";
    let sides = if half {
        format!("    side\n    {{\n        type symmetryPlane;\n        faces ({y1f});\n    }}\n    midPlane\n    {{\n        type symmetryPlane;\n        faces ({y0f});\n    }}\n")
    } else {
        format!("    side\n    {{\n        type symmetryPlane;\n        faces ({y0f} {y1f});\n    }}\n")
    };
    format!("{}convertToMeters 1;\n\nvertices\n(\n{verts}\n);\n\nblocks\n(\n    hex (0 1 2 3 4 5 6 7) ({nx} {ny} {nb}) simpleGrading (1 1 1)\n    hex (4 5 6 7 8 9 10 11) ({nx} {ny} {na}) simpleGrading (1 1 1)\n);\n\nboundary\n(\n    inlet\n    {{\n        type patch;\n        faces ((1 2 6 5) (5 6 10 9));\n    }}\n    outlet\n    {{\n        type patch;\n        faces ((0 4 7 3) (4 8 11 7));\n    }}\n    bottom\n    {{\n        type symmetryPlane;\n        faces ((0 3 2 1));\n    }}\n    atmosphere\n    {{\n        type patch;\n        faces ((8 9 10 11));\n    }}\n{sides});\n",
            header("dictionary", "blockMeshDict", "system"))
}

fn boxes(s: &Setup) -> Vec<(&'static str, u32, V3, V3)> {
    let (l, a, f) = (s.l, s.x_ap, s.x_fp);
    let ylo = |w: f64| if s.half { 0.0 } else { -w };
    let wy = (0.3 * l).max(s.b);
    vec![
        ("kelvin", 1, [a - 1.5 * l, ylo(0.75 * l), -0.3 * l], [f + 0.3 * l, 0.75 * l, 0.15 * l]),
        ("near", 2, [a - 0.5 * l, ylo(wy), -(s.t + 0.1 * l)], [f + 0.15 * l, wy, 0.1 * l]),
        ("surface", 3, [a - 1.0 * l, ylo(0.4 * l), -0.015 * l], [f + 0.2 * l, 0.4 * l, 0.015 * l]),
    ]
}

fn inside_point(d: &Domain) -> V3 {
    let h = d.h0;
    [d.lo[0] + 0.1 * (d.hi[0] - d.lo[0]) + 0.37 * h, d.hi[1] * 0.8 + 0.31 * h, d.lo[2] * 0.6 + 0.29 * h]
}

fn snappy(s: &Setup, d: &Domain) -> String {
    let mut geo = vec!["    hull\n    {\n        type triSurfaceMesh;\n        file \"hull.stl\";\n    }".to_string()];
    let mut regions = Vec::new();
    for (name, level, lo, hi) in boxes(s) {
        geo.push(format!("    {name}\n    {{\n        type searchableBox;\n        min {};\n        max {};\n    }}", vec(&lo), vec(&hi)));
        regions.push(format!("        {name}\n        {{\n            mode inside;\n            level {level};\n        }}"));
    }
    let lv = s.hull_level;
    format!("{}castellatedMesh true;\nsnap            true;\naddLayers       {};\n\ngeometry\n{{\n{}\n}}\n\n\
castellatedMeshControls\n{{\n    maxLocalCells 2000000;\n    maxGlobalCells 20000000;\n    minRefinementCells 0;\n    nCellsBetweenLevels 3;\n    \
features\n    (\n        {{\n            file \"hull.eMesh\";\n            level {lv};\n        }}\n    );\n    \
refinementSurfaces\n    {{\n        hull\n        {{\n            level ({lv} {lv});\n            patchInfo\n            {{\n                type wall;\n            }}\n        }}\n    }}\n    \
refinementRegions\n    {{\n{}\n    }}\n    resolveFeatureAngle 30;\n    insidePoint {};\n    allowFreeStandingZoneFaces true;\n}}\n\n\
snapControls\n{{\n    nSmoothPatch 3;\n    tolerance 2.0;\n    nSolveIter 100;\n    nRelaxIter 5;\n    nFeatureSnapIter 10;\n    explicitFeatureSnap true;\n    implicitFeatureSnap false;\n}}\n\n\
addLayersControls\n{{\n    relativeSizes true;\n    layers\n    {{\n        hull\n        {{\n            nSurfaceLayers {};\n        }}\n    }}\n    \
expansionRatio 1.3;\n    finalLayerThickness 0.5;\n    minThickness 0.1;\n    nGrow 0;\n    featureAngle 60;\n    nRelaxIter 5;\n    nSmoothSurfaceNormals 1;\n    nSmoothNormals 3;\n    \
nSmoothThickness 10;\n    maxFaceThicknessRatio 0.5;\n    maxThicknessToMedialRatio 0.3;\n    minMedianAxisAngle 90;\n    nBufferCellsNoExtrude 0;\n    nLayerIter 50;\n    nRelaxedIter 20;\n}}\n\n\
meshQualityControls\n{{\n    #includeEtc \"caseDicts/mesh/generation/meshQualityDict.cfg\"\n}}\n\ndebug 0;\nmergeTolerance 1e-6;\n",
            header("dictionary", "snappyHexMeshDict", "system"), if s.layers > 0 { "true" } else { "false" }, geo.join("\n"),
            regions.join("\n"), vec(&inside_point(d)), s.layers.max(1))
}

fn surface_features() -> String {
    header("dictionary", "surfaceFeaturesDict", "system")
        + "surfaces (\"hull.stl\");\n\nincludedAngle   150;\n\nsubsetFeatures\n{\n    nonManifoldEdges yes;\n    openEdges       yes;\n}\n"
}

fn fv_schemes() -> String {
    header("dictionary", "fvSchemes", "system") + "ddtSchemes\n{\n    default         localEuler;\n}\n\n\
gradSchemes\n{\n    default         Gauss linear;\n    limitedGrad     cellLimited Gauss linear 1;\n}\n\n\
divSchemes\n{\n    default         none;\n    div(rhoPhi,U)   Gauss linearUpwind grad(U);\n    div(phi,alpha)  Gauss interfaceCompression vanLeer 1;\n    \
div(phi,k)      Gauss linearUpwind limitedGrad;\n    div(phi,omega)  Gauss linearUpwind limitedGrad;\n    div(((rho*nuEff)*dev2(T(grad(U))))) Gauss linear;\n}\n\n\
laplacianSchemes\n{\n    default         Gauss linear corrected;\n}\n\ninterpolationSchemes\n{\n    default         linear;\n}\n\n\
snGradSchemes\n{\n    default         corrected;\n}\n\nwallDist\n{\n    method meshWave;\n}\n"
}

fn fv_solution() -> String {
    header("dictionary", "fvSolution", "system") + "solvers\n{\n    \"alpha.water.*\"\n    {\n        nCorrectors     2;\n        nSubCycles      1;\n        \
MULESCorr       yes;\n        alphaApplyPrevCorr yes;\n        MULES\n        {\n            nIter 1;\n        }\n        \
// the same for openfoam.org 11 and 12\n        nAlphaCorr      2;\n        nAlphaSubCycles 1;\n        nLimiterIter    5;\n        \
solver          smoothSolver;\n        smoother        symGaussSeidel;\n        tolerance       1e-8;\n        relTol          0;\n        minIter         1;\n    }\n\n    \
\"pcorr.*\"\n    {\n        solver          PCG;\n        preconditioner\n        {\n            preconditioner  GAMG;\n            smoother        GaussSeidel;\n            \
tolerance       1e-5;\n            relTol          0;\n        }\n        tolerance       1e-5;\n        relTol          0;\n    }\n\n    \
p_rgh\n    {\n        solver          GAMG;\n        smoother        DIC;\n        tolerance       1e-7;\n        relTol          0.01;\n    }\n\n    \
p_rghFinal\n    {\n        $p_rgh;\n        relTol          0;\n    }\n\n    \
\"(U|k|omega).*\"\n    {\n        solver          smoothSolver;\n        smoother        symGaussSeidel;\n        nSweeps         1;\n        tolerance       1e-7;\n        relTol          0.1;\n        minIter         1;\n    }\n}\n\n\
PIMPLE\n{\n    momentumPredictor   no;\n    nOuterCorrectors    1;\n    nCorrectors         2;\n    nNonOrthogonalCorrectors 0;\n    maxCo               10;\n    maxAlphaCo          1;\n    \
rDeltaTSmoothingCoeff 0.05;\n    rDeltaTDampingCoeff 0.5;\n    nAlphaSpreadIter    0;\n    nAlphaSweepIter     0;\n    maxDeltaT           1;\n}\n\n\
relaxationFactors\n{\n    equations\n    {\n        \".*\" 1;\n    }\n}\n\ncache\n{\n    grad(U);\n}\n"
}

fn decompose(n: u32) -> String {
    header("dictionary", "decomposeParDict", "system") + &format!("numberOfSubdomains {n};\n\nmethod          scotch;\n")
}

fn mesh_control() -> String {
    header("dictionary", "controlDict", "system") + "solver          incompressibleVoF;\n\nstartFrom       startTime;\n\n\
startTime       0;\n\nstopAt          endTime;\n\nendTime         1;\n\ndeltaT          1;\n\n\
writeControl    timeStep;\n\nwriteInterval   1;\n\nwriteFormat     ascii;\n\nwritePrecision  8;\n\ntimeFormat      general;\n\nrunTimeModifiable false;\n"
}

fn run_control(s: &Setup) -> String {
    let n = 25;
    let (x0, x1) = (s.x_ap - 0.5 * s.l, s.x_fp + 0.2 * s.l);
    let y = 0.5 * s.b + 0.05 * s.l;
    let locs = (0..n).map(|i| format!("            {}", vec(&[x0 + (x1 - x0) * i as f64 / (n - 1) as f64, y, 0.0])))
        .collect::<Vec<_>>().join("\n");
    let cofr = s.cofr.unwrap_or(0.5 * (s.x_ap + s.x_fp));
    let write = (s.iterations / 4).max(1);
    format!("{}solver          incompressibleVoF;\n\nstartFrom       latestTime;\n\nstartTime       0;\n\nstopAt          endTime;\n\nendTime         {};\n\ndeltaT          1;\n\n\
writeControl    timeStep;\n\nwriteInterval   {write};\n\npurgeWrite      2;\n\nwriteFormat     binary;\n\nwritePrecision  8;\n\nwriteCompression off;\n\ntimeFormat      general;\n\ntimePrecision   8;\n\n\
runTimeModifiable yes;\n\nfunctions\n{{\n    forces\n    {{\n        type            forces;\n        libs            (\"libforces.so\");\n        patches         (hull);\n        log             on;\n        writeControl    timeStep;\n        \
writeInterval   1;\n        CofR            {};\n    }}\n\n    waveCut\n    {{\n        type            interfaceHeight;\n        libs            (\"libfieldFunctionObjects.so\");\n        \
alpha           alpha.water;\n        writeControl    timeStep;\n        writeInterval   {write};\n        locations\n        (\n{locs}\n        );\n    }}\n}}\n",
            header("dictionary", "controlDict", "system"), s.iterations, vec(&[cofr, 0.0, 0.0]))
}

fn fields(s: &Setup, v: f64) -> Vec<(&'static str, String)> {
    let k = 1.5 * (0.01 * v).powi(2);
    let om = k / (50.0 * s.nu);
    let hull_u = "    hull\n    {\n        type            movingWallVelocity;\n        value           uniform (0 0 0);\n    }\n";
    let f = |cls: &str, obj: &str, dims: &str, internal: &str, body: &str| {
        format!("{}dimensions      {dims};\n\ninternalField   uniform {internal};\n\nboundaryField\n{{\n    #includeEtc \"caseDicts/setConstraintTypes\"\n\n{body}}}\n",
                header(cls, obj, "0"))
    };
    let u = vec(&[-v, 0.0, 0.0]);
    let (kk, oo) = (fmt(k), fmt(om));
    let turb = |val: &str, wall: &str| format!(
        "    inlet\n    {{\n        type            fixedValue;\n        value           uniform {val};\n    }}\n    \
outlet\n    {{\n        type            inletOutlet;\n        inletValue      uniform {val};\n        value           uniform {val};\n    }}\n    \
atmosphere\n    {{\n        type            inletOutlet;\n        inletValue      uniform {val};\n        value           uniform {val};\n    }}\n    \
hull\n    {{\n        type            {wall};\n        value           uniform {val};\n    }}\n");
    vec![
        ("U", f("volVectorField", "U", "[0 1 -1 0 0 0 0]", &u, &format!(
            "    inlet\n    {{\n        type            fixedValue;\n        value           uniform {u};\n    }}\n    \
outlet\n    {{\n        type            outletPhaseMeanVelocity;\n        alpha           alpha.water;\n        UnMean          {};\n        value           uniform {u};\n    }}\n    \
atmosphere\n    {{\n        type            pressureInletOutletVelocity;\n        tangentialVelocity uniform (0 0 0);\n        value           uniform (0 0 0);\n    }}\n{hull_u}", fmt(v)))),
        ("p_rgh", f("volScalarField", "p_rgh", "[1 -1 -2 0 0 0 0]", "0",
            "    inlet\n    {\n        type            fixedFluxPressure;\n        value           uniform 0;\n    }\n    \
outlet\n    {\n        type            zeroGradient;\n    }\n    \
atmosphere\n    {\n        type            prghTotalPressure;\n        p0              uniform 0;\n    }\n    \
hull\n    {\n        type            fixedFluxPressure;\n        value           uniform 0;\n    }\n")),
        ("alpha.water.orig", f("volScalarField", "alpha.water", "[0 0 0 0 0 0 0]", "0",
            "    inlet\n    {\n        type            fixedValue;\n        value           uniform 0;\n    }\n    \
outlet\n    {\n        type            variableHeightFlowRate;\n        lowerBound      0;\n        upperBound      1;\n        value           uniform 0;\n    }\n    \
atmosphere\n    {\n        type            inletOutlet;\n        inletValue      uniform 0;\n        value           uniform 0;\n    }\n    \
hull\n    {\n        type            zeroGradient;\n    }\n")),
        ("k", f("volScalarField", "k", "[0 2 -2 0 0 0 0]", &kk, &turb(&kk, "kqRWallFunction"))),
        ("omega", f("volScalarField", "omega", "[0 0 -1 0 0 0 0]", &oo, &turb(&oo, "omegaWallFunction"))),
        ("nut", f("volScalarField", "nut", "[0 2 -1 0 0 0 0]", "0",
            "    inlet\n    {\n        type            calculated;\n        value           uniform 0;\n    }\n    \
outlet\n    {\n        type            calculated;\n        value           uniform 0;\n    }\n    \
atmosphere\n    {\n        type            calculated;\n        value           uniform 0;\n    }\n    \
hull\n    {\n        type            nutUSpaldingWallFunction;\n        value           uniform 0;\n    }\n")),
    ]
}

fn constant(s: &Setup) -> Vec<(&'static str, String)> {
    vec![
        ("g", header("uniformDimensionedVectorField", "g", "constant") + &format!("dimensions      [0 1 -2 0 0 0 0];\nvalue           (0 0 -{});\n", fmt(G))),
        ("hRef", header("uniformDimensionedScalarField", "hRef", "constant") + "dimensions      [0 1 0 0 0 0 0];\nvalue           0;\n"),
        ("momentumTransport", header("dictionary", "momentumTransport", "constant")
            + "simulationType  RAS;\n\nRAS\n{\n    model           kOmegaSST;\n    turbulence      on;\n    printCoeffs     on;\n}\n"),
        ("phaseProperties", header("dictionary", "phaseProperties", "constant") + "phases          (water air);\n\nsigma           0;\n"),
        ("physicalProperties.water", header("dictionary", "physicalProperties.water", "constant")
            + &format!("viscosityModel  constant;\n\nnu              {};\n\nrho             {};\n", sci(s.nu), fmt(s.rho))),
        ("physicalProperties.air", header("dictionary", "physicalProperties.air", "constant")
            + "viscosityModel  constant;\n\nnu              1.48e-05;\n\nrho             1;\n"),
    ]
}

fn set_fields() -> String {
    header("dictionary", "setFieldsDict", "system") + "defaultFieldValues\n(\n    volScalarFieldValue alpha.water 0\n);\n\nregions\n(\n    \
boxToCell\n    {\n        box (-1e6 -1e6 -1e6) (1e6 1e6 0);\n        fieldValues\n        (\n            volScalarFieldValue alpha.water 1\n        );\n    }\n    \
boxToFace\n    {\n        box (-1e6 -1e6 -1e6) (1e6 1e6 0);\n        fieldValues\n        (\n            volScalarFieldValue alpha.water 1\n        );\n    }\n);\n"
}

const ALLMESH: &str = "#!/bin/sh\n# Makes the mesh. Run from this folder, with the OpenFOAM environment loaded.\ncd \"${0%/*}\" || exit 1\n. \"$WM_PROJECT_DIR/bin/tools/RunFunctions\"\n\n\
runApplication surfaceFeatures\nrunApplication blockMesh\nrunApplication snappyHexMesh -overwrite\nrunApplication checkMesh\n";

/// The end of a run's Allrun: the forces of all its time folders in one file, for cfd-import.
const COPY_FORCES: &str = "for t in $(ls postProcessing/forces | sort -g); do cat \"postProcessing/forces/$t/forces.dat\"; done > forces.dat\n";
/// A run's forces.dat before the run.
pub const NO_FORCES: &str = "# The forces of this run. Allrun copies them here at its end (from postProcessing/forces).\n";

fn allrun_run(mesh: &str, np: u32) -> String {
    let solve = format!("{}{COPY_FORCES}", if np > 1 { "runApplication decomposePar\nrunParallel foamRun\nrunApplication reconstructPar -latestTime\n" } else { "runApplication foamRun\n" });
    format!("#!/bin/sh\n# Runs one speed. The mesh comes from ../{mesh}. Run from this folder, with the OpenFOAM environment loaded.\ncd \"${{0%/*}}\" || exit 1\n. \"$WM_PROJECT_DIR/bin/tools/RunFunctions\"\n\n\
[ -f ../{mesh}/constant/polyMesh/faces ] || {{ echo \"make the mesh first: ../{mesh}/Allmesh\"; exit 1; }}\nrm -rf constant/polyMesh\ncp -r ../{mesh}/constant/polyMesh constant/\ncp 0/alpha.water.orig 0/alpha.water\nrunApplication setFields\n{solve}")
}

fn allrun_top(meshes: &[String], runs: &[String]) -> String {
    let m = meshes.iter().map(|d| format!("(cd {d} && ./Allmesh) || exit 1")).collect::<Vec<_>>().join("\n");
    let r = runs.iter().map(|d| format!("(cd {d} && ./Allrun)")).collect::<Vec<_>>().join("\n");
    format!("#!/bin/sh\n# Makes the meshes, then runs each speed. Load the OpenFOAM environment first\n# (for example: . /opt/openfoam13/etc/bashrc). Then: shipshape cfd-import on this folder.\ncd \"${{0%/*}}\" || exit 1\n\n{m}\n{r}\n")
}

const ALLCLEAN: &str = "#!/bin/sh\n# Removes the meshes and the results. Keeps the inputs.\ncd \"${0%/*}\" || exit 1\nfor d in */; do\n    (cd \"$d\" && rm -rf constant/polyMesh constant/extendedFeatureEdgeMesh constant/geometry/*.eMesh \\\n        processor* postProcessing log.* [1-9]* 0/alpha.water)\ndone\n";

pub struct Plan {
    pub meshes: Vec<Value>,
    pub runs: Vec<Value>,
}

const STUDY: [(&str, f64); 2] = [("coarse", std::f64::consts::FRAC_1_SQRT_2), ("fine", std::f64::consts::SQRT_2)];

pub fn plan(s: &Setup) -> Plan {
    let mut levels: Vec<(String, f64)> = vec![("mesh".into(), 1.0)];
    if s.mesh_study {
        levels.extend(STUDY.iter().map(|(t, f)| (format!("mesh-{t}"), *f)));
    }
    let meshes = levels.iter().map(|(d, f)| json!({"dir": d, "cells_per_length": s.cells * f, "domain": domain(s, s.cells * f).to_json()})).collect();
    let mut runs = Vec::new();
    let mut run = |kn: f64, mesh: &str, tag: &str| {
        let v = kn * KNOT;
        runs.push(json!({"dir": format!("run-{kn:05.2}kn{tag}"), "mesh": mesh, "speed_kn": kn, "U": v,
                         "Fn": v / (G * s.l).sqrt(), "Rn": v * s.l / s.nu}));
    };
    for kn in &s.speeds {
        run(*kn, "mesh", "");
    }
    if s.mesh_study {
        let d = s.design();
        for (t, _) in STUDY {
            run(d, &format!("mesh-{t}"), &format!("-{t}"));
        }
    }
    Plan { meshes, runs }
}

fn readme(s: &Setup, p: &Plan) -> String {
    let mut l: Vec<String> = vec![
        format!("OpenFOAM resistance case for {}, written by Shipshape.", s.name), String::new(),
        "Solver: openfoam.org 13 (also 11 and 12), foamRun with the solver module incompressibleVoF,".into(),
        "local time stepping to a steady state, k-omega SST, wall functions.".into(), String::new(),
        format!("Hull fixed at the condition: LWL {:.3} m, draft {:.3} m, wetted area {:.2} m2.", s.l, s.t, s.s),
        "Case frame: x forward, y to port, z up; origin AP on the waterplane (free surface z = 0).".into(),
        format!("Domain: {}.", if s.half { "port half, symmetry plane at y = 0" } else { "full width" }), String::new(),
        "Meshes:".into(),
    ];
    for m in &p.meshes {
        l.push(format!("  {:<12} h0 = LWL/{:.1}, {} background cells", m["dir"].as_str().unwrap_or(""),
                       m["cells_per_length"].as_f64().unwrap_or(0.0), m["domain"]["cells"]));
    }
    l.push(String::new());
    l.push("Runs:".into());
    for r in &p.runs {
        l.push(format!("  {:<22} {:.2} kn, U {:.3} m/s, Fn {:.3} on {}", r["dir"].as_str().unwrap_or(""),
                       r["speed_kn"].as_f64().unwrap_or(0.0), r["U"].as_f64().unwrap_or(0.0), r["Fn"].as_f64().unwrap_or(0.0),
                       r["mesh"].as_str().unwrap_or("")));
    }
    l.extend(["".into(), "To run all: ./Allrun (meshes, then each speed; a run writes log.* in its folder).".into(),
              format!("Each run does {} LTS iterations. Check that the force in", s.iterations),
              "run-*/postProcessing/forces/0/forces.dat is steady at the end.".into(),
              "Then: shipshape cfd-import <this folder> (or the plugin entry cfd, step import).".into(), String::new(),
              "Results are not from approved software. Check them before design use.".into(), String::new()]);
    l.join("\n")
}

/// The files of the case (path, bytes), as `cfd.case_files`.
pub fn case_files(s: &Setup, stl: &[u8]) -> Vec<(String, Vec<u8>)> {
    let p = plan(s);
    let mut out: Vec<(String, Vec<u8>)> = Vec::new();
    let mut put = |path: String, text: String| out.push((path, text.into_bytes()));
    let mut stls = Vec::new();
    for m in &p.meshes {
        let d = m["dir"].as_str().unwrap_or("mesh");
        let dom = domain(s, m["cells_per_length"].as_f64().unwrap_or(s.cells));
        stls.push(format!("{d}/constant/geometry/hull.stl"));
        put(format!("{d}/system/controlDict"), mesh_control());
        put(format!("{d}/system/blockMeshDict"), block_mesh(&dom, s.half));
        put(format!("{d}/system/snappyHexMeshDict"), snappy(s, &dom));
        put(format!("{d}/system/surfaceFeaturesDict"), surface_features());
        put(format!("{d}/system/fvSchemes"), fv_schemes());
        put(format!("{d}/system/fvSolution"), fv_solution());
        put(format!("{d}/system/decomposeParDict"), decompose(s.processors));
        put(format!("{d}/Allmesh"), ALLMESH.into());
    }
    for r in &p.runs {
        let d = r["dir"].as_str().unwrap_or("run");
        for (k, v) in fields(s, r["U"].as_f64().unwrap_or(0.0)) {
            put(format!("{d}/0/{k}"), v);
        }
        for (k, v) in constant(s) {
            put(format!("{d}/constant/{k}"), v);
        }
        put(format!("{d}/system/controlDict"), run_control(s));
        put(format!("{d}/system/fvSchemes"), fv_schemes());
        put(format!("{d}/system/fvSolution"), fv_solution());
        put(format!("{d}/system/setFieldsDict"), set_fields());
        put(format!("{d}/system/decomposeParDict"), decompose(s.processors));
        put(format!("{d}/Allrun"), allrun_run(r["mesh"].as_str().unwrap_or("mesh"), s.processors));
        put(format!("{d}/forces.dat"), NO_FORCES.into());
    }
    let md: Vec<String> = p.meshes.iter().map(|m| m["dir"].as_str().unwrap_or("").to_string()).collect();
    let rd: Vec<String> = p.runs.iter().map(|r| r["dir"].as_str().unwrap_or("").to_string()).collect();
    put("Allrun".into(), allrun_top(&md, &rd));
    put("Allclean".into(), ALLCLEAN.into());
    put("README.txt".into(), readme(s, &p));
    let desc = json!({"format": FORMAT, "name": s.name, "setup": s.to_json(), "meshes": p.meshes, "runs": p.runs,
                      "frame": "x forward, y to port, z up; origin AP on the waterplane",
                      "note": "Results are not from approved software. Check them before design use."});
    put("shipshape-cfd.json".into(), serde_json::to_string_pretty(&desc).unwrap_or_default() + "\n");
    for path in stls {
        out.push((path, stl.to_vec()));
    }
    out
}

// -- import (CF-10) ----------------------------------------------------------------------------

/// The rows of a forces.dat (time, pressure force, viscous force, pressure moment, viscous moment), as `cfd.read_forces`.
pub fn read_forces(text: &str) -> Vec<[f64; 13]> {
    let mut rows = Vec::new();
    for line in text.lines() {
        let t = line.trim_start();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let v: Result<Vec<f64>, _> = line.replace(['(', ')'], " ").split_whitespace().map(str::parse::<f64>).collect();
        let Ok(v) = v else { continue };
        let row: Vec<f64> = match v.len() {
            13 => v,
            19 => v[0..7].iter().chain(&v[10..16]).copied().collect(),
            _ => continue,
        };
        let mut r = [0.0; 13];
        r.copy_from_slice(&row);
        rows.push(r);
    }
    rows
}

/// RT and CT of a run from its force rows, as `cfd.result`.
pub fn result(setup: &Value, run: &Value, rows: &[[f64; 13]]) -> Value {
    let k = if setup["half"].as_bool().unwrap_or(true) { 2.0 } else { 1.0 };
    let n = rows.len();
    let m = (pyround(n as f64 * AVERAGE).max(1)) as usize;
    let tail = &rows[n.saturating_sub(m)..];
    let c = tail.len() as f64;
    let mean = |f: &dyn Fn(&[f64; 13]) -> f64| tail.iter().map(f).sum::<f64>() / c;
    let fx: Vec<f64> = tail.iter().map(|r| -(r[1] + r[4]) * k).collect();
    let rt = fx.iter().sum::<f64>() / c;
    let rp = -mean(&|r| r[1]) * k;
    let rv = -mean(&|r| r[4]) * k;
    let fz = mean(&|r| r[3] + r[6]) * k;
    let num = |v: &Value| v.as_f64().unwrap_or(0.0);
    let v = num(&run["U"]);
    let q = 0.5 * num(&setup["rho"]) * v * v * num(&setup["S"]);
    let rn = v * num(&setup["L"]) / num(&setup["nu"]);
    let cf = 0.075 / (rn.log10() - 2.0).powi(2);
    let (lo, hi) = fx.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), x| (a.min(*x), b.max(*x)));
    let spread = if rt != 0.0 { (hi - lo) / rt.abs() * 100.0 } else { 0.0 };
    let dir = run["dir"].as_str().unwrap_or("");
    let its = setup["iterations"].as_u64().unwrap_or(0) as usize;
    let mut notes = Vec::new();
    if n < its {
        notes.push(format!("{dir}: {n} of {its} iterations"));
    }
    if spread > 2.0 {
        notes.push(format!("{dir}: RT changes {spread:.1} % over the last {} iterations; run longer", tail.len()));
    }
    json!({"dir": dir, "mesh": run["mesh"], "speed_kn": run["speed_kn"], "U": v, "Fn": run["Fn"], "iterations": n,
           "RT": rt / 1e3, "RP": rp / 1e3, "RV": rv / 1e3, "CT": rt / q, "CF_ittc": cf, "Fz": fz / 1e3, "spread": spread,
           "PE": rt * v / 1e3, "notes": notes})
}

/// The convergence of CT at the design speed on the three meshes, as `cfd.mesh_study`.
pub fn mesh_study(results: &[Value], design: f64) -> Value {
    let at = |m: &str| results.iter().find(|r| r["mesh"] == m && (r["speed_kn"].as_f64().unwrap_or(-1.0) - design).abs() < 1e-9)
        .and_then(|r| r["CT"].as_f64());
    let (Some(s1), Some(s2), Some(s3)) = (at("mesh-fine"), at("mesh"), at("mesh-coarse")) else { return Value::Null };
    let (e21, e32) = (s2 - s1, s3 - s2);
    let mut out = json!({"speed_kn": design, "CT_fine": s1, "CT_medium": s2, "CT_coarse": s3, "R": null, "kind": "",
                         "order": null, "error_fine_pct": null, "CT_extrapolated": null});
    if e32 == 0.0 {
        out["kind"] = json!("no change from coarse to medium");
        return out;
    }
    let r = e21 / e32;
    out["R"] = json!(r);
    if 0.0 < r && r < 1.0 {
        let ratio = std::f64::consts::SQRT_2;
        let p = (1.0 / r).ln() / ratio.ln();
        let d = e21 / (ratio.powf(p) - 1.0);
        out["kind"] = json!("monotonic convergence");
        out["order"] = json!(p);
        out["error_fine_pct"] = json!((d / s1).abs() * 100.0);
        out["CT_extrapolated"] = json!(s1 - d);
    } else if -1.0 < r && r < 0.0 {
        out["kind"] = json!("oscillating convergence");
    } else {
        out["kind"] = json!("divergence");
    }
    out
}
