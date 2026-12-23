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
line (`strake flight.bin`). Several logs can be open at once. The **Log** menu in the menu
bar picks the one the panes show, and plots can mix series from all of them (see
[Comparing logs](plots.md#comparing-logs)).

Ctrl+W closes the log the panes show, and Ctrl+Shift+T reopens the one you closed last, with
its series.

A `.bin` log opens quickly whatever its size: Strake indexes it and reads each field's values
the first time something shows them. That happens in the background: a plot's legend row,
the XY plot and the map's color legend say "reading…" meanwhile, and the rest of Strake
keeps responding. A log of 500 MB or more on the computer's own drive
is mapped from the file instead of copied into memory, so even a log of several gigabytes
needs little memory. One on a removable drive (an SD card, a USB stick, a USB or Thunderbolt
disk, or a disk image on one) or a network share is copied into memory, so removing the card
while the log is open is safe, unless it would take more than half the memory available:
then it is mapped too, and Strake says so. Copy a log that large to the computer to open it safely. If a mapped log's file
goes away while it is open (its drive removed, the file overwritten or cut short), Strake
says so: values it hadn't read yet show as zeros until you open the log again.

A log that takes a while to read (a large one on an SD card or hard disk) shows its progress
at the right of the menu bar: how much is read, how fast, and the time left.

## 2. Plot something

The **Fields** pane on the right lists every message in the log. Expand a message and click
a field to add it to the active plot; click it again to take it off. You can also drag a
field onto any plot. The active plot, marked ● in its tab, is the one you last clicked in, or
another plot in view when that one is hidden behind a tab.

Point at a message or field to read what it holds in the strip under the list. Fields that
the active plot shows are marked with a dot in their series' color. Servo outputs are
labeled with what their `SERVOn_FUNCTION` drives, such as `C1 (Motor1)` or `C5 (Aileron)`,
in Fields and in the plot legend, and the filter finds them by it (`motor1`).

**+ Add series** takes an expression such as `ATT.DesRoll - ATT.Roll` (see
[Expressions](expressions.md)), and **Presets** has ready-made graphs for common jobs.

## 3. Place the cursor

Click a plot, the map track, or a row in Events & messages. Every pane follows the cursor:
the map and 3D view show the vehicle there, Parameters shows the values in effect, and
Events & messages scrolls to match.

Press Space, or ▶ at the top right, to play the log: the cursor moves at the chosen speed
(¼× to 50×), and the plots page along.

To plot telemetry from SITL or a vehicle on the bench as it arrives, use
**File → Connect…** (see [Live telemetry](live-mavlink.md)).

## 4. Look around

- **Events & messages** lists text messages, events, errors, mode changes and parameter
  changes in one timeline.
- **Info** summarizes the log: vehicle, firmware, flight statistics, health checks and the
  hardware. See [Events, parameters and other panes](panes.md).
- Every pane with a **?** button opens its help page.

## 5. Arrange the window

A workspace arranges the window for a job. **Review** is the default; **Filter tuning**,
**PID tuning**, **Compass / MAGFit** and **Triage** are in the Window menu (Ctrl+1 to
Ctrl+5). Drag tabs to dock panes elsewhere, and save your own arrangement with
**Window → Save workspace…**. See [Workspaces and panes](workspaces.md).

**Ctrl+K** (or Ctrl+Shift+P) opens the command palette. Type part of an action's name
(`open`, `export kml`, `workspace`, `theme`, a preset's name…), pick it with the arrow keys
and press Enter. It lists everything in the menus, plus the active plot's toolbar and the
presets for the log, with their shortcuts.

It also completes as you type. A field or an expression on its own (`ATT.Roll`,
`ATT.Roll - ATT.DesRoll`) offers to plot it in a new plot or add it to the active one, and
lists the fields, functions and custom series that complete the last name (`ATT.R` →
`ATT.Roll`, `ATT.DesRoll`…). A message name (`att`) lists the message; Tab puts `ATT.` in the
box, and its fields follow. A field's own name finds it in every message: `roll` lists
`ATT.Roll`, `AHR2.Roll`, `ATT.DesRoll` and the like, names that start with it first. Tab, or Enter on a completion, takes it; Enter on the first line
runs what is typed.

It also takes [MAVExplorer](https://ardupilot.org/dev/docs/using-mavexplorer-for-log-analysis.html)'s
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
| `map`, `mission` | Map |
| `map FILE.kml`, `mission save FILE` | Export the flight path (KML/KMZ), or the missions, fences and rally points |
| `map3d`, `fft`, `magfit` | 3D view, Spectrum, MAGFit |
| `find TEXT`, `logmessage help MSG` | Fields, filtered |
| `loadLog PATH` | Opens a log. Tab completes file and folder names; `~` is your home folder, and a relative path is from the folder of the log in view |
| `save` | Saves the active plot as a preset |
| `help`, `exit` | The Mouse & keys help page, quit |

`condition`, `set`, `reload`, `file` and `locationAnalysis` have no direct equivalent; the
palette says so and names the nearest thing. For `condition`, wrap a series in
`where(x, cond)` or use the condition box in Rows. A wildcard (`*`, `?`) in the Events &
messages filter matches whole rows, as MAVExplorer does; plain text matches anywhere.

## Keys

| Key | Does |
|---|---|
| Ctrl+K, Ctrl+Shift+P | Command palette: any action by name |
| Ctrl+O | Open logs |
| Ctrl+W | Close the log the panes show |
| Ctrl+Shift+T | Reopen the log closed last, with its series |
| Ctrl+N | New plot |
| Ctrl+0 | Fit all plots (undo zoom and pan) |
| Ctrl+, | Preferences |
| Ctrl+1 … Ctrl+5 | Workspaces, in Window menu order |
| Space | Play / pause (while the log shown is [live](live-mavlink.md): follow / stop following) |
| Esc | Clear the A/B ruler; close Help or Preferences |
| F1 | Help |
| Ctrl+Q | Quit |

On a Mac, use ⌘ for Ctrl. The Help window's **Mouse & keys** page lists the shortcuts as your
system writes them.

[Manual](README.md) · Next: [Workspaces and panes](workspaces.md).
