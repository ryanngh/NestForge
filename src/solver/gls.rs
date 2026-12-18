//! Step 3: Custom GLS Overlap Elimination v2
//! Features C1-smooth hyperbolic pole proxy, smooth container overlap penalty,
//! decoupled GLS weights (preserved across strike rollbacks), 2-stage adaptive
//! axis-switching Coordinate Descent, split-position shrinking, infeasible pool
//! rollback, exact rigid-POI large-pair swap disruption, and cooperative multi-thread sweeps.

use std::f32::consts::PI;
use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::Result;
use jagua_rs::collision_detection::CDEngine;
use jagua_rs::collision_detection::hazards::collector::BasicHazardCollector;
use jagua_rs::collision_detection::hazards::{BasicHazardEntity, HazKey};
use jagua_rs::entities::{Layout, PItemKey};
use jagua_rs::geometry::DTransformation;
use jagua_rs::geometry::geo_traits::{CollidesWith, DistanceTo, TransformableFrom};
use jagua_rs::geometry::primitives::{Rect, SPolygon};
use jagua_rs::probs::spp::entities::{SPInstance, SPPlacement, SPProblem, SPSolution};
use rayon::prelude::*;

use crate::checker::CheckReport;
use crate::model::SolutionOutput;
use crate::preprocess::PreprocessedProblem;
use crate::solver::constructive::{
    PieceOrientCache, RotationPolicy, export_and_verify_case_a, rotated_bbox_fast,
    ruin_recreate_near_target, translation_bounds,
};
use crate::solver::relax::{RelaxMode, relax_problem_in_place};
use crate::solver::rng::{FastRng, FxBuildHasher, FxHashMap};

const TWO_PI: f32 = 2.0 * PI;
const GLS_WEIGHT_MIN_INC: f32 = 1.2;
const GLS_WEIGHT_MAX_INC: f32 = 2.0;
const GLS_WEIGHT_DECAY: f32 = 0.95;
const GLS_WEIGHT_MAX: f32 = 1e10;
const GLS_DENSE_LIMIT: usize = 600;
const REF_L_TARGET: f32 = 6001.0;

#[inline]
fn sheet_l_scale(l_target: f32) -> f32 {
    (l_target / REF_L_TARGET).clamp(0.25, 4.0)
}

#[inline]
fn sparse_pair_key(i: usize, j: usize) -> u64 {
    let (lo, hi) = if i <= j { (i, j) } else { (j, i) };
    ((lo as u64) << 32) | (hi as u64)
}

#[inline]
pub(crate) fn trace_enabled() -> bool {
    static TRACE: OnceLock<bool> = OnceLock::new();
    *TRACE.get_or_init(|| std::env::var_os("NESTFORGE_TRACE").is_some())
}

pub struct GlobalLevelProgress {
    start: Instant,
    l_target: f32,
    init_w: f32,
    level_budget_ms: u64,
    enable_bailout: bool,
    total_pieces: AtomicU32,
    best_w_bits: AtomicU32,
    imprv_anchor_w_bits: AtomicU32,
    last_imprv_ms: AtomicU64,
    min_loss_bits: AtomicU32,
    loss_anchor_bits: AtomicU32,
    last_loss_imprv_ms: AtomicU64,
    completed_seps_near_best: AtomicU32,
    refined_seps_near_best: AtomicU32,
    bail_flag: AtomicBool,
    best_sol: Mutex<Option<(f32, SPSolution)>>,
    history: Mutex<Vec<(u64, f32)>>,
}

impl GlobalLevelProgress {
    pub fn new(l_target: f32, init_w: f32, level_budget_ms: u64, enable_bailout: bool) -> Self {
        let safe_w = if init_w.is_finite() {
            init_w
        } else {
            l_target * 2.0
        };
        Self {
            start: Instant::now(),
            l_target,
            init_w: safe_w,
            level_budget_ms,
            enable_bailout,
            total_pieces: AtomicU32::new(0),
            best_w_bits: AtomicU32::new(safe_w.to_bits()),
            imprv_anchor_w_bits: AtomicU32::new(safe_w.to_bits()),
            last_imprv_ms: AtomicU64::new(0),
            min_loss_bits: AtomicU32::new(f32::INFINITY.to_bits()),
            loss_anchor_bits: AtomicU32::new(f32::INFINITY.to_bits()),
            last_loss_imprv_ms: AtomicU64::new(0),
            completed_seps_near_best: AtomicU32::new(0),
            refined_seps_near_best: AtomicU32::new(0),
            bail_flag: AtomicBool::new(false),
            best_sol: Mutex::new(None),
            history: Mutex::new(vec![(0, safe_w)]),
        }
    }

    pub fn with_total_pieces(self, total_pieces: usize) -> Self {
        self.total_pieces
            .store(total_pieces.min(u32::MAX as usize) as u32, Ordering::Release);
        self
    }

    #[inline]
    pub(crate) fn register_piece_count(&self, n_pieces: usize) {
        self.total_pieces
            .fetch_max(n_pieces.min(u32::MAX as usize) as u32, Ordering::AcqRel);
    }

    #[inline]
    pub fn best_w(&self) -> f32 {
        f32::from_bits(self.best_w_bits.load(Ordering::Acquire))
    }

    #[inline]
    pub fn completed_seps(&self) -> u32 {
        self.completed_seps_near_best.load(Ordering::Acquire)
    }

    pub fn report_sep_done(&self, w_attempt: f32) {
        if !w_attempt.is_finite() {
            return;
        }
        let best_w = f32::from_bits(self.best_w_bits.load(Ordering::Acquire));
        if w_attempt <= best_w + 1.0 {
            self.completed_seps_near_best.fetch_add(1, Ordering::AcqRel);
        }
    }

    pub(crate) fn report_refined_sep_done(&self, w_attempt: f32) {
        if !w_attempt.is_finite() {
            return;
        }
        let best_w = f32::from_bits(self.best_w_bits.load(Ordering::Acquire));
        if w_attempt <= best_w + 1.0 {
            self.refined_seps_near_best.fetch_add(1, Ordering::AcqRel);
        }
    }

    pub fn report_solution(&self, w: f32, sol: &SPSolution) {
        self.report_width(w);
        if !w.is_finite() {
            return;
        }
        let mut guard = self.best_sol.lock().unwrap_or_else(|p| p.into_inner());
        if guard.as_ref().is_none_or(|(bw, _)| w < *bw - 0.05) {
            *guard = Some((w, sol.clone()));
        }
    }

    pub fn global_best_solution(&self) -> Option<(f32, SPSolution)> {
        let guard = self.best_sol.lock().unwrap_or_else(|p| p.into_inner());
        guard.clone()
    }

    pub(crate) fn refresh_loss_timestamp_if_valid(&self, w_attempt: f32) {
        if !w_attempt.is_finite() {
            return;
        }
        let best_w = f32::from_bits(self.best_w_bits.load(Ordering::Acquire));
        let rem_gap = (best_w - self.l_target).max(0.0);
        let l_scale = sheet_l_scale(self.l_target);
        let min_step_for_loss = (0.12 * rem_gap)
            .clamp(0.45 * l_scale, 3.5 * l_scale)
            .min(rem_gap);
        if w_attempt <= best_w - min_step_for_loss + 1e-3 {
            self.last_loss_imprv_ms
                .fetch_max(self.start.elapsed().as_millis() as u64, Ordering::AcqRel);
        }
    }

    pub fn report_infeas_loss(&self, w_attempt: f32, loss: f32) -> bool {
        if !(loss > 0.0 && loss.is_finite() && w_attempt.is_finite()) {
            return false;
        }
        let best_w = f32::from_bits(self.best_w_bits.load(Ordering::Acquire));
        let rem_gap = (best_w - self.l_target).max(0.0);
        let l_scale = sheet_l_scale(self.l_target);
        let min_step_for_loss = (0.12 * rem_gap)
            .clamp(0.45 * l_scale, 3.5 * l_scale)
            .min(rem_gap);
        if w_attempt > best_w - min_step_for_loss + 1e-3 {
            return false;
        }
        let mut advanced_anchor = false;
        let mut cur_bits = self.min_loss_bits.load(Ordering::Acquire);
        loop {
            let prev_loss = f32::from_bits(cur_bits);
            if loss >= prev_loss {
                break;
            }
            match self.min_loss_bits.compare_exchange_weak(
                cur_bits,
                loss.to_bits(),
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    let mut anc_bits = self.loss_anchor_bits.load(Ordering::Acquire);
                    loop {
                        let anchor_loss = f32::from_bits(anc_bits);
                        if anchor_loss.is_finite() && loss > anchor_loss * 0.85 {
                            break;
                        }
                        match self.loss_anchor_bits.compare_exchange_weak(
                            anc_bits,
                            loss.to_bits(),
                            Ordering::AcqRel,
                            Ordering::Acquire,
                        ) {
                            Ok(_) => {
                                self.last_loss_imprv_ms.fetch_max(
                                    self.start.elapsed().as_millis() as u64,
                                    Ordering::AcqRel,
                                );
                                advanced_anchor = true;
                                break;
                            }
                            Err(actual) => anc_bits = actual,
                        }
                    }
                    break;
                }
                Err(actual) => cur_bits = actual,
            }
        }
        advanced_anchor
    }

    pub fn report_width(&self, w: f32) {
        if !w.is_finite() {
            return;
        }
        let mut cur_bits = self.best_w_bits.load(Ordering::Acquire);
        loop {
            let prev_w = f32::from_bits(cur_bits);
            if w >= prev_w {
                break;
            }
            match self.best_w_bits.compare_exchange_weak(
                cur_bits,
                w.to_bits(),
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    let now_ms = self.start.elapsed().as_millis() as u64;
                    let l_scale = sheet_l_scale(self.l_target);
                    let base_min = (0.00035 * self.l_target).max(2.0 * l_scale);
                    let mut anc_bits = self.imprv_anchor_w_bits.load(Ordering::Acquire);
                    loop {
                        let anchor_w = f32::from_bits(anc_bits);
                        let rem_anchor = (anchor_w - self.l_target).max(0.0);
                        let eff_min_imprv = base_min.min((0.25 * rem_anchor).max(0.20 * l_scale));
                        if !(prev_w >= self.l_target * 1.8
                            || w <= anchor_w - eff_min_imprv
                            || w <= self.l_target)
                        {
                            break;
                        }
                        if w >= anchor_w {
                            break;
                        }
                        match self.imprv_anchor_w_bits.compare_exchange_weak(
                            anc_bits,
                            w.to_bits(),
                            Ordering::AcqRel,
                            Ordering::Acquire,
                        ) {
                            Ok(_) => {
                                self.last_imprv_ms.fetch_max(now_ms, Ordering::AcqRel);
                                self.min_loss_bits
                                    .store(f32::INFINITY.to_bits(), Ordering::Release);
                                self.loss_anchor_bits
                                    .store(f32::INFINITY.to_bits(), Ordering::Release);
                                self.completed_seps_near_best.store(0, Ordering::Release);
                                self.refined_seps_near_best.store(0, Ordering::Release);
                                self.last_loss_imprv_ms.fetch_max(now_ms, Ordering::AcqRel);
                                break;
                            }
                            Err(actual) => anc_bits = actual,
                        }
                    }
                    let hist_min =
                        base_min.min((0.25 * (w - self.l_target).max(0.0)).max(0.20 * l_scale));
                    let mut hist = self.history.lock().unwrap_or_else(|p| p.into_inner());
                    if prev_w >= self.l_target * 1.8 && hist.len() == 1 {
                        hist[0] = (now_ms, w);
                    } else if hist
                        .last()
                        .is_none_or(|&(lt, lw)| now_ms >= lt + 1000 || w <= lw - hist_min)
                    {
                        hist.push((now_ms, w));
                    }
                    break;
                }
                Err(actual) => cur_bits = actual,
            }
        }
    }

    #[inline]
    pub fn last_imprv_ms(&self) -> u64 {
        self.last_imprv_ms.load(Ordering::Acquire)
    }

    #[inline]
    pub fn last_loss_imprv_ms(&self) -> u64 {
        self.last_loss_imprv_ms.load(Ordering::Acquire)
    }

    #[inline]
    pub fn is_bailed(&self) -> bool {
        self.bail_flag.load(Ordering::Acquire)
    }

    fn recent_velocity(&self, elapsed_ms: u64, best_w: f32, window_ms: u64) -> f32 {
        let hist = self.history.lock().unwrap_or_else(|p| p.into_inner());
        let cutoff_ms = elapsed_ms.saturating_sub(window_ms);
        let &(t0, w0) = hist
            .iter()
            .rev()
            .find(|&&(t, _)| t <= cutoff_ms)
            .or_else(|| hist.first())
            .unwrap_or(&(0, self.init_w));
        let dt_s = ((elapsed_ms.saturating_sub(t0)) as f32 / 1000.0).max(3.0);
        ((w0 - best_w).max(0.0)) / dt_s
    }

    pub fn should_stop(&self, solved_flag: &AtomicBool) -> bool {
        if solved_flag.load(Ordering::Acquire) || self.is_bailed() {
            return true;
        }
        if !self.enable_bailout {
            return false;
        }
        let elapsed_ms = self.start.elapsed().as_millis() as u64;
        if elapsed_ms < 2_400 {
            return false;
        }
        let last_ms = self.last_imprv_ms.load(Ordering::Acquire);
        let stall_ms = elapsed_ms.saturating_sub(last_ms);
        if stall_ms < 2_000 {
            return false;
        }
        let last_l_ms = self.last_loss_imprv_ms.load(Ordering::Acquire).max(last_ms);
        let loss_stall_ms = elapsed_ms.saturating_sub(last_l_ms);
        let best_w = f32::from_bits(self.best_w_bits.load(Ordering::Acquire));
        let ratio = best_w / self.l_target;
        let rem_gap = (best_w - self.l_target).max(0.0);
        let l_scale = sheet_l_scale(self.l_target);
        let rem_s = (self.level_budget_ms.saturating_sub(elapsed_ms)) as f32 / 1000.0;
        let n_pcs = self.total_pieces.load(Ordering::Acquire) as u64;
        let completed_seps = self.completed_seps_near_best.load(Ordering::Acquire);
        let refined_seps = self.refined_seps_near_best.load(Ordering::Acquire);
        let extra_large_ms = n_pcs.saturating_sub(300).saturating_mul(16).min(14_000);

        // V6 Shape-Agnostic Online Trajectory Early-Stopper (BAIL-TRAJ + First-SEP Guard):
        // Uses ONLY dimensionless compression trajectory + piece-scaled first-SEP protection.
        // Every zone splits strictly on `last_ms == 0` so first-SEP protection cannot fall through.
        let mut vel_dbg = -1.0_f32;
        let bail_zone: Option<&'static str> = if ratio > 1.095 {
            if last_ms == 0 {
                if elapsed_ms >= 2_400 && (loss_stall_ms >= 2_000 || elapsed_ms >= 5_000) {
                    Some("Z0-HOPELESS")
                } else {
                    None
                }
            } else if elapsed_ms >= 4_800 && stall_ms >= 3_400 && loss_stall_ms >= 2_600 {
                Some("Z1-STALL")
            } else if elapsed_ms >= 6_500 && (loss_stall_ms >= 2_600 || stall_ms >= 6_500) {
                let v = self.recent_velocity(elapsed_ms, best_w, 5_000);
                vel_dbg = v;
                if v < 10.0 * l_scale {
                    Some("Z1-VEL")
                } else {
                    None
                }
            } else {
                None
            }
        } else if ratio > 1.075 {
            if last_ms == 0 {
                let z1_first_sep_cap = (4_800 + 8 * n_pcs).min(9_500);
                let z1_hard_e = 9_000 + (extra_large_ms / 2);
                if elapsed_ms >= 3_400
                    && (completed_seps > 0 || elapsed_ms >= z1_first_sep_cap)
                    && (loss_stall_ms >= 2_600 || elapsed_ms >= z1_hard_e)
                {
                    Some("Z1-FLAT")
                } else {
                    None
                }
            } else if elapsed_ms >= 5_200 && stall_ms >= 3_800 && loss_stall_ms >= 3_000 {
                Some("Z1-STALL")
            } else if elapsed_ms >= 7_200 && (loss_stall_ms >= 3_000 || stall_ms >= 7_200) {
                let v = self.recent_velocity(elapsed_ms, best_w, 5_000);
                vel_dbg = v;
                if v < 10.0 * l_scale {
                    Some("Z1-VEL")
                } else {
                    None
                }
            } else {
                None
            }
        } else if ratio > 1.036 {
            if last_ms == 0 {
                let z2_first_sep_cap = (7_000 + 12 * n_pcs).min(14_000);
                let z2_hard_e = 16_000 + extra_large_ms;
                if elapsed_ms >= 5_000
                    && (completed_seps > 0 || elapsed_ms >= z2_first_sep_cap)
                    && (loss_stall_ms >= 3_600 || elapsed_ms >= z2_hard_e)
                {
                    Some("Z2-FLAT")
                } else {
                    None
                }
            } else if elapsed_ms >= 8_200 && stall_ms >= 5_200 && loss_stall_ms >= 4_000 {
                Some("Z2-STALL")
            } else if elapsed_ms >= 10_500
                && stall_ms >= 3_800
                && (loss_stall_ms >= 3_500 || stall_ms >= 9_000)
            {
                let v = self.recent_velocity(elapsed_ms, best_w, 7_000);
                vel_dbg = v;
                if v < 5.0 * l_scale && rem_gap > (2.5 * v * rem_s.min(9.0)) {
                    Some("Z2-VEL")
                } else {
                    None
                }
            } else {
                None
            }
        } else if ratio > 1.008 {
            if last_ms == 0 {
                let (min_e, min_l, base_hard_e) = if rem_gap > 90.0 * l_scale {
                    (6_500, 4_500, 13_000)
                } else {
                    (8_500, 5_500, 14_500)
                };
                let z3_first_sep_cap = (12_000 + 22 * n_pcs).min(30_000);
                let hard_e = base_hard_e + extra_large_ms;
                let sep_ready = (completed_seps >= 2 && refined_seps >= 2)
                    || elapsed_ms >= z3_first_sep_cap;
                if sep_ready
                    && elapsed_ms >= min_e
                    && (loss_stall_ms >= min_l
                        || (elapsed_ms >= hard_e && loss_stall_ms >= 2_500)
                        || elapsed_ms >= hard_e + 6_000)
                {
                    Some("Z3-FLAT")
                } else {
                    None
                }
            } else {
                let z3_refined_cap = (16_000 + 18 * n_pcs).min(28_000);
                let refined_ready = refined_seps >= 2 || stall_ms >= z3_refined_cap;
                let overall_v =
                    ((self.init_w - best_w).max(0.0)) / ((elapsed_ms as f32 / 1000.0).max(1.0));
                let high_jam_min_s = if overall_v >= 3.0 * l_scale {
                    10_500
                } else {
                    9_000
                };
                if !refined_ready {
                    None
                } else if rem_gap > 110.0 * l_scale
                    && elapsed_ms >= 11_500
                    && stall_ms >= high_jam_min_s
                    && (loss_stall_ms >= 6_500
                        || (loss_stall_ms >= 3_500 && stall_ms >= 15_000)
                        || stall_ms >= 20_000)
                    && self.recent_velocity(elapsed_ms, best_w, 8_000) < 1.2 * l_scale
                {
                    vel_dbg = self.recent_velocity(elapsed_ms, best_w, 8_000);
                    Some("Z3-HIGH-JAM")
                } else if elapsed_ms >= 28_000
                    && stall_ms >= 10_500
                    && (loss_stall_ms >= 7_000
                        || (loss_stall_ms >= 3_500 && stall_ms >= 16_000)
                        || stall_ms >= 22_000)
                    && overall_v < 2.0 * l_scale
                {
                    let v16 = self.recent_velocity(elapsed_ms, best_w, 16_000);
                    vel_dbg = v16;
                    if v16 < 0.75 * l_scale
                        && rem_gap > (2.6 * v16.max(0.20 * l_scale) * rem_s.min(24.0))
                    {
                        Some("Z3-ETA")
                    } else if stall_ms >= 12_000
                        && self.recent_velocity(elapsed_ms, best_w, 8_000) < 1.2 * l_scale
                    {
                        vel_dbg = self.recent_velocity(elapsed_ms, best_w, 8_000);
                        Some("Z3-JAM")
                    } else {
                        None
                    }
                } else if elapsed_ms >= 18_000
                    && stall_ms >= 12_000
                    && (loss_stall_ms >= 8_500 || (overall_v < 2.5 * l_scale && stall_ms >= 17_000))
                {
                    let v8 = self.recent_velocity(elapsed_ms, best_w, 8_000);
                    vel_dbg = v8;
                    if v8 < 1.2 * l_scale {
                        Some("Z3-JAM")
                    } else {
                        None
                    }
                } else {
                    None
                }
            }
        } else if ratio > 1.000 {
            let (min_e, min_s, min_l, base_hard_s, max_v) = if rem_gap <= 21.0 * l_scale {
                (58_000, 28_000, 18_000, 38_000, 0.25_f32 * l_scale)
            } else if rem_gap <= 30.0 * l_scale {
                (35_000, 16_500, 11_000, 22_000, 0.35_f32 * l_scale)
            } else {
                (22_000, 13_500, 9_500, 19_500, 0.45_f32 * l_scale)
            };
            let hard_s = base_hard_s + extra_large_ms;
            let z4_first_sep_cap = (14_000 + 22 * n_pcs).min(30_000);
            let first_sep_ok = if last_ms == 0 {
                (completed_seps >= 2 && refined_seps >= 2) || elapsed_ms >= z4_first_sep_cap
            } else {
                refined_seps >= 2 || stall_ms >= 20_000
            };
            if first_sep_ok
                && elapsed_ms >= min_e
                && stall_ms >= min_s
                && (loss_stall_ms >= min_l || stall_ms >= hard_s)
            {
                let v = self.recent_velocity(elapsed_ms, best_w, 10_000);
                vel_dbg = v;
                if v < max_v {
                    Some("Z4-RAZOR")
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };

        if let Some(kind) = bail_zone {
            if !self.bail_flag.swap(true, Ordering::AcqRel) && trace_enabled() {
                eprintln!(
                    "[BAIL-{kind}] elapsed={:.1}s stall={:.1}s lstall={:.1}s best_w={best_w:.1} gap={rem_gap:.1} vel={vel_dbg:.2} seps={completed_seps}/{refined_seps}",
                    elapsed_ms as f64 / 1000.0,
                    stall_ms as f64 / 1000.0,
                    loss_stall_ms as f64 / 1000.0,
                );
            }
            return true;
        }
        false
    }
}

#[derive(Clone, Default)]
pub struct PoleSoA {
    pub x: Vec<f32>,
    pub y: Vec<f32>,
    pub r: Vec<f32>,
    pub len: usize,
    pub ch_sqrt: f32,
    pub diam: f32,
}

impl PoleSoA {
    #[inline]
    pub fn from_raw(mut x: Vec<f32>, mut y: Vec<f32>, mut r: Vec<f32>, ch_sqrt: f32, diam: f32) -> Self {
        let len = x.len().min(y.len()).min(r.len());
        x.truncate(len);
        y.truncate(len);
        r.truncate(len);
        let padded = (len + 3) & !3;
        x.resize(padded, 0.0);
        y.resize(padded, 0.0);
        r.resize(padded, 0.0);
        Self {
            x,
            y,
            r,
            len,
            ch_sqrt,
            diam,
        }
    }

    #[inline]
    pub fn load_from_poly(&mut self, poly: &SPolygon) {
        let poles = &poly.surrogate().poles;
        self.len = poles.len();
        let padded = (self.len + 3) & !3;
        self.x.clear();
        self.y.clear();
        self.r.clear();
        self.x.reserve(padded);
        self.y.reserve(padded);
        self.r.reserve(padded);
        for p in poles {
            self.x.push(p.center.0);
            self.y.push(p.center.1);
            self.r.push(p.radius);
        }
        self.x.resize(padded, 0.0);
        self.y.resize(padded, 0.0);
        self.r.resize(padded, 0.0);
        self.ch_sqrt = poly.surrogate().convex_hull_area.sqrt();
        self.diam = poly.diameter();
    }
}

/// Portable scalar reference for bounded C1-smooth hyperbolic pole overlap proxy in SoA layout.
#[inline]
pub fn pair_overlap_penalty_bounded_scalar(
    a: &PoleSoA,
    b: &PoleSoA,
    max_pair_loss: f32,
) -> Option<f32> {
    if max_pair_loss <= 0.0 {
        return None;
    }
    let shape_pen = (a.ch_sqrt * b.ch_sqrt).sqrt();
    let eps = a.diam.max(b.diam) * 0.01;
    let eps2 = eps * eps;
    let two_eps = 2.0 * eps;

    let max_raw = if max_pair_loss.is_finite() {
        let q = max_pair_loss / shape_pen;
        let raw_lim = (q * q - eps2) / PI;
        if raw_lim <= 0.0 {
            return None;
        }
        raw_lim
    } else {
        f32::INFINITY
    };

    let b_len = b.len.min(b.x.len()).min(b.y.len()).min(b.r.len());
    let a_len = a.len.min(a.x.len()).min(a.y.len()).min(a.r.len());
    let mut raw = 0.0_f32;
    for i in 0..a_len {
        let ax = a.x[i];
        let ay = a.y[i];
        let ra = a.r[i];

        for j in 0..b_len {
            let dx = ax - b.x[j];
            let dy = ay - b.y[j];
            let rb = b.r[j];
            let pd = (ra + rb) - (dx * dx + dy * dy).sqrt();
            let pd_smooth = if pd >= eps {
                pd
            } else {
                eps2 / (-pd + two_eps)
            };
            raw += pd_smooth * ra.min(rb);
        }

        if raw > max_raw {
            return None;
        }
    }

    let overlap_proxy = (PI * raw + eps2).max(eps2);
    Some(overlap_proxy.sqrt() * shape_pen)
}

/// Bounded C1-smooth hyperbolic pole overlap proxy in padded-to-4 SoA layout with 4-wide hardware SIMD.
#[inline]
pub fn pair_overlap_penalty_bounded(
    a: &PoleSoA,
    b: &PoleSoA,
    max_pair_loss: f32,
) -> Option<f32> {
    if max_pair_loss <= 0.0 {
        return None;
    }
    let shape_pen = (a.ch_sqrt * b.ch_sqrt).sqrt();
    let eps = a.diam.max(b.diam) * 0.01;
    let eps2 = eps * eps;
    let two_eps = 2.0 * eps;

    let max_raw = if max_pair_loss.is_finite() {
        let q = max_pair_loss / shape_pen;
        let raw_lim = (q * q - eps2) / PI;
        if raw_lim <= 0.0 {
            return None;
        }
        raw_lim
    } else {
        f32::INFINITY
    };

    let a_len = a.len.min(a.x.len()).min(a.y.len()).min(a.r.len());
    let b_cap = b.x.len().min(b.y.len()).min(b.r.len());
    if a_len == 0 || b.len == 0 || b_cap == 0 {
        let overlap_proxy = eps2;
        return Some(overlap_proxy.sqrt() * shape_pen);
    }

    #[cfg(target_arch = "aarch64")]
    {
        use core::arch::aarch64::*;
        let b_vec_len = b_cap & !3;
        let b_rem_end = b.len.min(b_cap);
        let mut raw = 0.0_f32;
        // SAFETY: NEON is mandatory on aarch64; `j + 4 <= b_vec_len <= b.{x,y,r}.len()`.
        unsafe {
            let eps_v = vdupq_n_f32(eps);
            let eps2_v = vdupq_n_f32(eps2);
            let two_eps_v = vdupq_n_f32(two_eps);
            let bx_ptr = b.x.as_ptr();
            let by_ptr = b.y.as_ptr();
            let br_ptr = b.r.as_ptr();

            for i in 0..a_len {
                let ax = *a.x.get_unchecked(i);
                let ay = *a.y.get_unchecked(i);
                let ra = *a.r.get_unchecked(i);
                let ax_v = vdupq_n_f32(ax);
                let ay_v = vdupq_n_f32(ay);
                let ra_v = vdupq_n_f32(ra);
                let mut acc_v = vdupq_n_f32(0.0);

                let mut j = 0usize;
                while j < b_vec_len {
                    let bx_v = vld1q_f32(bx_ptr.add(j));
                    let by_v = vld1q_f32(by_ptr.add(j));
                    let rb_v = vld1q_f32(br_ptr.add(j));
                    let dx = vsubq_f32(ax_v, bx_v);
                    let dy = vsubq_f32(ay_v, by_v);
                    let d2 = vaddq_f32(vmulq_f32(dx, dx), vmulq_f32(dy, dy));
                    let dist = vsqrtq_f32(d2);
                    let pd = vsubq_f32(vaddq_f32(ra_v, rb_v), dist);
                    let hyp = vdivq_f32(eps2_v, vsubq_f32(two_eps_v, pd));
                    let pd_smooth = vbslq_f32(vcgeq_f32(pd, eps_v), pd, hyp);
                    let min_r = vminq_f32(ra_v, rb_v);
                    acc_v = vaddq_f32(acc_v, vmulq_f32(pd_smooth, min_r));
                    j += 4;
                }
                raw += vaddvq_f32(acc_v);

                while j < b_rem_end {
                    let dx = ax - *bx_ptr.add(j);
                    let dy = ay - *by_ptr.add(j);
                    let rb = *br_ptr.add(j);
                    let pd = (ra + rb) - (dx * dx + dy * dy).sqrt();
                    let pd_smooth = if pd >= eps {
                        pd
                    } else {
                        eps2 / (-pd + two_eps)
                    };
                    raw += pd_smooth * ra.min(rb);
                    j += 1;
                }

                if raw > max_raw {
                    return None;
                }
            }
        }
        let overlap_proxy = (PI * raw + eps2).max(eps2);
        return Some(overlap_proxy.sqrt() * shape_pen);
    }

    #[cfg(target_arch = "x86_64")]
    {
        use core::arch::x86_64::*;
        let b_vec_len = b_cap & !3;
        let b_rem_end = b.len.min(b_cap);
        let mut raw = 0.0_f32;
        // SAFETY: SSE2 is mandatory on x86_64; `j + 4 <= b_vec_len <= b.{x,y,r}.len()`.
        unsafe {
            let eps_v = _mm_set1_ps(eps);
            let eps2_v = _mm_set1_ps(eps2);
            let two_eps_v = _mm_set1_ps(two_eps);
            let bx_ptr = b.x.as_ptr();
            let by_ptr = b.y.as_ptr();
            let br_ptr = b.r.as_ptr();

            for i in 0..a_len {
                let ax = *a.x.get_unchecked(i);
                let ay = *a.y.get_unchecked(i);
                let ra = *a.r.get_unchecked(i);
                let ax_v = _mm_set1_ps(ax);
                let ay_v = _mm_set1_ps(ay);
                let ra_v = _mm_set1_ps(ra);
                let mut acc_v = _mm_setzero_ps();

                let mut j = 0usize;
                while j < b_vec_len {
                    let bx_v = _mm_loadu_ps(bx_ptr.add(j));
                    let by_v = _mm_loadu_ps(by_ptr.add(j));
                    let rb_v = _mm_loadu_ps(br_ptr.add(j));
                    let dx = _mm_sub_ps(ax_v, bx_v);
                    let dy = _mm_sub_ps(ay_v, by_v);
                    let d2 = _mm_add_ps(_mm_mul_ps(dx, dx), _mm_mul_ps(dy, dy));
                    let dist = _mm_sqrt_ps(d2);
                    let pd = _mm_sub_ps(_mm_add_ps(ra_v, rb_v), dist);
                    let hyp = _mm_div_ps(eps2_v, _mm_sub_ps(two_eps_v, pd));
                    let mask = _mm_cmpge_ps(pd, eps_v);
                    let pd_smooth = _mm_or_ps(_mm_and_ps(mask, pd), _mm_andnot_ps(mask, hyp));
                    let min_r = _mm_min_ps(ra_v, rb_v);
                    acc_v = _mm_add_ps(acc_v, _mm_mul_ps(pd_smooth, min_r));
                    j += 4;
                }
                let hi = _mm_movehl_ps(acc_v, acc_v);
                let sum2 = _mm_add_ps(acc_v, hi);
                let shuf = _mm_shuffle_ps::<1>(sum2, sum2);
                raw += _mm_cvtss_f32(_mm_add_ss(sum2, shuf));

                while j < b_rem_end {
                    let dx = ax - *bx_ptr.add(j);
                    let dy = ay - *by_ptr.add(j);
                    let rb = *br_ptr.add(j);
                    let pd = (ra + rb) - (dx * dx + dy * dy).sqrt();
                    let pd_smooth = if pd >= eps {
                        pd
                    } else {
                        eps2 / (-pd + two_eps)
                    };
                    raw += pd_smooth * ra.min(rb);
                    j += 1;
                }

                if raw > max_raw {
                    return None;
                }
            }
        }
        let overlap_proxy = (PI * raw + eps2).max(eps2);
        return Some(overlap_proxy.sqrt() * shape_pen);
    }

    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    {
        pair_overlap_penalty_bounded_scalar(a, b, max_pair_loss)
    }
}

/// C1-smooth hyperbolic pole overlap proxy scaled by geometric mean of convex hull sizes.
#[inline]
pub fn pair_overlap_penalty(a: &SPolygon, b: &SPolygon) -> f32 {
    let eps = a.diameter().max(b.diameter()) * 0.01;
    let eps2 = eps * eps;
    let two_eps = 2.0 * eps;

    let poles_a = &a.surrogate().poles;
    let poles_b = &b.surrogate().poles;
    let mut raw = 0.0_f32;
    for pa in poles_a {
        let ra = pa.radius;
        for pb in poles_b {
            let rb = pb.radius;
            let dx = pa.center.0 - pb.center.0;
            let dy = pa.center.1 - pb.center.1;
            let pd = (ra + rb) - (dx * dx + dy * dy).sqrt();
            let pd_smooth = if pd >= eps {
                pd
            } else {
                eps2 / (-pd + two_eps)
            };
            raw += pd_smooth * ra.min(rb);
        }
    }

    let overlap_proxy = (PI * raw + eps2).max(eps2);
    let p1 = a.surrogate().convex_hull_area.sqrt();
    let p2 = b.surrogate().convex_hull_area.sqrt();
    overlap_proxy.sqrt() * (p1 * p2).sqrt()
}

/// Smooth exterior/container overlap penalty guiding out-of-bounds items cleanly back inside.
#[inline]
pub fn container_overlap_penalty(s: &SPolygon, c_bbox: Rect) -> f32 {
    let sb = s.bbox();
    let s_area = sb.area();
    let out_area = match Rect::intersection(sb, c_bbox) {
        Some(r) => (s_area - r.area()).max(0.0) + 1e-4 * s_area,
        None => s_area + sb.centroid().distance_to(&c_bbox.centroid()),
    };
    2.0 * out_area.max(1e-6).sqrt() * s.surrogate().convex_hull_area.sqrt()
}

#[derive(Debug, Clone)]
pub struct GlsWeights {
    pub n: usize,
    pair_w: Vec<f32>,
    pair_sparse: FxHashMap<u64, f32>,
    pub cont_w: Vec<f32>,
    elevated_pairs: Vec<(usize, usize)>,
    elevated_cont: Vec<usize>,
}

impl GlsWeights {
    pub fn new(n: usize) -> Self {
        if n <= GLS_DENSE_LIMIT {
            Self {
                n,
                pair_w: vec![1.0; n * n],
                pair_sparse: FxHashMap::with_hasher(FxBuildHasher),
                cont_w: vec![1.0; n],
                elevated_pairs: Vec::new(),
                elevated_cont: Vec::new(),
            }
        } else {
            Self::new_sparse(n)
        }
    }

    pub fn new_sparse(n: usize) -> Self {
        Self {
            n,
            pair_w: Vec::new(),
            pair_sparse: FxHashMap::with_capacity_and_hasher(n.min(2048), FxBuildHasher),
            cont_w: vec![1.0; n],
            elevated_pairs: Vec::new(),
            elevated_cont: Vec::new(),
        }
    }

    #[inline]
    pub fn is_sparse(&self) -> bool {
        self.n > 0 && self.pair_w.is_empty()
    }

    #[inline]
    pub fn pair_weight(&self, i: usize, j: usize) -> f32 {
        if !self.pair_w.is_empty() {
            self.pair_w[i * self.n + j]
        } else if self.pair_sparse.is_empty() {
            1.0
        } else {
            self.pair_sparse
                .get(&sparse_pair_key(i, j))
                .copied()
                .unwrap_or(1.0)
        }
    }

    #[inline]
    fn set_pair_w(&mut self, i: usize, j: usize, w: f32) {
        if !self.pair_w.is_empty() {
            self.pair_w[i * self.n + j] = w;
            self.pair_w[j * self.n + i] = w;
        } else if w <= 1.001 {
            self.pair_sparse.remove(&sparse_pair_key(i, j));
        } else {
            self.pair_sparse.insert(sparse_pair_key(i, j), w);
        }
    }

    pub fn reset(&mut self) {
        if !self.pair_w.is_empty() {
            for &(i, j) in &self.elevated_pairs {
                self.pair_w[i * self.n + j] = 1.0;
                self.pair_w[j * self.n + i] = 1.0;
            }
        } else {
            self.pair_sparse.clear();
        }
        self.elevated_pairs.clear();
        for &i in &self.elevated_cont {
            self.cont_w[i] = 1.0;
        }
        self.elevated_cont.clear();
    }

    pub fn update(&mut self, tracker: &CollisionTracker) {
        let mut max_loss = 0.0_f32;
        for i in 0..self.n {
            if tracker.cont_loss[i] > max_loss {
                max_loss = tracker.cont_loss[i];
            }
            for &(j, pen) in &tracker.colliders[i] {
                if i < j && pen > max_loss {
                    max_loss = pen;
                }
            }
        }
        if max_loss <= 0.0 {
            return;
        }

        let mut need_renorm = false;
        let inc_span = GLS_WEIGHT_MAX_INC - GLS_WEIGHT_MIN_INC;

        for i in 0..self.n {
            for &(j, pen) in &tracker.colliders[i] {
                if i < j {
                    let mult = GLS_WEIGHT_MIN_INC + inc_span * (pen / max_loss);
                    let w_old = self.pair_weight(i, j);
                    if w_old <= 1.0001 {
                        self.elevated_pairs.push((i, j));
                    }
                    let w_new = (w_old * mult).min(GLS_WEIGHT_MAX);
                    self.set_pair_w(i, j, w_new);
                    if w_new > 1e8 {
                        need_renorm = true;
                    }
                }
            }
            if tracker.cont_loss[i] > 0.0 {
                let mult = GLS_WEIGHT_MIN_INC + inc_span * (tracker.cont_loss[i] / max_loss);
                let w_old = self.cont_w[i];
                if w_old <= 1.0001 {
                    self.elevated_cont.push(i);
                }
                let w_new = (w_old * mult).min(GLS_WEIGHT_MAX);
                self.cont_w[i] = w_new;
                if w_new > 1e8 {
                    need_renorm = true;
                }
            }
        }

        let n = self.n;
        if !self.pair_w.is_empty() {
            let pair_w = &mut self.pair_w;
            self.elevated_pairs.retain(|&(i, j)| {
                let colliding = tracker.colliders[i].iter().any(|&(k, _)| k == j);
                if colliding {
                    true
                } else {
                    let w = pair_w[i * n + j] * GLS_WEIGHT_DECAY;
                    if w <= 1.001 {
                        pair_w[i * n + j] = 1.0;
                        pair_w[j * n + i] = 1.0;
                        false
                    } else {
                        pair_w[i * n + j] = w;
                        pair_w[j * n + i] = w;
                        true
                    }
                }
            });
        } else {
            let pair_sparse = &mut self.pair_sparse;
            self.elevated_pairs.retain(|&(i, j)| {
                let colliding = tracker.colliders[i].iter().any(|&(k, _)| k == j);
                if colliding {
                    true
                } else {
                    let key = sparse_pair_key(i, j);
                    let w = pair_sparse.get(&key).copied().unwrap_or(1.0) * GLS_WEIGHT_DECAY;
                    if w <= 1.001 {
                        pair_sparse.remove(&key);
                        false
                    } else {
                        pair_sparse.insert(key, w);
                        true
                    }
                }
            });
        }

        let cont_w = &mut self.cont_w;
        self.elevated_cont.retain(|&i| {
            if tracker.cont_loss[i] > 0.0 {
                true
            } else {
                let w = cont_w[i] * GLS_WEIGHT_DECAY;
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
            if !self.pair_w.is_empty() {
                let pair_w = &mut self.pair_w;
                self.elevated_pairs.retain(|&(i, j)| {
                    let w = 1.0 + (pair_w[i * n + j] - 1.0) * 1e-4;
                    if w <= 1.001 {
                        pair_w[i * n + j] = 1.0;
                        pair_w[j * n + i] = 1.0;
                        false
                    } else {
                        pair_w[i * n + j] = w;
                        pair_w[j * n + i] = w;
                        true
                    }
                });
            } else {
                let pair_sparse = &mut self.pair_sparse;
                self.elevated_pairs.retain(|&(i, j)| {
                    let key = sparse_pair_key(i, j);
                    let w = 1.0 + (pair_sparse.get(&key).copied().unwrap_or(1.0) - 1.0) * 1e-4;
                    if w <= 1.001 {
                        pair_sparse.remove(&key);
                        false
                    } else {
                        pair_sparse.insert(key, w);
                        true
                    }
                });
            }
            for &i in &self.elevated_cont {
                cont_w[i] = 1.0 + (cont_w[i] - 1.0) * 1e-4;
            }
        }
    }
}

#[derive(Clone, Default)]
pub struct TrackerSnapshot {
    pk_of_id: Vec<PItemKey>,
    type_of_id: Vec<usize>,
    col_offsets: Vec<usize>,
    col_data: Vec<(usize, f32)>,
    cont_loss: Vec<f32>,
    item_pair_loss: Vec<f32>,
    total_loss: f32,
    n_active_collisions: usize,
}

#[derive(Clone)]
pub struct CollisionTracker {
    pub n: usize,
    pub pk_of_id: Vec<PItemKey>,
    pub id_of_pk: FxHashMap<PItemKey, usize>,
    pub hkey_of_id: Vec<HazKey>,
    pub type_of_id: Vec<usize>,
    pub colliders: Vec<Vec<(usize, f32)>>,
    pub cont_loss: Vec<f32>,
    pub item_pair_loss: Vec<f32>,
    pub total_loss: f32,
    pub n_active_collisions: usize,
    placed_soa: Vec<PoleSoA>,
    placed_bbox: Vec<Rect>,
    scratch_soa: PoleSoA,
    pub cavity_boxes: Vec<Rect>,
    collector: BasicHazardCollector,
    scratch_polys: Vec<SPolygon>,
}

impl CollisionTracker {
    pub fn from_problem(prob: &SPProblem, n_types: usize) -> Self {
        let n = prob.n_placed_items();
        let scratch_polys: Vec<SPolygon> = (0..n_types)
            .map(|t| prob.instance().item(t).shape_cd().as_ref().clone())
            .collect();
        let zero_rect = Rect {
            x_min: 0.0,
            y_min: 0.0,
            x_max: 0.0,
            y_max: 0.0,
        };
        let mut tracker = Self {
            n,
            pk_of_id: Vec::with_capacity(n),
            id_of_pk: FxHashMap::with_capacity_and_hasher(n * 2, FxBuildHasher),
            hkey_of_id: vec![HazKey::default(); n],
            type_of_id: Vec::with_capacity(n),
            colliders: vec![Vec::new(); n],
            cont_loss: vec![0.0; n],
            item_pair_loss: vec![0.0; n],
            total_loss: 0.0,
            n_active_collisions: 0,
            placed_soa: vec![PoleSoA::default(); n],
            placed_bbox: vec![zero_rect; n],
            scratch_soa: PoleSoA::default(),
            cavity_boxes: Vec::with_capacity(24),
            collector: BasicHazardCollector::with_capacity(24),
            scratch_polys,
        };
        tracker.rebuild_from_problem(prob);
        tracker
    }

    pub fn refresh_cavity_boxes(&mut self, area_by_type: &[f32], l_cur: f32, w_jagua: f32) {
        self.cavity_boxes.clear();
        if self.n < 4 || l_cur <= 1.0 || w_jagua <= 1.0 {
            return;
        }
        const NX: usize = 30;
        const NY: usize = 8;
        const CELLS: usize = NX * NY;
        let mut occ = [0.0_f32; CELLS];
        let cell_w = l_cur / (NX as f32);
        let cell_h = w_jagua / (NY as f32);
        for id in 0..self.n {
            let bb = self.placed_bbox[id];
            if bb.x_max <= 0.0 || bb.x_min >= l_cur || bb.y_max <= 0.0 || bb.y_min >= w_jagua {
                continue;
            }
            let ix0 = ((bb.x_min / cell_w).floor() as isize).clamp(0, (NX - 1) as isize) as usize;
            let ix1 = ((bb.x_max / cell_w).floor() as isize).clamp(0, (NX - 1) as isize) as usize;
            let iy0 = ((bb.y_min / cell_h).floor() as isize).clamp(0, (NY - 1) as isize) as usize;
            let iy1 = ((bb.y_max / cell_h).floor() as isize).clamp(0, (NY - 1) as isize) as usize;
            let cnt = ((ix1 - ix0 + 1) * (iy1 - iy0 + 1)).max(1) as f32;
            let share = area_by_type[self.type_of_id[id]] / cnt;
            for iy in iy0..=iy1 {
                let row = iy * NX;
                for ix in ix0..=ix1 {
                    occ[row + ix] += share;
                }
            }
        }
        let mut order: [usize; CELLS] = std::array::from_fn(|i| i);
        order.select_nth_unstable_by(20, |&a, &b| occ[a].total_cmp(&occ[b]));
        let pad_x = 0.35 * cell_w;
        let pad_y = 0.35 * cell_h;
        for &ci in &order[..20] {
            let ix = (ci % NX) as f32;
            let iy = (ci / NX) as f32;
            self.cavity_boxes.push(Rect {
                x_min: (ix * cell_w - pad_x).max(0.0),
                x_max: ((ix + 1.0) * cell_w + pad_x).min(l_cur),
                y_min: (iy * cell_h - pad_y).max(0.0),
                y_max: ((iy + 1.0) * cell_h + pad_y).min(w_jagua),
            });
        }
    }

    #[inline]
    pub fn is_separated(&self) -> bool {
        self.n_active_collisions == 0
    }

    #[inline]
    pub fn placed_soa_of(&self, id: usize) -> &PoleSoA {
        &self.placed_soa[id]
    }

    /// Updates changed item poses in-place while preserving `id` indices (keeps `GlsWeights` aligned).
    pub fn batch_update_poses(&mut self, prob: &mut SPProblem, new_dts: &[DTransformation]) {
        debug_assert_eq!(new_dts.len(), self.n);
        for id in 0..self.n {
            let old_pk = self.pk_of_id[id];
            let cur_dt = prob.layout().placed_items()[old_pk].d_transf();
            if cur_dt != new_dts[id] {
                self.id_of_pk.remove(&old_pk);
                prob.remove_item(old_pk);
                let new_pk = prob.place_item(SPPlacement {
                    item_idx: self.type_of_id[id],
                    d_transf: new_dts[id],
                });
                self.pk_of_id[id] = new_pk;
                self.id_of_pk.insert(new_pk, id);
            }
        }

        let layout = prob.layout();
        let cde = layout.cde();
        let cbox = cde.bbox();
        for id in 0..self.n {
            let pk = self.pk_of_id[id];
            let sh = layout.placed_items()[pk].shape();
            self.placed_soa[id].load_from_poly(sh);
            self.placed_bbox[id] = sh.bbox();
        }
        self.refresh_hkeys_linear(cde);

        for list in &mut self.colliders {
            list.clear();
        }
        self.cont_loss.fill(0.0);
        self.item_pair_loss.fill(0.0);
        self.total_loss = 0.0;
        self.n_active_collisions = 0;

        for id in 0..self.n {
            let pk = self.pk_of_id[id];
            let shape = layout.placed_items()[pk].shape();
            let hkey = self.hkey_of_id[id];
            self.collector.clear();
            cde.collect_poly_collisions(shape, &hkey, &mut self.collector);
            for (_, entity) in self.collector.iter() {
                match *entity {
                    BasicHazardEntity::PlacedItem { pk: other_pk, .. } => {
                        if let Some(&j) = self.id_of_pk.get(&other_pk)
                            && id < j
                        {
                            let other_shape = layout.placed_items()[other_pk].shape();
                            let pen = pair_overlap_penalty(shape, other_shape);
                            self.colliders[id].push((j, pen));
                            self.colliders[j].push((id, pen));
                            self.item_pair_loss[id] += pen;
                            self.item_pair_loss[j] += pen;
                            self.n_active_collisions += 1;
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
        self.recompute_total_loss();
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
    fn refresh_hkeys_linear(&mut self, cde: &CDEngine) {
        self.hkey_of_id.resize(self.n, HazKey::default());
        for (hkey, haz) in cde.hazards_map() {
            if let BasicHazardEntity::PlacedItem { pk, .. } = haz.entity()
                && let Some(&id) = self.id_of_pk.get(&pk)
            {
                self.hkey_of_id[id] = hkey;
            }
        }
    }

    pub fn save_snapshot_into(&self, dst: &mut TrackerSnapshot) {
        dst.pk_of_id.clone_from(&self.pk_of_id);
        dst.type_of_id.clone_from(&self.type_of_id);
        dst.col_offsets.clear();
        dst.col_data.clear();
        dst.col_offsets.reserve(self.colliders.len() + 1);
        dst.col_offsets.push(0);
        for list in &self.colliders {
            dst.col_data.extend_from_slice(list);
            dst.col_offsets.push(dst.col_data.len());
        }
        dst.cont_loss.clone_from(&self.cont_loss);
        dst.item_pair_loss.clone_from(&self.item_pair_loss);
        dst.total_loss = self.total_loss;
        dst.n_active_collisions = self.n_active_collisions;
    }

    pub fn save_snapshot(&self) -> TrackerSnapshot {
        let mut snap = TrackerSnapshot::default();
        self.save_snapshot_into(&mut snap);
        snap
    }

    pub fn restore_snapshot_for_problem(&mut self, prob: &SPProblem, snap: &TrackerSnapshot) {
        let layout = prob.layout();
        self.id_of_pk.clear();
        for (id, &new_pk) in snap.pk_of_id.iter().enumerate() {
            self.id_of_pk.insert(new_pk, id);
            let sh = layout.placed_items()[new_pk].shape();
            self.placed_soa[id].load_from_poly(sh);
            self.placed_bbox[id] = sh.bbox();
        }

        self.pk_of_id.clone_from(&snap.pk_of_id);
        self.type_of_id.clone_from(&snap.type_of_id);
        for id in 0..self.n {
            let s = snap.col_offsets[id];
            let e = snap.col_offsets[id + 1];
            self.colliders[id].clear();
            self.colliders[id].extend_from_slice(&snap.col_data[s..e]);
        }
        self.cont_loss.clone_from(&snap.cont_loss);
        self.item_pair_loss.clone_from(&snap.item_pair_loss);
        self.n_active_collisions = snap.n_active_collisions;
        self.total_loss = if snap.n_active_collisions == 0 {
            0.0
        } else {
            snap.total_loss
        };

        self.refresh_hkeys_linear(layout.cde());
    }

    pub fn rebuild_from_problem(&mut self, prob: &SPProblem) {
        let layout = prob.layout();
        let cde = layout.cde();
        let cbox = cde.bbox();
        self.pk_of_id.clear();
        self.id_of_pk.clear();
        self.type_of_id.clear();

        for (id, (pk, pi)) in layout.placed_items().iter().enumerate() {
            self.pk_of_id.push(pk);
            self.id_of_pk.insert(pk, id);
            self.type_of_id.push(pi.item().idx());
            let sh = pi.shape();
            self.placed_soa[id].load_from_poly(sh);
            self.placed_bbox[id] = sh.bbox();
        }
        self.refresh_hkeys_linear(cde);

        for list in &mut self.colliders {
            list.clear();
        }
        self.cont_loss.fill(0.0);
        self.item_pair_loss.fill(0.0);
        self.total_loss = 0.0;
        self.n_active_collisions = 0;

        for id in 0..self.n {
            let pk = self.pk_of_id[id];
            let shape = layout.placed_items()[pk].shape();
            let hkey = self.hkey_of_id[id];
            self.collector.clear();
            cde.collect_poly_collisions(shape, &hkey, &mut self.collector);
            for (_, entity) in self.collector.iter() {
                match *entity {
                    BasicHazardEntity::PlacedItem { pk: other_pk, .. } => {
                        if let Some(&j) = self.id_of_pk.get(&other_pk)
                            && id < j
                        {
                            let other_shape = layout.placed_items()[other_pk].shape();
                            let pen = pair_overlap_penalty(shape, other_shape);
                            self.colliders[id].push((j, pen));
                            self.colliders[j].push((id, pen));
                            self.item_pair_loss[id] += pen;
                            self.item_pair_loss[j] += pen;
                            self.n_active_collisions += 1;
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
        self.recompute_total_loss();
    }

    #[inline]
    pub fn item_total_loss(&self, id: usize) -> f32 {
        if self.colliders[id].is_empty() && self.cont_loss[id] == 0.0 {
            0.0
        } else {
            self.item_pair_loss[id] + self.cont_loss[id]
        }
    }

    #[inline]
    pub fn current_weighted_loss(&self, id: usize, weights: &GlsWeights) -> f32 {
        let pair_sum: f32 = self.colliders[id]
            .iter()
            .map(|&(j, pen)| weights.pair_weight(id, j) * pen)
            .sum();
        pair_sum + weights.cont_w[id] * self.cont_loss[id]
    }

    #[inline]
    pub fn total_weighted_loss(&self, weights: &GlsWeights) -> f32 {
        let mut sum = 0.0_f32;
        for i in 0..self.n {
            sum += weights.cont_w[i] * self.cont_loss[i];
            for &(j, pen) in &self.colliders[i] {
                if i < j {
                    sum += weights.pair_weight(i, j) * pen;
                }
            }
        }
        sum
    }

    pub fn eval_candidate(
        &mut self,
        prob: &SPProblem,
        weights: &GlsWeights,
        id: usize,
        dt: DTransformation,
        cutoff: f32,
    ) -> Option<f32> {
        let layout = prob.layout();
        let cde = layout.cde();
        let cbox = cde.bbox();
        let type_idx = self.type_of_id[id];
        let base_shape = prob.instance().item(type_idx).shape_cd();

        let Self {
            id_of_pk,
            hkey_of_id,
            placed_soa,
            scratch_soa,
            collector,
            scratch_polys,
            ..
        } = self;

        let hkey_i = hkey_of_id[id];
        let transf = dt.compose();
        let scratch = &mut scratch_polys[type_idx];
        scratch.transform_from(base_shape.as_ref(), &transf);

        collector.clear();
        let mut acc = 0.0_f32;
        let mut hit_exterior = false;
        let mut scratch_loaded = false;

        let aborted_surr = cde.collect_surrogate_collisions_until(
            scratch,
            &hkey_i,
            collector,
            |entity| {
                match entity {
                    BasicHazardEntity::PlacedItem { pk, .. } => {
                        if let Some(&j) = id_of_pk.get(&pk) {
                            if !scratch_loaded {
                                scratch_soa.load_from_poly(scratch);
                                scratch_loaded = true;
                            }
                            let w = weights.pair_weight(id, j);
                            let rem = if cutoff.is_finite() {
                                (cutoff - acc) / w
                            } else {
                                f32::INFINITY
                            };
                            if let Some(p) =
                                pair_overlap_penalty_bounded(scratch_soa, &placed_soa[j], rem)
                            {
                                acc += w * p;
                            } else {
                                return true;
                            }
                        }
                    }
                    _ => {
                        if !hit_exterior {
                            hit_exterior = true;
                            acc += weights.cont_w[id] * container_overlap_penalty(scratch, cbox);
                        }
                    }
                }
                acc > cutoff
            },
        );
        if aborted_surr {
            return None;
        }

        let aborted_poly = cde.collect_poly_collisions_until(
            scratch,
            &hkey_i,
            collector,
            |entity| {
                match entity {
                    BasicHazardEntity::PlacedItem { pk, .. } => {
                        if let Some(&j) = id_of_pk.get(&pk) {
                            if !scratch_loaded {
                                scratch_soa.load_from_poly(scratch);
                                scratch_loaded = true;
                            }
                            let w = weights.pair_weight(id, j);
                            let rem = if cutoff.is_finite() {
                                (cutoff - acc) / w
                            } else {
                                f32::INFINITY
                            };
                            if let Some(p) =
                                pair_overlap_penalty_bounded(scratch_soa, &placed_soa[j], rem)
                            {
                                acc += w * p;
                            } else {
                                return true;
                            }
                        }
                    }
                    _ => {
                        if !hit_exterior {
                            hit_exterior = true;
                            acc += weights.cont_w[id] * container_overlap_penalty(scratch, cbox);
                        }
                    }
                }
                acc > cutoff
            },
        );
        if aborted_poly {
            None
        } else {
            Some(acc)
        }
    }

    pub fn apply_move(&mut self, prob: &mut SPProblem, id: usize, new_dt: DTransformation) {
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

        let old_pk = self.pk_of_id[id];
        self.id_of_pk.remove(&old_pk);
        prob.remove_item(old_pk);

        let new_pk = prob.place_item(SPPlacement {
            item_idx: self.type_of_id[id],
            d_transf: new_dt,
        });
        self.pk_of_id[id] = new_pk;
        self.id_of_pk.insert(new_pk, id);

        let layout = prob.layout();
        let cde = layout.cde();
        let cbox = cde.bbox();
        let pi = &layout.placed_items()[new_pk];
        let sh = pi.shape();
        self.placed_soa[id].load_from_poly(sh);
        self.placed_bbox[id] = sh.bbox();
        let new_hkey = cde
            .haz_key(&(new_pk, pi).into())
            .expect("newly placed item must exist in CDE");
        self.hkey_of_id[id] = new_hkey;

        self.collector.clear();
        cde.collect_poly_collisions(pi.shape(), &new_hkey, &mut self.collector);
        for (_, entity) in self.collector.iter() {
            match *entity {
                BasicHazardEntity::PlacedItem { pk: other_pk, .. } => {
                    if let Some(&j) = self.id_of_pk.get(&other_pk) {
                        let other_shape = layout.placed_items()[other_pk].shape();
                        let pen = pair_overlap_penalty(pi.shape(), other_shape);
                        self.colliders[id].push((j, pen));
                        self.colliders[j].push((id, pen));
                        self.item_pair_loss[j] = self.colliders[j]
                            .iter()
                            .map(|&(_, p)| p as f64)
                            .sum::<f64>() as f32;
                        self.n_active_collisions += 1;
                    }
                }
                _ => {
                    if self.cont_loss[id] == 0.0 {
                        let cl = container_overlap_penalty(pi.shape(), cbox);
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
}

struct BestSamples {
    samples: Vec<(DTransformation, f32)>,
    max_cap: usize,
    min_sep_sq: f32,
}

impl BestSamples {
    #[inline]
    fn new(max_cap: usize, min_sep: f32) -> Self {
        Self {
            samples: Vec::with_capacity(max_cap + 1),
            max_cap,
            min_sep_sq: min_sep * min_sep,
        }
    }

    #[inline]
    fn upper_bound(&self) -> f32 {
        if self.samples.len() < self.max_cap {
            f32::INFINITY
        } else {
            self.samples.last().map_or(f32::INFINITY, |s| s.1)
        }
    }

    #[inline]
    fn is_distinct(a: DTransformation, b: DTransformation, min_sep_sq: f32) -> bool {
        let (ax, ay) = a.translation();
        let (bx, by) = b.translation();
        let d2 = (ax - bx) * (ax - bx) + (ay - by) * (ay - by);
        if d2 > min_sep_sq {
            return true;
        }
        let ang_diff = (a.rotation() - b.rotation()).abs();
        ang_diff.min(TWO_PI - ang_diff) > 0.15
    }

    #[inline]
    fn report(&mut self, dt: DTransformation, loss: f32) {
        if self.samples.len() >= self.max_cap && loss >= self.samples.last().unwrap().1 {
            return;
        }
        // Replace existing close sample if new one is strictly better, otherwise skip if close.
        for idx in 0..self.samples.len() {
            if !Self::is_distinct(self.samples[idx].0, dt, self.min_sep_sq) {
                if loss < self.samples[idx].1 {
                    self.samples[idx] = (dt, loss);
                    self.samples.sort_by(|a, b| a.1.total_cmp(&b.1));
                }
                return;
            }
        }
        self.samples.push((dt, loss));
        self.samples.sort_by(|a, b| a.1.total_cmp(&b.1));
        if self.samples.len() > self.max_cap {
            self.samples.truncate(self.max_cap);
        }
    }
}

#[derive(Clone, Copy)]
enum CdAxis {
    Horiz,
    Vert,
    ForwardDiag,
    BackwardDiag,
    Wiggle,
}

impl CdAxis {
    #[inline]
    fn random(rng: &mut FastRng, wiggle: bool) -> Self {
        let idx = rng.range_usize(if wiggle { 5 } else { 4 });
        match idx {
            0 => Self::Horiz,
            1 => Self::Vert,
            2 => Self::ForwardDiag,
            3 => Self::BackwardDiag,
            _ => Self::Wiggle,
        }
    }
}

#[inline]
pub fn adaptive_coordinate_descent<F>(
    seed_dt: DTransformation,
    seed_loss: f32,
    t_init: f32,
    t_limit: f32,
    r_init: f32,
    r_limit: f32,
    wiggle: bool,
    rng: &mut FastRng,
    mut eval_fn: F,
) -> (DTransformation, f32)
where
    F: FnMut(DTransformation, f32) -> Option<f32>,
{
    if seed_loss == 0.0 {
        return (seed_dt, 0.0);
    }

    let mut pos = seed_dt;
    let mut cur_loss = seed_loss;
    let mut sx = t_init;
    let mut sy = t_init;
    let mut sr = r_init;
    let mut axis = CdAxis::random(rng, wiggle);
    let mut evals = 0usize;

    while !(sx < t_limit && sy < t_limit && (!wiggle || sr < r_limit)) && evals < 90 {
        let (tx, ty) = pos.translation();
        let r = pos.rotation();
        let candidates = match axis {
            CdAxis::Horiz => [
                DTransformation::new(r, (tx + sx, ty)),
                DTransformation::new(r, (tx - sx, ty)),
            ],
            CdAxis::Vert => [
                DTransformation::new(r, (tx, ty + sy)),
                DTransformation::new(r, (tx, ty - sy)),
            ],
            CdAxis::ForwardDiag => [
                DTransformation::new(r, (tx + sx, ty + sy)),
                DTransformation::new(r, (tx - sx, ty - sy)),
            ],
            CdAxis::BackwardDiag => [
                DTransformation::new(r, (tx - sx, ty + sy)),
                DTransformation::new(r, (tx + sx, ty - sy)),
            ],
            CdAxis::Wiggle => [
                DTransformation::new((r + sr).rem_euclid(TWO_PI), (tx, ty)),
                DTransformation::new((r - sr).rem_euclid(TWO_PI), (tx, ty)),
            ],
        };

        let mut best_cand: Option<(DTransformation, f32)> = None;
        for c in candidates {
            evals += 1;
            let cutoff = best_cand.map_or(cur_loss, |(_, l)| l);
            if let Some(loss) = eval_fn(c, cutoff) {
                if loss == 0.0 {
                    return (c, 0.0);
                }
                if best_cand.is_none_or(|(_, bl)| loss < bl) {
                    best_cand = Some((c, loss));
                }
            }
        }

        let strictly_better = best_cand.is_some_and(|(_, l)| l < cur_loss);
        if let Some((c_dt, c_loss)) = best_cand
            && c_loss <= cur_loss
        {
            pos = c_dt;
            cur_loss = c_loss;
        }

        let m = if strictly_better { 1.1_f32 } else { 0.5_f32 };
        match axis {
            CdAxis::Horiz => sx *= m,
            CdAxis::Vert => sy *= m,
            CdAxis::ForwardDiag | CdAxis::BackwardDiag => {
                let ms = m.sqrt();
                sx *= ms;
                sy *= ms;
            }
            CdAxis::Wiggle => sr *= m,
        }

        if !strictly_better {
            axis = CdAxis::random(rng, wiggle);
        }
    }

    (pos, cur_loss)
}

pub(crate) fn search_best_move_for_item(
    prob: &SPProblem,
    tracker: &mut CollisionTracker,
    weights: &GlsWeights,
    cache: &PieceOrientCache,
    policy: RotationPolicy,
    id: usize,
    l_cur: f32,
    w_jagua: f32,
    rng: &mut FastRng,
) -> Option<DTransformation> {
    let type_idx = tracker.type_of_id[id];
    let angs = &cache.angles_by_type[type_idx];
    if angs.is_empty() {
        return None;
    }
    let min_dim = cache.min_dim_by_type[type_idx];
    let is_circle = cache.is_circle[type_idx];
    let base_shape = prob.instance().item(type_idx).shape_cd();

    let pk = tracker.pk_of_id[id];
    let cur_pi = &prob.layout().placed_items()[pk];
    let cur_dt = cur_pi.d_transf();
    let cur_bbox = cur_pi.shape().bbox();
    let cur_w_loss = tracker.current_weighted_loss(id, weights);
    if cur_w_loss <= 0.0 {
        return None;
    }

    let allow_cont_rot = policy == RotationPolicy::Continuous3D && !is_circle;
    let mut best_samples = BestSamples::new(3, 0.05 * min_dim);
    best_samples.report(cur_dt, cur_w_loss);

    // Expanded local sampling window around current item position.
    let pad_x = cur_bbox.width() * 0.5;
    let pad_y = cur_bbox.height() * 0.5;
    let (cur_tx, cur_ty) = cur_dt.translation();
    let (focus_x_min, focus_x_max) = (cur_tx - pad_x, cur_tx + pad_x);
    let (focus_y_min, focus_y_max) = (cur_ty - pad_y, cur_ty + pad_y);

    // 1. Focussed sampling (25 samples).
    let cur_theta = cur_dt.rotation();
    let cur_flip_theta = (cur_theta + PI).rem_euclid(TWO_PI);
    let cur_oblique = !is_circle && (cur_theta % std::f32::consts::FRAC_PI_2).min(std::f32::consts::FRAC_PI_2 - (cur_theta % std::f32::consts::FRAC_PI_2)) > 0.05;
    for _ in 0..25 {
        let (theta, rot_bbox) = if allow_cont_rot {
            let p = rng.next_f32();
            if p < 0.35 {
                let th = if rng.next_f32() < 0.75 { cur_theta } else { cur_flip_theta };
                (th, rotated_bbox_fast(base_shape.as_ref(), th))
            } else if p < 0.70 {
                let th = (cur_theta + rng.normal_approx() * 0.10).rem_euclid(TWO_PI);
                (th, rotated_bbox_fast(base_shape.as_ref(), th))
            } else if p < 0.90 {
                let ra = angs[rng.range_usize(angs.len())];
                (ra.theta, ra.rot_bbox)
            } else {
                let th = rng.range_f32(0.0, TWO_PI);
                (th, rotated_bbox_fast(base_shape.as_ref(), th))
            }
        } else if cur_oblique && rng.next_f32() < 0.45 {
            let th = if rng.next_f32() < 0.75 { cur_theta } else { cur_flip_theta };
            (th, rotated_bbox_fast(base_shape.as_ref(), th))
        } else {
            let ra = angs[rng.range_usize(angs.len())];
            (ra.theta, ra.rot_bbox)
        };
        let Some((tx_min, tx_max, ty_min, ty_max)) =
            translation_bounds(rot_bbox, l_cur, w_jagua)
        else {
            continue;
        };
        let lo_x = focus_x_min.max(tx_min).min(tx_max);
        let hi_x = focus_x_max.min(tx_max).max(lo_x);
        let lo_y = focus_y_min.max(ty_min).min(ty_max);
        let hi_y = focus_y_max.min(ty_max).max(lo_y);
        let dt = DTransformation::new(theta, (rng.range_f32(lo_x, hi_x), rng.range_f32(lo_y, hi_y)));
        if let Some(loss) =
            tracker.eval_candidate(prob, weights, id, dt, best_samples.upper_bound())
        {
            if loss == 0.0 {
                return Some(dt);
            }
            best_samples.report(dt, loss);
        }
    }

    // 2. Container-wide sampling: 24 uniform + 26 Cavity-Guided samples targeting low-density voids.
    let n_cav_boxes = tracker.cavity_boxes.len();
    for s_idx in 0..50 {
        let (theta, rot_bbox) = if allow_cont_rot {
            let p = rng.next_f32();
            if p < 0.35 {
                let th = if rng.next_f32() < 0.5 { cur_theta } else { cur_flip_theta };
                (th, rotated_bbox_fast(base_shape.as_ref(), th))
            } else if p < 0.70 {
                let ra = angs[rng.range_usize(angs.len())];
                (ra.theta, ra.rot_bbox)
            } else if p < 0.85 {
                let th = (cur_theta + rng.normal_approx() * 0.12).rem_euclid(TWO_PI);
                (th, rotated_bbox_fast(base_shape.as_ref(), th))
            } else {
                let th = rng.range_f32(0.0, TWO_PI);
                (th, rotated_bbox_fast(base_shape.as_ref(), th))
            }
        } else if cur_oblique && rng.next_f32() < 0.35 {
            let th = if rng.next_f32() < 0.5 { cur_theta } else { cur_flip_theta };
            (th, rotated_bbox_fast(base_shape.as_ref(), th))
        } else {
            let ra = angs[rng.range_usize(angs.len())];
            (ra.theta, ra.rot_bbox)
        };
        let Some((tx_min, tx_max, ty_min, ty_max)) =
            translation_bounds(rot_bbox, l_cur, w_jagua)
        else {
            continue;
        };
        let (sx, sy) = if s_idx >= 24 && n_cav_boxes > 0 {
            let cb = tracker.cavity_boxes[rng.range_usize(n_cav_boxes)];
            let c_cx_lo = cb.x_min - 0.5 * (rot_bbox.x_min + rot_bbox.x_max);
            let c_cx_hi = cb.x_max - 0.5 * (rot_bbox.x_min + rot_bbox.x_max);
            let c_cy_lo = cb.y_min - 0.5 * (rot_bbox.y_min + rot_bbox.y_max);
            let c_cy_hi = cb.y_max - 0.5 * (rot_bbox.y_min + rot_bbox.y_max);
            let lo_x = c_cx_lo.max(tx_min);
            let hi_x = c_cx_hi.min(tx_max);
            let lo_y = c_cy_lo.max(ty_min);
            let hi_y = c_cy_hi.min(ty_max);
            if lo_x <= hi_x && lo_y <= hi_y {
                (rng.range_f32(lo_x, hi_x), rng.range_f32(lo_y, hi_y))
            } else {
                (rng.range_f32(tx_min, tx_max), rng.range_f32(ty_min, ty_max))
            }
        } else {
            (rng.range_f32(tx_min, tx_max), rng.range_f32(ty_min, ty_max))
        };
        let dt = DTransformation::new(theta, (sx, sy));
        if let Some(loss) =
            tracker.eval_candidate(prob, weights, id, dt, best_samples.upper_bound())
        {
            if loss == 0.0 {
                return Some(dt);
            }
            best_samples.report(dt, loss);
        }
    }

    // 3. Stage 1 Pre-Refine Coordinate Descent on top-3 distinct samples.
    let seeds = best_samples.samples.clone();
    let t1_init = (0.25 * min_dim).max(2.0);
    let t1_limit = (0.02 * min_dim).max(0.3);
    let r1_init = 5.0_f32.to_radians();
    let r1_limit = 1.0_f32.to_radians();

    for (s_dt, s_loss) in seeds {
        let (d_dt, d_loss) = adaptive_coordinate_descent(
            s_dt,
            s_loss,
            t1_init,
            t1_limit,
            r1_init,
            r1_limit,
            allow_cont_rot,
            rng,
            |cand_dt, cutoff| tracker.eval_candidate(prob, weights, id, cand_dt, cutoff),
        );
        if d_loss == 0.0 {
            return Some(d_dt);
        }
        best_samples.report(d_dt, d_loss);
    }

    // 4. Stage 2 Fine-Refine Coordinate Descent on the single best sample.
    let &(best_dt, best_loss) = best_samples.samples.first()?;
    let t2_init = (0.01 * min_dim).max(0.25);
    let t2_limit = (0.001 * min_dim).clamp(0.03, 0.25);
    let r2_init = 0.5_f32.to_radians();
    let r2_limit = 0.05_f32.to_radians();

    let (mut final_dt, mut final_loss) = adaptive_coordinate_descent(
        best_dt,
        best_loss,
        t2_init,
        t2_limit,
        r2_init,
        r2_limit,
        allow_cont_rot,
        rng,
        |cand_dt, cutoff| tracker.eval_candidate(prob, weights, id, cand_dt, cutoff),
    );
    if final_loss == 0.0 {
        return Some(final_dt);
    }

    // For discrete policies, probe alternate allowed angles at the refined position.
    if !allow_cont_rot && !is_circle {
        let (ftx, fty) = final_dt.translation();
        let ftheta = final_dt.rotation();
        for ra in angs {
            if (ra.theta - ftheta).abs() < 1e-3 {
                continue;
            }
            if let Some((tx_min, tx_max, ty_min, ty_max)) =
                translation_bounds(ra.rot_bbox, l_cur, w_jagua)
            {
                let dt = DTransformation::new(
                    ra.theta,
                    (ftx.clamp(tx_min, tx_max), fty.clamp(ty_min, ty_max)),
                );
                if let Some(loss) = tracker.eval_candidate(prob, weights, id, dt, final_loss) {
                    final_dt = dt;
                    final_loss = loss;
                    if final_loss == 0.0 {
                        return Some(final_dt);
                    }
                }
            }
        }
    }

    if final_loss == 0.0
        || (final_loss <= cur_w_loss && final_dt != cur_dt)
    {
        Some(final_dt)
    } else {
        None
    }
}

/// Collects items whose Point of Inaccessibility (POI) lies inside `pk_c`'s shape.
fn practically_contained_items(layout: &Layout, pk_c: PItemKey) -> Vec<PItemKey> {
    let pi_c = &layout.placed_items()[pk_c];
    let mut collector = BasicHazardCollector::with_capacity(16);
    let c_hkey = layout
        .cde()
        .haz_key(&(pk_c, pi_c).into())
        .expect("placed item must exist in CDE");
    layout
        .cde()
        .collect_poly_collisions(pi_c.shape(), &c_hkey, &mut collector);

    collector
        .iter()
        .filter_map(|(_, he)| match *he {
            BasicHazardEntity::PlacedItem { pk, .. } => Some(pk),
            _ => None,
        })
        .filter(|&pk| pk != pk_c && pi_c.shape().collides_with(&layout.placed_items()[pk].shape().poi().center))
        .collect()
}

/// Exact large-pair swap disruption with rigid-frame relocation of practically contained items.
pub fn disrupt_large_swap_rigid(
    prob: &mut SPProblem,
    tracker: &mut CollisionTracker,
    cache: &PieceOrientCache,
    policy: RotationPolicy,
    rng: &mut FastRng,
) {
    let n = tracker.n;
    if n < 2 {
        return;
    }

    let total_ch_area: f32 = prob
        .instance()
        .items
        .iter()
        .map(|(item, qty)| item.shape_cd().surrogate().convex_hull_area * (*qty as f32))
        .sum();
    let cutoff_area = total_ch_area * 0.75;

    let mut types_desc: Vec<usize> = (0..prob.instance().items.len()).collect();
    types_desc.sort_by(|&a, &b| cache.hull_area_by_type[b].total_cmp(&cache.hull_area_by_type[a]));

    let mut cum_area = 0.0_f32;
    let mut ch_cutoff = 0.0_f32;
    for t in types_desc {
        let qty = prob.instance().item_qty(t);
        cum_area += cache.hull_area_by_type[t] * (qty as f32);
        if cum_area > cutoff_area {
            ch_cutoff = cache.hull_area_by_type[t];
            break;
        }
    }

    let large_ids: Vec<usize> = (0..n)
        .filter(|&id| cache.hull_area_by_type[tracker.type_of_id[id]] >= ch_cutoff)
        .collect();
    let pool_a = if large_ids.is_empty() {
        (0..n).collect::<Vec<_>>()
    } else {
        large_ids
    };

    let id1 = pool_a[rng.range_usize(pool_a.len())];
    let t1 = tracker.type_of_id[id1];
    let a1 = cache.area_by_type[t1];
    let d1 = cache.diam_by_type[t1];

    let diff_large: Vec<usize> = pool_a
        .iter()
        .copied()
        .filter(|&id| {
            if id == id1 {
                return false;
            }
            let t2 = tracker.type_of_id[id];
            (cache.area_by_type[t2] - a1).abs() > 0.01 * a1
                && (cache.diam_by_type[t2] - d1).abs() > 0.01 * d1
        })
        .collect();
    let id2 = if !diff_large.is_empty() {
        diff_large[rng.range_usize(diff_large.len())]
    } else {
        let mut alt = rng.range_usize(n - 1);
        if alt >= id1 {
            alt += 1;
        }
        alt
    };

    let pk1_old = tracker.pk_of_id[id1];
    let pk2_old = tracker.pk_of_id[id2];
    let dt1_old = prob.layout().placed_items()[pk1_old].d_transf();
    let dt2_old = prob.layout().placed_items()[pk2_old].d_transf();

    let t2 = tracker.type_of_id[id2];
    let th1_new = cache.closest_allowed_angle(t1, dt2_old.rotation(), policy);
    let th2_new = cache.closest_allowed_angle(t2, dt1_old.rotation(), policy);

    let dt1_new = DTransformation::new(th1_new, dt2_old.translation());
    let dt2_new = DTransformation::new(th2_new, dt1_old.translation());

    tracker.apply_move(prob, id1, dt1_new);
    tracker.apply_move(prob, id2, dt2_new);

    let pk1_new = tracker.pk_of_id[id1];
    let pk2_new = tracker.pk_of_id[id2];

    let conv1 = dt1_new.compose().inverse().transform(&dt1_old.compose());
    let conv2 = dt2_new.compose().inverse().transform(&dt2_old.compose());

    let contained1: Vec<usize> = practically_contained_items(prob.layout(), pk1_new)
        .into_iter()
        .filter(|&pk| pk != pk2_new)
        .filter_map(|pk| tracker.id_of_pk.get(&pk).copied())
        .collect();

    let contained2: Vec<usize> = practically_contained_items(prob.layout(), pk2_new)
        .into_iter()
        .filter(|&pk| pk != pk1_new)
        .filter_map(|pk| tracker.id_of_pk.get(&pk).copied())
        .collect();

    for cid in contained1 {
        let cpk = tracker.pk_of_id[cid];
        let c_type = tracker.type_of_id[cid];
        let new_dt = prob.layout().placed_items()[cpk]
            .d_transf()
            .compose()
            .transform(&conv1)
            .decompose();
        let snapped = DTransformation::new(
            cache.closest_allowed_angle(c_type, new_dt.rotation(), policy),
            new_dt.translation(),
        );
        tracker.apply_move(prob, cid, snapped);
    }

    for cid in contained2 {
        let cpk = tracker.pk_of_id[cid];
        let c_type = tracker.type_of_id[cid];
        let new_dt = prob.layout().placed_items()[cpk]
            .d_transf()
            .compose()
            .transform(&conv2)
            .decompose();
        let snapped = DTransformation::new(
            cache.closest_allowed_angle(c_type, new_dt.rotation(), policy),
            new_dt.translation(),
        );
        tracker.apply_move(prob, cid, snapped);
    }
}

/// Targeted Collision-Chain Kick: selects up to `max_kicks` highest weighted-overlap items
/// and relocates each to the best of 24 cavity/local-jitter poses evaluated via `eval_candidate`.
#[allow(clippy::too_many_arguments)]
pub fn kick_hot_colliders_into_cavity(
    prob: &mut SPProblem,
    tracker: &mut CollisionTracker,
    weights: &GlsWeights,
    cache: &PieceOrientCache,
    policy: RotationPolicy,
    strip_w: f32,
    strip_h: f32,
    max_kicks: usize,
    rng: &mut FastRng,
) {
    if max_kicks == 0 || tracker.n < 2 {
        return;
    }
    tracker.refresh_cavity_boxes(&cache.area_by_type, strip_w, strip_h);
    let mut scored: Vec<(usize, f32)> = (0..tracker.n)
        .filter_map(|id| {
            if tracker.cont_loss[id] <= 0.0 && tracker.colliders[id].is_empty() {
                return None;
            }
            let mut w_score = weights.cont_w[id] * tracker.cont_loss[id];
            for &(j, pen) in &tracker.colliders[id] {
                w_score += weights.pair_weight(id, j) * pen;
            }
            if w_score > 0.0 && w_score.is_finite() {
                Some((id, w_score))
            } else {
                None
            }
        })
        .collect();
    if scored.is_empty() {
        return;
    }
    scored.sort_by(|a, b| b.1.total_cmp(&a.1));

    // When kicking >= 3 items, pair the hottest collider with its worst colliding neighbor
    // (collision-chain breakout) before filling remaining slots by weighted overlap.
    let mut targets: Vec<usize> = Vec::with_capacity(max_kicks.min(scored.len()));
    let hot0 = scored[0].0;
    targets.push(hot0);
    if max_kicks >= 3 {
        if let Some(&(partner, _)) = tracker.colliders[hot0].iter().max_by(|a, b| {
            let wa = weights.pair_weight(hot0, a.0) * a.1;
            let wb = weights.pair_weight(hot0, b.0) * b.1;
            wa.total_cmp(&wb)
        }) && partner != hot0
        {
            targets.push(partner);
        }
    }
    for &(id, _) in &scored {
        if targets.len() >= max_kicks {
            break;
        }
        if !targets.contains(&id) {
            targets.push(id);
        }
    }

    let allow_cont_base = policy == RotationPolicy::Continuous3D;
    for id in targets {
        let type_idx = tracker.type_of_id[id];
        let angs = &cache.angles_by_type[type_idx];
        if angs.is_empty() {
            continue;
        }
        let is_circle = cache.is_circle[type_idx];
        let allow_cont_rot = allow_cont_base && !is_circle;
        let base_shape = prob.instance().item(type_idx).shape_cd();
        let pk = tracker.pk_of_id[id];
        let cur_dt = prob.layout().placed_items()[pk].d_transf();
        let (cur_tx, cur_ty) = cur_dt.translation();
        let cur_theta = cur_dt.rotation();
        let loc_rad = (cache.diam_by_type[type_idx] * 0.45).clamp(45.0, 140.0);

        let n_cav = tracker.cavity_boxes.len();
        let mut best_cand: Option<(DTransformation, f32)> = None;
        for s_idx in 0..24 {
            let (theta, rot_bbox) = if allow_cont_rot {
                let p = rng.next_f32();
                if p < 0.30 {
                    let th = (cur_theta + rng.normal_approx() * 0.16).rem_euclid(TWO_PI);
                    (th, rotated_bbox_fast(base_shape.as_ref(), th))
                } else if p < 0.50 {
                    let th = (cur_theta + PI + rng.normal_approx() * 0.22).rem_euclid(TWO_PI);
                    (th, rotated_bbox_fast(base_shape.as_ref(), th))
                } else if p < 0.65 {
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
            let Some((tx_min, tx_max, ty_min, ty_max)) =
                translation_bounds(rot_bbox, strip_w, strip_h)
            else {
                continue;
            };
            let (sx, sy) = if s_idx < 18 && n_cav > 0 {
                let cb = tracker.cavity_boxes[rng.range_usize(n_cav)];
                let c_cx_lo = cb.x_min - 0.5 * (rot_bbox.x_min + rot_bbox.x_max);
                let c_cx_hi = cb.x_max - 0.5 * (rot_bbox.x_min + rot_bbox.x_max);
                let c_cy_lo = cb.y_min - 0.5 * (rot_bbox.y_min + rot_bbox.y_max);
                let c_cy_hi = cb.y_max - 0.5 * (rot_bbox.y_min + rot_bbox.y_max);
                let lo_x = c_cx_lo.max(tx_min);
                let hi_x = c_cx_hi.min(tx_max);
                let lo_y = c_cy_lo.max(ty_min);
                let hi_y = c_cy_hi.min(ty_max);
                if lo_x <= hi_x && lo_y <= hi_y {
                    (rng.range_f32(lo_x, hi_x), rng.range_f32(lo_y, hi_y))
                } else {
                    (rng.range_f32(tx_min, tx_max), rng.range_f32(ty_min, ty_max))
                }
            } else {
                let lo_x = (cur_tx - loc_rad).max(tx_min).min(tx_max);
                let hi_x = (cur_tx + loc_rad).min(tx_max).max(lo_x);
                let lo_y = (cur_ty - loc_rad).max(ty_min).min(ty_max);
                let hi_y = (cur_ty + loc_rad).min(ty_max).max(lo_y);
                (rng.range_f32(lo_x, hi_x), rng.range_f32(lo_y, hi_y))
            };
            let dt = DTransformation::new(theta, (sx, sy));
            let cutoff = best_cand.map_or(f32::INFINITY, |(_, l)| l);
            if let Some(loss) = tracker.eval_candidate(prob, weights, id, dt, cutoff) {
                if best_cand.is_none_or(|(_, bl)| loss < bl) {
                    best_cand = Some((dt, loss));
                }
                if loss == 0.0 {
                    break;
                }
            }
        }
        if let Some((dt, _)) = best_cand {
            tracker.apply_move(prob, id, dt);
        }
    }
}

/// Shrinks strip width at `split_pos`: items with `bbox.centroid().0 > split_pos` shift left by `delta`.
/// Leaves items left of `split_pos` untouched, confining collisions to a narrow vertical seam.
pub fn shrink_strip_at_split(prob: &mut SPProblem, new_width: f32, split_pos: f32) -> Result<()> {
    let old_width = prob.strip_width();
    let delta = new_width - old_width;
    let items_to_shift: Vec<(PItemKey, usize, DTransformation)> = prob
        .layout()
        .placed_items()
        .iter()
        .filter(|(_, pi)| pi.shape().bbox().centroid().0 > split_pos)
        .map(|(pk, pi)| {
            let dt = pi.d_transf();
            let (tx, ty) = dt.translation();
            (
                pk,
                pi.item().idx(),
                DTransformation::new(dt.rotation(), (tx + delta, ty)),
            )
        })
        .collect();

    prob.change_strip_width(new_width)?;
    for (pk, item_idx, new_dt) in items_to_shift {
        prob.remove_item(pk);
        prob.place_item(SPPlacement {
            item_idx,
            d_transf: new_dt,
        });
    }
    Ok(())
}

struct CoopWorker {
    prob: SPProblem,
    tracker: CollisionTracker,
    rng: FastRng,
    candidates: Vec<usize>,
}

impl CoopWorker {
    fn sweep(
        &mut self,
        weights: &GlsWeights,
        cache: &PieceOrientCache,
        policy: RotationPolicy,
        l_cur: f32,
        w_jagua: f32,
        use_cavity: bool,
        deadline: Instant,
        solved_flag: &AtomicBool,
        progress: &GlobalLevelProgress,
    ) -> f32 {
        if use_cavity {
            self.tracker
                .refresh_cavity_boxes(&cache.area_by_type, l_cur, w_jagua);
        } else {
            self.tracker.cavity_boxes.clear();
        }
        self.candidates.clear();
        for id in 0..self.tracker.n {
            if self.tracker.item_total_loss(id) > 0.0 {
                self.candidates.push(id);
            }
        }
        self.rng.shuffle(&mut self.candidates);

        for idx in 0..self.candidates.len() {
            if idx.is_multiple_of(8)
                && (solved_flag.load(Ordering::Acquire)
                    || progress.is_bailed()
                    || Instant::now() >= deadline
                    || (idx.is_multiple_of(32) && progress.should_stop(solved_flag)))
            {
                break;
            }
            let id = self.candidates[idx];
            if self.tracker.item_total_loss(id) <= 0.0 {
                continue;
            }
            if let Some(new_dt) = search_best_move_for_item(
                &self.prob,
                &mut self.tracker,
                weights,
                cache,
                policy,
                id,
                l_cur,
                w_jagua,
                &mut self.rng,
            ) {
                self.tracker.apply_move(&mut self.prob, id, new_dt);
                if self.tracker.is_separated() {
                    return 0.0;
                }
            }
        }
        if self.tracker.is_separated() {
            0.0
        } else {
            self.tracker.total_weighted_loss(weights)
        }
    }
}

fn separate_gls_coop(
    master_prob: &mut SPProblem,
    master_tracker: &mut CollisionTracker,
    weights: &mut GlsWeights,
    workers: &mut [CoopWorker],
    pool: Option<&rayon::ThreadPool>,
    cache: &PieceOrientCache,
    policy: RotationPolicy,
    l_cur: f32,
    w_jagua: f32,
    iter_no_imprv_limit: usize,
    strike_limit: usize,
    enable_relax: bool,
    use_cavity: bool,
    master_rng: &mut FastRng,
    deadline: Instant,
    solved_flag: &AtomicBool,
    progress: &GlobalLevelProgress,
) -> (SPSolution, f32) {
    if master_tracker.is_separated() && master_prob.layout().is_collision_free() {
        return (master_prob.save(), 0.0);
    }

    let mut min_loss_sol = master_prob.save();
    let mut min_loss_snap = master_tracker.save_snapshot();
    let mut master_snap = TrackerSnapshot::default();
    let mut win_snap = TrackerSnapshot::default();
    let mut min_loss = master_tracker.total_loss;
    let mut last_reported_loss = min_loss;
    let mut sep_advanced_anchor = false;

    let mut n_strikes = 0usize;
    let mut n_iter = 0usize;
    let sep_start = Instant::now();
    let mut cand_buf: Vec<usize> = Vec::with_capacity(master_tracker.n);

    'outer: while n_strikes < strike_limit
        && !progress.should_stop(solved_flag)
        && Instant::now() < deadline
    {
        let mut n_iter_no_imprv = 0usize;
        let initial_strike_loss = master_tracker.total_loss;

        while n_iter_no_imprv < iter_no_imprv_limit
            && !progress.should_stop(solved_flag)
            && Instant::now() < deadline
        {
            if workers.len() <= 1 || pool.is_none() {
                if use_cavity {
                    master_tracker.refresh_cavity_boxes(&cache.area_by_type, l_cur, w_jagua);
                } else {
                    master_tracker.cavity_boxes.clear();
                }
                cand_buf.clear();
                for id in 0..master_tracker.n {
                    if master_tracker.item_total_loss(id) > 0.0 {
                        cand_buf.push(id);
                    }
                }
                master_rng.shuffle(&mut cand_buf);
                for (m_idx, &id) in cand_buf.iter().enumerate() {
                    if m_idx.is_multiple_of(8)
                        && (solved_flag.load(Ordering::Acquire)
                            || progress.is_bailed()
                            || Instant::now() >= deadline
                            || (m_idx.is_multiple_of(32) && progress.should_stop(solved_flag)))
                    {
                        break 'outer;
                    }
                    if master_tracker.item_total_loss(id) <= 0.0 {
                        continue;
                    }
                    if let Some(new_dt) = search_best_move_for_item(
                        master_prob,
                        master_tracker,
                        weights,
                        cache,
                        policy,
                        id,
                        l_cur,
                        w_jagua,
                        master_rng,
                    ) {
                        master_tracker.apply_move(master_prob, id, new_dt);
                        if master_tracker.is_separated()
                            && master_prob.layout().is_collision_free()
                        {
                            if trace_enabled() {
                                eprintln!(
                                    "[SEP] SOLVED w={l_cur:.1} iter={n_iter} t={:.2}s",
                                    sep_start.elapsed().as_secs_f64()
                                );
                            }
                            return (master_prob.save(), 0.0);
                        }
                    }
                }
            } else {
                let master_sol = master_prob.save();
                master_tracker.save_snapshot_into(&mut master_snap);
                let w_ref: &GlsWeights = weights;
                let snap_ref: &TrackerSnapshot = &master_snap;
                let w_losses: Vec<f32> = pool.unwrap().install(|| {
                    workers
                        .par_iter_mut()
                        .map(|w| {
                            w.prob.restore(&master_sol);
                            w.tracker.restore_snapshot_for_problem(&w.prob, snap_ref);
                            w.sweep(
                                w_ref,
                                cache,
                                policy,
                                l_cur,
                                w_jagua,
                                use_cavity,
                                deadline,
                                solved_flag,
                                progress,
                            )
                        })
                        .collect()
                });

                let (best_idx, _) = w_losses
                    .iter()
                    .enumerate()
                    .min_by(|a, b| a.1.total_cmp(b.1))
                    .unwrap();
                let winner = &workers[best_idx];
                let win_sol = winner.prob.save();
                winner.tracker.save_snapshot_into(&mut win_snap);
                master_prob.restore(&win_sol);
                master_tracker.restore_snapshot_for_problem(master_prob, &win_snap);
            }

            n_iter += 1;
            let loss = master_tracker.total_loss;
            if master_tracker.is_separated() && master_prob.layout().is_collision_free() {
                if trace_enabled() {
                    eprintln!(
                        "[SEP] SOLVED w={l_cur:.1} iter={n_iter} ({:.1} it/s) t={:.2}s",
                        n_iter as f64 / sep_start.elapsed().as_secs_f64().max(1e-4),
                        sep_start.elapsed().as_secs_f64()
                    );
                }
                return (master_prob.save(), 0.0);
            } else if loss < min_loss {
                if loss < min_loss * 0.98 {
                    n_iter_no_imprv = 0;
                }
                min_loss = loss;
                min_loss_sol = master_prob.save();
                master_tracker.save_snapshot_into(&mut min_loss_snap);
                if loss <= last_reported_loss * 0.90 {
                    sep_advanced_anchor |= progress.report_infeas_loss(l_cur, loss);
                    last_reported_loss = loss;
                }
            } else {
                n_iter_no_imprv += 1;
            }

            weights.update(master_tracker);
        }

        if initial_strike_loss * 0.98 <= min_loss {
            n_strikes += 1;
        } else {
            n_strikes = 0;
        }

        // Rollback to min_loss_sol WITHOUT resetting learned GLS weights!
        master_prob.restore(&min_loss_sol);
        master_tracker.restore_snapshot_for_problem(master_prob, &min_loss_snap);

        // Hook 2: StrikeEscape relaxation on odd strikes using elevated GLS weights.
        if enable_relax
            && master_tracker.n >= 30
            && n_strikes % 2 == 1
            && n_strikes < strike_limit
            && !progress.should_stop(solved_flag)
            && Instant::now() < deadline
        {
            relax_problem_in_place(
                master_prob,
                master_tracker,
                weights,
                cache,
                policy,
                l_cur,
                w_jagua,
                RelaxMode::StrikeEscape,
                25,
            );
            if master_tracker.is_separated() && master_prob.layout().is_collision_free() {
                return (master_prob.save(), 0.0);
            }
            if master_tracker.total_loss < min_loss {
                min_loss = master_tracker.total_loss;
                min_loss_sol = master_prob.save();
                master_tracker.save_snapshot_into(&mut min_loss_snap);
                if min_loss <= last_reported_loss * 0.90 {
                    sep_advanced_anchor |= progress.report_infeas_loss(l_cur, min_loss);
                    last_reported_loss = min_loss;
                }
            }
        }
    }

    if n_iter >= 1 && !progress.is_bailed() && !solved_flag.load(Ordering::Acquire) {
        if sep_advanced_anchor {
            progress.refresh_loss_timestamp_if_valid(l_cur);
        }
        progress.report_sep_done(l_cur);
    }

    if trace_enabled() {
        eprintln!(
            "[SEP] FAIL w={l_cur:.1} min_l={min_loss:.1} iter={n_iter} ({:.1} it/s) t={:.2}s",
            n_iter as f64 / sep_start.elapsed().as_secs_f64().max(1e-4),
            sep_start.elapsed().as_secs_f64()
        );
    }
    (min_loss_sol, min_loss)
}

/// Chooses a low-crossing vertical seam in `[0.14 * W, 0.92 * W]` to minimize initial
/// overlap energy when shrinking the strip width from `best_feas_w` to `l_next`.
fn choose_min_crossing_split_pos(
    prob: &SPProblem,
    best_feas_w: f32,
    l_next: f32,
    shrink_idx: usize,
    rng: &mut FastRng,
) -> f32 {
    if shrink_idx % 6 == 5 {
        return best_feas_w * rng.range_f32(0.20, 0.90);
    }
    const K: usize = 24;
    let delta = (best_feas_w - l_next).max(1.0);
    let mut cands: [(f32, f32); K] = [(0.0, 0.0); K];
    for (k, slot) in cands.iter_mut().enumerate() {
        let x = best_feas_w * (0.14 + 0.78 * (k as f32) / ((K - 1) as f32));
        *slot = (0.0, x);
    }
    for pi in prob.layout().placed_items().values() {
        let bb = pi.shape().bbox();
        let h = bb.height().max(1.0);
        for (cost, x) in &mut cands {
            if bb.x_min < *x + 0.5 * delta && bb.x_max > *x - delta {
                *cost += h;
            }
        }
    }
    cands.sort_by(|a, b| a.0.total_cmp(&b.0));
    let base_x = cands[shrink_idx % 3].1;
    (base_x + rng.range_f32(-6.0, 6.0)).clamp(0.10 * best_feas_w, 0.96 * best_feas_w)
}

/// Runs a cooperative 3-stage GLS team (Stage 1 Coarse Exploration -> Stage 2 Interleaved
/// Fine Exploration & Micro-Compression Burst -> Stage 3 Time-Decay Compression).
#[allow(clippy::too_many_arguments)]
pub fn run_gls_team(
    pre: &PreprocessedProblem,
    instance: &SPInstance,
    init_sol: SPSolution,
    cache: &PieceOrientCache,
    policy: RotationPolicy,
    team_threads: usize,
    team_id: usize,
    seed: u64,
    enable_relax: bool,
    allow_elite_follow: bool,
    allow_razor_rally: bool,
    deadline: Instant,
    solved_flag: &AtomicBool,
    progress: &GlobalLevelProgress,
    n_try: usize,
) -> Result<Option<(SolutionOutput, CheckReport)>> {
    let w_jagua = pre.w_jagua_case_a();
    let l_target = pre.l_target_case_a();
    let l_scale = sheet_l_scale(l_target);
    let use_cavity = team_id % 2 == 1;
    let mut rng = FastRng::seed_from_u64(seed);

    let mut best_feas_sol = init_sol;
    let mut best_feas_w = best_feas_sol.strip_width();
    progress.report_solution(best_feas_w, &best_feas_sol);

    if trace_enabled() {
        eprintln!(
            "[GLS t={team_id}] start n_try={n_try} init_w={best_feas_w:.1} (target={l_target:.1}) threads={team_threads} pol={policy:?}"
        );
    }

    if best_feas_w <= l_target
        && let Some(verified) = export_and_verify_case_a(pre, &best_feas_sol, n_try)?
    {
        solved_flag.store(true, Ordering::Release);
        return Ok(Some(verified));
    }

    let mut master_prob = SPProblem::new(instance.clone())?;
    master_prob.restore(&best_feas_sol);
    let mut master_tracker = CollisionTracker::from_problem(&master_prob, pre.pieces.len());
    progress.register_piece_count(master_tracker.n);
    let mut weights = GlsWeights::new(master_tracker.n);

    // Piece-scaled per-SEP time cap: prevents a single hard shrink (e.g. 986-pc wall crush)
    // from burning 40+ seconds in one separate_gls_coop call instead of reaching finer steps/BURST/S3.
    let sep_cap_ms: u64 = (5_500 + 12 * (master_tracker.n as u64)).clamp(7_000, 14_500);
    let s1_sep_cap = Duration::from_millis(sep_cap_ms.min(11_500));
    let s2_sep_cap = Duration::from_millis(sep_cap_ms);
    let target_sep_cap = Duration::from_millis((sep_cap_ms * 3) / 2);

    let n_coop = team_threads.max(1);
    let pool = if n_coop > 1 {
        Some(
            rayon::ThreadPoolBuilder::new()
                .num_threads(n_coop)
                .build()?,
        )
    } else {
        None
    };

    let mut workers: Vec<CoopWorker> = if n_coop > 1 {
        (0..n_coop)
            .map(|wi| {
                let mut wp = master_prob.clone();
                wp.restore(&best_feas_sol);
                let wt = CollisionTracker::from_problem(&wp, pre.pieces.len());
                CoopWorker {
                    prob: wp,
                    tracker: wt,
                    rng: FastRng::seed_from_u64(
                        seed.wrapping_add(((wi + 1) as u64).wrapping_mul(0xD6E8_FEB8_6659_FD93)),
                    ),
                    candidates: Vec::with_capacity(master_tracker.n),
                }
            })
            .collect()
    } else {
        Vec::new()
    };

    let push_infeas = |pool_vec: &mut Vec<(SPSolution, f32)>, sol: SPSolution, loss: f32, cap: usize| {
        let pos = pool_vec
            .binary_search_by(|(_, l)| l.total_cmp(&loss))
            .unwrap_or_else(|e| e);
        pool_vec.insert(pos, (sol, loss));
        if pool_vec.len() > cap {
            pool_vec.truncate(cap);
        }
    };

    // Stage 1: Coarse Exploration (best_feas_w > 1.04 * l_target), up to 30% of remaining budget.
    let stage1_target = l_target * 1.04;
    if best_feas_w > stage1_target && !progress.should_stop(solved_flag) {
        let rem1 = deadline.saturating_duration_since(Instant::now());
        if rem1 >= Duration::from_millis(150) {
            let stage1_deadline = (Instant::now() + rem1.mul_f64(0.30)).min(deadline);
            let mut infeas_pool: Vec<(SPSolution, f32)> = Vec::new();
            let mut conseq_fails = 0usize;

            while best_feas_w > stage1_target
                && !progress.should_stop(solved_flag)
                && Instant::now() < stage1_deadline
            {
                let l_next = (best_feas_w * (1.0 - 0.020)).max(l_target);
                let (cand_sol, cand_loss) = if infeas_pool.is_empty() {
                    let split_pos = best_feas_w * 0.5;
                    master_prob.restore(&best_feas_sol);
                    shrink_strip_at_split(&mut master_prob, l_next, split_pos)?;
                    master_tracker.rebuild_from_problem(&master_prob);
                    weights.reset();
                    if enable_relax && master_tracker.n >= 30 {
                        relax_problem_in_place(
                            &mut master_prob,
                            &mut master_tracker,
                            &weights,
                            cache,
                            policy,
                            l_next,
                            w_jagua,
                            RelaxMode::ShrinkAssist,
                            35,
                        );
                    }
                    let sep_dl = (Instant::now() + s1_sep_cap).min(stage1_deadline);
                    separate_gls_coop(
                        &mut master_prob,
                        &mut master_tracker,
                        &mut weights,
                        &mut workers,
                        pool.as_ref(),
                        cache,
                        policy,
                        l_next,
                        w_jagua,
                        150,
                        3,
                        enable_relax,
                        use_cavity,
                        &mut rng,
                        sep_dl,
                        solved_flag,
                        progress,
                    )
                } else {
                    let sample = (rng.normal_approx().abs() * 0.43).min(0.999);
                    let idx = (sample * (infeas_pool.len() as f32)) as usize;
                    let sel = infeas_pool[idx].0.clone();
                    master_prob.restore(&sel);
                    master_tracker.rebuild_from_problem(&master_prob);
                    weights.reset();
                    disrupt_large_swap_rigid(
                        &mut master_prob,
                        &mut master_tracker,
                        cache,
                        policy,
                        &mut rng,
                    );
                    let sep_dl = (Instant::now() + s1_sep_cap).min(stage1_deadline);
                    separate_gls_coop(
                        &mut master_prob,
                        &mut master_tracker,
                        &mut weights,
                        &mut workers,
                        pool.as_ref(),
                        cache,
                        policy,
                        l_next,
                        w_jagua,
                        150,
                        3,
                        enable_relax,
                        use_cavity,
                        &mut rng,
                        sep_dl,
                        solved_flag,
                        progress,
                    )
                };

                if cand_loss == 0.0 {
                    best_feas_sol = cand_sol;
                    best_feas_w = l_next;
                    progress.report_solution(best_feas_w, &best_feas_sol);
                    infeas_pool.clear();
                    conseq_fails = 0;
                    if trace_enabled() {
                        eprintln!("[GLS t={team_id}] S1 FEAS w={best_feas_w:.1}");
                    }
                    if best_feas_w <= l_target
                        && let Some(verified) =
                            export_and_verify_case_a(pre, &best_feas_sol, n_try)?
                    {
                        solved_flag.store(true, Ordering::Release);
                        return Ok(Some(verified));
                    }
                } else {
                    progress.report_infeas_loss(l_next, cand_loss);
                    push_infeas(&mut infeas_pool, cand_sol, cand_loss, 24);
                    conseq_fails += 1;
                    // Pull stalled far-behind Stage-1 rally workers directly onto a near-target elite.
                    if allow_razor_rally
                        && conseq_fails >= 1
                        && let Some((gw, gsol)) = progress.global_best_solution()
                        && gw <= l_target + 50.0 * l_scale
                        && best_feas_w > gw + 55.0 * l_scale
                    {
                        best_feas_sol = gsol;
                        best_feas_w = gw;
                        infeas_pool.clear();
                        conseq_fails = 0;
                        if trace_enabled() {
                            eprintln!("[GLS t={team_id}] S1 RAZOR-RALLY -> w={best_feas_w:.1}");
                        }
                        continue;
                    }
                    // Only the single designated follower worker may adopt global elite,
                    // keeping all primary team basins 100% independent.
                    if allow_elite_follow
                        && conseq_fails >= 4
                        && let Some((gw, gsol)) = progress.global_best_solution()
                        && gw < best_feas_w * 0.980
                    {
                        best_feas_sol = gsol;
                        best_feas_w = gw;
                        infeas_pool.clear();
                        conseq_fails = 0;
                        if trace_enabled() {
                            eprintln!("[GLS t={team_id}] S1 FOLLOW -> w={best_feas_w:.1}");
                        }
                        continue;
                    }
                    if conseq_fails >= 6 {
                        break;
                    }
                }
            }
        }
    }

    // Stage 2: Fine Exploration + Interleaved Micro-Compression Burst (best_feas_w > l_target).
    if best_feas_w > l_target && !progress.should_stop(solved_flag) {
        let rem2 = deadline.saturating_duration_since(Instant::now());
        if rem2 >= Duration::from_millis(150) {
            let stage2_deadline = (Instant::now() + rem2.mul_f64(0.85)).min(deadline);
            let mut infeas_pool: Vec<(SPSolution, f32)> = Vec::new();
            let mut shrink_idx = 0usize;
            let mut conseq_fails = 0usize;
            let mut lns_calls = 0usize;
            let mut next_burst_trigger = if best_feas_w <= l_target * 1.025 { 2 } else { 6 };

            while best_feas_w > l_target
                && !progress.should_stop(solved_flag)
                && Instant::now() < stage2_deadline
            {
                let near_target = best_feas_w <= l_target * 1.025;
                let try_direct_from_feas = infeas_pool.is_empty()
                    || (near_target && (conseq_fails <= 2 || conseq_fails.is_multiple_of(3)));
                let base_step = if best_feas_w <= l_target * 1.010 {
                    0.0025_f32
                } else {
                    0.0040_f32
                };
                let eff_step = if try_direct_from_feas && near_target {
                    match conseq_fails {
                        0 => base_step,
                        1 => base_step * 0.50,
                        _ => base_step * 0.28,
                    }
                } else {
                    base_step
                };
                let l_next = (best_feas_w * (1.0 - eff_step)).max(l_target);
                let (cand_sol, cand_loss) = if try_direct_from_feas {
                    master_prob.restore(&best_feas_sol);
                    let split_pos = if (conseq_fails == 0 && best_feas_w <= l_target * 1.015)
                        || (near_target && conseq_fails == 2)
                    {
                        best_feas_w
                    } else {
                        choose_min_crossing_split_pos(
                            &master_prob,
                            best_feas_w,
                            l_next,
                            shrink_idx.wrapping_add(conseq_fails),
                            &mut rng,
                        )
                    };
                    let iter_lim = if near_target && conseq_fails > 0 { 120 } else { 200 };
                    shrink_strip_at_split(&mut master_prob, l_next, split_pos)?;
                    master_tracker.rebuild_from_problem(&master_prob);
                    weights.reset();
                    if enable_relax && master_tracker.n >= 30 {
                        relax_problem_in_place(
                            &mut master_prob,
                            &mut master_tracker,
                            &weights,
                            cache,
                            policy,
                            l_next,
                            w_jagua,
                            RelaxMode::ShrinkAssist,
                            35,
                        );
                    }
                    let sep_dl = (Instant::now()
                        + if l_next <= l_target + 0.5 * l_scale {
                            target_sep_cap
                        } else {
                            s2_sep_cap
                        })
                    .min(stage2_deadline);
                    separate_gls_coop(
                        &mut master_prob,
                        &mut master_tracker,
                        &mut weights,
                        &mut workers,
                        pool.as_ref(),
                        cache,
                        policy,
                        l_next,
                        w_jagua,
                        iter_lim,
                        3,
                        enable_relax,
                        use_cavity,
                        &mut rng,
                        sep_dl,
                        solved_flag,
                        progress,
                    )
                } else {
                    let sample = (rng.normal_approx().abs() * 0.43).min(0.999);
                    let idx = (sample * (infeas_pool.len() as f32)) as usize;
                    let sel = infeas_pool[idx].0.clone();
                    master_prob.restore(&sel);
                    master_tracker.rebuild_from_problem(&master_prob);
                    weights.reset();
                    disrupt_large_swap_rigid(
                        &mut master_prob,
                        &mut master_tracker,
                        cache,
                        policy,
                        &mut rng,
                    );
                    let sep_dl = (Instant::now()
                        + if l_next <= l_target + 0.5 * l_scale {
                            target_sep_cap
                        } else {
                            s2_sep_cap
                        })
                    .min(stage2_deadline);
                    separate_gls_coop(
                        &mut master_prob,
                        &mut master_tracker,
                        &mut weights,
                        &mut workers,
                        pool.as_ref(),
                        cache,
                        policy,
                        l_next,
                        w_jagua,
                        200,
                        3,
                        enable_relax,
                        use_cavity,
                        &mut rng,
                        sep_dl,
                        solved_flag,
                        progress,
                    )
                };

                if cand_loss == 0.0 {
                    best_feas_sol = cand_sol;
                    best_feas_w = l_next;
                    progress.report_solution(best_feas_w, &best_feas_sol);
                    infeas_pool.clear();
                    conseq_fails = 0;
                    shrink_idx += 1;
                    next_burst_trigger = if best_feas_w <= l_target * 1.025 { 2 } else { 6 };
                    if trace_enabled() {
                        eprintln!("[GLS t={team_id}] S2 FEAS w={best_feas_w:.1}");
                    }
                    if best_feas_w <= l_target
                        && let Some(verified) =
                            export_and_verify_case_a(pre, &best_feas_sol, n_try)?
                    {
                        solved_flag.store(true, Ordering::Release);
                        return Ok(Some(verified));
                    }
                } else {
                    let is_leader = best_feas_w <= progress.best_w() + 3.0 * l_scale;
                    let is_refined_step =
                        !near_target || (best_feas_w - l_next) <= 0.0022 * best_feas_w;
                    if conseq_fails >= 1
                        && is_leader
                        && is_refined_step
                        && !progress.is_bailed()
                        && !solved_flag.load(Ordering::Acquire)
                    {
                        progress.report_refined_sep_done(l_next);
                    }
                    progress.report_infeas_loss(l_next, cand_loss);
                    push_infeas(&mut infeas_pool, cand_sol, cand_loss, 32);
                    conseq_fails += 1;
                    if allow_elite_follow
                        && conseq_fails >= 6
                        && let Some((gw, gsol)) = progress.global_best_solution()
                        && gw < best_feas_w * 0.985
                    {
                        best_feas_sol = gsol;
                        best_feas_w = gw;
                        infeas_pool.clear();
                        conseq_fails = 0;
                        if trace_enabled() {
                            eprintln!("[GLS t={team_id}] S2 FOLLOW -> w={best_feas_w:.1}");
                        }
                        continue;
                    }
                    if allow_razor_rally
                        && let Some((gw, gsol)) = progress.global_best_solution()
                        && ((conseq_fails >= 3
                            && gw <= l_target + 50.0 * l_scale
                            && gw < best_feas_w - 14.0 * l_scale)
                            || (conseq_fails >= 1
                                && gw <= l_target + 50.0 * l_scale
                                && best_feas_w > gw + 55.0 * l_scale)
                            || (conseq_fails >= 1
                                && gw <= l_target + 20.0 * l_scale
                                && best_feas_w > gw + 45.0 * l_scale))
                    {
                        best_feas_sol = gsol;
                        best_feas_w = gw;
                        infeas_pool.clear();
                        conseq_fails = 0;
                        shrink_idx = shrink_idx.wrapping_add(team_id * 3 + 1);
                        next_burst_trigger = 2;
                        if trace_enabled() {
                            eprintln!("[GLS t={team_id}] S2 RAZOR-RALLY -> w={best_feas_w:.1}");
                        }
                        continue;
                    }

                    let lns_trigger = if master_tracker.n > 450 { 3 } else { 4 };
                    if conseq_fails == lns_trigger
                        && lns_calls < 2
                        && best_feas_w <= l_target * 1.018
                        && !progress.should_stop(solved_flag)
                        && Instant::now() < stage2_deadline
                    {
                        lns_calls += 1;
                        if let Ok(Some((lns_sol, lns_w))) = ruin_recreate_near_target(
                            pre,
                            instance,
                            &best_feas_sol,
                            cache,
                            seed ^ (shrink_idx as u64) ^ ((lns_calls as u64) << 16),
                            stage2_deadline,
                        ) && (lns_w <= l_target || lns_w < best_feas_w - 0.25)
                        {
                            best_feas_sol = lns_sol;
                            best_feas_w = lns_w;
                            progress.report_solution(best_feas_w, &best_feas_sol);
                            infeas_pool.clear();
                            conseq_fails = 0;
                            shrink_idx += 1;
                            next_burst_trigger = 2;
                            if trace_enabled() {
                                eprintln!("[GLS t={team_id}] S2 LNS-TAIL FEAS w={best_feas_w:.1}");
                            }
                            if best_feas_w <= l_target
                                && let Some(verified) =
                                    export_and_verify_case_a(pre, &best_feas_sol, n_try)?
                            {
                                solved_flag.store(true, Ordering::Release);
                                return Ok(Some(verified));
                            }
                            continue;
                        }
                        if best_feas_w <= l_target + 48.0 * l_scale
                            && !progress.should_stop(solved_flag)
                            && Instant::now() < stage2_deadline
                        {
                            let lns_gls_deadline =
                                (Instant::now() + Duration::from_millis(1_400)).min(stage2_deadline);
                            let l_lns = if best_feas_w <= l_target + 14.0 * l_scale {
                                l_target
                            } else {
                                (best_feas_w - 9.0 * l_scale).max(l_target)
                            };
                            let lns_pol = if policy != RotationPolicy::Continuous3D
                                && team_id != 0
                                && (team_threads == 1 || lns_calls >= 2)
                            {
                                RotationPolicy::Continuous3D
                            } else {
                                policy
                            };
                            master_prob.restore(&best_feas_sol);
                            shrink_strip_at_split(&mut master_prob, l_lns, best_feas_w)?;
                            master_tracker.rebuild_from_problem(&master_prob);
                            weights.reset();
                            kick_hot_colliders_into_cavity(
                                &mut master_prob,
                                &mut master_tracker,
                                &weights,
                                cache,
                                lns_pol,
                                l_lns,
                                w_jagua,
                                3,
                                &mut rng,
                            );
                            let (lns_sol, lns_loss) = separate_gls_coop(
                                &mut master_prob,
                                &mut master_tracker,
                                &mut weights,
                                &mut workers,
                                pool.as_ref(),
                                cache,
                                lns_pol,
                                l_lns,
                                w_jagua,
                                150,
                                4,
                                enable_relax,
                                true,
                                &mut rng,
                                lns_gls_deadline,
                                solved_flag,
                                progress,
                            );
                            if lns_loss == 0.0 {
                                best_feas_sol = lns_sol;
                                best_feas_w = l_lns;
                                progress.report_solution(best_feas_w, &best_feas_sol);
                                infeas_pool.clear();
                                conseq_fails = 0;
                                shrink_idx += 1;
                                next_burst_trigger = 2;
                                if trace_enabled() {
                                    eprintln!(
                                        "[GLS t={team_id}] S2 LNS-TAIL FEAS w={best_feas_w:.1}"
                                    );
                                }
                                if best_feas_w <= l_target
                                    && let Some(verified) =
                                        export_and_verify_case_a(pre, &best_feas_sol, n_try)?
                                {
                                    solved_flag.store(true, Ordering::Release);
                                    return Ok(Some(verified));
                                }
                                continue;
                            } else {
                                progress.report_infeas_loss(l_lns, lns_loss);
                                push_infeas(&mut infeas_pool, lns_sol, lns_loss, 32);
                            }
                        }
                    }

                    if best_feas_w <= l_target * 1.025 && conseq_fails >= next_burst_trigger {
                        let ultra_razor = best_feas_w <= l_target + 20.0 * l_scale;
                        let burst_deadline = (Instant::now()
                            + Duration::from_secs(if ultra_razor { 9 } else { 6 }))
                        .min(stage2_deadline);
                        let max_c_fails = if ultra_razor { 6 } else { 4 };
                        let min_c_step = if ultra_razor { 0.00008_f32 } else { 0.00015_f32 };
                        let burst_no_imprv = if ultra_razor { 145 } else { 100 };
                        let mut c_step =
                            ((best_feas_w - l_target) / (best_feas_w * 3.0)).clamp(0.0003, 0.0018);
                        let mut c_fails = 0usize;
                        let mut burst_improved = false;

                        while best_feas_w > l_target
                            && c_fails < max_c_fails
                            && c_step >= min_c_step
                            && !progress.should_stop(solved_flag)
                            && Instant::now() < burst_deadline
                        {
                            let c_next = (best_feas_w * (1.0 - c_step)).max(l_target);
                            if c_next >= best_feas_w - 1e-4 {
                                break;
                            }
                            let burst_pol = if policy != RotationPolicy::Continuous3D
                                && team_threads == 1
                                && team_id != 0
                                && best_feas_w <= l_target + 48.0 * l_scale
                                && c_fails >= 3
                            {
                                RotationPolicy::Continuous3D
                            } else {
                                policy
                            };
                            master_prob.restore(&best_feas_sol);
                            let sp = if c_fails == 0 && best_feas_w <= l_target * 1.012 {
                                best_feas_w
                            } else {
                                choose_min_crossing_split_pos(
                                    &master_prob,
                                    best_feas_w,
                                    c_next,
                                    shrink_idx.wrapping_add(c_fails),
                                    &mut rng,
                                )
                            };
                            shrink_strip_at_split(&mut master_prob, c_next, sp)?;
                            master_tracker.rebuild_from_problem(&master_prob);
                            weights.reset();
                            if enable_relax && master_tracker.n >= 30 {
                                relax_problem_in_place(
                                    &mut master_prob,
                                    &mut master_tracker,
                                    &weights,
                                    cache,
                                    burst_pol,
                                    c_next,
                                    w_jagua,
                                    RelaxMode::ShrinkAssist,
                                    if burst_pol == RotationPolicy::Continuous3D {
                                        40
                                    } else {
                                        35
                                    },
                                );
                            }

                            let (c_sol, c_loss) = separate_gls_coop(
                                &mut master_prob,
                                &mut master_tracker,
                                &mut weights,
                                &mut workers,
                                pool.as_ref(),
                                cache,
                                burst_pol,
                                c_next,
                                w_jagua,
                                burst_no_imprv,
                                4,
                                enable_relax,
                                use_cavity,
                                &mut rng,
                                burst_deadline,
                                solved_flag,
                                progress,
                            );

                            if c_loss == 0.0 {
                                best_feas_sol = c_sol;
                                best_feas_w = c_next;
                                progress.report_solution(best_feas_w, &best_feas_sol);
                                burst_improved = true;
                                c_fails = 0;
                                if trace_enabled() {
                                    eprintln!("[GLS t={team_id}] S2 BURST FEAS w={best_feas_w:.1}");
                                }
                                if best_feas_w <= l_target
                                    && let Some(verified) =
                                        export_and_verify_case_a(pre, &best_feas_sol, n_try)?
                                {
                                    solved_flag.store(true, Ordering::Release);
                                    return Ok(Some(verified));
                                }
                            } else {
                                if best_feas_w <= progress.best_w() + 3.0 * l_scale
                                    && !progress.is_bailed()
                                    && !solved_flag.load(Ordering::Acquire)
                                {
                                    progress.report_refined_sep_done(c_next);
                                }
                                progress.report_infeas_loss(c_next, c_loss);
                                c_fails += 1;
                                c_step *= 0.65;
                            }
                        }

                        if burst_improved {
                            infeas_pool.clear();
                            conseq_fails = 0;
                            shrink_idx += 1;
                            next_burst_trigger = if best_feas_w <= l_target * 1.025 { 2 } else { 6 };
                        } else {
                            next_burst_trigger = conseq_fails
                                + if ultra_razor {
                                    2
                                } else if best_feas_w <= l_target * 1.015 {
                                    5
                                } else {
                                    10
                                };
                        }
                    }

                    let s2_exit_fails = if master_tracker.n > 450 { 4 } else { 7 };
                    if best_feas_w <= l_target + 48.0 * l_scale && conseq_fails >= s2_exit_fails {
                        break;
                    }
                }
            }
        }
    }

    // Stage 3: Persistent-Weight Fine Compression + Continuous3D Angle Unfreeze + Seam-Band LNS.
    let rem3 = deadline.saturating_duration_since(Instant::now());
    if best_feas_w > l_target
        && !progress.should_stop(solved_flag)
        && rem3 >= Duration::from_millis(150)
    {
        let stage3_start = Instant::now();
        let stage3_secs = rem3.as_secs_f32().max(0.05);
        let start_step = if best_feas_w <= l_target * 1.015 {
            0.0010_f32
        } else {
            0.0025_f32
        };
        let end_step = 0.00005_f32;
        let mut s3_idx = 0usize;
        let mut s3_stalls = 0usize;
        let mut s3_lns_calls = 0usize;
        let mut s3_policy = policy;
        let mut s3_carry: Option<(SPSolution, f32, f32)> = None;

        while best_feas_w > l_target
            && !progress.should_stop(solved_flag)
            && Instant::now() < deadline
        {
            if allow_razor_rally
                && s3_idx.is_multiple_of(4)
                && let Some((gw, gsol)) = progress.global_best_solution()
                && ((gw <= l_target + 16.0 * l_scale && gw < best_feas_w - 3.0 * l_scale)
                    || (gw <= l_target + 50.0 * l_scale && gw < best_feas_w - 10.0 * l_scale))
            {
                best_feas_sol = gsol;
                best_feas_w = gw;
                s3_carry = None;
                s3_stalls = 0;
                if trace_enabled() {
                    eprintln!("[GLS t={team_id}] S3 RAZOR-RALLY -> w={best_feas_w:.1}");
                }
            }

            // Stage-3 Angle Unfreeze: unlock Continuous3D + continuous Adam torque on stalled discrete teams
            // near target; protect multi-thread Step90(t3) throughput (t0 waits 6 stalls, t>=2 waits 3 stalls).
            let s3_unfreeze_ok = if team_id == 0 {
                s3_stalls >= 6
            } else if team_threads >= 2 {
                s3_stalls >= 3
            } else {
                true
            };
            if s3_policy != RotationPolicy::Continuous3D
                && best_feas_w <= l_target + 48.0 * l_scale
                && s3_unfreeze_ok
            {
                s3_policy = RotationPolicy::Continuous3D;
                s3_carry = None;
                if trace_enabled() {
                    eprintln!("[GLS t={team_id}] S3 UNFREEZE -> Continuous3D w={best_feas_w:.1}");
                }
            }

            // Stage-3 Seam-Band LNS breakout on stalled razor layouts.
            if best_feas_w <= l_target * 1.018
                && s3_stalls > 0
                && s3_stalls.is_multiple_of(4)
                && s3_lns_calls < 3
                && !progress.should_stop(solved_flag)
                && Instant::now() < deadline
            {
                s3_lns_calls += 1;
                if let Ok(Some((lns_sol, lns_w))) = ruin_recreate_near_target(
                    pre,
                    instance,
                    &best_feas_sol,
                    cache,
                    seed ^ 0x5333_4C4E ^ ((s3_idx as u64) << 8),
                    deadline,
                ) && (lns_w <= l_target || lns_w < best_feas_w - 0.25)
                {
                    best_feas_sol = lns_sol;
                    best_feas_w = lns_w;
                    s3_carry = None;
                    s3_stalls = 0;
                    progress.report_solution(best_feas_w, &best_feas_sol);
                    if trace_enabled() {
                        eprintln!("[GLS t={team_id}] S3 LNS-SEAM FEAS w={best_feas_w:.1}");
                    }
                    if best_feas_w <= l_target
                        && let Some(verified) =
                            export_and_verify_case_a(pre, &best_feas_sol, n_try)?
                    {
                        solved_flag.store(true, Ordering::Release);
                        return Ok(Some(verified));
                    }
                    continue;
                }
            }

            let ratio = (stage3_start.elapsed().as_secs_f32() / stage3_secs).clamp(0.0, 1.0);
            let time_step = start_step + ratio * (end_step - start_step);
            let comp_next = if best_feas_w <= l_target + 0.65 * l_scale
                || (best_feas_w <= l_target + 8.5 * l_scale && s3_idx % 2 == 1)
            {
                l_target
            } else if best_feas_w <= l_target + 15.0 * l_scale {
                let gap_step = ((best_feas_w - l_target) / (best_feas_w * 2.2)).max(0.00008);
                (best_feas_w * (1.0 - time_step.min(gap_step))).max(l_target)
            } else {
                (best_feas_w * (1.0 - time_step)).max(l_target)
            };
            if comp_next >= best_feas_w - 1e-4 {
                break;
            }
            let cycle_pos = s3_idx % 4;
            let use_carry = cycle_pos != 0 && s3_carry.is_some();
            let attempt_w = if let Some((_, cw, _)) = s3_carry
                && use_carry
            {
                comp_next.min(cw)
            } else {
                comp_next
            };
            if use_carry && let Some((ref csol, cw, _)) = s3_carry {
                master_prob.restore(csol);
                if cw > attempt_w + 1e-4 {
                    shrink_strip_at_split(&mut master_prob, attempt_w, best_feas_w)?;
                }
                master_tracker.rebuild_from_problem(&master_prob);
                let kick_n = (2 + cycle_pos + usize::from(s3_stalls >= 4))
                    .min(5)
                    .min(master_tracker.n.saturating_sub(1).max(1));
                kick_hot_colliders_into_cavity(
                    &mut master_prob,
                    &mut master_tracker,
                    &weights,
                    cache,
                    s3_policy,
                    attempt_w,
                    w_jagua,
                    kick_n,
                    &mut rng,
                );
            } else {
                master_prob.restore(&best_feas_sol);
                let sp = if s3_idx.is_multiple_of(3) && best_feas_w <= l_target * 1.012 {
                    best_feas_w
                } else {
                    choose_min_crossing_split_pos(
                        &master_prob,
                        best_feas_w,
                        attempt_w,
                        s3_idx,
                        &mut rng,
                    )
                };
                shrink_strip_at_split(&mut master_prob, attempt_w, sp)?;
                master_tracker.rebuild_from_problem(&master_prob);
                weights.reset();
                if enable_relax && master_tracker.n >= 30 {
                    relax_problem_in_place(
                        &mut master_prob,
                        &mut master_tracker,
                        &weights,
                        cache,
                        s3_policy,
                        attempt_w,
                        w_jagua,
                        RelaxMode::ShrinkAssist,
                        if s3_policy == RotationPolicy::Continuous3D {
                            45
                        } else {
                            35
                        },
                    );
                }
            }
            s3_idx = s3_idx.wrapping_add(1);

            let sep_dl = (Instant::now()
                + if attempt_w <= l_target + 0.5 * l_scale {
                    target_sep_cap
                } else {
                    s2_sep_cap
                })
            .min(deadline);
            let (comp_sol, comp_loss) = separate_gls_coop(
                &mut master_prob,
                &mut master_tracker,
                &mut weights,
                &mut workers,
                pool.as_ref(),
                cache,
                s3_policy,
                attempt_w,
                w_jagua,
                if use_carry { 130 } else { 110 },
                4,
                enable_relax,
                use_cavity || s3_policy == RotationPolicy::Continuous3D,
                &mut rng,
                sep_dl,
                solved_flag,
                progress,
            );

            if comp_loss == 0.0 {
                best_feas_sol = comp_sol;
                best_feas_w = attempt_w;
                s3_carry = None;
                s3_stalls = 0;
                progress.report_solution(best_feas_w, &best_feas_sol);
                if trace_enabled() {
                    eprintln!("[GLS t={team_id}] S3 CMPR FEAS w={best_feas_w:.1}");
                }
                if best_feas_w <= l_target
                    && let Some(verified) =
                        export_and_verify_case_a(pre, &best_feas_sol, n_try)?
                {
                    solved_flag.store(true, Ordering::Release);
                    return Ok(Some(verified));
                }
            } else {
                s3_stalls += 1;
                if best_feas_w <= progress.best_w() + 3.0 * l_scale
                    && !progress.is_bailed()
                    && !solved_flag.load(Ordering::Acquire)
                {
                    progress.report_refined_sep_done(attempt_w);
                }
                progress.report_infeas_loss(attempt_w, comp_loss);
                if s3_carry.as_ref().is_none_or(|(_, cw, cl)| {
                    attempt_w < *cw - 0.5 || (attempt_w <= *cw + 0.5 && comp_loss < *cl)
                }) {
                    s3_carry = Some((comp_sol, attempt_w, comp_loss));
                }
            }
        }
    }

    Ok(None)
}
