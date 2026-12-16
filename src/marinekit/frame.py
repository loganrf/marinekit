"""The ship frame and its map to the model axes.

Ship frame: x forward from the aft perpendicular (AP), y to port, z up from the baseline.
SolidCraft stores lengths in mm, so the map works in mm. Results are converted to metres
at the edge (see :mod:`marinekit.units`).
"""

from __future__ import annotations

from dataclasses import asdict, dataclass, field
from typing import Sequence

import numpy as np

_AXES = {
    "+X": (1.0, 0.0, 0.0), "-X": (-1.0, 0.0, 0.0),
    "+Y": (0.0, 1.0, 0.0), "-Y": (0.0, -1.0, 0.0),
    "+Z": (0.0, 0.0, 1.0), "-Z": (0.0, 0.0, -1.0),
}


def _axis(v: str | Sequence[float]) -> np.ndarray:
    a = np.asarray(_AXES[v.upper()] if isinstance(v, str) else v, dtype=float)
    n = np.linalg.norm(a)
    if n == 0:
        raise ValueError("an axis must not be zero")
    return a / n


@dataclass
class AxisMap:
    """Where the ship frame sits in the model.

    ``origin`` is the model point (mm) of AP, centreplane and baseline. ``forward`` and ``up``
    are model directions (``"+Y"`` or a vector). Port follows from the right-hand rule:
    port = up x forward.
    """

    origin: list[float] = field(default_factory=lambda: [0.0, 0.0, 0.0])
    forward: str | list[float] = "+X"
    up: str | list[float] = "+Z"

    def __post_init__(self) -> None:
        f, u = _axis(self.forward), _axis(self.up)
        if abs(float(f @ u)) > 1e-9:
            raise ValueError("forward and up must be perpendicular")

    # -- the rotation: columns are the ship axes in model coordinates -------------------
    @property
    def rotation(self) -> np.ndarray:
        f, u = _axis(self.forward), _axis(self.up)
        p = np.cross(u, f)
        return np.column_stack([f, p, u])

    @property
    def fwd(self) -> np.ndarray:
        return self.rotation[:, 0]

    @property
    def port(self) -> np.ndarray:
        return self.rotation[:, 1]

    @property
    def upv(self) -> np.ndarray:
        return self.rotation[:, 2]

    def to_model(self, p: Sequence[float]) -> np.ndarray:
        """A ship-frame point (mm) in model coordinates (mm)."""
        return np.asarray(self.origin, dtype=float) + self.rotation @ np.asarray(p, dtype=float)

    def to_ship(self, p: Sequence[float]) -> np.ndarray:
        """A model point (mm) in the ship frame (mm)."""
        return self.rotation.T @ (np.asarray(p, dtype=float) - np.asarray(self.origin, dtype=float))

    def dir_to_model(self, v: Sequence[float]) -> np.ndarray:
        return self.rotation @ np.asarray(v, dtype=float)

    def tensor_to_ship(self, t: np.ndarray) -> np.ndarray:
        """A second-order tensor (inertia, covariance) from model axes to ship axes."""
        r = self.rotation
        return r.T @ np.asarray(t, dtype=float) @ r

    def to_json(self) -> dict:
        return asdict(self)

    @classmethod
    def from_json(cls, data: dict) -> "AxisMap":
        return cls(**data)
