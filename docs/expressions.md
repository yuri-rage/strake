# Expressions

A series is an expression in MAVExplorer's syntax: message fields, arithmetic and
functions. Type one in **+ Add series**, or click a series name to edit it.

| Expression | Means |
|---|---|
| `ATT.Roll` | A field |
| `GPS[1].Spd` | A field of one instance of a multi-instance message |
| `ATT.DesRoll - ATT.Roll` | Arithmetic: `+ - * / % **` (`^` is also a power, not XOR) |
| `GPS.Status >= 3 && BAT.Volt < 11` | Comparisons (`< <= > >= == !=`) and logic (`&& \|\| !`), true = 1 and false = 0 |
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
| `log(x)` | natural logarithm (also ln) |
| `ln(x)` | natural logarithm |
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
| `hypot(a, b, ...)` | vector length sqrt(a² + b² + ...) (also mag) |
| `mag(a, b, ...)` | vector length |
| `constrain(x, lo, hi)` | clamp x to lo..hi (also clamp) |
| `clamp(x, lo, hi)` | clamp x to lo..hi |
| `diff(x)` | derivative per second |
| `delta(x)` | change from the previous sample |
| `integrate(x)` | running integral over time |
| `cumsum(x)` | running sum of samples |
| `lowpass(x, factor)` | low-pass filter; factor 0..1, higher = smoother |
| `mavg(x, n)` | centered moving average over n samples (also smooth) |
| `smooth(x, n)` | centered moving average over n samples |

Next: [Map, 3D view and HUD](map-3d-hud.md).
