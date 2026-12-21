# Events, parameters and other panes

Every pane here follows the cursor, and most can move it: click a row to jump there. Open
any of them from Window → Panes.

## Events & messages

![Events & messages: a timeline of text messages, events, mode changes and parameter
changes, with the row at the cursor highlighted](img/events.png)

One timeline of text messages (`MSG`), events (`EV`), errors, mode changes and parameter
changes. Click a row to move the cursor there; the list scrolls to follow the cursor. Type
in **Filter** to search, and use the switches to choose which kinds are listed.

New mission, fence and rally point versions are listed as events too (`Fence 2 of 2: 6
items`).

## Parameters

![Parameters: each parameter's value, its value at the cursor, the default, and the
description](img/params.png)

Every parameter in the log, with its value at the end of the log, its value at the cursor,
its default, and a description.

- Values that differ from the default are highlighted. **Non-default only** lists just
  those.
- **Changed in log** lists the parameters changed during the log. Click ↻ beside one for
  its history, and click a change to move the cursor there. Changes also appear in Events &
  messages and as **P** badges on the plots.
- Changes a person made are shown in teal. The firmware's own bookkeeping is shown in gray:
  flight statistics (`STAT_*`), ground pressure and airspeed offset set at boot,
  mission/fence/rally item counts, and learned values. That way the changes someone made
  stand out.
- **Compare** diffs the parameters against another open log or a `.param` file;
  **Differences only** narrows the list to what differs.
- **Export** saves all parameters (as at the end of the log, or at the cursor), or only the
  non-default ones, as a `.param` file.
- **Refresh descriptions** downloads the parameter descriptions for the log's vehicle from
  autotest.ardupilot.org. Strake only contacts that server when you click it.

## Rows

![Rows: every CMD row of a SITL flight with all its fields, the row at the cursor
highlighted](img/rows.png)

One message's rows, with every field, including text and arrays, as raw logged values.

- Filter the rows with a condition (see [Expressions](expressions.md)). Bare field names
  belong to the message shown, so `Status < 3` on GPS rows means `GPS.Status < 3`. Other
  messages' fields need their message name: `Status < 3 && BAT.Volt < 11`.
- **Plots' range** limits the list to the time shown in the plots.
- The row at the cursor is highlighted; click a row to move the cursor there.
- **Export CSV…** saves the rows.

Right-click a message in Fields to show its rows, or to export it as CSV.

## XY plot

![XY plot: MAG.MagX against MAG.MagY, with the point at the cursor
circled](img/xy.png)

One or more expressions against another: current against throttle, or `MAG.MagX` against
`MAG.MagY`.

- It covers the plots' time range (**Plots' range**) or the whole log.
- Points are colored by series, or by time with **Color by time**. **Lines** joins them.
- The point at the cursor is circled; click a point to move the cursor there.
- **From plot** takes the active plot's first series as X and the rest as Y. **Swap**
  exchanges the axes.

## Info

![Info on a crash log: vehicle, firmware, flight statistics, and three health errors with
links to the moment and the pane to look at](img/info.png)

A summary of the log:

- **Log:** vehicle, firmware, board, date, time range, file and format.
- **Flight:** armed time, distance, maximum altitude and speed, battery and GPS.
- **Health:** checks for the EKF, vibration and clipping, power, battery, GPS, compass, RC,
  motors and more. Each finding links to its moment in the log and to the pane that shows it
  best (Spectrum for vibration, for example). These are hints on where to look, not
  verdicts.
- **Hardware:** sensors with their chips, buses and orientations; serial ports and their
  protocols; the motor layout, with each motor's average output over the flight or at the
  cursor (click a motor to plot its output); and servo outputs.
- **Plot time offset:** seconds added to this log's times on the plots, to line it up with
  other logs plotted together. **Line up first arming with #N** lines this log's first
  arming up with log #N's; **Reset** sets it back to 0. The map, 3D view, parameters and
  messages keep the log's own time.
- **Messages:** what the log holds, and how much bandwidth each message stream takes.

Next: [Tuning tools](tuning.md).
