# Expressions

A series is an expression in MAVExplorer's syntax: message fields, arithmetic and
functions. Type one in **+ Add series**, or click a series name to edit it.

| Expression | Means |
|---|---|
| `ATT.Roll` | A field |
| `GPS[1].Spd` | A field of one instance of a multi-instance message |
| `ATT.DesRoll - ATT.Roll` | Arithmetic: `+ - * / % **` (`^` is also a power, not XOR) |
| `GPS.Status >= 3 && BAT.Volt < 11` | Comparisons (`< <= > >= == !=`) and logic (`&& \|\| !`), true = 1 and false = 0 |
| `XKF4.SS & 4 != 0` | Bits of whole numbers: `& \| << >>`, tighter than comparisons, as in Python (`xor(a, b)` for exclusive or) |
| `sqrt(VIBE.VibeX**2 + VIBE.VibeY**2)` | Functions (below) |
| `BAT.Curr:2` | Draw against the right axis |
| `ATT.Roll ATT.Pitch` | Several expressions, separated by spaces, add several series, as in MAVExplorer graphs |

Fields from different messages are matched up by time. The first field in the expression
sets the time base, and the others are resampled onto it, each holding its last value. So
`A + B` has a point for every sample of A, and `B + A` one for every sample of B: put the
fastest field first when that matters.

Some uses:

- **Tracking error:** `ATT.DesRoll - ATT.Roll`
- **Total vibration:** `sqrt(VIBE.VibeX**2 + VIBE.VibeY**2 + VIBE.VibeZ**2)`, or
  `mag(VIBE.VibeX, VIBE.VibeY, VIBE.VibeZ)`
- **Climb rate from altitude:** `diff(CTUN.Alt)`
- **Energy used:** `integrate(BAT.Volt * BAT.Curr) / 3600` (watt-hours)
- **Current only with a good GPS fix:** `where(BAT.Curr, GPS.Status >= 3)`, like
  MAVExplorer's `set condition`
- **Heading error, wrapped:** `wrap_180(ATT.DesYaw - ATT.Yaw)`
- **One flag of a bitmask:** `bit(XKF4.SS, 2)`, or `XKF4.SS & 4 != 0`
- **Heading without the jump at north:** `unwrap(ATT.Yaw)`
- **Lag between demand and response:** shift `ATT.DesRoll` later with `shift(ATT.DesRoll, 0.05)`
  until it lies on `ATT.Roll`
- **Filtering by frequency:** `lpf(IMU.GyrX, 20)` keeps what's below 20 Hz at any logging
  rate. (MAVExplorer's `lowpass(x, factor)` depends on the rate.) `lpf` is the firmware's
  first-order filter. Like the firmware's, its effective cutoff falls below the requested
  one when the sample rate is less than about ten times the cutoff
- **What a filter setting would do:** `lpf2(IMU.GyrX, 40)` applies ArduPilot's 2-pole
  filter, the kind behind `INS_GYRO_FILTER` and the `ATC_RAT_*_FLTD` D-term filters, to show
  the signal and the lag a 40 Hz setting gives
- **Logging drops:** `rate(IMU.GyrX)` is the IMU rows' rate in Hz, sample by sample

The same conditions slice logs (`strake-convert slice IN OUT --where EXPR`) and filter the
Rows pane. In Rows, bare field names belong to the message shown (`Status < 3` on GPS rows);
everywhere else, give the message name (`GPS.Status`).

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
| `fmod(a, b)` | remainder of a / b |
| `where(x, cond)` | x where cond is true, a gap elsewhere (e.g. where(BAT.Curr, GPS.Status >= 3)) |
| `hypot(a, b, ...)`, `mag(a, b, ...)` | vector length sqrt(a² + b² + ...) |
| `constrain(x, lo, hi)`, `clamp(x, lo, hi)` | clamp x to lo..hi |
| `diff(x)` | derivative per second |
| `delta(x)` | change from the previous sample |
| `integrate(x)` | running integral over time |
| `cumsum(x)` | running sum of samples |
| `lowpass(x, factor)` | low-pass filter; factor 0..1, higher = smoother |
| `mavg(x, n)`, `smooth(x, n)` | centered moving average over n samples |
| `lpf(x, hz)` | low-pass filter with its cutoff in Hz, stepped by each sample's own time step: ArduPilot's first-order `LowPassFilter` |
| `lpf2(x, hz)` | 2-pole low-pass filter: ArduPilot's `LowPassFilter2p` (Butterworth), run at the series' typical sample rate; the cutoff is capped at 0.4 × that rate, as in the firmware. Exact for evenly spaced samples (raw or batch IMU), close otherwise |
| `hpf(x, hz)` | high-pass filter with its cutoff in Hz: x - lpf(x, hz) |
| `rms(x, n)` | centered moving RMS over n samples |
| `mstd(x, n)` | centered moving standard deviation over n samples |
| `unwrap(x[, period])` | angle without its ±180° or 0/360° jumps; degrees, or give `2*pi` for radians (`unwrap(ATTITUDE.yaw, 2*pi)`) |
| `shift(x, dt)` | x moved later by dt seconds (earlier if negative), to check lag |
| `dt(x)` | seconds since the previous row of x's first field |
| `rate(x)` | rate of x's first field's rows in Hz, to spot logging drops; held between them when used with another message's fields |
| `bit(x, n)` | 1 if bit n of x is set (bit 0 is the lowest), else 0 |
| `xor(a, b)` | bitwise exclusive or (^ is a power, as in MAVExplorer) |

[Manual](README.md) · Next: [Map, 3D view and HUD](map-3d-hud.md).
