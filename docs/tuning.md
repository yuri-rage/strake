# Tuning tools

Strake has three tools for tuning from a log: **Spectrum** (with the gyro filter
simulator), **PID review** and **MAGFit**. They do the jobs of ArduPilot's
[WebTools](https://firmware.ardupilot.org/Tools/WebTools/), using the same formulas as the
firmware.

> [!WARNING]
> The tools show and measure; they don't decide. Check any parameter change against
> ArduPilot's documentation and test carefully before flying.

## In what order

1. **Filters.** Set the harmonic notch and the gyro low-pass first. They decide how much
   motor noise reaches the rate controllers, and their delay limits how high the gains can
   go.
2. **Rate gains.** Then tune the rate controllers, by hand or with AutoTune, and check them
   in PID review. Changing the filters afterwards changes what the gains do, so check the
   gains again.
3. **Compass.** MAGFit is separate: run it on any flight that turns through many headings
   and attitudes.

## Spectrum and the filter simulator

![The Filter tuning workspace with the filter simulator](img/screenshot2.png)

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

Then use the **Filter tuning** workspace (Ctrl+2), and **Presets → Notch tuning** to plot
each IMU's gyro and bring the Spectrum pane forward.

Spectrum shows the frequency content of the active plot's series over the time range in
view. Zoom the plots, or right-drag a box, to choose the time range; tick **Hold range** to
keep it while you look elsewhere. With the [mode filter](plots.md#mode-filter) on, only its
modes are analyzed, each stretch on its own. The pane's controls come in labeled groups: View (FFT,
Spectrogram, Bode), Data (active plot or auto gyro, Hold range), Analysis (segment length,
aliasing, Filter sim) and Axes (dB, log frequency, RPM, Fit).

- **Amplitude or dB.** Amplitude (the default) is in the series' own units, so peak
  heights compare directly: it shows at a glance which peak is worst. **dB** (20·log10 of
  the amplitude) squeezes big and small onto one scale. Small peaks and higher harmonics
  show beside the large ones, and filtering reads as a drop: 20 dB down is ten times
  smaller. Use dB to see how much a notch removes, and what is left after it.
- **Linear or log frequency.** On a linear axis a motor's harmonics are evenly spaced (1×,
  2×, 3×…), which makes a series of them easy to spot. **Log frequency** gives the low end
  more room, for slow resonances and the range the rate controllers work in. The
  spectrogram is always linear.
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
- **Spectrogram:** frequency against time. White and blue lines are where the simulated
  notches tracked; dotted pink and green lines (**Vehicle's notches**) are where the
  vehicle logged its notch targets. Where the two part, the simulation isn't following the
  vehicle: check the notch's `MODE`, `REF` and source. **Filter attenuation** shows how deep
  the filters cut over time.
- **Bode:** the filters' gain and phase. Edited filters are drawn beside the log's own (**As
  logged**), with dynamic notches where they were at the cursor.
- **Phase lag:** the delay the filters add at 10 and 20 Hz. More lag leaves the rate
  controllers less stability margin.
- **Aliasing:** the FFT can fold the spectrum at half the main loop rate
  (`SCHED_LOOP_RATE`, marked by a dotted line), as the controllers see it. Noise above that
  line that survives the filters reappears below it, where no filter can reach it.
  **Aliased only** shows just that part. Read it on the after-filter series.

### The filter simulator

**Filter sim** applies the vehicle's gyro filters, as its `INS_*` parameters set them, to
the logged pre-filter gyro data. It previews the filtered spectrum without flying again. Dynamic notches
follow what they followed on the vehicle (throttle, ESC or RPM telemetry, or the in-flight
FFT), per motor where set, and move no faster than the firmware lets them.

It needs gyro data logged before the filters. Data logged after them (`IMU.Gyr*`, or batch
samples with `INS_LOG_BAT_OPT` bit 1 set) is shown as logged, and when that's all there is,
the panel says so. It names the pre-filter samples the log has, or else the option that logs
them (`INS_LOG_BAT_OPT` bit 2, before and after, for batch samples, or `INS_RAW_LOG_OPT` bit 3
for raw IMU logging).

In the **Gyro filters** panel, edit the low-pass and both notches and watch the result.
Every control names the parameter it sets.

- **edited** marks changes from the log; **Reset to log** undoes them.
- **Load .param…** tries a file's settings.
- **Export .param…** saves the settings to load onto the vehicle.

When another log is open, **Compare with** (in Auto gyro) overlays that log's gyro in muted
colors over the same time span. Line the logs up with **Plot time offset** in Info (see
[Info](panes.md#info)). The simulator runs on the current log only.

## PID review

![The PID tuning workspace with a roll step response](img/pid.png)

**What to log:**

- **Copter:** `LOG_BITMASK` bit 0 (fast attitude) for `RATE` and `ANG` (from 4.6; before,
  `ATT`) at the loop rate, and bit 12 (PID) for the PID terms.
- **Plane:** bit 20 (full-rate attitude), since bit 0 logs only at 25 Hz.

Then fly with plenty of stick input on each axis: sharp moves in both directions, in a
stabilized mode. Open the **PID tuning** workspace (Ctrl+3). **Use plot range** reviews only
the time the plots show, and within it only the modes of the
[mode filter](plots.md#mode-filter). To review the hover over the whole flight, tick ALT_HOLD
in the mode filter, press Fit (which frames the first to the last ALT_HOLD stretch), then tick
Use plot range. Without Use plot range, PID review and MAGFit cover the whole log in every
mode, so a filter set for the plots never shrinks a whole-flight fit.

- **Rate / Angle:** which controller to review. **Rate** is the inner loop, from the
  commanded rotation rate to the measured rate (`RATE`, or `PIDR`/`PIDP`/`PIDY`), tuned by
  the rate gains (`ATC_RAT_*`). **Angle** is the whole attitude controller, from the commanded
  angle to the attitude (`ANG`, or `ATT` where there's no `ANG`), with the rate loop inside
  it; its segments follow the angle gain (`ATC_ANG_*_P`). Comparing the two shows which loop
  limits the response. Yaw is read through north without a jump. The angles are compared by
  how fast they change, so an attitude held away from level (a heading, a trimmed pitch)
  isn't taken for stick input, and the 20 deg/s threshold below applies to how fast the
  commanded angle moves. WebTools reviews only the rate loop.

  ![PID review's angle loop for roll, with the commanded and achieved roll plotted](img/pid-angle.png)

- **Step:** the estimated response of each axis to a sudden rate command, worked out from
  all the flying in a segment the way ArduPilot's WebTool does it. No special maneuver is
  needed, but only stretches whose rate target goes above 20 deg/s count. A new segment
  starts wherever the gains changed in flight, so tunes can be compared within one log.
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
  dominated by high-frequency noise shows up here. These are always the rate controller's:
  the angle controller's terms aren't logged.
- **Compare with:** with another log open, such as the flight before a retune, its segments
  join the list, named after it, with the same **Armed only** and mode filters.

## MAGFit

![The Compass / MAGFit workspace on a SITL flight](img/magfit.png)

**What to log:** `MAG` with attitude. The compass's `LOG_BITMASK` bit depends on the
vehicle: bit 13 on Copter and Sub, bit 10 on Plane, bit 11 on Rover. Fly through as many
headings and attitudes as you can. The **Coverage** bar shows how many of 80 directions the
flight pointed the field in; the WebTools suggest more than 30%. Open the **Compass /
MAGFit** workspace (Ctrl+4). The pane's controls come in labeled groups: Compass, Data
(Armed only, Plot range only, which also applies the plots'
[mode filter](plots.md#mode-filter)) and Model (motor compensation) above the table, and Apply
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
  **Use it** refits with that orientation.
- **Export .param…** saves the selected fit's `COMPASS_*` parameters. Beside it,
  `COMPASS_USE` can be kept as the vehicle has it, or set to use or not use this compass.

[Manual](README.md) · Next: [Log finder](log-finder.md).
