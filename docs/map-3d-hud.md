# Map, 3D view, HUD and video

## Map

![The map with a SITL flight's mission, fence and rally points](img/map-plans.png)

The map shows the flight track over OpenStreetMap, satellite (Esri) or topographic
(OpenTopoMap) tiles. The vehicle marker follows the cursor. It is the 3D view's model seen
from above. Symmetric vehicles (multirotors, rovers, subs and blimps) have a caret in front
to show their heading. Click the track to move the cursor to that moment.

- **Color** the track by flight mode, altitude, speed, or any expression (**Expression…**
  opens a box for it). Colored by mode, click a mode in the legend to zoom the plots to it,
  as a click on a plot's mode band does; click again for its next stretch.
- **Layers** picks the base map, and shows or hides GPS traces, photos and
  [notes](panes.md#notes). Each note appears as a pin at the vehicle's position when the
  note starts. Point at a pin to read the note, or click it to jump there.
- The track is **bold** for the time range shown in the plots and faint elsewhere. Zoom the
  plots to pick out part of a flight.
- **GPS traces** draw each GPS receiver's own positions (GPS1 thin blue, GPS2 pink) over
  the same range, so disagreements stand out.
- **Follow** keeps the vehicle in view as the cursor moves. **Fit** frames the track.
- Wheel zooms, drag pans.
- **Layers → Vertical profile** shows the flight's [altitude over the ground](#vertical-profile)
  under the map.
- When the log has fence parameters, the legend above the map says whether the fence is on
  or off; hover it for its circle radius, altitude limits and polygons.

### Missions, fences and rally points

A log can hold several versions of each: uploaded before the flight, replaced in flight, or
with single items changed. Strake keeps them all.

- By default the map shows the version in effect at the cursor, and rings the waypoint being
  flown.
- **Plans** (above the map, when there is more than one version) pins a version instead.
  A version that isn't in effect at the cursor is drawn faded, with an amber label saying
  so.
- Each new version is an event in Events & messages.
- The [Mission pane](panes.md#mission) lists the mission's commands with their parameters.
  Select one there to see where it is on the map.
- **Plans → Export…** saves any versions as `.waypoints` files, which Mission Planner and
  QGroundControl open.

| Shape | Means |
|---|---|
| bold track | The vehicle over the plots' time range, colored by mode or as chosen |
| faint track | The rest of the flight |
| thin blue / pink lines | GPS1 / GPS2's own positions over the plots' range |
| numbered circle | Mission waypoint (navigation command) |
| blue mark with a ring | The command selected in the Mission pane |
| numbered square | A command with a position the vehicle doesn't fly to (ROI, set home, …) |
| red outline | Fence inclusion area |
| shaded orange | Fence exclusion area |
| red cross | Fence return point |
| dashed red circle | Circle fence from parameters while the fence is off (solid when on) |
| R1, R2 diamonds | Rally points |

### Vertical profile

![A plane's climb and return over the ground, under the map](img/vertical-profile.png)

**Layers → Vertical profile** (off at first) adds a strip under the map: the vehicle's altitude,
in the track's colors, and the ground below it, against the distance flown.

- The cursor is the plots' own. It follows playback, and the line above the profile gives the
  distance, altitude, ground height and height above ground there.
- Point at the profile to see that moment in every pane; click it to move the cursor there.
  Where the vehicle climbed or descended on the spot, point higher or lower to pick the moment.
- It shows the distance flown in the plots' time range. Zoom a plot to part of the flight and
  the profile shows that part, its heights fitted to it. The track leaves out the time a
  [filter](plots.md#filter) hides.
- It works the other way too. The wheel zooms the profile along the distance, dragging pans, and
  a right-drag zooms to a box: the plots follow. Shift+wheel zooms the heights alone.
  Double-click to show the whole flight again, in the plots too.
- Right-click it to plot the terrain against time, with or without the altitude, or to switch
  **Link time** off. That zooms the profile and the analysis plots apart from the log plots; a
  zoomed profile then keeps the vehicle in view while **Follow** is on.
- Drag the strip's top edge to resize it.
- The ground comes from the **Elevation** source chosen in **Layers**, which the 3D view and the
  HUD share. It is downloaded for the places flown over, then kept for use offline.

Altitudes are above sea level, as logged. They can differ from the elevation data by several
meters, so the height above ground may not read 0 on the ground. Time spent in one place takes
up no distance; with the plots zoomed to such a time, the profile shows a short distance around
it. To see the ground against time, right-click the profile and plot it.

### Photos

Camera events (`CAM`, `TRIG`, or `CAMERA_FEEDBACK` in a `.tlog`) are drawn as squares. Hover
one for its image number, altitude and attitude; click it to move the cursor there. The KML
export has them too.

## 3D view

![The HUD beside the 3D view over satellite terrain](img/screenshot3.png)

**Window → Panes → 3D view** shows the flight over real terrain, out to the horizon, with
the vehicle at the cursor in its logged attitude.

| Mouse | Does |
|---|---|
| drag | Orbit |
| shift + drag, right-drag | Pan |
| wheel | Zoom |

- The toolbar is **Layers**, **Reset view** and **Chase**. Layers holds the terrain
  (on or off, elevation, imagery, wireframe, Plot terrain) and the track (vertical scale,
  curtain, start on ground), and shows the vertical profile.
- **Layers → Vertical profile** (off at first) shows the [vertical profile](#vertical-profile)
  under the view, as on the map: one cursor, linked to the plots' time. It is colored by flight
  mode and switched on or off apart from the map's. Its altitudes are as logged, even with
  **Start on ground** on. With **Link time** off and **Chase** on, a zoomed profile keeps the
  vehicle in view.
- **Elevation** comes from AWS Terrain Tiles (Terrarium) or ArduPilot's SRTM server, the
  data the vehicle itself uses for terrain following. Distant terrain is Terrarium either
  way.
- **Imagery** is satellite (Esri) or shaded relief, with wireframe as an option. Detail
  follows the camera, and tiles are cached on disk.
- **Vertical scale** stretches heights, for flights close to the ground.
- **Chase** follows the vehicle at the cursor. Drag still orbits, for tail, profile or
  head-on views, and the wheel zooms; panning is off.
- **Start on ground** shifts the track up or down so that its start sits on the terrain,
  for logs whose altitude disagrees with the elevation data.
- **The track never disappears into the terrain.** Logged altitudes and the elevation data
  can disagree by a few meters, so the track is drawn by vehicle:
  - aircraft and boats: as logged, but lifted to the surface wherever it would be under
    the terrain;
  - rovers: on the terrain all the way, since their altitude is only noise around the
    ground (Start on ground doesn't apply);
  - subs: exactly as logged, below the surface and the seafloor alike.

  Both this and Start on ground change only the picture. The readout still gives the logged
  altitude, and the height above ground (`agl`) is that less the terrain's height, so it may
  not read 0 on the ground.
- **Plot terrain** samples the elevation data along the track and plots it as `DEM.Alt`,
  beside `TERR.TerrH` when the log has it. The [vertical profile](#vertical-profile)'s
  right-click menu has it too.
- **Reset view** puts the camera back.
- The **curtain** drops from the track to the ground, and the readout adds height above
  ground.
- **The vehicle** is a model of its type: multirotor (arms and props laid out as its
  `FRAME_CLASS` and `FRAME_TYPE` say, coaxial pairs one above the other), helicopter,
  plane (a quadplane with its lift motors on booms), rover, boat, ROV or blimp.
  - **Props** turn with their motor's output at the cursor (`RCOU`, from `SERVOn_FUNCTION`): a
    disc colored by output, from teal at low output through amber to red at full, or blades
    standing still at zero. An output that isn't logged shows a gray disc.
  - **A plane's exhaust** glows with the throttle: dull orange near idle, blue-white at
    full.
  - **Nav lights:** red on the left, green on the right, white at the tail.
  - **A shadow** under it on the ground, fainter and wider the higher it flies.
  - It is drawn at its real size, but never smaller than a few dozen pixels across, so it
    stays in sight from far away. The **Vehicle color** setting colors its body.

  ![A plane chased in the 3D view, its exhaust glowing with the throttle](img/view3d-plane.png)

- On computers without a modern GPU API (the OpenGL fallback, often in virtual machines),
  terrain is drawn as a wireframe without imagery.

## HUD

**Window → Panes → HUD** shows the vehicle's state at the cursor as a ground station's
heads-up display (modeled on MAVLink Glareshield's): pitch ladder, flight path marker, roll,
heading, airspeed or ground speed, altitude and climb, waypoint and its distance, throttle,
load factor, home vector, mode and arming. Press Space to play the log and watch it fly.
Between the log's samples, the attitude and the speed, altitude and climb tapes move the way
between them, so playback is smooth at the screen's rate; the 3D view and the map's
vehicle turn smoothly too.

Above it, **Terrain** shows the ground behind the symbols (elevation, imagery, wireframe, as
in the 3D view) and **Symbology** sets their color and brightness. Under those, a line reads
out the time and the battery. The units for speed and distance are in **Preferences →
Appearance**.

**Sticks** shows the pilot's RC sticks in a band under the HUD: two gimbals, each with the
stick as a dot. Choose your transmitter's mode there (Mode 2, throttle and yaw on the left
stick, at first). The sticks come from the log's RC inputs: `RCIN` in a `.bin`, and
`RC_CHANNELS` (or `RC_CHANNELS_RAW`) in a `.tlog`. Strake reads them as ArduPilot does:

- The channels are those `RCMAP_ROLL`, `RCMAP_PITCH`, `RCMAP_THROTTLE` and `RCMAP_YAW` name.
- Roll, pitch and yaw are scaled from `RCn_TRIM` to `RCn_MIN` and `RCn_MAX`, and throttle
  from `RCn_MIN` to `RCn_MAX`, with `RCn_REVERSED` applied. The values in effect at the
  cursor count, so a calibration changed in flight shows from then on.
- A high pitch input is nose up, so the stick is drawn back (down).
- A channel the log has no value for is drawn at the center, its dot hollow.

The command palette has *Show the RC sticks under the HUD* and the four modes. The video
overlay has the same sticks as a widget.

## Video

The **Video** pane plays a camera's recording alongside the log (FPV, a gimbal camera, a
phone filming from the ground). It follows the cursor and playback like the other panes, so
hovering over a plot scrubs through the video, and ▶ plays the two together.

Open one with **File → Open video…**, the pane's **Open video…** button, or by dropping it
on the window (`.mp4`, `.mov`, `.mkv`, `.m4v`, `.avi`, `.webm`, `.ts`, `.mts`, `.lrv`,
`.insv`). It belongs to the log shown: each flight remembers its own video and where it starts,
and shows it again when reopened. It is found by the flight, as notes are, so a slice or a
renamed copy of the log shows it too. **Close video** closes it and forgets it for that log.

Strake uses FFmpeg's `ffmpeg` and `ffprobe` programs to read videos, so every format and
codec FFmpeg reads works (H.264, H.265, AV1, ProRes…). They must be installed and on the
`PATH`: from [ffmpeg.org](https://ffmpeg.org), or `apt install ffmpeg`,
`brew install ffmpeg`, `winget install ffmpeg`. On macOS, Strake also checks the Homebrew
and MacPorts install paths, because apps started from the Finder or the Dock don't get the
shell's `PATH`. Frames are shown at up to 1280 pixels on their longer side.

### Lining it up with the log

A video's start is first guessed from the file's creation time, the way that puts the video
over the log: as UTC or local time (cameras without a time zone write their own clock), and
as the start or end of the recording (some phones write when they stopped). The line under
the buttons says which reading it used. Camera clocks are rarely exact, so check it:

1. Press **Sync…**. The video now moves on its own: step it with **◀ frame**, **frame ▶**,
   **−1 s**, **+1 s** or the slider to a moment you can also find in the log: takeoff, a
   quick roll, a camera trigger (CAM on the map), the props starting.
2. Click that moment on a plot, so the cursor is on it.
3. Press **Sync: this frame is at the cursor**.

Or set the log time at which the video starts, in seconds of the log's own time: drag it or type
it, and the video shows the frame it puts at the cursor; Enter syncs. Once synced, the line
reads **Synced**. When the cursor is before or after the video, the nearest frame is shown
dimmed, with how long until it starts or since it ended.

### Sound

A video's sound plays with playback (▶), from the cursor, at speeds of 2× or slower (sped up or
slowed down with its pitch kept); faster, or backward (◀), playback is silent. While it plays,
playback keeps time by the sound, so the two stay together; clicking a plot to move the cursor
starts the sound again from there. Each start holds the cursor for the moment the sound takes to
begin. If it doesn't begin within two seconds, playback goes on silent until you press ▶ again.
If Strake can't open the sound device, the pane says so, and Strake tries again at the next ▶.
Five seconds after the sound stops (paused, or the pane hidden), Strake lets the sound device
go, and opens it again at the next ▶. The pane's **Sound** menu has the volume, with a speaker
to its left: click the speaker to mute or unmute the sound (the palette has *Mute the video's
sound*). At no volume the speaker shows muted, and unmuting plays at full volume. Moving the
volume unmutes it. It plays only while the Video pane is shown, and not while syncing.

### Overlay

The pane's **Overlay** menu draws the log over the video, at the time shown, as ArduPilot's
[Video Overlay](https://firmware.ardupilot.org/Tools/WebTools/VideoOverlay/) WebTool does. It
has two layers:

- The **HUD**: the HUD pane's symbology (pitch ladder, heading tape, speed and altitude
  tapes, mode, arming, waypoint, home, throttle) over the whole picture, always beneath
  everything else. It is switched on or off, not moved or sized. Its color and brightness
  are at the bottom of the menu, shared with the HUD pane.
- **Widgets** you place on the picture, above the HUD, in the order you stack them.

**Show the overlay** turns both on or off. **Start from** sets up a ready-made layout to
adjust: **HUD** alone; **OSD**, an FPV-style display with battery and time at the top and
speed, altitude, mode and messages along the bottom, inside the graphics-safe area;
**HUD and telemetry**, the HUD with the track, an altitude graph and the battery clear of
its readouts; or **Data**, no HUD but the track, an altitude graph, flight data and
messages. A layout's fields are matched to the log (`GPS.Spd` or `VFR_HUD.groundspeed`,
and so on).

The widgets are:

- **Flight data**: one item of the vehicle's state, read from whichever messages the log
  has: ground speed, airspeed, altitude above home or sea level, climb rate, heading,
  flight mode, armed or disarmed, throttle, distance to home, waypoint, load factor, roll or
  pitch. Units follow the **Units** setting.
- **Time**: as the **Time** setting writes it.
- **Battery**: voltage, current, used and remaining.
- **Value**: any field (`GPS.Spd`) or expression the plots take, with a label of your own,
  and its unit. A discrete field (a mode, a GPS status) shows the value's name.
- **Graph**: one or more fields or expressions over the last seconds (30 at first),
  scrolling as the video plays, with their range at the left and their values now at the
  right.
- **Plot values**: the active plot's series of this log, in their colors, at that time. A
  discrete field shows the value's name. Plot what you want shown, then click that plot.
- **Map**: the track, north up, with the vehicle on it pointing where it heads. The track
  flown so far is bright and the rest dim, and a ring marks where it began.
- **Messages**: the log's text messages as they come (the last few seconds of them),
  warnings in amber and errors in red.
- **Text**: a caption of your own, on one line or more, with values written in: `Alt
  {BARO.Alt:1} m` writes BARO.Alt with one decimal; `{GPS.Spd*3.6}` writes any expression
  the plots take. `{{` and `}}` write braces.
- **Group**: widgets placed, moved and sized as one ([Groups](#groups)).
- **Script**: drawn by a script of your own ([Script widgets](#script-widgets)).
- **RC sticks**: the pilot's sticks, as the HUD's **Sticks** band draws them ([HUD](#hud)),
  in the transmitter mode you choose in the widget's options.

The quickest way to show a field: drag it from **Fields** onto the video. Dropped on a
graph, it becomes another line of the graph; anywhere else, a Value widget where it was
dropped.

The HUD's attitude and tapes interpolate between log samples (heading and roll the short
way round), so the HUD moves smoothly at the video's frame rate instead of stepping at the
log's rate. Values written as numbers show the sample at or before the
time, as the plots' cursor does.

#### Editing the layout

**Edit layout** (in the Overlay menu, or the palette) opens a panel beside the video:

- **Add** a widget, **Undo** and **Redo** any change (Ctrl+Z, Ctrl+Shift+Z or Ctrl+Y),
  and **Done** (or Esc) to stop editing. Hiding the overlay also stops editing.
- **Layers**: the widgets, front at the top, with the HUD always at the bottom. Click one
  to select it, tick its box to show or hide it, and drag it up or down to put it in front
  of or behind others.
- The selected widget's options:
  - its order (**To front**, **Forward**, **Backward**, **To back**), **Duplicate** and
    **Delete**;
  - what it shows;
  - its **Color** (near white unless set; Plot values use their series' colors), a **Dark
    box** behind it, and whether its text sits left, center or right;
  - its place and size, in percent of the picture.

On the video, click a widget to select it, and drag it to move it. The selected widget has
eight handles to resize it from any side or corner. Text grows or shrinks to fill its box.

A widget you move or resize snaps to:

- the picture's edges and center;
- the action-safe and graphics-safe areas, 3.5% and 5% in from each edge (EBU R 95). The
  graphics-safe area is outlined while editing;
- the other widgets' edges and centers.

A line shows what it snapped to. Hold Alt to place it freely.

**Snap to grid**, at the top of the panel, uses a grid instead: 12 columns by 12 rows at
first, up to 48 each. A widget you move or resize then always lands on a grid line. The grid
shows only while editing, and a saved layout keeps it. The arrow keys still move by pixels.

While editing:

| Key or mouse | Does |
|---|---|
| Shift + click a widget | Add it to the selection, or take it out |
| double-click a group | Edit the widgets in it |
| right-click a widget | Order, Duplicate, Group, Ungroup, Hide and Delete |
| ← ↑ → ↓ | Nudge the selected widget 1 pixel |
| Shift + arrow | Nudge the selected widget 10 pixels |
| Delete | Delete the selected widget |
| Ctrl+D | Duplicate the selected widget |
| Ctrl+G / Ctrl+Shift+G | Group the selected widgets / ungroup |
| Ctrl+] / Ctrl+[ | Move the selected widget forward / backward one layer |
| Ctrl+Shift+] / Ctrl+Shift+[ | Move the selected widget to the front / back |
| Ctrl+Z | Undo |
| Ctrl+Shift+Z, Ctrl+Y | Redo |
| Esc | Clear the selection; with nothing selected, leave the group, then stop editing |

On a Mac, use ⌘ for Ctrl.

Nothing on the video moves or responds to the mouse outside editing.

#### Groups

A group holds widgets that belong together, as WebTools' sub-grids do. Move or resize the
group and everything in it follows; hide, duplicate or delete it as one widget.

- To make one, Shift+click the widgets, on the video or in **Layers**, and press Ctrl+G. Or
  **Add** an empty **Group** and fill it.
- To edit the widgets in it, double-click it, or use **Edit its widgets**. A dashed line
  marks the group, and **Layers**, **Add** and the grid are then the group's own. Esc,
  **Leave the group**, or a click outside goes back.
- **Ungroup** puts its widgets back on the picture where they are.

A group can hold other groups. Widgets selected together, without a group, also move together.

Widgets are placed on the picture itself, not on the pane, so the overlay looks the same
whatever the pane's size, letterboxed or not, and in an export of any size. The layout is
remembered. **Save layout…** writes it to a file (JSON) and **Load layout…** reads one back, to
reuse a layout with other videos or share it. The palette has *Show/Hide the video overlay*,
*Show/Hide the HUD over the video*, *Snap the video overlay to a grid*, each widget's
*Show/Hide*, *Bring … to the front* and *Send … to the back*, each kind as *Add a … widget*,
*Group the selected widgets*, each script's *Edit the script of …*, each group's *Edit the
widgets in …* and *Ungroup …*, each layout as *Start the video overlay from …*, and *Edit the
video overlay's layout*.

#### Script widgets

A script widget draws anything the other widgets don't: a dial, an attitude indicator, a bar,
a warning that shows above a limit. It is the counterpart of WebTools' sandbox widget. **Add**
a **Script**, which starts as a dial, then **Edit script…**. The video shows each change as
you type. **Start from**, in the editor, has examples: Dial, Attitude, Bar and Time.

A script is JavaScript. The top of it names the log fields it reads and the options it has.
Its function `draw(ctx, now)` draws one frame:

```js
const speed = field("GPS.Spd");
const limit = option("Limit", 15);

function draw(ctx, now) {
    ctx.fillStyle = speed.at() > limit ? "red" : "white";
    ctx.font = ctx.height * 0.8;
    ctx.textBaseline = "top";
    ctx.fillText(speed.text(), 0, 0);
}
```

At the top:

- `field(expression)` reads a field, or any expression the plots take. It gives:
  - `at(t)`: the value at a time, the sample at or before it. `NaN` if there is none.
  - `smooth(t)`: the value between the two samples around it, for things that move.
  - `text(t)`: the value written with its unit, or a discrete value's name.
  - `range(from, to, points)`: `[time, value]` pairs, thinned to about `points` of them (300
    if left out).
  - `min`, `max` and `unit`.

  Times are in seconds of the log. Left out, `t` is the time shown.
- `option(name, value)` is a setting for the panel, with its value at first: a number, a text,
  `true` or `false`, or a color written `"#rrggbb"`.

`now` has the time shown and the vehicle's state, from whichever messages the log has. A value
the log lacks is `null`:

| | |
|---|---|
| `t`, `time`, `utc` | Seconds of the log; as the Time setting writes it; UTC in milliseconds, for `new Date(now.utc)` |
| `roll`, `pitch`, `heading` | Degrees |
| `groundSpeed`, `airspeed`, `climb` | m/s |
| `altitude`, `altitudeMsl` | Meters above home, above sea level |
| `throttle`, `loadFactor` | Percent, g |
| `homeDistance`, `homeBearing` | Meters, degrees |
| `volts`, `amps`, `mAhUsed`, `batteryPercent` | Battery |
| `mode`, `armed` | Text, `true` or `false` |

`ctx` works as a web page's canvas does, with these of its calls:

- Properties: `width`, `height`, `fillStyle`, `strokeStyle`, `lineWidth`, `globalAlpha`, `font`
  (a size, or `"20px"`; the letters are always the overlay's), `textAlign`, `textBaseline`.
- Shapes: `beginPath`, `moveTo`, `lineTo`, `arc`, `ellipse`, `rect`, `quadraticCurveTo`,
  `bezierCurveTo`, `closePath`, `fill`, `stroke`, `fillRect`, `strokeRect`.
- Text: `fillText`, `measureText`.
- Placing: `save`, `restore`, `translate`, `rotate`, `scale`.

Colors are `#rgb`, `#rrggbb`, `#rrggbbaa`, `rgb(…)`, `rgba(…)`, or a common name. Sizes are in
units of 1/540 of the picture's height, so a script draws the same at any size. An outline
within another is filled, not cut out.

The script starts anew for each frame: a variable changed in one frame is not kept for the next.
`new Date()` gives the frame's time, not the computer's. Draw from the time and the fields
alone. The pane and an export then show the same.

WebTools' sandbox scripts don't run in Strake: they are web pages that load libraries from the
internet. The widgets WebTools comes with open as Strake's own ([below](#webtools-layouts)).

**Scripts from others.** A script that comes with a layout file doesn't run until you allow it.
Until then a message is drawn in its place. Select the widget, choose **Review script…**, read
it, and press **Allow this script to run** if you trust it. A script changed since you allowed
it, other than by you in the editor, must be allowed again.

A script that runs can read the log shown and draw in its own box. It has no way to reach your
files, the network or other programs. Strake stops one that takes too much time or memory, and
shows the error in its box.

#### WebTools layouts

**Load layout…** also opens the files WebTools' Video Overlay saves. A layout replaces the one
you have (**Undo** brings it back). A widget saved by itself is added. The grid, the places and
the sub-grids are kept, and the widgets WebTools comes with become Strake's:

| WebTools | Strake |
|---|---|
| Value | A text with its label and the value, its decimals and scale factor kept |
| Graph | A graph of the same field and time. It shows the time up to now; WebTools' also shows the time ahead |
| Attitude gauge | A script widget: the Attitude example |
| Time | A script widget: the Time example, with the same format |
| Subgrid | A group |

Colors too dark for Strake's dark boxes become Strake's own. The values shown are the samples
at or before the time; WebTools' are between the samples.

A widget whose script someone wrote or edited can't be opened. A caption with its name marks its
place, and a notice names it. Strake doesn't run or keep any script from a WebTools file.

**Save for WebTools…**, in the Overlay menu, writes a layout the web tool opens (**Load** there).
It holds the shown widgets that WebTools has a match for:

- Value and Flight data, as values. Flight data is in meters and m/s, whatever **Units** says.
  Flight mode, arming, waypoint, distance to home and load factor aren't single fields, and are
  left out.
- Text with one value in it, as a value. The rest of the text is its label.
- Graph, with its first line.
- Battery, as a sub-grid of voltage and current.
- Time, as time since boot or in UTC. WebTools has no local time, and none from the log's start.
- The Attitude and Time script examples, and groups.

A value must be a field, or a field times a number, of a DataFlash log. Have the log open when
you save: WebTools needs to know which messages have instances (`GPS[0]`). WebTools places
widgets in whole cells, none over another, so some may move or shrink. A notice names what was
left out: the HUD, the map, messages and scripts of your own among them. Keep the layout with
**Save layout…** as well: that file holds everything.

### Exporting the video with its overlay

**Export…** in the pane saves the video with the overlay drawn in, as an MP4 (H.264, with
the sound as AAC). Choose:

- **Range**: the whole video, or the time the plots show (where it overlaps the video).
- **Size**: as recorded, 1080p or 720p (the shorter side; never larger than recorded).
- **Quality**: High, Medium or Smaller file.
- **Sound**: keep the video's sound, or leave it out.

Then **Export video…** asks where to save it. The overlay is drawn as the pane shows it, in
the same place on the picture at any size. With the overlay switched off (or nothing in it
shown) the panel says so, and the export is the video alone, cut to the range. If a value is
still being read, the export waits for it. Frames are drawn on all of the computer's cores
while FFmpeg encodes. A bar shows the progress, also in the status bar while the pane is
hidden or another log is shown, and says when FFmpeg is finishing the file; **Cancel**
stops and deletes the part written. The export carries on if the video or log is closed.
FFmpeg's x264 encoder is used where FFmpeg has it (most builds), else OpenH264, else
MPEG-4.

[Manual](README.md) · Next: [Events, parameters and other panes](panes.md).
