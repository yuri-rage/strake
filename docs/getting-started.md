# Getting started

Strake opens ArduPilot logs: DataFlash `.bin` files and text `.log` files from the vehicle's
SD card, and `.tlog` telemetry logs recorded by a ground station.

- **DataFlash logs** (`.bin`, `.log`) hold everything the vehicle logged onboard, at full
  rate. Every feature works on them.
- **Telemetry logs** (`.tlog`) hold what the ground station received over the radio, at a
  few messages per second. Plots, the map, 3D view and HUD, Events & messages, parameters,
  KML, `.waypoints` and slicing work on them. The tuning tools need high-rate data that only
  DataFlash logs carry, and anonymizing and text conversion are for `.bin` files.
- **CSV tables** (`.csv`, `.tsv`) of numbers from other sources, such as a thrust stand, an
  oscilloscope or a script, can be opened beside a flight log and plotted against it (see
  [Comparing logs](plots.md#comparing-logs)).

![The Review workspace](img/review.png)

## 1. Open a log

Use **File → Open** (Ctrl+O, ⌘O on a Mac), drop files on the window, or name them on the command
line (`strake flight.bin`).

With no log open, the plot pane offers the ways to start: **Open a log…**, **Find logs in a
folder…** (the Log finder), **Connect to a vehicle…**, and the logs you opened recently.

- You can open several logs. The panes show the last one opened. The **Log** menu in the
  menu bar picks the log the panes show, and a plot can show series from any open log (see
  [Comparing logs](plots.md#comparing-logs)).
- Ctrl+W closes the log the panes show. Ctrl+Shift+T reopens the last closed log, with its
  series.
- A log (`.bin`, text `.log` or `.tlog`) opens quickly at any size. Strake reads each field
  the first time something shows it, in the background, and shows "reading…" meanwhile.
  Progress shows at the right of the menu bar.
- Strake copies a log on an SD card or other removable drive into memory when there is room,
  so you can safely remove the card. [Large logs](settings.md#large-logs) explains how big
  logs use memory.

## 2. Plot something

An empty plot has buttons for common graphs, such as Altitude, Speed, Battery and Vibration.
It lists only those the log has the data for. Click one to plot it.

The **Fields** pane on the right lists every message in the log. Expand a message and click
a field to add it to the active plot. Click it again to remove it. You can also drag a field
onto any plot. The active plot has ● in its tab: it is the plot you last clicked in (or,
if that plot is hidden behind a tab, another plot in view).

- Point at a message or field to read what it holds, in the strip under the list.
  **Descriptions**, under the filter, also shows it beside each message's name, cut to the
  pane's width. It is off at first.
- **Log format**, at the end of the list, holds the records about the log itself: `FMT`,
  `FMTU`, `UNIT`, `MULT` and `FILE`.
- A dot in a series' color marks the fields the active plot shows.
- **Collapse all**, under the filter, closes every message. **Only plotted** opens the messages
  the active plot uses and closes the rest. Both are in the command palette too.
- Servo outputs show what their `SERVOn_FUNCTION` drives, such as `C1 (Motor1)` or
  `C5 (Aileron)`, in Fields and in the plot legend. The filter finds them by that name
  (`motor1`).

**+ Add series** takes an expression such as `ATT.DesRoll - ATT.Roll` (see
[Expressions](expressions.md)), and **Presets** has ready-made graphs for common jobs.

## 3. Place the cursor

Click a plot, the map track, or a row in Events & messages. Every pane follows the cursor:
the map and 3D view show the vehicle there, Parameters shows the values in effect, and
Events & messages scrolls to match.

Press Space, or ▶ at the top right, to play the log. The cursor moves at the chosen speed
(¼× to 50×), and the plots scroll with it. To play it backward, press Shift+Space or ◀ (left
of ▶). Space pauses playback either way. At the end (or, going backward, the start),
playback starts over from the other end. The command palette has *Play forward*, *Play
backward* and *Pause playback*.

- Playing backward, a video shows its frames as fast as FFmpeg can find them, and its sound
  stays off.

- When a [filter](plots.md#filter) is active, playback skips the time it hides.
- Turn on **Pause at notes** in the speed menu to pause playback at each
  [note](panes.md#notes).

The arrow keys move the cursor:

- ← and → move to the previous or next sample of the active plot.
- Shift+← and Shift+→ move by 1 second.
- Alt+← and Alt+→ (Option on macOS) move by 10 seconds.
- Home (or ⏮, left of ◀) goes to the start, and End (or ⏭, right of ▶) to the end.

These keys do nothing while you type in a text box, or while a menu, a dialog or the command
palette is open.

To plot telemetry from SITL or a vehicle on the bench as it arrives, use
**File → Connect…** (see [Live telemetry](live-mavlink.md)).

## 4. Look around

- **Events & messages** lists text messages, events, errors, mode changes and parameter
  changes in one timeline.
- **Info** summarizes the log: vehicle, firmware, flight statistics, health checks and the
  hardware. See [Events, parameters and other panes](panes.md).
- Every pane with a **?** button opens its help page.

## 5. Arrange the window

A workspace arranges the window for a job. **Review** is the default; **Tuning / Analysis**,
**Triage**, **Plots (2×2)** and **Video review** are in the Window menu (Ctrl+1 to Ctrl+5).
The **Tools** menu opens any analysis tool (Spectrum / Filter Tool, PID review, Analytic Tune,
SysID, MAGFit, Airspeed Fit) directly in the Tuning / Analysis workspace. Drag tabs to dock
panes elsewhere, and save your own arrangement with **Window → Save workspace…**. See
[Workspaces and panes](workspaces.md).

## Command palette

**Ctrl+K** (or Ctrl+Shift+P) opens the command palette. So does **/**, except while you type
in a text box, where it is an ordinary character (`BAT.Curr / 10`). Type part of an action's name
(`open`, `export kml`, `workspace`, `theme`, a preset's name…), pick it with the arrow keys
and press Enter. It lists everything in the menus, the active plot's toolbar, the switches and
filter under the plots, and the log's presets, with their shortcuts. A gray line can't run now: point at it to see why.

It also completes what you type:

- A field or an expression (`ATT.Roll`, `ATT.Roll - ATT.DesRoll`) offers to plot it, in a
  new plot or the active one.
- It lists the fields, functions and custom series that complete the last name (`ATT.R` →
  `ATT.Roll`, `ATT.DesRoll`…).
- A message name (`att`) lists the message. Tab puts `ATT.` in the box, and its fields
  follow.
- A field's own name finds it in every message: `roll` lists `ATT.Roll`, `AHR2.Roll`,
  `ATT.DesRoll` and others, with names that start with it first.
- Tab, or Enter on a completion, takes the completion. Enter on the first line runs what you
  typed. With nothing typed, Tab takes only the chosen line.

`add ATT.DesRoll` adds a field, one or more expressions ([syntax](expressions.md)) or a preset's
series to the active plot, or to a new one if none is active. It takes what
[`graph`](#mavexplorer-commands) does, and completes the same way. `add` alone finds the actions
that start with it, such as **Add series**.

`cursor TIME` (or `goto TIME`) and `measure T0 T1` put the cursor or the A/B ruler at exact
times, and `goto T0 T1` zooms the plots to a range ([At exact times](plots.md#at-exact-times)).

### MAVExplorer commands

The palette also takes [MAVExplorer](https://ardupilot.org/dev/docs/using-mavexplorer-for-log-analysis.html)'s
commands, with their arguments. The first line shows what Enter will do before you press it, and
the arguments complete too: fields and presets after `graph`, messages after `dump` and `find`,
presets after `graphs`, parameter names (with their values) after `param`:

| Command | Does in Strake |
|---|---|
| `graph ATT.Roll ATT.DesRoll` | Plots the expressions in a new plot ([syntax](expressions.md)). Text that isn't a field, such as `graph roll` or `graph atti`, lists the fields and the presets whose name or group contains it |
| `graphs NAME` | Opens the first preset whose name or group contains NAME in a new plot |
| `param [WILDCARD]`, `param help NAME` | Parameters, filtered (`param RLL*`) |
| `param diff` | Parameters, only those not at their default |
| `paramchange [WILDCARD]` | Events & messages, parameter changes only |
| `messages [WILDCARD]` | Events & messages: text, events and errors (`messages *arming*`) |
| `dump MSG` | Rows, showing MSG (`dump GPS`, `dump GPS[1]`) |
| `stats`, `devid` | Info (summary, device IDs) |
| `file`, `file NAME …` | Info, which lists the files in the log, or save them into a folder |
| `map`, `mission` | Map |
| `map FILE.kml`, `mission save FILE` | Export the flight path (KML/KMZ), or the missions, fences and rally points |
| `map3d`, `fft`, `magfit` | 3D view, Spectrum, MAGFit |
| `find TEXT`, `logmessage help MSG` | Fields, filtered |
| `loadLog PATH` | Opens a log. Tab completes file and folder names; `~` is your home folder, and a relative path is from the folder of the log in view |
| `save` | Saves the active plot as a preset |
| `help`, `exit` | The Keys & exact times help page, quit |
| `condition EXPR`, `condition clear` | Sets or clears the condition of the plots' [filter](plots.md#filter) (`condition GPS.Status >= 3`). `condition` alone shows it |

`set`, `reload` and `locationAnalysis` have no direct equivalent. The palette says so and
names the nearest thing. `locationAnalysis` sends the track to an online service to name the
places flown over, so Strake leaves it out: the Map shows where the log was flown.

- To look at flight modes, click a mode band above a plot to zoom to it, use the
  [filter](plots.md#filter) to show only some modes, or use `mode("AUTO")` in an
  expression.

A wildcard (`*`, `?`) in the Events & messages filter matches whole rows, as in MAVExplorer.
Plain text matches anywhere.

## Keys

| Key | Does |
|---|---|
| Ctrl+K, Ctrl+Shift+P, / | Command palette: any action by name (/ when not typing in a text box) |
| Ctrl+O | Open logs |
| Ctrl+W | Close the log the panes show |
| Ctrl+Shift+T | Reopen the last closed log, or all that **Close all logs** closed, with their series |
| Ctrl+N | New plot |
| Ctrl+0 | Fit all plots (undo zoom and pan) |
| Ctrl+, | Preferences |
| Ctrl+1 … Ctrl+5 | Workspaces, in Window menu order |
| Space | Play / pause (while the log shown is [live](live-mavlink.md): follow / stop following) |
| Shift+Space | Play backward / pause |
| ← / → | Cursor to the previous / next sample of the active plot |
| Shift+← / Shift+→ | Cursor back / forward 1 second |
| Alt+← / Alt+→ | Cursor back / forward 10 seconds (Option on macOS) |
| Home / End | Cursor to the start / end (also ⏮ / ⏭, beside ▶) |
| N | A [note](panes.md#notes) at the cursor, or across the A/B ruler |
| M | The [A/B ruler](plots.md#the-ab-ruler) at the cursor: A, then B, then A again |
| Shift+M | The same at the peak or trough nearest the pointer (or the cursor); the cursor moves there |
| Esc | Clear the A/B ruler; close Help or Preferences |
| F1 | Help |
| Ctrl+Q | Quit |

On a Mac, use ⌘ for Ctrl. The Help window's **Keys & exact times** page lists the shortcuts
as your system writes them.

[Manual](README.md) · Next: [Workspaces and panes](workspaces.md).
