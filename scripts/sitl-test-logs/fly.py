"""Fly an ArduPilot SITL vehicle through a short scripted flight for Strake's test logs.

usage: fly.py VEHICLE WORKDIR   (VEHICLE: copter, copter-pid, plane, plane-sysid, rover)
Starts the SITL binary in WORKDIR, flies, stops it. The DataFlash log is WORKDIR/logs/*.BIN,
the telemetry WORKDIR/flight.tlog.
"""
import math, os, subprocess, sys, time
from pymavlink import mavutil

AP = os.environ.get("ARDUPILOT", os.path.expanduser("~/Projects/ardupilot"))
vehicle, work = sys.argv[1], sys.argv[2]
os.makedirs(work, exist_ok=True)
for f in ("eeprom.bin",):
    if os.path.exists(os.path.join(work, f)):
        os.remove(os.path.join(work, f))
kind = vehicle.split("-")[0]  # copter-pid is a copter
binary = {"copter": "arducopter", "plane": "arduplane", "rover": "ardurover"}[kind]
model = {"copter": "quad", "plane": "plane", "rover": "rover"}[kind]
extra = os.path.join(os.path.dirname(os.path.abspath(__file__)), f"{vehicle}-extra.parm")
base = f"{AP}/Tools/autotest/default_params/{kind}.parm"
defaults = f"{base},{extra}" if os.path.exists(base) else extra
SPEED = 4
SYSTEMID = 184  # RC_Channel::AUX_FUNC::SYSTEMID
SID_SECONDS = 24  # SID_T_REC in plane-sysid-extra.parm
HOLD = {}
HOME = (-35.363261, 149.165230, 584, 353)
sitl = subprocess.Popen(
    [f"{AP}/build/sitl/bin/{binary}", "--model", model, "--speedup", str(SPEED), "--defaults", defaults, "-I0",
     "--home", ",".join(map(str, HOME))],
    cwd=work, stdout=open(os.path.join(work, "sitl.out"), "w"), stderr=subprocess.STDOUT)
time.sleep(1.5)
m = mavutil.mavlink_connection("tcp:127.0.0.1:5760", source_system=255, autoreconnect=True)
m.logfile = open(os.path.join(work, "flight.tlog"), "wb")
if m.wait_heartbeat(timeout=30) is None:
    sitl.kill()
    raise SystemExit("no heartbeat: see sitl.out")
print("heartbeat", m.target_system)


def log_sent(msg):
    """Our own messages go in the .tlog too, as a ground station's would (missions, modes)."""
    import struct
    m.logfile.write(struct.pack(">Q", int(time.time() * 1e6)) + msg.get_msgbuf())


m.mav.set_send_callback(log_sent)


def pump(seconds):
    """Read messages for `seconds` of wall time, printing status texts."""
    end = time.time() + seconds / SPEED
    last = 0
    while time.time() < end:
        if HOLD and time.time() - last > 0.1:
            rc(**HOLD)
            last = time.time()
        msg = m.recv_match(blocking=True, timeout=0.05)
        if msg and msg.get_type() == "STATUSTEXT":
            print("  ST:", msg.text)


def streams():
    for sid in (mavutil.mavlink.MAV_DATA_STREAM_ALL,):
        m.mav.request_data_stream_send(m.target_system, m.target_component, sid, 4, 1)


def set_param(name, value):
    m.mav.param_set_send(m.target_system, m.target_component, name.encode(), float(value),
                         mavutil.mavlink.MAV_PARAM_TYPE_REAL32)
    pump(0.3)


def mode(name):
    m.set_mode(m.mode_mapping()[name])
    pump(0.5)
    print("mode", name)


def cmd(command, *p):
    p = list(p) + [0] * (7 - len(p))
    m.mav.command_long_send(m.target_system, m.target_component, command, 0, *p)


def upload(items, mission_type):
    """items: list of (frame, command, p1..p4, lat, lon, alt)."""
    n = len(items)
    m.mav.mission_count_send(m.target_system, m.target_component, n, mission_type)
    sent = set()
    end = time.time() + 20
    while time.time() < end:
        r = m.recv_match(type=["MISSION_REQUEST", "MISSION_REQUEST_INT", "MISSION_ACK"], blocking=True, timeout=1)
        if r is None:
            continue
        if r.get_type() == "MISSION_ACK":
            if getattr(r, "mission_type", 0) == mission_type:
                print("upload type", mission_type, "ack", r.type, "items", n)
                return
            continue
        if getattr(r, "mission_type", 0) != mission_type:
            continue
        frame, command, p1, p2, p3, p4, lat, lon, alt = items[r.seq]
        m.mav.mission_item_int_send(m.target_system, m.target_component, r.seq, frame, command, 0, 1,
                                    p1, p2, p3, p4, int(lat * 1e7), int(lon * 1e7), alt, mission_type)
        sent.add(r.seq)
    raise SystemExit(f"upload type {mission_type} timed out ({len(sent)}/{n})")


def offset(north, east):
    lat = HOME[0] + north / 111319.5
    lon = HOME[1] + east / (111319.5 * math.cos(math.radians(HOME[0])))
    return lat, lon


REL = mavutil.mavlink.MAV_FRAME_GLOBAL_RELATIVE_ALT
C = mavutil.mavlink


def wp(n, e, alt, command=C.MAV_CMD_NAV_WAYPOINT, p1=0, p2=0, p3=0, p4=0):
    lat, lon = offset(n, e)
    return (REL, command, p1, p2, p3, p4, lat, lon, alt)


def do(command, p1=0, p2=0, p3=0, p4=0):
    return (REL, command, p1, p2, p3, p4, 0, 0, 0)


def fence_and_rally():
    poly = [(-120, -120), (-120, 220), (220, 220), (220, -120)]
    fence = [(REL, C.MAV_CMD_NAV_FENCE_POLYGON_VERTEX_INCLUSION, len(poly), 0, 0, 0, *offset(n, e), 0) for n, e in poly]
    fence.append((REL, C.MAV_CMD_NAV_FENCE_CIRCLE_EXCLUSION, 15, 0, 0, 0, *offset(150, 150), 0))
    upload(fence, C.MAV_MISSION_TYPE_FENCE)
    rally = [(REL, C.MAV_CMD_NAV_RALLY_POINT, 0, 0, 0, 0, *offset(-60, 40), 30),
             (REL, C.MAV_CMD_NAV_RALLY_POINT, 0, 0, 0, 0, *offset(100, -80), 30)]
    upload(rally, C.MAV_MISSION_TYPE_RALLY)


def arm():
    for _ in range(120):
        cmd(C.MAV_CMD_COMPONENT_ARM_DISARM, 1)
        pump(4)
        if m.motors_armed():
            print("armed")
            return
    raise SystemExit("could not arm")


def wait_ready():
    """Until the EKF has GPS and home is set."""
    end = time.time() + 120
    while time.time() < end:
        msg = m.recv_match(type=["GPS_RAW_INT", "STATUSTEXT"], blocking=True, timeout=1)
        if msg and msg.get_type() == "STATUSTEXT":
            print("  ST:", msg.text)
            if "using GPS" in msg.text:
                pump(3)
                return
    print("no 'using GPS' seen; going on")


def rc(**ch):
    vals = [65535] * 8
    for k, v in ch.items():
        vals[int(k[2:]) - 1] = v
    m.mav.rc_channels_override_send(m.target_system, m.target_component, *vals)


def hold_rc(seconds, **ch):
    old = dict(HOLD)
    HOLD.update(ch)
    pump(seconds)
    HOLD.clear()
    HOLD.update(old)


def wait_disarmed(limit):
    end = time.time() + limit
    while time.time() < end:
        pump(2)
        if not m.motors_armed():
            print("disarmed")
            return
    print("still armed after", limit)


streams()
m.mav.param_request_list_send(m.target_system, m.target_component)
pump(8)
wait_ready()

if vehicle == "copter":
    fence_and_rally()
    mission = [wp(0, 0, 0), wp(0, 0, 15, C.MAV_CMD_NAV_TAKEOFF),
               do(C.MAV_CMD_DO_SET_CAM_TRIGG_DIST, 10),
               wp(40, 0, 20), wp(40, 40, 20), do(C.MAV_CMD_DO_CHANGE_SPEED, 1, 8, -1),
               wp(0, 40, 25), do(C.MAV_CMD_DO_SET_CAM_TRIGG_DIST, 0),
               wp(0, 0, 15), (REL, C.MAV_CMD_NAV_RETURN_TO_LAUNCH, 0, 0, 0, 0, 0, 0, 0)]
    upload(mission, C.MAV_MISSION_TYPE_MISSION)
    mode("GUIDED")
    arm()
    cmd(C.MAV_CMD_NAV_TAKEOFF, 0, 0, 0, 0, 0, 0, 15)
    pump(9)
    HOLD.update(ch3=1500)
    mode("ALT_HOLD")
    # Stick steps for PID review: roll, pitch, yaw.
    for chan in ("ch1", "ch2", "ch4"):
        for v in (1750, 1250):
            hold_rc(0.4, **{chan: v})
            hold_rc(1.0)
    mode("LOITER")
    hold_rc(2.0, ch2=1300)
    hold_rc(1.0)
    set_param("ATC_RAT_RLL_P", 0.15)  # a parameter change in flight
    mode("AUTO")
    HOLD.clear()
    cmd(C.MAV_CMD_MISSION_START)
    pump(8)
    # A second version of the mission while flying.
    upload(mission[:4] + [wp(30, 30, 20)] + mission[5:], C.MAV_MISSION_TYPE_MISSION)
    pump(14)
    mode("RTL")
    wait_disarmed(60)
elif vehicle == "copter-pid":
    # Fast rate logging and a run of stick steps on each axis, for PID review's step
    # response: it needs several seconds of steady stick movement per axis.
    mode("GUIDED")
    arm()
    cmd(C.MAV_CMD_NAV_TAKEOFF, 0, 0, 0, 0, 0, 0, 6)
    pump(5)
    HOLD.update(ch3=1500)
    mode("ALT_HOLD")
    for chan in ("ch1", "ch2", "ch4"):
        for hold, v in [(0.3, 1700), (0.5, 1300), (0.2, 1650), (0.6, 1350), (0.4, 1750), (0.3, 1250), (0.5, 1600), (0.4, 1400)]:
            hold_rc(hold, **{chan: v})
            hold_rc(0.3)
        hold_rc(1.0)
    mode("LAND")
    HOLD.clear()
    wait_disarmed(60)
elif vehicle == "plane":
    fence_and_rally()
    mission = [wp(0, 0, 0), wp(0, 0, 40, C.MAV_CMD_NAV_TAKEOFF, p1=10),
               wp(300, 0, 60), wp(300, 300, 60), wp(0, 300, 60),
               wp(0, 0, 50), (REL, C.MAV_CMD_NAV_RETURN_TO_LAUNCH, 0, 0, 0, 0, 0, 0, 0)]
    upload(mission, C.MAV_MISSION_TYPE_MISSION)
    mode("AUTO")
    arm()
    pump(9)
    mode("FBWA")
    hold_rc(0.8, ch1=1800, ch3=1700)
    hold_rc(0.8, ch1=1200, ch3=1700)
    hold_rc(0.8, ch3=1700)
    mode("AUTO")
    pump(5)
    mode("RTL")
    pump(3)
    mode("LOITER")
    pump(2)
    cmd(C.MAV_CMD_COMPONENT_ARM_DISARM, 0, 21196)
    pump(1)
elif vehicle == "plane-sysid":
    # A roll chirp, then a pitch chirp, each added to the surface (SID_AXIS 22 and 23), for
    # Analytic Tune: SIDS, SIDD and SIDP.
    upload([wp(0, 0, 0), wp(0, 0, 60, C.MAV_CMD_NAV_TAKEOFF, p1=10), wp(3000, 0, 100)], C.MAV_MISSION_TYPE_MISSION)
    mode("AUTO")
    arm()
    pump(25)
    HOLD.update(ch3=1500)
    # Not a mode that holds altitude: that moves the pitch target against the chirp.
    mode("FBWA")
    pump(5)
    for axis in (22, 23):
        set_param("SID_AXIS", axis)
        cmd(C.MAV_CMD_DO_AUX_FUNCTION, SYSTEMID, 2)
        # The whole chirp and a margin, then the switch back to low.
        pump(SID_SECONDS + 3)
        cmd(C.MAV_CMD_DO_AUX_FUNCTION, SYSTEMID, 0)
        pump(2)
    cmd(C.MAV_CMD_COMPONENT_ARM_DISARM, 0, 21196)
    pump(1)
elif vehicle == "rover":
    mission = [wp(0, 0, 0), wp(40, 0, 0), wp(40, 40, 0), wp(0, 40, 0), wp(0, 0, 0)]
    upload(mission, C.MAV_MISSION_TYPE_MISSION)
    mode("MANUAL")
    arm()
    hold_rc(1.0, ch3=1800)
    hold_rc(0.8, ch1=1800, ch3=1700)
    mode("AUTO")
    pump(8)
    mode("HOLD")
    pump(1)
    cmd(C.MAV_CMD_COMPONENT_ARM_DISARM, 0)
    pump(1)

pump(1)
sitl.terminate()
sitl.wait()
print("done")
