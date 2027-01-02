# Events, parameters and other panes

Every pane here follows the cursor, and most can move it: click a row to jump there. Open
any of them from **Window → Panes** (grouped into **Views**, **Log data**, and **Analysis**).

## Events & messages

![Events & messages](img/events.png)

One timeline of text messages (`MSG`), events (`EV`), errors, mode changes and parameter
changes. Click a row to move the cursor there; the list scrolls to follow the cursor. Type
in **Filter** to search, and use the switches to choose which kinds are listed.

New mission, fence and rally point versions are listed as events too (`Fence 2 of 2: 6
items`).

## Mission

Every mission command stored on the vehicle, in order, as the log holds it (`CMD` in a
DataFlash log, the mission items sent over MAVLink in a `.tlog`). Open it from **Window →
Panes → Mission**.

| Column | Shows |
|---|---|
| # | The item's number. ArduPilot keeps home as item 0 |
| Command | The MAVLink command, without `MAV_CMD_` |
| Altitude | In the **Units** setting's meters or feet, above home, above terrain or above sea level (AMSL), as the item says |
| Position | Latitude and longitude. Empty when the item has none, such as a takeoff from where the vehicle is |
| Started | When the vehicle started the command, and how many times if more than once |
| Parameters | The command's parameters, with MAVLink's names and units |

- The command being flown at the cursor has an arrow (▶) and bright text, and the table
  scrolls to follow it.
- Click a command to select it. If it has a location, the [map](map-3d-hud.md#missions-fences-and-rally-points)
  marks it in blue, and moves to it if it is out of view (unless **Follow** is on). **Clear
  selection** (also in the command palette) takes the mark off.
- The click also moves the cursor to when the command was started, if it was. Click again
  for the next time.
- A command already under way when a new version of the mission arrived keeps its earlier
  start, if it is the same in both. Clicking it can then take you to the version before.
- In a `.tlog`, an empty **Started** doesn't mean the command was skipped. The times come
  from `MISSION_CURRENT`, which doesn't report `DO_` commands and can miss short ones.
- Hover a command for what it does and what each parameter means. A navigation command's
  parameters that are 0 are left out of the table, since 0 mostly means "not set"; the
  tooltip has them.
- A log can hold several versions of the mission. The table shows the one in effect at the
  cursor, and **Mission version** (also in the command palette) picks another, as **Plans** does on the
  [map](map-3d-hud.md#missions-fences-and-rally-points).
- **Export…** saves the mission as a `.waypoints` file.

The names and meanings come from the MAVLink definitions in use
([Settings](settings.md)). ArduPilot doesn't use every parameter MAVLink defines: its
[mission command list](https://ardupilot.org/copter/docs/common-mavlink-mission-command-messages-mav_cmd.html)
says which ones it does.

## Notes

Notes mark a moment or a stretch of a flight with text, such as what the pilot saw or what
to check. They are kept with the flight, not the file, and can travel inside a slice you
share.

- **Add one:** press **N** (when not typing in a text box). It goes at the
  cursor, or across the [A/B ruler](plots.md#the-ab-ruler) when both A and B are set. The
  **Notes** pane opens with the new note ready to type into. **+ Note** in the pane and **Add
  note** in the command palette do the same. A note left empty is dropped once you select
  another.
- **On the plots:** each note is a label along the bottom with its first line, at its start.
  The selected note also shows where it is: a moment as a line, a stretch shaded. Hover over
  a label to read the note and see where it is; click it to put the cursor there and show it
  in Notes.
- **In the Notes pane:** click a note to zoom the plots to it. The selected note's text is
  edited below the list; **Delete** removes it, and **Undo** (in the pane, or "Undo deleting
  the note" in the command palette) puts it back until you select or add another note.
  Notes are saved as you type.
- **Series in the text:** a field named in a note (`ATT.Roll`, `IMU[1].GyrX`), or an
  expression in backticks (`` `ATT.DesRoll - ATT.Roll` ``), is listed under the text as a
  link when the log has it. Click one to add it to the active plot, and again to take it
  off. So a note can say what to look at, and whoever reads it can plot it at once.
- **Times in the text:** a time written as the plots' clock writes it (`05:00.250`, `12:34`,
  `1:02:03`, or a time of day such as `14:32:10` on a wall clock) is listed under the text as
  a link. Click one to put the cursor there and center the plots on it. A time is read on
  the clock the plots show, as the note's own time is; `boot:`, `start:`, `utc:` or
  `local:` before it reads it on that clock instead (`boot:754.2`, `utc: 14:32`). A
  time of day is taken on the day nearest the note. A time outside the log is grayed out.
  A number alone (`2 s`) isn't a link: it is more often a length of time.
- **Saved views:** **Keep the active plot**, under a note, keeps that plot's series and
  title and the time it shows with the note. Click the view's name to show it again: its
  series replace those of the active plot, as a preset's do, at the time range kept.
  **Replace** keeps the plot as it is now, and **Remove** drops the view. A view goes
  wherever its note goes: a copy with notes, a slice, a `.notes.json` file.
- **On the map:** each note is a pin where the vehicle was at its start. Hover one to read
  it, click it to go to it. **Layers → Notes** turns them off.
- **Pausing playback:** with **Pause at notes** ticked (in the playback speed menu, beside
  ▶), playback stops at the start of each note and selects it, to read before going on.
- **Your name**, at the top of the pane, is written on new notes (optional).

Strake recognizes the same flight in a renamed file, a slice, an anonymized copy or a text
conversion. For a DataFlash log with GPS time, it goes by the firmware and board identity
(`VER`, or the boot messages) and the time the flight controller booted. For a `.tlog`, a
CSV file or a log with no GPS time, it goes by the file itself, so those notes stay with
that file and its renamed copies.

Your notes are kept in `notes.json` in the [data folder](settings.md#where-strake-keeps-its-files).
Strake never writes to the log itself.

### Notes from others

A `.bin` can carry notes: **File → Export → Copy with notes (.bin)** writes the whole log
with them, and a [slice](exports.md#slice) or anonymized `.bin` carries them when **Include
notes** is on. When you open one, its notes are shown in violet and italic, marked "from the log
file". They are read-only: **Copy to my notes** makes an editable copy, which is then shown
in its place.

Notes can also be shared without the log:

- **Export…** saves a log's notes as a `.notes.json` file.
- **Import…** copies the notes in such a file into yours, if they are for the same flight.
- A `.notes.json` file beside a log, named after it (`flight.tlog.notes.json`), is read with
  the log. A sliced `.tlog` gets one, since a `.tlog` can't hold notes.

Other log viewers show embedded notes as extra message types: `ZSKN` holds the text, 64
characters per record, `ZSKK` identifies the flight, and `ZSKV` holds saved views (as JSON,
in pieces), only when a note has one.

## Parameters

![Parameters](img/params.png)

Every parameter in the log, with its value at the end of the log, its value at the cursor,
its default, and a description. While connected to a vehicle, the list holds only the
parameters it has sent so far: **Download parameters** reads them all (see
[Live telemetry](live-mavlink.md#download-parameters)).

- The names of parameters that differ from the default are highlighted in blue. **Non-default
  only** lists just those.
- **Changed in log** lists only the parameters that changed during the log (see below).
- **Compare** diffs the parameters against another open log, or a `.param` file or
  QGroundControl's `.params`; **Differences only** narrows the list to what differs.
- **Export** saves all parameters (as at the end of the log, or at the cursor), only the
  non-default ones, or only those you [edited](#edit-parameters), as a `.param` file.
  **Minimal configuration…** leaves out what belongs to this vehicle alone (see
  [Minimal parameters](exports.md#minimal-parameters)).
- **Download descriptions** fetches the parameter descriptions for the log's vehicle and
  firmware release (4.5.3, say) from autotest.ardupilot.org, so names, value meanings and bits
  match what the vehicle ran. For a development build, or a release ArduPilot hasn't published
  descriptions for, it fetches the latest. The note beside it says which set is shown. Once the
  log's own set is shown, the button reads **Refresh descriptions**. If a release has no
  published descriptions, Strake remembers that and uses the latest set (clicking the button
  again still checks for that release first). Strake only contacts that server when you click
  it.
- Pointing at a parameter's name shows its description, units, range and values. Pointing
  at the value of a bitmask parameter (LOG_BITMASK, INS_HNTCH_OPTS, …) lists its bits,
  each marked set (■) or not (□) with what it means; set bits the description doesn't
  name are listed too.

### Edit parameters

Note new values while you review a log, then save them as a `.param` file to load on the
vehicle. The log itself never changes.

![Editing parameters](img/params-edit.png)

1. Tick **Edit**. A **New value** column appears.
2. Click a parameter's cell in that column (it says **Edit…** as you point at the row) and
   enter the new value:
   - A parameter with named values (`FRAME_CLASS`, `SERVO1_FUNCTION`, …) lists them all. Click
     one, or type a number: for some parameters the list holds only suggestions.
   - A bitmask (`LOG_BITMASK`, `INS_HNTCH_OPTS`, …) lists every bit with a checkbox. Set bits
     that the description doesn't name are listed too, and stay set unless you clear them.
     You can also type the sum of the bits. ArduPilot stores a mask as a signed number, so one
     with its highest bit set is saved as a negative number.
   - For any other parameter, type a number. The editor shows its units and usual range, but
     doesn't hold you to the range.
3. Choose **Export → Edited only…** to save the `.param` file. It holds only the parameters
   you gave a new value.

The lists come from the parameter descriptions, so click **Download descriptions** first if
there are none yet. Without them you can enter only numbers.

- New values are shown in blue. **Edited only**, with their count, lists just those.
- To take back one value, click it, then **Undo change**. **Discard** takes back all of them.
- Each open log has its own new values. They are lost when you close the log or Strake, so
  export them first.
- You can edit only parameters the log holds. ArduPilot hides some until a feature is turned
  on: load the file, refresh the parameters, then set the new ones in your ground station.
- Strake never changes a vehicle's parameters, even while connected to it: load the exported
  file with your ground station. With a vehicle connected, a line above the list says so once
  a parameter has a new value.
- Check the values on the vehicle after loading the file, and restart it if a parameter
  needs that.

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
  changed. Click it for every value the parameter had and when (on the clock the plots use,
  as are the pane's other times), and click one to move the cursor there. The **At
  cursor** column shows the value in effect at the cursor, so you can see what the vehicle
  was flying with at any moment. Tick **Changed in log** to list
  only these parameters.

Changes a person made are shown in color (teal). The firmware's own bookkeeping is shown in gray
and marked "automatic": flight statistics (`STAT_*`), ground pressure and airspeed offset set at
boot, mission, fence and rally item counts, and learned values such as `MOT_THST_HOVER` when
hover learning saves it. A badge is in color if any of its changes were made by a person.

PID review starts a new segment wherever the gains changed in flight, so you can compare
tunes within one log (see [PID review](tuning.md#pid-review)).

## Rows

![Rows of CMD from a SITL flight](img/rows.png)

One message's rows, with every field, including text and arrays, as raw logged values.

- Filter the rows with a condition (see [Expressions](expressions.md)). Bare field names
  belong to the message shown, so `Status < 3` on GPS rows means `GPS.Status < 3`. Other
  messages' fields need their message name: `Status < 3 && BAT.Volt < 11`.
- **Plot range only** limits the list to the time shown in the plots, and to the time the
  [filter](plots.md#filter) keeps.
- The row at the cursor is highlighted; click a row to move the cursor there.
- **Export CSV…** saves the rows.

Right-click a message in Fields to show its rows, or to export it as CSV.

## XY plot

![XY plot of MAG.MagX against MAG.MagY](img/xy.png)

One or more expressions against another: current against throttle, or `MAG.MagX` against
`MAG.MagY`.

- It covers the plots' time range (**Plot range only**, within the
  [filter](plots.md#filter)'s kept time) or the whole log.
- Points are colored by series, or by time with **Color by time**. **Lines** joins them.
- The point at the cursor is circled; click a point to move the cursor there.
- **From plot** takes the active plot's first series as X and the rest as Y, so it needs two
  or more of this log's series there. **Swap** exchanges the axes.

## Info

![Info on a crash log, with three health errors](img/info.png)

A summary of the log:

- **Live connection** (a [live](live-mavlink.md) log only): the address, whether data is
  arriving and at what rate, the recording (**Copy recording path**), **Request rates…**,
  **Download logs…** and **Disconnect**. **Clear** starts the plots again from now, and
  **Keep** limits them to the last few minutes so a long session stays quick; the recording
  keeps everything either way.
- **Log:** vehicle, firmware, board, date, time range, file and format.
  **Check firmware releases** looks up the firmware's git commit, and each DroneCAN node's,
  among ArduPilot's release tags on GitHub, as Hardware Report does. **Release** then names
  the tags on it; a commit with none is a development or vendor build, shown with its date
  and the branches it heads, or as not in ArduPilot's repository. It sends GitHub only the
  commits (8 hex digits), and only when you click it.
- **CSV reading** (a CSV file only): how the file was read, with its **Time column** and
  **Commas** to change if Strake guessed wrong ([CSV files](plots.md#csv-files)).
- **Flight:** armed time, distance, maximum altitude and speed, battery and GPS.
- **Health:** checks for the EKF, vibration and clipping, power, battery, GPS, compass, RC,
  motors and more. Each finding links to its moment in the log and to the pane that shows it
  best (Spectrum for vibration, for example). These are hints on where to look, not
  verdicts.
- **Faults** (when the firmware logged any):
  - **Watchdog reset:** the state the board saved just before a watchdog reset it (`WDOG`),
    decoded: scheduler task, internal errors, the last MAVLink message and command by name,
    the semaphore line, and, after a hard fault, the fault's type, address, thread and
    registers (point at **Fault ICSR** for its fields). **Copy report** copies it as text,
    with the record in the form ArduPilot's `decode_watchdog.py` takes, for a bug report.
  - **Internal errors:** each time the firmware raised a new internal error, or raised one
    again from another source line, with how many it raised since the row before. They come
    from `PM` and `MON` in a `.bin` log (older field names too) and from `SYS_STATUS` in a
    `.tlog`, which has no line numbers.
  - **Main loop stalls:** each time the main loop was stuck for 200 ms or more (`MON`), with
    its longest delay and what the loop was doing then.
- **Hardware:** sensors with their chips, buses and orientations; DroneCAN nodes; serial
  ports and their protocols; the motor layout, drawn as on the ArduPilot wiki's motor
  diagrams (clockwise props green, counterclockwise blue, with the motor test's letters in
  red), with each motor's average output over the flight or at the cursor (click a motor to
  plot its output); and servo outputs, with the ESC index or actuator ID each one is sent as
  over DroneCAN.
  - **DroneCAN nodes** lists each device on the CAN buses: the name, firmware version and
    unique ID it reported (`CAND`, logged once per node), its heartbeat (`CANH`: the worst
    health it reported, any mode other than operational and any restart, each linked to its
    moment), and what the parameters use it for (a compass, barometer or airspeed sensor by
    its ID, a GPS by `GPS1_CAN_NODEID`). A sensor on DroneCAN shows its node's name as its
    chip. Click a unique ID to copy it. After **Check firmware releases**, each node's
    firmware shows its release, linked to it on GitHub.
  - **CAN buses** (with `CAN_D1_UC_OPTION` bit 8 set, so `CANS` is logged): each bus's
    speed, the frames sent, received and in total per second (average and highest, with a
    link to the moment), the worst-case limit for its speed with the peak as a share of it,
    and the error counters that rose during the log (hover for what each counts). The
    worst case is Hardware Report's: every frame full length with the most bit stuffing, so
    the real limit is up to twice it. **Plot** adds the three frame rates to the active plot;
    the **System/CAN frame rates** preset draws them too.
  - **Serial ports** also lists ports on DroneCAN nodes (`CAN_D1_UC_S1_` and so on).
  - **Thrust curve:** for Copter, Sub and QuadPlane logs (`MOT_SPIN_MIN` or `Q_M_SPIN_MIN`),
    plots thrust against throttle output as ArduPilot's thrust linearization sets it from
    `MOT_THST_EXPO` and `MOT_SPIN_MIN/MAX`. With battery scaling on (`MOT_BAT_VOLT_MAX` and
    `MOT_BAT_VOLT_MIN`), it draws the curve at full, middle and lowest voltage: the thrust
    ceiling falls as the battery sags. `MOT_THST_HOVER` is drawn as a line, and the hover
    throttle is given at full and lowest voltage. **Show thrust curve** in the command
    palette opens Info at this part, unfolded.
- **Files in the log:** files ArduPilot logged as `FILE` records: system files when the
  vehicle arms (serial ports, threads, memory, timers, the board's hardware definition
  `hwdef.dat`, its storage, its default parameters, and a crash dump if the board saved one)
  and each Lua script as scripting loads it. Hover over a name to see what the file holds.
  Each row shows the size and when the file was logged (click a time to jump there). **View**
  reads a text file in place, **Save…** saves one file and **Save all…** saves them all into a
  folder, never replacing a file already there.
  - A file is logged again each time the vehicle arms. Copies with the same contents are
    one row with several times; copies whose contents changed (`memory.txt` between flights,
    say) each get a row, the first under the name and the next as **copy 2 of 2** and so on,
    so you can compare them.
  - Strake puts each copy together by the offset each record gives, so a damaged log can't
    mix one copy's bytes with another's. Bytes whose records aren't in the log are counted
    as **missing**: zeros in the saved file, `░` when viewed. A byte that isn't text (from
    damage, a control byte, or a character in another encoding) is viewed as `▒`.
  - Names are cut to 16 characters, as ArduPilot logs them: `@ROMFS/defaults.parm` is logged
    as `defaults.parm`, and a long script name loses its end, extension included. A name without
    a folder that fills all 16 characters ends in `…`, since its end may be missing; the rest
    isn't in the log.
- **System** (when the log has it):
  - **Performance:** the main loop's average and lowest rate (`PM.LR`, next to
    `SCHED_LOOP_RATE`), its slowest single loop (`PM.MaxT`), how many loops ran long
    (`PM.NLon` of `PM.NL`: over 1.2 times the loop period), the CPU load, and the free memory
    at its lowest. A `.tlog` gives the load from `SYS_STATUS` and the memory from `MEMINFO`.
    The time buttons jump to the moment a highest or lowest value was logged.
  - **Thread stacks:** each thread's priority, stack size, least free stack and the most of
    the stack it used, from `STAK` (ChibiOS boards log one thread every 0.1 s, in turn).
    Highest priority first. Click a thread to plot its free stack (`STAK[n].Free`) in the
    active plot, and again to take it off.
- **Plot time offset:** seconds added to this log's times on the plots, to line it up with
  other logs plotted together. **Line up first arming with #N** lines this log's first
  arming up with log #N's, and **Line up wall-clock time with #N** (when both logs know the
  time of day) puts the same moment at the same place; **Reset** sets it back to 0. The
  map, 3D view, parameters and messages keep the log's own time.
- **Messages:** what the log holds, and how much bandwidth each message stream takes. A line
  here says if the file ends partway through its last record. That is common and does no
  harm: logging stopped before the whole record was written. Any other bytes that couldn't
  be read are a warning, also shown when the log opens.

The faults, the hardware summary, the system section, the files in the log and the message
rates do the jobs of ArduPilot's
[Hardware Report](https://firmware.ardupilot.org/Tools/WebTools/HardwareReport/) and
[Stream Stats](https://firmware.ardupilot.org/Tools/WebTools/StreamStats/) WebTools.

[Manual](README.md) · Next: [Tuning tools](tuning.md).
