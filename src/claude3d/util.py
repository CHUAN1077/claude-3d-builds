"""Small shared helpers: JSON I/O, value parsing, colors, directions, formatting."""

from __future__ import annotations

import datetime as _dt
import json
import math
import os
import re
from pathlib import Path
from typing import Any, Iterable

import numpy as np


class ProjectError(RuntimeError):
    """A user-facing error with a clear fix hint."""


def now_iso() -> str:
    return _dt.datetime.now(_dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def read_json(path: os.PathLike | str, default: Any = None) -> Any:
    p = Path(path)
    if not p.is_file():
        if default is not None:
            return default
        raise ProjectError(f"Missing file: {p}")
    try:
        return json.loads(p.read_text(encoding="utf-8"))
    except json.JSONDecodeError as exc:
        raise ProjectError(f"Invalid JSON in {p}: {exc}") from exc


def write_json(path: os.PathLike | str, data: Any) -> None:
    p = Path(path)
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")


def parse_value(text: str) -> Any:
    """Turn '30', 'true', '[1,2]' or 'plain text' into a Python value."""
    t = text.strip()
    if t == "":
        return ""
    try:
        v = json.loads(t)
    except Exception:
        return t
    if isinstance(v, (int, float, bool, list, dict)) or t.startswith('"'):
        return v
    return t


def parse_assignments(items: Iterable[str]) -> dict[str, Any]:
    out: dict[str, Any] = {}
    for item in items:
        if "=" not in item:
            raise ProjectError(f"Expected key=value, got {item!r}")
        key, value = item.split("=", 1)
        key = key.strip()
        if not key:
            raise ProjectError(f"Missing parameter name in {item!r}")
        out[key] = parse_value(value)
    return out


def safe_name(name: str, fallback: str = "part") -> str:
    s = re.sub(r"[^A-Za-z0-9._-]+", "_", str(name)).strip("._-")
    return s or fallback


# --------------------------------------------------------------------------- colors

_PALETTE = ["#4f8ef7", "#f97316", "#22c55e", "#a855f7", "#eab308", "#ef4444", "#14b8a6", "#ec4899"]


def palette_color(index: int) -> str:
    return _PALETTE[index % len(_PALETTE)]


def hex_to_rgb(value: Any, default: str = "#8a94a6") -> tuple[float, float, float]:
    """Return RGB floats in 0..1 from '#rgb', '#rrggbb' or '#rrggbbaa'."""
    if isinstance(value, (list, tuple)) and len(value) >= 3:
        vals = [float(v) for v in value[:3]]
        if max(vals) > 1.0:
            vals = [v / 255.0 for v in vals]
        return (vals[0], vals[1], vals[2])
    s = str(value or default).strip().lstrip("#")
    if len(s) == 3:
        s = "".join(c * 2 for c in s)
    if len(s) == 8:
        s = s[:6]
    if len(s) != 6 or not re.fullmatch(r"[0-9a-fA-F]{6}", s):
        return hex_to_rgb(default)
    return (int(s[0:2], 16) / 255.0, int(s[2:4], 16) / 255.0, int(s[4:6], 16) / 255.0)


def rgb_to_hex(rgb: tuple[float, float, float]) -> str:
    r, g, b = (max(0, min(255, int(round(c * 255)))) for c in rgb[:3])
    return f"#{r:02x}{g:02x}{b:02x}"


# --------------------------------------------------------------------------- directions / loads

_AXIS = {
    "+x": (1.0, 0.0, 0.0), "x": (1.0, 0.0, 0.0), "right": (1.0, 0.0, 0.0),
    "-x": (-1.0, 0.0, 0.0), "left": (-1.0, 0.0, 0.0),
    "+y": (0.0, 1.0, 0.0), "y": (0.0, 1.0, 0.0), "back": (0.0, 1.0, 0.0),
    "-y": (0.0, -1.0, 0.0), "front": (0.0, -1.0, 0.0),
    "+z": (0.0, 0.0, 1.0), "z": (0.0, 0.0, 1.0), "up": (0.0, 0.0, 1.0),
    "-z": (-1.0, 0.0, 0.0), "down": (0.0, 0.0, -1.0),
}
_AXIS["-z"] = (0.0, 0.0, -1.0)


def parse_vector(text: Any, default: Iterable[float] | None = None) -> np.ndarray:
    """Parse '+x', '-y', 'x,y,z' or [x, y, z] into a float vector (not normalized)."""
    if isinstance(text, (list, tuple, np.ndarray)):
        v = np.asarray(list(text), dtype=float)
    elif isinstance(text, str):
        s = text.strip().lower()
        if s in _AXIS:
            return np.asarray(_AXIS[s], dtype=float)
        try:
            v = np.asarray([float(x) for x in s.replace("(", "").replace(")", "").split(",")], dtype=float)
        except Exception as exc:
            raise ProjectError(f"Cannot read direction {text!r}. Use +x, -x, +y, -y, +z, -z, or 'x,y,z'.") from exc
    else:
        raise ProjectError(f"Cannot read direction {text!r}.")
    if v.shape != (3,):
        raise ProjectError(f"Direction must have 3 numbers, got {text!r}.")
    return v


def unit(v: Iterable[float], what: str = "vector") -> np.ndarray:
    a = np.asarray(list(v), dtype=float)
    n = float(np.linalg.norm(a))
    if n < 1e-12:
        raise ProjectError(f"The {what} has zero length.")
    return a / n


def parse_force(text: Any) -> float:
    """Parse '20N', '20', '2kg', '450g' into newtons."""
    if isinstance(text, (int, float)):
        return float(text)
    s = str(text).strip().lower().replace(" ", "")
    m = re.fullmatch(r"([-+]?\d*\.?\d+)(n|kn|kg|g|lb|kgf)?", s)
    if not m:
        raise ProjectError(f"Cannot read load {text!r}. Use e.g. '20N', '2kg' or '450g'.")
    val = float(m.group(1))
    unit_ = m.group(2) or "n"
    factor = {"n": 1.0, "kn": 1000.0, "kg": 9.80665, "kgf": 9.80665, "g": 0.00980665, "lb": 4.44822}[unit_]
    return val * factor


def parse_load_kg(text: Any) -> float:
    """Parse a test load into kilograms (mass-equivalent). Bare numbers mean kg."""
    if isinstance(text, (int, float)):
        return float(text)
    s = str(text).strip().lower().replace(" ", "")
    m = re.fullmatch(r"([-+]?\d*\.?\d+)(n|kn|kg|g|lb)?", s)
    if not m:
        raise ProjectError(f"Cannot read test load {text!r}. Use e.g. '0.45kg' or '5N'.")
    val = float(m.group(1))
    unit_ = m.group(2) or "kg"
    return {"kg": val, "g": val / 1000.0, "n": val / 9.80665, "kn": val * 1000.0 / 9.80665, "lb": val * 0.45359237}[unit_]


# --------------------------------------------------------------------------- formatting

def fmt(value: Any, nd: int = 2) -> str:
    if isinstance(value, bool):
        return "yes" if value else "no"
    if isinstance(value, (int, np.integer)):
        return str(int(value))
    try:
        f = float(value)
    except Exception:
        return str(value)
    if not math.isfinite(f):
        return "n/a"
    if abs(f) >= 1000:
        return f"{f:,.0f}"
    s = f"{f:.{nd}f}".rstrip("0").rstrip(".")
    return s if s not in ("", "-0") else "0"


def fmt_size(sizes: Iterable[float]) -> str:
    return " x ".join(fmt(v, 1) for v in sizes)


def pct(value: float, nd: int = 0) -> str:
    return f"{value:.{nd}f}%"


def clamp(v: float, lo: float, hi: float) -> float:
    return max(lo, min(hi, v))
