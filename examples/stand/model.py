"""Parametric model for this build.

Contract used by claude3d:
  PARAMS  - named dimensions (mm). Edit them or use `claude3d set key=value`.
  COLORS  - optional hex colors per part name.
  build(p) - returns a build123d Shape or a {part_name: Shape} dict.

Keep every important size in PARAMS so the agent can change it by name.
Units are millimeters. Put the part on the XY plane (Z up) when you can.
"""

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
