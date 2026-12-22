# Live telemetry

Strake can plot a vehicle as it sends telemetry: SITL on your computer, or a vehicle on the
bench over a telemetry radio or a MAVLink router. Plots, the map, 3D view, HUD, Events &
messages and Parameters fill as data arrives, and everything received is saved as a
`.tlog` to open again later.

Strake listens. It sends nothing to the vehicle unless you ask it for message rates
([Request rates](#request-rates)), and even then only those requests: never a heartbeat.
So it never counts as a ground station for the vehicle's failsafes, and it can sit beside
Mission Planner or MAVProxy on the same link.

## Connecting

**File → Connect…** offers two kinds of link:

| | Default | For |
|---|---|---|
| **UDP** (listen) | `0.0.0.0:14550` | Telemetry sent to this computer: MAVProxy's `--out`, `sim_vehicle.py`, mavlink-router, a radio bridge |
| **TCP** (connect) | `127.0.0.1:5760` | A server that sends telemetry, such as SITL's first serial port |

For SITL, `sim_vehicle.py` already has MAVProxy send telemetry to `127.0.0.1:14550` (unless
started with `--no-extra-ports`), so connect with the UDP defaults:

```sh
sim_vehicle.py -v ArduCopter
```

Don't also add `--out=udp:127.0.0.1:14550`: MAVProxy would then send every message to that
port twice. Strake drops the copies and counts them under **Duplicates** in Info, but it's
better not to send them.

If another program (a ground station) is already listening on 14550, give Strake its own
port: add `--out=udp:127.0.0.1:14552` to `sim_vehicle.py`, or type `output add
127.0.0.1:14552` in a running MAVProxy, and connect to UDP `0.0.0.0:14552`.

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

## Request rates

What the vehicle sends, and how often, is up to it: its `SRn_` parameters set rates for
each serial port, and a ground station may ask for others (MAVProxy asks for 4 Hz unless
told otherwise). Looking at attitude control needs more than that.

**Info → Request rates…** lists the messages received so far, and some useful ones that
haven't come, each with its rate over the last five seconds. **Add message** puts any other
the MAVLink definitions have on the list (`GPS_RAW_INT`, `RPM`, …). Type a rate for the ones to
change: a number of Hz, `default` (the vehicle's own rate) or `off` (or `0`). Blank rows
are left as they are. **Presets** fill in common sets: **Attitude tuning** (ATTITUDE
50 Hz; PID_TUNING, RC_CHANNELS and SERVO_OUTPUT_RAW 25 Hz) and **Position**. **Send**
sends the requests one at a time, and each row shows the vehicle's answer:

| Answer | Means |
|---|---|
| accepted | The vehicle sends it at that rate from now on |
| denied | The vehicle doesn't have that message, or the rate is faster than its main loop allows (`SCHED_LOOP_RATE`) |
| not sent | No address for the vehicle yet, or the network refused it; the connection goes on |
| no reply | No answer within 1.5 s (the next request then waits a second, so a late answer isn't taken for its): `MAV_OPTIONS` bit 0 is set (see below), the link is one-way, or a router doesn't pass commands on |

What is sent, and why it's safe:

- One `COMMAND_LONG` with `MAV_CMD_SET_MESSAGE_INTERVAL` per row, to the vehicle the log
  shows (found by its `HEARTBEAT`; not a ground station, companion computer, gimbal or
  camera). Nothing else, ever:
  no `HEARTBEAT`, `RC_CHANNELS_OVERRIDE` or `MANUAL_CONTROL`, which are what ArduPilot
  counts as a ground station being present. So Strake's requests neither start nor put off
  a GCS failsafe.
- Strake isn't a ground station, so it doesn't use their ids: 255/190 is MAVProxy's,
  Mission Planner's and QGroundControl's. It sends as component 155
  (`MAV_COMP_ID_LOG`, a logging component) of a system id nothing on the link uses:
  254, or the next free one below it, chosen at the first request and shown in the
  dialog. The vehicle's answers go to that id, so they can't be mixed up with a ground
  station's.
- ArduPilot carries out a command from any system id, unless `MAV_OPTIONS` bit 0 is set
  (accept MAVLink only from the ground station's id, `MAV_GCS_SYSID`). Then it ignores
  Strake's requests and the rows say **no reply**: set the rates from the ground station
  instead, or clear that bit while you work.
- Over UDP, the requests go to the address the vehicle's heartbeats come from (with
  MAVProxy in between, MAVProxy passes them on). Over TCP, back down the connection.
- ArduPilot keeps the rates for the link the request arrived on, until it reboots. A ground
  station that sets stream rates for that link afterwards (`REQUEST_DATA_STREAM`, as
  MAVProxy's `set streamrate` and Mission Planner do) sets that group of messages back.
- Heavier rates need a link that can carry them: a 57600 baud radio carries about
  5 kB/s, and ATTITUDE at 50 Hz alone takes 2 kB/s of it.

## Info and stopping

**Info** has a **Live connection** section: the address, whether data is arriving and how
fast, where it comes from, how much has come (and any frames with bad checksums), and the
recording's path, with **Copy recording path** and **Request rates…**.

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

- **Rates** are only what the vehicle sends; see [Request rates](#request-rates).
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
