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
- **HUD terrain background:** View → HUD → toggle Terrain on; verify horizon/hills align with pitch ladder and tilt with roll; switch Terrarium/SRTM, Satellite/None, Wireframe; verify legibility and simultaneous 3D+HUD use; check `STRAKE_RENDERER=glow` wireframe fallback.
  - very nice. HUD symbology should have brightness/color controls. again, see Glareshield.
- **Playback & HUD:** bright green cursor while playing, bright red when stopped; hovering plots during playback no longer fights the cursor; heading tape digits uncropped at all sizes; FPM hidden below 0.5 m/s.
  - hiding the fpm is weird. clamp it to the waterline when computing is infeasible (see glareshield's behavior)
  - still no active waypoint/waypoint count in the HUD
- **Photos on the map:** test with a real survey log containing `CAM` / `TRIG` / `CAMERA_FEEDBACK` (none of `sample-logs` has camera events).
  - need help finding or creating a log to test this