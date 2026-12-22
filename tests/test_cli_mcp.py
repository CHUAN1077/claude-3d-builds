from __future__ import annotations

import json
import subprocess
import sys
from pathlib import Path

import pytest

from claude3d.cli import _normalize_argv, main


# --------------------------------------------------------------------------- CLI

def test_normalize_argv_negative_direction() -> None:
    assert _normalize_argv(["--dir", "-y"]) == ["--dir=-y"]
    assert _normalize_argv(["--dir", "+x"]) == ["--dir", "+x"]
    assert _normalize_argv(["--dir", "-"]) == ["--dir", "-"]
    assert _normalize_argv(["build", "-C", "dir"]) == ["build", "-C", "dir"]


def test_cli_init_build_set_versions(tmp_path: Path, capsys) -> None:
    root = tmp_path / "cli"
    assert main(["init", "Cli Demo", "-C", str(root), "--template", "minimal", "--json"]) == 0
    data = json.loads(capsys.readouterr().out)
    assert data["project"] == str(root.resolve())
    assert data["state"]["name"] == "Cli Demo"

    assert main(["build", "-C", str(root), "--json"]) == 0
    res = json.loads(capsys.readouterr().out)
    assert res["version"] == 1
    assert res["parts"][0]["name"] == "body"

    assert main(["set", "width=70", "-C", str(root)]) == 0
    out = capsys.readouterr().out
    assert "Built v2" in out
    assert "width=70" in out

    assert main(["versions", "-C", str(root)]) == 0
    out = capsys.readouterr().out
    assert "v2 (current)" in out
    assert "v1" in out

    assert main(["params", "-C", str(root), "--json"]) == 0
    p = json.loads(capsys.readouterr().out)
    assert p["overrides"] == {"width": 70.0}
    assert p["defaults"]["width"] == 60.0

    assert main(["parts", "-C", str(root)]) == 0
    out = capsys.readouterr().out
    assert "body" in out and "watertight" in out

    assert main(["info", "-C", str(root), "--json"]) == 0
    info = json.loads(capsys.readouterr().out)
    assert info["version"] == 2
    assert info["version_count"] == 2


def test_cli_stress_accepts_negative_direction(tmp_path: Path, capsys) -> None:
    root = tmp_path / "stress"
    assert main(["init", "Beam", "-C", str(root), "--template", "minimal"]) == 0
    assert main(["build", "-C", str(root)]) == 0
    capsys.readouterr()
    rc = main([
        "stress", "-C", str(root), "--part", "body", "--load", "10N",
        "--dir", "-z", "--axis", "x", "--modulus", "2000", "--strength", "50", "--no-render",
    ])
    assert rc == 0
    out = capsys.readouterr().out
    assert "saved check" in out.lower() or "Saved check" in out
    assert "safety factor" in out
    assert "Beam-theory estimate only" in out

    assert main(["info", "-C", str(root), "--json"]) == 0
    info = json.loads(capsys.readouterr().out)
    assert len(info["tests"]) == 1
    assert info["tests"][0]["kind"] == "stress"


def test_cli_try_tip_with_negative_dir(tmp_path: Path, capsys) -> None:
    root = tmp_path / "try"
    assert main(["init", "Block", "-C", str(root), "--template", "empty"]) == 0
    assert main(["build", "-C", str(root)]) == 0
    capsys.readouterr()
    rc = main(["try", "tip", "-C", str(root), "--dir", "-y", "--height", "30", "--loads", "0.01kg,0.5kg", "--no-render"])
    assert rc == 0
    out = capsys.readouterr().out
    assert "Tips at" in out
    assert "first failure" in out
    assert "0.01kg: holds" in out
    assert "0.5kg: slides" in out


def test_cli_errors_return_one(tmp_path: Path, capsys) -> None:
    rc = main(["build", "-C", str(tmp_path / "nowhere")])
    assert rc == 1
    err = capsys.readouterr().err
    assert "No build.json" in err

    # argparse rejects an invalid choice itself (SystemExit 2).
    with pytest.raises(SystemExit) as exc:
        main(["init", "Demo", "--process", "teleport", "-C", str(tmp_path / "x")])
    assert exc.value.code == 2


def test_cli_export_and_plan(tmp_path: Path, capsys) -> None:
    root = tmp_path / "flow"
    assert main(["init", "Plate", "-C", str(root), "--template", "minimal"]) == 0
    assert main(["build", "-C", str(root)]) == 0
    capsys.readouterr()
    assert main(["export", "-C", str(root), "--format", "stl,3mf,step,svg,dxf,pdf"]) == 0
    out = capsys.readouterr().out
    assert "Exported v1" in out
    assert (root / "out" / "templates" / "Plate_outlines.svg").is_file()
    assert main(["plan", "-C", str(root)]) == 0
    out = capsys.readouterr().out
    assert "BUILD.md" in out
    plan = (root / "BUILD.md").read_text(encoding="utf-8")
    assert "# Build plan: Plate" in plan
    assert "## Checks" in plan
    assert "beam theory" in plan.lower()


# --------------------------------------------------------------------------- MCP stdio

def _mcp_call(msg_id: int, name: str, arguments: dict) -> dict:
    return {"jsonrpc": "2.0", "id": msg_id, "method": "tools/call", "params": {"name": name, "arguments": arguments}}


def test_mcp_stdio_server(tmp_path: Path) -> None:
    project = tmp_path / "mcp"
    messages: list[dict] = [
        {
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "pytest", "version": "1"},
            },
        },
        {"jsonrpc": "2.0", "method": "notifications/initialized"},
        {"jsonrpc": "2.0", "id": 2, "method": "tools/list"},
        _mcp_call(3, "claude3d_init", {"name": "MCP Demo", "project": str(project), "template": "minimal"}),
        _mcp_call(4, "claude3d_build", {"project": str(project), "message": "via mcp"}),
        _mcp_call(5, "claude3d_measure", {"project": str(project)}),
        _mcp_call(6, "claude3d_render", {"project": str(project), "views": "iso"}),
        _mcp_call(7, "claude3d_nope", {"project": str(project)}),
        _mcp_call(8, "claude3d_template", {"kind": "hook"}),
        {"jsonrpc": "2.0", "id": 9, "method": "ping"},
        {"jsonrpc": "2.0", "id": 10, "method": "bogus/method"},
    ]
    payload = "\n".join(json.dumps(m) for m in messages) + "\n"
    proc = subprocess.run(
        [sys.executable, "-m", "claude3d", "mcp"],
        input=payload, text=True, capture_output=True, timeout=300, cwd=str(tmp_path),
    )
    assert proc.returncode == 0, proc.stderr
    lines = [ln for ln in proc.stdout.splitlines() if ln.strip()]
    # Every stdout line must be valid JSON: nothing else may pollute the protocol stream.
    responses = [json.loads(ln) for ln in lines]
    by_id = {r["id"]: r for r in responses if "id" in r}
    assert sorted(by_id) == list(range(1, 11))
    assert len(responses) == 10  # the notification gets no response

    init = by_id[1]["result"]
    assert init["protocolVersion"] == "2025-06-18"
    assert init["serverInfo"]["name"] == "claude3d"
    assert init["capabilities"]["tools"]["listChanged"] is False
    assert "claude3d_build" in init["instructions"]

    tools = by_id[2]["result"]["tools"]
    names = {t["name"] for t in tools}
    assert len(tools) == 14
    for expected in (
        "claude3d_init", "claude3d_template", "claude3d_build", "claude3d_set",
        "claude3d_measure", "claude3d_render", "claude3d_try", "claude3d_stress",
        "claude3d_export", "claude3d_versions", "claude3d_restore", "claude3d_plan",
        "claude3d_meta", "claude3d_info",
    ):
        assert expected in names
    for t in tools:
        assert t["description"]
        assert t["inputSchema"]["type"] == "object"

    init_call = by_id[3]["result"]
    assert init_call["isError"] is False
    init_data = json.loads(init_call["content"][0]["text"])
    assert init_data["state"]["name"] == "MCP Demo"
    assert (project / "build.json").is_file()

    build_call = by_id[4]["result"]
    assert build_call["isError"] is False
    build_data = json.loads(build_call["content"][0]["text"])
    assert build_data["version"] == 1
    assert build_data["parts"][0]["name"] == "body"

    measure_call = by_id[5]["result"]
    assert measure_call["isError"] is False
    measure_data = json.loads(measure_call["content"][0]["text"])
    assert measure_data["parts"][0]["watertight"] is True
    assert measure_data["version"] == 1

    render_call = by_id[6]["result"]
    assert render_call["isError"] is False
    render_data = json.loads(render_call["content"][0]["text"])
    assert render_data["files"] == ["out/views_v1_iso.png"]
    assert (project / "out" / "views_v1_iso.png").is_file()

    bad_call = by_id[7]["result"]
    assert bad_call["isError"] is True
    assert "Unknown tool" in bad_call["content"][0]["text"]

    tpl_call = by_id[8]["result"]
    assert tpl_call["isError"] is False
    tpl_data = json.loads(tpl_call["content"][0]["text"])
    assert tpl_data["kind"] == "hook"
    assert "def build(p)" in tpl_data["source"]

    assert by_id[9]["result"] == {}
    assert by_id[10]["error"]["code"] == -32601


def test_mcp_handles_parse_error_and_bad_arguments(tmp_path: Path) -> None:
    lines = [
        "not json",
        json.dumps(_mcp_call(1, "claude3d_init", {"project": str(tmp_path / "p")})),  # missing name
        json.dumps(_mcp_call(2, "claude3d_build", {"project": str(tmp_path / "missing")})),
        json.dumps({"jsonrpc": "2.0", "id": 3, "method": "resources/list"}),
    ]
    proc = subprocess.run(
        [sys.executable, "-m", "claude3d", "mcp"],
        input="\n".join(lines) + "\n", text=True, capture_output=True, timeout=120, cwd=str(tmp_path),
    )
    assert proc.returncode == 0
    responses = [json.loads(ln) for ln in proc.stdout.splitlines() if ln.strip()]
    assert responses[0]["error"]["code"] == -32700
    by_id = {r.get("id"): r for r in responses[1:]}
    assert by_id[1]["result"]["isError"] is True
    assert by_id[2]["result"]["isError"] is True
    assert "No build.json" in by_id[2]["result"]["content"][0]["text"]
    assert by_id[3]["result"]["resources"] == []
