from __future__ import annotations

from pathlib import Path

import numpy as np
import pytest
import trimesh

from claude3d import ProjectError, actions
from claude3d.project import load_state, set_params, test_is_stale as is_stale
from claude3d.stress import analyze_stress, stress_test

MAT = {
    "name": "test",
    "density": 1.0,
    "modulus_mpa": 2000.0,
    "strength_mpa": 50.0,
    "creep_factor": 0.5,
}


def _beam() -> dict:
    """10 x 20 x 100 mm box beam along Z, centred at the origin."""
    mesh = trimesh.creation.box(extents=(10.0, 20.0, 100.0))
    return {"name": "beam", "mesh": mesh, "volume_mm3": 20000.0}


def test_cantilever_box_matches_beam_theory() -> None:
    # Fixed at z = min, 10 N along -x at the free end (z = max).
    # I = b h^3 / 12 = 20 * 10^3 / 12 = 1666.67 mm^4, c = 5 mm, L = 100 mm.
    # sigma = F L c / I = 10 * 100 * 5 / 1666.67 = 3.0 MPa
    # delta = F L^3 / (3 E I) = 10 * 1e6 / (3 * 2000 * 1666.67) = 1.0 mm
    res = analyze_stress(_beam(), MAT, 10.0, direction="-x", axis="z", fix="min", n_slices=48)
    exact_stress = 3.0
    # Midpoint slices sit ~1 mm inside the fixed end for 48 slices.
    assert res["axis"] == "z"
    assert res["load_axis"] == "x"
    assert res["neutral_axis"] == "y"
    assert res["flipped"] is False
    assert res["slices_used"] == 48
    assert res["max_stress_mpa"] == pytest.approx(exact_stress, rel=0.02)
    assert res["max_stress_mpa"] < exact_stress + 1e-6
    assert res["max_deflection_mm"] == pytest.approx(1.0, rel=0.02)
    assert res["peak"]["fraction_from_fixed_end"] == pytest.approx(0.5 / 48, abs=0.01)
    assert res["safety_factor"] == pytest.approx(50.0 / res["max_stress_mpa"], rel=0.01)
    assert res["safety_factor"] == pytest.approx(16.84, rel=0.02)
    assert res["estimated_failure_load_N"] == pytest.approx(10.0 * res["safety_factor"], rel=0.01)
    assert res["estimated_failure_load_kg"] == pytest.approx(res["estimated_failure_load_N"] / 9.80665, rel=0.01)
    assert res["verdict"] == "passes"
    assert res["strength_mpa"] == 50.0
    assert res["material"]["allowable_mpa"] == 50.0

    # Stress falls linearly from the fixed end to zero at the free end.
    stresses = [s["stress_mpa"] for s in res["slices"]]
    assert stresses[0] > stresses[len(stresses) // 2] > stresses[-1] >= 0.0
    # The last sample sits half a slice inside the free end: 3 MPa * (0.5 / 48).
    assert stresses[-1] == pytest.approx(3.0 * 0.5 / 48, abs=0.005)
    assert res["slices"][0]["area_mm2"] == pytest.approx(200.0, rel=0.01)
    assert res["slices"][0]["inertia_mm4"] == pytest.approx(1666.67, rel=0.01)


def test_finer_slices_approach_exact_solution() -> None:
    res = analyze_stress(_beam(), MAT, 10.0, direction="-x", axis="z", n_slices=200)
    assert res["max_stress_mpa"] == pytest.approx(3.0, rel=0.005)
    assert res["max_deflection_mm"] == pytest.approx(1.0, rel=0.005)


def test_fix_max_flips_the_beam() -> None:
    res = analyze_stress(_beam(), MAT, 10.0, direction="-x", axis="z", fix="max")
    assert res["flipped"] is True
    assert res["max_stress_mpa"] == pytest.approx(3.0, rel=0.02)
    assert res["max_deflection_mm"] == pytest.approx(1.0, rel=0.02)
    assert res["peak"]["axis_coord_mm"] == pytest.approx(50.0 - 0.5 * 100 / 48, abs=0.01)
    assert res["peak"]["position"] == pytest.approx(-(50.0 - 0.5 * 100 / 48), abs=0.01)


def test_load_direction_along_axis_raises() -> None:
    with pytest.raises(ProjectError) as exc:
        analyze_stress(_beam(), MAT, 10.0, direction="-z", axis="z")
    assert "runs along the beam axis" in str(exc.value)
    with pytest.raises(ProjectError):
        analyze_stress(_beam(), MAT, 10.0, direction="+y", axis="z", n_slices=3)
    with pytest.raises(ProjectError):
        analyze_stress(_beam(), MAT, 0.0, direction="-x", axis="z")
    with pytest.raises(ProjectError):
        analyze_stress(_beam(), MAT, 10.0, direction="nonsense")


def test_sustained_load_uses_creep_factor() -> None:
    short = analyze_stress(_beam(), MAT, 10.0, direction="-x", axis="z", sustained=False)
    long = analyze_stress(_beam(), MAT, 10.0, direction="-x", axis="z", sustained=True)
    assert short["safety_factor"] == pytest.approx(long["safety_factor"] * 2.0, rel=0.01)
    assert long["allowable_mpa"] == 25.0
    assert long["material"]["basis"].startswith("strength x creep")
    assert long["sustained"] is True


def test_failure_verdicts() -> None:
    # 50 MPa allowable; 500 N gives ~150 MPa peak.
    res = analyze_stress(_beam(), MAT, 500.0, direction="-x", axis="z")
    assert res["verdict"] == "fails"
    assert res["safety_factor"] < 1.0
    # Between 1 and the target of 2.
    marginal = analyze_stress(_beam(), MAT, 10.0, direction="-x", axis="z", target_sf=100.0)
    assert marginal["verdict"] == "marginal"
    # A higher target can turn a pass into a marginal result.
    strict = analyze_stress(_beam(), MAT, 10.0, direction="-x", axis="z", target_sf=20.0)
    assert strict["verdict"] == "marginal"


def test_axis_defaults_to_longest_and_supports_other_axes() -> None:
    res = analyze_stress(_beam(), MAT, 10.0, direction="-x")
    assert res["axis"] == "z"
    # Beam along X (10 mm), cross-section 20 x 100: load along -y.
    # I = 100 * 20^3 / 12? The load is along y, so the bending depth is along y (20 mm):
    # I = depth_along_z (100) * h_y^3 (20^3) / 12 = 66666.7 mm^4, c = 10 mm, L = 10 mm.
    # sigma = 10 * 10 * 10 / 66666.7 = 0.015 MPa.
    along_x = analyze_stress(_beam(), MAT, 10.0, direction="-y", axis="x")
    assert along_x["axis"] == "x"
    assert along_x["max_stress_mpa"] == pytest.approx(0.015, rel=0.02)


def test_tube_section_with_hole() -> None:
    # Square tube 20 x 20 outer, 10 x 10 inner hole, length 80.
    outer = trimesh.creation.box(extents=(20.0, 20.0, 80.0))
    inner = trimesh.creation.box(extents=(10.0, 10.0, 82.0))
    tube = trimesh.boolean.difference([outer, inner], engine="manifold")
    part = {"name": "tube", "mesh": tube, "volume_mm3": abs(float(tube.volume))}
    res = analyze_stress(part, MAT, 100.0, direction="-x", axis="z", n_slices=32)
    # I = (20^4 - 10^4)/12 = (160000 - 10000)/12 = 12500 mm^4, c = 10 mm
    # sigma = 100 * 80 * 10 / 12500 = 6.4 MPa
    assert res["max_stress_mpa"] == pytest.approx(6.4, rel=0.04)
    assert res["slices_used"] == 32
    assert res["slices"][0]["area_mm2"] == pytest.approx(300.0, rel=0.01)


def test_stress_test_saves_result_renders_and_reports(two_part_project: Path) -> None:
    root = two_part_project
    # Base: 40 x 40 x 10 box; beam along x? Use a 10 N load straight down (-z) on the base
    # treating x as the beam axis: length 40, I = 40 (y) * 10^3 / 12 = 3333.3, c = 5.
    # sigma = 10 * 40 * 5 / 3333.3 = 0.6 MPa (midpoint slices ~0.59).
    res = stress_test(
        root, "base", 10.0, direction="-z", axis="x", fix="min",
        modulus_mpa=2000.0, strength_mpa=50.0, do_render=True,
    )
    assert res["kind"] == "stress"
    assert res["name"] == "Stress: base"
    assert res["result"]["max_stress_mpa"] == pytest.approx(0.6, rel=0.05)
    assert res["result"]["max_deflection_mm"] > 0.0
    assert res["result"]["verdict"] == "passes"
    assert res["render"] == "out/stress_base_v1.png"
    assert Path(res["render_path"]).is_file()
    assert "safety factor" in res["summary"]

    state = load_state(root)
    assert len(state["tests"]) == 1
    assert state["tests"][0]["result"]["slices"]

    set_params(root, {"gap": 30.0}, message="taller")
    state = load_state(root)
    assert is_stale(state["tests"][0], state) is True


def test_stress_test_errors(two_part_project: Path) -> None:
    with pytest.raises(ProjectError):
        stress_test(two_part_project, "missing", 10.0, do_render=False)
    with pytest.raises(ProjectError):
        actions.action_stress(two_part_project, "base", "not-a-load", do_render=False)
    with pytest.raises(ProjectError):
        stress_test(two_part_project, "base", -5.0, do_render=False)


def test_action_stress_parses_units(two_part_project: Path) -> None:
    res = actions.action_stress(two_part_project, "lid", "2kg", direction="-z", axis="x", do_render=False)
    assert res["result"]["load_N"] == pytest.approx(2 * 9.80665, abs=1e-3)
    assert res["result"]["load_kg_equivalent"] == pytest.approx(2.0, abs=1e-3)
