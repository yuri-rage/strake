# Expressions

A series is an expression in MAVExplorer's syntax: message fields, arithmetic and
functions. Type one in **+ Add series**, or click a series name to edit it.

| Expression | Means |
|---|---|
| `ATT.Roll` | A field |
| `GPS[1].Spd` | A field of one instance of a multi-instance message |
| `ATT.DesRoll - ATT.Roll` | Arithmetic: `+ - * / % **` (`^` is also a power, not XOR) |
| `GPS.Status >= 3 && BAT.Volt < 11` | Comparisons (`< <= > >= == !=`) and logic (`&& \|\| !`), true = 1 and false = 0 |
| `XKF4.SS & 4 != 0` | Bitwise operators on whole numbers: `& \| << >>`, and `~x` (NOT, as in Python: `X & ~4` clears bit 2). As in Python, they bind more tightly than comparisons. Use `xor(a, b)` for exclusive or |
| `sqrt(VIBE.VibeX**2 + VIBE.VibeY**2)` | Functions (below) |
| `BAT.Curr:2` | Draw against the right axis |
| `GPS.Alt{GPS.Status >= 3}` | MAVExplorer's condition: keeps points only where the condition is true, as `where(GPS.Alt, GPS.Status >= 3)` does. The condition applies to the whole expression before `{…}`. Python's `and` and `or` work here too, as they do everywhere |
| `ATT.Roll<Roll>` | MAVExplorer's legend label, accepted so its graphs work; Strake's legend shows the expression |
| `ATT.Roll ATT.Pitch` | Several expressions, separated by spaces, add several series, as in MAVExplorer graphs |

Strake matches fields from different messages by time. The first field in the expression
sets the time base. Strake resamples the others onto it, each holding its last value. So
`A + B` has a point for every sample of A, and `B + A` one for every sample of B: put the
fastest field first when that matters.

Some uses:

- **Tracking error:** `ATT.DesRoll - ATT.Roll`
- **Total vibration:** `sqrt(VIBE.VibeX**2 + VIBE.VibeY**2 + VIBE.VibeZ**2)`, or
  `mag(VIBE.VibeX, VIBE.VibeY, VIBE.VibeZ)`
- **Climb rate from altitude:** `delta(CTUN.Alt)`
- **Energy used:** `integrate(BAT.Volt * BAT.Curr) / 3600` (watt-hours)
- **Current only with a good GPS fix:** `where(BAT.Curr, GPS.Status >= 3)`, for one series. The
  plots' [filter](plots.md#filter) applies a condition to every series, like MAVExplorer's
  `condition`
- **Heading error, wrapped:** `wrap_180(ATT.DesYaw - ATT.Yaw)`
- **One flag of a bitmask:** `bit(XKF4.SS, 2)`, or `XKF4.SS & 4 != 0`
- **Heading without the jump at north:** `unwrap(ATT.Yaw)`
- **Lag between demand and response:** adjust the delay in `shift(ATT.DesRoll, 0.05)` until
  the curve lines up with `ATT.Roll`
- **Filtering by frequency:** `lpf(IMU.GyrX, 20)` keeps what's below 20 Hz at any logging
  rate. (`lowpass`'s factor, as in MAVExplorer, depends on the rate.) `lpf` is the firmware's
  first-order filter, and as in the firmware, its effective cutoff falls below the requested
  one when the sample rate is less than about ten times the cutoff
- **What a filter setting would do:** `lpf2(IMU.GyrX, 40)` applies ArduPilot's 2-pole
  filter (the type used by `INS_GYRO_FILTER` and the `ATC_RAT_*_FLTD` D-term filters), showing
  the signal and the lag a 40 Hz setting would produce
- **Without the lag:** `zlpf2(IMU.GyrX, 40)` runs the same filter forward and then backward
  (as scipy's `filtfilt`), so peaks stay where they were. It uses later samples, so no
  flight controller could run it: use it to read a noisy signal, not to judge a filter
  setting
- **Glitches out:** `despike(BARO.Alt, 21)` replaces samples far from the median of the 21
  around them (a Hampel filter); `mmed(x, n)` is the moving median itself
- **Logging drops:** `rate(IMU.GyrX)` gives the IMU logging rate in Hz at each sample

The same conditions slice logs (`strake-convert slice IN OUT --where EXPR`), filter the Rows
pane, and set the plots' [filter](plots.md#filter). In Rows, bare field names belong to the
message shown (`Status < 3` on GPS rows); everywhere else, give the message name (`GPS.Status`).

## Custom series

A custom series is a named expression, such as `RollErr` for `ATT.DesRoll - ATT.Roll`.
Once defined, it works like a field:

- It appears under **Custom** at the top of the Fields pane. Click it to add it to the
  active plot, or drag it onto any plot.
- Its name works in any expression, such as `abs(RollErr)` or
  `where(RollErr, GPS.Status >= 3)`, and in other custom series. The editor's autocomplete
  includes it.
- It works with any open log that has the fields it uses, so one definition serves every
  flight.
- It works wherever plot series do (plots, Spectrum, XY), but not in Rows filters or
  `strake-convert`, which treat a bare name as a field.

### Create and edit

- To create one, click **+** beside the Fields filter, or right-click a series on a plot and
  choose **Save as custom series…**. The plots showing that expression then show the new
  name (Undo brings the expression back).
- To edit one, right-click it in Fields, or right-click its series on a plot. The editor
  also has **Delete**.
- Renaming a custom series also renames it in the plots that show it.

### Naming rules

- Names contain letters, digits and `_`, and start with a letter.
- A name can't be the same as a function's.
- A custom series can't refer to itself, directly or through others.
- You can't rename a custom series that another one uses.

### Units and storage

A custom series can have a **unit**, shown in legends and on the axis. Without one, an alias
of a field (`AltM = GPS.Alt`) or of a converted field (`feet(GPS.Alt)`) keeps that unit, and
anything else has none. Pointing at a custom series in Fields shows its definition and
whether the log shown has the fields it uses, without evaluating it. Changing a definition
redoes only the series that use it.

Custom series are stored in `custom_series.ron` in Strake's config folder (see
[Settings and files](settings.md#where-strake-keeps-its-files)). A saved workspace includes
the custom series its plots use (see [Your own workspaces](workspaces.md#your-own-workspaces)).
To share or move them all, use **File → Custom series → Export custom series…** (also on
right-click of **+** or of the Custom heading in Fields, and in the command palette), and
**Import custom series…** on the other computer. Importing keeps your own definition of a
name that is defined differently in the file, and says which.

## Functions

The Help window's **Expressions** page has the same list, with a search box.

| Function | Does |
|---|---|
| `abs(x)` | absolute value |
| `sqrt(x)` | square root |
| `sin(x)` | sine of x in radians |
| `cos(x)` | cosine of x in radians |
| `tan(x)` | tangent of x in radians |
| `asin(x)` | arcsine, in radians |
| `acos(x)` | arccosine, in radians |
| `atan(x)` | arctangent, in radians |
| `atan2(y, x)` | angle of (x, y), in radians |
| `exp(x)` | e to the power x |
| `log(x)`, `ln(x)` | natural logarithm |
| `log10(x)` | base-10 logarithm |
| `pow(x, p)` | x to the power p (also x**p) |
| `floor(x)` | round down |
| `ceil(x)` | round up |
| `round(x)` | round to nearest |
| `sign(x)` | -1, 0 or 1 |
| `degrees(x)` | radians to degrees |
| `radians(x)` | degrees to radians |
| `wrap_180(x)` | wrap angle to -180..180 |
| `wrap_360(x)` | wrap angle to 0..360 |
| `feet(x)` | meters to feet |
| `knots(x)` | m/s to knots |
| `kmh(x)` | m/s to km/h |
| `mph(x)` | m/s to miles per hour |
| `fahrenheit(x)` | °C to °F |
| `min(a, b)` | smaller of two |
| `max(a, b)` | larger of two |
| `fmod(a, b)` | remainder of a / b, with a's sign (`a % b` has b's, as in Python) |
| `where(x, cond)` | x where cond is true, a gap elsewhere (e.g. where(BAT.Curr, GPS.Status >= 3)) |
| `mode("NAME", ...)` | 1 while in any of these flight modes (names in quotes, or mode numbers), else 0: `where(BAT.Curr, mode("AUTO", "RTL"))` |
| `hypot(a, b, ...)`, `mag(a, b, ...)` | vector length sqrt(a² + b² + ...) |
| `constrain(x, lo, hi)`, `clamp(x, lo, hi)` | clamp x to lo..hi |
| `diff(x[, key])` | change from the previous sample; a gap is stepped over (the next value is compared with the last one before it) |
| `delta(x[, key[, time_us]])` | rate of change per second, by the rows' times or by a time field in µs |
| `integrate(x)` | running integral over time |
| `cumsum(x)` | running sum of samples |
| `lowpass(x, factor)`, `lowpass(x, key, factor)` | low-pass filter; factor 0..1, higher = smoother |
| `mavg(x, n)`, `smooth(x, n)` | centered moving average over n samples |
| `lpf(x, hz)` | first-order low-pass filter with its cutoff in Hz, using each sample's own time step: ArduPilot's `LowPassFilter` |
| `lpf2(x, hz)` | 2-pole low-pass filter: ArduPilot's `LowPassFilter2p` (Butterworth), run at the series' typical sample rate, with the cutoff capped at 0.4 × that rate as in the firmware. Exact for evenly spaced samples (raw or batch IMU logging), approximate otherwise |
| `hpf(x, hz)` | high-pass filter with its cutoff in Hz: `x - lpf(x, hz)` |
| `zlpf(x, hz)`, `zlpf2(x, hz)` | `lpf` or `lpf2` run forward and then backward: no lag, and twice the attenuation (the response at `hz` is squared). Analysis only: it uses later samples |
| `mmed(x, n)` | centered moving median over n samples |
| `despike(x, n[, t])` | x with outliers replaced by the moving median over n samples: those more than t (default 3) scaled median absolute deviations from it |
| `rms(x, n)` | centered moving RMS over n samples |
| `mstd(x, n)` | centered moving standard deviation over n samples |
| `unwrap(x[, period])` | removes the ±180° or 0/360° jumps from an angle in degrees; for radians, give `2*pi` (`unwrap(ATTITUDE.yaw, 2*pi)`) |
| `shift(x, dt)` | x delayed by dt seconds (advanced if dt is negative), for measuring lag |
| `dt(x)` | time in seconds since the previous sample of x's first field |
| `rate(x)` | sample rate of x's first field in Hz, for spotting logging drops. Combined with another message's fields, it holds its last value between samples |
| `param("NAME"[, default])` | a parameter's value at each sample, as it was changed in flight; default if the log doesn't have it |
| `first(x, cond)` | x's value where cond first holds (and x has a value), at every sample |
| `earth_field(lat, lon, axis)` | the WMM2025 Earth field at a position in degrees, when the log was flown: axis 0 north, 1 east, 2 down, in mGauss |
| `declination(lat, lon)` | the WMM2025 magnetic declination at a position, in degrees |
| `bit(x, n)` | 1 if bit n of x is set (bit 0 is the lowest), else 0 |
| `xor(a, b)` | bitwise exclusive or (`^` means a power, as in MAVExplorer) |

MAVExplorer's stateful functions take a key, a string or a number that names the state
they keep between samples: `lowpass(IMU.AccX, "ax", 0.9)`, `diff(GPS.Lat, "Lat")`,
`delta(GPS.Alt, 0, GPS.TimeUS)`. Strake works out a whole series at once, so it needs no key
and ignores one: with or without it, each function means what it means in MAVExplorer.

## Functions of whole messages

MAVExplorer's graphs also use functions that take whole messages, from pymavlink. Strake
has them too, so those graph files work unchanged:

| Function | Gives |
|---|---|
| `expected_mag(GPS, ATT).x` | the Earth field expected in the body frame from GPS's position and ATT's attitude, in mGauss: `.x`, `.y` or `.z` (optionally with roll, pitch and yaw adjustments in degrees after ATT) |
| `expected_mag_yaw(GPS, ATT, MAG).x` | the same, with the yaw the compass gives (`mag_yaw`) in place of ATT's (a yaw adjustment is ignored, as in pymavlink) |
| `expected_earth_field(GPS).x` | the Earth field at GPS's position, north, east, down |
| `earth_field_error(GPS, XKF2).x` | the EKF's estimate of the Earth field (`MN`, `ME`, `MD`) less the expected one |
| `mag_field(MAG)`, `mag_field_df(MAG)` | strength of a compass's field |
| `mag_heading(MAG, ATT)`, `mag_heading_df(MAG, ATT)` | heading from a compass, tilt-compensated by ATT, plus `COMPASS_DEC` (or a declination in degrees given after ATT) |
| `mag_yaw(GPS, ATT, MAG)` | the same, with the declination at GPS's position |
| `distance_home(GPS)` | horizontal distance from the first fix, in meters |
| `distance_two(GPS, GPS2)` | horizontal distance between two positions |
| `distance_from(GPS, lat, lon)` | horizontal distance from a point |
| `altitude(SCALED_PRESSURE)` | barometric altitude from the ground pressure and temperature parameters |
| `gravity(IMU)` | length of the acceleration vector |
| `earth_accel_df(IMU, ATT).x` | acceleration in the Earth frame |
| `gps_velocity_df(GPS).x` | GPS velocity: north, east, down |
| `sim_body_rates(SIM).x` | the simulator's body rates, from its attitude |

A message is named as in a field, instance included (`MAG[1]`, `XKF2[0]`). Each call is
written out over the message's fields: DataFlash names (4 characters at most, such as `GPS`
or `MAG2`) use DataFlash fields, and longer names (`GPS_RAW_INT`, `ATTITUDE`, `RAW_IMU`) use
MAVLink's.

The expected Earth field comes from the WMM2025 model for the date of the log, where
pymavlink interpolates tables, so values can differ from MAVExplorer's by a few mGauss.
`earth_field` and `declination` (in the table above) give the model's values directly.

[Manual](README.md) · Next: [Map, 3D view, HUD and video](map-3d-hud.md).
