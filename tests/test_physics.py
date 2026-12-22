from __future__ import annotations

from pathlib import Path

import numpy as np
import pytest
import trimesh

from claude3d import ProjectError, actions
from claude3d.physics import clearance_check, insert_check, tip_check, try_test
from claude3d.project import load_state, set_params, test_is_stale as is_stale

G = 9.80665
PLA = {"density": 1.24}


def _box(extents: tuple[float, float, float], center: tuple[float, float, float]) -> trimesh.Trimesh:
    mesh = trimesh.creation.box(extents=extents)
    mesh.apply_translation(center)
    return mesh


def _part(name: str, mesh: trimesh.Trimesh) -> dict:
    return {"name": name, "mesh": mesh, "volume_mm3": abs(float(mesh.volume))}


# --------------------------------------------------------------------------- tip / slide

def test_tip_box_analytic() -> None:
    mesh = _box((40, 40, 80), (0, 0, 40))
    parts = [_part("box", mesh)]
    mass_kg = 40 * 40 * 80 / 1000.0 * 1.24 / 1000.0  # 128 cm3 * 1.24 g/cm3 = 158.72 g
    weight = mass_kg * G
    res = tip_check(parts, PLA, direction="+x", height_mm=80, loads=["0.010kg", "0.030kg", "0.050kg"], friction=0.4)

    assert res["mass_g"] == pytest.approx(158.72, rel=0.01)
    assert res["com_inside_support"] is True
    assert res["verdict"] == "stable"
    assert res["support"]["convex_hull_area_mm2"] == pytest.approx(1600.0, rel=0.02)
    assert res["support"]["stability_margin_mm"] == pytest.approx(20.0, rel=0.02)
    # F_tip = W * r / h = W * 20 / 80 = W / 4.
    assert res["tip_force_N"] == pytest.approx(weight / 4.0, rel=0.01)
    assert res["tip_load_kg"] == pytest.approx(mass_kg / 4.0, rel=0.01)
    assert res["slide_force_N"] == pytest.approx(0.4 * weight, rel=0.01)
    assert res["first_failure"] == "tips"
    assert res["tipping_angle_deg"] == pytest.approx(26.57, abs=0.1)
    outcomes = {v["load"]: v["outcome"] for v in res["verdicts"]}
    assert outcomes == {"0.010kg": "holds", "0.030kg": "holds", "0.050kg": "tips"}


def test_tip_with_high_friction_prefers_tipping() -> None:
    mesh = _box((40, 40, 80), (0, 0, 40))
    res = tip_check([_part("box", mesh)], PLA, direction="+x", height_mm=80, friction=0.9)
    assert res["first_failure"] == "tips"
    assert res["slide_force_N"] > res["tip_force_N"]


def test_tip_with_low_friction_prefers_sliding() -> None:
    mesh = _box((40, 40, 80), (0, 0, 40))
    res = tip_check([_part("box", mesh)], PLA, direction="+x", height_mm=80, friction=0.1)
    assert res["first_failure"] == "slides"
    assert res["slide_force_N"] < res["tip_force_N"]


def test_tip_direction_and_height_change_force() -> None:
    mesh = _box((40, 40, 80), (0, 0, 40))
    parts = [_part("box", mesh)]
    low = tip_check(parts, PLA, direction="+x", height_mm=20, friction=0.4)
    high = tip_check(parts, PLA, direction="+x", height_mm=80, friction=0.4)
    # Pushing lower needs more force to tip.
    assert low["tip_force_N"] == pytest.approx(high["tip_force_N"] * 4.0, rel=0.01)
    assert low["first_failure"] == "slides"
    side = tip_check(parts, PLA, direction="+y", height_mm=80, friction=0.4)
    assert side["tip_force_N"] == pytest.approx(high["tip_force_N"], rel=0.01)


def test_tip_unstable_when_com_outside_support() -> None:
    base = _box((10, 10, 10), (0, 0, 5))
    top = _box((40, 40, 40), (40, 0, 30))
    res = tip_check([_part("base", base), _part("top", top)], PLA, direction="+x", height_mm=60)
    assert res["com_inside_support"] is False
    assert res["verdict"] == "unstable"
    assert res["tip_force_N"] == 0.0
    assert res["first_failure"] == "tips"
    assert res["first_failure_force_N"] == 0.0
    assert res["verdicts"] == []
    assert "centre of mass" in res["note"]


def test_tip_errors() -> None:
    mesh = _box((40, 40, 80), (0, 0, 40))
    parts = [_part("box", mesh)]
    with pytest.raises(ProjectError):
        tip_check(parts, PLA, direction="+z")
    with pytest.raises(ProjectError):
        tip_check(parts, PLA, direction="+x", friction=1.5)
    with pytest.raises(ProjectError):
        tip_check(parts, PLA, direction="+x", height_mm=0)
    with pytest.raises(ProjectError):
        tip_check(parts, PLA, direction="+x", loads=["-1kg"])


# --------------------------------------------------------------------------- clearance

def test_clearance_gap_overlap_touch() -> None:
    a = _part("a", _box((20, 20, 20), (0, 0, 0)))

    b_far = _part("b", _box((20, 20, 20), (30, 0, 0)))
    res = clearance_check([a, b_far], "a", "b")
    assert res["colliding"] is False
    assert res["overlap_volume_mm3"] == pytest.approx(0.0, abs=1e-3)
    assert res["sampled_min_distance_mm"] == pytest.approx(10.0, abs=0.05)
    assert res["verdict"].startswith("clear by 10")

    b_overlap = _part("b", _box((20, 20, 20), (15, 0, 0)))
    res2 = clearance_check([a, b_overlap], "a", "b")
    assert res2["colliding"] is True
    assert res2["overlap_volume_mm3"] == pytest.approx(2000.0, rel=0.01)
    assert res2["verdict"].startswith("collides")

    b_touch = _part("b", _box((20, 20, 20), (20, 0, 0)))
    res3 = clearance_check([a, b_touch], "a", "b")
    assert res3["colliding"] is False
    assert res3["verdict"].startswith("touching")


def test_clearance_unknown_part() -> None:
    a = _part("a", _box((10, 10, 10), (0, 0, 0)))
    with pytest.raises(ProjectError):
        clearance_check([a], "a", "missing")


# --------------------------------------------------------------------------- insert

def test_insert_jams_slides_and_start_collision() -> None:
    fixed = _part("fixed", _box((20, 20, 10), (0, 0, 0)))       # z -5 .. 5
    moving = _part("mov", _box((10, 10, 10), (0, 0, 25)))       # z 20 .. 30, gap 15 above fixed

    jam = insert_check([fixed, moving], "mov", "fixed", direction="-z", distance_mm=30)
    assert jam["slides_freely"] is False
    assert jam["jams_at_mm"] == pytest.approx(15.0, abs=1.5)
    assert "jams after" in jam["verdict"]

    short = insert_check([fixed, moving], "mov", "fixed", direction="-z", distance_mm=10)
    assert short["slides_freely"] is True
    assert short["jams_at_mm"] is None
    assert short["verdict"].startswith("slides freely")

    away = insert_check([fixed, moving], "mov", "fixed", direction="+z", distance_mm=20)
    assert away["slides_freely"] is True

    inside = _part("mov", _box((10, 10, 10), (0, 0, 0)))
    start = insert_check([fixed, inside], "mov", "fixed", direction="-z", distance_mm=10)
    assert start["collides_at_start"] is True
    assert start["jams_at_mm"] == 0.0
    assert start["verdict"] == "collides at the start position"

    with pytest.raises(ProjectError):
        insert_check([fixed, moving], "mov", "fixed", direction="-z", distance_mm=0)
    with pytest.raises(ProjectError):
        insert_check([fixed, moving], "mov", "nope", direction="-z")


# --------------------------------------------------------------------------- try_test integration

def test_try_test_saves_results_and_renders(two_part_project: Path) -> None:
    root = two_part_project
    tip = try_test(root, "tip", {"dir": "+x", "height": 40, "loads": ["0.005kg"]}, do_render=True)
    assert tip["kind"] == "try"
    assert tip["version"] == 1
    assert tip["result"]["kind"] == "tip"
    assert tip["result"]["verdict"] == "stable"
    assert tip["result"]["verdicts"][0]["outcome"] == "holds"
    assert "Stable" in tip["summary"]
    assert tip["render"] == "out/try_tip_v1.png"
    assert Path(tip["render_path"]).is_file()

    gap = try_test(root, "clearance", {"a": "base", "b": "lid"}, do_render=False)
    assert gap["result"]["colliding"] is False
    assert gap["result"]["sampled_min_distance_mm"] == pytest.approx(20.0, abs=0.1)
    assert gap["render"] is None

    slide = try_test(root, "insert", {"part": "lid", "into": "base", "dir": "-z", "distance": 30}, do_render=False)
    assert slide["result"]["jams_at_mm"] == pytest.approx(20.0, abs=1.5)
    assert "jams after" in slide["summary"]

    state = load_state(root)
    assert len(state["tests"]) == 3
    assert [t["id"] for t in state["tests"]] == ["t1", "t2", "t3"]
    assert all(t["version"] == 1 for t in state["tests"])

    # A new build makes old checks stale.
    set_params(root, {"gap": 25.0}, message="bigger gap")
    state = load_state(root)
    assert all(is_stale(t, state) for t in state["tests"])


def test_try_test_input_errors(two_part_project: Path) -> None:
    root = two_part_project
    with pytest.raises(ProjectError):
        try_test(root, "jump", {}, do_render=False)
    with pytest.raises(ProjectError):
        try_test(root, "clearance", {"a": "base"}, do_render=False)
    with pytest.raises(ProjectError):
        try_test(root, "insert", {"part": "lid"}, do_render=False)
    with pytest.raises(ProjectError):
        try_test(root, "tip", {"dir": "+z"}, do_render=False)


def test_action_try_wrapper(two_part_project: Path) -> None:
    res = actions.action_try(two_part_project, "clearance", {"a": "base", "b": "lid"}, do_render=False)
    assert res["result"]["kind"] == "clearance"
