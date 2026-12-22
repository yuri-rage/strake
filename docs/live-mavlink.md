# Live telemetry

Strake plots MAVLink telemetry as it arrives, from SITL on your computer or from a vehicle
on the bench (over USB, a telemetry radio or a MAVLink router). The plots, map, 3D view, HUD,
Events & messages and Parameters update as data comes in, and everything received is saved
to a `.tlog` file that you can open later.

Strake listens, and sends nothing to the vehicle unless you ask it to change message rates
(see [Request rates](#request-rates)). Even then it sends only those requests, never a
heartbeat, so the vehicle never treats it as a ground station for failsafe purposes. It can
share a link with Mission Planner or MAVProxy.

## Connecting

**File → Connect…** offers three kinds of link:

| | Default | Use for |
|---|---|---|
| **UDP** (listen) | `0.0.0.0:14550` | Telemetry sent to this computer: MAVProxy's `--out`, `sim_vehicle.py`, mavlink-router, a radio bridge |
| **TCP** (connect) | `127.0.0.1:5760` | A server that sends telemetry, such as SITL's first serial port |
| **Serial** | 115200 baud | A flight controller's USB port, or a telemetry radio |

For **Serial**, pick a port from the list (⟳ looks again) or type its name (`/dev/ttyACM0`,
`COM3`), and choose the baud rate. A USB connection ignores the baud rate. A radio needs the
rate it is set to, usually 57600. Only one program can open a serial port at a time, so
close a ground station that has it open. On Linux, your user needs access to the port
(usually by being in the `dialout` or `uucp` group).

If a TCP or serial link is cut (the SITL restarts, the USB cable is unplugged), Strake keeps
what it has and connects again every second until the link is back, continuing in the same
log. Info shows **link lost; connecting again…** meanwhile, and counts the reconnects.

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

## Request rates

The vehicle decides which messages it sends and how often. Its `SRn_` parameters set the
rates for each serial port, and a ground station can request others (MAVProxy requests 4 Hz
by default). Attitude control needs higher rates than that.

**Info → Request rates…** lists the messages received so far, plus some useful ones that
haven't arrived, each with its measured rate over the last five seconds. To list any other
message in the MAVLink definitions (`GPS_RAW_INT`, `RPM`, …), type its name under
**Add message**.

Enter a rate for each message you want to change: a number in Hz, `default` (the vehicle's
own rate), or `off` (or `0`). Rows left blank are not changed. **Presets** fill in common
sets:

- **Attitude tuning:** ATTITUDE at 50 Hz; PID_TUNING, RC_CHANNELS and SERVO_OUTPUT_RAW at
  25 Hz. PID_TUNING is sent only for the axes selected in `GCS_PID_MASK`.
- **Position:** GLOBAL_POSITION_INT and LOCAL_POSITION_NED at 10 Hz.

**Send** sends the requests one at a time, and each row shows the vehicle's answer:

| Answer | Meaning |
|---|---|
| accepted | The vehicle now sends the message at that rate. |
| denied | The vehicle doesn't have that message, or the rate is faster than its main loop (`SCHED_LOOP_RATE`). |
| not sent | Strake has no address for the vehicle yet, or the network refused the request. The connection stays open. |
| no reply | No answer within 1.5 s. Usually `MAV_OPTIONS` bit 0 is set (see below), the link is one-way, or a router isn't forwarding commands. Strake waits an extra second before the next request, so a late answer isn't credited to the wrong row. |

### What Strake sends

- **One `COMMAND_LONG` (`MAV_CMD_SET_MESSAGE_INTERVAL`) per row, and nothing else.** It
  goes to the vehicle shown in the log, identified by its `HEARTBEAT` (not a ground station,
  companion computer, gimbal or camera). Strake never sends `HEARTBEAT`,
  `RC_CHANNELS_OVERRIDE` or `MANUAL_CONTROL`, the messages ArduPilot uses to decide that a
  ground station is present, so these requests can't trigger or delay a GCS failsafe.
- **Its own MAVLink ids.** Ground stations use system 255, component 190 (MAVProxy, Mission
  Planner and QGroundControl all do). Strake isn't a ground station, so it sends as
  component 155 (`MAV_COMP_ID_LOG`, a logging component) of a system id that nothing else
  on the link uses: 254, or the next free id below it. The id is chosen at the first
  request and shown in the dialog. The vehicle addresses its answers to that id, so they
  can't be confused with a ground station's.
- **`MAV_OPTIONS` bit 0.** ArduPilot accepts commands from any system id unless this bit is
  set, which limits it to the ground station's id (`MAV_GCS_SYSID`). With the bit set, the
  vehicle ignores Strake's requests and the rows show **no reply**. Set the rates from the
  ground station instead, or clear the bit while you work.
- **Where requests go.** Over UDP, to the address the vehicle's heartbeats come from (if
  MAVProxy is in between, it forwards them). Over TCP or serial, back over the same
  connection.

### How long rates last

ArduPilot applies a rate to the link the request arrived on and keeps it until the vehicle
reboots, or until a ground station sets stream rates on that link (`REQUEST_DATA_STREAM`),
which resets the rates of every message in those streams.

**MAVProxy does this every 15 seconds** (and `sim_vehicle.py` runs MAVProxy): it re-sends
its `streamrate` (4 Hz unless set otherwise) for all streams. A requested rate is then
accepted, holds for up to 15 seconds, and falls back to MAVProxy's. To keep your rates, type
this in MAVProxy first:

```
set streamrate -1
```

MAVProxy then stops requesting stream rates, and the vehicle's own `SRn_` rates apply to
everything you don't request. Mission Planner also requests stream rates when it connects,
and again when you change its telemetry rates.

Higher rates need a link with room for them. A 57600 baud radio carries about 5 kB/s, and
ATTITUDE at 50 Hz alone uses 2 kB/s of that.

## Info and disconnecting

For a live log, **Info** has a **Live connection** section showing the address, whether data
is arriving and at what rate, the sender's address, the number of frames received (and any
with bad checksums or dropped as duplicates), and the recording's path. Its buttons are
**Disconnect**, **Request rates…** and **Copy recording path**, and below them:

- **Clear** starts the plots afresh from now. Times still count from the start of the
  session.
- **Keep** sets a rolling window: **everything** (the default), or the last 1 to 60
  minutes. Older data leaves the plots, map and other panes, so a long session stays quick.
  The choice is saved for later connections.

Parameters, messages (STATUSTEXT) and mission, fence and rally items received earlier stay
through both, in Params, Messages and the map. Neither one changes the recording, which always
keeps everything.

To end a connection, use any of these:

- **File → Disconnect** (with several connections, choose one or **Disconnect all**)
- right-click the **● LIVE** badge and choose **Disconnect**
- **Disconnect** in Info

Disconnecting leaves the log open, so you can review the session afterward. Closing the log (File → Close log, Ctrl+W)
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

- **Message rates** are whatever the vehicle sends. To change them, see
  [Request rates](#request-rates).
- **Telemetry isn't a log.** PID review and MAGFit need DataFlash messages (PIDR, MAG…)
  that telemetry doesn't carry: while the log shown is live they say so instead, and
  Window → Panes grays them out. Spectrum's **Auto gyro** source is grayed out too, but
  **Active plot** works on any plotted series (RAW_IMU's gyro, for example, at a rate you
  request). Download the `.bin` log afterward for the rest.
- **Long sessions update less often.** Each update copies everything kept (see
  [How it works](#how-it-works)), so a session of several hours at high rates updates less
  frequently as it grows. The window itself stays responsive. **Keep** (in Info) caps what
  is kept, and with it the cost of each update.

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
instead of using more CPU. The window applies the same rule to itself: it measures how long
the panes take to redo their work after an update, and takes the next one no sooner than
five times that (an update that arrives meanwhile replaces the waiting one). A layout full
of expensive plots then updates less often instead of freezing. Info's health checks are
recomputed at most every two seconds.

[Manual](README.md) · [Exports and the command line](exports.md)
