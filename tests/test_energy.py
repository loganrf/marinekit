import math

import pytest

from marinekit.energy import Battery, CHEMISTRY, Drive, battery_range, energy_point, parse_eta


def test_v10_hand_calculation():
    """V-10: 10 kWh LFP, 48 V, DoD 80 %, reserve 0, k = 1, constant efficiencies, hotel 300 W."""
    b = Battery(10.0, voltage=48, chemistry="lfp", dod=80, reserve=0, peukert=1.0, eta_bus=1.0)
    d = Drive(motor_eta=0.9, ctrl_eta=0.95, hotel=0.3, margin=0)
    rows = [{"speed": 1.0, "pb_kw": 0.03}, {"speed": 2.0, "pb_kw": 0.2}, {"speed": 4.0, "pb_kw": 0.8}]
    r = battery_range(rows, b, d)
    for row, q in zip(rows, r.points):
        p = row["pb_kw"] / (0.9 * 0.95) + 0.3
        assert q.p_draw_kw == pytest.approx(p, rel=1e-12)
        assert q.endurance_h == pytest.approx(8.0 / p, rel=1e-12)
        assert q.range_nm == pytest.approx(8.0 / p * row["speed"], rel=1e-12)
        assert q.current_a == pytest.approx(1000 * p / 48, rel=1e-12)
        assert q.energy_per_nm == pytest.approx(p / row["speed"], rel=1e-12)
    # e at 1, 2, 4 kn: 0.3351, 0.2670, 0.3089 kWh/nm -> fitted minimum between 1 and 4 kn
    assert r.best_range["from_fit"] and 1 < r.best_range["speed_kn"] < 4
    assert r.best_range["range_nm"] == pytest.approx(8.0 / r.best_range["energy_per_nm"], rel=1e-12)
    assert r.best_range["speed_kn"] == pytest.approx(2.6468417, rel=1e-6)   # same as the Rust test


def test_presets_and_defaults():
    for chem, pre in CHEMISTRY.items():
        b = Battery.preset(chem, 5.0)
        assert b.dod == pre["dod"] and b.c_rate == pre["c_rate"] and b.peukert == pre["peukert"]
        assert set(b.defaults) == {"dod", "c_rate", "peukert", "rated_hours"}
    b = Battery(5.0, chemistry="NMC", dod=70)
    assert b.dod == 70 and "dod" not in b.defaults
    with pytest.raises(ValueError):
        Battery(5.0, chemistry="nicd")
    with pytest.raises(ValueError):
        Battery(5.0, soh=40)


def test_peukert_k1_is_energy_over_power():
    b = Battery(2.0, voltage=24, peukert=1.0, reserve=0, dod=100)
    assert b.endurance(0.5) == pytest.approx(4.0)


def test_lead_acid_peukert_and_low_current_cap():
    b = Battery(1.2, voltage=12, chemistry="lead", dod=100, reserve=0)   # 100 Ah, C20 = 5 A
    # At 5 A (60 W) the rated time: 20 h. At 0.5x the rated current no gain above E/P.
    assert b.endurance(0.06) == pytest.approx(20.0)
    assert b.endurance(0.03) == pytest.approx(40.0)
    # At 20 A (240 W): H (Ir/I)^k = 20 * 0.25^1.2
    assert b.endurance(0.24) == pytest.approx(20 * 0.25 ** 1.2)
    assert b.endurance(0.24) < 1.2 / 0.24


def test_efficiency_pairs():
    assert parse_eta("0.9") == 0.9
    pairs = parse_eta("100:0.92, 10:0.80, 50:0.92")
    assert pairs == [(10, 0.80), (50, 0.92), (100, 0.92)]
    d = Drive(motor_rated=10, motor_eta=pairs, ctrl_eta=1, margin=0)
    assert d.eta_at(30)[0] == pytest.approx(0.86)
    eta, note = d.eta_at(5)
    assert eta == 0.80 and "below load 10" in note
    eta, note = d.eta_at(120)
    assert eta == 0.92 and "above load 100" in note
    with pytest.raises(ValueError):
        Drive(motor_eta="10:0.8,50:0.9")     # pairs need the rated power
    with pytest.raises(ValueError):
        parse_eta("10:0.8, 10:0.9")
    with pytest.raises(ValueError):
        parse_eta("50:1.2")


def test_notes_rating_and_c_rate():
    b = Battery(1.0, c_rate=1.0)
    d = Drive(motor_rated=1.0, margin=15)
    q = energy_point(5.0, 1.0, b, d)
    assert any("motor rated power" in n for n in q.notes)
    assert any("continuous discharge limit" in n for n in q.notes)
    assert q.motor_load_pct == pytest.approx(115)


def test_electrical_power_path():
    b = Battery(1.0, eta_bus=1.0)
    d = Drive(electrical=True, hotel=0.01, margin=15, motor_eta=0.5)
    q = energy_point(2.0, 0.1, b, d)
    assert q.p_draw_kw == pytest.approx(0.11) and q.eta_motor == 1.0 and q.motor_load_pct is None


def test_best_range_at_end_gives_note():
    b = Battery(1.0)
    d = Drive()
    rows = [{"speed": v, "pb_kw": 0.01 * v ** 3} for v in (1, 2, 3)]     # no hotel: e rises with speed
    r = battery_range(rows, b, d)
    assert r.best_range["speed_kn"] == 1 and not r.best_range["from_fit"]
    assert any("end of the speed range" in n for n in r.notes)


def test_hotel_moves_best_range_speed_up():
    rows = [{"speed": v / 20, "pb_kw": 0.02 * (v / 20) ** 3} for v in range(1, 201)]
    lo = battery_range(rows, Battery(5.0), Drive(hotel=0.02)).best_range["speed_kn"]
    hi = battery_range(rows, Battery(5.0), Drive(hotel=0.2)).best_range["speed_kn"]
    assert hi > lo
    # For P = a V^3 + h (no margin effect on the shape) the minimum of P/V is at V = (h / 2a')^(1/3)
    a = 0.02 * 1.15 / (0.92 * 0.97)
    assert lo == pytest.approx((0.02 / (2 * a)) ** (1 / 3), rel=0.005)


def test_rows_from_objects_and_skips():
    class P:
        def __init__(self, speed, pb_kw):
            self.speed, self.pb_kw = speed, pb_kw
    r = battery_range([P(3, 0.5), P(1, None), P(2, 0.2)], Battery(1.0), Drive())
    assert [q.speed for q in r.points] == [2, 3]
    with pytest.raises(ValueError):
        battery_range([], Battery(1.0), Drive())
    assert not math.isnan(r.points[0].range_nm)


# -- battery sizing (EL3, V-13) ----------------------------------------------------------------------

from marinekit.energy import size_battery  # noqa: E402


@pytest.mark.parametrize("chem,target", [("lfp", 20.0), ("nmc", 60.0), ("lead", 5.0), ("lead", 200.0)])
def test_v13_sizing_round_trip(chem, target):
    """The sized battery, run back through the range, gives the target range (both Peukert branches)."""
    b = Battery(1.0, voltage=48, chemistry=chem, c_rate=20)
    d = Drive(motor_eta=0.9, ctrl_eta=0.95, hotel=0.3)
    s = size_battery(4.0, 2.0, target, b, d)
    assert not s.c_rate_sets_size
    assert s.range_nm == pytest.approx(target, rel=1e-9)
    se = {"lfp": 120, "nmc": 160, "lead": 35}[chem]
    assert s.mass_kg == pytest.approx(1000 * s.energy_kwh / se, rel=1e-12)


def test_sizing_c_rate_and_inputs():
    b = Battery(1.0, chemistry="lead")          # C 0.2
    s = size_battery(4.0, 2.0, 1.0, b, Drive(), specific_energy=40, energy_density=90)
    assert s.c_rate_sets_size and s.range_nm > 1.0
    assert s.energy_kwh == pytest.approx(s.p_draw_kw / 0.2, rel=1e-12)
    assert any("C-rate limit" in n for n in s.notes)
    assert s.mass_kg == pytest.approx(s.energy_kwh * 25, rel=1e-12)
    with pytest.raises(ValueError):
        size_battery(4.0, 2.0, 0.0, b, Drive())
    # The same numbers as the Rust test sizing_matches_python.
    s = size_battery(5.0, 3.0, 30.0, Battery(1.0, voltage=48, chemistry="lfp"), Drive(hotel=0.2))
    assert s.energy_kwh == pytest.approx(SIZING_RUST, rel=1e-9)


SIZING_RUST = 30.733026314764157
