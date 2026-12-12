use std::collections::HashMap;
use std::f64::consts::PI;
use std::time::Duration;

use nestforge::checker::{CheckerConfig, verify_solution};
use nestforge::export::format_solution_json;
use nestforge::geometry::transform_point;
use nestforge::model::{PieceShape, PieceSpec, ProblemInput, SolutionOutput};
use nestforge::preprocess::PreprocessedProblem;
use nestforge::solver::{SolverConfig, SolveResult, solve};

fn assert_valid_roundtrip(pre: &PreprocessedProblem, res: &SolveResult, expect_min_sets: usize) {
    assert!(res.report.valid, "solver report invalid: {:?}", res.report.errors);
    assert!(
        res.report.n_sets >= expect_min_sets,
        "expected >= {expect_min_sets} sets, got {}",
        res.report.n_sets
    );

    let json = format_solution_json(&res.solution);
    let reparsed: SolutionOutput = serde_json::from_str(&json).expect("valid solution JSON");

    let official = verify_solution(&pre.input, &reparsed, &CheckerConfig::official());
    assert!(official.valid, "official checker failed: {:?}", official.errors);
    assert_eq!(official.n_sets, res.report.n_sets);

    let strict = verify_solution(&pre.input, &reparsed, &CheckerConfig::solver_strict());
    assert!(strict.valid, "strict checker failed: {:?}", strict.errors);
    assert_eq!(strict.n_sets, res.report.n_sets);

    if res.report.n_sets > 0 {
        assert!(
            strict.max_fit_err < 1e-8,
            "unexpected rigid fit err: {:.3e}",
            strict.max_fit_err
        );
        if reparsed.placements.len() > 1 {
            assert!(
                strict.min_pairwise_gap >= 1.0001,
                "unexpected tight gap: {:.6}",
                strict.min_pairwise_gap
            );
        }
    }

    // Verify exact shape schema & vertex counts & complete set_id coverage.
    let mut counts_by_set: HashMap<i64, usize> = HashMap::new();
    for pl in &reparsed.placements {
        *counts_by_set.entry(pl.set_id).or_insert(0) += 1;
        let idx = pre.piece_index_by_id[&pl.piece_id];
        match &pre.pieces[idx].shape {
            PieceShape::Circle { .. } => {
                assert!(pl.vertices.is_none(), "circle must not emit vertices");
                assert!(pl.center.is_some(), "circle must emit center");
            }
            PieceShape::Polygon(orig_verts) => {
                assert!(pl.center.is_none(), "polygon must not emit center");
                let verts = pl.vertices.as_ref().expect("polygon must emit vertices");
                assert_eq!(
                    verts.len(),
                    orig_verts.len(),
                    "vertex count changed for {}",
                    pl.piece_id
                );
            }
        }
    }

    assert_eq!(counts_by_set.len(), res.report.n_sets);
    for s in 1..=(res.report.n_sets as i64) {
        assert_eq!(
            counts_by_set.get(&s).copied(),
            Some(pre.pieces_per_set),
            "incomplete set_id={s}"
        );
    }
}

#[test]
fn test_stress_pure_circles() {
    let input = ProblemInput {
        l: 6000.0,
        w: 1500.0,
        pieces: vec![
            PieceSpec {
                id: "C_SMALL".to_string(),
                quantity: 3,
                vertices: None,
                radius: Some(45.0),
            },
            PieceSpec {
                id: "C_MED".to_string(),
                quantity: 2,
                vertices: None,
                radius: Some(75.0),
            },
            PieceSpec {
                id: "C_LARGE".to_string(),
                quantity: 2,
                vertices: None,
                radius: Some(110.0),
            },
            PieceSpec {
                id: "C_XL".to_string(),
                quantity: 1,
                vertices: None,
                radius: Some(155.0),
            },
        ],
    };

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

    eprintln!(
        "[STRESS pure_circles] n={} util={:.2}% gap={:.4} t={:.2}s",
        res.report.n_sets,
        res.report.utilization * 100.0,
        res.report.min_pairwise_gap,
        res.elapsed.as_secs_f64()
    );
    assert_valid_roundtrip(&pre, &res, 20);
}

#[test]
fn test_stress_mixed_polygons_and_circles_high_density() {
    let input = ProblemInput {
        l: 6000.0,
        w: 1500.0,
        pieces: vec![
            PieceSpec {
                id: "L_BRACKET".to_string(),
                quantity: 1,
                vertices: Some(vec![
                    [0.0, 0.0],
                    [260.0, 0.0],
                    [260.0, 65.0],
                    [70.0, 65.0],
                    [70.0, 210.0],
                    [0.0, 210.0],
                ]),
                radius: None,
            },
            PieceSpec {
                id: "U_CHANNEL".to_string(),
                quantity: 1,
                vertices: Some(vec![
                    [0.0, 0.0],
                    [220.0, 0.0],
                    [220.0, 170.0],
                    [165.0, 170.0],
                    [165.0, 55.0],
                    [55.0, 55.0],
                    [55.0, 170.0],
                    [0.0, 170.0],
                ]),
                radius: None,
            },
            PieceSpec {
                id: "CHEVRON".to_string(),
                quantity: 2,
                vertices: Some(vec![
                    [0.0, 0.0],
                    [170.0, 40.0],
                    [140.0, 140.0],
                    [75.0, 75.0],
                    [15.0, 120.0],
                ]),
                radius: None,
            },
            PieceSpec {
                id: "DISC_40".to_string(),
                quantity: 2,
                vertices: None,
                radius: Some(40.0),
            },
            PieceSpec {
                id: "DISC_85".to_string(),
                quantity: 1,
                vertices: None,
                radius: Some(85.0),
            },
            PieceSpec {
                id: "DISC_130".to_string(),
                quantity: 1,
                vertices: None,
                radius: Some(130.0),
            },
        ],
    };

    let pre = PreprocessedProblem::new(input).unwrap();
    let res = solve(
        &pre,
        &SolverConfig {
            time_limit: Duration::from_secs(5),
            threads: 4,
            seed: 42,
            ..SolverConfig::default()
        },
    )
    .unwrap();

    eprintln!(
        "[STRESS mixed_poly_circle] n={} util={:.2}% gap={:.4} t={:.2}s",
        res.report.n_sets,
        res.report.utilization * 100.0,
        res.report.min_pairwise_gap,
        res.elapsed.as_secs_f64()
    );
    assert_valid_roundtrip(&pre, &res, 8);
}

#[test]
fn test_stress_256_vertex_polygons() {
    let wavy_256: Vec<[f64; 2]> = (0..256)
        .map(|k| {
            let phi = 2.0 * PI * (k as f64) / 256.0;
            let r = 250.0 + 50.0 * (3.0 * phi).cos() + 30.0 * (5.0 * phi).sin();
            [r * phi.cos(), r * phi.sin()]
        })
        .collect();

    let dented_ellipse_256: Vec<[f64; 2]> = (0..256)
        .map(|k| {
            let phi = 2.0 * PI * (k as f64) / 256.0;
            let scale = 1.0 - 0.18 * (4.0 * phi).cos().max(0.0);
            [310.0 * scale * phi.cos(), 175.0 * scale * phi.sin()]
        })
        .collect();

    let input = ProblemInput {
        l: 6000.0,
        w: 1500.0,
        pieces: vec![
            PieceSpec {
                id: "WAVY_256".to_string(),
                quantity: 1,
                vertices: Some(wavy_256),
                radius: None,
            },
            PieceSpec {
                id: "DENTED_ELLIPSE_256".to_string(),
                quantity: 1,
                vertices: Some(dented_ellipse_256),
                radius: None,
            },
        ],
    };

    let pre = PreprocessedProblem::new(input).unwrap();
    let res = solve(
        &pre,
        &SolverConfig {
            time_limit: Duration::from_secs(6),
            threads: 4,
            seed: 42,
            ..SolverConfig::default()
        },
    )
    .unwrap();

    eprintln!(
        "[STRESS 256_verts] n={} util={:.2}% gap={:.4} t={:.2}s",
        res.report.n_sets,
        res.report.utilization * 100.0,
        res.report.min_pairwise_gap,
        res.elapsed.as_secs_f64()
    );
    assert_valid_roundtrip(&pre, &res, 5);
    assert!(
        res.elapsed < Duration::from_secs(10),
        "256-vertex solve took too long: {:?}",
        res.elapsed
    );
}

#[test]
fn test_stress_long_pieces_gt_1500mm_and_tilted_37deg() {
    let tilt = 37.0 * PI / 180.0;
    let rotate_all = |pts: &[[f64; 2]]| -> Vec<[f64; 2]> {
        pts.iter().map(|&p| transform_point(p, tilt, 0.0, 0.0)).collect()
    };

    // 2600 x 120 beam rotated 37 deg -> raw AABB height ~1660 mm > 1500, and 90-deg height ~2148 mm > 1500.
    // Only Axis4 / min_rect_angle alignment fits it horizontally in W = 1500 mm.
    let beam_tilted = rotate_all(&[[0.0, 0.0], [2600.0, 0.0], [2600.0, 120.0], [0.0, 120.0]]);
    let l_tilted = rotate_all(&[
        [0.0, 0.0],
        [420.0, 0.0],
        [420.0, 90.0],
        [90.0, 90.0],
        [90.0, 280.0],
        [0.0, 280.0],
    ]);

    let input = ProblemInput {
        l: 6000.0,
        w: 1500.0,
        pieces: vec![
            PieceSpec {
                id: "BEAM_2600_TILT37".to_string(),
                quantity: 1,
                vertices: Some(beam_tilted),
                radius: None,
            },
            PieceSpec {
                id: "L_CONCAVE_TILT37".to_string(),
                quantity: 2,
                vertices: Some(l_tilted),
                radius: None,
            },
            PieceSpec {
                id: "DISC_60".to_string(),
                quantity: 2,
                vertices: None,
                radius: Some(60.0),
            },
        ],
    };

    let pre = PreprocessedProblem::new(input).unwrap();
    let res = solve(
        &pre,
        &SolverConfig {
            time_limit: Duration::from_secs(5),
            threads: 4,
            seed: 42,
            ..SolverConfig::default()
        },
    )
    .unwrap();

    eprintln!(
        "[STRESS tilt37_gt1500] n={} util={:.2}% gap={:.4} t={:.2}s",
        res.report.n_sets,
        res.report.utilization * 100.0,
        res.report.min_pairwise_gap,
        res.elapsed.as_secs_f64()
    );
    assert_valid_roundtrip(&pre, &res, 2);
}

#[test]
fn test_stress_n_equals_0() {
    let cases = [
        (
            "oversized_square",
            PieceSpec {
                id: "TOO_WIDE_SQ".to_string(),
                quantity: 1,
                vertices: Some(vec![
                    [0.0, 0.0],
                    [1520.0, 0.0],
                    [1520.0, 1520.0],
                    [0.0, 1520.0],
                ]),
                radius: None,
            },
        ),
        (
            "oversized_circle",
            PieceSpec {
                id: "TOO_WIDE_CIRCLE".to_string(),
                quantity: 1,
                vertices: None,
                radius: Some(760.0),
            },
        ),
        (
            "overlong_bar",
            PieceSpec {
                id: "TOO_LONG_BAR".to_string(),
                quantity: 1,
                vertices: Some(vec![
                    [0.0, 0.0],
                    [6200.0, 0.0],
                    [6200.0, 40.0],
                    [0.0, 40.0],
                ]),
                radius: None,
            },
        ),
    ];

    for (label, spec) in cases {
        let input = ProblemInput {
            l: 6000.0,
            w: 1500.0,
            pieces: vec![spec],
        };
        let pre = PreprocessedProblem::new(input).unwrap();
        let res = solve(
            &pre,
            &SolverConfig {
                time_limit: Duration::from_secs(10),
                threads: 4,
                seed: 42,
                ..SolverConfig::default()
            },
        )
        .unwrap();

        eprintln!(
            "[STRESS n=0 {label}] n={} WA={:.1} t={:.4}s",
            res.report.n_sets,
            res.report.wa_mm2,
            res.elapsed.as_secs_f64()
        );
        assert!(res.report.valid);
        assert_eq!(res.report.n_sets, 0);
        assert!(res.solution.placements.is_empty());
        assert!((res.report.wa_mm2 - 9_000_000.0).abs() < 1e-6);
        assert!(
            res.elapsed < Duration::from_secs(2),
            "n=0 case {label} took too long: {:?}",
            res.elapsed
        );
        assert_valid_roundtrip(&pre, &res, 0);
    }
}

#[test]
fn test_stress_n_equals_1() {
    let input = ProblemInput {
        l: 6000.0,
        w: 1500.0,
        pieces: vec![PieceSpec {
            id: "BIG_PANEL".to_string(),
            quantity: 2,
            vertices: Some(vec![
                [0.0, 0.0],
                [2400.0, 0.0],
                [2400.0, 1100.0],
                [0.0, 1100.0],
            ]),
            radius: None,
        }],
    };

    let pre = PreprocessedProblem::new(input).unwrap();
    assert_eq!(pre.n_ub, 1);
    assert_eq!(pre.n_ub_eff, 1);

    let res = solve(
        &pre,
        &SolverConfig {
            time_limit: Duration::from_secs(30),
            threads: 4,
            seed: 42,
            ..SolverConfig::default()
        },
    )
    .unwrap();

    eprintln!(
        "[STRESS n=1] n={} util={:.2}% t={:.4}s",
        res.report.n_sets,
        res.report.utilization * 100.0,
        res.elapsed.as_secs_f64()
    );
    assert_eq!(res.report.n_sets, 1);
    assert!(
        res.elapsed < Duration::from_secs(3),
        "n=1 early exit took too long: {:?}",
        res.elapsed
    );
    assert_valid_roundtrip(&pre, &res, 1);
}

#[test]
fn test_stress_n_gt_50_high_multiplicity() {
    let input = ProblemInput {
        l: 6000.0,
        w: 1500.0,
        pieces: vec![
            PieceSpec {
                id: "R1".to_string(),
                quantity: 3,
                vertices: Some(vec![[0.0, 0.0], [160.0, 0.0], [160.0, 90.0], [0.0, 90.0]]),
                radius: None,
            },
            PieceSpec {
                id: "L1".to_string(),
                quantity: 2,
                vertices: Some(vec![
                    [0.0, 0.0],
                    [150.0, 0.0],
                    [150.0, 45.0],
                    [45.0, 45.0],
                    [45.0, 110.0],
                    [0.0, 110.0],
                ]),
                radius: None,
            },
            PieceSpec {
                id: "T1".to_string(),
                quantity: 3,
                vertices: Some(vec![[0.0, 0.0], [140.0, 0.0], [140.0, 95.0]]),
                radius: None,
            },
            PieceSpec {
                id: "C1".to_string(),
                quantity: 2,
                vertices: None,
                radius: Some(42.0),
            },
        ],
    };

    let pre = PreprocessedProblem::new(input).unwrap();
    let res = solve(
        &pre,
        &SolverConfig {
            time_limit: Duration::from_secs(12),
            threads: 4,
            seed: 42,
            ..SolverConfig::default()
        },
    )
    .unwrap();

    eprintln!(
        "[STRESS n>50] n={} ({} placements) util={:.2}% gap={:.4} t={:.2}s",
        res.report.n_sets,
        res.solution.placements.len(),
        res.report.utilization * 100.0,
        res.report.min_pairwise_gap,
        res.elapsed.as_secs_f64()
    );
    assert_valid_roundtrip(&pre, &res, 55);
    assert!(
        res.elapsed < Duration::from_secs(15),
        "n>50 stress test exceeded time budget: {:?}",
        res.elapsed
    );
}
