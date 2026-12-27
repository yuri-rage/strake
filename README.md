# ![strake](docs/img/icon-36.png) strake

**strake** /streɪk/ *noun*
1. *(shipbuilding)* a continuous line of planks or plates running the length of a hull.
2. *(aeronautics)* an aerodynamic surface along a fuselage or nacelle that smooths the airflow and steadies the aircraft.
3. *(software)* a fast, cross-platform ArduPilot log viewer written in Rust. Reads DataFlash `.bin`, text `.log` and MAVLink `.tlog` files, and CSV tables to plot beside them.

![Strake main window showing flight plot, map with mission and fence overlays, events timeline, and fields browser](docs/img/screenshot.png)

> [!NOTE]
> Strake is under rapid, AI-agent-driven development: features may change without warning. Code is
> written, reviewed and tested mainly by LLM agents under human direction. Analysis formulas are
> checked against ArduPilot's firmware source and WebTools, conversions are round-trip tested on
> real logs, and the GUI is checked by hand. Please [report issues on GitHub](https://github.com/yuri-rage/strake/issues).

> [!WARNING]
> Tuning tools show and measure; they don't replace judgment. Check any parameter change against
> ArduPilot's documentation and test carefully before flying.

**Privacy:** Strake has no telemetry and sends nothing about you or your logs to its developers.
It does fetch map and terrain tiles, check GitHub for updates at startup (this can be turned off),
and, only when asked, download parameter descriptions from ArduPilot. See
[Network use](docs/settings.md#network-use).

## Install

Download a prebuilt package from [GitHub Releases](https://github.com/yuri-rage/strake/releases):

- **Linux:** Download the `.AppImage`, mark it executable (`chmod +x Strake-x86_64.AppImage`), and run it. `./Strake-x86_64.AppImage --install-desktop` adds a launcher entry and icon.
  - On Debian/Ubuntu 22.04+, run `sudo apt install ./strake_*_amd64.deb` instead, for desktop integration and clean removal.
  - A plain `.tar.gz` archive is also provided.
- **macOS:** Open the `.dmg` and drag `Strake.app` into `Applications`. Because builds are not notarized yet, Gatekeeper will block the first launch: run `xattr -cr /Applications/Strake.app` in Terminal, or try opening it once and then click **Open Anyway** in **System Settings → Privacy & Security**.
- **Windows:** Run the `-setup.exe` installer (adds a Start Menu shortcut, `.bin`/`.log`/`.tlog` file associations, and Strake under "Open with" for `.csv`/`.tsv`), or unpack the portable `.zip`. Because builds are unsigned, SmartScreen will display *"Windows protected your PC"*: click **More info** → **Run anyway**.

Then open a log: **File → Open**, drop files on the window, or `strake flight.bin`. Press F1 in
the app for help, or read the [manual](docs/README.md). To build from source instead, see [Development](docs/development.md).

## Features

- **Plots** with linked time axes, a shared cursor, flight-mode bands (click one to zoom to it),
  event and parameter-change markers, an A/B ruler, and smooth drawing of millions of points.
  A **filter** keeps only the flight modes you pick, or the time a condition such as
  `GPS.Status >= 3` holds, across the plots, their summaries and the tools.
  [More](docs/plots.md)
- **Expressions** in MAVExplorer syntax (`ATT.DesRoll - ATT.Roll`, `diff`, `lowpass`,
  `expected_mag`, `{condition}`, …), and named values for discrete fields such as
  `GPS.Status`. Save an expression as a **custom series** to use by name in any log.
  MAVExplorer's own graphs are built in, and your graph files can be imported.
  [More](docs/expressions.md)
- **Map** with the track colored by mode or any expression, each GPS receiver's own positions,
  camera photos, and every version of the missions, fences and rally points in the log.
  [More](docs/map-3d-hud.md)
- **3D view** over real terrain and satellite imagery, and a **HUD** that shows the vehicle's
  state at the cursor, with the pilot's RC sticks under it if you choose. Press Space to play
  the log, or Shift+Space to play it backward. [More](docs/map-3d-hud.md#3d-view)
- **Video** from the flight's camera in step with the log, with its sound, an overlay of
  widgets you place (HUD, map, RC sticks, values, time, battery), and export of the video
  with the overlay. [More](docs/map-3d-hud.md#video)
- **Notes** on a moment or a stretch of a flight, with links that plot what they name, saved
  views, pins on the map, and playback that pauses at each; they travel with slices and
  copies of the log. [More](docs/panes.md#notes)
- **Tuning tools** modeled on ArduPilot's WebTools, in the Tools menu: Spectrum with a gyro
  filter simulator for the harmonic notch, and the filters' and rate controllers' Bode plots
  from parameters, with or without a log (Filter Tool); PID review of step responses;
  Analytic Tune and SysID frequency responses, best from a system identification flight;
  MAGFit compass calibration; and Airspeed Fit for `ARSPD_RATIO`. [More](docs/tuning.md)

![Strake Tuning / Analysis workspace showing pre-filter batch gyro plot and Spectrum pane with live gyro filter simulation in dB and RPM](docs/img/screenshot2.png)

- **Events & messages, Parameters, Rows, XY plot and Info:** one timeline of everything that
  happened, parameters at the cursor and their changes, raw rows filtered by a condition, and
  Info's health checks that hint at where to look, with decoded watchdog faults, system
  details, DroneCAN nodes, the files the vehicle logged, and a thrust curve.
  [More](docs/panes.md)
- **Live telemetry** from SITL or a vehicle on the bench, over UDP, TCP or a serial port, saved
  to a `.tlog` as it arrives. Download the vehicle's logs from its SD card over MAVLink FTP,
  or from a flash chip by LOG_REQUEST, by hand or on connecting; a stopped download picks up
  where it left off. [More](docs/live-mavlink.md)
- **Log finder** lists a folder or SD card of logs with health, date, vehicle and modes, to find
  a flight without opening each file. [More](docs/log-finder.md)
- **Command palette** (Ctrl+K): every action by name, MAVExplorer's commands, and exact
  times (`cursor 754.2`, `measure 120 +500ms`). [More](docs/getting-started.md#command-palette)
- **Workspaces** arrange the window for a job (review, tuning and analysis,
  triage, a 2×2 grid of plots, video review), and your own can be saved. Panes dock anywhere
  or pop out into their own windows.
  [More](docs/workspaces.md)
- **Exports and sharing:**
  - slices of a log for sharing one incident (`.bin` or `.tlog`, by the plots' time range, or
    on the command line where a condition holds), keeping the parameters, plans and the
    state at the start;
  - anonymized `.bin` logs, with positions moved but the flight's shape kept, also in the same
    step as a slice;
  - lossless `.bin` ↔ text `.log` round trips;
  - KML/KMZ for Google Earth, with modes, plans, photos and events;
  - `.waypoints` files for any mission, fence or rally version in the log;
  - `.param` files (all, non-default, at the cursor, or suggested by the tuning tools), and
    minimal parameters to set up another airframe like this one;
  - MATLAB `.mat` files, in Mission Planner's layout;
  - the files the vehicle wrote into the log (`FILE`: system files, Lua scripts);
  - CSV of plot series or raw messages;
  - plot screenshots to the clipboard or PNG.

  [More](docs/exports.md)
- **Command line:** `strake-convert` slices, anonymizes and converts logs and writes KML and
  `.waypoints` without opening a window; `strake-dump` prints a log's summary or a message as
  CSV, for scripts and batch work. [More](docs/exports.md#strake-convert)
- **Multiple logs** side by side, lined up in time, with their parameters and tuning
  compared. [More](docs/plots.md#comparing-logs)
- **Themes**: dark, light, or follow the system, in six color families (Catppuccin, GitHub,
  Gruvbox, Nord, Dracula, One Dark); and **units** for the HUD, Info and labels.
  [More](docs/settings.md)

![Strake HUD and 3D view panes side by side over real satellite terrain with flight track curtain and attitude model](docs/img/screenshot3.png)

## Documentation

The [manual](docs/README.md) covers every feature, with pictures:

- [Getting started](docs/getting-started.md)
- [Workspaces and panes](docs/workspaces.md)
- [Plots](docs/plots.md)
- [Expressions](docs/expressions.md)
- [Map, 3D view, HUD and video](docs/map-3d-hud.md)
- [Events, parameters and other panes](docs/panes.md)
- [Tuning tools](docs/tuning.md)
- [Log finder](docs/log-finder.md)
- [Exports and the command line](docs/exports.md)
- [Settings and files](docs/settings.md)
- [Live telemetry](docs/live-mavlink.md)

See [ROADMAP.md](ROADMAP.md) for current focus, items under consideration, and non-goals.

## Credits

Many of Strake's features do jobs that other ArduPilot tools did first, and follow their
ideas and methods. Strake doesn't claim them as new.

- **[ArduPilot WebTools](https://firmware.ardupilot.org/Tools/WebTools/)**
  ([source](https://github.com/ArduPilot/WebTools), GPL-3.0), by Peter Hall and other
  ArduPilot developers:
  - **Filter Review**: Spectrum and its gyro filter simulator;
  - **Filter Tool**: Spectrum's Bode and Rate PID views from parameters;
  - **PID Review**: PID review's step-response estimate and its measures;
  - **Analytic Tune**: Analytic Tune's plant estimate and loop predictions;
  - **SysID**: SysID's frequency response and transfer-function fit;
  - **MAGFit**: MAGFit, including its fits, motor compensation and orientation check;
  - **AirspeedFit**: Airspeed Fit's wind-triangle fit;
  - **Video Overlay**: the video overlay and its export;
  - **Log Finder**: Log finder;
  - **Hardware Report**: Info's hardware summary;
  - **Stream Stats**: Info's message rates and bandwidth.
- **[MAVExplorer](https://ardupilot.org/dev/docs/using-mavexplorer-for-log-analysis.html)**
  (part of [MAVProxy](https://github.com/ArduPilot/MAVProxy)): the expression syntax, its
  commands in the command palette, and its graphs (bundled).
- **[Mission Planner](https://ardupilot.org/planner/)**, the
  **[UAV Log Viewer](https://plot.ardupilot.org)** and
  **[PlotJuggler](https://www.plotjuggler.io)**: log review, playback and plotting ideas.
- **ArduPilot's firmware source**: the filters, the parameters and log metadata, and the
  motor layouts that the tools check against.

## License

- **Strake app** (`crates/strake`): [GPL-3.0-or-later](LICENSE-GPL).
- **Libraries** (`logcore`, `dataflash`, `tlog`, `csvlog`, `expr`): your choice of [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE). They can be reused in other tools, open or closed.
- **Bundled MAVLink definitions** (`crates/tlog/mavlink/*.xml`): LGPL-3, from the MAVLink project. See [their notice](crates/tlog/mavlink/README.md).
- **Bundled MAVExplorer graphs** (`crates/strake/data/mavexplorer/*.xml`): GPL-3.0, from MAVProxy. See [their notice](crates/strake/data/mavexplorer/README.md).
- **Bundled Video Overlay widgets** (`crates/strake/data/webtools/*.json`): GPL-3.0, from ArduPilot's WebTools. See [their notice](crates/strake/data/webtools/README.md).
- **Bundled log field names, descriptions, and motor layouts** (`crates/strake/data/log_enums.xml`, `log_docs.tsv`, `motor_layouts.json`): generated from ArduPilot's source (GPL-3.0).
- **Third-party crates** are used under their own licenses; most are MIT or Apache-2.0. `serialport` (serial links) is [MPL-2.0](https://www.mozilla.org/MPL/2.0/): its source is unchanged, from [crates.io](https://crates.io/crates/serialport).
- **Bundled geomagnetic model** (`crates/expr/assets/WMM2025.COF`): NOAA World Magnetic Model 2025 (public domain).

**Contributions** are licensed like the code they change: MIT or Apache-2.0 for the library crates, GPL-3.0-or-later for the app, unless you say otherwise when you submit them.
