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
use jagua_rs::probs::spp::entities::SPSolution;

use crate::checker::{CheckReport, CheckerConfig, verify_solution};
use crate::export::write_solution_json;
use crate::model::SolutionOutput;
use crate::preprocess::{PreprocessedProblem, default_cde_config};
use crate::solver::constructive::{
    BlfObjective, OrderStrategy, PieceOrientCache, RotationPolicy, VerticalBias, bind_cancel_flag,
    construct_blf_layout, export_and_verify_case_a, find_initial_n0,
};
use crate::solver::gls::{GlobalLevelProgress, run_gls_team, trace_enabled};
use crate::solver::multilevel::{
    MultilevelResult, build_multilevel_clusters_and_promote, construct_cluster_blf,
    macro_gls_refine,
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
            } else {
                // Large-N (> 450 pieces): independent island workers maximize parallel basin diversity.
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

fn diversity_config(wid: usize, worker_seed: u64) -> (OrderStrategy, VerticalBias, BlfObjective) {
    let bias = match wid % 3 {
        0 => VerticalBias::BottomLeft,
        1 => VerticalBias::TopLeft,
        _ => VerticalBias::Alternating,
    };
    let obj = if wid % 4 == 3 {
        BlfObjective::MinXMin
    } else {
        BlfObjective::MinXMax
    };
    let order = match wid {
        0 => OrderStrategy::ConvexHullAreaDesc,
        1 => OrderStrategy::AreaDesc,
        2 => OrderStrategy::DiameterDesc,
        3 => OrderStrategy::ConcaveFirst,
        4 => OrderStrategy::PerimeterDesc,
        _ => OrderStrategy::Jittered(worker_seed ^ 0x517C_C1B7_2722_0A95),
    };
    (order, bias, obj)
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
            let step2_budget =
                Duration::from_secs_f64((cfg.time_limit.as_secs_f64() * 0.14).clamp(1.2, 9.0))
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
            let p_budget = if pre.n_ub_eff >= 25 {
                step2_budget
            } else {
                step2_budget.min(Duration::from_secs(6))
            };
            let m_budget = if run_periodic {
                step2_budget
            } else {
                step2_budget.min(Duration::from_secs(3))
            };

            let (p_out, m_out): (Option<Result<PeriodicWarmStartResult>>, Option<Result<MultilevelResult>>) =
                rayon::join(
                    || {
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
                            Some(build_multilevel_clusters_and_promote(
                                pre,
                                &init.base_items,
                                axis8_cache.as_ref().unwrap_or(&init.step90_cache),
                                &init.step90_cache,
                                best_n,
                                m_budget,
                                m_threads,
                                cfg.seed ^ 0xA5A5_5A5A_F0F0_0F0F,
                            ))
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

            // Skip redundant serial BLF when a Step 2 cluster warm-start is already available for n_try;
            // Blf teams construct in parallel inside std::thread::scope.
            let base_blf_sol = if !is_jump
                && let Some(cached) = cached_next_sol.take()
            {
                Some(cached)
            } else if level_cluster_ws.is_some() {
                None
            } else {
                match construct_blf_layout(
                    pre,
                    &shared_inst,
                    &init.step90_cache,
                    OrderStrategy::ConvexHullAreaDesc,
                    VerticalBias::BottomLeft,
                    BlfObjective::MinXMax,
                    None,
                    Some(level_deadline),
                ) {
                    Ok(opt) => opt.map(|(sol, _)| sol),
                    Err(e) => {
                        eprintln!("WARNING: base BLF failed at n={n_try}: {e}");
                        break;
                    }
                }
            };

            if let Some(ref bsol) = base_blf_sol
                && bsol.strip_width() <= l_target
            {
                match export_and_verify_case_a(pre, bsol, n_try) {
                    Ok(Some((out, rep))) => {
                        best_n = n_try;
                        best_solution = out;
                        best_report = rep;
                        last_solved_w = solution_max_x(pre, &best_solution);
                        history.push((best_n, start.elapsed().as_secs_f64()));
                        flush_checkpoint(cfg, &best_solution);
                        continue;
                    }
                    Ok(None) => {}
                    Err(e) => {
                        eprintln!("WARNING: export/verify failed at n={n_try}: {e}");
                        break;
                    }
                }
            }

            let base_blf_w = match &base_blf_sol {
                Some(bsol) => bsol.strip_width(),
                None => l_target * 1.22,
            };

            let total_pieces = n_try * pre.pieces_per_set;
            let teams = assign_teams(
                num_threads,
                !tile_pool.is_empty(),
                !cluster_pool.is_empty(),
                total_pieces,
                has_concave,
            );
            let solved_flag = Arc::new(AtomicBool::new(false));
            let init_progress_w = match (&base_blf_sol, &level_cluster_ws) {
                (Some(b), Some(c)) => b.strip_width().min(c.strip_width()),
                (Some(b), None) => b.strip_width(),
                (None, Some(c)) => c.strip_width(),
                (None, None) => f32::INFINITY,
            };
            let progress = GlobalLevelProgress::new(
                l_target,
                init_progress_w,
                level_budget_ms,
                cfg.enable_early_bailout,
            );
            let winner: Mutex<Option<(SolutionOutput, CheckReport)>> = Mutex::new(None);
            let first_blf_tid = teams.iter().position(|t| t.init_source == InitSource::Blf);
            let has_oblique_cluster = cluster_pool.iter().any(|tpl| {
                tpl.members.iter().any(|m| {
                    let r = m.rel_dt.rotation().rem_euclid(std::f32::consts::FRAC_PI_2);
                    r.min(std::f32::consts::FRAC_PI_2 - r) > 0.06
                })
            });
            let first_melt_tid = teams
                .iter()
                .position(|t| t.init_source == InitSource::MultilevelMelt);
            let team_errors: Mutex<Vec<String>> = Mutex::new(Vec::new());

            std::thread::scope(|scope| {
                for (tid, spec) in teams.iter().enumerate() {
                    let shared_inst = &shared_inst;
                    let solved_flag = &solved_flag;
                    let progress = &progress;
                    let winner = &winner;
                    let team_errors = &team_errors;
                    let tile_pool = &tile_pool;
                    let cluster_pool = &cluster_pool;
                    let base_items = &init.base_items;
                    let step90_cache = &init.step90_cache;
                    let axis4_cache = &init.axis4_cache;
                    let axis8_cache = effective_axis8_cache;
                    let base_blf_ref = &base_blf_sol;
                    let level_cluster_ws_ref = &level_cluster_ws;
                    let melt_rank = teams[..tid]
                        .iter()
                        .filter(|t| t.init_source == InitSource::MultilevelMelt)
                        .count();
                    let periodic_rank = teams[..tid]
                        .iter()
                        .filter(|t| t.init_source == InitSource::Periodic && t.policy == spec.policy)
                        .count();
                    let allow_elite_follow =
                        (tid + 1 == teams.len()) && teams.len() >= 5 && spec.team_threads == 1;

                    scope.spawn(move || {
                        let _cancel_guard = bind_cancel_flag(Some(Arc::clone(solved_flag)));
                        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                            || -> Result<()> {
                                if solved_flag.load(Ordering::Acquire)
                                    || Instant::now() >= level_deadline
                                {
                                    return Ok(());
                                }
                                let cache = match spec.policy {
                                    RotationPolicy::Step90 => step90_cache,
                                    RotationPolicy::Axis4 => axis4_cache,
                                    RotationPolicy::Axis8 | RotationPolicy::Continuous3D => {
                                        axis8_cache.unwrap_or(step90_cache)
                                    }
                                };
                                let team_seed = cfg
                                    .seed
                                    .wrapping_add((n_try as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15))
                                    ^ ((tid as u64)
                                        .wrapping_add(1)
                                        .wrapping_mul(0xBF58_476D_1CE4_E5B9));
                                let (ord, bias, obj) = diversity_config(tid, team_seed);

                                let mut init_sol_opt: Option<SPSolution> = None;
                                let mut used_melt_ws = false;

                                if spec.init_source == InitSource::MultilevelMelt
                                    && !cluster_pool.is_empty()
                                {
                                    // Rotate melt workers across defragmented Mode 0, Horizontal-Lane Modes 3 & 4, and Mode 1/2!
                                    let cl_modes = [0usize, 3, 4, 1, 2];
                                    let cl_mode = cl_modes[melt_rank % cl_modes.len()];
                                    let ws_pair = if (Some(tid) == first_melt_tid
                                        || melt_rank == 0)
                                        && let Some(ref csol) = *level_cluster_ws_ref
                                    {
                                        Some((csol.clone(), csol.strip_width(), Vec::new()))
                                    } else {
                                        construct_cluster_blf(
                                            pre,
                                            base_items,
                                            cluster_pool,
                                            cache,
                                            n_try,
                                            None,
                                            cl_mode,
                                            Some(level_deadline),
                                        )?
                                    };
                                    if let Some((mut m_sol, mut m_w, pcs)) = ws_pair {
                                        // Only run short Macro-GLS on alternate melt teams when width is still > 3% over target,
                                        // so the primary melt team enters full GLS immediately.
                                        if melt_rank % 2 == 1
                                            && m_w > l_target * 1.03
                                            && !pcs.is_empty()
                                            && total_pieces >= 120
                                        {
                                            let rem = level_deadline.saturating_duration_since(Instant::now());
                                            let m_dead = Instant::now() + rem.mul_f64(0.06).min(Duration::from_millis(800));
                                            let (ref_sol, ref_w) = macro_gls_refine(
                                                pre,
                                                shared_inst,
                                                m_sol,
                                                cluster_pool,
                                                &pcs,
                                                cache,
                                                team_seed,
                                                m_dead,
                                            )?;
                                            m_sol = ref_sol;
                                            m_w = ref_w;
                                        }
                                        let accepted = m_w <= base_blf_w * 1.02;
                                        if trace_enabled() {
                                            eprintln!(
                                                "[TEAM t={tid}] melt ws n={n_try} pol={:?} m_w={m_w:.1} vs blf={base_blf_w:.1} accepted={accepted}",
                                                spec.policy
                                            );
                                        }
                                        if accepted {
                                            init_sol_opt = Some(m_sol);
                                            used_melt_ws = true;
                                        }
                                    }
                                }

                                if init_sol_opt.is_none()
                                    && spec.init_source == InitSource::Periodic
                                    && !tile_pool.is_empty()
                                {
                                    let matching: Vec<_> = tile_pool
                                        .iter()
                                        .filter(|t| match spec.policy {
                                            RotationPolicy::Step90 => {
                                                t.policy == RotationPolicy::Step90
                                            }
                                            RotationPolicy::Axis4 => {
                                                t.policy == RotationPolicy::Axis4
                                            }
                                            RotationPolicy::Axis8 => {
                                                t.policy == RotationPolicy::Axis8
                                                    || t.policy == RotationPolicy::Step90
                                            }
                                            RotationPolicy::Continuous3D => true,
                                        })
                                        .collect();
                                    if !matching.is_empty() {
                                        let tile = matching[periodic_rank % matching.len()];
                                        if let Some((p_sol, p_w)) = build_warm_start_from_tile(
                                            pre,
                                            shared_inst,
                                            tile,
                                            n_try,
                                            cache,
                                            spec.policy,
                                            ord,
                                            bias,
                                            Some(level_deadline),
                                        )? {
                                            let accepted = p_w <= base_blf_w * 1.02;
                                            if trace_enabled() {
                                                eprintln!(
                                                    "[TEAM t={tid}] periodic ws n={n_try} pol={:?} tile_pol={:?} p_w={p_w:.1} vs blf={base_blf_w:.1} accepted={accepted}",
                                                    spec.policy, tile.policy
                                                );
                                            }
                                            if accepted {
                                                init_sol_opt = Some(p_sol);
                                            }
                                        }
                                    }
                                }

                                if init_sol_opt.is_none() {
                                    if Some(tid) == first_blf_tid
                                        && let Some(ref bsol) = *base_blf_ref
                                    {
                                        init_sol_opt = Some(bsol.clone());
                                    } else {
                                        init_sol_opt = match construct_blf_layout(
                                            pre,
                                            shared_inst,
                                            cache,
                                            ord,
                                            bias,
                                            obj,
                                            None,
                                            Some(level_deadline),
                                        )? {
                                            Some((sol, _)) => Some(sol),
                                            None => base_blf_ref.clone(),
                                        };
                                    }
                                }

                                if solved_flag.load(Ordering::Acquire) {
                                    return Ok(());
                                }
                                let Some(init_sol) = init_sol_opt else {
                                    return Ok(());
                                };

                                if init_sol.strip_width() <= l_target
                                    && let Some((out, rep)) =
                                        export_and_verify_case_a(pre, &init_sol, n_try)?
                                {
                                    let mut guard =
                                        winner.lock().unwrap_or_else(|p| p.into_inner());
                                    if guard.is_none() {
                                        *guard = Some((out, rep));
                                    }
                                    solved_flag.store(true, Ordering::Release);
                                    return Ok(());
                                }

                                let run_policy = if used_melt_ws
                                    && has_oblique_cluster
                                    && (spec.policy == RotationPolicy::Continuous3D || melt_rank % 2 == 1)
                                {
                                    RotationPolicy::Continuous3D
                                } else {
                                    spec.policy
                                };
                                let run_cache = if run_policy == RotationPolicy::Continuous3D {
                                    axis8_cache.unwrap_or(cache)
                                } else {
                                    cache
                                };

                                if let Some((out, rep)) = run_gls_team(
                                    pre,
                                    shared_inst,
                                    init_sol,
                                    run_cache,
                                    run_policy,
                                    spec.team_threads,
                                    tid,
                                    team_seed,
                                    cfg.enable_relax,
                                    allow_elite_follow,
                                    level_deadline,
                                    solved_flag.as_ref(),
                                    progress,
                                    n_try,
                                )? {
                                    let mut guard =
                                        winner.lock().unwrap_or_else(|p| p.into_inner());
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
                                    .or_else(|| {
                                        payload.downcast_ref::<String>().map(String::as_str)
                                    })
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

            if let Some((out, rep)) = winner.into_inner().unwrap_or_else(|p| p.into_inner()) {
                best_n = n_try;
                best_solution = out;
                best_report = rep;
                last_solved_w = solution_max_x(pre, &best_solution);
                history.push((best_n, start.elapsed().as_secs_f64()));
                flush_checkpoint(cfg, &best_solution);
            } else if is_jump {
                fail_ub = n_try;
            } else {
                break;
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
