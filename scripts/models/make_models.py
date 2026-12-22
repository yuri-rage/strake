#!/usr/bin/env python3
"""Write the 3D view's starter vehicle models (crates/strake/assets/models/*.obj).

    python3 scripts/models/make_models.py

The models are simple lofted shapes, made here so they can be changed in code review.
Any of them can be replaced by a model drawn in Blender (or other tools) and exported
as OBJ, following the conventions in crates/strake/assets/models/README.md: the app
reads the OBJ files only, never this script.

Model space: x right, y forward, z up; the vehicle spans about -1..1 along its longest
horizontal axis. Faces wind counterclockwise seen from outside.
"""

import math
import os
import sys

OUT = os.path.join(os.path.dirname(__file__), "..", "..", "crates", "strake", "assets", "models")


def sub(a, b):
    return (a[0] - b[0], a[1] - b[1], a[2] - b[2])


def add(a, b):
    return (a[0] + b[0], a[1] + b[1], a[2] + b[2])


def scale(a, k):
    return (a[0] * k, a[1] * k, a[2] * k)


def cross(a, b):
    return (a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0])


def dot(a, b):
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2]


def norm(a):
    n = math.sqrt(dot(a, a))
    return (a[0] / n, a[1] / n, a[2] / n) if n > 1e-12 else (0.0, 0.0, 0.0)


def newell(pts):
    """A polygon's normal (not normalized: its length is twice the area)."""
    n = [0.0, 0.0, 0.0]
    for i, a in enumerate(pts):
        b = pts[(i + 1) % len(pts)]
        n[0] += (a[1] - b[1]) * (a[2] + b[2])
        n[1] += (a[2] - b[2]) * (a[0] + b[0])
        n[2] += (a[0] - b[0]) * (a[1] + b[1])
    return tuple(n)


def centroid(pts):
    k = 1.0 / len(pts)
    return (sum(p[0] for p in pts) * k, sum(p[1] for p in pts) * k, sum(p[2] for p in pts) * k)


class Part:
    """One named object with one material: vertices and faces (index lists)."""

    def __init__(self, name, mtl, crease=50.0):
        self.name, self.mtl, self.crease = name, mtl, crease
        self.v = []
        self.f = []

    def face(self, idx, inside=None):
        """Add a face; with `inside` (a point inside the solid there), wound to face away from it."""
        clean = []
        for i in idx:
            if not clean or self.v[i] != self.v[clean[-1]]:
                clean.append(i)
        while len(clean) > 1 and self.v[clean[0]] == self.v[clean[-1]]:
            clean.pop()
        if len(clean) < 3:
            return
        pts = [self.v[i] for i in clean]
        n = newell(pts)
        if dot(n, n) < 1e-16:
            return
        if inside is not None and dot(n, sub(centroid(pts), inside)) < 0:
            clean.reverse()
        self.f.append(clean)


def loft(part, rings, cap_start=True, cap_end=True):
    """Join rings (lists of points, equal length, each a closed loop) into a tube."""
    base = len(part.v)
    m = len(rings[0])
    for r in rings:
        assert len(r) == m
        part.v.extend(r)
    centers = [centroid(r) for r in rings]
    for i in range(len(rings) - 1):
        mid = scale(add(centers[i], centers[i + 1]), 0.5)
        for j in range(m):
            k = (j + 1) % m
            a, b = base + i * m + j, base + i * m + k
            c, d = base + (i + 1) * m + k, base + (i + 1) * m + j
            part.face([a, b, c, d], inside=mid)
    whole = centroid(centers)
    for cap, i in ((cap_start, 0), (cap_end, len(rings) - 1)):
        if not cap:
            continue
        ring = list(range(base + i * m, base + (i + 1) * m))
        pts = [part.v[j] for j in ring]
        if max(math.dist(p, pts[0]) for p in pts) < 1e-9:
            continue
        c = len(part.v)
        part.v.append(centers[i])
        # Outward along the loft's axis.
        inside = sub(centers[i], scale(norm(sub(centers[i], whole)), 1e-3))
        for j in range(m):
            part.face([c, ring[j], ring[(j + 1) % m]], inside=inside)


def ring_y(y, cx, cz, rx, rz, n=20, p=2.0):
    """A (super)ellipse in the xz plane at `y`: p=2 an ellipse, larger rounder-cornered boxes."""
    pts = []
    for k in range(n):
        a = 2 * math.pi * k / n
        c, s = math.cos(a), math.sin(a)
        e = 2.0 / p
        pts.append((cx + rx * math.copysign(abs(c) ** e, c), y, cz + rz * math.copysign(abs(s) ** e, s)))
    return pts


def ring_along(center, axis, r, n=16, rb=None):
    """A circle (or ellipse, radii r and rb) around `axis` ('x', 'y' or 'z')."""
    rb = r if rb is None else rb
    pts = []
    for k in range(n):
        a = 2 * math.pi * k / n
        u, v = r * math.cos(a), rb * math.sin(a)
        if axis == "x":
            pts.append((center[0], center[1] + u, center[2] + v))
        elif axis == "y":
            pts.append((center[0] + u, center[1], center[2] + v))
        else:
            pts.append((center[0] + u, center[1] + v, center[2]))
    return pts


def cylinder(part, center, axis, r, h, n=16, rb=None, r_end=None):
    i = {"x": 0, "y": 1, "z": 2}[axis]
    a, b = list(center), list(center)
    a[i] -= h / 2
    b[i] += h / 2
    loft(part, [ring_along(tuple(a), axis, r, n, rb), ring_along(tuple(b), axis, r if r_end is None else r_end, n, rb)])


def sphere(part, center, r, n=16, stacks=10, axis="z", squash=(1.0, 1.0, 1.0)):
    rings = []
    for k in range(stacks + 1):
        t = -1 + 2 * k / stacks
        t = math.sin(t * math.pi / 2)
        rr = math.sqrt(max(0.0, 1 - t * t)) * r
        c = list(center)
        c[{"x": 0, "y": 1, "z": 2}[axis]] += t * r
        rings.append(ring_along(tuple(c), axis, rr, n))
    rings = [[(center[0] + (p[0] - center[0]) * squash[0], center[1] + (p[1] - center[1]) * squash[1],
               center[2] + (p[2] - center[2]) * squash[2]) for p in ring] for ring in rings]
    loft(part, rings)


def box(part, lo, hi):
    """An axis-aligned box."""
    (x0, y0, z0), (x1, y1, z1) = lo, hi
    loft(part, [[(x0, y, z0), (x1, y, z0), (x1, y, z1), (x0, y, z1)] for y in (y0, y1)])


def naca(t, n=10, camber=0.0, pos=0.4):
    """A NACA 4-digit airfoil as a closed loop of (x along chord 0..1, z), trailing edge first."""
    xs = [(1 - math.cos(math.pi * k / n)) / 2 for k in range(n + 1)]

    def yt(x):
        return 5 * t * (0.2969 * math.sqrt(x) - 0.1260 * x - 0.3516 * x**2 + 0.2843 * x**3 - 0.1036 * x**4)

    def yc(x):
        if camber == 0:
            return 0.0
        if x < pos:
            return camber / pos**2 * (2 * pos * x - x * x)
        return camber / (1 - pos) ** 2 * ((1 - 2 * pos) + 2 * pos * x - x * x)

    upper = [(x, yc(x) + yt(x)) for x in reversed(xs)]
    lower = [(x, yc(x) - yt(x)) for x in xs[1:-1]]
    return upper + lower


def surface(part, stations, t=0.12, camber=0.0, n=10):
    """A wing or tail surface: `stations` are (x, y_leading_edge, z, chord) along the span,
    or with an 'axis' of 'z' for a vertical fin: (z, y_leading_edge, x, chord)."""
    foil = naca(t, n, camber)
    rings = []
    for x, yle, z, c in stations:
        rings.append([(x, yle - u * c, z + w * c) for u, w in foil])
    loft(part, rings)


def fin(part, stations, t=0.10, n=8):
    """A vertical surface: stations are (z, y_leading_edge, x, chord)."""
    foil = naca(t, n)
    rings = []
    for z, yle, x, c in stations:
        rings.append([(x + w * c, yle - u * c, z) for u, w in foil])
    loft(part, rings)


def marker_disc(part, center, axis, r, n=12):
    """A flat circle: a mount (its center, radius and the axis it faces)."""
    ring = ring_along(center, axis, r, n)
    base = len(part.v)
    part.v.extend(ring)
    part.f.append(list(range(base, base + n)))


def light(name, pos, r=0.018):
    p = Part(name, "light")
    sphere(p, pos, r, n=8, stacks=4)
    return p


def fuselage(part, stations, n=20, p=2.0):
    """Stations: (y, z_center, half_width, half_height)."""
    loft(part, [ring_y(y, 0.0, cz, rx, rz, n, p) for y, cz, rx, rz in stations])


# ---------------------------------------------------------------------------------------
# Models.

def facets(part, rings):
    """Like `loft`, for faceted shapes: rings are polygons, shaded flat."""
    loft(part, rings)


def wedge(t):
    """A faceted airfoil: flat underside, a ridge at 35% chord (x along chord 0..1, z)."""
    return [(1.0, 0.0), (0.35, t), (0.0, 0.0), (0.35, -t * 0.25)]


def plane():
    """After the app icon: a faceted, swept stealth jet with a V-tail. Its exhaust glows
    with the throttle."""
    parts = []
    body = Part("fuselage", "body", crease=4)
    rings = []
    for y, hw, ridge in ((0.93, 0.0, 0.0), (0.72, 0.07, 0.05), (0.46, 0.14, 0.115), (0.20, 0.20, 0.12),
                         (-0.10, 0.22, 0.10), (-0.40, 0.19, 0.07), (-0.60, 0.11, 0.04)):
        h = max(hw, 1e-4)
        rings.append([(-h, y, 0.0), (-h * 0.5, y, ridge * 0.72), (0.0, y, ridge), (h * 0.5, y, ridge * 0.72),
                      (h, y, 0.0), (h * 0.5, y, -0.03 * h / 0.22), (-h * 0.5, y, -0.03 * h / 0.22)])
    facets(body, rings)
    parts.append(body)
    canopy = Part("canopy", "glass", crease=4)
    rings = []
    for y, hw, ridge in ((0.66, 0.0, 0.07), (0.56, 0.06, 0.122), (0.42, 0.085, 0.13), (0.34, 0.07, 0.126)):
        h = max(hw, 1e-4)
        rings.append([(-h, y, ridge - 0.04), (-h * 0.45, y, ridge - 0.004), (0.0, y, ridge + 0.006),
                      (h * 0.45, y, ridge - 0.004), (h, y, ridge - 0.04), (0.0, y, ridge - 0.05)])
    facets(canopy, rings)
    parts.append(canopy)
    for side, sx in (("left", -1), ("right", 1)):
        wing = Part(f"wing_{side}", "body", crease=4)
        foil = wedge(0.05)
        rings = []
        # Leading edge swept back to the tip; the trailing edge's W: forward, then back out.
        for x, yle, c in ((0.10, 0.70, 1.25), (0.42, 0.345, 0.565), (1.0, -0.30, 0.12)):
            rings.append([(sx * x, yle - u * c, w * c * (0.4 if x > 0.5 else 1.0)) for u, w in foil])
        facets(wing, rings)
        parts.append(wing)
        elevon = Part(f"elevon_{side}", "body_dark", crease=4)
        rings = []
        for x, yte, c in ((0.44, -0.22, 0.09), (0.92, -0.40, 0.05)):
            rings.append([(sx * x, yte + c - u * c, w * c) for u, w in wedge(0.10)])
        facets(elevon, rings)
        parts.append(elevon)
        # The V-tail: a fin canted 40 degrees outward from its root.
        tail = Part(f"ruddervator_{side}", "body", crease=4)
        rings = []
        for z, yle, c in ((0.0, -0.36, 0.30), (0.33, -0.58, 0.14)):
            rings.append([(w * c, yle - u * c, z) for u, w in wedge(0.08)])
        facets(tail, rings)
        cant = math.radians(40) * sx
        root = (sx * 0.16, 0.0, 0.05)
        tail.v = [(root[0] + x * math.cos(cant) + z * math.sin(cant), y, root[2] - x * math.sin(cant) + z * math.cos(cant))
                  for x, y, z in tail.v]
        parts.append(tail)
        # An intake beside the cockpit: a faceted scoop sunk into the body, open to the front.
        scoop = Part(f"intake_{side}", "body", crease=4)
        facets(scoop, [[(sx * x0, y, z0), (sx * x1, y, z0), (sx * x1, y, z1), (sx * x0, y, z1)]
                       for y, x0, x1, z0, z1 in ((0.27, 0.085, 0.175, 0.03, 0.09), (0.05, 0.10, 0.17, 0.03, 0.045))])
        parts.append(scoop)
        inlet = Part(f"inlet_{side}", "trim", crease=4)
        base = len(inlet.v)
        inlet.v += [(sx * 0.093, 0.2705, 0.037), (sx * 0.167, 0.2705, 0.037), (sx * 0.167, 0.2705, 0.083),
                    (sx * 0.093, 0.2705, 0.083)]
        inlet.face([base, base + 1, base + 2, base + 3], inside=(0.0, 0.0, 0.05))
        parts.append(inlet)
    exhaust = Part("exhaust", "trim", crease=4)
    facets(exhaust, [[(-0.10, y, 0.035), (0.10, y, 0.035), (0.10, y, 0.012), (-0.10, y, 0.012)] for y in (-0.50, -0.61)])
    parts.append(exhaust)
    # Where the exhaust glows, by throttle: the nozzle's rectangle, facing aft.
    m = Part("mount_exhaust", "marker")
    base = len(m.v)
    m.v += [(-0.10, -0.612, 0.035), (-0.10, -0.612, 0.012), (0.10, -0.612, 0.012), (0.10, -0.612, 0.035)]
    m.f.append([base, base + 1, base + 2, base + 3])
    parts.append(m)
    parts += [light("navlight_red", (-1.0, -0.33, 0.006)), light("navlight_green", (1.0, -0.33, 0.006)),
              light("navlight_white", (0.0, -0.44, 0.075))]
    return parts


def copter_body():
    """The center of a multirotor: arms, motors and props are added by the app per frame."""
    parts = []
    # Streamlined: full at the back, tapering to a rounded nose, so the front reads at a glance.
    shell = Part("shell", "body")
    loft(shell, [ring_y(y, 0.0, cz, w, h, 24, 2.6) for y, cz, w, h in (
        (0.34, 0.03, 0.0, 0.0),
        (0.33, 0.03, 0.03, 0.022),
        (0.28, 0.035, 0.065, 0.040),
        (0.18, 0.04, 0.105, 0.056),
        (0.04, 0.045, 0.132, 0.066),
        (-0.10, 0.045, 0.135, 0.068),
        (-0.19, 0.042, 0.112, 0.056),
        (-0.235, 0.038, 0.06, 0.032),
        (-0.245, 0.038, 0.0, 0.0),
    )])
    parts.append(shell)
    plate = Part("frame_plate", "trim")
    loft(plate, [ring_y(y, 0.0, -0.025, w, 0.012, 24, 4.0)
                 for y, w in ((0.24, 0.0), (0.23, 0.06), (0.17, 0.13), (-0.17, 0.15), (-0.20, 0.08), (-0.21, 0.0))])
    parts.append(plate)
    window = Part("visor", "glass")
    sphere(window, (0.0, 0.27, 0.05), 0.035, n=16, stacks=6, axis="y", squash=(1.5, 0.9, 0.75))
    parts.append(window)
    # Nav lights on the body's shoulders, clear of the props seen from above.
    parts += [light("navlight_red", (-0.105, 0.06, 0.085), 0.02), light("navlight_green", (0.105, 0.06, 0.085), 0.02),
              light("navlight_white", (0.0, -0.225, 0.06), 0.02)]
    gps = Part("gps", "metal")
    cylinder(gps, (0.0, -0.14, 0.15), "z", 0.006, 0.14)
    parts.append(gps)
    puck = Part("gps_puck", "accent")
    cylinder(puck, (0.0, -0.14, 0.225), "z", 0.045, 0.02, n=20)
    parts.append(puck)
    gimbal = Part("camera", "trim")
    sphere(gimbal, (0.0, 0.20, -0.07), 0.04, n=14, stacks=8)
    parts.append(gimbal)
    lens = Part("lens", "glass")
    cylinder(lens, (0.0, 0.235, -0.07), "y", 0.018, 0.012, n=12)
    parts.append(lens)
    gear = Part("landing_gear", "trim")
    for s in (-1, 1):
        for y in (0.11, -0.11):
            loft(gear, [ring_along((s * 0.08, y, -0.03), "z", 0.007, 8), ring_along((s * 0.16, y, -0.22), "z", 0.007, 8)])
        cylinder(gear, (s * 0.16, 0.0, -0.225), "y", 0.01, 0.36, n=10)
    parts.append(gear)
    return parts


def heli():
    parts = []
    body = Part("fuselage", "body")
    fuselage(body, [
        (0.42, -0.02, 0.0, 0.0),
        (0.41, -0.02, 0.05, 0.05),
        (0.34, -0.01, 0.11, 0.11),
        (0.18, 0.0, 0.14, 0.14),
        (-0.02, 0.01, 0.135, 0.135),
        (-0.16, 0.03, 0.09, 0.09),
        (-0.24, 0.05, 0.045, 0.045),
    ])
    parts.append(body)
    boom = Part("tail_boom", "body")
    loft(boom, [ring_along((0, -0.22, 0.06), "y", 0.035, 14), ring_along((0, -0.95, 0.07), "y", 0.016, 14)])
    parts.append(boom)
    canopy = Part("canopy", "glass")
    sphere(canopy, (0.0, 0.26, 0.04), 0.105, n=20, stacks=8, axis="y", squash=(1.0, 1.45, 0.85))
    parts.append(canopy)
    vfin = Part("fin", "body_dark", crease=40)
    fin(vfin, [(0.04, -0.86, 0.0, 0.12), (0.22, -0.95, 0.0, 0.07)])
    parts.append(vfin)
    hstab = Part("stabilizer", "body_dark", crease=40)
    surface(hstab, [(-0.12, -0.74, 0.07, 0.07), (0.0, -0.73, 0.07, 0.08), (0.12, -0.74, 0.07, 0.07)], t=0.08)
    parts.append(hstab)
    mast = Part("mast", "metal")
    cylinder(mast, (0.0, 0.02, 0.19), "z", 0.015, 0.12)
    cylinder(mast, (0.0, 0.02, 0.255), "z", 0.035, 0.025, n=16)
    parts.append(mast)
    skids = Part("skids", "trim")
    for s in (-1, 1):
        for y in (0.15, -0.08):
            loft(skids, [ring_along((s * 0.06, y, -0.10), "z", 0.008, 8), ring_along((s * 0.15, y, -0.22), "z", 0.008, 8)])
        loft(skids, [ring_along((s * 0.15, 0.32, -0.20), "y", 0.011, 10), ring_along((s * 0.15, 0.28, -0.22), "y", 0.011, 10),
                     ring_along((s * 0.15, -0.20, -0.22), "y", 0.011, 10)])
    parts.append(skids)
    for name, c, axis, r in (("mount_rotor", (0.0, 0.02, 0.275), "z", 0.92), ("mount_tail", (0.045, -0.93, 0.08), "x", 0.15)):
        m = Part(name, "marker")
        marker_disc(m, c, axis, r)
        parts.append(m)
    parts += [light("navlight_red", (-0.14, 0.05, 0.02)), light("navlight_green", (0.14, 0.05, 0.02)),
              light("navlight_white", (0.0, -0.96, 0.24))]
    return parts


def boat():
    parts = []
    hull = Part("hull", "body", crease=55)
    stations = [
        (1.00, 0.0, 0.16, 0.10),
        (0.90, 0.10, 0.155, 0.02),
        (0.70, 0.24, 0.15, -0.06),
        (0.40, 0.33, 0.14, -0.10),
        (0.00, 0.37, 0.135, -0.11),
        (-0.50, 0.36, 0.135, -0.10),
        (-0.85, 0.33, 0.14, -0.08),
    ]
    rings = []
    for y, beam, deck, keel in stations:
        b = max(beam, 1e-4)
        side = []
        for k in range(6):
            t = k / 5
            side.append((b * (1 - t * t), y, deck + (keel - deck) * t))
        ring = side + [(-x, yy, z) for x, yy, z in reversed(side[:-1])]
        ring += [(-b * 0.5, y, deck), (b * 0.5, y, deck)]
        rings.append(ring)
    loft(hull, rings)
    parts.append(hull)
    stripe = Part("boot_stripe", "accent", crease=55)
    srings = []
    for y, beam, deck, keel in stations[1:]:
        z0 = deck - 0.035
        srings.append([(beam + 0.002, y, z0), (beam + 0.002, y, z0 - 0.02), (-beam - 0.002, y, z0 - 0.02), (-beam - 0.002, y, z0)])
    loft(stripe, srings, cap_start=False, cap_end=False)
    parts.append(stripe)
    cabin = Part("cabin", "accent")
    loft(cabin, [ring_y(y, 0.0, 0.22, w, 0.07, 20, 4.0) for y, w in ((0.25, 0.0), (0.24, 0.14), (0.15, 0.22), (-0.35, 0.22), (-0.38, 0.0))])
    parts.append(cabin)
    glass = Part("windows", "glass")
    loft(glass, [ring_y(y, 0.0, 0.245, w, 0.03, 20, 4.0) for y, w in ((0.21, 0.0), (0.20, 0.14), (0.13, 0.225), (-0.20, 0.225), (-0.22, 0.0))])
    parts.append(glass)
    mast = Part("mast", "metal")
    cylinder(mast, (0.0, -0.25, 0.36), "z", 0.008, 0.16)
    parts.append(mast)
    parts += [light("navlight_red", (-0.34, 0.55, 0.17)), light("navlight_green", (0.34, 0.55, 0.17)),
              light("navlight_white", (0.0, -0.25, 0.45))]
    return parts


def rover():
    parts = []
    chassis = Part("chassis", "body")
    loft(chassis, [ring_y(y, 0.0, cz, w, h, 24, 5.0) for y, cz, w, h in (
        (0.80, 0.06, 0.0, 0.0), (0.79, 0.06, 0.22, 0.05), (0.72, 0.07, 0.28, 0.07), (-0.72, 0.07, 0.28, 0.07),
        (-0.79, 0.06, 0.22, 0.05), (-0.80, 0.06, 0.0, 0.0))])
    parts.append(chassis)
    deck = Part("top_plate", "trim")
    loft(deck, [ring_y(y, 0.0, 0.145, w, 0.008, 24, 5.0) for y, w in ((0.55, 0.0), (0.54, 0.2), (-0.6, 0.2), (-0.61, 0.0))])
    parts.append(deck)
    tires = Part("tires", "trim", crease=35)
    hubs = Part("hubs", "metal")
    axles = Part("axles", "metal")
    for y in (0.55, -0.55):
        cylinder(axles, (0.0, y, 0.0), "x", 0.02, 0.86, n=10)
        for s in (-1, 1):
            c = (s * 0.5, y, 0.0)
            rings = []
            for dx, r in ((-0.10, 0.17), (-0.115, 0.21), (-0.10, 0.24), (0.10, 0.24), (0.115, 0.21), (0.10, 0.17)):
                rings.append(ring_along((c[0] + dx * s, c[1], c[2]), "x", r, 28))
            loft(tires, rings)
            cylinder(hubs, (s * 0.62, y, 0.0), "x", 0.12, 0.012, n=20)
    parts += [tires, hubs, axles]
    bumper = Part("bumpers", "accent")
    for y in (0.83, -0.83):
        cylinder(bumper, (0.0, y, 0.06), "x", 0.025, 0.46, n=10)
    parts.append(bumper)
    ant = Part("antenna", "metal")
    cylinder(ant, (0.14, -0.45, 0.25), "z", 0.006, 0.2)
    parts.append(ant)
    gps = Part("gps_puck", "accent")
    cylinder(gps, (0.0, -0.2, 0.17), "z", 0.06, 0.03, n=20)
    parts.append(gps)
    parts += [light("navlight_white", (-0.16, 0.81, 0.10), 0.022), light("navlight_white", (0.16, 0.81, 0.10), 0.022),
              light("navlight_red", (-0.16, -0.81, 0.10), 0.022), light("navlight_red", (0.16, -0.81, 0.10), 0.022)]
    return parts


def rov():
    """An ROV in the style of most ArduSub vehicles: an open frame around two tubes."""
    parts = []
    panels = Part("side_panels", "body", crease=30)
    for s in (-1, 1):
        x = s * 0.40
        prof = [(0.62, -0.05), (0.62, 0.18), (0.45, 0.30), (-0.50, 0.30), (-0.62, 0.18), (-0.62, -0.20),
                (-0.45, -0.30), (0.45, -0.30)]
        rings = [[(x - 0.02, y, z) for y, z in prof], [(x + 0.02, y, z) for y, z in prof]]
        loft(panels, rings)
    parts.append(panels)
    frame = Part("frame", "trim")
    for y in (0.5, 0.0, -0.5):
        for z in (0.26, -0.26):
            box(frame, (-0.39, y - 0.02, z - 0.02), (0.39, y + 0.02, z + 0.02))
    parts.append(frame)
    tube = Part("electronics_tube", "accent")
    cylinder(tube, (0.0, 0.05, 0.10), "y", 0.12, 0.85, n=24)
    parts.append(tube)
    dome = Part("dome", "glass")
    sphere(dome, (0.0, 0.475, 0.10), 0.12, n=24, stacks=8, axis="y", squash=(1, 0.8, 1))
    parts.append(dome)
    batt = Part("battery_tube", "metal")
    cylinder(batt, (0.0, -0.05, -0.17), "y", 0.07, 0.7, n=20)
    parts.append(batt)
    thr = Part("thrusters", "trim")
    # Four vectored thrusters at the corners, two vertical ones at the sides.
    for sx in (-1, 1):
        for sy in (-1, 1):
            c = (sx * 0.30, sy * 0.52, -0.05)
            cylinder(thr, c, "y", 0.07, 0.12, n=18)
        cylinder(thr, (sx * 0.27, 0.0, 0.24), "z", 0.07, 0.12, n=18)
    parts.append(thr)
    parts += [light("navlight_white", (-0.20, 0.62, 0.22), 0.025), light("navlight_white", (0.20, 0.62, 0.22), 0.025)]
    return parts


def blimp():
    parts = []
    env = Part("envelope", "body")
    rings = []
    for k in range(17):
        t = -1 + 2 * k / 16
        # Fuller toward the nose.
        y = t * 0.95
        r = 0.34 * math.sqrt(max(0.0, 1 - t * t)) * (1 + 0.12 * t) if abs(t) < 1 else 0.0
        rings.append(ring_y(y, 0.0, 0.0, r, r, 24))
    loft(env, rings)
    parts.append(env)
    fins = Part("fins", "body_dark", crease=40)
    for ang in (45, 135, 225, 315):
        a = math.radians(ang)
        d = (math.cos(a), math.sin(a))
        stations = []
        for rad, yle, c in ((0.12, -0.55, 0.32), (0.40, -0.72, 0.16)):
            stations.append((rad, yle, c))
        foil = naca(0.10, 8)
        rr = []
        for rad, yle, c in stations:
            ring = []
            for u, w in foil:
                # Thickness across the fin's span direction.
                px, pz = d[0] * rad - d[1] * w * c, d[1] * rad + d[0] * w * c
                ring.append((px, yle - u * c, pz))
            rr.append(ring)
        loft(fins, rr)
    parts.append(fins)
    gondola = Part("gondola", "trim")
    loft(gondola, [ring_y(y, 0.0, -0.36, w, h, 16, 3.0) for y, w, h in (
        (0.22, 0.0, 0.0), (0.21, 0.05, 0.03), (0.15, 0.07, 0.04), (-0.15, 0.07, 0.04), (-0.21, 0.05, 0.03), (-0.22, 0.0, 0.0))])
    parts.append(gondola)
    parts += [light("navlight_red", (-0.30, 0.10, -0.05)), light("navlight_green", (0.30, 0.10, -0.05)),
              light("navlight_white", (0.0, -0.95, 0.0))]
    return parts


def dart():
    """For a vehicle of unknown type: an arrowhead, darker underneath, with a canopy on top
    so top and bottom tell apart."""
    nose, left, right = (0.0, 0.95, 0.0), (-0.62, -0.75, 0.0), (0.62, -0.75, 0.0)
    top, bottom = (0.0, -0.35, 0.10), (0.0, -0.35, -0.04)
    inside = (0.0, -0.2, 0.02)
    upper = Part("dart", "body", crease=30)
    upper.v = [nose, left, right, top]
    for f in ([0, 2, 3], [0, 3, 1]):
        upper.face(f, inside=inside)
    # The underside and the notch at the back.
    lower = Part("dart_underside", "body_dark", crease=30)
    lower.v = [nose, left, right, top, bottom]
    for f in ([0, 4, 2], [0, 1, 4], [3, 2, 4], [3, 4, 1]):
        lower.face(f, inside=inside)
    canopy = Part("canopy", "glass")
    sphere(canopy, (0.0, 0.05, 0.062), 0.07, n=16, stacks=6, axis="y", squash=(0.8, 2.6, 0.6))
    return [upper, lower, canopy]


# ---------------------------------------------------------------------------------------
# Output.

def write_obj(path, title, parts):
    """Write `parts` with per-corner normals: smooth across edges under each part's crease angle."""
    lines = [f"# {title}", "# Made by scripts/models/make_models.py; see README.md here for the conventions.", ""]
    vbase, nbase = 1, 1
    for p in parts:
        fn = [norm(newell([p.v[i] for i in f])) for f in p.f]
        adj = {}
        for fi, f in enumerate(p.f):
            for i in f:
                adj.setdefault(p.v[i], []).append(fi)
        cos_t = math.cos(math.radians(p.crease))
        normals, nidx = [], {}
        corners = []
        for fi, f in enumerate(p.f):
            cs = []
            for i in f:
                acc = (0.0, 0.0, 0.0)
                for g in adj[p.v[i]]:
                    if dot(fn[g], fn[fi]) >= cos_t:
                        acc = add(acc, fn[g])
                n = norm(acc)
                key = tuple(round(c, 4) for c in n)
                if key not in nidx:
                    nidx[key] = len(normals)
                    normals.append(key)
                cs.append((i, nidx[key]))
            corners.append(cs)
        lines.append(f"o {p.name}")
        lines.append(f"usemtl {p.mtl}")
        lines += [f"v {x:.4f} {y:.4f} {z:.4f}" for x, y, z in p.v]
        lines += [f"vn {x:.4f} {y:.4f} {z:.4f}" for x, y, z in normals]
        for cs in corners:
            lines.append("f " + " ".join(f"{vbase + i}//{nbase + n}" for i, n in cs))
        vbase += len(p.v)
        nbase += len(normals)
        lines.append("")
    with open(path, "w") as f:
        f.write("\n".join(lines))


MODELS = {
    "plane": ("Fixed-wing aircraft", plane),
    "copter": ("Multirotor center body (arms, motors and props are added by the app)", copter_body),
    "heli": ("Helicopter", heli),
    "boat": ("Boat", boat),
    "rover": ("Rover", rover),
    "sub": ("ROV (ArduSub)", rov),
    "blimp": ("Blimp", blimp),
    "dart": ("Vehicle of unknown type", dart),
}

if __name__ == "__main__":
    names = sys.argv[1:] or list(MODELS)
    os.makedirs(OUT, exist_ok=True)
    for name in names:
        title, make = MODELS[name]
        path = os.path.join(OUT, f"{name}.obj")
        write_obj(path, title, make())
        print(path)
