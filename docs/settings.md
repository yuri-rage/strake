# Settings and files

## Preferences

**File → Preferences** (Ctrl+,) has five sections.

- **Appearance:**
  - **Theme:** dark, light, or follow the system. **View → Theme** switches it too.
  - **Colors:** Catppuccin (the default), GitHub, Gruvbox, Nord, Dracula or One Dark. Each
    has a dark and a light version, so "follow the system" stays within one look, and its
    own plot colors, checked for contrast and color-blind readers (see
    [Plot colors](plot-colors.md), which also describes the light versions used for Nord,
    Dracula and One Dark). A series keeps its place in the palette when you switch, and a
    color you picked yourself stays as it is. **View → Theme** lists these too.
  - **Vehicle color:** the vehicle on the map and in the 3D view. Pick it with the color
    button, or type a hex color (`#ebfe16`, or the short `#ef1`) in the field beside it.
  - **Units:** meters or feet (with km, mi or nm for long distances), and m/s, km/h, kt or
    mph, with Metric, Imperial (ft, mi, mph) and Aviation (ft, nm, kt) presets. Log fields
    keep their logged units; see [Plots → Units](plots.md#units).
- **Definitions:**
  - The MAVLink message definitions used to read `.tlog` files (below).
  - The names for discrete log values (`GPS.Status`, `MODE.Rsn`, …), bundled and
    refreshable from ArduPilot.
- **Storage:** the cache's limit (500 MB unless changed; also **Cache limit…** in the command
  palette), and what the cache holds: terrain and imagery for the 3D view, map tiles and
  parameter descriptions. The cache is measured by the space its files take on the disk, as
  a file manager's "size on disk" counts it (1 MB here is 1024 × 1024 bytes). Over the
  limit, Strake deletes the least recently used terrain and imagery, down to 90% of the
  limit. Map tiles can't be thinned while the map has them open, so once they hold a quarter
  of the limit they are cleared the next time Strake starts.
  Parameter descriptions are small and kept.
- **Connections:** where downloaded logs go, and whether new ones download on their own when a
  vehicle connects (see [Download new logs on
  connecting](live-mavlink.md#download-new-logs-on-connecting)); and the certificates you
  trusted for `wss://` links (a bridge's self-signed certificate, by host and port and SHA-256
  fingerprint), each with **Remove**; also **Trusted certificates…** in the command palette. See
  [Live telemetry → Connecting](live-mavlink.md#connecting).
- **Updates:** the startup check for a newer Strake and newer MAVLink definitions.

Notices (an export saved, a file that failed to open) appear in the bottom-right corner and
fade on their own; errors stay longer, and hovering one keeps it. **Help → Notices this
session** lists them all. Until you open that list, the menu bar, after the log's name, counts
the new ones (in red when one is an error); click the count to open it.

## How-to hints

A few small gray lines explain a gesture, such as "Click a series to edit it ·
right-click for transforms" above a plot, or how to orbit the 3D view. Each one is shown
until you have used that gesture once, then it stops taking room. The same explanation
stays in the control's tooltip and in Help. **Help → Show hints again** brings them all
back.

## Remembered between sessions

Strake remembers:

- the window layout, workspaces and preferences;
- the Time setting, and the map imagery and terrain;
- each pane's display options, such as Spectrum's dB view, the map's Follow or
  Fields' Descriptions;
- the folders the Open and Save dialogs last used, and Log finder's folder;
- the address **File → Connect…** last used (a bridge's pairing token with it), the
  certificates you trusted for `wss://` links, and how much live telemetry the plots keep
  (Info → **Keep**);
- which how-to hints you no longer need;
- each log's video and where it starts (for the last 100 flights, found by the flight as
  notes are);
- the video overlay's layout, the video export's choices, and the video's sound (on or off,
  and its volume).

Strake forgets:

- what belongs to one log: plot series and zoom, expressions, held time ranges, the 3D
  camera, and new parameter values (export them first: see
  [Edit parameters](panes.md#edit-parameters));
- the playback speed;
- filters that could hide most of a pane next time, such as Parameters' Non-default only and
  Log finder's Armed only.

To keep plot series, save a workspace with them (**Window → Save workspace…**) or save a plot as
a preset.

## Large logs

A `.bin` log, a text `.log` or a `.tlog` opens quickly whatever its size: Strake indexes it and
reads each field's values the first time something shows them. That happens in the background: a
plot's legend row, the XY plot and the map's color legend say "reading…" meanwhile, and the rest
of Strake keeps responding.

- **On the computer's own drive,** a log of 500 MB or more is mapped from the file instead
  of copied into memory. What stays in memory is about 12 bytes for each record, and the
  values of the fields you have shown.
- **While a `.bin` log opens,** it needs two to three times that for a moment. A 2 GB log
  with raw IMU data peaks at about 1.3 GB, and a 6 GB one at nearly 5 GB.
- **A text `.log` or a `.tlog`** opens the same way: Strake reads its fields the first time
  something shows them, and maps it from 500 MB up, with the same rules for removable
  drives. From 16 MB up, Strake indexes a `.tlog` in parallel on all CPU cores. An open text
  `.log` or `.tlog` uses about 12 bytes of memory for each record or MAVLink message.
- **CSV files** are read whole when opened, and every value is kept in memory: a large one
  needs about one to two times its size. From 16 MB up the file is mapped while it is read,
  so the file itself is not also copied into memory.
- **On a removable drive or a network share** (an SD card, a USB stick, a USB or
  Thunderbolt disk, or a disk image on one), the log is copied into memory, so removing the
  card while the log is open is safe. A log that would take more than half the memory
  available is mapped instead, and Strake says so: copy a log that large to the computer to
  open it safely.
- **If a mapped log's file goes away** while it's open (its drive removed, the file
  overwritten or cut short), Strake says so. Values it hadn't read yet show as zeros until
  you open the log again.

A log that takes a while to read (a large one on an SD card or hard disk) shows its progress
at the right of the menu bar: how much is read, how fast, and the time left.

## MAVLink definitions (.tlog)

Telemetry logs are read with MAVLink message definitions loaded at runtime from XML. Strake
uses, in order of preference:

1. a custom folder (**Preferences → Definitions**),
2. a downloaded set in Strake's data folder (`mavlink/`),
3. the copy bundled with the app.

When newer definitions are published, Strake offers to download them (see
[Network use](#network-use)).

## Where Strake keeps its files

| | Linux | macOS | Windows |
|---|---|---|---|
| Config: presets, saved workspaces, custom series | `~/.config/strake` | `~/Library/Application Support/org.ardupilot-tools.strake` | `%APPDATA%\ardupilot-tools\strake\config` |
| Settings and layout (`app.ron`) | `~/.local/share/strake` | `~/Library/Application Support/strake` | `%APPDATA%\strake\data` |
| Data: MAVLink definitions, log value names, your notes (`notes.json`), crash log, live recordings, downloaded logs | `~/.local/share/strake` | `~/Library/Application Support/org.ardupilot-tools.strake` | `%APPDATA%\ardupilot-tools\strake\data` |
| Cache: map tiles, terrain, parameter descriptions | `~/.cache/strake` | `~/Library/Caches/org.ardupilot-tools.strake` | `%LOCALAPPDATA%\ardupilot-tools\strake\cache` |

- **Presets:** MAVExplorer `mavgraphs.xml` files go in the `presets` folder of the config
  folder: **Presets → Import graph file…** copies one there, and **Presets → Open presets
  folder** shows it. Presets you save from a plot go to `presets/saved.xml` there. The Help window's
  **Files & exports** page shows the folder, with a button to copy its path.
- **Crash reports**, and errors when the window can't be opened, are written to `crash.log`
  in the data folder. Please attach it when you
  [report an issue](https://github.com/yuri-rage/strake/issues).
- **If the window never opens** and nothing is in `crash.log`, the graphics driver may have
  stopped Strake as it started. Set the environment variable `STRAKE_RENDERER=glow` to use
  OpenGL instead, or `WGPU_BACKEND` to choose the GPU interface (`dx12`, `vulkan`, `gl`;
  Windows uses `dx12` unless told otherwise).
- The cache can be deleted at any time; Strake downloads what it needs again. It is kept
  under a limit (**Preferences → Storage**).

## Network use

Strake works without an internet connection, at the field too. Its MAVLink definitions and
log value names are bundled, and map and terrain tiles come from the cache wherever you've
looked before; areas never viewed online show no imagery.

Strake has no telemetry and sends nothing about you or your logs to its developers. It does
contact third parties:

- map and terrain tiles (OpenStreetMap, OpenTopoMap, Esri, AWS, terrain.ardupilot.org),
  which reveal the area being viewed;
- GitHub, at startup, to check for app and MAVLink definition updates (**Preferences →
  Updates** turns this off);
- ArduPilot's autotest server for parameter descriptions and log value names, only when you
  ask;
- GitHub, when you click **Check firmware releases** in the Info pane, to look up the
  firmware's git commits among ArduPilot's release tags. Only the commits (8 hex digits) are
  sent.

[Manual](README.md) · Next: [Live telemetry](live-mavlink.md).
