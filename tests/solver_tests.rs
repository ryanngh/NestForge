use std::f64::consts::PI;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn resolve_train_dir() -> PathBuf {
    for cand in [
        Path::new("train"),
        Path::new("../dataset/train"),
        Path::new("dataset/dataset"),
        Path::new(r"d:\Project\Hackathon\dataset\train"),
    ] {
        if cand.join("set_000000.json").is_file() {
            return cand.to_path_buf();
        }
    }
    PathBuf::from("train")
}

use nestforge::checker::{CheckerConfig, verify_solution};
use nestforge::export::{format_solution_json, write_solution_json};
use nestforge::geometry::transform_point;
use nestforge::model::{PieceSpec, Placement, ProblemInput, SolutionOutput};
use nestforge::preprocess::{PreprocessedProblem, default_cde_config};
use nestforge::solver::constructive::{
    OrderStrategy, PieceOrientCache, RotationPolicy, VerticalBias, construct_blf_layout,
    export_and_verify_case_a, ruin_recreate_near_target, BlfObjective,
};
use nestforge::solver::gls::{
    CollisionTracker, GlobalLevelProgress, GlsWeights, PoleSoA, kick_hot_colliders_into_cavity,
    pair_overlap_penalty_bounded, pair_overlap_penalty_bounded_scalar, shrink_strip_at_split,
};
use nestforge::solver::multilevel::{
    ClusterFilter, cluster_member_world_dt, coarsen_clusters, construct_cluster_blf,
};
use nestforge::solver::periodic::{build_periodic_tiles, build_warm_start_from_tile};
use nestforge::solver::relax::{RelaxMode, relax_problem_in_place};
use nestforge::solver::rng::FastRng;
use nestforge::solver::{SolverConfig, rotate_solution_180, should_trigger_wave2, solve};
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
    let dataset_dir = resolve_train_dir();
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
    let input = ProblemInput::from_file(&resolve_train_dir().join("set_000339.json")).unwrap();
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
        None,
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
    let input = ProblemInput::from_file(&resolve_train_dir().join("set_000294.json")).unwrap();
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
        ProblemInput::from_file(&resolve_train_dir().join("set_000563.json"))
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
            ..SolverConfig::default()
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
            ..SolverConfig::default()
        },
    )
    .unwrap();
    assert!(res_gls.report.valid);
    assert!(res_gls.report.n_sets >= res_con.report.n_sets);
}

#[test]
fn test_restore_snapshot_reloads_placed_soa_on_same_slotmap_key() {
    let input = ProblemInput {
        l: 2000.0,
        w: 1000.0,
        pieces: vec![PieceSpec {
            id: "R".to_string(),
            quantity: 2,
            vertices: Some(vec![
                [0.0, 0.0],
                [200.0, 0.0],
                [200.0, 100.0],
                [0.0, 100.0],
            ]),
            radius: None,
        }],
    };
    let pre = PreprocessedProblem::new(input).unwrap();
    let cde_cfg = default_cde_config();
    let inst = pre
        .build_jagua_instance_case_a(1, pre.l_target_case_a(), cde_cfg, None, None)
        .unwrap();
    let cache = PieceOrientCache::build(&pre, &inst, RotationPolicy::Step90);
    let (sol, _) = construct_blf_layout(
        &pre,
        &inst,
        &cache,
        OrderStrategy::ConvexHullAreaDesc,
        VerticalBias::BottomLeft,
        BlfObjective::MinXMax,
        None,
        None,
    )
    .unwrap()
    .unwrap();

    let mut prob_a = SPProblem::new(inst.clone()).unwrap();
    prob_a.restore(&sol);
    let mut tracker_a = CollisionTracker::from_problem(&prob_a, pre.pieces.len());

    let mut prob_b = prob_a.clone();
    let mut tracker_b = CollisionTracker::from_problem(&prob_b, pre.pieces.len());

    tracker_a.apply_move(&mut prob_a, 0, DTransformation::new(0.0, (100.0, 200.0)));
    tracker_b.apply_move(&mut prob_b, 0, DTransformation::new(0.0, (900.0, 200.0)));
    assert_eq!(
        tracker_a.pk_of_id[0], tracker_b.pk_of_id[0],
        "expected SlotMap key collision on cloned problems"
    );

    let sol_a = prob_a.save();
    let snap_a = tracker_a.save_snapshot();
    prob_b.restore(&sol_a);
    tracker_b.restore_snapshot_for_problem(&prob_b, &snap_a);

    let mut tracker_fresh = CollisionTracker::from_problem(&prob_b, pre.pieces.len());
    let weights = GlsWeights::new(tracker_fresh.n);
    let cand = DTransformation::new(0.0, (120.0, 200.0));
    let loss_b = tracker_b
        .eval_candidate(&prob_b, &weights, 1, cand, f32::INFINITY)
        .unwrap();
    let loss_fresh = tracker_fresh
        .eval_candidate(&prob_b, &weights, 1, cand, f32::INFINITY)
        .unwrap();

    assert!(loss_b > 0.0);
    assert!(
        (loss_b - loss_fresh).abs() < 1e-4,
        "stale placed_soa mismatch: restored={loss_b} vs fresh={loss_fresh}"
    );
}

#[test]
fn test_blf_deadline_and_atomic_checkpoint() {
    let input = ProblemInput {
        l: 2000.0,
        w: 1000.0,
        pieces: vec![PieceSpec {
            id: "R".to_string(),
            quantity: 2,
            vertices: Some(vec![
                [0.0, 0.0],
                [200.0, 0.0],
                [200.0, 100.0],
                [0.0, 100.0],
            ]),
            radius: None,
        }],
    };
    let pre = PreprocessedProblem::new(input).unwrap();
    let cde_cfg = default_cde_config();
    let inst = pre
        .build_jagua_instance_case_a(1, pre.l_target_case_a(), cde_cfg, None, None)
        .unwrap();
    let cache = PieceOrientCache::build(&pre, &inst, RotationPolicy::Step90);
    let expired = Instant::now() - Duration::from_secs(1);
    let res = construct_blf_layout(
        &pre,
        &inst,
        &cache,
        OrderStrategy::ConvexHullAreaDesc,
        VerticalBias::BottomLeft,
        BlfObjective::MinXMax,
        None,
        Some(expired),
    )
    .unwrap();
    assert!(res.is_none());

    let path = std::env::temp_dir().join(format!("nf_ckpt_{}.json", std::process::id()));
    let empty = SolutionOutput {
        placements: Vec::new(),
    };
    write_solution_json(&path, &empty).unwrap();
    let updated = SolutionOutput {
        placements: vec![Placement {
            set_id: 1,
            piece_id: "R".to_string(),
            vertices: Some(vec![
                [0.0, 0.0],
                [200.0, 0.0],
                [200.0, 100.0],
                [0.0, 100.0],
            ]),
            center: None,
        }],
    };
    write_solution_json(&path, &updated).unwrap();

    let raw = std::fs::read_to_string(&path).unwrap();
    let parsed: SolutionOutput = serde_json::from_str(&raw).unwrap();
    assert_eq!(parsed.placements.len(), 1);
    let tmp = path.with_file_name(format!(".nf_ckpt_{}.json.{}.tmp", std::process::id(), std::process::id()));
    assert!(!tmp.exists());
    let _ = std::fs::remove_file(&path);
}

#[test]
fn test_cluster_coarsen_valid_and_gain() {
    let input = ProblemInput::from_file(&resolve_train_dir().join("set_000000.json")).unwrap();
    let pre = PreprocessedProblem::new(input).unwrap();
    let cde_cfg = default_cde_config();
    let base_items = pre
        .build_jagua_items_case_a(cde_cfg, Some(0.001), Some((0.01, 0.01)))
        .unwrap();
    let inst1 = pre
        .build_jagua_instance_from_items(&base_items, 1, pre.l_target_case_a(), cde_cfg)
        .unwrap();
    let axis8_cache = PieceOrientCache::build(&pre, &inst1, RotationPolicy::Axis8);

    let templates = coarsen_clusters(&pre, &base_items, &axis8_cache, Duration::from_secs(3), 4, 42).unwrap();
    assert!(!templates.is_empty(), "expected coarsened templates on set_000000");

    let p4_idx = pre.piece_index_by_id["piece4"];
    let p1_idx = pre.piece_index_by_id["piece1"];
    assert!(
        templates.iter().any(|t| t.type_counts[p4_idx] >= 2 || t.type_counts[p1_idx] >= 2),
        "expected homogeneous templates for piece4 or piece1"
    );

    // Verify every template is strictly collision-free when instantiated at center of sheet.
    let cx = pre.l_target_case_a() * 0.5;
    let cy = pre.w_jagua_case_a() * 0.5;
    for tpl in &templates {
        assert!(tpl.box_fill >= 0.72, "unexpected low box_fill {}", tpl.box_fill);
        assert!(
            tpl.gain_over_single >= 0.035 || (tpl.is_homogeneous && tpl.box_fill >= 0.80),
            "template failed acceptance gain/fill threshold"
        );
        let inst = pre
            .build_jagua_instance_from_items(&base_items, 4, pre.l_target_case_a(), cde_cfg)
            .unwrap();
        let mut prob = SPProblem::new(inst).unwrap();
        let c_dt = DTransformation::new(0.0, (cx, cy));
        for m in &tpl.members {
            prob.place_item(SPPlacement {
                item_idx: m.type_idx,
                d_transf: cluster_member_world_dt(m.rel_dt, c_dt),
            });
        }
        assert!(
            prob.layout().is_collision_free(),
            "template {} (hom={} n_m={} counts={:?} bbox=({:.1}..{:.1}, {:.1}..{:.1}) fill={:.3} gain={:.3}) has internal collision (cx={cx:.1}, cy={cy:.1}, w_jagua={:.1})",
            tpl.id,
            tpl.is_homogeneous,
            tpl.members.len(),
            tpl.type_counts,
            tpl.local_bbox.x_min,
            tpl.local_bbox.x_max,
            tpl.local_bbox.y_min,
            tpl.local_bbox.y_max,
            tpl.box_fill,
            tpl.gain_over_single,
            pre.w_jagua_case_a(),
        );
    }
}

#[test]
fn test_cluster_filter_rigid_move() {
    use jagua_rs::collision_detection::hazards::HazKey;
    use jagua_rs::geometry::geo_traits::TransformableFrom;

    let input = ProblemInput::from_file(&resolve_train_dir().join("set_000000.json")).unwrap();
    let pre = PreprocessedProblem::new(input).unwrap();
    let cde_cfg = default_cde_config();
    let base_items = pre
        .build_jagua_items_case_a(cde_cfg, Some(0.001), Some((0.01, 0.01)))
        .unwrap();
    let inst1 = pre
        .build_jagua_instance_from_items(&base_items, 1, pre.l_target_case_a(), cde_cfg)
        .unwrap();
    let axis8_cache = PieceOrientCache::build(&pre, &inst1, RotationPolicy::Axis8);
    let step90_cache = PieceOrientCache::build(&pre, &inst1, RotationPolicy::Step90);

    let templates = coarsen_clusters(&pre, &base_items, &axis8_cache, Duration::from_secs(3), 4, 42).unwrap();
    assert!(!templates.is_empty());

    let n_sets = 20;
    let (sol, w, placed) = construct_cluster_blf(
        &pre,
        &base_items,
        &templates,
        &step90_cache,
        n_sets,
        None,
        0,
        None,
    )
    .unwrap()
    .expect("cluster BLF should succeed for 20 sets");
    assert!(w <= pre.l_target_case_a(), "20 sets should fit inside L_target, got {w}");
    assert!(!placed.is_empty(), "expected placed clusters");

    let (_, rep) = export_and_verify_case_a(&pre, &sol, n_sets)
        .unwrap()
        .expect("cluster BLF layout must pass exact CheckerF64");
    assert!(rep.valid);
    assert_eq!(rep.n_sets, n_sets);

    // Verify ClusterFilter excludes self-members during an in-place rigid shift check.
    let inst = pre
        .build_jagua_instance_from_items(&base_items, n_sets, w, cde_cfg)
        .unwrap();
    let mut prob = SPProblem::new(inst).unwrap();
    prob.restore(&sol);
    let tracker = CollisionTracker::from_problem(&prob, pre.pieces.len());
    let pc = &placed[0];
    let tpl = &templates[pc.template_idx];
    let excl: Vec<HazKey> = pc
        .member_pks
        .iter()
        .filter_map(|pk| tracker.id_of_pk.get(pk).map(|&id| tracker.hkey_of_id[id]))
        .collect();
    let filter = ClusterFilter { excluded: &excl };
    let cde = prob.layout().cde();
    for m in &tpl.members {
        let base_shape = prob.instance().item(m.type_idx).shape_cd();
        let mut poly = base_shape.as_ref().clone();
        let w_dt = cluster_member_world_dt(m.rel_dt, pc.cluster_dt);
        poly.transform_from(base_shape.as_ref(), &w_dt.compose());
        assert!(
            !cde.detect_poly_collision(&poly, &filter),
            "ClusterFilter must exclude same-cluster members at current valid pose"
        );
    }
}

#[test]
fn test_relax_reduces_overlap_after_shrink() {
    let input = ProblemInput::from_file(&resolve_train_dir().join("set_000549.json")).unwrap();
    let pre = PreprocessedProblem::new(input).unwrap();
    let cde_cfg = default_cde_config();
    let base_items = pre
        .build_jagua_items_case_a(cde_cfg, Some(0.001), Some((0.01, 0.01)))
        .unwrap();
    let inst = pre
        .build_jagua_instance_from_items(&base_items, 4, pre.l_target_case_a() * 1.4, cde_cfg)
        .unwrap();
    let cache = PieceOrientCache::build(&pre, &inst, RotationPolicy::Axis8);
    let (sol, cur_w) = construct_blf_layout(
        &pre,
        &inst,
        &cache,
        OrderStrategy::ConvexHullAreaDesc,
        VerticalBias::BottomLeft,
        BlfObjective::MinXMax,
        None,
        None,
    )
    .unwrap()
    .unwrap();

    let mut prob = SPProblem::new(inst).unwrap();
    prob.restore(&sol);
    let actual_max_x = prob
        .layout()
        .placed_items()
        .values()
        .map(|pi| pi.shape().bbox().x_max)
        .fold(0.0_f32, f32::max);
    let tight_w = (actual_max_x + 0.5).min(cur_w);
    prob.change_strip_width(tight_w).unwrap();
    let shrunk_w = tight_w * 0.97;
    shrink_strip_at_split(&mut prob, shrunk_w, tight_w * 0.5).unwrap();

    let mut tracker = CollisionTracker::from_problem(&prob, pre.pieces.len());
    assert!(tracker.total_loss > 0.0, "expected overlap after 3% shrink");
    let before_loss = tracker.total_loss;
    let weights = GlsWeights::new(tracker.n);

    let accepted = relax_problem_in_place(
        &mut prob,
        &mut tracker,
        &weights,
        &cache,
        RotationPolicy::Continuous3D,
        shrunk_w,
        pre.w_jagua_case_a(),
        RelaxMode::ShrinkAssist,
        40,
    );

    assert!(accepted, "expected ShrinkAssist relaxation to reduce overlap");
    assert!(tracker.total_loss.is_finite());
    assert!(
        tracker.total_loss < before_loss,
        "expected loss reduction: before={before_loss} after={}",
        tracker.total_loss
    );
    for pi in prob.layout().placed_items().values() {
        let dt = pi.d_transf();
        assert!(dt.rotation().is_finite());
        assert!(dt.translation().0.is_finite() && dt.translation().1.is_finite());
    }
}

#[test]
fn test_v4_pole_prescreen_matches_exact_eval() {
    let input = ProblemInput::from_file(&resolve_train_dir().join("set_000000.json")).unwrap();
    let pre = PreprocessedProblem::new(input).unwrap();
    let cde_cfg = default_cde_config();
    let base_items = pre
        .build_jagua_items_case_a(cde_cfg, Some(0.001), Some((0.01, 0.01)))
        .unwrap();
    let inst = pre
        .build_jagua_instance_from_items(&base_items, 4, pre.l_target_case_a() * 1.3, cde_cfg)
        .unwrap();
    let cache = PieceOrientCache::build(&pre, &inst, RotationPolicy::Step90);
    let (sol, cur_w) = construct_blf_layout(
        &pre,
        &inst,
        &cache,
        OrderStrategy::ConvexHullAreaDesc,
        VerticalBias::BottomLeft,
        BlfObjective::MinXMax,
        None,
        None,
    )
    .unwrap()
    .unwrap();

    let mut prob = SPProblem::new(inst).unwrap();
    prob.restore(&sol);
    let mut tracker = CollisionTracker::from_problem(&prob, pre.pieces.len());
    tracker.refresh_cavity_boxes(&cache.area_by_type, cur_w, pre.w_jagua_case_a());
    assert!(!tracker.cavity_boxes.is_empty());

    let weights = GlsWeights::new(tracker.n);
    let mut rng = FastRng::seed_from_u64(0x5634_7E57);
    let mut checked = 0usize;
    let mut exact_hits = 0usize;
    for _ in 0..200 {
        let id = rng.range_usize(tracker.n);
        let th = rng.range_f32(0.0, std::f32::consts::TAU);
        let tx = rng.range_f32(-50.0, cur_w + 50.0);
        let ty = rng.range_f32(-50.0, pre.w_jagua_case_a() + 50.0);
        let dt = DTransformation::new(th, (tx, ty));
        let full = tracker
            .eval_candidate(&prob, &weights, id, dt, f32::INFINITY)
            .expect("infinite cutoff must return Some");
        assert!(full >= 0.0 && full.is_finite());

        if full > 1.0 {
            let cut_lo = full * 0.5;
            let rej = tracker.eval_candidate(&prob, &weights, id, dt, cut_lo);
            assert!(
                rej.is_none(),
                "expected cutoff rejection: full={full} cut_lo={cut_lo} got={rej:?}"
            );
            let cut_hi = full * 1.05 + 1.0;
            let acc = tracker
                .eval_candidate(&prob, &weights, id, dt, cut_hi)
                .expect("above-loss cutoff must accept");
            assert!(
                (acc - full).abs() <= 1e-3 * full.max(1.0),
                "prescreen mismatch: acc={acc} full={full}"
            );
            exact_hits += 1;
        }
        checked += 1;
    }
    assert_eq!(checked, 200);
    assert!(exact_hits >= 10, "expected overlapping candidates to be verified");
}

#[test]
fn test_v4_adaptive_min_imprv_razor_zone() {
    let progress = GlobalLevelProgress::new(6001.0, 6035.0, 90_000, true);
    std::thread::sleep(Duration::from_millis(12));
    progress.report_width(6004.7);
    let t1 = progress.last_imprv_ms();
    assert!(t1 > 0, "first improvement to 6004.7 must update last_imprv_ms");

    std::thread::sleep(Duration::from_millis(15));
    // 1.8 mm drop inside Razor Zone (6004.7 -> 6002.9): must NOT freeze anchor despite < 2.10 mm!
    progress.report_width(6002.9);
    let t2 = progress.last_imprv_ms();
    assert!(
        t2 > t1,
        "sub-2mm razor improvement (6004.7 -> 6002.9) must advance last_imprv_ms: t1={t1} t2={t2}"
    );
}

#[test]
fn test_v4_ruin_recreate_near_target_valid() {
    let input = ProblemInput::from_file(&resolve_train_dir().join("set_000000.json")).unwrap();
    let pre = PreprocessedProblem::new(input).unwrap();
    let cde_cfg = default_cde_config();
    let base_items = pre
        .build_jagua_items_case_a(cde_cfg, Some(0.001), Some((0.01, 0.01)))
        .unwrap();
    let n_sets = 26usize;
    let inst = pre
        .build_jagua_instance_from_items(&base_items, n_sets, pre.l_target_case_a() * 1.4, cde_cfg)
        .unwrap();
    let cache = PieceOrientCache::build(&pre, &inst, RotationPolicy::Step90);
    let (mut sol, w0) = construct_blf_layout(
        &pre,
        &inst,
        &cache,
        OrderStrategy::ConvexHullAreaDesc,
        VerticalBias::BottomLeft,
        BlfObjective::MinXMax,
        None,
        None,
    )
    .unwrap()
    .unwrap();
    // Create a near-target strip width slightly over l_target to exercise LNS safely.
    if w0 <= pre.l_target_case_a() {
        let mut p = SPProblem::new(inst.clone()).unwrap();
        p.restore(&sol);
        p.change_strip_width(pre.l_target_case_a() * 1.008).unwrap();
        sol = p.save();
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    let lns_res = ruin_recreate_near_target(&pre, &inst, &sol, &cache, 42, deadline).unwrap();
    if let Some((new_sol, new_w)) = lns_res {
        assert!(new_w < sol.strip_width());
        if new_w <= pre.l_target_case_a() {
            let ver = export_and_verify_case_a(&pre, &new_sol, n_sets).unwrap();
            assert!(ver.is_some(), "LNS solution at <= l_target must pass CheckerF64");
        }
    }
}

#[test]
fn test_v5_simd_pole_overlap_matches_scalar() {
    let mut rng = FastRng::seed_from_u64(0x5635_51AD);
    for case in 0..500 {
        let na = 1 + rng.range_usize(15);
        let nb = 1 + rng.range_usize(15);
        let mut ax = Vec::with_capacity(na);
        let mut ay = Vec::with_capacity(na);
        let mut ar = Vec::with_capacity(na);
        for _ in 0..na {
            ax.push(rng.range_f32(-250.0, 250.0));
            ay.push(rng.range_f32(-250.0, 250.0));
            ar.push(rng.range_f32(5.0, 80.0));
        }
        let mut bx = Vec::with_capacity(nb);
        let mut by = Vec::with_capacity(nb);
        let mut br = Vec::with_capacity(nb);
        for _ in 0..nb {
            bx.push(rng.range_f32(-250.0, 250.0));
            by.push(rng.range_f32(-250.0, 250.0));
            br.push(rng.range_f32(5.0, 80.0));
        }
        let a = PoleSoA::from_raw(ax, ay, ar, rng.range_f32(40.0, 300.0), rng.range_f32(60.0, 500.0));
        let b = PoleSoA::from_raw(bx, by, br, rng.range_f32(40.0, 300.0), rng.range_f32(60.0, 500.0));

        let full_simd = pair_overlap_penalty_bounded(&a, &b, f32::INFINITY).unwrap();
        let full_scal = pair_overlap_penalty_bounded_scalar(&a, &b, f32::INFINITY).unwrap();
        let rel = (full_simd - full_scal).abs() / full_scal.abs().max(1.0);
        assert!(
            rel <= 1e-4,
            "case {case}: SIMD={full_simd} vs scalar={full_scal} (rel={rel})"
        );

        let cut_lo = full_scal * 0.55;
        assert_eq!(
            pair_overlap_penalty_bounded(&a, &b, cut_lo).is_some(),
            pair_overlap_penalty_bounded_scalar(&a, &b, cut_lo).is_some(),
            "case {case}: cutoff_lo mismatch"
        );
        let cut_hi = full_scal * 1.35 + 1.0;
        let hi_simd = pair_overlap_penalty_bounded(&a, &b, cut_hi).unwrap();
        let hi_scal = pair_overlap_penalty_bounded_scalar(&a, &b, cut_hi).unwrap();
        assert!(
            (hi_simd - hi_scal).abs() / hi_scal.abs().max(1.0) <= 1e-4,
            "case {case}: hi_simd={hi_simd} vs hi_scal={hi_scal}"
        );
    }
}

#[test]
fn test_v5_fake_loss_stall_ignored_on_micro_shrink() {
    let progress = GlobalLevelProgress::new(6001.0, 6080.0, 90_000, true);
    std::thread::sleep(Duration::from_millis(12));
    // Micro-shrink attempt at 6079.8 (-0.2 mm while rem_gap = 79 mm) must be ignored.
    progress.report_infeas_loss(6079.8, 12.0);
    assert_eq!(
        progress.last_loss_imprv_ms(),
        0,
        "micro-shrink loss near best_w must not fake-reset last_loss_imprv_ms"
    );

    // Meaningful step attempt at 6070.0 (-10 mm >= 3.5 mm cap) must update last_loss_imprv_ms.
    progress.report_infeas_loss(6070.0, 40.0);
    assert!(
        progress.last_loss_imprv_ms() > 0,
        "real compression attempt must advance last_loss_imprv_ms"
    );
}

#[test]
fn test_v5_kick_hot_colliders_preserves_valid_poses() {
    let input = ProblemInput::from_file(&resolve_train_dir().join("set_000000.json")).unwrap();
    let pre = PreprocessedProblem::new(input).unwrap();
    let cde_cfg = default_cde_config();
    let base_items = pre
        .build_jagua_items_case_a(cde_cfg, Some(0.001), Some((0.01, 0.01)))
        .unwrap();
    let inst = pre
        .build_jagua_instance_from_items(&base_items, 4, pre.l_target_case_a() * 1.3, cde_cfg)
        .unwrap();
    let cache = PieceOrientCache::build(&pre, &inst, RotationPolicy::Step90);
    let (sol, cur_w) = construct_blf_layout(
        &pre,
        &inst,
        &cache,
        OrderStrategy::ConvexHullAreaDesc,
        VerticalBias::BottomLeft,
        BlfObjective::MinXMax,
        None,
        None,
    )
    .unwrap()
    .unwrap();
    let mut prob = SPProblem::new(inst).unwrap();
    prob.restore(&sol);
    let shrunk_w = cur_w * 0.96;
    shrink_strip_at_split(&mut prob, shrunk_w, cur_w * 0.5).unwrap();
    let mut tracker = CollisionTracker::from_problem(&prob, pre.pieces.len());
    let n_before = prob.n_placed_items();
    let weights = GlsWeights::new(tracker.n);
    let mut rng = FastRng::seed_from_u64(0x5635_4B49);
    kick_hot_colliders_into_cavity(
        &mut prob,
        &mut tracker,
        &weights,
        &cache,
        RotationPolicy::Step90,
        shrunk_w,
        pre.w_jagua_case_a(),
        2,
        &mut rng,
    );
    assert_eq!(prob.n_placed_items(), n_before);
    assert!(tracker.total_loss.is_finite());
    for pi in prob.layout().placed_items().values() {
        let dt = pi.d_transf();
        assert!(dt.rotation().is_finite());
        assert!(dt.translation().0.is_finite() && dt.translation().1.is_finite());
    }
}

#[test]
fn test_v6_live_loss_anchor_and_first_sep_guard() {
    let progress = GlobalLevelProgress::new(6001.0, 6080.0, 90_000, true).with_total_pieces(600);
    assert!((progress.best_w() - 6080.0).abs() < 1e-4);
    assert_eq!(progress.completed_seps(), 0);

    std::thread::sleep(Duration::from_millis(12));
    // Micro-shrink attempt near best_w must still be ignored by loss telemetry.
    assert!(!progress.report_infeas_loss(6079.5, 50.0));
    assert_eq!(progress.last_loss_imprv_ms(), 0);

    // Meaningful step attempt sets initial loss anchor and advances last_loss_imprv_ms.
    assert!(progress.report_infeas_loss(6070.0, 1000.0));
    let t1 = progress.last_loss_imprv_ms();
    assert!(t1 > 0, "initial meaningful loss must advance last_loss_imprv_ms");

    std::thread::sleep(Duration::from_millis(12));
    // Gradual 5% drops (1000 -> 950 -> 900) stay above 85% of anchor (850), so timestamp holds.
    assert!(!progress.report_infeas_loss(6070.0, 950.0));
    assert!(!progress.report_infeas_loss(6070.0, 900.0));
    assert_eq!(
        progress.last_loss_imprv_ms(),
        t1,
        "sub-15% cumulative drops must not advance last_loss_imprv_ms"
    );

    std::thread::sleep(Duration::from_millis(12));
    // Cumulative >=15% drop (1000 -> 845 <= 850) must advance loss anchor and timestamp.
    assert!(progress.report_infeas_loss(6070.0, 845.0));
    let t2 = progress.last_loss_imprv_ms();
    assert!(
        t2 > t1,
        "cumulative >=15% smooth loss descent must advance last_loss_imprv_ms: t1={t1} t2={t2}"
    );

    // Far-behind non-star SEP completion must NOT increment completed_seps.
    progress.report_sep_done(6130.0);
    assert_eq!(progress.completed_seps(), 0);

    // Star-team SEP completion near best_w increments completed_seps.
    progress.report_sep_done(6070.0);
    assert_eq!(progress.completed_seps(), 1);

    // Meaningful width improvement resets completed_seps for the new best_w frontier.
    progress.report_width(6060.0);
    assert!((progress.best_w() - 6060.0).abs() < 1e-4);
    assert_eq!(progress.completed_seps(), 0);
}

#[test]
fn test_v6_stage3_continuous_kick_and_seam_lns() {
    // 1. Continuous3D collision-chain kick (max_kicks=4) on mixed polygons + circles.
    let mixed = ProblemInput {
        l: 3000.0,
        w: 1200.0,
        pieces: vec![
            PieceSpec {
                id: "L".to_string(),
                quantity: 3,
                vertices: Some(vec![
                    [0.0, 0.0],
                    [260.0, 0.0],
                    [260.0, 70.0],
                    [70.0, 70.0],
                    [70.0, 210.0],
                    [0.0, 210.0],
                ]),
                radius: None,
            },
            PieceSpec {
                id: "C".to_string(),
                quantity: 3,
                vertices: None,
                radius: Some(75.0),
            },
        ],
    };
    let pre_m = PreprocessedProblem::new(mixed).unwrap();
    let cde_cfg = default_cde_config();
    let inst_m = pre_m
        .build_jagua_instance_case_a(2, pre_m.l_target_case_a() * 1.4, cde_cfg, None, None)
        .unwrap();
    let cache_m = PieceOrientCache::build(&pre_m, &inst_m, RotationPolicy::Axis8);
    let (sol_m, cur_wm) = construct_blf_layout(
        &pre_m,
        &inst_m,
        &cache_m,
        OrderStrategy::ConvexHullAreaDesc,
        VerticalBias::BottomLeft,
        BlfObjective::MinXMax,
        None,
        None,
    )
    .unwrap()
    .unwrap();
    let mut prob_m = SPProblem::new(inst_m).unwrap();
    prob_m.restore(&sol_m);
    let shrunk_wm = (cur_wm * 0.85).max(300.0);
    shrink_strip_at_split(&mut prob_m, shrunk_wm, cur_wm * 0.5).unwrap();
    let mut tracker_m = CollisionTracker::from_problem(&prob_m, pre_m.pieces.len());
    let n_before = prob_m.n_placed_items();
    let weights_m = GlsWeights::new(tracker_m.n);
    let mut rng = FastRng::seed_from_u64(0x5636_C3D4);
    kick_hot_colliders_into_cavity(
        &mut prob_m,
        &mut tracker_m,
        &weights_m,
        &cache_m,
        RotationPolicy::Continuous3D,
        shrunk_wm,
        pre_m.w_jagua_case_a(),
        4,
        &mut rng,
    );
    assert_eq!(prob_m.n_placed_items(), n_before);
    assert!(tracker_m.total_loss.is_finite());
    for pi in prob_m.layout().placed_items().values() {
        let dt = pi.d_transf();
        assert!(dt.rotation().is_finite());
        assert!(dt.translation().0.is_finite() && dt.translation().1.is_finite());
    }

    // 2. Upgraded Seam-Band LNS guard (> 1.018 * l_target -> None; inside 1.000..=1.018 -> valid).
    let input = ProblemInput::from_file(&resolve_train_dir().join("set_000000.json")).unwrap();
    let pre = PreprocessedProblem::new(input).unwrap();
    let base_items = pre
        .build_jagua_items_case_a(cde_cfg, Some(0.001), Some((0.01, 0.01)))
        .unwrap();
    let n_sets = 26usize;
    let inst = pre
        .build_jagua_instance_from_items(&base_items, n_sets, pre.l_target_case_a() * 1.4, cde_cfg)
        .unwrap();
    let cache = PieceOrientCache::build(&pre, &inst, RotationPolicy::Step90);
    let (sol0, _) = construct_blf_layout(
        &pre,
        &inst,
        &cache,
        OrderStrategy::ConvexHullAreaDesc,
        VerticalBias::BottomLeft,
        BlfObjective::MinXMax,
        None,
        None,
    )
    .unwrap()
    .unwrap();
    let l_target = pre.l_target_case_a();

    // Above 1.018 * l_target must short-circuit to Ok(None).
    let mut p_far = SPProblem::new(inst.clone()).unwrap();
    p_far.restore(&sol0);
    p_far.change_strip_width(l_target * 1.025).unwrap();
    let sol_far = p_far.save();
    let far_res = ruin_recreate_near_target(
        &pre,
        &inst,
        &sol_far,
        &cache,
        42,
        Instant::now() + Duration::from_secs(2),
    )
    .unwrap();
    assert!(
        far_res.is_none(),
        "ruin_recreate_near_target must return None above 1.018 * l_target"
    );

    // Inside widened 1.017 * l_target window must return either None or strictly improved valid layout.
    let mut p_near = SPProblem::new(inst.clone()).unwrap();
    p_near.restore(&sol0);
    p_near.change_strip_width(l_target * 1.017).unwrap();
    let sol_near = p_near.save();
    let near_res = ruin_recreate_near_target(
        &pre,
        &inst,
        &sol_near,
        &cache,
        42,
        Instant::now() + Duration::from_secs(2),
    )
    .unwrap();
    if let Some((new_sol, new_w)) = near_res {
        assert!(new_w < sol_near.strip_width());
        if new_w <= l_target {
            let ver = export_and_verify_case_a(&pre, &new_sol, n_sets).unwrap();
            assert!(ver.is_some(), "Seam-Band LNS solution at <= l_target must pass CheckerF64");
        }
    }
}

#[test]
fn test_v6_wave2_trigger_guard_and_cluster_modes() {
    // Wave-2 conditional trigger guard (0.0s overhead on saturated or low-remaining runs).
    assert!(should_trigger_wave2(0.815, 0.850, Duration::from_secs(60)));
    assert!(should_trigger_wave2(0.855, 0.880, Duration::from_secs(35)));
    assert!(!should_trigger_wave2(0.870, 0.875, Duration::from_secs(80)));
    assert!(!should_trigger_wave2(0.850, 0.885, Duration::from_secs(80)));
    assert!(!should_trigger_wave2(0.750, 0.780, Duration::from_secs(34)));
    assert!(!should_trigger_wave2(f64::NAN, 0.80, Duration::from_secs(60)));
    assert!(!should_trigger_wave2(0.80, f64::INFINITY, Duration::from_secs(60)));

    // Wave-2 diversified defrag cluster modes 6..=9 must produce valid CheckerF64 layouts.
    let input = ProblemInput::from_file(&resolve_train_dir().join("set_000000.json")).unwrap();
    let pre = PreprocessedProblem::new(input).unwrap();
    let cde_cfg = default_cde_config();
    let base_items = pre
        .build_jagua_items_case_a(cde_cfg, Some(0.001), Some((0.01, 0.01)))
        .unwrap();
    let inst1 = pre
        .build_jagua_instance_from_items(&base_items, 1, pre.l_target_case_a(), cde_cfg)
        .unwrap();
    let axis8_cache = PieceOrientCache::build(&pre, &inst1, RotationPolicy::Axis8);
    let axis4_cache = PieceOrientCache::build(&pre, &inst1, RotationPolicy::Axis4);
    let templates =
        coarsen_clusters(&pre, &base_items, &axis8_cache, Duration::from_secs(3), 4, 42).unwrap();
    assert!(!templates.is_empty());

    let n_sets = 20usize;
    for mode_idx in 6..=9 {
        let sc = if mode_idx == 7 || mode_idx == 9 {
            &axis4_cache
        } else {
            &axis8_cache
        };
        let (sol, w, _) = construct_cluster_blf(
            &pre,
            &base_items,
            &templates,
            sc,
            n_sets,
            None,
            mode_idx,
            None,
        )
        .unwrap()
        .unwrap_or_else(|| panic!("Wave-2 cluster mode {mode_idx} failed on set_000000 n={n_sets}"));
        assert!(w.is_finite() && w > 0.0);
        if w <= pre.l_target_case_a() {
            let (_, rep) = export_and_verify_case_a(&pre, &sol, n_sets)
                .unwrap()
                .unwrap_or_else(|| panic!("Wave-2 cluster mode {mode_idx} failed CheckerF64"));
            assert!(rep.valid);
            assert_eq!(rep.n_sets, n_sets);
        }
    }
}

#[test]
fn test_v64_rotate_solution_180_ulp_resilient_and_checker_valid() {
    // 1. Asymmetric concave L-piece + circle packed tight against x/y walls (0% reflection check).
    let mixed = ProblemInput {
        l: 3000.0,
        w: 1200.0,
        pieces: vec![
            PieceSpec {
                id: "ASYM_L".to_string(),
                quantity: 2,
                vertices: Some(vec![
                    [0.0, 0.0],
                    [280.0, 0.0],
                    [280.0, 65.0],
                    [75.0, 65.0],
                    [75.0, 195.0],
                    [0.0, 195.0],
                ]),
                radius: None,
            },
            PieceSpec {
                id: "DISC".to_string(),
                quantity: 2,
                vertices: None,
                radius: Some(70.0),
            },
        ],
    };
    let pre_m = PreprocessedProblem::new(mixed).unwrap();
    let cde_cfg = default_cde_config();
    let inst_m = pre_m
        .build_jagua_instance_case_a(2, pre_m.l_target_case_a(), cde_cfg, None, None)
        .unwrap();
    let cache_m = PieceOrientCache::build(&pre_m, &inst_m, RotationPolicy::Axis8);
    let (sol_m, orig_wm) = construct_blf_layout(
        &pre_m,
        &inst_m,
        &cache_m,
        OrderStrategy::ConvexHullAreaDesc,
        VerticalBias::BottomLeft,
        BlfObjective::MinXMax,
        None,
        None,
    )
    .unwrap()
    .unwrap();
    let (rot_sol_m, rot_wm) = rotate_solution_180(&pre_m, &inst_m, &sol_m, &cache_m)
        .expect("rotate_solution_180 must succeed on tight mixed polygon+circle layout");
    assert!(
        rot_wm <= orig_wm + 0.501,
        "rotated width {rot_wm} exceeded orig_w + 0.50 ({orig_wm})"
    );
    let mut prob_m = SPProblem::new(inst_m).unwrap();
    prob_m.restore(&rot_sol_m);
    assert!(prob_m.layout().is_collision_free());
    if rot_wm <= pre_m.l_target_case_a() {
        let (_, rep) = export_and_verify_case_a(&pre_m, &rot_sol_m, 2)
            .unwrap()
            .expect("180-deg rotated asymmetric layout must pass CheckerF64 with 0% reflection");
        assert!(rep.valid);
        assert_eq!(rep.n_sets, 2);
    }

    // 2. Real high-piece layout (set_000000.json n=20) tight against strip walls.
    let input = ProblemInput::from_file(&resolve_train_dir().join("set_000000.json")).unwrap();
    let pre = PreprocessedProblem::new(input).unwrap();
    let base_items = pre
        .build_jagua_items_case_a(cde_cfg, Some(0.001), Some((0.01, 0.01)))
        .unwrap();
    let inst = pre
        .build_jagua_instance_from_items(&base_items, 20, pre.l_target_case_a() * 1.3, cde_cfg)
        .unwrap();
    let cache = PieceOrientCache::build(&pre, &inst, RotationPolicy::Axis8);
    let (sol, orig_w) = construct_blf_layout(
        &pre,
        &inst,
        &cache,
        OrderStrategy::ConvexHullAreaDesc,
        VerticalBias::BottomLeft,
        BlfObjective::MinXMax,
        None,
        None,
    )
    .unwrap()
    .unwrap();
    let (rot_sol, rot_w) = rotate_solution_180(&pre, &inst, &sol, &cache)
        .expect("rotate_solution_180 must succeed on real 240-piece layout");
    assert!(rot_w <= orig_w + 0.501);
    let mut prob = SPProblem::new(inst).unwrap();
    prob.restore(&rot_sol);
    assert!(prob.layout().is_collision_free());
    assert_eq!(prob.n_placed_items(), 240);
}

#[test]
fn test_v65_exact_width_circle_r750_solvable_and_checker_valid() {
    let input = ProblemInput {
        l: 6000.0,
        w: 1500.0,
        pieces: vec![
            PieceSpec {
                id: "MAX_C".to_string(),
                quantity: 1,
                vertices: None,
                radius: Some(750.0),
            },
            PieceSpec {
                id: "SMALL_C".to_string(),
                quantity: 2,
                vertices: None,
                radius: Some(120.0),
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
    assert!(res.n_lbf >= 1, "expected BLF to pack >= 1 set with r=750 circle");
    assert!(res.report.n_sets >= 1, "expected >= 1 set with r=750 circle");
    let official = verify_solution(&pre.input, &res.solution, &CheckerConfig::official());
    assert!(official.valid, "official CheckerF64 errors: {:?}", official.errors);
}

#[test]
fn test_v65_diagonal_only_rod_6080x35_blf_and_checker_valid() {
    let input = ProblemInput {
        l: 6000.0,
        w: 1500.0,
        pieces: vec![PieceSpec {
            id: "DIAG_ROD".to_string(),
            quantity: 1,
            vertices: Some(vec![
                [0.0, 0.0],
                [6080.0, 0.0],
                [6080.0, 35.0],
                [0.0, 35.0],
            ]),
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
            enable_gls: false,
            enable_periodic: false,
            enable_multilevel: false,
            ..SolverConfig::default()
        },
    )
    .unwrap();
    assert!(res.report.valid, "errors: {:?}", res.report.errors);
    assert!(
        res.n_lbf >= 1 && res.report.n_sets >= 1,
        "expected Step-1 BLF alone to pack >= 1 diagonal-only 6080x35 rod, got n_lbf={} n={}",
        res.n_lbf,
        res.report.n_sets
    );
    let strict = verify_solution(&pre.input, &res.solution, &CheckerConfig::solver_strict());
    assert!(strict.valid, "strict CheckerF64 errors: {:?}", strict.errors);
}

#[test]
fn test_v65_huge_offset_50k_polygon_exact_checker_and_wall_margin() {
    let dx = 55_000.0;
    let dy = -62_000.0;
    let shift = |pts: &[[f64; 2]]| -> Vec<[f64; 2]> {
        pts.iter().map(|&[x, y]| [x + dx, y + dy]).collect()
    };
    let input = ProblemInput {
        l: 6000.0,
        w: 1500.0,
        pieces: vec![
            PieceSpec {
                id: "SHIFTED_L".to_string(),
                quantity: 2,
                vertices: Some(shift(&[
                    [0.0, 0.0],
                    [320.0, 0.0],
                    [320.0, 80.0],
                    [90.0, 80.0],
                    [90.0, 240.0],
                    [0.0, 240.0],
                ])),
                radius: None,
            },
            PieceSpec {
                id: "SHIFTED_RECT".to_string(),
                quantity: 2,
                vertices: Some(shift(&[
                    [0.0, 0.0],
                    [260.0, 0.0],
                    [260.0, 140.0],
                    [0.0, 140.0],
                ])),
                radius: None,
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
    assert!(res.report.n_sets >= 1);
    let strict = verify_solution(&pre.input, &res.solution, &CheckerConfig::solver_strict());
    assert!(strict.valid, "strict CheckerF64 errors: {:?}", strict.errors);
    assert!(
        strict.min_edge_clearance >= 0.002,
        "expected preserved f64 wall margin >= 0.002, got {}",
        strict.min_edge_clearance
    );
    assert!(
        strict.max_fit_err < 1e-8,
        "expected tight f64 fit_err < 1e-8, got {}",
        strict.max_fit_err
    );
}

#[test]
fn test_v65_hybrid_sparse_gls_weights_parity() {
    assert!(!GlsWeights::new(600).is_sparse());
    let w700 = GlsWeights::new(700);
    assert!(w700.is_sparse());
    assert_eq!(w700.pair_weight(0, 699), 1.0);
    assert_eq!(w700.pair_weight(699, 0), 1.0);

    // Direct dense vs sparse parity across 35 update() steps (including decay & renorm).
    let input = ProblemInput::from_file(&resolve_train_dir().join("set_000000.json")).unwrap();
    let pre = PreprocessedProblem::new(input).unwrap();
    let cde_cfg = default_cde_config();
    let base_items = pre
        .build_jagua_items_case_a(cde_cfg, Some(0.001), Some((0.01, 0.01)))
        .unwrap();
    let inst = pre
        .build_jagua_instance_from_items(&base_items, 4, pre.l_target_case_a() * 1.3, cde_cfg)
        .unwrap();
    let cache = PieceOrientCache::build(&pre, &inst, RotationPolicy::Step90);
    let (sol, cur_w) = construct_blf_layout(
        &pre,
        &inst,
        &cache,
        OrderStrategy::ConvexHullAreaDesc,
        VerticalBias::BottomLeft,
        BlfObjective::MinXMax,
        None,
        None,
    )
    .unwrap()
    .unwrap();
    let mut prob = SPProblem::new(inst).unwrap();
    prob.restore(&sol);
    let actual_max_x = prob
        .layout()
        .placed_items()
        .values()
        .map(|pi| pi.shape().bbox().x_max)
        .fold(0.0_f32, f32::max);
    let tight_w = (actual_max_x + 0.5).min(cur_w);
    prob.change_strip_width(tight_w).unwrap();
    shrink_strip_at_split(&mut prob, tight_w * 0.85, tight_w * 0.5).unwrap();
    let tracker = CollisionTracker::from_problem(&prob, pre.pieces.len());
    assert!(tracker.n_active_collisions > 0);

    let mut dense = GlsWeights::new(tracker.n);
    let mut sparse = GlsWeights::new_sparse(tracker.n);
    assert!(!dense.is_sparse());
    assert!(sparse.is_sparse());

    for step in 0..35 {
        dense.update(&tracker);
        sparse.update(&tracker);
        let ld = tracker.total_weighted_loss(&dense);
        let ls = tracker.total_weighted_loss(&sparse);
        assert!(
            (ld - ls).abs() <= 1e-4 * ld.abs().max(1.0),
            "step {step}: total_weighted_loss dense={ld} vs sparse={ls}"
        );
        for id in 0..tracker.n {
            let cd = tracker.current_weighted_loss(id, &dense);
            let cs = tracker.current_weighted_loss(id, &sparse);
            assert!(
                (cd - cs).abs() <= 1e-4 * cd.abs().max(1.0),
                "step {step} id {id}: dense={cd} vs sparse={cs}"
            );
        }
        for i in 0..tracker.n {
            for j in (i + 1)..tracker.n {
                let pd = dense.pair_weight(i, j);
                let ps = sparse.pair_weight(i, j);
                assert!(
                    (pd - ps).abs() <= 1e-5 * pd.max(1.0),
                    "step {step} pair ({i},{j}): dense={pd} vs sparse={ps}"
                );
            }
        }
    }

    dense.reset();
    sparse.reset();
    for i in 0..tracker.n {
        for j in (i + 1)..tracker.n {
            assert_eq!(sparse.pair_weight(i, j), 1.0);
            assert_eq!(dense.pair_weight(i, j), 1.0);
        }
    }
}
