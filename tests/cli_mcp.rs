use serde_json::Value;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use tempfile::tempdir;
use claude3d::mesh::{box_shape, write_stl};

fn bin() -> String {
    env!("CARGO_BIN_EXE_claude3d").to_string()
}

fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(bin())
        .args(args)
        .current_dir(dir)
        .env("CLAUDE3D_NO_VIEWER", "1")
        .output()
        .unwrap()
}

fn ok(dir: &Path, args: &[&str]) -> String {
    let o = run(dir, args);
    assert!(
        o.status.success(),
        "command {:?} failed: {}\n{}",
        args,
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).to_string()
}

#[test]
fn cli_flow_and_errors() {
    let tmp = tempdir().unwrap();
    let base = tmp.path();
    let root = base.join("cli");
    let rs = root.to_string_lossy().to_string();
    let o = ok(base, &["init", "Cli Demo", "-C", &rs, "--template", "minimal", "--json"]);
    let d: Value = serde_json::from_str(&o).unwrap();
    assert_eq!(d["state"]["name"], "Cli Demo");
    assert_eq!(d["project"].as_str().unwrap(), fs::canonicalize(&root).unwrap().to_string_lossy());

    let o = ok(base, &["build", "-C", &rs, "--json"]);
    let d: Value = serde_json::from_str(&o).unwrap();
    assert_eq!(d["version"], 1);
    assert_eq!(d["parts"][0]["name"], "body");

    let out = ok(base, &["set", "width=70", "-C", &rs]);
    assert!(out.contains("Built v2"), "{out}");
    assert!(out.contains("width=70"), "{out}");

    let out = ok(base, &["versions", "-C", &rs]);
    assert!(out.contains("v2 (current)"), "{out}");
    assert!(out.contains("v1"), "{out}");

    let out = ok(base, &["params", "-C", &rs, "--json"]);
    let p: Value = serde_json::from_str(&out).unwrap();
    eprintln!("params: {p}");

    let out = ok(base, &["info", "-C", &rs, "--json"]);
    let info: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(info["version"], 2);
    let out = ok(base, &["info", "-C", &rs]);
    assert!(out.contains("watertight"), "{out}");

    let out = ok(base, &["measure", "-C", &rs]);
    assert!(out.contains("body"), "{out}");

    // stress text
    let out = ok(base, &["stress", "--part", "body", "--load", "10N", "--dir", "-y", "-C", &rs]);
    assert!(out.contains("Saved check"), "{out}");
    assert!(out.contains("safety factor"), "{out}");
    assert!(out.contains("Beam-theory estimate only"), "{out}");

    // try tip text
    let out = ok(base, &["try", "tip", "--dir", "-y", "--height", "30", "--loads", "0.01kg,0.5kg", "-C", &rs]);
    assert!(out.contains("Tips at"), "{out}");
    assert!(out.contains("first failure"), "{out}");
    assert!(out.contains("0.01kg: holds"), "{out}");
    assert!(out.contains("0.5kg: "), "{out}");

    // export + plan text and files
    let out = ok(base, &["export", "--format", "all", "-C", &rs]);
    assert!(!out.is_empty());
    let tpl_dir = root.join("out/templates");
    let tpl_names: Vec<String> = fs::read_dir(&tpl_dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().to_string()))
        .collect();
    assert!(tpl_names.iter().any(|n| n.ends_with("_outlines.svg")), "templates: {tpl_names:?}");
    assert!(tpl_names.iter().any(|n| n.ends_with("_templates.pdf")), "templates: {tpl_names:?}");
    let out = ok(base, &["plan", "-C", &rs]);
    assert!(out.contains("BUILD.md") || out.contains("Wrote"), "{out}");
    let plan = fs::read_to_string(root.join("BUILD.md")).unwrap();
    assert!(plan.contains("# Build plan: Cli Demo"), "{plan}");
    assert!(plan.contains("## Checks"), "{plan}");
    assert!(plan.contains("beam theory"), "{plan}");

    // errors
    let empty = base.join("empty");
    fs::create_dir_all(&empty).unwrap();
    let o = run(&empty, &["build"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("No build.json"));
    let o = run(&empty, &["build", "--bogus-flag"]);
    assert_eq!(o.status.code(), Some(2));
    let o = run(&empty, &["try", "nonsense"]);
    assert_eq!(o.status.code(), Some(2));
    let out = ok(base, &["--version"]);
    assert!(out.contains("2.0.0"), "{out}");

    // init from current directory without -C
    let cwd = base.join("cwdproj");
    fs::create_dir_all(&cwd).unwrap();
    let o = run(&cwd, &["init", "Cwd Build", "--template", "minimal"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let o = run(&cwd, &["build"]);
    assert!(o.status.success());
}

fn mcp(dir: &Path, lines: &[String]) -> Vec<Value> {
    let mut child = Command::new(bin())
        .arg("mcp")
        .current_dir(dir)
        .env("CLAUDE3D_NO_VIEWER", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let stdin = child.stdin.as_mut().unwrap();
        for l in lines {
            writeln!(stdin, "{l}").unwrap();
        }
    }
    drop(child.stdin.take());
    let out = child.wait_with_output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(!text.trim().is_empty(), "no output; stderr: {}", String::from_utf8_lossy(&out.stderr));
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str::<Value>(l).unwrap_or_else(|e| panic!("bad json line {l:?}: {e}")))
        .collect()
}

fn req(id: i64, method: &str, params: Value) -> String {
    serde_json::json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string()
}

fn tool_text(resp: &Value) -> String {
    resp["result"]["content"][0]["text"].as_str().unwrap_or("").to_string()
}

#[test]
fn mcp_stdio_flow() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().join("mcp");
    let empty = tmp.path().join("empty");
    fs::create_dir_all(&empty).unwrap();
    let rs = root.to_string_lossy().to_string();
    let es = empty.to_string_lossy().to_string();

    let lines = vec![
        req(1, "initialize", serde_json::json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "1"}})),
        serde_json::json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string(),
        req(2, "tools/list", serde_json::json!({})),
        req(3, "tools/call", serde_json::json!({"name": "claude3d_init", "arguments": {"project": rs, "name": "Mcp Demo", "template": "minimal"}})),
        req(4, "tools/call", serde_json::json!({"name": "claude3d_build", "arguments": {"project": rs, "message": "first"}})),
        req(5, "tools/call", serde_json::json!({"name": "claude3d_measure", "arguments": {"project": rs, "thickness": true}})),
        req(6, "tools/call", serde_json::json!({"name": "claude3d_render", "arguments": {"project": rs, "views": "iso"}})),
        req(7, "tools/call", serde_json::json!({"name": "claude3d_nope", "arguments": {"project": rs}})),
        req(8, "ping", serde_json::json!({})),
        req(9, "no/such_method", serde_json::json!({})),
        "not valid json".to_string(),
        req(10, "resources/list", serde_json::json!({})),
        req(11, "prompts/list", serde_json::json!({})),
        req(12, "tools/call", serde_json::json!({"name": "claude3d_template", "arguments": {"kind": "hook"}})),
        req(13, "tools/call", serde_json::json!({"name": "claude3d_init", "arguments": {"project": rs}})),
        req(14, "tools/call", serde_json::json!({"name": "claude3d_render", "arguments": {"project": es, "views": "iso"}})),
        req(15, "tools/call", serde_json::json!({"name": "claude3d_check", "arguments": {"project": rs, "printer": "generic"}})),
    ];
    let resps = mcp(&empty, &lines);
    eprintln!("mcp responses: {}", resps.len());
    for r in &resps { eprintln!("{}", serde_json::to_string(r).unwrap()); }
    let by_id = |id: i64| resps.iter().find(|r| r.get("id").and_then(|v| v.as_i64()) == Some(id)).unwrap_or_else(|| panic!("missing id {id}"));

    let init = by_id(1);
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(init["result"]["serverInfo"]["name"], "claude3d");
    assert_eq!(init["result"]["serverInfo"]["version"], "2.0.0");

    let tools = by_id(2);
    let names: Vec<String> = tools["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect();
    assert_eq!(names.len(), 16, "{names:?}");
    for want in ["claude3d_init", "claude3d_import", "claude3d_build", "claude3d_set", "claude3d_measure", "claude3d_check", "claude3d_render", "claude3d_try", "claude3d_stress", "claude3d_export", "claude3d_versions", "claude3d_restore", "claude3d_plan", "claude3d_meta", "claude3d_info", "claude3d_template"] {
        assert!(names.iter().any(|n| n == want), "missing tool {want}");
    }
    let init_tool = by_id(3);
    assert_eq!(init_tool.get("error"), None);
    let b = by_id(4);
    let bj: Value = serde_json::from_str(&tool_text(b)).unwrap();
    assert_eq!(bj["version"], 1);
    let m = by_id(5);
    let mj: Value = serde_json::from_str(&tool_text(m)).unwrap();
    assert_eq!(mj["parts"][0]["watertight"], true);
    let r = by_id(6);
    let rj: Value = serde_json::from_str(&tool_text(r)).unwrap();
    assert_eq!(rj["files"], serde_json::json!(["out/views_v1_iso.png"]));
    assert!(root.join("out/views_v1_iso.png").is_file());

    let bad = by_id(7);
    assert_eq!(bad["result"]["isError"], true);
    assert!(tool_text(bad).contains("Unknown tool"), "{}", tool_text(bad));
    // id 8 ping
    let p = by_id(8);
    assert_eq!(p["result"], serde_json::json!({}));
    // id 9 unknown method
    let um = by_id(9);
    assert_eq!(um["error"]["code"], -32601);
    // parse error has no id
    let pe = resps
        .iter()
        .find(|r| r.get("id").map(|v| v.is_null()).unwrap_or(true) && r.get("error").is_some())
        .unwrap();
    assert_eq!(pe["error"]["code"], -32700);
    let rl = by_id(10);
    assert_eq!(rl["result"]["resources"], serde_json::json!([]));
    assert!(by_id(11)["result"]["prompts"].is_array());
    let tpl = tool_text(by_id(12));
    assert!(tpl.contains("fn build(p)"), "{tpl}");
    let missing = by_id(13);
    assert_eq!(missing["result"]["isError"], true);
    let nr = by_id(14);
    let err_text = if nr["result"]["isError"] == true { tool_text(nr) } else { nr["error"].to_string() };
    assert!(err_text.contains("No build.json"), "{err_text}");
    let ck = by_id(15);
    let ckj: Value = serde_json::from_str(&tool_text(ck)).unwrap();
    assert!(ckj["verdict"] == "ok" || ckj["verdict"] == "warnings", "{ckj}");
    assert_eq!(ckj["version"], 1);
    // Every tool call succeeds when the project is passed explicitly.
    assert_eq!(resps.len(), 16, "expected 16 responses (15 requests + parse error)");
}


#[test]
fn cli_import_stl_and_edit_params() {
    let tmp = tempdir().unwrap();
    let base = tmp.path();
    let root = base.join("import-cli");
    let rs = root.to_string_lossy().to_string();
    ok(base, &["init", "Import CLI", "-C", &rs, "--template", "empty"]);

    let src = base.join("bracket.stl");
    write_stl(&src, &box_shape(30.0, 20.0, 10.0).mesh()).unwrap();
    let src_str = src.to_string_lossy().to_string();

    let out = ok(base, &["import", &src_str, "-C", &rs, "--json"]);
    let d: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(d["file"], "imports/bracket.stl");
    assert_eq!(d["parts"], serde_json::json!(["bracket"]));
    assert_eq!(d["build"]["version"], 1);
    assert_eq!(d["build"]["parts"][0]["name"], "bracket");
    assert!(root.join("imports/bracket.stl").is_file());
    let model = fs::read_to_string(root.join("model.rhai")).unwrap();
    assert!(model.contains("import_stl(\"imports/bracket.stl\")"), "{model}");

    let out = ok(base, &["set", "scale_x=2", "rotation_z=0", "-C", &rs, "--json"]);
    let d: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(d["version"], 2);
    let bb = d["parts"][0]["bbox_mm"].as_array().unwrap();
    assert!((bb[0].as_f64().unwrap() - 60.0).abs() < 0.05, "{d}");

    let out = ok(base, &["params", "-C", &rs, "--json"]);
    let params: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(params["defaults"]["scale_x"], 1.0);
    assert_eq!(params["overrides"]["scale_x"], 2.0);

    // Without --force an edited project is not overwritten.
    let o = run(base, &["import", &src_str, "-C", &rs]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("--force"));
    let out = ok(base, &["import", &src_str, "-C", &rs, "--force"]);
    assert!(out.contains("Imported imports/bracket.stl"), "{out}");
    assert!(out.contains("Built v3"), "{out}");
    assert!(out.contains("scale_x"), "{out}");
}
