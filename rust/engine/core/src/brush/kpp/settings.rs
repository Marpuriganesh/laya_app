//! The part of a Krita preset that this app understands, in Krita's units.

/// The two spacing values a tip keeps. Krita steps by `fixed` when `useAutoSpacing` is off, and by `auto_coeff`
/// (times the dab size) when it is on. The one not in use is kept so the Studio can show it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpacingPair {
    /// `spacing`: fraction of the dab size.
    pub fixed: f32,
    /// `autoSpacingCoeff`: multiplier of the dab size for Krita's auto spacing.
    pub auto_coeff: f32,
}

/// Krita's own defaults for a tip that stores neither value.
impl Default for SpacingPair {
    fn default() -> Self {
        Self { fixed: 0.1, auto_coeff: 1.0 }
    }
}

/// Settings read from, and written to, a preset.
#[derive(Debug, Clone, PartialEq)]
pub struct KppSettings {
    pub name: String,
    /// Krita engine, e.g. `paintbrush` (Pixel) or `colorsmudge`.
    pub paintop_id: String,
    /// Absent for engines that have no brush tip.
    pub tip: Option<Tip>,
    pub airbrush: bool,
    /// Krita `CompositeOp` is `erase`: the stroke removes paint instead of adding it.
    pub erase: bool,
    /// Krita `Scattering/AxisX` and `Scattering/AxisY`. Krita reads both as on when they are absent.
    pub scatter_axis_x: bool,
    pub scatter_axis_y: bool,
    /// Curve options present in the file.
    pub options: Vec<(OptionKind, CurveOption)>,
    pub texture: Option<Texture>,
    /// Raw `PaintOpAction`: 1 = build-up, 2 = wash. Absent when the preset does not store it.
    pub paint_op_action: Option<i32>,
    /// Smoothing as JSON. Laya-only; Krita has no per-brush equivalent.
    pub laya_smoothing: Option<String>,
    /// Comma-separated tags. Laya-only.
    pub laya_tags: Option<String>,
    /// `KisPrecisionOption/precisionLevel`. Absent when the preset does not store it. Krita's own key; a file may
    /// carry the misspelled `KisPresisionOption/precisionLevel`, which is read when the correct key is absent.
    pub precision_level: Option<i32>,
    /// `KisPrecisionOption/AutoPrecisionEnabled`. Absent when the preset does not store it.
    pub precision_auto: Option<bool>,
}

impl KppSettings {
    pub fn option(&self, kind: OptionKind) -> Option<&CurveOption> {
        self.options.iter().find(|(candidate, _)| *candidate == kind).map(|(_, option)| option)
    }
}

/// `brush_definition`: the dab shape and spacing.
#[derive(Debug, Clone, PartialEq)]
pub struct Tip {
    pub shape: TipShape,
    /// Fraction of the dab size. With `auto_spacing` this is `autoSpacingCoeff`, which Krita multiplies by the dab size.
    pub spacing: f32,
    /// Krita `useAutoSpacing`: when true, `spacing` is the auto coefficient.
    pub auto_spacing: bool,
    /// Radians.
    pub angle: f32,
    /// Krita `density` (KisAutoBrush), 1 by default.
    pub density: f32,
    /// Krita `randomness` (KisAutoBrush), 0 by default.
    pub randomness: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TipShape {
    /// Krita `auto_brush`. `hfade`/`vfade` are 1 for a hard edge (`softness = 1 - fade`).
    /// `mask_id` is the `MaskGenerator` id (`default` = circle, `gauss`, or another Krita shape).
    /// `antialias` is `antialiasEdges`. `spikes` is the star point count (Krita `MaskGenerator spikes`, default 2).
    /// `shape_type` is the `MaskGenerator type` (`circle`, or `rect` for a square; Krita writes `rect`). The engine draws only circles.
    Auto { diameter: f32, ratio: f32, hfade: f32, vfade: f32, mask_id: String, shape_type: String, antialias: bool, spikes: f32 },
    /// A bitmap tip file. Size is `scale * tip width`. `image` holds the attributes Krita stores beside the file.
    Predefined { brush_type: String, filename: String, scale: f32, image: ImageTipAttributes },
}

/// Attributes a predefined (image) tip keeps on its `<Brush>` element besides the file and its scale. Krita's
/// `KisBrush` writes them; the engine does not apply them yet.
#[derive(Debug, Clone, PartialEq)]
pub struct ImageTipAttributes {
    /// `ColorAsMask`: the tip's colour is taken from the image's alpha.
    pub color_as_mask: bool,
    /// `brushApplication`: 0 = alpha mask, 1 = image stamp.
    pub brush_application: i32,
    /// `brightness`, in [-1, 1].
    pub brightness: f32,
    /// `contrast`, in [0, 2]. 1 leaves the image unchanged.
    pub contrast: f32,
    /// `adjustmentMidpoint`, in [0, 255].
    pub adjustment_midpoint: f32,
}

impl Default for ImageTipAttributes {
    /// Krita's defaults for an image brush that stores none of these attributes.
    fn default() -> Self {
        Self { color_as_mask: false, brush_application: 1, brightness: 0.0, contrast: 1.0, adjustment_midpoint: 127.0 }
    }
}

/// The dynamics-capable options. Each is stored under the same key pattern.
/// Sensor ids the Studio accepts. Only ids already used by this app's sensor tables (the preset mapping and the engine's
/// `engine_sensor`), so an edit can never write an id Krita would not read back.
pub const KRITA_SENSOR_IDS: [&str; 12] = [
    "pressure",
    "xtilt",
    "ytilt",
    "declination",
    "ascension",
    "speed",
    "drawingangle",
    "rotation",
    "fuzzy",
    "fuzzystroke",
    "distance",
    "fade",
];

/// True for a sensor id in `KRITA_SENSOR_IDS`.
pub fn is_known_sensor_id(id: &str) -> bool {
    KRITA_SENSOR_IDS.contains(&id)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptionKind {
    Size,
    Opacity,
    Flow,
    Rotation,
    Scatter,
    Softness,
    Spacing,
    Ratio,
    TextureStrength,
}

impl OptionKind {
    pub const ALL: [Self; 9] = [
        Self::Size,
        Self::Opacity,
        Self::Flow,
        Self::Rotation,
        Self::Scatter,
        Self::Softness,
        Self::Spacing,
        Self::Ratio,
        Self::TextureStrength,
    ];

    /// Prefix of this option's parameter names, e.g. `SizeValue`.
    /// Krita `Checkability::NotCheckable` (KisStandardOptionData.h): always on, no checkbox.
    /// Only Opacity and Flow. Every other curve option has a checkbox.
    pub fn is_checkable(self) -> bool {
        !matches!(self, Self::Opacity | Self::Flow)
    }

    /// Krita option name without the trailing slash, e.g. `Size` or `Texture/Strength`. The Studio uses it as the key.
    pub fn name(self) -> &'static str {
        self.prefix().trim_end_matches('/')
    }

    /// The option with this `name()`, or `None`.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }

    pub fn prefix(self) -> &'static str {
        match self {
            Self::Size => "Size",
            Self::Opacity => "Opacity",
            Self::Flow => "Flow",
            Self::Rotation => "Rotation",
            Self::Scatter => "Scatter",
            Self::Softness => "Softness",
            Self::Spacing => "Spacing",
            Self::Ratio => "Ratio",
            Self::TextureStrength => "Texture/Strength/",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CurveOption {
    /// Krita `Pressure<Name>`: the option's checkbox (despite the name).
    pub checked: bool,
    /// Whether sensor curves modulate the value.
    pub use_curve: bool,
    /// Base amount, e.g. opacity or flow itself.
    pub strength: f32,
    /// How sensors combine: 0 multiply, 1 add, 2 max, 3 min, 4 difference.
    pub mode: u8,
    pub sensors: Vec<Sensor>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Sensor {
    /// Krita sensor id, e.g. `pressure`, `fuzzy`, `drawingangle`.
    pub id: String,
    /// Control points in file order. Empty means linear.
    pub curve: Vec<CurvePoint>,
    /// Krita `angleOffset` on a `drawingangle` sensor, in degrees. 0 for every other sensor.
    pub angle_offset_deg: f32,
}

/// One Krita curve knot, `input,output,is_corner` in the file.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CurvePoint {
    pub input: f32,
    pub output: f32,
    /// Krita corner knot: the spline's second derivative is 0 on each side, so the slope may break here.
    pub is_corner: bool,
}

impl CurvePoint {
    /// A smooth (non-corner) knot.
    pub const fn new(input: f32, output: f32) -> Self {
        Self { input, output, is_corner: false }
    }

    /// A corner knot, as Krita writes it with `is_corner` = 1.
    pub const fn corner(input: f32, output: f32) -> Self {
        Self { input, output, is_corner: true }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Texture {
    pub enabled: bool,
    pub pattern_file: String,
    pub scale: f32,
    pub brightness: f32,
    pub contrast: f32,
    pub invert: bool,
    /// Krita `TexturingMode`.
    pub mode: u8,
    /// Krita `Texture/Pattern/OffsetX` / `OffsetY`, in pixels. Ignored when the matching random flag is set.
    pub offset_x: i32,
    pub offset_y: i32,
    pub random_offset_x: bool,
    pub random_offset_y: bool,
    /// Krita `NeutralPoint`, in [0, 1] (default 0.5).
    pub neutral_point: f32,
    /// Krita `CutoffLeft` / `CutoffRight`, raw 0..255 as Krita stores them (defaults 0 and 255).
    pub cutoff_left: f32,
    pub cutoff_right: f32,
    /// Krita `CutoffPolicy`: 0 none, 1 outside becomes transparent, 2 outside becomes opaque.
    pub cutoff_policy: u8,
    /// Krita `UseSoftTexturing`.
    pub use_soft_texturing: bool,
    /// Krita `AutoInvertOnErase`: `invert` flips when the brush erases.
    pub auto_invert_on_erase: bool,
    /// Krita `Texture/Pattern/PatternMD5` as the file stores it: base64 of the base64 of the pattern file's MD5.
    /// `None` when the file has none. Written again whenever the pattern file changes, so Krita can find the pattern.
    pub pattern_md5: Option<String>,
}
