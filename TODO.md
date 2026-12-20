# TODO

## Now

- 

## Done, needs testing in the GUI

- Spectrum PNG export: the **PNG…** button after Fit saves the range line and the spectrum, axes included.
- **Notch tuning presets** (Presets → Notch tuning): each IMU's gyro before and after filtering, with the Spectrum pane brought forward. Try `~/Downloads/00000045.BIN` (raw logging, before and after) and `00000044.BIN` (batch sampler). On 44, only "before" should be offered, with a note that sensor-rate logging made the "after" samples unfiltered.
  - Batch samples (`ISBH`/`ISBD`) are unpacked into `ISBG[i]` (gyro) and `ISBA[i]` (accel) series in the Fields pane.
  - Raw `GYR`/`ACC` rows are now timed by `SampleUS`, not `TimeUS`.
  - The Spectrum pane analyzes each burst on its own instead of bridging the gaps, and says how many bursts it used.
- Menu buttons (Presets, Axes, Export) have a dropdown caret.

## Once ready for initial/pre release

- First commit and a `v0.1.0-alpha.1` tag (the repository has no commits yet; until then `nix build` can't see the sources, since flakes only see tracked files).
- CI release builds for Linux (AppImage), macOS and Windows.
  - `aws-lc-sys` (TLS for the map tiles, via walkers → reqwest → rustls) builds from C: runners need a C compiler, and CMake on some targets.
- The startup check for new MAVLink definitions uses GitHub's API without a token: 60 requests an hour per IP address. It fails gracefully (Info shows the error), but testers behind one shared address could hit the limit.

## Later

### Web tools duplication + improvements

Look at firmware.ardupilot.org and review the existing web tools. See which can be incorporated into this app, and how they can be improved upon with a native app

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
