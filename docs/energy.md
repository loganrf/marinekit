# Energy: battery, endurance and range (EL1)

Layer 1. Rust `marinekit_core::energy`, Python `marinekit.energy`. The two give the same results.
Shipshape and Subshape use it for battery-electric craft.

The input is the power at each speed:

- the brake power PB of all motors, from a propeller calculation, or
- the electrical power of all thrusters, from a data sheet (`Drive.electrical = True`).

The output at each speed is the power from the battery, the current, the C-rate, the endurance,
the range and the energy per nautical mile. The result also gives the speed of maximum range.

## Inputs

### Battery

| Field | Unit | Default | Limits |
| --- | --- | --- | --- |
| `energy` | kWh | required | above 0 |
| `voltage` | V | 48 | 6 to 1500 |
| `chemistry` | | `lfp` | `lfp`, `nmc`, `lead` |
| `dod` | % | lfp 90, nmc 80, lead 50 | 10 to 100 |
| `soh` | % | 100 | 50 to 100 |
| `temp_factor` | | 1.0 | 0.5 to 1.0 |
| `eta_bus` | | 0.98 | 0.7 to 1.0 |
| `c_rate` | 1/h | lfp 1, nmc 1, lead 0.2 | 0.05 to 20 |
| `peukert` | | lfp 1.03, nmc 1.03, lead 1.2 | 1.0 to 1.5 |
| `rated_hours` | h | lfp 1, nmc 1, lead 20 | 1 to 100 |
| `reserve` | % | 10 | 0 to 50 |

The chemistry defaults are typical values. They are not from one source. Give your own values when
you have the data sheet of the battery.

### Drive

| Field | Unit | Default | Limits |
| --- | --- | --- | --- |
| `motor_rated` | kW | none | above 0 |
| `motor_eta` | | 0.92 | 0.5 to 0.99, a constant or pairs `load %:eta` |
| `ctrl_eta` | | 0.97 | 0.8 to 1.0 |
| `hotel` | kW | 0 | 0 or more |
| `margin` | % | 15 | 0 to 50 |
| `electrical` | | false | |

Efficiency pairs need `motor_rated`. Between two pairs the efficiency is linear. Below the first
pair and above the last pair, the end value is used and the result gets a note.

## Method

```
L      = PB (1 + m) / P_rated
P_dc   = PB (1 + m) / (eta_motor(L) eta_ctrl) + P_hotel      (electrical: P_dc = P + P_hotel)
P_draw = P_dc / eta_bus
I      = 1000 P_draw / U,   I_r = 1000 E / (U H)
f      = DoD SoH k_T (1 - reserve)
t      = f H min(I_r / I, (I_r / I)^k)
R      = t V,   e = P_draw / V
```

- With k = 1, t = f E / P_draw.
- The minimum stops a lead-acid battery from giving more than its rated energy at a low current.
- The speed of maximum range is the speed with the smallest e. The calculation finds the row with the
  smallest e and puts a parabola through that row and the rows next to it. If the smallest e is at
  the first or the last row, there is no fit and the result gets a note.

## Notes

| Condition | Note |
| --- | --- |
| P_draw / E above `c_rate` | above the battery's continuous discharge limit |
| PB (1 + m) above `motor_rated` | above the motor rated power |
| Load outside the efficiency pairs | motor efficiency held at the end value |
| Best range at the first or last speed | give a wider speed range |
| Lead-acid and DoD above 50 % | short cycle life |

## Check (V-10)

`test_v10_hand_calculation` (Python and Rust): 10 kWh, 48 V, DoD 80 %, reserve 0, k = 1,
eta_bus 1, motor 0.9, controller 0.95, hotel 300 W, no margin. PB 0.03, 0.2 and 0.8 kW at 1, 2 and
4 kn. Each value agrees with the hand calculation to 1e-12. The best-range speed is 2.6468 kn in
both languages.

## Battery sizing (EL3)

`size_battery(speed, pb_kw, target_range_nm, battery, drive, specific_energy, energy_density)` (Python)
and `size_battery` (Rust) give the nominal energy for a target range at one speed. The battery gives
the chemistry and the factors; its energy is not used.

With r = E / (P H), the ratio of the rated current to the current:

- r ≥ 1: t = f E / P, so E = t P / f.
- r < 1: t = f H r^k, so E = (t / (f H))^(1/k) P H.

Here t = target range / speed and P is the battery power at that speed. If P / E is above the
C-rate limit, E = P / C-rate and a note says that the C-rate sets the size.

Mass = E / specific energy (Wh/kg) and volume = E / energy density (Wh/L). The defaults are the
chemistry presets (LFP 120 Wh/kg, 200 Wh/L; NMC 160, 300; lead-acid 35, 80). The volume is a check
only.

Check V-13: the sized battery, run back through `energy_point`, gives the target range (tests in
both languages, both Peukert branches).
