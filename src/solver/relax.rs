//! Phase 3: Simultaneous Multi-Body Pole-Gradient Relaxation via Adam on PoleSoA.
//! Analytically differentiates the hyperbolic pole penalty + strip-wall penalty
//! over all 3N pose variables (tx, ty, theta) in 5-10 ms without invoking jagua-rs
//! inside the inner loop, with strict CollisionTracker safeguard on commit.

use std::f32::consts::PI;

use jagua_rs::geometry::DTransformation;
use jagua_rs::geometry::primitives::{Point, Rect};
use jagua_rs::probs::spp::entities::SPProblem;

use crate::solver::constructive::{PieceOrientCache, RotationPolicy};
use crate::solver::gls::{CollisionTracker, GlsWeights};

const TWO_PI: f32 = 2.0 * PI;
const BETA1: f32 = 0.85;
const BETA2: f32 = 0.99;
const EPS_ADAM: f32 = 1e-6;
const BROAD_PAD: f32 = 24.0;
const K_WALL_BASE: f32 = 0.5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelaxMode {
    /// Post-shrink assist: commit only if exact total_loss drops by >= 1% (or reaches 0).
    ShrinkAssist,
    /// Post-strike escape: uses learned GLS weights; commits if weighted_loss drops or total_loss <= 1.15x.
    StrikeEscape,
}

struct TypeGeom {
    poles: Vec<(f32, f32, f32)>,
    hull: Vec<(f32, f32)>,
    diam: f32,
    ch_sqrt: f32,
    min_dim_ratio: f32,
}

struct RelaxItem {
    type_idx: usize,
    tx: f32,
    ty: f32,
    theta: f32,
    init_tx: f32,
    init_ty: f32,
    init_theta: f32,
    allow_rot: bool,
    m: [f32; 3],
    v: [f32; 3],
    wx: Vec<f32>,
    wy: Vec<f32>,
    wr: Vec<f32>,
    aabb: Rect,
}

impl RelaxItem {
    #[inline]
    fn sync_world(&mut self, tg: &TypeGeom) {
        let (s, c) = self.theta.sin_cos();
        self.wx.clear();
        self.wy.clear();
        self.wr.clear();
        let (mut x_min, mut y_min) = (f32::INFINITY, f32::INFINITY);
        let (mut x_max, mut y_max) = (f32::NEG_INFINITY, f32::NEG_INFINITY);

        for &(lx, ly, r) in &tg.poles {
            let px = self.tx + c * lx - s * ly;
            let py = self.ty + s * lx + c * ly;
            self.wx.push(px);
            self.wy.push(py);
            self.wr.push(r);
            x_min = x_min.min(px - r);
            y_min = y_min.min(py - r);
            x_max = x_max.max(px + r);
            y_max = y_max.max(py + r);
        }
        for &(hx, hy) in &tg.hull {
            let px = self.tx + c * hx - s * hy;
            let py = self.ty + s * hx + c * hy;
            x_min = x_min.min(px);
            y_min = y_min.min(py);
            x_max = x_max.max(px);
            y_max = y_max.max(py);
        }
        self.aabb = Rect {
            x_min,
            y_min,
            x_max,
            y_max,
        };
    }
}

/// Runs simultaneous Adam relaxation on `(tx_i, ty_i, theta_i)` and safely commits to `prob` + `tracker`.
/// Returns `true` if the relaxed state was accepted.
pub fn relax_problem_in_place(
    prob: &mut SPProblem,
    tracker: &mut CollisionTracker,
    weights: &GlsWeights,
    cache: &PieceOrientCache,
    policy: RotationPolicy,
    l_cur: f32,
    w_jagua: f32,
    mode: RelaxMode,
    steps: usize,
) -> bool {
    let n = tracker.n;
    if n < 2 || steps == 0 || tracker.is_separated() || tracker.total_loss <= 0.0 {
        return false;
    }

    let n_types = prob.instance().items.len();
    let type_geoms: Vec<TypeGeom> = (0..n_types)
        .map(|t| {
            let shape = prob.instance().item(t).shape_cd();
            let surr = shape.surrogate();
            let verts = shape.vertices();
            let hull: Vec<(f32, f32)> = if surr.convex_hull_indices.is_empty() {
                verts.iter().map(|&Point(x, y)| (x, y)).collect()
            } else {
                surr.convex_hull_indices
                    .iter()
                    .map(|&idx| {
                        let Point(x, y) = verts[idx];
                        (x, y)
                    })
                    .collect()
            };
            // Combine inscribed poles with hull vertices (r=0): any vertex inside another piece's inscribed pole
            // is a 100% exact polygon overlap (zero false positives on concave cavities) and catches tip intrusions early.
            let mut poles: Vec<(f32, f32, f32)> = surr
                .poles
                .iter()
                .map(|p| (p.center.0, p.center.1, p.radius))
                .collect();
            for &(hx, hy) in &hull {
                poles.push((hx, hy, 0.0));
            }
            let diam = shape.diameter().max(1.0);
            let ch_sqrt = surr.convex_hull_area.sqrt().max(1.0);
            let min_dim_ratio = (cache.min_dim_by_type[t] / diam).clamp(0.15, 1.0);
            TypeGeom {
                poles,
                hull,
                diam,
                ch_sqrt,
                min_dim_ratio,
            }
        })
        .collect();

    let allow_rot_policy = matches!(policy, RotationPolicy::Continuous3D | RotationPolicy::Axis8);
    let layout = prob.layout();
    let mut items: Vec<RelaxItem> = (0..n)
        .map(|id| {
            let pk = tracker.pk_of_id[id];
            let dt = layout.placed_items()[pk].d_transf();
            let (tx, ty) = dt.translation();
            let theta = dt.rotation();
            let type_idx = tracker.type_of_id[id];
            let np = type_geoms[type_idx].poles.len();
            let mut it = RelaxItem {
                type_idx,
                tx,
                ty,
                theta,
                init_tx: tx,
                init_ty: ty,
                init_theta: theta,
                allow_rot: allow_rot_policy && !cache.is_circle[type_idx],
                m: [0.0; 3],
                v: [0.0; 3],
                wx: Vec::with_capacity(np),
                wy: Vec::with_capacity(np),
                wr: Vec::with_capacity(np),
                aabb: Rect {
                    x_min: 0.0,
                    y_min: 0.0,
                    x_max: 0.0,
                    y_max: 0.0,
                },
            };
            it.sync_world(&type_geoms[type_idx]);
            it
        })
        .collect();

    // Pre-mark pairs that already have exact polygon collision (even if inner poles barely miss).
    let mut exact_coll_pairs: Vec<(usize, usize)> = Vec::new();
    for i in 0..n {
        for &(j, _) in &tracker.colliders[i] {
            if i < j {
                exact_coll_pairs.push((i, j));
            }
        }
    }

    let mut order: Vec<usize> = (0..n).collect();
    let mut pairs: Vec<(usize, usize)> = Vec::with_capacity(n * 4);
    let mut forces: Vec<[f32; 3]> = vec![[0.0; 3]; n];
    let mut b1_pow = 1.0_f32;
    let mut b2_pow = 1.0_f32;

    for step in 0..steps {
        if step % 4 == 0 {
            order.sort_by(|&a, &b| items[a].aabb.x_min.total_cmp(&items[b].aabb.x_min));
            pairs.clear();
            for oi in 0..n {
                let i = order[oi];
                let bi = items[i].aabb;
                let x_lim = bi.x_max + BROAD_PAD;
                for &j in &order[(oi + 1)..] {
                    let bj = items[j].aabb;
                    if bj.x_min > x_lim {
                        break;
                    }
                    if bj.y_min <= bi.y_max + BROAD_PAD && bi.y_min <= bj.y_max + BROAD_PAD {
                        let (lo, hi) = if i < j { (i, j) } else { (j, i) };
                        pairs.push((lo, hi));
                    }
                }
            }
            for &p in &exact_coll_pairs {
                if !pairs.contains(&p) {
                    pairs.push(p);
                }
            }
        }

        for f in &mut forces {
            *f = [0.0; 3];
        }

        // 1. Strip-wall elastic forces & torques on world hull vertices (strict [0, l_cur] x [0, w_jagua] avoids float-eps noise).
        for i in 0..n {
            let it = &items[i];
            let tg = &type_geoms[it.type_idx];
            let w_wall = weights.cont_w[i] * K_WALL_BASE * tg.ch_sqrt;
            let (s, c) = it.theta.sin_cos();
            let mut fx = 0.0_f32;
            let mut fy = 0.0_f32;
            let mut tau = 0.0_f32;

            for &(hx, hy) in &tg.hull {
                let rx = c * hx - s * hy;
                let ry = s * hx + c * hy;
                let vx = it.tx + rx;
                let vy = it.ty + ry;
                let mut dfx = 0.0_f32;
                let mut dfy = 0.0_f32;
                if vx < 0.0 {
                    let pen = -vx;
                    dfx = w_wall * (pen + 0.05 * pen * pen);
                } else if vx > l_cur {
                    let pen = vx - l_cur;
                    dfx = -w_wall * (pen + 0.05 * pen * pen);
                }
                if vy < 0.0 {
                    let pen = -vy;
                    dfy = w_wall * (pen + 0.05 * pen * pen);
                } else if vy > w_jagua {
                    let pen = vy - w_jagua;
                    dfy = -w_wall * (pen + 0.05 * pen * pen);
                }
                if dfx != 0.0 || dfy != 0.0 {
                    fx += dfx;
                    fy += dfy;
                    tau += rx * dfy - ry * dfx;
                }
            }
            forces[i][0] += fx;
            forces[i][1] += fy;
            forces[i][2] += tau;
        }

        // 2. Pairwise analytic hyperbolic pole repulsion (only active overlapping poles, plus narrow eps margin for exact colliders).
        for &(i, j) in &pairs {
            let bi = items[i].aabb;
            let bj = items[j].aabb;
            let ti = &type_geoms[items[i].type_idx];
            let tj = &type_geoms[items[j].type_idx];
            let eps = ti.diam.max(tj.diam) * 0.01;
            let two_eps = 2.0 * eps;
            let is_exact_coll = exact_coll_pairs.contains(&(i, j));
            let active_margin = if is_exact_coll { eps } else { 0.0 };
            if bi.x_max + active_margin < bj.x_min
                || bj.x_max + active_margin < bi.x_min
                || bi.y_max + active_margin < bj.y_min
                || bj.y_max + active_margin < bi.y_min
            {
                continue;
            }

            let eps2 = eps * eps;
            let w_ij = weights.pair_w[i * n + j];
            let shape_scale = (ti.ch_sqrt * tj.ch_sqrt).sqrt();

            let (txi, tyi) = (items[i].tx, items[i].ty);
            let (txj, tyj) = (items[j].tx, items[j].ty);
            let (mut fxi, mut fyi, mut taui) = (0.0_f32, 0.0_f32, 0.0_f32);
            let mut tauj = 0.0_f32;
            let mut raw_pair = 0.0_f32;

            for a in 0..items[i].wx.len() {
                let ax = items[i].wx[a];
                let ay = items[i].wy[a];
                let ra = items[i].wr[a];
                let rax = ax - txi;
                let ray = ay - tyi;

                for b in 0..items[j].wx.len() {
                    let bx = items[j].wx[b];
                    let by = items[j].wy[b];
                    let rb = items[j].wr[b];
                    let r_sum = ra + rb;
                    if r_sum <= 0.0 {
                        continue; // skip vertex-to-vertex (r=0 + r=0)
                    }
                    let dx = ax - bx;
                    let dy = ay - by;
                    let d2 = dx * dx + dy * dy;
                    let cutoff_d = r_sum + active_margin;
                    if d2 >= cutoff_d * cutoff_d {
                        continue;
                    }
                    let d = d2.sqrt().max(1e-5);
                    let pd = r_sum - d;
                    let (pd_smooth, dphi) = if pd >= eps {
                        (pd, 1.0)
                    } else {
                        let denom = -pd + two_eps;
                        (eps2 / denom, eps2 / (denom * denom))
                    };
                    let r_weight = if ra > 0.0 && rb > 0.0 {
                        ra.min(rb)
                    } else {
                        0.35 * ra.max(rb)
                    };
                    raw_pair += pd_smooth * r_weight;
                    let mag = r_weight * dphi / d;
                    let fx = mag * dx;
                    let fy = mag * dy;
                    fxi += fx;
                    fyi += fy;
                    taui += rax * fy - ray * fx;
                    tauj -= (bx - txj) * fy - (by - tyj) * fx;
                }
            }

            if raw_pair > 0.0 {
                // Exact chain-rule factor of sqrt(PI * raw + eps^2) * shape_scale:
                // strongly resists creating small grazing collisions while guiding deep overlaps tangentially.
                let chain = w_ij * shape_scale * (0.5 * PI) / (PI * raw_pair + eps2).sqrt();
                forces[i][0] += fxi * chain;
                forces[i][1] += fyi * chain;
                forces[i][2] += taui * chain;
                forces[j][0] -= fxi * chain;
                forces[j][1] -= fyi * chain;
                forces[j][2] += tauj * chain;
            }
        }

        // 3. Floor-damped simultaneous Adam ascent along repulsive force (zero drift on non-colliders).
        b1_pow *= BETA1;
        b2_pow *= BETA2;
        let inv_b1 = 1.0 / (1.0 - b1_pow);
        let inv_b2 = 1.0 / (1.0 - b2_pow);
        let t_frac = (step as f32) / (steps.max(1) as f32);
        let (lr_hi, lr_lo) = match mode {
            RelaxMode::ShrinkAssist => (1.0_f32, 0.08_f32),
            RelaxMode::StrikeEscape => (2.0_f32, 0.20_f32),
        };
        let lr_xy = lr_hi * (1.0 - t_frac) + lr_lo;
        let lr_th_base = 0.015 * (1.0 - t_frac) + 0.001;

        for i in 0..n {
            let it = &mut items[i];
            let tg = &type_geoms[it.type_idx];
            let g = forces[i];
            if !g[0].is_finite() || !g[1].is_finite() || !g[2].is_finite() {
                continue;
            }
            if g[0] == 0.0 && g[1] == 0.0 && g[2] == 0.0 && it.m == [0.0; 3] {
                continue;
            }
            for k in 0..3 {
                it.m[k] = BETA1 * it.m[k] + (1.0 - BETA1) * g[k];
                it.v[k] = BETA2 * it.v[k] + (1.0 - BETA2) * g[k] * g[k];
            }
            let f_floor = 0.15 * tg.ch_sqrt + EPS_ADAM;
            let t_floor = 0.15 * tg.ch_sqrt * tg.diam + EPS_ADAM;
            let step_x = (lr_xy * (it.m[0] * inv_b1) / ((it.v[0] * inv_b2).sqrt() + f_floor))
                .clamp(-3.0, 3.0);
            let step_y = (lr_xy * (it.m[1] * inv_b1) / ((it.v[1] * inv_b2).sqrt() + f_floor))
                .clamp(-3.0, 3.0);
            let step_th = if it.allow_rot {
                let lr_th = lr_th_base * tg.min_dim_ratio;
                (lr_th * (it.m[2] * inv_b1) / ((it.v[2] * inv_b2).sqrt() + t_floor))
                    .clamp(-0.02, 0.02)
            } else {
                0.0
            };

            if step_x.abs() + step_y.abs() + step_th.abs() > 1e-5
                && step_x.is_finite()
                && step_y.is_finite()
                && step_th.is_finite()
            {
                it.tx += step_x;
                it.ty += step_y;
                if it.allow_rot {
                    it.theta = (it.theta + step_th).rem_euclid(TWO_PI);
                }
                it.sync_world(tg);
            }
        }
    }

    // Collect displacements and commit via short backtracking line search under CollisionTracker safeguard.
    let any_moved = items.iter().any(|it| {
        let d_pos = (it.tx - it.init_tx).abs() + (it.ty - it.init_ty).abs();
        let d_th = (it.theta - it.init_theta).abs();
        (d_pos > 0.05 || d_th > 1e-4) && it.tx.is_finite() && it.ty.is_finite() && it.theta.is_finite()
    });
    if !any_moved {
        return false;
    }

    let before_sol = prob.save();
    let before_snap = tracker.save_snapshot();
    let old_total_loss = tracker.total_loss;
    let old_weighted_loss = if mode == RelaxMode::StrikeEscape {
        tracker.total_weighted_loss(weights)
    } else {
        0.0
    };
    let initially_colliding: Vec<bool> = (0..n).map(|i| tracker.item_total_loss(i) > 0.0).collect();

    // Try simultaneous multi-body step first (1 fast batch check); if grazing corners hurt exact loss,
    // fall through to the ultra-fast selective-accept pass along the Adam displacement vectors.
    let trials: &[(f32, bool)] = &[(1.0, false)];

    let mut full_dts: Vec<DTransformation> = Vec::with_capacity(n);
    for &(alpha, only_colliders) in trials {
        full_dts.clear();
        for (i, it) in items.iter().enumerate() {
            if only_colliders && !initially_colliding[i] {
                full_dts.push(DTransformation::new(it.init_theta, (it.init_tx, it.init_ty)));
                continue;
            }
            let dx = (it.tx - it.init_tx) * alpha;
            let dy = (it.ty - it.init_ty) * alpha;
            let mut dth = it.theta - it.init_theta;
            if dth > PI {
                dth -= TWO_PI;
            } else if dth < -PI {
                dth += TWO_PI;
            }
            dth *= alpha;
            let nx = it.init_tx + dx;
            let ny = it.init_ty + dy;
            let nth = (it.init_theta + dth).rem_euclid(TWO_PI);
            if (dx.abs() + dy.abs() > 0.05 || dth.abs() > 1e-4)
                && nx.is_finite()
                && ny.is_finite()
                && nth.is_finite()
            {
                full_dts.push(DTransformation::new(nth, (nx, ny)));
            } else {
                full_dts.push(DTransformation::new(it.init_theta, (it.init_tx, it.init_ty)));
            }
        }

        tracker.batch_update_poses(prob, &full_dts);

        let accept = if tracker.is_separated() && prob.layout().is_collision_free() {
            true
        } else {
            match mode {
                RelaxMode::ShrinkAssist => tracker.total_loss < old_total_loss * 0.99,
                RelaxMode::StrikeEscape => {
                    tracker.total_weighted_loss(weights) < old_weighted_loss
                        || tracker.total_loss < old_total_loss * 1.15
                }
            }
        };
        if accept {
            return true;
        }
        prob.restore(&before_sol);
        tracker.restore_snapshot_for_problem(prob, &before_snap);
    }

    // Selective-accept pass: apply only individual relaxed displacements that strictly reduce exact CDE loss.
    let mut moved_ids: Vec<usize> = (0..n)
        .filter(|&i| {
            let it = &items[i];
            let d_pos = (it.tx - it.init_tx).abs() + (it.ty - it.init_ty).abs();
            let d_th = (it.theta - it.init_theta).abs();
            (d_pos > 0.05 || d_th > 1e-4) && tracker.item_total_loss(i) > 0.0
        })
        .collect();
    moved_ids.sort_by(|&a, &b| tracker.item_total_loss(b).total_cmp(&tracker.item_total_loss(a)));

    for _pass in 0..2 {
        let mut improved_any = false;
        for &id in &moved_ids {
            let it = &items[id];
            let cur_w_loss = tracker.current_weighted_loss(id, weights);
            if cur_w_loss <= 0.0 {
                continue;
            }
            let cur_dt = prob.layout().placed_items()[tracker.pk_of_id[id]].d_transf();
            let (cur_x, cur_y) = cur_dt.translation();
            let cur_th = cur_dt.rotation();
            let mut dth = it.theta - it.init_theta;
            if dth > PI {
                dth -= TWO_PI;
            } else if dth < -PI {
                dth += TWO_PI;
            }
            let dx_full = it.tx - it.init_tx;
            let dy_full = it.ty - it.init_ty;
            let mut best_cand: Option<(DTransformation, f32)> = None;
            let probes = [
                (dx_full, dy_full, dth),
                (dx_full * 0.5, dy_full * 0.5, dth * 0.5),
                (dx_full * 0.2, dy_full * 0.2, dth * 0.2),
                (0.0, dy_full, dth),
                (dx_full, 0.0, dth),
                (0.0, dy_full * 0.5, 0.0),
                (dx_full * 0.5, 0.0, 0.0),
                (0.0, 0.0, dth),
            ];
            for (px, py, pth) in probes {
                if px.abs() + py.abs() < 0.05 && pth.abs() < 1e-4 {
                    continue;
                }
                let nx = cur_x + px;
                let ny = cur_y + py;
                let nth = (cur_th + pth).rem_euclid(TWO_PI);
                if !nx.is_finite() || !ny.is_finite() || !nth.is_finite() {
                    continue;
                }
                let cand = DTransformation::new(nth, (nx, ny));
                let cutoff = best_cand.map_or(cur_w_loss, |(_, l)| l);
                if let Some(loss) = tracker.eval_candidate(prob, weights, id, cand, cutoff)
                    && loss < cutoff
                {
                    best_cand = Some((cand, loss));
                    if loss == 0.0 {
                        break;
                    }
                }
            }
            if let Some((dt, _)) = best_cand {
                tracker.apply_move(prob, id, dt);
                improved_any = true;
            }
        }
        if !improved_any || tracker.is_separated() {
            break;
        }
    }

    let accept = if tracker.is_separated() && prob.layout().is_collision_free() {
        true
    } else {
        match mode {
            RelaxMode::ShrinkAssist => tracker.total_loss < old_total_loss * 0.99,
            RelaxMode::StrikeEscape => {
                tracker.total_weighted_loss(weights) < old_weighted_loss
                    || tracker.total_loss < old_total_loss * 1.15
            }
        }
    };
    if accept {
        true
    } else {
        prob.restore(&before_sol);
        tracker.restore_snapshot_for_problem(prob, &before_snap);
        false
    }
}
