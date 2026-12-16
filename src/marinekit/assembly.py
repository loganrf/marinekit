"""Analysis of a SolidCraft assembly (phase 6, step A1; spec AS-01 to AS-06 and AS-11).

A detailed design is an assembly: components (sub-assemblies) that hold bodies, and each body
has a physical material. This module reads the assembly and gives the analyses of the other
modules what they need:

- the hull: the ``envelope`` and ``appendage`` bodies, with ``opening`` bodies (HS-06);
- the lightship: a weight line for each body that has mass, grouped by top-level sub-assembly.

Moved from ``shipshape.assembly`` in Shipshape 0.8.0 (the Rust code is ``marinekit_host::assembly``).
The role keys are Shipshape's (``shipshape.role``); Subshape reads its own roles.

Roles
-----
A role is the component property ``shipshape.role``. A component without a role takes the role
of its parent component. A list (``envelope,weight``) gives a body more than one role.

=============  ===============  ============================================================
Role           Buoyancy         Mass
=============  ===============  ============================================================
envelope       yes              no
weight         no               yes, from the body's material
mass-item      no               yes, from the property ``shipshape.mass_kg`` (one value for
                                each placement of the component); the centre is
                                ``shipshape.cg_mm`` (x,y,z in the component's own axes), or
                                the centre of the component's bodies
appendage      yes              yes, from the material
tank           no               no (the contents come from the loading condition)
opening        removes volume   no
windage        no               no
ignore         no               no
=============  ===============  ============================================================

A closed body with no role (in a component with no role) is a ``weight`` body, with a warning.

Envelope from plates (AS-11)
----------------------------
A hull of plates and frames has no closed hull body. :func:`make_envelope` makes one with two
boolean cuts: a box round the plates is cut by the plates, which gives the outside air and one
piece for each closed compartment. The outside piece touches the sides or the bottom of the
box. A second box, cut by the outside piece, is the envelope. With an open deck, ``cap`` (m
above the baseline) closes the top. A gap between two plates lets the outside air into a
compartment: that compartment is then not in the envelope. The result lists the compartments
so that the user can see this.

Units: t, m in the results; the design is in mm.
"""

from __future__ import annotations

import re
from dataclasses import asdict, dataclass, field
from typing import Sequence

import numpy as np

from .cad import Body, Cad, CadError
from .frame import AxisMap
from .hydrostatics import Hull, _ship_extent
from .loading import Item
from .units import MM, MM3, SEAWATER

ROLE_KEY = "shipshape.role"
MASS_KEY = "shipshape.mass_kg"
CG_KEY = "shipshape.cg_mm"

ROLES = ("envelope", "weight", "mass-item", "appendage", "tank", "opening", "windage", "ignore")
#: The roles of the bodies in the windage silhouette (AS-10).
WINDAGE_ROLES = ("envelope", "weight", "mass-item", "appendage", "windage")

#: The names of the assembly's weight items in loading data start with this.
PREFIX = "Assembly: "
#: The name prefix of the weight items of the Shipshape lightship estimate (``shipshape.lightship``):
#: they leave the conditions when an assembly gives the lightship (as the Rust ``LIGHTSHIP_PREFIX``).
LIGHTSHIP_PREFIX = "Estimate: "

#: SolidCraft's material for a body with no material assigned.
DEFAULT_MATERIAL = "Default"

_SUFFIX = re.compile(r"^(?P<base>.*) \((?P<path>[^()]+)\)$")


@dataclass
class Part:
    """A component (AS-01)."""

    id: int
    name: str
    parent: int | None
    bodies: list[str]
    occurrences: list[dict]
    role: list[str] = field(default_factory=list)      # its own role, from the property
    bom_type: str = "normal"
    mass_kg: float | None = None
    cg_mm: list[float] | None = None


@dataclass
class BodyRef:
    """A body of the design, as it is placed: the name to use in commands, its component and the
    top-level sub-assembly (the weight group) that holds it."""

    name: str
    component: int
    placement: str          # "" for the first placement, else the occurrence path ("A:2/B:1")
    group: str
    roles: list[str]
    closed: bool


@dataclass
class WeightLine:
    name: str
    group: str
    source: str             # "material" or "mass-item"
    material: str
    mass: float             # t
    lcg: float              # m, ship frame
    tcg: float
    vcg: float
    inertia: list[list[float]] | None = None    # t·m², ship axes, about the line's own centre (AS-07)


@dataclass
class WeightGroup:
    name: str
    mass: float
    lcg: float
    tcg: float
    vcg: float
    lines: int


@dataclass
class Assembly:
    """The assembly as Shipshape reads it."""

    frame: AxisMap
    parts: dict[int, Part]
    bodies: list[BodyRef]
    lines: list[WeightLine]
    warnings: list[str]

    def with_role(self, role: str) -> list[str]:
        return [b.name for b in self.bodies if role in b.roles]

    def hull(self, density: float = SEAWATER, **kw) -> Hull:
        """The hull for all analyses (AS-03): envelope and appendage bodies, with the openings."""
        bodies = [b.name for b in self.bodies if {"envelope", "appendage"} & set(b.roles)]
        if not bodies:
            raise ValueError("the assembly has no body with the role envelope or appendage")
        return Hull(bodies=bodies, frame=self.frame, density=density, openings=self.with_role("opening"), **kw)

    def windage_bodies(self) -> list[str]:
        """The bodies that the wind sees (AS-10): all but the roles tank, opening and ignore."""
        return [b.name for b in self.bodies if set(b.roles) & set(WINDAGE_ROLES)]

    def groups(self) -> list[WeightGroup]:
        """The weight groups (one for each top-level sub-assembly), in the order of the design."""
        out: dict[str, list[WeightLine]] = {}
        for ln in self.lines:
            out.setdefault(ln.group, []).append(ln)
        return [_group(name, lines) for name, lines in out.items()]

    def total(self) -> WeightGroup:
        return _group("Lightship (assembly)", self.lines)

    def inertia(self) -> "Gyration":
        """The lightship inertia about its centre of gravity, and the radii of gyration (AS-07).
        A line with no inertia of its own (a mass item with no body) counts as a point mass."""
        tot = self.total()
        g = np.array([tot.lcg, tot.tcg, tot.vcg])
        inertia = np.zeros((3, 3))
        points = []
        for ln in self.lines:
            d = np.array([ln.lcg, ln.tcg, ln.vcg]) - g
            inertia += ln.mass * (float(d @ d) * np.eye(3) - np.outer(d, d))
            if ln.inertia is None:
                points.append(ln.name)
            else:
                inertia += np.asarray(ln.inertia)
        k = [float(np.sqrt(inertia[i, i] / tot.mass)) if tot.mass > 0 else float("nan") for i in range(3)]
        return Gyration(tot.mass, [float(v) for v in g], inertia.tolist(), k[0], k[1], k[2], points)

    def items(self) -> list[Item]:
        """The weight groups as lightship weight items (WT-01)."""
        return [Item(PREFIX + g.name, "lightship", g.mass, g.lcg, g.tcg, g.vcg) for g in self.groups() if g.mass > 0]

    def as_dict(self) -> dict:
        return {"groups": [asdict(g) for g in self.groups()], "total": asdict(self.total()),
                "inertia": self.inertia().as_dict(),
                "lines": [asdict(ln) for ln in self.lines],
                "bodies": [asdict(b) for b in self.bodies], "warnings": list(self.warnings)}


@dataclass
class Gyration:
    """The lightship inertia (AS-07): t·m² in the ship axes about G; radii of gyration in m
    (kxx: roll, about the x axis through G; kyy: pitch; kzz: yaw)."""

    mass: float
    centre: list[float]
    inertia: list[list[float]]
    kxx: float
    kyy: float
    kzz: float
    point_masses: list[str]

    def roll_period(self, gm: float) -> float:
        """The natural roll period (s) from kxx and GM: T = 2π·kxx / √(g·GM). It has no added
        mass of the water, so the real period is longer (often 5 % to 15 %)."""
        return 2 * np.pi * self.kxx / np.sqrt(9.81 * gm) if gm > 0 else float("nan")

    def as_dict(self) -> dict:
        return asdict(self)


def _group(name: str, lines: Sequence[WeightLine]) -> WeightGroup:
    mass = sum(ln.mass for ln in lines)
    if mass <= 0:
        return WeightGroup(name, 0.0, 0.0, 0.0, 0.0, len(lines))
    c = sum(ln.mass * np.array([ln.lcg, ln.tcg, ln.vcg]) for ln in lines) / mass
    return WeightGroup(name, float(mass), float(c[0]), float(c[1]), float(c[2]), len(lines))


# -- reading the component tree --------------------------------------------------------------

def _roles(text: str | None, where: str) -> list[str]:
    if not text:
        return []
    out = [r.strip().lower() for r in str(text).split(",") if r.strip()]
    bad = [r for r in out if r not in ROLES]
    if bad:
        raise ValueError(f"{where}: unknown role {', '.join(bad)}; the roles are {', '.join(ROLES)}")
    return out


def _number(text, where: str) -> float | None:
    if text is None or str(text).strip() == "":
        return None
    try:
        return float(str(text).strip())
    except ValueError:
        raise ValueError(f"{where}: {text!r} is not a number") from None


def _point(text, where: str) -> list[float] | None:
    if text is None or str(text).strip() == "":
        return None
    try:
        v = [float(t) for t in str(text).split(",")]
    except ValueError:
        v = []
    if len(v) != 3:
        raise ValueError(f"{where}: give x,y,z in mm, not {text!r}")
    return v


def read_parts(cad: Cad, roles: dict[str, str] | None = None) -> dict[int, Part]:
    """The components of the design with their roles and mass properties (AS-01, AS-02).
    ``roles`` (component name → role) is used in place of the property."""
    lst = cad.call("component.list", compact=True, bodies=True)
    parts: dict[int, Part] = {}
    for c in lst["components"]:
        bodies = c.get("bodies") or []
        parts[int(c["id"])] = Part(int(c["id"]), str(c["name"]), c.get("parent"),
                                   list(bodies) if isinstance(bodies, list) else [], list(c.get("occurrences") or []))
    for p in parts.values():
        md = cad.call("component.metadata", component=p.id)
        props = md.get("properties") or {}
        p.bom_type = md.get("bom_type") or "normal"
        where = f"component {p.name}"
        own = (roles or {}).get(p.name, props.get(ROLE_KEY))
        p.role = _roles(own, where)
        p.mass_kg = _number(props.get(MASS_KEY), f"{where}, {MASS_KEY}")
        p.cg_mm = _point(props.get(CG_KEY), f"{where}, {CG_KEY}")
    unknown = set(roles or {}) - {p.name for p in parts.values()}
    if unknown:
        raise ValueError(f"no component {', '.join(sorted(unknown))}")
    return parts


def _effective(parts: dict[int, Part], cid: int) -> tuple[list[str], int | None]:
    """The role of a component (its own, else its parent's), and the component that sets it."""
    seen = set()
    while cid is not None and cid not in seen:
        seen.add(cid)
        p = parts[cid]
        if p.role:
            return p.role, cid
        cid = p.parent
    return [], None


def _root(parts: dict[int, Part]) -> int:
    return next(p.id for p in parts.values() if p.parent is None)


def _top(parts: dict[int, Part], cid: int) -> str:
    """The weight group of a component: the child of the design that holds it."""
    root = _root(parts)
    if cid == root:
        return parts[root].name
    while parts[cid].parent not in (None, root):
        cid = parts[cid].parent
    return parts[cid].name


def _transform(occ: dict) -> np.ndarray:
    t = occ.get("transform")
    if not t:
        return np.eye(4)
    return np.array(t, dtype=float).T          # column-major in the reply


def _placement_matrix(parts: dict[int, Part], cid: int, path: str) -> np.ndarray:
    """The world transform of a placement of a component (the first placement when ``path`` is
    empty)."""
    occs = {o["name"]: (p.id, o) for p in parts.values() for o in p.occurrences}
    if path:
        m = np.eye(4)
        for name in path.split("/"):
            m = m @ _transform(occs[name][1])
        return m
    chain = []
    root = _root(parts)
    while cid != root and parts[cid].occurrences:
        occ = parts[cid].occurrences[0]
        chain.append(occ)
        cid = occ.get("parent", root)
    m = np.eye(4)
    for occ in reversed(chain):
        m = m @ _transform(occ)
    return m


def body_refs(cad: Cad, parts: dict[int, Part], measured: dict[str, Body],
              body_roles: dict[str, str] | None = None) -> tuple[list[BodyRef], list[str]]:
    """Each measured body with its component, placement, group and roles. ``body_roles`` (body
    name → role) is used in place of the component's role."""
    owner = {b: p.id for p in parts.values() for b in p.bodies}
    occ_comp = {o["name"]: p.id for p in parts.values() for o in p.occurrences}
    root = _root(parts)
    refs, warnings = [], []
    for name, b in measured.items():
        m = _SUFFIX.match(name)
        path = ""
        if m and all(seg in occ_comp for seg in m["path"].split("/")):
            path = m["path"]
            cid = occ_comp[path.split("/")[-1]]
            group = parts[occ_comp[path.split("/")[0]]].name
        else:
            cid = owner.get(name, root)
            group = _top(parts, cid)
        role, _ = _effective(parts, cid)
        if body_roles and name in body_roles:
            role = _roles(body_roles[name], f"body {name}")
        if not role:
            if b.closed:
                role = ["weight"]
                warnings.append(f"{name}: no role (in {parts[cid].name}); taken as weight")
            else:
                role = ["ignore"]
                warnings.append(f"{name}: an open body with no role; not used")
        refs.append(BodyRef(name, cid, path, group, role, b.closed))
    return refs, warnings


def _item_inertia(frame: AxisMap, members: Sequence["BodyRef"], info: dict, measured: dict[str, Body],
                  tensors: dict[str, np.ndarray], mass_t: float) -> list[list[float]] | None:
    """The inertia of a mass item: that of its bodies about their common centre, scaled to the
    item's mass (the mass is spread as the bodies' material mass is). None when no body has
    mass and inertia: the item is then a point mass."""
    have = [(float(info.get(r.name, {}).get("mass_g") or 0.0), np.asarray(measured[r.name].center, dtype=float),
             tensors[r.name]) for r in members if r.name in tensors]
    have = [h for h in have if h[0] > 0]
    total = sum(m for m, _, _ in have)
    if not have or total <= 0:
        return None
    c = sum(m * x for m, x, _ in have) / total
    inertia = np.zeros((3, 3))
    for m, x, t in have:
        d = x - c
        inertia += t + m * (float(d @ d) * np.eye(3) - np.outer(d, d))
    return _ship_inertia(frame, inertia * (mass_t * 1e6 / total))


def _inertia_map(cad: Cad, parts: dict[int, Part], measured: dict[str, Body]) -> dict[str, np.ndarray]:
    """The inertia tensor (g·mm², model axes, about the body's own centre) of each placed body,
    by the name that ``inspect.measure`` gives it. Bodies with no inertia are not in it."""
    occ_name = {int(o["id"]): o["name"] for p in parts.values() for o in p.occurrences}
    r = cad.call("component.properties", component=0, descendants=True)
    out: dict[str, np.ndarray] = {}
    for b in r.get("bodies", []):
        if b.get("inertia_g_mm2") is None:
            continue
        names = [occ_name.get(int(i), "") for i in b.get("path") or []]
        long = f"{b['name']} ({'/'.join(names)})"
        key = long if long in measured else b["name"]
        if key in measured and key not in out:
            out[key] = np.asarray(b["inertia_g_mm2"], dtype=float)
    return out


def _ship_inertia(frame: AxisMap, tensor_g_mm2: np.ndarray) -> list[list[float]]:
    """A tensor in model axes (g·mm²) in the ship axes (t·m²)."""
    r = frame.rotation
    return (r.T @ tensor_g_mm2 @ r * 1e-12).tolist()


# -- the weight list -------------------------------------------------------------------------

def read(cad: Cad, frame: AxisMap | None = None, roles: dict[str, str] | None = None,
         body_roles: dict[str, str] | None = None) -> Assembly:
    """Read the assembly: roles, bodies, and the lightship weight list (AS-01 to AS-06).
    ``roles``: component name → role, in place of the property; ``body_roles``: body name → role
    (for example the body that :func:`make_envelope` made)."""
    frame = frame or AxisMap()
    parts = read_parts(cad, roles)
    raw = cad.call("inspect.measure")
    info = {b["name"]: b for b in raw["bodies"]}
    measured = cad.measure()
    refs, warnings = body_refs(cad, parts, measured, body_roles)
    tensors = _inertia_map(cad, parts, measured)

    lines: list[WeightLine] = []
    items: dict[tuple[int, str], list[BodyRef]] = {}
    for r in refs:
        massive = {"weight", "appendage"} & set(r.roles)
        _, setter = _effective(parts, r.component)
        if "mass-item" in r.roles:
            items.setdefault((setter if setter is not None else r.component, r.placement), []).append(r)
            continue
        if not massive:
            continue
        b, d = measured[r.name], info.get(r.name, {})
        if not r.closed:
            warnings.append(f"{r.name}: an open body has no mass; not in the lightship")
            continue
        material = str(d.get("material") or DEFAULT_MATERIAL)
        mass = float(d.get("mass_g") or 0.0) * 1e-6
        if material == DEFAULT_MATERIAL:
            warnings.append(f"{r.name}: no material (SolidCraft's Default, {d.get('density_g_cm3')} g/cm³)")
        if mass <= 0 or b.volume <= 0:
            warnings.append(f"{r.name}: no measured mass; not in the lightship")
            continue
        c = frame.to_ship(b.center) * MM
        t = tensors.get(r.name)
        lines.append(WeightLine(r.name, r.group, "material", material, mass, float(c[0]), float(c[1]), float(c[2]),
                                _ship_inertia(frame, t) if t is not None else None))

    for (cid, path), members in items.items():
        p = parts[cid]
        label = p.name + (f" ({path})" if path else "")
        if p.mass_kg is None:
            warnings.append(f"{label}: mass-item with no {MASS_KEY}; the material mass is used")
            for r in members:
                d = info.get(r.name, {})
                mass = float(d.get("mass_g") or 0.0) * 1e-6
                if mass > 0:
                    c = frame.to_ship(measured[r.name].center) * MM
                    t = tensors.get(r.name)
                    lines.append(WeightLine(r.name, r.group, "material", str(d.get("material") or DEFAULT_MATERIAL),
                                            mass, float(c[0]), float(c[1]), float(c[2]),
                                            _ship_inertia(frame, t) if t is not None else None))
            continue
        if p.cg_mm is not None:
            world = (_placement_matrix(parts, cid, path) @ np.array([*p.cg_mm, 1.0]))[:3]
        else:
            vols = [(measured[r.name].volume, measured[r.name].center) for r in members if measured[r.name].volume > 0]
            if not vols:
                warnings.append(f"{label}: mass-item with no closed body and no {CG_KEY}; not in the lightship")
                continue
            v = sum(w for w, _ in vols)
            world = sum(w * np.asarray(c) for w, c in vols) / v
        c = frame.to_ship(world) * MM
        lines.append(WeightLine(label, members[0].group, "mass-item", "", p.mass_kg * 1e-3,
                                float(c[0]), float(c[1]), float(c[2]),
                                _item_inertia(frame, members, info, measured, tensors, p.mass_kg * 1e-3)))
    for p in parts.values():
        if "mass-item" in p.role and p.mass_kg is not None and not any(k[0] == p.id for k in items):
            if p.cg_mm is None:
                warnings.append(f"{p.name}: mass-item with no body and no {CG_KEY}; not in the lightship")
                continue
            world = (_placement_matrix(parts, p.id, "") @ np.array([*p.cg_mm, 1.0]))[:3]
            c = frame.to_ship(world) * MM
            lines.append(WeightLine(p.name, _top(parts, p.id), "mass-item", "", p.mass_kg * 1e-3,
                                    float(c[0]), float(c[1]), float(c[2])))
    if not lines:
        warnings.append("the assembly has no mass: give components the role weight or mass-item")
    return Assembly(frame, parts, refs, lines, warnings)


def with_assembly(data: dict, asm: Assembly, replace_estimate: bool = True,
                  condition: str | None = "Lightship (assembly)") -> dict:
    """The loading data (JSON) with the assembly's weight groups as lightship items. Items of an
    earlier assembly go out. Each condition gets the new items; with ``replace_estimate``, the
    items of the lightship estimate go out of the conditions (they stay in the item list). With
    ``condition``, the data also gets a condition of that name with the assembly items only."""
    gone = (PREFIX, LIGHTSHIP_PREFIX) if replace_estimate else (PREFIX,)
    out = dict(data)
    kept = [i for i in data.get("items", []) if not str(i.get("name", "")).startswith(PREFIX)]
    new = [{"name": i.name, "group": "lightship", "mass": round(i.mass, 6), "lcg": round(i.lcg, 6),
            "tcg": round(i.tcg, 6), "vcg": round(i.vcg, 6), "weight_group": i.name[len(PREFIX):]}
           for i in asm.items()]
    out["items"] = kept + new
    names = [i["name"] for i in new]
    conds = [{**c, "items": [n for n in c.get("items", []) if not str(n).startswith(gone)] + names}
             for c in data.get("conditions", []) if c.get("name") != condition]
    if condition:
        conds.append({"name": condition, "items": names, "fills": {}})
    out["conditions"] = conds
    return out


# -- envelope from plates (AS-11) ------------------------------------------------------------

@dataclass
class Envelope:
    body: str
    volume: float                       # m³
    plates: float                       # m³, the volume of the plates and frames
    compartments: list[dict]            # name, volume (m³), lcg, tcg, vcg (m)
    notes: list[str]

    def as_dict(self) -> dict:
        return asdict(self)


def _free_name(cad: Cad, stem: str) -> str:
    names = set(cad.body_names())
    n = 1
    while f"{stem}_{n}" in names:
        n += 1
    return f"{stem}_{n}"


def _air_box(cad: Cad, frame: AxisMap, lo: np.ndarray, hi: np.ndarray, name: str, cap_mm: float | None) -> str:
    cad.box(name, *(hi - lo), lo)
    if cap_mm is None:
        return name
    pieces = cad.split(name, frame.to_model([0.0, 0.0, cap_mm]), frame.upv)
    meas = cad.measure(pieces)
    above = [n for n in pieces if frame.to_ship(meas[n].center)[2] > cap_mm]
    if above:
        cad.call("solid.remove", bodies=above)
    keep = [n for n in pieces if n not in above]
    if len(keep) != 1:
        raise CadError(f"the cap plane did not cut the air box in two ({pieces})")
    if keep[0] != name:
        cad.call("body.rename", body=keep[0], name=name)
    return name


def make_envelope(cad: Cad, bodies: Sequence[str], frame: AxisMap | None = None, cap: float | None = None,
                  margin: float = 200.0, name: str = "Envelope", keep_compartments: bool = False) -> Envelope:
    """A closed envelope body from plates and frames (AS-11). ``bodies``: the plate and frame
    bodies. ``cap``: m above the baseline, the top of an open deck. The envelope stays in the
    design (use ``cad.scratch()`` for a temporary one); the work bodies are removed."""
    frame = frame or AxisMap()
    bodies = list(bodies)
    meas = cad.measure(bodies)
    plates = sum(b.volume for b in meas.values()) * MM3
    lo = np.min([b.bbox_min for b in meas.values()], axis=0) - margin
    hi = np.max([b.bbox_max for b in meas.values()], axis=0) + margin
    cap_mm = cap / MM if cap is not None else None
    air = _air_box(cad, frame, lo, hi, _free_name(cad, "__ss_air"), cap_mm)
    box = cad.measure([air])[air]
    ext = [_ship_extent(frame, [box], a) for a in range(3)]
    r = cad.call("solid.combine", target=air, tools=bodies, operation="cut", keep_tools=True)
    lumps = [air] + [b for b in r.get("created_bodies", []) or [] if b != air]
    lm = cad.measure(lumps)

    def outside(b: Body) -> bool:
        tol = 1.0
        for a in range(3):
            e = _ship_extent(frame, [b], a)
            if e[0] < ext[a][0] + tol:
                return True
            if (a < 2 or cap_mm is None) and e[1] > ext[a][1] - tol:
                return True
        return False

    out = [n for n in lumps if outside(lm[n])]
    inner = [n for n in lumps if n not in out]
    env = _air_box(cad, frame, lo, hi, name, cap_mm)
    if not out:
        raise CadError("no outside air: the box round the plates is not larger than the plates")
    cad.call("solid.combine", target=env, tools=out, operation="cut")
    e = cad.measure([env])[env]
    comps = []
    for i, n in enumerate(sorted(inner, key=lambda n: frame.to_ship(lm[n].center)[0])):
        c = frame.to_ship(lm[n].center) * MM
        comps.append({"name": f"Compartment {i + 1}", "body": n if keep_compartments else None,
                      "volume": lm[n].volume * MM3, "lcg": float(c[0]), "tcg": float(c[1]), "vcg": float(c[2])})
    if not keep_compartments and inner:
        cad.call("solid.remove", bodies=inner)
    notes = []
    if not inner:
        notes.append("no closed compartment: the plates do not close a volume. Look for gaps at the joints, "
                     "or give a cap height for an open deck")
    return Envelope(env, e.volume * MM3, plates, comps, notes)
