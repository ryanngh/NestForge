//! Step 1: Fast Constructive Placer (2-tier CDE BLF + warm-start + multi-order + binary search).

use std::cell::RefCell;
use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, PI};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::Result;
use jagua_rs::collision_detection::CDEngine;
use jagua_rs::collision_detection::hazards::filter::NoFilter;
use jagua_rs::entities::{Item, PItemKey};
use jagua_rs::geometry::DTransformation;
use jagua_rs::geometry::geo_traits::TransformableFrom;
use jagua_rs::geometry::primitives::{Point, Rect, SPolygon};
use jagua_rs::probs::spp::entities::{SPInstance, SPPlacement, SPProblem, SPSolution};
use rayon::prelude::*;

use crate::checker::{CheckReport, CheckerConfig, verify_solution};
use crate::export::{build_solution_output, extract_poses_from_jagua_solution};
use crate::model::{PieceShape, SolutionOutput};
use crate::preprocess::{PreprocessedProblem, default_cde_config};
use crate::solver::rng::FastRng;

thread_local! {
    static CANCEL: RefCell<Option<Arc<AtomicBool>>> = const { RefCell::new(None) };
}

pub fn set_cancel_flag(flag: Option<Arc<AtomicBool>>) {
    CANCEL.with(|c| *c.borrow_mut() = flag);
}

pub struct CancelGuard;

impl Drop for CancelGuard {
    fn drop(&mut self) {
        set_cancel_flag(None);
    }
}

pub fn bind_cancel_flag(flag: Option<Arc<AtomicBool>>) -> CancelGuard {
    set_cancel_flag(flag);
    CancelGuard
}

#[inline]
pub fn cancelled() -> bool {
    CANCEL.with(|c| c.borrow().as_ref().is_some_and(|f| f.load(Ordering::Relaxed)))
}

#[inline]
pub fn should_abort(deadline: Option<Instant>) -> bool {
    cancelled() || deadline.is_some_and(|d| Instant::now() >= d)
}

pub const EPS_IN: f32 = 2e-3;
const TWO_PI: f32 = 2.0 * PI;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RotationPolicy {
    Step90,
    Axis4,
    Axis8,
    Continuous3D,
}

#[derive(Debug, Clone, Copy)]
pub struct RotatedAngle {
    pub theta: f32,
    pub rot_bbox: Rect,
}

#[derive(Debug, Clone)]
pub struct PieceOrientCache {
    pub angles_by_type: Vec<Vec<RotatedAngle>>,
    pub is_circle: Vec<bool>,
    pub diam_by_type: Vec<f32>,
    pub min_dim_by_type: Vec<f32>,
    pub area_by_type: Vec<f32>,
    pub hull_area_by_type: Vec<f32>,
}

impl PieceOrientCache {
    pub fn build(pre: &PreprocessedProblem, instance: &SPInstance, policy: RotationPolicy) -> Self {
        let w_jagua = pre.w_jagua_case_a();
        let l_target = pre.l_target_case_a();
        let n_types = pre.pieces.len();
        let mut angles_by_type = Vec::with_capacity(n_types);
        let mut is_circle = Vec::with_capacity(n_types);
        let mut diam_by_type = Vec::with_capacity(n_types);
        let mut min_dim_by_type = Vec::with_capacity(n_types);
        let mut area_by_type = Vec::with_capacity(n_types);
        let mut hull_area_by_type = Vec::with_capacity(n_types);

        for (idx, piece) in pre.pieces.iter().enumerate() {
            let item = instance.item(idx);
            let shape_cd = item.shape_cd();
            let circle = matches!(piece.shape, PieceShape::Circle { .. });
            is_circle.push(circle);
            diam_by_type.push(shape_cd.diameter());
            let sb = shape_cd.bbox();
            min_dim_by_type.push(sb.width().min(sb.height()).max(1.0));
            area_by_type.push(item.area());
            hull_area_by_type.push(shape_cd.surrogate().convex_hull_area);

            let raw_angles: Vec<f32> = if circle {
                vec![0.0]
            } else {
                let theta0 = (piece.min_rect_angle as f32).rem_euclid(TWO_PI);
                match policy {
                    RotationPolicy::Step90 => vec![0.0, FRAC_PI_2, PI, 3.0 * FRAC_PI_2],
                    RotationPolicy::Axis4 => vec![
                        theta0,
                        (theta0 + FRAC_PI_2).rem_euclid(TWO_PI),
                        (theta0 + PI).rem_euclid(TWO_PI),
                        (theta0 + 3.0 * FRAC_PI_2).rem_euclid(TWO_PI),
                    ],
                    RotationPolicy::Axis8 | RotationPolicy::Continuous3D => (0..8)
                        .map(|k| ((k as f32) * FRAC_PI_4).rem_euclid(TWO_PI))
                        .collect(),
                }
            };

            let fits_sheet = |rot_bbox: Rect| -> bool {
                rot_bbox.height() + 2.0 * EPS_IN <= w_jagua
                    && rot_bbox.width() + 2.0 * EPS_IN <= l_target
            };

            let filter_angles = |angles: &[f32]| -> Vec<RotatedAngle> {
                angles
                    .iter()
                    .copied()
                    .filter_map(|theta| {
                        let rot_bbox = rotated_bbox_fast(shape_cd, theta);
                        if fits_sheet(rot_bbox) {
                            Some(RotatedAngle { theta, rot_bbox })
                        } else {
                            None
                        }
                    })
                    .collect()
            };

            let mut valid = filter_angles(&raw_angles);

            if valid.is_empty() && !circle {
                // Per-piece fallback: align to minimum rotated rectangle (handles tilted > 1500 mm beams).
                let theta0 = (piece.min_rect_angle as f32).rem_euclid(TWO_PI);
                let aligned = match policy {
                    RotationPolicy::Axis8 | RotationPolicy::Continuous3D => (0..8)
                        .map(|k| (theta0 + (k as f32) * FRAC_PI_4).rem_euclid(TWO_PI))
                        .collect::<Vec<_>>(),
                    _ => vec![
                        theta0,
                        (theta0 + PI).rem_euclid(TWO_PI),
                        (theta0 + FRAC_PI_2).rem_euclid(TWO_PI),
                        (theta0 + 3.0 * FRAC_PI_2).rem_euclid(TWO_PI),
                    ],
                };
                valid = filter_angles(&aligned);
            }

            if valid.is_empty() && !circle {
                // Final fallback for diagonal-only rods & extreme aspect ratios:
                // probe exact diagonal angles around atan2(w_jagua, l_target) plus a fine 0.25-deg scan.
                let theta0 = (piece.min_rect_angle as f32).rem_euclid(TWO_PI);
                let diag_ang = w_jagua.atan2(l_target);
                let mut candidates: Vec<RotatedAngle> = Vec::new();
                let mut push_cand = |raw_th: f32| {
                    let theta = raw_th.rem_euclid(TWO_PI);
                    if candidates.iter().any(|ra| {
                        let d = (ra.theta - theta).abs();
                        d.min(TWO_PI - d) < 0.008
                    }) {
                        return;
                    }
                    let rot_bbox = rotated_bbox_fast(shape_cd, theta);
                    if fits_sheet(rot_bbox) {
                        candidates.push(RotatedAngle { theta, rot_bbox });
                    }
                };
                for base in [0.0_f32, theta0] {
                    for off_deg in [0.0_f32, 0.25, 0.5, 1.0, 1.5, 2.0] {
                        let a = (diag_ang - off_deg.to_radians()).max(0.0);
                        for signed in [base + a, base - a] {
                            push_cand(signed);
                            push_cand(signed + PI);
                        }
                    }
                }
                for k in 0..720 {
                    let th = (k as f32) * (PI / 720.0);
                    let rot_bbox = rotated_bbox_fast(shape_cd, th);
                    if fits_sheet(rot_bbox) {
                        push_cand(th);
                        push_cand(th + PI);
                    }
                }
                // Keep up to 16 tightest-height orientations (ensuring diagonal rods pack densely & fast).
                candidates.sort_by(|a, b| {
                    a.rot_bbox
                        .height()
                        .total_cmp(&b.rot_bbox.height())
                        .then_with(|| a.rot_bbox.width().total_cmp(&b.rot_bbox.width()))
                });
                candidates.truncate(16);
                valid = candidates;
            }

            angles_by_type.push(valid);
        }

        Self {
            angles_by_type,
            is_circle,
            diam_by_type,
            min_dim_by_type,
            area_by_type,
            hull_area_by_type,
        }
    }

    #[inline]
    pub fn closest_allowed_angle(&self, type_idx: usize, theta: f32, policy: RotationPolicy) -> f32 {
        if self.is_circle[type_idx] {
            return 0.0;
        }
        let norm = theta.rem_euclid(TWO_PI);
        if policy == RotationPolicy::Continuous3D {
            return norm;
        }
        let angs = &self.angles_by_type[type_idx];
        if angs.is_empty() {
            return norm;
        }
        let mut best_th = angs[0].theta;
        let mut best_diff = f32::INFINITY;
        for ra in angs {
            let d = (ra.theta - norm).abs();
            let diff = d.min(TWO_PI - d);
            if diff < best_diff {
                best_diff = diff;
                best_th = ra.theta;
            }
        }
        best_th
    }

    /// Clones this orientation cache and injects extra candidate angles per piece type
    /// (e.g., optimal oblique interlocking angles discovered by pairwise tiling search).
    pub fn with_extra_angles(
        &self,
        pre: &PreprocessedProblem,
        instance: &SPInstance,
        extra_by_type: &[Vec<f32>],
    ) -> Self {
        let w_jagua = pre.w_jagua_case_a();
        let l_target = pre.l_target_case_a();
        let mut out = self.clone();
        for (t, extras) in extra_by_type.iter().enumerate() {
            if t >= out.angles_by_type.len() || out.is_circle[t] || extras.is_empty() {
                continue;
            }
            let shape_cd = instance.item(t).shape_cd();
            let list = &mut out.angles_by_type[t];
            for &raw_th in extras {
                let th = raw_th.rem_euclid(TWO_PI);
                let dup = list.iter().any(|ra| {
                    let d = (ra.theta - th).abs();
                    d.min(TWO_PI - d) < 0.03
                });
                if dup {
                    continue;
                }
                let rot_bbox = rotated_bbox_fast(shape_cd, th);
                if rot_bbox.height() + 2.0 * EPS_IN <= w_jagua
                    && rot_bbox.width() + 2.0 * EPS_IN <= l_target
                {
                    list.push(RotatedAngle { theta: th, rot_bbox });
                }
            }
        }
        out
    }
}

#[inline]
pub fn rotated_bbox_fast(shape: &SPolygon, theta: f32) -> Rect {
    let (s, c) = theta.sin_cos();
    let verts = shape.vertices();
    let hull_indices = &shape.surrogate().convex_hull_indices;

    let mut x_min = f32::INFINITY;
    let mut y_min = f32::INFINITY;
    let mut x_max = f32::NEG_INFINITY;
    let mut y_max = f32::NEG_INFINITY;

    if hull_indices.is_empty() {
        for &Point(px, py) in verts {
            let rx = c * px - s * py;
            let ry = s * px + c * py;
            x_min = x_min.min(rx);
            y_min = y_min.min(ry);
            x_max = x_max.max(rx);
            y_max = y_max.max(ry);
        }
    } else {
        for &idx in hull_indices {
            let Point(px, py) = verts[idx];
            let rx = c * px - s * py;
            let ry = s * px + c * py;
            x_min = x_min.min(rx);
            y_min = y_min.min(ry);
            x_max = x_max.max(rx);
            y_max = y_max.max(ry);
        }
    }

    Rect {
        x_min,
        y_min,
        x_max,
        y_max,
    }
}

#[inline]
pub fn translation_bounds(rot_bbox: Rect, l_cur: f32, w_jagua: f32) -> Option<(f32, f32, f32, f32)> {
    let tx_min = -rot_bbox.x_min + EPS_IN;
    let tx_max = l_cur - rot_bbox.x_max - EPS_IN;
    let ty_min = -rot_bbox.y_min + EPS_IN;
    let ty_max = w_jagua - rot_bbox.y_max - EPS_IN;
    if tx_min <= tx_max && ty_min <= ty_max {
        Some((tx_min, tx_max, ty_min, ty_max))
    } else {
        None
    }
}

#[derive(Debug, Clone, Copy)]
pub enum OrderStrategy {
    ConvexHullAreaDesc,
    AreaDesc,
    PerimeterDesc,
    DiameterDesc,
    ConcaveFirst,
    Jittered(u64),
}

#[derive(Debug, Clone, Copy)]
pub enum VerticalBias {
    BottomLeft,
    TopLeft,
    Alternating,
}

#[derive(Debug, Clone, Copy)]
pub enum BlfObjective {
    MinXMax,
    MinXMin,
}

#[inline]
fn is_pose_collision_free(
    cde: &CDEngine,
    base_shape: &SPolygon,
    scratch: &mut SPolygon,
    theta: f32,
    tx: f32,
    ty: f32,
) -> bool {
    let transf = DTransformation::new(theta, (tx, ty)).compose();
    if cde.detect_surrogate_collision(base_shape.surrogate(), &transf, &NoFilter) {
        return false;
    }
    scratch.transform_from(base_shape, &transf);
    !cde.detect_poly_collision(scratch, &NoFilter)
}

#[inline]
fn build_y_grid(ty_min: f32, ty_max: f32, dy: f32, top_down: bool) -> Vec<f32> {
    let span = (ty_max - ty_min).max(0.0);
    let steps = (span / dy).ceil() as usize;
    let mut ys = Vec::with_capacity(steps + 2);
    let mut y = ty_min;
    while y < ty_max - 1e-4 {
        ys.push(y);
        y += dy;
    }
    ys.push(ty_max);
    if top_down {
        ys.reverse();
    }
    ys
}

#[inline]
fn compute_pose_score(
    rot_bbox: Rect,
    tx: f32,
    ty: f32,
    ty_min: f32,
    ty_max: f32,
    top_down: bool,
    obj: BlfObjective,
) -> f32 {
    let x_term = match obj {
        BlfObjective::MinXMax => tx + rot_bbox.x_max,
        BlfObjective::MinXMin => tx + rot_bbox.x_min,
    };
    let y_dist = if top_down {
        (ty_max - ty).max(0.0)
    } else {
        (ty - ty_min).max(0.0)
    };
    x_term + 1e-4 * y_dist
}

fn refine_candidate_pose(
    cde: &CDEngine,
    base_shape: &SPolygon,
    scratch: &mut SPolygon,
    theta: f32,
    tx_start: f32,
    ty_start: f32,
    bounds: (f32, f32, f32, f32),
    dx: f32,
    dy: f32,
    top_down: bool,
) -> (f32, f32) {
    let (tx_min, _tx_max, ty_min, ty_max) = bounds;

    // 1. Binary slide left in x, bracketing left by dx if needed.
    let mut x_ok = tx_start;
    let mut x_bad = (x_ok - dx).max(tx_min);
    while x_bad > tx_min && is_pose_collision_free(cde, base_shape, scratch, theta, x_bad, ty_start)
    {
        x_ok = x_bad;
        x_bad = (x_ok - dx).max(tx_min);
    }
    if x_bad == tx_min
        && is_pose_collision_free(cde, base_shape, scratch, theta, tx_min, ty_start)
    {
        x_ok = tx_min;
    } else if x_ok > x_bad {
        let mut lo = x_bad;
        let mut hi = x_ok;
        for _ in 0..9 {
            let mid = 0.5 * (lo + hi);
            if is_pose_collision_free(cde, base_shape, scratch, theta, mid, ty_start) {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        x_ok = hi;
    }

    // 2. Halving slide vertically toward preferred wall.
    let mut y_ok = ty_start;
    let mut y_step = 0.5 * dy;
    let y_dir = if top_down { 1.0 } else { -1.0 };
    for _ in 0..7 {
        let cand_y = (y_ok + y_dir * y_step).clamp(ty_min, ty_max);
        if (cand_y - y_ok).abs() > 1e-4
            && is_pose_collision_free(cde, base_shape, scratch, theta, x_ok, cand_y)
        {
            y_ok = cand_y;
        }
        y_step *= 0.5;
    }

    // 3. Final micro-slide left after vertical adjustment.
    let mut x_step = 8.0_f32.min(0.5 * dx);
    for _ in 0..5 {
        let cand_x = (x_ok - x_step).max(tx_min);
        if (x_ok - cand_x) > 1e-4
            && is_pose_collision_free(cde, base_shape, scratch, theta, cand_x, y_ok)
        {
            x_ok = cand_x;
        }
        x_step *= 0.5;
    }

    (x_ok, y_ok)
}

fn build_type_order(
    pre: &PreprocessedProblem,
    cache: &PieceOrientCache,
    strategy: OrderStrategy,
) -> Vec<usize> {
    let mut order: Vec<usize> = (0..pre.pieces.len()).collect();
    match strategy {
        OrderStrategy::ConvexHullAreaDesc => {
            order.sort_by(|&a, &b| {
                cache.hull_area_by_type[b]
                    .total_cmp(&cache.hull_area_by_type[a])
                    .then_with(|| cache.diam_by_type[b].total_cmp(&cache.diam_by_type[a]))
            });
        }
        OrderStrategy::AreaDesc => {
            order.sort_by(|&a, &b| {
                cache.area_by_type[b]
                    .total_cmp(&cache.area_by_type[a])
                    .then_with(|| cache.diam_by_type[b].total_cmp(&cache.diam_by_type[a]))
            });
        }
        OrderStrategy::PerimeterDesc => {
            order.sort_by(|&a, &b| {
                pre.pieces[b]
                    .perimeter
                    .total_cmp(&pre.pieces[a].perimeter)
                    .then_with(|| cache.hull_area_by_type[b].total_cmp(&cache.hull_area_by_type[a]))
            });
        }
        OrderStrategy::DiameterDesc => {
            order.sort_by(|&a, &b| {
                cache.diam_by_type[b]
                    .total_cmp(&cache.diam_by_type[a])
                    .then_with(|| cache.hull_area_by_type[b].total_cmp(&cache.hull_area_by_type[a]))
            });
        }
        OrderStrategy::ConcaveFirst => {
            order.sort_by(|&a, &b| {
                let ca = pre.pieces[a].solidity < 0.85;
                let cb = pre.pieces[b].solidity < 0.85;
                cb.cmp(&ca)
                    .then_with(|| cache.hull_area_by_type[b].total_cmp(&cache.hull_area_by_type[a]))
            });
        }
        OrderStrategy::Jittered(seed) => {
            let mut rng = FastRng::seed_from_u64(seed);
            let keys: Vec<f32> = (0..pre.pieces.len())
                .map(|i| cache.hull_area_by_type[i] * rng.range_f32(0.7, 1.3))
                .collect();
            order.sort_by(|&a, &b| keys[b].total_cmp(&keys[a]));
        }
    }
    order
}

/// Constructs a collision-free Bottom-Left-Fill layout for `instance`.
/// If `max_allowed_width` is `Some(cap)`, returns `Ok(None)` immediately when any piece cannot fit within `cap`.
pub fn construct_blf_layout(
    pre: &PreprocessedProblem,
    instance: &SPInstance,
    cache: &PieceOrientCache,
    order: OrderStrategy,
    v_bias: VerticalBias,
    obj: BlfObjective,
    max_allowed_width: Option<f32>,
    deadline: Option<Instant>,
) -> Result<Option<(SPSolution, f32)>> {
    let l_target = pre.l_target_case_a();
    let l_cap = match max_allowed_width {
        Some(cap) => cap.max(1.0),
        None => (l_target * 1.6).max(2000.0),
    };
    let mut prob_inst = instance.clone();
    prob_inst.base_strip.set_width(l_cap);
    let mut prob = SPProblem::new(prob_inst)?;
    construct_blf_remaining_inner(
        pre,
        &mut prob,
        cache,
        order,
        v_bias,
        obj,
        max_allowed_width,
        deadline,
    )
}

/// Fills remaining demand in an already-initialized `prob` via 2-tier CDE BLF.
pub fn construct_blf_remaining(
    pre: &PreprocessedProblem,
    prob: &mut SPProblem,
    cache: &PieceOrientCache,
    order: OrderStrategy,
    v_bias: VerticalBias,
    obj: BlfObjective,
    deadline: Option<Instant>,
) -> Result<Option<(SPSolution, f32)>> {
    construct_blf_remaining_inner(pre, prob, cache, order, v_bias, obj, None, deadline)
}

fn construct_blf_remaining_inner(
    pre: &PreprocessedProblem,
    prob: &mut SPProblem,
    cache: &PieceOrientCache,
    order: OrderStrategy,
    v_bias: VerticalBias,
    obj: BlfObjective,
    max_allowed_width: Option<f32>,
    deadline: Option<Instant>,
) -> Result<Option<(SPSolution, f32)>> {
    let n_types = pre.pieces.len();
    for idx in 0..n_types {
        if prob.item_demand_qtys()[idx] > 0 && cache.angles_by_type[idx].is_empty() {
            return Ok(None);
        }
    }

    let w_jagua = pre.w_jagua_case_a();
    let l_target = pre.l_target_case_a();
    let mut l_cap = prob.strip_width();

    let mut scratch_polys: Vec<SPolygon> = (0..n_types)
        .map(|i| prob.instance().item(i).shape_cd().as_ref().clone())
        .collect();

    let mut col_cursor: Vec<Vec<usize>> = cache
        .angles_by_type
        .iter()
        .map(|angs| vec![0usize; angs.len()])
        .collect();

    let is_backfill = prob.n_placed_items() > 0;
    let min_dx = if is_backfill { 6.0 } else { 15.0 };
    let min_dy = if is_backfill { 5.0 } else { 12.0 };
    let mut y_grids_down: Vec<Vec<Vec<f32>>> = Vec::with_capacity(n_types);
    let mut y_grids_up: Vec<Vec<Vec<f32>>> = Vec::with_capacity(n_types);
    let mut step_sizes: Vec<Vec<(f32, f32)>> = Vec::with_capacity(n_types);
    for angs in &cache.angles_by_type {
        let mut g_down = Vec::with_capacity(angs.len());
        let mut g_up = Vec::with_capacity(angs.len());
        let mut steps = Vec::with_capacity(angs.len());
        for ra in angs {
            let dx = (ra.rot_bbox.width() * 0.25).clamp(min_dx, 60.0);
            let dy = (ra.rot_bbox.height() * 0.25).clamp(min_dy, 45.0);
            let ty_min = -ra.rot_bbox.y_min + EPS_IN;
            let ty_max = w_jagua - ra.rot_bbox.y_max - EPS_IN;
            g_down.push(build_y_grid(ty_min, ty_max, dy, false));
            g_up.push(build_y_grid(ty_min, ty_max, dy, true));
            steps.push((dx, dy));
        }
        y_grids_down.push(g_down);
        y_grids_up.push(g_up);
        step_sizes.push(steps);
    }

    let type_order = build_type_order(pre, cache, order);

    for type_idx in type_order {
        let qty = prob.item_demand_qtys()[type_idx];
        if qty == 0 {
            continue;
        }
        let base_shape = prob.instance().item(type_idx).shape_cd().clone();
        let scratch = &mut scratch_polys[type_idx];
        let angs = &cache.angles_by_type[type_idx];

        for copy_i in 0..qty {
            if should_abort(deadline) {
                return Ok(None);
            }
            let top_down = match v_bias {
                VerticalBias::BottomLeft => false,
                VerticalBias::TopLeft => true,
                VerticalBias::Alternating => copy_i % 2 == 1,
            };

            let mut best_pose: Option<(f32, f32, f32, f32)> = None; // (score, theta, tx, ty)

            for attempt in 0..3 {
                let cde = prob.layout().cde();
                for (angle_idx, ra) in angs.iter().enumerate() {
                    if should_abort(deadline) {
                        return Ok(None);
                    }
                    let Some(bounds) = translation_bounds(ra.rot_bbox, l_cap, w_jagua) else {
                        continue;
                    };
                    let (tx_min, tx_max, ty_min, ty_max) = bounds;
                    let (dx, dy) = step_sizes[type_idx][angle_idx];
                    let y_grid = if top_down {
                        &y_grids_up[type_idx][angle_idx]
                    } else {
                        &y_grids_down[type_idx][angle_idx]
                    };

                    let tx_upper = if let Some((best_score, _, _, _)) = best_pose {
                        let limit = match obj {
                            BlfObjective::MinXMax => best_score - ra.rot_bbox.x_max + dx,
                            BlfObjective::MinXMin => best_score - ra.rot_bbox.x_min + dx,
                        };
                        tx_max.min(limit)
                    } else {
                        tx_max
                    };

                    let mut col = col_cursor[type_idx][angle_idx];
                    let mut hits = [0.0_f32; 3];
                    let mut n_hits = 0usize;
                    let mut all_hits: Vec<f32> = Vec::new();

                    loop {
                        if col.is_multiple_of(8) && should_abort(deadline) {
                            return Ok(None);
                        }
                        let tx_col = tx_min + (col as f32) * dx;
                        if tx_col > tx_upper {
                            break;
                        }
                        all_hits.clear();
                        for &ty in y_grid {
                            if is_pose_collision_free(
                                cde,
                                base_shape.as_ref(),
                                scratch,
                                ra.theta,
                                tx_col,
                                ty,
                            ) {
                                all_hits.push(ty);
                            }
                        }
                        if !all_hits.is_empty() {
                            col_cursor[type_idx][angle_idx] = col;
                            if all_hits.len() <= 3 {
                                for &y_val in &all_hits {
                                    hits[n_hits] = y_val;
                                    n_hits += 1;
                                }
                            } else {
                                hits[0] = all_hits[0];
                                hits[1] = all_hits[all_hits.len() / 2];
                                hits[2] = all_hits[all_hits.len() - 1];
                                n_hits = 3;
                            }
                            for &ty_hit in &hits[..n_hits] {
                                let (rx, ry) = refine_candidate_pose(
                                    cde,
                                    base_shape.as_ref(),
                                    scratch,
                                    ra.theta,
                                    tx_col,
                                    ty_hit,
                                    bounds,
                                    dx,
                                    dy,
                                    top_down,
                                );
                                let score = compute_pose_score(
                                    ra.rot_bbox,
                                    rx,
                                    ry,
                                    ty_min,
                                    ty_max,
                                    top_down,
                                    obj,
                                );
                                if best_pose.is_none_or(|(b, _, _, _)| score < b) {
                                    best_pose = Some((score, ra.theta, rx, ry));
                                }
                            }
                            break;
                        }
                        col += 1;
                    }
                }

                if best_pose.is_some() {
                    break;
                }
                if max_allowed_width.is_some() || attempt == 2 {
                    return Ok(None);
                }
                l_cap = (l_cap * 1.4).max(l_cap + 2000.0);
                prob.change_strip_width(l_cap)?;
            }

            let (_, best_theta, best_tx, best_ty) = match best_pose {
                Some(p) => p,
                None => return Ok(None),
            };
            prob.place_item(SPPlacement {
                item_idx: type_idx,
                d_transf: DTransformation::new(best_theta, (best_tx, best_ty)),
            });
        }
    }

    let actual_x_max = prob
        .layout()
        .placed_items()
        .values()
        .map(|pi| pi.shape().bbox().x_max)
        .fold(0.0_f32, f32::max);

    let final_width = if actual_x_max + EPS_IN <= l_target {
        l_target
    } else {
        (actual_x_max + 0.05).max(l_target + 0.05)
    };
    prob.change_strip_width(final_width)?;

    let sol = prob.save();
    let w = sol.strip_width();
    Ok(Some((sol, w)))
}

pub fn export_and_verify_case_a(
    pre: &PreprocessedProblem,
    sol: &SPSolution,
    expected_n: usize,
) -> Result<Option<(SolutionOutput, CheckReport)>> {
    let poses = extract_poses_from_jagua_solution(sol, pre.shift_case_a());
    let out = build_solution_output(pre, &poses)?;
    let report = verify_solution(&pre.input, &out, &CheckerConfig::official());
    if report.valid && report.n_sets == expected_n {
        Ok(Some((out, report)))
    } else {
        Ok(None)
    }
}

pub struct ConstructiveSearchResult {
    pub best_n: usize,
    pub best_solution: SolutionOutput,
    pub best_report: CheckReport,
    pub cached_next_sol: Option<SPSolution>,
    pub base_items: Vec<Arc<Item>>,
    pub step90_cache: PieceOrientCache,
    pub axis4_cache: PieceOrientCache,
}

pub fn find_initial_n0(
    pre: &PreprocessedProblem,
    deadline: Instant,
    threads: usize,
) -> Result<ConstructiveSearchResult> {
    let cde_cfg = default_cde_config();
    let base_items =
        pre.build_jagua_items_case_a(cde_cfg, Some(0.001), Some((0.01, 0.01)))?;
    let probe_inst = pre.build_jagua_instance_from_items(
        &base_items,
        1,
        pre.l_target_case_a(),
        cde_cfg,
    )?;
    let step90_cache = PieceOrientCache::build(pre, &probe_inst, RotationPolicy::Step90);
    let axis4_cache = PieceOrientCache::build(pre, &probe_inst, RotationPolicy::Axis4);

    let empty_sol = SolutionOutput {
        placements: Vec::new(),
    };
    let empty_rep = verify_solution(&pre.input, &empty_sol, &CheckerConfig::official());
    let mut best_n = 0usize;
    let mut best_solution = empty_sol;
    let mut best_report = empty_rep;

    if pre.n_ub_eff == 0 || Instant::now() >= deadline {
        return Ok(ConstructiveSearchResult {
            best_n,
            best_solution,
            best_report,
            cached_next_sol: None,
            base_items,
            step90_cache,
            axis4_cache,
        });
    }

    let l_target = pre.l_target_case_a();
    let mut lo = 1usize;
    let mut hi = pre.n_ub_eff;

    while lo <= hi && Instant::now() < deadline {
        let mid = lo + (hi - lo) / 2;
        let inst =
            pre.build_jagua_instance_from_items(&base_items, mid, l_target, cde_cfg)?;
        if let Some((sol, w)) = construct_blf_layout(
            pre,
            &inst,
            &step90_cache,
            OrderStrategy::ConvexHullAreaDesc,
            VerticalBias::BottomLeft,
            BlfObjective::MinXMax,
            Some(l_target),
            Some(deadline),
        )? && w <= l_target
            && let Some((out, rep)) = export_and_verify_case_a(pre, &sol, mid)?
        {
            best_n = mid;
            best_solution = out;
            best_report = rep;
            lo = mid + 1;
            continue;
        }
        hi = mid - 1;
    }

    // Multi-order constructive probe above best_n (3 Step90 + 1 Axis4 for tilted hidden tests).
    let mut cached_next_sol: Option<SPSolution> = None;
    let probe_configs = [
        (false, OrderStrategy::AreaDesc, VerticalBias::BottomLeft, BlfObjective::MinXMax),
        (false, OrderStrategy::DiameterDesc, VerticalBias::BottomLeft, BlfObjective::MinXMax),
        (false, OrderStrategy::ConcaveFirst, VerticalBias::Alternating, BlfObjective::MinXMax),
        (true, OrderStrategy::ConvexHullAreaDesc, VerticalBias::BottomLeft, BlfObjective::MinXMax),
    ];

    let probe_threads = threads.clamp(1, probe_configs.len());
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(probe_threads)
        .build()?;

    while best_n < pre.n_ub_eff && Instant::now() < deadline {
        let n_probe = best_n + 1;
        let inst = pre.build_jagua_instance_from_items(
            &base_items,
            n_probe,
            (l_target * 1.6).max(2000.0),
            cde_cfg,
        )?;

        let results: Vec<Result<Option<(SPSolution, f32)>>> = pool.install(|| {
            probe_configs
                .par_iter()
                .map(|&(use_axis4, ord, bias, obj)| {
                    let cache = if use_axis4 { &axis4_cache } else { &step90_cache };
                    construct_blf_layout(pre, &inst, cache, ord, bias, obj, None, Some(deadline))
                })
                .collect()
        });

        let mut promoted = false;
        let mut shortest_step90: Option<(SPSolution, f32)> = None;
        let mut shortest_any: Option<(SPSolution, f32)> = None;
        for (idx, res) in results.into_iter().enumerate() {
            let is_axis4 = probe_configs[idx].0;
            match res {
                Ok(Some((sol, w))) => {
                    if w <= l_target
                        && let Some((out, rep)) = export_and_verify_case_a(pre, &sol, n_probe)?
                    {
                        best_n = n_probe;
                        best_solution = out;
                        best_report = rep;
                        promoted = true;
                        break;
                    }
                    if !is_axis4 && shortest_step90.as_ref().is_none_or(|(_, sw)| w < *sw) {
                        shortest_step90 = Some((sol.clone(), w));
                    }
                    if shortest_any.as_ref().is_none_or(|(_, sw)| w < *sw) {
                        shortest_any = Some((sol, w));
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    eprintln!("WARNING: constructive probe {idx} failed at n={n_probe}: {e}");
                }
            }
        }

        if promoted {
            cached_next_sol = None;
        } else {
            cached_next_sol = shortest_step90.or(shortest_any).map(|(s, _)| s);
            break;
        }
    }

    Ok(ConstructiveSearchResult {
        best_n,
        best_solution,
        best_report,
        cached_next_sol,
        base_items,
        step90_cache,
        axis4_cache,
    })
}

/// Tail-End Local Repack: keeps tightly packed left bulk (`bbox.x_max <= 0.70 * orig_w`) fixed
/// and repacks only the rightmost ~30% tail items in parallel across 6 diverse BLF strategies
/// within a strict 280 ms cap. Zero risk: returns `Some` only when width strictly improves.
pub fn repack_tail_blf(
    pre: &PreprocessedProblem,
    base_items: &[Arc<Item>],
    sol: &SPSolution,
    n_sets: usize,
    cache: &PieceOrientCache,
    deadline: Option<Instant>,
) -> Result<Option<(SPSolution, f32)>> {
    let orig_w = sol.strip_width();
    let l_target = pre.l_target_case_a();
    if !orig_w.is_finite() || orig_w <= l_target || orig_w > l_target * 1.13 {
        return Ok(None);
    }
    if should_abort(deadline) {
        return Ok(None);
    }

    let cde_cfg = default_cde_config();
    let inst =
        pre.build_jagua_instance_from_items(base_items, n_sets, (orig_w * 1.05).max(l_target + 50.0), cde_cfg)?;
    let x_keep = 0.70 * orig_w;

    let mut probe = SPProblem::new(inst.clone())?;
    probe.restore(sol);
    let tail_count = probe
        .layout()
        .placed_items()
        .values()
        .filter(|pi| pi.shape().bbox().x_max > x_keep)
        .count();
    if !(4..=160).contains(&tail_count) {
        return Ok(None);
    }

    let cap_deadline = Instant::now() + Duration::from_millis(280);
    let repack_deadline = match deadline {
        Some(d) => d.min(cap_deadline),
        None => cap_deadline,
    };

    let combos = [
        (OrderStrategy::ConvexHullAreaDesc, VerticalBias::BottomLeft, BlfObjective::MinXMax),
        (OrderStrategy::AreaDesc, VerticalBias::TopLeft, BlfObjective::MinXMax),
        (OrderStrategy::DiameterDesc, VerticalBias::Alternating, BlfObjective::MinXMax),
        (OrderStrategy::ConcaveFirst, VerticalBias::BottomLeft, BlfObjective::MinXMin),
        (OrderStrategy::PerimeterDesc, VerticalBias::Alternating, BlfObjective::MinXMin),
        (
            OrderStrategy::Jittered(0x5EED_7A11 ^ (n_sets as u64)),
            VerticalBias::TopLeft,
            BlfObjective::MinXMax,
        ),
    ];

    let candidates: Vec<Option<(SPSolution, f32)>> = combos
        .par_iter()
        .map(|&(ord, bias, obj)| {
            if should_abort(Some(repack_deadline)) {
                return None;
            }
            let mut prob = SPProblem::new(inst.clone()).ok()?;
            prob.restore(sol);
            let tail_pks: Vec<PItemKey> = prob
                .layout()
                .placed_items()
                .iter()
                .filter_map(|(pk, pi)| {
                    if pi.shape().bbox().x_max > x_keep {
                        Some(pk)
                    } else {
                        None
                    }
                })
                .collect();
            for pk in tail_pks {
                prob.remove_item(pk);
            }
            construct_blf_remaining(pre, &mut prob, cache, ord, bias, obj, Some(repack_deadline))
                .ok()
                .flatten()
        })
        .collect();

    let mut best: Option<(SPSolution, f32)> = None;
    for cand in candidates.into_iter().flatten() {
        if cand.1 < orig_w - 1.0 && best.as_ref().is_none_or(|(_, bw)| cand.1 < *bw) {
            best = Some(cand);
        }
    }
    Ok(best)
}

/// Targeted Near-Target Ruin-and-Recreate LNS (Seam-Band Compaction + Tail/Cavity Pocket):
/// In the razor/near-target zone (`w <= l_target * 1.018`), tries:
/// (A) Vertical seam-band compaction: excavates items crossing a low-density internal vertical seam,
///     rigidly shifts the right block leftward into the freed corridor, and repacks the seam items
///     via capped multi-order exact CDE BLF; and
/// (B) Tail + cavity pocket LNS: excavates protruding tail items plus items bordering a low-density
///     internal pocket and repacks via capped multi-order exact CDE BLF within a strict 210 ms cap.
pub fn ruin_recreate_near_target(
    pre: &PreprocessedProblem,
    instance: &SPInstance,
    sol: &SPSolution,
    cache: &PieceOrientCache,
    seed: u64,
    deadline: Instant,
) -> Result<Option<(SPSolution, f32)>> {
    let orig_w = sol.strip_width();
    let l_target = pre.l_target_case_a();
    if !orig_w.is_finite()
        || orig_w <= l_target
        || orig_w > l_target * 1.018
        || should_abort(Some(deadline))
    {
        return Ok(None);
    }

    let lns_deadline = deadline.min(Instant::now() + Duration::from_millis(210));
    let mut probe = SPProblem::new(instance.clone())?;
    probe.restore(sol);
    let n_placed = probe.n_placed_items();
    if n_placed < 8 {
        return Ok(None);
    }

    let mut ranked: Vec<(PItemKey, f32, Rect, usize)> = probe
        .layout()
        .placed_items()
        .iter()
        .map(|(pk, pi)| {
            let bb = pi.shape().bbox();
            (pk, bb.x_max, bb, pi.item().idx())
        })
        .collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1));

    // Build 15x4 occupancy grid over [0, 0.88 * l_target] x [0, w_jagua] for both seam & pocket discovery.
    let w_jagua = pre.w_jagua_case_a().max(1.0);
    let x_lim = (l_target * 0.88).max(1.0);
    const GX: usize = 15;
    const GY: usize = 4;
    let mut occ = [0.0_f32; GX * GY];
    let cell_w = x_lim / (GX as f32);
    let cell_h = w_jagua / (GY as f32);
    for &(_, _, bb, tidx) in &ranked {
        if bb.x_min >= x_lim {
            continue;
        }
        let ix0 = ((bb.x_min / cell_w).floor() as isize).clamp(0, (GX - 1) as isize) as usize;
        let ix1 = ((bb.x_max.min(x_lim) / cell_w).floor() as isize).clamp(0, (GX - 1) as isize) as usize;
        let iy0 = ((bb.y_min / cell_h).floor() as isize).clamp(0, (GY - 1) as isize) as usize;
        let iy1 = ((bb.y_max / cell_h).floor() as isize).clamp(0, (GY - 1) as isize) as usize;
        let cnt = ((ix1 - ix0 + 1) * (iy1 - iy0 + 1)).max(1) as f32;
        let share = cache.area_by_type[tidx] / cnt;
        for iy in iy0..=iy1 {
            for ix in ix0..=ix1 {
                occ[iy * GX + ix] += share;
            }
        }
    }

    let mut best: Option<(SPSolution, f32)> = None;
    let gap = (orig_w - l_target).max(0.0);

    // Plan A: Vertical Seam-Band Compaction LNS.
    let seam_cap = if gap <= 24.0 {
        l_target
    } else {
        (orig_w - (gap * 0.55).clamp(8.0, 32.0)).max(l_target)
    };
    let shift = (orig_w - seam_cap).max(0.0);
    if shift >= 0.25 && !should_abort(Some(lns_deadline)) {
        let mut cols: Vec<(usize, f32)> = (1..(GX - 1))
            .map(|ix| {
                let col_sum: f32 = (0..GY).map(|iy| occ[iy * GX + ix]).sum();
                (ix, col_sum)
            })
            .collect();
        cols.sort_by(|a, b| a.1.total_cmp(&b.1));

        let start_rank = (seed as usize) % 2;
        let mut chosen_seam: Option<(f32, f32, Vec<PItemKey>)> = None;
        for step_k in 0..4usize.min(cols.len()) {
            let (ix, _) = cols[(start_rank + step_k) % cols.len()];
            let x_mid = (ix as f32 + 0.5) * cell_w;
            for half_w in [(0.5 * shift + 12.0).max(20.0), (0.5 * shift + 2.0).max(8.0)] {
                let x_lo = x_mid - half_w;
                let x_hi = x_mid + half_w;
                if x_lo < EPS_IN + 1.0 || x_hi > orig_w - EPS_IN || (x_hi - x_lo) <= shift + 0.5 {
                    continue;
                }
                let crossing: Vec<PItemKey> = ranked
                    .iter()
                    .filter_map(|&(pk, _, bb, _)| {
                        if bb.x_max > x_lo && bb.x_min < x_hi {
                            Some(pk)
                        } else {
                            None
                        }
                    })
                    .collect();
                if (4..=22).contains(&crossing.len()) {
                    chosen_seam = Some((x_lo, x_hi, crossing));
                    break;
                }
            }
            if chosen_seam.is_some() {
                break;
            }
        }

        if let Some((_x_lo, x_hi, seam_pks)) = chosen_seam {
            let mut seam_base = probe.clone();
            for &pk in &seam_pks {
                seam_base.remove_item(pk);
            }
            let right_items: Vec<(PItemKey, usize, DTransformation, Rect)> = seam_base
                .layout()
                .placed_items()
                .iter()
                .filter_map(|(pk, pi)| {
                    let bb = pi.shape().bbox();
                    if bb.x_min >= x_hi - 0.1 {
                        Some((pk, pi.item().idx(), pi.d_transf(), bb))
                    } else {
                        None
                    }
                })
                .collect();
            for &(pk, _, _, _) in &right_items {
                seam_base.remove_item(pk);
            }
            for &(_, tidx, dt, bb) in &right_items {
                if bb.x_min - shift >= EPS_IN && bb.x_max - shift <= seam_cap - EPS_IN {
                    let (tx, ty) = dt.translation();
                    seam_base.place_item(SPPlacement {
                        item_idx: tidx,
                        d_transf: DTransformation::new(dt.rotation(), (tx - shift, ty)),
                    });
                }
            }
            let total_excavated: usize = seam_base.item_demand_qtys().iter().sum();
            let seam_ready = total_excavated > 0
                && total_excavated <= 24
                && seam_base.layout().is_collision_free()
                && seam_base
                    .layout()
                    .placed_items()
                    .values()
                    .all(|pi| pi.shape().bbox().x_max <= seam_cap - EPS_IN)
                && seam_base.change_strip_width(seam_cap).is_ok();

            if seam_ready {
                let seam_combos = [
                    (OrderStrategy::AreaDesc, VerticalBias::BottomLeft, BlfObjective::MinXMax),
                    (OrderStrategy::ConcaveFirst, VerticalBias::TopLeft, BlfObjective::MinXMin),
                    (OrderStrategy::DiameterDesc, VerticalBias::Alternating, BlfObjective::MinXMax),
                    (
                        OrderStrategy::Jittered(seed ^ 0x5EA3_BA4D),
                        VerticalBias::TopLeft,
                        BlfObjective::MinXMin,
                    ),
                ];
                for &(ord, bias, obj) in &seam_combos {
                    if should_abort(Some(lns_deadline)) {
                        break;
                    }
                    let mut prob = seam_base.clone();
                    if let Ok(Some((cand_sol, cand_w))) = construct_blf_remaining_inner(
                        pre,
                        &mut prob,
                        cache,
                        ord,
                        bias,
                        obj,
                        Some(seam_cap),
                        Some(lns_deadline),
                    ) && prob.item_demand_qtys().iter().all(|&q| q == 0)
                        && (cand_w <= l_target || cand_w < orig_w - 0.25)
                    {
                        if cand_w <= l_target {
                            return Ok(Some((cand_sol, cand_w)));
                        }
                        if best.as_ref().is_none_or(|(_, bw)| cand_w < *bw) {
                            best = Some((cand_sol, cand_w));
                        }
                    }
                }
            }
        }
    }

    if should_abort(Some(lns_deadline)) {
        return Ok(best);
    }

    // Plan B: Protruding Tail + Internal Low-Density Pocket LNS.
    let base_tail = (n_placed / 16).clamp(5, 14);
    let mut ruin_pks: Vec<PItemKey> = Vec::with_capacity(22);
    for &(pk, x_max, _, _) in &ranked {
        if ruin_pks.len() < base_tail || (x_max > l_target - 15.0 && ruin_pks.len() < 14) {
            ruin_pks.push(pk);
        } else {
            break;
        }
    }

    let mut ranked_cells: Vec<(usize, f32)> = occ.iter().copied().enumerate().collect();
    ranked_cells.sort_by(|a, b| a.1.total_cmp(&b.1));
    let best_cell = ranked_cells[(seed as usize) % ranked_cells.len().min(2)].0;
    let cx0 = (best_cell % GX) as f32 * cell_w - 0.45 * cell_w;
    let cx1 = ((best_cell % GX) + 1) as f32 * cell_w + 0.45 * cell_w;
    let cy0 = (best_cell / GX) as f32 * cell_h - 0.45 * cell_h;
    let cy1 = ((best_cell / GX) + 1) as f32 * cell_h + 0.45 * cell_h;
    let mut cav_added = 0usize;
    for &(pk, _, bb, _) in &ranked {
        if cav_added >= 6 || ruin_pks.len() >= 20 {
            break;
        }
        if ruin_pks.contains(&pk) {
            continue;
        }
        if bb.x_min <= cx1 && cx0 <= bb.x_max && bb.y_min <= cy1 && cy0 <= bb.y_max {
            ruin_pks.push(pk);
            cav_added += 1;
        }
    }

    let tail_cap = if orig_w <= l_target + 0.35 {
        l_target
    } else {
        (orig_w - 0.35).max(l_target)
    };
    let mut tail_base = probe;
    for &pk in &ruin_pks {
        tail_base.remove_item(pk);
    }
    if tail_base.change_strip_width(tail_cap).is_err() {
        return Ok(best);
    }

    let combos = [
        (OrderStrategy::AreaDesc, VerticalBias::BottomLeft, BlfObjective::MinXMax),
        (OrderStrategy::ConcaveFirst, VerticalBias::TopLeft, BlfObjective::MinXMax),
        (OrderStrategy::DiameterDesc, VerticalBias::Alternating, BlfObjective::MinXMin),
        (OrderStrategy::ConvexHullAreaDesc, VerticalBias::TopLeft, BlfObjective::MinXMin),
        (
            OrderStrategy::Jittered(seed ^ 0x4C4E_535F_7A11),
            VerticalBias::Alternating,
            BlfObjective::MinXMax,
        ),
    ];

    for &(ord, bias, obj) in &combos {
        if should_abort(Some(lns_deadline)) {
            break;
        }
        let mut prob = tail_base.clone();
        if let Ok(Some((cand_sol, cand_w))) = construct_blf_remaining_inner(
            pre,
            &mut prob,
            cache,
            ord,
            bias,
            obj,
            Some(tail_cap),
            Some(lns_deadline),
        ) && prob.item_demand_qtys().iter().all(|&q| q == 0)
            && (cand_w <= l_target || cand_w < orig_w - 0.25)
        {
            if cand_w <= l_target {
                return Ok(Some((cand_sol, cand_w)));
            }
            if best.as_ref().is_none_or(|(_, bw)| cand_w < *bw) {
                best = Some((cand_sol, cand_w));
            }
        }
    }
    Ok(best)
}
