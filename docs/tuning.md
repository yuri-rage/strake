# Tuning tools

Strake has six tools for tuning and calibration, all in the **Tools** menu:

- **Spectrum / Filter Tool:** the gyro noise spectrum, the gyro filter simulator, and the
  filters' and rate controllers' response from their parameters, with or without a log.
- **PID review:** step responses of the rate controllers.
- **Analytic Tune:** the rate and attitude loops predicted from a measured plant, as you
  edit the gains and filters.
- **SysID:** the frequency response between any two log fields, and a transfer function
  fitted to it.
- **MAGFit:** compass offsets, scale, orientation and motor interference.
- **Airspeed Fit:** `ARSPD_RATIO` from the wind triangle.

They do the jobs of ArduPilot's [WebTools](https://firmware.ardupilot.org/Tools/WebTools/)
(Filter Review, Filter Tool, PID Review, Analytic Tune, SysID, MAGFit and AirspeedFit), and
follow their methods, using the same formulas as the firmware.

> [!WARNING]
> The tools show and measure; they don't decide. Check any parameter change against
> ArduPilot's documentation and test carefully before flying.

## Plot sources

Each tool has a **Plot sources** button (also in the command palette, as **Plot sources:**
and the tool's name). It plots the log fields the tool reads, so you can zoom the plots to a
clean stretch of flight (a chirp, a hover, a cruise leg) and then use **Plot range only**.
They go in the active plot if it is empty, else in a new plot:

| Tool | Sources |
| --- | --- |
| Spectrum | The gyro Auto gyro reads, before and after filtering (`ISBG`/`GYR`, else `IMU`), for the selected axis; in Auto gyro also `CTUN.ThO` on the right axis |
| PID review, Analytic Tune | The selected axis's `RATE` target, rate and output (for roll, `RATE.RDes`, `RATE.R` and `RATE.ROut`); Analytic Tune for fixed wing, the same from `SIDP` (`rdes`, `r` and `Aile`) |
| SysID | The input and output fields |
| MAGFit | The fitted compass's `MagX`, `MagY`, `MagZ`, with `BAT.Curr` on the right axis |
| Airspeed Fit | Each `ARSP` sensor's `Airspeed` and `GPS.Spd`, with `BARO.Alt` on the right axis |

Opening a tool from the **Tools** menu or **Window → Panes** does the same when the active
plot is empty. It never changes a plot that has series, and restoring a layout doesn't
plot anything. Spectrum is the exception: it reads the gyro itself while the active plot is
empty, and analyzes the active plot's series otherwise, so opening it plots nothing.

## Zoom and pan

The tools' plots zoom as the [log plots](plots.md#zoom-and-pan) do. On a plot over
frequency they change only what the pane shows, not the time it analyzes:

| Mouse | Does |
| --- | --- |
| wheel | Zoom along the plot (frequency or time) around the pointer |
| shift + wheel | Zoom values |
| wheel over a scale | Zoom that axis alone |
| drag, horizontal scroll | Pan |
| right-drag | Zoom to a box |
| double-click | Undo zoom and pan in that plot (and along the axis it shares with the others) |
| **Fit**, where the pane has it | Undo zoom and pan in all the pane's plots |

Point at a line to read its name and the value there, at the nearest point computed: a peak's
frequency and height, say. Plots stacked over one axis share the vertical line under the
pointer, so a frequency found on the gain plot is marked on the phase and coherence too.

### Shared controls

The tools keep the same controls in the same labeled groups: **View** picks what is drawn,
**Data** what is analyzed, **Analysis** how (the FFT segment length) and **Axes** how it is
drawn (such as **Log frequency** and **Fit**, and **Link time** for plots over time). In every
tool but Spectrum, Data holds:

- **Armed only:** leaves out the time disarmed.
- **Plot range only:** uses only the time the plots show, and only the time their
  [filter](plots.md#filter) keeps.
- **Plot sources:** plots the fields the tool reads (see above).

Spectrum always follows the plots' time range.

### Plots over time

The Spectrogram, PID review's P/I/D/FF terms, MAGFit's plots and Airspeed Fit share the log
plots' time range: zoom or pan any of them, or a log plot, and the others follow. Each keeps
its own value axis. Double-click or **Fit** shows all the plotted data again, in the log plots
too. Panning or a box zoom stops following a [live](live-mavlink.md) log, as on a log plot.

With **Plot range only** on (and always in Spectrum), the range shown is also the range
analyzed, so zooming one of these plots analyzes the shorter time once you stop moving.

Untick **Link time**, in Axes, to zoom these plots apart from the log plots. It is one switch
for all of them and the [vertical profile](map-3d-hud.md#vertical-profile), in the command
palette too. A Spectrogram with **Hold range** on is never linked.

## In what order

1. **Filters.** Set the harmonic notch and the gyro low-pass first. They decide how much
   motor noise reaches the rate controllers, and their delay limits how high the gains can
   go.
2. **Rate gains.** Then tune the rate controllers, by hand or with AutoTune, and check them
   in PID review. Analytic Tune and SysID measure the loops' frequency response, best from a
   system identification (chirp) flight. Changing the filters afterwards changes what the gains do,
   so check the gains again.
3. **Compass and airspeed.** MAGFit and Airspeed Fit are separate: run MAGFit on any flight
   that turns through many headings and attitudes, and Airspeed Fit on a flight with turns
   or loiters.

## Spectrum and the filter simulator

![The Tuning / Analysis workspace with Spectrum and the filter simulator](img/screenshot2.png)

**What to log:** gyro data at full rate, before and after the filters.

> [!IMPORTANT]
> **Turn on only one of the methods below.** They all record the same gyro data, so a
> second one adds nothing to the spectrum. It only makes the log larger, and a busy logger
> can start dropping messages. Once the filters are tuned, turn off raw or batch logging
> to avoid large log files.

1. **Raw IMU logging (4.5 and later), the first choice:** `INS_RAW_LOG_OPT` = 9 logs the
   primary gyro, or 10 every gyro, before and after the filters. The samples are
   continuous, without the gaps between bursts that batch sampling leaves. It doesn't
   need `LOG_BITMASK` bit 19.
2. **Batch sampling, for firmware before 4.5:** `INS_LOG_BAT_MASK` picks the IMUs, and
   `INS_LOG_BAT_OPT` = 4 (bit 2) logs samples both before and after the filters. Leave the
   sensor-rate bit (bit 0, value 1) off: with it set, the "after" samples are unfiltered too.
3. **`LOG_BITMASK` bit 19 (`IMU_RAW`), on older firmware only as a last resort:** it logs
   every gyro and accelerometer sample, but unfiltered only, so there is no "after" to
   compare. It makes very large logs.

Then use **Tools → Spectrum / Filter Tool**, and **Presets → Notch tuning** to plot
each IMU's gyro and bring the Spectrum pane forward.

Spectrum shows the frequency content of the active plot's series over the time range in view.
Zoom the plots, or right-drag a box, to choose the time range; tick **Hold range** to keep it
while you look elsewhere. With the [filter](plots.md#filter) on, only the time it keeps is
analyzed, each stretch on its own. The pane's controls come in labeled groups: View (FFT,
Spectrogram, Campbell, Bode, Rate PID), Data (active plot or auto gyro, Hold range), Analysis (segment
length, aliasing, Filter sim) and Axes (dB, log frequency, RPM, Fit). Each view shows only the
controls it uses: Rate PID, for one, is drawn from parameters alone, so it has no Data group.
While the active plot is empty, the gyro is analyzed (**Auto gyro**). When the log lacks
high-rate gyro data, a line under the controls says so: click it for what to log.

- **Amplitude or dB.** Amplitude (the default) is in the series' own units, so peak
  heights compare directly: it shows at a glance which peak is worst. **dB** (20·log10 of
  the amplitude) squeezes big and small onto one scale. Small peaks and higher harmonics
  show beside the large ones, and filtering reads as a drop: 20 dB down is ten times
  smaller. Use dB to see how much a notch removes, and what is left after it.
- **Linear or log frequency.** On a linear axis a motor's harmonics are evenly spaced (1×,
  2×, 3×…), which makes a series of them easy to spot. **Log frequency** gives the low end
  more room, for slow resonances and the range the rate controllers work in. The
  Spectrogram and Campbell views are always linear.
- **Hz or RPM.** Filter parameters such as `INS_HNTCH_FREQ` are in Hz, so read peaks in Hz
  to set them. **RPM** (Hz × 60) puts peaks in the units of motor speed, to compare them
  with ESC telemetry or an RPM sensor: a peak at the motors' RPM is the motors and props
  themselves, and a two-bladed prop adds a strong one at twice that.
- **Segment length** from 128 to 8192 samples, averaged (Welch's method). Longer segments
  give finer frequency steps; shorter ones average more and look smoother.
- Batch samples come in bursts, and each burst is analyzed on its own, never across the gaps
  between them.
- **% usable** says how much of the time range the analysis covers. Gaps and stretches too
  short for a whole segment are lost; a shorter segment loses less.
- **PNG…** saves the spectrum as an image.

### Views

- **FFT:** amplitude against frequency. Peaks before filtering are the noise to remove; the
  simulated line shows what is left. Dashed vertical lines mark where the notches sat, with
  faint dotted lines at the edges of each one's width. Drag the lowest line of a fixed or
  throttle-tracked notch onto a peak to set its frequency (`FREQ`); the harmonics follow.
  Notches that follow ESC, RPM or FFT data set their own center, and `FREQ` only sets their
  minimum, so change those in the Gyro filters panel instead.
- **Spectrogram:** frequency against time. Solid lines are where the simulated notches
  tracked (1 to 4: white, blue, orange, violet); dotted lines (**Vehicle's notches**: pink,
  green, olive, purple) are where the vehicle logged its notch targets. Where the two part,
  the simulation isn't following the vehicle: check the notch's `MODE`, `REF` and source.
  **Filter attenuation** shows how deep the filters cut over time.
- **Campbell:** the average spectrum at each motor speed. Noise from the motors and props
  climbs with speed, along lines that would meet at 0; a resonance of the frame stays at one
  frequency, whatever the speed. Lines mark each notch's center at each of its harmonics, in
  the Spectrogram's colors, so a noise line with no notch on it stands out.
  - **Speed:** pick the ESC average, one ESC, an RPM sensor or, where no speed was logged, the
    throttle. The ESC average uses the ESCs in the notch's mask, if it has one. Strake starts
    with the first that isn't 0 throughout the log.
  - **Point at the plot** to read the speed, the frequency, and the frequency as a multiple of
    the speed: noise at 3.00× the speed is the 3rd harmonic. A yellow line marks the speed at
    the plot cursor.
  - **Filter sim** adds **After simulated filters**, on the same colors as before the filters,
    and **Filter attenuation**. Tick a harmonic in the Gyro filters panel to see what a notch
    there would remove. Without Filter sim, the notches are those of the log's parameters.
  - **Speed steps** are as wide as one frequency step: a longer segment gives finer steps of
    both, but the speed changes more within each segment. Speeds not flown stay blank. A line
    above the plot counts the segments left out: motors stopped, or no speed logged within a
    second.

  ![The Campbell view of a Copter flight: gyro noise at each motor speed, with the notch centers over it](img/campbell.png)

- **Bode:** the filters' gain and phase. Edited filters are drawn beside the log's own (**As
  logged**), with dynamic notches where they were at the cursor. **dB** switches between
  decibels and linear gain, **Unwrap phase** between continuous and ±180° phase, and
  **Components** toggles the individual low-pass and notch curves. Bode also works without a
  log open (**Filter tool (Bode from parameters)** in the command palette): enter the gyro
  sample rate, filter parameters, and test throttle or RPM inputs for dynamic notches, or load
  a `.param` file with **Load .param…** and save changes with **Export .param…**. A file
  with only `INS_GYRO_RATE` sets the rate and keeps the filters. With a log open but no gyro
  data to show, Bode draws that log's filters at its gyro rate, compared with **As logged**.
- **Rate PID:** the gain and phase of the Roll, Pitch, or Yaw rate controller from its
  parameters (`SCHED_LOOP_RATE`, `P`, `I`, `D`, `FLTE`, and `FLTD`), matching ArduPilot's
  WebTools Filter Tool. It also includes an optional, toggleable notch on the controller's
  error (`NEF`), and uses the fast rate thread's rate where Copter runs one (`FSTRATE_ENABLE`).
  Tick **Include gyro filters** to cascade the gyro low-pass and
  harmonic notches onto the response, with dynamic notches at the test
  inputs shown under the gains. **Components** draws the P, I and D terms (a term with
  gain 0, such as Copter's yaw D, has no curve). Works with or without a log open (**Filter tool:
  Rate-PID response from parameters** in the command palette), and supports **Load .param…**
  and **Export .param…**.
- **Phase lag:** the delay the filters add at 10 and 20 Hz. More lag leaves the rate
  controllers less stability margin.
- **Aliasing:** the FFT can fold the spectrum at half the main loop rate
  (`SCHED_LOOP_RATE`, marked by a dotted line), as the controllers see it. Noise above that
  line that survives the filters reappears below it, where no filter can reach it.
  **Aliased only** shows just that part. Read it on the after-filter series.

### The filter simulator

**Filter sim** applies the vehicle's gyro filters (`INS_*`) and optional per-axis
rate-controller error notches (`NEF`, `FILTn_NOTCH_*`) to the logged pre-filter gyro data.
It previews the filtered spectrum without flying again. Dynamic notches
follow what they followed on the vehicle (throttle, ESC or RPM telemetry, or the in-flight
FFT), per motor where set, and move no faster than the firmware lets them. `NEF` runs at the
rate controller's rate (`SCHED_LOOP_RATE` or the fast rate thread) and targets Roll, Pitch,
and Yaw (`GyrX`, `GyrY`, `GyrZ`) separately. In **All axes** or **Active plot**, the `NEF`
controls sit in an expandable **Error notches** section showing a summary of active axes;
**Bode** also provides a **NEF axis** selector. When viewing aliased spectra, `NEF` is
applied after folding at the loop's Nyquist frequency, matching the order on the vehicle.

It needs gyro data logged before the filters. Data logged after them (`IMU.Gyr*`, or batch
samples with `INS_LOG_BAT_OPT` bit 1 set) is shown as logged, and when that's all there is,
the panel says so. It names the pre-filter samples the log has, or else the option that logs
them (`INS_LOG_BAT_OPT` bit 2, before and after, for batch samples, or `INS_RAW_LOG_OPT` bit 3
for raw IMU logging).

In the **Gyro filters** panel, edit the low-pass and the notches and watch the result.
Notches 3 and 4 (`INS_HNTC3_*`, `INS_HNTC4_*`) are listed when the log's parameters, or a loaded
`.param` file, have them: not every ArduPilot version and board does. Notches that are off share
one row; tick one to get its controls.
Every control names the parameter it sets.

- A blue **edited** badge marks changes from the log; **Reset to log** undoes them.
- **Load .param…** tries a file's settings.
- **Export .param…** saves the settings to load onto the vehicle.

When another log is open, **Compare with** (in Auto gyro) overlays that log's gyro in muted
colors over the same time span. Line the logs up with **Plot time offset** in Info (see
[Info](panes.md#info)). The simulator runs on the current log only.

## PID review

![The Tuning / Analysis workspace with PID review and a roll step response](img/pid.png)

**What to log:**

- **Copter:** `LOG_BITMASK` bit 0 (fast attitude) for `RATE` at the loop rate, and bit 12
  (PID) for the PID terms.
- **Plane:** bit 20 (full-rate attitude), since bit 0 logs only at 25 Hz.

Then fly with plenty of stick input on each axis: sharp moves in both directions, in a
stabilized mode. Open **Tools → PID review**. **Plot range only** reviews only
the time the plots show, and within it only the time the
[filter](plots.md#filter) keeps. To review the hover over the whole flight, tick ALT_HOLD
in the filter, press Fit (which frames the first to the last ALT_HOLD stretch), then tick
**Plot range only**. Without it, PID review and
MAGFit cover the whole log in every mode, so a filter set for the plots never shrinks a
whole-flight fit. **Armed only** leaves out the time on the ground before arming and after
disarming.

- **Step:** the estimated response of each axis to a sudden rate command, worked out from
  all the flying in a segment the way ArduPilot's WebTool does it. No special maneuver is
  needed, but only stretches whose rate target goes above 20 deg/s count. A new segment
  starts wherever the gains changed in flight, so tunes can be compared within one log.
  **All axes** shows Roll, Pitch and Yaw side by side.
- **Rise, Overshoot, Settle:** time to reach the settled value, peak overshoot, and time
  to stay within 5% of it, measured over the first 400 ms as ArduPilot's WebTool does.
- **Bandwidth:** the frequency where the response falls 3 dB below the command. It is left
  blank when the response is already that low at the lowest frequency measured.
- **Confidence:** how much of the measured rate the commands explain (coherence, 1–10 Hz).
  Below 0.6, or with a response that levels off far from 1, the estimate is unreliable and
  drawn dashed: fly with more stick input before reading it.
- **Input:** seconds of stick input analyzed. More gives a steadier estimate.
- **Frequency:** how much of a command the axis follows at each frequency, and the
  coherence that says where to trust it.
- **PID terms:** each term's contribution over time and its frequency content. A D term
  dominated by high-frequency noise shows up here.
- **Compare with:** with another log open, such as the flight before a retune, its segments
  join the list, named after it, with the same **Armed only** and filter.

## MAGFit

![The Tuning / Analysis workspace with MAGFit on a SITL flight](img/magfit.png)

**What to log:** `MAG` with attitude. The compass's `LOG_BITMASK` bit depends on the
vehicle: bit 13 on Copter and Sub, bit 10 on Plane, bit 11 on Rover. Fly through as many
headings and attitudes as you can. The **Coverage** bar shows how many of 80 directions the
flight pointed the field in; the WebTools suggest more than 30%. Open **Tools →
MAGFit**. The pane's controls come in labeled groups: View, Compass, Data
(Armed only, Plot range only, which also applies the plots'
[filter](plots.md#filter)), Model (motor compensation) and Axes above the table, and Apply
(Export .param…, COMPASS_USE) below it.

- **Earth field:** each sample is compared with the field expected at that place (the
  WMM2025 model at the log's location), turned into the vehicle's frame by its attitude.
- **Fits:** offsets only, offsets + scale, and offsets + iron matrix. More terms fit better
  but need more coverage. A fit with values outside the firmware's limits is shown but can't
  be selected or exported. **As logged** is the calibration the vehicle flew with.
- **Motor compensation** fits the field the motors add, against battery current or throttle,
  as `COMPASS_MOT`. Only Copter and Sub apply it.
- **COMPASS_ORIENT:** for an external compass, every orientation is tried. When the best fit
  isn't the logged orientation and is clearly better than every other (the second-best
  orientation's mean squared error is more than twice the best's), Strake suggests it, and
  **Use it** refits with that orientation. An orientation you choose applies to that log
  only: another log starts from its own logged orientation.
- **Export .param…** saves the selected fit's `COMPASS_*` parameters. Beside it,
  `COMPASS_USE` can be kept as the vehicle has it, or set to use or not use this compass.

## Airspeed Fit

Open **Tools → Airspeed Fit** to calibrate `ARSPD_RATIO` (and `ARSPD2_RATIO`, …
for multiple sensors) from a DataFlash log, matching ArduPilot's WebTools AirspeedFit
method without leaving Strake or making network requests.

**What to log:** `ARSP` (`DiffPress`), ground velocity (`XKF1` or `NKF1` of the lowest
EKF core, else `GPS`), `BARO`
(`Press`), and `POS` (`RelHomeAlt`, `Alt`). Fly turns or loiters so the wind vector and
airspeed ratio can separate.

- **Wind-triangle fit:** starts from a constant-wind Gauss-Newton solve and refines it with
  an alternating EKF/RTS time-varying-wind smoother (`q` sets how fast wind may drift, so
  across a gap, such as time disarmed, the wind may change by as much as that time allows).
  The ± beside each ratio is the larger of the two fits' standard errors.
- **Sensors:** each `ARSP` instance is fitted. One with differential pressure for under half
  as much of the time as the best (unplugged, or a disabled backup) is left out and listed.
- **Data:** **Armed only** skips time disarmed. **Plot range only** fits just the time the
  plots show, and only the time their filter keeps (flight modes, condition).
- **Temperature:** picks ISA at field elevation, `BARO.GndTemp` (if logged), or a custom
  ground temperature for the `EAS2TAS` air-density correction.
- **Views:** **Airspeed** (`|Vg - W|` against fitted and logged TAS), **Residual**
  (`|Vg - W| - fitted TAS`), and **Wind** (smoothed wind speed and N/E components, with
  the EKF's own wind from `XKF2`/`NKF2` dashed beside them).
- **Export .param…** saves the fitted `ARSPD*_RATIO` values to a `.param` file (only
  positive ratios).

## SysID

Open **Tools → SysID** to estimate a vehicle's frequency response between any input and output
log fields (such as `RATE.ROut → RATE.R` for the plant, or `RATE.RDes → RATE.R` for the closed
loop) and optionally fit a parametric transfer function.

- **Nonparametric estimate:** Welch `H1` (`Gxy / Gxx`) with 50%-overlapping Hann-windowed
  segments and coherence (`γ²`), shown as linked magnitude, phase, and coherence plots.
- **Segment length:** **Auto** takes the longest of 256, 512 and 1024 samples that fits at least
  8 times in the time analyzed, and shows its choice. Or choose a length: longer gives finer
  frequency steps, shorter averages more segments. With only a few segments `γ²` reads high
  whatever was flown (with one it is 1 everywhere), and the pane says when fewer than 8 fit.
  Analytic Tune works the same way.
- **Signals:** choose a preset or enter any `MSG.Field` pair. The plant presets suit a
  mixer chirp (`SID_AXIS` 10–12), the closed-loop presets a rate chirp (`SID_AXIS` 7–9).
  `RATE.R` is the rate after the gyro filters; with `SIDD` logged, the raw-gyro presets use
  `SIDD.Gx` (before them) instead. When `SIDD` is logged and
  **Plot range only** is off, SysID analyzes the `SIDD` span automatically.
- **Data:** **Armed only** skips time disarmed. **Plot range only** analyzes just the time
  the plots show, and only the time their filter keeps. Each stretch without a gap (time
  skipped, or a dropout in either signal) is analyzed apart: no segment spans a gap.
- **Phase** is unwrapped from the first frequency with `γ² ≥ 0.5`, so noise at low
  frequencies can't shift the rest by 360°.
- **Model fit:** fits a 1st-order, 1st-order with integrator, or 2nd-order transfer function
  with pure time delay over `[f_min, f_max]` where `γ² ≥ min γ²`, reporting the equation,
  delay (ms), and CIFER-style cost `J` (weighted by coherence, as CIFER weights it).
- **Custom model:** pick **Custom** and type a numerator and a denominator. Use `s`, numbers,
  names of your own, `+ - * / ^` and parentheses, and write products with `*`: `2*s`, not `2s`.
  Every name is a value to fit (up to 10), except `pi`, which is the number, and a delay is
  always fitted too. Lower `J` is a closer fit, on the same scale as the built-in models. For
  example:

  | Numerator | Denominator | Model |
  | --- | --- | --- |
  | `b1*s + b0` | `s^2 + a1*s + a0` | 2nd order with a zero |
  | `k*wn^2` | `s^2 + 2*zeta*wn*s + wn^2` | 2nd order, by natural frequency (rad/s) and damping |
  | `k` | `s*(s + 12)` | An integrator and a lag held at 12 rad/s |

  If some values can change together without changing the response (`k` and `b` in
  `k*b / (s + a)`), SysID names them: replace one with a number.

  Values can come out negative, so a pole can be unstable (`a` below 0 in `s + a`). The
  built-in models allow only stable poles. To hold a value positive, write it squared: `s + a^2`.

## Analytic Tune

Open **Tools → Analytic Tune** to estimate the aircraft plant response from `RATE`
(using the `SIDD` stretch automatically when logged) and predict how edits to rate-PID
gains, feedforward (`FF`, `D_FF`), `FLTE`/`FLTD`/`FLTT`, the controller's notches
(`NEF`/`NTF`), `ANG_P`, and `INS_GYRO_FILTER` affect the rate open-loop, rate closed-loop, and
attitude closed-loop responses, as WebTools Analytic Tune models them. It works for Copter and
QuadPlane, and for [fixed-wing Plane](#fixed-wing-plane) from `SIDP`.

![The Tuning / Analysis workspace with Analytic Tune's yaw rate open loop, from a chirp](img/analytic-tune.png)

- **Plant:** measured from the selected axis's output to its rate, so it holds the gyro
  filters as logged: `RATE.ROut` to `RATE.R` for roll, `RATE.POut` to `RATE.P` for pitch, and
  `RATE.YOut` to `RATE.Y` for yaw (as in the picture). A change to `INS_GYRO_FILTER` is
  applied as the new low-pass over the logged one.
- **Rate controller's rate:** the main loop's (`SCHED_LOOP_RATE`), or with Copter's fast rate
  thread (`FSTRATE_ENABLE`) the gyro rate divided by `FSTRATE_DIV`. The thread can slow down
  under load, unless fixed at that rate; the log's parameters don't say when it did.
- **Controller notches:** tick **NEF** (on the error) or **NTF** (on the target) to edit the
  notch's frequency, Q and attenuation. If the log doesn't have one, ticking adds it, on a
  filter (`FILT1` to `FILT8`) no controller uses, starting at 30 Hz with ArduPilot's default Q
  and attenuation: drag the frequency to where you want it. Untick it to compare without it;
  its values are kept until you tick it again. ArduPilot 4.7
  and earlier don't run their last filter (`FILT8`, or `FILT4` on boards with 1 MB of flash):
  in their logs a controller set to it shows no notch, and it isn't offered for a new one.
  Development builds of 4.8 from before December 31, 2026 don't run it either, but are read as
  if they did. The Filter sim's error notches follow the same rule.
- **Attitude CL:** the angle P loop around the rate loop, with the target rate fed forward
  when `ATC_RATE_FF_ENAB` is on.
- **Margins:** reports phase margin (`PM`), gain margin (`GM`), gain crossover (`f_gc`), rate −3
  dB bandwidth, and peak magnitude over frequencies where coherence `γ² ≥ 0.5`. `PM` and `GM`
  are at the first gain crossover falling through 0 dB and the first phase crossover falling
  through −180° there; an unstable loop's `PM` is negative. When there are more, **N more
  crossovers** follows: hover it for every crossover with its margin and coherence (crossings a
  few bins apart are merged into one span). On the **Rate OL** view each is marked, the first
  solid and later ones dashed; **Hide crossover markers** in the command palette turns the
  markers off.
- **Data:** **Armed only** skips time disarmed. **Plot range only** uses just the time the
  plots show, and only the time their filter keeps. Each stretch without a gap (time
  skipped, or a dropout in `RATE`) is analyzed apart, and phase is unwrapped from the first
  frequency with `γ² ≥ 0.5`.
- **Where to trust it:** only at frequencies the flight excited, such as a chirp's, from
  `SID_F_START_HZ` to `SID_F_STOP_HZ`. Beyond them the motors only answer the gyro's noise,
  through the controller, and the estimate shows the controller instead of the aircraft: the
  logged open loop sits near 0 dB and ±180° whatever the aircraft does. `γ²` can be close to 1
  there, so it doesn't give this away, and crossovers and peaks there mean nothing. In
  the picture above, a chirp from 0.5 to 20 Hz, that is the flat part from about 20 Hz up,
  where the chirp stops.
- **Assumes linear dynamics:** rate and acceleration limits or saturation are not modeled.
- A blue **edited** badge marks changes from the log; **Reset to log** undoes them.
- **Export .param…** saves the edited axis parameters to a `.param` file, with everything a
  controller notch needs (`FILTn_TYPE`, `FILTn_NOTCH_*`, `NEF` and `NTF`). ArduPilot hides a
  filter's `NOTCH` parameters until its `TYPE` is set: after loading a file that adds a notch,
  refresh the parameters, load it again, and check the values.

### Fixed-wing Plane

![The Tuning / Analysis workspace with Analytic Tune on a fixed-wing roll chirp, the plot zoomed to the chirp](img/analytic-tune-plane.png)

In this picture, `γ²` falls from about 6 Hz, near the end of the chirp, and the estimate beyond
it shows the controller, not the aircraft (see **Where to trust it**, above). The `PM`, `GM` and
crossovers in the readout are all up there, so they mean nothing for this flight.

Plane logs `SIDP` while a fixed-wing system identification runs, and Analytic Tune reads the
plant from it: `SIDP.Aile` to `SIDP.r` for roll, `SIDP.Elev` to `SIDP.p` for pitch. `SIDP` has
no rudder output, so there is no yaw. When a QuadPlane's log has both `SIDP` and `RATE`, a
**Controller** choice appears: **Fixed wing** or **VTOL**.

To fly one, the firmware needs `PLANE_SYSTEMID`, which ArduPilot leaves out of its standard
builds (choose it on the custom build server). Set `SID_AXIS`, give a switch the System ID
function (`RCx_OPTION` 184), and flip it in level flight. `SID_AXIS` 20 and 21 move the roll and
pitch targets; 22 and 23 add the chirp to the ailerons and elevator, which excites the aircraft
more evenly. Use a mode that holds a fixed pitch target, such as FBWA: in a mode that holds
altitude, the altitude controller moves the target against a pitch chirp.

- **Time used:** each axis uses its own chirps (`SIDS.Ax`), so a flight can hold a roll chirp and
  a pitch chirp. An axis without one says so. **Plot range only** uses the time the plots show
  instead, whatever ran then.
- **Segment length:** at Plane's usual 50 Hz loop, 1024 samples is 20 s, so **Auto** (see
  [SysID](#sysid)) picks 256 or 512 for a chirp shorter than about 90 s. The sweep passes its
  highest frequencies in its last few seconds, and a long segment can miss them.
- **Airspeed scaling:** Plane scales its gains with airspeed, and so does the prediction: P, I
  and D by the speed scaler squared, FF and D_FF by the scaler over `EAS2TAS`, averaged over the
  time analyzed. The scaler and its range are shown below the readout (it is what `SIDP.aspd`
  holds, not the airspeed). The gains you edit are the parameters, before scaling. The result
  holds near the airspeed flown.
- **One loop of delay:** Plane writes `SIDP` before it runs the controllers, so each row pairs the
  rate just measured with the surface output of the loop before. Strake puts that delay back
  into the plant. WebTools doesn't, so its phase margins are higher: by 7° for each Hz of gain
  crossover at 50 Hz.
- **Attitude CL:** the angle gain is 1 / `RLL2SRV_TCONST` (or `PTCH2SRV_TCONST`), or
  `RLL_ANGLE_P` (`PTCH_ANGLE_P`) when that is set and input shaping is on. With input shaping
  (`RLL2SRV_ACCEL`, `PTCH2SRV_ACCEL`) the response is from the shaped target, whose rate is fed
  forward.
- **Units:** logs from ArduPilot 4.7 and earlier label every `SIDP` field `m/s/s`, and the chirp
  frequencies `SIDS.FSt` and `SIDS.FSp` as seconds. Strake shows units as logged. In every log,
  the angles are in degrees, the rates in degrees per second and the frequencies in Hz; ArduPilot
  4.8 labels them so.
- **Not modeled:** surface limits, the slew rate limiter, and stick mixing.

[Manual](README.md) · Next: [Log finder](log-finder.md).
