# Vehicle models

The 3D view's vehicles, one OBJ file per kind, built into the app (`src/vehicle_model.rs`).
`scripts/models/make_models.py` writes them. Any of them can be replaced with a model from
Blender or another tool, exported as OBJ with these conventions. The app reads only the
OBJ files.

| File | Vehicle |
|---|---|
| `plane.obj` | Plane (a faceted jet after the app icon). A quadplane gets its lift motors on booms from the app |
| `copter.obj` | Multirotor center body. The app adds arms, motors and props from the frame's motor layout |
| `heli.obj` | Helicopter (`FRAME_CLASS` 6, 11, 13) |
| `rover.obj`, `boat.obj` | Rover; boat (`FRAME_CLASS` 2) |
| `sub.obj` | ArduSub (an ROV) |
| `blimp.obj` | Blimp |
| `dart.obj` | Anything else |

## Space and size

- x right, y forward, z up (Blender: export with Forward = Y, Up = Z).
- About -1..1 along the longest horizontal axis. The app scales a model to its kind's
  typical real size (see `meters` in `vehicle_model.rs`).
- Faces wind counterclockwise seen from outside, so normals point out. The outline and
  the fallback renderer rely on it.
- Normals (`vn`) are used as given. A face without them is shaded flat.

## Materials

The app colors each object by its material name (`usemtl`). A `.mtl` file is ignored.

| Material | Color |
|---|---|
| `body` | The Vehicle color setting |
| `body_dark` | The Vehicle color, darker (control surfaces, fins, motor bells) |
| `trim` | Near black (frame, tires, inlets) |
| `accent` | Near white (stripes, cabins, GPS pucks) |
| `metal` | Gray, glossy |
| `glass` | Dark blue-gray, glossy |
| any other | As `trim` |

## Markers

These objects are read for their place and are not drawn:

- **Lights** (material `light`): a nav light at the object's center. A name containing
  `red` or `green` sets its color, otherwise it is white. Keep red on the left and green on
  the right.
- **Mounts** (material `marker`): a flat circle or rectangle.
  - `mount_prop`: a prop, turning with the throttle (`SERVOn_FUNCTION` 70, or 73).
  - `mount_rotor`, `mount_tail`: a helicopter's rotors, turning with the RSC output (31,
    or 32 for the tail).
  - `mount_exhaust`: a jet's nozzle, glowing with the throttle. Its rectangle sets the
    glow's size.

## Checking a model

`STRAKE_MODEL_SHEET=/tmp/models.png cargo test -p strake model_sheet -- --ignored` draws
every model from three sides (`STRAKE_MODEL_SHEET_ONLY=N` for one, larger).
`cargo test -p strake vehicle_model` checks that each model reads, fits, and has its faces
wound outward.
