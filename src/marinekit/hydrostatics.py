"""The hull and the waterplane cut on the exact B-rep (spec HS-01 to HS-07): the core that the
Shipshape and Subshape analyses share.

Method: cut the hull with a plane (``solid.split_body``) and measure the pieces. The cut face of a
waterplane is the waterplane. Its second moments come from a prism extruded from the cut face:
for a prism of thickness t and density ρ, the in-plane terms of its mass covariance are ρ·t times
the area second moments, with no approximation (see ``_area_moments``). Openings to the sea
(HS-06) are cut out first (``with_openings``). All temporary geometry is undone with a checkpoint.

Moved from ``shipshape.hydrostatics`` in Shipshape 0.8.0. The upright hydrostatic table and the
Bonjean curves stay in Shipshape (surface craft only).
"""

from __future__ import annotations

import functools
import math
from dataclasses import dataclass, field, replace
from typing import Sequence

import numpy as np

from .cad import Body, Cad, CadError, Face
from .frame import AxisMap
from .units import SEAWATER

#: Distance (mm) within which a face counts as lying on the cut plane.
ON_PLANE = 1e-3
#: R-03, first retry: when a split fails, retry with the plane moved by this much (mm), both ways.
NUDGE = 0.01
#: Distance (mm) within which a piece or a face counts as on a waterplane cut, also after an
#: R-03 retry has moved the cut by NUDGE.
CUT_TOL = NUDGE + ON_PLANE


@dataclass
class Hull:
    """What to analyse: the hull body (or bodies) and where the ship frame is."""

    bodies: list[str]
    frame: AxisMap = field(default_factory=AxisMap)
    density: float = SEAWATER           # t/m³
    midship_x: float | None = None      # mm from AP; default: the middle of the waterline
    lpp: float | None = None            # mm; the length for MCT; default: LWL
    openings: list[str] = field(default_factory=list)   # HS-06: bodies open to the sea, such as a moon pool


# -- openings to the sea (HS-06) ------------------------------------------------------------

def cut_openings(cad: Cad, hull: Hull) -> Hull:
    """Cut the hull's openings (bodies open to the sea, such as a moon pool or a sea chest) out of
    its bodies, in the design. Returns the hull with no openings and with any new pieces. Use it
    inside ``cad.scratch()``: the cut is temporary."""
    bodies = list(hull.bodies)
    for i, body in enumerate(hull.bodies):
        r = cad.call("solid.combine", target=body, tools=list(hull.openings), operation="cut",
                     keep_tools=i < len(hull.bodies) - 1)
        bodies += [b for b in r.get("created_bodies", []) or [] if b not in bodies and b not in hull.openings]
    return replace(hull, bodies=bodies, openings=[])


def with_openings(func):
    """For an analysis ``func(cad, hull, ...)``: with openings, run it on the hull with the
    openings cut out, and then undo the cut."""
    @functools.wraps(func)
    def run(cad, hull, *args, **kwargs):
        if not getattr(hull, "openings", None):
            return func(cad, hull, *args, **kwargs)
        with cad.scratch():
            return func(cad, cut_openings(cad, hull), *args, **kwargs)
    return run


# -- geometry helpers ----------------------------------------------------------------------

def _ship_z_range(frame: AxisMap, b: Body) -> tuple[float, float]:
    """The body's extent along the ship's z, from its model bounding box (exact when the
    frame's axes are model axes)."""
    corners = np.array([[x, y, z] for x in (b.bbox_min[0], b.bbox_max[0])
                        for y in (b.bbox_min[1], b.bbox_max[1])
                        for z in (b.bbox_min[2], b.bbox_max[2])])
    zs = [frame.to_ship(c)[2] for c in corners]
    return min(zs), max(zs)


def _ship_extent(frame: AxisMap, bodies: Sequence[Body], axis: int) -> tuple[float, float]:
    lo, hi = math.inf, -math.inf
    for b in bodies:
        for c in [[x, y, z] for x in (b.bbox_min[0], b.bbox_max[0])
                  for y in (b.bbox_min[1], b.bbox_max[1]) for z in (b.bbox_min[2], b.bbox_max[2])]:
            v = frame.to_ship(c)[axis]
            lo, hi = min(lo, v), max(hi, v)
    return lo, hi


def _box_corners(b: Body) -> np.ndarray:
    return np.array([[x, y, z] for x in (b.bbox_min[0], b.bbox_max[0])
                     for y in (b.bbox_min[1], b.bbox_max[1]) for z in (b.bbox_min[2], b.bbox_max[2])])


def _split_nudged(cad: Cad, body: str, origin: np.ndarray, normal: np.ndarray, notes: list[str]) -> list[str]:
    """``Cad.split`` with the R-03 retry: the plane moved by ±NUDGE mm when a split fails."""
    try:
        return cad.split(body, origin, normal)
    except CadError as first:
        for sign in (1, -1):
            try:
                pieces = cad.split(body, origin + sign * NUDGE * normal, normal)
                notes.append(f"split of {body} retried {sign * NUDGE:+} mm off the plane (R-03): {first}")
                return pieces
            except CadError:
                continue
        raise


#: R-03, second retry: the planes that cut a body in two before the real cut, by the ship axis of
#: their normal.
_HALVES = (("port", "the centreplane"), ("fwd", "a transverse plane"), ("upv", "a waterplane"))


def _split_at(cad: Cad, frame: AxisMap, body: str, origin: np.ndarray, normal: np.ndarray, notes: list[str],
              seams: list[tuple[np.ndarray, np.ndarray]] | None = None) -> list[str]:
    """Split a body by a plane, with two retries when the CAD kernel refuses the cut (spec R-03).

    First retry: the plane moved by ±NUDGE mm. Second retry: the body cut in two by a ship plane at
    right angles to the cut, through the middle of the body's box (the centreplane, else a
    transverse plane, else a waterplane), and each part cut by the plane (with the first retry).
    The two parts touch on a new face inside the body; ``seams`` gets that plane (a point and its
    normal), so that the wetted surface can leave those faces out. A failed try is undone.
    """
    try:
        return _split_nudged(cad, body, origin, normal, notes)
    except CadError as e:
        first = e
    whole = cad.measure([body])[body]
    centre = (whole.bbox_min + whole.bbox_max) / 2
    for attr, label in _HALVES:
        axis = getattr(frame, attr)
        if abs(float(axis @ normal)) > 1 - 1e-9:
            continue
        cp = cad.call("edit.checkpoint")["checkpoint"]
        try:
            pieces: list[str] = []
            for part in cad.split(body, centre, axis):
                d = (_box_corners(cad.measure([part])[part]) - origin) @ normal
                if d.min() >= -ON_PLANE or d.max() <= ON_PLANE:
                    pieces.append(part)  # the part is on one side of the cut plane
                else:
                    pieces += _split_nudged(cad, part, origin, normal, notes)
        except CadError:
            cad.call("edit.restore_checkpoint", checkpoint=cp)
            continue
        # SolidCraft keeps 16 checkpoints: drop this one, so the caller's scratch checkpoint stays.
        cad.call("edit.restore_checkpoint", checkpoint=cp, forget=True)
        notes.append(f"split of {body} failed ({first}); cut in two on {label} first (R-03)")
        if seams is not None:
            seams.append((centre, axis))
        return pieces
    raise first


def _faces_on_seams(cad: Cad, body: str, seams: Sequence[tuple[np.ndarray, np.ndarray]]) -> list[Face]:
    """Planar faces of a body on a seam plane of an R-03 cut in two, with either normal: faces inside the hull."""
    out = []
    for f in cad.faces(body):
        if f.kind != "plane" or f.normal is None:
            continue
        for point, axis in seams:
            if abs(float(f.normal @ axis)) >= 1 - 1e-9 and abs(float((f.centroid - point) @ axis)) <= ON_PLANE:
                out.append(f)
                break
    return out


def _faces_on_plane(cad: Cad, frame: AxisMap, body: str, axis: int, value: float, normal: np.ndarray,
                    tol: float = ON_PLANE) -> list[Face]:
    """Planar faces of a body that lie on the ship plane ``axis = value`` (mm) with the outward
    normal ``normal`` (model direction)."""
    out = []
    for f in cad.faces(body):
        if f.kind != "plane" or f.normal is None:
            continue
        if float(f.normal @ normal) < 1 - 1e-9:
            continue
        if abs(frame.to_ship(f.centroid)[axis] - value) <= tol:
            out.append(f)
    return out


def _area_moments(cad: Cad, frame: AxisMap, faces: Sequence[tuple[str, Face]], scratch,
                  thickness: float) -> tuple[list[np.ndarray], list[np.ndarray], list[str]]:
    """For planar faces: the second moments ∫ r rᵀ dA (mm⁴, ship axes) about each face's own
    centroid (one 3 x 3 matrix per face), the centroids (mm, ship frame), and the names of the
    prisms made for them.

    Each face is extruded into a prism of ``thickness`` along its normal. For the prism, the
    covariance C = ρ ∫ r rᵀ dV about its centre of mass is ½ tr(I) 1 - I, from the inertia
    tensor I. Its in-plane block is ρ·t·∫ r rᵀ dA exactly; ρ·t = mass / face area. The face's
    centroid is the prism's centre of mass moved back by t/2. (The centroid that ``model.faces``
    gives is not exact: on the 100 ft hull it is up to 12 mm off.)
    """
    names = [cad.extrude_face(body, f.point, thickness, scratch.name("slab")) for body, f in faces]
    props = cad.inertia(names)
    moments, centroids = [], []
    for name, (_, f) in zip(names, faces):
        mass, com, inertia = props[name]
        cov = 0.5 * np.trace(inertia) * np.eye(3) - inertia
        rho_t = mass / f.area
        moments.append(frame.tensor_to_ship(cov) / rho_t)
        centroids.append(frame.to_ship(com - 0.5 * thickness * f.normal))
    return moments, centroids, names


# -- the table ------------------------------------------------------------------------------
