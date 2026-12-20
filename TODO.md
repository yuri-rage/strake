# TODO

## Now

- **Multi-flight comparison in tuning tools:** overlay before/after logs directly in PID Review and Spectrum.
- **Tuning pane range pill & missing-log hints:** explicit `"Using plot view: …"` pill and concise guidance when prerequisite logging (`INS_LOG_BAT_MASK` / `INS_RAW_LOG_OPT`, `RATE` ≥ 50 Hz) is absent.
- **HUD & units (needs design):**
  - optionally mirror Glareshield's HUD elements 100%, including waypoint indication
  - unit converter (metric vs imperial — plan carefully before changing)
- **map vehicle icon(s)** - always a generic yellow "paper plane." maybe curate per vehicle type?

## Needs testing in the GUI

- **Workspace presets:** test the top-level **Workspace** menu (`Review`, `Filter tuning`, `PID tuning`, `Compass / MAGFit`, `Triage`; the duplicate under View was removed) and confirm open plots keep their series.
  - great start - consider refining these a little
- **Warning icon:** the terrain-download warning (3D view / HUD toolbar) and Spectrum's notch-tracking note were a hollow box: the fonts have no `⚠`. Now a drawn triangle-with-`!` icon; a test fails if UI text uses a symbol the fonts lack. Verify the icon looks right at both sizes.