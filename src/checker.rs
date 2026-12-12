use std::collections::{BTreeMap, HashMap};
use std::f64::consts::PI;

use crate::geometry::{
    Aabb, circle_to_circle_dist, circle_to_polygon_dist, fit_rigid_transform, polygon_area,
    polygon_to_polygon_dist,
};
use crate::model::{PieceShape, ProblemInput, SolutionOutput};

#[derive(Debug, Clone, Copy)]
pub struct CheckerConfig {
    pub eps: f64,
    pub min_gap: f64,
    pub max_fit_err: f64,
    pub edge_eps: f64,
}

impl CheckerConfig {
    pub fn official() -> Self {
        Self {
            eps: 1e-6,
            min_gap: 1.0,
            max_fit_err: 1e-6,
            edge_eps: 1e-6,
        }
    }

    pub fn solver_strict() -> Self {
        Self {
            eps: 0.0,
            min_gap: 1.0001,
            max_fit_err: 1e-8,
            edge_eps: 1e-9,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CheckReport {
    pub valid: bool,
    pub n_sets: usize,
    pub wa_mm2: f64,
    pub utilization: f64,
    pub max_fit_err: f64,
    pub min_edge_clearance: f64,
    pub min_pairwise_gap: f64,
    pub errors: Vec<String>,
}

enum FittedGeometry {
    Polygon { verts: Vec<[f64; 2]> },
    Circle { center: [f64; 2], radius: f64 },
}

struct FittedItem {
    placement_idx: usize,
    set_id: i64,
    piece_id: String,
    aabb: Aabb,
    geom: FittedGeometry,
}

pub fn verify_solution(
    input: &ProblemInput,
    output: &SolutionOutput,
    cfg: &CheckerConfig,
) -> CheckReport {
    let sheet_area = input.l * input.w;
    if let Err(e) = input.validate() {
        return CheckReport {
            valid: false,
            n_sets: 0,
            wa_mm2: sheet_area,
            utilization: 0.0,
            max_fit_err: f64::INFINITY,
            min_edge_clearance: f64::NEG_INFINITY,
            min_pairwise_gap: 0.0,
            errors: vec![format!("invalid input problem: {e}")],
        };
    }

    if output.placements.is_empty() {
        return CheckReport {
            valid: true,
            n_sets: 0,
            wa_mm2: sheet_area,
            utilization: 0.0,
            max_fit_err: 0.0,
            min_edge_clearance: f64::INFINITY,
            min_pairwise_gap: f64::INFINITY,
            errors: Vec::new(),
        };
    }

    let mut errors = Vec::new();
    let mut piece_map = HashMap::with_capacity(input.pieces.len());
    let mut a_set = 0.0_f64;
    for (idx, spec) in input.pieces.iter().enumerate() {
        let shape = spec.shape().expect("validated input");
        let area = match &shape {
            PieceShape::Polygon(verts) => polygon_area(verts),
            PieceShape::Circle { radius } => PI * radius * radius,
        };
        a_set += (spec.quantity as f64) * area;
        piece_map.insert(spec.id.as_str(), (idx, spec.quantity, shape));
    }

    let mut set_counts: BTreeMap<i64, Vec<usize>> = BTreeMap::new();
    let mut fitted_items: Vec<FittedItem> = Vec::with_capacity(output.placements.len());
    let mut max_fit_err = 0.0_f64;
    let mut min_edge_clearance = f64::INFINITY;

    for (p_idx, pl) in output.placements.iter().enumerate() {
        if pl.set_id < 0 {
            errors.push(format!(
                "placement[{p_idx}] ('{}') has negative set_id={}",
                pl.piece_id, pl.set_id
            ));
        }

        let Some(&(type_idx, _, ref shape)) = piece_map.get(pl.piece_id.as_str()) else {
            errors.push(format!(
                "placement[{p_idx}] references unknown piece_id '{}'",
                pl.piece_id
            ));
            continue;
        };

        let counts = set_counts
            .entry(pl.set_id)
            .or_insert_with(|| vec![0usize; input.pieces.len()]);
        counts[type_idx] += 1;

        match shape {
            PieceShape::Polygon(orig_verts) => {
                if pl.center.is_some() {
                    errors.push(format!(
                        "placement[{p_idx}] ('{}') is a polygon but has 'center'",
                        pl.piece_id
                    ));
                }
                let Some(sub_verts) = &pl.vertices else {
                    errors.push(format!(
                        "placement[{p_idx}] ('{}') is missing 'vertices'",
                        pl.piece_id
                    ));
                    continue;
                };
                if sub_verts.len() != orig_verts.len() {
                    errors.push(format!(
                        "placement[{p_idx}] ('{}') vertex count mismatch: expected {}, got {}",
                        pl.piece_id,
                        orig_verts.len(),
                        sub_verts.len()
                    ));
                    continue;
                }
                let Some(fit) = fit_rigid_transform(orig_verts, sub_verts) else {
                    errors.push(format!(
                        "placement[{p_idx}] ('{}') failed rigid fit (non-finite or degenerate)",
                        pl.piece_id
                    ));
                    continue;
                };
                max_fit_err = max_fit_err.max(fit.max_err);
                if fit.max_err > cfg.max_fit_err {
                    errors.push(format!(
                        "placement[{p_idx}] ('{}') rigid fit error {:.3e} > {:.3e}",
                        pl.piece_id, fit.max_err, cfg.max_fit_err
                    ));
                }

                // Official `.docx` spec checks boundaries & separation on the fitted exact rigid copy.
                let aabb = Aabb::from_points(&fit.fitted_vertices);
                let clearance = aabb
                    .x_min
                    .min(input.l - aabb.x_max)
                    .min(aabb.y_min)
                    .min(input.w - aabb.y_max);
                min_edge_clearance = min_edge_clearance.min(clearance);
                if aabb.x_min < -cfg.edge_eps
                    || aabb.x_max > input.l + cfg.edge_eps
                    || aabb.y_min < -cfg.edge_eps
                    || aabb.y_max > input.w + cfg.edge_eps
                {
                    errors.push(format!(
                        "placement[{p_idx}] ('{}') out of sheet bounds: x=[{:.6}, {:.6}], y=[{:.6}, {:.6}]",
                        pl.piece_id, aabb.x_min, aabb.x_max, aabb.y_min, aabb.y_max
                    ));
                }

                fitted_items.push(FittedItem {
                    placement_idx: p_idx,
                    set_id: pl.set_id,
                    piece_id: pl.piece_id.clone(),
                    aabb,
                    geom: FittedGeometry::Polygon {
                        verts: fit.fitted_vertices,
                    },
                });
            }
            PieceShape::Circle { radius } => {
                if pl.vertices.is_some() {
                    errors.push(format!(
                        "placement[{p_idx}] ('{}') is a circle but has 'vertices'",
                        pl.piece_id
                    ));
                }
                let Some(center) = pl.center else {
                    errors.push(format!(
                        "placement[{p_idx}] ('{}') is missing 'center'",
                        pl.piece_id
                    ));
                    continue;
                };
                if !center[0].is_finite() || !center[1].is_finite() {
                    errors.push(format!(
                        "placement[{p_idx}] ('{}') circle center is not finite",
                        pl.piece_id
                    ));
                    continue;
                }

                let aabb = Aabb::from_circle(center, *radius);
                let clearance = aabb
                    .x_min
                    .min(input.l - aabb.x_max)
                    .min(aabb.y_min)
                    .min(input.w - aabb.y_max);
                min_edge_clearance = min_edge_clearance.min(clearance);
                if aabb.x_min < -cfg.edge_eps
                    || aabb.x_max > input.l + cfg.edge_eps
                    || aabb.y_min < -cfg.edge_eps
                    || aabb.y_max > input.w + cfg.edge_eps
                {
                    errors.push(format!(
                        "placement[{p_idx}] ('{}') circle out of sheet bounds: center=({:.6}, {:.6}), r={}",
                        pl.piece_id, center[0], center[1], radius
                    ));
                }

                fitted_items.push(FittedItem {
                    placement_idx: p_idx,
                    set_id: pl.set_id,
                    piece_id: pl.piece_id.clone(),
                    aabb,
                    geom: FittedGeometry::Circle {
                        center,
                        radius: *radius,
                    },
                });
            }
        }
    }

    for (set_id, counts) in &set_counts {
        for (idx, spec) in input.pieces.iter().enumerate() {
            if counts[idx] != spec.quantity {
                errors.push(format!(
                    "set_id={set_id} piece '{}' count mismatch: expected {}, got {}",
                    spec.id, spec.quantity, counts[idx]
                ));
            }
        }
    }

    // Sweep-and-prune by AABB x_min for O(N log N + nearby pairs) exact pairwise gap check.
    fitted_items.sort_by(|a, b| a.aabb.x_min.total_cmp(&b.aabb.x_min));
    let broad_cutoff = cfg.min_gap + 1e-3;
    let required_dist = cfg.min_gap - cfg.eps;
    let mut min_pairwise_gap = f64::INFINITY;

    for i in 0..fitted_items.len() {
        let a = &fitted_items[i];
        for j in (i + 1)..fitted_items.len() {
            let b = &fitted_items[j];
            if b.aabb.x_min - a.aabb.x_max >= broad_cutoff {
                break;
            }
            if a.aabb.min_distance(&b.aabb) >= broad_cutoff {
                continue;
            }
            let dist = match (&a.geom, &b.geom) {
                (
                    FittedGeometry::Polygon { verts: va },
                    FittedGeometry::Polygon { verts: vb },
                ) => polygon_to_polygon_dist(va, vb),
                (
                    FittedGeometry::Circle {
                        center: ca,
                        radius: ra,
                    },
                    FittedGeometry::Circle {
                        center: cb,
                        radius: rb,
                    },
                ) => circle_to_circle_dist(*ca, *ra, *cb, *rb),
                (
                    FittedGeometry::Circle { center, radius },
                    FittedGeometry::Polygon { verts },
                )
                | (
                    FittedGeometry::Polygon { verts },
                    FittedGeometry::Circle { center, radius },
                ) => circle_to_polygon_dist(*center, *radius, verts),
            };
            min_pairwise_gap = min_pairwise_gap.min(dist);
            if dist < required_dist {
                errors.push(format!(
                    "gap violation between placement[{}] (set {}, '{}') and placement[{}] (set {}, '{}'): dist={:.7} < {:.7}",
                    a.placement_idx,
                    a.set_id,
                    a.piece_id,
                    b.placement_idx,
                    b.set_id,
                    b.piece_id,
                    dist,
                    required_dist
                ));
            }
        }
    }

    if errors.is_empty() {
        let n_sets = set_counts.len();
        let used = (n_sets as f64) * a_set;
        CheckReport {
            valid: true,
            n_sets,
            wa_mm2: sheet_area - used,
            utilization: used / sheet_area,
            max_fit_err,
            min_edge_clearance,
            min_pairwise_gap,
            errors,
        }
    } else {
        CheckReport {
            valid: false,
            n_sets: 0,
            wa_mm2: sheet_area,
            utilization: 0.0,
            max_fit_err,
            min_edge_clearance,
            min_pairwise_gap,
            errors,
        }
    }
}
