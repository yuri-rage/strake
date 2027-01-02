# Development

How to build Strake from source, run it, and retake the pictures in the README and this
manual. To install Strake, download a package from
[GitHub Releases](https://github.com/yuri-rage/strake/releases) instead (see the
[README](../README.md#install)).

## Building

You need Rust (via [rustup](https://rustup.rs)) and a C compiler on every platform. The Rust
version is pinned in `rust-toolchain.toml`, and rustup installs it on the first build. CI and
the Nix dev shell use the same file, so local clippy reports what CI reports. Raise the
version on purpose, in a PR of its own. The C compiler is for the TLS library behind the map
tiles (aws-lc); if its build asks for CMake, install that too.

- **Linux:** the compiler and the development packages for X11 or Wayland, fontconfig, and
  ALSA (the video's sound). On Debian/Ubuntu:

  ```sh
  sudo apt install build-essential cmake pkg-config libx11-dev libxcursor-dev libxrandr-dev \
      libxi-dev libxkbcommon-dev libwayland-dev libgl-dev libfontconfig1-dev libfreetype-dev \
      libasound2-dev
  ```
- **macOS:** the Xcode command line tools (`xcode-select --install`).
- **Windows:** Visual Studio Build Tools with the "Desktop development with C++" workload.

The window is drawn with the GPU (Vulkan on Linux, Metal on macOS, DirectX 12 on Windows),
and falls back to OpenGL where that isn't available, such as in virtual machines. Windows
doesn't try Vulkan, since some Vulkan drivers crash the program while it starts;
`WGPU_BACKEND=vulkan` (or `dx12`, `gl`) chooses one on any system.

**Nix:** `nix develop` gives a shell with everything, runtime libraries included, and
`nix build` puts `strake`, `strake-convert` and `strake-dump` in `result/bin`. They run
outside the dev shell.

## Running

```sh
cargo run --release -p strake --bin strake path/to/log.bin [more logs…]
cargo run --release -p strake --bin strake-convert -- --help
cargo run --release -p strake --bin strake-dump -- path/to/log.bin
```

`strake --help` lists the options.

## Tests

```sh
cargo test --workspace
```

Besides each crate's own tests, they read the logs in `testdata/logs`: a copter, plane and rover
flown in ArduPilot's SITL, as `.bin` and `.tlog`, a copter flown for PID review, and a CSV
export ([testdata/README.md](../testdata/README.md) says what each holds and how to make them
again). Each log's contents, the presets it offers, the Info pane's checks and PID review's step
responses on it are compared with `testdata/expected`; a slice, an anonymized copy, a text
conversion and cut or garbled copies are checked against the original. After a change meant to
alter what a log reads as, `STRAKE_BLESS=1 cargo test -p strake test_logs` writes the new
expected text: read the diff before committing it.

The app itself is driven as a user drives it (`crates/strake/src/app/gui_tests.rs`, with
`egui_kittest`), through the same names a screen reader reads: every test log opens, each
workspace arranges its panes, every pane draws with each kind of log and with none open, a
closed log reopens with its series, and the analysis panes show their results on the copter
log. No window or GPU is needed. Tests keep their settings in a folder of their own, never
the user's, and never use the network.

The Video pane's tests make a short video with FFmpeg's test source, so they need `ffmpeg`
and `ffprobe` on the `PATH`; without them they print that they were skipped and pass. CI's
Linux job installs FFmpeg, so they run there.

`STRAKE_SAMPLE_LOGS=DIR cargo test -p dataflash --release sample_logs` also checks the
parallel index pass on every `.bin` in DIR.

## The crates

| Crate | What it is | License |
|---|---|---|
| `crates/strake` | The app, `strake-convert` and `strake-dump` | GPL-3.0-or-later |
| `crates/logcore` | The log model shared by the readers: messages, fields, time, missions | MIT or Apache-2.0 |
| `crates/dataflash` | DataFlash `.bin` and text `.log` reading and writing | MIT or Apache-2.0 |
| `crates/tlog` | MAVLink `.tlog` reading, with definitions loaded at runtime | MIT or Apache-2.0 |
| `crates/csvlog` | CSV and TSV tables read as a log, with their time column found or chosen | MIT or Apache-2.0 |
| `crates/expr` | The MAVExplorer-style expression language | MIT or Apache-2.0 |

The library crates can be reused in other tools, open or closed. See the
[README](../README.md#license) for the licenses of the bundled data.

## Screenshots

The app can take its own screenshots, for the README and this manual. `STRAKE_SCREENSHOT=out.png`
saves a screenshot of the window after a few seconds and exits. Screenshot runs ignore the
pointer, so hover effects never land in the picture. Other variables set up the window
first:

| Variable | Sets |
|---|---|
| `STRAKE_SCREENSHOT_DELAY` | The delay before the screenshot, in seconds (default 4) |
| `STRAKE_THEME` | `dark`, `light` or `system`, for this run only |
| `STRAKE_THEME_FAMILY` | `catppuccin`, `github`, `gruvbox`, `nord`, `dracula` or `onedark`, for this run only |
| `STRAKE_WORKSPACE` | A workspace, built-in or saved, or a Tools menu item, by the start of its name (`tuning`, `spectrum`, `pid`, `magfit`) |
| `STRAKE_LAYOUT=saved` | Use the stored layout (with `XDG_DATA_HOME` pointing at a scratch copy of the settings) |
| `STRAKE_PALETTE` | Open the command palette with this text typed (`graph ATT.Roll`, `kml`) |
| `STRAKE_SERIES` | The first plot's series, as a graph spec (`"GPS.Status MODE.Rsn"`) |
| `STRAKE_TITLE` | The first plot's name |
| `STRAKE_CURSOR` | The cursor, in seconds |
| `STRAKE_VIEW` | The plots' time range: `start,end` in seconds |
| `STRAKE_RULER` | The A/B ruler: `A` or `A,B` in seconds |
| `STRAKE_CLOCK` | The Time setting, for this run only: `boot`, `logstart`, `utc` or `local` |
| `STRAKE_CONNECT` | Connect to live telemetry at start (`udp:14550`, `tcp:5760`) |
| `STRAKE_RATES` | With a live connection, open Request rates with this preset filled in |
| `STRAKE_PLAY` | Start playback at this speed |
| `STRAKE_STICKS` | Show the RC sticks under the HUD, in this transmitter mode (`1` to `4`) |
| `STRAKE_TAB` | Bring a pane to the front, opening it if needed, by name (`Parameters`) |
| `STRAKE_HELP` | Open a help page by name (`keys`) |
| `STRAKE_DIALOG` | Open a dialog: `prefs`, `updates`, `plans`, `minimal` (Export minimal parameters), `preset`, `workspace` or `notices` (Help → Notices this session) |
| `STRAKE_POINTER` | Rest a pointer at `x,y` (points from the window's top left), to picture what hovering shows |
| `STRAKE_PARAMS` | Parameters pane options: `changed`, `nondefault`, `edit` (the New value column), `new=NAME:VALUE` (a new value), `filter=TEXT` |
| `STRAKE_FIELD` | Show a field's description under the Fields list (`MSG.Field`) |
| `STRAKE_MAP` | Map options: `follow`, `zoom=Z`, `profile` (the vertical profile) |
| `STRAKE_MAP_COLOR` | Color the map track by an expression |
| `STRAKE_TERRAIN` | Terrain: `off`, `srtm`, `terrarium`, `none`, `satellite`, `wire` |
| `STRAKE_3D` | The 3D camera: `yaw,pitch,distance[,vertical scale][,ground][,chase][,profile]` (`profile`: the vertical profile) |
| `STRAKE_SPECTRUM` | Spectrum options: `db`, `rpm`, `log`, `sim`, `campbell`, `bode`, `ratepid`, `hold=A:B`, `lpf=Hz`, `hmncs=bits` |
| `STRAKE_XY` | The XY plot: `X;Y` |
| `STRAKE_OVERLAY` | The video overlay: `start=NAME` (a layout from Start from), `edit`, `select=N` |
| `STRAKE_ROWS` | The Rows pane: `MSG` or `MSG:condition` |
| `STRAKE_RENDERER=glow` | Use the OpenGL fallback renderer |
| `WGPU_BACKEND` | The GPU interface for the main renderer: `vulkan`, `dx12`, `metal` or `gl` |

`scripts/screenshots.sh` retakes the pictures with these:

```sh
scripts/screenshots.sh            # the README's three screenshots
scripts/screenshots.sh docs       # the manual's other pictures
scripts/screenshots.sh pid finder # some of them, by name
```

It takes two at a time (`JOBS`), each in a window that has to stay on screen.

- The README's screenshots use a chosen look (satellite map, feet and knots, a green HUD).
  The manual's pictures use default settings and layouts, as a new user sees them.
- Each run gets scratch data and config folders, so your own settings, saved workspaces and
  presets are never read or changed. Logs are opened through a link in the scratch folder,
  so no path from your machine shows in Info.
- It needs:
  - the sample logs in `sample-logs/` (git-ignored; set `LOGS` to look elsewhere);
  - a release build (built if missing; `STRAKE_BIN` names another);
  - network access for map and terrain tiles;
  - the niri Wayland compositor to size the window (with another window manager, size it
    by hand within the delay);
  - python3 with Pillow to crop the pictures (or nix, which fetches it);
  - optionally oxipng, to recompress the PNGs (the Nix dev shell has it).
- Pictures with a map use ArduPilot SITL logs only, so no real flying site ends up in the
  repository.

## Open timing

`STRAKE_TIMING=1` prints, to standard error, how long each log takes to open, measured
from the moment it is asked for:

| Stage | Reached when |
|---|---|
| `read` | the file has been parsed (on the loading thread) |
| `ready` | the log is set up in the app and shown |
| `frame` | the first frame with it has been built |
| `plot` | the first frame whose plots hold series, none still being read (one that fails to evaluate counts as done) |

`STRAKE_TIMING=exit` also closes the window after `plot` (or after a second frame, if no plot
shown holds a series), for scripted runs:

```sh
STRAKE_TIMING=exit STRAKE_SERIES=ATT.Roll strake log.bin
```

The target is 200 ms to `plot` for a log in the system's file cache, up to the size that is
memory-mapped (500 MB).

## UI conventions

Each kind of control has one look everywhere, so what a control does can be read from how
it looks:

| Kind | Control | Examples |
|---|---|---|
| One of several, in a toolbar or at the top of a form | Segmented control, `util::segmented` / `util::segmented_value` | FFT / Spectrogram / Campbell / Bode / Rate PID; Roll / Pitch / Yaw / All axes; UDP / TCP / USB/Serial |
| One of many, or a choice that needs room | Dropdown (`egui::ComboBox`) | FFT segment length, map imagery |
| One of several, in a settings form | Radio buttons | Theme, units in Preferences |
| An option that is on or off | Checkbox | Auto Y, dB, Modes, Follow, Hold range |
| An action | Button | Fit, Clear, Screenshot (exports go at the right end) |

Check a new or changed pane against this list:

- Every control shown does something in the current view. One that never applies to the view
  is left out; one that can't be used yet is grayed out, and its tooltip says why.
- An option that several tools share has the same name and the same place in each.
- Each fact is shown once.
- Amber and red are only for problems, such as data the log lacks. Routine information is gray
  or plain text.
- What should stand out but isn't a problem (an edit, a value that isn't the default, an
  update) is blue: a filled badge (`util::badge`), or `theme::highlight` text in a table.
- A change of color never makes something that needs notice harder to see.
- Advice longer than a line is folded behind a one-line summary, unless it is all the pane has
  to show.
- Plots are shown with `show_zoomable` or `show_wheel_zoomable`, which give them all the same
  quiet grid.
- Compare a screenshot from before and after the change. Count the controls, and how much
  height they take from the data.

## Live telemetry

A background thread owns the socket and a MAVLink decoder. It is the same decoder that
reads `.tlog` files, so a live session and its recording produce the same data. The thread
writes each frame to the recording and periodically builds a complete log of everything
received so far, including the vehicle's track. The window swaps that log in between
frames, under the same name, so no pane sees the data change while drawing.

Updates arrive at most ten times a second, and building them may use at most a fifth of
the time. As a long session makes each build more expensive, updates become less frequent
instead of using more CPU. The window applies the same rule to itself: it measures how long
the panes take to redo their work after an update, and takes the next one no sooner than
five times that (an update that arrives meanwhile replaces the waiting one). A layout full
of expensive plots then updates less often instead of freezing.

While following, the panes don't jump from one update to the next. A clock (`LiveClock` in
`live.rs`) moves the time shown on every frame, at real speed, a little behind the newest data:
about one update's interval, learned as updates come, plus a margin. It is steered gently toward
that point, so an update that comes early or late changes its speed for a moment rather than
making it jump, and it stops at the newest data when the link goes quiet. The plots scroll with
it and draw a live log's series only up to it, so each sample appears as the clock reaches it;
the cursor, map, 3D view and HUD follow the same time. Info's health checks are recomputed at
most every two seconds.

## Log download

How Strake downloads logs over MAVLink FTP ([Download logs](live-mavlink.md#download-logs)):

- **Bursts and reads.** The vehicle sends a log in bursts (from an offset, 239 bytes a
  packet, up to 2000 packets a burst) or one packet per read. Each packet says where it
  belongs, so a lost one leaves a hole instead of shifting the rest, and progress counts
  only what has arrived.
- **Choosing.** Strake times both ways on the link as it goes and uses the faster. On USB
  that is bursts, with holes filled by a few reads. Over a radio, ArduPilot paces bursts to
  a third of the link, so Strake keeps up to four reads in flight instead, which uses most
  of it.
- **Losses.** Strake asks again for a lost read after a wait based on the link's round
  trip, and sends fewer reads at once while packets are being lost. What one download learns
  about the link carries over to the next.
- **Measurements.** The tooltip on a download's progress bar shows each way's speed, the
  reads' round trip, the way in use, and how much arrived each way.

A board that logs in raw blocks to a flash chip (`LOG_BACKEND_TYPE` Block, not File) is
served by `live/log_request.rs` instead, as `AP_Logger_MAVLinkLogTransfer.cpp` behaves.
`download::Downloader` reads the parameter once, before the first listing, and picks the
engine:

- **One request at a time.** The vehicle drops a request that arrives during a transfer,
  with no answer. Strake asks for a log from the first missing piece to its end, and for
  each hole once the stream has ended (all of it came, a short `LOG_DATA` marked the end,
  or the link went quiet for many times its pace).
- **The list can move.** Places in the list shift when a full chip overwrites its oldest
  log, so each download starts by asking for its entry again and compares the number of
  logs, the size and the time.
- **Tests.** `log_request::sim::Vehicle` is the firmware's behavior behind a lossy link. The
  ignored test `sitl_block_lists_and_downloads` runs against SITL started with
  `LOG_BACKEND_TYPE 4` and `LOG_DISARMED 0`; `STRAKE_SITL_BLOCK_COMPARE` names a download of
  the same log by another tool to compare with, and `STRAKE_SITL_BLOCK_ERASE` also erases.

### Parameter download

`live/download/params.rs` reads `@PARAM/param.pck?withdefaults=1` over MAVLink FTP in one
burst, then the blocks that were lost. It uses the log download's sessions, and the two take
turns. The parameters go into the log and the recording as `PARAM_VALUE` frames from component
190 (`tlog::FETCHED_BY`), as MAVProxy records them. The ignored test `sitl_params_download`
runs against SITL and writes what it got to `STRAKE_SITL_PARAMS`, to compare with another tool's.

## Design notes

- [Plot colors](plot-colors.md): how the series palette and flight-mode colors were chosen,
  and how to check a change.

[Manual](README.md)
