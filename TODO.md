# TODO

## Now

### Gaps against Mission Planner, MAVExplorer and plot.ardupilot.org (2026-12-20)

Checked against the code. Strake is already ahead on the tuning tools, multi-log overlay, Log finder and anonymizing. Roughly in order of value:

- **Save a time slice, rest:** `.bin` is done (File → Export, `strake-convert slice`). Still to do: `.tlog` slices (needs the parameter and mission state from before the range, as MAVLink); slicing by a condition's time span.
- **Terrain, rest:** the 3D view has streamed terrain (TitanPlanner's approach: quadtree from zoom-9 roots split to ~1 texel per pixel, parent drawn until its 4 children are ready, skirts, fog; Terrarium or ArduPilot SRTM; Esri imagery or shaded; wireframe; CPU wireframe under glow). Still to do:
  - HUD terrain background: done (optional `Terrain` toggle in the HUD toolbar; streamed terrain from the vehicle's position and attitude under the HUD symbols, with translucent vignette and backed readout boxes on wgpu, CPU wireframe under glow)
  - track vertical offset: done (`Start on ground` checkbox in the 3D view shifts the track, camera center, glyph, and `agl=` readout so the track starts on the terrain)
  - DEM height vs TERR.TerrH: done (`Plot terrain` button in the 3D view samples the selected DEM along the track on a worker thread and plots `DEM.Alt` alongside `TERR.TerrH` when present)
- **Not planned for now:** live MAVLink or a growing tlog (Strake is post-flight; the Glareshield link covers live display), a REPL.

### Needs testing in the GUI (2026-12-20)

- [x] **3D terrain (2026-12-20):** 3D view with Terrain on: tiles stream in coarse first and sharpen without holes as you zoom in, orbit and pan; a low pitch shows hills on the horizon fading into the sky; switch Terrarium/SRTM (SRTM downloads 1° cells of a few MB, once) and Satellite/None (shaded relief); Wireframe; Vertical scale exaggerates terrain and track together; the track and curtain are hidden behind hills; the curtain reaches the ground; agl= in the readout. Under OpenGL (`STRAKE_RENDERER=glow`): wireframe terrain, no imagery menu. Offline: cached areas still draw; a ⚠ in the toolbar explains failures. Memory and frame rate after a few minutes of flying around.

- **3D track offset & DEM profile (2026-12-20):** With Terrain on in the 3D view, toggle **Start on ground** — the track start should sit on the ground, its hover tooltip should show the applied meter offset, and `agl=` should reflect the shift. Click **Plot terrain** — `DEM.Alt` (meters) should plot on the active plot alongside `TERR.TerrH` (if logged); switching Terrarium/SRTM and clicking again should update `DEM.Alt`.

- **HUD terrain background (2026-12-20):** View → HUD → toggle Terrain on. The horizon and hills should line up with the pitch ladder and tilt with roll during banked turns/climbs; switch Terrarium/SRTM, Satellite/None, and Wireframe; verify readout boxes and green symbols stay legible over bright terrain/sky; verify both HUD and 3D view can have Terrain on at once without interfering. Under OpenGL (`STRAKE_RENDERER=glow`): wireframe terrain.

- **Playback and HUD (2026-12-20):** ▶ / ⏸ and speed (top right) or Space; the plots page along, the map, 3D view, Rows and HUD follow; stops at the log's end, starts over from there. View → HUD (beside Map): compare with Glareshield's at a few moments (copter, plane, rover; banked, climbing); the pitch ladder must stay out from behind every box; DISARMED before arming; WP n/total in pre-4.6 logs (from CMD rows) and 4.6+ (MISE).
  - fixed: playback cursor is now high-contrast (bright green while playing, bright red when stopped, thicker stroke)
  - fixed: during active playback, hover time is ignored/cleared so moving the mouse doesn't fight the playback cursor
  - fixed: HUD heading tape y/height/label positions now scale with `ts` so digits aren't cropped at the bottom
  - fixed: HUD flight path marker is hidden when ground speed is < 0.5 m/s so it doesn't clutter the waterline
  - might be nice to mirror Glareshield's HUD elements 100%, including the waypoint indication
  - units are always metric. i don't know about adding a unit converter, as it intentionallyadulterates log data - let's plan this a little before making changes

- **Spectrum filter sim on a worker:** drag a throttle-tracked notch in the FFT view on a long log. The UI should stay smooth, with the simulated line and the Bode-at-cursor catching up a moment after the drag.
  - fixed: added visible `N1`/`N2` grab handle pills at the top of draggable notch lines on the FFT, widened the grab tolerance to 10 px, highlighted the line on hover, and added a hint in the Filter sim bar
- [x] **Map caching:** pan, zoom, resize the pane, change the plots' range and the color mode; the track and GPS traces must follow each change and stay put while only the cursor moves.
- **Dialogs:** Preferences, plan export (File → Export) and Help open centered at a set width; Preferences and plan export dim the window and close with Esc, × or a click outside.
- **One log selector:** with two or more logs open, the menu bar's Log menu switches every pane; the panes have no log menus of their own.
  - plots do not change, likely by design, but that could be slightly confusing (not sure how to address this, as changing it would likely impact the ability to overlay fields from multiple logs)
- [x] **Info layout:** Log, then Flight, then (with several logs) Plot time offset, Health, Contents.
- **Rows pane (2026-12-20):** View → Rows, or right-click a message in Fields → Show rows. Pick messages (typing narrows the list), conditions (`Status < 3`, `GPS.Status < 3 && BAT.Volt < 11`; a bad one shows its error and keeps the last rows), Plots' range, the cursor row highlighted and followed, a click centers the plots there, hover on an enum/bitmask cell names it, wide messages scroll sideways.
  - fixed: Rows now has a field picker (`All fields` or a single field) in the toolbar, single-field CSV export, and right-click → Show rows on individual fields in Fields
- [x] **Message CSV export:** Fields → right-click a message → Export CSV (whole log / plots' range), and Rows → Export CSV (the rows shown). Every column, text and arrays included, full precision, time on the plots' timeline. VER/FILE (no plottable fields) now show in Fields.
- [x] **`where(x, cond)`:** e.g. `where(BAT.Curr, GPS[0].Status >= 3)` leaves gaps in the plot, range stats and plot CSV.
- [x] **Time: Boot / UTC / Local (2026-12-20):** under the plots. Axis grid lines on round clock times at every zoom (ms up to hours); cursor readout (hover: date and zone), plot hover label, legend cursor column, Messages and Rows time columns follow it; a log without GPS time says so and stays on boot time. Check a log that crosses a DST change, and two logs with a plot time offset.
- **A/B ruler (2026-12-20):** Shift+click A, then B (a third starts over); dashed lines and shading on every plot; the table under each plot (values at A/B, Δ, Δ/s, min/max/mean between) scrolls sideways on a narrow plot; × or Esc clears (Esc while typing in a series editor must not). Check it with the Time clock set to UTC, and in a PNG export.
  - fixed: active A/B ruler table is now framed with a tinted border/background and a bold `RULER` header badge
- **Save as preset (2026-12-20):** Presets → Save this plot as a preset…; the name's group becomes a submenu; saving under the same name replaces it; right-click a saved one → Delete preset. Try an expression with spaces and commas (`where(BAT.Curr, GPS.Status >= 3)`) and a right-axis series; open the saved.xml in MAVExplorer if handy.
  - fixed: Save as preset now has a separate Group field with a dropdown of existing groups (or type a new one); saved presets now also have an inline `×` delete button beside the right-click Delete menu
- **Short dialogs:** dialog buttons were stretching short dialogs to full height (plan export, save preset); they should now fit their content.
  - fixed: Preferences tab body now uses a fixed-height ScrollArea so switching tabs doesn't resize the dialog
- **Photos on the map (2026-12-20):** Map → Photos (N), only for logs with CAM/TRIG/CAMERA_FEEDBACK; white squares (TRIG light blue), faint outside the plots' range; hover shows image, altitude, attitude, time; click moves the cursor; a photo under the pointer wins over the track. KML has a Photos folder. None of sample-logs has camera events: a real survey log would be the real test.
- [x] **XY plot (2026-12-20):** View → XY plot (beside Map and 3D view). Click X / Y to type (autocomplete), From plot, Swap; Plots' range follows zoom and pan; Color by time; Lines; the ringed cursor point moves with the plot cursor; hover a point for X/Y/time, click to move the cursor; zoom/pan/double-click inside the XY plot.
- [x] **Time slice (2026-12-20):** zoom to an incident, File → Export → Plots' time range as .bin (and anonymized). The slice should open with the same mode, mission, fence, parameters and vehicle/firmware; its plots fit to the range; Info and Parameters look right.
- [x] **Review fixes (2026-12-20):** dragging Plot time offset stays smooth on a long log; Parameters pane opens without a hitch (descriptions load a moment later) and filters as before; Help: Esc in Preferences or plan export closes only that dialog; MAGFit "As logged" stays selected; Messages: long lines are one line, whole on hover; Info: Hardware/Stream stats/Message statistics stay open across logs; Spectrum PNG of the "too few segments" view saves at once.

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
