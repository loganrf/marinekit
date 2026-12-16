"""The floating core on a SolidCraft box barge (layer 2): equilibrium, GZ, a tank and a damage case.

Needs the ``host`` extra (SolidCraft). Shipshape's suite has the full validation (V-01, V-03 and
the others); this test checks that the moved code runs from marinekit.
"""

from __future__ import annotations

import math

import pytest

pytest.importorskip("solidcraft")

from marinekit.cad import Cad  # noqa: E402
from marinekit.damage import Compartment, damaged_equilibrium  # noqa: E402
from marinekit.hydrostatics import Hull  # noqa: E402
from marinekit.loading import Condition, Item, Loading, Tank  # noqa: E402
from marinekit.stability import equilibrium, gz_curve  # noqa: E402

RHO = 1.025


@pytest.fixture(scope="module")
def barge(tmp_path_factory):
    with Cad.headless(allow_paths=[tmp_path_factory.mktemp("mk")]) as cad:
        cad.box("Barge", 20000, 6000, 3000, [0.0, -3000.0, 0.0])
        yield cad, Hull(bodies=["Barge"])


def test_equilibrium_and_gz(barge):
    cad, hull = barge
    f = equilibrium(cad, hull, 180.0 * RHO, 10.0, 0.0, 2.0)
    assert f.draft == pytest.approx(1.5, abs=1e-3)
    assert abs(f.heel) < 0.05 and abs(f.trim_angle) < 0.05
    c = gz_curve(cad, hull, 180.0 * RHO, 10.0, 0.0, 2.0, heels=[0, 5, 10])
    # Wall-sided: GZ = sin φ (GM + BM tan² φ / 2), GM = KB + BM - KG = 0.75 + 2.0 - 2.0.
    bm = 20 * 6 ** 3 / 12 / 180.0
    for p in c.points[1:]:
        phi = math.radians(p.heel)
        assert p.gz == pytest.approx(math.sin(phi) * (0.75 + bm - 2.0 + bm * math.tan(phi) ** 2 / 2), abs=2e-3)


def test_tank_and_damage(barge):
    cad, hull = barge
    load = Loading(items=[Item(name="Barge steel", mass=100.0, lcg=10.0, tcg=0.0, vcg=1.5)],
                   tanks=[Tank(name="FW", box={"x": [2.0, 4.0], "z": [0.0, 2.0]}, density=1.0)],
                   conditions=[Condition(name="Half", items=["Barge steel"], fills={"FW": 50})])
    r = load.evaluate(cad, hull, "Half")
    assert r.displacement == pytest.approx(100.0 + 0.5 * 2 * 6 * 2, rel=1e-6)
    assert r.fsm == pytest.approx(1.0 * 2 * 6 ** 3 / 12, rel=1e-3)
    fl = damaged_equilibrium(cad, hull, [Compartment(name="ER", box={"x": [8.0, 12.0]}, permeability=1.0)],
                             r.displacement, r.lcg, r.tcg, r.kg_fluid)
    # Lost buoyancy: the waterplane is 16 m long, not 20 m.
    assert fl.draft == pytest.approx(r.displacement / RHO / (16 * 6), abs=2e-3)
