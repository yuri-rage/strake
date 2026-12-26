# Workspaces and panes

A workspace arranges the window for one job: reviewing a flight, tuning filters or gains,
calibrating a compass, sorting through a card of logs, comparing many plots, or watching a
flight's video. Pick one from the **Window** menu
or with Ctrl+1 to Ctrl+7 (⌘ on a Mac). Hover a workspace in the menu to see what it opens.

Switching workspaces keeps your plots and their series. Panes you opened yourself stay
open too, each in its usual place. **Window → Reset layout** restores the standard
arrangement and keeps the open plots.

## The built-in workspaces

### Review (Ctrl+1)

**For:** looking over a flight. It's the default, pictured at the top of
[Getting started](getting-started.md).

Plots on the left, with the Map, 3D view and HUD beside them (as tabs), Fields on the right,
and Events & messages, Parameters and Info below. Start here: plot what you're curious about, click
through the timeline, and follow the cursor on the map.

### Filter tuning (Ctrl+2)

![The Filter tuning workspace](img/screenshot2.png)

**For:** setting the harmonic notch and gyro low-pass.

Plots above a tall Spectrum pane, with Parameters, Info and Fields. Use
**Presets → Notch tuning** to plot each IMU's gyro before and after filtering. See
[Spectrum and the filter simulator](tuning.md#spectrum-and-the-filter-simulator).

### PID tuning (Ctrl+3)

![The PID tuning workspace](img/pid.png)

**For:** checking rate controller gains, after the filters are set.

Plots above a tall PID review pane, with Parameters, Info and Fields. See
[PID review](tuning.md#pid-review).

### Compass / MAGFit (Ctrl+4)

![The Compass / MAGFit workspace](img/magfit.png)

**For:** calibrating a compass from a flight.

Plots above a tall MAGFit pane, with the Map (to see the headings flown), Parameters, Info
and Fields. See [MAGFit](tuning.md#magfit).

### Triage (Ctrl+5)

![The Triage workspace](img/finder.png)

**For:** finding the flight worth looking at, from a folder or SD card of logs.

Log finder beside Info, Events & messages and a plot. Click a log in the list to open it,
and its summary, health checks and timeline are right there. See
[Log finder](log-finder.md).

### Plots (2×2) (Ctrl+6)

**For:** comparing several things at once, as PlotJuggler's grids do.

Four plots in a grid, with Fields on the right. Plots you already have fill the cells in
order; empty ones are added up to four, and any beyond the fourth share the last cell as
tabs. Every plot keeps the same time range, so the cursor and zoom line up across the grid.

### Video review (Ctrl+7)

**For:** watching a flight's camera recording beside its log.

The Video pane above the plots, with the Map, 3D view and HUD beside it, and Fields. Open a
video with **File → Open video…** or drop it on the window. See [Video](map-3d-hud.md#video).

## Your own workspaces

![The Save workspace dialog](img/save-workspace.png)

Arrange the window as you like it, then choose **Window → Save workspace…** and give it a
name. It's listed in the Window menu from then on, under the built-in ones.

- **Include each plot's series** saves what each plot shows too. When you open the
  workspace later, its plots fill with those series from whichever log is open then, as
  presets do. Series on the right axis stay there; other axes are regrouped. If the
  workspace has an XY plot, its X and Y expressions are saved too. The
  [custom series](expressions.md#custom-series) they use are saved with them. Opening the
  workspace adds any you don't have. If a name is already taken, or the workspace's
  version would form a loop with one of yours, your own is kept.
- Without series, only the arrangement is saved. When you open the workspace, the plots
  you have open move into its slots and keep what they show; any slots left over get empty
  plots.
- Saving under a name that's already taken replaces that workspace.
- **Window → Delete saved workspace** removes one. **Undo deleting …**, below it, brings the last
  one back until you quit.

Saved workspaces are kept in `workspaces.ron` in Strake's config folder (see
[Settings and files](settings.md#where-strake-keeps-its-files)), so they last across
sessions and updates.

## Arranging panes

- **Window → Panes** and **Window → Plots** open and close panes and plots one at a time.
  Ctrl+N adds a plot. A closed plot keeps its series, so **Window → Plots** can bring it back.
- Click a tab's **×** to close it. The **×** appears on the active tab and on any tab you
  point at.
- **Drag a tab** onto another pane to dock it there, or onto a pane's edge to split it.
- **Right-click a tab** for:
  - **Pop out:** the pane gets its own window, which can go on another screen. Closing that
    window docks the pane again.
  - **Move to edge:** dock it along an outer edge of the main window, beside all the other
    panes.
  - **Float in this window**.
- Panes with a **?** button open their page in the Help window.

The layout is remembered between sessions.

[Manual](README.md) · Next: [Plots](plots.md).
