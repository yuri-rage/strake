# TODO

## Now

- **Multi-flight comparison in tuning tools:** overlay before/after logs directly in PID Review and Spectrum.
- **Tuning pane range pill & missing-log hints:** explicit `"Using plot view: …"` pill and concise guidance when prerequisite logging (`INS_LOG_BAT_MASK` / `INS_RAW_LOG_OPT`, `RATE` ≥ 50 Hz) is absent.
- **HUD & units (needs design):**
  - optionally mirror Glareshield's HUD elements 100%, including waypoint indication
  - unit converter (metric vs imperial — plan carefully before changing)
- **standardize menus** - menus are a little out of order with respect to typical expectation - like file usually has a close/exit button at the bottom. view menu might be getting unwieldy and might sort of conflict with workspaces contextually. workspaces might be nice to switch between with hotkeys. there are likely more examples of not meeting typical user expectation throughout the ux. plot export button has far fewer options than the file export button - maybe the plot export should only be a screenshot (also copied to the clipboard in addition to saved), while the file menu has the robust options?
  - **Done 2026-12-20, needs testing in the GUI:** File (Open, Open recent, Close log Ctrl+W, Close all logs, Reload tlogs, Export, Preferences, Exit Ctrl+Q); View is display only (Theme, Time, Fit all); new Window menu holds the workspaces (Ctrl+1–5), Reset layout, Panes and Plots. Plot toolbar Export → Screenshot (clipboard + PNG; cancel the dialog to only copy); CSV moved to File → Export → Plot data. Parameters' Compare/Export use the plot toolbar's caret menus. eframe's `clipboard` and `links` features were off: copying never reached the system clipboard and the Update button opened nothing; both on now. Play button is green. The preferences dialog is awkward. Consider splitting info and hardware report (or making hardware report more prominent in that tab is probably better).

## Needs testing in the GUI

- **Map vehicle icons:** the marker now follows the vehicle: multirotors from their own motor layout (quad/hexa/octa/Y6/tri… with a nose pointer), helicopters (`FRAME_CLASS` 6/11/13), plane (QuadPlane too), rover, boat (Rover `FRAME_CLASS` 2), sub, blimp; tracker/unknown keep the dart. Check legibility and heading at a few zooms on Copter, Plane and Rover logs.
  - 3d icon is flat, which makes it hard to discern right side up, especially during aerobatics.
    - now a shaded solid: the map icon as a thin slab (yellow top, dark brown underside, mid-tone sides), drawn back to front, with an up cue on top (tail fin for plane/dart/heli, mast for multirotors, sail for sub, top fin for blimp, cabin for boat, roof for rover) — verify, especially inverted and knife-edge
    - the copter mast planes flicker because they intersect weirdly.
    - maybe we should have a preferences option to set vehicle color