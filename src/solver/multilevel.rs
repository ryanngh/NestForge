//! Phase 1 & 2: Multilevel Coarsen -> Macro-Pack (ClusterFilter) -> Melt.
//! Discovers tight 2..6-piece ClusterTemplates via Continuous3D mini-GLS,
//! packs them rigidly on jagua-rs via ClusterFilter (no polygon boolean union),
//! then melts back to individual pieces for Step 3 GLS.

use std::f32::consts::{FRAC_PI_2, PI};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::Result;
use jagua_rs::collision_detection::CDEngine;
use jagua_rs::collision_detection::hazards::collector::BasicHazardCollector;
use jagua_rs::collision_detection::hazards::filter::{HazardFilter, NoFilter};
use jagua_rs::collision_detection::hazards::{BasicHazardEntity, HazKey};
use jagua_rs::entities::{Item, PItemKey};
use jagua_rs::geometry::geo_traits::TransformableFrom;
use jagua_rs::geometry::primitives::{Rect, SPolygon};
use jagua_rs::geometry::{DTransformation, Transformation};
use jagua_rs::geometry::shape_modification::ShapeModifyConfig;
use jagua_rs::probs::spp::entities::{SPInstance, SPPlacement, SPProblem, SPSolution, Strip};
use rayon::prelude::*;

use crate::checker::CheckReport;
use crate::model::{PieceShape, SolutionOutput};
use crate::preprocess::{PreprocessedProblem, default_cde_config};
use crate::solver::constructive::{
    BlfObjective, EPS_IN, OrderStrategy, PieceOrientCache, RotationPolicy, VerticalBias,
    bind_cancel_flag, cancelled, construct_blf_remaining, export_and_verify_case_a,
    repack_tail_blf, rotated_bbox_fast, should_abort, translation_bounds,
};
use crate::solver::gls::{
    CollisionTracker, GlsWeights, PoleSoA, adaptive_coordinate_descent, container_overlap_penalty,
    pair_overlap_penalty_bounded, search_best_move_for_item, shrink_strip_at_split, trace_enabled,
};
use crate::solver::rng::FastRng;

const TWO_PI: f32 = 2.0 * PI;

#[derive(Debug, Clone)]
pub struct ClusterMemberSpec {
    pub type_idx: usize,
    /// Local pose in cluster frame (cluster bbox center shifted to (0, 0)).
    pub rel_dt: DTransformation,
}

#[derive(Debug, Clone)]
pub struct ClusterTemplate {
    pub id: usize,
    pub members: Vec<ClusterMemberSpec>,
    pub type_counts: Vec<usize>,
    pub local_bbox: Rect,
    pub tile_vx: f32,
    pub tile_vy: f32,
    pub total_area: f32,
    pub box_fill: f32,
    pub gain_over_single: f32,
    pub is_homogeneous: bool,
}

pub struct MultilevelResult {
    pub templates: Vec<ClusterTemplate>,
    pub promoted_sol: Option<(usize, SolutionOutput, CheckReport)>,
    pub cached_next_sol: Option<(usize, SPSolution)>,
}

/// Excludes all members belonging to the same rigid cluster (up to 6 HazKeys).
pub struct ClusterFilter<'a> {
    pub excluded: &'a [HazKey],
}

impl HazardFilter<BasicHazardEntity> for ClusterFilter<'_> {
    #[inline(always)]
    fn is_irrelevant(&self, key: HazKey, _: &BasicHazardEntity) -> bool {
        self.excluded.contains(&key)
    }
}

/// Verifies a cluster's members remain strictly collision-free when instantiated via
/// `cluster_member_world_dt` at large sheet coordinates (`0.5 * L` and `0.9 * L`),
/// catching razor-touching templates vulnerable to f32 ULP rounding drift on 6000 mm sheets.
fn is_cluster_valid_at_large_x(
    pre: &PreprocessedProblem,
    base_items: &[Arc<Item>],
    members: &[ClusterMemberSpec],
    local_bbox: Rect,
) -> bool {
    if members.len() <= 1 {
        return true;
    }
    let cde_cfg = default_cde_config();
    let l_target = pre.l_target_case_a().max(6000.0);
    let w_jagua = pre.w_jagua_case_a();
    let bw = local_bbox.width().max(1.0);
    let bh = local_bbox.height().max(1.0);
    let strip_w = l_target + bw + 40.0;
    let strip_h = w_jagua.max(bh + 20.0);

    let mut counts = vec![0usize; base_items.len()];
    for m in members {
        counts[m.type_idx] += 1;
    }
    let items: Vec<(Arc<Item>, usize)> = base_items
        .iter()
        .enumerate()
        .map(|(i, it)| (Arc::clone(it), counts[i]))
        .collect();
    let Ok(strip) = Strip::new(
        strip_h,
        cde_cfg,
        ShapeModifyConfig {
            offset: None,
            simplify_tolerance: None,
            narrow_concavity_cutoff: None,
        },
        strip_w,
    ) else {
        return false;
    };
    let inst = SPInstance::new(items, strip);
    let cy = strip_h * 0.5;
    for cx in [l_target * 0.5, (l_target * 0.9).max(bw * 0.5 + 10.0)] {
        let Ok(mut prob) = SPProblem::new(inst.clone()) else {
            return false;
        };
        let c_dt = DTransformation::new(0.0, (cx, cy));
        for m in members {
            prob.place_item(SPPlacement {
                item_idx: m.type_idx,
                d_transf: cluster_member_world_dt(m.rel_dt, c_dt),
            });
        }
        if !prob.layout().is_collision_free() {
            return false;
        }
    }
    true
}

/// Exact rigid composition: applies member's local pose first, then cluster's world pose.
#[inline]
pub fn cluster_member_world_dt(
    rel_dt: DTransformation,
    cluster_dt: DTransformation,
) -> DTransformation {
    rel_dt
        .compose()
        .transform(&cluster_dt.compose())
        .decompose()
}

struct CandidateSpec {
    member_types: Vec<usize>,
    h_target: f32,
    is_homogeneous: bool,
    is_ribbon: bool,
}

#[derive(Clone)]
struct RotatedClusterView {
    phi: f32,
    rot_bbox: Rect,
    pitch_x: f32,
    pitch_y: f32,
    /// Pre-rotated local poses `(type_idx, rel_rot_dt)` so translating by `(cx, cy)` needs no matrix mul.
    rot_members: Vec<(usize, DTransformation)>,
}

#[derive(Clone)]
pub struct PlacedCluster {
    pub template_idx: usize,
    pub cluster_dt: DTransformation,
    pub member_pks: Vec<PItemKey>,
}

fn build_cluster_views(
    tpl: &ClusterTemplate,
    base_items: &[Arc<Item>],
    w_jagua: f32,
) -> Vec<RotatedClusterView> {
    let mut views = Vec::with_capacity(4);
    for &phi in &[0.0_f32, PI, FRAC_PI_2, 3.0 * FRAC_PI_2] {
        let rot_t = Transformation::from_rotation(phi);
        let mut rot_members = Vec::with_capacity(tpl.members.len());
        let mut x_min = f32::INFINITY;
        let mut y_min = f32::INFINITY;
        let mut x_max = f32::NEG_INFINITY;
        let mut y_max = f32::NEG_INFINITY;

        for m in &tpl.members {
            let r_dt = m.rel_dt.compose().transform(&rot_t).decompose();
            let shape = base_items[m.type_idx].shape_cd();
            let mb = rotated_bbox_fast(shape.as_ref(), r_dt.rotation());
            let (tx, ty) = r_dt.translation();
            x_min = x_min.min(mb.x_min + tx);
            y_min = y_min.min(mb.y_min + ty);
            x_max = x_max.max(mb.x_max + tx);
            y_max = y_max.max(mb.y_max + ty);
            rot_members.push((m.type_idx, r_dt));
        }
        let rot_bbox = Rect {
            x_min,
            y_min,
            x_max,
            y_max,
        };
        let is_rot90 = (phi - FRAC_PI_2).abs() < 0.1 || (phi - 3.0 * FRAC_PI_2).abs() < 0.1;
        let (pitch_x, pitch_y) = if is_rot90 {
            (tpl.tile_vy.min(rot_bbox.width()), tpl.tile_vx.min(rot_bbox.height()))
        } else {
            (tpl.tile_vx.min(rot_bbox.width()), tpl.tile_vy.min(rot_bbox.height()))
        };
        if rot_bbox.height() + 2.0 * EPS_IN <= w_jagua {
            views.push(RotatedClusterView {
                phi,
                rot_bbox,
                pitch_x: pitch_x.max(1.0),
                pitch_y: pitch_y.max(1.0),
                rot_members,
            });
        }
    }
    views
}

#[inline]
fn view_sheet_eff(view: &RotatedClusterView, total_area: f32, w_jagua: f32) -> f32 {
    let h = view.rot_bbox.height();
    let avail = w_jagua - 2.0 - h;
    if avail < -1.9 {
        return 0.0;
    }
    let n_rows = if avail < 0.0 {
        1.0
    } else {
        (avail / view.pitch_y.max(1.0)).floor() + 1.0
    };
    (n_rows * total_area) / (view.pitch_x.max(1.0) * w_jagua)
}

/// Measures exact orthogonal 2D self-tiling pitches `(tile_vx, tile_vy)` of a rigid cluster
/// using jagua-rs exact polygon CDE bisection.
fn measure_cluster_tile_pitch(
    base_items: &[Arc<Item>],
    members: &[ClusterMemberSpec],
    local_bbox: Rect,
) -> Result<(f32, f32)> {
    let pw = local_bbox.width().max(1.0);
    let ph = local_bbox.height().max(1.0);
    let diag = pw.hypot(ph).max(20.0);
    let margin = 4.5 * diag;
    let strip_dim = (10.0 * diag).max(150.0);
    let cde_cfg = default_cde_config();

    let mut counts = vec![0usize; base_items.len()];
    for m in members {
        counts[m.type_idx] += 1;
    }
    let items: Vec<(Arc<Item>, usize)> = base_items
        .iter()
        .enumerate()
        .map(|(i, it)| (Arc::clone(it), counts[i]))
        .collect();
    let strip = Strip::new(
        strip_dim,
        cde_cfg,
        ShapeModifyConfig {
            offset: None,
            simplify_tolerance: None,
            narrow_concavity_cutoff: None,
        },
        strip_dim,
    )?;
    let mut prob = SPProblem::new(SPInstance::new(items, strip))?;
    for m in members {
        let (rx, ry) = m.rel_dt.translation();
        prob.place_item(SPPlacement {
            item_idx: m.type_idx,
            d_transf: DTransformation::new(m.rel_dt.rotation(), (rx + margin, ry + margin)),
        });
    }
    let cde = prob.layout().cde();
    let mut scratch: Vec<SPolygon> = members
        .iter()
        .map(|m| base_items[m.type_idx].shape_cd().as_ref().clone())
        .collect();

    let mut cluster_free = |sx: f32, sy: f32| -> bool {
        for m in members {
            let (rx, ry) = m.rel_dt.translation();
            let tr = DTransformation::new(m.rel_dt.rotation(), (rx + margin + sx, ry + margin + sy)).compose();
            if cde.detect_surrogate_collision(base_items[m.type_idx].shape_cd().surrogate(), &tr, &NoFilter) {
                return false;
            }
        }
        for (mi, m) in members.iter().enumerate() {
            let (rx, ry) = m.rel_dt.translation();
            let tr = DTransformation::new(m.rel_dt.rotation(), (rx + margin + sx, ry + margin + sy)).compose();
            scratch[mi].transform_from(base_items[m.type_idx].shape_cd().as_ref(), &tr);
            if cde.detect_poly_collision(&scratch[mi], &NoFilter) {
                return false;
            }
        }
        true
    };

    // 1. Horizontal pitch vx (coarse scan first to catch non-monotonic concave interlocks, then bisect).
    let x_start = 0.25 * pw;
    let x_end = pw + 0.5;
    if !cluster_free(x_end, 0.0) {
        return Ok((pw, ph));
    }
    let mut x_lo = x_start;
    let mut x_hi = x_end;
    let mut prev = x_start;
    for si in 0..=16 {
        let xp = x_start + (si as f32 / 16.0) * (x_end - x_start);
        if cluster_free(xp, 0.0) {
            x_lo = prev;
            x_hi = xp;
            break;
        }
        prev = xp;
    }
    for _ in 0..9 {
        let mid = 0.5 * (x_lo + x_hi);
        if cluster_free(mid, 0.0) {
            x_hi = mid;
        } else {
            x_lo = mid;
        }
    }
    let vx = x_hi.min(pw).max(1.0);

    // 2. Vertical pitch vy (coarse scan first to catch non-monotonic concave hooks, then bisect).
    let n_nbr = ((pw / vx).ceil() as i32).clamp(1, 8);
    let mut row_free = |sy: f32| -> bool {
        for k in -n_nbr..=n_nbr {
            if !cluster_free((k as f32) * vx, sy) {
                return false;
            }
        }
        true
    };
    let y_start = 0.25 * ph;
    let y_end = ph + 0.5;
    if !row_free(y_end) {
        return Ok((vx, ph));
    }
    let mut y_lo = y_start;
    let mut y_hi = y_end;
    let mut prev_y = y_start;
    for si in 0..=16 {
        let yp = y_start + (si as f32 / 16.0) * (y_end - y_start);
        if row_free(yp) {
            y_lo = prev_y;
            y_hi = yp;
            break;
        }
        prev_y = yp;
    }
    for _ in 0..9 {
        let mid = 0.5 * (y_lo + y_hi);
        if row_free(mid) {
            y_hi = mid;
        } else {
            y_lo = mid;
        }
    }
    let vy = y_hi.min(ph).max(1.0);
    Ok((vx, vy))
}

/// Fast continuous-angle 2D-tiling antiparallel pair discovery via pure jagua-rs CDE.
/// Discovers high-density oblique & staggered pairs whose individual rectangular bbox may look loose,
/// scoring by true 2D orthogonal tiling fill `2*area / (vx * vy)` and W_jagua strip fit.
fn discover_tiling_pairs_for_type(
    pre: &PreprocessedProblem,
    base_items: &[Arc<Item>],
    t: usize,
    single_fill: f32,
    deadline: Instant,
) -> Result<Vec<ClusterTemplate>> {
    if Instant::now() >= deadline {
        return Ok(Vec::new());
    }
    let shape = base_items[t].shape_cd();
    let area2 = 2.0 * base_items[t].area();
    let w_jagua = pre.w_jagua_case_a();
    let diag = shape.diameter().max(20.0);
    let margin = 4.5 * diag;
    let strip_dim = (10.0 * diag).max(150.0);
    let cde_cfg = default_cde_config();

    let items: Vec<(Arc<Item>, usize)> = base_items
        .iter()
        .enumerate()
        .map(|(i, it)| (Arc::clone(it), if i == t { 2 } else { 0 }))
        .collect();
    let strip = Strip::new(
        strip_dim,
        cde_cfg,
        ShapeModifyConfig {
            offset: None,
            simplify_tolerance: None,
            narrow_concavity_cutoff: None,
        },
        strip_dim,
    )?;
    let mut prob = SPProblem::new(SPInstance::new(items, strip))?;
    let mut s0 = shape.as_ref().clone();
    let mut s1 = shape.as_ref().clone();

    #[derive(Clone)]
    struct PairHit {
        th0: f32,
        th1: f32,
        dx: f32,
        dy: f32,
        vx: f32,
        vy: f32,
        tile_fill: f32,
        sheet_fill: f32,
    }

    let eval_pair = |prob: &mut SPProblem,
                     s0: &mut SPolygon,
                     s1: &mut SPolygon,
                     th0: f32,
                     same_orient: bool,
                     dy_fracs: &[f32]|
     -> Vec<PairHit> {
        let th1 = if same_orient {
            th0
        } else {
            (th0 + PI).rem_euclid(TWO_PI)
        };
        let rb0 = rotated_bbox_fast(shape.as_ref(), th0);
        let rb1 = rotated_bbox_fast(shape.as_ref(), th1);
        let w0 = rb0.width().max(1.0);
        let h0 = rb0.height().max(1.0);
        let c0x = 0.5 * (rb0.x_min + rb0.x_max);
        let c0y = 0.5 * (rb0.y_min + rb0.y_max);
        let c1x = 0.5 * (rb1.x_min + rb1.x_max);
        let c1y = 0.5 * (rb1.y_min + rb1.y_max);

        // Place copy 0 with its rotated bbox centered at (margin, margin).
        let tx0 = margin - c0x;
        let ty0 = margin - c0y;
        let dt0 = DTransformation::new(th0, (tx0, ty0));
        let pk0 = prob.place_item(SPPlacement { item_idx: t, d_transf: dt0 });

        let mut hits = Vec::with_capacity(dy_fracs.len());
        for &df in dy_fracs {
            let dy_box = df * h0;
            let ty1 = margin + dy_box - c1y;
            // 1. Find tightest collision-free positive bbox-center shift `dx_box >= 0` for copy 1.
            let cde0 = prob.layout().cde();
            let mut single_free = |dx_b: f32| -> bool {
                let tx = margin + dx_b - c1x;
                let tr = DTransformation::new(th1, (tx, ty1)).compose();
                if cde0.detect_surrogate_collision(shape.surrogate(), &tr, &NoFilter) {
                    return false;
                }
                s1.transform_from(shape.as_ref(), &tr);
                !cde0.detect_poly_collision(s1, &NoFilter)
            };
            let dx_lo = 0.0_f32;
            let dx_hi = w0 + 2.0;
            let n_scan = 12usize;
            let mut first_free: Option<(f32, f32)> = None;
            let mut prev = dx_lo;
            for si in 0..=n_scan {
                let xp = dx_lo + (si as f32 / n_scan as f32) * (dx_hi - dx_lo);
                if single_free(xp) {
                    first_free = Some((prev, xp));
                    break;
                }
                prev = xp;
            }
            let Some((mut lo, mut hi)) = first_free else {
                continue;
            };
            if hi > lo + 1e-3 {
                for _ in 0..9 {
                    let mid = 0.5 * (lo + hi);
                    if single_free(mid) {
                        hi = mid;
                    } else {
                        lo = mid;
                    }
                }
            }
            let hi_safe = if single_free(hi + 0.02) { hi + 0.02 } else { hi };
            let tx1 = margin + hi_safe - c1x;
            let dt1 = DTransformation::new(th1, (tx1, ty1));

            let x_min = (tx0 + rb0.x_min).min(tx1 + rb1.x_min);
            let x_max = (tx0 + rb0.x_max).max(tx1 + rb1.x_max);
            let y_min = (ty0 + rb0.y_min).min(ty1 + rb1.y_min);
            let y_max = (ty0 + rb0.y_max).max(ty1 + rb1.y_max);
            let pw = (x_max - x_min).max(1.0);
            let ph = (y_max - y_min).max(1.0);
            if pw + 2.0 * EPS_IN > w_jagua && ph + 2.0 * EPS_IN > w_jagua {
                continue;
            }

            // 2. Place copy 1 and measure exact orthogonal (vx, vy) in the same SPProblem!
            let pk1 = prob.place_item(SPPlacement { item_idx: t, d_transf: dt1 });
            let cde = prob.layout().cde();
            let mut pair_free = |sx: f32, sy: f32| -> bool {
                let tr0 = DTransformation::new(th0, (tx0 + sx, ty0 + sy)).compose();
                let tr1 = DTransformation::new(th1, (tx1 + sx, ty1 + sy)).compose();
                if cde.detect_surrogate_collision(shape.surrogate(), &tr0, &NoFilter)
                    || cde.detect_surrogate_collision(shape.surrogate(), &tr1, &NoFilter)
                {
                    return false;
                }
                s0.transform_from(shape.as_ref(), &tr0);
                if cde.detect_poly_collision(s0, &NoFilter) {
                    return false;
                }
                s1.transform_from(shape.as_ref(), &tr1);
                !cde.detect_poly_collision(s1, &NoFilter)
            };

            // Coarse scan + bisect vx & vy so non-monotonic concave interlocks are never jumped over.
            let xs = (0.35 * w0).max(0.20 * pw);
            let xe = pw + 0.5;
            let mut xlo = xs;
            let mut xhi = xe;
            if pair_free(xe, 0.0) {
                let mut prev = xs;
                for si in 0..=14 {
                    let xp = xs + (si as f32 / 14.0) * (xe - xs);
                    if pair_free(xp, 0.0) {
                        xlo = prev;
                        xhi = xp;
                        break;
                    }
                    prev = xp;
                }
                for _ in 0..8 {
                    let mid = 0.5 * (xlo + xhi);
                    if pair_free(mid, 0.0) {
                        xhi = mid;
                    } else {
                        xlo = mid;
                    }
                }
            }
            let vx = xhi.min(pw).max(1.0);
            let n_nbr = ((pw / vx).ceil() as i32).clamp(1, 8);
            let mut row_free = |sy: f32| -> bool {
                for k in -n_nbr..=n_nbr {
                    if !pair_free((k as f32) * vx, sy) {
                        return false;
                    }
                }
                true
            };
            let ys = 0.30 * ph;
            let ye = ph + 0.5;
            let mut ylo = ys;
            let mut yhi = ye;
            if row_free(ye) {
                let mut prev = ys;
                for si in 0..=14 {
                    let yp = ys + (si as f32 / 14.0) * (ye - ys);
                    if row_free(yp) {
                        ylo = prev;
                        yhi = yp;
                        break;
                    }
                    prev = yp;
                }
                for _ in 0..8 {
                    let mid = 0.5 * (ylo + yhi);
                    if row_free(mid) {
                        yhi = mid;
                    } else {
                        ylo = mid;
                    }
                }
            }
            let vy = yhi.min(ph).max(1.0);
            prob.remove_item(pk1);

            // Reject extreme diagonal skew parallelograms whose overhang destroys finite-block packing;
            // finite_block_fill(m_pairs) accurately prices moderate overhang (1.45..2.35) on high-multiplicity sets.
            if pw > vx * 2.35 || ph > vy * 2.35 {
                continue;
            }
            let m_pairs = ((pre.pieces[t].quantity * pre.n_ub_eff) / 2).max(1) as f32;
            let finite_block_fill = |bw: f32, bh: f32, px: f32, py: f32| -> f32 {
                if bh + 2.0 * EPS_IN > w_jagua {
                    return 0.0;
                }
                let max_r = (((w_jagua - 2.0 - bh).max(0.0) / py).floor() as usize + 1).clamp(1, m_pairs as usize);
                let mut best_bf = 0.0_f32;
                for r in 1..=max_r {
                    let rf = r as f32;
                    let cf = (m_pairs / rf).ceil();
                    let block_h = bh + (rf - 1.0) * py;
                    let block_w = bw + (cf - 1.0) * px;
                    let bf = (m_pairs * area2) / (block_w * block_h).max(1.0);
                    if bf > best_bf {
                        best_bf = bf;
                    }
                }
                best_bf.min(1.0)
            };
            let tile_fill = finite_block_fill(pw, ph, vx, vy)
                .max(finite_block_fill(ph, pw, vy, vx))
                .min((area2 / (vx * vy)).min(1.0));
            let sf0 = if ph + 2.0 * EPS_IN <= w_jagua {
                let avail = (w_jagua - 2.0 - ph).max(0.0);
                let nr = (avail / vy).floor() + 1.0;
                let cols = (m_pairs / nr.max(1.0)).ceil();
                let block_w = pw + (cols - 1.0) * vx;
                (m_pairs * area2) / (block_w * w_jagua).max(1.0)
            } else {
                0.0
            };
            let sf90 = if pw + 2.0 * EPS_IN <= w_jagua {
                let avail = (w_jagua - 2.0 - pw).max(0.0);
                let nr = (avail / vx).floor() + 1.0;
                let cols = (m_pairs / nr.max(1.0)).ceil();
                let block_w = ph + (cols - 1.0) * vy;
                (m_pairs * area2) / (block_w * w_jagua).max(1.0)
            } else {
                0.0
            };
            let sheet_fill = sf0.max(sf90).min(1.0);
            hits.push(PairHit {
                th0,
                th1,
                dx: tx1 - tx0,
                dy: ty1 - ty0,
                vx,
                vy,
                tile_fill,
                sheet_fill,
            });
        }
        prob.remove_item(pk0);
        hits
    };

    // Stage 1: Coarse sweep over full 0..360 deg (7.5-deg steps = 48 angles + min_rect_angle family)
    // so asymmetric concave faces are tested on both sides, PLUS 0-deg spooning for concave crescents.
    let mut angles: Vec<f32> = (0..48).map(|k| (k as f32) * (TWO_PI / 48.0)).collect();
    let mra = (pre.pieces[t].min_rect_angle as f32).rem_euclid(TWO_PI);
    for q in 0..4 {
        angles.push((mra + (q as f32) * FRAC_PI_2).rem_euclid(TWO_PI));
    }

    let coarse_dy = [-0.35_f32, -0.18, -0.06, 0.0, 0.06, 0.18, 0.35];
    let mut best_by_tile: Vec<PairHit> = Vec::new();
    let mut best_by_sheet: Vec<PairHit> = Vec::new();

    for &th0 in &angles {
        if Instant::now() >= deadline {
            break;
        }
        for h in eval_pair(&mut prob, &mut s0, &mut s1, th0, false, &coarse_dy) {
            best_by_tile.push(h.clone());
            best_by_sheet.push(h);
        }
    }
    if single_fill < 0.72 {
        let mut spoon_angles: Vec<f32> = (0..24).map(|k| (k as f32) * (TWO_PI / 24.0)).collect();
        for q in 0..4 {
            spoon_angles.push((mra + (q as f32) * FRAC_PI_2).rem_euclid(TWO_PI));
        }
        for th0 in spoon_angles {
            if Instant::now() >= deadline {
                break;
            }
            for h in eval_pair(&mut prob, &mut s0, &mut s1, th0, true, &coarse_dy) {
                best_by_tile.push(h.clone());
                best_by_sheet.push(h);
            }
        }
    }
    best_by_tile.sort_by(|a, b| b.tile_fill.total_cmp(&a.tile_fill));
    best_by_sheet.sort_by(|a, b| b.sheet_fill.total_cmp(&a.sheet_fill));

    // Stage 2: Fine +-3 deg (1-deg step) + fine dy refinement around top-2 tile & top-2 sheet seeds.
    let mut refine_seeds: Vec<PairHit> = Vec::new();
    for h in best_by_sheet.iter().take(2).chain(best_by_tile.iter().take(2)) {
        if !refine_seeds.iter().any(|s| {
            (s.th0 - h.th0).abs() < 0.03
                && (s.th1 - h.th1).abs() < 0.03
                && (s.dy - h.dy).abs() < 8.0
        }) {
            refine_seeds.push(h.clone());
        }
    }

    let mut refined: Vec<PairHit> = Vec::new();
    for seed in refine_seeds {
        if Instant::now() >= deadline {
            break;
        }
        let same_orient = {
            let d = (seed.th1 - seed.th0).abs();
            d.min(TWO_PI - d) < 0.1
        };
        let rb0 = rotated_bbox_fast(shape.as_ref(), seed.th0);
        let rb1_th = if same_orient {
            seed.th0
        } else {
            (seed.th0 + PI).rem_euclid(TWO_PI)
        };
        let rb1 = rotated_bbox_fast(shape.as_ref(), rb1_th);
        let h0 = rb0.height().max(1.0);
        let c0y = 0.5 * (rb0.y_min + rb0.y_max);
        let c1y = 0.5 * (rb1.y_min + rb1.y_max);
        let base_df = (seed.dy + c1y - c0y) / h0;
        let fine_dy = [
            base_df - 0.06,
            base_df - 0.03,
            base_df - 0.015,
            base_df,
            base_df + 0.015,
            base_df + 0.03,
            base_df + 0.06,
        ];
        for d_deg in [-3.0_f32, -2.0, -1.0, 0.0, 1.0, 2.0, 3.0] {
            let th = (seed.th0 + d_deg.to_radians()).rem_euclid(TWO_PI);
            refined.extend(eval_pair(
                &mut prob,
                &mut s0,
                &mut s1,
                th,
                same_orient,
                &fine_dy,
            ));
        }
    }
    refined.extend(best_by_sheet.into_iter().take(4));
    refined.extend(best_by_tile.into_iter().take(4));

    // Pick top-2 distinct winners: #1 highest sheet_fill, #2 highest tile_fill (if meaningfully different).
    let mut winners: Vec<PairHit> = Vec::new();
    if let Some(best_s) = refined
        .iter()
        .max_by(|a, b| a.sheet_fill.total_cmp(&b.sheet_fill).then_with(|| a.tile_fill.total_cmp(&b.tile_fill)))
    {
        winners.push(best_s.clone());
    }
    if let Some(best_t) = refined
        .iter()
        .max_by(|a, b| a.tile_fill.total_cmp(&b.tile_fill).then_with(|| a.sheet_fill.total_cmp(&b.sheet_fill)))
    {
        let dup = winners.iter().any(|w| {
            (w.th0 - best_t.th0).abs() < 0.08
                && (w.th1 - best_t.th1).abs() < 0.08
                && (w.vx - best_t.vx).abs() < 12.0
                && (w.vy - best_t.vy).abs() < 12.0
        });
        if !dup {
            winners.push(best_t.clone());
        }
    }

    let n_types = pre.pieces.len();
    let mut out = Vec::new();
    for w in winners {
        let gain = w.tile_fill - single_fill;
        let d_th = (w.th1 - w.th0).abs();
        let is_spoon = d_th.min(TWO_PI - d_th) < 0.05;
        let accept_pair = (w.tile_fill >= 0.72 && (gain >= 0.035 || w.tile_fill >= 0.80))
            || (is_spoon && single_fill < 0.68 && gain >= 0.06 && w.tile_fill >= 0.50);
        let th1 = w.th1;
        let rb0 = rotated_bbox_fast(shape.as_ref(), w.th0);
        if accept_pair {
            let rb1 = rotated_bbox_fast(shape.as_ref(), th1);
            let x_min = rb0.x_min.min(w.dx + rb1.x_min);
            let x_max = rb0.x_max.max(w.dx + rb1.x_max);
            let y_min = rb0.y_min.min(w.dy + rb1.y_min);
            let y_max = rb0.y_max.max(w.dy + rb1.y_max);
            let cx = 0.5 * (x_min + x_max);
            let cy = 0.5 * (y_min + y_max);
            let local_bbox = Rect {
                x_min: x_min - cx,
                y_min: y_min - cy,
                x_max: x_max - cx,
                y_max: y_max - cy,
            };
            let mut type_counts = vec![0usize; n_types];
            type_counts[t] = 2;
            out.push(ClusterTemplate {
                id: 0,
                members: vec![
                    ClusterMemberSpec {
                        type_idx: t,
                        rel_dt: DTransformation::new(w.th0, (-cx, -cy)),
                    },
                    ClusterMemberSpec {
                        type_idx: t,
                        rel_dt: DTransformation::new(th1, (w.dx - cx, w.dy - cy)),
                    },
                ],
                type_counts,
                local_bbox,
                tile_vx: w.vx,
                tile_vy: w.vy,
                total_area: area2,
                box_fill: w.tile_fill,
                gain_over_single: gain,
                is_homogeneous: true,
            });
        }

        // 4-Copy Crescent Stack `((((` for concave crescents (runs even when 2-copy tile_fill < 0.72):
        // stacking 4 spooned copies raises finite-block density significantly over singletons.
        let demand = pre.pieces[t].quantity * pre.n_ub_eff;
        if is_spoon && single_fill < 0.72 && demand >= 12 {
            let strip4_dim = (diag * 10.0 + 400.0).max(2000.0);
            let margin4 = strip4_dim * 0.45;
            let items4: Vec<(Arc<Item>, usize)> = base_items
                .iter()
                .enumerate()
                .map(|(i, it)| (Arc::clone(it), if i == t { 4 } else { 0 }))
                .collect();
            if let Ok(strip4) = Strip::new(
                strip4_dim,
                cde_cfg,
                ShapeModifyConfig {
                    offset: None,
                    simplify_tolerance: None,
                    narrow_concavity_cutoff: None,
                },
                strip4_dim,
            ) && let Ok(mut prob4) = SPProblem::new(SPInstance::new(items4, strip4))
            {
                let mut poses4: Vec<(f32, f32)> = Vec::with_capacity(4);
                poses4.push((margin4, margin4));
                prob4.place_item(SPPlacement {
                    item_idx: t,
                    d_transf: DTransformation::new(w.th0, (margin4, margin4)),
                });
                let mut scratch4 = shape.as_ref().clone();
                let mut ok4 = true;
                for _ in 1..4 {
                    let (px, py) = *poses4.last().unwrap();
                    let cde4 = prob4.layout().cde();
                    let mut check_s = |s: f32| -> bool {
                        let tx = px + s * w.dx;
                        let ty = py + s * w.dy;
                        let tr = DTransformation::new(w.th0, (tx, ty)).compose();
                        if cde4.detect_surrogate_collision(shape.surrogate(), &tr, &NoFilter) {
                            return false;
                        }
                        scratch4.transform_from(shape.as_ref(), &tr);
                        !cde4.detect_poly_collision(&scratch4, &NoFilter)
                    };
                    let mut found: Option<(f32, f32)> = None;
                    let mut prev_s = 1.0_f32;
                    for si in 0..=12 {
                        let s = 1.0 + (si as f32 / 12.0) * 0.30;
                        if check_s(s) {
                            found = Some((prev_s, s));
                            break;
                        }
                        prev_s = s;
                    }
                    let Some((mut lo_s, mut hi_s)) = found else {
                        ok4 = false;
                        break;
                    };
                    if hi_s > lo_s + 1e-3 {
                        for _ in 0..6 {
                            let mid = 0.5 * (lo_s + hi_s);
                            if check_s(mid) {
                                hi_s = mid;
                            } else {
                                lo_s = mid;
                            }
                        }
                    }
                    let hi_s = if check_s(hi_s + 0.002) { hi_s + 0.002 } else { hi_s };
                    let nx = px + hi_s * w.dx;
                    let ny = py + hi_s * w.dy;
                    poses4.push((nx, ny));
                    prob4.place_item(SPPlacement {
                        item_idx: t,
                        d_transf: DTransformation::new(w.th0, (nx, ny)),
                    });
                }
                if ok4 {
                    let mut x4_min = f32::INFINITY;
                    let mut x4_max = f32::NEG_INFINITY;
                    let mut y4_min = f32::INFINITY;
                    let mut y4_max = f32::NEG_INFINITY;
                    for &(px, py) in &poses4 {
                        x4_min = x4_min.min(px + rb0.x_min);
                        x4_max = x4_max.max(px + rb0.x_max);
                        y4_min = y4_min.min(py + rb0.y_min);
                        y4_max = y4_max.max(py + rb0.y_max);
                    }
                    let pw4 = (x4_max - x4_min).max(1.0);
                    let ph4 = (y4_max - y4_min).max(1.0);
                    if pw4 + 2.0 * EPS_IN <= w_jagua || ph4 + 2.0 * EPS_IN <= w_jagua {
                        let cx4 = 0.5 * (x4_min + x4_max);
                        let cy4 = 0.5 * (y4_min + y4_max);
                        let local_bbox4 = Rect {
                            x_min: x4_min - cx4,
                            y_min: y4_min - cy4,
                            x_max: x4_max - cx4,
                            y_max: y4_max - cy4,
                        };
                        let members4: Vec<ClusterMemberSpec> = poses4
                            .into_iter()
                            .map(|(px, py)| ClusterMemberSpec {
                                type_idx: t,
                                rel_dt: DTransformation::new(w.th0, (px - cx4, py - cy4)),
                            })
                            .collect();
                        if let Ok((vx4, vy4)) =
                            measure_cluster_tile_pitch(base_items, &members4, local_bbox4)
                        {
                            let area4 = 4.0 * base_items[t].area();
                            let m_quads = (demand / 4).max(1) as f32;
                            let fb4 = |bw: f32, bh: f32, px: f32, py: f32| -> f32 {
                                if bh + 2.0 * EPS_IN > w_jagua {
                                    return 0.0;
                                }
                                let max_r = (((w_jagua - 2.0 - bh).max(0.0) / py).floor() as usize
                                    + 1)
                                .clamp(1, m_quads as usize);
                                let mut best_bf = 0.0_f32;
                                for r in 1..=max_r {
                                    let rf = r as f32;
                                    let cf = (m_quads / rf).ceil();
                                    let bh_tot = bh + (rf - 1.0) * py;
                                    let bw_tot = bw + (cf - 1.0) * px;
                                    let bf = (m_quads * area4) / (bw_tot * bh_tot).max(1.0);
                                    if bf > best_bf {
                                        best_bf = bf;
                                    }
                                }
                                best_bf.min(1.0)
                            };
                            let quad_fill = fb4(pw4, ph4, vx4, vy4)
                                .max(fb4(ph4, pw4, vy4, vx4))
                                .min((area4 / (vx4 * vy4).max(1.0)).min(1.0));
                            if quad_fill >= 0.62
                                && (quad_fill - single_fill) >= 0.06
                                && quad_fill > w.tile_fill + 0.02
                            {
                                let mut tc4 = vec![0usize; n_types];
                                tc4[t] = 4;
                                out.push(ClusterTemplate {
                                    id: 0,
                                    members: members4,
                                    type_counts: tc4,
                                    local_bbox: local_bbox4,
                                    tile_vx: vx4,
                                    tile_vy: vy4,
                                    total_area: area4,
                                    box_fill: quad_fill,
                                    gain_over_single: quad_fill - single_fill,
                                    is_homogeneous: true,
                                });
                            }
                        }
                    }
                }
            }
        }
    }
    Ok(out)
}

/// Discovers interlocking 2-piece cross-type lattice pairs `(t_a, t_b)` (e.g., Left/Right mirrors
/// or complementary curved pieces when flipping is forbidden), scored by true finite-block density.
fn discover_cross_tiling_pairs(
    pre: &PreprocessedProblem,
    base_items: &[Arc<Item>],
    t_a: usize,
    t_b: usize,
    single_fill_a: f32,
    single_fill_b: f32,
    deadline: Instant,
) -> Result<Vec<ClusterTemplate>> {
    let shape_a = base_items[t_a].shape_cd();
    let shape_b = base_items[t_b].shape_cd();
    let area_a = base_items[t_a].area();
    let area_b = base_items[t_b].area();
    let area2 = (area_a + area_b).max(1.0);
    let weighted_single_fill = (area_a * single_fill_a + area_b * single_fill_b) / area2;
    let w_jagua = pre.w_jagua_case_a();
    let diam = shape_a.diameter().max(shape_b.diameter()).max(10.0);
    let strip_dim = (diam * 8.0 + 400.0).max(2000.0);
    let margin = strip_dim * 0.45;
    let cde_cfg = default_cde_config();

    let items: Vec<(Arc<Item>, usize)> = base_items
        .iter()
        .enumerate()
        .map(|(i, it)| (Arc::clone(it), if i == t_a || i == t_b { 1 } else { 0 }))
        .collect();
    let strip = Strip::new(
        strip_dim,
        cde_cfg,
        ShapeModifyConfig {
            offset: None,
            simplify_tolerance: None,
            narrow_concavity_cutoff: None,
        },
        strip_dim,
    )?;
    let mut prob = SPProblem::new(SPInstance::new(items, strip))?;
    let mut s0 = shape_a.as_ref().clone();
    let mut s1 = shape_b.as_ref().clone();

    let m_pairs = (pre.pieces[t_a].quantity * pre.n_ub_eff)
        .min(pre.pieces[t_b].quantity * pre.n_ub_eff)
        .max(1) as f32;

    #[derive(Clone)]
    struct CrossHit {
        th0: f32,
        th1: f32,
        dx: f32,
        dy: f32,
        vx: f32,
        vy: f32,
        tile_fill: f32,
        sheet_fill: f32,
    }

    let eval_cross = |prob: &mut SPProblem,
                      s0: &mut SPolygon,
                      s1: &mut SPolygon,
                      th0: f32,
                      th1: f32,
                      dy_fracs: &[f32]|
     -> Vec<CrossHit> {
        let rb0 = rotated_bbox_fast(shape_a.as_ref(), th0);
        let rb1 = rotated_bbox_fast(shape_b.as_ref(), th1);
        let w0 = rb0.width().max(1.0);
        let h0 = rb0.height().max(1.0);
        let w1 = rb1.width().max(1.0);
        let c0x = 0.5 * (rb0.x_min + rb0.x_max);
        let c0y = 0.5 * (rb0.y_min + rb0.y_max);
        let c1x = 0.5 * (rb1.x_min + rb1.x_max);
        let c1y = 0.5 * (rb1.y_min + rb1.y_max);

        let tx0 = margin - c0x;
        let ty0 = margin - c0y;
        let dt0 = DTransformation::new(th0, (tx0, ty0));
        let pk0 = prob.place_item(SPPlacement {
            item_idx: t_a,
            d_transf: dt0,
        });

        let mut hits = Vec::with_capacity(dy_fracs.len());
        for &df in dy_fracs {
            let dy_box = df * h0;
            let ty1 = margin + dy_box - c1y;
            let cde0 = prob.layout().cde();
            let mut single_free = |dx_b: f32| -> bool {
                let tx = margin + dx_b - c1x;
                let tr = DTransformation::new(th1, (tx, ty1)).compose();
                if cde0.detect_surrogate_collision(shape_b.surrogate(), &tr, &NoFilter) {
                    return false;
                }
                s1.transform_from(shape_b.as_ref(), &tr);
                !cde0.detect_poly_collision(s1, &NoFilter)
            };
            let dx_lo = 0.0_f32;
            let dx_hi = 0.5 * (w0 + w1) + 2.0;
            let n_scan = 10usize;
            let mut first_free: Option<(f32, f32)> = None;
            let mut prev = dx_lo;
            for si in 0..=n_scan {
                let xp = dx_lo + (si as f32 / n_scan as f32) * (dx_hi - dx_lo);
                if single_free(xp) {
                    first_free = Some((prev, xp));
                    break;
                }
                prev = xp;
            }
            let Some((mut lo, mut hi)) = first_free else {
                continue;
            };
            if hi > lo + 1e-3 {
                for _ in 0..8 {
                    let mid = 0.5 * (lo + hi);
                    if single_free(mid) {
                        hi = mid;
                    } else {
                        lo = mid;
                    }
                }
            }
            let hi_safe = if single_free(hi + 0.02) { hi + 0.02 } else { hi };
            let tx1 = margin + hi_safe - c1x;
            let dt1 = DTransformation::new(th1, (tx1, ty1));

            let x_min = (tx0 + rb0.x_min).min(tx1 + rb1.x_min);
            let x_max = (tx0 + rb0.x_max).max(tx1 + rb1.x_max);
            let y_min = (ty0 + rb0.y_min).min(ty1 + rb1.y_min);
            let y_max = (ty0 + rb0.y_max).max(ty1 + rb1.y_max);
            let pw = (x_max - x_min).max(1.0);
            let ph = (y_max - y_min).max(1.0);
            if pw + 2.0 * EPS_IN > w_jagua && ph + 2.0 * EPS_IN > w_jagua {
                continue;
            }

            let pk1 = prob.place_item(SPPlacement {
                item_idx: t_b,
                d_transf: dt1,
            });
            let cde = prob.layout().cde();
            let mut pair_free = |sx: f32, sy: f32| -> bool {
                let tr0 = DTransformation::new(th0, (tx0 + sx, ty0 + sy)).compose();
                let tr1 = DTransformation::new(th1, (tx1 + sx, ty1 + sy)).compose();
                if cde.detect_surrogate_collision(shape_a.surrogate(), &tr0, &NoFilter)
                    || cde.detect_surrogate_collision(shape_b.surrogate(), &tr1, &NoFilter)
                {
                    return false;
                }
                s0.transform_from(shape_a.as_ref(), &tr0);
                if cde.detect_poly_collision(s0, &NoFilter) {
                    return false;
                }
                s1.transform_from(shape_b.as_ref(), &tr1);
                !cde.detect_poly_collision(s1, &NoFilter)
            };

            let xs = (0.25 * w0.min(w1)).max(0.20 * pw);
            let xe = pw + 0.5;
            let mut xlo = xs;
            let mut xhi = xe;
            if pair_free(xe, 0.0) {
                let mut prev = xs;
                for si in 0..=12 {
                    let xp = xs + (si as f32 / 12.0) * (xe - xs);
                    if pair_free(xp, 0.0) {
                        xlo = prev;
                        xhi = xp;
                        break;
                    }
                    prev = xp;
                }
                for _ in 0..7 {
                    let mid = 0.5 * (xlo + xhi);
                    if pair_free(mid, 0.0) {
                        xhi = mid;
                    } else {
                        xlo = mid;
                    }
                }
            }
            let vx = xhi.min(pw).max(1.0);
            let n_nbr = ((pw / vx).ceil() as i32).clamp(1, 8);
            let mut row_free = |sy: f32| -> bool {
                for k in -n_nbr..=n_nbr {
                    if !pair_free((k as f32) * vx, sy) {
                        return false;
                    }
                }
                true
            };
            let ys = 0.30 * ph;
            let ye = ph + 0.5;
            let mut ylo = ys;
            let mut yhi = ye;
            if row_free(ye) {
                let mut prev = ys;
                for si in 0..=12 {
                    let yp = ys + (si as f32 / 12.0) * (ye - ys);
                    if row_free(yp) {
                        ylo = prev;
                        yhi = yp;
                        break;
                    }
                    prev = yp;
                }
                for _ in 0..7 {
                    let mid = 0.5 * (ylo + yhi);
                    if row_free(mid) {
                        yhi = mid;
                    } else {
                        ylo = mid;
                    }
                }
            }
            let vy = yhi.min(ph).max(1.0);
            prob.remove_item(pk1);

            if pw > vx * 2.35 || ph > vy * 2.35 {
                continue;
            }
            let finite_block_fill = |bw: f32, bh: f32, px: f32, py: f32| -> f32 {
                if bh + 2.0 * EPS_IN > w_jagua {
                    return 0.0;
                }
                let max_r = (((w_jagua - 2.0 - bh).max(0.0) / py).floor() as usize + 1)
                    .clamp(1, m_pairs as usize);
                let mut best_bf = 0.0_f32;
                for r in 1..=max_r {
                    let rf = r as f32;
                    let cf = (m_pairs / rf).ceil();
                    let block_h = bh + (rf - 1.0) * py;
                    let block_w = bw + (cf - 1.0) * px;
                    let bf = (m_pairs * area2) / (block_w * block_h).max(1.0);
                    if bf > best_bf {
                        best_bf = bf;
                    }
                }
                best_bf.min(1.0)
            };
            let tile_fill = finite_block_fill(pw, ph, vx, vy)
                .max(finite_block_fill(ph, pw, vy, vx))
                .min((area2 / (vx * vy)).min(1.0));
            let sf0 = if ph + 2.0 * EPS_IN <= w_jagua {
                let avail = (w_jagua - 2.0 - ph).max(0.0);
                let nr = (avail / vy).floor() + 1.0;
                let cols = (m_pairs / nr.max(1.0)).ceil();
                let block_w = pw + (cols - 1.0) * vx;
                (m_pairs * area2) / (block_w * w_jagua).max(1.0)
            } else {
                0.0
            };
            let sf90 = if pw + 2.0 * EPS_IN <= w_jagua {
                let avail = (w_jagua - 2.0 - pw).max(0.0);
                let nr = (avail / vx).floor() + 1.0;
                let cols = (m_pairs / nr.max(1.0)).ceil();
                let block_w = ph + (cols - 1.0) * vy;
                (m_pairs * area2) / (block_w * w_jagua).max(1.0)
            } else {
                0.0
            };
            let sheet_fill = sf0.max(sf90).min(1.0);
            hits.push(CrossHit {
                th0,
                th1,
                dx: tx1 - tx0,
                dy: ty1 - ty0,
                vx,
                vy,
                tile_fill,
                sheet_fill,
            });
        }
        prob.remove_item(pk0);
        hits
    };

    let mb_a = (pre.pieces[t_a].min_rect_angle as f32).rem_euclid(TWO_PI);
    let mb_b = (pre.pieces[t_b].min_rect_angle as f32).rem_euclid(TWO_PI);
    let mut th0_list: Vec<f32> = (0..12).map(|k| (k as f32) * (PI / 12.0)).collect();
    th0_list.push(mb_a);
    th0_list.push((mb_a + FRAC_PI_2).rem_euclid(TWO_PI));

    let coarse_dy = [-0.60_f32, -0.40, -0.20, 0.0, 0.20, 0.40, 0.60];
    let mut best_by_tile: Vec<CrossHit> = Vec::new();
    let mut best_by_sheet: Vec<CrossHit> = Vec::new();

    for th0 in th0_list {
        if Instant::now() >= deadline {
            break;
        }
        let raw_th1 = [
            th0,
            th0 + PI,
            -th0,
            PI - th0,
            mb_b + (th0 - mb_a),
            mb_b + (th0 - mb_a) + PI,
            mb_b - (th0 - mb_a),
            mb_b - (th0 - mb_a) + PI,
        ];
        let mut th1_cands: Vec<f32> = Vec::with_capacity(8);
        for r in raw_th1 {
            let c = r.rem_euclid(TWO_PI);
            if !th1_cands.iter().any(|&e| {
                let d = (e - c).abs();
                d.min(TWO_PI - d) < 0.04
            }) {
                th1_cands.push(c);
            }
        }
        for th1 in th1_cands {
            if Instant::now() >= deadline {
                break;
            }
            for h in eval_cross(&mut prob, &mut s0, &mut s1, th0, th1, &coarse_dy) {
                best_by_tile.push(h.clone());
                best_by_sheet.push(h);
            }
        }
    }
    best_by_tile.sort_by(|a, b| b.tile_fill.total_cmp(&a.tile_fill));
    best_by_sheet.sort_by(|a, b| b.sheet_fill.total_cmp(&a.sheet_fill));

    // Fine refinement around top-1 sheet + top-1 tile seed.
    let mut refine_seeds: Vec<CrossHit> = Vec::new();
    for h in best_by_sheet.iter().take(1).chain(best_by_tile.iter().take(1)) {
        if !refine_seeds
            .iter()
            .any(|s| (s.th0 - h.th0).abs() < 0.04 && (s.th1 - h.th1).abs() < 0.04 && (s.dy - h.dy).abs() < 10.0)
        {
            refine_seeds.push(h.clone());
        }
    }
    let mut refined: Vec<CrossHit> = Vec::new();
    for seed in refine_seeds {
        if Instant::now() >= deadline {
            break;
        }
        let rb0 = rotated_bbox_fast(shape_a.as_ref(), seed.th0);
        let rb1 = rotated_bbox_fast(shape_b.as_ref(), seed.th1);
        let h0 = rb0.height().max(1.0);
        let c0y = 0.5 * (rb0.y_min + rb0.y_max);
        let c1y = 0.5 * (rb1.y_min + rb1.y_max);
        let base_df = (seed.dy + c1y - c0y) / h0;
        let fine_dy = [
            base_df - 0.05,
            base_df - 0.025,
            base_df,
            base_df + 0.025,
            base_df + 0.05,
        ];
        for d0 in [-2.0_f32, -1.0, 0.0, 1.0, 2.0] {
            if Instant::now() >= deadline {
                break;
            }
            let th0 = (seed.th0 + d0.to_radians()).rem_euclid(TWO_PI);
            for d1 in [-1.5_f32, 0.0, 1.5] {
                let th1 = (seed.th1 + d1.to_radians()).rem_euclid(TWO_PI);
                refined.extend(eval_cross(&mut prob, &mut s0, &mut s1, th0, th1, &fine_dy));
            }
        }
    }
    refined.extend(best_by_sheet.into_iter().take(3));
    refined.extend(best_by_tile.into_iter().take(3));

    let mut winners: Vec<CrossHit> = Vec::new();
    if let Some(best_s) = refined
        .iter()
        .max_by(|a, b| a.sheet_fill.total_cmp(&b.sheet_fill).then_with(|| a.tile_fill.total_cmp(&b.tile_fill)))
    {
        winners.push(best_s.clone());
    }
    if let Some(best_t) = refined
        .iter()
        .max_by(|a, b| a.tile_fill.total_cmp(&b.tile_fill).then_with(|| a.sheet_fill.total_cmp(&b.sheet_fill)))
    {
        let dup = winners.iter().any(|w| {
            (w.th0 - best_t.th0).abs() < 0.08
                && (w.th1 - best_t.th1).abs() < 0.08
                && (w.vx - best_t.vx).abs() < 12.0
                && (w.vy - best_t.vy).abs() < 12.0
        });
        if !dup {
            winners.push(best_t.clone());
        }
    }

    let n_types = pre.pieces.len();
    let mut out = Vec::new();
    for w in winners {
        let gain = w.tile_fill - weighted_single_fill;
        if !(w.tile_fill >= 0.74 && gain >= 0.035) {
            continue;
        }
        let rb0 = rotated_bbox_fast(shape_a.as_ref(), w.th0);
        let rb1 = rotated_bbox_fast(shape_b.as_ref(), w.th1);
        let x_min = rb0.x_min.min(w.dx + rb1.x_min);
        let x_max = rb0.x_max.max(w.dx + rb1.x_max);
        let y_min = rb0.y_min.min(w.dy + rb1.y_min);
        let y_max = rb0.y_max.max(w.dy + rb1.y_max);
        let cx = 0.5 * (x_min + x_max);
        let cy = 0.5 * (y_min + y_max);
        let local_bbox = Rect {
            x_min: x_min - cx,
            y_min: y_min - cy,
            x_max: x_max - cx,
            y_max: y_max - cy,
        };
        let mut type_counts = vec![0usize; n_types];
        type_counts[t_a] = 1;
        type_counts[t_b] = 1;
        out.push(ClusterTemplate {
            id: 0,
            members: vec![
                ClusterMemberSpec {
                    type_idx: t_a,
                    rel_dt: DTransformation::new(w.th0, (-cx, -cy)),
                },
                ClusterMemberSpec {
                    type_idx: t_b,
                    rel_dt: DTransformation::new(w.th1, (w.dx - cx, w.dy - cy)),
                },
            ],
            type_counts,
            local_bbox,
            tile_vx: w.vx,
            tile_vy: w.vy,
            total_area: area2,
            box_fill: w.tile_fill,
            gain_over_single: gain,
            is_homogeneous: false,
        });
    }
    Ok(out)
}

fn generate_cluster_candidates(
    pre: &PreprocessedProblem,
    base_items: &[Arc<Item>],
) -> (Vec<CandidateSpec>, Vec<f32>) {
    let n_types = pre.pieces.len();
    let w_jagua = pre.w_jagua_case_a();
    let sheet_area = (pre.input.l * pre.input.w) as f32;

    let mut h_min = vec![0.0_f32; n_types];
    let mut single_fill = vec![1.0_f32; n_types];
    let mut n_verts = vec![0usize; n_types];
    let mut is_circle = vec![false; n_types];

    for (t, piece) in pre.pieces.iter().enumerate() {
        let shape = base_items[t].shape_cd();
        n_verts[t] = shape.vertices().len();
        is_circle[t] = matches!(piece.shape, PieceShape::Circle { .. });
        let mb = rotated_bbox_fast(shape.as_ref(), piece.min_rect_angle as f32);
        h_min[t] = mb.height().min(mb.width()).max(1.0);
        single_fill[t] = (base_items[t].area() / mb.area().max(1.0)).clamp(0.1, 1.0);
    }

    let mut cands: Vec<CandidateSpec> = Vec::new();
    let mut push_cand = |member_types: Vec<usize>, h_target: f32, is_homogeneous: bool| {
        if member_types.len() >= 2
            && member_types.len() <= 6
            && h_target > 2.0
            && h_target <= w_jagua - 0.1
        {
            cands.push(CandidateSpec {
                member_types,
                h_target,
                is_homogeneous,
                is_ribbon: false,
            });
        }
    };

    // 1. Homogeneous clusters for dominant repeating piece types.
    let mut dom_types: Vec<usize> = (0..n_types)
        .filter(|&t| {
            let p = &pre.pieces[t];
            let demand = p.quantity * pre.n_ub_eff;
            let share = (p.area * p.quantity as f64) / pre.a_set.max(1.0);
            !is_circle[t] && single_fill[t] < 0.85 && demand >= 4 && share >= 0.04
        })
        .collect();
    dom_types.sort_by(|&a, &b| {
        let sa = pre.pieces[a].area * pre.pieces[a].quantity as f64;
        let sb = pre.pieces[b].area * pre.pieces[b].quantity as f64;
        sb.total_cmp(&sa)
    });
    dom_types.truncate(8);

    for (dom_rank, &t) in dom_types.iter().enumerate() {
        let demand = pre.pieces[t].quantity * pre.n_ub_eff;
        let hm = h_min[t];
        let heavy = n_verts[t] > 80;

        // Homogeneous m=2 pairs are now discovered directly via continuous-angle 2D tiling search;
        // keep a compact set of m=2/m=4 mini-GLS candidates for W/k-constrained & multi-row interlocks.
        let mut hk_list: Vec<f32> = (2..=12)
            .map(|k| (w_jagua - 2.0 * EPS_IN) / (k as f32) - 0.25)
            .filter(|&hk| hk >= 1.02 * hm && hk <= 2.10 * hm)
            .collect();
        hk_list.sort_by(|a, b| a.total_cmp(b));
        if hk_list.is_empty() && hm * 1.05 < w_jagua {
            hk_list.push((1.22 * hm).min(w_jagua - 0.5));
        }

        let max_h = if heavy { 1 } else if dom_rank < 2 { 2 } else { 1 };
        let picked_h: Vec<f32> = if hk_list.len() <= max_h {
            hk_list
        } else {
            vec![hk_list[0], *hk_list.last().unwrap()]
        };

        for &ht in &picked_h {
            if !heavy && dom_rank < 2 && demand >= 16 && base_items[t].area() * 4.0 <= 0.22 * sheet_area {
                push_cand(vec![t; 4], ht, true);
            } else {
                push_cand(vec![t; 2], ht, true);
            }
        }
    }

    // 2. Heterogeneous / cavity-filling clusters for concave pieces.
    let mut concave_hosts: Vec<usize> = (0..n_types)
        .filter(|&t| pre.pieces[t].solidity < 0.86 && n_verts[t] <= 80 && !is_circle[t])
        .collect();
    concave_hosts.sort_by(|&a, &b| pre.pieces[b].area.total_cmp(&pre.pieces[a].area));
    concave_hosts.truncate(3);

    let mut by_area_desc: Vec<usize> = (0..n_types).collect();
    by_area_desc.sort_by(|&a, &b| pre.pieces[b].area.total_cmp(&pre.pieces[a].area));

    for &host in &concave_hosts {
        let hp = &pre.pieces[host];
        let a_cav = hp.area / hp.solidity.max(0.1) - hp.area;
        let mut members = vec![host];
        let mut fill_sum = 0.0_f64;
        for &sm in &by_area_desc {
            if sm == host || members.len() >= 4 {
                continue;
            }
            let sp = &pre.pieces[sm];
            if sp.area > 0.85 * a_cav || fill_sum + sp.area > 0.85 * a_cav {
                continue;
            }
            if sp.quantity * pre.n_ub_eff < 4 {
                continue;
            }
            members.push(sm);
            fill_sum += sp.area;
        }
        if members.len() >= 2 {
            let ht = (1.18 * h_min[host]).min(w_jagua - 0.5);
            push_cand(members, ht, false);
        }
    }

    // Optional mixed pair of 2 distinct large slanted/concave pieces.
    let mut semi_concave: Vec<usize> = (0..n_types)
        .filter(|&t| pre.pieces[t].solidity < 0.90 && n_verts[t] <= 80 && !is_circle[t])
        .collect();
    semi_concave.sort_by(|&a, &b| pre.pieces[b].area.total_cmp(&pre.pieces[a].area));
    if semi_concave.len() >= 2 {
        let a = semi_concave[0];
        let b = semi_concave[1];
        let ratio = pre.pieces[b].area / pre.pieces[a].area.max(1.0);
        if ratio >= 0.4 && h_min[a] + h_min[b] <= 0.85 * w_jagua {
            let ht = (h_min[a].max(h_min[b]) * 1.45).min(w_jagua - 0.5);
            push_cand(vec![a, b], ht, false);
        }
    }

    // 3. Sheet-Width Ribbon-Complement Column Candidates `(k*A + B)` (strictly scoped to large-piece n_ub_eff <= 20):
    // Targets pieces whose 1..3-copy vertical stack leaves a 230..580 mm dead horizontal strip
    // below W = 1500 mm, pairing them with a complementary-height piece B so total column height fills [89%, 99.6%] of W.
    drop(push_cand);
    if pre.n_ub_eff <= 20 {
        let mut ribbon_types: Vec<usize> = (0..n_types)
            .filter(|&t| {
                !is_circle[t]
                    && n_verts[t] <= 80
                    && pre.pieces[t].quantity * pre.n_ub_eff >= 4
            })
            .collect();
        ribbon_types.sort_by(|&a, &b| {
            let sa = pre.pieces[a].area * (pre.pieces[a].quantity as f64);
            let sb = pre.pieces[b].area * (pre.pieces[b].quantity as f64);
            sb.total_cmp(&sa)
        });
        let mut dims_by_type: Vec<(f32, f32)> = Vec::with_capacity(n_types);
        for (t, piece) in pre.pieces.iter().enumerate() {
            let mb = rotated_bbox_fast(base_items[t].shape_cd().as_ref(), piece.min_rect_angle as f32);
            dims_by_type.push((mb.width().min(mb.height()), mb.width().max(mb.height())));
        }
        let mut ribbon_added = 0usize;
        'ribbon: for &a in ribbon_types.iter().take(8) {
            let (d_min_a, d_max_a) = dims_by_type[a];
            for h_a in [d_max_a, d_min_a] {
                if !(340.0..=980.0).contains(&h_a) {
                    continue;
                }
                let k = ((w_jagua - 2.0) / h_a).floor() as usize;
                if !(1..=3).contains(&k) || pre.pieces[a].quantity * pre.n_ub_eff < 3 * k {
                    continue;
                }
                let rem_h = w_jagua - (k as f32) * h_a;
                if !(230.0..=580.0).contains(&rem_h) {
                    continue;
                }
                let mut best_b: Option<(f32, usize)> = None;
                for &b in &ribbon_types {
                    if b == a || k * n_verts[a] + n_verts[b] > 240 {
                        continue;
                    }
                    let (d_min_b, d_max_b) = dims_by_type[b];
                    for h_b in [d_max_b, d_min_b] {
                        if h_b >= 0.65 * rem_h && h_b <= 0.985 * rem_h {
                            let cov = ((k as f32) * h_a + h_b) / w_jagua;
                            if cov >= 0.89 && best_b.is_none_or(|(bc, _)| cov > bc) {
                                best_b = Some((cov, b));
                            }
                        }
                    }
                }
                if let Some((_, b)) = best_b {
                    let mut members = vec![a; k];
                    members.push(b);
                    let dup = cands.iter().any(|c| c.member_types == members);
                    if !dup && members.len() >= 2 && members.len() <= 6 && w_jagua - 0.5 > 2.0 {
                        cands.push(CandidateSpec {
                            member_types: members,
                            h_target: w_jagua - 0.5,
                            is_homogeneous: false,
                            is_ribbon: true,
                        });
                        ribbon_added += 1;
                        if ribbon_added >= 6 {
                            break 'ribbon;
                        }
                    }
                }
            }
        }
    }

    cands.truncate(24);
    (cands, single_fill)
}

/// Fast multi-angle antiparallel seed finder for homogeneous pairs inside `h_target` using jagua-rs CDE.
/// Minimizes true 2D bounding-box area `w_pair * h_pair` (with vertical gravity drop) in <3 ms before mini-GLS.
fn seed_homogeneous_pair(
    base_items: &[Arc<Item>],
    t: usize,
    h_target: f32,
) -> Result<Option<(f32, DTransformation, DTransformation)>> {
    let shape = base_items[t].shape_cd();
    let cde_cfg = default_cde_config();
    let max_span = (shape.diameter() * 2.5).max(500.0);
    let items: Vec<(Arc<Item>, usize)> = base_items
        .iter()
        .enumerate()
        .map(|(i, it)| (Arc::clone(it), if i == t { 2 } else { 0 }))
        .collect();
    let strip = Strip::new(
        h_target,
        cde_cfg,
        ShapeModifyConfig {
            offset: None,
            simplify_tolerance: None,
            narrow_concavity_cutoff: None,
        },
        max_span,
    )?;
    let inst = SPInstance::new(items, strip);
    let mut prob = SPProblem::new(inst)?;
    let mut scratch = shape.as_ref().clone();

    let mut best: Option<(f32, f32, DTransformation, DTransformation)> = None; // (box_area, w_pair, dt0, dt1)
    // Probe full 0..360 deg (36 steps) so asymmetric concave faces point toward the sliding copy.
    for k in 0..36 {
        let th0 = (k as f32) * (TWO_PI / 36.0);
        let rb0 = rotated_bbox_fast(shape.as_ref(), th0);
        if rb0.height() + 2.0 * EPS_IN > h_target {
            continue;
        }
        let th1 = (th0 + PI).rem_euclid(TWO_PI);
        let rb1 = rotated_bbox_fast(shape.as_ref(), th1);
        if rb1.height() + 2.0 * EPS_IN > h_target {
            continue;
        }
        let tx0 = -rb0.x_min + EPS_IN;
        let ty0 = -rb0.y_min + EPS_IN;
        let dt0 = DTransformation::new(th0, (tx0, ty0));
        let pk0 = prob.place_item(SPPlacement { item_idx: t, d_transf: dt0 });
        let cde = prob.layout().cde();

        let ty1_min = -rb1.y_min + EPS_IN;
        let ty1_max = h_target - rb1.y_max - EPS_IN;
        let tx1_min = -rb1.x_min + EPS_IN;
        let tx1_hi = (tx0 + rb0.x_max - rb1.x_min + 2.0).min(max_span - rb1.x_max - EPS_IN);
        if tx1_min <= tx1_hi && ty1_min <= ty1_max {
            let n_y = if (ty1_max - ty1_min) > 2.0 { 9 } else { 1 };
            for yi in 0..n_y {
                let frac = if n_y == 1 { 0.0 } else { (yi as f32) / ((n_y - 1) as f32) };
                let ty1 = ty1_min + frac * (ty1_max - ty1_min);
                let mut is_free = |tx: f32, ty: f32| -> bool {
                    let tr = DTransformation::new(th1, (tx, ty)).compose();
                    if cde.detect_surrogate_collision(shape.surrogate(), &tr, &NoFilter) {
                        return false;
                    }
                    scratch.transform_from(shape.as_ref(), &tr);
                    !cde.detect_poly_collision(&scratch, &NoFilter)
                };
                // Coarse scan left-to-right to catch non-monotonic cavities/waists, then bisect x.
                let n_x = 12usize;
                let mut first_free: Option<(f32, f32)> = None;
                let mut prev_x = tx1_min;
                for xi in 0..=n_x {
                    let x_probe = tx1_min + (xi as f32 / n_x as f32) * (tx1_hi - tx1_min);
                    if is_free(x_probe, ty1) {
                        first_free = Some((prev_x, x_probe));
                        break;
                    }
                    prev_x = x_probe;
                }
                let Some((mut lo, mut hi)) = first_free else {
                    continue;
                };
                if hi > lo + 1e-3 {
                    for _ in 0..9 {
                        let mid = 0.5 * (lo + hi);
                        if is_free(mid, ty1) {
                            hi = mid;
                        } else {
                            lo = mid;
                        }
                    }
                }
                // Drop copy #1 downward toward ty1_min so vertical air is eliminated.
                let mut y_ok = ty1;
                if y_ok > ty1_min + 0.5 {
                    let (mut ylo, mut yhi) = (ty1_min, y_ok);
                    if is_free(hi, ylo) {
                        y_ok = ylo;
                    } else {
                        for _ in 0..8 {
                            let ym = 0.5 * (ylo + yhi);
                            if is_free(hi, ym) {
                                yhi = ym;
                            } else {
                                ylo = ym;
                            }
                        }
                        y_ok = yhi;
                    }
                }
                let w_pair = (tx0 + rb0.x_max).max(hi + rb1.x_max) - EPS_IN;
                let h_pair = (ty0 + rb0.y_max).max(y_ok + rb1.y_max) - EPS_IN;
                let box_area = w_pair * h_pair;
                if best.is_none_or(|(ba, _, _, _)| box_area < ba) {
                    best = Some((box_area, w_pair + EPS_IN, dt0, DTransformation::new(th1, (hi, y_ok))));
                }
            }
        }
        prob.remove_item(pk0);
    }
    Ok(best.map(|(_, wp, d0, d1)| (wp, d0, d1)))
}

fn find_fitting_angle(pre: &PreprocessedProblem, shape: &SPolygon, t: usize, h_target: f32, flip: bool) -> Option<(f32, Rect)> {
    let base = (pre.pieces[t].min_rect_angle as f32 + if flip { PI } else { 0.0 }).rem_euclid(TWO_PI);
    let probes = [
        base,
        (base + PI).rem_euclid(TWO_PI),
        (base + FRAC_PI_2).rem_euclid(TWO_PI),
        (base + 3.0 * FRAC_PI_2).rem_euclid(TWO_PI),
        0.0,
        PI,
        FRAC_PI_2,
        3.0 * FRAC_PI_2,
    ];
    for th in probes {
        let rb = rotated_bbox_fast(shape, th);
        if rb.height() + 2.0 * EPS_IN <= h_target {
            return Some((th, rb));
        }
    }
    for k in 0..36 {
        let th = (k as f32) * (TWO_PI / 36.0);
        let rb = rotated_bbox_fast(shape, th);
        if rb.height() + 2.0 * EPS_IN <= h_target {
            return Some((th, rb));
        }
    }
    None
}

/// Mini-GLS optimizer for a single 2..6 piece cluster candidate using Continuous3D.
fn optimize_cluster_template(
    pre: &PreprocessedProblem,
    base_items: &[Arc<Item>],
    cache: &PieceOrientCache,
    single_fill: &[f32],
    spec: &CandidateSpec,
    seed: u64,
    deadline: Instant,
) -> Result<Option<ClusterTemplate>> {
    if Instant::now() >= deadline {
        return Ok(None);
    }
    let n_types = pre.pieces.len();
    let mut type_counts = vec![0usize; n_types];
    for &t in &spec.member_types {
        type_counts[t] += 1;
    }

    let cde_cfg = default_cde_config();
    let items: Vec<(Arc<Item>, usize)> = base_items
        .iter()
        .enumerate()
        .map(|(t, it)| (Arc::clone(it), type_counts[t]))
        .collect();

    // Initialize collision-free poses inside `h_target`.
    // For homogeneous pairs/quads, seed via fast 18-angle antiparallel CDE search so GLS starts pre-interlocked.
    let mut init_poses: Vec<(usize, DTransformation)> = Vec::with_capacity(spec.member_types.len());
    let mut total_area = 0.0_f32;
    let mut weighted_single_fill = 0.0_f32;
    for &t in &spec.member_types {
        let a = base_items[t].area();
        total_area += a;
        weighted_single_fill += a * single_fill[t];
    }

    let mut init_w = 0.0_f32;
    if spec.is_homogeneous && (spec.member_types.len() == 2 || spec.member_types.len() == 4) {
        let t = spec.member_types[0];
        if let Some((pair_w, dt0, dt1)) = seed_homogeneous_pair(base_items, t, spec.h_target)? {
            if spec.member_types.len() == 2 {
                init_poses.push((t, dt0));
                init_poses.push((t, dt1));
                init_w = pair_w + 1.0;
            } else {
                // Slide a second copy of the interlocked pair left into pair 0's bevel/step via CDE bisection.
                let shape = base_items[t].shape_cd();
                let probe_strip = Strip::new(
                    spec.h_target,
                    cde_cfg,
                    ShapeModifyConfig {
                        offset: None,
                        simplify_tolerance: None,
                        narrow_concavity_cutoff: None,
                    },
                    (2.0 * pair_w + 10.0).max(50.0),
                )?;
                let mut probe_prob = SPProblem::new(SPInstance::new(items.clone(), probe_strip))?;
                probe_prob.place_item(SPPlacement { item_idx: t, d_transf: dt0 });
                probe_prob.place_item(SPPlacement { item_idx: t, d_transf: dt1 });
                let cde = probe_prob.layout().cde();
                let mut s0 = shape.as_ref().clone();
                let mut s1 = shape.as_ref().clone();
                let mut pair_free = |shift: f32| -> bool {
                    let tr0 = DTransformation::new(dt0.rotation(), (dt0.translation().0 + shift, dt0.translation().1)).compose();
                    let tr1 = DTransformation::new(dt1.rotation(), (dt1.translation().0 + shift, dt1.translation().1)).compose();
                    if cde.detect_surrogate_collision(shape.surrogate(), &tr0, &NoFilter)
                        || cde.detect_surrogate_collision(shape.surrogate(), &tr1, &NoFilter)
                    {
                        return false;
                    }
                    s0.transform_from(shape.as_ref(), &tr0);
                    s1.transform_from(shape.as_ref(), &tr1);
                    !cde.detect_poly_collision(&s0, &NoFilter) && !cde.detect_poly_collision(&s1, &NoFilter)
                };
                let (mut lo, mut hi) = (0.25 * pair_w, pair_w + 1.0);
                for _ in 0..10 {
                    let mid = 0.5 * (lo + hi);
                    if pair_free(mid) {
                        hi = mid;
                    } else {
                        lo = mid;
                    }
                }
                let shift = if pair_free(hi + 0.02) { hi + 0.02 } else { hi };
                init_poses.push((t, dt0));
                init_poses.push((t, dt1));
                init_poses.push((t, DTransformation::new(dt0.rotation(), (dt0.translation().0 + shift, dt0.translation().1))));
                init_poses.push((t, DTransformation::new(dt1.rotation(), (dt1.translation().0 + shift, dt1.translation().1))));
                init_w = pair_w + shift + 1.0;
            }
        }
    }

    if init_poses.is_empty() {
        let mut col_x = 1.0_f32;
        let mut col_y = EPS_IN + 0.2;
        let mut col_max_x = 1.0_f32;
        for (idx, &t) in spec.member_types.iter().enumerate() {
            let shape = base_items[t].shape_cd();
            let Some((th, rb)) = find_fitting_angle(pre, shape.as_ref(), t, spec.h_target, idx % 2 == 1)
            else {
                return Ok(None);
            };
            if col_y + rb.height() + EPS_IN + 0.2 > spec.h_target && col_y > EPS_IN + 0.5 {
                col_x = col_max_x + 1.0;
                col_y = EPS_IN + 0.2;
            }
            let tx = col_x - rb.x_min;
            let ty = col_y - rb.y_min;
            col_y += rb.height() + 1.0;
            col_max_x = col_max_x.max(tx + rb.x_max);
            init_poses.push((t, DTransformation::new(th, (tx, ty))));
        }
        init_w = (col_max_x + 2.0).max(10.0);
    }
    let init_w = init_w.max(10.0);
    let strip = Strip::new(
        spec.h_target,
        cde_cfg,
        ShapeModifyConfig {
            offset: None,
            simplify_tolerance: None,
            narrow_concavity_cutoff: None,
        },
        init_w,
    )?;
    let inst = SPInstance::new(items, strip);
    let mut prob = SPProblem::new(inst)?;
    for &(t, dt) in &init_poses {
        prob.place_item(SPPlacement {
            item_idx: t,
            d_transf: dt,
        });
    }
    if !prob.layout().is_collision_free() {
        return Ok(None);
    }

    let mut best_sol = prob.save();
    let mut best_w = prob.strip_width();
    let w_lb = (total_area / spec.h_target).max(1.0);
    let mut tracker = CollisionTracker::from_problem(&prob, n_types);
    let mut weights = GlsWeights::new(tracker.n);
    let mut rng = FastRng::seed_from_u64(seed);
    let mut cand_buf: Vec<usize> = Vec::with_capacity(tracker.n);

    // Compact step schedule: 12% -> 5% -> 2% -> 0.8% -> 0.3%.
    let steps = [0.12_f32, 0.05, 0.02, 0.008, 0.003];
    let mut step_idx = 0usize;

    while step_idx < steps.len() && Instant::now() < deadline && best_w > w_lb * 1.005 {
        let w_next = (best_w * (1.0 - steps[step_idx])).max(w_lb);
        if w_next >= best_w - 0.1 {
            step_idx += 1;
            continue;
        }

        let mut solved = false;
        for attempt in 0..2 {
            if Instant::now() >= deadline {
                break;
            }
            prob.restore(&best_sol);
            let split = if attempt == 0 {
                best_w * 0.5
            } else {
                best_w * rng.range_f32(0.2, 0.8)
            };
            shrink_strip_at_split(&mut prob, w_next, split)?;
            tracker.rebuild_from_problem(&prob);
            if tracker.is_separated() && prob.layout().is_collision_free() {
                solved = true;
                break;
            }
            weights.reset();

            let mut min_loss = tracker.total_loss;
            let mut best_infeas = prob.save();
            let mut best_infeas_snap = tracker.save_snapshot();
            let mut strikes = 0usize;

            'sep: while strikes < 2 && Instant::now() < deadline {
                let mut no_imprv = 0usize;
                let strike_start = tracker.total_loss;
                while no_imprv < 40 && Instant::now() < deadline {
                    cand_buf.clear();
                    for id in 0..tracker.n {
                        if tracker.item_total_loss(id) > 0.0 {
                            cand_buf.push(id);
                        }
                    }
                    rng.shuffle(&mut cand_buf);
                    for &id in &cand_buf {
                        if tracker.item_total_loss(id) <= 0.0 {
                            continue;
                        }
                        if let Some(new_dt) = search_best_move_for_item(
                            &prob,
                            &mut tracker,
                            &weights,
                            cache,
                            RotationPolicy::Continuous3D,
                            id,
                            w_next,
                            spec.h_target,
                            &mut rng,
                        ) {
                            tracker.apply_move(&mut prob, id, new_dt);
                            if tracker.is_separated() && prob.layout().is_collision_free() {
                                solved = true;
                                break 'sep;
                            }
                        }
                    }
                    if tracker.total_loss < min_loss {
                        if tracker.total_loss < min_loss * 0.98 {
                            no_imprv = 0;
                        }
                        min_loss = tracker.total_loss;
                        best_infeas = prob.save();
                        best_infeas_snap = tracker.save_snapshot();
                    } else {
                        no_imprv += 1;
                    }
                    weights.update(&tracker);
                }
                if strike_start * 0.98 <= min_loss {
                    strikes += 1;
                } else {
                    strikes = 0;
                }
                prob.restore(&best_infeas);
                tracker.restore_snapshot_for_problem(&prob, &best_infeas_snap);
            }

            if solved {
                break;
            }
        }

        if solved {
            // Re-center x slack immediately if all pieces sit strictly inside [0, w_next].
            let (mut x_lo, mut x_hi) = (f32::INFINITY, f32::NEG_INFINITY);
            for pi in prob.layout().placed_items().values() {
                let b = pi.shape().bbox();
                x_lo = x_lo.min(b.x_min);
                x_hi = x_hi.max(b.x_max);
            }
            if x_lo > EPS_IN + 0.2 {
                let shift = x_lo - EPS_IN;
                let moved: Vec<(PItemKey, usize, DTransformation)> = prob
                    .layout()
                    .placed_items()
                    .iter()
                    .map(|(pk, pi)| {
                        let dt = pi.d_transf();
                        let (tx, ty) = dt.translation();
                        (pk, pi.item().idx(), DTransformation::new(dt.rotation(), (tx - shift, ty)))
                    })
                    .collect();
                for (pk, t, dt) in moved {
                    prob.remove_item(pk);
                    prob.place_item(SPPlacement { item_idx: t, d_transf: dt });
                }
                x_hi -= shift;
            }
            let tight_w = (x_hi + 0.05).min(w_next);
            if tight_w < w_next - 0.1 {
                let _ = prob.change_strip_width(tight_w);
            }
            if prob.layout().is_collision_free() {
                best_sol = prob.save();
                best_w = best_sol.strip_width();
            }
        } else {
            step_idx += 1;
        }
    }

    prob.restore(&best_sol);
    if !prob.layout().is_collision_free() {
        return Ok(None);
    }

    // Compact vertical slack downward so clusters never carry wasted ceiling air from h_target.
    let pks_by_y: Vec<(PItemKey, usize, f32)> = {
        let mut v: Vec<_> = prob
            .layout()
            .placed_items()
            .iter()
            .map(|(pk, pi)| (pk, pi.item().idx(), pi.shape().bbox().y_min))
            .collect();
        v.sort_by(|a, b| a.2.total_cmp(&b.2));
        v
    };
    let mut y_scratch: Vec<SPolygon> = base_items
        .iter()
        .map(|it| it.shape_cd().as_ref().clone())
        .collect();
    for (pk, t, _) in pks_by_y {
        let dt = prob.layout().placed_items()[pk].d_transf();
        let b = prob.layout().placed_items()[pk].shape().bbox();
        let drop_max = (b.y_min - EPS_IN).max(0.0);
        if drop_max < 0.2 {
            continue;
        }
        prob.remove_item(pk);
        let (tx, ty) = dt.translation();
        let th = dt.rotation();
        let shape = prob.instance().item(t).shape_cd();
        let cde = prob.layout().cde();
        let mut free_at = |dy: f32| -> bool {
            let tr = DTransformation::new(th, (tx, ty - dy)).compose();
            if cde.detect_surrogate_collision(shape.surrogate(), &tr, &NoFilter) {
                return false;
            }
            y_scratch[t].transform_from(shape.as_ref(), &tr);
            !cde.detect_poly_collision(&y_scratch[t], &NoFilter)
        };
        let best_drop = if free_at(drop_max) {
            drop_max
        } else {
            let (mut lo, mut hi) = (0.0_f32, drop_max);
            for _ in 0..9 {
                let mid = 0.5 * (lo + hi);
                if free_at(mid) {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            let backed = (lo - 0.02).max(0.0);
            if free_at(backed) { backed } else { lo }
        };
        prob.place_item(SPPlacement {
            item_idx: t,
            d_transf: DTransformation::new(th, (tx, ty - best_drop)),
        });
    }
    if !prob.layout().is_collision_free() {
        prob.restore(&best_sol);
    }

    let mut x_min = f32::INFINITY;
    let mut y_min = f32::INFINITY;
    let mut x_max = f32::NEG_INFINITY;
    let mut y_max = f32::NEG_INFINITY;
    let mut raw_members = Vec::with_capacity(prob.n_placed_items());
    for pi in prob.layout().placed_items().values() {
        let b = pi.shape().bbox();
        x_min = x_min.min(b.x_min);
        y_min = y_min.min(b.y_min);
        x_max = x_max.max(b.x_max);
        y_max = y_max.max(b.y_max);
        raw_members.push((pi.item().idx(), pi.d_transf()));
    }
    let cx = 0.5 * (x_min + x_max);
    let cy = 0.5 * (y_min + y_max);
    let local_bbox = Rect {
        x_min: x_min - cx,
        y_min: y_min - cy,
        x_max: x_max - cx,
        y_max: y_max - cy,
    };
    let w_jagua = pre.w_jagua_case_a();
    if local_bbox.height() + 2.0 * EPS_IN > w_jagua && local_bbox.width() + 2.0 * EPS_IN > w_jagua {
        return Ok(None);
    }

    let members: Vec<ClusterMemberSpec> = raw_members
        .into_iter()
        .map(|(type_idx, dt)| {
            let (tx, ty) = dt.translation();
            ClusterMemberSpec {
                type_idx,
                rel_dt: DTransformation::new(dt.rotation(), (tx - cx, ty - cy)),
            }
        })
        .collect();

    let (tile_vx, tile_vy) = measure_cluster_tile_pitch(base_items, &members, local_bbox)
        .unwrap_or((local_bbox.width().max(1.0), local_bbox.height().max(1.0)));
    let tile_area = (tile_vx * tile_vy).max(1e-3);
    let box_fill = (total_area / tile_area).min(1.0);
    let avg_single_fill = weighted_single_fill / total_area.max(1e-3);
    let gain_over_single = box_fill - avg_single_fill;

    let full_col_sheet_eff = if spec.is_ribbon
        && !spec.is_homogeneous
        && local_bbox.height() >= 0.86 * w_jagua
    {
        total_area / (local_bbox.width().max(1.0) * w_jagua)
    } else {
        0.0
    };
    let accept = (gain_over_single >= 0.025
        && ((box_fill >= 0.72 && gain_over_single >= 0.035)
            || (spec.is_homogeneous && box_fill >= 0.80)))
        || (spec.is_ribbon
            && full_col_sheet_eff >= 0.72
            && box_fill >= 0.70
            && gain_over_single >= 0.01);
    if !accept {
        return Ok(None);
    }

    Ok(Some(ClusterTemplate {
        id: 0,
        members,
        type_counts,
        local_bbox,
        tile_vx,
        tile_vy,
        total_area,
        box_fill,
        gain_over_single,
        is_homogeneous: spec.is_homogeneous,
    }))
}

/// Phase 1 entry point: parallel discovery of tight ClusterTemplates.
pub fn coarsen_clusters(
    pre: &PreprocessedProblem,
    base_items: &[Arc<Item>],
    cache: &PieceOrientCache,
    budget: Duration,
    threads: usize,
    seed: u64,
) -> Result<Vec<ClusterTemplate>> {
    if budget < Duration::from_millis(120) || pre.n_ub_eff < 2 {
        return Ok(Vec::new());
    }
    let (cands, single_fill) = generate_cluster_candidates(pre, base_items);
    let max_piece_area = pre
        .pieces
        .iter()
        .map(|p| p.area)
        .fold(0.0_f64, f64::max);
    let mut dom_tiling_types: Vec<usize> = (0..pre.pieces.len())
        .filter(|&t| {
            let p = &pre.pieces[t];
            let demand = p.quantity * pre.n_ub_eff;
            let share = (p.area * p.quantity as f64) / pre.a_set.max(1.0);
            let eff_box_area = (p.area as f32 / single_fill[t].clamp(0.22, 1.0)) as f64;
            let is_crescent = single_fill[t] < 0.58 && demand >= 6;
            // Pair large irregular pieces AND high-waste concave crescents (e.g. curved collars up to 256v);
            // keep near-rectangular belts & tiny pieces as free singletons.
            !matches!(p.shape, PieceShape::Circle { .. })
                && single_fill[t] < 0.85
                && (p.area >= 0.12 * max_piece_area
                    || (is_crescent && eff_box_area >= 0.14 * max_piece_area))
                && base_items[t].shape_cd().vertices().len() <= 260
                && demand >= 4
                && share >= 0.014
        })
        .collect();
    dom_tiling_types.sort_by(|&a, &b| {
        let sa = (pre.pieces[a].area / (single_fill[a].clamp(0.30, 1.0) as f64))
            * (pre.pieces[a].quantity as f64);
        let sb = (pre.pieces[b].area / (single_fill[b].clamp(0.30, 1.0) as f64))
            * (pre.pieces[b].quantity as f64);
        sb.total_cmp(&sa)
    });
    dom_tiling_types.truncate(12);

    // Discover cross-type mirror / complementary pairs `(t_a, t_b)` (critical when flipping is forbidden).
    let min_cross_area_ratio = if pre.pieces.len() >= 10 { 0.45 } else { 0.60 };
    let mut cross_pair_scored: Vec<(bool, f64, usize, usize)> = Vec::new();
    for i in 0..dom_tiling_types.len() {
        for j in (i + 1)..dom_tiling_types.len() {
            let t_a = dom_tiling_types[i];
            let t_b = dom_tiling_types[j];
            let pa = &pre.pieces[t_a];
            let pb = &pre.pieces[t_b];
            let area_ratio = pa.area.min(pb.area) / pa.area.max(pb.area).max(1.0);
            if area_ratio < min_cross_area_ratio {
                continue;
            }
            let perim_ratio = pa.perimeter.min(pb.perimeter) / pa.perimeter.max(pb.perimeter).max(1.0);
            let is_near_mirror = area_ratio >= 0.92 && perim_ratio >= 0.92;
            let combined_demand_area =
                (pa.quantity.min(pb.quantity) as f64) * (pa.area + pb.area);
            cross_pair_scored.push((is_near_mirror, combined_demand_area, t_a, t_b));
        }
    }
    cross_pair_scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.total_cmp(&a.1)));
    let cross_pair_cands: Vec<(usize, usize)> = cross_pair_scored
        .into_iter()
        .take(10)
        .map(|(_, _, a, b)| (a, b))
        .collect();

    if cands.is_empty() && dom_tiling_types.is_empty() {
        return Ok(Vec::new());
    }

    let max_verts = base_items
        .iter()
        .map(|it| it.shape_cd().vertices().len())
        .max()
        .unwrap_or(0);
    let hard_cap = Duration::from_millis(3200).min(budget);
    let global_deadline = Instant::now() + hard_cap;
    let total_jobs = cands.len() + dom_tiling_types.len() + cross_pair_cands.len();
    let n_workers = threads.clamp(1, total_jobs.max(1));
    let waves = cands.len().max(1).div_ceil(n_workers).max(1) as u64;
    let per_cand_ms: u64 = if max_verts > 80 {
        ((hard_cap.as_millis() as u64) / waves).clamp(80, 160)
    } else {
        ((hard_cap.as_millis() as u64) / waves).clamp(150, 450)
    };
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(n_workers)
        .build()?;

    let ((tiling_raw, cross_raw), raw): (
        (Vec<Result<Vec<ClusterTemplate>>>, Vec<Result<Vec<ClusterTemplate>>>),
        Vec<Result<Option<ClusterTemplate>>>,
    ) = pool.install(|| {
        rayon::join(
            || {
                rayon::join(
                    || {
                        dom_tiling_types
                            .par_iter()
                            .map(|&t| {
                                discover_tiling_pairs_for_type(
                                    pre,
                                    base_items,
                                    t,
                                    single_fill[t],
                                    global_deadline,
                                )
                            })
                            .collect()
                    },
                    || {
                        cross_pair_cands
                            .par_iter()
                            .map(|&(t_a, t_b)| {
                                discover_cross_tiling_pairs(
                                    pre,
                                    base_items,
                                    t_a,
                                    t_b,
                                    single_fill[t_a],
                                    single_fill[t_b],
                                    global_deadline,
                                )
                            })
                            .collect()
                    },
                )
            },
            || {
                cands
                    .par_iter()
                    .enumerate()
                    .map(|(idx, spec)| {
                        let c_deadline = (Instant::now() + Duration::from_millis(per_cand_ms))
                            .min(global_deadline);
                        let c_seed = seed.wrapping_add(
                            ((idx + 1) as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15),
                        );
                        optimize_cluster_template(
                            pre,
                            base_items,
                            cache,
                            &single_fill,
                            spec,
                            c_seed,
                            c_deadline,
                        )
                    })
                    .collect()
            },
        )
    });

    let mut templates: Vec<ClusterTemplate> = Vec::new();
    for r in tiling_raw {
        templates.extend(r?);
    }
    for r in cross_raw {
        templates.extend(r?);
    }
    for r in raw {
        if let Some(tpl) = r? {
            templates.push(tpl);
        }
    }
    templates.retain(|tpl| {
        is_cluster_valid_at_large_x(pre, base_items, &tpl.members, tpl.local_bbox)
    });

    let w_jagua = pre.w_jagua_case_a();
    let tpl_sheet_eff = |t: &ClusterTemplate| -> f32 {
        let pw = t.local_bbox.width().max(1.0);
        let ph = t.local_bbox.height().max(1.0);
        let m_copies = t
            .type_counts
            .iter()
            .enumerate()
            .filter(|&(_, &c)| c > 0)
            .map(|(ti, &c)| (pre.pieces[ti].quantity * pre.n_ub_eff) / c)
            .min()
            .unwrap_or(0)
            .max(1) as f32;
        let sf0 = if ph + 2.0 * EPS_IN <= w_jagua {
            let nr = ((w_jagua - 2.0 - ph).max(0.0) / t.tile_vy.max(1.0)).floor() + 1.0;
            let cols = (m_copies / nr.max(1.0)).ceil();
            let block_w = pw + (cols - 1.0) * t.tile_vx.max(1.0);
            (m_copies * t.total_area) / (block_w * w_jagua).max(1.0)
        } else {
            0.0
        };
        let sf90 = if pw + 2.0 * EPS_IN <= w_jagua {
            let nr = ((w_jagua - 2.0 - pw).max(0.0) / t.tile_vx.max(1.0)).floor() + 1.0;
            let cols = (m_copies / nr.max(1.0)).ceil();
            let block_w = ph + (cols - 1.0) * t.tile_vy.max(1.0);
            (m_copies * t.total_area) / (block_w * w_jagua).max(1.0)
        } else {
            0.0
        };
        sf0.max(sf90).min(1.0)
    };
    let tpl_rank = |t: &ClusterTemplate| -> f32 {
        let se = tpl_sheet_eff(t);
        (0.55 * se + 0.45 * t.box_fill) * (1.0 + 0.35 * t.gain_over_single.max(0.0))
    };
    templates.sort_by(|a, b| tpl_rank(b).total_cmp(&tpl_rank(a)));

    // Deduplicate near-identical templates with the same type composition and similar pitches.
    let mut dedup: Vec<ClusterTemplate> = Vec::new();
    for mut tpl in templates {
        let dup = dedup.iter().any(|e| {
            e.type_counts == tpl.type_counts
                && (e.tile_vx - tpl.tile_vx).abs() < 8.0
                && (e.tile_vy - tpl.tile_vy).abs() < 8.0
                && (e.local_bbox.height() - tpl.local_bbox.height()).abs() < 12.0
        });
        if !dup {
            tpl.id = dedup.len();
            dedup.push(tpl);
        }
    }

    if trace_enabled() {
        for t in &dedup {
            eprintln!(
                "[COARSEN] tpl#{} m={} homo={} box={:.1}x{:.1} pitch={:.1}x{:.1} fill={:.1}% se={:.1}% gain={:+.1}%",
                t.id,
                t.members.len(),
                t.is_homogeneous,
                t.local_bbox.width(),
                t.local_bbox.height(),
                t.tile_vx,
                t.tile_vy,
                t.box_fill * 100.0,
                tpl_sheet_eff(t) * 100.0,
                t.gain_over_single * 100.0
            );
        }
    }

    Ok(dedup)
}

#[derive(Clone, Copy)]
enum DecompMode {
    BestScore,
    HomogeneousFirst,
    HeterogeneousFirst,
}

fn decompose_sets_to_clusters(
    pre: &PreprocessedProblem,
    templates: &[ClusterTemplate],
    n_sets: usize,
    mode: DecompMode,
) -> Vec<usize> {
    let w_jagua = pre.w_jagua_case_a();
    let mut rem: Vec<usize> = pre.pieces.iter().map(|p| p.quantity * n_sets).collect();
    let mut order: Vec<usize> = (0..templates.len()).collect();
    let score_of = |i: usize| -> f32 {
        let t = &templates[i];
        let pw = t.local_bbox.width().max(1.0);
        let ph = t.local_bbox.height().max(1.0);
        let m_copies = t
            .type_counts
            .iter()
            .enumerate()
            .filter(|&(_, &c)| c > 0)
            .map(|(ti, &c)| rem[ti] / c)
            .min()
            .unwrap_or(0)
            .max(1) as f32;
        let sf0 = if ph + 2.0 * EPS_IN <= w_jagua {
            let nr = ((w_jagua - 2.0 - ph).max(0.0) / t.tile_vy.max(1.0)).floor() + 1.0;
            let cols = (m_copies / nr.max(1.0)).ceil();
            let block_w = pw + (cols - 1.0) * t.tile_vx.max(1.0);
            (m_copies * t.total_area) / (block_w * w_jagua).max(1.0)
        } else {
            0.0
        };
        let sf90 = if pw + 2.0 * EPS_IN <= w_jagua {
            let nr = ((w_jagua - 2.0 - pw).max(0.0) / t.tile_vx.max(1.0)).floor() + 1.0;
            let cols = (m_copies / nr.max(1.0)).ceil();
            let block_w = ph + (cols - 1.0) * t.tile_vy.max(1.0);
            (m_copies * t.total_area) / (block_w * w_jagua).max(1.0)
        } else {
            0.0
        };
        let se = sf0.max(sf90).min(1.0);
        match mode {
            DecompMode::BestScore => (0.60 * se + 0.40 * t.box_fill) * (1.0 + 0.3 * t.gain_over_single.max(0.0)),
            DecompMode::HomogeneousFirst => (0.35 * se + 0.65 * t.box_fill) * (1.0 + 0.3 * t.gain_over_single.max(0.0)),
            DecompMode::HeterogeneousFirst => (0.50 * se + 0.50 * t.box_fill) * (1.0 + 0.4 * t.gain_over_single.max(0.0)),
        }
    };
    order.sort_by(|&a, &b| match mode {
        DecompMode::BestScore => score_of(b).total_cmp(&score_of(a)),
        DecompMode::HomogeneousFirst => templates[b]
            .is_homogeneous
            .cmp(&templates[a].is_homogeneous)
            .then_with(|| score_of(b).total_cmp(&score_of(a))),
        DecompMode::HeterogeneousFirst => templates[a]
            .is_homogeneous
            .cmp(&templates[b].is_homogeneous)
            .then_with(|| score_of(b).total_cmp(&score_of(a))),
    });

    let mut chosen: Vec<usize> = Vec::new();
    for idx in order {
        let tpl = &templates[idx];
        let max_copies = tpl
            .type_counts
            .iter()
            .enumerate()
            .filter(|&(_, &c)| c > 0)
            .map(|(t, &c)| rem[t] / c)
            .min()
            .unwrap_or(0);
        if max_copies == 0 {
            continue;
        }
        for (t, &c) in tpl.type_counts.iter().enumerate() {
            rem[t] -= c * max_copies;
        }
        for _ in 0..max_copies {
            chosen.push(idx);
        }
    }

    // Place higher-area-share template groups cleanly together (largest template first) so grids stay contiguous.
    chosen.sort_by(|&a, &b| {
        templates[b]
            .total_area
            .total_cmp(&templates[a].total_area)
            .then_with(|| a.cmp(&b))
    });
    chosen
}

#[inline]
fn is_cluster_pose_free(
    cde: &CDEngine,
    view: &RotatedClusterView,
    base_items: &[Arc<Item>],
    scratch: &mut [SPolygon],
    cx: f32,
    cy: f32,
) -> bool {
    for &(t, r_dt) in &view.rot_members {
        let (rx, ry) = r_dt.translation();
        let transf = DTransformation::new(r_dt.rotation(), (rx + cx, ry + cy)).compose();
        if cde.detect_surrogate_collision(base_items[t].shape_cd().surrogate(), &transf, &NoFilter) {
            return false;
        }
    }
    for &(t, r_dt) in &view.rot_members {
        let (rx, ry) = r_dt.translation();
        let transf = DTransformation::new(r_dt.rotation(), (rx + cx, ry + cy)).compose();
        scratch[t].transform_from(base_items[t].shape_cd().as_ref(), &transf);
        if cde.detect_poly_collision(&scratch[t], &NoFilter) {
            return false;
        }
    }
    true
}

fn refine_cluster_pose(
    cde: &CDEngine,
    view: &RotatedClusterView,
    base_items: &[Arc<Item>],
    scratch: &mut [SPolygon],
    cx_start: f32,
    cy_start: f32,
    bounds: (f32, f32, f32, f32),
    dx: f32,
    dy: f32,
    top_down: bool,
    lock_y: bool,
) -> (f32, f32) {
    let (tx_min, _tx_max, ty_min, ty_max) = bounds;

    let mut x_ok = cx_start;
    let mut x_bad = (x_ok - dx).max(tx_min);
    while x_bad > tx_min && is_cluster_pose_free(cde, view, base_items, scratch, x_bad, cy_start) {
        x_ok = x_bad;
        x_bad = (x_ok - dx).max(tx_min);
    }
    if x_bad == tx_min && is_cluster_pose_free(cde, view, base_items, scratch, tx_min, cy_start) {
        x_ok = tx_min;
    } else if x_ok > x_bad {
        let (mut lo, mut hi) = (x_bad, x_ok);
        for _ in 0..9 {
            let mid = 0.5 * (lo + hi);
            if is_cluster_pose_free(cde, view, base_items, scratch, mid, cy_start) {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        x_ok = hi;
    }

    let mut y_ok = cy_start;
    if !lock_y {
        let mut y_step = 0.5 * dy;
        let y_dir = if top_down { 1.0 } else { -1.0 };
        for _ in 0..7 {
            let cand_y = (y_ok + y_dir * y_step).clamp(ty_min, ty_max);
            if (cand_y - y_ok).abs() > 1e-4
                && is_cluster_pose_free(cde, view, base_items, scratch, x_ok, cand_y)
            {
                y_ok = cand_y;
            }
            y_step *= 0.5;
        }

        let mut x_step = 8.0_f32.min(0.5 * dx);
        for _ in 0..5 {
            let cand_x = (x_ok - x_step).max(tx_min);
            if (x_ok - cand_x) > 1e-4
                && is_cluster_pose_free(cde, view, base_items, scratch, cand_x, y_ok)
            {
                x_ok = cand_x;
            }
            x_step *= 0.5;
        }
    }

    (x_ok, y_ok)
}

/// Phase 2A: Cluster BLF (places rigid clusters, then backfills remaining singletons via BLF).
pub fn construct_cluster_blf(
    pre: &PreprocessedProblem,
    base_items: &[Arc<Item>],
    templates: &[ClusterTemplate],
    singleton_cache: &PieceOrientCache,
    n_sets: usize,
    max_allowed_width: Option<f32>,
    mode_idx: usize,
    deadline: Option<Instant>,
) -> Result<Option<(SPSolution, f32, Vec<PlacedCluster>)>> {
    if templates.is_empty() || n_sets == 0 {
        return Ok(None);
    }
    let mode = match mode_idx {
        0 | 3 | 4 | 5 | 6 | 8 | 9 => DecompMode::BestScore,
        1 => DecompMode::HomogeneousFirst,
        _ => DecompMode::HeterogeneousFirst,
    };
    let mut chosen = decompose_sets_to_clusters(pre, templates, n_sets, mode);
    if chosen.is_empty() {
        return Ok(None);
    }

    let w_jagua = pre.w_jagua_case_a();
    let l_target = pre.l_target_case_a();
    let mut l_cap = max_allowed_width.unwrap_or_else(|| (l_target * 1.6).max(2000.0));
    let cde_cfg = default_cde_config();
    let inst = pre.build_jagua_instance_from_items(base_items, n_sets, l_cap, cde_cfg)?;
    let mut prob = SPProblem::new(inst)?;

    // Modes 3 & 4: Horizontal-lane (bottom-up along Y, filling each band left-to-right up to l_target)
    // eliminates both `W mod pitch_y` ceiling waste across blocks and `cnt mod n_rows` partial-column walls.
    // Mode 5: Classic Inline BestScore column grid (supremum alongside Defrag Mode 0).
    if mode_idx == 3 || mode_idx == 4 {
        return construct_cluster_horizontal_lanes(
            pre,
            &mut prob,
            base_items,
            templates,
            singleton_cache,
            &chosen,
            n_sets,
            max_allowed_width,
            mode_idx,
            deadline,
        );
    }

    let is_lattice_tile = |tpl: &ClusterTemplate| -> bool {
        tpl.is_homogeneous
            || (tpl.members.len() == 2
                && tpl.box_fill >= 0.74
                && tpl.local_bbox.height() < 0.85 * w_jagua)
    };
    let is_defrag_mode = mode_idx == 0 || (6..=9).contains(&mode_idx);

    let views_by_tpl: Vec<Vec<RotatedClusterView>> = templates
        .iter()
        .map(|tpl| {
            let mut vs = build_cluster_views(tpl, base_items, w_jagua);
            if vs.len() > 1 {
                // Sort by effective strip density descending.
                vs.sort_by(|a, b| {
                    view_sheet_eff(b, tpl.total_area, w_jagua)
                        .total_cmp(&view_sheet_eff(a, tpl.total_area, w_jagua))
                });
                let best_se = view_sheet_eff(&vs[0], tpl.total_area, w_jagua);
                if mode_idx == 8 {
                    // Wave-2 Mode 8: prefer alternate orthogonal orientation (if competitive) to break W mod h locks.
                    if let Some(alt_i) = vs.iter().enumerate().skip(1).find_map(|(i, v)| {
                        let dphi = (v.phi - vs[0].phi).abs();
                        let is_ortho = (dphi - FRAC_PI_2).abs() < 0.2 || (dphi - 3.0 * FRAC_PI_2).abs() < 0.2;
                        if is_ortho && view_sheet_eff(v, tpl.total_area, w_jagua) >= best_se * 0.78 {
                            Some(i)
                        } else {
                            None
                        }
                    }) {
                        vs.swap(0, alt_i);
                    }
                }
                if (mode_idx == 0
                    || mode_idx == 1
                    || mode_idx == 5
                    || mode_idx == 6
                    || mode_idx == 8
                    || mode_idx == 9)
                    && is_lattice_tile(tpl)
                {
                    // Lock each lattice template to its single best non-mixing orientation
                    // (prevents stray 90-deg placements from shattering rows!).
                    vs.truncate(1);
                } else if mode_idx == 7 {
                    vs.retain(|v| view_sheet_eff(v, tpl.total_area, w_jagua) >= best_se * 0.85);
                    vs.truncate(2);
                } else {
                    vs.retain(|v| view_sheet_eff(v, tpl.total_area, w_jagua) >= best_se * 0.88);
                }
            }
            vs
        })
        .collect();

    // Defragmentation (Mode 0 & Wave-2 Modes 6..=9): place FULL columns of every lattice template first,
    // then place all partial-column remainders together so they fill ceiling voids & share one tail column!
    // Mode 5 keeps classic inline BestScore placement (no remainder deferral).
    let mut placement_plan: Vec<(usize, bool)> = Vec::with_capacity(chosen.len());
    if is_defrag_mode {
        let mut counts = vec![0usize; templates.len()];
        let mut order_seen: Vec<usize> = Vec::new();
        for &t in &chosen {
            if counts[t] == 0 {
                order_seen.push(t);
            }
            counts[t] += 1;
        }
        let rows_for_tpl = |t: usize| -> usize {
            if is_lattice_tile(&templates[t]) && !views_by_tpl[t].is_empty() {
                let v = &views_by_tpl[t][0];
                let h = v.rot_bbox.height();
                let py = v.pitch_y.max(1.0);
                let avail = (w_jagua - 2.0 * EPS_IN - h).max(0.0);
                ((avail / (py + 0.08)).floor() as usize + 1).clamp(1, 20)
            } else {
                1
            }
        };
        match mode_idx {
            6 => {
                // Sort blocks by ascending ceiling waste (tightest vertical fit along W first).
                order_seen.sort_by(|&a, &b| {
                    let waste = |t: usize| -> f32 {
                        if let Some(v) = views_by_tpl[t].first() {
                            let nr = rows_for_tpl(t) as f32;
                            let used_h = v.rot_bbox.height() + (nr - 1.0).max(0.0) * v.pitch_y;
                            (w_jagua - used_h).max(0.0)
                        } else {
                            w_jagua
                        }
                    };
                    waste(a).total_cmp(&waste(b))
                });
            }
            8 => {
                order_seen.reverse();
            }
            9 => {
                let mut rng = FastRng::seed_from_u64(0xD3F9_A600 ^ (n_sets as u64));
                rng.shuffle(&mut order_seen);
            }
            _ => {}
        }
        let mut remainders: Vec<usize> = Vec::new();
        for t in order_seen {
            let cnt = counts[t];
            let n_rows = rows_for_tpl(t);
            let full = (cnt / n_rows) * n_rows;
            let rem = cnt - full;
            for _ in 0..full {
                placement_plan.push((t, false));
            }
            for _ in 0..rem {
                remainders.push(t);
            }
        }
        for t in remainders {
            placement_plan.push((t, true));
        }
    } else {
        for &t in &chosen {
            placement_plan.push((t, false));
        }
    }
    let _ = &mut chosen;

    let mut scratch: Vec<SPolygon> = base_items
        .iter()
        .map(|it| it.shape_cd().as_ref().clone())
        .collect();

    let mut col_cursor: Vec<Vec<usize>> = views_by_tpl
        .iter()
        .map(|vs| vec![0usize; vs.len()])
        .collect();
    let mut last_x_by_tpl: Vec<Vec<Option<f32>>> = views_by_tpl
        .iter()
        .map(|vs| vec![None; vs.len()])
        .collect();
    let mut col_x_by_tpl: Vec<Vec<Option<f32>>> = views_by_tpl
        .iter()
        .map(|vs| vec![None; vs.len()])
        .collect();
    let mut rem_by_tpl = vec![0usize; templates.len()];
    for &(t, is_rem) in &placement_plan {
        if !is_rem {
            rem_by_tpl[t] += 1;
        }
    }
    let mut placed_clusters: Vec<PlacedCluster> = Vec::with_capacity(placement_plan.len());
    let mut entered_rem_phase = false;

    for &(tpl_idx, is_rem) in &placement_plan {
        if should_abort(deadline) {
            return Ok(None);
        }
        if is_rem && !entered_rem_phase {
            entered_rem_phase = true;
            // Reset cursors to x=0 so remainder clusters can drop into ceiling strips above earlier blocks!
            for curs in &mut col_cursor {
                curs.fill(0);
            }
            for lx in &mut last_x_by_tpl {
                lx.fill(None);
            }
            for cx in &mut col_x_by_tpl {
                cx.fill(None);
            }
        }
        let views = &views_by_tpl[tpl_idx];
        if views.is_empty() {
            continue;
        }
        let top_down = mode_idx == 6 || mode_idx == 9;
        let mut best_pose: Option<(f32, usize, f32, f32)> = None;

        for attempt in 0..3 {
            let cde = prob.layout().cde();
            for (vi, view) in views.iter().enumerate() {
                let Some(bounds) = translation_bounds(view.rot_bbox, l_cap, w_jagua) else {
                    continue;
                };
                let (tx_min, tx_max, ty_min, ty_max) = bounds;
                let dx = (view.pitch_x * 0.25).clamp(15.0, 65.0);
                let dy = (view.pitch_y * 0.25).clamp(12.0, 42.0);

                let use_min_x_min = mode_idx == 1 || mode_idx == 7 || mode_idx == 9;
                let tx_upper = if let Some((best_score, _, _, _)) = best_pose {
                    let edge = if use_min_x_min { view.rot_bbox.x_min } else { view.rot_bbox.x_max };
                    tx_max.min(best_score - edge + dx)
                } else {
                    tx_max
                };

                let mut col = col_cursor[tpl_idx][vi];
                // For lattice templates in defrag/column modes, lock strictly to exact interlocking row lanes
                // so off-grid waist pockets never shatter subsequent columns.
                let lock_rows = !is_rem && is_lattice_tile(&templates[tpl_idx]) && mode_idx != 2 && mode_idx != 7;
                let mut y_grid: Vec<f32> = Vec::with_capacity(40);
                let py = view.pitch_y.max(1.0);
                let n_rows = (((ty_max - ty_min) / py).floor() as usize + 1).clamp(1, 20);
                for r in 0..n_rows {
                    if !lock_rows || !top_down {
                        let y_b = ty_min + (r as f32) * (py + 0.08);
                        if y_b <= ty_max {
                            y_grid.push(y_b);
                        }
                    }
                    if !lock_rows || top_down {
                        let y_t = ty_max - (r as f32) * (py + 0.08);
                        if y_t >= ty_min {
                            y_grid.push(y_t);
                        }
                    }
                }
                if !lock_rows {
                    let mut y = ty_min;
                    while y < ty_max - 1e-4 {
                        y_grid.push(y);
                        y += dy;
                    }
                    y_grid.push(ty_max);
                }
                y_grid.sort_by(|a, b| a.total_cmp(b));
                y_grid.dedup_by(|a, b| (*a - *b).abs() < 0.25);
                if top_down {
                    y_grid.reverse();
                }

                // Clean-column placement: keep lattice clusters in aligned columns of `need_rows`
                // slots so ragged upstream edges cannot shear rows and jam vertical tooth interlocks.
                let mut clean_col_found = false;
                if lock_rows
                    && (mode_idx == 0
                        || mode_idx == 5
                        || mode_idx == 6
                        || mode_idx == 8
                        || mode_idx == 9)
                    && !y_grid.is_empty()
                {
                    let need_rows = rem_by_tpl[tpl_idx].min(y_grid.len()).max(1);
                    let mut chosen_col_pose: Option<(f32, f32)> = None;
                    if let Some(cx_cur) = col_x_by_tpl[tpl_idx][vi] {
                        let cx_c = cx_cur.clamp(tx_min, tx_max);
                        if cx_c <= tx_upper
                            && let Some(&yp) = y_grid.iter().find(|&&yp| {
                                is_cluster_pose_free(cde, view, base_items, &mut scratch, cx_c, yp)
                            })
                        {
                            chosen_col_pose = Some((cx_c, yp));
                        }
                    }
                    if chosen_col_pose.is_none() {
                        let mut first_free_y = |xc: f32| -> (usize, Option<f32>) {
                            let mut cnt = 0usize;
                            let mut first = None;
                            for &yp in &y_grid {
                                if is_cluster_pose_free(cde, view, base_items, &mut scratch, xc, yp) {
                                    cnt += 1;
                                    if first.is_none() {
                                        first = Some(yp);
                                    }
                                    if cnt >= need_rows {
                                        break;
                                    }
                                }
                            }
                            (cnt, first)
                        };
                        // Probe pitch-aligned `prev_cx + pitch_x` first, then fall back to monotonic `dx` scan.
                        let mut bracket: Option<(f32, f32)> = None;
                        if let Some(prev_cx) = col_x_by_tpl[tpl_idx][vi] {
                            let nx = (prev_cx + view.pitch_x + 0.08).clamp(tx_min, tx_max);
                            if nx <= tx_upper && first_free_y(nx).0 >= need_rows {
                                bracket = Some((prev_cx.clamp(tx_min, tx_max), nx));
                            }
                        }
                        if bracket.is_none() {
                            let mut c_col = col;
                            while c_col < 10000 {
                                if c_col.is_multiple_of(8) && should_abort(deadline) {
                                    return Ok(None);
                                }
                                let tx_col = tx_min + (c_col as f32) * dx;
                                if tx_col > tx_upper {
                                    break;
                                }
                                if first_free_y(tx_col).0 >= need_rows {
                                    col_cursor[tpl_idx][vi] = c_col;
                                    bracket = Some(((tx_col - dx).max(tx_min), tx_col));
                                    break;
                                }
                                c_col += 1;
                            }
                        }
                        if let Some((mut lo, mut hi)) = bracket {
                            let mut y_ok = first_free_y(hi).1;
                            for _ in 0..9 {
                                let mid = 0.5 * (lo + hi);
                                let (cnt, fy) = first_free_y(mid);
                                if cnt >= need_rows {
                                    hi = mid;
                                    y_ok = fy;
                                } else {
                                    lo = mid;
                                }
                            }
                            if let Some(ry) = y_ok {
                                col_x_by_tpl[tpl_idx][vi] = Some(hi);
                                col_cursor[tpl_idx][vi] = col_cursor[tpl_idx][vi]
                                    .max(((hi - tx_min) / dx).floor().max(0.0) as usize);
                                chosen_col_pose = Some((hi, ry));
                            }
                        }
                    }
                    if let Some((rx, ry)) = chosen_col_pose {
                        let y_dist = if top_down { (ty_max - ry).max(0.0) } else { (ry - ty_min).max(0.0) };
                        let x_term = if use_min_x_min { rx + view.rot_bbox.x_min } else { rx + view.rot_bbox.x_max };
                        let score = x_term + 1e-4 * y_dist;
                        if best_pose.is_none_or(|(bs, _, _, _)| score < bs) {
                            best_pose = Some((score, vi, rx, ry));
                        }
                        clean_col_found = true;
                    }
                }

                // When locking homogeneous rows (or fallback), probe exact current column `last_x` and next pitch column
                // `last_x + pitch_x + 0.08` first so misaligned `dx` steps never skip interlocked row slots.
                if !clean_col_found && lock_rows
                    && let Some(lx) = last_x_by_tpl[tpl_idx][vi]
                {
                    let fast_xs = [lx, lx + view.pitch_x + 0.08];
                    for &fx in &fast_xs {
                        if fx < tx_min - 1e-3 || fx > tx_upper {
                            continue;
                        }
                        let fx_clamped = fx.clamp(tx_min, tx_max);
                        let mut hit_any = false;
                        for &yp in &y_grid {
                            if is_cluster_pose_free(cde, view, base_items, &mut scratch, fx_clamped, yp) {
                                hit_any = true;
                                let (rx, ry) = refine_cluster_pose(
                                    cde,
                                    view,
                                    base_items,
                                    &mut scratch,
                                    fx_clamped,
                                    yp,
                                    bounds,
                                    dx,
                                    dy,
                                    top_down,
                                    true,
                                );
                                let y_dist = if top_down { (ty_max - ry).max(0.0) } else { (ry - ty_min).max(0.0) };
                                let x_term = if use_min_x_min { rx + view.rot_bbox.x_min } else { rx + view.rot_bbox.x_max };
                                let score = x_term + 1e-4 * y_dist;
                                if best_pose.is_none_or(|(bs, _, _, _)| score < bs) {
                                    best_pose = Some((score, vi, rx, ry));
                                }
                            }
                        }
                        if hit_any {
                            break;
                        }
                    }
                }

                let mut y_hits = Vec::new();
                while !clean_col_found {
                    if col.is_multiple_of(8) && should_abort(deadline) {
                        return Ok(None);
                    }
                    let tx_col = tx_min + (col as f32) * dx;
                    let tx_lim = if let Some((best_score, _, _, _)) = best_pose {
                        let edge = if use_min_x_min { view.rot_bbox.x_min } else { view.rot_bbox.x_max };
                        tx_upper.min(best_score - edge + dx)
                    } else {
                        tx_upper
                    };
                    if tx_col > tx_lim {
                        break;
                    }
                    y_hits.clear();
                    for &yp in &y_grid {
                        if is_cluster_pose_free(cde, view, base_items, &mut scratch, tx_col, yp) {
                            y_hits.push(yp);
                        }
                    }
                    if !y_hits.is_empty() {
                        col_cursor[tpl_idx][vi] = col;
                        let probes: Vec<f32> = if y_hits.len() <= 5 {
                            y_hits.clone()
                        } else {
                            vec![y_hits[0], y_hits[y_hits.len() / 2], *y_hits.last().unwrap()]
                        };
                        for ty_hit in probes {
                            let (rx, ry) = refine_cluster_pose(
                                cde,
                                view,
                                base_items,
                                &mut scratch,
                                tx_col,
                                ty_hit,
                                bounds,
                                dx,
                                dy,
                                top_down,
                                lock_rows,
                            );
                            let y_dist = if top_down { (ty_max - ry).max(0.0) } else { (ry - ty_min).max(0.0) };
                            let x_term = if use_min_x_min { rx + view.rot_bbox.x_min } else { rx + view.rot_bbox.x_max };
                            let score = x_term + 1e-4 * y_dist;
                            if best_pose.is_none_or(|(bs, _, _, _)| score < bs) {
                                best_pose = Some((score, vi, rx, ry));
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

        let Some((_, vi, cx, cy)) = best_pose else {
            return Ok(None);
        };
        rem_by_tpl[tpl_idx] = rem_by_tpl[tpl_idx].saturating_sub(1);
        last_x_by_tpl[tpl_idx][vi] = Some(cx);
        let view = &views[vi];
        let mut pks = Vec::with_capacity(view.rot_members.len());
        for &(t, r_dt) in &view.rot_members {
            let (rx, ry) = r_dt.translation();
            let pk = prob.place_item(SPPlacement {
                item_idx: t,
                d_transf: DTransformation::new(r_dt.rotation(), (rx + cx, ry + cy)),
            });
            pks.push(pk);
        }
        placed_clusters.push(PlacedCluster {
            template_idx: tpl_idx,
            cluster_dt: DTransformation::new(view.phi, (cx, cy)),
            member_pks: pks,
        });
    }

    let clusters_x_max = prob
        .layout()
        .placed_items()
        .values()
        .map(|pi| pi.shape().bbox().x_max)
        .fold(0.0_f32, f32::max);

    // Pour remaining singletons into gaps via existing BLF placer.
    let (bf_ord, bf_bias, bf_obj) = match mode_idx {
        6 => (OrderStrategy::AreaDesc, VerticalBias::TopLeft, BlfObjective::MinXMax),
        7 => (OrderStrategy::ConcaveFirst, VerticalBias::Alternating, BlfObjective::MinXMin),
        8 => (OrderStrategy::DiameterDesc, VerticalBias::TopLeft, BlfObjective::MinXMin),
        9 => (
            OrderStrategy::Jittered(0xC105_7E90 ^ (n_sets as u64)),
            VerticalBias::Alternating,
            BlfObjective::MinXMax,
        ),
        _ => (OrderStrategy::ConvexHullAreaDesc, VerticalBias::BottomLeft, BlfObjective::MinXMax),
    };
    let Some((sol, w)) = construct_blf_remaining(
        pre,
        &mut prob,
        singleton_cache,
        bf_ord,
        bf_bias,
        bf_obj,
        deadline,
    )?
    else {
        return Ok(None);
    };

    if trace_enabled() && max_allowed_width.is_none() {
        let mut by_tpl: Vec<(usize, usize, f32, usize, usize)> = vec![(0, 0, 0.0, 0, 0); templates.len()];
        for pc in &placed_clusters {
            let e = &mut by_tpl[pc.template_idx];
            e.0 += 1;
            let phi = pc.cluster_dt.rotation();
            if (phi - FRAC_PI_2).abs() < 0.1 || (phi - 3.0 * FRAC_PI_2).abs() < 0.1 {
                e.4 += 1;
            } else {
                e.3 += 1;
            }
            for &pk in &pc.member_pks {
                let b = prob.layout().placed_items()[pk].shape().bbox();
                e.2 = e.2.max(b.x_max);
            }
        }
        eprintln!(
            "[CL-BLF] n={n_sets} mode={mode_idx} n_clusters={} clusters_w={clusters_x_max:.1} final_w={w:.1}",
            placed_clusters.len()
        );
        for (ti, (cnt, _, xmax, n0, n90)) in by_tpl.iter().enumerate() {
            if *cnt > 0 {
                let sample_ys: Vec<String> = placed_clusters
                    .iter()
                    .filter(|pc| pc.template_idx == ti)
                    .take(6)
                    .map(|pc| format!("({:.0},{:.0})", pc.cluster_dt.translation().0, pc.cluster_dt.translation().1))
                    .collect();
                eprintln!(
                    "  tpl#{ti} cnt={cnt} rot0={n0} rot90={n90} xmax={xmax:.1} box={:.1}x{:.1} sample={}",
                    templates[ti].local_bbox.width(),
                    templates[ti].local_bbox.height(),
                    sample_ys.join(" ")
                );
            }
        }
    }

    if max_allowed_width.is_some_and(|cap| w > cap) {
        return Ok(None);
    }
    Ok(Some((sol, w, placed_clusters)))
}

/// Horizontal-lane (bottom-up Y-band) cluster packer: packs each template horizontally along `[0, l_target]`
/// row-by-row from `y=0` to `y=W`, allowing later templates to pack directly into the open tail of partial rows
/// and stack cleanly without per-template `W mod pitch_y` ceiling loss.
#[allow(clippy::too_many_arguments)]
fn construct_cluster_horizontal_lanes(
    pre: &PreprocessedProblem,
    prob: &mut SPProblem,
    base_items: &[Arc<Item>],
    templates: &[ClusterTemplate],
    singleton_cache: &PieceOrientCache,
    chosen: &[usize],
    n_sets: usize,
    max_allowed_width: Option<f32>,
    mode_idx: usize,
    deadline: Option<Instant>,
) -> Result<Option<(SPSolution, f32, Vec<PlacedCluster>)>> {
    let w_jagua = pre.w_jagua_case_a();
    let l_target = pre.l_target_case_a();
    let mut l_cap = prob.strip_width();

    // Group copies by template index and order by total area share descending.
    let mut counts = vec![0usize; templates.len()];
    for &t in chosen {
        counts[t] += 1;
    }
    let mut groups: Vec<(usize, usize)> = (0..templates.len())
        .filter(|&t| counts[t] > 0)
        .map(|t| (t, counts[t]))
        .collect();
    groups.sort_by(|&(a, ca), &(b, cb)| {
        let sa = templates[a].total_area * (ca as f32);
        let sb = templates[b].total_area * (cb as f32);
        sb.total_cmp(&sa)
    });

    // Pick best horizontal-lane orientation per template:
    // mode 3: narrowest pitch_y (packs like thin horizontal bands with minimal W waste);
    // mode 4: minimize fractional lane waste along l_target (best fit into 6000mm rows).
    let chosen_views: Vec<Vec<RotatedClusterView>> = templates
        .iter()
        .enumerate()
        .map(|(t, tpl)| {
            let mut vs = build_cluster_views(tpl, base_items, w_jagua);
            let cnt = counts[t].max(1) as f32;
            if vs.len() > 1 {
                if mode_idx == 3 {
                    vs.sort_by(|a, b| {
                        a.pitch_y
                            .total_cmp(&b.pitch_y)
                            .then_with(|| (a.pitch_x * a.pitch_y).total_cmp(&(b.pitch_x * b.pitch_y)))
                    });
                } else {
                    let lane_waste = |v: &RotatedClusterView| -> f32 {
                        let bw = v.rot_bbox.width();
                        let per_lane = if l_target > bw + 1.0 {
                            ((l_target - bw) / v.pitch_x.max(1.0)).floor() + 1.0
                        } else {
                            1.0
                        };
                        let lanes = (cnt / per_lane.max(1.0)).ceil();
                        let used_area = lanes * v.pitch_y * l_target;
                        let ideal = cnt * v.pitch_x * v.pitch_y;
                        (used_area - ideal) + 0.15 * v.rot_bbox.height() * l_target
                    };
                    vs.sort_by(|a, b| lane_waste(a).total_cmp(&lane_waste(b)));
                }
                // Keep primary view + orthogonal alternate (for tail/overflow flexibility).
                let best_phi = vs[0].phi;
                let mut picked = vec![vs[0].clone()];
                if let Some(alt) = vs.iter().find(|v| ((v.phi - best_phi).abs() - FRAC_PI_2).abs() < 0.2) {
                    picked.push(alt.clone());
                }
                vs = picked;
            }
            vs
        })
        .collect();

    let mut scratch: Vec<SPolygon> = base_items
        .iter()
        .map(|it| it.shape_cd().as_ref().clone())
        .collect();
    let mut placed_clusters: Vec<PlacedCluster> = Vec::with_capacity(chosen.len());

    // Place each template group horizontally row-by-row inside `[0, l_target] x [0, w_jagua]`.
    // Track last `(cx, cy)` per template to fast-step along the same horizontal row in O(1) probes.
    for &(tpl_idx, cnt) in &groups {
        let views = &chosen_views[tpl_idx];
        if views.is_empty() {
            continue;
        }
        let mut cur_row_pose: Option<(usize, f32, f32)> = None; // (vi, last_cx, row_cy)

        for _copy_i in 0..cnt {
            if should_abort(deadline) {
                return Ok(None);
            }
            let mut chosen_pose: Option<(usize, f32, f32)> = None;
            let cde = prob.layout().cde();

            // 1. Fast horizontal pitch step along the active row inside l_target.
            if let Some((vi, lx, ly)) = cur_row_pose {
                let view = &views[vi];
                if let Some(bounds) = translation_bounds(view.rot_bbox, l_target, w_jagua) {
                    let (tx_min, tx_max, ty_min, ty_max) = bounds;
                    let nx = lx + view.pitch_x + 0.08;
                    if nx >= tx_min && nx <= tx_max && ly >= ty_min && ly <= ty_max
                        && is_cluster_pose_free(cde, view, base_items, &mut scratch, nx, ly)
                    {
                        // Bisect left toward lx so interlock teeth touch tightly.
                        let (mut lo, mut hi) = (lx.max(tx_min), nx);
                        for _ in 0..8 {
                            let mid = 0.5 * (lo + hi);
                            if is_cluster_pose_free(cde, view, base_items, &mut scratch, mid, ly) {
                                hi = mid;
                            } else {
                                lo = mid;
                            }
                        }
                        chosen_pose = Some((vi, hi, ly));
                    } else {
                        // Try starting the next row directly above at `ly + pitch_y + 0.08` from `tx_min`!
                        let ny = ly + view.pitch_y + 0.08;
                        if ny <= ty_max && is_cluster_pose_free(cde, view, base_items, &mut scratch, tx_min, ny) {
                            // Drop down in Y slightly if possible, then keep flush left.
                            let (mut ylo, mut yhi) = (ly.max(ty_min), ny);
                            for _ in 0..7 {
                                let mid = 0.5 * (ylo + yhi);
                                if is_cluster_pose_free(cde, view, base_items, &mut scratch, tx_min, mid) {
                                    yhi = mid;
                                } else {
                                    ylo = mid;
                                }
                            }
                            chosen_pose = Some((vi, tx_min, yhi));
                        }
                    }
                }
            }

            // 2. General bottom-up horizontal-lane scan inside `[0, l_target] x [0, w_jagua]`:
            // scan Y from bottom to top, and at each Y find the leftmost valid X <= l_target.
            if chosen_pose.is_none() {
                let mut best_in_target: Option<(f32, usize, f32, f32)> = None; // (y_score, vi, rx, ry)
                for (vi, view) in views.iter().enumerate() {
                    if vi > 0 && best_in_target.is_some() {
                        break; // prefer primary orientation if it fits inside l_target
                    }
                    let Some(bounds) = translation_bounds(view.rot_bbox, l_target, w_jagua) else {
                        continue;
                    };
                    let (tx_min, tx_max, ty_min, ty_max) = bounds;
                    let dx = (view.pitch_x * 0.25).clamp(16.0, 60.0);
                    let dy = (view.pitch_y * 0.20).clamp(12.0, 36.0);

                    let mut y = ty_min;
                    let mut hit = false;
                    while y <= ty_max + 1e-3 && !hit {
                        if should_abort(deadline) {
                            return Ok(None);
                        }
                        let y_cl = y.min(ty_max);
                        let mut x = tx_min;
                        while x <= tx_max + 1e-3 {
                            let x_cl = x.min(tx_max);
                            if is_cluster_pose_free(cde, view, base_items, &mut scratch, x_cl, y_cl) {
                                // Refine: drop down in Y first, then slide left in X, then drop Y again.
                                let mut ry = y_cl;
                                let mut y_step = 0.5 * dy;
                                for _ in 0..7 {
                                    let cy = (ry - y_step).max(ty_min);
                                    if (ry - cy) > 1e-3
                                        && is_cluster_pose_free(cde, view, base_items, &mut scratch, x_cl, cy)
                                    {
                                        ry = cy;
                                    }
                                    y_step *= 0.5;
                                }
                                let (rx, ry2) = refine_cluster_pose(
                                    cde,
                                    view,
                                    base_items,
                                    &mut scratch,
                                    x_cl,
                                    ry,
                                    bounds,
                                    dx,
                                    dy,
                                    false,
                                    false,
                                );
                                let y_score = (ry2 + view.rot_bbox.y_min) + 1e-4 * (rx + view.rot_bbox.x_max);
                                if best_in_target.is_none_or(|(bs, _, _, _)| y_score < bs) {
                                    best_in_target = Some((y_score, vi, rx, ry2));
                                }
                                hit = true;
                                break;
                            }
                            x += dx;
                        }
                        y += dy;
                    }
                }
                if let Some((_, vi, rx, ry)) = best_in_target {
                    chosen_pose = Some((vi, rx, ry));
                }
            }

            // 3. Overflow fallback (when `n_sets` slightly exceeds `l_target`): pack left-most BLF in `[0, l_cap]`.
            if chosen_pose.is_none() {
                if max_allowed_width.is_some() {
                    return Ok(None);
                }
                for attempt in 0..3 {
                    let cde2 = prob.layout().cde();
                    let mut best_ov: Option<(f32, usize, f32, f32)> = None;
                    for (vi, view) in views.iter().enumerate() {
                        let Some(bounds) = translation_bounds(view.rot_bbox, l_cap, w_jagua) else {
                            continue;
                        };
                        let (tx_min, tx_max, ty_min, ty_max) = bounds;
                        let dx = (view.pitch_x * 0.25).clamp(18.0, 65.0);
                        let dy = (view.pitch_y * 0.25).clamp(14.0, 42.0);
                        let mut x = (l_target - view.rot_bbox.width()).max(tx_min);
                        while x <= tx_max + 1e-3 {
                            if should_abort(deadline) {
                                return Ok(None);
                            }
                            let x_cl = x.min(tx_max);
                            let mut y = ty_min;
                            let mut found_col = false;
                            while y <= ty_max + 1e-3 {
                                let y_cl = y.min(ty_max);
                                if is_cluster_pose_free(cde2, view, base_items, &mut scratch, x_cl, y_cl) {
                                    let (rx, ry) = refine_cluster_pose(
                                        cde2,
                                        view,
                                        base_items,
                                        &mut scratch,
                                        x_cl,
                                        y_cl,
                                        bounds,
                                        dx,
                                        dy,
                                        false,
                                        false,
                                    );
                                    let sc = rx + view.rot_bbox.x_max + 1e-4 * (ry - ty_min);
                                    if best_ov.is_none_or(|(bs, _, _, _)| sc < bs) {
                                        best_ov = Some((sc, vi, rx, ry));
                                    }
                                    found_col = true;
                                    break;
                                }
                                y += dy;
                            }
                            if found_col {
                                break;
                            }
                            x += dx;
                        }
                    }
                    if let Some((_, vi, rx, ry)) = best_ov {
                        chosen_pose = Some((vi, rx, ry));
                        break;
                    }
                    if attempt == 2 {
                        return Ok(None);
                    }
                    l_cap = (l_cap * 1.4).max(l_cap + 2000.0);
                    prob.change_strip_width(l_cap)?;
                }
            }

            let Some((vi, cx, cy)) = chosen_pose else {
                return Ok(None);
            };
            cur_row_pose = Some((vi, cx, cy));
            let view = &views[vi];
            let mut pks = Vec::with_capacity(view.rot_members.len());
            for &(t, r_dt) in &view.rot_members {
                let (rx, ry) = r_dt.translation();
                let pk = prob.place_item(SPPlacement {
                    item_idx: t,
                    d_transf: DTransformation::new(r_dt.rotation(), (rx + cx, ry + cy)),
                });
                pks.push(pk);
            }
            placed_clusters.push(PlacedCluster {
                template_idx: tpl_idx,
                cluster_dt: DTransformation::new(view.phi, (cx, cy)),
                member_pks: pks,
            });
        }
    }

    let clusters_x_max = prob
        .layout()
        .placed_items()
        .values()
        .map(|pi| pi.shape().bbox().x_max)
        .fold(0.0_f32, f32::max);

    let Some((sol, w)) = construct_blf_remaining(
        pre,
        prob,
        singleton_cache,
        OrderStrategy::ConvexHullAreaDesc,
        VerticalBias::BottomLeft,
        BlfObjective::MinXMax,
        deadline,
    )?
    else {
        return Ok(None);
    };

    if trace_enabled() && max_allowed_width.is_none() {
        eprintln!(
            "[CL-HLANE] n={n_sets} mode={mode_idx} n_clusters={} clusters_w={clusters_x_max:.1} final_w={w:.1}",
            placed_clusters.len()
        );
    }
    if max_allowed_width.is_some_and(|cap| w > cap) {
        return Ok(None);
    }
    Ok(Some((sol, w, placed_clusters)))
}

struct LiveCluster {
    template_idx: Option<usize>, // None = singleton
    dt: DTransformation,
    member_ids: Vec<usize>,
    min_dim: f32,
}

/// Evaluates a rigid cluster move against all non-self hazards using `ClusterFilter`.
fn eval_cluster_candidate(
    prob: &SPProblem,
    tracker: &CollisionTracker,
    weights: &GlsWeights,
    tpl: Option<&ClusterTemplate>,
    member_ids: &[usize],
    cand_dt: DTransformation,
    cutoff: f32,
    scratch_polys: &mut [SPolygon],
    scratch_soa: &mut PoleSoA,
    collector: &mut BasicHazardCollector,
) -> Option<f32> {
    let layout = prob.layout();
    let cde = layout.cde();
    let cbox = cde.bbox();

    let mut excl = [HazKey::default(); 6];
    let k = member_ids.len().min(6);
    for i in 0..k {
        excl[i] = tracker.hkey_of_id[member_ids[i]];
    }
    let filter = ClusterFilter {
        excluded: &excl[..k],
    };

    let mut acc = 0.0_f32;
    for (mi, &id) in member_ids.iter().enumerate() {
        let type_idx = tracker.type_of_id[id];
        let world_dt = match tpl {
            Some(t) => cluster_member_world_dt(t.members[mi].rel_dt, cand_dt),
            None => cand_dt,
        };
        let base_shape = prob.instance().item(type_idx).shape_cd();
        let scratch = &mut scratch_polys[type_idx];
        scratch.transform_from(base_shape.as_ref(), &world_dt.compose());

        let mut hit_ext = false;
        let mut loaded = false;
        collector.clear();

        let aborted = cde.collect_surrogate_collisions_until(scratch, &filter, collector, |e| {
            match e {
                BasicHazardEntity::PlacedItem { pk, .. } => {
                    if let Some(&j) = tracker.id_of_pk.get(&pk) {
                        if !loaded {
                            scratch_soa.load_from_poly(scratch);
                            loaded = true;
                        }
                        let w = weights.pair_weight(id, j);
                        let rem = if cutoff.is_finite() { (cutoff - acc) / w } else { f32::INFINITY };
                        if let Some(p) = pair_overlap_penalty_bounded(scratch_soa, tracker.placed_soa_of(j), rem) {
                            acc += w * p;
                        } else {
                            return true;
                        }
                    }
                }
                _ => {
                    if !hit_ext {
                        hit_ext = true;
                        acc += weights.cont_w[id] * container_overlap_penalty(scratch, cbox);
                    }
                }
            }
            acc > cutoff
        });
        if aborted {
            return None;
        }

        let aborted_poly = cde.collect_poly_collisions_until(scratch, &filter, collector, |e| {
            match e {
                BasicHazardEntity::PlacedItem { pk, .. } => {
                    if let Some(&j) = tracker.id_of_pk.get(&pk) {
                        if !loaded {
                            scratch_soa.load_from_poly(scratch);
                            loaded = true;
                        }
                        let w = weights.pair_weight(id, j);
                        let rem = if cutoff.is_finite() { (cutoff - acc) / w } else { f32::INFINITY };
                        if let Some(p) = pair_overlap_penalty_bounded(scratch_soa, tracker.placed_soa_of(j), rem) {
                            acc += w * p;
                        } else {
                            return true;
                        }
                    }
                }
                _ => {
                    if !hit_ext {
                        hit_ext = true;
                        acc += weights.cont_w[id] * container_overlap_penalty(scratch, cbox);
                    }
                }
            }
            acc > cutoff
        });
        if aborted_poly {
            return None;
        }
    }
    Some(acc)
}

/// Phase 2B: Short Cluster Macro-GLS using `ClusterFilter` before Melting to individual pieces.
pub fn macro_gls_refine(
    pre: &PreprocessedProblem,
    instance: &SPInstance,
    init_sol: SPSolution,
    templates: &[ClusterTemplate],
    placed_clusters: &[PlacedCluster],
    cache: &PieceOrientCache,
    seed: u64,
    deadline: Instant,
) -> Result<(SPSolution, f32)> {
    let l_target = pre.l_target_case_a();
    let w_jagua = pre.w_jagua_case_a();
    let mut best_sol = init_sol;
    let mut best_w = best_sol.strip_width();
    if best_w <= l_target || Instant::now() >= deadline {
        return Ok((best_sol, best_w));
    }

    let mut prob = SPProblem::new(instance.clone())?;
    prob.restore(&best_sol);
    let mut tracker = CollisionTracker::from_problem(&prob, pre.pieces.len());

    // Map placed clusters & remaining singletons into LiveCluster objects.
    let mut assigned = vec![false; tracker.n];
    let mut clusters: Vec<LiveCluster> = Vec::with_capacity(placed_clusters.len() + 32);
    for pc in placed_clusters {
        let mut ids = Vec::with_capacity(pc.member_pks.len());
        let mut ok = true;
        for &pk in &pc.member_pks {
            if let Some(&id) = tracker.id_of_pk.get(&pk)
                && !assigned[id]
            {
                ids.push(id);
            } else {
                ok = false;
                break;
            }
        }
        if ok && ids.len() == templates[pc.template_idx].members.len() {
            for &id in &ids {
                assigned[id] = true;
            }
            let b = templates[pc.template_idx].local_bbox;
            clusters.push(LiveCluster {
                template_idx: Some(pc.template_idx),
                dt: pc.cluster_dt,
                member_ids: ids,
                min_dim: b.width().min(b.height()).max(10.0),
            });
        }
    }
    for id in 0..tracker.n {
        if !assigned[id] {
            let pk = tracker.pk_of_id[id];
            let dt = prob.layout().placed_items()[pk].d_transf();
            let t = tracker.type_of_id[id];
            clusters.push(LiveCluster {
                template_idx: None,
                dt,
                member_ids: vec![id],
                min_dim: cache.min_dim_by_type[t].max(10.0),
            });
        }
    }

    // Activate only when object count drops by >= 35%.
    if tracker.n < 120 || clusters.len() * 100 > tracker.n * 65 {
        return Ok((best_sol, best_w));
    }

    let views_by_tpl: Vec<Vec<RotatedClusterView>> = templates
        .iter()
        .map(|tpl| build_cluster_views(tpl, &instance.items.iter().map(|(it, _)| Arc::clone(it)).collect::<Vec<_>>(), w_jagua))
        .collect();

    let mut weights = GlsWeights::new(tracker.n);
    let mut rng = FastRng::seed_from_u64(seed);
    let mut scratch_polys: Vec<SPolygon> = (0..pre.pieces.len())
        .map(|t| prob.instance().item(t).shape_cd().as_ref().clone())
        .collect();
    let mut scratch_soa = PoleSoA::default();
    let mut collector = BasicHazardCollector::with_capacity(24);
    let mut c_order: Vec<usize> = (0..clusters.len()).collect();
    let mut best_dts: Vec<DTransformation> = clusters.iter().map(|c| c.dt).collect();
    let mut best_snap = tracker.save_snapshot();

    let mut step = 0.008_f32;
    let mut fails = 0usize;
    while best_w > l_target && Instant::now() < deadline && fails < 3 {
        let w_next = (best_w * (1.0 - step)).max(l_target);
        if w_next >= best_w - 0.1 {
            break;
        }
        let delta = w_next - best_w;
        let split_pos = best_w * rng.range_f32(0.25, 0.75);

        // Cluster-preserving split shrink (shift entire cluster if its centroid > split_pos).
        prob.restore(&best_sol);
        prob.change_strip_width(w_next)?;
        tracker.restore_snapshot_for_problem(&prob, &best_snap);
        for (ci, cl) in clusters.iter_mut().enumerate() {
            cl.dt = best_dts[ci];
            if cl.dt.translation().0 > split_pos {
                let (cx, cy) = cl.dt.translation();
                cl.dt = DTransformation::new(cl.dt.rotation(), (cx + delta, cy));
            }
        }
        let mut target_dts = vec![DTransformation::empty(); tracker.n];
        for cl in &clusters {
            let tpl = cl.template_idx.map(|ti| &templates[ti]);
            for (mi, &id) in cl.member_ids.iter().enumerate() {
                target_dts[id] = match tpl {
                    Some(t) => cluster_member_world_dt(t.members[mi].rel_dt, cl.dt),
                    None => cl.dt,
                };
            }
        }
        tracker.batch_update_poses(&mut prob, &target_dts);
        weights.reset();

        let mut solved = tracker.is_separated() && prob.layout().is_collision_free();
        let mut no_imprv = 0usize;
        let mut min_loss = tracker.total_loss;

        while !solved && no_imprv < 35 && Instant::now() < deadline {
            rng.shuffle(&mut c_order);
            for &ci in &c_order {
                if cancelled() || Instant::now() >= deadline {
                    break;
                }
                let cl_loss: f32 = clusters[ci]
                    .member_ids
                    .iter()
                    .map(|&id| tracker.item_total_loss(id))
                    .sum();
                if cl_loss <= 0.0 {
                    continue;
                }
                let cur_w_loss: f32 = clusters[ci]
                    .member_ids
                    .iter()
                    .map(|&id| tracker.current_weighted_loss(id, &weights))
                    .sum();
                let tpl_opt = clusters[ci].template_idx.map(|ti| &templates[ti]);
                let cur_dt = clusters[ci].dt;
                let mut best_cand = (cur_dt, cur_w_loss);

                // 24 quick random probes (local + container-wide) at allowed cluster rotations.
                for s_i in 0..24 {
                    let (phi, rb) = if let Some(ti) = clusters[ci].template_idx {
                        let vs = &views_by_tpl[ti];
                        if vs.is_empty() {
                            continue;
                        }
                        let v = &vs[rng.range_usize(vs.len())];
                        (v.phi, v.rot_bbox)
                    } else {
                        let t = tracker.type_of_id[clusters[ci].member_ids[0]];
                        let angs = &cache.angles_by_type[t];
                        if angs.is_empty() {
                            continue;
                        }
                        let ra = angs[rng.range_usize(angs.len())];
                        (ra.theta, ra.rot_bbox)
                    };
                    let Some((tx_min, tx_max, ty_min, ty_max)) = translation_bounds(rb, w_next, w_jagua) else {
                        continue;
                    };
                    let (cx, cy) = if s_i < 12 {
                        let (ox, oy) = cur_dt.translation();
                        let px = rb.width() * 0.6;
                        let py = rb.height() * 0.6;
                        (
                            rng.range_f32((ox - px).max(tx_min).min(tx_max), (ox + px).min(tx_max).max(tx_min)),
                            rng.range_f32((oy - py).max(ty_min).min(ty_max), (oy + py).min(ty_max).max(ty_min)),
                        )
                    } else {
                        (rng.range_f32(tx_min, tx_max), rng.range_f32(ty_min, ty_max))
                    };
                    let dt = DTransformation::new(phi, (cx, cy));
                    if let Some(loss) = eval_cluster_candidate(
                        &prob,
                        &tracker,
                        &weights,
                        tpl_opt,
                        &clusters[ci].member_ids,
                        dt,
                        best_cand.1,
                        &mut scratch_polys,
                        &mut scratch_soa,
                        &mut collector,
                    ) {
                        if loss < best_cand.1 {
                            best_cand = (dt, loss);
                            if loss == 0.0 {
                                break;
                            }
                        }
                    }
                }

                // Coordinate descent refinement on best cluster candidate.
                let md = clusters[ci].min_dim;
                let (ref_dt, ref_loss) = adaptive_coordinate_descent(
                    best_cand.0,
                    best_cand.1,
                    (0.20 * md).max(2.0),
                    (0.01 * md).clamp(0.2, 2.0),
                    0.0,
                    0.0,
                    false,
                    &mut rng,
                    |cand_dt, cutoff| {
                        eval_cluster_candidate(
                            &prob,
                            &tracker,
                            &weights,
                            tpl_opt,
                            &clusters[ci].member_ids,
                            cand_dt,
                            cutoff,
                            &mut scratch_polys,
                            &mut scratch_soa,
                            &mut collector,
                        )
                    },
                );

                if ref_loss == 0.0 || (ref_loss <= cur_w_loss && ref_dt != cur_dt) {
                    clusters[ci].dt = ref_dt;
                    for (mi, &id) in clusters[ci].member_ids.iter().enumerate() {
                        let w_dt = match tpl_opt {
                            Some(t) => cluster_member_world_dt(t.members[mi].rel_dt, ref_dt),
                            None => ref_dt,
                        };
                        tracker.apply_move(&mut prob, id, w_dt);
                    }
                    if tracker.is_separated() && prob.layout().is_collision_free() {
                        solved = true;
                        break;
                    }
                }
            }

            if solved {
                break;
            }
            if tracker.total_loss < min_loss * 0.98 {
                min_loss = tracker.total_loss;
                no_imprv = 0;
            } else {
                no_imprv += 1;
            }
            weights.update(&tracker);
        }

        if solved {
            best_sol = prob.save();
            best_snap = tracker.save_snapshot();
            best_w = w_next;
            for (ci, cl) in clusters.iter().enumerate() {
                best_dts[ci] = cl.dt;
            }
            fails = 0;
            if trace_enabled() {
                eprintln!("[MACRO-GLS] FEAS w={best_w:.1} clusters={}", clusters.len());
            }
        } else {
            fails += 1;
            step *= 0.5;
        }
    }

    Ok((best_sol, best_w))
}

/// Step 2B+2C entry point: coarsen templates, binary-search Cluster BLF to promote `best_n`,
/// and cache a warm-start at `best_n + 1` for Melt.
pub fn build_multilevel_clusters_and_promote(
    pre: &PreprocessedProblem,
    base_items: &[Arc<Item>],
    axis8_or_step90_cache: &PieceOrientCache,
    step90_cache: &PieceOrientCache,
    best_n_so_far: usize,
    budget: Duration,
    threads: usize,
    seed: u64,
) -> Result<MultilevelResult> {
    if budget < Duration::from_millis(200) || best_n_so_far >= pre.n_ub_eff {
        return Ok(MultilevelResult {
            templates: Vec::new(),
            promoted_sol: None,
            cached_next_sol: None,
        });
    }
    let total_deadline = Instant::now() + budget;
    let coarsen_budget = budget.mul_f64(0.55).min(Duration::from_millis(3500));
    let templates = coarsen_clusters(pre, base_items, axis8_or_step90_cache, coarsen_budget, threads, seed)?;
    if templates.is_empty() || Instant::now() >= total_deadline {
        return Ok(MultilevelResult {
            templates,
            promoted_sol: None,
            cached_next_sol: None,
        });
    }

    let l_target = pre.l_target_case_a();
    let has_hetero = templates.iter().any(|t| !t.is_homogeneous);
    // Test defragmented Mode 0 + Classic Inline Mode 5 + Horizontal-Lane Mode 4 & 3 + Mode 1 (+ Mode 2 if hetero)!
    let modes: Vec<usize> = if has_hetero {
        vec![0, 5, 4, 3, 1, 2]
    } else {
        vec![0, 5, 4, 3, 1]
    };

    let mode_pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads.clamp(1, modes.len().max(1)))
        .build()?;

    // Binary search on n in [best_n_so_far + 1, n_ub_eff] using parallel Cluster BLF + Horizontal Lanes.
    let mut cur_best_n = best_n_so_far;
    let mut promoted_sol: Option<(usize, SolutionOutput, CheckReport)> = None;
    let mut lo = best_n_so_far + 1;
    let mut hi = pre.n_ub_eff;

    while lo <= hi && Instant::now() < total_deadline {
        let mid = lo + (hi - lo) / 2;
        let mid_solved = Arc::new(AtomicBool::new(false));
        let mid_win: Mutex<Option<(usize, SolutionOutput, CheckReport, f32)>> = Mutex::new(None);

        mode_pool.install(|| {
            modes.par_iter().for_each(|&m| {
                let _guard = bind_cancel_flag(Some(Arc::clone(&mid_solved)));
                if mid_solved.load(Ordering::Acquire) || Instant::now() >= total_deadline {
                    return;
                }
                let fast_sc = if mid * pre.pieces_per_set > 600 {
                    step90_cache
                } else {
                    axis8_or_step90_cache
                };
                let sc = if m == 0 || m >= 3 {
                    fast_sc
                } else {
                    step90_cache
                };
                if let Ok(Some((sol, w, _))) = construct_cluster_blf(
                    pre,
                    base_items,
                    &templates,
                    sc,
                    mid,
                    Some(l_target),
                    m,
                    Some(total_deadline),
                ) && w <= l_target
                    && let Ok(Some((out, rep))) = export_and_verify_case_a(pre, &sol, mid)
                {
                    let mut guard = mid_win.lock().unwrap_or_else(|p| p.into_inner());
                    if guard.is_none() {
                        *guard = Some((m, out, rep, w));
                    }
                    mid_solved.store(true, Ordering::Release);
                }
            });
        });

        if let Some((m, out, rep, w)) = mid_win.into_inner().unwrap_or_else(|p| p.into_inner()) {
            cur_best_n = mid;
            promoted_sol = Some((mid, out, rep));
            if trace_enabled() {
                eprintln!("[MULTILEVEL] Cluster BLF PROMO n={mid} w={w:.1} mode={m}");
            }
            lo = mid + 1;
        } else {
            hi = mid - 1;
        }
    }

    // Build warm-start at cur_best_n + 1 in parallel across all modes + Tail-End Local Repack.
    let mut cached_next_sol: Option<(usize, SPSolution)> = None;
    let n_next = cur_best_n + 1;
    if n_next <= pre.n_ub_eff && Instant::now() < total_deadline {
        let next_solved = Arc::new(AtomicBool::new(false));
        let next_promo: Mutex<Option<(SolutionOutput, CheckReport)>> = Mutex::new(None);
        let ws_results: Vec<Option<(SPSolution, f32, Vec<PlacedCluster>)>> = mode_pool.install(|| {
            modes
                .par_iter()
                .map(|&m| {
                    let _guard = bind_cancel_flag(Some(Arc::clone(&next_solved)));
                    if next_solved.load(Ordering::Acquire) || Instant::now() >= total_deadline {
                        return None;
                    }
                    let fast_sc = if n_next * pre.pieces_per_set > 600 {
                        step90_cache
                    } else {
                        axis8_or_step90_cache
                    };
                    let sc = if m == 0 || m >= 3 {
                        fast_sc
                    } else {
                        step90_cache
                    };
                    let (sol, w, pcs) = construct_cluster_blf(
                        pre,
                        base_items,
                        &templates,
                        sc,
                        n_next,
                        None,
                        m,
                        Some(total_deadline),
                    )
                    .ok()??;
                    if w <= l_target
                        && let Ok(Some((out, rep))) = export_and_verify_case_a(pre, &sol, n_next)
                    {
                        let mut guard = next_promo.lock().unwrap_or_else(|p| p.into_inner());
                        if guard.is_none() {
                            *guard = Some((out, rep));
                        }
                        next_solved.store(true, Ordering::Release);
                        return None;
                    }
                    Some((sol, w, pcs))
                })
                .collect()
        });

        if let Some((out, rep)) = next_promo.into_inner().unwrap_or_else(|p| p.into_inner()) {
            promoted_sol = Some((n_next, out, rep));
        } else {
            let mut best_ws: Option<(SPSolution, f32)> = None;
            for (sol, w, _) in ws_results.into_iter().flatten() {
                if best_ws.as_ref().is_none_or(|(_, bw)| w < *bw) {
                    best_ws = Some((sol, w));
                }
            }
            if let Some((mut sol, mut w)) = best_ws {
                // Tail-End Local Repack on the rightmost ~30% before passing to Step 3 GLS.
                if w > l_target
                    && w <= l_target * 1.13
                    && Instant::now() < total_deadline
                    && let Ok(Some((repacked, rw))) = mode_pool.install(|| {
                        repack_tail_blf(
                            pre,
                            base_items,
                            &sol,
                            n_next,
                            axis8_or_step90_cache,
                            Some(total_deadline),
                        )
                    })
                {
                    if trace_enabled() {
                        eprintln!(
                            "[MULTILEVEL] tail-repack n={n_next} {w:.1} -> {rw:.1} (-{:.1} mm)",
                            w - rw
                        );
                    }
                    sol = repacked;
                    w = rw;
                    if w <= l_target
                        && let Some((out, rep)) = export_and_verify_case_a(pre, &sol, n_next)?
                    {
                        promoted_sol = Some((n_next, out, rep));
                        return Ok(MultilevelResult {
                            templates,
                            promoted_sol,
                            cached_next_sol: None,
                        });
                    }
                }
                if w <= l_target * 1.15 {
                    if trace_enabled() {
                        eprintln!("[MULTILEVEL] cached warm-start n={n_next} w={w:.1}");
                    }
                    cached_next_sol = Some((n_next, sol));
                }
            }
        }
    }

    Ok(MultilevelResult {
        templates,
        promoted_sol,
        cached_next_sol,
    })
}
