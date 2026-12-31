//! Outline of a brush tip, for the on-screen brush cursor (Krita shows the tip shape under the pen).
//!
//! The outline is the boundary of the tip mask the rasteriser produces, so it follows the same geometry and
//! angle convention as the dabs. Speckles and holes are dropped by keeping only the largest outer loop.

use std::collections::HashMap;

use super::krita_mask::AutoMaskShape;
use super::tip::{BrushTipRasterizer, BrushTipType, PredefinedTipData};

/// Tips narrower than this (canvas px) keep the cursor circle. The outline would be a few pixels of noise.
pub const MIN_OUTLINE_DIAMETER_PX: f32 = 6.0;
/// Tips wider than this (canvas px) keep the cursor circle, so the mask buffer stays bounded.
pub const MAX_OUTLINE_DIAMETER_PX: f32 = 2048.0;
/// Mask alpha at or above this counts as inside the tip.
const INSIDE_ALPHA: u8 = 128;
/// Douglas-Peucker tolerance in canvas px. Removes the 1 px staircase of the pixel boundary.
const SIMPLIFY_TOLERANCE_PX: f32 = 0.6;

type Point = (f32, f32);
type Lattice = (i32, i32);

/// Outline of `tip` at `diameter` (canvas px), rotated by `angle_radians` in the engine's dab convention.
///
/// Returns a closed polygon in canvas px, relative to the dab centre, with y pointing up. Rotating it by
/// `angle_radians` counter-clockwise in that frame gives the dab rotation the engine used. An empty result
/// means there is no outline, and the caller draws the circle instead.
pub fn tip_outline_points(tip: &BrushTipType, diameter: f32, softness: f32, antialias: bool, shape: AutoMaskShape, angle_radians: f32) -> Vec<Point> {
    if !diameter.is_finite() || !(MIN_OUTLINE_DIAMETER_PX..=MAX_OUTLINE_DIAMETER_PX).contains(&diameter) {
        return Vec::new();
    }
    let angle = if angle_radians.is_finite() { angle_radians } else { 0.0 };
    let Some((alpha, width, height, centre)) = render_tip_alpha(tip, diameter, softness, antialias, shape, angle) else {
        return Vec::new();
    };
    let inside: Vec<bool> = alpha.iter().map(|&a| a >= INSIDE_ALPHA).collect();
    let lattice_loop = largest_outer_loop(&inside, width, height);
    if lattice_loop.len() < 3 {
        return Vec::new();
    }
    // Pixel corners to centre-relative canvas px. Mask row 0 is the top, so y flips to point up.
    let centred: Vec<Point> = lattice_loop.iter().map(|&(x, y)| (x as f32 - centre.0, centre.1 - y as f32)).collect();
    simplify_closed(&centred, SIMPLIFY_TOLERANCE_PX)
}

/// Largest distance from the dab centre to an outline point, in canvas px. Zero for an empty outline.
pub fn outline_radius(points: &[Point]) -> f32 {
    points.iter().map(|&(x, y)| (x * x + y * y).sqrt()).fold(0.0, f32::max)
}

/// Renders the tip alpha with the rasteriser the dabs use, centred on the mask centre.
/// Returns (alpha, width, height, centre in mask px). The rasteriser gets the engine angle negated (see engine.rs).
fn render_tip_alpha(tip: &BrushTipType, diameter: f32, softness: f32, antialias: bool, shape: AutoMaskShape, angle_radians: f32) -> Option<(Vec<u8>, usize, usize, Point)> {
    let rasterizer = BrushTipRasterizer::new();
    let mut buffer = Vec::new();
    let mask_angle = -angle_radians;
    match tip {
        BrushTipType::Auto { aspect_ratio, .. } => {
            let radius = diameter * 0.5;
            // Same mask size the rasteriser uses for an auto dab, so the centre sits on its middle pixel corner.
            let size = (radius * 2.0).ceil() as usize + 2;
            let centre = size as f32 * 0.5;
            let (width, height) = rasterizer.render_auto_brush(radius, aspect_ratio.clamp(0.01, 1.0), mask_angle, softness.clamp(0.0, 1.0), centre, centre, antialias, shape, &mut buffer);
            copy_alpha(&buffer, width, height, (centre, centre))
        }
        BrushTipType::Predefined { tip_data, scale, .. } => render_predefined_alpha(&rasterizer, tip_data, diameter * scale, mask_angle, &mut buffer),
    }
}

/// Image tips: the mask is the rasteriser's output box, centred on its middle.
fn render_predefined_alpha(rasterizer: &BrushTipRasterizer, tip: &PredefinedTipData, target_diameter: f32, mask_angle: f32, buffer: &mut Vec<u8>) -> Option<(Vec<u8>, usize, usize, Point)> {
    if tip.width == 0 || tip.height == 0 || tip.mask.len() < (tip.width as usize) * (tip.height as usize) || !(target_diameter > 0.0) {
        return None;
    }
    // Mirrors render_predefined_tip's box: width = target, height = target * h / w (both plus 2 px).
    let size_x = target_diameter.ceil() as usize + 2;
    let size_y = (tip.height as f32 * target_diameter / tip.width as f32).ceil() as usize + 2;
    let centre = (size_x as f32 * 0.5, size_y as f32 * 0.5);
    let (width, height) = rasterizer.render_predefined_tip(tip, target_diameter, mask_angle, centre.0, centre.1, buffer);
    copy_alpha(buffer, width, height, centre)
}

fn copy_alpha(buffer: &[u8], width: usize, height: usize, centre: Point) -> Option<(Vec<u8>, usize, usize, Point)> {
    if width == 0 || height == 0 || buffer.len() < width * height {
        return None;
    }
    Some((buffer[..width * height].to_vec(), width, height, centre))
}

/// Boundary edges of the inside cells, each directed so the inside is on one fixed side. Lattice corners are integer
/// mask px, so a cell (x, y) spans corners (x, y) to (x+1, y+1).
fn boundary_edges(inside: &[bool], width: usize, height: usize) -> Vec<(Lattice, Lattice)> {
    let is_inside = |x: isize, y: isize| -> bool {
        x >= 0 && y >= 0 && (x as usize) < width && (y as usize) < height && inside[y as usize * width + x as usize]
    };
    let mut edges = Vec::new();
    for y in 0..height {
        for x in 0..width {
            if !inside[y * width + x] {
                continue;
            }
            let (xi, yi) = (x as isize, y as isize);
            let (x0, y0) = (xi as i32, yi as i32);
            if !is_inside(xi, yi - 1) {
                edges.push(((x0, y0), (x0 + 1, y0)));
            }
            if !is_inside(xi + 1, yi) {
                edges.push(((x0 + 1, y0), (x0 + 1, y0 + 1)));
            }
            if !is_inside(xi, yi + 1) {
                edges.push(((x0 + 1, y0 + 1), (x0, y0 + 1)));
            }
            if !is_inside(xi - 1, yi) {
                edges.push(((x0, y0 + 1), (x0, y0)));
            }
        }
    }
    edges
}

/// Chains boundary edges into closed loops and returns the one with the largest area. Holes and speckles
/// are separate loops with smaller areas, so they are dropped. Returns the loop's corners in order.
fn largest_outer_loop(inside: &[bool], width: usize, height: usize) -> Vec<Lattice> {
    let edges = boundary_edges(inside, width, height);
    let mut outgoing: HashMap<Lattice, Vec<usize>> = HashMap::new();
    for (index, &(start, _)) in edges.iter().enumerate() {
        outgoing.entry(start).or_default().push(index);
    }
    let mut used = vec![false; edges.len()];
    let mut best: Vec<Lattice> = Vec::new();
    let mut best_area = 0.0_f64;
    for first in 0..edges.len() {
        if used[first] {
            continue;
        }
        let loop_corners = walk_loop(first, &edges, &outgoing, &mut used);
        let area = shoelace_area(&loop_corners).abs();
        if area > best_area {
            best_area = area;
            best = loop_corners;
        }
    }
    best
}

/// Follows unused edges from `first` until the loop closes. Each corner has as many outgoing as incoming
/// edges, so the walk always returns to its start.
fn walk_loop(first: usize, edges: &[(Lattice, Lattice)], outgoing: &HashMap<Lattice, Vec<usize>>, used: &mut [bool]) -> Vec<Lattice> {
    let mut corners = Vec::new();
    let mut current = first;
    loop {
        used[current] = true;
        let (start, end) = edges[current];
        corners.push(start);
        let next = outgoing.get(&end).and_then(|candidates| candidates.iter().copied().find(|&index| !used[index]));
        match next {
            Some(index) => current = index,
            None => break,
        }
    }
    corners
}

fn shoelace_area(corners: &[Lattice]) -> f64 {
    let count = corners.len();
    (0..count)
        .map(|i| {
            let (x0, y0) = corners[i];
            let (x1, y1) = corners[(i + 1) % count];
            x0 as f64 * y1 as f64 - x1 as f64 * y0 as f64
        })
        .sum::<f64>()
        * 0.5
}

/// Douglas-Peucker on a closed loop. The loop is split at its first point and the point farthest from it.
fn simplify_closed(loop_points: &[Point], tolerance: f32) -> Vec<Point> {
    if loop_points.len() < 3 {
        return loop_points.to_vec();
    }
    let anchor = loop_points[0];
    let far = (1..loop_points.len())
        .max_by(|&a, &b| distance_sq(loop_points[a], anchor).total_cmp(&distance_sq(loop_points[b], anchor)))
        .unwrap_or(1);
    let mut closed: Vec<Point> = loop_points.to_vec();
    closed.push(anchor);
    let first_half = simplify_open(&closed[..=far], tolerance);
    let second_half = simplify_open(&closed[far..], tolerance);
    // Each half ends where the other starts, so drop the duplicated joints and the closing anchor.
    let mut out = first_half;
    out.extend_from_slice(&second_half[1..second_half.len() - 1]);
    out
}

/// Douglas-Peucker on an open polyline with an explicit stack. Returns the kept points, first and last included.
fn simplify_open(points: &[Point], tolerance: f32) -> Vec<Point> {
    if points.len() < 3 {
        return points.to_vec();
    }
    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[points.len() - 1] = true;
    let mut spans = vec![(0usize, points.len() - 1)];
    while let Some((start, end)) = spans.pop() {
        let (split, worst) = farthest_from_chord(points, start, end);
        if worst > tolerance * tolerance {
            keep[split] = true;
            spans.push((start, split));
            spans.push((split, end));
        }
    }
    points.iter().zip(keep).filter(|(_, kept)| *kept).map(|(&p, _)| p).collect()
}

/// Index strictly between `start` and `end` farthest from the chord, and its squared distance.
fn farthest_from_chord(points: &[Point], start: usize, end: usize) -> (usize, f32) {
    let (a, b) = (points[start], points[end]);
    let mut best = (start, 0.0_f32);
    for (index, &p) in points.iter().enumerate().take(end).skip(start + 1) {
        let distance = segment_distance_sq(p, a, b);
        if distance > best.1 {
            best = (index, distance);
        }
    }
    best
}

fn segment_distance_sq(p: Point, a: Point, b: Point) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let length_sq = dx * dx + dy * dy;
    if length_sq <= f32::EPSILON {
        return distance_sq(p, a);
    }
    let t = (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / length_sq).clamp(0.0, 1.0);
    distance_sq(p, (a.0 + t * dx, a.1 + t * dy))
}

fn distance_sq(a: Point, b: Point) -> f32 {
    let (dx, dy) = (a.0 - b.0, a.1 - b.1);
    dx * dx + dy * dy
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn auto(aspect_ratio: f32) -> BrushTipType {
        BrushTipType::Auto { aspect_ratio, angle_radians: 0.0 }
    }

    fn polygon_area(points: &[Point]) -> f32 {
        let corners: Vec<Lattice> = points.iter().map(|&(x, y)| (x.round() as i32, y.round() as i32)).collect();
        shoelace_area(&corners).abs() as f32
    }

    /// Largest projection of the outline onto a unit direction at `angle`, which is the half-length along it.
    fn half_extent_along(points: &[Point], angle: f32) -> f32 {
        let (ux, uy) = (angle.cos(), angle.sin());
        points.iter().map(|&(x, y)| (x * ux + y * uy).abs()).fold(0.0, f32::max)
    }

    #[test]
    fn round_tip_outline_is_a_circle() {
        let points = tip_outline_points(&auto(1.0), 40.0, 0.0, true, AutoMaskShape::Circle, 0.0);
        assert!(points.len() >= 8 && points.len() < 200, "unexpected vertex count {}", points.len());
        for &(x, y) in &points {
            let r = (x * x + y * y).sqrt();
            assert!((r - 20.0).abs() < 1.5, "vertex at radius {r}");
        }
        // The outline must enclose about as many px as the mask it traces. Simplification shaves a fraction of a px per edge.
        let mask_px = inside_count(&auto(1.0), 40.0);
        let area = polygon_area(&points);
        assert!((area - mask_px).abs() / mask_px < 0.08, "area {area} vs mask {mask_px}");
    }

    #[test]
    fn flat_tip_outline_is_an_ellipse_on_its_axes() {
        let points = tip_outline_points(&auto(0.25), 40.0, 0.0, true, AutoMaskShape::Circle, 0.0);
        assert!((half_extent_along(&points, 0.0) - 20.0).abs() < 1.5);
        assert!((half_extent_along(&points, std::f32::consts::FRAC_PI_2) - 5.0).abs() < 1.5);
    }

    #[test]
    fn flat_tip_outline_follows_the_engine_angle() {
        // The engine's major axis is at +angle, counter-clockwise in the y-up outline frame.
        let angle = 30.0_f32.to_radians();
        let points = tip_outline_points(&auto(0.25), 40.0, 0.0, true, AutoMaskShape::Circle, angle);
        assert!((half_extent_along(&points, angle) - 20.0).abs() < 1.5, "major {}", half_extent_along(&points, angle));
        assert!((half_extent_along(&points, angle + std::f32::consts::FRAC_PI_2) - 5.0).abs() < 1.5);
    }

    #[test]
    fn out_of_range_angle_is_still_an_outline() {
        let points = tip_outline_points(&auto(0.25), 40.0, 0.0, true, AutoMaskShape::Circle, 1000.0);
        assert!(!points.is_empty());
        let nan_angle = tip_outline_points(&auto(0.25), 40.0, 0.0, true, AutoMaskShape::Circle, f32::NAN);
        assert_eq!(nan_angle, tip_outline_points(&auto(0.25), 40.0, 0.0, true, AutoMaskShape::Circle, 0.0));
    }

    #[test]
    fn aspect_ratio_is_clamped_to_the_engine_range() {
        let zero = tip_outline_points(&auto(0.0), 40.0, 0.0, true, AutoMaskShape::Circle, 0.0);
        let tiny = tip_outline_points(&auto(0.01), 40.0, 0.0, true, AutoMaskShape::Circle, 0.0);
        assert_eq!(zero, tiny);
        // Ratio 0.01 at 40 px is a 0.2 px sliver, under the threshold, so it has no outline and the circle stays.
        assert!(tiny.is_empty());
    }

    /// Inside pixels of the rasterised tip at threshold, the reference the outline area is checked against.
    fn inside_count(tip: &BrushTipType, diameter: f32) -> f32 {
        let (alpha, _, _, _) = render_tip_alpha(tip, diameter, 0.0, true, AutoMaskShape::Circle, 0.0).expect("tip renders");
        alpha.iter().filter(|&&a| a >= INSIDE_ALPHA).count() as f32
    }

    fn image_tip(width: u32, height: u32, mask: Vec<u8>) -> BrushTipType {
        BrushTipType::Predefined { tip_data: Arc::new(PredefinedTipData { width, height, mask, color_data: None }), scale: 1.0, angle_radians: 0.0 }
    }

    /// 8x8 image: a 3-px-wide L along the top and left edges.
    fn l_mask() -> Vec<u8> {
        (0..64).map(|i| if i / 8 < 3 || i % 8 < 3 { 255 } else { 0 }).collect()
    }

    #[test]
    fn image_tip_outline_traces_an_l_shape() {
        let points = tip_outline_points(&image_tip(8, 8, l_mask()), 8.0 * 4.0, 0.0, true, AutoMaskShape::Circle, 0.0);
        assert!(points.len() >= 6, "L outline has {} vertices", points.len());
        let area = polygon_area(&points);
        let mask_px = inside_count(&image_tip(8, 8, l_mask()), 32.0);
        assert!((area - mask_px).abs() / mask_px < 0.08, "area {area} vs mask {mask_px}");
    }

    #[test]
    fn image_tip_outline_turns_with_the_engine_angle() {
        // Rotating the L by +90 degrees (counter-clockwise, y up) moves its left bar to the bottom, so the outline
        // reaches past the centre line at the bottom. Unrotated, everything below y = -8 stays left of x = -8.
        let tip = image_tip(8, 8, l_mask());
        let upright = tip_outline_points(&tip, 64.0, 0.0, true, AutoMaskShape::Circle, 0.0);
        let turned = tip_outline_points(&tip, 64.0, 0.0, true, AutoMaskShape::Circle, std::f32::consts::FRAC_PI_2);
        let max_x_below = |points: &[Point]| points.iter().filter(|p| p.1 < -8.0).map(|p| p.0).fold(f32::MIN, f32::max);
        assert!(max_x_below(&upright) <= -8.0, "upright {}", max_x_below(&upright));
        assert!(max_x_below(&turned) >= 8.0, "turned {}", max_x_below(&turned));
    }

    #[test]
    fn speckles_and_holes_are_dropped() {
        // A filled 8x8 block with a hole and a stray pixel far outside: only the block's outline remains.
        let width = 16;
        let mut inside = vec![false; width * width];
        for y in 2..10 {
            for x in 2..10 {
                inside[y * width + x] = true;
            }
        }
        inside[5 * width + 5] = false;
        inside[14 * width + 14] = true;
        let loop_corners = largest_outer_loop(&inside, width, width);
        let area = shoelace_area(&loop_corners).abs();
        assert!((area - 64.0).abs() < 1e-6, "area {area}");
    }

    #[test]
    fn empty_mask_has_no_outline() {
        assert!(tip_outline_points(&image_tip(0, 0, Vec::new()), 40.0, 0.0, true, AutoMaskShape::Circle, 0.0).is_empty());
        assert!(tip_outline_points(&image_tip(4, 4, vec![0; 16]), 40.0, 0.0, true, AutoMaskShape::Circle, 0.0).is_empty());
        assert!(tip_outline_points(&image_tip(4, 4, vec![0; 3]), 40.0, 0.0, true, AutoMaskShape::Circle, 0.0).is_empty());
    }

    #[test]
    fn zero_negative_and_non_finite_sizes_have_no_outline() {
        for diameter in [0.0, -10.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert!(tip_outline_points(&auto(1.0), diameter, 0.0, true, AutoMaskShape::Circle, 0.0).is_empty(), "diameter {diameter}");
        }
    }

    #[test]
    fn sizes_below_the_minimum_keep_the_circle() {
        assert!(tip_outline_points(&auto(1.0), MIN_OUTLINE_DIAMETER_PX - 0.5, 0.0, true, AutoMaskShape::Circle, 0.0).is_empty());
        assert!(!tip_outline_points(&auto(1.0), MIN_OUTLINE_DIAMETER_PX, 0.0, true, AutoMaskShape::Circle, 0.0).is_empty());
    }

    #[test]
    fn sizes_above_the_maximum_keep_the_circle() {
        assert!(tip_outline_points(&auto(1.0), MAX_OUTLINE_DIAMETER_PX + 1.0, 0.0, true, AutoMaskShape::Circle, 0.0).is_empty());
    }

    #[test]
    fn outline_radius_is_the_farthest_vertex() {
        assert_eq!(outline_radius(&[]), 0.0);
        assert!((outline_radius(&[(3.0, 4.0), (-1.0, 0.0)]) - 5.0).abs() < 1e-6);
    }
}
