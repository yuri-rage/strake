# Getting started

Strake opens ArduPilot logs: DataFlash `.bin` files and text `.log` files from the vehicle's
SD card, and `.tlog` telemetry logs recorded by a ground station.

![Strake's Review workspace: a roll plot with flight-mode bands, the map with the mission,
fence and rally points, Events & messages, and the Fields list](img/review.png)

## 1. Open a log

Use File → Open (Ctrl+O, ⌘O on a Mac), drop files on the window, or name them on the command
line (`strake flight.bin`). Several logs can be open at once. The **Log** menu in the menu
bar picks the one the panes show, and plots can mix series from all of them.

Ctrl+W closes the log the panes show, and Ctrl+Shift+T reopens the one you closed last, with
its series.

## 2. Plot something

The **Fields** pane on the right lists every message in the log. Expand a message and click
a field to add it to the active plot; click it again to take it off. You can also drag a
field onto any plot. The active plot, marked ● in its tab, is the one you last clicked in.

Point at a message or field to read what it holds in the strip under the list. Fields that
the active plot shows are marked with a dot in their series' color.

**+ Add series** takes an expression such as `ATT.DesRoll - ATT.Roll` (see
[Expressions](expressions.md)), and **Presets** has ready-made graphs for common jobs.

## 3. Place the cursor

Click a plot, the map track, or a row in Events & messages. Every pane follows the cursor:

- the map and 3D view show the vehicle there,
- Parameters shows the values in effect there,
- Events & messages scrolls to it.

Press Space, or ▶ at the top right, to play the log: the cursor moves at the chosen speed
(¼× to 50×), and the plots page along.

## 4. Look around

![Events & messages: text messages, events, mode changes and parameter changes in one
timeline, with the row at the cursor highlighted](img/events.png)

- **Events & messages** lists text messages, events, errors, mode changes and parameter
  changes in one timeline.
- **Info** summarizes the log: vehicle, firmware, flight statistics, health checks and the
  hardware. See [Events, parameters and other panes](panes.md).
- Every pane with a **?** button opens its help page.

## Workspaces and panes

A workspace arranges the window for a job. Choose one from the **Window** menu, or press
Ctrl+1 to Ctrl+5:

| Workspace | Panes |
|---|---|
| Review (default) | Plots, Map / 3D view, Fields, and Events & messages / Parameters / Info |
| Filter tuning | Plots above a tall Spectrum pane, with Parameters, Info and Fields |
| PID tuning | Plots above a tall PID review pane, with Parameters, Info and Fields |
| Compass / MAGFit | Plots above a tall MAGFit pane beside Map, Parameters, Info and Fields |
| Triage | Log finder beside Info, Events & messages and Plots |

Panes you opened yourself stay open when you switch workspaces.

- **Window → Panes** and **Window → Plots** open and close panes and plots one at a time.
  Ctrl+N adds a plot.
- **Drag a tab** onto another pane to dock it there.
- **Right-click a tab** for:
  - **Pop out**: the pane gets its own window, which can go on another screen. Closing that
    window docks the pane again.
  - **Move to edge**: dock it along an outer edge of the main window.
  - **Float in this window**.
- **Window → Save workspace…** keeps your own arrangement under a name, listed in the
  Window menu from then on. It can also keep each plot's series, which are then read from
  whichever log is open, as presets are.

## Keys

| Key | Does |
|---|---|
| Ctrl+O | Open logs |
| Ctrl+W | Close the log the panes show |
| Ctrl+Shift+T | Reopen the log closed last, with its series |
| Ctrl+N | New plot |
| Ctrl+0 | Fit all plots (undo zoom and pan) |
| Ctrl+, | Preferences |
| Ctrl+1 … Ctrl+5 | Workspaces, in Window menu order |
| Space | Play / pause |
| Esc | Clear the A/B ruler; close Help or Preferences |
| F1 | Help |
| Ctrl+Q | Quit |

On a Mac, use ⌘ for Ctrl. The Help window's **Mouse & keys** page lists the shortcuts as your
system writes them.

Next: [Plots](plots.md).
