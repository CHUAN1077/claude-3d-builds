"""Parametric model for this build.

Contract used by claude3d:
  PARAMS  - named dimensions (mm). Edit them or use `claude3d set key=value`.
  COLORS  - optional hex colors per part name.
  build(p) - returns a build123d Shape or a {part_name: Shape} dict.

Keep every important size in PARAMS so the agent can change it by name.
Units are millimeters. Put the part on the XY plane (Z up) when you can.
"""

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
