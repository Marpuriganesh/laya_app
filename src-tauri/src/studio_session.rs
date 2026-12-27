//! Unsaved Brush Studio edits per preset id, kept in Tauri managed state. They survive switching brushes and are
//! lost only when the app exits. Each change bumps one monotonically increasing revision, so the UI can tell
//! snapshots apart.

use crate::brush_commands::KRITA_SPACING_RANGE;
use serde::{Deserialize, Deserializer, Serialize};
use sketch_core::brush::kpp::{is_known_sensor_id, CurvePoint, OptionKind, Sensor};
use sketch_core::brush::preset_files::safe_asset_name;
use std::collections::BTreeMap;
use std::sync::Mutex;

/// Krita's brush size limit (`KisSizeOption`), in pixels. Zero would make the dab vanish.
pub const SIZE_RANGE: (f32, f32) = (0.01, 1000.0);
/// Opacity, flow, curve strengths and curve points are fractions.
pub const UNIT_RANGE: (f32, f32) = (0.0, 1.0);
/// Scatter's strength clamp (Krita `KisScatterOption`, [0, 5]). Other options use `UNIT_RANGE`.
pub const SCATTER_STRENGTH_RANGE: (f32, f32) = (0.0, 5.0);
/// Krita combine modes: 0 multiply, 1 add, 2 max, 3 min, 4 difference.
pub const MAX_CURVE_MODE: u8 = 4;
/// Krita auto-brush ratio (`KisMaskGenerator`), 0.01 to 1. Zero would divide by zero in the engine.
pub const TIP_RATIO_RANGE: (f32, f32) = (0.01, 1.0);
/// Krita star point count (`MaskGenerator spikes`). The loader never reads fewer than 2.
pub const TIP_SPIKES_RANGE: (f32, f32) = (2.0, 20.0);
/// Krita tip angle in degrees. Stored as radians in the file.
pub const TIP_ANGLE_DEGREES_RANGE: (f32, f32) = (0.0, 360.0);
/// Krita texture scale slider (`kis_texture_chooser.cpp`, 0 to 2). Zero would divide by zero in the engine.
pub const TEXTURE_SCALE_RANGE: (f32, f32) = (0.01, 2.0);
/// Krita `KisBrush` brightness of a predefined tip, -1 to 1. Krita's range is assumed to match the texture slider.
pub const TIP_BRIGHTNESS_RANGE: (f32, f32) = (-1.0, 1.0);
/// Krita `KisBrush` contrast of a predefined tip, 0 to 2. Assumed to match the texture slider.
pub const TIP_CONTRAST_RANGE: (f32, f32) = (0.0, 2.0);
/// Krita `adjustmentMidpoint` of a predefined tip, raw 0..255 like the cutoffs. Assumed, not checked against Krita.
pub const TIP_MIDPOINT_RANGE: (f32, f32) = (0.0, 255.0);
/// Krita `KisPrecisionOption` level. The app assumes 1 to 5, which the sample presets stay within.
pub const PRECISION_LEVEL_RANGE: (i32, i32) = (1, 5);
/// Tip image extensions the app can pick. `gih` is listed, but the engine does not paint it yet.
pub const TIP_FILE_EXTENSIONS: &[&str] = &["gbr", "png", "gih"];
/// Pattern extensions the app can pick (`decode_pattern_file`).
pub const PATTERN_FILE_EXTENSIONS: &[&str] = &["pat", "png"];
/// Krita texture brightness slider, -1 to 1.
pub const TEXTURE_BRIGHTNESS_RANGE: (f32, f32) = (-1.0, 1.0);
/// Krita texture contrast slider, 0 to 2.
pub const TEXTURE_CONTRAST_RANGE: (f32, f32) = (0.0, 2.0);
/// Krita cutoff values are raw 0..255 (`KisTextureOptionData`).
pub const TEXTURE_CUTOFF_RANGE: (f32, f32) = (0.0, 255.0);
/// Krita `TexturingMode` values run 0 to 15 (`KisTextureOptionData::TexturingMode`).
pub const MAX_TEXTURE_MODE: u8 = 15;
/// Krita `CutoffPolicy`: 0 disabled, 1 brush, 2 pattern.
pub const MAX_CUTOFF_POLICY: u8 = 2;
/// Krita caps a texture offset at half the pattern size, which this layer does not know. 4096 px is the app's bound.
pub const TEXTURE_OFFSET_RANGE: (i32, i32) = (0, 4096);

/// A Krita curve option name on the wire, e.g. `"Rotation"` or `"Texture/Strength"`. Anything else is rejected.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KindName(pub OptionKind);

impl<'de> Deserialize<'de> for KindName {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let name = String::deserialize(deserializer)?;
        OptionKind::from_name(&name).map(KindName).ok_or_else(|| serde::de::Error::custom(format!("unknown option kind {name}")))
    }
}

/// Which scatter axis a change sets.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScatterAxisId {
    X,
    Y,
}

/// One curve knot as the UI sends it: `isCorner` is Krita's corner flag.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PointEdit {
    pub input: f32,
    pub output: f32,
    #[serde(default)]
    pub is_corner: bool,
}

/// One sensor of a curve option: its Krita id and its knots. No points means linear.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SensorEdit {
    pub id: String,
    #[serde(default)]
    pub points: Vec<PointEdit>,
}

impl SensorEdit {
    /// The file form of this sensor.
    pub fn to_sensor(&self) -> Sensor {
        Sensor {
            id: self.id.clone(),
            curve: self
                .points
                .iter()
                .map(|point| CurvePoint { input: point.input, output: point.output, is_corner: point.is_corner })
                .collect(),
            angle_offset_deg: 0.0,
        }
    }
}

/// One requested edit from the UI, e.g. `{"field":"spacing","value":0.1,"auto":false}`.
/// `optionStrength` with kind `Opacity` or `Flow` is the same edit as `opacity` or `flow`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "field", rename_all = "camelCase")]
pub enum StudioChange {
    Size { value: f32 },
    Opacity { value: f32 },
    Flow { value: f32 },
    Spacing { value: f32, auto: bool },
    ScatterAxis { axis: ScatterAxisId, value: bool },
    OptionEnabled { kind: KindName, value: bool },
    OptionStrength { kind: KindName, value: f32 },
    OptionUseCurve { kind: KindName, value: bool },
    OptionCurveMode { kind: KindName, value: u8 },
    /// Replaces the whole sensor list of the option. Unknown ids already in the file are kept.
    OptionSensors { kind: KindName, sensors: Vec<SensorEdit> },
    /// Auto tip `MaskGenerator id`: `default` (Default), `soft` (Soft) or `gauss` (Gaussian).
    TipMaskId { value: String },
    /// Auto tip `MaskGenerator type`: `circle` or `rect` (Square).
    TipShapeType { value: String },
    TipAntialias { value: bool },
    TipRatio { value: f32 },
    TipFadeHorizontal { value: f32 },
    TipFadeVertical { value: f32 },
    /// Degrees, as Krita's angle box shows them. Stored as radians.
    TipAngle { value: f32 },
    TipSpikes { value: f32 },
    TipDensity { value: f32 },
    TipRandomness { value: f32 },
    /// Predefined tip `ColorAsMask`.
    TipColorAsMask { value: bool },
    /// Predefined tip `brushApplication`: 0 alpha mask, 1 image stamp.
    TipBrushApplication { value: i32 },
    TipBrightness { value: f32 },
    TipContrast { value: f32 },
    TipAdjustmentMidpoint { value: f32 },
    PrecisionLevel { value: i32 },
    PrecisionAuto { value: bool },
    /// Switches the tip to an auto (generated) tip. Its diameter is the size the tip had.
    TipAuto,
    /// Switches the tip to a predefined image from the brushes folder. `file_name` is a plain name in that folder.
    TipFile {
        #[serde(rename = "fileName")]
        file_name: String,
    },
    /// Sets the texture pattern to a file from the patterns folder. `file_name` is a plain name in that folder.
    TexturePattern {
        #[serde(rename = "fileName")]
        file_name: String,
    },
    TextureEnabled { value: bool },
    TextureMode { value: u8 },
    TextureScale { value: f32 },
    TextureBrightness { value: f32 },
    TextureContrast { value: f32 },
    TextureNeutralPoint { value: f32 },
    TextureInvert { value: bool },
    TextureAutoInvertOnErase { value: bool },
    TextureSoftTexturing { value: bool },
    TextureCutoffLeft { value: f32 },
    TextureCutoffRight { value: f32 },
    TextureCutoffPolicy { value: u8 },
    TextureOffsetX { value: i32 },
    TextureOffsetY { value: i32 },
    TextureRandomOffsetX { value: bool },
    TextureRandomOffsetY { value: bool },
}

/// Spacing edit: `value` is the fixed spacing, or the auto coefficient when `auto` is on (Krita `useAutoSpacing`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpacingEdit {
    pub value: f32,
    pub auto: bool,
}

/// Unsaved values of one curve option. `None` means the file's value is kept.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OptionEdit {
    pub enabled: Option<bool>,
    pub strength: Option<f32>,
    pub use_curve: Option<bool>,
    pub curve_mode: Option<u8>,
    pub sensors: Option<Vec<SensorEdit>>,
}

impl OptionEdit {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// The tip type and image an edit switches to. The file's tip is replaced when this is set.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum TipKindEdit {
    Auto,
    Predefined { file_name: String },
}

/// Unsaved values of the preset's tip (`brush_definition`). `None` means the file's value is kept. Size and spacing
/// are not here: they are `PresetEdits::size` and `spacing`. `angle` is in radians, as the file stores it.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TipEdit {
    pub kind: Option<TipKindEdit>,
    pub mask_id: Option<String>,
    pub shape_type: Option<String>,
    pub antialias: Option<bool>,
    pub ratio: Option<f32>,
    pub fade_horizontal: Option<f32>,
    pub fade_vertical: Option<f32>,
    pub angle: Option<f32>,
    pub spikes: Option<f32>,
    pub density: Option<f32>,
    pub randomness: Option<f32>,
    pub color_as_mask: Option<bool>,
    pub brush_application: Option<i32>,
    pub brightness: Option<f32>,
    pub contrast: Option<f32>,
    pub adjustment_midpoint: Option<f32>,
}

impl TipEdit {
    /// True when no tip field is unsaved.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// Unsaved values of the preset's texture (`Texture/Pattern/*`). `None` means the file's value is kept.
/// The pattern file itself is not editable here. Its strength is the `Texture/Strength` option.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TextureEdit {
    /// The pattern file name, and its MD5 text (`PatternMD5`), which the Studio computes when the file is picked.
    pub pattern_file: Option<String>,
    pub pattern_md5: Option<String>,
    pub enabled: Option<bool>,
    pub mode: Option<u8>,
    pub scale: Option<f32>,
    pub brightness: Option<f32>,
    pub contrast: Option<f32>,
    pub neutral_point: Option<f32>,
    pub invert: Option<bool>,
    pub auto_invert_on_erase: Option<bool>,
    pub soft_texturing: Option<bool>,
    pub cutoff_left: Option<f32>,
    pub cutoff_right: Option<f32>,
    pub cutoff_policy: Option<u8>,
    pub offset_x: Option<i32>,
    pub offset_y: Option<i32>,
    pub random_offset_x: Option<bool>,
    pub random_offset_y: Option<bool>,
}

impl TextureEdit {
    /// True when no texture field is unsaved.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// Unsaved values of one preset. `None` means the file's value is kept.
/// Opacity and flow strength live in `opacity` and `flow`. `options` holds every other option, keyed by its name.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PresetEdits {
    pub size: Option<f32>,
    pub opacity: Option<f32>,
    pub flow: Option<f32>,
    pub spacing: Option<SpacingEdit>,
    pub scatter_axis_x: Option<bool>,
    pub scatter_axis_y: Option<bool>,
    pub options: BTreeMap<&'static str, OptionEdit>,
    pub tip: TipEdit,
    pub texture: TextureEdit,
    pub precision_level: Option<i32>,
    pub precision_auto: Option<bool>,
}

impl PresetEdits {
    /// True when nothing is unsaved for this preset.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Stores one already sanitized change in its field.
    pub fn record(&mut self, change: StudioChange) {
        match change {
            StudioChange::Size { value } => self.size = Some(value),
            StudioChange::Opacity { value } => self.opacity = Some(value),
            StudioChange::Flow { value } => self.flow = Some(value),
            StudioChange::Spacing { value, auto } => self.spacing = Some(SpacingEdit { value, auto }),
            StudioChange::ScatterAxis { axis: ScatterAxisId::X, value } => self.scatter_axis_x = Some(value),
            StudioChange::ScatterAxis { axis: ScatterAxisId::Y, value } => self.scatter_axis_y = Some(value),
            StudioChange::OptionStrength { kind: KindName(OptionKind::Opacity), value } => self.opacity = Some(value),
            StudioChange::OptionStrength { kind: KindName(OptionKind::Flow), value } => self.flow = Some(value),
            StudioChange::OptionEnabled { kind, value } => self.option_mut(kind.0).enabled = Some(value),
            StudioChange::OptionStrength { kind, value } => self.option_mut(kind.0).strength = Some(value),
            StudioChange::OptionUseCurve { kind, value } => self.option_mut(kind.0).use_curve = Some(value),
            StudioChange::OptionCurveMode { kind, value } => self.option_mut(kind.0).curve_mode = Some(value),
            StudioChange::OptionSensors { kind, sensors } => self.option_mut(kind.0).sensors = Some(sensors),
            StudioChange::TipMaskId { value } => self.tip.mask_id = Some(value),
            StudioChange::TipShapeType { value } => self.tip.shape_type = Some(value),
            StudioChange::TipAntialias { value } => self.tip.antialias = Some(value),
            StudioChange::TipRatio { value } => self.tip.ratio = Some(value),
            StudioChange::TipFadeHorizontal { value } => self.tip.fade_horizontal = Some(value),
            StudioChange::TipFadeVertical { value } => self.tip.fade_vertical = Some(value),
            StudioChange::TipAngle { value } => self.tip.angle = Some(value.to_radians()),
            StudioChange::TipSpikes { value } => self.tip.spikes = Some(value),
            StudioChange::TipDensity { value } => self.tip.density = Some(value),
            StudioChange::TipRandomness { value } => self.tip.randomness = Some(value),
            StudioChange::TipColorAsMask { value } => self.tip.color_as_mask = Some(value),
            StudioChange::TipBrushApplication { value } => self.tip.brush_application = Some(value),
            StudioChange::TipBrightness { value } => self.tip.brightness = Some(value),
            StudioChange::TipContrast { value } => self.tip.contrast = Some(value),
            StudioChange::TipAdjustmentMidpoint { value } => self.tip.adjustment_midpoint = Some(value),
            StudioChange::PrecisionLevel { value } => self.precision_level = Some(value),
            StudioChange::PrecisionAuto { value } => self.precision_auto = Some(value),
            StudioChange::TipAuto => self.tip.kind = Some(TipKindEdit::Auto),
            StudioChange::TipFile { file_name } => self.tip.kind = Some(TipKindEdit::Predefined { file_name }),
            StudioChange::TexturePattern { file_name } => self.texture.pattern_file = Some(file_name),
            StudioChange::TextureEnabled { value } => self.texture.enabled = Some(value),
            StudioChange::TextureMode { value } => self.texture.mode = Some(value),
            StudioChange::TextureScale { value } => self.texture.scale = Some(value),
            StudioChange::TextureBrightness { value } => self.texture.brightness = Some(value),
            StudioChange::TextureContrast { value } => self.texture.contrast = Some(value),
            StudioChange::TextureNeutralPoint { value } => self.texture.neutral_point = Some(value),
            StudioChange::TextureInvert { value } => self.texture.invert = Some(value),
            StudioChange::TextureAutoInvertOnErase { value } => self.texture.auto_invert_on_erase = Some(value),
            StudioChange::TextureSoftTexturing { value } => self.texture.soft_texturing = Some(value),
            StudioChange::TextureCutoffLeft { value } => self.texture.cutoff_left = Some(value),
            StudioChange::TextureCutoffRight { value } => self.texture.cutoff_right = Some(value),
            StudioChange::TextureCutoffPolicy { value } => self.texture.cutoff_policy = Some(value),
            StudioChange::TextureOffsetX { value } => self.texture.offset_x = Some(value),
            StudioChange::TextureOffsetY { value } => self.texture.offset_y = Some(value),
            StudioChange::TextureRandomOffsetX { value } => self.texture.random_offset_x = Some(value),
            StudioChange::TextureRandomOffsetY { value } => self.texture.random_offset_y = Some(value),
        }
    }

    fn option_mut(&mut self, kind: OptionKind) -> &mut OptionEdit {
        self.options.entry(kind.name()).or_default()
    }

    /// Removes the option entries that hold no value, so an empty entry never counts as an edit.
    pub fn drop_empty_options(&mut self) {
        self.options.retain(|_, edit| !edit.is_empty());
    }
}

/// Unsaved edits per preset id, and the revision counter.
#[derive(Debug, Default)]
pub struct StudioSession {
    revision: u64,
    edits: BTreeMap<String, PresetEdits>,
}

/// Tauri managed state for the Studio. Same pattern as `BrushEngineState`.
#[derive(Default)]
pub struct StudioState {
    pub inner: Mutex<StudioSession>,
}

impl StudioSession {
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Unsaved edits of `preset_id`, or none.
    pub fn edits_of(&self, preset_id: &str) -> PresetEdits {
        self.edits.get(preset_id).cloned().unwrap_or_default()
    }

    /// Replaces the unsaved edits of `preset_id`. Empty edits remove the entry. Returns the new revision.
    pub fn store(&mut self, preset_id: &str, edits: PresetEdits) -> u64 {
        if edits.is_empty() {
            self.edits.remove(preset_id);
        } else {
            self.edits.insert(preset_id.to_string(), edits);
        }
        self.bump()
    }

    /// Drops the unsaved edits of `preset_id`. Returns the new revision.
    pub fn clear(&mut self, preset_id: &str) -> u64 {
        self.store(preset_id, PresetEdits::default())
    }

    /// Increments the revision: each change gets a larger number than the one before.
    fn bump(&mut self) -> u64 {
        self.revision += 1;
        self.revision
    }
}

/// Rejects NaN and infinite values, then clamps the number into the range.
/// Zero and negative values clamp to the range minimum, so they never reach the file.
pub fn sanitize_change(change: StudioChange) -> Result<StudioChange, String> {
    Ok(match change {
        StudioChange::Size { value } => StudioChange::Size { value: clamp_finite(value, SIZE_RANGE)? },
        StudioChange::Opacity { value } => StudioChange::Opacity { value: clamp_finite(value, UNIT_RANGE)? },
        StudioChange::Flow { value } => StudioChange::Flow { value: clamp_finite(value, UNIT_RANGE)? },
        StudioChange::Spacing { value, auto } => {
            StudioChange::Spacing { value: clamp_finite(value, KRITA_SPACING_RANGE)?, auto }
        }
        StudioChange::ScatterAxis { axis, value } => StudioChange::ScatterAxis { axis, value },
        StudioChange::OptionEnabled { kind, value } => {
            if !kind.0.is_checkable() {
                return Err(format!("{} has no checkbox", kind.0.name()));
            }
            StudioChange::OptionEnabled { kind, value }
        }
        StudioChange::OptionStrength { kind, value } => {
            StudioChange::OptionStrength { kind, value: clamp_finite(value, strength_range(kind.0))? }
        }
        StudioChange::OptionUseCurve { kind, value } => StudioChange::OptionUseCurve { kind, value },
        StudioChange::OptionCurveMode { kind, value } => {
            if value > MAX_CURVE_MODE {
                return Err(format!("curve mode {value} is not one of 0 to {MAX_CURVE_MODE}"));
            }
            StudioChange::OptionCurveMode { kind, value }
        }
        StudioChange::OptionSensors { kind, sensors } => {
            StudioChange::OptionSensors { kind, sensors: sanitize_sensors(sensors)? }
        }
        StudioChange::TipMaskId { value } => {
            if !matches!(value.as_str(), "default" | "soft" | "gauss") {
                return Err(format!("mask id {value} is not Default, Soft or Gaussian"));
            }
            StudioChange::TipMaskId { value }
        }
        StudioChange::TipShapeType { value } => {
            if !matches!(value.as_str(), "circle" | "rect") {
                return Err(format!("shape {value} is not Circle or Square"));
            }
            StudioChange::TipShapeType { value }
        }
        StudioChange::TipRatio { value } => StudioChange::TipRatio { value: clamp_finite(value, TIP_RATIO_RANGE)? },
        StudioChange::TipFadeHorizontal { value } => StudioChange::TipFadeHorizontal { value: clamp_finite(value, UNIT_RANGE)? },
        StudioChange::TipFadeVertical { value } => StudioChange::TipFadeVertical { value: clamp_finite(value, UNIT_RANGE)? },
        StudioChange::TipAngle { value } => StudioChange::TipAngle { value: clamp_finite(value, TIP_ANGLE_DEGREES_RANGE)? },
        StudioChange::TipSpikes { value } => StudioChange::TipSpikes { value: clamp_finite(value, TIP_SPIKES_RANGE)? },
        StudioChange::TipDensity { value } => StudioChange::TipDensity { value: clamp_finite(value, UNIT_RANGE)? },
        StudioChange::TipRandomness { value } => StudioChange::TipRandomness { value: clamp_finite(value, UNIT_RANGE)? },
        StudioChange::TipBrushApplication { value } => {
            if !matches!(value, 0 | 1) {
                return Err(format!("brush application {value} is not 0 (alpha mask) or 1 (image stamp)"));
            }
            StudioChange::TipBrushApplication { value }
        }
        StudioChange::TipBrightness { value } => StudioChange::TipBrightness { value: clamp_finite(value, TIP_BRIGHTNESS_RANGE)? },
        StudioChange::TipContrast { value } => StudioChange::TipContrast { value: clamp_finite(value, TIP_CONTRAST_RANGE)? },
        StudioChange::TipAdjustmentMidpoint { value } => {
            StudioChange::TipAdjustmentMidpoint { value: clamp_finite(value, TIP_MIDPOINT_RANGE)? }
        }
        StudioChange::PrecisionLevel { value } => StudioChange::PrecisionLevel { value: value.clamp(PRECISION_LEVEL_RANGE.0, PRECISION_LEVEL_RANGE.1) },
        StudioChange::TipAuto => StudioChange::TipAuto,
        StudioChange::TipFile { file_name } => {
            check_asset_name(&file_name, TIP_FILE_EXTENSIONS)?;
            StudioChange::TipFile { file_name }
        }
        StudioChange::TexturePattern { file_name } => {
            check_asset_name(&file_name, PATTERN_FILE_EXTENSIONS)?;
            StudioChange::TexturePattern { file_name }
        }
        StudioChange::TextureMode { value } => {
            if value > MAX_TEXTURE_MODE {
                return Err(format!("texture mode {value} is not one of 0 to {MAX_TEXTURE_MODE}"));
            }
            StudioChange::TextureMode { value }
        }
        StudioChange::TextureCutoffPolicy { value } => {
            if value > MAX_CUTOFF_POLICY {
                return Err(format!("cutoff policy {value} is not one of 0 to {MAX_CUTOFF_POLICY}"));
            }
            StudioChange::TextureCutoffPolicy { value }
        }
        StudioChange::TextureScale { value } => StudioChange::TextureScale { value: clamp_finite(value, TEXTURE_SCALE_RANGE)? },
        StudioChange::TextureBrightness { value } => {
            StudioChange::TextureBrightness { value: clamp_finite(value, TEXTURE_BRIGHTNESS_RANGE)? }
        }
        StudioChange::TextureContrast { value } => StudioChange::TextureContrast { value: clamp_finite(value, TEXTURE_CONTRAST_RANGE)? },
        StudioChange::TextureNeutralPoint { value } => StudioChange::TextureNeutralPoint { value: clamp_finite(value, UNIT_RANGE)? },
        StudioChange::TextureCutoffLeft { value } => StudioChange::TextureCutoffLeft { value: clamp_finite(value, TEXTURE_CUTOFF_RANGE)? },
        StudioChange::TextureCutoffRight { value } => StudioChange::TextureCutoffRight { value: clamp_finite(value, TEXTURE_CUTOFF_RANGE)? },
        StudioChange::TextureOffsetX { value } => StudioChange::TextureOffsetX { value: value.clamp(TEXTURE_OFFSET_RANGE.0, TEXTURE_OFFSET_RANGE.1) },
        StudioChange::TextureOffsetY { value } => StudioChange::TextureOffsetY { value: value.clamp(TEXTURE_OFFSET_RANGE.0, TEXTURE_OFFSET_RANGE.1) },
        // Flags need no clamp: any boolean is a valid value.
        flag @ (StudioChange::TipAntialias { .. }
        | StudioChange::TipColorAsMask { .. }
        | StudioChange::PrecisionAuto { .. }
        | StudioChange::TextureEnabled { .. }
        | StudioChange::TextureInvert { .. }
        | StudioChange::TextureAutoInvertOnErase { .. }
        | StudioChange::TextureSoftTexturing { .. }
        | StudioChange::TextureRandomOffsetX { .. }
        | StudioChange::TextureRandomOffsetY { .. }) => flag,
    })
}

/// A file name picked from an asset folder. It must be one plain name (no folder parts, no `..`) with an allowed extension.
/// Anything else is refused before the folder is read, so a name can never reach outside the folder.
pub fn check_asset_name(file_name: &str, extensions: &[&str]) -> Result<(), String> {
    let plain = safe_asset_name(file_name).is_some_and(|name| name == file_name);
    if !plain {
        return Err(format!("{file_name:?} is not a plain file name in its folder"));
    }
    let extension = file_name.rsplit_once('.').map(|(_, ext)| ext.to_ascii_lowercase());
    if extension.is_some_and(|ext| extensions.contains(&ext.as_str())) {
        Ok(())
    } else {
        Err(format!("{file_name} is not one of the supported types: {}", extensions.join(", ")))
    }
}

/// The strength range of a curve option: Scatter has its own, the rest use the unit range.
fn strength_range(kind: OptionKind) -> (f32, f32) {
    match kind {
        OptionKind::Scatter => SCATTER_STRENGTH_RANGE,
        _ => UNIT_RANGE,
    }
}

/// Checks each sensor id is known and unique, and each knot is finite and within the unit square.
fn sanitize_sensors(sensors: Vec<SensorEdit>) -> Result<Vec<SensorEdit>, String> {
    let mut seen: Vec<&str> = Vec::new();
    for sensor in &sensors {
        if !is_known_sensor_id(&sensor.id) {
            return Err(format!("unknown sensor id {}", sensor.id));
        }
        if seen.contains(&sensor.id.as_str()) {
            return Err(format!("sensor {} is listed twice", sensor.id));
        }
        seen.push(&sensor.id);
    }
    sensors
        .into_iter()
        .map(|sensor| {
            let points = sensor
                .points
                .into_iter()
                .map(|point| {
                    Ok(PointEdit {
                        input: clamp_finite(point.input, UNIT_RANGE)?,
                        output: clamp_finite(point.output, UNIT_RANGE)?,
                        is_corner: point.is_corner,
                    })
                })
                .collect::<Result<Vec<_>, String>>()?;
            Ok(SensorEdit { id: sensor.id, points })
        })
        .collect()
}

fn clamp_finite(value: f32, range: (f32, f32)) -> Result<f32, String> {
    if !value.is_finite() {
        return Err(format!("{value} is not a finite number"));
    }
    Ok(value.clamp(range.0, range.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asset_names_must_be_one_plain_name_with_an_allowed_extension() {
        for bad in ["../secret.png", "..\\secret.png", "sub/tip.png", "sub\\tip.png", "/etc/passwd.png", "..", "", "tip.exe", "tip"] {
            assert!(check_asset_name(bad, TIP_FILE_EXTENSIONS).is_err(), "{bad:?} must be refused");
        }
        assert!(check_asset_name("Sand_fine.PNG", PATTERN_FILE_EXTENSIONS).is_ok());
        assert!(check_asset_name("tip.gih", TIP_FILE_EXTENSIONS).is_ok(), "gih is listed; it is only not painted");
        assert!(check_asset_name("pattern.gbr", PATTERN_FILE_EXTENSIONS).is_err(), "a tip type is not a pattern");
    }

    #[test]
    fn traversal_names_are_refused_by_sanitize_before_any_folder_read() {
        let refused = sanitize_change(StudioChange::TexturePattern { file_name: "../../etc/x.png".into() });
        assert!(refused.is_err());
        let refused = sanitize_change(StudioChange::TipFile { file_name: "..\\x.gbr".into() });
        assert!(refused.is_err());
        assert!(sanitize_change(StudioChange::TipFile { file_name: "good.gbr".into() }).is_ok());
    }

    #[test]
    fn tip_and_pattern_changes_have_their_own_json_fields() {
        let tip: StudioChange = serde_json::from_str(r#"{"field":"tipFile","fileName":"brush.gbr"}"#).unwrap();
        assert_eq!(tip, StudioChange::TipFile { file_name: "brush.gbr".into() });
        let pattern: StudioChange = serde_json::from_str(r#"{"field":"texturePattern","fileName":"Sand_fine.png"}"#).unwrap();
        assert_eq!(pattern, StudioChange::TexturePattern { file_name: "Sand_fine.png".into() });
        assert_eq!(serde_json::from_str::<StudioChange>(r#"{"field":"tipAuto"}"#).unwrap(), StudioChange::TipAuto);
    }

    fn size(value: f32) -> Result<f32, String> {
        match sanitize_change(StudioChange::Size { value })? {
            StudioChange::Size { value } => Ok(value),
            _ => unreachable!(),
        }
    }

    fn kind(name: &str) -> KindName {
        KindName(OptionKind::from_name(name).unwrap())
    }

    fn sensor(id: &str, points: Vec<PointEdit>) -> SensorEdit {
        SensorEdit { id: id.to_string(), points }
    }

    fn point(input: f32, output: f32, is_corner: bool) -> PointEdit {
        PointEdit { input, output, is_corner }
    }

    #[test]
    fn size_zero_and_negative_clamp_to_the_minimum() {
        assert_eq!(size(0.0).unwrap(), SIZE_RANGE.0);
        assert_eq!(size(-5.0).unwrap(), SIZE_RANGE.0);
    }

    #[test]
    fn size_above_krita_limit_clamps_and_in_range_is_kept() {
        assert_eq!(size(5000.0).unwrap(), SIZE_RANGE.1);
        assert_eq!(size(12.5).unwrap(), 12.5);
    }

    #[test]
    fn opacity_and_flow_clamp_to_unit_range() {
        let opacity = sanitize_change(StudioChange::Opacity { value: 1.7 }).unwrap();
        let flow = sanitize_change(StudioChange::Flow { value: -0.2 }).unwrap();
        assert_eq!(opacity, StudioChange::Opacity { value: 1.0 });
        assert_eq!(flow, StudioChange::Flow { value: 0.0 });
    }

    #[test]
    fn spacing_clamps_to_krita_range_and_keeps_the_auto_flag() {
        let zero = sanitize_change(StudioChange::Spacing { value: 0.0, auto: true }).unwrap();
        let big = sanitize_change(StudioChange::Spacing { value: 42.0, auto: false }).unwrap();
        assert_eq!(zero, StudioChange::Spacing { value: KRITA_SPACING_RANGE.0, auto: true });
        assert_eq!(big, StudioChange::Spacing { value: KRITA_SPACING_RANGE.1, auto: false });
    }

    #[test]
    fn non_finite_values_are_rejected_for_every_number() {
        for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert!(sanitize_change(StudioChange::Size { value }).is_err());
            assert!(sanitize_change(StudioChange::Opacity { value }).is_err());
            assert!(sanitize_change(StudioChange::Flow { value }).is_err());
            assert!(sanitize_change(StudioChange::Spacing { value, auto: false }).is_err());
            assert!(sanitize_change(StudioChange::OptionStrength { kind: kind("Rotation"), value }).is_err());
            let point = PointEdit { input: value, output: 0.5, is_corner: false };
            assert!(sanitize_change(StudioChange::OptionSensors { kind: kind("Size"), sensors: vec![sensor("pressure", vec![point])] }).is_err());
        }
    }

    #[test]
    fn option_strength_clamps_per_option_range() {
        let rotation = sanitize_change(StudioChange::OptionStrength { kind: kind("Rotation"), value: 3.0 }).unwrap();
        let scatter = sanitize_change(StudioChange::OptionStrength { kind: kind("Scatter"), value: 9.0 }).unwrap();
        let negative = sanitize_change(StudioChange::OptionStrength { kind: kind("Softness"), value: -1.0 }).unwrap();
        assert_eq!(rotation, StudioChange::OptionStrength { kind: kind("Rotation"), value: 1.0 });
        assert_eq!(scatter, StudioChange::OptionStrength { kind: kind("Scatter"), value: SCATTER_STRENGTH_RANGE.1 });
        assert_eq!(negative, StudioChange::OptionStrength { kind: kind("Softness"), value: 0.0 });
    }

    #[test]
    fn enabled_is_refused_for_the_options_without_a_checkbox() {
        assert!(sanitize_change(StudioChange::OptionEnabled { kind: kind("Opacity"), value: false }).is_err());
        assert!(sanitize_change(StudioChange::OptionEnabled { kind: kind("Flow"), value: true }).is_err());
        assert!(sanitize_change(StudioChange::OptionEnabled { kind: kind("Scatter"), value: true }).is_ok());
    }

    #[test]
    fn curve_mode_above_difference_is_rejected() {
        assert!(sanitize_change(StudioChange::OptionCurveMode { kind: kind("Size"), value: 4 }).is_ok());
        assert!(sanitize_change(StudioChange::OptionCurveMode { kind: kind("Size"), value: 5 }).is_err());
    }

    #[test]
    fn sensor_ids_must_be_known_and_unique() {
        let unknown = StudioChange::OptionSensors { kind: kind("Size"), sensors: vec![sensor("hovering", vec![])] };
        let twice = StudioChange::OptionSensors { kind: kind("Size"), sensors: vec![sensor("pressure", vec![]), sensor("pressure", vec![])] };
        assert!(sanitize_change(unknown).is_err());
        assert!(sanitize_change(twice).is_err());
    }

    #[test]
    fn sensor_points_clamp_into_the_unit_square() {
        let change = StudioChange::OptionSensors {
            kind: kind("Size"),
            sensors: vec![sensor("pressure", vec![point(-0.5, 1.5, true)])],
        };
        let StudioChange::OptionSensors { sensors, .. } = sanitize_change(change).unwrap() else { unreachable!() };
        assert_eq!(sensors[0].points, vec![point(0.0, 1.0, true)]);
    }

    #[test]
    fn change_json_uses_field_tag_and_krita_names() {
        let spacing: StudioChange = serde_json::from_str(r#"{"field":"spacing","value":0.2,"auto":true}"#).unwrap();
        assert_eq!(spacing, StudioChange::Spacing { value: 0.2, auto: true });
        let strength: StudioChange = serde_json::from_str(r#"{"field":"optionStrength","kind":"Texture/Strength","value":0.5}"#).unwrap();
        assert_eq!(strength, StudioChange::OptionStrength { kind: kind("Texture/Strength"), value: 0.5 });
        let sensors: StudioChange = serde_json::from_str(
            r#"{"field":"optionSensors","kind":"Rotation","sensors":[{"id":"pressure","points":[{"input":0,"output":1,"isCorner":true}]}]}"#,
        )
        .unwrap();
        let StudioChange::OptionSensors { sensors, .. } = sensors else { unreachable!() };
        assert_eq!(sensors[0].points, vec![point(0.0, 1.0, true)]);
        let axis: StudioChange = serde_json::from_str(r#"{"field":"scatterAxis","axis":"y","value":false}"#).unwrap();
        assert_eq!(axis, StudioChange::ScatterAxis { axis: ScatterAxisId::Y, value: false });
        assert!(serde_json::from_str::<StudioChange>(r#"{"field":"hardness","value":1}"#).is_err());
        assert!(serde_json::from_str::<StudioChange>(r#"{"field":"optionEnabled","kind":"Bogus","value":true}"#).is_err());
    }

    #[test]
    fn every_store_bumps_the_revision_and_never_goes_back() {
        let mut session = StudioSession::default();
        let mut edits = PresetEdits::default();
        edits.record(StudioChange::Opacity { value: 0.5 });
        let first = session.store("a.kpp", edits);
        let second = session.clear("a.kpp");
        let third = session.store("b.kpp", PresetEdits { flow: Some(0.3), ..PresetEdits::default() });
        assert_eq!((first, second, third), (1, 2, 3));
        assert_eq!(session.revision(), 3);
    }

    #[test]
    fn edits_are_per_preset_and_clear_drops_only_that_preset() {
        let mut session = StudioSession::default();
        session.store("a.kpp", PresetEdits { size: Some(20.0), ..PresetEdits::default() });
        session.store("b.kpp", PresetEdits { opacity: Some(0.4), ..PresetEdits::default() });
        session.clear("a.kpp");
        assert!(session.edits_of("a.kpp").is_empty());
        assert_eq!(session.edits_of("b.kpp").opacity, Some(0.4));
    }

    #[test]
    fn unknown_preset_has_no_edits() {
        assert!(StudioSession::default().edits_of("missing.kpp").is_empty());
    }

    #[test]
    fn later_change_to_same_field_replaces_the_value() {
        let mut edits = PresetEdits::default();
        edits.record(StudioChange::Spacing { value: 0.1, auto: false });
        edits.record(StudioChange::Spacing { value: 0.7, auto: true });
        assert_eq!(edits.spacing, Some(SpacingEdit { value: 0.7, auto: true }));
    }

    #[test]
    fn opacity_and_flow_strength_route_to_their_quick_fields() {
        let mut edits = PresetEdits::default();
        edits.record(StudioChange::OptionStrength { kind: kind("Opacity"), value: 0.3 });
        edits.record(StudioChange::OptionStrength { kind: kind("Flow"), value: 0.6 });
        assert_eq!((edits.opacity, edits.flow), (Some(0.3), Some(0.6)));
        assert!(edits.options.is_empty());
    }

    fn texture_value(change: StudioChange) -> Result<StudioChange, String> {
        sanitize_change(change)
    }

    #[test]
    fn texture_numbers_clamp_into_krita_ranges_and_reject_non_finite() {
        assert_eq!(texture_value(StudioChange::TextureScale { value: 0.0 }).unwrap(), StudioChange::TextureScale { value: TEXTURE_SCALE_RANGE.0 });
        assert_eq!(texture_value(StudioChange::TextureScale { value: 9.0 }).unwrap(), StudioChange::TextureScale { value: 2.0 });
        assert_eq!(texture_value(StudioChange::TextureBrightness { value: -3.0 }).unwrap(), StudioChange::TextureBrightness { value: -1.0 });
        assert_eq!(texture_value(StudioChange::TextureContrast { value: -1.0 }).unwrap(), StudioChange::TextureContrast { value: 0.0 });
        assert_eq!(texture_value(StudioChange::TextureNeutralPoint { value: 1.5 }).unwrap(), StudioChange::TextureNeutralPoint { value: 1.0 });
        assert_eq!(texture_value(StudioChange::TextureCutoffLeft { value: 300.0 }).unwrap(), StudioChange::TextureCutoffLeft { value: 255.0 });
        assert_eq!(texture_value(StudioChange::TextureCutoffRight { value: -4.0 }).unwrap(), StudioChange::TextureCutoffRight { value: 0.0 });
        for value in [f32::NAN, f32::INFINITY] {
            assert!(texture_value(StudioChange::TextureScale { value }).is_err());
            assert!(texture_value(StudioChange::TextureBrightness { value }).is_err());
            assert!(texture_value(StudioChange::TextureCutoffRight { value }).is_err());
        }
    }

    #[test]
    fn texture_offsets_clamp_to_the_app_bound_and_never_go_negative() {
        assert_eq!(texture_value(StudioChange::TextureOffsetX { value: -8 }).unwrap(), StudioChange::TextureOffsetX { value: 0 });
        assert_eq!(texture_value(StudioChange::TextureOffsetY { value: 9999 }).unwrap(), StudioChange::TextureOffsetY { value: TEXTURE_OFFSET_RANGE.1 });
        assert_eq!(texture_value(StudioChange::TextureOffsetY { value: 95 }).unwrap(), StudioChange::TextureOffsetY { value: 95 });
    }

    #[test]
    fn texture_mode_and_cutoff_policy_reject_values_krita_does_not_have() {
        assert!(texture_value(StudioChange::TextureMode { value: 15 }).is_ok());
        assert!(texture_value(StudioChange::TextureMode { value: 16 }).is_err());
        assert!(texture_value(StudioChange::TextureCutoffPolicy { value: 2 }).is_ok());
        assert!(texture_value(StudioChange::TextureCutoffPolicy { value: 3 }).is_err());
    }

    #[test]
    fn texture_changes_land_in_their_own_field_and_later_ones_replace_it() {
        let mut edits = PresetEdits::default();
        edits.record(StudioChange::TextureMode { value: 1 });
        edits.record(StudioChange::TextureMode { value: 4 });
        edits.record(StudioChange::TextureRandomOffsetY { value: true });
        edits.record(StudioChange::TextureSoftTexturing { value: true });
        assert_eq!(edits.texture.mode, Some(4));
        assert_eq!((edits.texture.random_offset_y, edits.texture.soft_texturing), (Some(true), Some(true)));
        assert!(edits.options.is_empty(), "texture edits are not curve options");
        assert!(!edits.is_empty());
    }

    #[test]
    fn texture_change_json_uses_field_names() {
        let mode: StudioChange = serde_json::from_str(r#"{"field":"textureMode","value":5}"#).unwrap();
        assert_eq!(mode, StudioChange::TextureMode { value: 5 });
        let offset: StudioChange = serde_json::from_str(r#"{"field":"textureOffsetX","value":12}"#).unwrap();
        assert_eq!(offset, StudioChange::TextureOffsetX { value: 12 });
        let invert: StudioChange = serde_json::from_str(r#"{"field":"textureInvert","value":true}"#).unwrap();
        assert_eq!(invert, StudioChange::TextureInvert { value: true });
    }

    #[test]
    fn option_entries_hold_only_their_own_fields_and_empty_ones_are_dropped() {
        let mut edits = PresetEdits::default();
        edits.record(StudioChange::OptionUseCurve { kind: kind("Size"), value: true });
        edits.record(StudioChange::OptionCurveMode { kind: kind("Size"), value: 2 });
        assert_eq!(edits.options["Size"], OptionEdit { use_curve: Some(true), curve_mode: Some(2), ..OptionEdit::default() });
        edits.options.insert("Flow", OptionEdit::default());
        edits.drop_empty_options();
        assert_eq!(edits.options.len(), 1);
    }

    #[test]
    fn tip_numbers_clamp_into_their_ranges_and_reject_non_finite() {
        let ratio = sanitize_change(StudioChange::TipRatio { value: 0.0 }).unwrap();
        assert_eq!(ratio, StudioChange::TipRatio { value: TIP_RATIO_RANGE.0 });
        let fade = sanitize_change(StudioChange::TipFadeVertical { value: 3.0 }).unwrap();
        assert_eq!(fade, StudioChange::TipFadeVertical { value: 1.0 });
        let spikes = sanitize_change(StudioChange::TipSpikes { value: 99.0 }).unwrap();
        assert_eq!(spikes, StudioChange::TipSpikes { value: TIP_SPIKES_RANGE.1 });
        let angle = sanitize_change(StudioChange::TipAngle { value: -30.0 }).unwrap();
        assert_eq!(angle, StudioChange::TipAngle { value: 0.0 });
        for value in [f32::NAN, f32::INFINITY] {
            assert!(sanitize_change(StudioChange::TipRatio { value }).is_err());
            assert!(sanitize_change(StudioChange::TipAngle { value }).is_err());
            assert!(sanitize_change(StudioChange::TipDensity { value }).is_err());
        }
    }

    #[test]
    fn tip_mask_and_shape_accept_only_krita_names() {
        for id in ["default", "soft", "gauss"] {
            assert!(sanitize_change(StudioChange::TipMaskId { value: id.to_string() }).is_ok());
        }
        assert!(sanitize_change(StudioChange::TipMaskId { value: "star".to_string() }).is_err());
        assert!(sanitize_change(StudioChange::TipShapeType { value: "circle".to_string() }).is_ok());
        assert!(sanitize_change(StudioChange::TipShapeType { value: "rect".to_string() }).is_ok());
        assert!(sanitize_change(StudioChange::TipShapeType { value: "../x".to_string() }).is_err());
    }

    #[test]
    fn tip_angle_is_kept_in_degrees_on_the_wire_and_stored_as_radians() {
        let mut edits = PresetEdits::default();
        edits.record(StudioChange::TipAngle { value: 90.0 });
        assert!((edits.tip.angle.unwrap() - std::f32::consts::FRAC_PI_2).abs() < 1e-6);
        assert!(!edits.is_empty());
    }

    #[test]
    fn tip_change_json_uses_field_names() {
        let mask: StudioChange = serde_json::from_str(r#"{"field":"tipMaskId","value":"gauss"}"#).unwrap();
        assert_eq!(mask, StudioChange::TipMaskId { value: "gauss".to_string() });
        let fade: StudioChange = serde_json::from_str(r#"{"field":"tipFadeHorizontal","value":0.25}"#).unwrap();
        assert_eq!(fade, StudioChange::TipFadeHorizontal { value: 0.25 });
        let antialias: StudioChange = serde_json::from_str(r#"{"field":"tipAntialias","value":false}"#).unwrap();
        assert_eq!(antialias, StudioChange::TipAntialias { value: false });
    }

    #[test]
    fn image_tip_and_precision_changes_are_named_clamped_and_checked() {
        let mask: StudioChange = serde_json::from_str(r#"{"field":"tipColorAsMask","value":true}"#).unwrap();
        assert_eq!(mask, StudioChange::TipColorAsMask { value: true });
        let level: StudioChange = serde_json::from_str(r#"{"field":"precisionLevel","value":3}"#).unwrap();
        assert_eq!(level, StudioChange::PrecisionLevel { value: 3 });
        assert_eq!(sanitize_change(StudioChange::PrecisionLevel { value: 9 }).unwrap(), StudioChange::PrecisionLevel { value: 5 });
        assert_eq!(sanitize_change(StudioChange::PrecisionLevel { value: -2 }).unwrap(), StudioChange::PrecisionLevel { value: 1 });
        assert!(sanitize_change(StudioChange::TipBrushApplication { value: 2 }).is_err());
        assert_eq!(sanitize_change(StudioChange::TipBrightness { value: 3.0 }).unwrap(), StudioChange::TipBrightness { value: 1.0 });
        assert!(sanitize_change(StudioChange::TipContrast { value: f32::NAN }).is_err());
    }

    #[test]
    fn tip_changes_land_in_the_tip_edit_only() {
        let mut edits = PresetEdits::default();
        edits.record(StudioChange::TipSpikes { value: 3.0 });
        edits.record(StudioChange::TipSpikes { value: 5.0 });
        edits.record(StudioChange::TipRandomness { value: 0.5 });
        assert_eq!((edits.tip.spikes, edits.tip.randomness), (Some(5.0), Some(0.5)));
        assert!(edits.size.is_none() && edits.options.is_empty());
    }
}
