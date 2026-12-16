use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::Parser;
use serde::{Deserialize, Serialize};

use nestforge::checker::{CheckerConfig, verify_solution};
use nestforge::export::write_solution_json;
use nestforge::model::{ProblemInput, SolutionOutput};
use nestforge::preprocess::PreprocessedProblem;
use nestforge::solver::{SolveResult, SolverConfig, default_threads, solve};

#[derive(Parser, Debug)]
#[command(
    name = "nestforge",
    version,
    about = "NestForge 2D Nesting Solver (IT Hackathon 2026) - supports both verb commands (`solve`, `batch`, `verify`, `info`) and legacy flag/positional invocation."
)]
struct Cli {
    /// Print Step 0 preprocessing info for an input JSON file
    #[arg(long, value_name = "INPUT_JSON")]
    info: Option<PathBuf>,

    /// Verify an output JSON against an input JSON using CheckerF64
    #[arg(long, num_args = 2, value_names = ["INPUT_JSON", "OUTPUT_JSON"])]
    verify: Option<Vec<PathBuf>>,

    /// Batch solve all .json files in INPUT_DIR into OUTPUT_DIR
    #[arg(long, num_args = 2, value_names = ["INPUT_DIR", "OUTPUT_DIR"])]
    batch: Option<Vec<PathBuf>>,

    /// Solve a single file without requiring an output JSON path (emits JSON summary)
    #[arg(long, value_name = "INPUT_JSON")]
    bench_file: Option<PathBuf>,

    /// Emit machine-readable single-line JSON summary to stdout in single-file mode
    #[arg(long)]
    json_summary: bool,

    /// Run benchmark on a manifest JSON (e.g. val_benchmark_30.json)
    #[arg(long, value_name = "MANIFEST_JSON")]
    benchmark: Option<PathBuf>,

    /// Dataset directory containing files listed in --benchmark
    #[arg(long, value_name = "DATASET_DIR")]
    dataset: Option<PathBuf>,

    /// Output CSV path for --benchmark mode
    #[arg(long, value_name = "OUT_CSV")]
    out_csv: Option<PathBuf>,

    /// Output Markdown report path for --benchmark mode
    #[arg(long, value_name = "OUT_MD")]
    out_md: Option<PathBuf>,

    /// Optional reference CSV (e.g. bench_sparrow_30.csv) for side-by-side comparison
    #[arg(long, value_name = "COMPARE_CSV")]
    compare_csv: Option<PathBuf>,

    /// Concurrent child file jobs (default: 1)
    #[arg(long)]
    jobs: Option<usize>,

    /// Time limit in seconds per test file
    #[arg(long, default_value_t = 110.0)]
    time: f64,

    /// Number of worker threads per file (default: available CPU cores / jobs)
    #[arg(long)]
    threads: Option<usize>,

    /// RNG seed
    #[arg(long, default_value_t = 42)]
    seed: u64,

    /// Disable Step 3 GLS optimization (Constructive-only baseline)
    #[arg(long)]
    no_gls: bool,

    /// Disable Step 2 Periodic Tile Warm-Start
    #[arg(long)]
    no_periodic: bool,

    /// Disable early-bailout heuristics (run full time budget)
    #[arg(long)]
    no_bailout: bool,

    /// Disable Multilevel Coarsen -> Pack -> Melt warm-start
    #[arg(long)]
    no_multilevel: bool,

    /// Disable Simultaneous Pole-Gradient Relaxation
    #[arg(long)]
    no_relax: bool,

    /// Positional invocation: `<in.json> <out.json>` or `<solve|batch|verify|info> <args...>`
    #[arg(value_name = "ARG")]
    positional: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BenchmarkManifest {
    files: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct FileBenchResult {
    file: String,
    n_types: usize,
    pieces_per_set: usize,
    n_ub: usize,
    n_ub_eff: usize,
    n_lbf: usize,
    n_20s: usize,
    n_60s: usize,
    n_110s: usize,
    best_time_s: f64,
    total_time_s: f64,
    wa_mm2: f64,
    util_pct: f64,
    min_gap_mm: f64,
    checker_ok: bool,
    error: Option<String>,
}

#[derive(Debug, Clone)]
struct ReferenceRow {
    n_lbf: usize,
    n_110s: usize,
    best_time_s: f64,
    total_time_s: f64,
    wa_mm2: f64,
    util_pct: f64,
}

fn main() -> Result<()> {
    let cli = Cli::parse();

    if let Some(input_path) = cli.info {
        return run_info(&input_path);
    }

    if let Some(paths) = cli.verify {
        return run_verify(&paths[0], &paths[1]);
    }

    if cli.time > 115.0 {
        eprintln!(
            "WARNING: --time {:.1}s exceeds the 115s competition safety margin (hard limit 120s).",
            cli.time
        );
    }

    let cores = default_threads();
    let make_cfg = |jobs: usize| SolverConfig {
        time_limit: Duration::from_secs_f64(cli.time.max(0.1)),
        threads: cli
            .threads
            .unwrap_or_else(|| (cores / jobs.max(1)).max(1))
            .max(1),
        seed: cli.seed,
        enable_gls: !cli.no_gls,
        enable_periodic: !cli.no_periodic,
        enable_early_bailout: !cli.no_bailout,
        enable_multilevel: !cli.no_multilevel,
        enable_relax: !cli.no_relax,
        checkpoint_path: None,
    };

    if let Some(manifest_path) = cli.benchmark {
        let dataset_dir = cli
            .dataset
            .context("--benchmark requires --dataset <DATASET_DIR>")?;
        let out_csv = cli
            .out_csv
            .unwrap_or_else(|| PathBuf::from("bench_nestforge.csv"));
        let out_md = cli
            .out_md
            .unwrap_or_else(|| PathBuf::from("bench_nestforge.md"));
        let jobs = cli.jobs.unwrap_or(1);
        return run_benchmark_manifest(
            &manifest_path,
            &dataset_dir,
            &out_csv,
            &out_md,
            cli.compare_csv.as_deref(),
            &make_cfg(jobs),
            jobs,
        );
    }

    if let Some(input_path) = cli.bench_file {
        let solver_cfg = make_cfg(1);
        let (res, _) = solve_with_summary(&input_path, &solver_cfg)?;
        println!("{}", serde_json::to_string(&res)?);
        return Ok(());
    }

    if let Some(dirs) = cli.batch {
        let default_csv = default_batch_csv_path(&dirs[1]);
        let csv_path = cli.out_csv.as_deref().unwrap_or(&default_csv);
        let jobs = cli.jobs.unwrap_or(1);
        let solver_cfg = make_cfg(jobs);
        return run_batch(
            &dirs[0],
            &dirs[1],
            &solver_cfg,
            jobs,
            Some(csv_path),
            cli.out_md.as_deref(),
        );
    }

    let pos: Vec<&str> = cli.positional.iter().map(String::as_str).collect();
    match pos.as_slice() {
        ["solve", in_path, out_path] => {
            return run_single(
                Path::new(in_path),
                Path::new(out_path),
                &make_cfg(1),
                cli.json_summary,
            );
        }
        ["batch", in_dir, out_dir] => {
            let out_dir_path = Path::new(out_dir);
            let default_csv = default_batch_csv_path(out_dir_path);
            let csv_path = cli.out_csv.as_deref().unwrap_or(&default_csv);
            let jobs = cli.jobs.unwrap_or(1);
            return run_batch(
                Path::new(in_dir),
                out_dir_path,
                &make_cfg(jobs),
                jobs,
                Some(csv_path),
                cli.out_md.as_deref(),
            );
        }
        ["verify", in_path, out_path] => {
            return run_verify(Path::new(in_path), Path::new(out_path));
        }
        ["info", in_path] => {
            return run_info(Path::new(in_path));
        }
        [in_path, out_path]
            if !matches!(*in_path, "solve" | "batch" | "verify" | "info") =>
        {
            return run_single(
                Path::new(in_path),
                Path::new(out_path),
                &make_cfg(1),
                cli.json_summary,
            );
        }
        _ => {}
    }

    bail!(
        "Invalid arguments. Use `solve <in.json> <out.json>`, `batch <in_dir> <out_dir>`, `verify <in.json> <out.json>`, `info <in.json>`, `<in.json> <out.json>`, `--batch <in_dir> <out_dir>`, `--benchmark <manifest.json> --dataset <dir>`, `--bench-file <in.json>`, `--verify <in.json> <out.json>`, or `--info <in.json>`."
    );
}

fn run_info(input_path: &Path) -> Result<()> {
    let input = ProblemInput::from_file(input_path)?;
    let pre = PreprocessedProblem::new(input)?;
    println!("File: {}", input_path.display());
    println!(
        "Sheet: L={} mm, W={} mm (area={:.0} mm^2)",
        pre.input.l,
        pre.input.w,
        pre.input.l * pre.input.w
    );
    println!(
        "Types: {}, Pieces/set: {}",
        pre.pieces.len(),
        pre.pieces_per_set
    );
    println!(
        "A_set: {:.3} mm^2, P_set: {:.3} mm, A_set_eff: {:.3} mm^2",
        pre.a_set, pre.p_set, pre.a_set_eff
    );
    println!(
        "n_UB: {} (util={:.2}%), n_UB_eff: {} (util_eff={:.2}%)",
        pre.n_ub,
        pre.util_raw(pre.n_ub) * 100.0,
        pre.n_ub_eff,
        pre.util_eff(pre.n_ub_eff) * 100.0
    );
    if pre.n_ub_eff > 1 {
        let m1 = pre.n_ub_eff - 1;
        println!(
            "At n_UB_eff - 1 ({}): util={:.2}%, util_eff={:.2}%",
            m1,
            pre.util_raw(m1) * 100.0,
            pre.util_eff(m1) * 100.0
        );
    }
    Ok(())
}

fn run_verify(input_path: &Path, output_path: &Path) -> Result<()> {
    let input = ProblemInput::from_file(input_path)?;
    let output = SolutionOutput::from_file(output_path)?;
    let report = verify_solution(&input, &output, &CheckerConfig::official());
    println!(
        "valid={} n={} WA={:.3} util={:.4}% max_fit_err={:.3e} min_edge={:.6} min_gap={:.6}",
        report.valid,
        report.n_sets,
        report.wa_mm2,
        report.utilization * 100.0,
        report.max_fit_err,
        report.min_edge_clearance,
        report.min_pairwise_gap
    );
    if !report.valid {
        for err in report.errors.iter().take(10) {
            eprintln!("ERROR: {err}");
        }
        bail!(
            "Solution failed CheckerF64 ({} error(s))",
            report.errors.len()
        );
    }
    Ok(())
}

fn fmt_time_col(secs: f64) -> String {
    if (secs - secs.round()).abs() < 1e-3 {
        format!("n_{:.0}s", secs.round())
    } else {
        format!("n_{secs:.1}s")
    }
}

fn time_checkpoint_labels(time_limit: Duration) -> ((f64, String), (f64, String), String) {
    let t_s = time_limit.as_secs_f64();
    if (t_s - 110.0).abs() < 1e-6 {
        return (
            (20.0, "n_20s".to_string()),
            (60.0, "n_60s".to_string()),
            "n_110s".to_string(),
        );
    }
    let (t1, t2) = if t_s >= 5.0 {
        let a = (t_s * 0.2).round().clamp(1.0, t_s - 2.0);
        let b = (t_s * 0.6).round().clamp(a + 1.0, t_s - 1.0);
        (a, b)
    } else {
        (t_s * 0.25, t_s * 0.60)
    };
    ((t1, fmt_time_col(t1)), (t2, fmt_time_col(t2)), fmt_time_col(t_s))
}

fn build_bench_result(
    file_name: String,
    pre: &PreprocessedProblem,
    res: &SolveResult,
    cfg: &SolverConfig,
) -> FileBenchResult {
    let best_n = res.report.n_sets;
    let ((t1, _), (t2, _), _) = time_checkpoint_labels(cfg.time_limit);
    let best_at = |cutoff: f64| -> usize {
        res.history
            .iter()
            .filter(|&&(_, t)| t <= cutoff)
            .map(|&(n, _)| n)
            .max()
            .unwrap_or(0)
    };
    let best_time_s = res
        .history
        .iter()
        .filter(|&&(n, _)| n == best_n)
        .map(|&(_, t)| t)
        .fold(f64::INFINITY, f64::min);
    let best_time_s = if best_time_s.is_finite() {
        best_time_s
    } else {
        0.0
    };

    FileBenchResult {
        file: file_name,
        n_types: pre.pieces.len(),
        pieces_per_set: pre.pieces_per_set,
        n_ub: pre.n_ub,
        n_ub_eff: pre.n_ub_eff,
        n_lbf: res.n_lbf,
        n_20s: best_at(t1),
        n_60s: best_at(t2),
        n_110s: best_n,
        best_time_s,
        total_time_s: res.elapsed.as_secs_f64(),
        wa_mm2: res.report.wa_mm2,
        util_pct: res.report.utilization * 100.0,
        min_gap_mm: if res.report.min_pairwise_gap.is_finite() {
            res.report.min_pairwise_gap
        } else {
            0.0
        },
        checker_ok: res.report.valid,
        error: if res.report.valid {
            None
        } else {
            res.report.errors.first().cloned()
        },
    }
}

fn solve_with_summary(
    input_path: &Path,
    cfg: &SolverConfig,
) -> Result<(FileBenchResult, SolveResult)> {
    let file_name = input_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("unknown.json")
        .to_string();
    let input = ProblemInput::from_file(input_path)?;
    let pre = PreprocessedProblem::new(input)?;
    let res = solve(&pre, cfg)?;
    let summary = build_bench_result(file_name, &pre, &res, cfg);
    Ok((summary, res))
}

fn run_single(
    input_path: &Path,
    output_path: &Path,
    cfg: &SolverConfig,
    json_summary: bool,
) -> Result<()> {
    let mut run_cfg = cfg.clone();
    run_cfg.checkpoint_path = Some(output_path.to_path_buf());
    let (summary, res) = solve_with_summary(input_path, &run_cfg)?;
    if !res.report.valid {
        bail!(
            "Internal solver produced invalid solution: {:?}",
            res.report.errors.first()
        );
    }
    write_solution_json(output_path, &res.solution)?;
    if json_summary {
        println!("{}", serde_json::to_string(&summary)?);
    } else {
        println!(
            "{}: n={} (n_lbf={}) WA={:.3} util={:.2}% best_t={:.3}s time={:.3}s",
            input_path.display(),
            res.report.n_sets,
            res.n_lbf,
            res.report.wa_mm2,
            res.report.utilization * 100.0,
            summary.best_time_s,
            res.elapsed.as_secs_f64()
        );
    }
    Ok(())
}

fn run_child_solve_file(
    exe_path: &Path,
    in_path: &Path,
    out_path: &Path,
    cfg: &SolverConfig,
) -> Result<FileBenchResult> {
    let mut cmd = Command::new(exe_path);
    cmd.arg("solve")
        .arg(in_path)
        .arg(out_path)
        .arg("--json-summary")
        .arg("--time")
        .arg(format!("{}", cfg.time_limit.as_secs_f64()))
        .arg("--threads")
        .arg(format!("{}", cfg.threads))
        .arg("--seed")
        .arg(format!("{}", cfg.seed));
    if !cfg.enable_gls {
        cmd.arg("--no-gls");
    }
    if !cfg.enable_periodic {
        cmd.arg("--no-periodic");
    }
    if !cfg.enable_early_bailout {
        cmd.arg("--no-bailout");
    }
    if !cfg.enable_multilevel {
        cmd.arg("--no-multilevel");
    }
    if !cfg.enable_relax {
        cmd.arg("--no-relax");
    }
    let output = cmd
        .output()
        .with_context(|| format!("failed to spawn child for {}", in_path.display()))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("child failed ({}): {stderr}", output.status);
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let last_line = stdout
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .ok_or_else(|| anyhow::anyhow!("empty stdout from child"))?;
    let parsed: FileBenchResult = serde_json::from_str(last_line)
        .with_context(|| format!("failed to parse child JSON summary: {last_line}"))?;
    Ok(parsed)
}

fn default_batch_csv_path(output_dir: &Path) -> PathBuf {
    output_dir.join("results.csv")
}

fn failed_bench_row(file: String, err: String) -> FileBenchResult {
    FileBenchResult {
        file,
        n_types: 0,
        pieces_per_set: 0,
        n_ub: 0,
        n_ub_eff: 0,
        n_lbf: 0,
        n_20s: 0,
        n_60s: 0,
        n_110s: 0,
        best_time_s: 0.0,
        total_time_s: 0.0,
        wa_mm2: 9_000_000.0,
        util_pct: 0.0,
        min_gap_mm: 0.0,
        checker_ok: false,
        error: Some(err),
    }
}

fn run_batch(
    input_dir: &Path,
    output_dir: &Path,
    cfg: &SolverConfig,
    jobs: usize,
    out_csv: Option<&Path>,
    out_md: Option<&Path>,
) -> Result<()> {
    let batch_start = Instant::now();
    fs::create_dir_all(output_dir)
        .with_context(|| format!("failed to create {}", output_dir.display()))?;
    let mut files: Vec<PathBuf> = fs::read_dir(input_dir)
        .with_context(|| format!("failed to read {}", input_dir.display()))?
        .filter_map(|e| e.ok().map(|entry| entry.path()))
        .filter(|p| p.extension().is_some_and(|ext| ext == "json"))
        .collect();
    files.sort();
    if files.is_empty() {
        bail!("No .json files found in {}", input_dir.display());
    }

    let total = files.len();
    let jobs = jobs.max(1).min(total);
    let mut pass_cnt = 0usize;
    let mut fail_cnt = 0usize;
    let mut sum_n = 0usize;
    let mut max_file_t = 0.0_f64;
    let mut rows: Vec<FileBenchResult> = Vec::with_capacity(total);

    if jobs == 1 {
        for (idx, path) in files.iter().enumerate() {
            let name = path.file_name().unwrap();
            let out_path = output_dir.join(name);
            let mut run_cfg = cfg.clone();
            run_cfg.checkpoint_path = Some(out_path.clone());
            match solve_with_summary(path, &run_cfg).and_then(|(summary, res)| {
                if !res.report.valid {
                    bail!(
                        "Internal solver produced invalid solution: {:?}",
                        res.report.errors.first()
                    );
                }
                write_solution_json(&out_path, &res.solution)?;
                Ok(summary)
            }) {
                Ok(s) => {
                    pass_cnt += 1;
                    sum_n += s.n_110s;
                    max_file_t = max_file_t.max(s.total_time_s);
                    println!(
                        "[{:>2}/{total}] {} -> n={} WA={:.3} util={:.2}% best_t={:.3}s tot_t={:.3}s gap={:.4} PASS",
                        idx + 1,
                        s.file,
                        s.n_110s,
                        s.wa_mm2,
                        s.util_pct,
                        s.best_time_s,
                        s.total_time_s,
                        s.min_gap_mm
                    );
                    rows.push(s);
                }
                Err(e) => {
                    fail_cnt += 1;
                    let fname = name.to_string_lossy().into_owned();
                    eprintln!("[{:>2}/{total}] {fname} FAIL: {e}", idx + 1);
                    rows.push(failed_bench_row(fname, e.to_string()));
                }
            }
        }
    } else {
        let exe_path = std::env::current_exe()?;
        let next_idx = Arc::new(AtomicUsize::new(0));
        let completed = Arc::new(AtomicUsize::new(0));
        let results: Arc<Mutex<Vec<Option<Result<FileBenchResult>>>>> =
            Arc::new(Mutex::new((0..total).map(|_| None).collect()));

        std::thread::scope(|scope| {
            for _ in 0..jobs {
                let next_idx = Arc::clone(&next_idx);
                let completed = Arc::clone(&completed);
                let results = Arc::clone(&results);
                let files = &files;
                let exe_path = &exe_path;
                scope.spawn(move || {
                    loop {
                        let i = next_idx.fetch_add(1, Ordering::Relaxed);
                        if i >= total {
                            break;
                        }
                        let in_path = &files[i];
                        let name = in_path.file_name().unwrap();
                        let out_path = output_dir.join(name);
                        let res = run_child_solve_file(exe_path, in_path, &out_path, cfg);
                        let done = completed.fetch_add(1, Ordering::AcqRel) + 1;
                        match &res {
                            Ok(s) => {
                                println!(
                                    "[{done:>2}/{total}] {} -> n={} WA={:.3} util={:.2}% best_t={:.3}s tot_t={:.3}s gap={:.4} PASS",
                                    s.file,
                                    s.n_110s,
                                    s.wa_mm2,
                                    s.util_pct,
                                    s.best_time_s,
                                    s.total_time_s,
                                    s.min_gap_mm
                                );
                            }
                            Err(e) => {
                                eprintln!(
                                    "[{done:>2}/{total}] {} FAIL: {e}",
                                    name.to_string_lossy()
                                );
                            }
                        }
                        results.lock().unwrap()[i] = Some(res);
                    }
                });
            }
        });

        let guard = results.lock().unwrap();
        for (i, opt) in guard.iter().enumerate() {
            match opt.as_ref().expect("all batch files processed") {
                Ok(s) if s.checker_ok => {
                    pass_cnt += 1;
                    sum_n += s.n_110s;
                    max_file_t = max_file_t.max(s.total_time_s);
                    rows.push(s.clone());
                }
                Ok(s) => {
                    fail_cnt += 1;
                    rows.push(s.clone());
                }
                Err(e) => {
                    fail_cnt += 1;
                    let fname = files[i]
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "unknown.json".to_string());
                    rows.push(failed_bench_row(fname, e.to_string()));
                }
            }
        }
    }

    if let Some(csv_path) = out_csv {
        write_csv_report(csv_path, &rows, cfg)?;
        println!("Wrote CSV: {}", csv_path.display());
    }
    if let Some(md_path) = out_md {
        write_md_report(md_path, &rows, None, cfg, jobs)?;
        println!("Wrote Markdown: {}", md_path.display());
    }

    println!(
        "Batch complete: {pass_cnt}/{total} PASS (0 WA={}) | total_sets={sum_n} | max_file_t={max_file_t:.2}s | wall={:.2}s",
        fail_cnt == 0,
        batch_start.elapsed().as_secs_f64()
    );
    if fail_cnt > 0 {
        bail!("{fail_cnt} file(s) failed in batch mode");
    }
    Ok(())
}

fn run_child_bench_file(
    exe_path: &Path,
    file_path: &Path,
    cfg: &SolverConfig,
) -> Result<FileBenchResult> {
    let mut cmd = Command::new(exe_path);
    cmd.arg("--bench-file")
        .arg(file_path)
        .arg("--time")
        .arg(format!("{}", cfg.time_limit.as_secs_f64()))
        .arg("--threads")
        .arg(format!("{}", cfg.threads))
        .arg("--seed")
        .arg(format!("{}", cfg.seed));
    if !cfg.enable_gls {
        cmd.arg("--no-gls");
    }
    if !cfg.enable_periodic {
        cmd.arg("--no-periodic");
    }
    if !cfg.enable_early_bailout {
        cmd.arg("--no-bailout");
    }
    if !cfg.enable_multilevel {
        cmd.arg("--no-multilevel");
    }
    if !cfg.enable_relax {
        cmd.arg("--no-relax");
    }
    let output = cmd
        .output()
        .with_context(|| format!("failed to spawn child for {}", file_path.display()))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("child failed ({}): {stderr}", output.status);
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let last_line = stdout
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .ok_or_else(|| anyhow::anyhow!("empty stdout from child"))?;
    let parsed: FileBenchResult = serde_json::from_str(last_line)
        .with_context(|| format!("failed to parse child JSON summary: {last_line}"))?;
    Ok(parsed)
}

fn load_compare_csv(path: &Path) -> Result<HashMap<String, ReferenceRow>> {
    let raw = fs::read_to_string(path)
        .with_context(|| format!("failed to read compare CSV {}", path.display()))?;
    let mut map = HashMap::new();
    for (idx, line) in raw.lines().enumerate() {
        if idx == 0 || line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split(',').collect();
        if cols.len() < 13 {
            continue;
        }
        let file = cols[0].trim().to_string();
        let n_lbf: usize = cols[5].trim().parse().unwrap_or(0);
        let n_110s: usize = cols[8].trim().parse().unwrap_or(0);
        let best_time_s: f64 = cols[9].trim().parse().unwrap_or(0.0);
        let total_time_s: f64 = cols[10].trim().parse().unwrap_or(0.0);
        let wa_mm2: f64 = cols[11].trim().parse().unwrap_or(0.0);
        let util_pct: f64 = cols[12].trim().parse().unwrap_or(0.0);
        map.insert(
            file,
            ReferenceRow {
                n_lbf,
                n_110s,
                best_time_s,
                total_time_s,
                wa_mm2,
                util_pct,
            },
        );
    }
    Ok(map)
}

fn write_csv_report(path: &Path, rows: &[FileBenchResult], cfg: &SolverConfig) -> Result<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    let ((_, lbl1), (_, lbl2), lbl_final) = time_checkpoint_labels(cfg.time_limit);
    let mut csv = format!(
        "file,n_types,pieces_per_set,n_ub,n_ub_eff,n_lbf,{lbl1},{lbl2},{lbl_final},best_time_s,total_time_s,wa_mm2,util_pct,min_gap_mm,checker_ok\n"
    );
    for r in rows {
        let _ = writeln!(
            csv,
            "{},{},{},{},{},{},{},{},{},{:.3},{:.3},{:.3},{:.4},{:.6},{}",
            r.file,
            r.n_types,
            r.pieces_per_set,
            r.n_ub,
            r.n_ub_eff,
            r.n_lbf,
            r.n_20s,
            r.n_60s,
            r.n_110s,
            r.best_time_s,
            r.total_time_s,
            r.wa_mm2,
            r.util_pct,
            r.min_gap_mm,
            r.checker_ok
        );
    }
    fs::write(path, csv)?;
    Ok(())
}

fn write_md_report(
    path: &Path,
    rows: &[FileBenchResult],
    compare: Option<&HashMap<String, ReferenceRow>>,
    cfg: &SolverConfig,
    jobs: usize,
) -> Result<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    let total = rows.len();
    let pass_cnt = rows.iter().filter(|r| r.checker_ok).count();
    let sum_n_ub_eff: usize = rows.iter().map(|r| r.n_ub_eff).sum();
    let sum_n_lbf: usize = rows.iter().map(|r| r.n_lbf).sum();
    let sum_n_20: usize = rows.iter().map(|r| r.n_20s).sum();
    let sum_n_60: usize = rows.iter().map(|r| r.n_60s).sum();
    let sum_n_110: usize = rows.iter().map(|r| r.n_110s).sum();
    let sum_wa: f64 = rows.iter().map(|r| r.wa_mm2).sum();
    let mean_util: f64 = rows.iter().map(|r| r.util_pct).sum::<f64>() / (total as f64);
    let max_tot_t: f64 = rows.iter().map(|r| r.total_time_s).fold(0.0_f64, f64::max);
    let sum_best_t: f64 = rows.iter().map(|r| r.best_time_s).sum();
    let sum_tot_t: f64 = rows.iter().map(|r| r.total_time_s).sum();
    let hit_ub_eff = rows.iter().filter(|r| r.n_110s == r.n_ub_eff).count();
    let hit_ub_m1 = rows.iter().filter(|r| r.n_110s + 1 >= r.n_ub_eff).count();

    let mut md = String::new();
    let mode_tag = match (cfg.enable_gls, cfg.enable_periodic, cfg.enable_multilevel, cfg.enable_relax) {
        (false, _, _, _) => "Constructive Only",
        (true, false, false, false) => "GLS Only",
        (true, true, false, false) => "NestForge v2.3",
        (true, true, true, false) => "NestForge v3 (Multilevel)",
        (true, true, false, true) => "NestForge v3 (Relax)",
        _ => "NestForge v3",
    };
    let _ = writeln!(md, "# {mode_tag} Benchmark (`val_benchmark_30.json`)\n");
    let _ = writeln!(
        md,
        "- **Config:** `time_limit={}s`, `threads={}`, `jobs={}`, `seed={}`, `gls={}`, `periodic={}`, `multilevel={}`, `relax={}`, `bailout={}`, `sep_safe=1.005`, `delta_wall=0.002`",
        cfg.time_limit.as_secs_f64(),
        cfg.threads,
        jobs,
        cfg.seed,
        cfg.enable_gls,
        cfg.enable_periodic,
        cfg.enable_multilevel,
        cfg.enable_relax,
        cfg.enable_early_bailout
    );
    let _ = writeln!(
        md,
        "- **CheckerF64 pass:** **{pass_cnt} / {total}** (0 WA = {}) | **Max total_t:** `{max_tot_t:.2}s`",
        pass_cnt == total
    );
    let ((_, lbl1), (_, lbl2), lbl_final) = time_checkpoint_labels(cfg.time_limit);
    let _ = writeln!(
        md,
        "- **Total sets:** `n_UB_eff={sum_n_ub_eff}` | `n_LBF={sum_n_lbf}` | `{lbl1}={sum_n_20}` | `{lbl2}={sum_n_60}` | **`{lbl_final}={sum_n_110}`**"
    );
    let _ = writeln!(
        md,
        "- **UB milestones (`{lbl_final}`):** exact `n_UB_eff`: **{hit_ub_eff}/{total}**, within `n_UB_eff - 1`: **{hit_ub_m1}/{total}**"
    );
    let _ = writeln!(
        md,
        "- **Mean utilization:** **{mean_util:.2}%** | **Total WA:** `{sum_wa:.2} mm²` | **Sum best_t / total_t:** `{sum_best_t:.1}s / {sum_tot_t:.1}s`"
    );

    if let Some(ref_map) = compare {
        let mut wins = 0usize;
        let mut ties = 0usize;
        let mut losses = 0usize;
        let mut ref_sum_n = 0usize;
        let mut ref_sum_lbf = 0usize;
        let mut ref_sum_wa = 0.0_f64;
        let mut ref_sum_util = 0.0_f64;
        let mut ref_sum_best_t = 0.0_f64;
        let mut ref_sum_tot_t = 0.0_f64;
        let mut matched = 0usize;

        for r in rows {
            if let Some(rr) = ref_map.get(&r.file) {
                matched += 1;
                ref_sum_n += rr.n_110s;
                ref_sum_lbf += rr.n_lbf;
                ref_sum_wa += rr.wa_mm2;
                ref_sum_util += rr.util_pct;
                ref_sum_best_t += rr.best_time_s;
                ref_sum_tot_t += rr.total_time_s;
                if r.n_110s > rr.n_110s {
                    wins += 1;
                } else if r.n_110s == rr.n_110s {
                    ties += 1;
                } else {
                    losses += 1;
                }
            }
        }
        if matched > 0 {
            let ref_mean_util = ref_sum_util / (matched as f64);
            let delta_n = (sum_n_110 as isize) - (ref_sum_n as isize);
            let delta_lbf = (sum_n_lbf as isize) - (ref_sum_lbf as isize);
            let delta_util = mean_util - ref_mean_util;
            let delta_wa = sum_wa - ref_sum_wa;
            let _ = writeln!(
                md,
                "- **Vs Sparrow SOTA (`{matched}` files):** W/T/L = **{wins} / {ties} / {losses}** | `Δn_total = {delta_n:+}` (`Δn_LBF = {delta_lbf:+}`) | `Δmean_util = {delta_util:+.2}%` | `ΔWA = {delta_wa:+.2} mm²` | Sparrow sum best_t/tot_t: `{ref_sum_best_t:.1}s / {ref_sum_tot_t:.1}s`\n"
            );
        }

        let _ = writeln!(
            md,
            "| File | Types | Pcs/Set | `n_UB_eff` | `n_LBF` | `n_Sparrow` | `n_NF_v2` | `Δn` | `Sparrow util` | `NF util` | `nf_best_t(s)` | `nf_tot_t(s)` | `min_gap(mm)` | `OK` |"
        );
        let _ = writeln!(
            md,
            "| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | :---: |"
        );
        for r in rows {
            let ok = if r.checker_ok { "PASS" } else { "FAIL" };
            if let Some(rr) = ref_map.get(&r.file) {
                let dn = (r.n_110s as isize) - (rr.n_110s as isize);
                let _ = writeln!(
                    md,
                    "| `{}` | {} | {} | {} | {} | {} | **{}** | {:+} | {:.2}% | {:.2}% | {:.1} | {:.1} | {:.4} | {} |",
                    r.file,
                    r.n_types,
                    r.pieces_per_set,
                    r.n_ub_eff,
                    r.n_lbf,
                    rr.n_110s,
                    r.n_110s,
                    dn,
                    rr.util_pct,
                    r.util_pct,
                    r.best_time_s,
                    r.total_time_s,
                    r.min_gap_mm,
                    ok
                );
            } else {
                let _ = writeln!(
                    md,
                    "| `{}` | {} | {} | {} | {} | - | **{}** | - | - | {:.2}% | {:.1} | {:.1} | {:.4} | {} |",
                    r.file,
                    r.n_types,
                    r.pieces_per_set,
                    r.n_ub_eff,
                    r.n_lbf,
                    r.n_110s,
                    r.util_pct,
                    r.best_time_s,
                    r.total_time_s,
                    r.min_gap_mm,
                    ok
                );
            }
        }
    } else {
        let _ = writeln!(md);
        let _ = writeln!(
            md,
            "| File | Types | Pcs/Set | `n_UB` | `n_UB_eff` | `n_LBF` | `{lbl1}` | `{lbl2}` | `{lbl_final}` | `best_t(s)` | `total_t(s)` | `util(%)` | `WA(mm²)` | `min_gap(mm)` | `OK` |"
        );
        let _ = writeln!(
            md,
            "| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | :---: |"
        );
        for r in rows {
            let ok = if r.checker_ok { "PASS" } else { "FAIL" };
            let _ = writeln!(
                md,
                "| `{}` | {} | {} | {} | {} | {} | {} | {} | **{}** | {:.1} | {:.1} | {:.2}% | {:.1} | {:.4} | {} |",
                r.file,
                r.n_types,
                r.pieces_per_set,
                r.n_ub,
                r.n_ub_eff,
                r.n_lbf,
                r.n_20s,
                r.n_60s,
                r.n_110s,
                r.best_time_s,
                r.total_time_s,
                r.util_pct,
                r.wa_mm2,
                r.min_gap_mm,
                ok
            );
        }
    }

    fs::write(path, md)?;
    Ok(())
}

fn run_benchmark_manifest(
    manifest_path: &Path,
    dataset_dir: &Path,
    out_csv: &Path,
    out_md: &Path,
    compare_csv: Option<&Path>,
    cfg: &SolverConfig,
    jobs: usize,
) -> Result<()> {
    let raw = fs::read_to_string(manifest_path)
        .with_context(|| format!("failed to read manifest {}", manifest_path.display()))?;
    let manifest: BenchmarkManifest = serde_json::from_str(&raw)?;
    let n_files = manifest.files.len();
    if n_files == 0 {
        bail!("Manifest contains 0 files");
    }
    let compare_map = compare_csv.map(load_compare_csv).transpose()?;

    let exe_path = std::env::current_exe()?;
    let jobs = jobs.max(1).min(n_files);
    let next_idx = Arc::new(AtomicUsize::new(0));
    let results: Arc<Mutex<Vec<Option<FileBenchResult>>>> =
        Arc::new(Mutex::new(vec![None; n_files]));
    let completed = Arc::new(AtomicUsize::new(0));

    eprintln!(
        "Running NestForge benchmark on {n_files} files (time={}s, threads={}, jobs={}, seed={})...",
        cfg.time_limit.as_secs_f64(),
        cfg.threads,
        jobs,
        cfg.seed
    );

    if jobs == 1 {
        for (i, fname) in manifest.files.iter().enumerate() {
            let p = dataset_dir.join(fname);
            let (res, _) = solve_with_summary(&p, cfg)?;
            eprintln!(
                "[{:>2}/{n_files}] {:<16} n_ub_eff={:>2} n_lbf={:>2} n_20s={:>2} n_60s={:>2} n_110s={:>2} util={:>5.2}% best_t={:>5.1}s tot_t={:>5.1}s gap={:.4} ok={}",
                i + 1,
                res.file,
                res.n_ub_eff,
                res.n_lbf,
                res.n_20s,
                res.n_60s,
                res.n_110s,
                res.util_pct,
                res.best_time_s,
                res.total_time_s,
                res.min_gap_mm,
                res.checker_ok
            );
            results.lock().unwrap()[i] = Some(res);
        }
    } else {
        std::thread::scope(|scope| {
            for _ in 0..jobs {
                let next_idx = Arc::clone(&next_idx);
                let results = Arc::clone(&results);
                let completed = Arc::clone(&completed);
                let manifest_files = &manifest.files;
                let exe_path = &exe_path;
                scope.spawn(move || {
                    loop {
                        let i = next_idx.fetch_add(1, Ordering::Relaxed);
                        if i >= n_files {
                            break;
                        }
                        let fname = &manifest_files[i];
                        let p = dataset_dir.join(fname);
                        let res = run_child_bench_file(exe_path, &p, cfg);
                        let done = completed.fetch_add(1, Ordering::AcqRel) + 1;
                        match res {
                            Ok(r) => {
                                eprintln!(
                                    "[{done:>2}/{n_files}] {:<16} n_ub_eff={:>2} n_lbf={:>2} n_20s={:>2} n_60s={:>2} n_110s={:>2} util={:>5.2}% best_t={:>5.1}s tot_t={:>5.1}s gap={:.4} ok={}",
                                    r.file,
                                    r.n_ub_eff,
                                    r.n_lbf,
                                    r.n_20s,
                                    r.n_60s,
                                    r.n_110s,
                                    r.util_pct,
                                    r.best_time_s,
                                    r.total_time_s,
                                    r.min_gap_mm,
                                    r.checker_ok
                                );
                                results.lock().unwrap()[i] = Some(r);
                            }
                            Err(e) => {
                                eprintln!("[{done:>2}/{n_files}] {fname} ERROR: {e}");
                                results.lock().unwrap()[i] = Some(FileBenchResult {
                                    file: fname.clone(),
                                    n_types: 0,
                                    pieces_per_set: 0,
                                    n_ub: 0,
                                    n_ub_eff: 0,
                                    n_lbf: 0,
                                    n_20s: 0,
                                    n_60s: 0,
                                    n_110s: 0,
                                    best_time_s: 0.0,
                                    total_time_s: 0.0,
                                    wa_mm2: 9_000_000.0,
                                    util_pct: 0.0,
                                    min_gap_mm: 0.0,
                                    checker_ok: false,
                                    error: Some(e.to_string()),
                                });
                            }
                        }
                    }
                });
            }
        });
    }

    let final_results: Vec<FileBenchResult> = results
        .lock()
        .unwrap()
        .iter()
        .map(|opt| opt.clone().expect("all files processed"))
        .collect();

    write_csv_report(out_csv, &final_results, cfg)?;
    write_md_report(out_md, &final_results, compare_map.as_ref(), cfg, jobs)?;
    eprintln!(
        "Benchmark complete. Wrote {} and {}",
        out_csv.display(),
        out_md.display()
    );
    Ok(())
}
