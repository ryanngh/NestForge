use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::Path;

use crate::geometry::polygon_signed_area;

#[derive(Debug, Clone, Deserialize)]
pub struct ProblemInput {
    #[serde(rename = "L")]
    pub l: f64,
    #[serde(rename = "W")]
    pub w: f64,
    pub pieces: Vec<PieceSpec>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PieceSpec {
    pub id: String,
    pub quantity: usize,
    pub vertices: Option<Vec<[f64; 2]>>,
    pub radius: Option<f64>,
}

#[derive(Debug, Clone)]
pub enum PieceShape {
    Polygon(Vec<[f64; 2]>),
    Circle { radius: f64 },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SolutionOutput {
    pub placements: Vec<Placement>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Placement {
    pub set_id: i64,
    pub piece_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vertices: Option<Vec<[f64; 2]>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub center: Option<[f64; 2]>,
}

impl PieceSpec {
    pub fn shape(&self) -> Result<PieceShape> {
        match (&self.vertices, self.radius) {
            (Some(verts), None) => Ok(PieceShape::Polygon(verts.clone())),
            (None, Some(radius)) => Ok(PieceShape::Circle { radius }),
            (Some(_), Some(_)) => {
                bail!("piece '{}' specifies both 'vertices' and 'radius'", self.id)
            }
            (None, None) => {
                bail!("piece '{}' specifies neither 'vertices' nor 'radius'", self.id)
            }
        }
    }
}

impl ProblemInput {
    pub fn from_file(path: &Path) -> Result<Self> {
        let raw = fs::read_to_string(path)
            .with_context(|| format!("failed to read input JSON {}", path.display()))?;
        let parsed: Self = serde_json::from_str(&raw)
            .with_context(|| format!("failed to parse input JSON {}", path.display()))?;
        parsed.validate()?;
        Ok(parsed)
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.l.is_finite() && self.l > 0.0,
            "sheet length L must be finite and positive, got {}",
            self.l
        );
        ensure!(
            self.w.is_finite() && self.w > 0.0,
            "sheet width W must be finite and positive, got {}",
            self.w
        );
        ensure!(!self.pieces.is_empty(), "pieces list must not be empty");

        let mut seen_ids = HashSet::with_capacity(self.pieces.len());
        for piece in &self.pieces {
            ensure!(!piece.id.is_empty(), "piece id must not be empty");
            ensure!(
                seen_ids.insert(piece.id.clone()),
                "duplicate piece id '{}'",
                piece.id
            );
            ensure!(
                piece.quantity >= 1,
                "piece '{}' must have quantity >= 1",
                piece.id
            );

            match piece.shape()? {
                PieceShape::Polygon(verts) => {
                    ensure!(
                        (3..=256).contains(&verts.len()),
                        "piece '{}' must have 3..=256 vertices, got {}",
                        piece.id,
                        verts.len()
                    );
                    for (idx, p) in verts.iter().enumerate() {
                        ensure!(
                            p[0].is_finite() && p[1].is_finite(),
                            "piece '{}' vertex {} is not finite",
                            piece.id,
                            idx
                        );
                    }
                    let signed_area = polygon_signed_area(&verts);
                    ensure!(
                        signed_area > 0.0,
                        "piece '{}' must be CCW with positive area, signed_area={}",
                        piece.id,
                        signed_area
                    );
                }
                PieceShape::Circle { radius } => {
                    ensure!(
                        radius.is_finite() && radius >= 1.0,
                        "piece '{}' circle radius must be finite and >= 1, got {}",
                        piece.id,
                        radius
                    );
                }
            }
        }
        Ok(())
    }
}

impl SolutionOutput {
    pub fn from_file(path: &Path) -> Result<Self> {
        let raw = fs::read_to_string(path)
            .with_context(|| format!("failed to read solution JSON {}", path.display()))?;
        let parsed: Self = serde_json::from_str(&raw)
            .with_context(|| format!("failed to parse solution JSON {}", path.display()))?;
        Ok(parsed)
    }
}
