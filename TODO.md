# TODO

## Now

### Needs testing in the GUI (2026-12-20)

- **Spectrum filter sim on a worker:** drag a throttle-tracked notch in the FFT view on a long log. The UI should stay smooth, with the simulated line and the Bode-at-cursor catching up a moment after the drag.
- **Map caching:** pan, zoom, resize the pane, change the plots' range and the color mode; the track and GPS traces must follow each change and stay put while only the cursor moves.
- **Dialogs:** Preferences, plan export (File → Export) and Help open centered at a set width; Preferences and plan export dim the window and close with Esc, × or a click outside.
- **One log selector:** with two or more logs open, the menu bar's Log menu switches every pane; the panes have no log menus of their own.
- **Info layout:** Log, then Flight, then (with several logs) Plot time offset, Health, Contents.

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
