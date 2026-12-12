use std::f64::consts::PI;
use std::path::Path;
use std::time::Duration;

use nestforge::checker::{CheckerConfig, verify_solution};
use nestforge::export::format_solution_json;
use nestforge::geometry::transform_point;
use nestforge::model::{PieceSpec, ProblemInput, SolutionOutput};
use nestforge::preprocess::{PreprocessedProblem, default_cde_config};
use nestforge::solver::constructive::{
    OrderStrategy, PieceOrientCache, RotationPolicy, VerticalBias, construct_blf_layout,
    export_and_verify_case_a, BlfObjective,
};
use nestforge::solver::gls::CollisionTracker;
use nestforge::solver::periodic::{build_periodic_tiles, build_warm_start_from_tile};
use nestforge::solver::rng::FastRng;
use nestforge::solver::{SolverConfig, solve};
use jagua_rs::geometry::DTransformation;
use jagua_rs::probs::spp::entities::{SPPlacement, SPProblem};

#[test]
fn test_synthetic_mixed_polygons_and_circles_strict_checker() {
    let input = ProblemInput {
        l: 6000.0,
        w: 1500.0,
        pieces: vec![
            PieceSpec {
                id: "R".to_string(),
                quantity: 2,
                vertices: Some(vec![
                    [0.0, 0.0],
                    [120.0, 0.0],
                    [120.0, 80.0],
                    [0.0, 80.0],
                ]),
                radius: None,
            },
            PieceSpec {
                id: "L".to_string(),
                quantity: 1,
                vertices: Some(vec![
                    [0.0, 0.0],
                    [200.0, 0.0],
                    [200.0, 45.0],
                    [45.0, 45.0],
                    [45.0, 160.0],
                    [0.0, 160.0],
                ]),
                radius: None,
            },
            PieceSpec {
                id: "T".to_string(),
                quantity: 1,
                vertices: Some(vec![[0.0, 0.0], [140.0, 0.0], [140.0, 50.0]]),
                radius: None,
            },
            PieceSpec {
                id: "C".to_string(),
                quantity: 2,
                vertices: None,
                radius: Some(50.0),
            },
        ],
    };

    let pre = PreprocessedProblem::new(input).unwrap();
    let res = solve(
        &pre,
        &SolverConfig {
            time_limit: Duration::from_secs(3),
            threads: 4,
            seed: 42,
            ..SolverConfig::default()
        },
    )
    .unwrap();

    assert!(res.report.valid, "errors: {:?}", res.report.errors);
    assert!(res.report.n_sets >= 1, "expected at least 1 set");

    let json = format_solution_json(&res.solution);
    let reparsed: SolutionOutput = serde_json::from_str(&json).unwrap();
    let strict = verify_solution(&pre.input, &reparsed, &CheckerConfig::solver_strict());
    assert!(strict.valid, "strict errors: {:?}", strict.errors);
    assert_eq!(strict.n_sets, res.report.n_sets);
    assert!(strict.max_fit_err < 1e-8);
    assert!(strict.min_pairwise_gap >= 1.0001);
}

#[test]
fn test_long_tilted_piece_gt_1500mm_axis4() {
    // 1800 x 120 rectangle rotated by 60 deg so its raw input AABB height (~1618 mm) exceeds W = 1500 mm.
    let raw = [
        [0.0, 0.0],
        [1800.0, 0.0],
        [1800.0, 120.0],
        [0.0, 120.0],
    ];
    let theta = 60.0 * PI / 180.0;
    let tilted: Vec<[f64; 2]> = raw
        .iter()
        .map(|&p| transform_point(p, theta, 0.0, 0.0))
        .collect();

    let input = ProblemInput {
        l: 6000.0,
        w: 1500.0,
        pieces: vec![PieceSpec {
            id: "LONG_BEAM".to_string(),
            quantity: 1,
            vertices: Some(tilted),
            radius: None,
        }],
    };

    let pre = PreprocessedProblem::new(input).unwrap();
    let res = solve(
        &pre,
        &SolverConfig {
            time_limit: Duration::from_secs(3),
            threads: 4,
            seed: 42,
            ..SolverConfig::default()
        },
    )
    .unwrap();

    assert!(res.report.valid, "errors: {:?}", res.report.errors);
    assert!(
        res.report.n_sets >= 1,
        "expected long tilted beam (>1500mm) to rotate horizontally and pack >= 1 set"
    );
}

#[test]
fn test_impossible_oversized_piece_returns_zero_valid() {
    let input = ProblemInput {
        l: 6000.0,
        w: 1500.0,
        pieces: vec![PieceSpec {
            id: "HUGE".to_string(),
            quantity: 1,
            vertices: Some(vec![
                [0.0, 0.0],
                [2000.0, 0.0],
                [2000.0, 2000.0],
                [0.0, 2000.0],
            ]),
            radius: None,
        }],
    };

    let pre = PreprocessedProblem::new(input).unwrap();
    let res = solve(
        &pre,
        &SolverConfig {
            time_limit: Duration::from_secs(2),
            threads: 2,
            seed: 42,
            ..SolverConfig::default()
        },
    )
    .unwrap();

    assert!(res.report.valid);
    assert_eq!(res.report.n_sets, 0);
}

#[test]
fn test_real_train_smoke_and_deadline_respect() {
    let dataset_dir = Path::new(r"d:\Project\Hackathon\dataset\train");
    for (fname, min_n) in [("set_000563.json", 4usize), ("set_000549.json", 8usize)] {
        let input = ProblemInput::from_file(&dataset_dir.join(fname)).unwrap();
        let pre = PreprocessedProblem::new(input).unwrap();
        let res = solve(
            &pre,
            &SolverConfig {
                time_limit: Duration::from_secs(4),
                threads: 4,
                seed: 42,
                ..SolverConfig::default()
            },
        )
        .unwrap();
        assert!(res.report.valid, "{fname} invalid: {:?}", res.report.errors);
        assert!(
            res.report.n_sets >= min_n,
            "{fname}: expected >= {min_n}, got {}",
            res.report.n_sets
        );
        assert!(
            res.elapsed.as_secs_f64() < 6.0,
            "{fname}: elapsed {:.2}s exceeded 6.0s",
            res.elapsed.as_secs_f64()
        );
    }
}

#[test]
fn test_periodic_tile_unroll_and_checker_strict() {
    let input = ProblemInput::from_file(Path::new(r"d:\Project\Hackathon\dataset\train\set_000339.json")).unwrap();
    let pre = PreprocessedProblem::new(input).unwrap();
    let cde_cfg = default_cde_config();
    let base_items = pre
        .build_jagua_items_case_a(cde_cfg, Some(0.001), Some((0.01, 0.01)))
        .unwrap();
    let inst1 = pre
        .build_jagua_instance_from_items(&base_items, 1, pre.l_target_case_a(), cde_cfg)
        .unwrap();
    let step90_cache = PieceOrientCache::build(&pre, &inst1, RotationPolicy::Step90);
    let axis4_cache = PieceOrientCache::build(&pre, &inst1, RotationPolicy::Axis4);

    let p_res = build_periodic_tiles(
        &pre,
        &base_items,
        &step90_cache,
        &axis4_cache,
        None,
        0,
        Duration::from_secs(3),
        4,
        42,
    )
    .unwrap();

    assert!(!p_res.tiles.is_empty(), "expected at least 1 periodic tile");
    let tile = &p_res.tiles[0];
    assert!(tile.period > 0.0 && tile.period_per_set > 0.0);

    let (tile_cache, tile_pol) = match tile.policy {
        RotationPolicy::Axis4 => (&axis4_cache, RotationPolicy::Axis4),
        _ => (&step90_cache, RotationPolicy::Step90),
    };

    let n_check = 20usize;
    let inst_check = pre
        .build_jagua_instance_from_items(&base_items, n_check, pre.l_target_case_a() * 1.4, cde_cfg)
        .unwrap();
    let ws = build_warm_start_from_tile(
        &pre,
        &inst_check,
        tile,
        n_check,
        tile_cache,
        tile_pol,
        OrderStrategy::ConvexHullAreaDesc,
        VerticalBias::BottomLeft,
    )
    .unwrap()
    .expect("warm start from periodic tile should succeed");

    let (out, rep) = export_and_verify_case_a(&pre, &ws.0, n_check)
        .unwrap()
        .unwrap_or_else(|| {
            panic!(
                "warm start failed CheckerF64: strip_w={:.3} (l_target={:.3}), tile=({:?}, k={}, p={:.2})",
                ws.1,
                pre.l_target_case_a(),
                tile.policy,
                tile.k_sets,
                tile.period
            )
        });
    assert!(rep.valid);
    assert_eq!(rep.n_sets, n_check);

    let strict = verify_solution(&pre.input, &out, &CheckerConfig::solver_strict());
    assert!(strict.valid, "strict errors: {:?}", strict.errors);
}

#[test]
fn test_collision_tracker_exact_zero_no_f32_drift() {
    let input = ProblemInput::from_file(Path::new(r"d:\Project\Hackathon\dataset\train\set_000294.json")).unwrap();
    let pre = PreprocessedProblem::new(input).unwrap();
    let cde_cfg = default_cde_config();
    let base_items = pre
        .build_jagua_items_case_a(cde_cfg, Some(0.001), Some((0.01, 0.01)))
        .unwrap();
    let inst = pre
        .build_jagua_instance_from_items(&base_items, 2, pre.l_target_case_a() * 1.5, cde_cfg)
        .unwrap();
    let step90_cache = PieceOrientCache::build(&pre, &inst, RotationPolicy::Step90);
    let (sol, _) = construct_blf_layout(
        &pre,
        &inst,
        &step90_cache,
        OrderStrategy::ConvexHullAreaDesc,
        VerticalBias::BottomLeft,
        BlfObjective::MinXMax,
        None,
    )
    .unwrap()
    .unwrap();

    let mut prob = SPProblem::new(inst.clone()).unwrap();
    prob.restore(&sol);
    let mut tracker = CollisionTracker::from_problem(&prob, pre.pieces.len());
    assert_eq!(tracker.n_active_collisions, 0);
    assert_eq!(tracker.total_loss, 0.0);
    assert!(tracker.is_separated());

    let orig_poses: Vec<DTransformation> = tracker
        .pk_of_id
        .iter()
        .map(|&pk| prob.layout().placed_items()[pk].d_transf())
        .collect();

    // Force dozens of overlapping moves, then restore original non-overlapping poses.
    let mut rng = FastRng::seed_from_u64(12345);
    let w_jagua = pre.w_jagua_case_a();
    let l_target = pre.l_target_case_a();
    for step in 0..48 {
        let id = step % tracker.n;
        let t_idx = tracker.type_of_id[id];
        let th = step90_cache.angles_by_type[t_idx][0].theta;
        let overlap_dt = DTransformation::new(
            th,
            (
                rng.range_f32(150.0, (l_target * 0.4).max(200.0)),
                rng.range_f32(150.0, (w_jagua * 0.6).max(200.0)),
            ),
        );
        tracker.apply_move(&mut prob, id, overlap_dt);
    }

    for id in 0..tracker.n {
        tracker.apply_move(&mut prob, id, orig_poses[id]);
    }

    assert!(prob.layout().is_collision_free());
    assert_eq!(tracker.n_active_collisions, 0);
    assert!(tracker.is_separated());
    assert_eq!(tracker.total_loss, 0.0);
    assert!(tracker.item_pair_loss.iter().all(|&l| l == 0.0));
    assert!(tracker.cont_loss.iter().all(|&l| l == 0.0));

    // Also test direct SPPlacement import isn't unused if clippy/rustc checks.
    let _ = SPPlacement {
        item_idx: 0,
        d_transf: orig_poses[0],
    };
}

#[test]
fn test_ablation_flags_no_gls_and_no_periodic() {
    let input =
        ProblemInput::from_file(Path::new(r"d:\Project\Hackathon\dataset\train\set_000563.json"))
            .unwrap();
    let pre = PreprocessedProblem::new(input).unwrap();

    let res_con = solve(
        &pre,
        &SolverConfig {
            time_limit: Duration::from_secs(3),
            threads: 4,
            seed: 42,
            enable_gls: false,
            enable_periodic: false,
            enable_early_bailout: false,
        },
    )
    .unwrap();
    assert!(res_con.report.valid);
    assert_eq!(res_con.report.n_sets, res_con.n_lbf);

    let res_gls = solve(
        &pre,
        &SolverConfig {
            time_limit: Duration::from_secs(4),
            threads: 4,
            seed: 42,
            enable_gls: true,
            enable_periodic: false,
            enable_early_bailout: true,
        },
    )
    .unwrap();
    assert!(res_gls.report.valid);
    assert!(res_gls.report.n_sets >= res_con.report.n_sets);
}
