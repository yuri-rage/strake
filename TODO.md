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
  - switching between workspaces closes previously selected additional views. need to refine this carefully, as the presets SHOULD be predictable and reset things like pane size, but it's annoying to have to reopen things like HUD or log finder.
    - now: the preset is rebuilt exactly (sizes reset), then any other pane that was open (HUD, Log finder, XY plot, Fields…) is added back in its usual area, behind the preset's own tabs (each group shows the preset's tab) — verify
- **Warning icon:** the terrain-download warning (3D view / HUD toolbar) and Spectrum's notch-tracking note were a hollow box: the fonts have no `⚠`. Now a drawn triangle-with-`!` icon; a test fails if UI text uses a symbol the fonts lack. Verify the icon looks right at both sizes.
  - renders fine. "tried again shortly" has a verb tense issue — now "Some terrain could not be loaded; it will be retried shortly: …"
- **Map vehicle icons:** the marker now follows the vehicle: multirotors from their own motor layout (quad/hexa/octa/Y6/tri… with a nose pointer), helicopters (`FRAME_CLASS` 6/11/13), plane (QuadPlane too), rover, boat (Rover `FRAME_CLASS` 2), sub, blimp; tracker/unknown keep the dart. Check legibility and heading at a few zooms on Copter, Plane and Rover logs.
  - not consistent between 2d and 3d  views. — the 3D view now draws the same icon, laid flat in the vehicle's attitude (roll/pitch/yaw), with the same fill and outline; verify (it replaces the old 3D dart and its small vertical fin)