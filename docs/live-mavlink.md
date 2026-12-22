# Live MAVLink (design note, not built)

Strake reads logs after the flight. Plotting a vehicle live, over MAVLink, is the main
reason ArduPilot developers keep PlotJuggler around for SITL and bench tests. This note
sets out how Strake could do it, so the work can be planned. Nothing here is built yet.

## What it would do

- **File → Connect…** listens on UDP (`0.0.0.0:14550`, where `sim_vehicle.py` and
  MAVProxy's `--out` send) or connects over TCP (`127.0.0.1:5760`, SITL's first serial
  port). Serial ports could come later.
- The connection appears as a log named for its address, in the **Log** menu like any
  other. Plots, the map, 3D view, HUD, Events & messages and Parameters fill as data
  arrives.
- Plots follow the newest data, keeping the width of time in view, until the user pans or
  zooms. **Fit all**, or a **Follow** switch, starts following again. **Pause** stops the
  view but keeps receiving.
- Everything received is also written as a `.tlog` (timestamp and raw frame, as ground
  stations write them), so a session can be reopened later as an ordinary log. **Stop**
  ends the connection and leaves its log open.

## Decoding

The `tlog` crate already does the work. `tlog::parse` frames MAVLink v1/v2 packets, checks
CRCs against the dialect, and builds one column table per (message id, system, component)
(`TableB`), then turns them into a `Log` (`MsgTable`s, modes, events, parameters, plans,
text). A live source needs the same steps run incrementally:

- Split `parse` into a `Decoder` that keeps the `TableB`s and the derived state, with
  `push(frame, time)` and `snapshot() -> Log`. `parse` becomes "push every frame, then
  snapshot once", so files and live sources share one path, and its tests cover both.
- Times: a tlog's 8-byte timestamps are the receive times; live, the receive clock gives
  the same thing. Start times at 0 when the connection opens, and set `utc_offset` from
  the system clock, so wall-clock time and **Line up wall-clock time** work.
- Choosing the vehicle among several sources (`primary` in `parse`) has to work before
  every source has spoken. Choose again at each snapshot, and keep the choice once a
  vehicle's HEARTBEAT has been seen.

## A log that grows

Everything that reads a log holds an `Arc<Log>` and assumes it never changes. Caches are
keyed on `LoadedLog::key()` (id and revision) or `data_key()`. That assumption is worth
keeping: no locks in the panes, and no half-updated tables.

- A receiver thread owns the `Decoder`. About five times a second, it sends a new
  `Arc<Log>` snapshot over the app's existing channel (`Bg`).
- `LoadedLog` takes the new snapshot under the same id: a new `revision` and
  `load_revision`, and its series cache cleared. Every cache keyed on the log then sees a
  new copy, as after a reload. The track is rebuilt, the offset kept.
- **Cost:** a snapshot copies every column, O(n) for each one. That's fine for minutes of
  SITL at telemetry rates (a few MB), but not for hours. When it matters, make columns
  chunked: a list of `Arc<[f64]>` blocks, sealed blocks shared between snapshots, so a
  snapshot copies only the open block. `logcore::Column` hides its storage behind
  `as_num`, so the change stays inside logcore, plus the few places that index columns
  directly.
- **Series:** at first, re-evaluate expressions on each snapshot (the cache is cleared
  anyway). Plots need only what's in view, and `RangeStats` builds in one pass. Later,
  series that don't look back (fields, arithmetic) can be extended instead of
  redone. Running functions (`integrate`, `lpf`, `cumsum`) need their state carried, so
  they would still be redone.
- **Memory:** keep everything by default (the `.tlog` on disk holds it anyway), with an
  option to keep only the last N minutes, dropping sealed blocks from the front.

## Panes

- **Work as they are:** plots, legend stats, map and track, 3D view, HUD, Events &
  messages, Parameters, Rows, XY.
- **Need care:** **Info**'s health checks assume a finished log. Show them on the latest
  snapshot, or hold them until **Stop**. Diagnostics are cached on `data_key`, which would
  change at every snapshot: recompute at most every few seconds.
- **Off while live:** the tuning tools (Spectrum's filter simulator, PID review, MAGFit).
  They need batch or high-rate data that telemetry doesn't carry, and they work on the
  saved `.tlog` once stopped. Slicing and exports work on the snapshot.

## Open questions

- Should a live log be followed by default, and should following move other open logs'
  plots too (they share one time axis)?
- How often to snapshot: fixed, or adaptive to how long the last one took?
- Sending anything (requesting data streams, parameters) would make Strake a ground
  station, which it is not meant to be. Listening only means relying on MAVProxy or the
  SITL defaults for stream rates.

[Manual](README.md) · [Development](development.md)
