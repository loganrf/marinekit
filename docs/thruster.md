# Thrusters from a data sheet (EL2)

`marinekit.thruster` (Python) and `marinekit_core::thruster` (Rust) give the electrical power of
small thrusters (ROV, AUV, USV) from the maker's bollard data. The two give the same numbers.

## Input

A CSV file with a header row. Give:

- a power column: `power_w` or `power_kw` (electrical input power),
- a thrust column: `thrust_n`, `thrust_kgf` or `thrust_kn`,
- optional: `rpm`.

Other columns are not used. Rows with zero or negative thrust (reverse) are not used, and a note
says how many. At least 3 forward rows are necessary.

You also give `v_max` (kn): the advance speed where the thrust is zero at full power (the pitch
speed). Makers seldom give it. For the T200, 7 to 8 kn is a fair value.

## Model

1. The rows are sorted by power. Rows with the same power give their mean.
2. The thrust and rpm are made to rise with power (closest non-decreasing fit). A note says how
   many values changed.
3. A row at 0 W, 0 N is added.
4. Thrust at the advance speed VA and power P:

   T(VA, P) = T0(P) (1 − VA / Vmax(P))

   Vmax(P) = v_max · n(P) / n_max when the table has rpm, else v_max · sqrt(T0(P) / T0_max).
5. The power for a thrust is found by bisection. If full power cannot give the thrust, the
   result is "none" and a note says so.

The model uses the bollard power at the same rpm. A real propeller takes less torque at speed,
so the power is on the safe side (high).

## Speed table

If the maker gives thrust at more than one speed, give a second CSV with `speed_kn`, a power
column and a thrust column. Then the power comes from linear interpolation in thrust at the two
nearest speeds, then in speed. The bollard model is not used.

## Use with the hull

`thruster_points(rows, thruster, w, t, margin)` takes rows of speed (kn), RT (kN) and PE (kW).

- Thrust for one thruster: T = RT (1 + margin/100) / ((1 − t) · count).
- Advance speed: VA = V (1 − w).
- Output per speed: thrust (kN, one thruster), power_w (one thruster), pb_kw (all thrusters),
  rpm, load_pct (percent of full power).

`pb_kw` is electrical power. Give it to the battery model (`marinekit.energy`) with
`Drive(electrical=True)`: the motor and controller are already in the data sheet.

## Check V-12

The T200 20 V data rises with power, so each forward row with a single power comes back exactly
at VA = 0 (tests in both languages).
