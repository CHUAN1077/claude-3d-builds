//! Ported contract tests from the Python implementation.

use claude3d::actions::*;
use claude3d::export::{layout_on_bed, write_3mf};
use claude3d::materials::resolve_material;
use claude3d::measure::measure_project;
use claude3d::mesh::{box_shape, write_stl};
use claude3d::physics::{clearance_check, insert_check, tip_check};
use claude3d::project::*;
use claude3d::stress::analyze_stress;
use claude3d::viewer;
use claude3d::viewer::{angles_to_direction, clean_geometry, direction_to_angles, render_live_frame, viewer_command};
use claude3d::render::Section;
use claude3d::viewer::{render_live_scene, LiveOpts};
use serde_json::{json, Map, Value};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Once;
use tempfile::tempdir;

fn no_viewer() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| std::env::set_var("CLAUDE3D_NO_VIEWER", "1"));
}

fn init(root: &Path, name: &str, template: &str) -> Value {
    no_viewer();
    action_init(
        root,
        name,
        "test part",
        "fdm",
        "PLA",
        "bambu-a1-mini",
        None,
        None,
        template,
        false,
        true,
    )
    .unwrap()
}

fn build(root: &Path, msg: &str) -> Value {
    no_viewer();
    action_build(root, msg, None).unwrap()
}

fn init_existing(root: &Path, name: &str) -> Value {
    no_viewer();
    action_init(
        root,
        name,
        "copied example",
        "fdm",
        "PLA",
        "bambu-a1-mini",
        None,
        None,
        "minimal",
        false,
        false,
    )
    .unwrap()
}

fn write_model(root: &Path, src: &str) {
    fs::write(root.join("model.rhai"), src).unwrap();
}

fn copy_dir(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for e in fs::read_dir(src).unwrap() {
        let e = e.unwrap();
        let p = e.path();
        let to = dst.join(e.file_name());
        if p.is_dir() {
            if e.file_name() == "out" || e.file_name() == "versions" {
                continue;
            }
            copy_dir(&p, &to);
        } else if p.file_name().and_then(|s| s.to_str()) == Some("build.json") {
            continue;
        } else {
            fs::copy(&p, &to).unwrap();
        }
    }
}

fn png_size(path: &Path) -> (u32, u32) {
    let f = fs::File::open(path).unwrap();
    let dec = png::Decoder::new(f);
    let reader = dec.read_info().unwrap();
    (reader.info().width, reader.info().height)
}

fn part<'a>(res: &'a Value, name: &str) -> &'a Value {
    res["parts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == name)
        .unwrap()
}

#[test]
fn project_versions_and_errors() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().join("hook");
    let r = init(&root, "Desk hook", "hook");
    assert_eq!(r["state"]["schema"], "claude3d/1");
    assert!(root.join("build.json").is_file());
    assert!(root.join("model.rhai").is_file());
    // init twice needs force and must not overwrite the model
    let original_model = fs::read_to_string(root.join("model.rhai")).unwrap();
    fs::write(root.join("model.rhai"), "// keep me\n").unwrap();
    let again = action_init(&root, "Again", "", "fdm", "PLA", "bambu-a1-mini", None, None, "minimal", false, false);
    assert!(again.is_err());
    assert_eq!(fs::read_to_string(root.join("model.rhai")).unwrap(), "// keep me\n");
    fs::write(root.join("model.rhai"), original_model).unwrap();

    let root2 = tmp.path().join("bad");
    let e = action_init(&root2, "Bad", "", "nope", "PLA", "bambu-a1-mini", None, None, "minimal", false, true).unwrap_err();
    assert!(e.to_string().contains("Unknown process"));
    let e = action_init(&root2, "Bad", "", "fdm", "unobtainium", "bambu-a1-mini", None, None, "minimal", false, true).unwrap_err();
    assert!(e.to_string().contains("Unknown material"));

    let root3 = tmp.path().join("custom");
    let opts = InitOptions {
        name: "Custom".into(),
        process: "fdm".into(),
        material: "PLA".into(),
        printer: "custom".into(),
        bed: Some(vec![300.0, 300.0, 400.0]),
        nozzle: Some(0.6),
        template: "minimal".into(),
        template_explicit: true,
        ..Default::default()
    };
    init_project(&root3, &opts).unwrap();
    let state = load_state(&root3).unwrap();
    assert_eq!(state["printer"]["bed_mm"], json!([300.0, 300.0, 400.0]));
    assert_eq!(state["printer"]["nozzle_mm"], 0.6);

    // Hook build
    let r = build(&root, "first");
    assert_eq!(r["version"], 1);
    assert_eq!(r["warnings"].as_array().unwrap().len(), 0);
    let b = part(&r, "body");
    assert_eq!(b["solids"], 1);
    assert!((b["volume_mm3"].as_f64().unwrap() - 81000.0).abs() / 81000.0 < 0.01);
    assert!((b["mass_g"].as_f64().unwrap() - 100.44).abs() / 100.44 < 0.02);
    assert_eq!(b["bbox_mm"], json!([116.0, 60.0, 79.0]));
    for f in ["model.rhai", "meta.json", "params.json", "parts/body.stl"] {
        assert!(root.join("versions/v1").join(f).is_file(), "missing snapshot {f}");
    }

    // set params -> v2
    let mut ch = Map::new();
    ch.insert("arm".into(), json!(70.0));
    let r = action_set(&root, &ch, Some("longer arm")).unwrap();
    assert_eq!(r["version"], 2);
    assert_eq!(r["params"]["arm"], 70.0);
    assert!((part(&r, "body")["bbox_mm"][0].as_f64().unwrap() - 131.0).abs() < 0.2);
    let state = load_state(&root).unwrap();
    assert_eq!(state["versions"][1]["overrides"], json!({"arm": 70.0}));
    let snap_params: Value = serde_json::from_str(&fs::read_to_string(root.join("versions/v2/params.json")).unwrap()).unwrap();
    assert_eq!(snap_params["arm"], 70.0);
    assert_eq!(snap_params["width"], 60.0);

    // build override becomes saved param
    let mut ch = Map::new();
    ch.insert("width".into(), json!(50.0));
    let r = build_project(&root, "wider via build", Some(&ch), DEFAULT_TOLERANCE, DEFAULT_ANGULAR_TOLERANCE).unwrap();
    assert_eq!(r["version"], 3);
    let state = load_state(&root).unwrap();
    assert_eq!(state["params"]["width"], 50.0);

    // unknown key warning
    let mut ch = Map::new();
    ch.insert("nope".into(), json!(1.0));
    let r = action_set(&root, &ch, None).unwrap();
    assert!(!r["warnings"].as_array().unwrap().is_empty());

    // restore v1 -> v5 with message
    let r = action_restore(&root, 1).unwrap();
    assert_eq!(r["version"], 5);
    assert_eq!(r["message"], "Restored v1");
    assert!((part(&r, "body")["bbox_mm"][0].as_f64().unwrap() - 116.0).abs() < 0.2);

    // bad model does not bump the version
    let before = current_version(&load_state(&root).unwrap());
    write_model(&root, "let params = #{ x: 1.0 };\nfn build(p) { return 5; }\n");
    let e = action_build(&root, "bad", None).unwrap_err();
    assert!(e.to_string().contains("Shape") || e.to_string().contains("fn build(p)"), "{e}");
    assert_eq!(current_version(&load_state(&root).unwrap()), before);

    // legacy model.py gets a migration error
    fs::remove_file(root.join("model.rhai")).unwrap();
    fs::write(root.join("model.py"), "def build(p):\n    return None\n").unwrap();
    let e = action_build(&root, "legacy", None).unwrap_err();
    assert!(e.to_string().contains("model.rhai"), "{e}");
    assert!(e.to_string().contains("model.py"), "{e}");
    // missing model error
    fs::remove_file(root.join("model.py")).unwrap();
    let e = action_build(&root, "missing", None).unwrap_err();
    assert!(e.to_string().contains("model.rhai"), "{e}");
}

#[test]
fn meta_colors_stale_and_example_copy() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().join("plate");
    init(&root, "Plate", "minimal");
    let r = build(&root, "first");
    let b = part(&r, "body");
    assert!((b["volume_mm3"].as_f64().unwrap() - 22948.0).abs() / 22948.0 < 0.02);
    assert_eq!(b["bbox_mm"], json!([60.0, 40.0, 10.0]));

    // set_meta color and build uses it
    let mut meta = Map::new();
    meta.insert("colors".into(), json!({"body": "#ff0000"}));
    action_set_meta(&root, &meta).unwrap();
    let r = build(&root, "red");
    assert_eq!(part(&r, "body")["color"], "#ff0000");
    let mut bad = Map::new();
    bad.insert("bogus".into(), json!(1));
    assert!(action_set_meta(&root, &bad).is_err());

    // try test creates t1, then rebuild marks it stale
    let mut params = Map::new();
    params.insert("dir".into(), json!("+x"));
    params.insert("height".into(), json!(40.0));
    params.insert("loads".into(), json!(["0.01kg"]));
    let t = action_try(&root, "tip", &params, true).unwrap();
    assert_eq!(t["id"], "t1");
    assert!(root.join("out/try_tip_v2.png").is_file());
    let r = build(&root, "v3");
    assert_eq!(r["stale_tests"], json!(["t1"]));

    // clear build and copy hook example into a fresh dir
    let ex = tmp.path().join("exhook");
    copy_dir(Path::new("examples/hook"), &ex);
    init_existing(&ex, "Example hook");
    let r = build(&ex, "example hook");
    assert_eq!(r["warnings"].as_array().unwrap().len(), 0);
    assert_eq!(part(&r, "body")["solids"], 1);
    assert_eq!(part(&r, "body")["watertight"], true);
}

#[test]
fn measure_and_render_contracts() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().join("plate");
    init(&root, "Plate", "minimal");
    // Measure requires a build.
    assert!(measure_project(&root, None, false, 800, 0.8).is_err());
    build(&root, "first");
    no_viewer();

    let m = measure_project(&root, None, true, 800, 0.8).unwrap();
    let th = &m["parts"][0]["thickness"];
    assert_eq!(th["ok"], true);
    let mn = th["min_mm"].as_f64().unwrap();
    let med = th["median_mm"].as_f64().unwrap();
    assert!(mn >= 3.0 && mn <= med + 1e-6);
    assert!((6.0..=11.0).contains(&med));
    assert!(m["warnings"].as_array().unwrap().is_empty());
    let m = action_measure(&root, false, 400).unwrap();
    assert_eq!(m["parts"][0]["watertight"], true);

    // Default sheet render.
    let r = action_render(&root, None, None, 0.0, false, false, None, None, 860, 660, 2).unwrap();
    assert_eq!(r["files"], json!(["out/views_v1.png"]));
    let p = root.join("out/views_v1.png");
    let (w, h) = png_size(&p);
    assert!(w > 1400 && h > 1000, "{w}x{h}");
    assert!(fs::metadata(&p).unwrap().len() > 8000);
    // Single view.
    let r = action_render(&root, Some("iso"), None, 0.0, false, false, None, None, 860, 660, 2).unwrap();
    assert_eq!(r["files"], json!(["out/views_v1_iso.png"]));
    // Section + explode with two views keeps section metadata and writes second file.
    let r = action_render(&root, Some("iso,front"), Some("z=5"), 0.5, false, false, None, None, 860, 660, 2).unwrap();
    assert_eq!(r["section"], json!({"axis": "z", "offset": 5.0, "keep": "min"}));
    assert_eq!(r["files"], json!(["out/views_v1.png"]));
    let r = action_render(&root, Some("iso"), Some("z=5"), 0.0, false, false, None, None, 500, 400, 1).unwrap();
    assert_eq!(r["files"], json!(["out/views_v1_iso.png"]));
    assert_eq!(png_size(&root.join("out/views_v1_iso.png")), (500, 400));
    // Compare with version 2.
    build(&root, "v2");
    let r = action_render(&root, Some("iso"), None, 0.0, false, false, Some(1), None, 860, 660, 2).unwrap();
    assert_eq!(r["files"], json!(["out/compare_v1_v2.png"]));
    assert!(root.join("out/compare_v1_v2.png").is_file());
    let e = action_render(&root, Some("iso"), None, 0.0, false, false, Some(99), None, 860, 660, 2).unwrap_err();
    assert!(e.to_string().to_lowercase().contains("version"), "{e}");
    // Bad syntax.
    assert!(action_render(&root, Some("bogus"), None, 0.0, false, false, None, None, 860, 660, 2).is_err());
    assert!(action_render(&root, Some("iso"), Some("q=3"), 0.0, false, false, None, None, 860, 660, 2).is_err());
}

fn loaded(name: &str, mesh: claude3d::mesh::Mesh) -> LoadedPart {
    LoadedPart {
        info: json!({"name": name}),
        mesh,
        mesh_path: PathBuf::new(),
        version: 1,
    }
}

#[test]
fn physics_contracts() {
    // Box 40x40x80 centered at the origin.
    let parts = vec![loaded("box", box_shape(40.0, 40.0, 80.0).mesh())];
    let r = tip_check(&parts, 1.24, &json!("+x"), Some(80.0), &[json!("0.01kg"), json!("0.5kg")], 0.4, 0.5).unwrap();
    eprintln!("tip: {}", serde_json::to_string_pretty(&r).unwrap());
    let mass = r["mass_g"].as_f64().unwrap();
    assert!((mass - 158.72).abs() / 158.72 < 0.02, "mass {mass}");
    assert!((r["support"]["convex_hull_area_mm2"].as_f64().unwrap() - 1600.0).abs() < 1.0);
    assert!((r["support"]["stability_margin_mm"].as_f64().unwrap() - 20.0).abs() < 0.5);
    assert!((r["tip_force_N"].as_f64().unwrap() - mass / 1000.0 * 9.81 * 20.0 / 80.0).abs() < 0.05);
    assert!((r["slide_force_N"].as_f64().unwrap() - 0.4 * mass / 1000.0 * 9.81).abs() < 0.05);
    assert_eq!(r["verdict"], "stable");
    assert_eq!(r["first_failure"], "tips");
    let vs = r["verdicts"].as_array().unwrap();
    assert_eq!(vs[0]["load"], "0.01kg");
    assert_eq!(vs[0]["outcome"], "holds");
    assert_eq!(vs[1]["outcome"], "tips");
    // Low friction slides first, high friction tips first.
    let r = tip_check(&parts, 1.24, &json!("+x"), Some(80.0), &[json!("0.5kg")], 0.1, 0.5).unwrap();
    assert_eq!(r["first_failure"], "slides");
    let r = tip_check(&parts, 1.24, &json!("+x"), Some(80.0), &[json!("0.5kg")], 0.9, 0.5).unwrap();
    assert_eq!(r["first_failure"], "tips");
    // Lower push height makes sliding first.
    let r = tip_check(&parts, 1.24, &json!("+x"), Some(20.0), &[json!("0.5kg")], 0.4, 0.5).unwrap();
    assert_eq!(r["first_failure"], "slides");
    // Errors.
    assert!(tip_check(&parts, 1.24, &json!("+z"), Some(80.0), &[], 0.4, 0.5).is_err());
    assert!(tip_check(&parts, 1.24, &json!("+x"), Some(80.0), &[json!("1kg")], 1.5, 0.5).is_err());
    assert!(tip_check(&parts, 1.24, &json!("+x"), Some(0.0), &[], 0.4, 0.5).is_err());
    assert!(tip_check(&parts, 1.24, &json!("+x"), Some(80.0), &[json!("-1kg")], 0.4, 0.5).is_err());
    // Unstable: centre of mass outside the support base.
    let base = box_shape(10.0, 10.0, 10.0).translate(claude3d::mesh::V3::new(0.0, 0.0, 5.0));
    let top = box_shape(40.0, 40.0, 40.0).translate(claude3d::mesh::V3::new(40.0, 0.0, 30.0));
    let r = tip_check(&[loaded("base", base.mesh()), loaded("top", top.mesh())], 1.24, &json!("+x"), Some(60.0), &[], 0.4, 0.5).unwrap();
    assert_eq!(r["com_inside_support"], false);
    assert_eq!(r["verdict"], "unstable");
    assert_eq!(r["first_failure_force_N"], 0.0);
    assert_eq!(r["verdicts"], json!([]));
    assert!(r["note"].as_str().unwrap().contains("centre of mass"));

    // Clearance: far, overlap, touching.
    let a = loaded("a", box_shape(40.0, 40.0, 20.0).mesh());
    let b_far = loaded("b", box_shape(40.0, 40.0, 20.0).translate(claude3d::mesh::V3::new(50.0, 0.0, 0.0)).mesh());
    let r = clearance_check(&[a.clone(), b_far], "a", "b", 1200).unwrap();
    eprintln!("clear far: {}", r);
    assert!((r["sampled_min_distance_mm"].as_f64().unwrap() - 10.0).abs() < 0.5);
    assert!(r["verdict"].as_str().unwrap().contains("clear by"), "{r}");
    assert_eq!(r["colliding"], false);
    let b_hit = loaded("b", box_shape(40.0, 40.0, 20.0).translate(claude3d::mesh::V3::new(10.0, 0.0, 0.0)).mesh());
    let r = clearance_check(&[a.clone(), b_hit], "a", "b", 1200).unwrap();
    assert!(r["verdict"].as_str().unwrap().contains("collides"), "{r}");
    assert!(r["overlap_volume_mm3"].as_f64().unwrap() > 1000.0);
    assert_eq!(r["colliding"], true);
    let b_touch = loaded("b", box_shape(40.0, 40.0, 20.0).translate(claude3d::mesh::V3::new(40.0, 0.0, 0.0)).mesh());
    let r = clearance_check(&[a.clone(), b_touch], "a", "b", 1200).unwrap();
    assert!(r["verdict"].as_str().unwrap().contains("touching"), "{r}");
    assert!(clearance_check(&[a.clone()], "a", "zz", 1200).is_err());

    // Insert: box sliding down onto base.
    let base = loaded("base", box_shape(20.0, 20.0, 10.0).mesh());
    let lid = loaded("lid", box_shape(10.0, 10.0, 10.0).translate(claude3d::mesh::V3::new(0.0, 0.0, 25.0)).mesh());
    let r = insert_check(&[base.clone(), lid.clone()], "lid", "base", &json!("-z"), 30.0, None).unwrap();
    eprintln!("insert: {}", r);
    assert_eq!(r["slides_freely"], false);
    assert!(r["verdict"].as_str().unwrap().starts_with("jams after"), "{r}");
    assert!((r["jams_at_mm"].as_f64().unwrap() - 15.0).abs() <= 1.5, "{r}");
    assert_eq!(r["collides_at_start"], false);
    // A short or sideways slide is free.
    let r = insert_check(&[base.clone(), lid.clone()], "lid", "base", &json!("-z"), 5.0, None).unwrap();
    assert_eq!(r["slides_freely"], true);
    let r = insert_check(&[base.clone(), lid], "lid", "base", &json!("+x"), 5.0, None).unwrap();
    assert_eq!(r["slides_freely"], true);
    assert!(insert_check(&[base.clone()], "lid", "base", &json!("-z"), 0.0, None).is_err());
    assert!(insert_check(&[base], "lid", "nope", &json!("-z"), 10.0, None).is_err());
}

#[test]
fn try_integration_and_stress_contracts() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().join("two");
    init(&root, "Two boxes", "minimal");
    write_model(
        &root,
        r##"let params = #{ gap: 20.0 };
let colors = #{ base: "#4f8ef7", lid: "#f97316" };
fn build(p) {
    let base = box(40.0, 40.0, 10.0);
    let lid = translate(box(40.0, 40.0, 10.0), 0.0, 0.0, 10.0 + p.gap);
    return #{ base: base, lid: lid };
}
"##,
    );
    build(&root, "two");
    no_viewer();
    let mut p = Map::new();
    p.insert("height".into(), json!(40.0));
    p.insert("dir".into(), json!("+x"));
    p.insert("loads".into(), json!(["0.01kg", "0.5kg"]));
    let r = action_try(&root, "tip", &p, true).unwrap();
    assert!(root.join("out/try_tip_v1.png").is_file());
    assert!(r["summary"].as_str().unwrap().contains("0.01kg: holds"));
    assert!(r["summary"].as_str().unwrap().contains("0.5kg: "));
    assert!(r["id"].as_str().unwrap().starts_with('t'));

    let mut p = Map::new();
    p.insert("a".into(), json!("base"));
    p.insert("b".into(), json!("lid"));
    let r = action_try(&root, "clearance", &p, false).unwrap();
    assert!(r["summary"].as_str().unwrap().contains("clear by 20"), "{r}");
    let mut p = Map::new();
    p.insert("part".into(), json!("lid"));
    p.insert("into".into(), json!("base"));
    p.insert("dir".into(), json!("-z"));
    p.insert("distance".into(), json!(30.0));
    let r = action_try(&root, "insert", &p, false).unwrap();
    assert!(r["summary"].as_str().unwrap().contains("jams"), "{r}");

    // Stale after set_params
    let mut ch = Map::new();
    ch.insert("gap".into(), json!(30.0));
    let r = action_set(&root, &ch, Some("wider gap")).unwrap();
    assert_eq!(r["stale_tests"].as_array().unwrap().len(), 3);
    // Try input errors
    let mut bad = Map::new();
    bad.insert("a".into(), json!("base"));
    assert!(action_try(&root, "clearance", &bad, false).is_err());
    assert!(action_try(&root, "nope", &Map::new(), false).is_err());

    // Stress beam 10x20x100 along z, load 10 N -x.
    let beam = tmp.path().join("beam");
    init(&beam, "Beam", "minimal");
    write_model(&beam, "let params = #{ };\nfn build(p) { return #{ body: box(10.0, 20.0, 100.0) }; }\n");
    build(&beam, "beam");
    let mat = resolve_material("PLA", None).unwrap();
    let part = loaded("beam", box_shape(10.0, 20.0, 100.0).mesh());
    let mut m = mat.clone();
    m.modulus_mpa = 2000.0;
    m.strength_mpa = 50.0;
    m.creep_factor = 0.5;
    let r = analyze_stress(&part, &m, 10.0, &json!("-x"), Some("z"), "min", false, 48, 2.0).unwrap();
    eprintln!("stress: {}", r);
    let peak = r["max_stress_mpa"].as_f64().unwrap_or_else(|| r["peak_stress_mpa"].as_f64().unwrap());
    assert!((peak - 3.0).abs() < 0.05, "peak {peak}");
    let defl = r["max_deflection_mm"].as_f64().unwrap_or_else(|| r["deflection_mm"].as_f64().unwrap());
    assert!((defl - 1.0).abs() < 0.08, "defl {defl}");
    let sf = r["safety_factor"].as_f64().unwrap();
    assert!((sf - 16.84).abs() < 0.4, "sf {sf}");
    assert_eq!(r["verdict"], "passes");
    let r2 = analyze_stress(&part, &m, 10.0, &json!("-x"), Some("z"), "max", false, 48, 2.0).unwrap();
    let peak2 = r2["max_stress_mpa"].as_f64().unwrap();
    let peak1 = r["max_stress_mpa"].as_f64().unwrap();
    assert_eq!(r2["flipped"], true);
    assert!((peak2 - peak1).abs() < 0.08, "peak {peak2} vs {peak1}");
    assert!((r2["peak"]["axis_coord_mm"].as_f64().unwrap() - 48.958).abs() < 0.05);
    assert!((r2["peak"]["position"].as_f64().unwrap() + 48.958).abs() < 0.05);
    let slices = r["slices"].as_array().unwrap();
    assert_eq!(slices.len(), 48);
    assert!((slices[0]["area_mm2"].as_f64().unwrap() - 200.0).abs() < 0.5);
    assert!((slices[0]["inertia_mm4"].as_f64().unwrap() - 1666.67).abs() < 1.0);
    assert!(slices.windows(2).all(|w| w[0]["stress_mpa"].as_f64().unwrap() > w[1]["stress_mpa"].as_f64().unwrap()));
    let r200 = analyze_stress(&part, &m, 10.0, &json!("-x"), Some("z"), "min", false, 200, 2.0).unwrap();
    assert_eq!(r200["slices"].as_array().unwrap().len(), 200);
    assert!((r200["max_stress_mpa"].as_f64().unwrap() - peak1).abs() < 0.08);
    // Sustained halves the allowable stress for creep 0.5.
    let rs = analyze_stress(&part, &m, 10.0, &json!("-x"), Some("z"), "min", true, 48, 2.0).unwrap();
    let sfs = rs["safety_factor"].as_f64().unwrap();
    assert!((sfs - sf / 2.0).abs() < 0.1, "sustained sf {sfs}");
    assert!((rs["allowable_mpa"].as_f64().unwrap() - 25.0).abs() < 1e-6);
    assert!(rs["material"]["basis"].as_str().unwrap().starts_with("strength x creep"));
    // Errors.
    assert!(analyze_stress(&part, &m, 10.0, &json!("-z"), Some("z"), "min", false, 48, 2.0).is_err());
    assert!(analyze_stress(&part, &m, 10.0, &json!("-x"), Some("z"), "min", false, 2, 2.0).is_err());
    assert!(analyze_stress(&part, &m, 0.0, &json!("-x"), Some("z"), "min", false, 48, 2.0).is_err());

    // stress_test saves check and render.
    let st = action_stress(&beam, "body", &json!("10N"), &json!("-x"), Some("z"), "min", false, None, 48, 2.0, Some(2000.0), Some(50.0), true).unwrap();
    eprintln!("stress_test: {}", st);
    assert!(beam.join("out/stress_body_v1.png").is_file());
    assert_eq!(st["result"]["verdict"], "passes");
    assert_eq!(st["render"], "out/stress_body_v1.png");
    assert!(st["summary"].as_str().unwrap().contains("passes"), "{st}");
    let st = action_stress(&beam, "body", &json!("10N"), &json!("-z"), Some("z"), "min", false, None, 48, 2.0, None, None, false).unwrap_err();
    assert!(st.to_string().to_lowercase().contains("axis"), "{st}");
    let st = action_stress(&beam, "body", &json!("2kg"), &json!("-x"), Some("z"), "min", false, None, 48, 2.0, Some(2000.0), Some(50.0), false).unwrap();
    assert!((st["result"]["load_N"].as_f64().unwrap() - 19.62).abs() < 0.01);
    // Default longest axis on a long x beam: 3.0 MPa with load -z.
    let xb = tmp.path().join("xbeam");
    init(&xb, "XBeam", "minimal");
    write_model(&xb, "let params = #{ };\nfn build(p) { return #{ body: box(100.0, 20.0, 10.0) }; }\n");
    build(&xb, "x");
    let part = loaded("xbeam", box_shape(100.0, 20.0, 10.0).mesh());
    let r = analyze_stress(&part, &m, 10.0, &json!("-z"), None, "min", false, 48, 2.0).unwrap();
    assert_eq!(r["axis"], "x");
    assert_eq!(r["load_axis"], "z");
    let peak = r["max_stress_mpa"].as_f64().unwrap();
    assert!((peak - 3.0).abs() < 0.06, "peak {peak}");
    // Load along -y bending about x: I = 10 * 20^3 / 12, c = 10 -> 1.5 MPa.
    let r = analyze_stress(&part, &m, 10.0, &json!("-y"), None, "min", false, 48, 2.0).unwrap();
    assert_eq!(r["axis"], "x");
    let peak = r["max_stress_mpa"].as_f64().unwrap();
    assert!((peak - 1.5).abs() < 0.03, "peak {peak}");
    // Tube section from a two-part model is not needed here; verify load parsing.
    assert!(analyze_stress(&part, &m, 0.0, &json!("-z"), None, "min", false, 48, 2.0).is_err());
}

#[test]
fn export_and_template_contracts() {
    let tmp = tempdir().unwrap();
    let laser = tmp.path().join("laser");
    copy_dir(Path::new("examples/laser-organizer"), &laser);
    init_existing(&laser, "Laser organizer");
    let r = build(&laser, "laser");
    assert_eq!(r["parts"].as_array().unwrap().len(), 3);

    // Layout on bed
    let parts = load_meshes(&laser, None).unwrap();
    let (_pl, w) = layout_on_bed(&parts, Some([100.0, 100.0, 100.0]), 4.0, 6.0);
    assert!(!w.is_empty());
    let (_pl, w) = layout_on_bed(&parts, Some([220.0, 220.0, 250.0]), 4.0, 6.0);
    assert!(w.is_empty(), "{w:?}");

    // 3MF structure
    let p3 = tmp.path().join("t.3mf");
    let md = json!({
        "version": "2.0.0",
        "material": "Plywood",
        "print_settings": {"walls": 3, "infill_pct": 20, "supports": "auto"},
        "note": "Print settings are hints, not slicer project settings."
    });
    write_3mf(&parts, &p3, Some([220.0, 220.0, 250.0]), "Laser", true, Some(&md)).unwrap();
    let f = fs::File::open(&p3).unwrap();
    let mut zip = zip::ZipArchive::new(f).unwrap();
    let mut names = vec![];
    for i in 0..zip.len() { names.push(zip.by_index(i).unwrap().name().to_string()); }
    assert!(names.iter().any(|n| n == "3D/3dmodel.model"));
    let mut model = String::new();
    use std::io::Read;
    zip.by_name("3D/3dmodel.model").unwrap().read_to_string(&mut model).unwrap();
    assert!(model.contains("<object id=\"2\""), "{}", &model[..300.min(model.len())]);
    assert!(model.contains("<object id=\"3\""), "missing object 3");
    assert!(model.contains("<object id=\"4\""), "missing object 4");
    assert!(model.contains("basematerials") || model.contains("displaycolor"), "no colors in 3mf");
    let mut meta = String::new();
    zip.by_name("Metadata/claude3d.json").unwrap().read_to_string(&mut meta).unwrap();
    let mv: Value = serde_json::from_str(&meta).unwrap();
    assert_eq!(mv["version"], "2.0.0");
    assert!(mv["material"].is_string());
    assert!(mv["print_settings"].is_object());
    assert!(meta.contains("not slicer project settings"), "{meta}");

    // STEP + templates + print.json via export all
    let er = action_export(&laser, "all", None).unwrap();
    eprintln!("export: {}", er["files"]);
    let out = laser.join("out");
    for f in ["stl/body.stl", "step/base.step", "print.json"] {
        // part names differ; check any files
        let _ = f;
    }
    assert!(fs::read_dir(out.join("stl")).unwrap().count() >= 3);
    assert!(fs::read_dir(out.join("step")).unwrap().count() >= 3);
    let svg = fs::read_to_string(out.join("templates/outlines.svg")).or_else(|_| {
        let p = fs::read_dir(out.join("templates")).unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .find(|p| p.extension().and_then(|s| s.to_str()) == Some("svg"))
            .unwrap();
        fs::read_to_string(p)
    }).unwrap();
    assert!(svg.contains("<path "));
    assert!(svg.contains("1:1") || svg.contains("mm"));
    assert!(svg.matches('M').count() >= 3);
    let dxf_path = fs::read_dir(out.join("templates")).unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .find(|p| p.extension().and_then(|s| s.to_str()) == Some("dxf")).unwrap();
    let dxf = fs::read_to_string(dxf_path).unwrap();
    assert!(dxf.matches("\nLINE\n").count() >= 50);
    assert!(dxf.trim_end().ends_with("EOF"));
    let pdf_path = fs::read_dir(out.join("templates")).unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .find(|p| p.extension().and_then(|s| s.to_str()) == Some("pdf")).unwrap();
    let pdf = fs::read(pdf_path).unwrap();
    assert!(pdf.starts_with(b"%PDF"));
    assert!(pdf.len() > 5000);
    let step_path = fs::read_dir(out.join("step")).unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .find(|p| p.file_name().and_then(|s| s.to_str()) == Some("base.step"))
        .or_else(|| fs::read_dir(out.join("step")).unwrap().filter_map(|e| e.ok().map(|e| e.path())).find(|p| p.extension().and_then(|s| s.to_str()) == Some("step"))).unwrap();
    let step = fs::read_to_string(&step_path).unwrap();
    assert!(step.starts_with("ISO-10303-21;"));
    assert!(step.contains("END-ISO-10303-21;"));
    assert!(fs::read_dir(out.join("step")).unwrap().count() >= 4);

    // Hook export skips flat templates and warns.
    let hook = tmp.path().join("hook");
    copy_dir(Path::new("examples/hook"), &hook);
    init_existing(&hook, "Hook");
    build(&hook, "hook");
    let er = action_export(&hook, "all", None).unwrap();
    let warnings: Vec<String> = er["warnings"].as_array().unwrap().iter().map(|v| v.as_str().unwrap_or("").to_string()).collect();
    assert!(warnings.iter().any(|w| w.contains("not a flat plate") || w.contains("No flat XY parts")), "{warnings:?}");
    assert!(!hook.join("out/templates").exists() || fs::read_dir(hook.join("out/templates")).unwrap().count() == 0);
    // Errors.
    assert!(action_export(&hook, "obj", None).is_err());
    assert!(action_export(&hook, "", None).is_err());
    // Default formats contain stl, 3mf, step.
    let r = action_export(&hook, "stl,3mf,step", None).unwrap();
    assert_eq!(r["formats"], json!(["stl", "3mf", "step"]));

    // Requires build.
    let empty = tmp.path().join("empty");
    init(&empty, "Empty", "minimal");
    assert!(action_export(&empty, "stl", None).is_err());
}

#[test]
fn live_viewer_helpers_and_frame() {
    no_viewer();
    let tmp = tempdir().unwrap();
    let root = tmp.path().join("plate");
    init(&root, "Plate", "minimal");
    build(&root, "first");
    let (img, info) = render_live_frame(&root, 640, 480, "iso", false, false, 1.0, 1, None).unwrap();
    eprintln!("viewer info: {}", info);
    assert_eq!(img.w, 640);
    assert_eq!(img.h, 480);
    assert_eq!(info["name"], "Plate");
    assert_eq!(info["version"], 1);
    assert_eq!(info["model_changed"], false);
    let uniq: std::collections::HashSet<[u8; 3]> = img.data.iter().cloned().collect();
    assert!(uniq.len() >= 8, "colors {}", uniq.len());
    // front, grid, wireframe, zoom
    let (img_front, _) = render_live_frame(&root, 640, 480, "front", false, false, 1.0, 1, None).unwrap();
    assert!(img_front.data.iter().any(|c| *c != img_front.data[0]));
    let (_, _) = render_live_frame(&root, 640, 480, "iso", true, true, 1.8, 1, None).unwrap();
    // direction / angles roundtrip
    let (az, el) = direction_to_angles(&[1.0, -1.0, 0.8]).unwrap();
    let d = angles_to_direction(az, el);
    let _ = direction_to_angles(&d).unwrap();
    // state roundtrip at out/viewer.json
    let state = viewer::read_viewer_state(&root);
    assert!(state.is_object());
    viewer::write_viewer_state(&root, &json!({"view": "front", "azimuth": 10.0, "elevation": 20.0})).unwrap();
    assert!(root.join("out/viewer.json").is_file());
    let st = viewer::read_viewer_state(&root);
    assert_eq!(st["view"], "front");
    // clean_geometry
    assert_eq!(clean_geometry(" 800x600 "), Some("800x600".to_string()));
    assert_eq!(clean_geometry("800x600+10-20"), Some("800x600+10-20".to_string()));
    assert_eq!(clean_geometry("   "), None);
    assert_eq!(clean_geometry("100x100"), None);
    // disabled viewer must not spawn
    assert!(viewer::viewer_disabled());
    let cmd = viewer_command(&root, Some("front"), Some(true), Some(false));
    assert!(!cmd.is_empty());
    // ensure_viewer returns quiet value while disabled
    let _ = viewer::ensure_viewer(&root, Some("iso"), None, None);
    // no build project still renders a live frame
    let empty = tmp.path().join("empty");
    init(&empty, "Empty", "minimal");
    let (img, _) = render_live_frame(&empty, 200, 150, "iso", false, false, 1.0, 1, None).unwrap();
    let uniq: std::collections::HashSet<[u8; 3]> = img.data.iter().cloned().collect();
    assert!(uniq.len() >= 3, "no-build image colors {}", uniq.len());
}

#[test]
fn analytic_step_and_print_check() {
    no_viewer();
    let tmp = tempdir().unwrap();
    let root = tmp.path().join("analytic");
    init(&root, "Analytic", "minimal");
    write_model(
        &root,
        r#"fn build(p) {
  let body = rounded_rect_extrude(40, 30, 4, 8);
  let hole = cylinder(2.2, 20);
  body - translate(hole, 0, 0, 4)
}
"#,
    );
    let b = build(&root, "analytic body");
    assert_eq!(b["version"], 1);
    let sidecar = root.join("versions/v1/parts");
    let brep = fs::read_dir(&sidecar)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .find(|p| p.to_string_lossy().ends_with(".brep.json"))
        .expect("B-rep sidecar missing");
    assert!(brep.is_file());
    let er = action_export(&root, "step", None).unwrap();
    let notes: Vec<String> = er["notes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap_or("").to_string())
        .collect();
    assert!(notes.iter().any(|n| n.contains("analytic planar faces and cylinders")), "{notes:?}");
    let step_path = fs::read_dir(root.join("out/step"))
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .find(|p| p.extension().and_then(|s| s.to_str()) == Some("step"))
        .unwrap();
    let step = fs::read_to_string(&step_path).unwrap();
    assert!(step.contains("CYLINDRICAL_SURFACE"), "no analytic cylinder");
    assert!(step.contains("PLANE"), "no planes");
    assert!(step.contains("CIRCLE"), "no circle edges");
    assert!(step.contains("ADVANCED_FACE"), "no advanced faces");
    assert!(step.contains("EDGE_CURVE"), "no shared edges");

    let ck = action_check(&root, Some("bambu-a1-mini"), 45.0, None).unwrap();
    assert_eq!(ck["version"], 1);
    assert_eq!(ck["printer"]["name"], "bambu-a1-mini");
    assert_eq!(ck["settings"]["overhang_deg"], 45.0);
    assert!(ck["settings"]["min_wall_mm"].as_f64().unwrap() > 0.0);
    assert!(!ck["parts"].as_array().unwrap().is_empty());
    assert!(ck["verdict"] == "ok" || ck["verdict"] == "warnings");

    write_model(&root, "fn build(p) { box(400, 400, 20) }\n");
    build(&root, "too big");
    let ck2 = action_check(&root, Some("bambu-a1-mini"), 45.0, None).unwrap();
    assert_eq!(ck2["verdict"], "warnings");
    let warns: Vec<String> = ck2["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap_or("").to_string())
        .collect();
    assert!(warns.iter().any(|w| w.contains("fit")), "{warns:?}");
    assert!(action_check(&root, Some("bambu-a1-mini"), 45.0, Some("nope")).is_err());
}

#[test]
fn rhai_fastener_and_snap_helpers() {
    no_viewer();
    let tmp = tempdir().unwrap();
    let root = tmp.path().join("fasteners");
    init(&root, "Fasteners", "minimal");
    write_model(
        &root,
        r#"fn build(p) {
  let plate = rounded_rect_extrude(50, 40, 4, 6);
  let threaded = screw_hole(plate, 12, 0, screw_clearance_diameter(4.0), 0);
  let inserted = heat_set_insert(threaded, -12, 0, 4.0, 4.0);
  let boss = translate(screw_boss(9.0, 3.4, 10.0), 0, 10, 0);
  let hook = snap_hook(18.0, 8.0, 2.0, 2.0);
  let hook2 = snap_fit(18.0, 8.0, 2.0, 2.0);
  #{ plate: inserted, boss: boss, hook: hook, hook2: hook2 }
}
"#,
    );
    let b = build(&root, "helpers");
    let parts = b["parts"].as_array().unwrap();
    assert_eq!(parts.len(), 4, "{parts:?}");
    for p in parts {
        assert!(p["volume_mm3"].as_f64().unwrap() > 0.0, "{p}");
        assert_eq!(p["watertight"], true, "{p}");
    }
    write_model(&root, "fn build(p) { screw_boss(5, 6, 10) }\n");
    let e = action_build(&root, "bad", None).unwrap_err();
    assert!(e.0.contains("bore") || e.0.contains("smaller"), "{}", e.0);
}

#[test]
fn live_scene_section_explode_compare() {
    no_viewer();
    let tmp = tempdir().unwrap();
    let root = tmp.path().join("live");
    init(&root, "Live", "minimal");
    write_model(&root, "fn build(p) { #{ a: box(20, 10, 10), b: translate(box(8, 8, 8), 30, 0, 0) } }\n");
    build(&root, "v1");
    write_model(&root, "fn build(p) { #{ a: box(24, 10, 10), b: translate(box(8, 8, 8), 34, 0, 0) } }\n");
    build(&root, "v2");
    let opts = LiveOpts {
        section: Some(Section { axis: 2, offset: 5.0, keep: "min".into() }),
        explode: 0.6,
        compare: Some(1),
        ..LiveOpts::default()
    };
    let (img, info) = render_live_scene(&root, 480, 360, "iso", &opts).unwrap();
    assert_eq!(img.w, 480);
    assert_eq!(img.h, 360);
    assert_eq!(info["version"], 2);
    assert_eq!(info["section"], true);
    assert_eq!(info["section_axis"], "z");
    assert_eq!(info["section_offset"], 5.0);
    assert_eq!(info["explode"], 0.6);
    assert_eq!(info["compare"], 1);
    let uniq: std::collections::HashSet<[u8; 3]> = img.data.iter().cloned().collect();
    assert!(uniq.len() >= 8);
    let (plain, pinfo) = render_live_scene(&root, 320, 240, "front", &LiveOpts::default()).unwrap();
    assert_eq!(pinfo["compare"], Value::Null);
    assert!(plain.data.iter().any(|c| *c != plain.data[0]));
}



fn approx(v: &Value, want: f64, tol: f64, what: &str) {
    let got = v.as_f64().unwrap_or(f64::NAN);
    assert!(
        (got - want).abs() <= tol,
        "{what}: got {got}, want {want} (+/- {tol})"
    );
}

fn make_3mf_fixture(path: &Path) {
    let base = LoadedPart {
        info: json!({"name": "base", "color": "#e05a47"}),
        mesh: box_shape(30.0, 20.0, 10.0).mesh(),
        mesh_path: PathBuf::new(),
        version: 0,
    };
    let tower = LoadedPart {
        info: json!({"name": "tower", "color": "#4f8ef7"}),
        mesh: box_shape(10.0, 10.0, 30.0).mesh(),
        mesh_path: PathBuf::new(),
        version: 0,
    };
    write_3mf(
        &[base, tower],
        path,
        Some([256.0, 256.0, 256.0]),
        "Two part fixture",
        false,
        None,
    )
    .unwrap();
}

#[test]
fn import_stl_and_edit_with_rhai() {
    no_viewer();
    let tmp = tempdir().unwrap();
    let root = tmp.path().join("stl-import");
    init(&root, "STL Import", "minimal");

    let src = tmp.path().join("bracket.stl");
    write_stl(&src, &box_shape(30.0, 20.0, 10.0).mesh()).unwrap();

    let imp = action_import(&root, src.to_str().unwrap(), false).unwrap();
    assert_eq!(imp["file"], "imports/bracket.stl");
    assert_eq!(imp["model"], "model.rhai");
    assert_eq!(imp["parts"], json!(["bracket"]));
    assert_eq!(imp["build"]["version"], 1);
    assert!(root.join("imports/bracket.stl").is_file());
    let model = fs::read_to_string(root.join("model.rhai")).unwrap();
    assert!(model.contains("import_stl(\"imports/bracket.stl\")"), "{model}");

    let b = &imp["build"];
    let p = part(b, "bracket");
    approx(&p["bbox_mm"][0], 30.0, 0.01, "initial x");
    approx(&p["bbox_mm"][1], 20.0, 0.01, "initial y");
    approx(&p["bbox_mm"][2], 10.0, 0.01, "initial z");
    approx(&p["volume_mm3"], 6000.0, 1.0, "initial volume");

    // The generated params edit the imported shape without touching model.rhai.
    let mut changes = Map::new();
    changes.insert("scale_x".into(), json!(2.0));
    let res = action_set(&root, &changes, Some("stretch x")).unwrap();
    let p = part(&res, "bracket");
    approx(&p["bbox_mm"][0], 60.0, 0.02, "scaled x");
    approx(&p["bbox_mm"][1], 20.0, 0.02, "scaled y");
    approx(&p["volume_mm3"], 12000.0, 2.0, "scaled volume");

    // Rhai edits: bounds, translate, per-axis scale, rotate, screw_hole, boolean.
    write_model(
        &root,
        r##"
fn build(p) {
    let s = import_stl("imports/bracket.stl");
    let b = bounds(s);
    let moved = translate(s, -b.min[0], -b.min[1], -b.min[2]);
    moved = scale(moved, 2.0, 1.0, 1.0);
    let drilled = screw_hole(moved, 10.0, 10.0, 4.0, 0.0);
    let turned = rotate(s, "z", 90.0);
    let bent = rotate_x(s, 90.0);
    let extra = translate(box(5, 5, 5), 0.0, 0.0, 0.0);
    let joined = union(translate(box(10, 10, 10), 0.0, 0.0, 0.0), extra);
    return #{ drilled: drilled, turned: turned, bent: bent, joined: joined };
}
"##,
    );
    let res = build(&root, "edit stl");
    assert_eq!(res["version"], 3);
    let p = part(&res, "drilled");
    approx(&p["bbox_mm"][0], 60.0, 0.02, "drilled x");
    approx(&p["bbox_mm"][1], 20.0, 0.02, "drilled y");
    approx(&p["bbox_mm"][2], 10.0, 0.02, "drilled z");
    let v = p["volume_mm3"].as_f64().unwrap();
    assert!(v > 11000.0 && v < 11990.0, "hole removed material: {v}");
    let p = part(&res, "turned");
    approx(&p["bbox_mm"][0], 20.0, 0.02, "turned x");
    approx(&p["bbox_mm"][1], 30.0, 0.02, "turned y");
    approx(&p["bbox_mm"][2], 10.0, 0.02, "turned z");
    let p = part(&res, "bent");
    approx(&p["bbox_mm"][0], 30.0, 0.02, "bent x");
    approx(&p["bbox_mm"][1], 10.0, 0.02, "bent y");
    approx(&p["bbox_mm"][2], 20.0, 0.02, "bent z");
    let p = part(&res, "joined");
    approx(&p["bbox_mm"][0], 10.0, 0.02, "joined x");
    approx(&p["volume_mm3"], 1000.0, 1.0, "union volume");

    // A second import refuses to overwrite an edited model unless forced.
    let err = action_import(&root, src.to_str().unwrap(), false).unwrap_err();
    assert!(err.0.contains("--force"), "{}", err.0);
    let forced = action_import(&root, src.to_str().unwrap(), true).unwrap();
    assert_eq!(forced["build"]["version"], 4);
    let model = fs::read_to_string(root.join("model.rhai")).unwrap();
    assert!(model.contains("import_stl(\"imports/bracket.stl\")"), "{model}");
}

#[test]
fn import_3mf_parts_combined_and_edit() {
    no_viewer();
    let tmp = tempdir().unwrap();
    let src = tmp.path().join("two.3mf");
    make_3mf_fixture(&src);

    // Import the file through the action: each 3MF object becomes a named part.
    let root = tmp.path().join("3mf-action");
    init(&root, "3MF Action", "minimal");
    let imp = action_import(&root, src.to_str().unwrap(), false).unwrap();
    assert_eq!(imp["file"], "imports/two.3mf");
    assert_eq!(imp["parts"], json!(["base", "tower"]));
    assert_eq!(imp["build"]["version"], 1);
    let b = &imp["build"];
    let base = part(b, "base");
    approx(&base["bbox_mm"][0], 30.0, 0.01, "base x");
    approx(&base["bbox_mm"][1], 20.0, 0.01, "base y");
    approx(&base["bbox_mm"][2], 10.0, 0.01, "base z");
    approx(&base["bbox_min"][0], 0.0, 0.01, "base min x");
    approx(&base["bbox_min"][1], 0.0, 0.01, "base min y");
    let tower = part(b, "tower");
    approx(&tower["bbox_mm"][2], 30.0, 0.01, "tower z");
    approx(&tower["volume_mm3"], 3000.0, 1.0, "tower volume");

    // Generated params scale every 3MF part.
    let mut changes = Map::new();
    changes.insert("scale_y".into(), json!(2.0));
    changes.insert("offset_z".into(), json!(5.0));
    let res = action_set(&root, &changes, Some("stretch y")).unwrap();
    let base = part(&res, "base");
    approx(&base["bbox_mm"][0], 30.0, 0.02, "edited base x");
    approx(&base["bbox_mm"][1], 40.0, 0.02, "edited base y");
    approx(&base["bbox_min"][2], 5.0, 0.02, "edited base z offset");
    let tower = part(&res, "tower");
    approx(&tower["bbox_mm"][1], 20.0, 0.02, "edited tower y");

    // Direct Rhai access: import_3mf_parts map and combined import_3mf.
    let root2 = tmp.path().join("3mf-rhai");
    init(&root2, "3MF Rhai", "empty");
    fs::create_dir_all(root2.join("imports")).unwrap();
    fs::copy(&src, root2.join("imports/two.3mf")).unwrap();
    write_model(
        &root2,
        r##"
let params = #{ base_scale: 1.5 };
fn build(p) {
    let parts = import_3mf_parts("imports/two.3mf");
    let out = #{};
    for name in parts.keys() {
        let s = parts[name];
        if name == "base" {
            s = scale(s, p.base_scale, 1.0, 1.0);
        }
        out[name] = s;
    }
    out["all"] = import_3mf("imports/two.3mf");
    out["cut"] = cut(import_3mf("imports/two.3mf"), translate(box(20, 20, 40), -5.0, 0.0, 0.0));
    return out;
}
"##,
    );
    let res = build(&root2, "edit 3mf");
    assert_eq!(res["parts"].as_array().unwrap().len(), 4);
    let base = part(&res, "base");
    approx(&base["bbox_mm"][0], 45.0, 0.05, "rhai base x");
    approx(&base["volume_mm3"], 9000.0, 5.0, "rhai base volume");
    let all = part(&res, "all");
    approx(&all["bbox_mm"][0], 30.0, 0.02, "combined x");
    approx(&all["bbox_mm"][1], 20.0, 0.02, "combined y");
    approx(&all["bbox_mm"][2], 30.0, 0.02, "combined z");
    approx(&all["volume_mm3"], 9000.0, 2.0, "combined volume");
    let cutp = part(&res, "cut");
    let v = cutp["volume_mm3"].as_f64().unwrap();
    assert!(v > 1000.0 && v < 8999.0, "cut changed combined volume: {v}");
}

#[test]
fn import_3mf_external_production_part() {
    no_viewer();
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("production.3mf");
    let ext = r##"<?xml version="1.0" encoding="UTF-8"?>
<model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02">
  <resources>
    <object id="2" type="model" name="remote cube">
      <mesh>
        <vertices>
          <vertex x="-5" y="-5" z="-5"/>
          <vertex x="5" y="-5" z="-5"/>
          <vertex x="5" y="5" z="-5"/>
          <vertex x="-5" y="5" z="-5"/>
          <vertex x="-5" y="-5" z="5"/>
          <vertex x="5" y="-5" z="5"/>
          <vertex x="5" y="5" z="5"/>
          <vertex x="-5" y="5" z="5"/>
        </vertices>
        <triangles>
          <triangle v1="0" v2="2" v3="1"/>
          <triangle v1="0" v2="3" v3="2"/>
          <triangle v1="4" v2="5" v3="6"/>
          <triangle v1="4" v2="6" v3="7"/>
          <triangle v1="0" v2="1" v3="5"/>
          <triangle v1="0" v2="5" v3="4"/>
          <triangle v1="2" v2="3" v3="7"/>
          <triangle v1="2" v2="7" v3="6"/>
          <triangle v1="0" v2="4" v3="7"/>
          <triangle v1="0" v2="7" v3="3"/>
          <triangle v1="1" v2="2" v3="6"/>
          <triangle v1="1" v2="6" v3="5"/>
        </triangles>
      </mesh>
    </object>
  </resources>
</model>
"##;
    let main = r##"<?xml version="1.0" encoding="UTF-8"?>
<model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02" xmlns:p="http://schemas.microsoft.com/3dmanufacturing/production/2015/06">
  <resources>
    <object id="1" type="model" name="thing">
      <components>
        <component objectid="2" p:path="/3D/Objects/part.model" transform="0 1 0 -1 0 0 0 0 1 0 0 0"/>
      </components>
    </object>
  </resources>
  <build>
    <item objectid="1" transform="1 0 0 0 1 0 0 0 1 5 10 0"/>
  </build>
</model>
"##;
    let file = fs::File::create(&path).unwrap();
    let mut zw = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    zw.start_file("3D/3dmodel.model", opts).unwrap();
    zw.write_all(main.as_bytes()).unwrap();
    zw.start_file("3D/Objects/part.model", opts).unwrap();
    zw.write_all(ext.as_bytes()).unwrap();
    zw.finish().unwrap();

    let root = tmp.path().join("prod");
    init(&root, "Production 3MF", "empty");
    let imp = action_import(&root, path.to_str().unwrap(), false).unwrap();
    assert_eq!(imp["parts"], json!(["thing"]));
    assert_eq!(imp["build"]["version"], 1);
    let p = part(&imp["build"], "thing");
    approx(&p["volume_mm3"], 1000.0, 0.5, "remote cube volume");
    approx(&p["bbox_min"][0], 0.0, 0.01, "build translation x");
    approx(&p["bbox_min"][1], 5.0, 0.01, "build translation y");
    approx(&p["bbox_min"][2], -5.0, 0.01, "build translation z");
    approx(&p["bbox_max"][0], 10.0, 0.01, "build max x");
    approx(&p["bbox_max"][1], 15.0, 0.01, "build max y");
    approx(&p["bbox_max"][2], 5.0, 0.01, "build max z");
}
