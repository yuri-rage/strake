# Map, 3D view, HUD and video

## Map

![The map with a SITL flight's mission, fence and rally points](img/map-plans.png)

The map shows the flight track over OpenStreetMap, satellite (Esri) or topographic
(OpenTopoMap) tiles. The vehicle marker, the 3D view's model seen from above (with a caret
ahead of a multirotor, rover, sub or blimp, whose shape reads the same both ways), follows
the cursor; click the track to move the cursor to that moment.

- **Color** the track by flight mode, altitude, speed, or any expression (**Expression…**
  opens a box for it). Colored by mode, click a mode in the legend to zoom the plots to it,
  as a click on a plot's mode band does; click again for its next stretch.
- **Layers** picks the base map and turns GPS traces, photos and [notes](panes.md#notes) on
  or off. A note is a pin where the vehicle was at its start: hover to read it, click to go
  to it.
- The track is **bold** for the time range shown in the plots and faint elsewhere. Zoom the
  plots to pick out part of a flight.
- **GPS traces** draw each GPS receiver's own positions (GPS1 thin blue, GPS2 pink) over
  the same range, so disagreements stand out.
- **Follow** keeps the vehicle in view as the cursor moves. **Fit** frames the track.
- Wheel zooms, drag pans.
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
- **Plans → Export…** saves any versions as `.waypoints` files, which Mission Planner and
  QGroundControl open.

| Shape | Means |
|---|---|
| bold track | The vehicle over the plots' time range, colored by mode or as chosen |
| faint track | The rest of the flight |
| thin blue / pink lines | GPS1 / GPS2's own positions over the plots' range |
| numbered circle | Mission waypoint (navigation command) |
| numbered square | A command with a position the vehicle doesn't fly to (ROI, set home, …) |
| red outline | Fence inclusion area |
| shaded orange | Fence exclusion area |
| red cross | Fence return point |
| dashed red circle | Circle fence from parameters while the fence is off (solid when on) |
| R1, R2 diamonds | Rally points |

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
  curtain, start on ground).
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

  The readout still gives the logged altitude.
- **Plot terrain** samples the elevation data along the track and plots it as `DEM.Alt`,
  beside `TERR.TerrH` when the log has it.
- **Reset view** puts the camera back.
- The **curtain** drops from the track to the ground, and the readout adds height above
  ground.
- **The vehicle** is a model of its type: multirotor (arms and props laid out as its
  `FRAME_CLASS` and `FRAME_TYPE` say, coaxial pairs one above the other), helicopter,
  plane (a quadplane with its lift motors on booms), rover, boat, ROV or blimp.
  - **Props** turn with their motor's output at the cursor (`RCOU`, from `SERVOn_FUNCTION`):
    a disc colored by output, from teal at low output through amber to red at full, or blades standing still at zero. An output that isn't logged shows a gray disc.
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

Above it, **Terrain** shows the ground behind the symbols (elevation, imagery, wireframe, as
in the 3D view) and **Symbology** sets their color and brightness. Under those, a line reads
out the time and the battery. The units for speed and distance are in **Preferences →
Appearance**.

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
`brew install ffmpeg`, `winget install ffmpeg`. On macOS, Homebrew's and MacPorts' are
found too when Strake is started from the Finder or the Dock (which don't pass on the
shell's `PATH`). Frames are shown at up to 1280 pixels on their longer side.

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

Or type the log time at which the video starts, in seconds of the log's own time. Once
synced, the line reads **Synced**. When the cursor is before or after the video, the nearest
frame is shown dimmed, with how long until it starts or since it ended.

### Overlay

The pane's **Overlay** menu draws the log over the video, at the time shown, as widgets you
place on the picture. **Show the overlay** turns it on or off; below it, each widget has a
checkbox. The overlay starts with these, the HUD shown and the others ready to switch on:

- **HUD**: the HUD pane's symbology (pitch ladder, heading tape, speed and altitude, mode,
  arming, waypoint, home, throttle), drawn clear over the picture. Its readouts keep their
  dark boxes. Its color and brightness are set at the bottom of the menu, shared with the
  HUD pane.
- **Time**: as the **Time** setting writes it.
- **Battery**: voltage, current, used and remaining.
- **Plot values**: the active plot's series of this log, in their colors, as they stand at
  that time. Plot what you want shown, then click that plot to make it the active one.

**Add** puts more on the video:

- **Value**: any field (`GPS.Spd`) or expression the plots take, with a label of your own,
  and its unit. A discrete field (a mode, a GPS status) shows the value's name.
- **Graph**: one or more fields or expressions over the last seconds (30 at first),
  scrolling as the video plays, with their range at the left and their values now at the
  right.
- **Map**: the track, north up, with the vehicle on it pointing where it heads. The track
  flown so far is bright and the rest dim, and a ring marks where it began.
- **Messages**: the log's text messages as they come (the last few seconds of them),
  warnings in amber and errors in red.
- **Text**: a caption of your own, on one line or more.

#### Editing the layout

**Edit layout** (in the Overlay menu, or the palette) shows each widget's box and name on
the video. Drag a widget to move it, and drag its bottom-right corner to resize it. Text is
sized to fill its box, so a bigger box gives bigger text. Click a widget for its options:

- What it shows: the label and expression, the decimals (as the plots write them, or a
  number of your choosing), a graph's lines and colors and how many seconds it spans, or how
  many messages to show.
- **Color** (near white unless set), **Dark box** behind it (on at first, except for the
  HUD), and whether its text sits at the left, center or right.
- Its place and size, in percent of the video, to set exactly.
- **Bring to front** (widgets are drawn in order), **Duplicate** and **Delete**.

**Done** (or Esc) stops editing. Nothing on the video moves or responds to the mouse
otherwise.

Widgets are placed on the picture itself, not on the pane, so the overlay looks the same
whatever the pane's size, letterboxed or not, and in an export of any size. The layout is
remembered. **Save layout…** writes it to a file (JSON) and **Load layout…** reads one
back, to reuse a layout with other videos or share it; **Reset layout** returns to the
first four widgets. The palette has each widget as *Show/Hide … over the video*, each kind
as *Add a … widget to the video overlay*, and *Edit the video overlay's layout*.

### Exporting the video with its overlay

**Export…** in the pane saves the video with the overlay drawn in, as an MP4 (H.264, with
the sound as AAC). Choose:

- **Range**: the whole video, or the time the plots show (where it overlaps the video).
- **Size**: as recorded, 1080p or 720p (the shorter side; never larger than recorded).
- **Quality**: High, Medium or Smaller file.
- **Sound**: keep the video's sound, or leave it out.

Then **Export video…** asks where to save it. The overlay is drawn as the pane shows it,
in the same place on the picture at any size. A bar shows the progress; **Cancel** stops and deletes the part written.
FFmpeg's x264 encoder is used where FFmpeg has it (most builds), else OpenH264, else
MPEG-4.

[Manual](README.md) · Next: [Events, parameters and other panes](panes.md).
