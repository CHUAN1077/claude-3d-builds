use claude3d::project::*;
use std::path::PathBuf;
use tempfile::tempdir;

#[test]
fn builds_hook_minimal_and_stand() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().join("hook");
    let opts = InitOptions {
        name: "Desk hook".into(),
        material: "PLA".into(),
        printer: "bambu-a1-mini".into(),
        template: "hook".into(),
        template_explicit: true,
        ..Default::default()
    };
    init_project(&root, &opts).unwrap();
    let res = build_project(&root, "first", None, 0.05, 0.2).unwrap();
    eprintln!("hook res: {}", serde_json::to_string_pretty(&res).unwrap());
    assert_eq!(res["version"], 1);
    assert_eq!(res["parts"][0]["solids"], 1);
    assert_eq!(res["parts"][0]["is_valid"], true);
    assert_eq!(res["parts"][0]["watertight"], true);
    let vol = res["parts"][0]["volume_mm3"].as_f64().unwrap();
    assert!((vol - 81000.0).abs() / 81000.0 < 0.01, "vol {vol}");
    let mass = res["parts"][0]["mass_g"].as_f64().unwrap();
    assert!((mass - 100.44).abs() / 100.44 < 0.01, "mass {mass}");
    assert!(res["warnings"].as_array().unwrap().is_empty());

    let root2 = tmp.path().join("plate");
    let opts = InitOptions {
        name: "Plate".into(),
        template: "minimal".into(),
        template_explicit: true,
        material: "PLA".into(),
        ..Default::default()
    };
    init_project(&root2, &opts).unwrap();
    let res = build_project(&root2, "first", None, 0.05, 0.2).unwrap();
    let vol = res["parts"][0]["volume_mm3"].as_f64().unwrap();
    eprintln!("plate vol {vol} bbox {:?}", res["parts"][0]["bbox_mm"]);
    assert!((vol - 22948.0).abs() / 22948.0 < 0.02, "plate vol {vol}");
    assert_eq!(res["parts"][0]["watertight"], true);
    assert_eq!(res["parts"][0]["is_valid"], true);

    let root3 = tmp.path().join("stand");
    let opts = InitOptions {
        name: "Stand".into(),
        template: "stand".into(),
        template_explicit: true,
        material: "PETG".into(),
        printer: "prusa-mk4s".into(),
        ..Default::default()
    };
    init_project(&root3, &opts).unwrap();
    let res = build_project(&root3, "first", None, 0.05, 0.2).unwrap();
    let vol = res["parts"][0]["volume_mm3"].as_f64().unwrap();
    eprintln!("stand vol {vol} bbox {:?}", res["parts"][0]["bbox_mm"]);
    assert!((vol - 132900.0).abs() / 132900.0 < 0.03, "stand vol {vol}");
    assert_eq!(res["parts"][0]["solids"], 1);
    assert_eq!(res["parts"][0]["is_valid"], true);
    assert_eq!(res["parts"][0]["watertight"], true);

    // set params
    let mut changes = serde_json::Map::new();
    changes.insert("arm".into(), serde_json::json!(70.0));
    let res = set_params(&root, &changes, Some("longer arm")).unwrap();
    assert_eq!(res["version"], 2);
    assert_eq!(res["message"], "longer arm");
    let bbox = res["parts"][0]["bbox_mm"][0].as_f64().unwrap();
    assert!((bbox - 131.0).abs() < 0.2, "bbox {bbox}");
    let _ = PathBuf::new();
}
