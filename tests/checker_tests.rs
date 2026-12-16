use std::f64::consts::PI;
use std::path::Path;

use nestforge::checker::{CheckerConfig, verify_solution};
use nestforge::export::format_solution_json;
use nestforge::geometry::transform_point;
use nestforge::model::{PieceSpec, Placement, ProblemInput, SolutionOutput};
use nestforge::preprocess::PreprocessedProblem;

fn docx_example_input() -> ProblemInput {
    serde_json::from_str(
        r#"{
            "L": 6000,
            "W": 1500,
            "pieces": [
                {"id": "R1", "quantity": 2, "vertices": [[0,0],[60,0],[60,80],[0,80]]},
                {"id": "C1", "quantity": 1, "radius": 50}
            ]
        }"#,
    )
    .unwrap()
}

fn l_shape_input() -> ProblemInput {
    ProblemInput {
        l: 6000.0,
        w: 1500.0,
        pieces: vec![
            PieceSpec {
                id: "L".to_string(),
                quantity: 1,
                // Asymmetric L-shape with notch [40, 200] x [40, 200]
                vertices: Some(vec![
                    [0.0, 0.0],
                    [200.0, 0.0],
                    [200.0, 40.0],
                    [40.0, 40.0],
                    [40.0, 200.0],
                    [0.0, 200.0],
                ]),
                radius: None,
            },
            PieceSpec {
                id: "S".to_string(),
                quantity: 1,
                vertices: Some(vec![
                    [0.0, 0.0],
                    [50.0, 0.0],
                    [50.0, 30.0],
                    [0.0, 30.0],
                ]),
                radius: None,
            },
        ],
    }
}

#[test]
fn test_docx_examples_n1_and_n2_and_json_roundtrip() {
    let input = docx_example_input();
    let sol_n1: SolutionOutput = serde_json::from_str(
        r#"{
            "placements": [
                {"set_id": 1, "piece_id": "R1", "vertices": [[0,0],[60,0],[60,80],[0,80]]},
                {"set_id": 1, "piece_id": "R1", "vertices": [[180,0],[180,60],[100,60],[100,0]]},
                {"set_id": 1, "piece_id": "C1", "center": [260, 50]}
            ]
        }"#,
    )
    .unwrap();

    let rep1 = verify_solution(&input, &sol_n1, &CheckerConfig::official());
    assert!(rep1.valid, "errors: {:?}", rep1.errors);
    assert_eq!(rep1.n_sets, 1);

    let sol_n2: SolutionOutput = serde_json::from_str(
        r#"{
            "placements": [
                {"set_id": 1, "piece_id": "R1", "vertices": [[0,0],[60,0],[60,80],[0,80]]},
                {"set_id": 1, "piece_id": "R1", "vertices": [[180,0],[180,60],[100,60],[100,0]]},
                {"set_id": 1, "piece_id": "C1", "center": [260, 50]},
                {"set_id": 2, "piece_id": "R1", "vertices": [[400,0],[460,0],[460,80],[400,80]]},
                {"set_id": 2, "piece_id": "R1", "vertices": [[580,0],[580,60],[500,60],[500,0]]},
                {"set_id": 2, "piece_id": "C1", "center": [660, 50]}
            ]
        }"#,
    )
    .unwrap();

    let formatted = format_solution_json(&sol_n2);
    let reparsed: SolutionOutput = serde_json::from_str(&formatted).unwrap();
    let rep2 = verify_solution(&input, &reparsed, &CheckerConfig::official());
    assert!(rep2.valid, "errors: {:?}", rep2.errors);
    assert_eq!(rep2.n_sets, 2);
    let expected_a_set = 2.0 * 4800.0 + PI * 2500.0;
    assert!((rep2.wa_mm2 - (9_000_000.0 - 2.0 * expected_a_set)).abs() < 1e-6);
}

#[test]
fn test_empty_placements_valid() {
    let input = docx_example_input();
    let sol = SolutionOutput { placements: vec![] };
    let rep = verify_solution(&input, &sol, &CheckerConfig::official());
    assert!(rep.valid);
    assert_eq!(rep.n_sets, 0);
    assert!((rep.wa_mm2 - 9_000_000.0).abs() < 1e-9);
}

#[test]
fn test_continuous_rotation_on_asymmetric_concave_polygon() {
    let input = ProblemInput {
        l: 6000.0,
        w: 1500.0,
        pieces: vec![PieceSpec {
            id: "P".to_string(),
            quantity: 1,
            vertices: Some(vec![
                [0.0, 0.0],
                [120.0, 0.0],
                [120.0, 30.0],
                [35.0, 30.0],
                [25.0, 90.0],
                [0.0, 75.0],
            ]),
            radius: None,
        }],
    };
    let orig = input.pieces[0].vertices.as_ref().unwrap();
    let theta = 1.23456789_f64;
    let placed: Vec<[f64; 2]> = orig
        .iter()
        .map(|&p| transform_point(p, theta, 800.0, 500.0))
        .collect();

    let sol = SolutionOutput {
        placements: vec![Placement {
            set_id: 1,
            piece_id: "P".to_string(),
            vertices: Some(placed),
            center: None,
        }],
    };
    let formatted = format_solution_json(&sol);
    let reparsed: SolutionOutput = serde_json::from_str(&formatted).unwrap();
    let rep = verify_solution(&input, &reparsed, &CheckerConfig::solver_strict());
    assert!(rep.valid, "errors: {:?}", rep.errors);
    assert!(rep.max_fit_err < 1e-8);
}

#[test]
fn test_concave_notch_gap_and_full_containment() {
    let input = l_shape_input();
    let l_verts = input.pieces[0].vertices.as_ref().unwrap().clone();

    // Pass at 1.0001 mm inside notch (x >= 41.0001, y >= 41.0001)
    let sol_pass = SolutionOutput {
        placements: vec![
            Placement {
                set_id: 1,
                piece_id: "L".to_string(),
                vertices: Some(l_verts.clone()),
                center: None,
            },
            Placement {
                set_id: 1,
                piece_id: "S".to_string(),
                vertices: Some(vec![
                    [41.0001, 41.0001],
                    [91.0001, 41.0001],
                    [91.0001, 71.0001],
                    [41.0001, 71.0001],
                ]),
                center: None,
            },
        ],
    };
    let rep_pass = verify_solution(&input, &sol_pass, &CheckerConfig::official());
    assert!(rep_pass.valid, "errors: {:?}", rep_pass.errors);
    assert!((rep_pass.min_pairwise_gap - 1.0001).abs() < 1e-6);

    // Fail at 0.999 mm gap
    let sol_fail_gap = SolutionOutput {
        placements: vec![
            Placement {
                set_id: 1,
                piece_id: "L".to_string(),
                vertices: Some(l_verts),
                center: None,
            },
            Placement {
                set_id: 1,
                piece_id: "S".to_string(),
                vertices: Some(vec![
                    [40.999, 41.5],
                    [90.999, 41.5],
                    [90.999, 71.5],
                    [40.999, 71.5],
                ]),
                center: None,
            },
        ],
    };
    let rep_fail_gap = verify_solution(&input, &sol_fail_gap, &CheckerConfig::official());
    assert!(!rep_fail_gap.valid);
    assert_eq!(rep_fail_gap.n_sets, 0);

    // Fail on full containment with zero edge intersections (big outer rect contains small rect)
    let contain_input = ProblemInput {
        l: 6000.0,
        w: 1500.0,
        pieces: vec![
            PieceSpec {
                id: "BIG".to_string(),
                quantity: 1,
                vertices: Some(vec![
                    [0.0, 0.0],
                    [200.0, 0.0],
                    [200.0, 200.0],
                    [0.0, 200.0],
                ]),
                radius: None,
            },
            PieceSpec {
                id: "SMALL".to_string(),
                quantity: 1,
                vertices: Some(vec![
                    [0.0, 0.0],
                    [20.0, 0.0],
                    [20.0, 20.0],
                    [0.0, 20.0],
                ]),
                radius: None,
            },
        ],
    };
    let sol_contain = SolutionOutput {
        placements: vec![
            Placement {
                set_id: 1,
                piece_id: "BIG".to_string(),
                vertices: Some(vec![
                    [0.0, 0.0],
                    [200.0, 0.0],
                    [200.0, 200.0],
                    [0.0, 200.0],
                ]),
                center: None,
            },
            Placement {
                set_id: 1,
                piece_id: "SMALL".to_string(),
                vertices: Some(vec![
                    [50.0, 50.0],
                    [70.0, 50.0],
                    [70.0, 70.0],
                    [50.0, 70.0],
                ]),
                center: None,
            },
        ],
    };
    let rep_contain = verify_solution(&contain_input, &sol_contain, &CheckerConfig::official());
    assert!(!rep_contain.valid);
}

#[test]
fn test_circle_circle_and_circle_polygon_gaps_and_containment() {
    let input = ProblemInput {
        l: 6000.0,
        w: 1500.0,
        pieces: vec![
            PieceSpec {
                id: "R".to_string(),
                quantity: 1,
                vertices: Some(vec![
                    [0.0, 0.0],
                    [200.0, 0.0],
                    [200.0, 200.0],
                    [0.0, 200.0],
                ]),
                radius: None,
            },
            PieceSpec {
                id: "C".to_string(),
                quantity: 2,
                vertices: None,
                radius: Some(30.0),
            },
        ],
    };

    // Pass at 1.0001 mm:
    // R at [0, 200] x [0, 200]
    // C1 at (231.0001, 50) -> gap to R = 231.0001 - 30 - 200 = 1.0001
    // C2 at (231.0001, 111.0001) -> gap to C1 = 61.0001 - 60 = 1.0001, gap to R = 1.0001
    let sol_pass = SolutionOutput {
        placements: vec![
            Placement {
                set_id: 1,
                piece_id: "R".to_string(),
                vertices: Some(vec![
                    [0.0, 0.0],
                    [200.0, 0.0],
                    [200.0, 200.0],
                    [0.0, 200.0],
                ]),
                center: None,
            },
            Placement {
                set_id: 1,
                piece_id: "C".to_string(),
                vertices: None,
                center: Some([231.0001, 50.0]),
            },
            Placement {
                set_id: 1,
                piece_id: "C".to_string(),
                vertices: None,
                center: Some([231.0001, 111.0001]),
            },
        ],
    };
    let rep_pass = verify_solution(&input, &sol_pass, &CheckerConfig::official());
    assert!(rep_pass.valid, "errors: {:?}", rep_pass.errors);

    // Fail at 0.999 mm between circles
    let mut sol_fail_cc = sol_pass.clone();
    sol_fail_cc.placements[2].center = Some([231.0001, 110.999]);
    assert!(!verify_solution(&input, &sol_fail_cc, &CheckerConfig::official()).valid);

    // Fail at 0.999 mm between circle and polygon
    let mut sol_fail_cp = sol_pass.clone();
    sol_fail_cp.placements[1].center = Some([230.999, 50.0]);
    assert!(!verify_solution(&input, &sol_fail_cp, &CheckerConfig::official()).valid);

    // Fail when circle center is strictly inside polygon
    let mut sol_inside = sol_pass;
    sol_inside.placements[1].center = Some([100.0, 100.0]);
    assert!(!verify_solution(&input, &sol_inside, &CheckerConfig::official()).valid);
}

#[test]
fn test_fabric_boundaries_touching_allowed_and_out_of_bounds_rejected() {
    let input = ProblemInput {
        l: 6000.0,
        w: 1500.0,
        pieces: vec![
            PieceSpec {
                id: "R".to_string(),
                quantity: 2,
                vertices: Some(vec![
                    [0.0, 0.0],
                    [100.0, 0.0],
                    [100.0, 100.0],
                    [0.0, 100.0],
                ]),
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

    // Touching x=0, y=0, x=6000, y=1500 with zero gap to boundary
    let sol_touch = SolutionOutput {
        placements: vec![
            Placement {
                set_id: 1,
                piece_id: "R".to_string(),
                vertices: Some(vec![
                    [0.0, 0.0],
                    [100.0, 0.0],
                    [100.0, 100.0],
                    [0.0, 100.0],
                ]),
                center: None,
            },
            Placement {
                set_id: 1,
                piece_id: "R".to_string(),
                vertices: Some(vec![
                    [5900.0, 1400.0],
                    [6000.0, 1400.0],
                    [6000.0, 1500.0],
                    [5900.0, 1500.0],
                ]),
                center: None,
            },
            Placement {
                set_id: 1,
                piece_id: "C".to_string(),
                vertices: None,
                center: Some([50.0, 1450.0]),
            },
            Placement {
                set_id: 1,
                piece_id: "C".to_string(),
                vertices: None,
                center: Some([5950.0, 50.0]),
            },
        ],
    };
    let rep_touch = verify_solution(&input, &sol_touch, &CheckerConfig::official());
    assert!(rep_touch.valid, "errors: {:?}", rep_touch.errors);
    assert!(rep_touch.min_edge_clearance.abs() < 1e-9);

    // Out of bounds by 1e-4 mm (> 1e-6)
    let mut sol_oob = sol_touch.clone();
    sol_oob.placements[2].center = Some([49.9999, 1450.0]);
    assert!(!verify_solution(&input, &sol_oob, &CheckerConfig::official()).valid);
}

#[test]
fn test_rigid_transform_and_set_completeness_rejections() {
    let input = ProblemInput {
        l: 6000.0,
        w: 1500.0,
        pieces: vec![
            PieceSpec {
                id: "A".to_string(),
                quantity: 1,
                vertices: Some(vec![
                    [0.0, 0.0],
                    [100.0, 0.0],
                    [100.0, 40.0],
                    [30.0, 40.0],
                    [30.0, 90.0],
                    [0.0, 90.0],
                ]),
                radius: None,
            },
            PieceSpec {
                id: "C".to_string(),
                quantity: 1,
                vertices: None,
                radius: Some(25.0),
            },
        ],
    };
    let orig = input.pieces[0].vertices.as_ref().unwrap().clone();

    // 1. Missing vertex
    let sol_missing_v = SolutionOutput {
        placements: vec![
            Placement {
                set_id: 1,
                piece_id: "A".to_string(),
                vertices: Some(orig[..5].to_vec()),
                center: None,
            },
            Placement {
                set_id: 1,
                piece_id: "C".to_string(),
                vertices: None,
                center: Some([500.0, 500.0]),
            },
        ],
    };
    assert!(!verify_solution(&input, &sol_missing_v, &CheckerConfig::official()).valid);

    // 2. Cyclic vertex shift (wrong order)
    let mut shifted = orig.clone();
    shifted.rotate_left(1);
    let sol_shifted = SolutionOutput {
        placements: vec![
            Placement {
                set_id: 1,
                piece_id: "A".to_string(),
                vertices: Some(shifted),
                center: None,
            },
            Placement {
                set_id: 1,
                piece_id: "C".to_string(),
                vertices: None,
                center: Some([500.0, 500.0]),
            },
        ],
    };
    assert!(!verify_solution(&input, &sol_shifted, &CheckerConfig::official()).valid);

    // 3. Mirrored (reflected across x-axis + shifted into sheet)
    let reflected: Vec<[f64; 2]> = orig.iter().map(|&[x, y]| [x + 10.0, 200.0 - y]).collect();
    let sol_reflected = SolutionOutput {
        placements: vec![
            Placement {
                set_id: 1,
                piece_id: "A".to_string(),
                vertices: Some(reflected),
                center: None,
            },
            Placement {
                set_id: 1,
                piece_id: "C".to_string(),
                vertices: None,
                center: Some([500.0, 500.0]),
            },
        ],
    };
    assert!(!verify_solution(&input, &sol_reflected, &CheckerConfig::official()).valid);

    // 4. Scaled (1.01x)
    let scaled: Vec<[f64; 2]> = orig.iter().map(|&[x, y]| [x * 1.01, y * 1.01]).collect();
    let sol_scaled = SolutionOutput {
        placements: vec![
            Placement {
                set_id: 1,
                piece_id: "A".to_string(),
                vertices: Some(scaled),
                center: None,
            },
            Placement {
                set_id: 1,
                piece_id: "C".to_string(),
                vertices: None,
                center: Some([500.0, 500.0]),
            },
        ],
    };
    assert!(!verify_solution(&input, &sol_scaled, &CheckerConfig::official()).valid);

    // 5. Single vertex perturbed by 2e-6 mm (> eps)
    let mut perturbed = orig.clone();
    perturbed[0][0] += 5e-6;
    let sol_perturbed = SolutionOutput {
        placements: vec![
            Placement {
                set_id: 1,
                piece_id: "A".to_string(),
                vertices: Some(perturbed),
                center: None,
            },
            Placement {
                set_id: 1,
                piece_id: "C".to_string(),
                vertices: None,
                center: Some([500.0, 500.0]),
            },
        ],
    };
    assert!(!verify_solution(&input, &sol_perturbed, &CheckerConfig::official()).valid);

    // 6. Incomplete set (missing C)
    let sol_incomplete = SolutionOutput {
        placements: vec![Placement {
            set_id: 1,
            piece_id: "A".to_string(),
            vertices: Some(orig.clone()),
            center: None,
        }],
    };
    assert!(!verify_solution(&input, &sol_incomplete, &CheckerConfig::official()).valid);

    // 7. Extra piece in set
    let sol_extra = SolutionOutput {
        placements: vec![
            Placement {
                set_id: 1,
                piece_id: "A".to_string(),
                vertices: Some(orig.clone()),
                center: None,
            },
            Placement {
                set_id: 1,
                piece_id: "C".to_string(),
                vertices: None,
                center: Some([500.0, 500.0]),
            },
            Placement {
                set_id: 1,
                piece_id: "C".to_string(),
                vertices: None,
                center: Some([700.0, 500.0]),
            },
        ],
    };
    assert!(!verify_solution(&input, &sol_extra, &CheckerConfig::official()).valid);

    // 8. Negative set_id
    let sol_neg_set = SolutionOutput {
        placements: vec![
            Placement {
                set_id: -1,
                piece_id: "A".to_string(),
                vertices: Some(orig),
                center: None,
            },
            Placement {
                set_id: -1,
                piece_id: "C".to_string(),
                vertices: None,
                center: Some([500.0, 500.0]),
            },
        ],
    };
    assert!(!verify_solution(&input, &sol_neg_set, &CheckerConfig::official()).valid);

    // 9. Wrong shape field (center on polygon)
    let sol_wrong_field = SolutionOutput {
        placements: vec![
            Placement {
                set_id: 1,
                piece_id: "A".to_string(),
                vertices: None,
                center: Some([100.0, 100.0]),
            },
            Placement {
                set_id: 1,
                piece_id: "C".to_string(),
                vertices: None,
                center: Some([500.0, 500.0]),
            },
        ],
    };
    assert!(!verify_solution(&input, &sol_wrong_field, &CheckerConfig::official()).valid);
}

#[test]
fn test_preprocess_matches_val_benchmark_30_metrics() {
    let cases = [
        ("set_000622.json", 1_166_689.916, 27_292.338, 7usize, 7usize),
        ("set_000749.json", 210_781.997, 9_297.025, 42usize, 41usize),
        ("set_000902.json", 472_707.936, 16_174.675, 19usize, 18usize),
    ];
    let candidate_dirs = [
        Path::new("train"),
        Path::new("../dataset/train"),
        Path::new("dataset/dataset"),
        Path::new(r"d:\Project\Hackathon\dataset\train"),
    ];
    let Some(dataset_dir) = candidate_dirs
        .into_iter()
        .find(|d| d.join("set_000622.json").is_file())
    else {
        return;
    };
    for (fname, exp_a, exp_p, exp_ub, exp_ub_eff) in cases {
        let p = dataset_dir.join(fname);
        let input = ProblemInput::from_file(&p).unwrap();
        let pre = PreprocessedProblem::new(input).unwrap();
        assert!(
            (pre.a_set - exp_a).abs() < 0.05,
            "{fname}: a_set {} != {exp_a}",
            pre.a_set
        );
        assert!(
            (pre.p_set - exp_p).abs() < 0.05,
            "{fname}: p_set {} != {exp_p}",
            pre.p_set
        );
        assert_eq!(pre.n_ub, exp_ub, "{fname}: n_ub mismatch");
        assert_eq!(pre.n_ub_eff, exp_ub_eff, "{fname}: n_ub_eff mismatch");
    }
}
