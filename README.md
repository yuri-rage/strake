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

Then open a log: **File → Open**, drop files on the window, or run `strake flight.bin`.
See [Getting started](docs/getting-started.md) for the first steps, or
[Development](docs/development.md) to build from source.

## Features

**Review a flight**

- **[Plots](docs/plots.md):** linked time axes, a shared cursor, flight-mode bands, an A/B ruler,
  and smooth drawing of millions of points. Give series value axes of their own, and scale or
  shift each one alone. A filter keeps only the flight modes or conditions you pick.
- **[Expressions](docs/expressions.md):** MAVExplorer syntax (`ATT.DesRoll - ATT.Roll`,
  `lowpass`, `{condition}`), saved as custom series to use in any log. MAVExplorer's own graphs
  are built in.
- **[Map, 3D view and HUD](docs/map-3d-hud.md):** the track over satellite imagery and real
  terrain, with missions, fences, rally points, photos and a vertical profile. Play the log
  forward or backward.
- **[Video](docs/map-3d-hud.md#video):** the flight's camera in step with the log, and export
  with an overlay of widgets you place.
- **[Events, mission, parameters, Rows, XY plot and Info](docs/panes.md):** what happened and
  when, the mission's commands, parameters and their changes, raw data, and health checks that
  hint at where to look. Note new parameter values as you go, and save them as a `.param` file.
- **[Notes](docs/panes.md#notes):** mark a moment or a stretch of a flight, with links to plots
  and views. They can travel with a copy of the log.
- **[Multiple logs](docs/plots.md#comparing-logs):** side by side and lined up in time, with
  their parameters and tuning compared.

**Tune a vehicle**

[Tuning tools](docs/tuning.md) modeled on ArduPilot's WebTools:

- **Spectrum:** gyro noise by frequency, over time, or against motor speed (Campbell), with a
  filter simulator for the harmonic notch.
- **Filter Tool:** Bode plots of the filters and rate controllers from parameters, with or
  without a log.
- **PID review:** step responses.
- **Analytic Tune:** loop predictions for Copter, QuadPlane and fixed-wing Plane.
- **SysID:** frequency responses, with built-in or custom transfer-function fits.
- **MAGFit** and **Airspeed Fit:** compass calibration and `ARSPD_RATIO`.

![Strake Tuning / Analysis workspace showing pre-filter batch gyro plot and Spectrum pane with live gyro filter simulation in dB and RPM](docs/img/screenshot2.png)

**Find, record and share logs**

- **[Log finder](docs/log-finder.md):** lists a folder or SD card of logs by health, date,
  vehicle and modes.
- **[Live telemetry](docs/live-mavlink.md):** plot and record from SITL or a vehicle on the bench,
  over UDP, TCP, WebSocket or a serial port, and download the vehicle's logs and parameters.
- **[Exports](docs/exports.md):** slices, anonymized `.bin` logs, text logs, KML/KMZ, waypoints,
  parameters, MATLAB, CSV and plot screenshots.
- **[Command line](docs/exports.md#strake-convert):** `strake-convert` and `strake-dump`, for
  scripts and batch work.

**Work your way**

- **[Workspaces](docs/workspaces.md)** arrange the window for a job, and you can save your own.
  Panes dock anywhere or pop out into their own windows.
- **[Command palette](docs/getting-started.md#command-palette)** (Ctrl+K): every action by name.
- **[Themes and units](docs/settings.md):** dark, light or follow the system, in six color families.

![Strake HUD and 3D view panes side by side over real satellite terrain with flight track curtain and attitude model](docs/img/screenshot3.png)

## Documentation

- The [manual](docs/README.md) covers every feature, with pictures. Press F1 in the app for a
  shorter version.
- [Development](docs/development.md) covers building from source, tests and screenshots.
- The [roadmap](ROADMAP.md) lists current focus, items under consideration, and non-goals.

## Credits

Many of Strake's features do jobs that other ArduPilot tools did first, and follow their
ideas and methods. Strake doesn't claim them as new.

- **[ArduPilot WebTools](https://firmware.ardupilot.org/Tools/WebTools/)**
  ([source](https://github.com/ArduPilot/WebTools), GPL-3.0), by Peter Hall and other
  ArduPilot developers:
  - **Filter Review**: Spectrum, its gyro filter simulator and its Campbell view;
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
