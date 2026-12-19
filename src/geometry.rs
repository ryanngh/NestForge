use std::f64::consts::PI;

pub const CIRCLE_APPROX_SIDES: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aabb {
    pub x_min: f64,
    pub y_min: f64,
    pub x_max: f64,
    pub y_max: f64,
}

impl Aabb {
    pub fn from_points(pts: &[[f64; 2]]) -> Self {
        let mut x_min = f64::INFINITY;
        let mut y_min = f64::INFINITY;
        let mut x_max = f64::NEG_INFINITY;
        let mut y_max = f64::NEG_INFINITY;
        for &[x, y] in pts {
            x_min = x_min.min(x);
            y_min = y_min.min(y);
            x_max = x_max.max(x);
            y_max = y_max.max(y);
        }
        Self {
            x_min,
            y_min,
            x_max,
            y_max,
        }
    }

    pub fn from_circle(center: [f64; 2], radius: f64) -> Self {
        Self {
            x_min: center[0] - radius,
            y_min: center[1] - radius,
            x_max: center[0] + radius,
            y_max: center[1] + radius,
        }
    }

    #[inline]
    pub fn min_distance(&self, other: &Self) -> f64 {
        let dx = (self.x_min - other.x_max)
            .max(other.x_min - self.x_max)
            .max(0.0);
        let dy = (self.y_min - other.y_max)
            .max(other.y_min - self.y_max)
            .max(0.0);
        dx.hypot(dy)
    }
}

#[derive(Debug, Clone)]
pub struct RigidFit {
    pub theta: f64,
    pub max_err: f64,
    pub fitted_vertices: Vec<[f64; 2]>,
}

pub fn polygon_signed_area(verts: &[[f64; 2]]) -> f64 {
    let n = verts.len();
    if n < 3 {
        return 0.0;
    }
    let mut sum = 0.0;
    for i in 0..n {
        let [x0, y0] = verts[i];
        let [x1, y1] = verts[(i + 1) % n];
        sum += x0 * y1 - x1 * y0;
    }
    0.5 * sum
}

pub fn polygon_area(verts: &[[f64; 2]]) -> f64 {
    polygon_signed_area(verts).abs()
}

pub fn polygon_perimeter(verts: &[[f64; 2]]) -> f64 {
    let n = verts.len();
    if n < 2 {
        return 0.0;
    }
    let mut perim = 0.0;
    for i in 0..n {
        let [x0, y0] = verts[i];
        let [x1, y1] = verts[(i + 1) % n];
        perim += (x1 - x0).hypot(y1 - y0);
    }
    perim
}

pub fn polygon_centroid(verts: &[[f64; 2]]) -> [f64; 2] {
    let n = verts.len();
    if n == 0 {
        return [0.0, 0.0];
    }
    let mut area2 = 0.0;
    let mut cx_num = 0.0;
    let mut cy_num = 0.0;
    for i in 0..n {
        let [x0, y0] = verts[i];
        let [x1, y1] = verts[(i + 1) % n];
        let cross = x0 * y1 - x1 * y0;
        area2 += cross;
        cx_num += (x0 + x1) * cross;
        cy_num += (y0 + y1) * cross;
    }
    if area2.abs() < 1e-12 {
        let inv = 1.0 / (n as f64);
        let sx: f64 = verts.iter().map(|p| p[0]).sum();
        let sy: f64 = verts.iter().map(|p| p[1]).sum();
        return [sx * inv, sy * inv];
    }
    let denom = 3.0 * area2;
    [cx_num / denom, cy_num / denom]
}

#[inline]
fn cross_oab(o: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
}

/// Andrew's monotone chain convex hull in CCW order (no duplicate closing vertex).
pub fn convex_hull(points: &[[f64; 2]]) -> Vec<[f64; 2]> {
    let mut pts = points.to_vec();
    pts.sort_by(|a, b| a[0].total_cmp(&b[0]).then_with(|| a[1].total_cmp(&b[1])));
    pts.dedup_by(|a, b| (a[0] - b[0]).abs() <= 1e-12 && (a[1] - b[1]).abs() <= 1e-12);

    if pts.len() <= 2 {
        return pts;
    }

    let mut lower: Vec<[f64; 2]> = Vec::with_capacity(pts.len());
    for &p in &pts {
        while lower.len() >= 2 && cross_oab(lower[lower.len() - 2], lower[lower.len() - 1], p) <= 0.0
        {
            lower.pop();
        }
        lower.push(p);
    }

    let mut upper: Vec<[f64; 2]> = Vec::with_capacity(pts.len());
    for &p in pts.iter().rev() {
        while upper.len() >= 2 && cross_oab(upper[upper.len() - 2], upper[upper.len() - 1], p) <= 0.0
        {
            upper.pop();
        }
        upper.push(p);
    }

    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

pub fn polygon_diameter(verts: &[[f64; 2]]) -> f64 {
    let hull = convex_hull(verts);
    let m = hull.len();
    if m < 2 {
        return 0.0;
    }
    let mut max_d2 = 0.0_f64;
    for i in 0..m {
        for j in (i + 1)..m {
            let dx = hull[j][0] - hull[i][0];
            let dy = hull[j][1] - hull[i][1];
            max_d2 = max_d2.max(dx * dx + dy * dy);
        }
    }
    max_d2.sqrt()
}

pub fn bounding_radius_from_centroid(verts: &[[f64; 2]], centroid: [f64; 2]) -> f64 {
    verts
        .iter()
        .map(|&[x, y]| (x - centroid[0]).hypot(y - centroid[1]))
        .fold(0.0_f64, f64::max)
}

/// Returns a rotation angle (in radians) that aligns the polygon's minimum-area enclosing
/// rectangle horizontally (longest side along the x-axis).
pub fn minimum_rotated_rectangle_angle(verts: &[[f64; 2]]) -> f64 {
    let hull = convex_hull(verts);
    let m = hull.len();
    if m < 2 {
        return 0.0;
    }
    let mut best_area = f64::INFINITY;
    let mut best_angle = 0.0;

    for i in 0..m {
        let p0 = hull[i];
        let p1 = hull[(i + 1) % m];
        let dx = p1[0] - p0[0];
        let dy = p1[1] - p0[1];
        if dx.hypot(dy) < 1e-12 {
            continue;
        }
        let edge_angle = dy.atan2(dx);
        let rot = -edge_angle;
        let (sin_r, cos_r) = rot.sin_cos();

        let mut min_x = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for &[x, y] in &hull {
            let rx = x * cos_r - y * sin_r;
            let ry = x * sin_r + y * cos_r;
            min_x = min_x.min(rx);
            max_x = max_x.max(rx);
            min_y = min_y.min(ry);
            max_y = max_y.max(ry);
        }
        let w = max_x - min_x;
        let h = max_y - min_y;
        let area = w * h;
        if area < best_area {
            best_area = area;
            // If taller than wide, rotate an extra 90 deg so the long axis aligns with x.
            best_angle = if h > w { rot + PI * 0.5 } else { rot };
        }
    }
    best_angle.rem_euclid(2.0 * PI)
}

/// Regular CCW polygon circumscribing a circle of `radius` centered at `(0, 0)`.
/// Phase-shifted by `PI / sides` so for any multiple-of-4 `sides` (e.g. 64, 128),
/// top/bottom/left/right edges are flat at exact `±radius` (zero axis vertex spikes),
/// while every edge midpoint lies at distance `radius` and vertices sit at
/// `R_outer = radius / cos(PI / sides)`, strictly containing the true disk.
pub fn circumscribed_regular_polygon(radius: f64, sides: usize) -> Vec<[f64; 2]> {
    assert!(sides >= 3, "circumscribed polygon requires >= 3 sides");
    let r_outer = radius / (PI / (sides as f64)).cos();
    let phase = PI / (sides as f64);
    (0..sides)
        .map(|k| {
            let angle = phase + 2.0 * PI * (k as f64) / (sides as f64);
            [r_outer * angle.cos(), r_outer * angle.sin()]
        })
        .collect()
}

/// Removes nearly collinear intermediate vertices for internal CDE speedup.
/// Never alters the original input vertex slice used for final output reconstruction.
pub fn remove_collinear_vertices(verts: &[[f64; 2]], eps: f64) -> Vec<[f64; 2]> {
    let n = verts.len();
    if n <= 3 {
        return verts.to_vec();
    }
    let mut cur = verts.to_vec();
    loop {
        let m = cur.len();
        if m <= 3 {
            break;
        }
        let mut next = Vec::with_capacity(m);
        let mut removed_any = false;
        for i in 0..m {
            let prev = if next.is_empty() {
                cur[m - 1]
            } else {
                *next.last().unwrap()
            };
            let curr = cur[i];
            let nxt = cur[(i + 1) % m];
            // Only remove if enough vertices remain across already-kept + remaining.
            let remaining_after = m - 1 - i;
            if next.len() + remaining_after < 3 {
                next.push(curr);
                continue;
            }
            let vx = nxt[0] - prev[0];
            let vy = nxt[1] - prev[1];
            let len = vx.hypot(vy);
            if len <= 1e-12 {
                removed_any = true;
                continue;
            }
            let ux = curr[0] - prev[0];
            let uy = curr[1] - prev[1];
            let cross = (vx * uy - vy * ux).abs();
            let dot = vx * ux + vy * uy;
            if cross <= eps * len && dot >= -eps * len && dot <= len * len + eps * len {
                removed_any = true;
            } else {
                next.push(curr);
            }
        }
        cur = next;
        if !removed_any {
            break;
        }
    }
    if cur.len() < 3 {
        verts.to_vec()
    } else {
        cur
    }
}

#[inline]
pub fn transform_point(p: [f64; 2], theta: f64, tx: f64, ty: f64) -> [f64; 2] {
    let (s, c) = theta.sin_cos();
    [tx + c * p[0] - s * p[1], ty + s * p[0] + c * p[1]]
}

/// Official `.docx` rigid-transformation fit using mean-centered complex rotation.
/// Fits `Q_i ≈ Q_bar + Rot(theta) * (P_i - P_bar)`.
pub fn fit_rigid_transform(orig: &[[f64; 2]], submitted: &[[f64; 2]]) -> Option<RigidFit> {
    let m = orig.len();
    if m < 3 || submitted.len() != m {
        return None;
    }
    for &[x, y] in submitted {
        if !x.is_finite() || !y.is_finite() {
            return None;
        }
    }

    let inv_m = 1.0 / (m as f64);
    let mut p_bar = [0.0, 0.0];
    let mut q_bar = [0.0, 0.0];
    for i in 0..m {
        p_bar[0] += orig[i][0];
        p_bar[1] += orig[i][1];
        q_bar[0] += submitted[i][0];
        q_bar[1] += submitted[i][1];
    }
    p_bar[0] *= inv_m;
    p_bar[1] *= inv_m;
    q_bar[0] *= inv_m;
    q_bar[1] *= inv_m;

    let mut re = 0.0;
    let mut im = 0.0;
    for i in 0..m {
        let ux = orig[i][0] - p_bar[0];
        let uy = orig[i][1] - p_bar[1];
        let vx = submitted[i][0] - q_bar[0];
        let vy = submitted[i][1] - q_bar[1];
        re += ux * vx + uy * vy;
        im += ux * vy - uy * vx;
    }

    let norm = re.hypot(im);
    if !norm.is_finite() || norm < 1e-12 {
        return None;
    }
    let cos_t = re / norm;
    let sin_t = im / norm;
    let theta = im.atan2(re).rem_euclid(2.0 * PI);

    let mut max_err = 0.0_f64;
    let mut fitted_vertices = Vec::with_capacity(m);
    for i in 0..m {
        let ux = orig[i][0] - p_bar[0];
        let uy = orig[i][1] - p_bar[1];
        let fx = q_bar[0] + cos_t * ux - sin_t * uy;
        let fy = q_bar[1] + sin_t * ux + cos_t * uy;
        let err = (submitted[i][0] - fx).hypot(submitted[i][1] - fy);
        max_err = max_err.max(err);
        fitted_vertices.push([fx, fy]);
    }

    Some(RigidFit {
        theta,
        max_err,
        fitted_vertices,
    })
}

#[inline]
pub fn point_to_segment_dist(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let abx = b[0] - a[0];
    let aby = b[1] - a[1];
    let len2 = abx * abx + aby * aby;
    if len2 <= 1e-24 {
        return (p[0] - a[0]).hypot(p[1] - a[1]);
    }
    let t = (((p[0] - a[0]) * abx + (p[1] - a[1]) * aby) / len2).clamp(0.0, 1.0);
    let proj_x = a[0] + t * abx;
    let proj_y = a[1] + t * aby;
    (p[0] - proj_x).hypot(p[1] - proj_y)
}

#[inline]
pub fn segment_to_segment_dist(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> f64 {
    let ax_min = a[0].min(b[0]);
    let ax_max = a[0].max(b[0]);
    let ay_min = a[1].min(b[1]);
    let ay_max = a[1].max(b[1]);
    let cx_min = c[0].min(d[0]);
    let cx_max = c[0].max(d[0]);
    let cy_min = c[1].min(d[1]);
    let cy_max = c[1].max(d[1]);

    if ax_max >= cx_min && cx_max >= ax_min && ay_max >= cy_min && cy_max >= ay_min {
        let o1 = cross_oab(a, b, c);
        let o2 = cross_oab(a, b, d);
        let o3 = cross_oab(c, d, a);
        let o4 = cross_oab(c, d, b);
        if ((o1 > 0.0 && o2 < 0.0) || (o1 < 0.0 && o2 > 0.0))
            && ((o3 > 0.0 && o4 < 0.0) || (o3 < 0.0 && o4 > 0.0))
        {
            return 0.0;
        }
    }

    point_to_segment_dist(a, c, d)
        .min(point_to_segment_dist(b, c, d))
        .min(point_to_segment_dist(c, a, b))
        .min(point_to_segment_dist(d, a, b))
}

pub fn point_in_polygon_inclusive(p: [f64; 2], poly: &[[f64; 2]]) -> bool {
    let n = poly.len();
    if n < 3 {
        return false;
    }
    let mut inside = false;
    for i in 0..n {
        let a = poly[i];
        let b = poly[(i + 1) % n];
        if point_to_segment_dist(p, a, b) <= 1e-12 {
            return true;
        }
        let cond_y = (a[1] > p[1]) != (b[1] > p[1]);
        if cond_y {
            let x_intersect = a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
            if p[0] < x_intersect {
                inside = !inside;
            }
        }
    }
    inside
}

pub fn polygon_to_polygon_dist(poly_a: &[[f64; 2]], poly_b: &[[f64; 2]]) -> f64 {
    if poly_a.is_empty() || poly_b.is_empty() {
        return f64::INFINITY;
    }
    if point_in_polygon_inclusive(poly_a[0], poly_b)
        || point_in_polygon_inclusive(poly_b[0], poly_a)
    {
        return 0.0;
    }
    let na = poly_a.len();
    let nb = poly_b.len();
    let mut min_d = f64::INFINITY;
    for i in 0..na {
        let a0 = poly_a[i];
        let a1 = poly_a[(i + 1) % na];
        for j in 0..nb {
            let b0 = poly_b[j];
            let b1 = poly_b[(j + 1) % nb];
            let d = segment_to_segment_dist(a0, a1, b0, b1);
            if d == 0.0 {
                return 0.0;
            }
            min_d = min_d.min(d);
        }
    }
    min_d
}

pub fn circle_to_polygon_dist(center: [f64; 2], radius: f64, poly: &[[f64; 2]]) -> f64 {
    if poly.is_empty() {
        return f64::INFINITY;
    }
    if point_in_polygon_inclusive(center, poly) {
        return 0.0;
    }
    let n = poly.len();
    let mut min_edge_d = f64::INFINITY;
    for i in 0..n {
        let d = point_to_segment_dist(center, poly[i], poly[(i + 1) % n]);
        min_edge_d = min_edge_d.min(d);
    }
    let signed = min_edge_d - radius;
    if signed <= 0.0 {
        return 0.0;
    }
    // Also guard against polygon being strictly inside the circle.
    if point_in_circle_inclusive(poly[0], center, radius) {
        return 0.0;
    }
    signed
}

#[inline]
fn point_in_circle_inclusive(p: [f64; 2], center: [f64; 2], radius: f64) -> bool {
    (p[0] - center[0]).hypot(p[1] - center[1]) <= radius + 1e-12
}

pub fn circle_to_circle_dist(c1: [f64; 2], r1: f64, c2: [f64; 2], r2: f64) -> f64 {
    let center_dist = (c1[0] - c2[0]).hypot(c1[1] - c2[1]);
    (center_dist - (r1 + r2)).max(0.0)
}
