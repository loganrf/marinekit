"""Weights, tanks and loading conditions (spec WT-01 to WT-06).

A loading file (JSON) holds the item list, the tanks and the named conditions::

    {
      "items": [
        {"name": "Lightship", "group": "lightship", "mass": 80.0, "lcg": 13.2, "tcg": 0.0, "vcg": 1.9},
        {"name": "Generator", "group": "lightship", "body": "GenSet"},
        {"name": "ROV", "group": "deadweight", "body": "ROV", "mass": 3.2},
        {"name": "Crew", "group": "deadweight", "mass": 1.2, "lcg": 20.0, "tcg": 0.0, "vcg": 3.5}
      ],
      "tanks": [
        {"name": "FO 1P", "body": "FO1P", "density": 0.85},
        {"name": "FW", "box": {"x": [4.0, 6.0], "y": [-1.0, 1.0], "z": [0.0, 1.2]}, "density": 1.0}
      ],
      "conditions": [
        {"name": "Full load departure", "items": ["Lightship", "Generator", "ROV", "Crew"],
         "fills": {"FO 1P": 98, "FW": 100}},
        {"name": "10 % arrival", "items": ["Lightship", "Generator", "Crew"],
         "fills": {"FO 1P": 10, "FW": {"volume": 0.25}}}
      ]
    }

A ``weather`` entry gives the inputs of the weather criterion (Part A, 2.3); see
:func:`shipshape.stability.condition_stability` (Shipshape).

Units: t, m, m³, t/m³. Positions are in the ship frame. An item that names a ``body`` takes its
mass and centre from the body's material in SolidCraft (WT-01, WT-02); a typed ``mass``
overrides the material mass and keeps the body's centre.

A tank is a closed body, or the hull's inside cut by a box of ship planes (WT-03). Tanks are
moulded: plate thickness and structure inside the tank are not taken off. A fill is a percentage
of the tank's volume, or ``{"volume": m³}``. The fill plane is level, with the ship upright
(WT-04). The free-surface moment is the content density times the second moment of the fill
plane about its own longitudinal axis (the largest possible, as the IS Code takes for tanks that
are not full). A full or empty tank has none.

Moved from ``shipshape.loading`` in Shipshape 0.8.0.
"""

from __future__ import annotations

import json
from dataclasses import asdict, dataclass, field
from pathlib import Path
from typing import Sequence

import numpy as np

from .cad import Cad, CadError
from .frame import AxisMap
from .hydrostatics import CUT_TOL, ON_PLANE, Hull, _area_moments, _faces_on_plane, _ship_z_range, _split_at, with_openings
from .units import MM, MM3, MM4

#: A fill this close to empty or full (fraction of the volume) has no free surface.
FULL = 1e-6


@dataclass
class Item:
    """A weight item (WT-01, WT-02). Mass in t, centre in m (ship frame)."""

    name: str
    group: str = "lightship"          # lightship | deadweight
    mass: float | None = None
    lcg: float | None = None
    tcg: float | None = None
    vcg: float | None = None
    body: str | None = None           # a SolidCraft body that gives the mass and the centre
    weight_group: str | None = None   # the weight group for a compare with an assembly (AS-09)
    chemistry: str | None = None      # battery items (EL4): the cell chemistry, for the booklet
    energy_kwh: float | None = None   # battery items (EL4): the nominal energy, for the booklet

    def resolve(self, cad: Cad | None, frame: AxisMap) -> "Item":
        """The item with mass and centre filled in from its body, when it names one."""
        if self.body is None:
            if None in (self.mass, self.lcg, self.tcg, self.vcg):
                raise ValueError(f"item {self.name}: give mass, lcg, tcg and vcg, or a body")
            return self
        if cad is None:
            raise ValueError(f"item {self.name} names body {self.body}: a design is necessary")
        mass_g, com, _ = cad.inertia([self.body])[self.body]
        c = frame.to_ship(com) * MM
        return Item(self.name, self.group, self.mass if self.mass is not None else mass_g * 1e-6,
                    float(c[0]), float(c[1]), float(c[2]), self.body, self.weight_group,
                    self.chemistry, self.energy_kwh)


@dataclass
class Tank:
    """A tank (WT-03): a closed body, or the hull's inside cut by a box ``{"x": [a, b], "y":
    [c, d], "z": [e, f]}`` of ship planes (m; leave out an axis for no cut on it)."""

    name: str
    density: float = 1.0              # t/m³
    body: str | None = None
    box: dict[str, Sequence[float]] | None = None

    def __post_init__(self) -> None:
        if (self.body is None) == (self.box is None):
            raise ValueError(f"tank {self.name}: give a body or a box, not both")


@dataclass
class TankState:
    """One fill of one tank (m, m³, t, t·m)."""

    name: str
    sounding: float          # m, fill plane above the tank's lowest point
    ullage: float            # m, tank's highest point above the fill plane
    fill_height: float       # m above the baseline
    volume: float            # m³
    percent: float
    mass: float              # t
    lcg: float
    tcg: float
    vcg: float
    fsm: float               # t·m, free-surface moment (transverse)
    it: float                # m⁴, the fill plane's transverse second moment about its centroid

    def as_dict(self) -> dict:
        return asdict(self)


class _TankBody:
    """A tank made ready inside a scratch: its body names and its extent."""

    def __init__(self, cad: Cad, hull: Hull, tank: Tank, scratch) -> None:
        self.cad, self.hull, self.tank, self.s = cad, hull, tank, scratch
        frame = hull.frame
        if tank.body is not None:
            self.bodies = [tank.body]
        else:
            self.bodies = self._cut_from_hull()
        m = cad.measure(self.bodies)
        self.capacity = sum(b.volume for b in m.values())
        if self.capacity <= 0:
            raise CadError(f"tank {tank.name} has no volume")
        zs = [_ship_z_range(frame, b) for b in m.values()]
        self.z0, self.z1 = min(z[0] for z in zs), max(z[1] for z in zs)
        self.checkpoint = cad.call("edit.checkpoint")["checkpoint"]

    def _cut_from_hull(self) -> list[str]:
        frame = self.hull.frame
        axes = {"x": (0, frame.fwd), "y": (1, frame.port), "z": (2, frame.upv)}
        pieces = list(self.hull.bodies)
        for key, (axis, direction) in axes.items():
            if key not in (self.tank.box or {}):
                continue
            lo, hi = (float(v) / MM for v in self.tank.box[key])
            for value, keep_above in ((lo, True), (hi, False)):
                p = np.zeros(3)
                p[axis] = value
                origin = frame.to_model(p)
                kept = []
                for body in pieces:
                    lo_b, hi_b = _extent(frame, self.cad.measure([body])[body], axis)
                    inside = lo_b >= value - ON_PLANE if keep_above else hi_b <= value + ON_PLANE
                    outside = hi_b <= value + ON_PLANE if keep_above else lo_b >= value - ON_PLANE
                    if inside:
                        kept.append(body)
                    elif not outside:
                        for piece in _split_at(self.cad, frame, body, origin, direction, []):
                            c = self.cad.measure([piece])[piece].center
                            if ((c - origin) @ direction > 0) == keep_above:
                                kept.append(piece)
                pieces = kept
        if not pieces:
            raise CadError(f"tank {self.tank.name}: the box does not cut the hull")
        return pieces

    def at_height(self, z: float, moments: bool = True) -> tuple[float, np.ndarray, float]:
        """Volume (mm³), centroid (mm, ship) and fill-plane transverse second moment (mm⁴) below
        the level plane z (mm)."""
        cad, frame = self.cad, self.hull.frame
        cad.call("edit.restore_checkpoint", checkpoint=self.checkpoint, keep=True)
        if z >= self.z1 - ON_PLANE:
            m = cad.measure(self.bodies)
            v = sum(b.volume for b in m.values())
            return v, frame.to_ship(sum(b.volume * b.center for b in m.values()) / v), 0.0
        if z <= self.z0 + ON_PLANE:
            return 0.0, np.full(3, np.nan), 0.0
        origin = frame.to_model([0.0, 0.0, z])
        below = []
        for body in self.bodies:
            lo, hi = _ship_z_range(frame, cad.measure([body])[body])
            if hi <= z:
                below.append(body)
            elif lo < z:
                below += _split_at(cad, frame, body, origin, frame.upv, [])
        m = cad.measure(below)
        sub = [b for b in m.values() if _ship_z_range(frame, b)[1] <= z + CUT_TOL and b.volume > 0]
        v = sum(b.volume for b in sub)
        c = frame.to_ship(sum(b.volume * b.center for b in sub) / v)
        it = 0.0
        if moments:
            faces = [(b.name, f) for b in sub for f in _faces_on_plane(cad, frame, b.name, 2, z, frame.upv, CUT_TOL)]
            if faces:
                mom, cen, _ = _area_moments(cad, frame, faces, self.s, 10.0)
                area = sum(f.area for _, f in faces)
                cy = sum(f.area * cc[1] for (_, f), cc in zip(faces, cen)) / area
                it = sum(m_[1, 1] + f.area * (cc[1] - cy) ** 2 for (_, f), m_, cc in zip(faces, mom, cen))
        return v, c, it

    def height_for(self, volume: float) -> float:
        """The level (mm) that holds ``volume`` mm³: Illinois steps in a bracket."""
        lo, hi = self.z0, self.z1
        f_lo, f_hi = -volume, self.capacity - volume
        z = lo + (hi - lo) * volume / self.capacity
        side = 0
        for _ in range(80):
            f = self.at_height(z, moments=False)[0] - volume
            if abs(f) <= 1e-9 * self.capacity:
                return z
            if f < 0:
                lo, f_lo = z, f
                if side == -1:
                    f_hi /= 2
                side = -1
            else:
                hi, f_hi = z, f
                if side == 1:
                    f_lo /= 2
                side = 1
            z = lo + (hi - lo) * (-f_lo) / (f_hi - f_lo)
        raise CadError(f"tank {self.tank.name}: no level for {volume * MM3:.4f} m³")

    def state(self, z: float) -> TankState:
        v, c, it = self.at_height(z)
        frac = v / self.capacity
        if frac <= FULL or frac >= 1 - FULL:
            it = 0.0
        rho = self.tank.density
        nan = float("nan")
        return TankState(
            name=self.tank.name, sounding=(z - self.z0) * MM, ullage=(self.z1 - z) * MM, fill_height=z * MM,
            volume=v * MM3, percent=100 * frac, mass=rho * v * MM3,
            lcg=float(c[0] * MM) if v else nan, tcg=float(c[1] * MM) if v else nan, vcg=float(c[2] * MM) if v else nan,
            fsm=rho * it * MM4, it=it * MM4,
        )


def _extent(frame: AxisMap, b, axis: int) -> tuple[float, float]:
    from .hydrostatics import _ship_extent

    return _ship_extent(frame, [b], axis)


@with_openings
def calibration(cad: Cad, hull: Hull, tank: Tank, soundings: Sequence[float] | None = None, n: int = 10) -> list[TankState]:
    """A tank calibration table (WT-05): at each sounding (m above the tank's lowest point;
    default n equal steps from empty to full)."""
    with cad.scratch() as s:
        tb = _TankBody(cad, hull, tank, s)
        depth = (tb.z1 - tb.z0) * MM
        levels = soundings if soundings is not None else [depth * i / n for i in range(n + 1)]
        out = [tb.state(tb.z0 + d / MM) for d in levels]
        cad.call("edit.restore_checkpoint", checkpoint=tb.checkpoint, forget=True)
    return out


@with_openings
def fill(cad: Cad, hull: Hull, tank: Tank, how: float | dict) -> TankState:
    """A tank at a fill (WT-04): a percentage of its volume, or ``{"volume": m³}``."""
    with cad.scratch() as s:
        tb = _TankBody(cad, hull, tank, s)
        if isinstance(how, dict):
            v = float(how["volume"]) / MM3
        else:
            v = tb.capacity * float(how) / 100
        if not 0 <= v <= tb.capacity * (1 + 1e-9):
            raise ValueError(f"tank {tank.name}: fill {how} is outside 0 to {tb.capacity * MM3:.3f} m³")
        if v <= FULL * tb.capacity:
            z = tb.z0
        elif v >= (1 - FULL) * tb.capacity:
            z = tb.z1
        else:
            z = tb.height_for(v)
        st = tb.state(z)
        cad.call("edit.restore_checkpoint", checkpoint=tb.checkpoint, forget=True)
    return st


@dataclass
class Condition:
    """A loading condition (WT-06): the items that are on board and the tank fills."""

    name: str
    items: list[str]
    fills: dict[str, float | dict] = field(default_factory=dict)


@dataclass
class ConditionResult:
    name: str
    displacement: float     # t
    lcg: float              # m
    tcg: float
    kg: float               # m, solid
    fsm: float              # t·m
    kg_fluid: float         # m, KG + FSM / Δ
    lines: list[dict]       # each item and tank: name, group, mass, lcg, tcg, vcg, fsm

    def as_dict(self) -> dict:
        return asdict(self)


@dataclass
class Loading:
    items: list[Item]
    tanks: list[Tank]
    conditions: list[Condition]
    downflooding: dict[str, list[float]] = field(default_factory=dict)
    weather: dict = field(default_factory=dict)   # Shipshape: inputs for Part A, 2.3 (see shipshape.stability)

    @classmethod
    def from_json(cls, data: dict) -> "Loading":
        return cls(
            items=[Item(**i) for i in data.get("items", [])],
            tanks=[Tank(**t) for t in data.get("tanks", [])],
            conditions=[Condition(**c) for c in data.get("conditions", [])],
            downflooding={k: list(v) for k, v in data.get("downflooding", {}).items()},
            weather=dict(data.get("weather", {})),
        )

    @classmethod
    def load(cls, path: str | Path) -> "Loading":
        return cls.from_json(json.loads(Path(path).read_text()))

    def condition(self, name: str) -> Condition:
        for c in self.conditions:
            if c.name == name:
                return c
        raise KeyError(f"no condition {name!r}; there are {[c.name for c in self.conditions]}")

    def evaluate(self, cad: Cad | None, hull: Hull, condition: str | Condition) -> ConditionResult:
        """Displacement, centre of gravity and free-surface moment of a condition."""
        cond = self.condition(condition) if isinstance(condition, str) else condition
        by_name = {i.name: i for i in self.items}
        tanks = {t.name: t for t in self.tanks}
        lines = []
        for name in cond.items:
            if name not in by_name:
                raise KeyError(f"condition {cond.name}: no item {name!r}")
            it = by_name[name].resolve(cad, hull.frame)
            lines.append({"name": it.name, "group": it.group, "mass": it.mass, "lcg": it.lcg, "tcg": it.tcg,
                          "vcg": it.vcg, "fsm": 0.0})
        for name, how in cond.fills.items():
            if name not in tanks:
                raise KeyError(f"condition {cond.name}: no tank {name!r}")
            if cad is None:
                raise ValueError("tanks need a design")
            st = fill(cad, hull, tanks[name], how)
            if st.mass > 0:
                lines.append({"name": st.name, "group": "tank", "mass": st.mass, "lcg": st.lcg, "tcg": st.tcg,
                              "vcg": st.vcg, "fsm": st.fsm, "percent": st.percent})
        mass = sum(r["mass"] for r in lines)
        if mass <= 0:
            raise ValueError(f"condition {cond.name} has no mass")
        lcg = sum(r["mass"] * r["lcg"] for r in lines) / mass
        tcg = sum(r["mass"] * r["tcg"] for r in lines) / mass
        kg = sum(r["mass"] * r["vcg"] for r in lines) / mass
        fsm = sum(r["fsm"] for r in lines)
        return ConditionResult(cond.name, mass, lcg, tcg, kg, fsm, kg + fsm / mass, lines)


# -- battery items (EL4) ------------------------------------------------------------------------------

#: The weight group of a battery item. A battery stays in group lightship (a permanent item).
BATTERY = "battery"

ARRIVAL_NOTE = "battery craft: the arrival condition has the same battery mass as departure"


def is_fuel_tank(name: str) -> bool:
    n = name.strip().lower()
    return n.startswith("fo") and (len(n) == 2 or not n[2].isalpha()) or "fuel" in n


def battery_items(loading: "Loading", condition: str | None = None) -> list[Item]:
    """The battery items (``weight_group`` battery) of the loading data, or of one condition."""
    names = set(loading.condition(condition).items) if condition else None
    return [i for i in loading.items if (i.weight_group or "").lower() == BATTERY and (names is None or i.name in names)]


def arrival_note(loading: "Loading", condition: str, arrival: bool | None = None) -> str | None:
    """The note for an arrival condition of a battery craft (battery items and no fuel tanks).
    ``arrival`` None: the condition is an arrival condition when its name says "arrival"."""
    if arrival is None:
        arrival = "arrival" in condition.lower()
    if not arrival or not battery_items(loading, condition):
        return None
    if any(is_fuel_tank(t.name) for t in loading.tanks):
        return None
    return ARRIVAL_NOTE


def battery_energy_note(mass_t: float, specific_energy: float) -> str:
    return (f"battery energy from the battery items: {mass_t:.4g} t × {specific_energy:g} Wh/kg = "
            f"{mass_t * specific_energy:.4g} kWh")
