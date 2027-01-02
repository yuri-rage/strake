# Exports and the command line

An export never replaces the log it is made from: choose another name. A failed export (a full
disk, say) leaves no partial file, and a file it was to replace stays as it was.

## File → Export

An export that doesn't apply to the log shown (a slice of a `.tlog` from a `.bin`, KML with
no GPS track) is grayed; hover over it for why.

| Export | Writes |
|---|---|
| KML / KMZ | The flight path per flight mode, missions, fences, rally points, camera photos and events, for Google Earth |
| Missions, fences & rally points | `.waypoints` files (Mission Planner / QGroundControl format) for any version in the log, including ones replaced in flight |
| Files in the log | The files ArduPilot logged (system files on arming, Lua scripts), each copy as logged, into a folder; a file already there is never replaced (see [Info](panes.md#info)) |
| Minimal parameters (.param) | The parameters without what belongs to this vehicle alone, to set up another airframe like it (see [Minimal parameters](#minimal-parameters)) |
| Text log (.log) | An exact text copy of a `.bin`; it converts back to the same `.bin`, bit for bit |
| Binary log (.bin) from this text log | A `.bin` from the open text log |
| Convert a text log file to .bin | A `.bin` from any text log on disk, without opening it |
| MATLAB file (.mat) | Every message of a `.bin` or `.tlog` as matrices, in the layout Mission Planner writes (see [MATLAB](#matlab)) |
| Anonymized .bin | Positions moved to a random place on Earth (see [Anonymize](#anonymize)) |
| Copy with notes (.bin) | The whole `.bin` unchanged, with its [notes](panes.md#notes) written into it; your log itself is never changed |
| Plots' time range (.bin / .tlog) | A smaller log covering only the plots' time range (see [Slice](#slice)); a `.bin` can be anonymized in the same step |
| Plot data (CSV) | The active plot's visible series, expressions and custom series included (each column as the plot computes it), over the time in view (within the [filter](plots.md#filter)'s kept time) or the whole log |

The panes export too:

- **Parameters → Export:** a `.param` file of all parameters as at the end of the log, all
  parameters at the cursor, only the non-default ones, or only those you gave a
  [new value](panes.md#edit-parameters); **Minimal configuration…** opens the
  dialog below.
- **Spectrum**, **Analytic Tune**, **MAGFit** and **Airspeed Fit:** the filter, gain,
  compass or airspeed parameters they suggest or you edit, as `.param` files. Spectrum's
  **PNG…** saves the spectrum as an image.
- **Rows → Export CSV…**, or right-click a message in Fields: one message's rows as CSV.
- **File → Custom series → Export custom series…**: every custom series, as a `.ron` file
  that **Import custom series…** reads.
- **Screenshot**, at the top right of each plot: the plot and its legend, copied to the
  clipboard and saved as a PNG.
- **Video → Export…:** the video with its overlay drawn in, as an MP4
  ([Video](map-3d-hud.md#video)). **Overlay → Save layout…** saves the overlay's layout as a
  file to load later.
- **Notes → Export…:** a log's notes as a `.notes.json` file, to share without the log
  ([Notes](panes.md#notes)).
- **Mission → Export…** and **Plans → Export…** on the map: missions, fences and rally points
  as `.waypoints` files, as in the table above.

## Minimal parameters

**File → Export → Minimal parameters (.param)…** (or **Minimal configuration…** in the
Parameters pane's **Export**) saves a `.param` file to set up another airframe like this
one. It leaves out what belongs to this vehicle alone, as the Minimal Configuration of
ArduPilot's [Hardware Report](https://firmware.ardupilot.org/Tools/WebTools/HardwareReport/)
does.

- **Start from:** all parameters, or only those changed from their defaults (when the log
  holds the defaults: `PARM.Default` in a recent `.bin`).
- Each group is left out unless you tick it:
  - Inertial sensors: gyro and accel calibration and IDs, use, position.
  - Compass: calibration, ordering, IDs, use, declination.
  - Barometer: calibration, IDs, wind compensation.
  - Airspeed: type, calibration, use.
  - AHRS: trim, orientation.
  - RC: calibration, reversals, dead zone, options, flight modes.
  - Stream rates, per MAVLink port (`SR0_*` or `MAV1_*`, and so on).
  - OSD: general settings, screens 1–4, parameter screens 1–2.
- Hover over a group to see its parameters in this log. A group the log has none of is
  grayed.
- Never saved:
  - the vehicle's counters (`STAT_*`, `SYS_NUM_RESETS`) and read-only values
    (`FORMAT_VERSION`, `MIS_TOTAL`, `FENCE_TOTAL`, `RALLY_TOTAL`);
  - the IMUs' temperature calibration (`INS_TCAL1_*` and so on): it is fitted to this
    board's IMUs and means nothing on another. `INS_TCAL_OPTIONS`, a setting, is kept.

The groups and their parameters are Hardware Report's, except that Hardware Report keeps the
temperature calibration.

## Slice

A slice is a smaller log for sharing one incident. It holds:

- the records or frames in the time range,
- the message formats (for `.bin`),
- the parameters, and mission / fence / rally items, logged up to its end,
- the mode, arming state and EKF origin at its start (a log that never logged its arming,
  as happens when logging starts at arming, gets an `ARM` record at the slice's start,
  method 100, "unknown"),
- the boot messages that identify the firmware and board.

From the app, zoom the plots to the incident and use **File → Export → Plots' time range**.
From the command line, give the times, or a condition. Times are log time: seconds since
boot, as `strake-dump` prints them, whatever the app's Time setting shows.

```sh
strake-convert slice IN OUT 120 185              # from 120 s to 185 s
strake-convert slice IN OUT --where "CTUN.Alt > 50"   # the span where the condition holds
```

### Notes in a slice

When the log has [notes](panes.md#notes), **File → Export** offers two switches:

- **Include notes in slices** (on by default): a sliced `.bin` carries the notes that overlap
  its time range, so whoever opens it in Strake sees them. A sliced `.tlog` gets them in a
  `.notes.json` file beside it instead.
- **Include notes when anonymizing** (off by default): the same for anonymized logs. Read
  the notes first. They can name places and people, and they carry their author's name.

Both are also in the command palette (**Include notes in slices**, **Include notes in
anonymized logs**, or **Leave notes out of …** while on).

With a switch off, the output holds nothing of Strake's: notes the input carried are
removed, and the file is as ArduPilot wrote it, less what was cut. On the command line,
`--notes` includes them (yours from the app, and any the input carries); without it, they
are left out.

## MATLAB

**File → Export → MATLAB file (.mat)** writes the log for MATLAB, Octave or SciPy
(`scipy.io.loadmat`), in the layout Mission Planner's MATLAB export uses, so scripts written for
its files work on these.

From a `.bin`:

- `ATT`, `GPS_0`, …: one matrix per message, a row per record. The first column is the
  record's line number in the log (every record counts, from 1), then each field in the
  message's order. A message with an instance field (IMU, GPS, BARO, …) has one matrix per
  instance, named `NAME_0`, `NAME_1` and so on. Text fields are 0, unless their text is a number.
- `ATT_label` and so on: each matrix's column names, `LineNo` first.
- `MSG1`: each text message as a cell (`MSG`, its time, its text). `ISBD1` likewise.
- `PARM`: each parameter's name and last value, sorted by name.
- `Seen`: the messages the log holds.

From a `.tlog`, each field of each message is a matrix named `field_mavlink_message_t`, such as
`roll_mavlink_attitude_t`. Each row holds when the message arrived, as a MATLAB date number
in this computer's time zone, then the field's value. Arrays and text are left out, as are
ground stations' heartbeats.

Values are as logged. Mission Planner reads them from text, so its last decimals can differ.
It also drops text messages that hold a colon or a comma; Strake keeps them. A matrix can't
be over 4 GiB, a limit of the file format: for a very large log, export a [slice](#slice)
first. The log is read several times rather than held in memory, so a large log takes a
while.

## Anonymize

Anonymizing a `.bin` does the following:

- Moves every position to a random point on Earth. Distances and shapes are preserved to
  within about 0.2 m.
- Shifts absolute altitudes by a random ±400 m: position altitudes, camera GPS altitudes
  (`GPSAlt`) and terrain heights (`TERR.TerrH`) in records that hold a position, and those
  logged without one (`BARO.AltAMSL` and the EKF origin's height, `XKF1.OH`).
- Zeros the fields that give the geoid height: `GPA.Und`, and heights above the ellipsoid
  (`GPA.AEl`, and `AERN.Alt`, `GSN1.Alt` and `VNKF.Alt` from Aeron, Trimble and VectorNav
  navigation units). The geoid height depends only on the place, so it narrows down the location.
- Zeros the ground pressure parameters (`BARO1_GND_PRESS`, `GND_ABS_PRESS`, …). ArduPilot
  corrects them for the field's elevation, so together with `BARO.Press` they give the true
  altitude. The `altitude()` function needs them, so it doesn't work on an anonymized log
  unless you give it a ground pressure.
- Zeros the altitudes ArduPilot writes in text messages, such as "Field Elevation Set: 584m".
- Finds position fields by their name or by their logged units (degrees of latitude or
  longitude), so it also moves the replay messages' home and origin (`RFRN`, `RSO2`, `RSO3`,
  `RSLL`).
- Moves the positions in MAVLink commands the vehicle received (`MAVC`), such as "fly to
  here", set home and set ROI.
- Moves guided mode targets (`GUIP.pX`, `pY`) where they are a latitude and longitude, which
  ArduPilot labels as meters. Their altitude (`pZ`) is zeroed, unless it is above the
  terrain: the log doesn't say what it is measured from.
- Rewrites location parameters such as `SIM_OPOS_*`, `AHRS_ORIGIN_*` and `BCN_LATITUDE` /
  `BCN_LONGITUDE` / `BCN_ALT`, and the field elevation (`BARO_FIELD_ELV`).
- Removes the copies of the vehicle's files that ArduPilot puts in the log (`FILE`). They
  include the board's storage, which holds the mission, fence and rally points, every
  parameter and the MAVLink signing key, and your Lua scripts.
- Clears what identifies the vehicle or its owner:
  - the board's unique ID in the text messages (`MSG`), and those of DroneCAN devices
    (`CAND.UID1`, `CAND.UID2`);
  - serial numbers (`BRD_SERIAL_NUM`, `BATTn_SERIAL_NUM`) and the aircraft's ICAO address
    (`ADSB_ICAO_ID`);
  - IP and MAC addresses in parameters (`NET_IPADDR0`, `NET_MACADDR0`, …);
  - the file names of Lua scripts (`SCR.Name`).
- Removes raw GNSS data (`GRAW`/`GRXH`/`GRXS`/`SBRH`/`SBRM`), and ADS-B and AIS records: their
  aircraft and vessel IDs (ICAO address, MMSI) can be looked up in tracking services.
- Zeros any latitude/longitude field it can't classify, and lists it.

The random offsets are never stored.

> [!CAUTION]
> Anonymizing does **not** hide the following, any of which could narrow down the location or
> the owner:
> - The shape of the track itself, which could be matched against roads or a field outline.
> - Magnetic field strength and declination (`MAG`, `COMPASS_DEC`).
> - GPS time combined with sun or weather data.
> - The relative terrain profile.
> - Barometric pressure (`BARO.Press`), which gives the approximate elevation above sea
>   level. Weather records for the log's date make it closer. Airspeed Fit needs it.
> - What else the text messages (`MSG`) say, for example coordinates or names written by
>   scripts.
> - Rally point altitudes (`RALY.Alt`, relative to home) are left as they are; a rally point
>   saved with an absolute altitude keeps it.

`strake-convert anonymize --dry-run IN.bin` lists the fields it would change and writes
nothing.

## strake-convert

`strake-convert` does the app's exports without opening a window. The `.deb`, `.tar.gz` and
Windows packages install `strake-convert` and `strake-dump` beside `strake`. On macOS they
are in `Strake.app/Contents/MacOS/`. The AppImage carries them too but only starts the app,
so on Linux use the `.deb` or `.tar.gz` for the command-line tools.

```
strake-convert to-text   IN.bin OUT.log     # exact text copy
strake-convert to-bin    IN.log OUT.bin     # back to binary (bit-identical round trip)
strake-convert mat       IN     OUT.mat     # MATLAB file, Mission Planner's layout (.bin or .tlog)
strake-convert kml       IN     OUT.kml|kmz # track per flight mode, missions, fences, rally points, events
strake-convert plans     IN     OUTDIR      # every mission, fence and rally version as .waypoints
strake-convert anonymize IN.bin OUT.bin
strake-convert anonymize --dry-run IN.bin   # list the fields it would change, write nothing
strake-convert slice     IN OUT T0 T1          # see Slice, above; --anonymize for .bin, --notes
strake-convert slice     IN OUT --where EXPR
strake-convert notes     IN.bin OUT.bin     # a copy with its notes in it, as Copy with notes
strake-convert replay    IN.tlog udp:HOST:PORT  # send it over UDP as recorded (--speed X)
```

`replay` lets you try [live telemetry](live-mavlink.md) without a vehicle. It sends a
`.tlog`'s messages at their original pace (or `--speed` times faster) until the file ends.

## strake-dump

```
strake-dump [--dialect DIR] LOG [MSG [FIELD…]]
```

With only a log, it prints a summary: vehicle, firmware, board, time range, message counts,
modes and events. With a message, it prints that message's rows as CSV, optionally only the
fields named.

```sh
strake-dump flight.bin                 # summary
strake-dump flight.bin GPS             # every GPS row, all fields
strake-dump flight.bin GPS Status Spd  # just those fields
```

Both tools take `--dialect DIR` to read `.tlog` files with a folder of MAVLink definitions
(`ardupilotmega.xml` and its includes) instead of the ones the app uses.

[Manual](README.md) · Next: [Settings and files](settings.md).
