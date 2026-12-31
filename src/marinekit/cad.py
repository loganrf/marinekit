"""The one adapter between the marine plugins (Shipshape, Subshape) and SolidCraft.

Every SolidCraft command that the Python side sends goes through this module (spec R-01): when
the command contract changes, only this file changes. Values are in model coordinates and mm.
"""

from __future__ import annotations

import contextlib
import time
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Iterator, Sequence

import numpy as np
import solidcraft as sc

#: The SolidCraft versions (major.minor) this adapter is tested against. They must agree with
#: plugin/hosts.json (tests/test_hosts.py checks it). Rules: docs/solidcraft-versions.md.
SOLIDCRAFT_VERSIONS = ("0.68", "0.75", "0.79")
#: The newest tested version.
SOLIDCRAFT_VERSION = SOLIDCRAFT_VERSIONS[-1]


class CadError(RuntimeError):
    """A SolidCraft command failed or gave a result the caller cannot use."""


@dataclass
class Body:
    name: str
    volume: float            # mm³ (0 for an open body)
    area: float              # mm²
    center: np.ndarray       # mm, centre of volume
    bbox_min: np.ndarray
    bbox_max: np.ndarray
    closed: bool


@dataclass
class Face:
    index: int
    name: str
    kind: str                # plane | cylinder | spline | ...
    area: float              # mm²
    centroid: np.ndarray     # mm
    normal: np.ndarray | None  # outward unit normal of a planar face
    point: list[float]       # a point on the face that picks it


@dataclass
class Stats:
    """Command counts and time, to check the performance targets."""

    calls: dict[str, int] = field(default_factory=dict)
    ms: dict[str, float] = field(default_factory=dict)

    def add(self, command: str, ms: float) -> None:
        self.calls[command] = self.calls.get(command, 0) + 1
        self.ms[command] = self.ms.get(command, 0.0) + ms


class Cad:
    """A SolidCraft design session, as the marine plugins use it."""

    def __init__(self, session: Any) -> None:
        self.s = session
        self.stats = Stats()
        version = getattr(session, "server_version", "") or ""
        if version and ".".join(version.split(".")[:2]) not in SOLIDCRAFT_VERSIONS:
            # Not fatal: commands are checked by the server. Tests pin the version.
            tested = ", ".join(f"{v}.x" for v in SOLIDCRAFT_VERSIONS)
            self.version_warning = f"marinekit is tested with SolidCraft {tested}, the server is {version}"
        else:
            self.version_warning = ""

    # -- sessions -----------------------------------------------------------------------
    @classmethod
    def headless(cls, design: str | Path | None = None, allow_paths: Sequence[str | Path] = ()) -> "Cad":
        return cls(sc.headless(design=str(design) if design else None, allow_paths=[str(p) for p in allow_paths]))

    @classmethod
    def connect(cls, address: str, token: str | None = None, allow_paths: Sequence[str | Path] = ()) -> "Cad":
        return cls(sc.connect(address, token=token, allow_paths=[str(p) for p in allow_paths]))

    def close(self) -> None:
        self.s.close()

    def __enter__(self) -> "Cad":
        return self

    def __exit__(self, *exc: Any) -> None:
        self.close()

    # -- calling ------------------------------------------------------------------------
    def call(self, command: str, **params: Any) -> Any:
        t = time.perf_counter()
        try:
            return self.s.call(command, **{k: v for k, v in params.items() if v is not None})
        except sc.SolidCraftError as e:
            raise CadError(f"{command}: {e}") from e
        finally:
            self.stats.add(command, (time.perf_counter() - t) * 1000)

    # -- undo: analysis leaves the design as it was ----------------------------------------
    @contextlib.contextmanager
    def scratch(self) -> Iterator["Scratch"]:
        """Work that is undone at the end: temporary splits, slabs and copies."""
        cp = self.call("edit.checkpoint")["checkpoint"]
        sc_ = Scratch(self, cp)
        try:
            yield sc_
        finally:
            self.call("edit.restore_checkpoint", checkpoint=sc_.checkpoint)

    # -- bodies -------------------------------------------------------------------------
    def body_names(self) -> list[str]:
        return [b["name"] for b in self.call("inspect.measure", names_only=True)["bodies"]]

    def measure(self, bodies: Sequence[str] | None = None) -> dict[str, Body]:
        if bodies is not None and len(bodies) == 0:
            return {}
        r = self.call("inspect.measure", bodies=list(bodies) if bodies is not None else None)
        out = {}
        for b in r["bodies"]:
            bb = b.get("bbox") or {"min": [0, 0, 0], "max": [0, 0, 0]}
            out[b["name"]] = Body(
                name=b["name"],
                volume=float(b.get("volume_mm3") or 0.0),
                area=float(b.get("area_mm2") or 0.0),
                center=np.asarray(b.get("center_of_mass") or [np.nan] * 3, dtype=float),
                bbox_min=np.asarray(bb["min"], dtype=float),
                bbox_max=np.asarray(bb["max"], dtype=float),
                closed=bool(b.get("closed")),
            )
        missing = [u.get("body") for u in r.get("unmeasured_bodies", []) or []]
        if missing:
            raise CadError(f"SolidCraft could not measure {', '.join(map(str, missing))}")
        return out

    def faces(self, body: str) -> list[Face]:
        out = []
        for f in self.call("model.faces", body=body)["faces"]:
            n = f.get("plane_normal")
            out.append(Face(
                index=int(f["index"]), name=f.get("name", ""), kind=f.get("surface_type", "other"),
                area=float(f["area"]), centroid=np.asarray(f["centroid"], dtype=float),
                normal=np.asarray(n, dtype=float) if n is not None else None, point=list(f["point"]),
            ))
        return out

    def inertia(self, bodies: Sequence[str]) -> dict[str, tuple[float, np.ndarray, np.ndarray]]:
        """Mass (g), centre of mass (mm) and inertia tensor about it (g·mm², model axes) of
        closed bodies, integrated on their exact surfaces."""
        r = self.call("component.properties", component=0, descendants=True)
        want = set(bodies)
        out = {}
        for b in r["bodies"]:
            if b["name"] in want:
                if b.get("inertia_g_mm2") is None:
                    raise CadError(f"no inertia for {b['name']}")
                out[b["name"]] = (float(b["mass_g"]), np.asarray(b["center_of_mass"], dtype=float),
                                  np.asarray(b["inertia_g_mm2"], dtype=float))
        if set(out) != want:
            raise CadError(f"no mass properties for {', '.join(sorted(want - set(out)))}")
        return out

    # -- features -----------------------------------------------------------------------
    def box(self, name: str, length: float, width: float, height: float, corner: Sequence[float]) -> str:
        self.call("solid.box", length=length, width=width, height=height, corner=list(map(float, corner)), body_name=name)
        return name

    def insert_step(self, path: str | Path) -> list[str]:
        return list(self.call("file.insert_step", path=str(path))["created_bodies"])

    def split(self, body: str, origin: Sequence[float], normal: Sequence[float]) -> list[str]:
        """Splits a body by a plane. Returns the names of all pieces (the original name first)."""
        r = self.call("solid.split_body", body=body, plane={"origin": [float(v) for v in origin],
                                                              "normal": [float(v) for v in normal]})
        return [body] + [b for b in r.get("created_bodies", []) if b != body]

    def extrude_face(self, body: str, point: Sequence[float], distance: float, name: str) -> str:
        """A new body: the planar face at ``point`` extruded along its outward normal."""
        r = self.call("solid.extrude", face=[float(v) for v in point], face_body=body, distance=float(distance),
                      operation="new", body_name=name)
        created = r.get("created_bodies") or []
        if len(created) != 1:
            raise CadError(f"extruding a face of {body} made {created}")
        return created[0]

    # -- parameters, planes, sketches, folders ---------------------------------------------
    def parameters(self) -> dict[str, dict]:
        r = self.call("parameters.list", filter="user")
        return {p["name"]: p for p in r["parameters"]}

    def set_parameters(self, values: dict[str, str], comments: dict[str, str] | None = None) -> None:
        """Adds missing user parameters and changes the others in one rebuild."""
        have = self.parameters()
        comments = comments or {}
        change = {}
        for name, expr in values.items():
            if name in have:
                change[name] = expr
            else:
                self.call("parameters.add", name=name, expression=expr, comment=comments.get(name))
        if change:
            self.call("parameters.change", changes=change)

    def evaluate(self, expression: str) -> float:
        r = self.call("expr.evaluate", expression=expression)
        if not r.get("ok", False):
            raise CadError(f"cannot evaluate {expression!r}: {r.get('error')}")
        return float(r["value"])

    def offset_plane(self, name: str, base: Any, offset: str | float) -> int:
        r = self.call("construct.plane.offset", base=base, offset=offset, name=name)
        return int(r["feature"])

    def sketch(self, plane: Any, name: str) -> int:
        r = self.call("sketch.create", plane=plane, name=name)
        return int(r.get("sketch", r.get("feature", r.get("id"))))

    def finish_sketch(self) -> Any:
        return self.call("sketch.finish")

    def folder(self, name: str, features: Sequence[int]) -> int:
        r = self.call("timeline.group", name=name, features=[int(f) for f in features])
        return int(r.get("group", r.get("id", 0)))

    def save(self, path: str | Path) -> None:
        self.call("file.save", path=str(path))


@dataclass
class Scratch:
    """Inside :meth:`Cad.scratch`: names for temporary bodies, unique in the design."""

    cad: Cad
    checkpoint: int
    _n: int = 0

    def name(self, stem: str) -> str:
        self._n += 1
        return f"__ss_{stem}_{self._n}"

    def restore(self) -> None:
        """Back to the start of the scratch work, keeping the checkpoint for another restore."""
        self.cad.call("edit.restore_checkpoint", checkpoint=self.checkpoint, keep=True)
