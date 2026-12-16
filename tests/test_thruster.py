"""Thrusters from a data sheet (EL2). V-12 uses the Blue Robotics T200 public performance data
(September 2019), 16 V and 20 V sheets, in tests/data (see tests/data/README.md)."""

from pathlib import Path

import pytest

from marinekit.thruster import KGF, KNOT, Thruster, read_rows, thruster_points

DATA = Path(__file__).parent / "data"


def t200(volts: int, v_max: float = 8.0) -> Thruster:
    return Thruster.from_csv((DATA / f"t200-{volts}v.csv").read_text(), v_max=v_max, voltage=volts)


def test_v12_bollard_points_come_back():
    """20 V: the thrust rises with power in the data, so each forward row comes back exactly."""
    rows, _ = read_rows((DATA / "t200-20v.csv").read_text())
    th = t200(20)
    assert not any("smoothed" in n for n in th.notes)
    assert any("no forward thrust" in n for n in th.notes)
    # The low rows give the power in whole watts, so some rows share a power: those give their mean.
    by_power: dict[float, list] = {}
    for p, t, n in rows:
        by_power.setdefault(p, []).append((t, n))
    for p, tn in by_power.items():
        assert th.thrust_at(0.0, p) == pytest.approx(sum(t for t, _ in tn) / len(tn), rel=1e-12)
        assert th.rpm_at(p) == pytest.approx(sum(n for _, n in tn) / len(tn), rel=1e-12)
    assert sum(len(v) == 1 for v in by_power.values()) > 60
    assert th.max_thrust == pytest.approx(6.72223344 * KGF, rel=1e-5)


def test_noisy_data_is_smoothed_to_rise():
    th = t200(16)
    assert all(b >= a for a, b in zip(th.thrust, th.thrust[1:]))
    assert all(b >= a for a, b in zip(th.rpm, th.rpm[1:]))
    assert all(b > a for a, b in zip(th.power, th.power[1:]))
    assert th.power[0] == 0 and th.thrust[0] == 0


def test_thrust_drops_linearly_to_the_pitch_speed():
    th = t200(20, v_max=6.0)
    p = th.max_power
    vm = 6.0 * KNOT
    assert th.thrust_at(vm / 2, p) == pytest.approx(th.max_thrust / 2, rel=1e-12)
    assert th.thrust_at(vm, p) == 0
    # At half the rpm, the pitch speed is half.
    half = next(q for q in th.power if th.rpm_at(q) >= th.rpm[-1] / 2)
    assert th.vmax_at(half) == pytest.approx(vm * th.rpm_at(half) / th.rpm[-1], rel=1e-12)


def test_power_for_and_smooth_sweep():
    """V-12: a speed sweep of a small USV gives a power curve that rises with no step."""
    th = t200(16, v_max=7.0)
    rows = [{"speed": v / 10, "rt": 0.004 * (v / 10) ** 2} for v in range(5, 41)]   # kN
    pts = thruster_points(rows, th, margin=0)
    powers = [q.power_w for q in pts if q.power_w is not None]
    assert len(powers) >= 20
    assert all(b > a for a, b in zip(powers, powers[1:]))
    steps = [b - a for a, b in zip(powers, powers[1:])]
    assert max(steps) < 6 * (sum(steps) / len(steps))
    for q in pts:
        if q.power_w is not None:
            assert th.thrust_at(q.speed * KNOT, q.power_w) == pytest.approx(q.thrust * 1e3, rel=1e-6)
    assert any("cannot give the thrust" in n for q in pts for n in q.notes) or pts[-1].power_w is not None


def test_cannot_give_the_thrust():
    th = t200(16, v_max=7.0)
    (q,) = thruster_points([{"speed": 6.9, "rt": 0.05}], th)
    assert q.power_w is None and q.pb_kw is None and "cannot give" in q.notes[0]


def test_count_wake_and_margin():
    th = t200(16, v_max=7.0)
    (a,) = thruster_points([{"speed": 2.0, "rt": 0.02}], th, margin=0)
    (b,) = thruster_points([{"speed": 2.0, "rt": 0.02}], Thruster.from_csv((DATA / "t200-16v.csv").read_text(), 7.0, count=2),
                           w=0.1, t=0.05, margin=15)
    assert b.thrust == pytest.approx(0.02 * 1.15 / (0.95 * 2), rel=1e-12)
    assert a.pb_kw == pytest.approx(a.power_w / 1e3)
    assert b.pb_kw == pytest.approx(2 * b.power_w / 1e3)
    with pytest.raises(ValueError):
        thruster_points([{"speed": 1, "rt": 0.01}], th, w=1.2)


def test_speed_table():
    st = "speed_kn,power_w,thrust_n\n0,0,0\n0,100,20\n0,400,50\n4,0,0\n4,100,10\n4,400,40\n"
    th = Thruster.from_csv("power_w,thrust_n\n50,10\n100,20\n400,50\n", v_max=8, speed_table=st)
    assert th.power_for(15.0, 2 * KNOT) == pytest.approx(0.5 * 75 + 0.5 * 150)
    assert th.power_for(45.0, 4 * KNOT) is None


def test_bad_tables():
    with pytest.raises(ValueError, match="header"):
        Thruster.from_csv("watts,newtons\n1,2\n2,3\n3,4\n", v_max=5)
    with pytest.raises(ValueError, match="at least 3"):
        Thruster.from_csv("power_w,thrust_n\n1,2\n", v_max=5)
    with pytest.raises(ValueError, match="not numbers"):
        Thruster.from_csv("power_w,thrust_n\n1,2\nx,3\n3,4\n", v_max=5)
    with pytest.raises(ValueError, match="v_max"):
        Thruster.from_csv("power_w,thrust_n\n1,2\n2,3\n3,4\n", v_max=0)
    th = Thruster.from_csv("power_kw,thrust_kn\n0.1,0.02\n0.2,0.03\n0.4,0.05\n", v_max=5)
    assert th.max_power == pytest.approx(400) and th.max_thrust == pytest.approx(50)
    assert th.rpm is None and th.vmax_at(th.max_power) == pytest.approx(5 * KNOT)


def test_rust_agreement():
    """The Rust test v12_bollard_points_and_python_agreement uses the same number."""
    assert t200(20).power_for(40.0, 1.5) == pytest.approx(583.37596136, rel=1e-6)
