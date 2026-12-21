# ![strake](docs/icon-36.png) strake

**strake** /streɪk/ *noun*
1. *(shipbuilding)* a continuous line of planks or plates running the length of a hull.
2. *(aeronautics)* an aerodynamic surface along a fuselage or nacelle that smooths the airflow and steadies the aircraft.
3. *(software)* a fast, cross-platform ArduPilot log viewer written in Rust. Reads DataFlash `.bin`, text `.log` and MAVLink `.tlog` files.

![Strake main window showing flight plot, map with mission and fence overlays, events timeline, and fields browser](docs/screenshot.png)

> [!NOTE]
> Strake is under rapid, AI-agent-driven development: features may change without warning. Code is
> written, reviewed and tested mainly by LLM agents under human direction. Analysis formulas are
> checked against ArduPilot's firmware source and WebTools, conversions are round-trip tested on
> real logs, and the GUI is checked by hand. Please [report issues on GitHub](https://github.com/yuri-rage/strake/issues).

> [!WARNING]
> Tuning tools show and measure; they don't replace judgment. Check any parameter change against
> ArduPilot's documentation and test carefully before flying it.

**Privacy:** Strake has no telemetry and sends nothing about you or your logs to its developers.
It does contact third parties: map and terrain tiles (OpenStreetMap, OpenTopoMap, Esri, AWS,
terrain.ardupilot.org), which reveal the area being viewed; a startup check for app and MAVLink
definition updates on GitHub (can be turned off in Preferences); and, only when asked, ArduPilot's
autotest server for parameter descriptions and log value names.

## Install

Download a prebuilt package from [GitHub Releases](https://github.com/yuri-rage/strake/releases):

- **Linux:** Download the `.AppImage`, mark it executable (`chmod +x Strake-x86_64.AppImage`), and run it. To add a launcher entry and icon to your desktop menu, run `./Strake-x86_64.AppImage --install-desktop`. On Debian or Ubuntu (22.04 or later), install the `.deb` instead (`sudo apt install ./strake_*_amd64.deb`): it adds the launcher entry and icon, and `apt` removes it again. A plain `.tar.gz` archive is also provided.
- **macOS:** Open the `.dmg` and drag `Strake.app` into `Applications`. Because builds are not notarized yet, Gatekeeper will block the first launch: run `xattr -cr /Applications/Strake.app` in Terminal, or try opening it once and then click **Open Anyway** in **System Settings → Privacy & Security**.
- **Windows:** Run the `-setup.exe` installer (adds a Start Menu shortcut and `.bin`/`.log`/`.tlog` file associations), or unpack the portable `.zip`. Because builds are unsigned, SmartScreen will display *"Windows protected your PC"*: click **More info** → **Run anyway**.

## Run

```sh
cargo run --release -p strake --bin strake path/to/log.bin [more logs…]
```

`strake --help` lists the options. Crashes, and a window that could not be opened, are written to `crash.log` in the data folder (`~/.local/share/strake` on Linux, `~/Library/Application Support/org.ardupilot-tools.strake` on macOS, `%APPDATA%\ardupilot-tools\strake\data` on Windows).

### Building

Rust (stable, via [rustup](https://rustup.rs)) on every platform, and a C compiler: the TLS library behind the map tiles (aws-lc) is built from C. If its build asks for CMake, install that too.

- **Linux:** the compiler and the development packages for X11 or Wayland and fontconfig. On Debian/Ubuntu: `sudo apt install build-essential cmake pkg-config libx11-dev libxcursor-dev libxrandr-dev libxi-dev libxkbcommon-dev libwayland-dev libfontconfig1-dev`.
- **macOS:** the Xcode command line tools (`xcode-select --install`).
- **Windows:** Visual Studio Build Tools with the "Desktop development with C++" workload.

The window is drawn with the GPU (Vulkan, Metal or DirectX 12) and falls back to OpenGL where that isn't available, such as in virtual machines.

**Nix:** `nix develop` gives a shell with everything (runtime libraries included), and `nix build` puts `strake`, `strake-convert` and `strake-dump` in `result/bin`; they run outside the dev shell.

## Features

- **Plots:** linked time axes across all plots, with a shared cursor and value readout.
  - Wheel zooms time, shift+wheel zooms values, horizontal trackpad scroll pans, right-drag box-zooms.
  - Flight-mode bands, event/error markers, text message markers and parameter-change badges (hover for the changes), each turned on or off under the plot.
  - New plots start empty: click or drag fields into them.
  - **Fit** (per plot), **Fit all** under the plot (Ctrl+0, ⌘0 on a Mac), or double-click undoes zoom and pan.
  - Right axis via `:2`.
  - **A/B ruler:** Shift+click marks A, then B, on every plot; a table under each plot gives every series' values at A and B, the change and its rate, and min / max / mean between them. Esc clears it.
  - **Time** (under the plots): time since boot or since the log's first row, or wall-clock time in UTC or this computer's time zone (with daylight saving time as it was then), from the log's GPS time. For lining a log up with video or ground-station records.
  - Min/max decimation keeps millions of points smooth.
  - **Screenshot** (under the plot) copies the plot and its legend to the clipboard and saves it as a PNG; File → Export → Plot data saves the active plot's series as CSV.
- **Workspaces:** Window → Review, Filter tuning, PID tuning, Compass / MAGFit or Triage (Ctrl+1 to Ctrl+5) arranges the panes for a job; panes you have open stay open. Window → Panes and Window → Plots open and close them one by one. **Window → Save workspace…** keeps your own arrangement under a name, listed in the Window menu from then on, optionally with each plot's series: those come back from whichever log is open, as presets do. Without them, the plots open at the time fill the saved arrangement.
- **Panes:** drag a tab onto another pane to dock it there. Right-click a tab for **Pop out** (the pane gets its own window, which can go anywhere, another screen too; closing that window docks the pane again), **Move to edge** (dock it along an outer edge of the main window, beside all the other panes) or **Float in this window**.
- **Spectrum:** Window → Panes → Spectrum shows the frequency content of the active plot's series over the time range in view, for vibration and filter tuning.
  - Amplitude or dB, linear or log frequency, in Hz or RPM; segment length from 128 to 8192 samples, averaged (Welch).
  - Bursts of samples (IMU batch logging) are analyzed one at a time, never across the gaps between them.
  - Hold range keeps the time range while the plots move on; PNG… saves the spectrum as an image.
  - **Compare with** (Auto gyro) overlays another open log's gyro; PID review's Compare with adds another log's segments, for before/after a retune.

![Strake Filter tuning workspace showing pre-filter batch gyro plot and Spectrum pane with live gyro filter simulation in dB and RPM](docs/screenshot2.png)

- **Expressions (MAVExplorer syntax):** `ATT.DesRoll - ATT.Roll`, `sqrt(VIBE.VibeX**2+VIBE.VibeY**2)`, `GPS[1].Spd`.
  - Functions: `diff`, `delta`, `integrate`, `lowpass`, `mavg`, `where` (a gap outside a condition, as MAVExplorer's `set condition`), `wrap_180`, `degrees`, `atan2`, unit conversions `feet`, `knots`, `kmh` (MAVExplorer's) and `mph`, `fahrenheit`, …
- **Remembered between sessions:** the layout, theme, Time setting, units, map imagery, terrain, HUD look, plot markers, and each pane's display options (Events & messages' kinds, which then say how many entries they hide; view modes such as Spectrum's dB or log frequency; map Follow, 3D curtain and scale; the Log finder's order; Auto Y for new plots), and the folders the Open and Save dialogs last used. Not kept: filters that would hide most of a pane later (Parameters' Non-default / Changed in log, the Log finder's Armed only / Health issues), playback speed, and what belongs to a log: plots' series and zoom, expressions, a compass or flight-mode choice, held time ranges, the 3D camera. A saved workspace (Window → Save workspace…) keeps an arrangement, and plots' series if asked.
- **Units:** Preferences → Appearance → Units sets the HUD, Info, map and 3D labels and Log finder to meters or feet (with km, mi or nm for long distances) and m/s, km/h, kt or mph (presets: Metric; Imperial in ft, mi and mph; Aviation in ft, nm and kt). Log fields stay as logged in plots, Rows and exports, so analysis and expressions keep ArduPilot's units; a field's right-click menu converts it (`feet(GPS.Alt)`, shown in ft).
- **Editing series:** click a series above a plot to edit its expression, with autocomplete for messages, fields and functions. Right-click it for one-click transforms (derivative, low-pass, moving average, scale & offset, …), to combine it with another series, or to undo.
- **Named values:** discrete fields such as `GPS.Status`, `MODE.Rsn`, `ARM.Method` or the `XKF4.SS` flags show names (`RTK_FIXED`, `RC_COMMAND`, …) at the cursor, in tooltips and on the value axis, and are drawn as steps. DataFlash names come from ArduPilot's log metadata (bundled, refreshable in Preferences → Definitions); telemetry logs use the MAVLink definitions.
- **Presets:** built-in ones, plus MAVExplorer `mavgraphs.xml` files placed in `<config dir>/strake/presets/`.
  - **Save this plot as a preset…** (bottom of the Presets menu) adds the plot's series under a name of your choosing, to `presets/saved.xml` in the same format; right-click a saved preset to delete it.
  - **Notch tuning** presets plot each IMU's gyro before and after filtering and bring the Spectrum pane forward, for placing the harmonic notch.
  - They use raw IMU logging (`GYR`, `INS_RAW_LOG_OPT`) or the batch sampler (`ISBH`/`ISBD`, unpacked into `ISBG[i]` gyro and `ISBA[i]` accel series). Filtered samples are told from unfiltered ones by the logging options.
- **Map:** OSM, satellite or topo tiles. The track is colored by mode, altitude, speed or any expression. The vehicle marker follows the cursor. Click the track to jump.
  - The track is bold for the time range shown in the plots and faint elsewhere; each GPS receiver's own positions (GPS1, GPS2, …) are drawn over the same range, so disagreements stand out.
  - **Photos:** camera events (`CAM`, `TRIG`, or `CAMERA_FEEDBACK` in a .tlog) as squares; hover one for its image number, altitude and attitude, click it to move the cursor there. The KML export has them too.
- **Missions, fences and rally points:** every version in the log is kept (uploads before and during flight, single items changed in flight).
  - The map shows the version in effect at the cursor, and rings the waypoint being flown. A version can be pinned from the map toolbar instead; one not in effect at the cursor is drawn faded, with an amber label saying so.
  - Each new version is an event in the timeline.
  - Export any versions as `.waypoints` files (Mission Planner / QGroundControl format).
- **Playback:** ▶ (top right, or Space) moves the cursor through the log at the chosen speed (¼× to 50×), and every pane that follows the cursor moves with it; the plots page along.
- **HUD:** Window → Panes → HUD shows the vehicle's state at the cursor as a ground station's heads-up display (after MAVLink Glareshield's): pitch ladder, flight path marker, roll, heading, airspeed or ground speed, altitude and climb, waypoint and its distance, throttle, load factor, home vector, mode and arming, with battery above.
- **XY plot:** Window → Panes → XY plot draws one or more expressions against another (current against throttle, `MAG.MagX` against `MAG.MagY`), over the plots' time range or the whole log, colored by series or by time. The point at the cursor is marked; click a point to move the cursor there. From plot takes the active plot's first series as X and the rest as Y.
- **3D view:** orbit/pan/zoom, vertical exaggeration, and an attitude glyph at the cursor, over real terrain out to the horizon.
  - Elevation from AWS Terrain Tiles (Terrarium) or ArduPilot's SRTM server (the data the vehicle itself uses for terrain following; distant terrain is Terrarium either way). Satellite imagery (Esri) or shaded relief; wireframe as an option. Detail follows the camera; tiles are cached on disk.
  - The curtain drops to the ground and the readout adds height above ground.
  - Without wgpu (on the OpenGL fallback), terrain is drawn as a wireframe without imagery.

![Strake HUD and 3D view panes side by side over real satellite terrain with flight track curtain and attitude model](docs/screenshot3.png)

- **Rows:** one message's rows with every field (text and arrays too), raw values, filtered by a condition (`Status < 3`, `GPS.Status < 3 && BAT.Volt < 11`) and optionally the plots' time range. The row at the cursor is highlighted; click a row to move there. Right-click a message in Fields to show its rows or export it as CSV.
- **Parameters:** non-default highlighting and changes during the log.
  - Changes appear in the timeline and as plot badges, and the Parameters pane shows the value at the cursor and each parameter's history (click to jump).
  - The firmware's own updates (flight statistics `STAT_*`, ground pressure and airspeed offset set at boot, mission/fence/rally item counts) are shown in gray, so changes a person made stand out.
  - Compare against another log or a `.param` file.
  - Descriptions downloaded from autotest.ardupilot.org on request.
- **Events & messages:** one timeline of text, events, errors, modes and parameter changes. Click a row to jump; the list follows the cursor.
- **Multiple logs** open side by side.
- **Themes:** dark, light, or follow the system (View → Theme).

## Exports (File → Export, or `strake-convert`)

```
strake-convert to-text   IN.bin OUT.log     # exact text copy
strake-convert to-bin    IN.log OUT.bin     # back to binary (bit-identical round trip)
strake-convert kml       IN     OUT.kml|kmz # track per flight mode, missions, fences, rally points, events
strake-convert plans     IN     OUTDIR      # every mission, fence and rally version as .waypoints
strake-convert anonymize IN.bin OUT.bin
strake-convert slice     IN OUT T0 T1          # records/frames from T0 to T1 s (.bin or .tlog; --anonymize for .bin)
strake-convert slice     IN OUT --where EXPR   # slice to the time span where EXPR is true
strake-convert anonymize --dry-run IN.bin  # list the fields it would change, write nothing
```

Both command-line tools take `--dialect DIR` to read `.tlog` files with a folder of MAVLink definitions (`ardupilotmega.xml` and its includes) instead of the ones the app uses.

**Slice** (File → Export → Plots' time range as .bin / .tlog, or `strake-convert slice`) writes a smaller log for sharing one incident: the records or frames in the time range, plus the message formats (for `.bin`), the parameters and mission / fence / rally items logged up to its end, the mode, arming state and EKF origin at its start, and the boot messages that identify the firmware and board. `.bin` slices can be anonymized in the same step.

**Anonymize** does the following:
- Moves every position to a random point on Earth. Distances and shapes are preserved to within about 0.2 m.
- Shifts absolute altitudes by a random ±400 m: position altitudes, camera GPS altitudes (`GPSAlt`) and terrain heights (`TERR.TerrH`), in records that hold a position.
- Finds position fields by their name or by their logged units (degrees of latitude / longitude), so it also moves the replay messages' home and origin (`RFRN`, `RSO2`, `RSO3`, `RSLL`).
- Moves the positions in MAVLink commands the vehicle received (`MAVC`), such as "fly to here", set home and set ROI.
- Rewrites location parameters such as `SIM_OPOS_*`, `AHRS_ORIGIN_*` and `BCN_LATITUDE` / `BCN_LONGITUDE` / `BCN_ALT`.
- Removes raw GNSS data (GRAW/GRXH/GRXS), and ADS-B and AIS records: their aircraft and vessel ids (ICAO address, MMSI) can be looked up in tracking services.
- Zeros any lat/lon field it cannot classify, and lists it.

The random offsets are never stored.

It does **not** hide the following, any of which could narrow down the location:
- The shape of the track itself, which could be matched against roads or a field outline.
- Magnetic field strength and declination (`MAG`, `COMPASS_DEC`).
- GPS time combined with sun or weather data.
- Relative terrain profile.
- Barometric pressure (`BARO.Press`), which gives the approximate elevation above sea level.
- Coordinates written in text messages (`MSG`), for example by scripts.
- Rally point altitudes (`RALY.Alt`, relative to home) are left as they are; a rally point saved with an absolute altitude would keep it.

## MAVLink definitions (.tlog)

Message definitions are loaded at runtime from XML. In order of preference:

1. A custom folder (Preferences → Definitions).
2. A downloaded set in `<data dir>/strake/mavlink/`.
3. The bundled copy.

At startup the app checks ArduPilot/mavlink for newer definitions and offers to update. This check can be turned off in Preferences → Definitions.

## Tools

- `strake-dump [--dialect DIR] LOG [MSG [FIELD…]]`: prints a summary, or CSV of one message type.
- For development: `STRAKE_SCREENSHOT=out.png` saves a screenshot of the window after a few seconds and exits. `STRAKE_SCREENSHOT_DELAY` sets the delay in seconds; `STRAKE_THEME=dark|light` picks the theme; `STRAKE_SERIES` (a graph spec such as `"GPS.Status MODE.Rsn"`) sets the first plot's series and `STRAKE_CURSOR` (seconds) places the cursor and `STRAKE_VIEW=start,end` (seconds) zooms the plots; `STRAKE_TAB` (a pane name such as `Parameters`) brings a pane to the front, opening it if needed, `STRAKE_HELP` (a page name such as `mouse`) opens the help window, and `STRAKE_MAP_COLOR` (an expression) colors the map track, and `STRAKE_FIELD` (`MSG.Field`) shows that field's description under the Fields list. For the README's screenshots: `STRAKE_WORKSPACE` (a workspace name such as `filter`, built-in or saved) arranges the window, `STRAKE_TITLE` names the first plot, `STRAKE_MAP` (`follow`, `zoom=Z`) and `STRAKE_SPECTRUM` (`db`, `rpm`, `log`, `sim`, `hold=A:B`, `lpf=Hz`, `hmncs=bits`) set those panes' options, `STRAKE_3D` takes `yaw,pitch,distance[,vertical scale][,ground]`, and `STRAKE_LAYOUT=saved` uses the stored layout (with `XDG_DATA_HOME` pointing at a scratch copy of the settings). Screenshot runs ignore the pointer, so hover effects never land in the picture. `scripts/screenshots.sh` retakes the README's screenshots with all of these (it needs the sample logs and, to size the window, niri).

## License

- **Strake app** (`crates/strake`): [GPL-3.0-or-later](LICENSE-GPL).
- **Libraries** (`logcore`, `dataflash`, `tlog`, `expr`): your choice of [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE). They can be reused in other tools, open or closed.
- **Bundled MAVLink definitions** (`crates/tlog/mavlink/*.xml`): LGPL-3, from the MAVLink project. See [their notice](crates/tlog/mavlink/README.md).
- **Bundled log field names, descriptions, and motor layouts** (`crates/strake/data/log_enums.xml`, `log_docs.tsv`, `motor_layouts.json`): generated from ArduPilot's source (GPL-3.0).
- **Bundled geomagnetic model** (`crates/strake/assets/WMM2025.COF`): NOAA World Magnetic Model 2025 (public domain).

Unless you say otherwise, a contribution to a library crate is offered under both MIT and Apache-2.0, and a contribution to the app under GPL-3.0-or-later.
