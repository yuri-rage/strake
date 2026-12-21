# Plots

All plots share one time axis, one cursor and one value readout. Zooming or panning one
plot moves all of them. Plots stay smooth with millions of points: they draw the minimum and
maximum of each pixel's worth of samples, so short spikes never disappear.

## Zoom and pan

| Mouse | Does |
|---|---|
| click | Place the cursor |
| wheel | Zoom time around the pointer |
| shift + wheel | Zoom values |
| drag | Pan |
| horizontal scroll | Pan in time (trackpad) |
| right-drag | Zoom to a box |
| double-click, or **Fit** | Show all of the plot's data |

**Fit all** under the plots (Ctrl+0, ⌘0 on a Mac) undoes zoom and pan on every plot.

**Auto Y**, above each plot, keeps fitting the value axes to the data in view as you zoom
and pan in time. Shift+wheel turns it off, so a value zoom stays put. New plots start with
Auto Y as you last set it.

## Markers

The switches under each plot turn on or off:

- **Modes**: flight modes shade the plot faintly, with a strip of the mode's color and its
  name along the top. AUTO is green, RTL red, LAND orange, GUIDED purple, LOITER and holds
  teal, and manual modes gray.
- **Events**: event and error markers.
- **Messages**: text message markers.
- **Parameters**: a **P** badge wherever parameters changed. Hover it to list the changes,
  click it to move the cursor there.

## The A/B ruler

![The A/B ruler: a shaded span between A and B on a roll plot, and a table under it with
each series' values at A and B, the change, its rate, and min / max / mean between
them](img/ruler.png)

Shift+click a plot to mark **A**, and Shift+click again to mark **B**. The ruler appears on
every plot. A table under each plot gives every series' value at A and at B, the change and
its rate, and the minimum, maximum and mean between them. A third Shift+click starts over;
Esc or the × clears it.

## Editing series

- **Click a series name** above the plot to edit its expression. The editor completes
  message, field and function names as you type.
- **Right-click a series** for:
  - one-click transforms: derivative (per second), integrate over time, low-pass, moving
    average, absolute value, radians ↔ degrees, wrap to ±180°, unit conversions, scale and
    offset;
  - combining it with another series;
  - its color and axis;
  - undo, and remove.
- **Clear** removes all of a plot's series; **Undo clear** puts them back.
- **Right axis:** add `:2` to an expression (`BAT.Curr:2`) to draw it against a second axis
  on the right.

Series take eight colors in turn, chosen to stay distinct on either theme and for
color-blind readers. A ninth series repeats the colors, drawn dashed. How the colors were
chosen: [Plot colors](plot-colors.md).

## Named values

Discrete fields such as `GPS.Status`, `MODE.Rsn`, `ARM.Method` or the `XKF4.SS` flags show
names (`RTK_FIXED`, `RC_COMMAND`, …) at the cursor, in tooltips and on the value axis, and
are drawn as steps. DataFlash names come from ArduPilot's log metadata, which is bundled and
can be refreshed in Preferences → Definitions. Telemetry logs use the MAVLink definitions.

## Presets

**Presets** above each plot has ready-made graphs, plus any MAVExplorer `mavgraphs.xml`
files you put in the `presets` folder of Strake's config folder (see
[Settings and files](settings.md)).

- **Save this plot as a preset…**, at the bottom of the menu, saves the plot's series under
  a name you choose, in `presets/saved.xml`, in the same format. Right-click a saved preset
  to delete it.
- Choosing a preset fits the plot to its new series, in time and values, as **Fit** does.
- The **Notch tuning** presets plot each IMU's gyro before and after filtering and bring the
  Spectrum pane forward. See [Tuning tools](tuning.md).

## Time

**Time** under the plots shows time as:

- time since boot (the default),
- time since the log's first row,
- wall-clock time in UTC, from the log's GPS time,
- wall-clock time in this computer's time zone, with daylight saving time as it was on the
  day of the flight.

Wall-clock time helps line a log up with video or ground-station records.

## Units

Log fields stay in the units they were logged in, in plots, Rows and exports, so analysis
and expressions keep ArduPilot's units. To show a field in other units, right-click it in
Fields for a conversion (`feet(GPS.Alt)`, shown in ft), or use `feet`, `knots`, `kmh`, `mph`
or `fahrenheit` in an expression. The units in Preferences apply to the HUD, Info, map and
3D labels, and Log finder.

## Saving a plot

- **Screenshot** above the plot copies the plot and its legend to the clipboard as shown,
  and offers to save them as a PNG. Cancel the file dialog to only copy them.
- **File → Export → Plot data** saves the active plot's visible series as CSV, over the time
  in view or the whole log: one row per sample time, empty where a series has no sample.

Next: [Expressions](expressions.md).
