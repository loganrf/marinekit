"""Thrusters from a maker's data sheet (EL2, EL-08 and EL-09). Layer 1: no SolidCraft.

A data sheet gives bollard rows (zero speed): the electrical power, the thrust and often the rpm,
at one voltage. The B-series is not correct for small thrusters (blade Rn approximately 1e5 to
3e5), so the thruster is used as the data sheet gives it:

- ``Thruster.from_csv``: reads the rows. Columns are named in the header: ``power_w`` or
  ``power_kw``; ``thrust_n``, ``thrust_kgf`` or ``thrust_kn``; ``rpm`` (optional). Other columns
  (PWM, current, voltage, efficiency) are ignored. Reverse rows (thrust not above 0) are ignored.
  Rows are sorted by power. Measured data can have small steps down; the thrust and the rpm are
  made to rise with power (pool-adjacent-violators), with a note.
- ``thrust_at(va, P)``: the thrust at the advance speed ``va`` (m/s) and power ``P`` (W), with a
  linear drop to zero at the pitch speed:

      T(VA, P) = T0(P) (1 - VA / Vmax(P)),   Vmax(P) = v_max n(P) / n_max   (rpm in the table)
                                                     = v_max sqrt(T0(P) / T0_max)   (no rpm: T0 ~ n^2)

- ``power_for(t, va)``: the power (W) that gives the thrust ``t`` (N) at ``va``, by bisection;
  None when the thruster cannot give it.
- With a ``speed_table`` (maker rows of speed, power and thrust), the power comes from linear
  interpolation in thrust at the two nearest speeds, then in speed, and the bollard model is not used.

The power at speed keeps the bollard power at the same rpm. A propeller that advances takes less
torque, so the power is high: on the safe side. ``thruster_points`` gives a note about this.

Units: W, N, m/s; speeds in kn on input and output (``v_max`` in kn).
"""

from __future__ import annotations

import csv
import io
import math
from dataclasses import asdict, dataclass, field
from typing import Iterable, Sequence

KGF = 9.80665            # N per kgf
KNOT = 1852.0 / 3600.0   # m/s per kn

THRUST_COLUMNS = {"thrust_n": 1.0, "thrust_kgf": KGF, "thrust_kn": 1000.0}
POWER_COLUMNS = {"power_w": 1.0, "power_kw": 1000.0}
SAFE_SIDE_NOTE = "thruster power at speed uses the bollard power at the same rpm: on the safe side"


def _increasing(values: Sequence[float], weights: Sequence[float] | None = None) -> list[float]:
    """The closest non-decreasing sequence (least squares): pool-adjacent-violators."""
    w = list(weights) if weights else [1.0] * len(values)
    blocks: list[list[float]] = []   # [mean, weight, count]
    for v, wt in zip(values, w):
        blocks.append([float(v), wt, 1])
        while len(blocks) > 1 and blocks[-2][0] > blocks[-1][0]:
            m2, w2, c2 = blocks.pop()
            m1, w1, c1 = blocks.pop()
            blocks.append([(m1 * w1 + m2 * w2) / (w1 + w2), w1 + w2, c1 + c2])
    out: list[float] = []
    for m, _, c in blocks:
        out.extend([m] * c)
    return out


def _interp(x: float, xs: Sequence[float], ys: Sequence[float]) -> float:
    """Linear interpolation; the end values outside ``xs``."""
    if x <= xs[0]:
        return ys[0]
    if x >= xs[-1]:
        return ys[-1]
    lo, hi = 0, len(xs) - 1
    while hi - lo > 1:
        mid = (lo + hi) // 2
        if xs[mid] <= x:
            lo = mid
        else:
            hi = mid
    x0, x1 = xs[lo], xs[hi]
    return ys[lo] if x1 == x0 else ys[lo] + (ys[hi] - ys[lo]) * (x - x0) / (x1 - x0)


def _columns(header: Sequence[str]) -> dict[str, int]:
    return {h.strip().lower().replace(" ", "_"): i for i, h in enumerate(header)}


def read_rows(text: str) -> tuple[list[tuple[float, float, float | None]], list[str]]:
    """(power W, thrust N, rpm or None) rows from CSV text with a header row, and notes."""
    rows = [r for r in csv.reader(io.StringIO(text.strip())) if any(c.strip() for c in r)]
    if len(rows) < 2:
        raise ValueError("thruster table: give a header row and at least 3 rows")
    cols = _columns(rows[0])
    pk = next((k for k in POWER_COLUMNS if k in cols), None)
    tk = next((k for k in THRUST_COLUMNS if k in cols), None)
    if pk is None or tk is None:
        raise ValueError("thruster table: the header must name a power column (power_w or power_kw) and a "
                         "thrust column (thrust_n, thrust_kgf or thrust_kn)")
    rk = cols.get("rpm")
    out, notes, skipped = [], [], 0
    for i, r in enumerate(rows[1:], start=2):
        try:
            p = float(r[cols[pk]]) * POWER_COLUMNS[pk]
            t = float(r[cols[tk]]) * THRUST_COLUMNS[tk]
            n = float(r[rk]) if rk is not None and rk < len(r) and r[rk].strip() else None
        except (ValueError, IndexError):
            raise ValueError(f"thruster table: row {i} is not numbers") from None
        if not (math.isfinite(p) and math.isfinite(t)) or p < 0:
            raise ValueError(f"thruster table: row {i} has a bad value")
        if t <= 0:
            skipped += 1
            continue
        out.append((p, t, n))
    if skipped:
        notes.append(f"thruster table: {skipped} rows with no forward thrust are not used")
    return out, notes


@dataclass
class Thruster:
    """One thruster type, ``count`` equal thrusters that push in the travel direction."""

    power: list[float]                 # W, rising, starts at 0
    thrust: list[float]                # N, bollard, not falling
    v_max: float                       # kn, advance speed of zero thrust at full power (pitch speed)
    rpm: list[float] | None = None     # rpm, not falling
    count: int = 1
    voltage: float | None = None       # V of the data sheet (for the note only)
    speed_table: list[tuple[float, float, float]] | None = None   # (speed kn, power W, thrust N)
    notes: list[str] = field(default_factory=list)

    def __post_init__(self) -> None:
        if not 1 <= int(self.count) <= 8:
            raise ValueError("thruster count: 1 to 8")
        if not self.v_max > 0:
            raise ValueError("thruster v_max must be above 0")
        if len(self.power) != len(self.thrust) or len(self.power) < 2:
            raise ValueError("thruster table: at least 2 points")

    @classmethod
    def from_rows(cls, rows: Iterable[tuple[float, float, float | None]], v_max: float, count: int = 1,
                  voltage: float | None = None, notes: list[str] | None = None) -> "Thruster":
        rows = sorted(rows, key=lambda r: r[0])
        notes = list(notes or [])
        if len(rows) < 3:
            raise ValueError("thruster table: at least 3 rows with forward thrust")
        # Rows with the same power: their mean.
        merged: list[list[float]] = []
        for p, t, n in rows:
            if merged and abs(merged[-1][0] - p) < 1e-12:
                m = merged[-1]
                m[3] += 1
                m[1] += (t - m[1]) / m[3]
                if n is not None and m[2] is not None:
                    m[2] += (n - m[2]) / m[3]
            else:
                merged.append([p, t, n, 1])
        has_rpm = all(m[2] is not None for m in merged)
        power = [m[0] for m in merged]
        raw = [m[1] for m in merged]
        thrust = _increasing(raw, [m[3] for m in merged])
        changed = sum(1 for a, b in zip(raw, thrust) if abs(a - b) > 1e-9 * max(1.0, abs(a)))
        rpm = _increasing([m[2] for m in merged], [m[3] for m in merged]) if has_rpm else None
        if changed:
            notes.append(f"thruster table: {changed} of {len(raw)} thrust values were smoothed to rise with power")
        if power[0] > 0:
            power.insert(0, 0.0)
            thrust.insert(0, 0.0)
            if rpm is not None:
                rpm.insert(0, 0.0)
        return cls(power, thrust, v_max, rpm, count, voltage, None, notes)

    @classmethod
    def from_csv(cls, text: str, v_max: float, count: int = 1, voltage: float | None = None,
                 speed_table: str | None = None) -> "Thruster":
        rows, notes = read_rows(text)
        th = cls.from_rows(rows, v_max, count, voltage, notes)
        if speed_table:
            th.speed_table = read_speed_table(speed_table)
        return th

    @property
    def max_power(self) -> float:
        return self.power[-1]

    @property
    def max_thrust(self) -> float:
        return self.thrust[-1]

    def t0(self, p: float) -> float:
        return _interp(p, self.power, self.thrust)

    def rpm_at(self, p: float) -> float | None:
        return None if self.rpm is None else _interp(p, self.power, self.rpm)

    def vmax_at(self, p: float) -> float:
        """m/s, the advance speed of zero thrust at power ``p``."""
        if self.rpm is not None and self.rpm[-1] > 0:
            k = self.rpm_at(p) / self.rpm[-1]
        else:
            k = math.sqrt(max(self.t0(p), 0.0) / self.max_thrust)
        return self.v_max * KNOT * k

    def thrust_at(self, va: float, p: float) -> float:
        """N, one thruster at the advance speed ``va`` (m/s) and power ``p`` (W)."""
        t0, vm = self.t0(p), self.vmax_at(p)
        if t0 <= 0 or vm <= 0:
            return 0.0
        return max(0.0, t0 * (1 - va / vm))

    def power_for(self, t_req: float, va: float) -> float | None:
        """W, one thruster, for the thrust ``t_req`` (N) at ``va`` (m/s); None if it cannot."""
        if t_req <= 0:
            return 0.0
        if self.speed_table:
            return speed_table_power(self.speed_table, va / KNOT, t_req)
        if self.thrust_at(va, self.max_power) < t_req:
            return None
        lo, hi = 0.0, self.max_power
        for _ in range(100):
            mid = 0.5 * (lo + hi)
            if self.thrust_at(va, mid) < t_req:
                lo = mid
            else:
                hi = mid
            if hi - lo < 1e-9 * self.max_power:
                break
        return hi

    def as_dict(self) -> dict:
        d = asdict(self)
        d["points"] = len(self.power)
        return d


def read_speed_table(text: str) -> list[tuple[float, float, float]]:
    """(speed kn, power W, thrust N) rows from CSV text with a header: ``speed_kn``, a power
    column and a thrust column as for ``read_rows``."""
    rows = [r for r in csv.reader(io.StringIO(text.strip())) if any(c.strip() for c in r)]
    cols = _columns(rows[0]) if rows else {}
    pk = next((k for k in POWER_COLUMNS if k in cols), None)
    tk = next((k for k in THRUST_COLUMNS if k in cols), None)
    if "speed_kn" not in cols or pk is None or tk is None:
        raise ValueError("thruster speed table: the header must name speed_kn, a power column and a thrust column")
    out = []
    for i, r in enumerate(rows[1:], start=2):
        try:
            out.append((float(r[cols["speed_kn"]]), float(r[cols[pk]]) * POWER_COLUMNS[pk],
                        float(r[cols[tk]]) * THRUST_COLUMNS[tk]))
        except (ValueError, IndexError):
            raise ValueError(f"thruster speed table: row {i} is not numbers") from None
    if len({s for s, _, _ in out}) < 2:
        raise ValueError("thruster speed table: give rows at 2 or more speeds")
    return sorted(out)


def speed_table_power(table: Sequence[tuple[float, float, float]], speed_kn: float, t_req: float) -> float | None:
    """W at ``speed_kn`` for ``t_req`` N: interpolation in thrust at each speed, then in speed."""
    speeds = sorted({s for s, _, _ in table})

    def at(s: float) -> float | None:
        rows = sorted((t, p) for v, p, t in table if v == s)
        if t_req > rows[-1][0]:
            return None
        return _interp(t_req, [t for t, _ in rows], [p for _, p in rows])

    if speed_kn <= speeds[0]:
        return at(speeds[0])
    if speed_kn >= speeds[-1]:
        return at(speeds[-1])
    i = next(k for k in range(1, len(speeds)) if speeds[k] >= speed_kn)
    a, b = at(speeds[i - 1]), at(speeds[i])
    if a is None or b is None:
        return None
    s0, s1 = speeds[i - 1], speeds[i]
    return a + (b - a) * (speed_kn - s0) / (s1 - s0)


@dataclass
class ThrusterPoint:
    """The thrusters at one speed. Thrust and power: one thruster; pb_kw: all thrusters."""

    speed: float          # kn
    rt: float             # kN
    pe: float             # kW
    w: float
    t: float
    thrust: float         # kN, one thruster (with the margin)
    power_w: float | None # W, one thruster
    pb_kw: float | None   # kW, all thrusters (electrical)
    rpm: float | None
    load_pct: float | None  # % of the maximum power
    notes: list[str] = field(default_factory=list)

    def as_dict(self) -> dict:
        return asdict(self)


COLUMNS = [f for f in ThrusterPoint.__dataclass_fields__ if f != "notes"]


def thruster_points(rows: Iterable, thruster: Thruster, w: float = 0.0, t: float = 0.0,
                    margin: float = 15.0) -> list[ThrusterPoint]:
    """The thrusters at each resistance row (``speed`` kn, ``rt`` kN, ``pe`` kW; objects or dicts).
    The sea margin (%) goes on the thrust: T = RT (1 + m) / ((1 - t) count)."""
    if not 0 <= w < 1 or not 0 <= t < 1:
        raise ValueError("wake fraction w and thrust deduction t: 0 to below 1")
    out = []
    for r in rows:
        get = r.get if isinstance(r, dict) else (lambda k, _r=r: getattr(_r, k, None))
        v, rt, pe = get("speed"), get("rt"), get("pe")
        if v is None or rt is None or v <= 0:
            continue
        treq = rt * 1e3 * (1 + margin / 100) / ((1 - t) * thruster.count)
        va = v * KNOT * (1 - w)
        p = thruster.power_for(treq, va)
        notes = []
        if p is None:
            notes.append(f"the thrusters cannot give the thrust at {v:g} kn")
        q = ThrusterPoint(v, rt, pe if pe is not None else rt * v * KNOT, w, t, treq / 1e3, p,
                          None if p is None else p * thruster.count / 1e3,
                          None if p is None else thruster.rpm_at(p),
                          None if p is None else 100 * p / thruster.max_power, notes)
        out.append(q)
    out.sort(key=lambda q: q.speed)
    return out
