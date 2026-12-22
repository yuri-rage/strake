# Live telemetry

Strake plots MAVLink telemetry as it arrives, from SITL on your computer or from a vehicle
on the bench (through a telemetry radio or a MAVLink router). The plots, map, 3D view, HUD,
Events & messages and Parameters update as data comes in, and everything received is saved
to a `.tlog` file that you can open later.

Strake only listens. It sends nothing to the vehicle: no heartbeats, no stream requests and
no commands. The vehicle therefore never treats it as a ground station for failsafe
purposes, and it can share a link with Mission Planner or MAVProxy.

## Connecting

**File → Connect…** offers two kinds of link:

| | Default | Use for |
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

The connection opens as a log named for its address (`udp:14550`), listed in the log menu
with any other open logs, and a red **● LIVE** badge appears beside that menu. The badge
turns gray when no data has arrived for two seconds. Hover over it to see the message rate,
and click it to show the live log.

To listen on several ports at once, connect again. The badge then shows the number of
connections (**● LIVE ×2**), its tooltip lists each one, and each click shows the next.

The dialog remembers the last address you used.

## Following

A new connection starts in *following* mode: the plots show the last 30 seconds with the
newest data near the right edge, and the cursor stays on the newest data, so the map, 3D
view, HUD, Events & messages and Parameters all show the current state. Hovering over a plot
still reads the values under the pointer.

- **Drag** a plot, **scroll sideways**, or **right-drag** a box to look back. Following
  stops, and the plots stay where you put them while new data keeps arriving.
- The **mouse wheel** (zoom), **Fit** and **double-click** change how much time is shown.
  Following continues at the new width.
- While the log shown is live, the **▶ button** at the top right (or **Space**) turns
  following back on or off, and the speed menu is hidden. If you switch to a recorded log,
  ▶ plays it normally; that stops following until you switch back to the live log and
  press ▶ again.

## Info and disconnecting

For a live log, **Info** has a **Live connection** section showing the address, whether data
is arriving and at what rate, the sender's address, the number of frames received (and any
with bad checksums or dropped as duplicates), and the recording's path, with **Disconnect**
and **Copy recording path** buttons.

To end a connection, use any of these:

- **File → Disconnect** (with several connections, choose one or **Disconnect all**)
- right-click the **● LIVE** badge and choose **Disconnect**
- **Disconnect** in Info

Disconnecting leaves the log open, so you can review the session afterward. A TCP
connection also ends when the server closes it. Closing the log (File → Close log, Ctrl+W)
disconnects it too, and removes it from the log menu. If no data arrived at all, the log
closes automatically and its empty recording is deleted.

## The recording

Each frame is written to a `.tlog` as soon as it arrives. Recordings go in the `recordings`
folder inside Strake's data folder (see
[Where Strake keeps its files](settings.md#where-strake-keeps-its-files)) and are named for
the connection's start time and address, for example
`2026-12-21_14-30-05_udp-14550.tlog`. Timestamps come from this computer's clock at the
moment each frame arrived, so wall-clock time (**Time** under each plot) works. After you
stop the connection, the log's file is the recording: Reopen closed log, Reload tlogs and
the exports all use it.

Strake deletes only empty recordings. Remove old ones from the folder yourself.

## Limits

- **Message rates** are set by the vehicle: its `SRn_` parameters set them for each serial
  port, and MAVProxy's `set streamrate` overrides them (MAVProxy requests 4 Hz by default).
  Attitude control needs higher rates; for example, `SR0_EXTRA1 25` sends ATTITUDE at 25 Hz
  on serial port 0. Strake doesn't request rates, because that would mean sending.
- **Telemetry isn't a log.** The tuning tools (Spectrum, PID review, MAGFit) need DataFlash
  messages, such as raw IMU samples or PIDR, that telemetry doesn't carry. Download the
  `.bin` log afterward for those.
- **No serial ports.** Use MAVProxy or mavlink-router to forward a serial link to UDP.
- **Long sessions update less often.** Each update copies everything received so far (see
  [How it works](#how-it-works)), so a session of several hours at high rates updates less
  frequently as it grows. The window itself stays responsive.

## Trying it without a vehicle

`strake-convert replay` sends a recorded `.tlog` over UDP at its original pace:

```sh
strake-convert replay flight.tlog udp:14550            # to 127.0.0.1:14550
strake-convert replay flight.tlog udp:192.168.1.5:14550 --speed 5
```

Then choose **File → Connect…**, UDP, `0.0.0.0:14550`.

## How it works

A background thread owns the socket and a MAVLink decoder. It is the same decoder that
reads `.tlog` files, so a live session and its recording produce the same data. The thread
writes each frame to the recording and periodically builds a complete log of everything
received so far, including the vehicle's track. The window swaps that log in between
frames, under the same name, so no pane sees the data change while drawing.

Updates arrive at most five times a second, and building them may use at most a fifth of
the time. As a long session makes each build more expensive, updates become less frequent
instead of using more CPU. Info's health checks are recomputed at most every two seconds.

[Manual](README.md) · [Exports and the command line](exports.md)
