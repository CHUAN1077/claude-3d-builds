"""Material and printer profiles, plus rough print estimates.

The numbers are common round values for early estimates. Real filament,
sheet goods and printer profiles vary by brand and batch. Always check the
datasheet and run a real test for load-bearing or safety-critical parts.
"""

from __future__ import annotations

import math
from typing import Any

from .util import ProjectError

# density: g/cm^3, modulus_mpa: Young's modulus, strength_mpa: tensile strength,
# creep_factor: fraction of short-term strength kept under long sustained load (rough).
MATERIALS: dict[str, dict[str, Any]] = {
    "PLA": {"density": 1.24, "modulus_mpa": 3500, "strength_mpa": 50, "creep_factor": 0.60, "kind": "fdm",
            "note": "Stiff and easy to print. Softens near 60 C. Not for hot cars."},
    "PLA-CF": {"density": 1.30, "modulus_mpa": 6500, "strength_mpa": 55, "creep_factor": 0.60, "kind": "fdm",
               "note": "Stiffer and stronger than PLA, with a matte finish."},
    "PETG": {"density": 1.27, "modulus_mpa": 2100, "strength_mpa": 50, "creep_factor": 0.60, "kind": "fdm",
             "note": "Tough, slightly flexible, good water and heat resistance."},
    "PETG-CF": {"density": 1.30, "modulus_mpa": 5000, "strength_mpa": 55, "creep_factor": 0.60, "kind": "fdm",
                "note": "Stiffer PETG with carbon fiber."},
    "ABS": {"density": 1.04, "modulus_mpa": 2300, "strength_mpa": 42, "creep_factor": 0.50, "kind": "fdm",
            "note": "Heat resistant. Needs an enclosure to avoid warping."},
    "ASA": {"density": 1.07, "modulus_mpa": 2200, "strength_mpa": 45, "creep_factor": 0.50, "kind": "fdm",
            "note": "UV resistant ABS family. Good for outdoors."},
    "TPU": {"density": 1.21, "modulus_mpa": 30, "strength_mpa": 30, "creep_factor": 0.75, "kind": "fdm",
            "note": "Flexible rubber-like material. Slow to print."},
    "Nylon": {"density": 1.01, "modulus_mpa": 1700, "strength_mpa": 48, "creep_factor": 0.55, "kind": "fdm",
              "note": "Strong and tough. Absorbs water. Dry before printing."},
    "Nylon-CF": {"density": 1.15, "modulus_mpa": 5500, "strength_mpa": 70, "creep_factor": 0.60, "kind": "fdm",
                 "note": "Stiff, strong engineering nylon with carbon fiber."},
    "Resin": {"density": 1.15, "modulus_mpa": 2800, "strength_mpa": 55, "creep_factor": 0.50, "kind": "sla",
              "note": "Fine detail, brittle. Needs washing and UV curing."},
    "Plywood": {"density": 0.68, "modulus_mpa": 11000, "strength_mpa": 45, "creep_factor": 0.50, "kind": "sheet",
                "note": "Birch plywood, values across the grain are rough."},
    "Wood": {"density": 0.50, "modulus_mpa": 9000, "strength_mpa": 40, "creep_factor": 0.45, "kind": "sheet",
             "note": "Pine-like softwood. Grain direction matters a lot."},
    "MDF": {"density": 0.75, "modulus_mpa": 3000, "strength_mpa": 25, "creep_factor": 0.40, "kind": "sheet",
            "note": "Smooth and cheap. Weak in bending and sensitive to water."},
    "Acrylic": {"density": 1.18, "modulus_mpa": 3200, "strength_mpa": 70, "creep_factor": 0.60, "kind": "sheet",
                "note": "Stiff and clear. Brittle: it cracks at sharp inner corners."},
    "Cardboard": {"density": 0.45, "modulus_mpa": 1500, "strength_mpa": 8, "creep_factor": 0.35, "kind": "sheet",
                  "note": "Corrugated board. Direction and moisture change the strength a lot."},
    "Aluminum": {"density": 2.70, "modulus_mpa": 69000, "strength_mpa": 310, "creep_factor": 0.90, "kind": "metal",
                 "note": "6061-T6 aluminum. Strong and light. Needs machining or bending."},
    "Steel": {"density": 7.85, "modulus_mpa": 200000, "strength_mpa": 400, "creep_factor": 0.90, "kind": "metal",
              "note": "Mild steel. Very stiff and heavy."},
}

PRINTERS: dict[str, dict[str, Any]] = {
    "generic": {"bed_mm": [220, 220, 250], "nozzle_mm": 0.4},
    "bambu-a1-mini": {"bed_mm": [180, 180, 180], "nozzle_mm": 0.4},
    "bambu-a1": {"bed_mm": [256, 256, 256], "nozzle_mm": 0.4},
    "bambu-p1s": {"bed_mm": [256, 256, 256], "nozzle_mm": 0.4},
    "bambu-x1c": {"bed_mm": [256, 256, 256], "nozzle_mm": 0.4},
    "bambu-x1e": {"bed_mm": [256, 256, 256], "nozzle_mm": 0.4},
    "bambu-h2d": {"bed_mm": [350, 320, 325], "nozzle_mm": 0.4},
    "prusa-mk4s": {"bed_mm": [250, 210, 220], "nozzle_mm": 0.4},
    "prusa-core-one": {"bed_mm": [250, 220, 220], "nozzle_mm": 0.4},
    "ender-3": {"bed_mm": [220, 220, 250], "nozzle_mm": 0.4},
    "voron-350": {"bed_mm": [350, 350, 350], "nozzle_mm": 0.4},
}

PROCESSES = {
    "fdm": "3D print (filament)",
    "sla": "3D print (resin)",
    "laser": "laser cut sheet parts",
    "wood": "woodworking / hand build",
    "cardboard": "cardboard / paper build",
    "general": "general making",
}

PRINT = {"walls": 3, "infill_pct": 20, "supports": "auto", "orientation": ""}


def resolve_material(name: str, overrides: dict[str, Any] | None = None) -> dict[str, Any]:
    """Return a material property dict for a known name (case-insensitive) or a custom override."""
    key = str(name or "PLA")
    found = None
    for k, v in MATERIALS.items():
        if k.lower() == key.lower():
            found = dict(v)
            found["name"] = k
            break
    if found is None:
        # Try a prefix match such as 'PLA (generic)'.
        low = key.lower()
        for k, v in MATERIALS.items():
            if low.startswith(k.lower()):
                found = dict(v)
                found["name"] = k
                break
    if found is None:
        raise ProjectError(
            f"Unknown material {name!r}. Known materials: {', '.join(MATERIALS)}. "
            "Set material_properties in build.json for a custom material."
        )
    if overrides:
        for field in ("density", "modulus_mpa", "strength_mpa", "creep_factor"):
            if field in overrides and overrides[field] is not None:
                found[field] = float(overrides[field])
    return found


def resolve_printer(name: str = "generic", bed: list[float] | None = None, nozzle: float | None = None) -> dict[str, Any]:
    key = str(name or "generic").strip().lower()
    base = None
    for k, v in PRINTERS.items():
        if k.lower() == key:
            base = dict(v)
            base["name"] = k
            break
    if base is None:
        # Custom printer: keep the name and use the generic bed unless one is given.
        base = {"name": str(name), "bed_mm": list(PRINTERS["generic"]["bed_mm"]), "nozzle_mm": 0.4}
    if bed:
        if len(bed) != 3 or any(float(v) <= 0 for v in bed):
            raise ProjectError("Bed size must be three positive numbers: X Y Z in mm.")
        base["bed_mm"] = [float(v) for v in bed]
    if nozzle:
        base["nozzle_mm"] = float(nozzle)
    return base


def estimate_print(
    volume_mm3: float,
    area_mm2: float,
    material: dict[str, Any],
    walls: int = 3,
    infill_pct: float = 20,
    nozzle_mm: float = 0.4,
    flow_mm3_s: float = 8.0,
) -> dict[str, Any]:
    """Rough filament, mass and time estimate.

    A simple shell + infill model: walls form a solid skin of thickness
    walls * nozzle, and the rest is filled at infill_pct. Supports, purge
    towers and travel moves are not included.
    """
    walls = max(1, int(walls))
    infill_pct = max(0.0, min(100.0, float(infill_pct)))
    shell_thickness = walls * nozzle_mm
    shell_volume = min(volume_mm3, area_mm2 * shell_thickness / 2.0)
    infill_volume = max(0.0, volume_mm3 - shell_volume) * (infill_pct / 100.0)
    effective_mm3 = shell_volume + infill_volume
    density = float(material.get("density", 1.0))
    mass_g = effective_mm3 / 1000.0 * density
    filament_area = math.pi * (1.75 / 2.0) ** 2
    filament_m = effective_mm3 / filament_area / 1000.0
    minutes = effective_mm3 / max(0.1, flow_mm3_s) / 60.0 * 1.25
    return {
        "effective_volume_mm3": round(effective_mm3, 1),
        "mass_g": round(mass_g, 1),
        "filament_m": round(filament_m, 2),
        "time_min": round(minutes, 0),
        "assumptions": {
            "walls": walls,
            "infill_pct": infill_pct,
            "nozzle_mm": nozzle_mm,
            "shell_thickness_mm": round(shell_thickness, 2),
            "flow_mm3_s": flow_mm3_s,
            "note": "Rough estimate. It ignores supports, purge lines, travel and real slicing settings.",
        },
    }
