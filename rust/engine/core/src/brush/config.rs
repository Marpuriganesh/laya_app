/// How a stroke's dabs combine (Krita `PaintOpAction`, KisPaintingModeOptionData.cpp:15-16).
/// `Buildup` composites every dab onto the layer. `Wash` caps the whole stroke at the stroke opacity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PaintingMode {
    #[default]
    Buildup,
    Wash,
}

/// Configuration parameters defining brush tip geometry, dynamics, and blending.
#[derive(Debug, Clone, PartialEq)]
pub struct BrushConfig {
    /// Brush diameter in pixels at full pressure.
    pub diameter: f32,
    /// Distance between sequential dabs as a fraction of brush diameter (e.g. 0.15 = 15%).
    pub spacing: f32,
    /// Krita `useAutoSpacing`: `spacing` is then `autoSpacingCoeff`, and the step uses the Krita auto formula
    /// (see `PixelBrushEngine::krita_auto_step`) instead of `diameter * spacing`.
    pub auto_spacing: bool,
    /// Softness factor [0.0..1.0]. 0.0 is a crisp hard circle, 1.0 is maximum radial fade.
    pub softness: f32,
    /// Stroke color as RGBA8 [R, G, B, A].
    pub color: [u8; 4],
    /// Master opacity of the stroke [0.0..1.0].
    pub opacity: f32,
    /// Flow accumulation rate per dab [0.0..1.0].
    pub flow: f32,
    /// Whether brush diameter scales proportionally with stylus pressure.
    pub size_by_pressure: bool,
    /// Whether opacity scales proportionally with stylus pressure.
    pub opacity_by_pressure: bool,
    /// Whether the brush operates in destination-out erase mode.
    pub is_erase: bool,
    /// Whether analytical subpixel edge anti-aliasing is applied to brush tips (Krita `antialiasEdges`).
    pub antialias: bool,
    /// Edge profile of an Auto tip: Krita circle (id "default") or gauss (id "gauss").
    pub auto_mask: crate::brush::krita_mask::AutoMaskShape,
    /// Color compositing blend mode (Normal, Multiply, Screen, Overlay, etc.)
    pub blend_mode: crate::brush::ColorBlendMode,
    /// Tip shape configuration: Auto (circle/ellipse with aspect ratio/angle) or Predefined (.gbr image).
    pub tip_type: crate::brush::tip::BrushTipType,
    /// Paper texture modulation configuration (Krita KisTextureOption).
    pub texture: Option<crate::brush::texture::TextureConfig>,
    /// Whether texture strength scales proportionally with stylus pressure.
    pub texture_by_pressure: bool,
    /// Optional 256-entry lookup table mapping normalized pressure [0.0..1.0] to response curve output.
    pub pressure_lut: Option<Box<[f32; 256]>>,
    /// Dynamic moving average line art stroke smoothing configuration.
    pub moving_average: crate::stroke::MovingAverageConfig,
    /// Pulled string (leash) stroke smoothing configuration.
    pub pull_string: crate::stroke::PullStringConfig,
    /// Multi-sensor brush dynamics (pressure, tilt, velocity, jitter, distance).
    pub dynamics: crate::brush::dynamics::BrushDynamicsConfig,
    /// Buildup or Wash. Wash caps the stroke at `opacity` (see `brush::wash`).
    pub painting_mode: PaintingMode,
    /// Krita Scatter: moves each dab off the stroke path (see `brush::scatter`).
    pub scatter: crate::brush::scatter::ScatterConfig,
}

impl BrushConfig {
    /// The base settings the native app starts every session with, before any preset is loaded.
    /// The app and `brush_lab` both use this so a CLI run starts from the same engine state.
    pub fn native_app_default() -> Self {
        Self {
            diameter: 32.0,
            spacing: 0.08,
            auto_spacing: false,
            softness: 0.45,
            color: [24, 24, 27, 255],
            opacity: 1.0,
            flow: 1.0,
            size_by_pressure: true,
            opacity_by_pressure: false,
            is_erase: false,
            antialias: true,
            auto_mask: Default::default(),
            blend_mode: crate::brush::ColorBlendMode::Normal,
            tip_type: crate::brush::tip::BrushTipType::default(),
            texture: None,
            texture_by_pressure: false,
            pressure_lut: None,
            moving_average: crate::stroke::MovingAverageConfig::default(),
            pull_string: crate::stroke::PullStringConfig::default(),
            dynamics: crate::brush::dynamics::BrushDynamicsConfig::default(),
            painting_mode: PaintingMode::default(),
            scatter: crate::brush::scatter::ScatterConfig::default(),
        }
    }
}

impl Default for BrushConfig {
    fn default() -> Self {
        Self {
            diameter: 40.0,
            spacing: 0.15,
            auto_spacing: false,
            softness: 0.5,
            color: [25, 45, 120, 255],
            opacity: 1.0,
            flow: 1.0,
            size_by_pressure: true,
            opacity_by_pressure: false,
            is_erase: false,
            antialias: true,
            auto_mask: Default::default(),
            blend_mode: crate::brush::ColorBlendMode::Normal,
            tip_type: crate::brush::tip::BrushTipType::default(),
            texture: None,
            texture_by_pressure: false,
            pressure_lut: None,
            moving_average: crate::stroke::MovingAverageConfig::default(),
            pull_string: crate::stroke::PullStringConfig::default(),
            dynamics: crate::brush::dynamics::BrushDynamicsConfig::default(),
            painting_mode: PaintingMode::default(),
            scatter: crate::brush::scatter::ScatterConfig::default(),
        }
    }
}
