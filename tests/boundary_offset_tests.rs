use std::f32::consts::PI as PI32;

use jagua_rs::entities::PItemKey;
use jagua_rs::geometry::DTransformation;
use jagua_rs::io::import::{Importer, ext_to_int_transformation};
use jagua_rs::probs::spp::entities::{SPPlacement, SPProblem};
use jagua_rs::probs::spp::io::import_instance;

use nestforge::checker::{CheckerConfig, verify_solution};
use nestforge::export::{build_solution_output, extract_poses_from_jagua_solution, format_solution_json};
use nestforge::model::{PieceSpec, ProblemInput, SolutionOutput};
use nestforge::preprocess::{PreprocessedProblem, default_cde_config};

fn synthetic_boundary_problem() -> ProblemInput {
    ProblemInput {
        l: 6000.0,
        w: 1500.0,
        pieces: vec![
            PieceSpec {
                id: "R".to_string(),
                quantity: 2,
                vertices: Some(vec![
                    [0.0, 0.0],
                    [60.0, 0.0],
                    [60.0, 80.0],
                    [0.0, 80.0],
                ]),
                radius: None,
            },
            PieceSpec {
                id: "L".to_string(),
                quantity: 1,
                vertices: Some(vec![
                    [0.0, 0.0],
                    [160.0, 0.0],
                    [160.0, 40.0],
                    [40.0, 40.0],
                    [40.0, 140.0],
                    [0.0, 140.0],
                ]),
                radius: None,
            },
            PieceSpec {
                id: "T".to_string(),
                quantity: 2,
                // 20-degree acute tip at (0, 0)
                vertices: Some(vec![[0.0, 0.0], [120.0, 0.0], [120.0, 43.676424]]),
                radius: None,
            },
            PieceSpec {
                id: "C".to_string(),
                quantity: 2,
                vertices: None,
                radius: Some(50.0),
            },
        ],
    }
}

fn try_place_ext(
    prob: &mut SPProblem,
    item_idx: usize,
    theta: f32,
    tx: f32,
    ty: f32,
) -> Option<PItemKey> {
    let pre_t = prob.instance().item(item_idx).shape_orig().pre_transform;
    let d_transf = ext_to_int_transformation(&DTransformation::new(theta, (tx, ty)), &pre_t);
    let pk = prob.place_item(SPPlacement { item_idx, d_transf });
    if prob.layout().is_collision_free() {
        Some(pk)
    } else {
        prob.remove_item(pk);
        None
    }
}

/// Binary-searches from known-feasible `(ok_x, ok_y)` toward `(bad_x, bad_y)` to push
/// an item right up against the `jagua-rs` collision boundary (< 0.0001 mm slack).
fn place_tightest_along_line(
    prob: &mut SPProblem,
    item_idx: usize,
    theta: f32,
    ok: (f32, f32),
    target: (f32, f32),
) -> (f32, f32) {
    assert!(
        try_place_ext(prob, item_idx, theta, ok.0, ok.1)
            .map(|pk| prob.remove_item(pk))
            .is_some(),
        "starting position ({}, {}) for item {item_idx} must be collision-free",
        ok.0,
        ok.1
    );
    let mut lo = 0.0_f32; // feasible
    let mut hi = 1.0_f32; // push toward target
    for _ in 0..24 {
        let mid = 0.5 * (lo + hi);
        let x = ok.0 + mid * (target.0 - ok.0);
        let y = ok.1 + mid * (target.1 - ok.1);
        if let Some(pk) = try_place_ext(prob, item_idx, theta, x, y) {
            prob.remove_item(pk);
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let best_x = ok.0 + lo * (target.0 - ok.0);
    let best_y = ok.1 + lo * (target.1 - ok.1);
    try_place_ext(prob, item_idx, theta, best_x, best_y)
        .expect("best binary-search position must succeed");
    (best_x, best_y)
}

fn pack_and_verify_boundaries(pre: &PreprocessedProblem, mut prob: SPProblem, shift: (f64, f64), label: &str) {
    // 1. R[0] pushed flush to bottom-left corner (x=0, y=0)
    let (_, ry0) = place_tightest_along_line(&mut prob, 0, 0.0, (200.0, 200.0), (200.0, -5.0));
    prob.remove_item(prob.layout().placed_items().keys().last().unwrap());
    let (rx0, _) = place_tightest_along_line(&mut prob, 0, 0.0, (200.0, ry0), (-5.0, ry0));

    // 2. R[1] pushed flush to top-right corner (x=6000, y=1500)
    let (_, ry1) = place_tightest_along_line(&mut prob, 0, 0.0, (5500.0, 1300.0), (5500.0, 1480.0));
    prob.remove_item(prob.layout().placed_items().keys().last().unwrap());
    let _ = place_tightest_along_line(&mut prob, 0, 0.0, (5500.0, ry1), (6005.0, ry1));

    // 3. L[0] pushed left against R[0] at bottom edge (polygon-polygon gap)
    let _ = place_tightest_along_line(&mut prob, 1, 0.0, (300.0, ry0), (rx0, ry0));

    // 4. C[0] pushed flush to top-left corner (x=0, y=1500)
    let (_, cy0) = place_tightest_along_line(&mut prob, 3, 0.0, (200.0, 1200.0), (200.0, 1480.0));
    prob.remove_item(prob.layout().placed_items().keys().last().unwrap());
    let (cx0, _) = place_tightest_along_line(&mut prob, 3, 0.0, (200.0, cy0), (-5.0, cy0));

    // 5. C[1] pushed left against C[0] (circle-circle gap)
    let (cx1, _) = place_tightest_along_line(&mut prob, 3, 0.0, (cx0 + 250.0, cy0), (cx0, cy0));

    // 6. T[0] (20-deg acute tip) pushed left against C[1] (polygon-circle gap)
    let (tx0, _) = place_tightest_along_line(&mut prob, 2, 0.0, (cx1 + 250.0, cy0), (cx1, cy0));

    // 7. T[1] rotated 180 deg (acute tip pointing right) pushed right toward T[0]'s acute tip!
    let _ = place_tightest_along_line(&mut prob, 2, PI32, (tx0 + 350.0, cy0), (tx0, cy0));

    let j_sol = prob.save();
    let poses = extract_poses_from_jagua_solution(&j_sol, shift);
    let out = build_solution_output(pre, &poses).expect("build_solution_output");
    let json = format_solution_json(&out);
    let reparsed: SolutionOutput = serde_json::from_str(&json).expect("reparse JSON");

    let report = verify_solution(&pre.input, &reparsed, &CheckerConfig::solver_strict());
    assert!(
        report.valid,
        "{label} failed strict CheckerF64: {:?}",
        report.errors
    );
    assert_eq!(report.n_sets, 1, "{label}: expected 1 set");
    assert!(
        report.min_pairwise_gap >= 1.0001,
        "{label}: min_pairwise_gap {} < 1.0001",
        report.min_pairwise_gap
    );
    assert!(
        report.max_fit_err < 1e-8,
        "{label}: max_fit_err {} >= 1e-8",
        report.max_fit_err
    );
    assert!(
        report.min_edge_clearance >= 0.0 && report.min_edge_clearance < 0.02,
        "{label}: min_edge_clearance {} not in [0, 0.02)",
        report.min_edge_clearance
    );

    // Explicitly assert all 4 fabric edges are reached within 0.02 mm
    let mut x_min = f64::INFINITY;
    let mut x_max = f64::NEG_INFINITY;
    let mut y_min = f64::INFINITY;
    let mut y_max = f64::NEG_INFINITY;
    for pl in &reparsed.placements {
        if let Some(verts) = &pl.vertices {
            for &[x, y] in verts {
                x_min = x_min.min(x);
                x_max = x_max.max(x);
                y_min = y_min.min(y);
                y_max = y_max.max(y);
            }
        }
        if let Some([cx, cy]) = pl.center {
            let r = 50.0;
            x_min = x_min.min(cx - r);
            x_max = x_max.max(cx + r);
            y_min = y_min.min(cy - r);
            y_max = y_max.max(cy + r);
        }
    }
    assert!(x_min < 0.02, "{label}: x_min={x_min} did not reach x=0");
    assert!(y_min < 0.02, "{label}: y_min={y_min} did not reach y=0");
    assert!(
        pre.input.l - x_max < 0.02,
        "{label}: x_max={x_max} did not reach L={}",
        pre.input.l
    );
    assert!(
        pre.input.w - y_max < 0.02,
        "{label}: y_max={y_max} did not reach W={}",
        pre.input.w
    );
}

#[test]
fn test_case_a_nestforge_strip_offset_none_boundary_and_gap() {
    let input = synthetic_boundary_problem();
    let pre = PreprocessedProblem::new(input).unwrap();
    let instance = pre
        .build_jagua_instance_case_a(1, pre.l_target_case_a(), default_cde_config(), None, None)
        .unwrap();
    let prob = SPProblem::new(instance).unwrap();
    pack_and_verify_boundaries(&pre, prob, pre.shift_case_a(), "CaseA_exact");

    // Also verify with sparrow's poly_simpl_tolerance + narrow_concavity settings
    let instance_simpl = pre
        .build_jagua_instance_case_a(
            1,
            pre.l_target_case_a(),
            default_cde_config(),
            Some(0.001),
            Some((0.01, 0.01)),
        )
        .unwrap();
    let prob_simpl = SPProblem::new(instance_simpl).unwrap();
    pack_and_verify_boundaries(&pre, prob_simpl, pre.shift_case_a(), "CaseA_simplified");
}

#[test]
fn test_case_b_sparrow_import_instance_boundary_and_gap() {
    let input = synthetic_boundary_problem();
    let pre = PreprocessedProblem::new(input).unwrap();
    let ext_inst = pre.build_ext_sp_instance_case_b("case_b_test", 1);
    let importer = Importer::new(default_cde_config(), Some(0.001), Some((0.01, 0.01)))
        .with_min_item_separation(pre.boundary.sep_safe)
        .unwrap();
    let instance = import_instance(&importer, &ext_inst).unwrap();
    let mut prob = SPProblem::new(instance).unwrap();
    prob.change_strip_width(pre.l_target_case_b()).unwrap();
    pack_and_verify_boundaries(&pre, prob, pre.shift_case_b(), "CaseB_import_instance");
}
