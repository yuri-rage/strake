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
line (`strake flight.bin`). Several logs can be open at once, listed in the order they were
opened; the panes show the last one. The **Log** menu in the menu bar picks the one the panes
show, and plots can mix series from all of them (see [Comparing logs](plots.md#comparing-logs)).

Ctrl+W closes the log the panes show, and Ctrl+Shift+T reopens the last closed log, with its
series.

A log (`.bin`, text `.log` or `.tlog`) opens quickly whatever its size: Strake reads each
field the first time something shows it, in the background ("reading…" meanwhile). A log on an SD card or other
removable drive is copied into memory when there's room, so removing the card while it's
open is safe. See [Large logs](settings.md#large-logs) for how big logs use memory.

A log that takes a while to read shows its progress at the right of the menu bar.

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
(¼× to 50×), and the plots page along. With a [mode filter](plots.md#mode-filter) on,
playback skips the modes it hides. **Pause at notes**, in the speed menu, stops it at each
[note](panes.md#notes).

The arrow keys move the cursor by hand: ← and → to the previous or next sample of the active
plot's series, Shift+← and Shift+→ by a second, Alt+← and Alt+→ (Option on macOS) by ten.
Home (or ⏮, left of ▶) goes to the start, End (or ⏭, right of ▶) to the end. The keys do
nothing while you type in a field, or while a menu, a dialog or the command palette is open.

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
**PID tuning**, **Compass / MAGFit**, **Triage**, **Plots (2×2)** and **Video review** are
in the Window menu (Ctrl+1 to Ctrl+7). Drag tabs to dock panes elsewhere, and save your own
arrangement with **Window → Save workspace…**. See [Workspaces and panes](workspaces.md).

## Command palette

**Ctrl+K** (or Ctrl+Shift+P) opens the command palette. Type part of an action's name
(`open`, `export kml`, `workspace`, `theme`, a preset's name…), pick it with the arrow keys
and press Enter. It lists everything in the menus, plus the active plot's toolbar and the
presets for the log, with their shortcuts. A line that can't run now is gray; hover over it
for why.

It also completes as you type. A field or an expression on its own (`ATT.Roll`,
`ATT.Roll - ATT.DesRoll`) offers to plot it in a new plot or add it to the active one, and
lists the fields, functions and custom series that complete the last name (`ATT.R` →
`ATT.Roll`, `ATT.DesRoll`…). A message name (`att`) lists the message; Tab puts `ATT.` in the
box, and its fields follow. A field's own name finds it in every message: `roll` lists
`ATT.Roll`, `AHR2.Roll`, `ATT.DesRoll` and the like, with prefix matches first. Tab, or Enter
on a completion, takes it; Enter on the first line runs what is typed. With nothing typed,
Tab takes only the line chosen.

`cursor TIME` (or `goto TIME`) and `measure T0 T1` put the cursor or the A/B ruler at exact times
([At exact times](plots.md#at-exact-times)).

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
| `map`, `mission` | Map |
| `map FILE.kml`, `mission save FILE` | Export the flight path (KML/KMZ), or the missions, fences and rally points |
| `map3d`, `fft`, `magfit` | 3D view, Spectrum, MAGFit |
| `find TEXT`, `logmessage help MSG` | Fields, filtered |
| `loadLog PATH` | Opens a log. Tab completes file and folder names; `~` is your home folder, and a relative path is from the folder of the log in view |
| `save` | Saves the active plot as a preset |
| `help`, `exit` | The Mouse & keys help page, quit |

`condition`, `set`, `reload`, `file` and `locationAnalysis` have no direct equivalent; the
palette says so and names the nearest thing. For `condition`, add a condition to a series as
in MAVExplorer graphs (`GPS.Alt{GPS.Status >= 3}`, or `where(x, cond)`), or use the condition
box in Rows. To look at flight modes, click a mode band above a plot to zoom to it, use the
mode menu beside the Modes switch to show only some modes, or use `mode("AUTO")` in an
expression. A wildcard (`*`, `?`) in the Events &
messages filter matches whole rows, as MAVExplorer does; plain text matches anywhere.

## Keys

| Key | Does |
|---|---|
| Ctrl+K, Ctrl+Shift+P | Command palette: any action by name |
| Ctrl+O | Open logs |
| Ctrl+W | Close the log the panes show |
| Ctrl+Shift+T | Reopen the last closed log, with its series |
| Ctrl+N | New plot |
| Ctrl+0 | Fit all plots (undo zoom and pan) |
| Ctrl+, | Preferences |
| Ctrl+1 … Ctrl+7 | Workspaces, in Window menu order |
| Space | Play / pause (while the log shown is [live](live-mavlink.md): follow / stop following) |
| ← / → | Cursor to the previous / next sample of the active plot |
| Shift+← / Shift+→ | Cursor back / forward a second |
| Alt+← / Alt+→ | Cursor back / forward ten seconds (Option on macOS) |
| Home / End | Cursor to the start / end (also ⏮ / ⏭, beside ▶) |
| N | A [note](panes.md#notes) at the cursor, or across the A/B ruler |
| Esc | Clear the A/B ruler; close Help or Preferences |
| F1 | Help |
| Ctrl+Q | Quit |

On a Mac, use ⌘ for Ctrl. The Help window's **Mouse & keys** page lists the shortcuts as your
system writes them.

[Manual](README.md) · Next: [Workspaces and panes](workspaces.md).
