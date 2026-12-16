"""Damaged stability by the lost-buoyancy method (spec DS-01 to DS-06): the core that
Shipshape and Subshape share. The damage criteria sets stay in the plugin that uses them.

The loading file (see :mod:`marinekit.loading`) can hold the compartments and the damage
cases::

    "compartments": [
      {"name": "Engine room", "box": {"x": [8.0, 14.0]}, "permeability": 0.85},
      {"name": "Void 2S", "box": {"x": [14.0, 18.0], "y": [-3.0, 0.0], "z": [0.0, 1.5]}},
      {"name": "Fore peak", "body": "ForePeak", "permeability": 0.95}
    ],
    "damage_cases": [
      {"name": "ER flooded", "compartments": ["Engine room"]},
      {"name": "ER and void 2S", "compartments": ["Engine room", "Void 2S"]}
    ]

A ``downflooding`` entry ({name: [x, y, z]}, m) adds openings for the damage cases only.
The compartments and cases can be in the loading file or in a file of their own.

A compartment is the hull's inside cut by a box of ship planes (m; leave out an axis for no
cut on it), or a closed body inside the hull. The permeability μ (default 0.95) is the part
of the compartment's volume that the sea can fill.

Method (DS-03, DS-04): the displacement and the centre of gravity do not change. A flooded
compartment gives no buoyancy below the waterplane: the buoyant volume is the hull below the
waterplane minus μ times the compartment below the waterplane, and the same for the
waterplane area and its moments. So the free surface of the flood water is in the results.
The solver is the intact solver (:class:`marinekit.stability.Floater`) with a weight for each
piece of the hull: 1 − μ for a piece in a flooded box, −μ for a flooded compartment body.

Limits: the contents of a tank in a flooded compartment stay on board. Structure inside a
compartment is in μ only. Intermediate stages of flooding and cross-flooding are not
calculated.

Results are SI: m, m³, t, degrees.

Moved from ``shipshape.damage`` in Shipshape 0.8.0.
"""

from __future__ import annotations

import json
from dataclasses import asdict, dataclass, field
from pathlib import Path
from typing import Sequence

import numpy as np

from .cad import Cad, CadError
from .criteria import Spline
from .hydrostatics import ON_PLANE, Hull, _ship_extent, _split_at, with_openings
from .stability import LEVER_TOL, STEP_ANGLE, STEP_T, VOL_TOL, Floater, Floating, GzCurve, _newton, _target_volume, earth_axes, equilibrium, up_vector, upright_draft
from .units import MM

#: Default permeability: the usual value for spaces that are not stores, cargo or machinery.
PERMEABILITY = 0.95


@dataclass
class Compartment:
    """A compartment that can flood (DS-01): a box of ship planes ``{"x": [a, b], "y": [c, d],
    "z": [e, f]}`` (m) that cuts the hull's inside, or a closed ``body``."""

    name: str
    permeability: float = PERMEABILITY
    box: dict[str, Sequence[float]] | None = None
    body: str | None = None
    battery: bool = False      # a battery space (EL4): the report says when it floods

    def __post_init__(self) -> None:
        if (self.body is None) == (self.box is None):
            raise ValueError(f"compartment {self.name}: give a body or a box, not both")
        if not 0 < self.permeability <= 1:
            raise ValueError(f"compartment {self.name}: the permeability must be more than 0 and not more than 1")
        if self.box is not None:
            for k, v in self.box.items():
                if k not in ("x", "y", "z") or len(v) != 2 or not float(v[0]) < float(v[1]):
                    raise ValueError(f"compartment {self.name}: box {k} must be [low, high] with low < high")


@dataclass
class DamageCase:
    """A damage case (DS-02): the compartments that are open to the sea together."""

    name: str
    compartments: list[str]


@dataclass
class Damage:
    compartments: list[Compartment]
    cases: list[DamageCase]
    downflooding: dict[str, list[float]] = field(default_factory=dict)   # added to the loading's points

    @classmethod
    def from_json(cls, data: dict) -> "Damage":
        return cls(compartments=[Compartment(**c) for c in data.get("compartments", [])],
                   cases=[DamageCase(**c) for c in data.get("damage_cases", [])],
                   downflooding={k: list(v) for k, v in data.get("downflooding", {}).items()})

    @classmethod
    def load(cls, path: str | Path) -> "Damage":
        return cls.from_json(json.loads(Path(path).read_text()))

    def case(self, name: str) -> DamageCase:
        for c in self.cases:
            if c.name == name:
                return c
        raise KeyError(f"no damage case {name!r}; there are {[c.name for c in self.cases]}")

    def flooded(self, case: str | DamageCase) -> list[Compartment]:
        dc = self.case(case) if isinstance(case, str) else case
        by_name = {c.name: c for c in self.compartments}
        missing = [n for n in dc.compartments if n not in by_name]
        if missing:
            raise KeyError(f"damage case {dc.name}: no compartment {missing}")
        if not dc.compartments:
            raise ValueError(f"damage case {dc.name} has no compartments")
        return [by_name[n] for n in dc.compartments]


# -- the flooded hull ------------------------------------------------------------------------

def flood_weights(cad: Cad, hull: Hull, compartments: Sequence[Compartment]) -> dict[str, float]:
    """Make the flooded hull in the design (use it inside ``cad.scratch()``): cut the hull at the
    planes of each box compartment. Returns the buoyancy weight of each body: 1 − μ for the
    pieces in a box, −μ for a compartment body, 1 for the rest of the hull."""
    weights = {b: 1.0 for b in hull.bodies}
    for c in compartments:
        if c.body is not None:
            if c.body in weights:
                raise ValueError(f"compartment {c.name}: body {c.body} is a hull body or is in two compartments")
            weights[c.body] = -c.permeability
        else:
            weights = _cut_box(cad, hull, weights, c)
    return weights


def _cut_box(cad: Cad, hull: Hull, weights: dict[str, float], c: Compartment) -> dict[str, float]:
    frame = hull.frame
    axes = {"x": (0, frame.fwd), "y": (1, frame.port), "z": (2, frame.upv)}
    inside = {n: w for n, w in weights.items() if w > 0}
    out = {n: w for n, w in weights.items() if w <= 0}
    for key, (axis, direction) in axes.items():
        if key not in c.box:
            continue
        lo, hi = (float(v) / MM for v in c.box[key])
        for value, keep_above in ((lo, True), (hi, False)):
            p = np.zeros(3)
            p[axis] = value
            origin = frame.to_model(p)
            kept: dict[str, float] = {}
            for name, w in inside.items():
                lo_b, hi_b = _ship_extent(frame, [cad.measure([name])[name]], axis)
                is_in = lo_b >= value - ON_PLANE if keep_above else hi_b <= value + ON_PLANE
                is_out = hi_b <= value + ON_PLANE if keep_above else lo_b >= value - ON_PLANE
                if is_in:
                    kept[name] = w
                elif is_out:
                    out[name] = w
                else:
                    for piece in _split_at(cad, frame, name, origin, direction, []):
                        ctr = cad.measure([piece])[piece].center
                        if ((ctr - origin) @ direction > 0) == keep_above:
                            kept[piece] = w
                        else:
                            out[piece] = w
            inside = kept
    if not inside:
        raise CadError(f"compartment {c.name}: the box does not cut the hull")
    for name, w in inside.items():
        out[name] = w * (1 - c.permeability)
    return out


def flood_fn(compartments: Sequence[Compartment]):
    """The ``flood`` argument of :func:`shipshape.stability.equilibrium` and ``gz_curve``."""
    return lambda cad, hull: flood_weights(cad, hull, compartments)


@with_openings
def damaged_equilibrium(cad: Cad, hull: Hull, compartments: Sequence[Compartment], displacement: float,
                        lcg: float, tcg: float, kg: float, x_ref: float | None = None) -> Floating:
    """The floating position after flooding (DS-03): draft, trim, heel and GM at that attitude."""
    return equilibrium(cad, hull, displacement, lcg, tcg, kg, x_ref=x_ref, flood=flood_fn(compartments))


@with_openings
def upright_gm(cad: Cad, hull: Hull, compartments: Sequence[Compartment], displacement: float,
               lcg: float, tcg: float, kg: float, x_ref: float | None = None) -> float:
    """GM (m) of the damaged ship held upright (heel 0, free trim), as 46 CFR 42.20-12 (d) asks."""
    G = np.array([lcg, tcg, kg]) / MM
    with cad.scratch() as s:
        fl = Floater(cad, hull, s, x_ref, weights=flood_weights(cad, hull, compartments))
        V0 = _target_volume(hull, displacement)
        start = upright_draft(fl, V0)

        def fun(x):
            im = fl.immerse(x[0], x[1], 0.0)
            a, _ = earth_axes(im.u)
            return np.array([(im.volume - V0) / V0, (im.cob - G) @ a]), im

        sol = _newton(fun, np.array([start.level, 0.0]), np.array([STEP_T, STEP_ANGLE]), np.array([VOL_TOL, LEVER_TOL]))
        im = sol.value
        it = fl.waterplane_it(im)
        gm = (it / im.volume + float((im.cob - G) @ im.u)) * MM
        fl.release()
    return gm


# -- damage criteria (DS-05) ------------------------------------------------------------------

@dataclass
class DamagedCurve:
    """The damaged GZ curve on the side the ship lists to, as positive heels φ' = s φ and levers
    GZ' = s GZ (s = +1 to starboard, −1 to port)."""

    side: str                 # "starboard" | "port"
    heels: list[float]        # degrees, φ'
    gz: list[float]           # m, GZ'
    phi_e: float              # degrees, the equilibrium heel φ'e
    phi_v: float | None       # degrees, where GZ' goes to zero after φ'e (None: not in the curve)
    phi_f: float | None       # degrees, where the first downflooding point goes under (φ')

    def spline(self) -> Spline:
        return Spline(self.heels, self.gz)


def _side_curve(curve: GzCurve, sign: float, phi_e: float, flood: Sequence[str]) -> DamagedCurve:
    heels = [sign * p.heel for p in curve.points]
    gz = [sign * p.gz for p in curve.points]
    order = np.argsort(heels)
    heels = [float(heels[i]) for i in order]
    gz = [float(gz[i]) for i in order]
    sp = Spline(heels, gz)
    phi_v = None
    start = max(phi_e, heels[0])
    ts = np.linspace(start, heels[-1], 4001)[1:]
    prev_t, prev_v = start, sp(start)
    for t in ts:
        v = sp(t)
        if prev_v > 0 and v <= 0:
            a, b = prev_t, t
            for _ in range(60):
                m = (a + b) / 2
                a, b = (m, b) if sp(m) > 0 else (a, m)
            phi_v = (a + b) / 2
            break
        prev_t, prev_v = t, v
    angles = [curve.flooding.get(n) for n in flood]
    angles = [sign * a for a in angles if a is not None]
    phi_f = min(angles) if angles else None
    return DamagedCurve(side="starboard" if sign > 0 else "port", heels=heels, gz=gz, phi_e=phi_e,
                        phi_v=phi_v, phi_f=phi_f)


def _height(fl: Floating, x_ref: float, p: Sequence[float]) -> float:
    """Height (m) of a ship-frame point (m) above the waterplane of a floating position."""
    u = up_vector(fl.trim_angle, fl.heel)
    level = fl.draft * u[2]
    return float((np.asarray(p, dtype=float) - np.array([x_ref, 0.0, 0.0])) @ u) - level


def battery_spaces(comps: Sequence[Compartment], fl: Floating, x_ref: float) -> list[dict]:
    """The flooded battery spaces of a damage case (EL4): name, the height (m) of the top of the
    space (box top, at the middle of the box) above the damaged waterline, and a note. A space
    from a body has no top height."""
    out = []
    for c in comps:
        if not c.battery:
            continue
        top = None
        if c.box is not None and "z" in c.box:
            mid = {k: (float(c.box[k][0]) + float(c.box[k][1])) / 2 for k in ("x", "y") if k in c.box}
            top = _height(fl, x_ref, [mid.get("x", x_ref), mid.get("y", 0.0), float(c.box["z"][1])])
        note = f"battery space {c.name} is flooded"
        if top is not None and top < 0:
            note += f"; the top of the space is {-top:.3f} m below the damaged waterline"
        out.append({"name": c.name, "top_height": top, "below": None if top is None else bool(top < 0), "note": note})
    return out


# -- margin line and floodable length (DS-06) --------------------------------------------------

#: The margin line is this far (m) below the bulkhead deck at the side.
MARGIN = 0.076


def margin_line(cad: Cad, hull: Hull, n: int = 20, margin: float = MARGIN) -> list[list[float]]:
    """Points (m, ship frame) of the margin line: ``margin`` below the deck edge
    (:func:`shipshape.stability.deck_edge`) at n + 1 stations, on the port side (the line is
    symmetric; the floodable length has no heel)."""
    from .stability import deck_edge

    pts = deck_edge(cad, hull, n)
    return [[p[0], p[1], p[2] - margin] for k, p in sorted(pts.items()) if k.startswith("deck_p")]


@dataclass
class FloodablePoint:
    x: float                  # m, centre of the compartment
    length: float             # m, floodable length
    limited: bool             # True when the compartment reaches an end of the hull before the margin line goes under
    evaluations: int


@dataclass
class FloodableCurve:
    """Floodable length (DS-06) for one permeability: at each centre x, the longest compartment
    (full breadth and depth) that floods with the waterline at or below the margin line."""

    permeability: float
    displacement: float       # t
    lcg: float                # m
    kg: float                 # m
    margin: list[list[float]]  # the margin line points (m)
    intact_clearance: float   # m, least height of the margin line above the intact waterline
    points: list[FloodablePoint] = field(default_factory=list)

    def as_dict(self) -> dict:
        return asdict(self)


def _hull_x(cad: Cad, hull: Hull) -> tuple[float, float]:
    whole = cad.measure(hull.bodies)
    x0, x1 = _ship_extent(hull.frame, list(whole.values()), 0)
    return x0 * MM, x1 * MM


@with_openings
def floodable_length(cad: Cad, hull: Hull, displacement: float, lcg: float, kg: float,
                     centres: Sequence[float], permeability: float = PERMEABILITY,
                     margin: Sequence[Sequence[float]] | None = None, tol: float = 0.01) -> FloodableCurve:
    """The floodable length curve (DS-06) for a displacement (t), LCG and KG (m; TCG = 0).

    At each centre x (m), the compartment is x ± l/2, cut at the hull's ends, full breadth and
    depth, with the permeability μ. Its length l is found by an Illinois search on the clearance
    c(l): the least height of the margin line above the damaged waterline (free trim, no heel).
    c falls as l grows; the floodable length is where c = 0 (to ``tol`` m). When the compartment
    reaches an end of the hull with c > 0, the length is the length to that end (``limited``).
    A compartment that sinks the ship has c < 0.
    """
    x0, x1 = _hull_x(cad, hull)
    x_ref = (x0 + x1) / 2
    marg = [list(map(float, p)) for p in (margin if margin is not None else margin_line(cad, hull))]

    def clearance(xc: float, length: float) -> float:
        if length <= 0:
            fl = equilibrium(cad, hull, displacement, lcg, 0.0, kg, x_ref=x_ref / MM, gm=False)
        else:
            c = Compartment("Floodable", permeability=permeability, box={"x": [xc - length / 2, xc + length / 2]})
            try:
                fl = equilibrium(cad, hull, displacement, lcg, 0.0, kg, x_ref=x_ref / MM, gm=False, flood=flood_fn([c]))
            except (ValueError, CadError):
                return -1.0   # no equilibrium: the ship sinks or the solver cannot hold it
        return min(_height(fl, x_ref, p) for p in marg)

    c0 = clearance(0.0, 0.0)
    if c0 <= 0:
        raise ValueError(f"the margin line is under the intact waterline ({c0:.3f} m)")
    curve = FloodableCurve(permeability=permeability, displacement=displacement, lcg=lcg, kg=kg, margin=marg,
                           intact_clearance=c0)
    for xc in centres:
        xc = float(xc)
        lmax = 2 * min(xc - x0, x1 - xc)
        if lmax <= 0:
            raise ValueError(f"the centre {xc} m is not on the hull ({x0:.3f} to {x1:.3f} m)")
        n = 1
        f_hi = clearance(xc, lmax)
        if f_hi > 0:
            curve.points.append(FloodablePoint(x=xc, length=lmax, limited=True, evaluations=n))
            continue
        lo, hi, f_lo = 0.0, lmax, c0
        side = 0
        length = lmax * f_lo / (f_lo - f_hi)
        while hi - lo > tol:
            f = clearance(xc, length)
            n += 1
            if f > 0:
                lo, f_lo = length, f
                if side == -1:
                    f_hi /= 2
                side = -1
            else:
                hi, f_hi = length, f
                if side == 1:
                    f_lo /= 2
                side = 1
            if abs(f) < 1e-4:
                lo = hi = length
                break
            length = lo + (hi - lo) * f_lo / (f_lo - f_hi)
            # Keep the next try off the bracket's ends, so that the bracket closes.
            length = min(max(length, lo + tol / 2), hi - tol / 2) if hi - lo > tol else length
            if n > 40:
                raise CadError(f"floodable length at x = {xc} m: no result after 40 tries")
        curve.points.append(FloodablePoint(x=xc, length=(lo + hi) / 2, limited=False, evaluations=n))
    return curve
