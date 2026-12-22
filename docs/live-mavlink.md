# Live telemetry

Strake can plot a vehicle as it sends telemetry: SITL on your computer, or a vehicle on the
bench over a telemetry radio or a MAVLink router. Plots, the map, 3D view, HUD, Events &
messages and Parameters fill as data arrives, and everything received is saved as a
`.tlog` to open again later.

Strake only listens. It sends nothing to the vehicle: no heartbeats, no stream requests,
no commands. So it never counts as a ground station for the vehicle's failsafes, and it
can sit beside Mission Planner or MAVProxy on the same link.

## Connecting

**File → Connect…** offers two kinds of link:

| | Default | For |
|---|---|---|
| **UDP** (listen) | `0.0.0.0:14550` | Telemetry sent to this computer: MAVProxy's `--out`, `sim_vehicle.py`, mavlink-router, a radio bridge |
| **TCP** (connect) | `127.0.0.1:5760` | A server that sends telemetry, such as SITL's first serial port |

For SITL, the simplest is to have MAVProxy send a copy to Strake:

```sh
sim_vehicle.py -v ArduCopter --out=udp:127.0.0.1:14550
```

or, with MAVProxy already running, `output add 127.0.0.1:14550`.

The connection appears as a log named for its address (`udp:14550`) in the log menu of the
menu bar, like any other log, and a red **● LIVE** shows beside it. The dot turns gray when
nothing has come for two seconds; point at it for the message rate, and click it to show
that log. Connect again to listen on several ports at once: the badge then counts them
(**● LIVE ×2**), its tooltip has a line for each, and a click shows the next.

Strake remembers the last address in the dialog.

## Following

A new connection is followed: the plots show the last 30 seconds, with the newest data
near the right edge, and the cursor stays on the newest data, so the map, 3D view, HUD,
Events & messages and Parameters show *now*. Pointing at a plot still reads values there.

- **Drag** a plot, **scroll sideways**, or **right-drag** a box to look back: following
  stops, and the plots stay where you put them while data keeps arriving.
- The **mouse wheel** (zoom), **Fit** and **double-click** change how much time is shown,
  and following goes on at the new width.
- While the log the panes show is live, the **▶ button** at the top right (and **Space**)
  follows again, or stops following; the speed menu is hidden. Show a recorded log (the log
  menu) and ▶ plays it as ever, which stops following until you show the live one and
  press ▶ again.

## Info and stopping

**Info** has a **Live connection** section: the address, whether data is arriving and how
fast, where it comes from, how much has come (and any frames with bad checksums), and the
recording's path, with **Copy recording path**.

**Stop** ends the connection and leaves the log open, so you can look through the session
at leisure. A TCP connection also ends when the server closes it. Closing the log
(File → Close log, Ctrl+W) stops it too. If nothing at all came, the log closes by itself
and its empty recording is removed.

## The recording

Every frame received is written, as it comes, to a `.tlog` in the `recordings` folder of
Strake's data folder (see [Where Strake keeps its files](settings.md#where-strake-keeps-its-files)),
named for the time the connection started and its address, e.g.
`2026-12-21_14-30-05_udp-14550.tlog`. Its times are this computer's clock when each frame
arrived, so the wall clock (**Time** under each plot) works. Once stopped, the log's file
*is* the recording: Reopen closed log, Reload tlogs and the exports use it.

Strake never deletes recordings (except an empty one): clear the folder when you like.

## Limits

- **Message rates** are what the vehicle sends: its `SRn_` parameters set them for each
  serial port, or MAVProxy's `set streamrate` (it asks for 4 Hz unless told otherwise).
  Looking at attitude control needs more: `SR0_EXTRA1 25` sends ATTITUDE at 25 Hz on
  serial port 0, for instance. Strake doesn't ask
  for rates, because asking means sending.
- **Telemetry isn't a log.** The tuning tools (Spectrum, PID review, MAGFit) need
  DataFlash messages such as raw IMU samples or PIDR, which telemetry doesn't carry.
  Download the `.bin` afterwards for those.
- Serial ports aren't offered: use MAVProxy or mavlink-router to forward a serial link to
  UDP.
- A session of hours at high rates gets slower to update: each update copies everything
  received so far (see below). Updates come less often as it grows, rather than slowing
  the window.

## Trying it without a vehicle

`strake-convert replay` sends a recorded `.tlog` over UDP at the pace it was recorded:

```sh
strake-convert replay flight.tlog udp:14550            # to 127.0.0.1:14550
strake-convert replay flight.tlog udp:192.168.1.5:14550 --speed 5
```

Then **File → Connect…** UDP `0.0.0.0:14550`.

## How it works

A thread owns the socket and a MAVLink decoder (the same one that reads `.tlog` files, so
a live session and its recording decode alike). It writes each frame to the recording,
and every so often makes a complete log of what has come so far, with its track, and hands
it to the window, which swaps it in under the same log. Panes never see a log change while
they draw.

Updates come at most five times a second, and building them may take at most a fifth of
the time: when a long session makes each copy dearer, updates come less often instead of
taking more of the computer. Info's health checks are redone every two seconds at most.

[Manual](README.md) · [Exports and the command line](exports.md)
