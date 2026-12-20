# TODO

## Now

- **Multi-flight comparison in tuning tools:** overlay before/after logs directly in PID Review and Spectrum.
- **Tuning pane range pill & missing-log hints:** explicit `"Using plot view: …"` pill and concise guidance when prerequisite logging (`INS_LOG_BAT_MASK` / `INS_RAW_LOG_OPT`, `RATE` ≥ 50 Hz) is absent.
- **HUD & units (needs design):**
  - optionally mirror Glareshield's HUD elements 100%, including waypoint indication
  - unit converter (metric vs imperial — plan carefully before changing)

## Needs testing in the GUI

- **Workspace presets:** test the top-level **Workspace** menu (`Review`, `Filter tuning`, `PID tuning`, `Compass / MAGFit`, `Triage`; the duplicate under View was removed) and confirm open plots keep their series.
  - great start - consider refining these a little
- **HUD terrain background:** View → HUD → toggle Terrain on; verify horizon/hills align with pitch ladder and tilt with roll; switch Terrarium/SRTM, Satellite/None, Wireframe; verify legibility and simultaneous 3D+HUD use; check `STRAKE_RENDERER=glow` wireframe fallback; test **Color** (`Green`/`Amber`/`Cyan`/`White`) and **Bright** slider (`< 1.0` night dim, `> 1.0` daylight overdrive toward white).
  - added **Reset** button next to Bright (restores Green / 1.0; terrain choices are shared with the 3D view, so they're left alone) — verify
- **Playback & HUD:** bright green cursor while playing, bright red when stopped; hovering plots during playback no longer fights the cursor; heading tape digits uncropped at all sizes; FPM clamped smoothly onto waterline when stationary/low speed; WP box always visible (`WP seq/total` with `MIS_TOTAL` fallback).
  - in SiyiWorked.bin, the WP number stayed at 0 for the entire log. Cause: `LOG_BITMASK` lacks the CMD bit, so no MISE/CMD execution rows. Now falls back to `Mission: N …` status texts (nav items only), and shows `WP --/N` when the log has no sequence — verify
- **3D chase orbit / motor diagram:** chase-mode drag now orbits the same direction as the normal 3D camera; Rover logs no longer show a quad motor diagram in Info.
- **Photos on the map:** open `sample-logs/synthetic-survey-photos.bin` (synthetic 30 s survey with 6 `CAM` + 6 `TRIG` events) to verify map squares, hover tooltips, click-to-cursor, and KML `Photos` export.
  - looks great, but map tiles for SiyiWorked.bin seem wonky (solid tan near the mission, 2D map only). Cause: walkers marks a tile whose download failed as missing for the session and stretches a coarser tile over it; the 3D view retries, the 2D map didn't. The 2D map now rebuilds its tiles to fetch missing ones again (3 tries: 3 s / 10 s / 30 s) — verify the hole fills in