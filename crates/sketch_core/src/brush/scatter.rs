//! Krita Scatter option (`KisScatterOption::apply`, KisScatterOption.cpp:30-62).
//!
//! Scatter moves each dab's centre away from the stroke path. The offset is measured in dab
//! sizes, so a bigger brush scatters further. Spacing is not affected: the engine still steps
//! along the path, and only the dab is moved.

use crate::brush::dynamics::{DynamicsParts, PropertyDynamicsConfig};
use crate::brush::fuzzy::{FuzzyDab, FuzzyStream};
use crate::stroke::StrokeEvent;

/// Krita Scatter value range (KisScatterOptionData.cpp:33, `std::make_pair(0.0, 5.0)`).
/// The sensor value is clamped to it, so a larger strength cannot scatter past five dab sizes.
pub const SCATTER_MAX_VALUE: f32 = 5.0;

/// Scatter settings for one brush. Krita stores them as `PressureScatter`, `ScatterValue`,
/// `ScatterUseCurve`, `ScatterSensor` and `Scattering/AxisX` / `Scattering/AxisY`.
#[derive(Debug, Clone, PartialEq)]
pub struct ScatterConfig {
    /// Krita scatter checkbox. Off means the dab stays on the path.
    pub enabled: bool,
    /// Krita `ScatterValue`: the base amount, multiplied by the sensor curves.
    pub strength: f32,
    /// Krita `Scattering/AxisX`: allow an offset along the stroke direction, or across it when used alone.
    pub axis_x: bool,
    /// Krita `Scattering/AxisY`: allow an offset across the stroke direction when used alone.
    pub axis_y: bool,
    /// Sensor curves that multiply `strength`. Empty means `strength` alone counts.
    pub dynamics: PropertyDynamicsConfig,
}

impl Default for ScatterConfig {
    fn default() -> Self {
        Self { enabled: false, strength: 1.0, axis_x: true, axis_y: true, dynamics: PropertyDynamicsConfig::default() }
    }
}

/// The per-dab inputs that Krita's sensors read, kept together so the functions stay short.
#[derive(Debug, Clone, Copy)]
pub struct ScatterInput<'a> {
    pub event: &'a StrokeEvent,
    pub velocity_px_sec: f32,
    pub distance_px: f32,
    pub stroke_direction_rad: f32,
    pub initial_stroke_direction_rad: f32,
    pub fuzzy: FuzzyDab,
}

/// The scatter sensor value for one dab, clamped to `[0, SCATTER_MAX_VALUE]`.
/// Krita: `qBound(0, strength * scaling * additive, 5)` (KisCurveOption.cpp:78-86).
/// `scaling` is 1 with no scaling sensor. `additive` is `0.5 * (1 + sum)`, the same mapping as
/// `KisDynamicSensor::additiveToScaling`, and is 1 with no additive sensor.
/// A non-finite result becomes 0, so a bad curve cannot move the dab to NaN.
pub fn sensor_value(config: &ScatterConfig, input: ScatterInput) -> f32 {
    let parts = config.dynamics.parts(
        input.event,
        input.velocity_px_sec,
        input.distance_px,
        input.stroke_direction_rad,
        input.initial_stroke_direction_rad,
        input.fuzzy,
        FuzzyStream::Scatter,
    );
    let value = (config.strength * scaling_part(parts) * additive_part(parts)).clamp(0.0, SCATTER_MAX_VALUE);
    if value.is_finite() { value } else { 0.0 }
}

fn scaling_part(parts: DynamicsParts) -> f32 {
    if parts.has_scaling { parts.scaling } else { 1.0 }
}

fn additive_part(parts: DynamicsParts) -> f32 {
    if parts.has_additive { 0.5 * (1.0 + parts.additive) } else { 1.0 }
}

/// Offset `(dx, dy)` in canvas pixels for one dab. `diameter` is the dab size in pixels.
/// Returns `(0, 0)` when Scatter is off, or when both axes are off.
/// Krita draws one random number per active axis and scales it by `diameter * sensor`
/// (KisScatterOption.cpp:40-41). The draw is seeded per dab, so the same stroke and seed repeat.
pub fn dab_offset(config: &ScatterConfig, input: ScatterInput, diameter: f32) -> (f32, f32) {
    if !config.enabled || (!config.axis_x && !config.axis_y) || !diameter.is_finite() || diameter <= 0.0 {
        return (0.0, 0.0);
    }
    let max_offset = diameter * sensor_value(config, input);
    let draw_x = input.fuzzy.per_dab(FuzzyStream::ScatterX) * max_offset;
    if config.axis_x && config.axis_y {
        // Both axes: a separate draw for Y, so X and Y move independently (KisScatterOption.cpp:45-47).
        let draw_y = input.fuzzy.per_dab(FuzzyStream::ScatterY) * max_offset;
        return (draw_x, draw_y);
    }
    let angle = input.stroke_direction_rad;
    if config.axis_x {
        // Along the stroke direction (KisScatterOption.cpp:53-55).
        return (angle.cos() * draw_x, angle.sin() * draw_x);
    }
    // Across the stroke direction: the normal (-sin, cos) of the stroke (KisScatterOption.cpp:57-59).
    (-angle.sin() * draw_x, angle.cos() * draw_x)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brush::dynamics::{DynamicsCalculationMode, SensorDynamicsMapping, SensorType};
    use crate::stroke::StrokeEvent;
    use std::f32::consts::FRAC_PI_2;

    fn event() -> StrokeEvent {
        StrokeEvent { x: 10.0, y: 20.0, pressure: 0.5, time: 0.0, ..Default::default() }
    }

    fn input(event: &StrokeEvent, direction: f32, seed: u64) -> ScatterInput<'_> {
        ScatterInput { event, velocity_px_sec: 0.0, distance_px: 0.0, stroke_direction_rad: direction, initial_stroke_direction_rad: direction, fuzzy: FuzzyDab::new(seed, 3) }
    }

    fn on(strength: f32, axis_x: bool, axis_y: bool) -> ScatterConfig {
        ScatterConfig { enabled: true, strength, axis_x, axis_y, dynamics: PropertyDynamicsConfig::default() }
    }

    fn pressure_curve(mode: DynamicsCalculationMode) -> PropertyDynamicsConfig {
        // A linear pressure mapping, as a Krita curve with a straight line gives.
        let mapping = SensorDynamicsMapping::new(SensorType::Pressure, 0.0, 1.0);
        PropertyDynamicsConfig { mappings: vec![mapping], calculation_mode: mode, constant: 1.0, drawing_angle_offset_deg: 0.0 }
    }

    #[test]
    fn unchecked_scatter_never_moves_the_dab() {
        let event = event();
        let mut config = on(2.0, true, true);
        config.enabled = false;
        assert_eq!(dab_offset(&config, input(&event, 0.3, 1), 40.0), (0.0, 0.0));
    }

    #[test]
    fn no_axis_selected_never_moves_the_dab() {
        let event = event();
        assert_eq!(dab_offset(&on(2.0, false, false), input(&event, 0.3, 1), 40.0), (0.0, 0.0));
    }

    #[test]
    fn zero_strength_or_zero_diameter_gives_no_offset() {
        let event = event();
        assert_eq!(dab_offset(&on(0.0, true, true), input(&event, 0.0, 1), 40.0), (0.0, 0.0));
        assert_eq!(dab_offset(&on(1.0, true, true), input(&event, 0.0, 1), 0.0), (0.0, 0.0));
    }

    #[test]
    fn negative_or_nan_inputs_give_no_offset() {
        let event = event();
        assert_eq!(dab_offset(&on(-1.0, true, true), input(&event, 0.0, 1), 40.0), (0.0, 0.0));
        assert_eq!(dab_offset(&on(1.0, true, true), input(&event, 0.0, 1), -40.0), (0.0, 0.0));
        assert_eq!(dab_offset(&on(1.0, true, true), input(&event, 0.0, 1), f32::NAN), (0.0, 0.0));
        assert_eq!(dab_offset(&on(f32::NAN, true, true), input(&event, 0.0, 1), 40.0), (0.0, 0.0));
    }

    #[test]
    fn strength_is_clamped_to_krita_range() {
        let event = event();
        let config = on(100.0, true, false);
        assert_eq!(sensor_value(&config, input(&event, 0.0, 1)), SCATTER_MAX_VALUE);
    }

    #[test]
    fn offset_is_bounded_by_diameter_times_strength() {
        let event = event();
        for seed in 0..50u64 {
            let (dx, dy) = dab_offset(&on(0.5, true, true), input(&event, 0.0, seed), 40.0);
            assert!(dx.abs() <= 20.0 + 1e-4 && dy.abs() <= 20.0 + 1e-4, "seed {seed}: {dx}, {dy}");
        }
    }

    #[test]
    fn x_only_moves_along_the_stroke_direction() {
        let event = event();
        let (dx, dy) = dab_offset(&on(1.0, true, false), input(&event, FRAC_PI_2, 7), 40.0);
        assert!(dx.abs() < 1e-4, "stroke heading up: x-only offset must be vertical, got {dx}");
        assert!(dy.abs() > 0.0);
    }

    #[test]
    fn y_only_moves_across_the_stroke_direction() {
        let event = event();
        let (dx, dy) = dab_offset(&on(1.0, false, true), input(&event, FRAC_PI_2, 7), 40.0);
        assert!(dy.abs() < 1e-4, "stroke heading up: y-only offset must be horizontal, got {dy}");
        assert!(dx.abs() > 0.0);
    }

    #[test]
    fn same_seed_and_dab_repeat_and_other_seeds_differ() {
        let event = event();
        let config = on(1.0, true, true);
        assert_eq!(dab_offset(&config, input(&event, 0.0, 9), 40.0), dab_offset(&config, input(&event, 0.0, 9), 40.0));
        assert_ne!(dab_offset(&config, input(&event, 0.0, 9), 40.0), dab_offset(&config, input(&event, 0.0, 10), 40.0));
    }

    #[test]
    fn pressure_curve_scales_the_sensor_value() {
        let mut low = event();
        low.pressure = 0.0;
        let mut config = on(4.0, true, true);
        config.dynamics = pressure_curve(DynamicsCalculationMode::Multiply);
        // Pressure 0 maps to 0 in a multiply curve, so the sensor value is 0.
        assert_eq!(sensor_value(&config, input(&low, 0.0, 1)), 0.0);
        let mut high = event();
        high.pressure = 1.0;
        assert!((sensor_value(&config, input(&high, 0.0, 1)) - 4.0).abs() < 1e-5);
    }

    #[test]
    fn sensor_value_without_curve_is_the_strength() {
        let event = event();
        assert!((sensor_value(&on(2.5, true, true), input(&event, 0.0, 1)) - 2.5).abs() < 1e-6);
    }
}
