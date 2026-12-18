pub mod constructive;
pub mod gls;
pub mod multilevel;
pub mod periodic;
pub mod relax;
pub mod rng;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Result, ensure};
use jagua_rs::collision_detection::hazards::BasicHazardEntity;
use jagua_rs::collision_detection::hazards::filter::NoFilter;
use jagua_rs::entities::PItemKey;
use jagua_rs::geometry::DTransformation;
use jagua_rs::geometry::geo_traits::TransformableFrom;
use jagua_rs::probs::spp::entities::{SPInstance, SPPlacement, SPProblem, SPSolution};
use rayon::prelude::*;

use crate::checker::{CheckReport, CheckerConfig, verify_solution};
use crate::export::write_solution_json;
use crate::model::SolutionOutput;
use crate::preprocess::{PreprocessedProblem, default_cde_config};
use crate::solver::constructive::{
    BlfObjective, OrderStrategy, PieceOrientCache, RotationPolicy, VerticalBias, bind_cancel_flag,
    construct_blf_layout, construct_blf_remaining, export_and_verify_case_a, find_initial_n0,
    repack_tail_blf, rotated_bbox_fast, translation_bounds,
};
use crate::solver::gls::{GlobalLevelProgress, run_gls_team, trace_enabled};
use crate::solver::multilevel::{
    MultilevelResult, build_multilevel_clusters_and_promote, construct_cluster_blf,
};
use crate::solver::periodic::{
    PeriodicWarmStartResult, build_periodic_tiles, build_warm_start_from_tile,
};

pub fn default_threads() -> usize {
    std::thread::available_parallelism().map_or(4, |n| n.get())
}

#[derive(Debug, Clone)]
pub struct SolverConfig {
    pub time_limit: Duration,
    pub threads: usize,
    pub seed: u64,
    pub enable_gls: bool,
    pub enable_periodic: bool,
    pub enable_early_bailout: bool,
    pub enable_multilevel: bool,
    pub enable_relax: bool,
    pub checkpoint_path: Option<PathBuf>,
}

impl Default for SolverConfig {
    fn default() -> Self {
        Self {
            time_limit: Duration::from_secs(110),
            threads: default_threads(),
            seed: 42,
            enable_gls: true,
            enable_periodic: true,
            enable_early_bailout: true,
            enable_multilevel: true,
            enable_relax: true,
            checkpoint_path: None,
        }
    }
}

fn flush_checkpoint(cfg: &SolverConfig, sol: &SolutionOutput) {
    if let Some(ref path) = cfg.checkpoint_path
        && let Err(e) = write_solution_json(path, sol)
    {
        eprintln!("WARNING: failed to write checkpoint {}: {e}", path.display());
    }
}

#[derive(Debug, Clone)]
pub struct SolveResult {
    pub solution: SolutionOutput,
    pub report: CheckReport,
    pub elapsed: Duration,
    pub n_lbf: usize,
    pub history: Vec<(usize, f64)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InitSource {
    Blf,
    Periodic,
    MultilevelMelt,
}

#[derive(Debug, Clone, Copy)]
struct TeamSpec {
    policy: RotationPolicy,
    team_threads: usize,
    init_source: InitSource,
}

fn push_split_teams(
    teams: &mut Vec<TeamSpec>,
    policy: RotationPolicy,
    mut total_threads: usize,
    coop_size: usize,
    has_tiles: bool,
    allow_periodic: bool,
) {
    let mut idx = 0usize;
    let max_group = coop_size.max(1);
    while total_threads > 0 {
        let g = if max_group >= 3 && total_threads >= 3 {
            3
        } else if max_group >= 2 && total_threads >= 2 {
            2
        } else {
            1
        };
        teams.push(TeamSpec {
            policy,
            team_threads: g,
            init_source: if has_tiles && allow_periodic && idx.is_multiple_of(2) {
                InitSource::Periodic
            } else {
                InitSource::Blf
            },
        });
        total_threads -= g;
        idx += 1;
    }
}

fn assign_teams(
    num_threads: usize,
    has_tiles: bool,
    has_clusters: bool,
    total_pieces: usize,
    has_concave: bool,
) -> Vec<TeamSpec> {
    let large_n = total_pieces > 450;
    let src_p = if has_tiles {
        InitSource::Periodic
    } else if has_clusters {
        InitSource::MultilevelMelt
    } else {
        InitSource::Blf
    };
    let src_m = if has_clusters {
        InitSource::MultilevelMelt
    } else {
        InitSource::Blf
    };
    let mut teams = match num_threads {
        0 | 1 => vec![TeamSpec {
            policy: RotationPolicy::Step90,
            team_threads: 1,
            init_source: src_p,
        }],
        2 => vec![
            TeamSpec {
                policy: RotationPolicy::Step90,
                team_threads: 1,
                init_source: src_p,
            },
            TeamSpec {
                policy: RotationPolicy::Step90,
                team_threads: 1,
                init_source: src_m,
            },
        ],
        3 => {
            if large_n {
                vec![
                    TeamSpec {
                        policy: RotationPolicy::Step90,
                        team_threads: 1,
                        init_source: src_p,
                    },
                    TeamSpec {
                        policy: RotationPolicy::Step90,
                        team_threads: 1,
                        init_source: src_m,
                    },
                    TeamSpec {
                        policy: RotationPolicy::Axis4,
                        team_threads: 1,
                        init_source: InitSource::Blf,
                    },
                ]
            } else {
                vec![
                    TeamSpec {
                        policy: RotationPolicy::Step90,
                        team_threads: 2,
                        init_source: src_p,
                    },
                    TeamSpec {
                        policy: RotationPolicy::Axis4,
                        team_threads: 1,
                        init_source: src_m,
                    },
                ]
            }
        }
        4 => {
            let third_pol = if has_concave {
                RotationPolicy::Axis8
            } else {
                RotationPolicy::Axis4
            };
            if large_n {
                vec![
                    TeamSpec {
                        policy: RotationPolicy::Step90,
                        team_threads: 1,
                        init_source: src_p,
                    },
                    TeamSpec {
                        policy: RotationPolicy::Step90,
                        team_threads: 1,
                        init_source: InitSource::Blf,
                    },
                    TeamSpec {
                        policy: RotationPolicy::Step90,
                        team_threads: 1,
                        init_source: if has_clusters { InitSource::MultilevelMelt } else { src_p },
                    },
                    TeamSpec {
                        policy: if has_clusters { RotationPolicy::Continuous3D } else { third_pol },
                        team_threads: 1,
                        init_source: if has_clusters {
                            InitSource::MultilevelMelt
                        } else if has_tiles && has_concave {
                            InitSource::Periodic
                        } else {
                            InitSource::Blf
                        },
                    },
                ]
            } else if !has_tiles && !has_clusters {
                vec![
                    TeamSpec {
                        policy: RotationPolicy::Step90,
                        team_threads: 3,
                        init_source: InitSource::Blf,
                    },
                    TeamSpec {
                        policy: third_pol,
                        team_threads: 1,
                        init_source: InitSource::Blf,
                    },
                ]
            } else {
                vec![
                    TeamSpec {
                        policy: RotationPolicy::Step90,
                        team_threads: 2,
                        init_source: if has_tiles { InitSource::Periodic } else { InitSource::Blf },
                    },
                    TeamSpec {
                        policy: RotationPolicy::Step90,
                        team_threads: 1,
                        init_source: src_m,
                    },
                    TeamSpec {
                        policy: if has_clusters { RotationPolicy::Continuous3D } else { third_pol },
                        team_threads: 1,
                        init_source: if has_clusters {
                            InitSource::MultilevelMelt
                        } else if has_tiles && has_concave {
                            InitSource::Periodic
                        } else {
                            InitSource::Blf
                        },
                    },
                ]
            }
        }
        w => {
            if !large_n {
                // Preserve coop=3 Step90 steepest-descent strength (prevents small/medium-N regression)
                // while guaranteeing BOTH Continuous3D+Periodic (tile#0!) AND Continuous3D+MultilevelMelt.
                let mut teams = Vec::new();
                let axis4_t = if w >= 11 { 2 } else { 1 };
                let has_axis8 = w >= 7;
                let reserved = 2 + axis4_t + usize::from(has_axis8);
                let step90_t = w.saturating_sub(reserved);
                push_split_teams(
                    &mut teams,
                    RotationPolicy::Step90,
                    step90_t,
                    3,
                    has_tiles,
                    true,
                );
                if has_clusters {
                    let step90_count = teams.len();
                    if step90_count >= 2 && has_tiles {
                        teams[1].init_source = InitSource::MultilevelMelt;
                    } else if step90_count >= 1 && !has_tiles {
                        teams[0].init_source = InitSource::MultilevelMelt;
                    }
                }
                teams.push(TeamSpec {
                    policy: RotationPolicy::Axis4,
                    team_threads: axis4_t,
                    init_source: src_p,
                });
                if has_axis8 {
                    teams.push(TeamSpec {
                        policy: RotationPolicy::Axis8,
                        team_threads: 1,
                        init_source: if has_clusters {
                            InitSource::MultilevelMelt
                        } else {
                            src_p
                        },
                    });
                }
                teams.push(TeamSpec {
                    policy: RotationPolicy::Continuous3D,
                    team_threads: 1,
                    init_source: src_p,
                });
                teams.push(TeamSpec {
                    policy: RotationPolicy::Continuous3D,
                    team_threads: 1,
                    init_source: src_m,
                });
                teams
            } else if total_pieces <= 850 {
                // Tier 2 (451..=850 pieces): balanced 10-island diversity (Continuous3D + Axis4 + Step90 + Axis8).
                let mut teams = Vec::with_capacity(w);
                let pattern: [(RotationPolicy, InitSource); 10] = [
                    (RotationPolicy::Continuous3D, src_p),
                    (RotationPolicy::Continuous3D, src_m),
                    (RotationPolicy::Continuous3D, src_m),
                    (RotationPolicy::Axis4, src_p),
                    (RotationPolicy::Axis4, src_m),
                    (RotationPolicy::Step90, src_p),
                    (RotationPolicy::Step90, src_m),
                    (RotationPolicy::Axis8, src_p),
                    (RotationPolicy::Continuous3D, InitSource::Blf),
                    (RotationPolicy::Step90, InitSource::Blf),
                ];
                for i in 0..w {
                    let (policy, init_source) = pattern[i % pattern.len()];
                    teams.push(TeamSpec {
                        policy,
                        team_threads: 1,
                        init_source,
                    });
                }
                teams
            } else {
                // Tier 3 (> 850 pieces): fast orthogonal-majority 10-island portfolio (3.5x higher sweep throughput).
                let mut teams = Vec::with_capacity(w);
                let huge_pattern: [(RotationPolicy, InitSource); 10] = [
                    (RotationPolicy::Step90, src_p),
                    (RotationPolicy::Step90, src_m),
                    (RotationPolicy::Step90, src_p),
                    (RotationPolicy::Step90, src_m),
                    (RotationPolicy::Step90, InitSource::Blf),
                    (RotationPolicy::Axis4, src_p),
                    (RotationPolicy::Axis4, src_m),
                    (RotationPolicy::Axis8, src_p),
                    (RotationPolicy::Continuous3D, src_m),
                    (RotationPolicy::Continuous3D, src_p),
                ];
                for i in 0..w {
                    let (policy, init_source) = huge_pattern[i % huge_pattern.len()];
                    teams.push(TeamSpec {
                        policy,
                        team_threads: 1,
                        init_source,
                    });
                }
                teams
            }
        }
    };

    // For w == 4 only (w >= 5 already explicitly assigns balanced Periodic + MultilevelMelt + Blf).
    if has_clusters && num_threads == 4 && !teams.iter().any(|t| t.init_source == InitSource::MultilevelMelt) {
        if let Some(t) = teams.iter_mut().find(|t| t.policy == RotationPolicy::Continuous3D) {
            t.init_source = InitSource::MultilevelMelt;
        }
    }
    teams
}

/// Shape-agnostic guard deciding whether a failed Wave-1 search warrants a capped
/// diversified Wave-2 basin restart: only fires when `n_try` has genuinely packable area
/// (`raw_util <= 85.5%` and `eff_util <= 88.0%`) and ample remaining budget (`>= 35s`),
/// guaranteeing 0.0s overhead on saturated (>85.5%) files and short-timeout runs.
#[inline]
pub fn should_trigger_wave2(raw_util: f64, eff_util: f64, remaining: Duration) -> bool {
    raw_util.is_finite()
        && eff_util.is_finite()
        && raw_util <= 0.855
        && eff_util <= 0.880
        && remaining >= Duration::from_secs(35)
}

/// Rigid 180-degree rotation of a layout around `(orig_w/2, w_jagua/2)` (0% reflection):
/// moves the previously frozen left bulk to the right tail so `repack_tail_blf` and GLS
/// can attack the opposite end of the strip in a genuinely distinct basin.
/// ULP-resilient: retries with `+0.20` mm wall clearance / tiny boundary clamp (`< 0.05` mm)
/// and, if a micro inter-piece f32 ULP touch remains, `+0.50` mm strip + 20-step relaxation.
pub fn rotate_solution_180(
    pre: &PreprocessedProblem,
    instance: &SPInstance,
    sol: &SPSolution,
    cache: &PieceOrientCache,
) -> Option<(SPSolution, f32)> {
    let orig_w = sol.strip_width();
    let w_jagua = pre.w_jagua_case_a();
    if !orig_w.is_finite() || orig_w <= 1.0 {
        return None;
    }
    let mut src = SPProblem::new(instance.clone()).ok()?;
    src.restore(sol);

    let raw_items: Vec<(usize, f32, f32, f32)> = src
        .layout()
        .placed_items()
        .values()
        .map(|pi| {
            let dt = pi.d_transf();
            let (tx, ty) = dt.translation();
            let new_th = (dt.rotation() + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU);
            (pi.item().idx(), new_th, tx, ty)
        })
        .collect();

    // Attempt 0: exact rigid 180-deg rotation at `orig_w`.
    let mut dst = SPProblem::new(instance.clone()).ok()?;
    dst.change_strip_width(orig_w).ok()?;
    for &(tidx, new_th, tx, ty) in &raw_items {
        dst.place_item(SPPlacement {
            item_idx: tidx,
            d_transf: DTransformation::new(new_th, (orig_w - tx, w_jagua - ty)),
        });
    }
    if dst.layout().is_collision_free() {
        return Some((dst.save(), orig_w));
    }

    // Retry A: +0.20 mm wall ULP clearance (`new_tx = orig_w + 0.10 - tx`) + tiny wall clamp (<0.05 mm).
    let strip_w_a = orig_w + 0.20;
    let mut dst_a = SPProblem::new(instance.clone()).ok()?;
    dst_a.change_strip_width(strip_w_a).ok()?;
    for &(tidx, new_th, tx, ty) in &raw_items {
        let rb = rotated_bbox_fast(instance.item(tidx).shape_cd().as_ref(), new_th);
        let mut rx = orig_w + 0.10 - tx;
        let mut ry = w_jagua - ty;
        let x_min = rx + rb.x_min;
        let x_max = rx + rb.x_max;
        if x_min < 1e-3 && x_min > -0.05 {
            rx += 1e-3 - x_min;
        } else if x_max > strip_w_a - 1e-3 && x_max < strip_w_a + 0.05 {
            rx -= x_max - (strip_w_a - 1e-3);
        }
        let y_min = ry + rb.y_min;
        let y_max = ry + rb.y_max;
        if y_min < 1e-3 && y_min > -0.05 {
            ry += 1e-3 - y_min;
        } else if y_max > w_jagua - 1e-3 && y_max < w_jagua + 0.05 {
            ry -= y_max - (w_jagua - 1e-3);
        }
        dst_a.place_item(SPPlacement {
            item_idx: tidx,
            d_transf: DTransformation::new(new_th, (rx, ry)),
        });
    }
    if dst_a.layout().is_collision_free() {
        return Some((dst_a.save(), strip_w_a));
    }

    // Retry B: exact-CDE micro-nudge repair on colliding items (handles flat-edge f32 ULP touches
    // where inscribed poles have 0 overlap), ordered right-to-left into the +0.40 mm right slack.
    let strip_w_b = orig_w + 0.50;
    dst_a.change_strip_width(strip_w_b).ok()?;
    let collect_colliding = |prob: &SPProblem| -> Vec<(PItemKey, f32)> {
        let layout = prob.layout();
        let cde = layout.cde();
        let mut out = Vec::new();
        for (hkey, haz) in cde.hazards_map() {
            if let BasicHazardEntity::PlacedItem { pk, .. } = haz.entity() {
                let pi = &layout.placed_items()[pk];
                if cde.detect_poly_collision(pi.shape(), &hkey) {
                    out.push((pk, pi.shape().bbox().x_max));
                }
            }
        }
        out
    };

    const OFFSETS: [f32; 7] = [0.0, 0.02, 0.08, 0.25, -0.02, -0.08, -0.25];
    for pass in 0..2 {
        let mut colliding = collect_colliding(&dst_a);
        if colliding.is_empty() {
            return Some((dst_a.save(), dst_a.strip_width()));
        }
        if pass == 0 {
            colliding.sort_by(|a, b| b.1.total_cmp(&a.1));
        } else {
            colliding.sort_by(|a, b| a.1.total_cmp(&b.1));
        }
        for (pk, _) in colliding {
            let Some(pi) = dst_a.layout().placed_items().get(pk) else {
                continue;
            };
            let tidx = pi.item().idx();
            let cur_dt = pi.d_transf();
            let th = cur_dt.rotation();
            let (ox, oy) = cur_dt.translation();
            let base_shape = instance.item(tidx).shape_cd();
            let rb = rotated_bbox_fast(base_shape.as_ref(), th);
            let Some((tx_min, tx_max, ty_min, ty_max)) = translation_bounds(rb, strip_w_b, w_jagua)
            else {
                continue;
            };
            dst_a.remove_item(pk);
            let mut scratch = base_shape.as_ref().clone();
            let mut chosen = cur_dt;
            let cde = dst_a.layout().cde();
            'nudge: for &dx in &OFFSETS {
                let nx = (ox + dx).clamp(tx_min, tx_max);
                for &dy in &OFFSETS {
                    let ny = (oy + dy).clamp(ty_min, ty_max);
                    let cand_dt = DTransformation::new(th, (nx, ny));
                    let tr = cand_dt.compose();
                    if cde.detect_surrogate_collision(base_shape.surrogate(), &tr, &NoFilter) {
                        continue;
                    }
                    scratch.transform_from(base_shape.as_ref(), &tr);
                    if !cde.detect_poly_collision(&scratch, &NoFilter) {
                        chosen = cand_dt;
                        break 'nudge;
                    }
                }
            }
            dst_a.place_item(SPPlacement {
                item_idx: tidx,
                d_transf: chosen,
            });
        }
        if dst_a.layout().is_collision_free() {
            return Some((dst_a.save(), dst_a.strip_width()));
        }
    }

    // Retry C: if <= 16 items still collide after micro-nudges, repack just those via exact CDE BLF.
    let rem_colliding = collect_colliding(&dst_a);
    if !rem_colliding.is_empty() && rem_colliding.len() <= 16 {
        for (pk, _) in rem_colliding {
            dst_a.remove_item(pk);
        }
        if dst_a.layout().is_collision_free()
            && dst_a.change_strip_width(orig_w + 2.0).is_ok()
            && let Ok(Some((rep_sol, rep_w))) = construct_blf_remaining(
                pre,
                &mut dst_a,
                cache,
                OrderStrategy::AreaDesc,
                VerticalBias::BottomLeft,
                BlfObjective::MinXMax,
                Some(Instant::now() + Duration::from_millis(80)),
            )
            && dst_a.item_demand_qtys().iter().all(|&q| q == 0)
            && dst_a.layout().is_collision_free()
            && rep_w <= orig_w + 2.5
        {
            return Some((rep_sol, rep_w));
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn run_gls_wave(
    pre: &PreprocessedProblem,
    shared_inst: &SPInstance,
    teams: &[TeamSpec],
    team_inits: Vec<SPSolution>,
    step90_cache: &PieceOrientCache,
    axis4_cache: &PieceOrientCache,
    axis8_cache: Option<&PieceOrientCache>,
    base_seed: u64,
    enable_relax: bool,
    wave_deadline: Instant,
    progress: &GlobalLevelProgress,
    n_try: usize,
) -> Option<(SolutionOutput, CheckReport)> {
    let solved_flag = Arc::new(AtomicBool::new(false));
    let winner: Mutex<Option<(SolutionOutput, CheckReport)>> = Mutex::new(None);
    let team_errors: Mutex<Vec<String>> = Mutex::new(Vec::new());

    std::thread::scope(|scope| {
        for (tid, (spec, init_sol)) in teams.iter().zip(team_inits.into_iter()).enumerate() {
            let solved_flag = &solved_flag;
            let winner = &winner;
            let team_errors = &team_errors;
            let allow_elite_follow =
                (tid + 1 == teams.len()) && teams.len() >= 5 && spec.team_threads == 1;
            let allow_razor_rally = (tid == 1 && spec.team_threads >= 2)
                || ((tid >= teams.len() / 2) && teams.len() >= 4 && spec.team_threads == 1);

            scope.spawn(move || {
                let _cancel_guard = bind_cancel_flag(Some(Arc::clone(solved_flag)));
                let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                    || -> Result<()> {
                        if solved_flag.load(Ordering::Acquire) || Instant::now() >= wave_deadline {
                            return Ok(());
                        }
                        let run_policy = spec.policy;
                        let run_cache = match run_policy {
                            RotationPolicy::Step90 => step90_cache,
                            RotationPolicy::Axis4 => axis4_cache,
                            RotationPolicy::Axis8 | RotationPolicy::Continuous3D => {
                                axis8_cache.unwrap_or(step90_cache)
                            }
                        };
                        let team_seed = base_seed
                            .wrapping_add((n_try as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15))
                            ^ ((tid as u64)
                                .wrapping_add(1)
                                .wrapping_mul(0xBF58_476D_1CE4_E5B9));

                        if let Some((out, rep)) = run_gls_team(
                            pre,
                            shared_inst,
                            init_sol,
                            run_cache,
                            run_policy,
                            spec.team_threads,
                            tid,
                            team_seed,
                            enable_relax,
                            allow_elite_follow,
                            allow_razor_rally,
                            wave_deadline,
                            solved_flag.as_ref(),
                            progress,
                            n_try,
                        )? {
                            let mut guard = winner.lock().unwrap_or_else(|p| p.into_inner());
                            if guard.is_none() {
                                *guard = Some((out, rep));
                            }
                            solved_flag.store(true, Ordering::Release);
                        }
                        Ok(())
                    },
                ));

                match res {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => {
                        team_errors
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .push(e.to_string());
                    }
                    Err(payload) => {
                        let msg = payload
                            .downcast_ref::<&str>()
                            .copied()
                            .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                            .unwrap_or("unknown panic");
                        team_errors
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .push(format!("panic: {msg}"));
                    }
                }
            });
        }
    });

    for msg in team_errors.into_inner().unwrap_or_else(|p| p.into_inner()) {
        eprintln!("WARNING: team failed at n={n_try}: {msg}");
    }
    winner.into_inner().unwrap_or_else(|p| p.into_inner())
}

fn solution_max_x(pre: &PreprocessedProblem, sol: &SolutionOutput) -> f32 {
    let mut max_x = 0.0_f64;
    for pl in &sol.placements {
        if let Some(ref verts) = pl.vertices {
            for &[x, _] in verts {
                if x > max_x {
                    max_x = x;
                }
            }
        } else if let Some([cx, _]) = pl.center
            && let Some(&idx) = pre.piece_index_by_id.get(&pl.piece_id)
            && let crate::model::PieceShape::Circle { radius } = pre.pieces[idx].shape
        {
            let x = cx + radius;
            if x > max_x {
                max_x = x;
            }
        }
    }
    max_x as f32
}

/// Level 2 Solver orchestrator (v2.1):
/// Step 1 (Fast Constructive Placer) -> Step 2 (Ghost-Interlocked Periodic Tile, n_UB_eff >= 12)
/// -> Step 3 (Cooperative GLS v2 Teams with Step90 + Axis4/Axis8/Continuous3D),
/// always holding a CheckerF64-verified fallback.
pub fn solve(pre: &PreprocessedProblem, cfg: &SolverConfig) -> Result<SolveResult> {
    let start = Instant::now();
    let reserve = Duration::from_millis(1500).min(cfg.time_limit.mul_f64(0.15));
    let search_deadline = start + cfg.time_limit.saturating_sub(reserve);

    if pre.has_impossible_piece || pre.n_ub_eff == 0 {
        let empty = SolutionOutput {
            placements: Vec::new(),
        };
        let report = verify_solution(&pre.input, &empty, &CheckerConfig::official());
        ensure!(
            report.valid,
            "Empty solution for impossible problem failed CheckerF64"
        );
        flush_checkpoint(cfg, &empty);
        return Ok(SolveResult {
            solution: empty,
            report,
            elapsed: start.elapsed(),
            n_lbf: 0,
            history: vec![(0, 0.0)],
        });
    }

    let mut init = find_initial_n0(pre, search_deadline, cfg.threads)?;
    let n_lbf = init.best_n;
    let mut best_n = init.best_n;
    let mut best_solution = init.best_solution;
    let mut best_report = init.best_report;
    let mut history: Vec<(usize, f64)> = vec![(0, 0.0)];
    if best_n > 0 {
        history.push((best_n, start.elapsed().as_secs_f64()));
    }

    let sheet_diag = pre.input.l.hypot(pre.input.w);
    let sheet_min_dim = pre.input.l.min(pre.input.w);
    let provably_unplaceable = pre.pieces.iter().enumerate().any(|(idx, p)| {
        let circle_too_big = matches!(
            p.shape,
            crate::model::PieceShape::Circle { radius } if 2.0 * radius > sheet_min_dim + 1e-6
        );
        let diag_too_big = p.diameter > sheet_diag + 1e-6;
        let no_valid_angle = init.step90_cache.angles_by_type[idx].is_empty()
            && init.axis4_cache.angles_by_type[idx].is_empty();
        circle_too_big || diag_too_big || no_valid_angle
    });

    if !cfg.enable_gls
        || best_n >= pre.n_ub_eff
        || (best_n == 0 && provably_unplaceable)
    {
        ensure!(best_report.valid, "Initial constructive solution failed CheckerF64");
        flush_checkpoint(cfg, &best_solution);
        return Ok(SolveResult {
            solution: best_solution,
            report: best_report,
            elapsed: start.elapsed(),
            n_lbf,
            history,
        });
    }
    flush_checkpoint(cfg, &best_solution);

    let cde_cfg = default_cde_config();
    let l_target = pre.l_target_case_a();
    let num_threads = cfg.threads.max(1);
    let has_concave = pre.pieces.iter().any(|p| p.solidity < 0.7);
    let total_ch_area: f64 = pre
        .pieces
        .iter()
        .map(|p| {
            let hull = if p.solidity > 0.0 {
                p.area / p.solidity
            } else {
                p.area
            };
            (p.quantity as f64) * hull
        })
        .sum();
    let weighted_solidity = if total_ch_area > 0.0 {
        (pre.a_set / total_ch_area).min(1.0)
    } else {
        1.0
    };

    'search: {
        let probe_inst = match pre.build_jagua_instance_from_items(
            &init.base_items,
            1,
            l_target,
            cde_cfg,
        ) {
            Ok(inst) => inst,
            Err(e) => {
                eprintln!("WARNING: failed to build probe instance: {e}");
                break 'search;
            }
        };
        let axis8_cache = if num_threads >= 3 || has_concave || cfg.enable_multilevel {
            Some(PieceOrientCache::build(
                pre,
                &probe_inst,
                RotationPolicy::Axis8,
            ))
        } else {
            None
        };

        // Step 2: Parallel Step 2A (Periodic Tile) + Step 2B/2C (Multilevel Coarsen + Cluster BLF).
        let rem_step2 = search_deadline.saturating_duration_since(Instant::now());
        let run_periodic =
            cfg.enable_periodic && pre.n_ub_eff >= 6 && rem_step2 > Duration::from_secs(4);
        let run_multilevel =
            cfg.enable_multilevel && pre.n_ub_eff >= 2 && rem_step2 > Duration::from_secs(2);

        let mut tile_pool = Vec::new();
        let mut cluster_pool = Vec::new();
        let mut cached_cluster_next_sol: Option<(usize, SPSolution)> = None;

        if run_periodic || run_multilevel {
            let step2_cap_s = if pre.n_ub_eff <= 9 {
                2.0
            } else if pre.n_ub_eff <= 14 {
                2.8
            } else if has_concave || weighted_solidity < 0.88 {
                5.6
            } else {
                4.6
            };
            let step2_budget = Duration::from_secs_f64(
                (cfg.time_limit.as_secs_f64() * 0.14).clamp(1.2, step2_cap_s),
            )
            .min(rem_step2.mul_f64(0.25));
            let (p_threads, m_threads) = if run_periodic && run_multilevel {
                if num_threads >= 6 {
                    (4, (num_threads - 4).clamp(2, 8))
                } else if num_threads >= 4 {
                    (3, 2)
                } else {
                    (num_threads.max(1), 1)
                }
            } else {
                (num_threads.max(1), num_threads.clamp(1, 8))
            };
            let p_budget = if pre.n_ub_eff <= 9 {
                step2_budget.min(Duration::from_millis(1700))
            } else if pre.n_ub_eff <= 14 {
                step2_budget.min(Duration::from_millis(2500))
            } else {
                step2_budget
            };
            let m_budget = if run_periodic {
                step2_budget
            } else {
                step2_budget.min(Duration::from_secs(3))
            };

            let step2_cancel = Arc::new(AtomicBool::new(false));
            let (p_out, m_out): (Option<Result<PeriodicWarmStartResult>>, Option<Result<MultilevelResult>>) =
                rayon::join(
                    || {
                        let _g = bind_cancel_flag(Some(Arc::clone(&step2_cancel)));
                        if run_periodic {
                            Some(build_periodic_tiles(
                                pre,
                                &init.base_items,
                                &init.step90_cache,
                                &init.axis4_cache,
                                axis8_cache.as_ref(),
                                best_n,
                                p_budget,
                                p_threads,
                                cfg.seed,
                            ))
                        } else {
                            None
                        }
                    },
                    || {
                        if run_multilevel {
                            let out = build_multilevel_clusters_and_promote(
                                pre,
                                &init.base_items,
                                axis8_cache.as_ref().unwrap_or(&init.step90_cache),
                                &init.step90_cache,
                                best_n,
                                m_budget,
                                m_threads,
                                cfg.seed ^ 0xA5A5_5A5A_F0F0_0F0F,
                            );
                            if let Ok(ref mr) = out
                                && mr
                                    .promoted_sol
                                    .as_ref()
                                    .is_some_and(|(pn, _, rep)| *pn >= pre.n_ub_eff && rep.valid)
                            {
                                step2_cancel.store(true, Ordering::Release);
                            }
                            Some(out)
                        } else {
                            None
                        }
                    },
                );

            if let Some(res) = p_out {
                match res {
                    Ok(p_res) => {
                        tile_pool = p_res.tiles;
                        if let Some((promo_n, promo_sol, promo_rep)) = p_res.promoted_sol
                            && promo_n > best_n
                            && promo_rep.valid
                        {
                            best_n = promo_n;
                            best_solution = promo_sol;
                            best_report = promo_rep;
                            history.push((best_n, start.elapsed().as_secs_f64()));
                            init.cached_next_sol = None;
                            flush_checkpoint(cfg, &best_solution);
                        }
                    }
                    Err(e) => eprintln!("WARNING: periodic warm-start failed: {e}"),
                }
            }
            if let Some(res) = m_out {
                match res {
                    Ok(m_res) => {
                        cluster_pool = m_res.templates;
                        cached_cluster_next_sol = m_res.cached_next_sol;
                        if let Some((promo_n, promo_sol, promo_rep)) = m_res.promoted_sol
                            && promo_n > best_n
                            && promo_rep.valid
                        {
                            best_n = promo_n;
                            best_solution = promo_sol;
                            best_report = promo_rep;
                            history.push((best_n, start.elapsed().as_secs_f64()));
                            init.cached_next_sol = None;
                            flush_checkpoint(cfg, &best_solution);
                        }
                    }
                    Err(e) => eprintln!("WARNING: multilevel warm-start failed: {e}"),
                }
            }
        }

        if best_n >= pre.n_ub_eff {
            break 'search;
        }

        // Inject discovered oblique pair-tiling angles (th, th+pi, th+pi/2, th+3pi/2) into enriched_cache
        // so Continuous3D / Axis8 workers sample true optimal interlocking orientations directly!
        let enriched_axis8_cache: Option<PieceOrientCache> = if !cluster_pool.is_empty() {
            let mut extra_by_type: Vec<Vec<f32>> = vec![Vec::new(); pre.pieces.len()];
            for tpl in cluster_pool.iter().take(16) {
                for m in &tpl.members {
                    let th = m.rel_dt.rotation();
                    for q in 0..4 {
                        extra_by_type[m.type_idx]
                            .push(th + (q as f32) * std::f32::consts::FRAC_PI_2);
                    }
                }
            }
            let base = axis8_cache.as_ref().unwrap_or(&init.step90_cache);
            Some(base.with_extra_angles(pre, &probe_inst, &extra_by_type))
        } else {
            None
        };
        let effective_axis8_cache = enriched_axis8_cache.as_ref().or(axis8_cache.as_ref());

        let mut cached_next_sol: Option<SPSolution> = init.cached_next_sol.take();
        let mut fail_ub: usize = pre.n_ub_eff + 1;
        let mut last_solved_w: f32 = solution_max_x(pre, &best_solution);
        let shared_ws_pool = rayon::ThreadPoolBuilder::new()
            .num_threads(num_threads.max(1))
            .build()?;

        while best_n + 1 < fail_ub && Instant::now() < search_deadline {
            let mut n_try = best_n + 1;
            if best_n >= 4
                && last_solved_w > 100.0
                && last_solved_w < l_target * 0.90
                && fail_ub == pre.n_ub_eff + 1
            {
                let est = ((best_n as f32) * (l_target / last_solved_w) * 0.96).floor() as usize;
                if est > best_n + 1 {
                    n_try = est.min(best_n + 3).min(pre.n_ub_eff);
                }
            }
            let is_jump = n_try > best_n + 1;

            if pre.util_eff(n_try) > 0.99 {
                if is_jump {
                    fail_ub = n_try;
                    continue;
                }
                break;
            }
            if cfg.enable_early_bailout && weighted_solidity < 0.955 && pre.util_eff(n_try) > 0.975 {
                if trace_enabled() {
                    eprintln!(
                        "[BAIL-DENS] skipping n_try={n_try}: util_eff={:.2}% > 97.5% (weighted_solidity={:.3})",
                        pre.util_eff(n_try) * 100.0,
                        weighted_solidity
                    );
                }
                if is_jump {
                    fail_ub = n_try;
                    continue;
                }
                break;
            }
            let rem_now = search_deadline.saturating_duration_since(Instant::now());
            if rem_now < Duration::from_millis(250) {
                break;
            }
            let level_deadline = if is_jump {
                (Instant::now() + rem_now.mul_f64(0.35)).min(search_deadline)
            } else {
                search_deadline
            };
            let level_budget_ms = level_deadline
                .saturating_duration_since(Instant::now())
                .as_millis() as u64;

            let shared_inst = match pre.build_jagua_instance_from_items(
                &init.base_items,
                n_try,
                (l_target * 1.6).max(2000.0),
                cde_cfg,
            ) {
                Ok(inst) => inst,
                Err(e) => {
                    eprintln!("WARNING: failed to build instance at n={n_try}: {e}");
                    break;
                }
            };

            let level_cluster_ws: Option<SPSolution> = cached_cluster_next_sol
                .take()
                .and_then(|(cn, sol)| if cn == n_try { Some(sol) } else { None });
            let cached_blf_sol: Option<SPSolution> = if !is_jump {
                cached_next_sol.take()
            } else {
                None
            };

            if let Some(ref csol) = level_cluster_ws
                && csol.strip_width() <= l_target
                && let Some((out, rep)) = export_and_verify_case_a(pre, csol, n_try)?
            {
                best_n = n_try;
                best_solution = out;
                best_report = rep;
                last_solved_w = solution_max_x(pre, &best_solution);
                history.push((best_n, start.elapsed().as_secs_f64()));
                flush_checkpoint(cfg, &best_solution);
                continue;
            }
            if let Some(ref bsol) = cached_blf_sol
                && bsol.strip_width() <= l_target
                && let Some((out, rep)) = export_and_verify_case_a(pre, bsol, n_try)?
            {
                best_n = n_try;
                best_solution = out;
                best_report = rep;
                last_solved_w = solution_max_x(pre, &best_solution);
                history.push((best_n, start.elapsed().as_secs_f64()));
                flush_checkpoint(cfg, &best_solution);
                continue;
            }

            let total_pieces = n_try * pre.pieces_per_set;

            // Phase 3A: Parallel Multi-Family Warm-Start Pool (Multilevel + Periodic + BLF + Tail-Repack).
            // Never pass 72-angle enriched_axis8_cache into singleton BLF backfill on large-N files!
            let raw_singleton_cache = if total_pieces > 600 {
                &init.step90_cache
            } else {
                axis8_cache.as_ref().unwrap_or(&init.step90_cache)
            };

            #[derive(Clone, Copy)]
            enum WsTask {
                ClusterMode(usize),
                PeriodicTile(usize),
                PureBlf(bool),
            }

            let mut ws_tasks: Vec<WsTask> = Vec::new();
            if !cluster_pool.is_empty() {
                let has_hetero = cluster_pool.iter().any(|t| !t.is_homogeneous);
                let cl_modes: &[usize] = match (level_cluster_ws.is_some(), has_hetero) {
                    (true, true) => &[5, 4, 3, 1, 2],
                    (true, false) => &[5, 4, 3, 1],
                    (false, true) => &[0, 5, 4, 3, 1, 2],
                    (false, false) => &[0, 5, 4, 3, 1],
                };
                for &m in cl_modes {
                    ws_tasks.push(WsTask::ClusterMode(m));
                }
            }
            for tile_idx in 0..tile_pool.len().min(4) {
                ws_tasks.push(WsTask::PeriodicTile(tile_idx));
            }
            if cached_blf_sol.is_none() {
                ws_tasks.push(WsTask::PureBlf(false));
            }
            ws_tasks.push(WsTask::PureBlf(true));

            let max_ws_ms: u64 = if total_pieces > 800 {
                9_500
            } else if total_pieces > 450 {
                6_200
            } else {
                3_600
            };
            let ws_budget = rem_now
                .mul_f64(0.22)
                .clamp(Duration::from_millis(1200), Duration::from_millis(max_ws_ms));
            let ws_deadline = (Instant::now() + ws_budget).min(level_deadline);
            let ws_solved = Arc::new(AtomicBool::new(false));
            let ws_promo: Mutex<Option<(SolutionOutput, CheckReport)>> = Mutex::new(None);

            let ws_outputs: Vec<(InitSource, Option<(SPSolution, f32)>)> = shared_ws_pool.install(|| {
                ws_tasks
                    .par_iter()
                    .map(|&task| {
                        let _guard = bind_cancel_flag(Some(Arc::clone(&ws_solved)));
                        if ws_solved.load(Ordering::Acquire) || Instant::now() >= ws_deadline {
                            let fam = match task {
                                WsTask::ClusterMode(_) => InitSource::MultilevelMelt,
                                WsTask::PeriodicTile(_) => InitSource::Periodic,
                                WsTask::PureBlf(_) => InitSource::Blf,
                            };
                            return (fam, None);
                        }
                        match task {
                            WsTask::ClusterMode(m) => {
                                let sc = if m == 0 || m >= 3 {
                                    raw_singleton_cache
                                } else {
                                    &init.step90_cache
                                };
                                let got = construct_cluster_blf(
                                    pre,
                                    &init.base_items,
                                    &cluster_pool,
                                    sc,
                                    n_try,
                                    None,
                                    m,
                                    Some(ws_deadline),
                                )
                                .ok()
                                .flatten()
                                .map(|(s, w, _)| (s, w));
                                if let Some((ref sol, w)) = got
                                    && w <= l_target
                                    && let Ok(Some((out, rep))) =
                                        export_and_verify_case_a(pre, sol, n_try)
                                {
                                    let mut g = ws_promo.lock().unwrap_or_else(|p| p.into_inner());
                                    if g.is_none() {
                                        *g = Some((out, rep));
                                    }
                                    ws_solved.store(true, Ordering::Release);
                                }
                                (InitSource::MultilevelMelt, got)
                            }
                            WsTask::PeriodicTile(tidx) => {
                                let tile = &tile_pool[tidx];
                                let t_cache = match tile.policy {
                                    RotationPolicy::Step90 => &init.step90_cache,
                                    RotationPolicy::Axis4 => &init.axis4_cache,
                                    RotationPolicy::Axis8 | RotationPolicy::Continuous3D => {
                                        raw_singleton_cache
                                    }
                                };
                                let got = build_warm_start_from_tile(
                                    pre,
                                    &shared_inst,
                                    tile,
                                    n_try,
                                    t_cache,
                                    tile.policy,
                                    OrderStrategy::ConvexHullAreaDesc,
                                    VerticalBias::BottomLeft,
                                    Some(ws_deadline),
                                )
                                .ok()
                                .flatten();
                                if let Some((ref sol, w)) = got
                                    && w <= l_target
                                    && let Ok(Some((out, rep))) =
                                        export_and_verify_case_a(pre, sol, n_try)
                                {
                                    let mut g = ws_promo.lock().unwrap_or_else(|p| p.into_inner());
                                    if g.is_none() {
                                        *g = Some((out, rep));
                                    }
                                    ws_solved.store(true, Ordering::Release);
                                }
                                (InitSource::Periodic, got)
                            }
                            WsTask::PureBlf(use_axis4) => {
                                let (b_cache, ord, bias) = if use_axis4 {
                                    (
                                        &init.axis4_cache,
                                        OrderStrategy::AreaDesc,
                                        VerticalBias::Alternating,
                                    )
                                } else {
                                    (
                                        &init.step90_cache,
                                        OrderStrategy::ConvexHullAreaDesc,
                                        VerticalBias::BottomLeft,
                                    )
                                };
                                let got = construct_blf_layout(
                                    pre,
                                    &shared_inst,
                                    b_cache,
                                    ord,
                                    bias,
                                    BlfObjective::MinXMax,
                                    None,
                                    Some(ws_deadline),
                                )
                                .ok()
                                .flatten();
                                if let Some((ref sol, w)) = got
                                    && w <= l_target
                                    && let Ok(Some((out, rep))) =
                                        export_and_verify_case_a(pre, sol, n_try)
                                {
                                    let mut g = ws_promo.lock().unwrap_or_else(|p| p.into_inner());
                                    if g.is_none() {
                                        *g = Some((out, rep));
                                    }
                                    ws_solved.store(true, Ordering::Release);
                                }
                                (InitSource::Blf, got)
                            }
                        }
                    })
                    .collect()
            });

            if let Some((out, rep)) = ws_promo.into_inner().unwrap_or_else(|p| p.into_inner()) {
                best_n = n_try;
                best_solution = out;
                best_report = rep;
                last_solved_w = solution_max_x(pre, &best_solution);
                history.push((best_n, start.elapsed().as_secs_f64()));
                flush_checkpoint(cfg, &best_solution);
                continue;
            }

            let mut m_cands: Vec<(SPSolution, f32)> = Vec::new();
            let mut p_cands: Vec<(SPSolution, f32)> = Vec::new();
            let mut b_cands: Vec<(SPSolution, f32)> = Vec::new();
            let step2_cluster_w: Option<f32> = level_cluster_ws.as_ref().map(|s| s.strip_width());
            if let Some(csol) = level_cluster_ws {
                let cw = csol.strip_width();
                m_cands.push((csol, cw));
            }
            if let Some(bsol) = cached_blf_sol {
                let bw = bsol.strip_width();
                b_cands.push((bsol, bw));
            }
            for (fam, opt) in ws_outputs {
                if let Some((sol, w)) = opt {
                    match fam {
                        InitSource::MultilevelMelt => m_cands.push((sol, w)),
                        InitSource::Periodic => p_cands.push((sol, w)),
                        InitSource::Blf => b_cands.push((sol, w)),
                    }
                }
            }

            let sort_dedup = |v: &mut Vec<(SPSolution, f32)>| {
                v.sort_by(|a, b| a.1.total_cmp(&b.1));
                let mut dedup: Vec<(SPSolution, f32)> = Vec::with_capacity(v.len());
                for item in v.drain(..) {
                    if !dedup.iter().any(|e| (e.1 - item.1).abs() < 2.0) {
                        dedup.push(item);
                    }
                }
                *v = dedup;
            };
            sort_dedup(&mut m_cands);
            sort_dedup(&mut p_cands);
            sort_dedup(&mut b_cands);

            // Apply fast Tail-End Local Repack on #1 Periodic candidate (and #1 Cluster candidate if fresh).
            let mut repack_promoted: Option<(SolutionOutput, CheckReport)> = None;
            if let Some((psol, pw)) = p_cands.first_mut()
                && *pw > l_target
                && *pw <= l_target * 1.13
                && Instant::now() < level_deadline
                && let Ok(Some((rp_sol, rp_w))) = shared_ws_pool.install(|| {
                    repack_tail_blf(
                        pre,
                        &init.base_items,
                        psol,
                        n_try,
                        raw_singleton_cache,
                        Some(level_deadline),
                    )
                })
            {
                if trace_enabled() {
                    eprintln!(
                        "[WS-POOL] periodic tail-repack n={n_try} {:.1} -> {:.1} (-{:.1} mm)",
                        *pw,
                        rp_w,
                        *pw - rp_w
                    );
                }
                *psol = rp_sol;
                *pw = rp_w;
                if *pw <= l_target
                    && let Some(ver) = export_and_verify_case_a(pre, psol, n_try)?
                {
                    repack_promoted = Some(ver);
                }
            }
            if repack_promoted.is_none()
                && let Some((msol, mw)) = m_cands.first_mut()
                && step2_cluster_w.is_none_or(|sw| (*mw - sw).abs() > 0.5)
                && *mw > l_target
                && *mw <= l_target * 1.13
                && Instant::now() < level_deadline
                && let Ok(Some((rp_sol, rp_w))) = shared_ws_pool.install(|| {
                    repack_tail_blf(
                        pre,
                        &init.base_items,
                        msol,
                        n_try,
                        raw_singleton_cache,
                        Some(level_deadline),
                    )
                })
            {
                if trace_enabled() {
                    eprintln!(
                        "[WS-POOL] cluster tail-repack n={n_try} {:.1} -> {:.1} (-{:.1} mm)",
                        *mw,
                        rp_w,
                        *mw - rp_w
                    );
                }
                *msol = rp_sol;
                *mw = rp_w;
                if *mw <= l_target
                    && let Some(ver) = export_and_verify_case_a(pre, msol, n_try)?
                {
                    repack_promoted = Some(ver);
                }
            }
            if let Some((out, rep)) = repack_promoted {
                best_n = n_try;
                best_solution = out;
                best_report = rep;
                last_solved_w = solution_max_x(pre, &best_solution);
                history.push((best_n, start.elapsed().as_secs_f64()));
                flush_checkpoint(cfg, &best_solution);
                continue;
            }

            // Pick global shortest warm-start `w_star` and its source family.
            let mut star_pick: Option<(InitSource, SPSolution, f32)> = None;
            for (fam, list) in [
                (InitSource::MultilevelMelt, &m_cands),
                (InitSource::Periodic, &p_cands),
                (InitSource::Blf, &b_cands),
            ] {
                if let Some((sol, w)) = list.first()
                    && star_pick.as_ref().is_none_or(|(_, _, sw)| *w < *sw)
                {
                    star_pick = Some((fam, sol.clone(), *w));
                }
            }
            let Some((star_fam, star_sol, star_w)) = star_pick else {
                if is_jump {
                    fail_ub = n_try;
                    continue;
                }
                break;
            };

            if trace_enabled() {
                eprintln!(
                    "[WS-POOL] n={n_try} star={star_w:.1}({star_fam:?}) M={:?} P={:?} B={:?}",
                    m_cands.iter().take(2).map(|x| x.1.round() as i32).collect::<Vec<_>>(),
                    p_cands.iter().take(2).map(|x| x.1.round() as i32).collect::<Vec<_>>(),
                    b_cands.iter().take(2).map(|x| x.1.round() as i32).collect::<Vec<_>>(),
                );
            }

            // Phase 3B: 3-Tier Team Policies + Smart Multi-Family Basin Assignment.
            let teams = assign_teams(
                num_threads,
                !p_cands.is_empty(),
                !m_cands.is_empty(),
                total_pieces,
                has_concave,
            );

            let primary_step90_tid = teams
                .iter()
                .position(|t| t.policy == RotationPolicy::Step90 && t.init_source == star_fam)
                .or_else(|| teams.iter().position(|t| t.policy == RotationPolicy::Step90));
            let secondary_step90_tid = if total_pieces > 850 {
                teams.iter().enumerate().find_map(|(i, t)| {
                    if t.policy == RotationPolicy::Step90 && Some(i) != primary_step90_tid {
                        Some(i)
                    } else {
                        None
                    }
                })
            } else {
                None
            };
            let primary_cont_tid = teams
                .iter()
                .position(|t| t.policy == RotationPolicy::Continuous3D && t.init_source == star_fam)
                .or_else(|| {
                    teams
                        .iter()
                        .position(|t| t.policy == RotationPolicy::Continuous3D)
                });

            let mut team_inits: Vec<SPSolution> = Vec::with_capacity(teams.len());
            let mut m_rank = 0usize;
            let mut p_rank = 0usize;
            let mut b_rank = 0usize;
            for (tid, spec) in teams.iter().enumerate() {
                let (mut sol, mut w) = match spec.init_source {
                    InitSource::MultilevelMelt if !m_cands.is_empty() => {
                        let pick = &m_cands[m_rank % m_cands.len()];
                        m_rank += 1;
                        pick.clone()
                    }
                    InitSource::Periodic if !p_cands.is_empty() => {
                        let pick = &p_cands[p_rank % p_cands.len()];
                        p_rank += 1;
                        pick.clone()
                    }
                    InitSource::Blf if !b_cands.is_empty() => {
                        let pick = &b_cands[b_rank % b_cands.len()];
                        b_rank += 1;
                        pick.clone()
                    }
                    _ => (star_sol.clone(), star_w),
                };

                // Rule 1: Guarantee W_star gets BOTH fast orthogonal (Step90) AND Continuous3D coverage!
                if (Some(tid) == primary_step90_tid
                    || Some(tid) == secondary_step90_tid
                    || Some(tid) == primary_cont_tid)
                    && w > star_w + 25.0
                {
                    sol = star_sol.clone();
                    w = star_w;
                }

                // Tight multi-thread guardrail when W_star is already near-target (prevents burning 30% CPU on wide Periodic).
                if spec.team_threads >= 2 && star_w <= l_target * 1.035 && w > star_w + 45.0 {
                    sol = star_sol.clone();
                    w = star_w;
                }

                // Quality Guardrail: never waste a core on a blown-up layout > 7.5% behind W_star.
                if spec.init_source != InitSource::Blf && w > star_w * 1.075 {
                    if let Some((bs, bw)) = b_cands.first()
                        && *bw <= star_w * 1.05
                    {
                        sol = bs.clone();
                    } else {
                        sol = star_sol.clone();
                    }
                }
                team_inits.push(sol);
            }

            let progress = GlobalLevelProgress::new(
                l_target,
                star_w,
                level_budget_ms,
                cfg.enable_early_bailout,
            )
            .with_total_pieces(total_pieces);

            let wave1_winner = run_gls_wave(
                pre,
                &shared_inst,
                &teams,
                team_inits,
                &init.step90_cache,
                &init.axis4_cache,
                effective_axis8_cache,
                cfg.seed,
                cfg.enable_relax,
                level_deadline,
                &progress,
                n_try,
            );

            if let Some((out, rep)) = wave1_winner {
                best_n = n_try;
                best_solution = out;
                best_report = rep;
                last_solved_w = solution_max_x(pre, &best_solution);
                history.push((best_n, start.elapsed().as_secs_f64()));
                flush_checkpoint(cfg, &best_solution);
            } else if is_jump {
                fail_ub = n_try;
            } else {
                // Upgrade #3: Conditional Wave-2 Diversified Basin Restart.
                // Fires ONLY on genuinely packable area (`raw_util <= 85.5% && eff_util <= 88.0%`)
                // with >= 35s remaining -> 0.0s overhead on saturated files.
                let rem_w2 = search_deadline.saturating_duration_since(Instant::now());
                let raw_util_try = pre.util_raw(n_try);
                let eff_util_try = pre.util_eff(n_try);
                if !should_trigger_wave2(raw_util_try, eff_util_try, rem_w2) {
                    break;
                }

                let w2_start = Instant::now();
                let wave2_cap = Duration::from_secs(24).min(rem_w2.mul_f64(0.55));
                let wave2_deadline = (w2_start + wave2_cap).min(search_deadline);
                let wave2_seed = cfg.seed
                    ^ 0x5741_5645_325F_5345
                    ^ ((n_try as u64).wrapping_mul(0x517C_C1B7_2722_0A95));
                let w2_ws_max_ms: u64 = if total_pieces > 800 {
                    5_000
                } else if total_pieces > 450 {
                    3_800
                } else {
                    2_800
                };
                let w2_ws_budget = Duration::from_millis(w2_ws_max_ms).min(wave2_cap.mul_f64(0.22));
                let w2_ws_deadline = (Instant::now() + w2_ws_budget).min(wave2_deadline);

                #[derive(Clone, Copy)]
                enum W2Task {
                    ClusterMode(usize),
                    PeriodicTile(usize),
                    PureBlf(usize),
                }
                let mut w2_tasks: Vec<W2Task> = Vec::with_capacity(14);
                if !cluster_pool.is_empty() {
                    for m in [6usize, 7, 8, 9] {
                        w2_tasks.push(W2Task::ClusterMode(m));
                    }
                }
                for tile_idx in 0..tile_pool.len().min(2) {
                    w2_tasks.push(W2Task::PeriodicTile(tile_idx));
                }
                for b_idx in 0..6usize {
                    w2_tasks.push(W2Task::PureBlf(b_idx));
                }

                let w2_ws_solved = Arc::new(AtomicBool::new(false));
                let w2_ws_promo: Mutex<Option<(SolutionOutput, CheckReport)>> = Mutex::new(None);
                let w2_outputs: Vec<Option<(SPSolution, f32)>> = shared_ws_pool.install(|| {
                    w2_tasks
                        .par_iter()
                        .map(|&task| {
                            let _guard = bind_cancel_flag(Some(Arc::clone(&w2_ws_solved)));
                            if w2_ws_solved.load(Ordering::Acquire)
                                || Instant::now() >= w2_ws_deadline
                            {
                                return None;
                            }
                            let got = match task {
                                W2Task::ClusterMode(m) => {
                                    let sc = if m == 7 || m == 9 {
                                        &init.axis4_cache
                                    } else {
                                        raw_singleton_cache
                                    };
                                    construct_cluster_blf(
                                        pre,
                                        &init.base_items,
                                        &cluster_pool,
                                        sc,
                                        n_try,
                                        None,
                                        m,
                                        Some(w2_ws_deadline),
                                    )
                                    .ok()
                                    .flatten()
                                    .map(|(s, w, _)| (s, w))
                                }
                                W2Task::PeriodicTile(tidx) => {
                                    let tile = &tile_pool[tidx];
                                    let t_cache = match tile.policy {
                                        RotationPolicy::Step90 => &init.step90_cache,
                                        RotationPolicy::Axis4 => &init.axis4_cache,
                                        RotationPolicy::Axis8 | RotationPolicy::Continuous3D => {
                                            raw_singleton_cache
                                        }
                                    };
                                    build_warm_start_from_tile(
                                        pre,
                                        &shared_inst,
                                        tile,
                                        n_try,
                                        t_cache,
                                        tile.policy,
                                        OrderStrategy::ConcaveFirst,
                                        VerticalBias::TopLeft,
                                        Some(w2_ws_deadline),
                                    )
                                    .ok()
                                    .flatten()
                                }
                                W2Task::PureBlf(idx) => {
                                    let (b_cache, ord, bias, obj) = match idx {
                                        0 => (
                                            &init.axis4_cache,
                                            OrderStrategy::ConcaveFirst,
                                            VerticalBias::TopLeft,
                                            BlfObjective::MinXMin,
                                        ),
                                        1 => (
                                            &init.axis4_cache,
                                            OrderStrategy::DiameterDesc,
                                            VerticalBias::BottomLeft,
                                            BlfObjective::MinXMin,
                                        ),
                                        2 => (
                                            raw_singleton_cache,
                                            OrderStrategy::PerimeterDesc,
                                            VerticalBias::TopLeft,
                                            BlfObjective::MinXMax,
                                        ),
                                        3 => (
                                            &init.step90_cache,
                                            OrderStrategy::Jittered(wave2_seed ^ 1),
                                            VerticalBias::TopLeft,
                                            BlfObjective::MinXMin,
                                        ),
                                        4 => (
                                            &init.axis4_cache,
                                            OrderStrategy::Jittered(wave2_seed ^ 2),
                                            VerticalBias::Alternating,
                                            BlfObjective::MinXMax,
                                        ),
                                        _ => (
                                            raw_singleton_cache,
                                            OrderStrategy::Jittered(wave2_seed ^ 3),
                                            VerticalBias::BottomLeft,
                                            BlfObjective::MinXMin,
                                        ),
                                    };
                                    construct_blf_layout(
                                        pre,
                                        &shared_inst,
                                        b_cache,
                                        ord,
                                        bias,
                                        obj,
                                        None,
                                        Some(w2_ws_deadline),
                                    )
                                    .ok()
                                    .flatten()
                                }
                            };
                            if let Some((ref sol, w)) = got
                                && w <= l_target
                                && let Ok(Some((out, rep))) =
                                    export_and_verify_case_a(pre, sol, n_try)
                            {
                                let mut g =
                                    w2_ws_promo.lock().unwrap_or_else(|p| p.into_inner());
                                if g.is_none() {
                                    *g = Some((out, rep));
                                }
                                w2_ws_solved.store(true, Ordering::Release);
                            }
                            got
                        })
                        .collect()
                });

                if let Some((out, rep)) =
                    w2_ws_promo.into_inner().unwrap_or_else(|p| p.into_inner())
                {
                    if trace_enabled() {
                        eprintln!("[WAVE-2] WS-PROMO n={n_try}");
                    }
                    best_n = n_try;
                    best_solution = out;
                    best_report = rep;
                    last_solved_w = solution_max_x(pre, &best_solution);
                    history.push((best_n, start.elapsed().as_secs_f64()));
                    flush_checkpoint(cfg, &best_solution);
                    continue;
                }

                let mut w2_pool: Vec<(SPSolution, f32)> =
                    w2_outputs.into_iter().flatten().collect();
                let w1_best_w = progress.best_w();
                if let Some((bw1, bsol1)) = progress.global_best_solution() {
                    if let Some((rot_sol, rot_w)) = rotate_solution_180(
                        pre,
                        &shared_inst,
                        &bsol1,
                        effective_axis8_cache.unwrap_or(&init.step90_cache),
                    ) {
                        w2_pool.push((rot_sol, rot_w));
                    } else if !w2_pool.iter().any(|(_, w)| *w <= bw1 + 15.0) {
                        w2_pool.push((bsol1, bw1));
                    }
                }

                w2_pool.sort_by(|a, b| a.1.total_cmp(&b.1));
                let mut w2_dedup: Vec<(SPSolution, f32)> = Vec::with_capacity(w2_pool.len());
                for item in w2_pool {
                    if !w2_dedup.iter().any(|e| (e.1 - item.1).abs() < 1.5) {
                        w2_dedup.push(item);
                    }
                }
                w2_pool = w2_dedup;

                // Fast tail-repack on top-2 distinct Wave-2 candidates (attacks both rotated W1 left-end & fresh Mode 6..9 tail).
                let mut w2_repack_promo: Option<(SolutionOutput, CheckReport)> = None;
                for (csol, cw) in w2_pool.iter_mut().take(2) {
                    if *cw > l_target
                        && *cw <= l_target * 1.13
                        && Instant::now() < wave2_deadline
                        && let Ok(Some((rp_sol, rp_w))) = shared_ws_pool.install(|| {
                            repack_tail_blf(
                                pre,
                                &init.base_items,
                                csol,
                                n_try,
                                raw_singleton_cache,
                                Some(wave2_deadline),
                            )
                        })
                    {
                        *csol = rp_sol;
                        *cw = rp_w;
                        if *cw <= l_target
                            && let Some(ver) = export_and_verify_case_a(pre, csol, n_try)?
                        {
                            w2_repack_promo = Some(ver);
                            break;
                        }
                    }
                }
                if let Some((out, rep)) = w2_repack_promo {
                    if trace_enabled() {
                        eprintln!("[WAVE-2] REPACK-PROMO n={n_try}");
                    }
                    best_n = n_try;
                    best_solution = out;
                    best_report = rep;
                    last_solved_w = solution_max_x(pre, &best_solution);
                    history.push((best_n, start.elapsed().as_secs_f64()));
                    flush_checkpoint(cfg, &best_solution);
                    continue;
                }

                w2_pool.sort_by(|a, b| a.1.total_cmp(&b.1));
                let Some(&(_, w2_star_w)) = w2_pool.first() else {
                    break;
                };
                let eff_wave2_cap = if w2_star_w <= l_target + 55.0 {
                    Duration::from_secs(30).min(rem_w2.mul_f64(0.55))
                } else {
                    wave2_cap
                };
                let wave2_deadline = (w2_start + eff_wave2_cap).min(search_deadline);
                if Instant::now() >= wave2_deadline {
                    break;
                }

                if trace_enabled() {
                    eprintln!(
                        "[WAVE-2] n={n_try} raw_util={:.2}% eff_util={:.2}% w1_best={w1_best_w:.1} w2_star={w2_star_w:.1} pool={:?} cap={:.1}s",
                        raw_util_try * 100.0,
                        eff_util_try * 100.0,
                        w2_pool.iter().take(4).map(|x| x.1.round() as i32).collect::<Vec<_>>(),
                        eff_wave2_cap.as_secs_f64(),
                    );
                }

                // Assign distinct Wave-2 basins across teams: sharpest basin gets primary Step90 + Continuous3D,
                // remaining teams spread round-robin over all viable Wave-2 basins (within +9.5%, min 4 if <= +12%).
                let mut w2_viable_len = w2_pool
                    .iter()
                    .take_while(|(_, w)| *w <= w2_star_w * 1.095)
                    .count()
                    .max(1);
                if w2_viable_len < 4 {
                    let loose_len = w2_pool
                        .iter()
                        .take(4)
                        .take_while(|(_, w)| *w <= w2_star_w * 1.12)
                        .count()
                        .max(1);
                    w2_viable_len = w2_viable_len.max(loose_len);
                }

                let mut w2_team_inits: Vec<SPSolution> = Vec::with_capacity(teams.len());
                let mut div_idx = usize::from(w2_viable_len > 1);
                for tid in 0..teams.len() {
                    let pick_i = if Some(tid) == primary_step90_tid
                        || Some(tid) == primary_cont_tid
                    {
                        0
                    } else {
                        let i = div_idx % w2_viable_len;
                        div_idx += 1;
                        i
                    };
                    w2_team_inits.push(w2_pool[pick_i].0.clone());
                }

                let w2_budget_ms = wave2_deadline
                    .saturating_duration_since(Instant::now())
                    .as_millis() as u64;
                let w2_progress = GlobalLevelProgress::new(
                    l_target,
                    w2_star_w,
                    w2_budget_ms,
                    cfg.enable_early_bailout,
                )
                .with_total_pieces(total_pieces);

                let wave2_winner = run_gls_wave(
                    pre,
                    &shared_inst,
                    &teams,
                    w2_team_inits,
                    &init.step90_cache,
                    &init.axis4_cache,
                    effective_axis8_cache,
                    wave2_seed,
                    cfg.enable_relax,
                    wave2_deadline,
                    &w2_progress,
                    n_try,
                );

                if let Some((out, rep)) = wave2_winner {
                    if trace_enabled() {
                        eprintln!("[WAVE-2] SOLVED n={n_try}");
                    }
                    best_n = n_try;
                    best_solution = out;
                    best_report = rep;
                    last_solved_w = solution_max_x(pre, &best_solution);
                    history.push((best_n, start.elapsed().as_secs_f64()));
                    flush_checkpoint(cfg, &best_solution);
                } else {
                    break;
                }
            }
        }
    }

    ensure!(best_report.valid, "Cached best solution unexpectedly invalid");
    let final_report = verify_solution(&pre.input, &best_solution, &CheckerConfig::official());
    ensure!(
        final_report.valid,
        "Final NestForge solution failed CheckerF64: {:?}",
        final_report.errors.first()
    );

    Ok(SolveResult {
        solution: best_solution,
        report: final_report,
        elapsed: start.elapsed(),
        n_lbf,
        history,
    })
}
