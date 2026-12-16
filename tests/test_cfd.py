"""The OpenFOAM case writer and the import of its results (spec CF-01 to CF-11), without OpenFOAM."""

import math

import numpy as np
import pytest

from marinekit import cfd


def setup(**kw):
    base = dict(name="wigley", L=2.5, B=0.25, T=0.15625, S=0.93, x_ap=0.0, x_fp=2.5, speeds=[2.782, 3.042],
                rho=998.0, nu=0.982e-6)
    return cfd.Setup(**{**base, **kw})


def test_fmt():
    assert cfd.fmt(1.0) == "1" and cfd.fmt(-0.0000001) == "0" and cfd.fmt(0.1234567) == "0.123457"
    assert cfd.vec([1.5, 0, -2.25]) == "(1.5 0 -2.25)"


def test_to_case_puts_the_waterplane_at_z0():
    # Trim by the stern 0.5 m over 20 m: the drafts at AP and FP go to z = 0.
    P = np.array([[0.0, 0.0, 2.0], [20.0, 1.0, 1.5], [10.0, 0.0, 1.75]])
    Q = cfd.to_case(P, 2.0, 1.5, 20.0)
    assert np.allclose(Q[:, 2], 0.0, atol=1e-12)
    assert Q[1, 1] == 1.0 and Q[1, 0] == pytest.approx(math.hypot(20.0, 0.5))


def test_case_files_and_plan():
    s = setup(mesh_study=True, processors=4)
    files = cfd.case_files(s, b"solid hull\nendsolid hull\n")
    p = cfd.plan(s)
    assert [m["dir"] for m in p.meshes] == ["mesh", "mesh-coarse", "mesh-fine"]
    assert [r["dir"] for r in p.runs] == ["run-02.78kn", "run-03.04kn", "run-02.78kn-coarse", "run-02.78kn-fine"]
    assert s.design == 2.782
    for d in ("mesh", "mesh-coarse", "mesh-fine"):
        assert f"{d}/constant/geometry/hull.stl" in files and f"{d}/system/snappyHexMeshDict" in files
    for r in p.runs:
        for f in ("0/U", "0/p_rgh", "0/alpha.water.orig", "0/k", "0/omega", "0/nut", "constant/g", "system/controlDict",
                  "system/setFieldsDict", "Allrun"):
            assert f"{r['dir']}/{f}" in files
    u = files["run-03.04kn/0/U"]
    v = 3.042 * cfd.KNOT
    assert f"uniform ({cfd.fmt(-v)} 0 0)" in u and f"UnMean          {cfd.fmt(v)};" in u
    assert "runParallel foamRun" in files["run-03.04kn/Allrun"]
    assert "symmetryPlane" in files["mesh/system/blockMeshDict"] and "midPlane" in files["mesh/system/blockMeshDict"]
    # The free surface is a face of the background mesh, and the mesh study's ratio is √2.
    d0, d1 = (cfd.domain(s, m["cells_per_length"]) for m in p.meshes[:2])
    assert d0.lo[2] == -1.5 * s.L and d0.hi[2] == 0.5 * s.L and d0.n[2] == 24 and d0.n[3] == 8
    assert d0.h0 / d1.h0 == pytest.approx(1 / math.sqrt(2))
    full = cfd.case_files(setup(half=False), b"")
    assert "midPlane" not in full["mesh/system/blockMeshDict"]


def test_setup_checks():
    with pytest.raises(ValueError):
        setup(speeds=[])
    with pytest.raises(ValueError):
        setup(cells=2)


FORCES_13 = """# Forces
# CofR          : (1.25 0 0)
# Time          forces(pressure viscous)\tmoments(pressure viscous)
1\t((-1.0 0 10) (-2.0 0 0)) ((0 0 0) (0 0 0))
2\t((-1.2 0 10) (-2.0 0 0)) ((0 0 0) (0 0 0))
"""


def test_read_forces_and_result():
    rows = cfd.read_forces(FORCES_13)
    assert rows.shape == (2, 13)
    por = cfd.read_forces("1 ((-1 0 10) (-2 0 0) (0 0 0)) ((0 0 0) (0 0 0) (0 0 0))\n")
    assert por.shape == (1, 13) and por[0, 4] == -2
    s = setup()
    run = cfd.plan(s).runs[0]
    rows = np.array([[i, -1.0, 0, 10, -2.0, 0, 0, 0, 0, 0, 0, 0, 0] for i in range(1, 101)], dtype=float)
    r = cfd.result(cfd.asdict(s), run, rows)
    # Half domain: the whole hull has twice the force.
    assert r.RT == pytest.approx(6.0e-3) and r.RP == pytest.approx(2.0e-3) and r.RV == pytest.approx(4.0e-3)
    q = 0.5 * s.rho * run["U"] ** 2 * s.S
    assert r.CT == pytest.approx(6.0 / q) and r.Fz == pytest.approx(0.02)
    assert r.spread == 0 and r.notes == ["run-02.78kn: 100 of 2000 iterations"]


def test_mesh_study():
    def rr(mesh, ct):
        return cfd.RunResult("d", mesh, 9.0, 4.6, 0.27, 100, 1, 0, 0, ct, 0, 0, 0, 0)
    out = cfd.mesh_study([rr("mesh-fine", 4.00e-3), rr("mesh", 4.10e-3), rr("mesh-coarse", 4.30e-3)], 9.0)
    assert out["R"] == pytest.approx(0.5) and out["kind"] == "monotonic convergence"
    assert out["order"] == pytest.approx(2.0)
    assert out["CT_extrapolated"] == pytest.approx(4.00e-3 - 0.1e-3 / (2 ** 1 - 1))
    assert cfd.mesh_study([rr("mesh-fine", 4.0e-3), rr("mesh", 4.1e-3), rr("mesh-coarse", 3.9e-3)], 9.0)["kind"] == "oscillating convergence"
    assert cfd.mesh_study([rr("mesh", 4.1e-3)], 9.0) is None
