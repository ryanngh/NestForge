use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use jagua_rs::io::export::int_to_ext_transformation;
use jagua_rs::probs::spp::entities::SPSolution;

use crate::geometry::transform_point;
use crate::model::{PieceShape, Placement, SolutionOutput};
use crate::preprocess::PreprocessedProblem;

#[derive(Debug, Clone, Copy)]
pub struct PlacedPose {
    pub piece_idx: usize,
    pub theta_rad: f64,
    pub tx: f64,
    pub ty: f64,
}

pub fn extract_poses_from_jagua_solution(
    sol: &SPSolution,
    shift: (f64, f64),
) -> Vec<PlacedPose> {
    sol.layout_snapshot()
        .placed_items()
        .values()
        .map(|pi| {
            let item = pi.item();
            let abs_transf =
                int_to_ext_transformation(&pi.d_transf(), &item.shape_orig().pre_transform);
            let t = abs_transf.translation();
            PlacedPose {
                piece_idx: item.external_id() as usize,
                theta_rad: abs_transf.rotation() as f64,
                tx: (t.0 as f64) + shift.0,
                ty: (t.1 as f64) + shift.1,
            }
        })
        .collect()
}

pub fn build_solution_output(
    pre: &PreprocessedProblem,
    poses: &[PlacedPose],
) -> Result<SolutionOutput> {
    if poses.is_empty() {
        return Ok(SolutionOutput {
            placements: Vec::new(),
        });
    }

    let n_types = pre.pieces.len();
    let mut grouped: Vec<Vec<PlacedPose>> = vec![Vec::new(); n_types];
    for &pose in poses {
        ensure!(
            pose.piece_idx < n_types,
            "pose piece_idx {} out of range (n_types={})",
            pose.piece_idx,
            n_types
        );
        grouped[pose.piece_idx].push(pose);
    }

    let first_qty = pre.pieces[0].quantity;
    ensure!(
        grouped[0].len() % first_qty == 0,
        "piece '{}' count {} is not divisible by quantity {}",
        pre.pieces[0].id,
        grouped[0].len(),
        first_qty
    );
    let n_sets = grouped[0].len() / first_qty;

    for (idx, piece) in pre.pieces.iter().enumerate() {
        let expected = n_sets * piece.quantity;
        ensure!(
            grouped[idx].len() == expected,
            "piece '{}' expected {} instances for {} sets, got {}",
            piece.id,
            expected,
            n_sets,
            grouped[idx].len()
        );
        grouped[idx].sort_by(|a, b| a.tx.total_cmp(&b.tx).then_with(|| a.ty.total_cmp(&b.ty)));
    }

    let mut placements = Vec::with_capacity(poses.len());
    for set_idx in 0..n_sets {
        let set_id = (set_idx + 1) as i64;
        for (type_idx, piece) in pre.pieces.iter().enumerate() {
            let start = set_idx * piece.quantity;
            let end = start + piece.quantity;
            for pose in &grouped[type_idx][start..end] {
                match &piece.shape {
                    PieceShape::Polygon(orig_verts) => {
                        let [sx, sy] = piece.origin_shift;
                        let transformed = orig_verts
                            .iter()
                            .map(|&p| {
                                transform_point(
                                    [p[0] - sx, p[1] - sy],
                                    pose.theta_rad,
                                    pose.tx,
                                    pose.ty,
                                )
                            })
                            .collect();
                        placements.push(Placement {
                            set_id,
                            piece_id: piece.id.clone(),
                            vertices: Some(transformed),
                            center: None,
                        });
                    }
                    PieceShape::Circle { radius } => {
                        let r = *radius;
                        let mut cx = pose.tx;
                        let mut cy = pose.ty;
                        if cx < r && cx >= r - 0.01 && r <= pre.input.l - r + 1e-6 {
                            cx = r;
                        } else if cx > pre.input.l - r
                            && cx <= pre.input.l - r + 0.01
                            && pre.input.l - r >= r - 1e-6
                        {
                            cx = pre.input.l - r;
                        }
                        if cy < r && cy >= r - 0.01 && r <= pre.input.w - r + 1e-6 {
                            cy = r;
                        } else if cy > pre.input.w - r
                            && cy <= pre.input.w - r + 0.01
                            && pre.input.w - r >= r - 1e-6
                        {
                            cy = pre.input.w - r;
                        }
                        placements.push(Placement {
                            set_id,
                            piece_id: piece.id.clone(),
                            vertices: None,
                            center: Some([cx, cy]),
                        });
                    }
                }
            }
        }
    }

    Ok(SolutionOutput { placements })
}

#[inline]
fn clean_zero(v: f64) -> f64 {
    if v.abs() < 0.5e-9 { 0.0 } else { v }
}

pub fn format_solution_json(sol: &SolutionOutput) -> String {
    let mut out = String::with_capacity(64 + sol.placements.len() * 256);
    out.push_str("{\"placements\":[");
    for (idx, pl) in sol.placements.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let escaped_id = serde_json::to_string(&pl.piece_id).unwrap();
        let _ = write!(
            out,
            "{{\"set_id\":{},\"piece_id\":{}",
            pl.set_id, escaped_id
        );
        if let Some(verts) = &pl.vertices {
            out.push_str(",\"vertices\":[");
            for (vi, &[x, y]) in verts.iter().enumerate() {
                if vi > 0 {
                    out.push(',');
                }
                let _ = write!(out, "[{:.9},{:.9}]", clean_zero(x), clean_zero(y));
            }
            out.push(']');
        }
        if let Some([cx, cy]) = pl.center {
            let _ = write!(out, ",\"center\":[{:.9},{:.9}]", clean_zero(cx), clean_zero(cy));
        }
        out.push('}');
    }
    out.push_str("]}\n");
    out
}

pub fn write_solution_json(path: &Path, sol: &SolutionOutput) -> Result<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create output directory {}", parent.display()))?;
    }
    let json = format_solution_json(sol);
    let fname = path
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_else(|| "solution.json".into());
    let tmp = path.with_file_name(format!(".{fname}.{}.tmp", std::process::id()));
    if let Err(e) = fs::write(&tmp, json) {
        let _ = fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("failed to write temp solution {}", tmp.display()));
    }
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e).with_context(|| {
            format!("failed to replace {} from {}", path.display(), tmp.display())
        });
    }
    Ok(())
}
