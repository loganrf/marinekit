"""Baselines and the compare of an assembly with a baseline (phase 6, step A3; spec AS-08, AS-09):
the records, the weight groups, the loading data of the assembly and the report.

Weight groups of the baseline: a lightship item's ``weight_group``, else its name (without the
prefix ``Estimate: `` or ``Assembly: ``).

Flags: a change larger than a limit. The limits are user settings. The defaults (5 % of the
lightship mass, 0.05 m of draft, 10 % of GMt) have no reference. A criterion that passed and now
fails is always a flag.

Units: t, m, degrees.

Moved from ``shipshape.compare`` in Shipshape 0.8.0. The runs of the conditions (with a criteria
set) are in the plugin: Shipshape ``save_baseline`` and ``compare``.
"""

from __future__ import annotations

import copy
import math
from dataclasses import asdict, dataclass, field
from typing import Sequence

import numpy as np

from .assembly import LIGHTSHIP_PREFIX as ESTIMATE, PREFIX as ASSEMBLY, Assembly
from .cad import Cad
from .hydrostatics import Hull
from .loading import Loading
from .units import MM, MM2, MM3

FORMAT = 1
LIMITS = {"mass_pct": 5.0, "draft_m": 0.05, "gmt_pct": 10.0}
NO_REFERENCE = "The default limits (5 % lightship mass, 0.05 m draft, 10 % GMt) have no reference."


def group_name(item: dict) -> str:
    """The weight group of a lightship item (dict form)."""
    if item.get("weight_group"):
        return str(item["weight_group"])
    name = str(item.get("name", ""))
    for p in (ASSEMBLY, ESTIMATE):
        if name.startswith(p):
            return name[len(p):]
    return name


def _groups(items: Sequence[dict], cad: Cad | None, hull: Hull, loading: Loading) -> list[dict]:
    """The lightship weight groups of loading data: mass and centre, and the items in each."""
    by_name = {i.name: i for i in loading.items}
    out: dict[str, list] = {}
    for d in items:
        if d.get("group", "lightship") != "lightship":
            continue
        it = by_name[d["name"]].resolve(cad, hull.frame)
        out.setdefault(group_name(d), []).append(it)
    rows = []
    for name, its in out.items():
        m = sum(float(i.mass) for i in its)
        c = sum(float(i.mass) * np.array([i.lcg, i.tcg, i.vcg]) for i in its) / m if m > 0 else np.zeros(3)
        rows.append({"name": name, "mass": m, "lcg": float(c[0]), "tcg": float(c[1]), "vcg": float(c[2]),
                     "items": [i.name for i in its]})
    return rows


def hull_signature(cad: Cad, hull: Hull) -> dict:
    """Volume (m³), area (m²) and ship-frame extents (m) of the hull bodies: a hull change shows."""
    from .hydrostatics import _ship_extent

    meas = cad.measure(hull.bodies)
    ext = [_ship_extent(hull.frame, list(meas.values()), a) for a in range(3)]
    return {"bodies": list(hull.bodies), "volume": sum(b.volume for b in meas.values()) * MM3,
            "area": sum(b.area for b in meas.values()) * MM2,
            "extent": [[lo * MM, hi * MM] for lo, hi in ext]}


@dataclass
class Baseline:
    name: str
    date: str
    hull: dict                  # hull_signature
    criteria: str | dict        # a built-in set name, or the set itself
    heels: list[float]
    loading: dict               # the loading data (JSON form)
    groups: list[dict]          # lightship weight groups
    conditions: list[dict]      # run_conditions
    format: int = FORMAT

    def as_dict(self) -> dict:
        return asdict(self)

    @classmethod
    def from_dict(cls, d: dict) -> "Baseline":
        if d.get("format", FORMAT) != FORMAT:
            raise ValueError(f"baseline format {d.get('format')} is not {FORMAT}")
        return cls(**{k: d[k] for k in ("name", "date", "hull", "criteria", "heels", "loading", "groups", "conditions")})


def _lightship_conditions(data: dict, names: Sequence[str] | None) -> list[str]:
    conds = [c["name"] for c in data.get("conditions", [])]
    if names:
        missing = [n for n in names if n not in conds]
        if missing:
            raise KeyError(f"no condition {', '.join(missing)}; there are {conds}")
        return list(names)
    return conds


def assembly_loading(base: Baseline, asm: Assembly) -> tuple[dict, list[str], list[str]]:
    """The baseline's loading data with the assembly's weight groups in place of the baseline
    groups of the same name. Returns the data, the modelled group names and the names of the
    groups that are not modelled yet."""
    data = copy.deepcopy(base.loading)
    asm_groups = {g.name: g for g in asm.groups() if g.mass > 0}
    modelled = [g["name"] for g in base.groups if g["name"] in asm_groups]
    not_modelled = [g["name"] for g in base.groups if g["name"] not in asm_groups]
    gone = {n for g in base.groups if g["name"] in asm_groups for n in g["items"]}
    gone |= {i["name"] for i in data.get("items", []) if str(i.get("name", "")).startswith(ASSEMBLY)}
    items = [i for i in data.get("items", []) if i["name"] not in gone]
    new = [{"name": ASSEMBLY + g.name, "group": "lightship", "weight_group": g.name, "mass": g.mass,
            "lcg": g.lcg, "tcg": g.tcg, "vcg": g.vcg} for g in asm_groups.values()]
    data["items"] = items + new
    light = {g_item for g in base.groups for g_item in g["items"]}
    for c in data.get("conditions", []):
        had = any(n in light for n in c.get("items", []))
        c["items"] = [n for n in c.get("items", []) if n not in gone]
        if had:
            c["items"] += [i["name"] for i in new]
    return data, modelled, not_modelled


@dataclass
class Comparison:
    baseline: str
    date: str
    limits: dict
    hull_changed: bool
    hull: dict
    groups: list[dict]          # name, status, baseline {mass..}, assembly {mass..}, change, change_pct, flag
    lightship: dict
    conditions: list[dict]      # name, rows [{quantity, baseline, assembly, change, flag}]
    criteria: list[dict]        # condition, id, text, baseline value/passed, assembly value/passed, flag
    flags: int
    notes: list[str] = field(default_factory=list)

    def as_dict(self) -> dict:
        return asdict(self)


def _change(a: float | None, b: float | None) -> float | None:
    if a is None or b is None or (isinstance(a, float) and math.isnan(a)) or (isinstance(b, float) and math.isnan(b)):
        return None
    return float(b) - float(a)


def _f(v, nd=3) -> str:
    if v is None:
        return "-"
    if isinstance(v, bool):
        return "pass" if v else "FAIL"
    return f"{v:.{nd}f}"


def report(c: Comparison) -> str:
    """The compare as Markdown: weight groups, conditions and criteria."""
    out = [f"# Compare with baseline \"{c.baseline}\" ({c.date})", "",
           f"Flags: {c.flags}. Limits: lightship mass {c.limits['mass_pct']:g} %, draft {c.limits['draft_m']:g} m, "
           f"GMt {c.limits['gmt_pct']:g} %.", ""]
    out += [f"- {n}" for n in c.notes] + ([""] if c.notes else [])
    out += ["## Weight groups (t, m)", "", "| Group | Status | Baseline t | Assembly t | Change t | Change % | VCG baseline | VCG assembly | Flag |",
            "| --- | --- | --- | --- | --- | --- | --- | --- | --- |"]
    for g in c.groups + [{"name": "Lightship", "status": "", **c.lightship}]:
        b, a = g["baseline"], g["assembly"]
        out.append(f"| {g['name']} | {g['status']} | {_f(b['mass'] if b else None)} | {_f(a['mass'] if a else None)} | "
                   f"{_f(g['change'])} | {_f(g['change_pct'], 1)} | {_f(b['vcg'] if b else None)} | "
                   f"{_f(a['vcg'] if a else None)} | {'FLAG' if g['flag'] else ''} |")
    out += ["", "## Conditions", ""]
    for cond in c.conditions:
        out += [f"### {cond['name']}", "", "| Quantity | Baseline | Assembly | Change | Flag |", "| --- | --- | --- | --- | --- |"]
        for r in cond["rows"]:
            out.append(f"| {r['quantity']} | {_f(r['baseline'])} | {_f(r['assembly'])} | {_f(r['change'])} | {'FLAG' if r['flag'] else ''} |")
        out.append("")
    out += ["## Criteria", "", "| Condition | Criterion | Limit | Baseline | Result | Assembly | Result | Flag |",
            "| --- | --- | --- | --- | --- | --- | --- | --- |"]
    for r in c.criteria:
        out.append(f"| {r['condition']} | {r['id']} {r['text']} | {_f(r['limit'])} {r['unit']} | {_f(r['baseline'])} | "
                   f"{_f(r['baseline_passed'])} | {_f(r['assembly'])} | {_f(r['assembly_passed'])} | {'FLAG' if r['flag'] else ''} |")
    return "\n".join(out) + "\n"
