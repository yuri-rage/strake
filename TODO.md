# TODO

## Now

## Roadmap: Native WebTools

1. **Filter Review: Spectrogram + Live Notch/LPF Simulator** *(in `Spectrum`)*: time×frequency heatmap linked to cursor, ArduPilot `INS_GYRO_FILTER` + `INS_HNTCH_*` biquad frequency-response simulator with phase-lag readout and `.param` export. *(implemented, needs GUI testing)*
   - Rewritten to match firmware (`NotchFilter`, `HarmonicNotchFilter`, `AP_Vehicle::update_dynamic_notch`): fixed Q across harmonics and tracked centers, double/triple/quintuple spread, low-frequency fade and 0.48·fs cutoff, `FM_RAT`, OPTS bits, Throttle/RPM/RPM2/ESC/FFT tracking incl. per-motor and `REF`, all 16 harmonics, filter rate from `IMU.GHz` / `INS_GYRO_RATE`; post-filter series no longer re-filtered; `.param` export always writes both notches. Static response matches the WebTool to 12 digits; tracked notches differ where the WebTool recomputes Q per center (firmware doesn't). *(fixed, needs GUI testing)*
   - Spectrogram no longer striped for continuous data (columns are time blocks; only real gaps are blank). *(fixed, needs GUI testing)*
   - Dynamic notches now slew at most 5% per update at the firmware's update rate (`NOTCH_MAX_SLEW`, every loop with OPTS bit 2, else ~6 ms), and per-motor throttle notches rebuild each motor's thrust from its PWM output as `get_thrust` does (spin range, thrust curve, battery compensation with its 0.5 Hz filter, ISA air density at baro altitude + field elevation). Differs from the WebTool where it is wrong: single/coax motors 5–6 (WebTool reads 6–7), filtered battery voltage, sea-level-relative altitude. *(fixed, needs GUI testing)*
   - Vehicle's logged notch targets (`FTN` / `FTNS`) drawn on the spectrogram beside the simulated tracking (sim matches `FTN` to 0.01% median on a real ESC per-motor log, 0.9% for FFT); `Load .param…` tries a file's filters (the rest stay as logged); edited filters are marked, and Bode + phase lag show the log's own setup beside them; "% usable" per continuously logged series (WebTool's usable data; none for batch samples). *(implemented, screenshot-checked, needs hands-on GUI testing)*
   - FFT view: drag a fixed or throttle-tracked notch's lowest line to set FREQ (edges of each notch's BW drawn faintly); aliasing view folds at SCHED_LOOP_RATE / 2 (as the loop sees it, or aliased only) with the loop Nyquist marked. *(implemented, screenshot-checked; dragging needs hands-on GUI testing)*
2. **Hardware Report + Log Health + `.tlog` Stream Stats**: decode `*_DEVID` sensors, clickable log-health checks in `Info`, non-default `.param` export, `.tlog` bandwidth breakdown. *(implemented, needs GUI testing)*
3. **PID Review**: step-response deconvolution split by `ATC_RAT_*` parameter changes. *(implemented, needs GUI testing)*
   - Parameter changes less than 2 s apart now start one segment after the last of them, so its label shows every change. *(fixed)*
   - Step statistics measured as the WebTool does (first 400 ms, against the settled level, no overshoot while rising; "settles at X" outside 0.5–1.5); plain column names with explanations; confidence (coherence) under 0.6 flagged and drawn dashed; "How to read this" per view; rate data under 50 Hz names LOG_BITMASK bit 0 instead of "no stick excitation". *(implemented, screenshot-checked, needs hands-on GUI testing)*
4. **MAGFit**: WMM compass offset/iron/motor-compensation solver with linked map/plot window selection. *(implemented, needs GUI testing)*
   - Rewritten after the WebTool: undoes the logged calibration exactly as `correct_field` applied it (MOX/MOY/MOZ, DIA/ODI, SCALE, OfsX), fits against WMM rotated by `ATT`, 80-bin orientation weighting and coverage, three fits (offsets / +scale / +iron, each optionally + motor) shown beside the logged calibration, WebTool validity limits, full-set export incl. `COMPASS_MOTCT`. Unweighted glitch screening (a corrupt ATT row in a real log otherwise dominated). Motor signal uses the first field that varies (`RATE.AOut` is all zero in some Copter 4.7 logs). *(fixed, needs GUI testing)*
   - `COMPASS_ORIENT` check for external compasses as the WebTool does (every rotation but the two odd ones, offsets-only fit, best must beat the next by 2×), with a picker sorted by error to refit with any orientation; export includes `COMPASS_ORIENT`. Rotation matrices generated from the firmware's `Vector3::rotate` and tested against their names. *(fixed, needs GUI testing)*
   - `COMPASS_USE` choice with the export (keep / use / don't use), as the WebTool's per-compass option. *(implemented, needs GUI testing)*
5. **Log Finder**: parallel folder/SD-card log triage. *(implemented, needs GUI testing)*
   - `.bin` partial parse now reads every message the health checks use (`diagnostics::SUMMARY_MESSAGES`, guarded by a test); identical results to a full parse on 7 real logs. At most 3 logs read at once to bound memory. *(fixed)*

- mode region labels now only draw when they fit inside their own visible band *(fixed, needs GUI testing)*
- windows installer and `strake.exe` now use `crates/strake/assets/strake.ico` for the Start menu, desktop shortcut, uninstaller, and file associations *(fixed, needs Windows testing)*
  - `strake.exe` icon now embedded with `embed-resource` (the bare `rc.exe` call never ran on CI); a failure now stops the build. *(fixed, needs Windows testing)*
- help: "Tuning tools" and "Log finder" pages (tuning order, what to log for each tool, how to read each view), opened from a "?" in each tool pane *(implemented, screenshot-checked)*
- log time range ignores isolated corrupt timestamps (a damaged log's lone rows at 10¹¹–10¹² s set its end time); a warning counts them *(fixed)*
- plot line breaks: egui_plot 0.39 does not break lines at NaN (it tessellates them into the path), so gaps are now drawn as separate `Line`s sharing a name (one legend entry); notch tracking lines also break where data is missing *(fixed, needs GUI testing)*

- app update in the info tab seems misplaced alongside log info — moved App updates, MAVLink definitions, discrete log value names, Theme, and session notices into `File → Preferences…` *(fixed, needs GUI testing)*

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
