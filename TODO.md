# TODO

## Now

### message export gap

> mission planner's log reviewer has a data table view that can be filtered by message and exported to csv. i think we essentially replicate
  this, if not exceed it, via plot exports of specific messages. is there a genuine gap?

○ Thought for 8.3s (Cross-referencing codebase implementations reveals specific functional gaps alongside areas where the current archit...)
● Explored 6 files (plot_export.rs, dump.rs, convert.rs, +3) (ctrl+o to expand)

▸ Thought for 13s, 1.3k tokens

  For numeric analysis and plotting workflows, Strake's plot CSV export (crates/strake/src/plot_export.rs) already exceeds Mission Planner
  — it aligns arbitrary series across multiple messages and logs onto one time column, supports derived math expressions, includes units
  in headers, and exports either the visible zoom window or the full log.

  That said, there are three genuine gaps in the GUI compared to Mission Planner's data table:

  1. Non-numeric columns (Str and Array) are invisible and unexportable in the GUI

  • crates/strake/src/browser.rs:92-106 filters out every non-numeric column (t.columns[i].as_num().is_some()), and
  crates/strake/src/plot_export.rs:12 only exports f64 series.
  • Any message with string or array fields (VER, FILE, UNIT, MULT, NAMED_VALUE_FLOAT.name, PARAM_VALUE.param_id, MAVLink array fields,
  ISBD raw samples, etc.) loses those columns in the GUI — and messages with only non-numeric fields don't appear in the Fields tree at
  all.
  • Notably, the CLI already solves this: strake-dump LOG MSG [FIELD...] (crates/strake/src/bin/dump.rs:26-43) exports all Num, Str, and
  Array columns via Column::display(r).

  2. High friction to export a whole message

  • Exporting a wide message (GPS, XKF1, XKF4, CTUN, RCOU, BAT — often 15–25 fields) via Plot Export requires clicking every field one by
  one onto a plot just to export it, then clearing the plot.
  • A right-click "Export message as CSV…" on any message header in crates/strake/src/browser.rs (reusing strake-dump's write_csv,
  optionally respecting the current view range) would close both Gap #1 and Gap #2 with very little code.

  3. Row-level packet inspection & value-based filtering

  • crates/strake/src/messages.rs only covers MSG/STATUSTEXT, EV, ERR, MODE, and PARM — not general telemetry messages.
  • What plots don't replace when debugging firmware or sensor glitches:
      • Seeing every field of a single message row side-by-side at the cursor (including exact uninterpolated values, raw TimeUS,
      bitmasks/flags, and packet-to-packet cadence) without plotting 20 fields.
      • Filtering rows by condition (e.g., every GPS row where Status < 3, or every XKF4 row where SS != 0) and clicking a row to jump the
      plot cursor there.


  Summary

  • For CSV export alone: Plot Export is already stronger for cross-message/expression workflows; the only real gap is one-click full-
  message CSV export (including Str/Array columns), which you already have in strake-dump and just isn't surfaced in the GUI.
  • For interactive debugging: A message table / raw row inspector (synced to cursor_t, supporting all column types) is a genuine
  capability gap if your target audience includes firmware/ArduPilot developers who currently rely on Mission Planner's table view to
  inspect raw packets.

### other capability gaps

> are there other gaps vs mission planner, mavexplorer, or plot.ardupilot.org?

○ Thought for 14.6s (Missing playback, scatter plot, HUD, log trimming, condition filtering, and video sync features inside `state.rs`...)
● Explored 10 files (map.rs, view3d.rs, spectrum.rs, +7) (ctrl+o to expand)

  Strake already covers — and in several areas (built-in Filter Review, PID Review, MAGFit, Log Finder, multi-log comparison) surpasses —
  all three tools. Beyond the data table / full-message CSV export, here are the real functional gaps compared to each:

  High-value gaps (commonly used in log review)

  1. Flight playback / timeline scrubbing + HUD (plot.ardupilot.org, Mission Planner)
      • Strake has a static cursor (cursor_t) that you click to move, but no Play / Pause / speed multiplier (0.5×, 1×, 2×, 5×) to watch
      the flight unfold on the Map, 3D view, and plots simultaneously.
      • plot.ardupilot.org also pairs playback with an artificial horizon / attitude HUD
      (roll/pitch/heading/airspeed/groundspeed/altitude/climb rate/mode/battery at the cursor), which makes diagnosing attitude upsets and
      crash sequences much faster than reading numbers off plots.
  2. XY / scatter plotting (MAVExplorer, plot.ardupilot.org)
      • All plots in Strake are value vs. time.
      • MAVExplorer (graph X:Y / scatter) and plot.ardupilot.org let you plot one field against another — e.g., Airspeed vs. Throttle,
      Current vs. Throttle, Mag X vs. Mag Y (compass sphere/circle check), Roll vs. Lateral Accel, or Motor PWM vs. RPM.
  3. Condition / gating filters on expressions (set condition in MAVExplorer)
      • MAVExplorer lets you globally or per-graph filter samples by a boolean condition (e.g. set condition "BARO.Alt > 10" or ATT.Roll
      where MODE.Mode == 10) so stats, plots, and exports exclude ground/disarmed/transition periods.
      • Strake's expr has comparison/boolean operators (>, ==, &&, !), so you can approximate masking with expr * (cond) (which zeroes out
      rather than omitting samples), whereas true where(x, cond) → NaN masking would cleanly hide/exclude samples from plots and range
      stats.
  4. Log trimming / slicing by time range (MAVExplorer save, Mission Planner)
      • MAVExplorer can save the currently zoomed time window (or a condition-filtered slice) back out to a smaller .bin / .tlog file.
      • Very useful when sharing a 2-minute incident out of a 45-minute 200 MB log (especially paired with Strake's existing anonymize
      feature).
  5. Real 3D terrain / satellite imagery in 3D View (plot.ardupilot.org)
      • plot.ardupilot.org uses CesiumJS to drape the 3D flight path over real elevation terrain and satellite imagery (crucial for seeing
      terrain clearance / CFIT / landing flare height).
      • Strake's crates/strake/src/view3d.rs is a lightweight CPU-projected local-ENU wireframe + altitude curtain — fast and offline-
      friendly, but without terrain or ground imagery.


  Moderate / workflow-specific gaps

  6. Live / streaming .tlog or MAVLink connection (MAVExplorer, Mission Planner)
      • Strake is strictly post-flight (file-based). MAVExplorer can tail a growing log or connect to a live MAVLink stream; Mission
      Planner integrates log review directly with live telemetry / log download from the FC over USB/MAVLink.
  7. Scriptable / interactive console & custom user-defined presets in GUI (MAVExplorer)
      • Strake loads mavgraphs.xml presets (crates/strake/src/presets.rs), but doesn't have a GUI flow to save the current plot (and its
      axes/expressions) as a new custom preset, nor an interactive REPL for ad-hoc queries (dump, param diff, stats, reload).
  8. Range / delta measurement ruler on plots (Mission Planner, plot.ardupilot.org)
      • In Strake, zooming shows stats for the visible range, and clicking places one cursor. There isn't a two-point A→B delta
      measurement tool (Δt, Δy, slope/rate, min/max/avg between two markers) without zooming into that exact window.
  9. Geotagging / camera trigger & photo inspection (Mission Planner, plot.ardupilot.org)
      • Mission Planner and plot.ardupilot.org can plot CAM / TRIG camera events on the map and export geotagged imagery; Strake's map
      plots track + GPS + mission/fence/rally, not CAM/TRIG markers or arbitrary event pins on the map.
  10. UTC / wall-clock X-axis toggle (plot.ardupilot.org, Mission Planner)
      • Strake shows Date (UTC) in Info and relative seconds (MM:SS) on the plot X-axis. When correlating a log with external video, ADS-B,
      air-traffic logs, or ground-station timestamps, a toggle to display UTC wall-clock time on the X-axis and cursor readout is
      frequently missed.


  Intentional non-gaps (where Strake is already ahead)

  • WebTools integration: Filter Review, PID Review, and MAGFit are built directly into Strake (none of Mission Planner, MAVExplorer, or
  plot.ardupilot.org bundle all three natively).
  • Multi-log overlay with time alignment (e.g. comparing two flights or .bin + .tlog side-by-side).
  • SD card / folder triage (LogFinder) and built-in log anonymization.

  If you're prioritizing what closes the biggest everyday gaps for ArduPilot users, the highest ROI items are: (1) one-click full-message
  CSV export + raw row table, (2) Play/Pause scrubbing + compact HUD, (3) where(x, cond) NaN-masking + XY scatter plots, and (4) saving a
  zoomed time slice to .bin.

### Needs testing in the GUI (2026-12-20)

- **Spectrum filter sim on a worker:** drag a throttle-tracked notch in the FFT view on a long log. The UI should stay smooth, with the simulated line and the Bode-at-cursor catching up a moment after the drag.
- **Map caching:** pan, zoom, resize the pane, change the plots' range and the color mode; the track and GPS traces must follow each change and stay put while only the cursor moves.
- **Dialogs:** Preferences, plan export (File → Export) and Help open centered at a set width; Preferences and plan export dim the window and close with Esc, × or a click outside.
- **One log selector:** with two or more logs open, the menu bar's Log menu switches every pane; the panes have no log menus of their own.
- **Info layout:** Log, then Flight, then (with several logs) Plot time offset, Health, Contents.
- **Review fixes (2026-12-20):** dragging Plot time offset stays smooth on a long log; Parameters pane opens without a hitch (descriptions load a moment later) and filters as before; Help: Esc in Preferences or plan export closes only that dialog; MAGFit "As logged" stays selected; Messages: long lines are one line, whole on hover; Info: Hardware/Stream stats/Message statistics stay open across logs; Spectrum PNG of the "too few segments" view saves at once.

## Later

### Live link to Glareshield during log review

Strake serves a WebSocket that Glareshield connects to like any MAVLink bridge, so the GCS dashboard (HUD, map, widgets) shows the vehicle state at Strake's cursor.

- **What exists:**
  - Glareshield's WebSocket link takes raw binary MAVLink frames, with JSON on a separate text channel.
  - Glareshield has a read-only replay mode (`src/mavlink/replay.ts`). It drops every send and can clear what's shown when a seek goes backwards.
  - Strake loads MAVLink definitions at runtime, so encoding frames is cheap to add.
- **Leaning toward:** a "log review" link type in Glareshield that reuses the replay behavior.
  - Binary frames carry the state at the cursor; text messages carry `hello` / `seek` / play state.
  - The alternative is Strake pretending to be a live vehicle, which needs no Glareshield changes but would let Glareshield offer arming and other live controls.
- **Data:**
  - A `.tlog` forwards its original frames.
  - A `.bin` needs DataFlash → MAVLink translation: ATT→ATTITUDE, POS/GPS→GLOBAL_POSITION_INT / GPS_RAW_INT, MODE/ARM→HEARTBEAT, BAT→BATTERY_STATUS, VIBE→VIBRATION, RCOU/RCIN, MSG→STATUSTEXT, CMD→mission, and so on.
- **Open questions:**
  - Sync one way or both? (Glareshield seeks or map clicks moving Strake's cursor.)
  - Scrubbing, real-time playback (Strake needs a play control), or both?
  - Localhost only at first, or `wss://` with a pairing token for phones and tablets?
  - Should each open log get its own system id, putting several flights on one Glareshield map?
