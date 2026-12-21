# ![strake](docs/icon-36.png) strake

**strake** /streɪk/ *noun*
1. *(shipbuilding)* a continuous line of planks or plates running the length of a hull.
2. *(aeronautics)* an aerodynamic surface along a fuselage or nacelle that smooths the airflow and steadies the aircraft.
3. *(software)* a fast, cross-platform ArduPilot log viewer written in Rust. Reads DataFlash `.bin`, text `.log` and MAVLink `.tlog` files.

![Strake main window showing flight plot, map with mission and fence overlays, events timeline, and fields browser](docs/img/screenshot.png)

> [!NOTE]
> Strake is under rapid, AI-agent-driven development: features may change without warning. Code is
> written, reviewed and tested mainly by LLM agents under human direction. Analysis formulas are
> checked against ArduPilot's firmware source and WebTools, conversions are round-trip tested on
> real logs, and the GUI is checked by hand. Please [report issues on GitHub](https://github.com/yuri-rage/strake/issues).

> [!WARNING]
> Tuning tools show and measure; they don't replace judgment. Check any parameter change against
> ArduPilot's documentation and test carefully before flying it.

**Privacy:** Strake has no telemetry and sends nothing about you or your logs to its developers.
It does fetch map and terrain tiles, check GitHub for updates at startup (this can be turned off),
and, only when asked, download parameter descriptions from ArduPilot. See
[Network use](docs/settings.md#network-use).

## Install

Download a prebuilt package from [GitHub Releases](https://github.com/yuri-rage/strake/releases):

- **Linux:** Download the `.AppImage`, mark it executable (`chmod +x Strake-x86_64.AppImage`), and run it. To add a launcher entry and icon to your desktop menu, run `./Strake-x86_64.AppImage --install-desktop`. On Debian or Ubuntu (22.04 or later), install the `.deb` instead (`sudo apt install ./strake_*_amd64.deb`): it adds the launcher entry and icon, and `apt` uninstalls it cleanly. A plain `.tar.gz` archive is also provided.
- **macOS:** Open the `.dmg` and drag `Strake.app` into `Applications`. Because builds are not notarized yet, Gatekeeper will block the first launch: run `xattr -cr /Applications/Strake.app` in Terminal, or try opening it once and then click **Open Anyway** in **System Settings → Privacy & Security**.
- **Windows:** Run the `-setup.exe` installer (adds a Start Menu shortcut and `.bin`/`.log`/`.tlog` file associations), or unpack the portable `.zip`. Because builds are unsigned, SmartScreen will display *"Windows protected your PC"*: click **More info** → **Run anyway**.

Then open a log: File → Open, drop files on the window, or `strake flight.bin`. Press F1 in
the app for help. To build from source instead, see [Development](docs/development.md).

## Documentation

The [manual](docs/README.md) covers every feature, with pictures:
[getting started](docs/getting-started.md), [plots](docs/plots.md),
[expressions](docs/expressions.md), [map, 3D view and HUD](docs/map-3d-hud.md),
[events, parameters and other panes](docs/panes.md), [tuning tools](docs/tuning.md),
[log finder](docs/log-finder.md), [exports and the command line](docs/exports.md), and
[settings and files](docs/settings.md).

## Features

- **Plots** with linked time axes, a shared cursor, flight-mode bands, event and parameter-change
  markers, an A/B ruler, and smooth drawing of millions of points. [More](docs/plots.md)
- **Expressions** in MAVExplorer syntax (`ATT.DesRoll - ATT.Roll`, `diff`, `lowpass`, `where`, …),
  MAVExplorer graph presets, and named values for discrete fields such as `GPS.Status`.
  [More](docs/expressions.md)
- **Map** with the track colored by mode or any expression, each GPS receiver's own positions,
  camera photos, and every version of the missions, fences and rally points in the log.
  [More](docs/map-3d-hud.md)
- **3D view** over real terrain and satellite imagery, and a **HUD** that shows the vehicle's
  state at the cursor. Press Space to play the log. [More](docs/map-3d-hud.md#3d-view)
- **Tuning tools** modeled on ArduPilot's WebTools: Spectrum with a gyro filter simulator for the
  harmonic notch, PID review of step responses, and MAGFit compass calibration.
  [More](docs/tuning.md)

![Strake Filter tuning workspace showing pre-filter batch gyro plot and Spectrum pane with live gyro filter simulation in dB and RPM](docs/img/screenshot2.png)

- **Events & messages, Parameters, Rows, XY plot and Info:** one timeline of everything that
  happened, parameters at the cursor and their changes, raw rows filtered by a condition, and
  health checks that hint at where to look. [More](docs/panes.md)
- **Log finder** lists a folder or SD card of logs with health, date, vehicle and modes, to find
  a flight without opening each file. [More](docs/log-finder.md)
- **Workspaces** arrange the window for a job, and your own can be saved. Panes dock anywhere or
  pop out into their own windows. [More](docs/getting-started.md#workspaces-and-panes)
- **Exports:** KML/KMZ, `.waypoints`, CSV, exact text copies of `.bin` logs, slices of a log for
  sharing one incident, and anonymized logs, from the app or the command line (`strake-convert`,
  `strake-dump`). [More](docs/exports.md)
- **Multiple logs** side by side, **themes** (dark, light, or follow the system), and **units**
  for the HUD, Info and labels.

![Strake HUD and 3D view panes side by side over real satellite terrain with flight track curtain and attitude model](docs/img/screenshot3.png)

## License

- **Strake app** (`crates/strake`): [GPL-3.0-or-later](LICENSE-GPL).
- **Libraries** (`logcore`, `dataflash`, `tlog`, `expr`): your choice of [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE). They can be reused in other tools, open or closed.
- **Bundled MAVLink definitions** (`crates/tlog/mavlink/*.xml`): LGPL-3, from the MAVLink project. See [their notice](crates/tlog/mavlink/README.md).
- **Bundled log field names, descriptions, and motor layouts** (`crates/strake/data/log_enums.xml`, `log_docs.tsv`, `motor_layouts.json`): generated from ArduPilot's source (GPL-3.0).
- **Bundled geomagnetic model** (`crates/strake/assets/WMM2025.COF`): NOAA World Magnetic Model 2025 (public domain).

**Contributions** are licensed like the code they change: MIT or Apache-2.0 for the library crates, GPL-3.0-or-later for the app, unless you say otherwise when you submit them.
