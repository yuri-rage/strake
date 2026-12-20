# TODO

## Now

- **Workspace presets / Modes:** one-click dock layouts (`Review`, `Filter Tuning`, `PID Tuning`, `Compass / MAGFit`, `Triage`) so the tuning tools are immediately discoverable and full-height.
- **Info → tuning tool jump links:** actionable links from health checks (vibration/clipping → Spectrum Auto Gyro, compass → MAGFit, tracking/oscillation → PID Review).
- **Multi-flight comparison in tuning tools:** overlay before/after logs directly in PID Review and Spectrum.
- **Tuning pane range pill & missing-log hints:** explicit `"Using plot view: …"` pill and concise guidance when prerequisite logging (`INS_LOG_BAT_MASK` / `INS_RAW_LOG_OPT`, `RATE` ≥ 50 Hz) is absent.
- **HUD & units (needs design):**
  - optionally mirror Glareshield's HUD elements 100%, including waypoint indication
  - unit converter (metric vs imperial — plan carefully before changing)

## Needs testing in the GUI

- **3D view chase camera:** toggle **Chase** in the 3D view toolbar — camera should follow behind the vehicle, ignore orbit/pan drags, and respect scroll zoom.
- **Dialogs & Preferences:** verify both width and height stay fixed when switching tabs; Esc/×/outside click closes only the active modal.
- **HUD terrain background:** View → HUD → toggle Terrain on; verify horizon/hills align with pitch ladder and tilt with roll; switch Terrarium/SRTM, Satellite/None, Wireframe; verify legibility and simultaneous 3D+HUD use; check `STRAKE_RENDERER=glow` wireframe fallback; test **Color** (`Green`/`Amber`/`Cyan`/`White`) and **Bright** slider (`< 1.0` night dim, `> 1.0` daylight overdrive toward white).
- **Playback & HUD:** bright green cursor while playing, bright red when stopped; hovering plots during playback no longer fights the cursor; heading tape digits uncropped at all sizes; FPM clamped smoothly onto waterline when stationary/low speed; WP box always visible (`WP seq/total` with `MIS_TOTAL` fallback).
- **Photos on the map:** open `sample-logs/synthetic-survey-photos.bin` (synthetic 30 s survey with 6 `CAM` + 6 `TRIG` events) to verify map squares, hover tooltips, click-to-cursor, and KML `Photos` export.