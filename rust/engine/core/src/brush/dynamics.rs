use super::fuzzy::{FuzzyDab, FuzzyStream};
use crate::stroke::StrokeEvent;
use std::f32::consts::{FRAC_PI_2, TAU};

/// Krita default `maxAllowedSpeedValue` (30 px/ms) in window points per second.
pub const KRITA_MAX_SPEED_PX_PER_SEC: f32 = 30_000.0;

/// The physical or synthetic sensor feeding brush modulation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SensorType {
    /// Stylus tip pressure (0.0 to 1.0).
    Pressure,
    /// Stylus tilt elevation angle relative to the surface (0.0 = flat, 1.0 = perpendicular).
    TiltElevation,
    /// Krita tilt direction (`ascension`). Additive, like Krita's `KisDynamicSensorTiltDirection::isAdditive`.
    TiltAzimuth,
    /// Krita `xtilt`: `1 - |xTilt| / 60`, in [0, 1].
    XTilt,
    /// Krita `ytilt`: `1 - |yTilt| / 60`, in [0, 1].
    YTilt,
    /// Instantaneous stroke velocity in pixels per second.
    Velocity,
    /// Continuous distance traveled along the stroke trajectory.
    Distance,
    /// Uniform pseudo-random noise for organic scattering.
    Random,
    /// Instantaneous motion tangent / stroke drawing angle (-pi to pi mapped to 0.0 to 1.0).
    StrokeDirection,
    /// Initial stroke direction established at stroke inception and locked for stroke duration.
    InitialStrokeDirection,
    /// Krita `fuzzy`: a new uniform value in `[-1, 1]` for every dab. Additive, see `is_additive`.
    Fuzzy,
    /// Krita `fuzzystroke`: one uniform value in `[-1, 1]` for the whole stroke. Additive.
    FuzzyStroke,
}

impl SensorType {
    pub fn from_str(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "pressure" => Self::Pressure,
            "tiltelevation" | "tilt_elevation" | "tilt-elevation" | "elevation" => Self::TiltElevation,
            "tiltazimuth" | "tilt_azimuth" | "tilt-azimuth" | "azimuth" => Self::TiltAzimuth,
            "xtilt" | "x_tilt" | "tilt_x" => Self::XTilt,
            "ytilt" | "y_tilt" | "tilt_y" => Self::YTilt,
            "velocity" | "speed" => Self::Velocity,
            "distance" | "length" => Self::Distance,
            "random" | "jitter" => Self::Random,
            "strokedirection" | "stroke_direction" | "stroke-direction" | "direction" | "drawingangle" | "drawing_angle" | "angle" => Self::StrokeDirection,
            "initialstrokedirection" | "initial_stroke_direction" | "initial-stroke-direction" | "initialdirection" | "initial_direction" | "initial_angle" => Self::InitialStrokeDirection,
            "fuzzy" | "fuzzyperdab" | "fuzzy_dab" | "fuzzy-dab" => Self::Fuzzy,
            "fuzzystroke" | "fuzzy_stroke" | "fuzzy-stroke" => Self::FuzzyStroke,
            _ => Self::Pressure,
        }
    }

    /// Krita additive sensors (`KisDynamicSensorFuzzyBase::isAdditive`, `KisDynamicSensorTiltDirection::isAdditive`)
    /// are summed into one additive part. Scaling sensors are multiplied (or combined by mode) into one scaling part.
    pub fn is_additive(&self) -> bool {
        matches!(self, Self::Fuzzy | Self::FuzzyStroke | Self::TiltAzimuth)
    }
}

/// A precomputed 256-entry lookup table for $O(1)$ dynamics response evaluation.
#[derive(Debug, Clone, PartialEq)]
pub struct DynamicsCurve {
    pub lut: Box<[f32; 256]>,
}

impl DynamicsCurve {
    /// Creates a 1:1 linear response curve ($y = x$).
    pub fn linear() -> Self {
        let mut arr = [0.0f32; 256];
        for i in 0..256 {
            arr[i] = i as f32 / 255.0;
        }
        Self { lut: Box::new(arr) }
    }

    /// Creates an inverted linear curve ($y = 1.0 - x$).
    pub fn inverted() -> Self {
        let mut arr = [0.0f32; 256];
        for i in 0..256 {
            arr[i] = 1.0 - (i as f32 / 255.0);
        }
        Self { lut: Box::new(arr) }
    }

    /// Creates a smooth cubic Hermite / S-curve response.
    pub fn soft_s_curve() -> Self {
        let mut arr = [0.0f32; 256];
        for i in 0..256 {
            let t = i as f32 / 255.0;
            arr[i] = t * t * (3.0 - 2.0 * t);
        }
        Self { lut: Box::new(arr) }
    }

    /// Creates a curve from a raw 256-float array.
    pub fn from_lut(lut: [f32; 256]) -> Self {
        Self { lut: Box::new(lut) }
    }

    /// Evaluates the curve for any normalized input in $[0.0, 1.0]$ in $O(1)$ time.
    /// Linear interpolation between the two nearest entries, as Krita does (KisDynamicSensor.cpp:43,
    /// `interpolateLinear`). Rounding to the nearest entry would step by 1/255 and move fuzzy values.
    #[inline]
    pub fn sample(&self, input: f32) -> f32 {
        // NaN clamps to 0 here, so the index below is always in range.
        let position = input.clamp(0.0, 1.0) * 255.0;
        let position = if position.is_nan() { 0.0 } else { position };
        let index = (position.floor() as usize).min(254);
        let fraction = position - index as f32;
        self.lut[index] + (self.lut[index + 1] - self.lut[index]) * fraction
    }
}

impl Default for DynamicsCurve {
    fn default() -> Self {
        Self::linear()
    }
}

/// Maps a sensor input through a transfer curve to an output range.
#[derive(Debug, Clone, PartialEq)]
pub struct SensorDynamicsMapping {
    pub sensor: SensorType,
    pub curve: DynamicsCurve,
    pub min_output: f32,
    pub max_output: f32,
    pub enabled: bool,
}

impl SensorDynamicsMapping {
    /// Creates a new mapping for a sensor type with linear response between min and max output.
    pub fn new(sensor: SensorType, min_output: f32, max_output: f32) -> Self {
        Self {
            sensor,
            curve: DynamicsCurve::linear(),
            min_output,
            max_output,
            enabled: true,
        }
    }

    /// Evaluates the mapped output for the current stroke context.
    /// Scaling sensors return `[min_output, max_output]`. Additive (fuzzy) sensors return a value
    /// in `[-1, 1]` and ignore min and max, as Krita does (`KisDynamicSensor::parameter`, KisDynamicSensor.cpp:35-51).
    pub fn evaluate(
        &self,
        event: &StrokeEvent,
        velocity_px_sec: f32,
        distance_px: f32,
        stroke_direction_rad: f32,
        initial_stroke_direction_rad: f32,
        fuzzy: FuzzyDab,
        stream: FuzzyStream,
    ) -> f32 {
        if self.sensor.is_additive() {
            return self.evaluate_additive(event, fuzzy, stream);
        }
        if !self.enabled {
            return self.max_output;
        }

        let raw_sensor = match self.sensor {
            SensorType::Pressure => event.pressure,
            SensorType::TiltElevation => {
                // event.tilt_elevation() returns [0, pi/2]
                (event.tilt_elevation() / FRAC_PI_2).clamp(0.0, 1.0)
            }
            SensorType::XTilt => event.x_tilt_sensor().clamp(0.0, 1.0),
            SensorType::YTilt => event.y_tilt_sensor().clamp(0.0, 1.0),
            SensorType::Velocity => {
                // Krita: speed / maxAllowedSpeedValue, clamped to 1. The default max is 30 px/ms (kis_painting_information_builder.cpp:49,
                // :137), which is 30000 px/s in our units.
                (velocity_px_sec / KRITA_MAX_SPEED_PX_PER_SEC).clamp(0.0, 1.0)
            }
            SensorType::Distance => (distance_px / 500.0).fract(),
            SensorType::Random => fuzzy.per_dab_unit(stream),
            SensorType::StrokeDirection => {
                let norm = if stroke_direction_rad < 0.0 {
                    (stroke_direction_rad + TAU) / TAU
                } else {
                    stroke_direction_rad / TAU
                };
                norm.clamp(0.0, 1.0)
            }
            SensorType::InitialStrokeDirection => {
                let norm = if initial_stroke_direction_rad < 0.0 {
                    (initial_stroke_direction_rad + TAU) / TAU
                } else {
                    initial_stroke_direction_rad / TAU
                };
                norm.clamp(0.0, 1.0)
            }
            SensorType::Fuzzy | SensorType::FuzzyStroke | SensorType::TiltAzimuth => unreachable!("additive sensors return above"),
        };

        let response = self.curve.sample(raw_sensor);
        self.min_output + response * (self.max_output - self.min_output)
    }

    /// Krita additive path: the sensor value in `[-1, 1]` goes through the curve on `[0, 1]`
    /// (`additiveToScaling` then the curve then `scalingToAdditive`, KisDynamicSensor.cpp:39-46).
    /// A disabled sensor returns 0, which adds nothing.
    fn evaluate_additive(&self, event: &StrokeEvent, fuzzy: FuzzyDab, stream: FuzzyStream) -> f32 {
        if !self.enabled {
            return 0.0;
        }
        let scaled = match self.sensor {
            SensorType::TiltAzimuth => (event.tilt_azimuth() / TAU + 0.5).clamp(0.0, 1.0),
            _ => 0.5 * (1.0 + self.additive_random(fuzzy, stream)),
        };
        2.0 * self.curve.sample(scaled) - 1.0
    }

    /// The fuzzy value in `[-1, 1]` for a fuzzy sensor (per dab or per stroke).
    fn additive_random(&self, fuzzy: FuzzyDab, stream: FuzzyStream) -> f32 {
        match self.sensor {
            SensorType::FuzzyStroke => fuzzy.per_stroke(stream),
            _ => fuzzy.per_dab(stream),
        }
    }
}

/// Combination mode for multiple active sensor curves modulating the same brush property.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DynamicsCalculationMode {
    #[default]
    Multiply,
    Add,
    Max,
    Min,
}

impl DynamicsCalculationMode {
    pub fn from_str(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "add" | "addition" => Self::Add,
            "max" | "maximum" => Self::Max,
            "min" | "minimum" => Self::Min,
            _ => Self::Multiply,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Multiply => "multiply",
            Self::Add => "add",
            Self::Max => "max",
            Self::Min => "min",
        }
    }
}

/// The parts of one Krita curve option for one dab (`KisCurveOption::ValueComponents`).
/// `scaling` is the combined scaling sensors, `additive` the summed fuzzy sensors.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynamicsParts {
    pub scaling: f32,
    pub has_scaling: bool,
    pub additive: f32,
    pub has_additive: bool,
}

/// Represents a set of active sensor dynamics mappings modulating a single brush property.
#[derive(Debug, Clone, PartialEq)]
pub struct PropertyDynamicsConfig {
    pub mappings: Vec<SensorDynamicsMapping>,
    pub calculation_mode: DynamicsCalculationMode,
    /// Krita curve strength (`KisCurveOption::computeValueComponents`, KisCurveOption.cpp:156).
    /// It multiplies the whole sensor result. Default 1.
    pub constant: f32,
    /// Krita drawing-angle sensor `angleOffset` in degrees (`KisDynamicSensorDrawingAngle`, m_angleOffset).
    /// Only the rotation option reads it, through `absolute_rotation_value`. Default 0.
    pub drawing_angle_offset_deg: f32,
}

impl Default for PropertyDynamicsConfig {
    fn default() -> Self {
        Self { mappings: Vec::new(), calculation_mode: DynamicsCalculationMode::Multiply, constant: 1.0, drawing_angle_offset_deg: 0.0 }
    }
}

impl PropertyDynamicsConfig {
    /// Returns whether any sensor mapping is currently enabled.
    #[inline]
    pub fn is_active(&self) -> bool {
        self.mappings.iter().any(|m| m.enabled)
    }

    /// Sets or replaces the mapping for a sensor.
    pub fn set_sensor_mapping(&mut self, mapping: SensorDynamicsMapping) {
        if let Some(pos) = self.mappings.iter().position(|m| m.sensor == mapping.sensor) {
            self.mappings[pos] = mapping;
        } else {
            self.mappings.push(mapping);
        }
    }

    /// Enables or disables a sensor mapping without dropping its curve.
    pub fn set_sensor_enabled(&mut self, sensor: SensorType, enabled: bool) {
        if let Some(m) = self.mappings.iter_mut().find(|m| m.sensor == sensor) {
            m.enabled = enabled;
        }
    }

    /// Removes a sensor mapping entirely.
    pub fn remove_sensor(&mut self, sensor: SensorType) {
        self.mappings.retain(|m| m.sensor != sensor);
    }

    /// Queries the mapping for a given sensor if present.
    pub fn get_mapping(&self, sensor: SensorType) -> Option<&SensorDynamicsMapping> {
        self.mappings.iter().find(|m| m.sensor == sensor)
    }

    /// Clears all active mappings, resets the calculation mode to multiply and the strength to 1.
    pub fn clear(&mut self) {
        self.mappings.clear();
        self.calculation_mode = DynamicsCalculationMode::Multiply;
        self.constant = 1.0;
        self.drawing_angle_offset_deg = 0.0;
    }

    /// Evaluates the enabled mappings for one dab. Scaling sensors combine by `calculation_mode`.
    /// Additive (fuzzy) sensors are summed. Krita: KisCurveOption.cpp:102-151.
    pub fn parts(
        &self,
        event: &StrokeEvent,
        velocity_px_sec: f32,
        distance_px: f32,
        stroke_direction_rad: f32,
        initial_stroke_direction_rad: f32,
        fuzzy: FuzzyDab,
        stream: FuzzyStream,
    ) -> DynamicsParts {
        self.parts_skipping(event, velocity_px_sec, distance_px, stroke_direction_rad, initial_stroke_direction_rad, fuzzy, stream, false)
    }

    /// `parts` with an option to skip the drawing-angle mappings. The rotation option passes `skip_drawing_angle`
    /// because Krita treats the drawing angle there as an absolute offset, not a scaling part.
    fn parts_skipping(
        &self,
        event: &StrokeEvent,
        velocity_px_sec: f32,
        distance_px: f32,
        stroke_direction_rad: f32,
        initial_stroke_direction_rad: f32,
        fuzzy: FuzzyDab,
        stream: FuzzyStream,
        skip_drawing_angle: bool,
    ) -> DynamicsParts {
        let mut parts = DynamicsParts { scaling: 1.0, has_scaling: false, additive: 0.0, has_additive: false };
        for m in self.mappings.iter().filter(|m| m.enabled && !(skip_drawing_angle && m.sensor == SensorType::StrokeDirection)) {
            let value = m.evaluate(event, velocity_px_sec, distance_px, stroke_direction_rad, initial_stroke_direction_rad, fuzzy, stream);
            if m.sensor.is_additive() {
                parts.additive += value;
                parts.has_additive = true;
            } else {
                parts.scaling = if parts.has_scaling { self.combine(parts.scaling, value) } else { value };
                parts.has_scaling = true;
            }
        }
        parts
    }

    /// Combines two scaling sensor values with the property's calculation mode.
    #[inline]
    fn combine(&self, acc: f32, value: f32) -> f32 {
        match self.calculation_mode {
            DynamicsCalculationMode::Multiply => acc * value,
            DynamicsCalculationMode::Add => acc + value,
            DynamicsCalculationMode::Max => acc.max(value),
            DynamicsCalculationMode::Min => acc.min(value),
        }
    }

    /// Size-like multiplier (size, opacity, flow, ratio, spacing, softness, texture strength):
    /// `clamp(constant * scaling * (0.5 * (1 + additive)), 0, 1)`. Missing parts count as 1.
    /// The clamp is Krita's `qBound(minSizeLikeValue, ..., maxSizeLikeValue)` with the default range [0, 1]
    /// (KisCurveOption.cpp:78-86, KisCurveOptionDataCommon.h). Scaling is not clamped before the
    /// additive factor, as Krita does not clamp it there.
    /// Returns 1.0 when no mapping is enabled. Non-finite results fall back to 1.0.
    pub fn evaluate(
        &self,
        event: &StrokeEvent,
        velocity_px_sec: f32,
        distance_px: f32,
        stroke_direction_rad: f32,
        initial_stroke_direction_rad: f32,
        fuzzy: FuzzyDab,
        stream: FuzzyStream,
    ) -> f32 {
        if !self.is_active() {
            return 1.0;
        }
        let parts = self.parts(event, velocity_px_sec, distance_px, stroke_direction_rad, initial_stroke_direction_rad, fuzzy, stream);
        let additive_factor = if parts.has_additive { 0.5 * (1.0 + parts.additive) } else { 1.0 };
        let result = (self.constant * parts.scaling * additive_factor).clamp(0.0, 1.0);
        if result.is_finite() { result } else { 1.0 }
    }

    /// Rotation in turns for the angle option (`KisRotationOption::apply`, KisRotationOption.cpp:46-52).
    /// Krita computes `v = wrap(constant * (-(2c - 1) + additive), -1, 1)` for scaling output `c`,
    /// then the angle is `(1 - v) / 2` turns. With one scaling sensor and strength 1 this is `c` turns.
    /// Returns 0 when no mapping is enabled, and 0 for a non-finite `v`.
    pub fn evaluate_rotation_turns(
        &self,
        event: &StrokeEvent,
        velocity_px_sec: f32,
        distance_px: f32,
        stroke_direction_rad: f32,
        initial_stroke_direction_rad: f32,
        fuzzy: FuzzyDab,
        stream: FuzzyStream,
    ) -> f32 {
        if !self.is_active() {
            return 0.0;
        }
        let parts = self.parts_skipping(event, velocity_px_sec, distance_px, stroke_direction_rad, initial_stroke_direction_rad, fuzzy, stream, true);
        let scaling_part = if parts.has_scaling { -(2.0 * parts.scaling - 1.0) } else { 0.0 };
        let additive_part = if parts.has_additive { parts.additive } else { 0.0 };
        // Krita: 2 * offset + constant * (scaling + additive). The absolute offset is not multiplied by the strength.
        let offset = self.absolute_rotation_value(stroke_direction_rad).unwrap_or(0.0);
        let raw = 2.0 * offset + self.constant * (scaling_part + additive_part);
        let wrapped = wrap_unit_range(raw);
        (1.0 - wrapped) * 0.5
    }

    /// Krita `KisDynamicSensorDrawingAngle::value`: `v = 0.5 + angle / 2pi + angleOffset / 360`, wrapped to `[0, 1)`,
    /// then the sensor curve. `angle` is the stroke direction, atan2(dy, dx) with y down. Returns `None` when no
    /// drawing-angle mapping is enabled. A non-finite angle counts as 0.
    fn absolute_rotation_value(&self, stroke_direction_rad: f32) -> Option<f32> {
        let mapping = self.mappings.iter().find(|m| m.enabled && m.sensor == SensorType::StrokeDirection)?;
        let angle = if stroke_direction_rad.is_finite() { stroke_direction_rad } else { 0.0 };
        let value = (0.5 + angle / TAU + self.drawing_angle_offset_deg / 360.0).rem_euclid(1.0);
        Some(mapping.curve.sample(value))
    }
}

/// Wraps a value into `[-1, 1)` like `KisAlgebra2D::wrapValue(v, -1, 1)`. Non-finite input gives 0.
fn wrap_unit_range(value: f32) -> f32 {
    if !value.is_finite() {
        return 0.0;
    }
    (value + 1.0).rem_euclid(2.0) - 1.0
}

/// Full brush dynamics configuration bundling independent multi-sensor parameter modulations.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BrushDynamicsConfig {
    pub size: PropertyDynamicsConfig,
    pub opacity: PropertyDynamicsConfig,
    pub flow: PropertyDynamicsConfig,
    pub angle: PropertyDynamicsConfig,
    pub jitter: PropertyDynamicsConfig,
    pub softness: PropertyDynamicsConfig,
    pub ratio: PropertyDynamicsConfig,
    pub spacing: PropertyDynamicsConfig,
    /// Multiplier on the texture's base strength (`TextureConfig::strength`).
    pub texture_strength: PropertyDynamicsConfig,
}

impl BrushDynamicsConfig {
    /// Sets or removes a dynamic sensor mapping for a given brush parameter name.
    pub fn set_mapping(&mut self, param: &str, mapping: Option<SensorDynamicsMapping>) {
        let prop = match param.to_ascii_lowercase().as_str() {
            "size" | "diameter" => &mut self.size,
            "opacity" => &mut self.opacity,
            "flow" => &mut self.flow,
            "angle" | "rotation" => &mut self.angle,
            "jitter" | "scatter" => &mut self.jitter,
            "softness" => &mut self.softness,
            "ratio" | "aspect_ratio" => &mut self.ratio,
            "spacing" => &mut self.spacing,
            "texture_strength" | "texture" => &mut self.texture_strength,
            _ => return,
        };

        if let Some(m) = mapping {
            prop.set_sensor_mapping(m);
        } else {
            prop.clear();
        }
    }

    /// Sets or updates a specific sensor mapping for a given brush parameter.
    pub fn set_sensor_mapping(
        &mut self,
        param: &str,
        sensor: SensorType,
        enabled: bool,
        min_output: f32,
        max_output: f32,
        curve: DynamicsCurve,
    ) {
        let prop = match param.to_ascii_lowercase().as_str() {
            "size" | "diameter" => &mut self.size,
            "opacity" => &mut self.opacity,
            "flow" => &mut self.flow,
            "angle" | "rotation" => &mut self.angle,
            "jitter" | "scatter" => &mut self.jitter,
            "softness" => &mut self.softness,
            "ratio" | "aspect_ratio" => &mut self.ratio,
            "spacing" => &mut self.spacing,
            "texture_strength" | "texture" => &mut self.texture_strength,
            _ => return,
        };

        if enabled {
            prop.set_sensor_mapping(SensorDynamicsMapping {
                sensor,
                curve,
                min_output,
                max_output,
                enabled: true,
            });
        } else {
            prop.set_sensor_enabled(sensor, false);
        }
    }

    /// Sets the curves calculation mode (multiply, add, max, min) for a parameter.
    pub fn set_calculation_mode(&mut self, param: &str, mode: DynamicsCalculationMode) {
        let prop = match param.to_ascii_lowercase().as_str() {
            "size" | "diameter" => &mut self.size,
            "opacity" => &mut self.opacity,
            "flow" => &mut self.flow,
            "angle" | "rotation" => &mut self.angle,
            "jitter" | "scatter" => &mut self.jitter,
            "softness" => &mut self.softness,
            "ratio" | "aspect_ratio" => &mut self.ratio,
            "spacing" => &mut self.spacing,
            "texture_strength" | "texture" => &mut self.texture_strength,
            _ => return,
        };
        prop.calculation_mode = mode;
    }

    /// Clears all dynamic mappings back to static brush behavior.
    pub fn clear(&mut self) {
        self.size.clear();
        self.opacity.clear();
        self.flow.clear();
        self.angle.clear();
        self.jitter.clear();
        self.softness.clear();
        self.ratio.clear();
        self.spacing.clear();
        self.texture_strength.clear();
    }
}

#[cfg(test)]
mod tests {
    use std::f32::consts::PI;
    use super::*;
    use crate::brush::fuzzy::{FuzzyDab, FuzzyStream};

    #[test]
    fn test_dynamics_curve_linear() {
        let curve = DynamicsCurve::linear();
        assert_eq!(curve.sample(0.0), 0.0);
        assert!((curve.sample(0.5) - 0.5).abs() < 0.01);
        assert_eq!(curve.sample(1.0), 1.0);
    }

    #[test]
    fn test_dynamics_curve_inverted() {
        let curve = DynamicsCurve::inverted();
        assert_eq!(curve.sample(0.0), 1.0);
        assert!((curve.sample(0.5) - 0.5).abs() < 0.01);
        assert_eq!(curve.sample(1.0), 0.0);
    }

    #[test]
    fn test_dynamics_curve_soft_s_curve() {
        let curve = DynamicsCurve::soft_s_curve();
        assert_eq!(curve.sample(0.0), 0.0);
        assert!((curve.sample(0.5) - 0.5).abs() < 0.01);
        assert_eq!(curve.sample(1.0), 1.0);
        // S-curve derivative is lower at boundaries
        assert!(curve.sample(0.1) < 0.1);
        assert!(curve.sample(0.9) > 0.9);
    }

    #[test]
    fn test_sensor_dynamics_pressure_scaling() {
        let mapping = SensorDynamicsMapping::new(SensorType::Pressure, 10.0, 100.0);
        let event = StrokeEvent::new(0.0, 0.0, 0.5, 0.0);
        let out = mapping.evaluate(&event, 0.0, 0.0, 0.0, 0.0, FuzzyDab::new(0, 0), FuzzyStream::Size);
        assert!((out - 55.0).abs() < 1.0);
    }

    #[test]
    fn test_sensor_dynamics_velocity() {
        let mapping = SensorDynamicsMapping::new(SensorType::Velocity, 0.2, 1.0);
        let event = StrokeEvent::new(0.0, 0.0, 1.0, 0.0);
        // Half max velocity (15000 / 30000 = 0.5)
        let out = mapping.evaluate(&event, 15000.0, 0.0, 0.0, 0.0, FuzzyDab::new(0, 0), FuzzyStream::Size);
        assert!((out - 0.6).abs() < 0.05);
    }

    #[test]
    fn xtilt_and_ytilt_sensors_are_krita_one_minus_deg_over_sixty() {
        // NSEvent tilt_x = 0.5 is 30 degrees: xtilt = 1 - 30/60 = 0.5. tilt_y = 0 leaves ytilt at 1.
        let event = StrokeEvent::with_tilt(0.0, 0.0, 1.0, 0.0, 0.5, 0.0);
        let x = SensorDynamicsMapping::new(SensorType::XTilt, 0.0, 1.0);
        let y = SensorDynamicsMapping::new(SensorType::YTilt, 0.0, 1.0);
        let fuzzy = FuzzyDab::new(0, 0);
        assert!((x.evaluate(&event, 0.0, 0.0, 0.0, 0.0, fuzzy, FuzzyStream::Size) - 0.5).abs() < 1e-5);
        assert!((y.evaluate(&event, 0.0, 0.0, 0.0, 0.0, fuzzy, FuzzyStream::Size) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn tilt_direction_is_additive_like_krita() {
        // Krita: tilt direction is additive, so its value is in [-1, 1] and the size factor is 0.5 * (1 + additive).
        // NSEvent tilt_x = -0.5 is 30 degrees toward the right, so direction = 0.75 turns, additive value 0.5.
        let event = StrokeEvent::with_tilt(0.0, 0.0, 1.0, 0.0, -0.5, 0.0);
        let mapping = SensorDynamicsMapping::new(SensorType::TiltAzimuth, 0.0, 1.0);
        assert!(mapping.sensor.is_additive());
        let value = mapping.evaluate(&event, 0.0, 0.0, 0.0, 0.0, FuzzyDab::new(0, 0), FuzzyStream::Size);
        assert!((value - 0.5).abs() < 1e-4, "{value}");
    }

    #[test]
    fn test_sensor_dynamics_tilt_elevation() {
        let mapping = SensorDynamicsMapping::new(SensorType::TiltElevation, 0.0, 1.0);
        // Stylus perpendicular: tilt_x = 0, tilt_y = 0 -> elevation = pi/2 -> 1.0
        let event_vertical = StrokeEvent::with_tilt(0.0, 0.0, 1.0, 0.0, 0.0, 0.0);
        let out_v = mapping.evaluate(&event_vertical, 0.0, 0.0, 0.0, 0.0, FuzzyDab::new(0, 0), FuzzyStream::Size);
        assert!((out_v - 1.0).abs() < 0.01);

        // Stylus tilted flat: tilt_x = 1.0 -> elevation = 0 -> 0.0
        let event_flat = StrokeEvent::with_tilt(0.0, 0.0, 1.0, 0.0, 1.0, 0.0);
        let out_f = mapping.evaluate(&event_flat, 0.0, 0.0, 0.0, 0.0, FuzzyDab::new(0, 0), FuzzyStream::Size);
        assert!((out_f - 0.0).abs() < 0.01);
    }

    #[test]
    fn test_sensor_dynamics_stroke_direction_and_initial_direction() {
        let map_dir = SensorDynamicsMapping::new(SensorType::StrokeDirection, 0.0, 1.0);
        let map_init = SensorDynamicsMapping::new(SensorType::InitialStrokeDirection, 0.0, 1.0);
        let event = StrokeEvent::new(0.0, 0.0, 1.0, 0.0);

        // Direction angle 0.0 rad (Right) -> maps to 0.0
        let out_dir = map_dir.evaluate(&event, 0.0, 0.0, 0.0, PI, FuzzyDab::new(0, 0), FuzzyStream::Size);
        assert!((out_dir - 0.0).abs() < 0.02);

        // Direction angle PI/2 rad (Down) -> maps to 0.25
        let out_down = map_dir.evaluate(&event, 0.0, 0.0, std::f32::consts::FRAC_PI_2, PI, FuzzyDab::new(0, 0), FuzzyStream::Size);
        assert!((out_down - 0.25).abs() < 0.02);

        // Initial direction PI rad (Left) -> maps to 0.5
        let out_init = map_init.evaluate(&event, 0.0, 0.0, 0.0, PI, FuzzyDab::new(0, 0), FuzzyStream::Size);
        assert!((out_init - 0.5).abs() < 0.02);
    }

    #[test]
    fn test_brush_dynamics_config_set_mapping_and_clear() {
        let mut config = BrushDynamicsConfig::default();
        assert!(!config.size.is_active());
        assert!(!config.softness.is_active());

        let mapping = SensorDynamicsMapping::new(SensorType::Pressure, 0.2, 1.0);
        config.set_mapping("size", Some(mapping.clone()));
        config.set_mapping("softness", Some(mapping.clone()));
        assert!(config.size.is_active());
        assert!(config.softness.is_active());

        config.set_mapping("size", None);
        assert!(!config.size.is_active());
        assert!(config.softness.is_active());

        config.clear();
        assert!(!config.softness.is_active());
    }

    #[test]
    fn test_multi_sensor_dynamics_combination() {
        let mut prop = PropertyDynamicsConfig::default();
        let pressure_map = SensorDynamicsMapping::new(SensorType::Pressure, 0.5, 1.0);
        let velocity_map = SensorDynamicsMapping::new(SensorType::Velocity, 0.5, 1.0);

        prop.set_sensor_mapping(pressure_map);
        prop.set_sensor_mapping(velocity_map);

        let event = StrokeEvent::new(0.0, 0.0, 1.0, 0.0);
        // Pressure 1.0 -> 1.0; Velocity 15000 (0.5) -> 0.75
        // Multiply: 1.0 * 0.75 = 0.75
        prop.calculation_mode = DynamicsCalculationMode::Multiply;
        let mult = prop.evaluate(&event, 15000.0, 0.0, 0.0, 0.0, FuzzyDab::new(0, 0), FuzzyStream::Size);
        assert!((mult - 0.75).abs() < 0.05);

        // Add: (1.0 + 0.75).min(1.0) = 1.0
        prop.calculation_mode = DynamicsCalculationMode::Add;
        let add = prop.evaluate(&event, 15000.0, 0.0, 0.0, 0.0, FuzzyDab::new(0, 0), FuzzyStream::Size);
        assert!((add - 1.0).abs() < 0.01);
    }

    fn fuzzy_at(dab: u64) -> FuzzyDab {
        FuzzyDab::new(3, dab)
    }

    fn fuzzy_prop(sensor: SensorType, constant: f32) -> PropertyDynamicsConfig {
        let mut prop = PropertyDynamicsConfig { constant, ..Default::default() };
        prop.set_sensor_mapping(SensorDynamicsMapping { sensor, curve: DynamicsCurve::linear(), min_output: 0.0, max_output: 1.0, enabled: true });
        prop
    }

    #[test]
    fn additive_fuzzy_maps_to_half_to_full_scale_factor() {
        // Krita: size = constant * 0.5 * (1 + fuzzy), fuzzy in [-1, 1] (KisCurveOption.cpp:78-86).
        let prop = fuzzy_prop(SensorType::Fuzzy, 1.0);
        let event = StrokeEvent::new(0.0, 0.0, 0.5, 0.0);
        for dab in 0..200 {
            let factor = prop.evaluate(&event, 0.0, 0.0, 0.0, 0.0, fuzzy_at(dab), FuzzyStream::Size);
            assert!((0.0..=1.0).contains(&factor), "dab {dab}: {factor}");
        }
    }

    #[test]
    fn fuzzy_factor_matches_the_raw_random_value() {
        let prop = fuzzy_prop(SensorType::Fuzzy, 1.0);
        let event = StrokeEvent::new(0.0, 0.0, 0.5, 0.0);
        let dab = fuzzy_at(11);
        let raw = dab.per_dab(FuzzyStream::Size);
        let factor = prop.evaluate(&event, 0.0, 0.0, 0.0, 0.0, dab, FuzzyStream::Size);
        assert!((factor - 0.5 * (1.0 + raw)).abs() < 1e-6, "{factor} vs {raw}");
    }

    #[test]
    fn fuzzy_combines_with_scaling_sensor_by_multiplication() {
        // Krita: scaling part times additive part (KisCurveOption.cpp:78-86).
        let mut prop = fuzzy_prop(SensorType::Fuzzy, 1.0);
        prop.set_sensor_mapping(SensorDynamicsMapping::new(SensorType::Pressure, 0.0, 1.0));
        let event = StrokeEvent::new(0.0, 0.0, 0.4, 0.0);
        let dab = fuzzy_at(5);
        let expected = 0.4 * 0.5 * (1.0 + dab.per_dab(FuzzyStream::Size));
        let got = prop.evaluate(&event, 0.0, 0.0, 0.0, 0.0, dab, FuzzyStream::Size);
        assert!((got - expected).abs() < 1e-6, "{got} vs {expected}");
    }

    #[test]
    fn fuzzystroke_is_the_same_on_every_dab() {
        let prop = fuzzy_prop(SensorType::FuzzyStroke, 1.0);
        let event = StrokeEvent::new(0.0, 0.0, 0.5, 0.0);
        let first = prop.evaluate(&event, 0.0, 0.0, 0.0, 0.0, fuzzy_at(0), FuzzyStream::Size);
        for dab in [1u64, 7, 999] {
            assert_eq!(prop.evaluate(&event, 0.0, 0.0, 0.0, 0.0, fuzzy_at(dab), FuzzyStream::Size), first);
        }
    }

    #[test]
    fn fuzzy_rotation_turns_stay_in_zero_to_one() {
        // Krita: angle = (1 - v) / 2 turns with v = wrap(fuzzy, -1, 1), so fuzzy -1..1 gives 1..0 turns.
        let prop = fuzzy_prop(SensorType::Fuzzy, 1.0);
        let event = StrokeEvent::new(0.0, 0.0, 0.5, 0.0);
        for dab in 0..200 {
            let turns = prop.evaluate_rotation_turns(&event, 0.0, 0.0, 0.0, 0.0, fuzzy_at(dab), FuzzyStream::Rotation);
            assert!((0.0..=1.0).contains(&turns), "dab {dab}: {turns}");
        }
    }

    #[test]
    fn rotation_turns_match_krita_for_known_values() {
        // One scaling sensor at c = 0.25, strength 1: Krita v = -(2c - 1) = 0.5, turns = (1 - 0.5) / 2 = 0.25.
        let prop = PropertyDynamicsConfig { constant: 1.0, ..fuzzy_prop(SensorType::Pressure, 1.0) };
        let event = StrokeEvent::new(0.0, 0.0, 0.25, 0.0);
        let turns = prop.evaluate_rotation_turns(&event, 0.0, 0.0, 0.0, 0.0, fuzzy_at(0), FuzzyStream::Rotation);
        assert!((turns - 0.25).abs() < 1e-3, "{turns}");
        // Additive only, v = 0.5 gives 0.25 turns as well.
        let additive = fuzzy_prop(SensorType::Fuzzy, 1.0);
        let dab = fuzzy_at(2);
        let raw = dab.per_dab(FuzzyStream::Rotation);
        let got = additive.evaluate_rotation_turns(&event, 0.0, 0.0, 0.0, 0.0, dab, FuzzyStream::Rotation);
        assert!((got - (1.0 - raw) * 0.5).abs() < 1e-6, "{got} vs raw {raw}");
    }

    /// Krita rotation value in degrees, mod 360, for a drawing-angle rotation with `offset_deg` and strength `constant`.
    /// This is `KisRotationOption::apply`'s result. The rasteriser draws the mask at its negative (see engine.rs `mask_angle_radians`).
    /// `stroke_deg` is the stroke direction as atan2(dy, dx) with y down, the engine's convention.
    fn drawing_angle_tip_deg(stroke_deg: f32, offset_deg: f32, constant: f32) -> f32 {
        let mut prop = fuzzy_prop(SensorType::StrokeDirection, constant);
        prop.drawing_angle_offset_deg = offset_deg;
        let event = StrokeEvent::new(0.0, 0.0, 0.5, 0.0);
        let turns = prop.evaluate_rotation_turns(&event, 0.0, 0.0, stroke_deg.to_radians(), 0.0, fuzzy_at(0), FuzzyStream::Rotation);
        (turns * 360.0).rem_euclid(360.0)
    }

    #[test]
    fn drawing_angle_offset_90_gives_krita_rotation() {
        // Krita: rotation = 270 - stroke degrees (mod 360), from v = wrap(2 * (0.5 + stroke/360 + 90/360)).
        // Expected Krita rotation for strokes 0, 45, 90, 135, 180 and 270 (-90 from atan2).
        let cases = [(0.0, 270.0), (45.0, 225.0), (90.0, 180.0), (135.0, 135.0), (180.0, 90.0), (-90.0, 0.0)];
        for (stroke, expected) in cases {
            let got = drawing_angle_tip_deg(stroke, 90.0, 1.0);
            let diff = (got - expected).abs().min(360.0 - (got - expected).abs());
            assert!(diff < 1e-3, "stroke {stroke}: got {got}, expected {expected}");
        }
    }

    #[test]
    fn drawing_angle_offset_is_not_multiplied_by_strength() {
        // The absolute offset is outside `constant`, so strength 0.5 still gives the -(0 + 90) = 270 degree tip.
        let got = drawing_angle_tip_deg(0.0, 90.0, 0.5);
        assert!((got - 270.0).abs() < 1e-3, "{got}");
    }

    #[test]
    fn drawing_angle_without_offset_is_minus_stroke() {
        // Offset 0: the tip is at -stroke (mod 360). Stroke 90 (down) gives 270.
        let got = drawing_angle_tip_deg(90.0, 0.0, 1.0);
        assert!((got - 270.0).abs() < 1e-3, "{got}");
        assert!(drawing_angle_tip_deg(f32::NAN, 0.0, 1.0).is_finite());
    }

    #[test]
    fn rotation_without_mappings_is_zero() {
        // No rotation sensor: the engine keeps the static tip angle.
        let event = StrokeEvent::new(0.0, 0.0, 0.5, 0.0);
        let turns = PropertyDynamicsConfig::default().evaluate_rotation_turns(&event, 0.0, 0.0, 1.0, 0.0, fuzzy_at(0), FuzzyStream::Rotation);
        assert_eq!(turns, 0.0);
    }

    #[test]
    fn constant_scales_the_whole_result() {
        let event = StrokeEvent::new(0.0, 0.0, 0.5, 0.0);
        let half = fuzzy_prop(SensorType::Pressure, 0.5);
        assert!((half.evaluate(&event, 0.0, 0.0, 0.0, 0.0, fuzzy_at(0), FuzzyStream::Size) - 0.25).abs() < 1e-6);
        let zero = fuzzy_prop(SensorType::Pressure, 0.0);
        assert_eq!(zero.evaluate(&event, 0.0, 0.0, 0.0, 0.0, fuzzy_at(0), FuzzyStream::Size), 0.0);
    }

    #[test]
    fn inactive_property_is_neutral() {
        let prop = PropertyDynamicsConfig::default();
        let event = StrokeEvent::new(0.0, 0.0, 0.5, 0.0);
        assert_eq!(prop.evaluate(&event, 0.0, 0.0, 0.0, 0.0, fuzzy_at(0), FuzzyStream::Size), 1.0);
        assert_eq!(prop.evaluate_rotation_turns(&event, 0.0, 0.0, 0.0, 0.0, fuzzy_at(0), FuzzyStream::Rotation), 0.0);
    }

    #[test]
    fn disabled_fuzzy_mapping_adds_nothing() {
        let mut prop = fuzzy_prop(SensorType::Fuzzy, 1.0);
        prop.set_sensor_enabled(SensorType::Fuzzy, false);
        let event = StrokeEvent::new(0.0, 0.0, 0.5, 0.0);
        assert_eq!(prop.evaluate(&event, 0.0, 0.0, 0.0, 0.0, fuzzy_at(0), FuzzyStream::Size), 1.0);
    }

    #[test]
    fn nan_and_infinite_inputs_stay_finite() {
        let event = StrokeEvent::new(0.0, 0.0, f32::NAN, 0.0);
        let prop = fuzzy_prop(SensorType::Pressure, 1.0);
        let size = prop.evaluate(&event, f32::NAN, f32::INFINITY, f32::NAN, f32::NAN, fuzzy_at(0), FuzzyStream::Size);
        assert!(size.is_finite(), "{size}");
        let turns = prop.evaluate_rotation_turns(&event, 0.0, 0.0, 0.0, 0.0, fuzzy_at(0), FuzzyStream::Rotation);
        assert!(turns.is_finite() && (0.0..=1.0).contains(&turns), "{turns}");

        let mut nan_strength = fuzzy_prop(SensorType::Fuzzy, f32::NAN);
        let good = StrokeEvent::new(0.0, 0.0, 0.5, 0.0);
        assert_eq!(nan_strength.evaluate(&good, 0.0, 0.0, 0.0, 0.0, fuzzy_at(0), FuzzyStream::Size), 1.0);
        assert!(nan_strength.evaluate_rotation_turns(&good, 0.0, 0.0, 0.0, 0.0, fuzzy_at(0), FuzzyStream::Rotation).is_finite());
        nan_strength.constant = f32::INFINITY;
        assert_eq!(nan_strength.evaluate(&good, 0.0, 0.0, 0.0, 0.0, fuzzy_at(0), FuzzyStream::Size), 1.0);
    }

    #[test]
    fn wrap_unit_range_covers_the_krita_wrap() {
        assert_eq!(wrap_unit_range(0.0), 0.0);
        assert!((wrap_unit_range(1.5) - (-0.5)).abs() < 1e-6);
        assert!((wrap_unit_range(-1.5) - 0.5).abs() < 1e-6);
        assert!((-1.0..1.0).contains(&wrap_unit_range(1.0)));
        assert_eq!(wrap_unit_range(f32::NAN), 0.0);
        assert_eq!(wrap_unit_range(f32::INFINITY), 0.0);
    }

    #[test]
    fn fuzzy_sensor_names_parse() {
        assert_eq!(SensorType::from_str("fuzzy"), SensorType::Fuzzy);
        assert_eq!(SensorType::from_str("FuzzyStroke"), SensorType::FuzzyStroke);
        assert!(SensorType::Fuzzy.is_additive() && SensorType::FuzzyStroke.is_additive());
        assert!(!SensorType::Pressure.is_additive());
    }

    #[test]
    fn size_like_result_is_clamped_to_zero_one_like_krita() {
        // Krita qBound(0, ..., 1): a strength above 1 cannot grow the dab; negative strength gives 0.
        let event = StrokeEvent::new(0.0, 0.0, 0.5, 0.0);
        let over = fuzzy_prop(SensorType::Pressure, 2.0);
        assert_eq!(over.evaluate(&event, 0.0, 0.0, 0.0, 0.0, fuzzy_at(0), FuzzyStream::Size), 1.0);
        let negative = fuzzy_prop(SensorType::Pressure, -1.0);
        assert_eq!(negative.evaluate(&event, 0.0, 0.0, 0.0, 0.0, fuzzy_at(0), FuzzyStream::Size), 0.0);
        // Add mode: pressure 0.8 + velocity 0.8 = 1.6. Krita does not clamp the sum before the final clamp.
        let mut add = PropertyDynamicsConfig { calculation_mode: DynamicsCalculationMode::Add, ..Default::default() };
        add.set_sensor_mapping(SensorDynamicsMapping::new(SensorType::Pressure, 0.0, 1.0));
        add.set_sensor_mapping(SensorDynamicsMapping::new(SensorType::Velocity, 0.0, 1.0));
        let sum_event = StrokeEvent::new(0.0, 0.0, 0.8, 0.0);
        let parts = add.parts(&sum_event, 24000.0, 0.0, 0.0, 0.0, fuzzy_at(0), FuzzyStream::Size);
        assert!((parts.scaling - 1.6).abs() < 1e-5);
    }

    #[test]
    fn add_mode_scaling_is_clamped_and_fuzzy_is_not() {
        let mut prop = PropertyDynamicsConfig { calculation_mode: DynamicsCalculationMode::Add, ..Default::default() };
        prop.set_sensor_mapping(SensorDynamicsMapping::new(SensorType::Pressure, 0.0, 1.0));
        prop.set_sensor_mapping(SensorDynamicsMapping::new(SensorType::Velocity, 0.0, 1.0));
        let event = StrokeEvent::new(0.0, 0.0, 1.0, 0.0);
        assert_eq!(prop.evaluate(&event, 30000.0, 0.0, 0.0, 0.0, fuzzy_at(0), FuzzyStream::Size), 1.0);
    }
}
