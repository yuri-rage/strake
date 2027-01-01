# Plots

All plots share one time axis, one cursor and one value readout. Zooming or panning one plot
moves all of them, and the tuning tools' [plots over time](tuning.md#plots-over-time) with them.
Plots stay smooth with millions of points: they draw the minimum and maximum of each pixel's
worth of samples, so short spikes never disappear.

## Zoom and pan

| Mouse | Does |
|---|---|
| click | Place the cursor |
| wheel | Zoom time around the pointer (also over the time scale) |
| shift + wheel | Zoom values |
| drag | Pan |
| horizontal scroll | Pan in time (trackpad) |
| right-drag | Zoom to a box (drag past an edge to zoom to that edge) |
| wheel on a value axis | Scale that axis alone, around the pointer |
| drag a value axis | Shift that axis alone |
| right-click a value axis | Combine it with another axis, split it, or fit it |
| drag the time scale | Pan in time |
| double-click the time scale | Fit the time to this plot's data, leaving the values |
| double-click a value axis | Fit that axis to the data in view |
| **Fit** | Undo zoom and pan: every plot fits all its plotted data, in time and value (the whole log when nothing is plotted) |
| double-click | Fit the time to this plot's data only |

The time axes of all plots are linked, so **Fit** (Ctrl+0, ⌘0 on a Mac) acts on every plot.

The first series in an empty plot is fitted: its values, and its time too, as **Fit** does,
unless you have zoomed or panned since the last **Fit**. Then the time in view stays.

**Auto Y**, above each plot, keeps fitting the value axes to the data in view as you zoom
and pan in time. Shift+wheel and a box zoom (right-drag) turn it off, so a value zoom stays
put. An axis you scale or shift by itself keeps its range while Auto Y fits the others, until
you double-click it, press **Fit** or turn Auto Y on again. New plots start with Auto Y as you last set it.

The legend above each plot gives each series' minimum, maximum and mean over the time in
view, and its value at the cursor. Hover over the mean to see the standard deviation. A
row's numbers all have the same decimals, enough for five significant figures of its largest,
and each column lines up on the decimal point.

## Markers

An empty plot shows only the flight modes. The other markers appear once it has a series.

The switches under each plot turn on or off:

- **Modes**: flight modes shade the plot faintly, with a strip of the mode's color and its
  name along the top. Click a mode's strip or name to zoom every plot to that segment;
  the map, Spectrum and HUD follow the plots' time range.
- **Events**: event and error markers. Errors are red, and routine events gray.
- **Messages**: text message markers.
- **Parameters**: a **P** badge wherever parameters changed (see
  [Parameter changes](panes.md#parameter-changes)).

## Filter

**Filter**, beside **Time** under the plots, limits every summary of the data to some flight modes,
to where a condition is true, or to both, in every open log. Use it for the mean current in
AUTO, the vibration in LOITER only, the current with a good GPS fix, or to compare two logs
mode for mode.

- It lists each mode with its time, its share of the flight and how often it was entered
  (`LOITER  1:10 (20%, 3×)`). Tick the modes to keep. **Clear (all modes)** keeps all modes again.
- Below them, type a condition, such as `GPS.Status >= 3` or `CTUN.Alt > 50 and ATT.Roll > 0`,
  and press Enter or **Apply**. It uses the [expression syntax](expressions.md), custom
  series included. Field names and functions complete as you type, as in the legend: Tab or
  a click puts one in. Esc closes the menu and leaves the condition in use as it was.
  **Clear condition** removes it.
- Then the active log's mode changes are listed. Click a change to zoom to it.
- While the filter is on, the button says what it keeps: **Filter: AUTO, GPS.Status >= 3**.
- Setting or clearing a mode or the condition zooms the plots to span all the kept stretches,
  in every open log. Clearing the whole filter goes back to the time range shown before.

The condition works as MAVExplorer's `condition` does. At each row of every message it names,
each field has its last value. The result holds until the next of those rows, so a plotted
row is kept when the condition was true at that moment. There is nothing to keep before a
message's first row. A log that lacks a field the condition names isn't filtered by it: the
menu lists that log and why. Flight modes filter only logs that have them, in the same way.

With a filter on:

- The plots leave the other time out, as gaps with no line drawn across them, and shade
  it. A stepped series (an enum or a state) holds its value across each kept stretch.
- The legend's min, max and mean, **Auto Y** and **Fit** use only the kept time. Fit
  spans all the kept stretches in view.
- **Spectrum** analyzes each kept stretch on its own, so no FFT segment crosses hidden
  time ([Spectrum and the filter simulator](tuning.md#spectrum-and-the-filter-simulator)).
  **PID review**, **Analytic Tune**, **SysID**, **MAGFit**, **Airspeed Fit**, **XY** and
  **Rows** (with **Plot range only** on), the map's bold track, and **Plot data (CSV)** over
  the time in view use only the kept time too.
- Playback skips the hidden time. A click can still put the cursor there: the legend shows
  its values dimmed, and the map, 3D view and HUD follow it as usual.
- The A/B ruler's values at A and at B, the change and its rate are as logged, over the
  whole time between A and B. Only its min, max and mean leave hidden time out, and the
  table says so.

Strake computes everything on the whole, unbroken log first, and the filter then picks which
results to keep. So filters, `delta()` and the filter simulation run across mode changes, as on
the vehicle. Log slices (.bin / .tlog) and KML exports aren't filtered: they cover one
continuous time range.

In an expression, `mode("AUTO")` is 1 while in AUTO, for one series:
`where(BAT.Curr, mode("AUTO"))` ([Expressions](expressions.md)).

## The A/B ruler

![The A/B ruler over the steady part of a takeoff climb, with its table](img/ruler.png)

Shift+click a plot to mark **A**, and Shift+click again to mark **B**. The ruler appears on
every plot. A table under each plot gives every series' value at A and at B, the change and
its rate, and the minimum, maximum and mean between them. A third Shift+click starts over;
Esc or the × clears it.

**M** does the same at the cursor instead of under the pointer: A, then B, then A again.
With the arrow keys moving the cursor a sample or a second at a time, it places the ruler
exactly.

**Shift+M** puts the next mark at the peak or trough nearest the pointer, and moves the
cursor there:

- **Where it looks:** around the pointer's time, on the series nearest the pointer (the
  first series if none has a value at that time). With the pointer off the plots, around
  the cursor, on the first series of the active plot.
- **What counts as a peak:** a turn that rises (or dips) by at least 5% of the series' range
  in view above the lower dip (or below the higher crest) on each side. So the zoom sets the
  scale: zoomed out, only the large climbs and dips count; zoomed in, small swings do too.
- **Pressed again** without moving the mouse, it moves on: the turn the cursor is already
  on is passed over, so two presses mark two neighboring turns.
- A flat top or bottom gives its middle. Discrete values (modes, flags) and times the mode
  filter hides are passed over.

Where you put A and B decides what the table measures. Above, they sit on the steady part of
the takeoff climb, past the speed-up at the start and before the slow-down at the top, so
**Δ / s** is the climb rate: 12.5 m in 5 s, 2.5 m/s. To measure the total altitude gained
instead, put A at the start of the climb and B where it levels off, and read **Δ**.

### At exact times

To put the cursor or the ruler at a time you know, or zoom to a range, type it in the
command palette (Ctrl+K):

| Typed | Does |
|---|---|
| `cursor 754.2` | the cursor at 754.2 s (`goto 754.2` does the same) |
| `cursor +1.5s` | 1.5 s after the cursor |
| `goto 205 265` | the plots zoomed to exactly 205 to 265 s, leaving the ruler alone; the cursor moves to 205 s if it is outside them |
| `measure 120 125` | A at 120 s, B at 125 s, and the plots zoomed to them |
| `measure 120 +500ms` | A at 120 s, B half a second later |
| `measure +500ms` | A at the cursor, B half a second later |
| `cursor 14:32:10.25` | on the UTC or Local clock, that time of day |
| `cursor boot: 12:00` | 12 minutes after boot, whatever the plots' clock |

Strake reads a time on the clock the plots show ([Time](#time)):

- On **Boot** or **Log start**, a time is seconds, or minutes and seconds (`12:34.5`,
  `1:02:03`).
- On **UTC** or **Local**, it is a time of day, on the log's date.
- A length of time can carry a unit: `s`, `ms`, `us`, `min` or `h`.
- A `+` or `-` in front counts from the cursor, or from the first time for `goto`'s and
  `measure`'s second. `measure` with one time measures from the cursor to it.
- `boot:`, `start:`, `utc:` or `local:` in front reads the time on that clock instead.

The palette's first line shows where the cursor, ruler or view will go before you press
Enter.

## Editing series

- **Click a series name** above the plot to edit its expression (see
  [Expressions](expressions.md) for the syntax and functions). The editor completes
  message, field and function names as you type. A field's own name is enough: `roll`
  offers `ATT.Roll`, `AHR2.Roll` and the other fields with "roll" in their name.
- **Right-click a series** for:
  - transforms in one click:
    - rates and sums: derivative (per second), integrate over time, sample rate;
    - smoothing: low-pass (by factor, or by cutoff in Hz with the first-order `lpf` or the
      firmware's 2-pole `lpf2`), high-pass, moving average, moving RMS, moving standard
      deviation;
    - angles: radians ↔ degrees, wrap to ±180°, unwrap;
    - other: time shift, absolute value, unit conversions, scale and offset;
  - combining it with another series;
  - its color and axis;
  - undo, and remove.
- **Clear** removes all of a plot's series, and a title it was given (a preset's name, say):
  the plot is "Plot 2" again. **Undo clear** puts both back.

## Axes

Series with different units or scales can have their own value axes, alternating left and
right. Each axis has a number at its top, before its unit. The badge before each series' name
shows the number of its axis and which side it is on (**← 1**, **2 →**); with two or more
series, click it to move the series to the next axis.

To scale one axis alone, scroll on it; to shift it, drag it; to fit it again, double-click it
(see [Zoom and pan](#zoom-and-pan)).

Right-click an axis to change which series share it:

- **Combine with** moves all its series onto another axis, listed by number and series. The
  axes after it are renumbered, so there are no gaps.
- **Split into one axis per series** keeps the first series where it is and gives each of the
  others a new axis after the last.
- **Fit to the data in view** does what a double-click does.

Only the axes changed are fitted again: a range you set on another axis stays. The command
palette has the same actions for the active plot.

- **Axes** above the plot:
  - **Auto-group by unit & scale** puts series that share a unit and scale on one axis.
  - **Combine all into one axis**.
  - **Separate every series** gives each series its own axis.
- Add `:2` to an expression (`BAT.Curr:2`) to draw it against the right axis.
- A field added to a plot joins the axis with its unit, or gets its own. That goes for fields
  typed in the command palette too (`graph GPS.Lat GPS.Lng`), unless the text uses `:2`: then
  the axes are as written. Presets keep the axes they were written with.

## Colors

A new series takes the palette's least-used color, so a removed series' color is free
again. The eight colors stay distinct on either theme and for color-blind readers; a ninth
series repeats a color, drawn dashed. How the colors were chosen:
[Plot colors](plot-colors.md).

## Named values

Discrete fields such as `GPS.Status`, `MODE.Rsn`, `ARM.Method` or the `XKF4.SS` flags show
names (`RTK_FIXED`, `RC_COMMAND`, …) at the cursor, in tooltips and on the value axis, and
are drawn as steps. DataFlash names come from ArduPilot's log metadata, which is bundled and
can be refreshed in **Preferences → Definitions**. Telemetry logs use the MAVLink definitions.

Point at a bitmask's value at the cursor (in the legend) to see every flag its table names:
a set flag shows a green square (■) at full strength, a clear one an outline square (□),
faint. A flag that should be set but isn't, such as the EKF's attitude flag, shows as plainly
as one that is. The tooltip updates as the cursor moves, also during playback. **Presets → EKF** has
*Solution status* (`XKF4.SS`) and *Fault status* (`XKF4.FS`). For a `.tlog`, **Presets →
Telemetry (tlog)** has *EKF status* (`EKF_STATUS_REPORT.flags`) and *EKF variances*.

## Presets

**Presets** above each plot has ready-made graphs, plus your own MAVExplorer
`mavgraphs.xml` files (see [where they are kept](settings.md#where-strake-keeps-its-files)).
Only the graphs the open log has the data for are listed.

- **MAVExplorer** has MAVExplorer's own graphs (from MAVProxy), in its submenus: EKF3,
  Sensors, Copter, Plane and so on.
- **My presets** has the presets you save, unless you give another group, and graphs from
  your files whose names have no group (`Roll` rather than `Attitude/Roll`).
- **Import graph file…**, at the bottom of the menu, copies MAVExplorer graph files (such as
  MAVProxy's `mavgraphs.xml`) into the presets folder, and their graphs join the menu.
  Dropping an `.xml` file on the window does the same. A file with no graphs isn't taken; a
  different file of the same name is kept, and the new one is given a free name
  (`mavgraphs-2.xml`). The notice counts the graphs and names any series that can't be plotted
  (a typo, or a function Strake doesn't have).
- **Open presets folder** shows that folder in your file manager.
- **Save this plot as a preset…**, at the bottom of the menu, saves the plot's series under
  a name you choose. Right-click a saved preset to delete it.
- Choosing a preset fits the plot to its new series, in time and values, as a double-click
  does.
- **RC → Motors** plots the motors in order, on whichever outputs `SERVOn_FUNCTION` puts
  them (`RCOU.C9` to `C12` when they are on a Cube's AUX outputs, say); hover it to see which.
  Throttles count as motors, and so does a helicopter's rotor speed control (`HeliRSC`), but
  not the servos that some frames drive as motors, such as a helicopter's swashplate.
  **Outputs 1-4**, **5-8** and **9-12** plot those outputs whatever they drive.
- The **Notch tuning** presets plot each IMU's gyro before and after filtering and bring the
  Spectrum pane forward. See [Tuning tools](tuning.md).

## Time

**Time** under the plots shows time as:

- time since boot (the default),
- time since the log's first row,
- wall-clock time in UTC, from the log's GPS time,
- local time, with daylight saving time as it was on the day of the flight.

Wall-clock time helps line a log up with video or ground-station records.

## Units

Log fields stay in the units they were logged in, in plots, Rows and exports, so analysis
and expressions keep ArduPilot's units. To show a field in other units, right-click it in
Fields for a conversion (`feet(GPS.Alt)`, shown in ft), or use `feet`, `knots`, `kmh`, `mph`
or `fahrenheit` in an expression. The units in
[Preferences](settings.md#preferences) apply only to the numbers Strake works out itself:
the HUD, Info, map and 3D labels, and Log finder.

## Comparing logs

Open both logs, such as the flights before and after a retune or a hardware change. Then:

1. **Plot both on one plot.** The **Log** menu in the menu bar picks the log the panes and
   the Fields list show. Add `ATT.Roll` from the first log, switch the Log menu to the
   second, and add `ATT.Roll` again: the plot shows both, each labeled with its log's name.
2. **Line them up.** The logs start at different times after boot. In the second log's
   **Info**, set **Plot time offset**, or click **Line up first arming with #1** to put
   both takeoffs at the same moment. Only the plots shift; the log keeps its own times
   elsewhere.
3. **Compare the setup.** In **Parameters**, **Compare** against the other log, with
   **Differences only**, lists what changed between the flights.
4. **Compare the tuning.** Spectrum's **Compare with** overlays the other log's gyro, and
   PID review's **Compare with** adds its step-response segments to the list (see
   [Tuning tools](tuning.md)).

When both logs have a time of day (GPS time in a flight log, or Unix times in a CSV file),
**Line up wall-clock time with #1** in Info aligns them so the same moment appears at the
same place.

### CSV files

A CSV file of numbers opens as a log, so you can plot data from a thrust stand, an
oscilloscope, a companion computer or a script against a flight. Its columns become the
fields of a single message, `CSV`: a column headed `Thrust (g)` becomes `CSV.Thrust`, with
the unit `g`.

**Reading the table**

- Delimiters: commas, semicolons, tabs, `|` and spaces all work. Strake picks the one most
  lines use. A delimiter of spaces keeps a quoted cell (`"a b"`) together.
- Quoted cells can hold the delimiter and line breaks.
- Strake skips lines that start with `#`, and lines at the top that don't look like the
  table (a title, a tool's notes).
- If the first line has text where the line below has numbers, it is the header. Otherwise
  the columns are named `col1`, `col2`, ….

**Numbers and text**

- Numbers are read with a decimal point.
- `1,500` could be 1.5 or 1500, so Strake doesn't guess. It leaves such cells out (as
  gaps), with a notice naming their columns, until you choose under Info → **Commas**:
  - **Decimal mark**: `1,5` is 1.5, and `1.234,5` is 1234.5;
  - **Thousands**: `1,500` is 1500;
  - **Not numbers**: read as text.

  In a comma-separated file, such numbers must be quoted (`"1,5"`).
- A text column with up to 256 different values (`OK`, `LOW`, a mode) becomes a field of
  named values, numbered in order of appearance. Strake skips text columns with more values,
  with a warning. Rows → Export CSV writes them as text again.

**Time**

- Cells like `2026-12-22T10:20:30.5Z`, `2026-12-22 10:20:30` or `10:20:30` are read as
  times. A date without a time zone is taken as UTC. A time-only column that passes midnight
  continues into the next day.
- The time column is the first of these that the file has: a column whose name looks like a
  time (`time`, `Time (ms)`, `timestamp`, `TimeUS`, `date`); a column of dates or times; the
  first column, if its values never decrease. Otherwise Strake uses the row number.
- The unit comes from the column name, or else from the size of the values (Unix times in
  s, ms, µs or ns). Otherwise it is seconds. Unix times in nanoseconds keep full precision.
- Time 0 is the earliest row. Time since boot (`TimeUS`, `TimeMS`, `time_boot_ms`) keeps its
  values instead, so a table exported from a log (Rows → Export CSV, `strake-dump`) lines up
  with that log.

**Changing a guess**

Info shows how Strake read the file: the **Time column** and its unit, the **Skip lines** at
the top, the **Delimiter** and, if the file has numbers with commas, **Commas**. The file's
first lines are under **First lines of the file**, to check against. A new time column takes
effect at once; the other changes read the file again.

**Other**

- Unix times and dates also give the file a time of day, so **Line up wall-clock time**
  works.
- Because every CSV file's message is `CSV`, a [custom series](expressions.md#custom-series)
  works on every file from the same rig.

## Saving a plot

- **Screenshot**, at the top right of the plot, copies the plot and its legend to the clipboard
  as shown, and offers to save them as a PNG. Cancel the file dialog to only copy them.
- **File → Export → Plot data** saves the active plot's visible series as CSV, over the time
  in view or the whole log: one row per sample time, empty where a series has no sample.

[Manual](README.md) · Next: [Expressions](expressions.md).
