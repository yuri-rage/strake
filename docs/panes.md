# Events, parameters and other panes

Every pane here follows the cursor, and most can move it: click a row to jump there. Open
any of them from **Window → Panes**.

## Events & messages

![Events & messages](img/events.png)

One timeline of text messages (`MSG`), events (`EV`), errors, mode changes and parameter
changes. Click a row to move the cursor there; the list scrolls to follow the cursor. Type
in **Filter** to search, and use the switches to choose which kinds are listed.

New mission, fence and rally point versions are listed as events too (`Fence 2 of 2: 6
items`).

## Parameters

![Parameters](img/params.png)

Every parameter in the log, with its value at the end of the log, its value at the cursor,
its default, and a description.

- Values that differ from the default are highlighted. **Non-default only** lists just
  those.
- **Changed in log** lists only the parameters that changed during the log (see below).
- **Compare** diffs the parameters against another open log or a `.param` file;
  **Differences only** narrows the list to what differs.
- **Export** saves all parameters (as at the end of the log, or at the cursor), or only the
  non-default ones, as a `.param` file.
- **Download descriptions** fetches the parameter descriptions for the log's vehicle and
  firmware release (4.5.3, say) from autotest.ardupilot.org, so names, value meanings and
  bits match what the vehicle ran. For a development build, or a release ArduPilot hasn't
  published descriptions for, it fetches the latest. The note beside it says which are
  shown. Strake only contacts that server when you click it.
- Pointing at a parameter's name shows its description, units, range and values. Pointing
  at the value of a bitmask parameter (LOG_BITMASK, INS_HNTCH_OPTS, …) lists its bits,
  each marked set (■) or not (□) with what it means; set bits the description doesn't
  name are listed too.

### Parameter changes

Parameters set during a flight, from a ground station, a script or the firmware itself, are
logged, and Strake shows each change in three places.

![Pointing at a P badge lists the parameter changes there](img/param-badge.png)

- **P badges on the plots:** a dashed line and a **P** badge along the bottom of each plot
  where parameters changed. Changes close together on screen share one badge, with their
  count (**P5**). Point at a badge to list its changes, with the times and the old and new
  values; click it to move the cursor to the first.
- **Events & messages:** a `PARAM` row for each change (`WP_SPD: 10 → 8`).
- **The Parameters pane:** a **↻** with the number of changes beside each parameter that
  changed. Click it for every value the parameter had and when, and click one to move the
  cursor there. The **At cursor** column shows the value in effect at the cursor, so you
  can see what the vehicle was flying with at any moment. Tick **Changed in log** to list
  only these parameters.

Changes a person made are shown in color (teal). The firmware's own bookkeeping is shown in
gray and marked "automatic": flight statistics (`STAT_*`), ground pressure and airspeed
offset set at boot, mission, fence and rally item counts, and learned values such as
`MOT_THST_HOVER` when hover learning saves it. A badge is in color if any of its changes were made by a person.

PID review starts a new segment wherever the gains changed in flight, so you can compare
tunes within one log (see [PID review](tuning.md#pid-review)).

## Rows

![Rows of CMD from a SITL flight](img/rows.png)

One message's rows, with every field, including text and arrays, as raw logged values.

- Filter the rows with a condition (see [Expressions](expressions.md)). Bare field names
  belong to the message shown, so `Status < 3` on GPS rows means `GPS.Status < 3`. Other
  messages' fields need their message name: `Status < 3 && BAT.Volt < 11`.
- **Plots' range** limits the list to the time shown in the plots, and to the modes of the
  [mode filter](plots.md#mode-filter).
- The row at the cursor is highlighted; click a row to move the cursor there.
- **Export CSV…** saves the rows.

Right-click a message in Fields to show its rows, or to export it as CSV.

## XY plot

![XY plot of MAG.MagX against MAG.MagY](img/xy.png)

One or more expressions against another: current against throttle, or `MAG.MagX` against
`MAG.MagY`.

- It covers the plots' time range (**Plots' range**, within the
  [mode filter](plots.md#mode-filter)'s modes) or the whole log.
- Points are colored by series, or by time with **Color by time**. **Lines** joins them.
- The point at the cursor is circled; click a point to move the cursor there.
- **From plot** takes the active plot's first series as X and the rest as Y. **Swap**
  exchanges the axes.

## Info

![Info on a crash log, with three health errors](img/info.png)

A summary of the log:

- **Live connection** (a [live](live-mavlink.md) log only): the address, whether data is
  arriving and at what rate, the recording, **Request rates…** and **Disconnect**.
- **Log:** vehicle, firmware, board, date, time range, file and format.
- **Flight:** armed time, distance, maximum altitude and speed, battery and GPS.
- **Health:** checks for the EKF, vibration and clipping, power, battery, GPS, compass, RC,
  motors and more. Each finding links to its moment in the log and to the pane that shows it
  best (Spectrum for vibration, for example). These are hints on where to look, not
  verdicts.
- **Hardware:** sensors with their chips, buses and orientations; serial ports and their
  protocols; the motor layout, drawn as on the ArduPilot wiki's motor diagrams (clockwise
  props green, counterclockwise blue, with the motor test's letters in red), with each
  motor's average output over the flight or at the cursor (click a motor to plot its
  output); and servo outputs.
- **Plot time offset:** seconds added to this log's times on the plots, to line it up with
  other logs plotted together. **Line up first arming with #N** lines this log's first
  arming up with log #N's; **Reset** sets it back to 0. The map, 3D view, parameters and
  messages keep the log's own time.
- **Messages:** what the log holds, and how much bandwidth each message stream takes.

[Manual](README.md) · Next: [Tuning tools](tuning.md).
