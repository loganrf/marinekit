"""marinekit.criteria: the GZ spline and the criteria engine (layer 1, no SolidCraft)."""

from __future__ import annotations

import math

import pytest

from marinekit.criteria import Check, Spline, assess, load_set

HEELS = [float(h) for h in range(0, 95, 5)]
GZ = [0.5 * math.sin(math.radians(h)) for h in HEELS]
SET = {"name": "Test set", "note": "n", "criteria": [
    {"id": "a", "text": "Area 0° to 30°", "kind": "area", "from": 0, "to": 30, "min": 0.055},
    {"id": "b", "kind": "gz_max_from", "from": 30, "min": 0.2},
    {"id": "c", "kind": "angle_of_max_gz", "min": 25},
    {"id": "d", "kind": "gm0", "min": 0.6},
    {"id": "e", "kind": "gz_at", "at": 30, "min": 0.2},
]}


def test_spline():
    sp = Spline(HEELS, GZ)
    assert sp(32.5) == pytest.approx(0.5 * math.sin(math.radians(32.5)), abs=1e-4)
    assert sp.integral(0, 30) == pytest.approx(0.5 * (1 - math.cos(math.radians(30))) / math.radians(1), rel=1e-4)


def test_engine():
    a = assess(HEELS, GZ, 0.5, SET, condition="c1")
    by = {c.id: c for c in a.checks}
    assert by["a"].value == pytest.approx(0.5 * (1 - math.cos(math.radians(30))), rel=1e-4)
    assert by["c"].value == pytest.approx(90.0, abs=0.2) and by["c"].flag == "edge"
    assert by["e"].value == pytest.approx(0.25, abs=1e-6)
    assert not by["d"].passed and not a.passed
    assert a.set_name == "Test set" and a.condition == "c1"


def test_other_kinds_and_named_sets():
    extra = {"name": "x", "criteria": [{"id": "w", "kind": "mine", "min": 0}]}
    with pytest.raises(ValueError):
        assess(HEELS, GZ, 0.5, extra)
    mine = Check(id="w", text="w", value=1.0, limit=0.0, unit="", margin=1.0, passed=True)
    a = assess(HEELS, GZ, 0.5, "x", sets={"x": extra}, other=lambda c: mine if c["kind"] == "mine" else None)
    assert a.checks == [mine]
    assert load_set("x", {"x": extra}) is extra
