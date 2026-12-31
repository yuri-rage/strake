# Roadmap

Strake aims to bring ArduPilot's core log-review, playback, and tuning workflows into one fast, cross-platform desktop app. Accuracy and utility come first.

Active bugs, upstream-blocked work, and feature requests are tracked in [GitHub Issues](https://github.com/yuri-rage/strake/issues).

## Current focus

- **Stability and real-world testing:** fixing edge cases found in real flight logs, confirming platform-specific graphics fixes, and keeping large-log (4–8 GB) open times and memory use low.
- **Upstream follow-ups:** keeping filters, tuning tools, and bundled MAVExplorer graphs in step with ArduPilot and MAVProxy releases.

## Planned for 0.6.0

- **Analytic Tune:** fixed-wing Plane, from `SIDP`. Done in [#304](https://github.com/yuri-rage/strake/pull/304).
- **SysID:** custom transfer-function forms, beyond the current 1st- and 2nd-order fits. Done in [#302](https://github.com/yuri-rage/strake/pull/302).
- **Campbell plot:** improve the IMU spectrogram, following WebTools [PR #410](https://github.com/ArduPilot/WebTools/pull/410). Done in [#303](https://github.com/yuri-rage/strake/pull/303).

## Waiting on ArduPilot

- **System ID units:** ArduPilot labels every `SIDP` field, and the chirp frequencies in `SIDS` (`FSt`, `FSp`), with the wrong units. [ArduPilot #35987](https://github.com/ArduPilot/ardupilot/pull/35987) corrects them. Once it merges:
  - regenerate the bundled field descriptions (`log_docs.tsv`), which repeat the wrong units;
  - update the units note in the [tuning manual](docs/tuning.md#fixed-wing-plane) to say which logs have them.

## Under consideration

Features not planned yet, but worth revisiting if users ask for them:

- **Analytic Tune:** position-loop models.
- **SysID:** state-space identification.
- **Distribution polish:** code signing and notarization for Windows and macOS packages so installers open without SmartScreen or Gatekeeper warnings (signing certificates and developer accounts are paid services, and Strake generates no income).

## Out of scope / decided against

- CSV fields read on demand (2026-12-25): CSV files stay read whole. Quoted line breaks and variable-width cells mean every column would parse the file again, and large CSV logs are rare. Revisit only if one becomes a real problem.
- CalcFileCRC32 check after a log download (2026-12-26): it reads the whole log on the vehicle a second time, and MAVFTP can already be slow.
- WebTools Thrust Expo (2026-12-26): it fits thrust stand data and needs no log. WebTools does it well. Fitting expo from flight data instead would mix in ground effect, drag and voltage sag. Stand CSVs would open through `csvlog` if users ask for it later.
- DJI log support (UAV Log Viewer): Strake is an ArduPilot tool; support for 3rd party formats is out of scope.
- MAVExplorer `locationAnalysis` (2026-12-26): it sends the track, one point every 5 km, to OpenStreetMap's Nominatim to name the places flown over. Sending a log's locations to an outside server goes against Strake's privacy rules, and the map already shows where the log was flown. If place names are ever wanted, use an offline gazetteer (GeoNames) in Log Finder instead.
