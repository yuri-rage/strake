# Log finder

![The Triage workspace: Log finder beside Info](img/finder.png)

Log finder (**Window → Panes → Log finder**, or the **Triage** workspace, Ctrl+5) lists every
log in a folder or on an SD card, so you can find a flight without opening each file. It
reads only what the summary needs, so a card full of logs is listed quickly. It does the job
of ArduPilot's [Log Finder](https://firmware.ardupilot.org/Tools/WebTools/LogFinder/)
WebTool.

**Choose folder…** picks the folder; **Rescan** reads it again. Strake remembers the folder
for next time, and reads it in the background at startup, once the logs being opened have
loaded, so the list is ready when you open Log finder.

| Column | Shows |
|---|---|
| Health | Errors (E) and warnings (W) from the same checks as the Info pane: EKF, vibration, power, battery, GPS, compass, RC, motors and more. Hover for the list. These are hints on where to look, not verdicts. |
| Date | From GPS time |
| Vehicle | From the firmware banner |
| Modes | The flight modes used |
| Duration | How long the log runs |
| Alt / Dist | Highest altitude above home (or the barometer's zero), and distance flown |
| Size | The file's size |

- Type in the filter box to filter by file name, vehicle, firmware, mode or health.
- **Armed only** hides logs where the vehicle never armed.
- **Health issues** shows only logs with warnings or errors.

  Armed only and Health issues are not remembered between sessions: left on, they could
  hide most logs the next time.
- Click a column heading to sort by it.
- Click a file name to open the log.

[Manual](README.md) · Next: [Exports and the command line](exports.md).
