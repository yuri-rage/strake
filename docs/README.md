# Strake manual

How to use Strake, the ArduPilot log viewer. Press F1 in the app for a shorter version of
the same help.

1. [Getting started](getting-started.md): open a log, plot a field, move the cursor, and
   the keys.
2. [Workspaces and panes](workspaces.md): the built-in workspaces and what each is for,
   saving your own, and arranging panes.
3. [Plots](plots.md): zooming, the A/B ruler, editing series, axes, presets, time and units.
4. [Expressions](expressions.md): the syntax for series, every function, and custom series.
5. [Map, 3D view, HUD and video](map-3d-hud.md): the track, missions, fences, rally
   points, photos, terrain, the heads-up display, and a camera's video in sync with the log,
   with the log drawn over it and exported.
6. [Events, parameters and other panes](panes.md): Events & messages, the mission's
   commands, notes on a flight, Parameters (with changes in flight, and new values to save as a
   `.param` file), Rows, XY plot and Info.
7. [Tuning tools](tuning.md): Spectrum, the filter simulator and Filter Tool, PID review,
   Analytic Tune, SysID, MAGFit and Airspeed Fit.
8. [Log finder](log-finder.md): find a flight on an SD card full of logs.
9. [Exports and the command line](exports.md): KML, missions, CSV, text logs, slicing and
   anonymizing logs, and `strake-convert` / `strake-dump`.
10. [Settings and files](settings.md): preferences, what is remembered between sessions,
    MAVLink definitions, and where Strake keeps its files.
11. [Live telemetry](live-mavlink.md): plot telemetry from SITL or a vehicle on the bench
    as it arrives, over UDP, TCP, WebSocket or a serial port, and download the vehicle's
    parameters and logs.

For building Strake from source and working on it, see [Development](development.md). For
the tools Strake builds on, see [Credits](../README.md#credits).

The pictures show Strake with its default settings. Their maps show ArduPilot SITL flights.
