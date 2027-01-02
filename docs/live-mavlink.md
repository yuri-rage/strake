# Live telemetry

Strake plots MAVLink telemetry as it arrives, from SITL on your computer or from a vehicle
on the bench (over USB, a telemetry radio or a MAVLink router). The plots, map, 3D view, HUD,
Events & messages and Parameters update as data comes in, and everything received is saved
to a `.tlog` file that you can open later.

Strake listens, and sends nothing to the vehicle unless you ask it to change message rates (see
[Request rates](#request-rates)), to download its parameters (see
[Download parameters](#download-parameters)) or to download its logs (see
[Download logs](#download-logs), which you can also set to happen on connecting). Even then it sends only those requests, never a
heartbeat, so the vehicle never treats it as a ground station for failsafe purposes. It can
share a link with Mission Planner or MAVProxy.

## Connecting

**File → Connect…** offers four kinds of link:

| | Default | Use for |
|---|---|---|
| **UDP** (listen) | `0.0.0.0:14550` | Telemetry sent to this computer: MAVProxy's `--out`, `sim_vehicle.py`, mavlink-router, a radio bridge |
| **TCP** (connect) | `127.0.0.1:5760` | A server that sends telemetry, such as SITL's first serial port |
| **USB/Serial** | 115200 baud | A flight controller's USB port, or a telemetry radio |
| **WebSocket** | `ws://localhost:56781` | Mission Planner's WebSocket server, or a bridge that passes MAVLink on, such as Glareshield's |

For **USB/Serial**, pick a port from the list, which names the USB device on each port
when it says (`COM5 · CubeOrange`), and choose the baud rate. ⟳ looks for ports again, and
**Other…** takes a port's name typed in (`/dev/ttyACM0`, `COM3`). With no port chosen
before, or one chosen before that is no longer there (the flight controller plugged in
again under another number), the first USB device is chosen; a port typed in under
Other… stays as typed. A USB connection ignores the baud rate. A radio needs the
rate it is set to, usually 57600. Only one program can open a serial port at a time, so
close a ground station that has it open. On Linux, your user needs access to the port
(usually by being in the `dialout` or `uucp` group).

For **WebSocket**, type the server's address: `ws://HOST:PORT`, or `wss://HOST:PORT` for
an encrypted link. Mission Planner serves one on port 56781 of the computer it runs on
while it is connected to a vehicle, so `ws://localhost:56781` reaches it on the same
computer (or `ws://` and that computer's address from another one). Strake's requests (rates,
log downloads) go through Mission Planner to the vehicle. A bridge that asks for a pairing
token takes it in the address: `wss://192.168.1.69:56781/?token=…`. The token is left out
of the log's name, and of the recording's file name. If the bridge refuses the token,
Strake says so and doesn't try again.

A `wss://` server's certificate must be signed by a known certificate authority. A bridge
that made its own certificate (a *self-signed* one, as the Glareshield bridge in Docker does)
isn't, so Strake asks whether to trust it and shows its SHA-256 fingerprint. Trust it only if
that matches your bridge's certificate: a browser shows the fingerprint when you open
`https://HOST:PORT` and view the certificate. Strake then accepts that certificate from that
host and port. **Preferences → Connections** lists the certificates you trusted, with
**Remove** for each. If the bridge comes back with another certificate while Strake is
connecting again (a self-signed bridge that made a new one), the session ends there, and
Strake asks the same way.

If a TCP, serial or WebSocket link is cut (the SITL restarts, the USB cable is unplugged),
Strake keeps what it has and tries to connect every second until the link is back. It then
continues in the same log. Info shows **link lost; connecting again…** meanwhile, and counts the
reconnects.

For SITL, `sim_vehicle.py` already has MAVProxy send telemetry to `127.0.0.1:14550` (unless
started with `--no-extra-ports`), so connect with the UDP defaults:

```sh
sim_vehicle.py -v ArduCopter
```

Don't also add `--out=udp:127.0.0.1:14550`: MAVProxy would then send every message to that
port twice. Strake drops the copies and counts them under **Duplicates** in Info, but it's
better not to send them. When only some messages arrive twice (Info gives their share), the
network on the way is repeating packets (a Wi-Fi repeater, a mesh, a bridge loop): no data
is lost, and the copies are dropped the same way.

If another program (a ground station) is already listening on 14550, give Strake its own
port: add `--out=udp:127.0.0.1:14552` to `sim_vehicle.py`, or type `output add
127.0.0.1:14552` in a running MAVProxy, and connect to UDP `0.0.0.0:14552`.

The connection opens as a log named for its address (`udp:14550`), listed in the log menu
with any other open logs, and a red **● LIVE** badge appears beside that menu. The badge
turns gray when no data has arrived for two seconds, and reads **● LIVE · reconnecting**
while a cut link is being connected again. Hover over it to see the message rate, and click
it to show the live log; click it again, with the live log shown, to bring its **Info** pane
forward (the connection and the recording). Right-click it for the live log's Info or to
disconnect.

To listen on several ports at once, connect again. The badge then shows the number of
connections (**● LIVE ×2**), its tooltip lists each one, and each click shows the next.

The dialog remembers the last address you used.

## Following

A new connection starts in *following* mode: the plots show the last 30 seconds with the
newest data near the right edge. The cursor stays with the newest data, a fraction of a
second behind it so that everything moves smoothly between updates, and the map, 3D view,
HUD, Events & messages and Parameters all show the current state. Hovering over a plot
still reads the values under the pointer.

- **Drag** a plot, **scroll sideways**, **right-drag** a box, or type a time in the
  command palette (`cursor`, `goto`, `measure`) to look back. Following stops, and the
  plots stay where you put them while new data keeps arriving.
- The **mouse wheel** (zoom), **Fit** and **double-click** change how much time is shown.
  Following continues at the new width.
- While the log shown is live, the **▶ button** at the top right (or **Space**) turns
  following back on or off, and the speed menu is hidden. The plots follow the live log
  shown; while you look at a recorded log they stay put. ▶ plays a recorded log normally;
  that stops following until you switch back to the live log and press ▶ again.

## Request rates

The vehicle decides which messages it sends and how often. Its `SRn_` parameters set the
rates for each serial port, and a ground station can request others (MAVProxy requests 4 Hz
by default). Attitude control needs higher rates than that.

**Info → Request rates…** (or the command palette's "Request message rates") lists the
messages received so far, plus some useful ones that haven't arrived, each with its
measured rate over the last five seconds. To list any other message in the MAVLink
definitions (`GPS_RAW_INT`, `RPM`, …), type its name under **Add message**.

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

## Download parameters

A vehicle sends a parameter when a ground station asks for it, or when it changes, so the
[Parameters](panes.md#parameters) pane of a live log starts with few or none. To see them all,
click **Download parameters** above its list (or find it in the command palette).

- **All at once, with defaults.** Strake reads the file ArduPilot makes of its parameters
  (`@PARAM/param.pck`, over MAVLink FTP), about 20 kB. That takes a second or two over USB or a
  network, and longer over a radio. To stop it, find **Stop downloading parameters** in the
  command palette.
- **Only when you ask.** Strake doesn't do this on connecting, since it uses the vehicle's
  link. Later changes still show as the vehicle sends them; **Refresh parameters** reads them
  all again.
- **It is allowed while the vehicle is armed.** It waits for a log download to end, and log
  downloads wait for it.
- **The recording keeps them,** as `PARAM_VALUE` messages from component 190, as MAVProxy's
  recordings do. The defaults aren't in it: telemetry has no message for them.
- **It reads only.** Strake never changes a parameter on the vehicle.
- A vehicle that doesn't offer the file (not ArduPilot, or built without it) gets a message
  saying so.

## Download logs

**File → Download logs…** (also in Info, and in the command palette) lists the DataFlash logs on
the vehicle's SD card or flash chip (see [Boards that log to a flash
chip](#boards-that-log-to-a-flash-chip)), newest first, with each one's time and size. Tick the
ones you want (the box in the header ticks all or none; Shift+click ticks or clears every log
between that one and the last clicked) and choose **Download *n* ticked**, or **Download
newest** for the flight just flown. They are saved as `.bin` files named for their time in local
time, for example `2026-12-19 12-27-17.bin` (`log 4.bin` if the vehicle didn't know the time).
Each vehicle's logs go in a folder of their own, inside the `downloads` folder in Strake's data
folder, or the folder you choose with **Choose…**. It sits in a folder for the vehicle's type
(`Copter`, `Plane`, `Rover`, `Sub`, `Tracker` or `Blimp`), and is named for the board, its
firmware version, and a code made from the board's unique ID, for example
`Copter/CubeOrangePlus-bdshot-4.7.3-3A00F12C`:

- **The type** comes from the banner's firmware line (`ArduCopter V4.7.3 …`), else from
  the vehicle's HEARTBEAT. A vehicle of no known type gets no type folder.

- **The board** is the build target the vehicle names in its banner. If the banner doesn't
  name it, the board's type number stands in (`board140`), or `board` for one without
  (SITL).
- **The firmware version** has `-beta`, `-rc` and so on unless it is a release.
- **The code** is the first 8 hex digits of the SHA-256 hash of the board's unique ID. It
  tells apart vehicles that have the same board and firmware. It isn't the firmware's git
  hash, which ArduPilot shows after its version.

After a firmware update, the vehicle's logs go in a new folder with the new version; the code
stays the same. The download buttons wait for the board, a second or two after the dialog opens,
so that each log goes in its vehicle's folder. A board that doesn't give its ID has its logs
saved straight into the download folder. A name already taken gets ` (2)` and so on; nothing is
overwritten.

- **Open each log when it has downloaded** (on by default) opens it beside the live log,
  also when it finishes after you have closed the dialog.
- Each row shows its progress, speed and time left, then the file it was saved as, with
  **Open**.
- **Stop** ends the download. What has arrived is kept beside the destination (as
  `.bin.part`, with `.bin.part.blocks` listing which parts those are). Downloading the same
  log again, to the same folder, goes on from there, even after reconnecting. A download cut
  short by the link dropping is kept the same way. **Stop and discard** stops active
  downloads and deletes their partial files (not those of downloads stopped earlier).
- If another program has a file open on the vehicle, or a link cut ended the vehicle's
  side of a download, Strake waits a few seconds and opens the log again.
- **Delete *n* ticked…** deletes the ticked logs from the vehicle, each on its own, after
  you confirm. The newest log is left alone: ArduPilot may still be writing it.
- **Refresh list** asks for the list again, after a flight for example.
- Closing the dialog doesn't stop the downloads. The status bar then shows the one under
  way (click it to show the dialog again), and a notice tells when each is done or failed.

### Download new logs on connecting

**Download new logs when a vehicle connects** (off by default; in the dialog, in
**Preferences → Connections**, and in the command palette) downloads, each time a vehicle
connects (and, when you turn it on, from each vehicle connected then), every log on it that
the download folder doesn't have yet:

- They go in the vehicle's own folder, as the dialog's downloads do.
- A log counts as there if a `.bin` file in the download folder, or in a folder inside it (three
  levels down), has the log's size and the name Strake gives it (` (2)` and so on allowed, and a
  name from another time zone, if your computer's has changed). So logs moved into folders of
  your own aren't downloaded again. A log renamed or cut short is downloaded again, under a new
  name; nothing is overwritten.
- Strake lists the logs twice, three seconds apart. If the newest log grew in between,
  ArduPilot is still writing it (it logs while disarmed with `LOG_DISARMED` set), and it is
  left out.
- **Only logs newer than the last one downloaded from that vehicle** leaves older logs on the
  vehicle alone, such as those from before you used Strake with it. The last one downloaded is
  the newest log in the vehicle's own folders (every folder ending in its code, one for each
  firmware it had, in the download folder or a type folder inside it), by the times in Strake's
  file names; with none there, every log it lacks is downloaded. A log the vehicle has no time
  for is always downloaded. This suits a fleet: each vehicle has its own folders, so each one's
  last log is its own.
- They download newest first, as the dialog's would, and only while the vehicle is
  disarmed. A notice says how many are downloading; another tells only of one that failed.
  They aren't opened, whatever **Open each log when it has downloaded** says.

This runs once per connection, and at once for the vehicles connected when you turn it on. To
look again later, use the dialog, or turn it off and on. If a listing fails, nothing is
downloaded, and a notice says why.

Strake downloads and deletes only while the vehicle is disarmed, to avoid competing with
the flight for the link's bandwidth. While the vehicle is armed, the dialog says so and
waits.

Downloads work with ArduPilot 4.3 and later. The time shown is when the vehicle last wrote
to the log, the time Mission Planner's log list shows. Released firmware up to 4.6 lists no
times (timed listings, ListDirectoryWithTime, are newer); the logs then show no time, and
the files are named by number (`log 4.bin`).

### How it works

To name the vehicle's folder, Strake asks for `AUTOPILOT_VERSION`
(`MAV_CMD_REQUEST_MESSAGE`, up to three times if unanswered). It gives the board's unique
ID (`uid2` when the board fills it, else `uid`), the firmware version and the board's type
number. Strake then asks for the banner (`MAV_CMD_DO_SEND_BANNER`) and waits up to 1.5
seconds for its firmware line, which gives the vehicle's type, and the line that names the
board, which ends with its ID.

Before the first listing, Strake reads the vehicle's
`LOG_BACKEND_TYPE` (one `PARAM_REQUEST_READ`, unless a ground station on the link has
already fetched it). With
Block set and File not, the board logs in raw blocks to a flash chip, and Strake uses
ArduPilot's log messages (`LOG_REQUEST_*`): see
[Boards that log to a flash chip](#boards-that-log-to-a-flash-chip). Otherwise, Strake uses
MAVLink FTP (`FILE_TRANSFER_PROTOCOL`), as ArduPilot's `GCS_FTP` serves it: the log folder
is listed, and each log read as a file. If the vehicle doesn't answer, Strake uses FTP for
that listing, and asks again at the next **Refresh list**; an answer that comes later (a
ground station fetching parameters) is used once nothing is under way.

- **The log folder** depends on the board: `/APM/LOGS` on a flight controller's SD card or
  on a flash chip with a filesystem (LittleFS), `logs` in SITL, and others on Linux boards;
  Strake tries each.
- **Speed.** The vehicle can send a log in bursts or one packet per request. Strake times
  both on your link and uses the faster: bursts over USB, single requests over a radio.
  Strake asks again for any packet that is lost, so the file is exact, and progress never
  goes back. Point at a download's progress bar (or, once done, its file name) to see the
  speeds it measured. [Development](development.md#log-download) has the details.
- **The size comes from opening the file,** so a lost final packet costs nothing.
- **No heartbeat.** ArduPilot needs none to answer FTP, so Strake sends nothing but the
  requests. Its first request of a connection closes any FTP session Strake left open
  before.
- If nothing new arrives for 20 seconds while Strake asks for data, the download stops with
  what it has, to go on from later. Waiting for a busy vehicle and for a cut link to come
  back don't count.
- **Another program's transfer.** Firmware up to 4.6 serves one file at a time. While
  another ground station (or Strake before it reconnected) holds a file open, the vehicle
  refuses other requests until it has been left alone for 3 seconds, so Strake waits
  3.5 seconds between tries rather than asking at once.

The log's data isn't written to the session's recording (the `.bin` file is the copy), and
doesn't appear in the plots. FTP between the vehicle and other programs on the link is
recorded as usual.

### Boards that log to a flash chip

Most boards without an SD card log in raw blocks to a flash chip (ArduPilot's Block
backend, `LOG_BACKEND_TYPE` = 4). There is no file to read, so Strake lists and downloads
these logs with `LOG_REQUEST_LIST` and `LOG_REQUEST_DATA`, as Mission Planner does. The
dialog works the same way, with these differences:

- **Logs are numbered by their place in the list**, oldest first (1, 2, …), not by the
  log's own number. When the chip is full, the vehicle overwrites its oldest log, and every
  place moves down by one. Strake asks for each log's entry again just before downloading
  it. If the list has changed since it was listed, the download fails with a message to
  **Refresh list**, rather than saving another log under that one's name.
- **Erase all logs…** replaces Delete: a flash chip can only erase every log at once
  (`LOG_ERASE`). Strake asks you to confirm, waits for the vehicle's "Chip erase complete",
  then lists again.
- **The vehicle doesn't log while Strake lists or downloads,** nor for 10 seconds after.
  When a download is stopped part way, Strake sends `LOG_REQUEST_END` so logging resumes.
- **Listing waits while the vehicle is armed,** as downloads do: ArduPilot answers these
  messages only while disarmed.
- **Speed.** The vehicle sends 90 bytes a message. A message lost on the way leaves a hole
  that Strake asks for again once the stream has ended, so the file is exact. SITL's TCP
  port carries a few MB/s this way.
- A size in the list is whole flash pages. A log ends where the vehicle's data does, so a
  file can come out a little smaller than its size in the list.

Speeds depend on the link: USB and SITL's TCP port carry a few MB/s. A telemetry radio at
57600 baud carries under 5 kB/s, and a download takes most of it, so other telemetry slows
while it runs; a 100 MB log still takes about six hours that way. Take the SD card out for
big logs.

## Info and disconnecting

For a live log, **Info** has a **Live connection** section showing the address, whether data
is arriving and at what rate, the sender's address, the number of frames received (and any
with bad checksums or dropped as duplicates), and the recording's path. Its buttons are
**Disconnect**, **Request rates…**, **Download logs…** and **Copy recording path**, and
below them:

- **Clear** starts the plots afresh from now. Times still count from the start of the
  session.
- **Keep** sets a rolling window: **everything** (the default), or the last 1 to 60
  minutes. Older data leaves the plots, map and other panes, so a long session stays quick.
  The choice is saved for later connections.

Parameters, messages (STATUSTEXT) and mission, fence and rally items received earlier stay
through both, in Parameters, Events & messages and the map. Neither one changes the recording,
which always keeps everything.

To end a connection, use any of these:

- **File → Disconnect** (with several connections, choose one or **Disconnect all**)
- right-click the **● LIVE** badge and choose **Disconnect**
- **Disconnect** in Info

Disconnecting leaves the log open, so you can review the session afterward. Closing the log
(File → Close log, Ctrl+W) disconnects it too, and removes it from the log menu. If no data
arrived at all, the log closes automatically and its empty recording is deleted.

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
- **Telemetry isn't a log.** PID review, Analytic Tune, SysID, MAGFit and Airspeed Fit
  need DataFlash messages (PIDR, RATE, MAG, ARSP…) that telemetry doesn't carry: while the
  log shown is live they say so instead, and the Tools menu and Window → Panes gray them
  out. Spectrum's **Auto gyro** source is grayed out too, but
  **Active plot** works on any plotted series (RAW_IMU's gyro, for example, at a rate you
  request), and is computed again up to twice a second as data comes in. Download the
  `.bin` log afterward for the rest
  ([Download logs](#download-logs)).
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

Strake reads the link with the same decoder it uses for `.tlog` files, so a live session
shows the same data as its recording. New data comes to the panes up to ten times a second,
and less often as a long session grows or a layout of many plots gets slower to redraw, so
Strake stays responsive instead of freezing. While following, the plots scroll and the map,
3D view and HUD move smoothly between updates, a fraction of a second behind the newest
data. See [Development](development.md#live-telemetry) for
the details.

[Manual](README.md)
