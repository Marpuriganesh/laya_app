use crate::stroke::event::StrokeEvent;

/// Chords in a [`QuadArcTable`]. A stroke segment is a few pixels long, so 32 chords put the
/// chord-sum length well inside 0.1% of the true arc length.
const ARC_TABLE_CHORDS: usize = 32;

/// Arc length of one quadratic Bézier, sampled at evenly spaced parameters `t`.
///
/// Stepping by equal steps in `t` bunches dabs wherever the curve runs slowly (Krita's brush spacing
/// is a distance, not a parameter). With uneven legs the speed `|B'(t)|` changes by several times
/// along one segment. This table converts between arc length and `t` so dabs land at equal distances.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QuadArcTable {
    /// `cumulative[i]` is the arc length from `t = 0` to `t = i / ARC_TABLE_CHORDS`.
    cumulative: [f32; ARC_TABLE_CHORDS + 1],
}

impl QuadArcTable {
    /// Builds the table for the curve with start `m0`, control point `p1` and end `m1`.
    pub fn new(m0: &StrokeEvent, p1: &StrokeEvent, m1: &StrokeEvent) -> Self {
        let mut cumulative = [0.0_f32; ARC_TABLE_CHORDS + 1];
        let mut previous = StrokeEvent::quad_bezier(m0, p1, m1, 0.0);
        for index in 1..=ARC_TABLE_CHORDS {
            let t = index as f32 / ARC_TABLE_CHORDS as f32;
            let point = StrokeEvent::quad_bezier(m0, p1, m1, t);
            cumulative[index] = cumulative[index - 1] + StrokeStepper::linear_length(&previous, &point);
            previous = point;
        }
        Self { cumulative }
    }

    /// Total arc length of the curve.
    pub fn length(&self) -> f32 {
        self.cumulative[ARC_TABLE_CHORDS]
    }

    /// Arc length from `t = 0` to `t`, linear inside the chord that contains `t`. `t` is clamped to `[0, 1]`.
    pub fn arc_at(&self, t: f32) -> f32 {
        let scaled = t.clamp(0.0, 1.0) * ARC_TABLE_CHORDS as f32;
        let index = (scaled as usize).min(ARC_TABLE_CHORDS - 1);
        let fraction = scaled - index as f32;
        let start = self.cumulative[index];
        start + (self.cumulative[index + 1] - start) * fraction
    }

    /// The parameter `t` whose arc length from `t = 0` is `arc`. `arc` is clamped to `[0, length()]`.
    pub fn t_at_arc(&self, arc: f32) -> f32 {
        let target = arc.clamp(0.0, self.length());
        // First sample at or past the target; the chord ends there, so its start is `index - 1`.
        let index = self.cumulative.partition_point(|&sample| sample < target).clamp(1, ARC_TABLE_CHORDS);
        let start = self.cumulative[index - 1];
        let end = self.cumulative[index];
        let fraction = if end > start { (target - start) / (end - start) } else { 0.0 };
        ((index - 1) as f32 + fraction) / ARC_TABLE_CHORDS as f32
    }
}

/// Tracks distance traveled along linear segments and quadratic Bézier splines,
/// computing exact subpixel dab placement intervals with sub-millimeter distance preservation.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct StrokeStepper {
    /// Accumulated distance (in pixels) carried over from previous segments.
    pub accum_distance: f32,
}

impl StrokeStepper {
    /// Constructs a new `StrokeStepper`.
    pub fn new() -> Self {
        Self {
            accum_distance: 0.0,
        }
    }

    /// Resets the accumulated distance for a new stroke.
    pub fn reset(&mut self) {
        self.accum_distance = 0.0;
    }

    /// Calculates Euclidean distance between two stroke events.
    pub fn linear_length(p1: &StrokeEvent, p2: &StrokeEvent) -> f32 {
        let dx = p2.x - p1.x;
        let dy = p2.y - p1.y;
        (dx * dx + dy * dy).sqrt()
    }

    /// Next parameter `t` in `(current_t, 1.0]` on a quadratic curve, where a dab lands `required_spacing`
    /// pixels of arc length further along. Returns `None` when the curve ends first; the unused length is
    /// kept in `accum_distance` for the next segment.
    pub fn get_next_arc_step(
        &mut self,
        table: &QuadArcTable,
        current_t: f32,
        required_spacing: f32,
    ) -> Option<f32> {
        if table.length() <= 0.0001 || current_t >= 1.0 {
            return None;
        }

        let arc_now = table.arc_at(current_t);
        let remaining_length = table.length() - arc_now;
        let distance_needed = required_spacing - self.accum_distance;

        if distance_needed <= remaining_length {
            self.accum_distance = 0.0;
            Some(table.t_at_arc(arc_now + distance_needed))
        } else {
            self.accum_distance += remaining_length;
            None
        }
    }

    /// Computes the next parametric factor `t` in `(current_t, 1.0]` along a linear segment.
    pub fn get_next_linear_step(
        &mut self,
        segment_length: f32,
        current_t: f32,
        required_spacing: f32,
    ) -> Option<f32> {
        if segment_length <= 0.0001 || current_t >= 1.0 {
            return None;
        }

        let remaining_length = (1.0 - current_t) * segment_length;
        let distance_needed = required_spacing - self.accum_distance;

        if distance_needed <= remaining_length {
            let delta_t = (distance_needed / segment_length).min(1.0 - current_t);
            let next_t = current_t + delta_t;
            self.accum_distance = 0.0;
            Some(next_t)
        } else {
            self.accum_distance += remaining_length;
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(x: f32, y: f32) -> StrokeEvent {
        StrokeEvent::new(x, y, 1.0, 0.0)
    }

    #[test]
    fn test_stroke_stepper_spacing() {
        let mut stepper = StrokeStepper::new();
        // A linear segment of length 10.0, spacing required is 4.0
        let seg_len = 10.0;
        let t1 = stepper.get_next_linear_step(seg_len, 0.0, 4.0);
        assert_eq!(t1, Some(0.4));

        let t2 = stepper.get_next_linear_step(seg_len, 0.4, 4.0);
        assert_eq!(t2, Some(0.8));

        // Remaining distance on segment from t=0.8 to 1.0 is 2.0 (insufficient for 4.0)
        let t3 = stepper.get_next_linear_step(seg_len, 0.8, 4.0);
        assert_eq!(t3, None);
        assert!((stepper.accum_distance - 2.0).abs() < 1e-4);

        // Next segment of length 5.0, requires 4.0 (2.0 already accumulated, so only 2.0 needed)
        let t4 = stepper.get_next_linear_step(5.0, 0.0, 4.0);
        assert_eq!(t4, Some(0.4)); // 2.0 / 5.0 = 0.4
        assert_eq!(stepper.accum_distance, 0.0);
    }

    #[test]
    fn test_quad_arc_length_of_straight_and_uneven_curves() {
        // Collinear control point at the middle: a straight 100 px curve.
        let straight = QuadArcTable::new(&event(0.0, 0.0), &event(50.0, 0.0), &event(100.0, 0.0));
        assert!((straight.length() - 100.0).abs() < 1e-3);

        // Uneven legs 1 px and 4 px along one line: the curve runs 5 px, even though the control point is off-centre.
        let uneven = QuadArcTable::new(&event(0.0, 0.0), &event(1.0, 0.0), &event(5.0, 0.0));
        assert!((uneven.length() - 5.0).abs() < 1e-3, "{}", uneven.length());
    }

    #[test]
    fn test_quad_arc_table_inverts_arc_length() {
        let table = QuadArcTable::new(&event(0.0, 0.0), &event(1.0, 0.0), &event(5.0, 0.0));
        for step in 0..=10 {
            let t = step as f32 / 10.0;
            let arc = table.arc_at(t);
            assert!((table.t_at_arc(arc) - t).abs() < 1e-4, "t={t}");
        }
        // Out-of-range arc lengths clamp to the curve ends.
        assert_eq!(table.t_at_arc(-3.0), 0.0);
        assert_eq!(table.t_at_arc(1e6), 1.0);
    }

    #[test]
    fn test_arc_steps_are_equal_distance_on_uneven_legs() {
        // Legs of 1 px and 4 px: stepping by equal t would give gaps from ~0.5 to ~1.5 px (the bunching bug).
        let table = QuadArcTable::new(&event(0.0, 0.0), &event(1.0, 0.0), &event(5.0, 0.0));
        let mut stepper = StrokeStepper::new();
        let mut t = 0.0;
        let mut previous_x = 0.0_f32;
        let mut steps = 0;
        while let Some(next_t) = stepper.get_next_arc_step(&table, t, 1.0) {
            let x = StrokeEvent::quad_bezier(&event(0.0, 0.0), &event(1.0, 0.0), &event(5.0, 0.0), next_t).x;
            assert!((x - previous_x - 1.0).abs() < 1e-3, "gap {} at step {steps}", x - previous_x);
            previous_x = x;
            t = next_t;
            steps += 1;
        }
        assert_eq!(steps, 5, "a 5 px curve holds five 1 px steps, the last one on the end point");
    }

    #[test]
    fn test_arc_steps_are_equal_distance_on_a_curved_segment() {
        let (m0, p1, m1) = (event(0.0, 0.0), event(40.0, 60.0), event(100.0, 0.0));
        let table = QuadArcTable::new(&m0, &p1, &m1);
        let mut stepper = StrokeStepper::new();
        let mut t = 0.0;
        let mut previous = StrokeEvent::quad_bezier(&m0, &p1, &m1, 0.0);
        while let Some(next_t) = stepper.get_next_arc_step(&table, t, 3.0) {
            let point = StrokeEvent::quad_bezier(&m0, &p1, &m1, next_t);
            let gap = StrokeStepper::linear_length(&previous, &point);
            // Chord between steps is shorter than the arc by a tiny amount; 1% covers it.
            assert!((gap - 3.0).abs() < 0.03, "gap {gap}");
            previous = point;
            t = next_t;
        }
    }

    #[test]
    fn test_quad_arc_step_accumulates_across_segments() {
        let mut stepper = StrokeStepper::new();
        let table = QuadArcTable::new(&event(0.0, 0.0), &event(50.0, 0.0), &event(100.0, 0.0));

        let t1 = stepper.get_next_arc_step(&table, 0.0, 30.0);
        assert!((t1.unwrap() - 0.3).abs() < 1e-4);
        let t2 = stepper.get_next_arc_step(&table, t1.unwrap(), 30.0);
        assert!((t2.unwrap() - 0.6).abs() < 1e-4);
        let t3 = stepper.get_next_arc_step(&table, t2.unwrap(), 30.0);
        assert!((t3.unwrap() - 0.9).abs() < 1e-4);
        assert_eq!(stepper.get_next_arc_step(&table, t3.unwrap(), 30.0), None);
        assert!((stepper.accum_distance - 10.0).abs() < 1e-3);
    }

    #[test]
    fn test_zero_length_curve_places_no_dab() {
        let mut stepper = StrokeStepper::new();
        let table = QuadArcTable::new(&event(3.0, 3.0), &event(3.0, 3.0), &event(3.0, 3.0));
        assert_eq!(stepper.get_next_arc_step(&table, 0.0, 1.0), None);
        assert_eq!(stepper.accum_distance, 0.0);
    }
}
