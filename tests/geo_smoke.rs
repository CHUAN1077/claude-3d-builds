use claude3d::mesh::*;

fn report(name: &str, m: &Mesh) {
    let (mn, mx) = m.bounds();
    eprintln!(
        "{name}: vol {:.2} area {:.2} wt {} valid {} solids {} faces {} verts {} bbox {:?}..{:?}",
        m.volume(), m.area(), m.watertight(), m.is_valid(), m.solids(), m.faces.len(), m.verts.len(), mn, mx
    );
}

#[test]
fn smoke_primitives_and_csg() {
    let b = box_shape(10.0, 20.0, 30.0).mesh();
    report("box", &b);
    assert!(b.is_valid(), "box valid");
    assert!((b.volume() - 6000.0).abs() < 0.01);
    assert_eq!(b.solids(), 1);

    let c = cylinder_shape(5.0, 10.0).mesh();
    report("cyl", &c);
    assert!(c.is_valid(), "cyl valid");
    let exp = std::f64::consts::PI * 25.0 * 10.0;
    assert!((c.volume() - exp).abs() / exp < 0.01, "cyl vol {}", c.volume());

    let s = sphere_shape(10.0).mesh();
    report("sphere", &s);
    assert!(s.is_valid(), "sphere valid");
    let exps = 4.0 / 3.0 * std::f64::consts::PI * 1000.0;
    assert!((s.volume() - exps).abs() / exps < 0.02, "sphere vol {}", s.volume());

    let r = rounded_rect_extrude_shape(60.0, 40.0, 8.0, 10.0).mesh();
    report("rounded", &r);
    assert!(r.is_valid(), "rounded valid");

    let cut = rounded_rect_extrude_shape(60.0, 40.0, 8.0, 10.0)
        .subtract(&cylinder_shape(4.0, 12.0).translate(V3::new(0.0, 0.0, 5.0)));
    let pm = cut.mesh();
    report("plate", &pm);
    {
        use std::collections::HashMap;
        let mut edges: HashMap<(usize, usize), usize> = HashMap::new();
        let mut dir: HashMap<(usize, usize), usize> = HashMap::new();
        for f in &pm.faces {
            for k in 0..3 {
                let a = f[k]; let b = f[(k + 1) % 3];
                *edges.entry(if a < b { (a, b) } else { (b, a) }).or_insert(0) += 1;
                *dir.entry((a, b)).or_insert(0) += 1;
            }
        }
        let mut hist: HashMap<usize, usize> = HashMap::new();
        for &c in edges.values() { *hist.entry(c).or_insert(0) += 1; }
        eprintln!("plate edge hist {:?} dir_bad {}", hist, dir.values().filter(|&&c| c != 1).count());
        let mut shown = 0;
        for (&(a, b), &c) in &edges {
            if c != 2 && shown < 8 {
                let va = pm.verts[a]; let vb = pm.verts[b];
                let ab = vb - va; let len2 = ab.dot(ab);
                let mut best: (f64, usize, f64) = (f64::INFINITY, 0, 0.0);
                for (vi, vp) in pm.verts.iter().enumerate() {
                    if vi == a || vi == b { continue; }
                    let t = (*vp - va).dot(ab) / len2;
                    if t > 1e-6 && t < 1.0 - 1e-6 {
                        let proj = va + ab * t;
                        let d = (*vp - proj).length();
                        if d < best.0 { best = (d, vi, t); }
                    }
                }
                eprintln!("  edge {}x {:?} - {:?} nearest_on_seg {:.3e} at t={:.3} idx {}", c, va, vb, best.0, best.2, best.1);
                shown += 1;
            }
        }
    }
    assert!(pm.is_valid(), "plate valid");
    assert!((pm.volume() - 22948.0).abs() / 22948.0 < 0.02);

    // Hook
    let t = 6.0;
    let w = 60.0;
    let zb = -(28.0 + 45.0);
    let top = box_shape(61.0, w, t).translate(V3::new(24.5, 0.0, 3.0));
    let front = box_shape(t, w, 79.0).translate(V3::new(-3.0, 0.0, -33.5));
    let arm = box_shape(55.0, w, t).translate(V3::new(-27.5, 0.0, zb + t / 2.0));
    let lip = box_shape(12.0, w, 24.0).translate(V3::new(-55.0, 0.0, zb + 12.0));
    let hook = top.union(&front).union(&arm).union(&lip);
    let hm = hook.mesh();
    report("hook", &hm);
    assert!(hm.is_valid(), "hook valid");
    assert!((hm.volume() - 81000.0).abs() / 81000.0 < 0.01);
    assert_eq!(hm.solids(), 1);
    let (mn, mx) = hm.bounds();
    assert!((mx.x - mn.x - 116.0).abs() < 0.01);
    assert!((mx.y - mn.y - 60.0).abs() < 0.01);
    assert!((mx.z - mn.z - 79.0).abs() < 0.01);
}
