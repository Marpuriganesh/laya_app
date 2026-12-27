/// Krita's tilt maths uses a 60 degree maximum (`tiltElevation(info, 60, 60, ...)`, `1 - |tilt| / 60`).
pub const KRITA_MAX_TILT_DEG: f32 = 60.0;

/// The one place NSEvent tilt is converted. Qt's Cocoa tablet code (`qnsview_tablet.mm`) does
/// `xTilt = qRound(tilt.x * 60)` and `yTilt = qRound(tilt.y * -60)`. The y axis is flipped.
/// NSEvent tilt is in [-1, 1], so inputs are clamped there and NaN is treated as 0.
/// Zeros are returned as +0.0, like Qt's integer degrees, so `-x` later gives the same sign as Krita.
pub fn qt_tilt_degrees(tilt_x: f32, tilt_y: f32) -> (f32, f32) {
    (qt_round_degrees(tilt_x, 1.0), qt_round_degrees(tilt_y, -1.0))
}

/// `qRound(clamp(normalized) * sign * 60)`. `f32::round` rounds halves away from zero, as `qRound` does for these values.
fn qt_round_degrees(normalized: f32, sign: f32) -> f32 {
    let clamped = if normalized.is_nan() { 0.0 } else { normalized.clamp(-1.0, 1.0) };
    let rounded = (clamped * sign * KRITA_MAX_TILT_DEG).round();
    if rounded == 0.0 { 0.0 } else { rounded }
}

/// Krita `signPZ`: 1 for x >= 0, otherwise -1.
fn sign_pz(x: f32) -> f32 {
    if x >= 0.0 { 1.0 } else { -1.0 }
}

/// Krita `KisPaintInformation::tiltDirection` (radians, (-pi, pi]). Krita uses `atan2(-xTilt, yTilt)`.
/// When both tilts are zero the stylus is vertical, and Krita uses `-signPZ(x) * signPZ(y) * pi/2`
/// (a 3 o'clock neutral position, not the Qt 6 o'clock default).
pub fn krita_tilt_direction_rad(x_deg: f32, y_deg: f32) -> f32 {
    if x_deg == 0.0 && y_deg == 0.0 {
        return -sign_pz(x_deg) * sign_pz(y_deg) * std::f32::consts::FRAC_PI_2;
    }
    (-x_deg).atan2(y_deg)
}

/// Krita `KisPaintInformation::tiltElevation(info, 60, 60, false)` in radians [0, pi/2].
/// Normalized tilts are clamped to [-1, 1]. Krita's `e` term keeps the angle right for oblique tilts:
/// `e = sqrt(1 + min^2)` (min is the smaller tilt) and `cos(alpha) = sqrt(x^2 + y^2) / e`.
pub fn krita_tilt_elevation_rad(x_deg: f32, y_deg: f32) -> f32 {
    let x = (x_deg / KRITA_MAX_TILT_DEG).clamp(-1.0, 1.0);
    let y = (y_deg / KRITA_MAX_TILT_DEG).clamp(-1.0, 1.0);
    let e = if x.abs() > y.abs() { (1.0 + y * y).sqrt() } else { (1.0 + x * x).sqrt() };
    let cos_alpha = ((x * x + y * y).sqrt() / e).clamp(-1.0, 1.0);
    cos_alpha.acos()
}

/// Represents a continuous stylus or mouse input event.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StrokeEvent {
    /// Screen or canvas X coordinate.
    pub x: f32,
    /// Screen or canvas Y coordinate.
    pub y: f32,
    /// Hardware or normalized pressure from 0.0 to 1.0.
    pub pressure: f32,
    /// Timestamp in seconds.
    pub time: f32,
    /// NSEvent-normalized stylus tilt along X axis (-1.0 to 1.0). Converted to Krita degrees by `qt_tilt_degrees`.
    pub tilt_x: f32,
    /// NSEvent-normalized stylus tilt along Y axis (-1.0 to 1.0). Converted to Krita degrees by `qt_tilt_degrees`.
    pub tilt_y: f32,
}

impl StrokeEvent {
    /// Creates a new `StrokeEvent` with default zero tilt.
    pub fn new(x: f32, y: f32, pressure: f32, time: f32) -> Self {
        Self {
            x,
            y,
            pressure,
            time,
            tilt_x: 0.0,
            tilt_y: 0.0,
        }
    }

    /// Creates a new `StrokeEvent` with explicit stylus tilt values.
    pub fn with_tilt(x: f32, y: f32, pressure: f32, time: f32, tilt_x: f32, tilt_y: f32) -> Self {
        Self {
            x,
            y,
            pressure,
            time,
            tilt_x,
            tilt_y,
        }
    }

    /// Krita `tiltElevation` in radians, [0, pi/2] (0 = flat, pi/2 = vertical). Degrees come from Qt's conversion.
    #[inline]
    pub fn tilt_elevation(&self) -> f32 {
        let (x_deg, y_deg) = qt_tilt_degrees(self.tilt_x, self.tilt_y);
        krita_tilt_elevation_rad(x_deg, y_deg)
    }

    /// Krita `tiltDirection` in radians, (-pi, pi]. Zero tilt uses Krita's neutral 3 o'clock value.
    #[inline]
    pub fn tilt_azimuth(&self) -> f32 {
        let (x_deg, y_deg) = qt_tilt_degrees(self.tilt_x, self.tilt_y);
        krita_tilt_direction_rad(x_deg, y_deg)
    }

    /// Krita `xtilt` sensor in [0, 1]: `1 - |xTilt| / 60` (`KisDynamicSensorXTilt::value`).
    #[inline]
    pub fn x_tilt_sensor(&self) -> f32 {
        let (x_deg, _) = qt_tilt_degrees(self.tilt_x, self.tilt_y);
        1.0 - x_deg.abs() / KRITA_MAX_TILT_DEG
    }

    /// Krita `ytilt` sensor in [0, 1]: `1 - |yTilt| / 60` (`KisDynamicSensorYTilt::value`).
    #[inline]
    pub fn y_tilt_sensor(&self) -> f32 {
        let (_, y_deg) = qt_tilt_degrees(self.tilt_x, self.tilt_y);
        1.0 - y_deg.abs() / KRITA_MAX_TILT_DEG
    }

    /// Linearly interpolate all properties between event A and event B by factor `t`.
    pub fn lerp(a: &StrokeEvent, b: &StrokeEvent, t: f32) -> Self {
        Self {
            x: a.x + t * (b.x - a.x),
            y: a.y + t * (b.y - a.y),
            pressure: a.pressure + t * (b.pressure - a.pressure),
            time: a.time + t * (b.time - a.time),
            tilt_x: a.tilt_x + t * (b.tilt_x - a.tilt_x),
            tilt_y: a.tilt_y + t * (b.tilt_y - a.tilt_y),
        }
    }

    /// Computes the exact midpoint between two events.
    pub fn midpoint(a: &StrokeEvent, b: &StrokeEvent) -> Self {
        Self {
            x: 0.5 * (a.x + b.x),
            y: 0.5 * (a.y + b.y),
            pressure: 0.5 * (a.pressure + b.pressure),
            time: 0.5 * (a.time + b.time),
            tilt_x: 0.5 * (a.tilt_x + b.tilt_x),
            tilt_y: 0.5 * (a.tilt_y + b.tilt_y),
        }
    }

    /// Evaluates a point along a quadratic Bézier curve defined by start midpoint `m0`,
    /// control point `p1`, and end midpoint `m1` for parametric factor `t` in `[0.0, 1.0]`.
    /// Formula: B(t) = (1-t)^2 * m0 + 2*(1-t)*t * p1 + t^2 * m1
    pub fn quad_bezier(m0: &StrokeEvent, p1: &StrokeEvent, m1: &StrokeEvent, t: f32) -> Self {
        let u = 1.0 - t;
        let w0 = u * u;
        let w1 = 2.0 * u * t;
        let w2 = t * t;

        Self {
            x: w0 * m0.x + w1 * p1.x + w2 * m1.x,
            y: w0 * m0.y + w1 * p1.y + w2 * m1.y,
            pressure: w0 * m0.pressure + w1 * p1.pressure + w2 * m1.pressure,
            time: w0 * m0.time + w1 * p1.time + w2 * m1.time,
            tilt_x: w0 * m0.tilt_x + w1 * p1.tilt_x + w2 * m1.tilt_x,
            tilt_y: w0 * m0.tilt_y + w1 * p1.tilt_y + w2 * m1.tilt_y,
        }
    }
}

impl Default for StrokeEvent {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            pressure: 1.0,
            time: 0.0,
            tilt_x: 0.0,
            tilt_y: 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Checks one NSEvent tilt pair against values worked out from Krita's source (see the commit notes).
    /// Expected: Qt degrees, xtilt/ytilt sensors, tilt direction normalized 0..1, elevation normalized 0..1.
    fn assert_krita_tilt(tilt_x: f32, tilt_y: f32, deg: (f32, f32), sensors: (f32, f32), direction: f32, elevation: f32) {
        assert_eq!(qt_tilt_degrees(tilt_x, tilt_y), deg, "qt degrees for ({tilt_x}, {tilt_y})");
        let event = StrokeEvent::with_tilt(0.0, 0.0, 1.0, 0.0, tilt_x, tilt_y);
        assert!((event.x_tilt_sensor() - sensors.0).abs() < 1e-5, "xtilt for ({tilt_x}, {tilt_y})");
        assert!((event.y_tilt_sensor() - sensors.1).abs() < 1e-5, "ytilt for ({tilt_x}, {tilt_y})");
        let dir_norm = event.tilt_azimuth() / std::f32::consts::TAU + 0.5;
        assert!((dir_norm - direction).abs() < 1e-4, "direction for ({tilt_x}, {tilt_y}): {dir_norm}");
        let elev_norm = event.tilt_elevation() / std::f32::consts::FRAC_PI_2;
        assert!((elev_norm - elevation).abs() < 1e-4, "elevation for ({tilt_x}, {tilt_y}): {elev_norm}");
    }

    #[test]
    fn krita_tilt_zero_is_vertical_with_neutral_direction() {
        assert_krita_tilt(0.0, 0.0, (0.0, 0.0), (1.0, 1.0), 0.25, 1.0);
    }

    #[test]
    fn krita_tilt_x_positive_and_negative() {
        assert_krita_tilt(0.5, 0.0, (30.0, 0.0), (0.5, 1.0), 0.25, 2.0 / 3.0);
        assert_krita_tilt(-0.5, 0.0, (-30.0, 0.0), (0.5, 1.0), 0.75, 2.0 / 3.0);
    }

    #[test]
    fn krita_tilt_y_flips_sign_like_qt() {
        // Qt: yTilt = qRound(tilt.y * -60). NSEvent +0.5 is -30 degrees (Krita's direction 0.0 comes from -0.0).
        assert_krita_tilt(0.0, 0.5, (0.0, -30.0), (1.0, 0.5), 0.0, 2.0 / 3.0);
        assert_krita_tilt(0.0, -0.5, (0.0, 30.0), (1.0, 0.5), 0.5, 2.0 / 3.0);
    }

    #[test]
    fn krita_tilt_diagonal_uses_elevation_correction() {
        // Equal tilts: e = sqrt(1 + x^2), so the elevation is not the plain acos(|tilt|) answer.
        assert_krita_tilt(0.5, 0.5, (30.0, -30.0), (0.5, 0.5), 0.125, 0.564094);
        assert_krita_tilt(0.8, 0.3, (48.0, -18.0), (0.2, 0.7), 0.1929, 0.389759);
    }

    #[test]
    fn krita_tilt_out_of_range_and_nan_are_clamped() {
        // NSEvent values beyond +-1 clamp to +-60 degrees. The sensors stay in [0, 1].
        assert_krita_tilt(2.0, -3.0, (60.0, 60.0), (0.0, 0.0), 0.375, 0.0);
        assert_krita_tilt(f32::NAN, 0.0, (0.0, 0.0), (1.0, 1.0), 0.25, 1.0);
    }

    #[test]
    fn krita_tilt_direction_and_elevation_helpers_handle_edges() {
        // Neutral zero tilt, independent of sign of the zero inputs.
        assert_eq!(krita_tilt_direction_rad(0.0, 0.0), -std::f32::consts::FRAC_PI_2);
        // Fully flat (60 degrees on one axis): elevation 0, and the vertical case gives pi/2.
        assert!(krita_tilt_elevation_rad(60.0, 0.0).abs() < 1e-6);
        assert!((krita_tilt_elevation_rad(0.0, 0.0) - std::f32::consts::FRAC_PI_2).abs() < 1e-6);
    }

    #[test]
    fn test_stroke_event_lerp() {
        let a = StrokeEvent::new(0.0, 10.0, 0.2, 1.0);
        let b = StrokeEvent::new(100.0, 50.0, 0.8, 2.0);
        let mid = StrokeEvent::lerp(&a, &b, 0.5);

        assert_eq!(mid.x, 50.0);
        assert_eq!(mid.y, 30.0);
        assert_eq!(mid.pressure, 0.5);
        assert_eq!(mid.time, 1.5);
    }

    #[test]
    fn test_stroke_event_midpoint() {
        let a = StrokeEvent::new(10.0, 20.0, 0.4, 0.0);
        let b = StrokeEvent::new(30.0, 60.0, 0.8, 1.0);
        let mid = StrokeEvent::midpoint(&a, &b);

        assert_eq!(mid.x, 20.0);
        assert_eq!(mid.y, 40.0);
        assert_eq!(mid.pressure, 0.6);
    }

    #[test]
    fn test_stroke_event_quad_bezier_endpoints_and_midpoint() {
        let m0 = StrokeEvent::new(0.0, 0.0, 0.2, 0.0);
        let p1 = StrokeEvent::new(50.0, 100.0, 0.5, 0.5);
        let m1 = StrokeEvent::new(100.0, 0.0, 0.8, 1.0);

        // At t = 0: must equal m0
        let start = StrokeEvent::quad_bezier(&m0, &p1, &m1, 0.0);
        assert!((start.x - m0.x).abs() < 1e-5);
        assert!((start.y - m0.y).abs() < 1e-5);

        // At t = 1: must equal m1
        let end = StrokeEvent::quad_bezier(&m0, &p1, &m1, 1.0);
        assert!((end.x - m1.x).abs() < 1e-5);
        assert!((end.y - m1.y).abs() < 1e-5);

        // At t = 0.5: B(0.5) = 0.25*m0 + 0.5*p1 + 0.25*m1 = 0 + 25 + 25 = 50 for x, 0 + 50 + 0 = 50 for y
        let mid = StrokeEvent::quad_bezier(&m0, &p1, &m1, 0.5);
        assert!((mid.x - 50.0).abs() < 1e-5);
        assert!((mid.y - 50.0).abs() < 1e-5);
        assert!((mid.pressure - 0.5).abs() < 1e-5);
    }
}
