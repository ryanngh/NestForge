use std::collections::HashMap;
use std::f64::consts::PI;
use std::sync::Arc;

use anyhow::Result;
use jagua_rs::collision_detection::CDEConfig;
use jagua_rs::entities::Item;
use jagua_rs::geometry::fail_fast::SPSurrogateConfig;
use jagua_rs::geometry::shape_modification::ShapeModifyConfig;
use jagua_rs::io::ext_repr::{ExtItem, ExtOrientation, ExtRotation, ExtSPolygon, ExtShape};
use jagua_rs::io::import::Importer;
use jagua_rs::probs::spp::entities::{SPInstance, Strip};
use jagua_rs::probs::spp::io::ext_repr::{ExtItem as ExtSPItem, ExtSPInstance};

use crate::geometry::{
    CIRCLE_APPROX_SIDES, bounding_radius_from_centroid, circumscribed_regular_polygon, convex_hull,
    minimum_rotated_rectangle_angle, polygon_area, polygon_centroid, polygon_diameter,
    polygon_perimeter, remove_collinear_vertices,
};
use crate::model::{PieceShape, ProblemInput};

#[derive(Debug, Clone, Copy)]
pub struct BoundaryConfig {
    pub sep_safe: f32,
    pub delta_wall: f32,
}

impl Default for BoundaryConfig {
    fn default() -> Self {
        Self {
            sep_safe: 1.005,
            delta_wall: 0.002,
        }
    }
}

pub fn default_cde_config() -> CDEConfig {
    CDEConfig {
        item_surrogate_config: SPSurrogateConfig {
            n_pole_limits: [(64, 0.0), (16, 0.8), (8, 0.9)],
            ff_pole_area_ratio: 0.5,
        },
    }
}

#[derive(Debug, Clone)]
pub struct PieceMetrics {
    pub idx: usize,
    pub id: String,
    pub quantity: usize,
    pub shape: PieceShape,
    pub area: f64,
    pub perimeter: f64,
    pub centroid: [f64; 2],
    pub bounding_radius: f64,
    pub diameter: f64,
    pub solidity: f64,
    pub min_rect_angle: f64,
    pub jagua_vertices: Vec<(f32, f32)>,
}

#[derive(Debug, Clone)]
pub struct PreprocessedProblem {
    pub input: ProblemInput,
    pub pieces: Vec<PieceMetrics>,
    pub piece_index_by_id: HashMap<String, usize>,
    pub pieces_per_set: usize,
    pub a_set: f64,
    pub p_set: f64,
    pub a_set_eff: f64,
    pub b_credit: f64,
    pub n_ub: usize,
    pub n_ub_eff: usize,
    pub boundary: BoundaryConfig,
}

impl PreprocessedProblem {
    pub fn new(input: ProblemInput) -> Result<Self> {
        Self::with_boundary(input, BoundaryConfig::default())
    }

    pub fn with_boundary(input: ProblemInput, boundary: BoundaryConfig) -> Result<Self> {
        input.validate()?;
        let mut pieces = Vec::with_capacity(input.pieces.len());
        let mut piece_index_by_id = HashMap::with_capacity(input.pieces.len());

        let mut pieces_per_set = 0usize;
        let mut a_set = 0.0f64;
        let mut p_set = 0.0f64;

        for (idx, spec) in input.pieces.iter().enumerate() {
            let shape = spec.shape()?;
            let (area, perimeter, centroid, bounding_radius, diameter, solidity, min_rect_angle, jagua_pts) =
                match &shape {
                    PieceShape::Polygon(verts) => {
                        let area = polygon_area(verts);
                        let perimeter = polygon_perimeter(verts);
                        let centroid = polygon_centroid(verts);
                        let bounding_radius = bounding_radius_from_centroid(verts, centroid);
                        let diameter = polygon_diameter(verts);
                        let ch_area = polygon_area(&convex_hull(verts));
                        let solidity = if ch_area > 0.0 {
                            (area / ch_area).min(1.0)
                        } else {
                            1.0
                        };
                        let min_rect_angle = minimum_rotated_rectangle_angle(verts);
                        let cleaned = remove_collinear_vertices(verts, 1e-6);
                        let pts = cleaned
                            .into_iter()
                            .map(|[x, y]| (x as f32, y as f32))
                            .collect::<Vec<_>>();
                        (
                            area,
                            perimeter,
                            centroid,
                            bounding_radius,
                            diameter,
                            solidity,
                            min_rect_angle,
                            pts,
                        )
                    }
                    PieceShape::Circle { radius } => {
                        let r = *radius;
                        let area = PI * r * r;
                        let perimeter = 2.0 * PI * r;
                        let centroid = [0.0, 0.0];
                        let approx = circumscribed_regular_polygon(r, CIRCLE_APPROX_SIDES);
                        let bounding_radius =
                            approx.first().map(|p| p[0].hypot(p[1])).unwrap_or(r);
                        let diameter = 2.0 * r;
                        let solidity = 1.0;
                        let min_rect_angle = 0.0;
                        let pts = approx
                            .into_iter()
                            .map(|[x, y]| (x as f32, y as f32))
                            .collect::<Vec<_>>();
                        (
                            area,
                            perimeter,
                            centroid,
                            bounding_radius,
                            diameter,
                            solidity,
                            min_rect_angle,
                            pts,
                        )
                    }
                };

            pieces_per_set += spec.quantity;
            a_set += (spec.quantity as f64) * area;
            p_set += (spec.quantity as f64) * perimeter;
            piece_index_by_id.insert(spec.id.clone(), idx);

            pieces.push(PieceMetrics {
                idx,
                id: spec.id.clone(),
                quantity: spec.quantity,
                shape,
                area,
                perimeter,
                centroid,
                bounding_radius,
                diameter,
                solidity,
                min_rect_angle,
                jagua_vertices: jagua_pts,
            });
        }

        let sheet_area = input.l * input.w;
        let a_set_eff = a_set + 0.5 * p_set;
        let b_credit = 0.5 * 2.0 * (input.l + input.w); // L + W = 7500 mm² for 6000x1500
        let n_ub = if a_set > 0.0 {
            (sheet_area / a_set).floor() as usize
        } else {
            0
        };
        let n_ub_eff = if a_set_eff > 0.0 {
            ((sheet_area + b_credit) / a_set_eff).floor() as usize
        } else {
            0
        };

        Ok(Self {
            input,
            pieces,
            piece_index_by_id,
            pieces_per_set,
            a_set,
            p_set,
            a_set_eff,
            b_credit,
            n_ub,
            n_ub_eff,
            boundary,
        })
    }

    pub fn util_raw(&self, n: usize) -> f64 {
        (n as f64) * self.a_set / (self.input.l * self.input.w)
    }

    pub fn util_eff(&self, n: usize) -> f64 {
        if n == 0 {
            return 0.0;
        }
        ((n as f64) * self.a_set_eff - self.b_credit) / (self.input.l * self.input.w)
    }

    /// Case A (NestForge): items are inflated by `+sep/2`, Strip uses `offset: None`.
    #[inline]
    pub fn w_jagua_case_a(&self) -> f32 {
        (self.input.w as f32) + self.boundary.sep_safe - 2.0 * self.boundary.delta_wall
    }

    #[inline]
    pub fn l_target_case_a(&self) -> f32 {
        (self.input.l as f32) + self.boundary.sep_safe - 2.0 * self.boundary.delta_wall
    }

    #[inline]
    pub fn shift_case_a(&self) -> (f64, f64) {
        let s = -0.5 * (self.boundary.sep_safe as f64) + (self.boundary.delta_wall as f64);
        (s, s)
    }

    /// Case B (sparrow `import_instance`): items are inflated by `+sep/2` AND Strip is deflated by `sep/2` per side.
    #[inline]
    pub fn w_jagua_case_b(&self) -> f32 {
        (self.input.w as f32) + 2.0 * self.boundary.sep_safe - 2.0 * self.boundary.delta_wall
    }

    #[inline]
    pub fn l_target_case_b(&self) -> f32 {
        (self.input.l as f32) + 2.0 * self.boundary.sep_safe - 2.0 * self.boundary.delta_wall
    }

    #[inline]
    pub fn shift_case_b(&self) -> (f64, f64) {
        let s = -(self.boundary.sep_safe as f64) + (self.boundary.delta_wall as f64);
        (s, s)
    }

    pub fn build_jagua_items_case_a(
        &self,
        cde_config: CDEConfig,
        poly_simpl_tol: Option<f32>,
        narrow_concavity: Option<(f32, f32)>,
    ) -> Result<Vec<Arc<Item>>> {
        let importer =
            Importer::new(cde_config, poly_simpl_tol, narrow_concavity)
                .with_min_item_separation(self.boundary.sep_safe)?;

        let mut items = Vec::with_capacity(self.pieces.len());
        for piece in &self.pieces {
            let ext_item = ExtItem {
                id: piece.idx as u64,
                orientation: ExtOrientation {
                    rotation: ExtRotation::Continuous {},
                    reflection_axes: vec![],
                },
                shape: ExtShape::SimplePolygon(ExtSPolygon(piece.jagua_vertices.clone())),
                min_quality: None,
            };
            let imported = importer.import_item(&ext_item, piece.idx)?;
            items.push(imported);
        }
        Ok(items)
    }

    pub fn build_jagua_instance_from_items(
        &self,
        base_items: &[Arc<Item>],
        n_sets: usize,
        init_width: f32,
        cde_config: CDEConfig,
    ) -> Result<SPInstance> {
        let items = self
            .pieces
            .iter()
            .zip(base_items.iter())
            .map(|(piece, item)| (Arc::clone(item), piece.quantity * n_sets))
            .collect();

        let base_strip = Strip::new(
            self.w_jagua_case_a(),
            cde_config,
            ShapeModifyConfig {
                offset: None,
                simplify_tolerance: None,
                narrow_concavity_cutoff: None,
            },
            init_width.max(1.0),
        )?;

        Ok(SPInstance::new(items, base_strip))
    }

    pub fn build_jagua_instance_case_a(
        &self,
        n_sets: usize,
        init_width: f32,
        cde_config: CDEConfig,
        poly_simpl_tol: Option<f32>,
        narrow_concavity: Option<(f32, f32)>,
    ) -> Result<SPInstance> {
        let base_items =
            self.build_jagua_items_case_a(cde_config, poly_simpl_tol, narrow_concavity)?;
        self.build_jagua_instance_from_items(&base_items, n_sets, init_width, cde_config)
    }

    pub fn build_ext_sp_instance_case_b(&self, name: &str, n_sets: usize) -> ExtSPInstance {
        self.build_ext_sp_instance_case_b_with_rotation(name, n_sets, ExtRotation::Continuous {})
    }

    pub fn build_ext_sp_instance_case_b_with_rotation(
        &self,
        name: &str,
        n_sets: usize,
        rotation: ExtRotation,
    ) -> ExtSPInstance {
        let items = self
            .pieces
            .iter()
            .map(|piece| ExtSPItem {
                base: ExtItem {
                    id: piece.idx as u64,
                    orientation: ExtOrientation {
                        rotation: rotation.clone(),
                        reflection_axes: vec![],
                    },
                    shape: ExtShape::SimplePolygon(ExtSPolygon(piece.jagua_vertices.clone())),
                    min_quality: None,
                },
                demand: (piece.quantity * n_sets) as u64,
            })
            .collect();

        ExtSPInstance {
            name: name.to_string(),
            min_item_separation: self.boundary.sep_safe,
            items,
            strip_height: self.w_jagua_case_b(),
        }
    }
}
