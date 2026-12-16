# Test data

`t200-16v.csv` and `t200-20v.csv` are the 16 V and 20 V sheets of the Blue Robotics
"T200 Public Performance Data 10-20V (September 2019)" workbook. The columns are copied
without change: PWM signal (µs), rpm, current (A), voltage (V), power (W) and thrust (kgf).
Negative thrust rows (reverse) are kept; the thruster model does not use them.

Source: Blue Robotics, T200 Thruster technical details, https://bluerobotics.com/store/thrusters/t100-t200-thrusters/t200-thruster-r2-rp/
The data is used here only as test input for check V-12 (bollard points come back exactly).
