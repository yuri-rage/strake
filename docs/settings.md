# Settings and files

## Preferences

File → Preferences (Ctrl+,) has three sections.

- **Appearance:**
  - **Theme:** dark, light, or follow the system. View → Theme switches it too.
  - **Vehicle color:** the vehicle on the map and in the 3D view.
  - **Units:** meters or feet (with km, mi or nm for long distances), and m/s, km/h, kt or
    mph. The presets are Metric, Imperial (ft, mi, mph) and Aviation (ft, nm, kt). Units
    apply to the HUD, Info, the map and 3D labels, and Log finder. Log fields stay in their
    logged units everywhere else; see [Plots → Units](plots.md#units).
- **Definitions:**
  - The MAVLink message definitions used to read `.tlog` files (below).
  - The names for discrete log values (`GPS.Status`, `MODE.Rsn`, …), bundled and
    refreshable from ArduPilot.
- **Updates:** the startup check for a newer Strake and newer MAVLink definitions, which can
  be turned off.

**Help → Notices this session** lists the notices shown so far.

## Remembered between sessions

Strake remembers:

- the window layout and workspace, and any saved workspaces;
- the theme, the Time setting, units, map imagery, terrain, the HUD's look, and the plot
  markers;
- each pane's display options: which kinds of entries Events & messages shows (it then says
  how many it hides), view modes such as Spectrum's dB or log frequency, map Follow, the 3D
  view's curtain and vertical scale, the Log finder's sort order and folder, and Auto Y for
  new plots;
- the folders the Open and Save dialogs last used.

Strake does not keep what belongs to one log: plot series and zoom, expressions, a compass
or flight-mode choice, held time ranges, and the 3D camera. Nor does it keep playback speed,
or filters that would hide most of a pane later (Parameters' Non-default only and Changed in
log, Log finder's Armed only and Health issues). To keep plot series, save a workspace
with them (Window → Save workspace…) or save a plot as a preset.

## MAVLink definitions (.tlog)

Telemetry logs are read with MAVLink message definitions loaded at runtime from XML. Strake
uses, in order of preference:

1. a custom folder (Preferences → Definitions),
2. a downloaded set in Strake's data folder (`mavlink/`),
3. the copy bundled with the app.

At startup Strake checks ArduPilot's MAVLink repository for newer definitions and offers to
update them. Turn this off in Preferences → Updates.

## Where Strake keeps its files

| | Linux | macOS | Windows |
|---|---|---|---|
| Config: presets, saved workspaces | `~/.config/strake` | `~/Library/Application Support/org.ardupilot-tools.strake` | `%APPDATA%\ardupilot-tools\strake\config` |
| Settings and layout (`app.ron`) | `~/.local/share/strake` | `~/Library/Application Support/strake` | `%APPDATA%\strake\data` |
| Data: MAVLink definitions, log value names, crash log | `~/.local/share/strake` | `~/Library/Application Support/org.ardupilot-tools.strake` | `%APPDATA%\ardupilot-tools\strake\data` |
| Cache: map tiles, terrain, parameter descriptions | `~/.cache/strake` | `~/Library/Caches/org.ardupilot-tools.strake` | `%LOCALAPPDATA%\ardupilot-tools\strake\cache` |

- **Presets:** put MAVExplorer `mavgraphs.xml` files in the `presets` folder of the config
  folder. Presets you save from a plot go to `presets/saved.xml` there. The Help window's
  **Files & exports** page shows the folder, with a button to copy its path.
- **Crash reports**, and errors when the window can't be opened, are written to `crash.log`
  in the data folder. Please attach it when you
  [report an issue](https://github.com/yuri-rage/strake/issues).
- The cache can be deleted at any time; Strake downloads what it needs again.

## Network use

Strake has no telemetry and sends nothing about you or your logs to its developers. It does
contact third parties:

- map and terrain tiles (OpenStreetMap, OpenTopoMap, Esri, AWS, terrain.ardupilot.org),
  which reveal the area being viewed;
- GitHub, at startup, to check for app and MAVLink definition updates (Preferences →
  Updates turns this off);
- ArduPilot's autotest server for parameter descriptions and log value names, only when you
  ask.
