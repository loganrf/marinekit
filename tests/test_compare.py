"""marinekit.compare: the weight groups of a baseline (no SolidCraft call).

marinekit.compare is layer 2 (it imports marinekit.cad), so the module needs SolidCraft installed.
"""

import pytest

pytest.importorskip("solidcraft")

from marinekit.compare import LIMITS, _change, group_name  # noqa: E402


def test_group_names():
    assert group_name({"name": "Estimate: Hull structure"}) == "Hull structure"
    assert group_name({"name": "Assembly: Machinery"}) == "Machinery"
    assert group_name({"name": "Steel", "weight_group": "Hull structure"}) == "Hull structure"


def test_change_and_limits():
    assert _change(10.0, 11.0) == 1.0
    assert _change(None, 1.0) is None
    assert LIMITS == {"mass_pct": 5.0, "draft_m": 0.05, "gmt_pct": 10.0}
