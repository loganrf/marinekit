"""Units and densities. CAD values are in mm; results are in t, m, m², m³, t·m and degrees."""

from __future__ import annotations

MM = 1e-3          # m per mm
MM2 = 1e-6         # m² per mm²
MM3 = 1e-9         # m³ per mm³
MM4 = 1e-12        # m⁴ per mm⁴

SEAWATER = 1.025   # t/m³
FRESHWATER = 1.000  # t/m³

DENSITIES = {"seawater": SEAWATER, "freshwater": FRESHWATER, "fresh": FRESHWATER, "salt": SEAWATER}


def density(value: str | float) -> float:
    """A density in t/m³ from a number or a name (``seawater``, ``freshwater``)."""
    if isinstance(value, str):
        key = value.strip().lower()
        if key in DENSITIES:
            return DENSITIES[key]
        value = float(key)
    rho = float(value)
    if not 0.5 <= rho <= 2.0:
        raise ValueError(f"density {rho} t/m³ is outside 0.5 to 2.0")
    return rho
