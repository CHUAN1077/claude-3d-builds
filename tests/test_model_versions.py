from __future__ import annotations

import json
import shutil
from pathlib import Path

import pytest

from claude3d import ProjectError, actions
from claude3d.project import (
    build_project,
    evaluate_model,
    init_project,
    list_versions,
    load_state,
    model_defaults,
    restore_version,
    set_params,
    version_dir,
    version_meta,
)
from claude3d.templates import get_template


def test_init_creates_project_files(tmp_path: Path) -> None:
    root = tmp_path / "p"
    res = init_project(root, "Demo", description="a demo", template="minimal", template_explicit=True)
    assert (root / "build.json").is_file()
    assert (root / "model.py").is_file()
    state = load_state(root)
    assert state["schema"] == "claude3d/1"
    assert state["version"] == 0
    assert state["material"] == "PLA"
    assert state["printer"]["name"] == "generic"
    assert state["versions"] == []
    assert res["project"] == str(root.resolve())


def test_init_twice_needs_force(tmp_path: Path) -> None:
    root = tmp_path / "p"
    init_project(root, "Demo", template="minimal", template_explicit=True)
    with pytest.raises(ProjectError):
        init_project(root, "Demo", template="hook", template_explicit=True)
    # The failed init must not overwrite the model.
    assert (root / "model.py").read_text(encoding="utf-8") == get_template("minimal")
    init_project(root, "Demo", template="hook", template_explicit=True, force=True)
    assert (root / "model.py").read_text(encoding="utf-8") == get_template("hook")


def test_unknown_process_material_printer(tmp_path: Path) -> None:
    with pytest.raises(ProjectError):
        init_project(tmp_path / "a", "X", process="teleport")
    with pytest.raises(ProjectError):
        init_project(tmp_path / "b", "X", material="Unobtainium")
    # Unknown printer names are allowed as custom printers.
    res = init_project(tmp_path / "c", "X", printer="my-shop-printer", bed=[300, 300, 300], nozzle=0.6)
    assert res["state"]["printer"]["name"] == "my-shop-printer"
    assert res["state"]["printer"]["bed_mm"] == [300.0, 300.0, 300.0]
    assert res["state"]["printer"]["nozzle_mm"] == 0.6


def test_hook_build_is_single_valid_solid(hook_project: Path) -> None:
    state = load_state(hook_project)
    assert state["version"] == 1
    meta = version_meta(hook_project, 1)
    assert len(meta["parts"]) == 1
    part = meta["parts"][0]
    assert part["name"] == "body"
    assert part["solids"] == 1
    assert part["is_valid"] is True
    assert part["watertight"] is True
    assert part["bbox_mm"] == pytest.approx([116.0, 60.0, 79.0], abs=0.2)
    assert part["volume_mm3"] == pytest.approx(81000.0, rel=0.01)
    assert part["mass_g"] == pytest.approx(100.44, rel=0.01)
    assert meta["warnings"] == []

    vdir = version_dir(hook_project, 1)
    assert (vdir / "model.py").is_file()
    assert (vdir / "meta.json").is_file()
    assert (vdir / "parts" / "body.stl").is_file()
    snap_params = json.loads((vdir / "params.json").read_text(encoding="utf-8"))
    assert snap_params["desk_thickness"] == 28.0
    assert snap_params["arm"] == 55.0
    assert state["tests"] == []


def test_plate_build_geometry(plate_project: Path) -> None:
    meta = version_meta(plate_project, 1)
    part = meta["parts"][0]
    # Rounded rectangle minus a through hole, 10 mm tall.
    assert part["volume_mm3"] == pytest.approx(22948.0, rel=0.02)
    assert part["bbox_mm"] == pytest.approx([60.0, 40.0, 10.0], abs=0.05)
    assert part["solids"] == 1
    assert part["watertight"] is True
    state = load_state(plate_project)
    assert state["print"] == {"walls": 3, "infill_pct": 20, "supports": "auto", "orientation": ""}


def test_stand_template_builds(tmp_path: Path) -> None:
    root = tmp_path / "stand"
    init_project(root, "Stand", template="stand", template_explicit=True, material="PETG", printer="prusa-mk4s")
    build_project(root, "first")
    meta = version_meta(root, 1)
    part = meta["parts"][0]
    assert part["solids"] == 1
    assert part["is_valid"] is True and part["watertight"] is True
    assert part["bbox_mm"] == pytest.approx([85.0, 75.0, 95.0], abs=0.2)
    assert part["volume_mm3"] == pytest.approx(132900.0, rel=0.03)
    assert load_state(root)["material"] == "PETG"


def test_set_params_creates_new_version(hook_project: Path) -> None:
    res = set_params(hook_project, {"arm": 70.0}, message="longer arm")
    assert res["version"] == 2
    assert res["message"] == "longer arm"
    meta = version_meta(hook_project, 2)
    part = meta["parts"][0]
    assert part["bbox_mm"][0] == pytest.approx(131.0, abs=0.2)
    assert part["volume_mm3"] > 85000
    snap = json.loads((version_dir(hook_project, 2) / "params.json").read_text(encoding="utf-8"))
    # Snapshot stores the full merged parameter set; overrides keep only changed keys.
    assert snap["arm"] == 70.0
    assert snap["desk_thickness"] == 28.0
    assert len(snap) == 7
    state = load_state(hook_project)
    assert state["version"] == 2
    assert state["params"] == {"arm": 70.0}
    versions = list_versions(hook_project)
    assert [v["version"] for v in versions] == [1, 2]
    # Version 1 snapshot is unchanged.
    assert json.loads((version_dir(hook_project, 1) / "params.json").read_text(encoding="utf-8"))["arm"] == 55.0
    assert json.loads((version_dir(hook_project, 1) / "params.json").read_text(encoding="utf-8"))["desk_thickness"] == 28.0


def test_build_overrides_without_saving(hook_project: Path) -> None:
    res = build_project(hook_project, "try 80", overrides={"arm": 80.0})
    assert res["version"] == 2
    state = load_state(hook_project)
    # overrides passed to build_project become saved params (state["params"])
    assert state["params"]["arm"] == 80.0
    assert version_meta(hook_project, 2)["parts"][0]["bbox_mm"][0] == pytest.approx(141.0, abs=0.2)


def test_set_params_warns_unknown_key(hook_project: Path) -> None:
    res = set_params(hook_project, {"not_a_param": 5})
    assert any("not_a_param" in w for w in res["warnings"])


def test_restore_version(hook_project: Path) -> None:
    set_params(hook_project, {"arm": 70.0}, message="longer arm")
    res = restore_version(hook_project, 1)
    assert res["version"] == 3
    assert res["message"] == "Restored v1"
    assert version_meta(hook_project, 3)["parts"][0]["bbox_mm"][0] == pytest.approx(116.0, abs=0.2)
    state = load_state(hook_project)
    assert state["params"] == {}
    assert (hook_project / "model.py").read_text(encoding="utf-8") == (
        version_dir(hook_project, 1) / "model.py"
    ).read_text(encoding="utf-8")


def test_bad_model_does_not_bump_version(hook_project: Path) -> None:
    (hook_project / "model.py").write_text("def build(p):\n    return {'body': 42}\n", encoding="utf-8")
    with pytest.raises(ProjectError) as exc:
        build_project(hook_project)
    assert "build123d Shape" in str(exc.value)
    assert load_state(hook_project)["version"] == 1

    (hook_project / "model.py").write_text("def build(p)\n    pass\n", encoding="utf-8")
    with pytest.raises(ProjectError) as exc2:
        build_project(hook_project)
    assert "failed to load" in str(exc2.value)
    assert load_state(hook_project)["version"] == 1


def test_model_errors_are_clear(hook_project: Path) -> None:
    (hook_project / "model.py").write_text("PARAMS = {'a': 1.0}\n", encoding="utf-8")
    with pytest.raises(ProjectError) as exc:
        build_project(hook_project)
    assert "def build(params)" in str(exc.value)

    (hook_project / "model.py").write_text(
        "from build123d import *\nPARAMS = {'a': 1.0}\nCOLORS = {}\n"
        "def build(p):\n    raise ValueError('bad size')\n",
        encoding="utf-8",
    )
    with pytest.raises(ProjectError) as exc2:
        build_project(hook_project)
    assert "bad size" in str(exc2.value)


def test_evaluate_model_merges_params(hook_project: Path) -> None:
    state = load_state(hook_project)
    state["params"] = {"arm": 65.0}
    params, parts = evaluate_model(hook_project, state)
    assert params["arm"] == 65.0
    assert params["thickness"] == 6.0
    assert list(parts.keys()) == ["body"]
    shape, color = parts["body"]
    assert shape.is_valid
    assert color == "#f97316"


def test_model_defaults(hook_project: Path) -> None:
    defaults = model_defaults(hook_project)
    assert defaults["desk_thickness"] == 28.0
    assert defaults["width"] == 60.0


def test_colors_can_be_changed_in_state(hook_project: Path) -> None:
    actions.action_set_meta(hook_project, {"colors": {"body": "#112233"}})
    build_project(hook_project, "new color")
    meta = version_meta(hook_project, load_state(hook_project)["version"])
    assert meta["parts"][0]["color"] == "#112233"


def test_set_meta_rejects_unknown_fields(hook_project: Path) -> None:
    with pytest.raises(ProjectError):
        actions.action_set_meta(hook_project, {"nonsense": 1})


def test_build_returns_stale_test_ids(hook_project: Path) -> None:
    state = load_state(hook_project)
    state["tests"].append({"id": "t1", "kind": "stress", "name": "x", "version": 1, "summary": "s", "result": {}})
    from claude3d.project import save_state

    save_state(hook_project, state)
    res = build_project(hook_project, "second")
    assert res["stale_tests"] == ["t1"]


def test_example_hook_copies_into_fresh_dir(tmp_path: Path) -> None:
    # The shipped example project must build from its own build.json and model.py.
    src = Path(__file__).resolve().parents[1] / "examples" / "hook"
    dst = tmp_path / "hook-example"
    shutil.copytree(src, dst)
    res = build_project(dst, "from example")
    assert res["version"] == 1
    assert res["parts"][0]["name"] == "body"
    assert res["parts"][0]["solids"] == 1
