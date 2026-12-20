# TODO

## Now

- **MAGFit inline error bars & bullet tracks:** add proportional horizontal bars + `%` delta on `Field error` / `Heading error` rows, and narrow range-limit tracks (neutral tick, hollow logged marker, filled selected-fit marker) on `OFS` / `SCALE` / `DIA` / `ODI` rows; dim identity values and flag diminishing returns on `Offsets + iron` vs `Offsets`.
- **Live top-down motor diagram in Info:** bundle merged table from `~/Projects/ardupilot_wiki/scripts/motor_diagram_data/AP_Motors_test.json` + `AP_Motors_display.json`, cross-reference `SERVO*_FUNCTION` (`Motor1..12`), shade each disc by mean armed `RCOU` % (or instantaneous at cursor), and click a disc to toggle `RCOU.Cx` onto the active plot.
- **Workspace presets / Modes:** one-click dock layouts (`Review`, `Filter Tuning`, `PID Tuning`, `Compass / MAGFit`, `Triage`) so the tuning tools are immediately discoverable and full-height.
- **Info → tuning tool jump links:** actionable links from health checks (vibration/clipping → Spectrum Auto Gyro, compass → MAGFit, tracking/oscillation → PID Review).
- **Multi-flight comparison in tuning tools:** overlay before/after logs directly in PID Review and Spectrum.
- **Tuning pane range pill & missing-log hints:** explicit `"Using plot view: …"` pill and concise guidance when prerequisite logging (`INS_LOG_BAT_MASK` / `INS_RAW_LOG_OPT`, `RATE` ≥ 50 Hz) is absent.
- **HUD & units (needs design):**
  - optionally mirror Glareshield's HUD elements 100%, including waypoint indication
  - unit converter (metric vs imperial — plan carefully before changing)

## Needs testing in the GUI

- **3D track offset & DEM profile:** with Terrain on in the 3D view, toggle **Start on ground** (track start rests on terrain, hover shows applied offset, `agl=` reflects shift); click **Plot terrain** (`DEM.Alt` plots alongside `TERR.TerrH` if logged; switching Terrarium/SRTM and re-clicking updates `DEM.Alt`).
- **HUD terrain background:** View → HUD → toggle Terrain on; verify horizon/hills align with pitch ladder and tilt with roll; switch Terrarium/SRTM, Satellite/None, Wireframe; verify legibility and simultaneous 3D+HUD use; check `STRAKE_RENDERER=glow` wireframe fallback.
- **Playback & HUD:** bright green cursor while playing, bright red when stopped; hovering plots during playback no longer fights the cursor; heading tape digits uncropped at all sizes; FPM hidden below 0.5 m/s.
- **Spectrum notch drag:** `N1` / `N2` grab handle pills at the top of draggable notch lines on the FFT, 10 px hit radius, hover highlight, hint in Filter sim bar, smooth background sim update during drag.
- **Dialogs & Preferences:** switching Preferences tabs keeps a fixed dialog height; Esc/×/outside click closes only the active modal.
- **One log selector:** tooltip on menu-bar `Log` selector clarifies it switches `Fields`, `Map`, `3D view`, `HUD`, `Rows`, `Info`, `Parameters`, `Messages` and tuning panes while plots keep their own series for overlays.
- **Rows pane:** field picker (`All fields` or single field), right-click individual field in Fields → Show rows, single-field CSV export, **Zoom to match** button for conditions.
- **A/B ruler:** framed table with bold `RULER` header badge; verify with UTC clock and PNG export.
- **Save as preset:** separate **Group** field with dropdown of existing groups (or custom group name), inline `×` delete button alongside right-click Delete; check `saved.xml` in MAVExplorer.
- **Time slices:** File → Export → **Plots' time range as .tlog…** and `strake-convert slice IN OUT --where EXPR` (for both `.bin` and `.tlog`).
- **Photos on the map:** test with a real survey log containing `CAM` / `TRIG` / `CAMERA_FEEDBACK` (none of `sample-logs` has camera events).

## Later

### Live link to Glareshield during log review

Strake serves a WebSocket that Glareshield connects to like any MAVLink bridge, so the GCS dashboard (HUD, map, widgets) shows the vehicle state at Strake's cursor.

- **What exists:** Glareshield's WebSocket link takes raw binary MAVLink frames with JSON on a separate text channel and has a read-only replay mode (`src/mavlink/replay.ts`).
- **Leaning toward:** a "log review" link type in Glareshield reusing replay behavior (binary frames for state at cursor; text channel for `hello` / `seek` / play state).
- **Data:** `.tlog` forwards original frames; `.bin` translates DataFlash → MAVLink (`ATT`, `POS`/`GPS`, `MODE`/`ARM`, `BAT`, `VIBE`, `RCOU`/`RCIN`, `MSG`, `CMD`, etc.).
- **Open questions:** one-way vs two-way sync; scrubbing vs real-time playback; localhost only vs `wss://` pairing token; one system id per open log.
