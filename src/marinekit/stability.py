"""Floating position and large-angle stability on the exact B-rep (spec HS-05, ST-01 to ST-03): the
floating position (equilibrium), GZ curves and the deck edge, shared by Shipshape and Subshape.

Method: cut the hull with an inclined waterplane (``solid.split_body`` with ``{origin, normal}``)
and measure the submerged pieces. A Newton solver with Broyden updates finds the waterplane
that gives the target volume and puts the centre of buoyancy B on the vertical through the
centre of gravity G. All temporary geometry is undone with a checkpoint.

Conventions (ship frame, as :mod:`marinekit.frame`):

- The attitude is a level, a trim angle θ and a heel angle φ. The level is the height of the
  waterplane, along the earth's up direction, above the point (x_ref, 0, 0) on the baseline. It
  changes smoothly at all heels (the draft on the centreplane does not near 90°). In the ship frame, the earth's up direction is
  u = (sin θ, cos θ sin φ, cos θ cos φ). θ > 0 is trim by the stern (bow up); φ > 0 is heel to
  starboard (the port side goes up).
- The waterplane is the plane through (x_ref, 0, 0) + level·u, normal to u. The draft T is
  where it crosses the centreplane at x_ref. The trim in m is T_AP − T_FP, from the drafts at AP
  and FP on the centreplane.
- GZ is the horizontal distance from G to the vertical through B, positive when the buoyancy
  turns the ship back to upright: GZ = (B − G) · h, with h the horizontal direction at right
  angles to the ship's x axis, to the low side.

Results are SI: m, m³, t, degrees.

Moved from ``shipshape.stability`` in Shipshape 0.8.0. The KN table and the stability of a loading
condition against a criteria set stay in Shipshape.
"""

from __future__ import annotations

import math
from dataclasses import asdict, dataclass, field
from typing import Callable, Sequence

import numpy as np

from .cad import Cad, CadError
from .frame import AxisMap
from .hydrostatics import CUT_TOL, ON_PLANE, Hull, _box_corners, _faces_on_plane, _ship_extent, _ship_z_range, _split_at, with_openings
from .units import MM, MM3


def up_vector(trim_deg: float, heel_deg: float) -> np.ndarray:
    """The earth's up direction in the ship frame for a trim θ and a heel φ (degrees)."""
    t, p = math.radians(trim_deg), math.radians(heel_deg)
    return np.array([math.sin(t), math.cos(t) * math.sin(p), math.cos(t) * math.cos(p)])


def earth_axes(u: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
    """The horizontal axes for an up direction ``u`` (ship frame): ``a`` along the ship (the
    ship's x axis made horizontal) and ``h`` across it, to the low side when heeled to starboard."""
    ex = np.array([1.0, 0.0, 0.0])
    a = ex - (ex @ u) * u
    a /= np.linalg.norm(a)
    h = np.cross(a, u)
    return a, h


@dataclass
class Immersion:
    """The submerged part of the hull below one waterplane (ship frame, mm)."""

    level: float              # mm, height of the waterplane above (x_ref, 0, 0) along u
    T: float                  # mm, draft at x_ref on the centreplane
    trim: float               # degrees
    heel: float               # degrees
    volume: float             # mm³
    cob: np.ndarray           # mm, centre of buoyancy
    u: np.ndarray             # up direction
    origin: np.ndarray        # mm, a point of the waterplane
    notes: list[str] = field(default_factory=list)

    def height(self, p: Sequence[float]) -> float:
        """The height (mm) of a ship-frame point above this waterplane."""
        return float((np.asarray(p, dtype=float) - self.origin) @ self.u)


class Floater:
    """A hull in a design, ready for inclined cuts. Each :meth:`immerse` undoes the cuts of the
    one before (``Scratch.restore``), so use it inside ``cad.scratch()``."""

    def __init__(self, cad: Cad, hull: Hull, scratch, x_ref: float | None = None,
                 weights: dict[str, float] | None = None) -> None:
        """``weights`` (body name → weight) give each body's share of the buoyancy. Default: 1
        for each hull body. A damaged hull (DS-03, :mod:`shipshape.damage`) has pieces with
        1 − μ (in a flooded box) and compartment bodies with −μ. With weights, the design at the
        time of the call is the base that each cut goes back to (a checkpoint); call
        :meth:`release` before the scratch ends."""
        self.cad, self.hull, self.s = cad, hull, scratch
        self.frame: AxisMap = hull.frame
        self.weight: dict[str, float] = dict(weights) if weights is not None else {b: 1.0 for b in hull.bodies}
        self._base = cad.call("edit.checkpoint")["checkpoint"] if weights is not None else None
        self._pieces: dict[str, float] = {}
        self.whole = cad.measure(list(self.weight))
        self.x0, self.x1 = _ship_extent(self.frame, list(self.whole.values()), 0)
        self.y0, self.y1 = _ship_extent(self.frame, list(self.whole.values()), 1)
        self.z0 = min(_ship_z_range(self.frame, b)[0] for b in self.whole.values())
        self.z1 = max(_ship_z_range(self.frame, b)[1] for b in self.whole.values())
        self.x_ref = (self.x0 + self.x1) / 2 if x_ref is None else x_ref
        self.total = sum(self.weight[n] * b.volume for n, b in self.whole.items())
        self.evaluations = 0
        self._dirty = False

    def _restore(self) -> None:
        if self._base is None:
            self.s.restore()
        else:
            self.cad.call("edit.restore_checkpoint", checkpoint=self._base, keep=True)

    def release(self) -> None:
        """Forget the base checkpoint of a weighted floater (SolidCraft keeps 16 checkpoints)."""
        if self._base is not None:
            self.cad.call("edit.restore_checkpoint", checkpoint=self._base, forget=True)
            self._base = None

    def immerse(self, level: float, trim: float = 0.0, heel: float = 0.0) -> Immersion:
        """Cut at the waterplane (level in mm, trim and heel in degrees) and measure what is below.
        Upright, the level is the draft."""
        if self._dirty:
            self._restore()
        self.evaluations += 1
        frame = self.frame
        u = up_vector(trim, heel)
        origin = np.array([self.x_ref, 0.0, 0.0]) + level * u
        T = level / u[2] if u[2] > 1e-9 else math.inf
        n_model = frame.dir_to_model(u)
        o_model = frame.to_model(origin)
        notes: list[str] = []
        below: dict[str, float] = {}   # piece → weight
        for name, b in self.whole.items():
            d = (_box_corners(b) - o_model) @ n_model
            if d.max() <= ON_PLANE:
                below[name] = self.weight[name]  # the whole body is under water
            elif d.min() < -ON_PLANE:
                self._dirty = True
                for piece in _split_at(self.cad, frame, name, o_model, n_model, notes):
                    below[piece] = self.weight[name]
        self._pieces = below
        vol, moment = 0.0, np.zeros(3)
        if below:
            for name, b in self.cad.measure(list(below)).items():
                if b.volume <= 0:
                    continue
                # A piece on one side of the plane has its centroid on that side.
                if (b.center - o_model) @ n_model < 0:
                    w = below[name]
                    vol += w * b.volume
                    moment += w * b.volume * frame.to_ship(b.center)
        cob = moment / vol if vol > 0 else np.full(3, np.nan)
        return Immersion(level=level, T=T, trim=trim, heel=heel, volume=vol, cob=cob, u=u, origin=origin, notes=notes)

    def drafts(self, im: Immersion, lpp: float | None = None) -> tuple[float, float]:
        """Drafts (mm) at AP (x = 0) and FP (x = lpp, default the hull's length) on the centreplane."""
        L = lpp if lpp is not None else self.x1
        u = im.u
        z = lambda x: im.T - u[0] / u[2] * (x - self.x_ref)  # noqa: E731
        return z(0.0), z(L)

    def waterplane_faces(self, im: Immersion) -> list:
        """(body, face) for each face of the submerged pieces on the waterplane of ``im``, after
        :meth:`immerse` at ``im``."""
        n_model = self.frame.dir_to_model(im.u)
        o_model = self.frame.to_model(im.origin)
        faces = []
        names = self.cad.body_names() if self._base is None else list(self._pieces)
        for name in names:
            b = self.cad.measure([name])[name]
            if (b.center - o_model) @ n_model >= 0:
                continue
            for f in self.cad.faces(name):
                if f.kind != "plane" or f.normal is None or float(f.normal @ n_model) < 1 - 1e-9:
                    continue
                if abs(float((f.centroid - o_model) @ n_model)) <= CUT_TOL:
                    faces.append((name, f))
        return faces

    def waterplane_it(self, im: Immersion, slab: float = 10.0) -> float:
        """The second moment (mm⁴) of the waterplane of ``im`` about its own longitudinal axis
        through its centroid (for GM at a trimmed attitude). Cuts again at ``im``."""
        from .hydrostatics import _area_moments

        self.immerse(im.level, im.trim, im.heel)
        frame = self.frame
        faces = self.waterplane_faces(im)
        if not faces:
            raise CadError("no waterplane face")
        moments, centroids, _ = _area_moments(self.cad, frame, faces, self.s, slab)
        a, h = earth_axes(im.u)
        w = [self._pieces.get(n, 1.0) if self._base is not None else 1.0 for n, _ in faces]
        area = sum(wk * f.area for wk, (_, f) in zip(w, faces))
        cf = sum(wk * f.area * c for wk, (_, f), c in zip(w, faces, centroids)) / area
        it = 0.0
        for wk, (_, f), m, c in zip(w, faces, moments, centroids):
            it += wk * (float(h @ m @ h) + f.area * float(((c - cf) @ h) ** 2))
        return it


# -- the solver -----------------------------------------------------------------------------

@dataclass
class _Solve:
    x: np.ndarray
    r: np.ndarray
    value: object
    evaluations: int
    jacobian: np.ndarray


def _newton(fun: Callable[[np.ndarray], tuple[np.ndarray, object]], x0: np.ndarray, steps: np.ndarray,
            tol: np.ndarray, jac: np.ndarray | None = None, max_eval: int = 30) -> _Solve:
    """Newton's method with a finite-difference Jacobian and Broyden updates.

    ``fun`` gives the residuals (scaled so that ``tol`` is a fair limit for each) and a value.
    ``jac``, when given, is a Jacobian to start from (from a nearby solve).
    """
    x = np.asarray(x0, dtype=float).copy()
    r, value = fun(x)
    n_eval = 1

    def fd() -> np.ndarray:
        nonlocal n_eval
        J = np.zeros((len(r), len(x)))
        for k in range(len(x)):
            xk = x.copy()
            xk[k] += steps[k]
            rk, _ = fun(xk)
            n_eval += 1
            J[:, k] = (rk - r) / steps[k]
        return J

    J = fd() if jac is None else jac.copy()
    fresh = jac is None
    while not np.all(np.abs(r) <= tol):
        if n_eval >= max_eval:
            raise CadError(f"no equilibrium after {n_eval} cuts: residuals {r}")
        try:
            dx = -np.linalg.solve(J, r)
        except np.linalg.LinAlgError:
            dx = -np.linalg.lstsq(J, r, rcond=None)[0]
        # Keep each step inside a sensible box: at most 200 times the probe step.
        scale = max(1.0, float(np.max(np.abs(dx) / (200 * steps))))
        dx /= scale
        x_new = x + dx
        r_new, value_new = fun(x_new)
        n_eval += 1
        if np.linalg.norm(r_new / tol) > np.linalg.norm(r / tol) and not fresh:
            # Broyden went wrong: take a new Jacobian here and try again.
            J = fd()
            fresh = True
            continue
        J = J + np.outer(r_new - r - J @ dx, dx) / float(dx @ dx)
        fresh = False
        x, r, value = x_new, r_new, value_new
    return _Solve(x=x, r=r, value=value, evaluations=n_eval, jacobian=J)


#: Default solver limits: volume to 1e-8 of the target; levers to 1e-3 mm.
VOL_TOL = 1e-8
LEVER_TOL = 1e-3
#: Finite-difference probe steps: draft (mm), trim and heel (degrees).
STEP_T, STEP_ANGLE = 1.0, 0.05


@dataclass
class Floating:
    """A floating position (HS-05)."""

    displacement: float       # t
    volume: float             # m³
    draft: float              # m at x_ref on the centreplane
    draft_ap: float           # m
    draft_fp: float           # m
    trim: float               # m, T_AP − T_FP (+ by the stern)
    trim_angle: float         # degrees
    heel: float               # degrees (+ to starboard)
    lcb: float                # m
    tcb: float                # m
    vcb: float                # m
    gmt: float | None         # m, at this attitude (None when not asked for)
    evaluations: int
    notes: list[str] = field(default_factory=list)

    def as_dict(self) -> dict:
        return asdict(self)


def _target_volume(hull: Hull, displacement: float) -> float:
    return displacement / hull.density / MM3


def upright_draft(fl: Floater, volume: float, trim: float = 0.0, heel: float = 0.0) -> Immersion:
    """The level (mm, upright the draft at x_ref) that gives ``volume`` (mm³) at a fixed trim and heel. The volume
    grows with the draft, so a bracketed secant method (Illinois) always converges."""
    if not 0 < volume < fl.total:
        raise ValueError(f"the volume {volume * MM3:.3f} m³ is not between 0 and the hull's {fl.total * MM3:.3f} m³")
    corners = np.array([[x, y, z] for x in (fl.x0, fl.x1) for y in (fl.y0, fl.y1) for z in (fl.z0, fl.z1)])
    reach = float(np.max(np.linalg.norm(corners - [fl.x_ref, 0.0, 0.0], axis=1)))
    lo, hi = -reach, reach      # the hull is clear of the water / under it at any attitude
    f_lo, f_hi = -volume, fl.total - volume
    T = fl.z0 + (fl.z1 - fl.z0) * volume / fl.total  # a prism with the hull's box
    side = 0
    for _ in range(60):
        im = fl.immerse(T, trim, heel)
        f = im.volume - volume
        if abs(f) <= VOL_TOL * volume:
            return im
        if f < 0:
            lo, f_lo = T, f
            if side == -1:
                f_hi /= 2
            side = -1
        else:
            hi, f_hi = T, f
            if side == 1:
                f_lo /= 2
            side = 1
        T = lo + (hi - lo) * (-f_lo) / (f_hi - f_lo)
    raise CadError(f"no draft for {volume * MM3:.4f} m³ after 60 cuts")


@with_openings
def equilibrium(cad: Cad, hull: Hull, displacement: float, lcg: float, tcg: float, vcg: float,
                x_ref: float | None = None, gm: bool = True, flood: Callable | None = None) -> Floating:
    """Free-floating equilibrium (HS-05): draft, trim and heel for a displacement (t) and a
    centre of gravity (m, ship frame). ``flood(cad, hull)``, when given, makes the flooded
    compartments in the scratch and gives the buoyancy weights (DS-03, :mod:`shipshape.damage`)."""
    G = np.array([lcg, tcg, vcg]) / MM
    with cad.scratch() as s:
        fl = Floater(cad, hull, s, x_ref, weights=flood(cad, hull) if flood else None)
        V0 = _target_volume(hull, displacement)
        start = upright_draft(fl, V0)

        def fun(x):
            im = fl.immerse(x[0], x[1], x[2])
            a, h = earth_axes(im.u)
            d = im.cob - G
            return np.array([(im.volume - V0) / V0, d @ a, d @ h]), im

        tol = np.array([VOL_TOL, LEVER_TOL, LEVER_TOL])
        sol = _newton(fun, np.array([start.level, 0.0, 0.0]), np.array([STEP_T, STEP_ANGLE, STEP_ANGLE]), tol)
        im: Immersion = sol.value  # type: ignore[assignment]
        gmt = None
        if gm:
            it = fl.waterplane_it(im)
            gmt = (it / im.volume + float((im.cob - G) @ im.u)) * MM
        fl.release()
        return _floating(fl, hull, im, fl.evaluations, gmt)


def _floating(fl: Floater, hull: Hull, im: Immersion, evaluations: int, gmt: float | None) -> Floating:
    ap, fp = fl.drafts(im, hull.lpp)
    return Floating(
        displacement=im.volume * MM3 * hull.density, volume=im.volume * MM3,
        draft=im.T * MM, draft_ap=ap * MM, draft_fp=fp * MM, trim=(ap - fp) * MM,
        trim_angle=im.trim, heel=im.heel,
        lcb=im.cob[0] * MM, tcb=im.cob[1] * MM, vcb=im.cob[2] * MM,
        gmt=gmt, evaluations=evaluations, notes=list(im.notes),
    )


# -- GZ and KN (ST-01 to ST-03) ----------------------------------------------------------------

@dataclass
class GzPoint:
    heel: float               # degrees
    gz: float                 # m
    level: float              # m, of the waterplane above (x_ref, 0, 0) along the up direction
    draft: float              # m at x_ref
    trim: float               # m, T_AP − T_FP
    trim_angle: float         # degrees
    lcb: float                # m
    tcb: float                # m
    vcb: float                # m
    heights: dict[str, float] = field(default_factory=dict)  # m above the waterplane, named points
    notes: list[str] = field(default_factory=list)


@dataclass
class GzCurve:
    """A GZ curve with free trim for one displacement and centre of gravity."""

    displacement: float       # t
    lcg: float                # m
    tcg: float                # m
    kg: float                 # m (the solid KG plus any free-surface correction)
    points: list[GzPoint]
    evaluations: int
    seconds: float = 0.0
    flooding: dict[str, float | None] = field(default_factory=dict)  # name → angle (degrees) where it goes under
    x_ref: float = 0.0        # m, the reference station of the levels and drafts

    @property
    def heel(self) -> np.ndarray:
        return np.array([p.heel for p in self.points])

    @property
    def gz(self) -> np.ndarray:
        return np.array([p.gz for p in self.points])

    def first_immersion(self, names: Sequence[str] | None = None) -> float | None:
        """The smallest heel (degrees) at which one of the named points (default: all) goes under."""
        angles = [a for n, a in self.flooding.items() if a is not None and (names is None or n in names)]
        return min(angles) if angles else None


def _first_under(points: Sequence["GzPoint"], x_ref: float, p: np.ndarray) -> float | None:
    """The heel (degrees) at which a ship-frame point (mm) first goes under the water.

    Between the solved heels, the level and the trim angle are natural cubic splines of the
    heel; the point's height is then exact for each heel, and bisection finds its zero.
    """
    from .criteria import Spline

    ref = np.array([x_ref, 0.0, 0.0])
    if len(points) >= 2:
        ordered = sorted(points, key=lambda q: q.heel)   # a curve to port has falling heels
        heels = [q.heel for q in ordered]
        level_s = Spline(heels, [q.level / MM for q in ordered])
        trim_s = Spline(heels, [q.trim_angle for q in ordered])

    def height(k: int, phi: float) -> float:
        return float((p - ref) @ up_vector(trim_s(phi), phi)) - level_s(phi)

    if not points:
        return None
    if float((p - ref) @ up_vector(points[0].trim_angle, points[0].heel)) - points[0].level / MM <= 0:
        return float(points[0].heel)
    for k in range(1, len(points)):
        lo, hi = points[k - 1].heel, points[k].heel
        if height(k, hi) > 0:
            continue
        for _ in range(60):
            mid = (lo + hi) / 2
            if height(k, mid) > 0:
                lo = mid
            else:
                hi = mid
        return float((lo + hi) / 2)
    return None


@with_openings
def gz_curve(cad: Cad, hull: Hull, displacement: float, lcg: float, tcg: float, kg: float,
             heels: Sequence[float] = tuple(range(0, 85, 5)), points: dict[str, Sequence[float]] | None = None,
             x_ref: float | None = None, free_trim: bool = True, flood: Callable | None = None) -> GzCurve:
    """The GZ curve (ST-01) for a displacement (t) and a centre of gravity (m), at each heel
    (degrees, to starboard), with free trim. ``points`` are named ship-frame points (m), for
    example downflooding openings and deck edges (ST-03): the curve gives the heel at which
    each goes under. ``flood``: as :func:`equilibrium` (a damaged GZ curve, DS-04)."""
    import time

    t0 = time.perf_counter()
    G = np.array([lcg, tcg, kg]) / MM
    pts = {k: np.asarray(v, dtype=float) / MM for k, v in (points or {}).items()}
    out: list[GzPoint] = []
    with cad.scratch() as s:
        fl = Floater(cad, hull, s, x_ref, weights=flood(cad, hull) if flood else None)
        V0 = _target_volume(hull, displacement)
        start = upright_draft(fl, V0, heel=float(heels[0]) if len(heels) else 0.0)
        x = np.array([start.level, 0.0])
        J = None
        prev: list[np.ndarray] = []
        for heel in heels:
            def fun(xx, heel=heel):
                im = fl.immerse(xx[0], xx[1] if free_trim else 0.0, heel)
                a, _ = earth_axes(im.u)
                r = [(im.volume - V0) / V0]
                if free_trim:
                    r.append((im.cob - G) @ a)
                return np.array(r), im

            # Start from a straight-line guess through the last two solutions.
            guess = 2 * prev[-1] - prev[-2] if len(prev) >= 2 else x
            n = 2 if free_trim else 1
            sol = _newton(fun, guess[:n], np.array([STEP_T, STEP_ANGLE])[:n],
                          np.array([VOL_TOL, LEVER_TOL])[:n], J)
            J = sol.jacobian
            x = np.concatenate([sol.x, [0.0]])[:2] if not free_trim else sol.x
            prev.append(x.copy())
            im: Immersion = sol.value  # type: ignore[assignment]
            _, h = earth_axes(im.u)
            ap, fp = fl.drafts(im, hull.lpp)
            heights = {k: im.height(p) * MM for k, p in pts.items()}
            out.append(GzPoint(heel=float(heel), gz=float((im.cob - G) @ h) * MM, level=im.level * MM, draft=im.T * MM,
                               trim=(ap - fp) * MM, trim_angle=im.trim, lcb=im.cob[0] * MM, tcb=im.cob[1] * MM,
                               vcb=im.cob[2] * MM, heights=heights, notes=list(im.notes)))
        evaluations = fl.evaluations
        x_ref_used = fl.x_ref
        fl.release()
    curve = GzCurve(displacement=displacement, lcg=lcg, tcg=tcg, kg=kg, points=out, evaluations=evaluations,
                    seconds=time.perf_counter() - t0, x_ref=x_ref_used * MM)
    for k in pts:
        curve.flooding[k] = _first_under(out, x_ref_used, pts[k])
    return curve


def deck_edge(cad: Cad, hull: Hull, n: int = 10) -> dict[str, list[float]]:
    """Deck-edge points (m, ship frame) at n + 1 stations along the hull, on both sides.

    At each station the section's highest and widest point is the corner of the section's box:
    exact for a section whose widest point is at the deck; a hull with tumblehome gives a point
    outboard of the true deck edge, which is on the safe side for the immersion angle.
    """
    frame = hull.frame
    fwd = frame.fwd
    out: dict[str, list[float]] = {}
    with cad.scratch() as s:
        whole = cad.measure(hull.bodies)
        x0, x1 = _ship_extent(frame, list(whole.values()), 0)
        # Stations a little inside the ends, so that each cut crosses the hull.
        xs = [x0 + (x1 - x0) * (0.02 + 0.96 * i / n) for i in range(n + 1)]
        for i, x in enumerate(xs):
            if i:
                s.restore()
            top, half = -math.inf, 0.0
            for body in hull.bodies:
                bx0, bx1 = _ship_extent(frame, [whole[body]], 0)
                if not bx0 < x < bx1:
                    continue
                for piece in _split_at(cad, frame, body, frame.to_model([x, 0.0, 0.0]), fwd, []):
                    for f in _faces_on_plane(cad, frame, piece, 0, x, fwd):
                        prism = cad.extrude_face(piece, f.point, 1.0, s.name("deck"))
                        pb = cad.measure([prism])[prism]
                        z0, z1 = _ship_z_range(frame, pb)
                        y0, y1 = _ship_extent(frame, [pb], 1)
                        top = max(top, z1)
                        half = max(half, y1, -y0)
            if top > -math.inf:
                out[f"deck_p{i:02d}"] = [x * MM, half * MM, top * MM]
                out[f"deck_s{i:02d}"] = [x * MM, -half * MM, top * MM]
    return out


# -- a loading condition, end to end (ST-01, ST-03, ST-04 to ST-06) ---------------------------
