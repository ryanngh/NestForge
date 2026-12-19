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
    pub origin_shift: [f64; 2],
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
    pub has_impossible_piece: bool,
    pub boundary: BoundaryConfig,
}

fn piece_fits_sheet(shape: &PieceShape, min_rect_angle: f64, l: f64, w: f64) -> bool {
    match shape {
        PieceShape::Circle { radius } => 2.0 * (*radius) <= l.min(w) + 1e-6,
        PieceShape::Polygon(verts) => {
            if verts.is_empty() {
                return false;
            }
            let fits_at = |theta: f64| -> bool {
                let (s, c) = theta.sin_cos();
                let mut min_x = f64::INFINITY;
                let mut max_x = f64::NEG_INFINITY;
                let mut min_y = f64::INFINITY;
                let mut max_y = f64::NEG_INFINITY;
                for &[x, y] in verts {
                    let rx = x * c - y * s;
                    let ry = x * s + y * c;
                    if rx < min_x {
                        min_x = rx;
                    }
                    if rx > max_x {
                        max_x = rx;
                    }
                    if ry < min_y {
                        min_y = ry;
                    }
                    if ry > max_y {
                        max_y = ry;
                    }
                }
                let bw = max_x - min_x;
                let bh = max_y - min_y;
                (bw <= l + 1e-6 && bh <= w + 1e-6) || (bh <= l + 1e-6 && bw <= w + 1e-6)
            };

            if fits_at(min_rect_angle) || fits_at(min_rect_angle + std::f64::consts::FRAC_PI_2) {
                return true;
            }
            for k in 0..720 {
                let theta = (k as f64) * PI / 720.0;
                if fits_at(theta) {
                    return true;
                }
            }
            false
        }
    }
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
        let mut a_set_eff = 0.0f64;
        let mut has_impossible_piece = false;
        let mut all_circles = true;
        let mut circle_r_min = f64::INFINITY;
        let mut circle_r_max = f64::NEG_INFINITY;
        let mut total_circle_qty = 0usize;

        let exact_importer =
            Importer::new(default_cde_config(), None, None).with_min_item_separation(1.0)?;

        for (idx, spec) in input.pieces.iter().enumerate() {
            let shape = spec.shape()?;
            let (area, perimeter, centroid, bounding_radius, diameter, solidity, min_rect_angle, origin_shift, jagua_pts) =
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
                        let mut min_x = f64::INFINITY;
                        let mut max_x = f64::NEG_INFINITY;
                        let mut min_y = f64::INFINITY;
                        let mut max_y = f64::NEG_INFINITY;
                        let mut max_abs = 0.0_f64;
                        for &[x, y] in verts {
                            min_x = min_x.min(x);
                            max_x = max_x.max(x);
                            min_y = min_y.min(y);
                            max_y = max_y.max(y);
                            max_abs = max_abs.max(x.abs()).max(y.abs());
                        }
                        let origin_shift = if max_abs > 1000.0 {
                            [0.5 * (min_x + max_x), 0.5 * (min_y + max_y)]
                        } else {
                            [0.0, 0.0]
                        };
                        let cleaned = if origin_shift != [0.0, 0.0] {
                            let shifted: Vec<[f64; 2]> = verts
                                .iter()
                                .map(|&[x, y]| [x - origin_shift[0], y - origin_shift[1]])
                                .collect();
                            remove_collinear_vertices(&shifted, 1e-6)
                        } else {
                            remove_collinear_vertices(verts, 1e-6)
                        };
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
                            origin_shift,
                            pts,
                        )
                    }
                    PieceShape::Circle { radius } => {
                        let r = *radius;
                        let area = PI * r * r;
                        let perimeter = 2.0 * PI * r;
                        let centroid = [0.0, 0.0];
                        let sides = if r >= 200.0 { 128 } else { CIRCLE_APPROX_SIDES };
                        let mut approx = circumscribed_regular_polygon(r, sides);
                        let bounding_radius =
                            approx.first().map(|p| p[0].hypot(p[1])).unwrap_or(r);
                        // For exact sheet-width/length circles (2*r == W or L), trim only the tiny
                        // <= 0.01 mm delta_wall/EPS_IN overshoot at the flat wall tangent edges of
                        // the jagua proxy so the circle fits inside w_jagua/l_target while keeping
                        // full circumscribed radius everywhere else (>= 1.005 mm pairwise gap).
                        let sep_f64 = boundary.sep_safe as f64;
                        let wall_f64 = boundary.delta_wall as f64;
                        if 2.0 * r <= input.w + 1e-6 {
                            let w_jagua = input.w + sep_f64 - 2.0 * wall_f64;
                            let y_cap = 0.5 * (w_jagua - sep_f64) - 0.005;
                            if r > y_cap && y_cap > 0.0 {
                                for p in &mut approx {
                                    if p[1].abs() > y_cap {
                                        p[1] = p[1].clamp(-y_cap, y_cap);
                                    }
                                }
                            }
                        }
                        if 2.0 * r <= input.l + 1e-6 {
                            let l_jagua = input.l + sep_f64 - 2.0 * wall_f64;
                            let x_cap = 0.5 * (l_jagua - sep_f64) - 0.005;
                            if r > x_cap && x_cap > 0.0 {
                                for p in &mut approx {
                                    if p[0].abs() > x_cap {
                                        p[0] = p[0].clamp(-x_cap, x_cap);
                                    }
                                }
                            }
                        }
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
                            [0.0, 0.0],
                            pts,
                        )
                    }
                };

            pieces_per_set += spec.quantity;
            a_set += (spec.quantity as f64) * area;
            p_set += (spec.quantity as f64) * perimeter;

            if spec.quantity > 0 {
                if !piece_fits_sheet(&shape, min_rect_angle, input.l, input.w) {
                    has_impossible_piece = true;
                }
                let convex_inf = area + 0.5 * perimeter + PI * 0.25;
                let inf_area = match &shape {
                    PieceShape::Circle { radius } => {
                        let r = *radius;
                        if r < circle_r_min {
                            circle_r_min = r;
                        }
                        if r > circle_r_max {
                            circle_r_max = r;
                        }
                        total_circle_qty += spec.quantity;
                        PI * (r + 0.5) * (r + 0.5)
                    }
                    PieceShape::Polygon(_) => {
                        all_circles = false;
                        let ext_item = ExtItem {
                            id: idx as u64,
                            orientation: ExtOrientation {
                                rotation: ExtRotation::Continuous {},
                                reflection_axes: vec![],
                            },
                            shape: ExtShape::SimplePolygon(ExtSPolygon(jagua_pts.clone())),
                            min_quality: None,
                        };
                        let cd_area = exact_importer
                            .import_item(&ext_item, idx)
                            .map(|it| it.shape_cd().area() as f64)
                            .unwrap_or(convex_inf);
                        cd_area.min(convex_inf).max(area) * (1.0 - 2e-4)
                    }
                };
                a_set_eff += (spec.quantity as f64) * inf_area;
            }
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
                origin_shift,
                jagua_vertices: jagua_pts,
            });
        }

        let sheet_area = input.l * input.w;
        let b_credit = 0.5 * 2.0 * (input.l + input.w); // L + W = 7500 mm² for 6000x1500
        let (n_ub, mut n_ub_eff) = if has_impossible_piece || a_set <= 0.0 || a_set_eff <= 0.0 {
            (0usize, 0usize)
        } else {
            let ub = (sheet_area / a_set).floor() as usize;
            let ub_eff = (((sheet_area + b_credit) / a_set_eff).floor() as usize).min(ub);
            (ub, ub_eff)
        };

        // Groemer (1960) / Thue exact upper bound for equal-radius pure-circle inputs.
        if !has_impossible_piece
            && all_circles
            && total_circle_qty > 0
            && (circle_r_max - circle_r_min) <= 1e-4
        {
            let r = 0.5 * (circle_r_min + circle_r_max);
            let r_inf = r + 0.5;
            let cell_area = 2.0 * 3.0_f64.sqrt() * r_inf * r_inf;
            let box_inf = (input.l + 1.0) * (input.w + 1.0)
                - (4.0 - 2.0 * 3.0_f64.sqrt()) * r_inf * r_inf;
            if box_inf > 0.0 && cell_area > 0.0 {
                let max_disks = ((box_inf + 1e-6) / cell_area).floor().max(0.0) as usize;
                n_ub_eff = n_ub_eff.min(max_disks / total_circle_qty);
            }
        }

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
            has_impossible_piece,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{PieceSpec, ProblemInput};

    fn make_rect_input(w_rect: f64, h_rect: f64, qty: usize) -> ProblemInput {
        ProblemInput {
            l: 6000.0,
            w: 1500.0,
            pieces: vec![PieceSpec {
                id: "R".to_string(),
                quantity: qty,
                vertices: Some(vec![
                    [0.0, 0.0],
                    [w_rect, 0.0],
                    [w_rect, h_rect],
                    [0.0, h_rect],
                ]),
                radius: None,
            }],
        }
    }

    #[test]
    fn test_deep_concave_256v_comb_exact_offset_area() {
        // Construct a 256-vertex deep comb with 63 narrow notches (0.6 mm wide, 180 mm deep).
        // The +0.5 mm Minkowski buffer completely merges across each 0.6 mm notch,
        // so true inflated area is far smaller than naive `area + 0.5 * perimeter`.
        let n_teeth = 64usize;
        let tooth_w = 6.0;
        let notch_w = 0.6;
        let pitch = tooth_w + notch_w;
        let base_h = 20.0;
        let tooth_h = 180.0;
        let total_w = (n_teeth as f64) * tooth_w + ((n_teeth - 1) as f64) * notch_w;
        let mut verts = Vec::with_capacity(256);
        verts.push([0.0, 0.0]);
        verts.push([total_w, 0.0]);
        for i in (0..n_teeth).rev() {
            let x_left = (i as f64) * pitch;
            let x_right = x_left + tooth_w;
            verts.push([x_right, base_h + tooth_h]);
            verts.push([x_left, base_h + tooth_h]);
            if i > 0 {
                verts.push([x_left, base_h]);
                verts.push([x_left - notch_w, base_h]);
            }
        }
        assert_eq!(verts.len(), 256);

        let input = ProblemInput {
            l: 6000.0,
            w: 1500.0,
            pieces: vec![PieceSpec {
                id: "COMB256".to_string(),
                quantity: 1,
                vertices: Some(verts),
                radius: None,
            }],
        };
        let pre = PreprocessedProblem::new(input).unwrap();
        let naive_a_eff = pre.a_set + 0.5 * pre.p_set;
        let naive_ub_eff = ((6000.0 * 1500.0 + pre.b_credit) / naive_a_eff).floor() as usize;
        assert!(
            pre.a_set_eff < naive_a_eff * 0.96,
            "expected exact offset area ({:.1}) << naive a + 0.5*p ({:.1})",
            pre.a_set_eff,
            naive_a_eff
        );
        assert!(
            pre.n_ub_eff > naive_ub_eff,
            "exact n_ub_eff ({}) should strictly exceed naive ({})",
            pre.n_ub_eff,
            naive_ub_eff
        );
    }

    #[test]
    fn test_equal_radius_circles_groemer_thue_bound() {
        let r = 100.0;
        let input = ProblemInput {
            l: 6000.0,
            w: 1500.0,
            pieces: vec![PieceSpec {
                id: "C".to_string(),
                quantity: 1,
                vertices: None,
                radius: Some(r),
            }],
        };
        let pre = PreprocessedProblem::new(input).unwrap();
        let raw_inf_ub = ((6000.0 * 1500.0 + pre.b_credit) / pre.a_set_eff).floor() as usize;
        assert!(
            pre.n_ub_eff < raw_inf_ub,
            "Groemer/Thue bound ({}) should tighten raw inflated area bound ({})",
            pre.n_ub_eff,
            raw_inf_ub
        );
        assert!(pre.n_ub_eff >= 250 && pre.n_ub_eff <= 265);
    }

    #[test]
    fn test_multi_radius_circles_not_capped_by_thue() {
        let input = ProblemInput {
            l: 6000.0,
            w: 1500.0,
            pieces: vec![
                PieceSpec {
                    id: "C_BIG".to_string(),
                    quantity: 1,
                    vertices: None,
                    radius: Some(200.0),
                },
                PieceSpec {
                    id: "C_SMALL".to_string(),
                    quantity: 1,
                    vertices: None,
                    radius: Some(25.0),
                },
            ],
        };
        let pre = PreprocessedProblem::new(input).unwrap();
        let raw_inf_ub = ((6000.0 * 1500.0 + pre.b_credit) / pre.a_set_eff).floor() as usize;
        assert_eq!(pre.n_ub_eff, raw_inf_ub.min(pre.n_ub));
    }

    #[test]
    fn test_impossible_and_diagonal_rod_feasibility() {
        let pre_imp = PreprocessedProblem::new(make_rect_input(6250.0, 40.0, 1)).unwrap();
        assert!(pre_imp.has_impossible_piece);
        assert_eq!(pre_imp.n_ub, 0);
        assert_eq!(pre_imp.n_ub_eff, 0);

        // 6100 x 40 mm rod fits diagonally in 6000 x 1500 (diagonal = 6184.66 mm).
        let pre_diag = PreprocessedProblem::new(make_rect_input(6100.0, 40.0, 1)).unwrap();
        assert!(!pre_diag.has_impossible_piece);
        assert!(pre_diag.n_ub_eff > 0);
    }
}
