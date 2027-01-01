//! Brush cursor geometry for the one-surface scene. Each stroke is a capsule: a segment with round ends, so a disc when
//! both ends are the same point. The cursor mask pass draws capsules with a max blend, so where strokes meet the coverage
//! is the union and a joint is never darker than the rest of the outline. The composite then puts the dark stroke under
//! the light one, with the CoreGraphics colours (see `scene::DARK_STROKE_RGBA`).

use bytemuck::{Pod, Zeroable};
use std::f32::consts::TAU;
use std::sync::Arc;

use crate::scene::positive_scale;

/// Sides of the polygon that stands in for the ring. At 96 sides the chord error is under 0.1 px at a 250 px radius.
pub const RING_SEGMENTS: usize = 96;
/// Most outline segments drawn. A larger outline is sampled down to this many points, so a huge brush stays cheap.
pub const MAX_OUTLINE_SEGMENTS: usize = 1024;
/// Dark stroke width in points (CoreGraphics 2 pt line).
pub const DARK_WIDTH_PT: f32 = 2.0;
/// Light stroke width in points (CoreGraphics 1 pt line).
pub const LIGHT_WIDTH_PT: f32 = 1.0;
/// Crosshair arm length and the gap around the centre, points.
pub const CROSSHAIR_ARM_PT: f32 = 7.0;
pub const CROSSHAIR_GAP_PT: f32 = 2.0;
/// Crosshair centre dot radius, points (CoreGraphics 2 pt ellipse).
pub const CROSSHAIR_DOT_RADIUS_PT: f32 = 1.0;

/// One stroke segment in device px with its half width. `a == b` is a disc.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Capsule {
    pub a: [f32; 2],
    pub b: [f32; 2],
    pub half_width: f32,
}

/// Capsules of the two stroke colours. Dark is drawn first, light on top.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CursorStrokes {
    pub dark: Vec<Capsule>,
    pub light: Vec<Capsule>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum CursorShape {
    /// A circle of `radius_pt` (the pressure-sized ring).
    Ring { radius_pt: f32 },
    /// Arms around a small gap, with a centre dot.
    Crosshair,
    /// The cached tip outline. Points are canvas px relative to the dab centre, y up. The outline is turned by `angle`
    /// (radians, counter-clockwise in y-up space) and scaled by `pt_per_canvas_px`.
    Outline { points: Arc<[(f32, f32)]>, angle: f32, pt_per_canvas_px: f32 },
}

/// The cursor for one frame. `centre_px` is where the nib is, in device px (y down).
#[derive(Clone, Debug, PartialEq)]
pub struct CursorFrame {
    pub centre_px: [f32; 2],
    pub px_per_pt: f32,
    pub shape: CursorShape,
}

/// Builds the capsules for a cursor. A shape with nothing to draw (zero radius, fewer than three outline points) gives
/// empty strokes, so the caller can skip the pass.
pub fn cursor_strokes(frame: &CursorFrame) -> CursorStrokes {
    let scale = positive_scale(frame.px_per_pt);
    let centre = frame.centre_px;
    match &frame.shape {
        CursorShape::Ring { radius_pt } => ring_strokes(centre, radius_pt * scale, scale),
        CursorShape::Crosshair => crosshair_strokes(centre, scale),
        CursorShape::Outline { points, angle, pt_per_canvas_px } => {
            outline_strokes(centre, points, *angle, pt_per_canvas_px * scale, scale)
        }
    }
}

/// Half widths (device px) of the dark and light strokes at `scale` px per point.
fn half_widths(scale: f32) -> (f32, f32) {
    (DARK_WIDTH_PT * 0.5 * scale, LIGHT_WIDTH_PT * 0.5 * scale)
}

/// Closed polygon of `points` as capsules, one per edge, the last edge joining back to the first.
fn closed_capsules(points: &[[f32; 2]], half_width: f32) -> Vec<Capsule> {
    (0..points.len())
        .map(|index| Capsule { a: points[index], b: points[(index + 1) % points.len()], half_width })
        .collect()
}

/// Circle of `radius_px`, as a polygon. A radius that is zero, negative or not finite draws nothing.
fn ring_strokes(centre: [f32; 2], radius_px: f32, scale: f32) -> CursorStrokes {
    if !(radius_px.is_finite() && radius_px > 0.0) {
        return CursorStrokes::default();
    }
    let polygon: Vec<[f32; 2]> = (0..RING_SEGMENTS)
        .map(|index| {
            let angle = TAU * index as f32 / RING_SEGMENTS as f32;
            [centre[0] + radius_px * angle.cos(), centre[1] + radius_px * angle.sin()]
        })
        .collect();
    let (dark, light) = half_widths(scale);
    CursorStrokes { dark: closed_capsules(&polygon, dark), light: closed_capsules(&polygon, light) }
}

/// Four arms around a gap, then a centre dot. The arms are dark then light; the dot is light, as in the CG path.
fn crosshair_strokes(centre: [f32; 2], scale: f32) -> CursorStrokes {
    let [cx, cy] = centre;
    let arm = CROSSHAIR_ARM_PT * scale;
    let gap = CROSSHAIR_GAP_PT * scale;
    let arms = [
        [[cx - arm, cy], [cx - gap, cy]],
        [[cx + gap, cy], [cx + arm, cy]],
        [[cx, cy - arm], [cx, cy - gap]],
        [[cx, cy + gap], [cx, cy + arm]],
    ];
    let (dark_half, light_half) = half_widths(scale);
    let dark = arms.iter().map(|arm| Capsule { a: arm[0], b: arm[1], half_width: dark_half }).collect();
    let mut light: Vec<Capsule> = arms.iter().map(|arm| Capsule { a: arm[0], b: arm[1], half_width: light_half }).collect();
    let dot_radius = CROSSHAIR_DOT_RADIUS_PT * scale;
    light.push(Capsule { a: centre, b: centre, half_width: dot_radius });
    CursorStrokes { dark, light }
}

/// The tip outline, turned and scaled into device px. `pt_per_canvas_px` is the full scale from canvas px to device px
/// (already multiplied by the backing scale), so the outline lands where the CG path put it. Fewer than three points
/// draw nothing.
fn outline_strokes(centre: [f32; 2], points: &[(f32, f32)], angle: f32, px_per_canvas_px: f32, scale: f32) -> CursorStrokes {
    if points.len() < 3 || !px_per_canvas_px.is_finite() || px_per_canvas_px <= 0.0 {
        return CursorStrokes::default();
    }
    let (sin, cos) = angle.sin_cos();
    let stride = points.len().div_ceil(MAX_OUTLINE_SEGMENTS);
    let device: Vec<[f32; 2]> = points
        .iter()
        .step_by(stride)
        .map(|&(x, y)| {
            // Rotate in y-up space (CCW for a positive angle), then flip y into device rows.
            let (x, y) = (x * px_per_canvas_px, y * px_per_canvas_px);
            let (rotated_x, rotated_y) = (x * cos - y * sin, x * sin + y * cos);
            [centre[0] + rotated_x, centre[1] - rotated_y]
        })
        .collect();
    let (dark, light) = half_widths(scale);
    CursorStrokes { dark: closed_capsules(&device, dark), light: closed_capsules(&device, light) }
}

/// Bytes per `CursorVertex`. The vertex buffer layout in `scene_pass.rs` must use this stride.
pub const CURSOR_VERTEX_STRIDE: u64 = 48;

/// One vertex of a capsule's quad. `corner` is 0 or 1 on each axis and picks a corner of `bbox` (min x, min y, max x,
/// max y, device px). The fragment shader measures the distance from the pixel to the segment `a`..`b`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct CursorVertex {
    pub corner: [f32; 2],
    pub bbox: [f32; 4],
    pub a: [f32; 2],
    pub b: [f32; 2],
    pub half_width: f32,
    pub pad: f32,
}

/// Corners of the two triangles that make a quad, as `CursorVertex::corner` values.
const QUAD_CORNERS: [[f32; 2]; 6] = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];

/// Six vertices per capsule. The quad is the capsule's bounding box grown by its half width and one px, so the
/// anti-aliased edge is never clipped.
pub fn capsule_vertices(capsules: &[Capsule]) -> Vec<CursorVertex> {
    let mut vertices = Vec::with_capacity(capsules.len() * 6);
    for capsule in capsules {
        let reach = capsule.half_width.max(0.0) + 1.0;
        let bbox = [
            capsule.a[0].min(capsule.b[0]) - reach,
            capsule.a[1].min(capsule.b[1]) - reach,
            capsule.a[0].max(capsule.b[0]) + reach,
            capsule.a[1].max(capsule.b[1]) + reach,
        ];
        for corner in QUAD_CORNERS {
            vertices.push(CursorVertex { corner, bbox, a: capsule.a, b: capsule.b, half_width: capsule.half_width, pad: 0.0 });
        }
    }
    vertices
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ring_frame(radius_pt: f32, px_per_pt: f32) -> CursorFrame {
        CursorFrame { centre_px: [100.0, 100.0], px_per_pt, shape: CursorShape::Ring { radius_pt } }
    }

    fn distance(p: [f32; 2], q: [f32; 2]) -> f32 {
        ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2)).sqrt()
    }

    #[test]
    fn ring_has_one_capsule_per_side_in_both_colours() {
        let strokes = cursor_strokes(&ring_frame(40.0, 1.0));
        assert_eq!(strokes.dark.len(), RING_SEGMENTS);
        assert_eq!(strokes.light.len(), RING_SEGMENTS);
        assert_eq!(strokes.dark[0].half_width, 1.0, "2 pt dark stroke is 1 px half width at 1x");
        assert_eq!(strokes.light[0].half_width, 0.5, "1 pt light stroke is 0.5 px half width at 1x");
    }

    #[test]
    fn ring_vertices_sit_on_the_radius_and_scale_with_the_backing() {
        let strokes = cursor_strokes(&ring_frame(40.0, 2.0));
        for capsule in &strokes.light {
            assert!((distance(capsule.a, [100.0, 100.0]) - 80.0).abs() < 1e-3, "radius 40 pt is 80 px at 2x");
        }
        assert_eq!(strokes.dark[0].half_width, 2.0);
    }

    #[test]
    fn ring_with_zero_negative_or_nan_radius_draws_nothing() {
        for radius in [0.0, -5.0, f32::NAN, f32::INFINITY] {
            let strokes = cursor_strokes(&ring_frame(radius, 1.0));
            assert!(strokes.dark.is_empty() && strokes.light.is_empty(), "radius {radius}");
        }
    }

    #[test]
    fn zero_backing_scale_counts_as_one() {
        let strokes = cursor_strokes(&ring_frame(10.0, 0.0));
        assert_eq!(strokes.dark[0].half_width, 1.0);
    }

    #[test]
    fn crosshair_is_four_arms_and_a_dot() {
        let frame = CursorFrame { centre_px: [50.0, 60.0], px_per_pt: 2.0, shape: CursorShape::Crosshair };
        let strokes = cursor_strokes(&frame);
        assert_eq!(strokes.dark.len(), 4);
        assert_eq!(strokes.light.len(), 5, "four light arms and the dot");
        let dot = strokes.light.last().unwrap();
        assert_eq!(dot.a, dot.b, "the dot is a zero-length capsule");
        assert_eq!(dot.half_width, 2.0, "1 pt dot radius at 2x");
        // Arms start at the gap (2 pt = 4 px) and end at the arm length (7 pt = 14 px) along x and y.
        assert_eq!(strokes.light[0].a, [50.0 - 14.0, 60.0]);
        assert_eq!(strokes.light[0].b, [50.0 - 4.0, 60.0]);
    }

    #[test]
    fn outline_turns_counter_clockwise_and_flips_y() {
        // One canvas px to the right, turned a quarter turn CCW in y-up space, lands straight up on screen.
        let points: Arc<[(f32, f32)]> = Arc::from(vec![(10.0, 0.0), (0.0, 10.0), (-10.0, 0.0)]);
        let frame = CursorFrame {
            centre_px: [0.0, 100.0],
            px_per_pt: 1.0,
            shape: CursorShape::Outline { points, angle: std::f32::consts::FRAC_PI_2, pt_per_canvas_px: 1.0 },
        };
        let strokes = cursor_strokes(&frame);
        let first = strokes.light[0].a;
        assert!((first[0] - 0.0).abs() < 1e-3, "x {first:?}");
        assert!((first[1] - 90.0).abs() < 1e-3, "device y is up, so 10 px up is y 90: {first:?}");
    }

    #[test]
    fn outline_with_fewer_than_three_points_or_a_bad_scale_draws_nothing() {
        let short: Arc<[(f32, f32)]> = Arc::from(vec![(1.0, 1.0), (2.0, 2.0)]);
        let base = |points: Arc<[(f32, f32)]>, pt_per_canvas_px: f32| CursorFrame {
            centre_px: [0.0, 0.0],
            px_per_pt: 1.0,
            shape: CursorShape::Outline { points, angle: 0.0, pt_per_canvas_px },
        };
        assert!(cursor_strokes(&base(short, 1.0)).dark.is_empty());
        let three: Arc<[(f32, f32)]> = Arc::from(vec![(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0)]);
        assert!(cursor_strokes(&base(Arc::clone(&three), 0.0)).dark.is_empty());
        assert!(cursor_strokes(&base(three, f32::NAN)).dark.is_empty());
    }

    #[test]
    fn long_outlines_are_sampled_down_to_the_segment_cap() {
        let points: Arc<[(f32, f32)]> = (0..5000).map(|i| (i as f32 * 0.01, 0.0)).collect::<Vec<_>>().into();
        let frame = CursorFrame {
            centre_px: [0.0, 0.0],
            px_per_pt: 1.0,
            shape: CursorShape::Outline { points, angle: 0.0, pt_per_canvas_px: 1.0 },
        };
        let strokes = cursor_strokes(&frame);
        assert!(strokes.dark.len() <= MAX_OUTLINE_SEGMENTS, "got {}", strokes.dark.len());
        assert!(!strokes.dark.is_empty());
    }

    #[test]
    fn capsule_vertices_make_six_per_capsule_and_cover_the_stroke() {
        let capsules = [Capsule { a: [10.0, 10.0], b: [20.0, 5.0], half_width: 2.0 }];
        let vertices = capsule_vertices(&capsules);
        assert_eq!(vertices.len(), 6);
        assert_eq!(vertices[0].bbox, [7.0, 2.0, 23.0, 13.0], "box grown by half width 2 and 1 px");
        assert_eq!(vertices[0].a, [10.0, 10.0]);
    }

    #[test]
    fn zero_length_capsule_and_empty_input_are_valid() {
        assert!(capsule_vertices(&[]).is_empty());
        let disc = capsule_vertices(&[Capsule { a: [3.0, 3.0], b: [3.0, 3.0], half_width: 0.0 }]);
        assert_eq!(disc.len(), 6);
        assert_eq!(disc[0].bbox, [2.0, 2.0, 4.0, 4.0], "no half width, so only the 1 px margin");
    }

    #[test]
    fn vertex_stride_is_the_struct_size() {
        assert_eq!(std::mem::size_of::<CursorVertex>() as u64, CURSOR_VERTEX_STRIDE);
    }

    #[test]
    fn negative_half_width_is_not_allowed_to_shrink_the_quad_below_a_pixel() {
        let vertices = capsule_vertices(&[Capsule { a: [0.0, 0.0], b: [0.0, 0.0], half_width: -4.0 }]);
        assert_eq!(vertices[0].bbox, [-1.0, -1.0, 1.0, 1.0]);
    }
}
