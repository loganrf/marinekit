"""Battery energy, endurance and range of a battery-electric craft (EL1, EL-01 to EL-07).

This module has no hull, loading or CAD imports. It takes the power at each speed (the brake
power PB of the motors from a propeller calculation, or the electrical power of thrusters from a
data sheet) and gives the power from the battery, the current, the C-rate, the endurance, the
range and the energy per distance. It also finds the speed of maximum range.

- ``Battery``: the pack. ``chemistry`` (``lfp``, ``nmc``, ``lead``) sets the defaults that are
  not given (``CHEMISTRY``).
- ``Drive``: the motors and the controllers, the hotel load and the sea margin.
- ``battery_range``: the result at each speed and the best-range speed.

Equations (docs: "Shipshape battery-electric propulsion: scope", D2):

    L      = PB (1 + m) / P_rated
    P_dc   = PB (1 + m) / (eta_motor(L) eta_ctrl) + P_hotel
    P_draw = P_dc / eta_bus
    I      = 1000 P_draw / U,   I_r = 1000 E / (U H)
    f      = DoD SoH k_T (1 - reserve)
    t      = f H min(I_r / I, (I_r / I)^k)      (k: Peukert exponent; k = 1 gives f E / P_draw)
    R      = t V,   e = P_draw / V

Units: kW, kWh, V, A, h, kn, nm. Percent inputs are in %.
"""

from __future__ import annotations

import math
from dataclasses import asdict, dataclass, field
from typing import Iterable, Sequence

#: The defaults for each chemistry. Typical values from general practice, not from one source.
#: dod, reserve in %; c_rate in 1/h; rated_hours in h; specific_energy in Wh/kg and
#: energy_density in Wh/L at pack level (for battery sizing, EL3).
CHEMISTRY = {
    "lfp": {"dod": 90.0, "c_rate": 1.0, "peukert": 1.03, "rated_hours": 1.0,
            "specific_energy": 120.0, "energy_density": 200.0},
    "nmc": {"dod": 80.0, "c_rate": 1.0, "peukert": 1.03, "rated_hours": 1.0,
            "specific_energy": 160.0, "energy_density": 300.0},
    "lead": {"dod": 50.0, "c_rate": 0.2, "peukert": 1.2, "rated_hours": 20.0,
             "specific_energy": 35.0, "energy_density": 80.0},
}

#: The limits of the inputs (inclusive).
LIMITS = {
    "energy": (1e-6, math.inf), "voltage": (6.0, 1500.0), "dod": (10.0, 100.0), "soh": (50.0, 100.0),
    "temp_factor": (0.5, 1.0), "eta_bus": (0.7, 1.0), "c_rate": (0.05, 20.0), "peukert": (1.0, 1.5),
    "rated_hours": (1.0, 100.0), "reserve": (0.0, 50.0),
    "motor_eta": (0.5, 0.99), "ctrl_eta": (0.8, 1.0), "hotel": (0.0, math.inf), "margin": (0.0, 50.0),
}


def _check(name: str, value: float) -> None:
    lo, hi = LIMITS[name]
    if not (lo <= value <= hi) or math.isnan(value):
        raise ValueError(f"{name} {value:g} is outside {lo:g} to {hi:g}")


@dataclass
class Battery:
    """The battery pack (all packs together). Blank (None) values take the chemistry default."""

    energy: float                       # kWh, nominal
    voltage: float = 48.0               # V, nominal
    chemistry: str = "lfp"
    dod: float | None = None            # %, usable depth of discharge
    soh: float = 100.0                  # %, state of health (80: end of life)
    temp_factor: float = 1.0            # capacity factor for cold
    eta_bus: float = 0.98               # BMS, cables, fuses
    c_rate: float | None = None         # 1/h, continuous discharge limit
    peukert: float | None = None        # Peukert exponent k
    rated_hours: float | None = None    # h, discharge time of the rated capacity
    reserve: float = 10.0               # %, energy kept back
    defaults: list[str] = field(default_factory=list, repr=False)   # the fields filled from the chemistry

    def __post_init__(self) -> None:
        self.chemistry = str(self.chemistry).strip().lower()
        if self.chemistry not in CHEMISTRY:
            raise ValueError(f"chemistry {self.chemistry!r}: use {', '.join(CHEMISTRY)}")
        preset = CHEMISTRY[self.chemistry]
        for key in ("dod", "c_rate", "peukert", "rated_hours"):
            if getattr(self, key) is None:
                setattr(self, key, preset[key])
                self.defaults.append(key)
        for key in ("energy", "voltage", "dod", "soh", "temp_factor", "eta_bus", "c_rate", "peukert",
                    "rated_hours", "reserve"):
            _check(key, float(getattr(self, key)))

    @classmethod
    def preset(cls, chemistry: str, energy: float, **overrides) -> "Battery":
        return cls(energy=energy, chemistry=chemistry, **overrides)

    @property
    def usable_fraction(self) -> float:
        """f = DoD SoH k_T (1 - reserve)."""
        return self.dod / 100 * self.soh / 100 * self.temp_factor * (1 - self.reserve / 100)

    @property
    def usable_energy(self) -> float:
        """kWh that the craft can use (at the rated current)."""
        return self.energy * self.usable_fraction

    @property
    def rated_current(self) -> float:
        """A, the current that empties the rated energy in ``rated_hours``."""
        return 1000 * self.energy / (self.voltage * self.rated_hours)

    def endurance(self, p_draw: float) -> float:
        """h at a constant power ``p_draw`` (kW) from the battery."""
        if p_draw <= 0:
            return math.inf
        ratio = self.rated_current / (1000 * p_draw / self.voltage)
        return self.usable_fraction * self.rated_hours * min(ratio, ratio ** self.peukert)

    def as_dict(self) -> dict:
        d = {k: v for k, v in asdict(self).items() if k != "defaults"}
        return d | {"defaults": list(self.defaults), "usable_energy": self.usable_energy,
                    "usable_fraction": self.usable_fraction}


def parse_eta(text: str | float | Sequence) -> float | list[tuple[float, float]]:
    """A motor efficiency: ``0.92``, or pairs of load % and efficiency, ``10:0.80, 25:0.88, 100:0.92``
    (also ``[[10, 0.8], [25, 0.88]]``). Pairs are sorted by load."""
    if isinstance(text, (int, float)):
        _check("motor_eta", float(text))
        return float(text)
    if isinstance(text, str):
        s = text.strip()
        if ":" not in s:
            return parse_eta(float(s))
        pairs = []
        for part in s.replace(";", ",").split(","):
            if not part.strip():
                continue
            if part.count(":") != 1:
                raise ValueError(f"motor efficiency {part.strip()!r}: write load %:efficiency, for example 50:0.92")
            a, b = part.split(":")
            pairs.append((float(a), float(b)))
    else:
        pairs = [(float(a), float(b)) for a, b in text]
    if not pairs:
        raise ValueError("motor efficiency: no value")
    pairs.sort()
    for i, (load, eta) in enumerate(pairs):
        if load < 0:
            raise ValueError(f"motor efficiency: load {load:g} % is below 0")
        if i and load == pairs[i - 1][0]:
            raise ValueError(f"motor efficiency: load {load:g} % is given two times")
        _check("motor_eta", eta)
    return pairs[0][1] if len(pairs) == 1 else pairs


@dataclass
class Drive:
    """The motors and controllers (all of them), the other loads and the sea margin."""

    motor_rated: float | None = None    # kW, rated shaft power of all motors; None: constant efficiency, no check
    motor_eta: float | list = 0.92      # constant, or (load %, eta) pairs
    ctrl_eta: float = 0.97
    hotel: float = 0.0                  # kW
    margin: float = 15.0                # %, on PB
    electrical: bool = False            # True: the power is already electrical (thrusters from a data sheet)

    def __post_init__(self) -> None:
        self.motor_eta = parse_eta(self.motor_eta)
        if self.motor_rated is not None and not self.motor_rated > 0:
            raise ValueError("motor_rated must be above 0")
        for key in ("ctrl_eta", "hotel", "margin"):
            _check(key, float(getattr(self, key)))
        if isinstance(self.motor_eta, list) and self.motor_rated is None:
            raise ValueError("motor efficiency pairs need the motor rated power")

    def eta_at(self, load_pct: float | None) -> tuple[float, str | None]:
        """The motor efficiency at a load (%), and a note when the load is outside the pairs."""
        if not isinstance(self.motor_eta, list):
            return self.motor_eta, None
        pairs = self.motor_eta
        if load_pct is None:
            raise ValueError("a load is necessary for efficiency pairs")
        if load_pct < pairs[0][0]:
            return pairs[0][1], f"motor efficiency held at {pairs[0][1]:.2f} below load {pairs[0][0]:g} %"
        if load_pct > pairs[-1][0]:
            return pairs[-1][1], f"motor efficiency held at {pairs[-1][1]:.2f} above load {pairs[-1][0]:g} %"
        for (l0, e0), (l1, e1) in zip(pairs, pairs[1:]):
            if l0 <= load_pct <= l1:
                return e0 + (e1 - e0) * (load_pct - l0) / (l1 - l0), None
        return pairs[-1][1], None   # not reached

    def as_dict(self) -> dict:
        d = asdict(self)
        if isinstance(self.motor_eta, list):
            d["motor_eta"] = [list(p) for p in self.motor_eta]
        return d


@dataclass
class EnergyPoint:
    """The battery result at one speed."""

    speed: float                 # kn
    pb_kw: float                 # kW, brake power of all motors (or electrical power of all thrusters)
    motor_load_pct: float | None
    eta_motor: float
    p_draw_kw: float             # kW from the battery
    current_a: float
    c_rate: float                # 1/h
    endurance_h: float
    range_nm: float
    energy_per_nm: float         # kWh/nm
    notes: list[str] = field(default_factory=list)

    def as_dict(self) -> dict:
        return asdict(self)


COLUMNS = [f for f in EnergyPoint.__dataclass_fields__ if f != "notes"]


@dataclass
class EnergyResult:
    battery: Battery
    drive: Drive
    points: list[EnergyPoint]
    best_range: dict | None
    notes: list[str] = field(default_factory=list)

    def as_dict(self) -> dict:
        return {"battery": self.battery.as_dict(), "drive": self.drive.as_dict(),
                "points": [p.as_dict() for p in self.points], "best_range": self.best_range,
                "notes": list(self.notes)}


def energy_point(speed: float, pb_kw: float, battery: Battery, drive: Drive) -> EnergyPoint:
    """The battery result at one speed (kn) and power (kW)."""
    if speed <= 0:
        raise ValueError("speed must be above 0")
    if pb_kw < 0:
        raise ValueError("power must not be below 0")
    notes: list[str] = []
    if drive.electrical:
        load, eta_m, p_dc = None, 1.0, pb_kw + drive.hotel
    else:
        pbm = pb_kw * (1 + drive.margin / 100)
        load = None if drive.motor_rated is None else 100 * pbm / drive.motor_rated
        eta_m, note = drive.eta_at(load)
        if note:
            notes.append(note)
        if load is not None and load > 100 + 1e-9:
            notes.append(f"PB with margin {pbm:.4g} kW is above the motor rated power {drive.motor_rated:.4g} kW")
        p_dc = pbm / (eta_m * drive.ctrl_eta) + drive.hotel
    p_draw = p_dc / battery.eta_bus
    c = p_draw / battery.energy
    if c > battery.c_rate + 1e-12:
        notes.append(f"above the battery's continuous discharge limit (C-rate {c:.2f} > {battery.c_rate:.2f})")
    t = battery.endurance(p_draw)
    return EnergyPoint(speed, pb_kw, load, eta_m, p_draw, 1000 * p_draw / battery.voltage, c, t, t * speed,
                       p_draw / speed, notes)


def _best(points: Sequence[EnergyPoint]) -> tuple[dict | None, str | None]:
    """The speed of the smallest energy per nm: a parabola through the smallest row and its neighbours."""
    if not points:
        return None, None
    i = min(range(len(points)), key=lambda k: points[k].energy_per_nm)
    p = points[i]
    best = {"speed_kn": p.speed, "range_nm": p.range_nm, "energy_per_nm": p.energy_per_nm, "from_fit": False}
    if i == 0 or i == len(points) - 1:
        return best, "the best-range speed is at the end of the speed range: give a wider range"
    (x0, y0), (x1, y1), (x2, y2) = [(q.speed, q.energy_per_nm) for q in points[i - 1:i + 2]]
    den = (x0 - x1) * (x0 - x2) * (x1 - x2)
    a = (x2 * (y1 - y0) + x1 * (y0 - y2) + x0 * (y2 - y1)) / den
    b = (x2 * x2 * (y0 - y1) + x1 * x1 * (y2 - y0) + x0 * x0 * (y1 - y2)) / den
    if a <= 0:
        return best, None
    xv = -b / (2 * a)
    if not x0 <= xv <= x2:
        return best, None
    c = y0 - a * x0 * x0 - b * x0
    ev = a * xv * xv + b * xv + c
    # The range at the fitted speed from the energy: t = E_use / P_draw for k = 1; with Peukert,
    # scale the row's range by the change of e (a small step near the minimum).
    rng = p.range_nm * p.energy_per_nm / ev
    return {"speed_kn": xv, "range_nm": rng, "energy_per_nm": ev, "from_fit": True}, None


def battery_range(rows: Iterable, battery: Battery, drive: Drive, power_key: str = "pb_kw",
                  speed_key: str = "speed") -> EnergyResult:
    """The battery result at each row. A row is an object or a dict with ``speed`` (kn) and
    ``pb_kw`` (kW); rows with no power (None) are skipped. Rows are sorted by speed."""
    pts: list[EnergyPoint] = []
    for r in rows:
        get = r.get if isinstance(r, dict) else (lambda k, _r=r: getattr(_r, k, None))
        v, pb = get(speed_key), get(power_key)
        if v is None or pb is None or v <= 0:
            continue
        pts.append(energy_point(float(v), float(pb), battery, drive))
    pts.sort(key=lambda q: q.speed)
    notes: list[str] = []
    if not pts:
        raise ValueError("no speed with a power")
    best, note = _best(pts)
    if note:
        notes.append(note)
    if battery.chemistry == "lead" and battery.dod > 50 + 1e-9:
        notes.append("lead-acid at DoD above 50 % has a short cycle life")
    return EnergyResult(battery, drive, pts, best, notes)


def hotel_share_note(point: EnergyPoint, drive: Drive, battery: Battery) -> str | None:
    """Information note when the hotel load is more than half of the battery power."""
    if drive.hotel / battery.eta_bus > 0.5 * point.p_draw_kw:
        return f"the hotel load is more than half of the battery power at {point.speed:g} kn"
    return None


# -- battery sizing (EL3) ------------------------------------------------------------------------


@dataclass
class Sizing:
    """The battery for a target range at one speed."""

    speed: float                 # kn
    target_range_nm: float
    pb_kw: float
    p_draw_kw: float             # kW from the battery at the speed
    energy_kwh: float            # nominal energy
    mass_kg: float
    volume_l: float
    specific_energy: float       # Wh/kg
    energy_density: float        # Wh/L
    endurance_h: float
    range_nm: float              # with the sized battery (the check, V-13)
    c_rate_sets_size: bool
    notes: list[str] = field(default_factory=list)

    def as_dict(self) -> dict:
        return asdict(self)


def size_battery(speed: float, pb_kw: float, target_range_nm: float, battery: Battery, drive: Drive,
                 specific_energy: float | None = None, energy_density: float | None = None) -> Sizing:
    """The nominal battery energy that gives ``target_range_nm`` at ``speed`` (kn) and ``pb_kw``.
    ``battery`` gives the chemistry and the factors; its energy is not used.

    With r = E / (P H) (the rated current over the current), the endurance is f E / P for r >= 1 and
    f H r^k below, so E comes in closed form. If the C-rate limit needs more, E = P / C."""
    if speed <= 0:
        raise ValueError("speed must be above 0")
    if target_range_nm <= 0:
        raise ValueError("target range must be above 0")
    preset = CHEMISTRY[battery.chemistry]
    se = float(specific_energy or preset["specific_energy"])
    ed = float(energy_density or preset["energy_density"])
    if se <= 0 or ed <= 0:
        raise ValueError("specific energy and energy density must be above 0")
    p = energy_point(speed, pb_kw, battery, drive).p_draw_kw
    t = target_range_nm / speed
    f, h, k = battery.usable_fraction, battery.rated_hours, battery.peukert
    energy = t * p / f if t >= f * h else (t / (f * h)) ** (1 / k) * p * h
    notes = []
    c_set = p / energy > battery.c_rate + 1e-12
    if c_set:
        energy = p / battery.c_rate
        notes.append(f"the C-rate limit ({battery.c_rate:g}/h) sets the battery size: the range is more than "
                     "the target")
    sized = Battery(**{**{k2: v for k2, v in asdict(battery).items() if k2 != "defaults"}, "energy": energy})
    pt = energy_point(speed, pb_kw, sized, drive)
    notes.extend(pt.notes)
    return Sizing(speed, target_range_nm, pb_kw, p, energy, 1000 * energy / se, 1000 * energy / ed, se, ed,
                  pt.endurance_h, pt.range_nm, c_set, notes)
