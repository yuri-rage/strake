# Test logs

Small logs that the tests in every crate read, so CI checks Strake against real ArduPilot
output and not only hand-made records. All of them come from ArduPilot's SITL simulator
(ArduPilot 4.8.0-dev, commit 37845fb8, near CMAC in Canberra): no real flight and no one else's
data. They are licensed like the library crates (MIT or Apache-2.0).

| File | What it holds |
|---|---|
| `logs/copter.bin` | Quad: GUIDED takeoff; roll, pitch and yaw stick steps in ALT_HOLD; LOITER; AUTO mission with camera triggering and a speed change, re-uploaded in flight (two mission versions); RTL and landing. Polygon and circle fence, two rally points, a parameter change in flight (`ATC_RAT_RLL_P`), batch gyro samples before filtering (ISBH/ISBD), throttle-based harmonic notch, ESC telemetry. |
| `logs/copter-pid.bin` | Quad for PID review: fast rate logging (`LOG_BITMASK` bits 0 and 12, capped at 100 Hz by `LOG_FILE_RATEMAX` to keep it small) and a run of stick steps on each axis in ALT_HOLD, then LAND. Only `XKF4` from the EKF (`EK3_LOG_LEVEL 1`) and no ESC telemetry; `copter.bin` has both. No `.tlog`. |
| `logs/plane.bin` | Plane: AUTO takeoff and mission, FBWA stick inputs, RTL, LOITER, disarmed in the air. EKF2. Fence and rally points. |
| `logs/plane-sysid.bin` | Plane for Analytic Tune: a roll chirp and a pitch chirp, 0.3 to 10 Hz, added to the surfaces in FBWA (`SID_AXIS` 22 and 23), with `SIDS`, `SIDD` and `SIDP` every loop. EKF3 with one IMU, `XKF4` only, and no ESC telemetry. No `.tlog`. |
| `logs/rover.bin` | Rover: MANUAL driving, AUTO mission, HOLD. |
| `logs/*.tlog` | The same flights' telemetry as a ground station saw it, with the parameters, missions, fences and rally points sent. Times are wall time (SITL ran at 4× speed). |
| `logs/copter-rcou.csv` | `strake-dump copter.bin RCOU`: Strake's own CSV export read back. |
| `expected/*.txt` | What each log parses to (see `crates/strake/src/test_logs.rs`). |

The `.bin` logs end mid-record, as a log does when the simulator is stopped (a warning
about skipped bytes), and have the simulator's own SIM2 records removed to save space. In every
log, the board's ID in the text messages is zeros: SITL reports the computer's `/etc/machine-id`.

## Making them again

`scripts/sitl-test-logs/` flies the vehicles. It needs an ArduPilot checkout at
`$ARDUPILOT` (default `~/Projects/ardupilot`) with SITL built (`./waf configure --board sitl && ./waf copter plane
rover`) and `pymavlink` (`python3 -m venv venv && venv/bin/pip install pymavlink`):

```sh
cd scripts/sitl-test-logs
for v in copter plane rover copter-pid plane-sysid; do
  ../../venv/bin/python fly.py $v work-$v
  python3 strip.py work-$v/logs/00000001.BIN ../../testdata/logs/$v.bin
  case $v in *-*) ;; *) python3 strip.py work-$v/flight.tlog ../../testdata/logs/$v.tlog ;; esac
done
```

Each run flies a little differently (the simulator's sensor noise), so new logs need new
expected summaries: `STRAKE_BLESS=1 cargo test -p strake test_logs`, then read the diff.
