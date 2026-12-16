//! Step 2: Ghost-Interlocked Periodic Tile Warm-Start
//! Optimizes a compact k-set periodic tile in a 4p strip with synchronized
//! left (-p) and right (+p) ghost copies so cut boundaries interlock naturally,
//! then unrolls with phase optimization and backfills remaining pieces.

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use jagua_rs::collision_detection::hazards::collector::BasicHazardCollector;
use jagua_rs::collision_detection::hazards::filter::{HazardFilter, NoFilter};
use jagua_rs::collision_detection::hazards::{BasicHazardEntity, HazKey};
use jagua_rs::entities::{Item, PItemKey};
use jagua_rs::geometry::DTransformation;
use jagua_rs::geometry::geo_traits::{CollidesWith, TransformableFrom};
use jagua_rs::geometry::primitives::SPolygon;
use jagua_rs::probs::spp::entities::{SPInstance, SPPlacement, SPProblem, SPSolution};
use rayon::prelude::*;

use crate::checker::CheckReport;
use crate::model::SolutionOutput;
use crate::preprocess::{PreprocessedProblem, default_cde_config};
use crate::solver::constructive::{
    BlfObjective, EPS_IN, OrderStrategy, PieceOrientCache, RotationPolicy, VerticalBias,
    construct_blf_layout, construct_blf_remaining, export_and_verify_case_a, rotated_bbox_fast,
    should_abort,
};
use crate::solver::gls::{
    PoleSoA, adaptive_coordinate_descent, container_overlap_penalty, pair_overlap_penalty,
    pair_overlap_penalty_bounded, trace_enabled,
};
use crate::solver::rng::{FastRng, FxBuildHasher, FxHashMap};

#[derive(Debug, Clone)]
pub struct PeriodicTile {
    pub k_sets: usize,
    pub period: f32,
    pub period_per_set: f32,
    pub policy: RotationPolicy,
    /// Each entry is `(type_idx, DTransformation)` with `tx in [0, period)`.
    pub items: Vec<(usize, DTransformation)>,
}

pub struct PeriodicWarmStartResult {
    pub tiles: Vec<PeriodicTile>,
    pub promoted_sol: Option<(usize, SolutionOutput, CheckReport)>,
}

#[derive(Clone, Copy)]
struct ThreeKeyFilter(HazKey, HazKey, HazKey);

impl HazardFilter<BasicHazardEntity> for ThreeKeyFilter {
    #[inline(always)]
    fn is_irrelevant(&self, key: HazKey, _: &BasicHazardEntity) -> bool {
        key == self.0 || key == self.1 || key == self.2
    }
}

struct PeriodicState {
    m: usize,
    period: f32,
    w_jagua: f32,
    real_pk: Vec<PItemKey>,
    lg_pk: Vec<PItemKey>,
    rg_pk: Vec<PItemKey>,
    real_hk: Vec<HazKey>,
    lg_hk: Vec<HazKey>,
    rg_hk: Vec<HazKey>,
    pk_to_slot: FxHashMap<PItemKey, (usize, u8)>,
    placed_soa: Vec<PoleSoA>,
    scratch_soa: PoleSoA,
    type_of_id: Vec<usize>,
    colliders: Vec<Vec<(usize, f32)>>,
    cont_loss: Vec<f32>,
    item_pair_loss: Vec<f32>,
    total_loss: f32,
    n_active_collisions: usize,
    pair_w: Vec<f32>,
    cont_w: Vec<f32>,
    elevated_pairs: Vec<(usize, usize)>,
    elevated_cont: Vec<usize>,
    collector: BasicHazardCollector,
    scratch_polys: Vec<SPolygon>,
}

impl PeriodicState {
    #[inline]
    fn wrap_x(&self, tx: f32) -> f32 {
        1.5 * self.period + (tx - 1.5 * self.period).rem_euclid(self.period)
    }

    fn build_problem_and_state(
        pre: &PreprocessedProblem,
        base_items: &[Arc<Item>],
        k_sets: usize,
        period: f32,
        poses: &[(usize, DTransformation)], // tx in [0, period)
    ) -> Result<(SPProblem, Self)> {
        let cde_cfg = default_cde_config();
        let w_jagua = pre.w_jagua_case_a();
        let strip_w = 4.0 * period;
        let inst = pre.build_jagua_instance_from_items(base_items, 3 * k_sets, strip_w, cde_cfg)?;
        let mut prob = SPProblem::new(inst)?;

        let m = poses.len();
        let mut real_pk = Vec::with_capacity(m);
        let mut lg_pk = Vec::with_capacity(m);
        let mut rg_pk = Vec::with_capacity(m);
        let mut pk_to_slot = FxHashMap::with_capacity_and_hasher(m * 4, FxBuildHasher);
        let mut type_of_id = Vec::with_capacity(m);

        for (id, &(type_idx, dt)) in poses.iter().enumerate() {
            let rel_x = dt.translation().0.rem_euclid(period);
            let ty = dt.translation().1;
            let th = dt.rotation();
            let tx = 1.5 * period + rel_x;

            let rp = prob.place_item(SPPlacement {
                item_idx: type_idx,
                d_transf: DTransformation::new(th, (tx, ty)),
            });
            let lp = prob.place_item(SPPlacement {
                item_idx: type_idx,
                d_transf: DTransformation::new(th, (tx - period, ty)),
            });
            let gp = prob.place_item(SPPlacement {
                item_idx: type_idx,
                d_transf: DTransformation::new(th, (tx + period, ty)),
            });

            real_pk.push(rp);
            lg_pk.push(lp);
            rg_pk.push(gp);
            pk_to_slot.insert(rp, (id, 0));
            pk_to_slot.insert(lp, (id, 1));
            pk_to_slot.insert(gp, (id, 2));
            type_of_id.push(type_idx);
        }

        let n_types = pre.pieces.len();
        let scratch_polys = (0..n_types)
            .map(|t| prob.instance().item(t).shape_cd().as_ref().clone())
            .collect();

        let mut state = Self {
            m,
            period,
            w_jagua,
            real_pk,
            lg_pk,
            rg_pk,
            real_hk: vec![HazKey::default(); m],
            lg_hk: vec![HazKey::default(); m],
            rg_hk: vec![HazKey::default(); m],
            pk_to_slot,
            placed_soa: vec![PoleSoA::default(); m * 3],
            scratch_soa: PoleSoA::default(),
            type_of_id,
            colliders: vec![Vec::new(); m],
            cont_loss: vec![0.0; m],
            item_pair_loss: vec![0.0; m],
            total_loss: 0.0,
            n_active_collisions: 0,
            pair_w: vec![1.0; m * m],
            cont_w: vec![1.0; m],
            elevated_pairs: Vec::new(),
            elevated_cont: Vec::new(),
            collector: BasicHazardCollector::with_capacity(24),
            scratch_polys,
        };
        state.refresh_collisions(&prob);
        Ok((prob, state))
    }

    fn reset_weights(&mut self) {
        for &(i, j) in &self.elevated_pairs {
            self.pair_w[i * self.m + j] = 1.0;
            self.pair_w[j * self.m + i] = 1.0;
        }
        self.elevated_pairs.clear();
        for &i in &self.elevated_cont {
            self.cont_w[i] = 1.0;
        }
        self.elevated_cont.clear();
    }

    fn refresh_collisions(&mut self, prob: &SPProblem) {
        let layout = prob.layout();
        let cde = layout.cde();
        let cbox = cde.bbox();

        for (hkey, haz) in cde.hazards_map() {
            if let BasicHazardEntity::PlacedItem { pk, .. } = haz.entity()
                && let Some(&(id, slot)) = self.pk_to_slot.get(&pk)
            {
                match slot {
                    0 => self.real_hk[id] = hkey,
                    1 => self.lg_hk[id] = hkey,
                    _ => self.rg_hk[id] = hkey,
                }
            }
        }

        for id in 0..self.m {
            self.placed_soa[id * 3].load_from_poly(layout.placed_items()[self.real_pk[id]].shape());
            self.placed_soa[id * 3 + 1]
                .load_from_poly(layout.placed_items()[self.lg_pk[id]].shape());
            self.placed_soa[id * 3 + 2]
                .load_from_poly(layout.placed_items()[self.rg_pk[id]].shape());
        }

        for list in &mut self.colliders {
            list.clear();
        }
        self.cont_loss.fill(0.0);
        self.item_pair_loss.fill(0.0);
        self.total_loss = 0.0;
        self.n_active_collisions = 0;

        for id in 0..self.m {
            let shape = layout.placed_items()[self.real_pk[id]].shape();
            let filter = ThreeKeyFilter(self.real_hk[id], self.lg_hk[id], self.rg_hk[id]);
            self.collector.clear();
            cde.collect_poly_collisions(shape, &filter, &mut self.collector);
            for (_, entity) in self.collector.iter() {
                match *entity {
                    BasicHazardEntity::PlacedItem { pk: other_pk, .. } => {
                        if let Some(&(j, _)) = self.pk_to_slot.get(&other_pk)
                            && id < j
                        {
                            let other_shape = layout.placed_items()[other_pk].shape();
                            let pen = pair_overlap_penalty(shape, other_shape);
                            Self::add_pair_pen(
                                &mut self.colliders,
                                &mut self.n_active_collisions,
                                id,
                                j,
                                pen,
                            );
                        }
                    }
                    _ => {
                        if self.cont_loss[id] == 0.0 {
                            let cl = container_overlap_penalty(shape, cbox);
                            self.cont_loss[id] = cl;
                            self.n_active_collisions += 1;
                        }
                    }
                }
            }
        }
        for id in 0..self.m {
            self.item_pair_loss[id] = self.colliders[id]
                .iter()
                .map(|&(_, p)| p as f64)
                .sum::<f64>() as f32;
        }
        self.recompute_total_loss();
    }

    #[inline]
    fn add_pair_pen(
        colliders: &mut [Vec<(usize, f32)>],
        n_active: &mut usize,
        id: usize,
        j: usize,
        pen: f32,
    ) {
        if let Some(pos) = colliders[id].iter().position(|&(k, _)| k == j) {
            colliders[id][pos].1 += pen;
            if let Some(pos2) = colliders[j].iter().position(|&(k, _)| k == id) {
                colliders[j][pos2].1 += pen;
            }
        } else {
            colliders[id].push((j, pen));
            colliders[j].push((id, pen));
            *n_active += 1;
        }
    }

    #[inline]
    fn recompute_total_loss(&mut self) {
        if self.n_active_collisions == 0 {
            self.total_loss = 0.0;
        } else {
            let pair_sum: f64 = self.item_pair_loss.iter().map(|&v| v as f64).sum();
            let cont_sum: f64 = self.cont_loss.iter().map(|&v| v as f64).sum();
            self.total_loss = ((pair_sum * 0.5 + cont_sum) as f32).max(1e-12);
        }
    }

    #[inline]
    fn is_separated(&self) -> bool {
        self.n_active_collisions == 0
    }

    #[inline]
    fn item_total_loss(&self, id: usize) -> f32 {
        if self.colliders[id].is_empty() && self.cont_loss[id] == 0.0 {
            0.0
        } else {
            self.item_pair_loss[id] + self.cont_loss[id]
        }
    }

    #[inline]
    fn current_weighted_loss(&self, id: usize) -> f32 {
        let row = id * self.m;
        let pair_sum: f32 = self.colliders[id]
            .iter()
            .map(|&(j, pen)| self.pair_w[row + j] * pen)
            .sum();
        pair_sum + self.cont_w[id] * self.cont_loss[id]
    }

    fn eval_candidate(
        &mut self,
        prob: &SPProblem,
        id: usize,
        dt: DTransformation,
        cutoff: f32,
    ) -> Option<f32> {
        let layout = prob.layout();
        let cde = layout.cde();
        let cbox = cde.bbox();
        let type_idx = self.type_of_id[id];
        let base_shape = prob.instance().item(type_idx).shape_cd();
        let tx = self.wrap_x(dt.translation().0);
        let ty = dt.translation().1;
        let wrapped_dt = DTransformation::new(dt.rotation(), (tx, ty));

        let period = self.period;
        let m = self.m;
        let Self {
            real_hk,
            lg_hk,
            rg_hk,
            pk_to_slot,
            placed_soa,
            scratch_soa,
            pair_w,
            cont_w,
            collector,
            scratch_polys,
            ..
        } = self;

        let scratch = &mut scratch_polys[type_idx];
        scratch.transform_from(base_shape.as_ref(), &wrapped_dt.compose());

        if scratch.bbox().width() + 1.0 >= period {
            return None;
        }

        let filter = ThreeKeyFilter(real_hk[id], lg_hk[id], rg_hk[id]);
        let row = id * m;
        collector.clear();
        let mut acc = 0.0_f32;
        let mut hit_exterior = false;
        let mut scratch_loaded = false;

        let aborted_surr =
            cde.collect_surrogate_collisions_until(scratch, &filter, collector, |e| {
                match e {
                    BasicHazardEntity::PlacedItem { pk, .. } => {
                        if let Some(&(j, slot)) = pk_to_slot.get(&pk) {
                            if !scratch_loaded {
                                scratch_soa.load_from_poly(scratch);
                                scratch_loaded = true;
                            }
                            let w = pair_w[row + j];
                            let rem = if cutoff.is_finite() {
                                (cutoff - acc) / w
                            } else {
                                f32::INFINITY
                            };
                            if let Some(p) = pair_overlap_penalty_bounded(
                                scratch_soa,
                                &placed_soa[j * 3 + (slot as usize)],
                                rem,
                            ) {
                                acc += w * p;
                            } else {
                                return true;
                            }
                        }
                    }
                    _ => {
                        if !hit_exterior {
                            hit_exterior = true;
                            acc += cont_w[id] * container_overlap_penalty(scratch, cbox);
                        }
                    }
                }
                acc > cutoff
            });
        if aborted_surr {
            return None;
        }

        let aborted_poly =
            cde.collect_poly_collisions_until(scratch, &filter, collector, |e| {
                match e {
                    BasicHazardEntity::PlacedItem { pk, .. } => {
                        if let Some(&(j, slot)) = pk_to_slot.get(&pk) {
                            if !scratch_loaded {
                                scratch_soa.load_from_poly(scratch);
                                scratch_loaded = true;
                            }
                            let w = pair_w[row + j];
                            let rem = if cutoff.is_finite() {
                                (cutoff - acc) / w
                            } else {
                                f32::INFINITY
                            };
                            if let Some(p) = pair_overlap_penalty_bounded(
                                scratch_soa,
                                &placed_soa[j * 3 + (slot as usize)],
                                rem,
                            ) {
                                acc += w * p;
                            } else {
                                return true;
                            }
                        }
                    }
                    _ => {
                        if !hit_exterior {
                            hit_exterior = true;
                            acc += cont_w[id] * container_overlap_penalty(scratch, cbox);
                        }
                    }
                }
                acc > cutoff
            });
        if aborted_poly { None } else { Some(acc) }
    }

    fn apply_move(&mut self, prob: &mut SPProblem, id: usize, new_dt: DTransformation) {
        let old_neighbors = std::mem::take(&mut self.colliders[id]);
        self.n_active_collisions = self.n_active_collisions.saturating_sub(old_neighbors.len());
        for (old_j, _) in old_neighbors {
            if let Some(pos) = self.colliders[old_j].iter().position(|&(k, _)| k == id) {
                self.colliders[old_j].swap_remove(pos);
            }
            self.item_pair_loss[old_j] = self.colliders[old_j]
                .iter()
                .map(|&(_, p)| p as f64)
                .sum::<f64>() as f32;
        }
        self.item_pair_loss[id] = 0.0;
        if self.cont_loss[id] > 0.0 {
            self.n_active_collisions = self.n_active_collisions.saturating_sub(1);
            self.cont_loss[id] = 0.0;
        }

        self.pk_to_slot.remove(&self.real_pk[id]);
        self.pk_to_slot.remove(&self.lg_pk[id]);
        self.pk_to_slot.remove(&self.rg_pk[id]);
        prob.remove_item(self.real_pk[id]);
        prob.remove_item(self.lg_pk[id]);
        prob.remove_item(self.rg_pk[id]);

        let tx = self.wrap_x(new_dt.translation().0);
        let ty = new_dt.translation().1;
        let th = new_dt.rotation();
        let type_idx = self.type_of_id[id];

        let rp = prob.place_item(SPPlacement {
            item_idx: type_idx,
            d_transf: DTransformation::new(th, (tx, ty)),
        });
        let lp = prob.place_item(SPPlacement {
            item_idx: type_idx,
            d_transf: DTransformation::new(th, (tx - self.period, ty)),
        });
        let gp = prob.place_item(SPPlacement {
            item_idx: type_idx,
            d_transf: DTransformation::new(th, (tx + self.period, ty)),
        });

        self.real_pk[id] = rp;
        self.lg_pk[id] = lp;
        self.rg_pk[id] = gp;
        self.pk_to_slot.insert(rp, (id, 0));
        self.pk_to_slot.insert(lp, (id, 1));
        self.pk_to_slot.insert(gp, (id, 2));

        let layout = prob.layout();
        let cde = layout.cde();
        let cbox = cde.bbox();
        self.placed_soa[id * 3].load_from_poly(layout.placed_items()[rp].shape());
        self.placed_soa[id * 3 + 1].load_from_poly(layout.placed_items()[lp].shape());
        self.placed_soa[id * 3 + 2].load_from_poly(layout.placed_items()[gp].shape());
        self.real_hk[id] = cde
            .haz_key(&(rp, &layout.placed_items()[rp]).into())
            .expect("rp in CDE");
        self.lg_hk[id] = cde
            .haz_key(&(lp, &layout.placed_items()[lp]).into())
            .expect("lp in CDE");
        self.rg_hk[id] = cde
            .haz_key(&(gp, &layout.placed_items()[gp]).into())
            .expect("gp in CDE");

        let shape = layout.placed_items()[rp].shape();
        let filter = ThreeKeyFilter(self.real_hk[id], self.lg_hk[id], self.rg_hk[id]);
        self.collector.clear();
        cde.collect_poly_collisions(shape, &filter, &mut self.collector);
        for (_, entity) in self.collector.iter() {
            match *entity {
                BasicHazardEntity::PlacedItem { pk: other_pk, .. } => {
                    if let Some(&(j, _)) = self.pk_to_slot.get(&other_pk)
                        && j != id
                    {
                        let other_shape = layout.placed_items()[other_pk].shape();
                        let pen = pair_overlap_penalty(shape, other_shape);
                        Self::add_pair_pen(
                            &mut self.colliders,
                            &mut self.n_active_collisions,
                            id,
                            j,
                            pen,
                        );
                        self.item_pair_loss[j] = self.colliders[j]
                            .iter()
                            .map(|&(_, p)| p as f64)
                            .sum::<f64>() as f32;
                    }
                }
                _ => {
                    if self.cont_loss[id] == 0.0 {
                        let cl = container_overlap_penalty(shape, cbox);
                        self.cont_loss[id] = cl;
                        self.n_active_collisions += 1;
                    }
                }
            }
        }
        self.item_pair_loss[id] = self.colliders[id]
            .iter()
            .map(|&(_, p)| p as f64)
            .sum::<f64>() as f32;
        self.recompute_total_loss();
    }

    fn update_weights(&mut self) {
        let mut max_loss = 0.0_f32;
        for i in 0..self.m {
            if self.cont_loss[i] > max_loss {
                max_loss = self.cont_loss[i];
            }
            for &(j, pen) in &self.colliders[i] {
                if i < j && pen > max_loss {
                    max_loss = pen;
                }
            }
        }
        if max_loss <= 0.0 {
            return;
        }

        let mut need_renorm = false;
        for i in 0..self.m {
            let row = i * self.m;
            for &(j, pen) in &self.colliders[i] {
                if i < j {
                    let mult = 1.2 + 0.8 * (pen / max_loss);
                    let w_old = self.pair_w[row + j];
                    if w_old <= 1.0001 {
                        self.elevated_pairs.push((i, j));
                    }
                    let w_new = (w_old * mult).min(1e10);
                    self.pair_w[row + j] = w_new;
                    self.pair_w[j * self.m + i] = w_new;
                    if w_new > 1e8 {
                        need_renorm = true;
                    }
                }
            }
            if self.cont_loss[i] > 0.0 {
                let mult = 1.2 + 0.8 * (self.cont_loss[i] / max_loss);
                let w_old = self.cont_w[i];
                if w_old <= 1.0001 {
                    self.elevated_cont.push(i);
                }
                let w_new = (w_old * mult).min(1e10);
                self.cont_w[i] = w_new;
                if w_new > 1e8 {
                    need_renorm = true;
                }
            }
        }

        let m = self.m;
        let pair_w = &mut self.pair_w;
        let colliders = &self.colliders;
        self.elevated_pairs.retain(|&(i, j)| {
            if colliders[i].iter().any(|&(k, _)| k == j) {
                true
            } else {
                let w = pair_w[i * m + j] * 0.95;
                if w <= 1.001 {
                    pair_w[i * m + j] = 1.0;
                    pair_w[j * m + i] = 1.0;
                    false
                } else {
                    pair_w[i * m + j] = w;
                    pair_w[j * m + i] = w;
                    true
                }
            }
        });

        let cont_w = &mut self.cont_w;
        let cont_loss = &self.cont_loss;
        self.elevated_cont.retain(|&i| {
            if cont_loss[i] > 0.0 {
                true
            } else {
                let w = cont_w[i] * 0.95;
                if w <= 1.001 {
                    cont_w[i] = 1.0;
                    false
                } else {
                    cont_w[i] = w;
                    true
                }
            }
        });

        if need_renorm {
            for &(i, j) in &self.elevated_pairs {
                let w = 1.0 + (pair_w[i * m + j] - 1.0) * 1e-4;
                pair_w[i * m + j] = w;
                pair_w[j * m + i] = w;
            }
            for &i in &self.elevated_cont {
                cont_w[i] = 1.0 + (cont_w[i] - 1.0) * 1e-4;
            }
        }
    }

    fn export_rel_poses(&self, prob: &SPProblem) -> Vec<(usize, DTransformation)> {
        (0..self.m)
            .map(|id| {
                let dt = prob.layout().placed_items()[self.real_pk[id]].d_transf();
                let rel_x = (dt.translation().0 - 1.5 * self.period).rem_euclid(self.period);
                (
                    self.type_of_id[id],
                    DTransformation::new(dt.rotation(), (rel_x, dt.translation().1)),
                )
            })
            .collect()
    }
}

fn search_periodic_move(
    prob: &SPProblem,
    state: &mut PeriodicState,
    cache: &PieceOrientCache,
    policy: RotationPolicy,
    id: usize,
    rng: &mut FastRng,
) -> Option<DTransformation> {
    let type_idx = state.type_of_id[id];
    let angs = &cache.angles_by_type[type_idx];
    if angs.is_empty() {
        return None;
    }
    let min_dim = cache.min_dim_by_type[type_idx];
    let is_circle = cache.is_circle[type_idx];
    let allow_cont_rot = policy == RotationPolicy::Continuous3D && !is_circle;
    let base_shape = prob.instance().item(type_idx).shape_cd();
    let cur_dt = prob.layout().placed_items()[state.real_pk[id]].d_transf();
    let cur_w_loss = state.current_weighted_loss(id);
    if cur_w_loss <= 0.0 {
        return None;
    }

    let p = state.period;
    let w_jagua = state.w_jagua;
    let x_lo = 1.5 * p;
    let x_hi = 2.5 * p;
    let (cur_tx, cur_ty) = cur_dt.translation();
    let cur_bbox = prob.layout().placed_items()[state.real_pk[id]]
        .shape()
        .bbox();
    let pad_x = cur_bbox.width() * 0.5;
    let pad_y = cur_bbox.height() * 0.5;
    let mut best_samples: Vec<(DTransformation, f32)> = vec![(cur_dt, cur_w_loss)];

    #[inline]
    fn report_sample(best_samples: &mut Vec<(DTransformation, f32)>, dt: DTransformation, loss: f32) {
        if best_samples.len() >= 3 && loss >= best_samples.last().unwrap().1 {
            return;
        }
        best_samples.push((dt, loss));
        best_samples.sort_by(|a, b| a.1.total_cmp(&b.1));
        if best_samples.len() > 3 {
            best_samples.truncate(3);
        }
    }

    // 20 focussed samples around current periodic position
    const TWO_PI: f32 = 2.0 * std::f32::consts::PI;
    for _ in 0..20 {
        let (theta, rot_bbox) = if allow_cont_rot {
            let r_pick = rng.next_f32();
            if r_pick < 0.45 {
                let th = (cur_dt.rotation() + rng.normal_approx() * 0.35).rem_euclid(TWO_PI);
                (th, rotated_bbox_fast(base_shape.as_ref(), th))
            } else if r_pick < 0.70 {
                let th = rng.range_f32(0.0, TWO_PI);
                (th, rotated_bbox_fast(base_shape.as_ref(), th))
            } else {
                let ra = angs[rng.range_usize(angs.len())];
                (ra.theta, ra.rot_bbox)
            }
        } else {
            let ra = angs[rng.range_usize(angs.len())];
            (ra.theta, ra.rot_bbox)
        };
        if rot_bbox.width() + 1.0 >= p {
            continue;
        }
        let ty_min = -rot_bbox.y_min + EPS_IN;
        let ty_max = w_jagua - rot_bbox.y_max - EPS_IN;
        if ty_min > ty_max {
            continue;
        }
        let tx = state.wrap_x(rng.range_f32(cur_tx - pad_x, cur_tx + pad_x));
        let lo_y = (cur_ty - pad_y).max(ty_min).min(ty_max);
        let hi_y = (cur_ty + pad_y).min(ty_max).max(lo_y);
        let dt = DTransformation::new(theta, (tx, rng.range_f32(lo_y, hi_y)));
        let cutoff = if best_samples.len() < 3 {
            f32::INFINITY
        } else {
            best_samples[2].1
        };
        if let Some(loss) = state.eval_candidate(prob, id, dt, cutoff) {
            if loss == 0.0 {
                return Some(dt);
            }
            report_sample(&mut best_samples, dt, loss);
        }
    }

    // 32 tile-wide uniform samples
    for _ in 0..32 {
        let (theta, rot_bbox) = if allow_cont_rot && rng.next_f32() < 0.5 {
            let th = rng.range_f32(0.0, TWO_PI);
            (th, rotated_bbox_fast(base_shape.as_ref(), th))
        } else {
            let ra = angs[rng.range_usize(angs.len())];
            (ra.theta, ra.rot_bbox)
        };
        if rot_bbox.width() + 1.0 >= p {
            continue;
        }
        let ty_min = -rot_bbox.y_min + EPS_IN;
        let ty_max = w_jagua - rot_bbox.y_max - EPS_IN;
        if ty_min > ty_max {
            continue;
        }
        let dt = DTransformation::new(
            theta,
            (rng.range_f32(x_lo, x_hi), rng.range_f32(ty_min, ty_max)),
        );
        let cutoff = if best_samples.len() < 3 {
            f32::INFINITY
        } else {
            best_samples[2].1
        };
        if let Some(loss) = state.eval_candidate(prob, id, dt, cutoff) {
            if loss == 0.0 {
                return Some(dt);
            }
            report_sample(&mut best_samples, dt, loss);
        }
    }

    let wiggle = policy == RotationPolicy::Continuous3D && !is_circle;
    let seeds = best_samples.clone();
    for (s_dt, s_loss) in seeds {
        let (d_dt, d_loss) = adaptive_coordinate_descent(
            s_dt,
            s_loss,
            (0.25 * min_dim).max(2.0),
            (0.02 * min_dim).max(0.3),
            5.0_f32.to_radians(),
            1.0_f32.to_radians(),
            wiggle,
            rng,
            |cand_dt, cutoff| state.eval_candidate(prob, id, cand_dt, cutoff),
        );
        if d_loss == 0.0 {
            let wrapped = DTransformation::new(
                d_dt.rotation(),
                (state.wrap_x(d_dt.translation().0), d_dt.translation().1),
            );
            return Some(wrapped);
        }
        report_sample(&mut best_samples, d_dt, d_loss);
    }

    let (best_dt, best_loss) = best_samples[0];
    let (mut final_dt, mut final_loss) = adaptive_coordinate_descent(
        best_dt,
        best_loss,
        (0.01 * min_dim).max(0.25),
        (0.001 * min_dim).clamp(0.03, 0.25),
        0.5_f32.to_radians(),
        0.05_f32.to_radians(),
        wiggle,
        rng,
        |cand_dt, cutoff| state.eval_candidate(prob, id, cand_dt, cutoff),
    );

    if !wiggle && !is_circle && final_loss > 0.0 {
        let ftx = state.wrap_x(final_dt.translation().0);
        let fty = final_dt.translation().1;
        for ra in angs {
            if (ra.theta - final_dt.rotation()).abs() < 1e-3 || ra.rot_bbox.width() + 1.0 >= p {
                continue;
            }
            let ty_min = -ra.rot_bbox.y_min + EPS_IN;
            let ty_max = w_jagua - ra.rot_bbox.y_max - EPS_IN;
            if ty_min <= ty_max {
                let dt = DTransformation::new(ra.theta, (ftx, fty.clamp(ty_min, ty_max)));
                if let Some(loss) = state.eval_candidate(prob, id, dt, final_loss) {
                    final_dt = dt;
                    final_loss = loss;
                    if final_loss == 0.0 {
                        break;
                    }
                }
            }
        }
    }

    let wrapped = DTransformation::new(
        final_dt.rotation(),
        (
            state.wrap_x(final_dt.translation().0),
            final_dt.translation().1,
        ),
    );
    if final_loss == 0.0 || (final_loss <= cur_w_loss && wrapped != cur_dt) {
        Some(wrapped)
    } else {
        None
    }
}

fn disrupt_periodic(
    prob: &mut SPProblem,
    state: &mut PeriodicState,
    cache: &PieceOrientCache,
    policy: RotationPolicy,
    rng: &mut FastRng,
) {
    if state.m < 2 {
        return;
    }
    let mut by_area: Vec<usize> = (0..state.m).collect();
    by_area.sort_by(|&a, &b| {
        cache.hull_area_by_type[state.type_of_id[b]]
            .total_cmp(&cache.hull_area_by_type[state.type_of_id[a]])
    });
    let top_k = (state.m / 2).max(2).min(state.m);
    let id1 = by_area[rng.range_usize(top_k)];
    let mut id2 = by_area[rng.range_usize(top_k)];
    if id2 == id1 {
        let mut alt = rng.range_usize(state.m - 1);
        if alt >= id1 {
            alt += 1;
        }
        id2 = alt;
    }
    let dt1_old = prob.layout().placed_items()[state.real_pk[id1]].d_transf();
    let dt2_old = prob.layout().placed_items()[state.real_pk[id2]].d_transf();
    let t1 = state.type_of_id[id1];
    let t2 = state.type_of_id[id2];
    let th1_new = cache.closest_allowed_angle(t1, dt2_old.rotation(), policy);
    let th2_new = cache.closest_allowed_angle(t2, dt1_old.rotation(), policy);
    let new1 = DTransformation::new(th1_new, (state.wrap_x(dt2_old.translation().0), dt2_old.translation().1));
    let new2 = DTransformation::new(th2_new, (state.wrap_x(dt1_old.translation().0), dt1_old.translation().1));
    state.apply_move(prob, id1, new1);
    state.apply_move(prob, id2, new2);

    let conv1 = new1.compose().inverse().transform(&dt1_old.compose());
    let conv2 = new2.compose().inverse().transform(&dt2_old.compose());

    let collect_contained = |swap_id: usize, exclude_id: usize| -> Vec<(usize, DTransformation)> {
        let layout = prob.layout();
        let pk_c = state.real_pk[swap_id];
        let pi_c = &layout.placed_items()[pk_c];
        let filter = ThreeKeyFilter(
            state.real_hk[swap_id],
            state.lg_hk[swap_id],
            state.rg_hk[swap_id],
        );
        let mut coll = BasicHazardCollector::with_capacity(16);
        layout
            .cde()
            .collect_poly_collisions(pi_c.shape(), &filter, &mut coll);
        let mut out = Vec::new();
        for (_, he) in coll.iter() {
            if let BasicHazardEntity::PlacedItem { pk: other_pk, .. } = *he
                && let Some(&(cid, _)) = state.pk_to_slot.get(&other_pk)
                && cid != swap_id
                && cid != exclude_id
                && pi_c
                    .shape()
                    .collides_with(&layout.placed_items()[other_pk].shape().poi().center)
                && !out.iter().any(|&(seen, _)| seen == cid)
            {
                out.push((cid, layout.placed_items()[other_pk].d_transf()));
            }
        }
        out
    };

    let c1 = collect_contained(id1, id2);
    let c2 = collect_contained(id2, id1);

    for (cid, c_dt) in c1 {
        let c_type = state.type_of_id[cid];
        let raw_dt = c_dt.compose().transform(&conv1).decompose();
        let snapped = DTransformation::new(
            cache.closest_allowed_angle(c_type, raw_dt.rotation(), policy),
            (state.wrap_x(raw_dt.translation().0), raw_dt.translation().1),
        );
        state.apply_move(prob, cid, snapped);
    }
    for (cid, c_dt) in c2 {
        let c_type = state.type_of_id[cid];
        let raw_dt = c_dt.compose().transform(&conv2).decompose();
        let snapped = DTransformation::new(
            cache.closest_allowed_angle(c_type, raw_dt.rotation(), policy),
            (state.wrap_x(raw_dt.translation().0), raw_dt.translation().1),
        );
        state.apply_move(prob, cid, snapped);
    }
}

fn restore_periodic_poses(
    prob: &mut SPProblem,
    state: &mut PeriodicState,
    poses: &[(usize, DTransformation)],
) {
    for (id, &(_, dt)) in poses.iter().enumerate() {
        let cur = prob.layout().placed_items()[state.real_pk[id]].d_transf();
        let target_x = 1.5 * state.period + dt.translation().0.rem_euclid(state.period);
        let target = DTransformation::new(dt.rotation(), (target_x, dt.translation().1));
        if cur != target {
            state.apply_move(prob, id, target);
        }
    }
}

fn separate_periodic(
    prob: &mut SPProblem,
    state: &mut PeriodicState,
    cache: &PieceOrientCache,
    policy: RotationPolicy,
    iter_no_imprv_limit: usize,
    strike_limit: usize,
    rng: &mut FastRng,
    deadline: Instant,
) -> (Vec<(usize, DTransformation)>, f32) {
    if state.is_separated() {
        return (state.export_rel_poses(prob), 0.0);
    }

    let mut min_loss = state.total_loss;
    let mut best_poses = state.export_rel_poses(prob);
    let mut cand_buf: Vec<usize> = Vec::with_capacity(state.m);
    let mut strikes = 0usize;

    while strikes < strike_limit && Instant::now() < deadline {
        let mut no_imprv = 0usize;
        let start_strike_loss = state.total_loss;
        while no_imprv < iter_no_imprv_limit && Instant::now() < deadline {
            cand_buf.clear();
            for id in 0..state.m {
                if state.item_total_loss(id) > 0.0 {
                    cand_buf.push(id);
                }
            }
            rng.shuffle(&mut cand_buf);

            for &id in &cand_buf {
                if Instant::now() >= deadline {
                    break;
                }
                if state.item_total_loss(id) <= 0.0 {
                    continue;
                }
                if let Some(new_dt) = search_periodic_move(prob, state, cache, policy, id, rng) {
                    state.apply_move(prob, id, new_dt);
                    if state.is_separated() {
                        return (state.export_rel_poses(prob), 0.0);
                    }
                }
            }

            if state.total_loss < min_loss {
                if state.total_loss < min_loss * 0.98 {
                    no_imprv = 0;
                }
                min_loss = state.total_loss;
                best_poses = state.export_rel_poses(prob);
            } else {
                no_imprv += 1;
            }
            state.update_weights();
        }

        if start_strike_loss * 0.98 <= min_loss {
            strikes += 1;
        } else {
            strikes = 0;
        }

        // Rollback to best_poses while preserving learned GLS weights.
        if strikes < strike_limit && Instant::now() < deadline {
            restore_periodic_poses(prob, state, &best_poses);
        }
    }

    (best_poses, min_loss)
}

fn choose_tile_k_candidates(pre: &PreprocessedProblem, cache: &PieceOrientCache) -> Vec<usize> {
    if pre.n_ub_eff < 6 || pre.pieces_per_set > 110 {
        return Vec::new();
    }
    let p_real_1 = (pre.l_target_case_a() / (pre.n_ub_eff as f32)) / 0.86;
    let max_min_w = (0..pre.pieces.len())
        .map(|t| {
            let min_w = cache.angles_by_type[t]
                .iter()
                .map(|ra| ra.rot_bbox.width())
                .fold(f32::INFINITY, f32::min);
            if min_w.is_finite() {
                min_w
            } else {
                pre.pieces[t].diameter as f32
            }
        })
        .fold(0.0_f32, f32::max);
    let mut k_min = ((max_min_w * 1.15) / p_real_1.max(1.0))
        .ceil()
        .max(1.0) as usize;
    while k_min > 1 && k_min * pre.pieces_per_set > 110 {
        k_min -= 1;
    }
    let mut out = vec![k_min];
    if (k_min + 1) * pre.pieces_per_set <= 90 && (k_min + 1) < pre.n_ub_eff {
        out.push(k_min + 1);
    }
    if pre.pieces_per_set <= 18
        && (k_min + 2) * pre.pieces_per_set <= 60
        && (k_min + 2) < pre.n_ub_eff
    {
        out.push(k_min + 2);
    }
    out
}

fn optimize_one_periodic_tile(
    pre: &PreprocessedProblem,
    base_items: &[Arc<Item>],
    k_sets: usize,
    cache: &PieceOrientCache,
    policy: RotationPolicy,
    seed: u64,
    deadline: Instant,
) -> Result<Option<PeriodicTile>> {
    let cde_cfg = default_cde_config();
    let k_inst = pre.build_jagua_instance_from_items(
        base_items,
        k_sets,
        (pre.l_target_case_a() * 0.6).max(1200.0),
        cde_cfg,
    )?;
    let ord = if seed.is_multiple_of(2) {
        OrderStrategy::ConvexHullAreaDesc
    } else {
        OrderStrategy::Jittered(seed)
    };
    let Some((init_sol, _init_w)) = construct_blf_layout(
        pre,
        &k_inst,
        cache,
        ord,
        VerticalBias::Alternating,
        BlfObjective::MinXMax,
        None,
        Some(deadline),
    )?
    else {
        return Ok(None);
    };

    let actual_x_max = init_sol
        .layout_snapshot()
        .placed_items()
        .values()
        .map(|pi| pi.shape().bbox().x_max)
        .fold(0.0_f32, f32::max);

    let max_min_dim = cache.min_dim_by_type.iter().copied().fold(0.0_f32, f32::max);
    let w_jagua = pre.w_jagua_case_a();
    let p_min_bound = ((k_sets as f32) * (pre.a_set_eff as f32) / w_jagua).max(max_min_dim + 4.0);

    let mut cur_p = (actual_x_max + 1.0).max(max_min_dim + 4.0);
    let mut best_poses: Vec<(usize, DTransformation)> = init_sol
        .layout_snapshot()
        .placed_items()
        .values()
        .map(|pi| {
            let dt = pi.d_transf();
            (
                pi.item().idx(),
                DTransformation::new(
                    dt.rotation(),
                    (dt.translation().0.rem_euclid(cur_p), dt.translation().1),
                ),
            )
        })
        .collect();

    if best_poses.is_empty() {
        return Ok(None);
    }

    let mut best_p = cur_p;
    let mut rng = FastRng::seed_from_u64(seed);
    let mut step_override: Option<f32> = None;

    while Instant::now() < deadline && cur_p > p_min_bound * 1.005 {
        let dens = ((k_sets as f32) * (pre.a_set as f32)) / (cur_p * w_jagua);
        let base_step = if dens < 0.78 {
            0.020_f32
        } else if dens < 0.84 {
            0.008_f32
        } else {
            0.003_f32
        };
        let step = step_override.unwrap_or(base_step);
        let next_p = (cur_p * (1.0 - step)).max(p_min_bound);
        if next_p >= cur_p - 0.05 {
            break;
        }

        // Toroidal Seam-Cut shrink: cut a random seam in [0, cur_p) and compress the half-ring by delta.
        let seam = rng.range_f32(0.0, cur_p);
        let delta = cur_p - next_p;
        let shifted_poses: Vec<(usize, DTransformation)> = best_poses
            .iter()
            .map(|&(t, dt)| {
                let u = (dt.translation().0 - seam).rem_euclid(cur_p);
                let u_new = if u > 0.5 * cur_p { u - delta } else { u };
                let rel_x_new = (u_new + seam).rem_euclid(next_p);
                (
                    t,
                    DTransformation::new(dt.rotation(), (rel_x_new, dt.translation().1)),
                )
            })
            .collect();

        let (mut prob, mut state) = PeriodicState::build_problem_and_state(
            pre,
            base_items,
            k_sets,
            next_p,
            &shifted_poses,
        )?;
        let (sep_poses, loss) =
            separate_periodic(&mut prob, &mut state, cache, policy, 120, 3, &mut rng, deadline);

        if loss == 0.0 {
            best_poses = sep_poses;
            best_p = next_p;
            cur_p = next_p;
            step_override = None;
        } else {
            // Persistent infeasible pool + up to 8 disruptions at next_p before halving step down to 0.0010.
            let mut infeas_pool: Vec<(Vec<(usize, DTransformation)>, f32)> = vec![(sep_poses, loss)];
            let mut recovered = false;
            for _ in 0..8 {
                if Instant::now() >= deadline {
                    break;
                }
                let sample = (rng.normal_approx().abs() * 0.43).min(0.999);
                let idx = (sample * (infeas_pool.len() as f32)) as usize;
                let seed_poses = infeas_pool[idx].0.clone();
                restore_periodic_poses(&mut prob, &mut state, &seed_poses);
                state.reset_weights();
                disrupt_periodic(&mut prob, &mut state, cache, policy, &mut rng);
                let (sd, ld) = separate_periodic(
                    &mut prob, &mut state, cache, policy, 120, 2, &mut rng, deadline,
                );
                if ld == 0.0 {
                    best_poses = sd;
                    best_p = next_p;
                    cur_p = next_p;
                    step_override = None;
                    recovered = true;
                    break;
                } else {
                    let pos = infeas_pool
                        .binary_search_by(|(_, l)| l.total_cmp(&ld))
                        .unwrap_or_else(|e| e);
                    infeas_pool.insert(pos, (sd, ld));
                    if infeas_pool.len() > 12 {
                        infeas_pool.truncate(12);
                    }
                }
            }
            if !recovered {
                if step > 0.0010 {
                    step_override = Some((step * 0.5).max(0.0010));
                } else {
                    break;
                }
            }
        }
    }

    Ok(Some(PeriodicTile {
        k_sets,
        period: best_p,
        period_per_set: best_p / (k_sets as f32),
        policy,
        items: best_poses,
    }))
}

fn select_best_phase_placements(
    pre: &PreprocessedProblem,
    instance: &SPInstance,
    tile: &PeriodicTile,
    cap_per_type: Option<&[usize]>,
) -> Vec<(usize, DTransformation)> {
    let l_target = pre.l_target_case_a();
    let w_jagua = pre.w_jagua_case_a();
    let n_types = pre.pieces.len();
    let p = tile.period;
    let t_max = ((l_target + p) / p).ceil() as i32 + 1;

    let mut best_area = -1.0_f32;
    let mut best_cnt = 0usize;
    let mut best_list: Vec<(usize, DTransformation)> = Vec::new();

    for ph_idx in 0..64 {
        let phi = (ph_idx as f32) * p / 64.0;
        let mut counts = vec![0usize; n_types];
        let mut cur_list: Vec<(usize, DTransformation)> = Vec::new();
        let mut cur_area = 0.0_f32;
        let mut min_x_edge = f32::INFINITY;

        let mut cands: Vec<(f32, f32, usize, DTransformation)> = Vec::new();
        for t in -1..=t_max {
            let base_x = phi + (t as f32) * p;
            for &(type_idx, dt) in &tile.items {
                let tx = base_x + dt.translation().0;
                let ty = dt.translation().1;
                let rot_bbox =
                    rotated_bbox_fast(instance.item(type_idx).shape_cd().as_ref(), dt.rotation());
                let x_lo = tx + rot_bbox.x_min;
                let x_hi = tx + rot_bbox.x_max;
                if x_lo >= EPS_IN
                    && x_hi <= l_target - EPS_IN
                    && ty + rot_bbox.y_min >= EPS_IN
                    && ty + rot_bbox.y_max <= w_jagua - EPS_IN
                {
                    cands.push((tx, x_lo, type_idx, DTransformation::new(dt.rotation(), (tx, ty))));
                }
            }
        }
        cands.sort_by(|a, b| a.0.total_cmp(&b.0));

        for (_, x_lo, type_idx, dt) in cands {
            if let Some(caps) = cap_per_type
                && counts[type_idx] >= caps[type_idx]
            {
                continue;
            }
            counts[type_idx] += 1;
            cur_area += instance.item(type_idx).area();
            min_x_edge = min_x_edge.min(x_lo);
            cur_list.push((type_idx, dt));
        }

        if cur_area > best_area || (cur_area == best_area && cur_list.len() > best_cnt) {
            // Left-align the periodic block flush to x = EPS_IN to open space on the right.
            if min_x_edge.is_finite() && min_x_edge > EPS_IN + 0.01 {
                let shift_x = min_x_edge - EPS_IN;
                for (_, dt) in &mut cur_list {
                    let (tx, ty) = dt.translation();
                    *dt = DTransformation::new(dt.rotation(), (tx - shift_x, ty));
                }
            }
            best_area = cur_area;
            best_cnt = cur_list.len();
            best_list = cur_list;
        }
    }

    best_list
}

/// Builds a collision-free periodic tile warm-start pool (and checks for immediate n promotion).
pub fn build_periodic_tiles(
    pre: &PreprocessedProblem,
    base_items: &[Arc<Item>],
    step90_cache: &PieceOrientCache,
    axis4_cache: &PieceOrientCache,
    axis8_cache: Option<&PieceOrientCache>,
    best_n_so_far: usize,
    budget: Duration,
    threads: usize,
    seed: u64,
) -> Result<PeriodicWarmStartResult> {
    let k_cands = choose_tile_k_candidates(pre, step90_cache);
    if k_cands.is_empty() || budget < Duration::from_millis(200) {
        return Ok(PeriodicWarmStartResult {
            tiles: Vec::new(),
            promoted_sol: None,
        });
    }

    let deadline = Instant::now() + budget;
    let has_concave = pre.pieces.iter().any(|p| p.solidity < 0.96);
    let n_jobs = threads.clamp(1, 4);

    let mut tasks: Vec<(usize, RotationPolicy, u64)> = Vec::with_capacity(n_jobs);
    for j in 0..n_jobs {
        let k = k_cands[j % k_cands.len()];
        let pol = if j == n_jobs - 1 && has_concave && axis8_cache.is_some() && n_jobs >= 3 {
            RotationPolicy::Continuous3D
        } else if (j == n_jobs - 2 && n_jobs >= 4) || (j == n_jobs - 1 && n_jobs >= 2) {
            RotationPolicy::Axis4
        } else {
            RotationPolicy::Step90
        };
        let t_seed = seed.wrapping_add(((j + 1) as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
        tasks.push((k, pol, t_seed));
    }

    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(n_jobs)
        .build()?;
    let raw_tiles: Vec<Result<Option<PeriodicTile>>> = pool.install(|| {
        tasks
            .par_iter()
            .map(|&(k, pol, t_seed)| {
                let cache = match pol {
                    RotationPolicy::Step90 => step90_cache,
                    RotationPolicy::Axis8 | RotationPolicy::Continuous3D => {
                        axis8_cache.unwrap_or(step90_cache)
                    }
                    _ => axis4_cache,
                };
                optimize_one_periodic_tile(pre, base_items, k, cache, pol, t_seed, deadline)
            })
            .collect()
    });

    let mut tiles: Vec<PeriodicTile> = Vec::new();
    for res in raw_tiles {
        if let Some(t) = res? {
            tiles.push(t);
        }
    }
    tiles.sort_by(|a, b| a.period_per_set.total_cmp(&b.period_per_set));

    if trace_enabled() {
        let w_jagua = pre.w_jagua_case_a();
        for (i, t) in tiles.iter().enumerate() {
            let t_util = (t.k_sets as f64) * pre.a_set / ((t.period as f64) * (w_jagua as f64)) * 100.0;
            eprintln!(
                "[PERIODIC] tile#{i}: k={} pol={:?} p={:.1} p/set={:.1} tile_util={t_util:.2}%",
                t.k_sets, t.policy, t.period, t.period_per_set
            );
        }
    }

    // Check if unrolling (+ optional BLF backfill) yields complete sets > best_n_so_far inside L_target.
    let mut promoted_sol: Option<(usize, SolutionOutput, CheckReport)> = None;
    let cde_cfg = default_cde_config();
    let l_target = pre.l_target_case_a();

    for tile in &tiles {
        let probe_inst = pre.build_jagua_instance_from_items(
            base_items,
            pre.n_ub_eff,
            l_target,
            cde_cfg,
        )?;
        let placed = select_best_phase_placements(pre, &probe_inst, tile, None);
        let mut counts = vec![0usize; pre.pieces.len()];
        for &(t_idx, _) in &placed {
            counts[t_idx] += 1;
        }
        let n_complete = pre
            .pieces
            .iter()
            .enumerate()
            .map(|(i, p)| counts[i] / p.quantity)
            .min()
            .unwrap_or(0)
            .min(pre.n_ub_eff);

        let cur_best_n = promoted_sol
            .as_ref()
            .map_or(best_n_so_far, |(n, _, _)| *n);
        if n_complete > cur_best_n {
            let exact_inst = pre.build_jagua_instance_from_items(
                base_items,
                n_complete,
                l_target,
                cde_cfg,
            )?;
            let mut prob = SPProblem::new(exact_inst)?;
            let mut rem_need: Vec<usize> = pre
                .pieces
                .iter()
                .map(|p| p.quantity * n_complete)
                .collect();
            let mut scratch = (0..pre.pieces.len())
                .map(|i| prob.instance().item(i).shape_cd().as_ref().clone())
                .collect::<Vec<_>>();
            let mut ok_all = true;
            for &(t_idx, dt) in &placed {
                if rem_need[t_idx] == 0 {
                    continue;
                }
                let base_shape = prob.instance().item(t_idx).shape_cd();
                scratch[t_idx].transform_from(base_shape.as_ref(), &dt.compose());
                if prob
                    .layout()
                    .cde()
                    .detect_poly_collision(&scratch[t_idx], &NoFilter)
                {
                    ok_all = false;
                    break;
                }
                prob.place_item(SPPlacement {
                    item_idx: t_idx,
                    d_transf: dt,
                });
                rem_need[t_idx] -= 1;
            }
            if ok_all
                && rem_need.iter().all(|&r| r == 0)
                && let Some((out, rep)) = export_and_verify_case_a(pre, &prob.save(), n_complete)?
            {
                promoted_sol = Some((n_complete, out, rep));
            }
        }
    }

    // Backfill direct promotion check on top tiles for n_try = cur_best_n + 1..=n_ub_eff.
    let promo_deadline = deadline + Duration::from_millis(if pre.n_ub_eff <= 14 { 450 } else { 900 });
    for tile in tiles.iter().take(4) {
        if should_abort(Some(promo_deadline)) {
            break;
        }
        let cache = match tile.policy {
            RotationPolicy::Step90 => step90_cache,
            RotationPolicy::Axis8 | RotationPolicy::Continuous3D => {
                axis8_cache.unwrap_or(step90_cache)
            }
            _ => axis4_cache,
        };
        let eff_policy = tile.policy;
        loop {
            if should_abort(Some(promo_deadline)) {
                break;
            }
            let cur_best_n = promoted_sol.as_ref().map_or(best_n_so_far, |(n, _, _)| *n);
            let n_try = cur_best_n + 1;
            if n_try > pre.n_ub_eff || tile.period_per_set * (n_try as f32) > l_target * 1.06 {
                break;
            }
            let try_inst = pre.build_jagua_instance_from_items(
                base_items,
                n_try,
                (l_target * 1.4).max(2000.0),
                cde_cfg,
            )?;
            if let Some((ws_sol, ws_w)) = build_warm_start_from_tile(
                pre,
                &try_inst,
                tile,
                n_try,
                cache,
                eff_policy,
                OrderStrategy::ConvexHullAreaDesc,
                VerticalBias::BottomLeft,
                Some(promo_deadline),
            )? && ws_w <= l_target
                && let Some((out, rep)) = export_and_verify_case_a(pre, &ws_sol, n_try)?
            {
                if trace_enabled() {
                    eprintln!("[PERIODIC] backfill DIRECT PROMO n={n_try} w={ws_w:.1}");
                }
                promoted_sol = Some((n_try, out, rep));
            } else {
                break;
            }
        }
    }

    Ok(PeriodicWarmStartResult {
        tiles,
        promoted_sol,
    })
}

/// Unrolls `tile` on `[0, L_target]` for `n_try` sets and backfills leftover pieces via BLF.
pub fn build_warm_start_from_tile(
    pre: &PreprocessedProblem,
    instance: &SPInstance,
    tile: &PeriodicTile,
    n_try: usize,
    cache: &PieceOrientCache,
    policy: RotationPolicy,
    order: OrderStrategy,
    v_bias: VerticalBias,
    deadline: Option<Instant>,
) -> Result<Option<(SPSolution, f32)>> {
    let l_target = pre.l_target_case_a();
    let caps: Vec<usize> = pre.pieces.iter().map(|p| p.quantity * n_try).collect();
    let placed = select_best_phase_placements(pre, instance, tile, Some(&caps));

    let mut prob_inst = instance.clone();
    prob_inst.base_strip.set_width((l_target * 1.4).max(2000.0));
    let mut prob = SPProblem::new(prob_inst)?;

    let mut scratch: Vec<SPolygon> = (0..pre.pieces.len())
        .map(|i| prob.instance().item(i).shape_cd().as_ref().clone())
        .collect();

    for (t_idx, raw_dt) in placed {
        if prob.item_demand_qtys()[t_idx] == 0 {
            continue;
        }
        let th = cache.closest_allowed_angle(t_idx, raw_dt.rotation(), policy);
        let dt = DTransformation::new(th, raw_dt.translation());
        let base_shape = prob.instance().item(t_idx).shape_cd();
        scratch[t_idx].transform_from(base_shape.as_ref(), &dt.compose());
        if !prob
            .layout()
            .cde()
            .detect_poly_collision(&scratch[t_idx], &NoFilter)
        {
            prob.place_item(SPPlacement {
                item_idx: t_idx,
                d_transf: dt,
            });
        }
    }

    construct_blf_remaining(
        pre,
        &mut prob,
        cache,
        order,
        v_bias,
        BlfObjective::MinXMax,
        deadline,
    )
}
