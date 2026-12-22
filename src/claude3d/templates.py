"""Starter model.py templates written by `claude3d init --template ...`."""

from __future__ import annotations

from .util import ProjectError

GUIDE = '''"""Parametric model for this build.

Contract used by claude3d:
  PARAMS  - named dimensions (mm). Edit them or use `claude3d set key=value`.
  COLORS  - optional hex colors per part name.
  build(p) - returns a build123d Shape or a {part_name: Shape} dict.

Keep every important size in PARAMS so the agent can change it by name.
Units are millimeters. Put the part on the XY plane (Z up) when you can.
"""
'''

MINIMAL = GUIDE + '''
from build123d import *

PARAMS = {
    "width": 60.0,
    "depth": 40.0,
    "height": 10.0,
    "corner_radius": 8.0,
    "hole_diameter": 8.0,
}
COLORS = {"body": "#4f8ef7"}


def build(p):
    # A rounded plate with a through hole.
    body = extrude(
        RectangleRounded(p["width"], p["depth"], p["corner_radius"]),
        p["height"],
    )
    body -= Cylinder(p["hole_diameter"] / 2, p["height"] + 2)
    return {"body": body}
'''

HOOK = GUIDE + '''
from build123d import *

# A clamp-on headphone hook for a desk edge. The desk surface is z = 0,
# the desk edge is the x = 0 plane, and the desk body fills x > 0, z < 0.
# Increase desk_thickness if the hook must fit a thicker desk.
PARAMS = {
    "desk_thickness": 28.0,  # thickest desk the clamp fits
    "width": 60.0,           # hook width along Y
    "on_desk": 55.0,         # top plate length that rests on the desk
    "drop": 45.0,            # clear height under the desk for the headphones
    "arm": 55.0,             # length of the lower hook arm
    "lip": 18.0,             # upturned tip that keeps headphones on
    "thickness": 6.0,        # wall thickness of every plate
}
COLORS = {"body": "#f97316"}


def build(p):
    t = p["thickness"]
    w = p["width"]
    z_bottom = -(p["desk_thickness"] + p["drop"])

    # Top plate: lies on the desk. It spans x = -t .. on_desk.
    top = Pos((p["on_desk"] - t) / 2, 0, t / 2) * Box(p["on_desk"] + t, w, t)
    # Front plate: runs down the desk edge, from z_bottom to the top plate.
    front = Pos(-t / 2, 0, (z_bottom + t) / 2) * Box(t, w, t - z_bottom)
    # Lower arm: extends outward from the front plate.
    arm = Pos(-p["arm"] / 2, 0, z_bottom + t / 2) * Box(p["arm"], w, t)
    # Lip: overlaps the arm end and turns upward.
    lip = Pos(-p["arm"], 0, z_bottom + (t + p["lip"]) / 2) * Box(2 * t, w, t + p["lip"])

    return {"body": top + front + arm + lip}
'''

STAND = GUIDE + '''
from build123d import *

# A phone stand. The phone rests on the base, leans on the back plate,
# and the front lip stops it from sliding off. Width runs along Y.
PARAMS = {
    "depth": 85.0,          # front to back
    "width": 75.0,          # stand width
    "height": 95.0,         # back plate height
    "lip_height": 14.0,     # front lip height
    "lip_thickness": 8.0,   # front lip thickness
    "back_thickness": 12.0, # back plate thickness
    "base_thickness": 8.0,  # base plate thickness
}
COLORS = {"body": "#22c55e"}


def build(p):
    D = p["depth"]
    lip_h = p["lip_height"]
    lip_t = p["lip_thickness"]
    back_t = p["back_thickness"]
    base_t = p["base_thickness"]
    # Side profile in the XZ plane, drawn from the front-bottom corner.
    outline = [
        (0, 0),
        (D, 0),
        (D, lip_h),
        (D - lip_t, lip_h),
        (D - lip_t, base_t),
        (back_t, base_t),
        (back_t, p["height"]),
        (0, p["height"]),
    ]
    profile = make_face(Polyline(outline, close=True))
    body = extrude(Plane.XZ * profile, amount=p["width"] / 2, both=True)
    return {"body": body}
'''

EMPTY = GUIDE + '''
from build123d import *

PARAMS = {
    "size": 40.0,
}
COLORS = {"body": "#4f8ef7"}


def build(p):
    s = p["size"]
    return {"body": Box(s, s, s)}
'''

TEMPLATES: dict[str, str] = {
    "minimal": MINIMAL,
    "hook": HOOK,
    "stand": STAND,
    "empty": EMPTY,
}


def get_template(name: str) -> str:
    if name not in TEMPLATES:
        raise ProjectError(f"Unknown template {name!r}. Choose one of: {', '.join(TEMPLATES)}.")
    return TEMPLATES[name]
