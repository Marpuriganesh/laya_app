//! Pure mapping from a parsed Krita preset to the read-only snapshot the Brush Studio opens with.
//! No file IO and no engine state here: the command reads the files and passes the results in.

use serde::Serialize;
use sketch_core::brush::kpp::{CurveOption, KppSettings, OptionKind, Sensor, SpacingPair, Texture, Tip, TipShape};
use sketch_core::brush::preset_load::{texture_mode_painted, LoadedBrush, PAINTED_AUTO_MASK_IDS, PAINTED_AUTO_SHAPE_TYPES};

use crate::preset_dto::split_tags;
use crate::studio_edit::file_size;
use crate::studio_session::{PresetEdits, MAX_TEXTURE_MODE};

/// Snapshot revision. Always 0 in this step; later steps bump it when Studio state changes.
const REVISION: u64 = 0;
/// Strength reported for an option the preset does not store. Matches `strength_or_one` in the loader.
const ABSENT_STRENGTH: f32 = 1.0;

/// Everything the mapping needs. The command fills it from files; tests fill it directly.
pub struct StudioSource<'a> {
    pub preset_id: &'a str,
    pub settings: &'a KppSettings,
    /// Provides `engine_supported`, `ignored` and `spacing_pair`.
    pub loaded: &'a LoadedBrush,
    /// Pixel width of the predefined tip image, when it could be read.
    pub tip_image_width: Option<u32>,
    /// True when the predefined tip file is not in the brushes folder.
    pub tip_file_missing: bool,
    /// True when the texture pattern file is not in the patterns folder.
    pub pattern_missing: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct StudioSnapshotDto {
    pub revision: u64,
    pub preset_id: String,
    pub name: String,
    pub paintop_id: String,
    pub engine_supported: bool,
    /// `erase` when the preset erases, otherwise `normal`.
    pub blend_mode: &'static str,
    pub erase: bool,
    /// `buildup` or `wash`, from `paint_op_action`.
    pub painting_mode: &'static str,
    /// Raw Krita `PaintOpAction`. `null` when the preset does not store it.
    pub paint_op_action: Option<i32>,
    pub airbrush: bool,
    pub tags: Vec<String>,
    pub tip: Option<TipDto>,
    pub spacing: SpacingDto,
    pub precision: PrecisionDto,
    pub scatter: ScatterDto,
    /// One entry per `OptionKind::ALL`, in that order. Absent options have `present: false`. Values are the merged ones:
    /// the file with the unsaved edits applied.
    pub options: Vec<OptionDto>,
    pub texture: Option<TextureDto>,
    /// Preset settings the engine does not apply, as the loader reports them.
    pub ignored: Vec<String>,
    /// Missing files and unsupported engines, one line each.
    pub warnings: Vec<String>,
    /// Unsaved edits of this preset. Empty when the file is the whole truth.
    pub unsaved: PresetEdits,
    /// True when `unsaved` has any edit.
    pub dirty: bool,
}

impl StudioSnapshotDto {
    /// Adds the session's revision and unsaved edits to a file snapshot.
    pub fn with_session(mut self, revision: u64, unsaved: PresetEdits) -> Self {
        self.revision = revision;
        self.dirty = !unsaved.is_empty();
        self.unsaved = unsaved;
        self
    }
}

/// The tip angle, the size and the shape, flattened so `angleRadians` sits beside `kind`. `size` is the file's size with
/// the unsaved edits applied (`diameter`, or `scale * image width`). `null` when the image width is unknown.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TipDto {
    pub angle_radians: f32,
    pub size: Option<f32>,
    #[serde(flatten)]
    pub shape: TipShapeDto,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum TipShapeDto {
    #[serde(rename_all = "camelCase")]
    Auto {
        diameter: f32,
        ratio: f32,
        hfade: f32,
        vfade: f32,
        mask_id: String,
        antialias: bool,
        spikes: f32,
        density: f32,
        randomness: f32,
        /// `circle` or `rect` (Square), the Krita `MaskGenerator type`.
        shape_type: String,
        /// Which of these the engine applies. A field it ignores is shown as not painted yet.
        painted: AutoPaintedDto,
    },
    #[serde(rename_all = "camelCase")]
    Predefined {
        brush_type: String,
        file_name: String,
        scale: f32,
        image_width: Option<u32>,
        file_missing: bool,
        /// Krita's brush attributes for the image. The engine does not apply them yet.
        color_as_mask: bool,
        brush_application: i32,
        brightness: f32,
        contrast: f32,
        adjustment_midpoint: f32,
    },
}

/// Which auto-tip choices the engine paints. The lists are the ids and shapes it draws; a choice outside them is shown
/// as not painted yet. The flags are for fields the engine does not read at all.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AutoPaintedDto {
    /// Mask ids the engine draws (`default`, `gauss`).
    pub masks: Vec<&'static str>,
    /// Shape types the engine draws (`circle`).
    pub shapes: Vec<&'static str>,
    /// The engine reads only the horizontal fade.
    pub vertical_fade: bool,
    pub spikes: bool,
    pub density: bool,
    pub randomness: bool,
}

/// Krita `KisPrecisionOption`. Each value is `null` when the preset does not store it.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PrecisionDto {
    pub level: Option<i32>,
    pub auto: Option<bool>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SpacingDto {
    /// Krita `useAutoSpacing`. False when there is no tip.
    pub auto: bool,
    pub fixed: f32,
    pub auto_coeff: f32,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ScatterDto {
    pub axis_x: bool,
    pub axis_y: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct OptionDto {
    /// Krita option name without the trailing slash, e.g. `Size` or `Texture/Strength`.
    pub kind: &'static str,
    pub present: bool,
    pub checkable: bool,
    pub checked: bool,
    pub use_curve: bool,
    pub strength: f32,
    /// Krita combine mode: 0 multiply, 1 add, 2 max, 3 min, 4 difference.
    pub curve_mode: u8,
    /// Every sensor the file lists for this option, in file order.
    pub sensors: Vec<SensorDto>,
    /// True when the engine applies this option to the dabs. Says what is painted, not what is stored.
    pub painted: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SensorDto {
    pub id: String,
    /// Raw `(input, output)` points. Empty means linear, as in the file.
    pub curve: Vec<StudioPointDto>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct StudioPointDto {
    pub input: f32,
    pub output: f32,
    pub is_corner: bool,
}

/// The file's `Texture/Pattern` values. The strength is the `Texture/Strength` option, not part of this.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TextureDto {
    pub enabled: bool,
    pub pattern_file: String,
    pub pattern_missing: bool,
    /// Krita `TexturingMode`, 0 to 15.
    pub mode: u8,
    /// The modes the engine paints. Any other mode is shown as not painted yet.
    pub painted_modes: Vec<u8>,
    pub scale: f32,
    pub brightness: f32,
    pub contrast: f32,
    pub neutral_point: f32,
    pub invert: bool,
    pub auto_invert_on_erase: bool,
    pub use_soft_texturing: bool,
    pub cutoff_left: f32,
    pub cutoff_right: f32,
    /// Krita `CutoffPolicy`: 0 disabled, 1 brush, 2 pattern.
    pub cutoff_policy: u8,
    pub offset_x: i32,
    pub offset_y: i32,
    pub random_offset_x: bool,
    pub random_offset_y: bool,
}

/// Builds the full Studio snapshot for one preset.
pub fn studio_snapshot(source: &StudioSource) -> StudioSnapshotDto {
    let settings = source.settings;
    let tip = settings.tip.as_ref();
    StudioSnapshotDto {
        revision: REVISION,
        preset_id: source.preset_id.to_string(),
        name: settings.name.clone(),
        paintop_id: settings.paintop_id.clone(),
        engine_supported: source.loaded.engine_supported,
        blend_mode: if settings.erase { "erase" } else { "normal" },
        erase: settings.erase,
        painting_mode: painting_mode_name(settings.paint_op_action),
        paint_op_action: settings.paint_op_action,
        airbrush: settings.airbrush,
        tags: split_tags(settings.laya_tags.as_deref()),
        tip: tip.map(|tip| tip_dto(tip, source)),
        spacing: spacing_dto(tip, source.loaded.spacing_pair),
        precision: PrecisionDto { level: settings.precision_level, auto: settings.precision_auto },
        scatter: ScatterDto { axis_x: settings.scatter_axis_x, axis_y: settings.scatter_axis_y },
        options: OptionKind::ALL
            .iter()
            .map(|&kind| option_dto(kind, settings.option(kind), source.loaded.painted.contains(&kind)))
            .collect(),
        texture: settings.texture.as_ref().map(|texture| texture_dto(texture, source.pattern_missing)),
        ignored: source.loaded.ignored.clone(),
        warnings: warnings(source),
        unsaved: PresetEdits::default(),
        dirty: false,
    }
}

/// Krita `KisPaintingModeOptionData::read`: only 1 (or no value) is build-up; any other value is wash.
/// Same rule as `preset_load::painting_mode`.
fn painting_mode_name(paint_op_action: Option<i32>) -> &'static str {
    match paint_op_action {
        None | Some(1) => "buildup",
        Some(_) => "wash",
    }
}

fn tip_dto(tip: &Tip, source: &StudioSource) -> TipDto {
    TipDto { angle_radians: tip.angle, size: file_size(source.settings, source.tip_image_width), shape: tip_shape_dto(tip, source) }
}

fn tip_shape_dto(tip: &Tip, source: &StudioSource) -> TipShapeDto {
    match &tip.shape {
        TipShape::Auto { diameter, ratio, hfade, vfade, mask_id, shape_type, antialias, spikes } => TipShapeDto::Auto {
            diameter: *diameter,
            ratio: *ratio,
            hfade: *hfade,
            vfade: *vfade,
            mask_id: mask_id.clone(),
            antialias: *antialias,
            spikes: *spikes,
            density: tip.density,
            randomness: tip.randomness,
            shape_type: shape_type.clone(),
            // The engine ignores the vertical fade, spikes, density and randomness: they are shown as not painted yet.
            painted: AutoPaintedDto {
                masks: PAINTED_AUTO_MASK_IDS.to_vec(),
                shapes: PAINTED_AUTO_SHAPE_TYPES.to_vec(),
                vertical_fade: false,
                spikes: false,
                density: false,
                randomness: false,
            },
        },
        TipShape::Predefined { brush_type, filename, scale, image } => TipShapeDto::Predefined {
            brush_type: brush_type.clone(),
            file_name: filename.clone(),
            scale: *scale,
            image_width: source.tip_image_width,
            file_missing: source.tip_file_missing,
            color_as_mask: image.color_as_mask,
            brush_application: image.brush_application,
            brightness: image.brightness,
            contrast: image.contrast,
            adjustment_midpoint: image.adjustment_midpoint,
        },
    }
}

fn spacing_dto(tip: Option<&Tip>, pair: SpacingPair) -> SpacingDto {
    SpacingDto { auto: tip.is_some_and(|tip| tip.auto_spacing), fixed: pair.fixed, auto_coeff: pair.auto_coeff }
}

/// A stored option copies its flags and sensors. An absent option gets neutral values with `present: false`.
fn option_dto(kind: OptionKind, option: Option<&CurveOption>, painted: bool) -> OptionDto {
    let kind_name = kind.name();
    match option {
        Some(option) => OptionDto {
            kind: kind_name,
            present: true,
            checkable: kind.is_checkable(),
            checked: option.checked,
            use_curve: option.use_curve,
            strength: option.strength,
            curve_mode: option.mode,
            sensors: option.sensors.iter().map(sensor_dto).collect(),
            painted,
        },
        None => OptionDto {
            kind: kind_name,
            present: false,
            checkable: kind.is_checkable(),
            checked: false,
            use_curve: false,
            strength: ABSENT_STRENGTH,
            curve_mode: 0,
            sensors: Vec::new(),
            painted,
        },
    }
}

fn sensor_dto(sensor: &Sensor) -> SensorDto {
    SensorDto {
        id: sensor.id.clone(),
        curve: sensor.curve.iter().map(|point| StudioPointDto { input: point.input, output: point.output, is_corner: point.is_corner }).collect(),
    }
}

fn texture_dto(texture: &Texture, pattern_missing: bool) -> TextureDto {
    TextureDto {
        enabled: texture.enabled,
        pattern_file: texture.pattern_file.clone(),
        pattern_missing,
        mode: texture.mode,
        painted_modes: (0..=MAX_TEXTURE_MODE).filter(|&mode| texture_mode_painted(mode)).collect(),
        scale: texture.scale,
        brightness: texture.brightness,
        contrast: texture.contrast,
        neutral_point: texture.neutral_point,
        invert: texture.invert,
        auto_invert_on_erase: texture.auto_invert_on_erase,
        use_soft_texturing: texture.use_soft_texturing,
        cutoff_left: texture.cutoff_left,
        cutoff_right: texture.cutoff_right,
        cutoff_policy: texture.cutoff_policy,
        offset_x: texture.offset_x,
        offset_y: texture.offset_y,
        random_offset_x: texture.random_offset_x,
        random_offset_y: texture.random_offset_y,
    }
}

/// One line per problem: unsupported engine, missing tip file, missing pattern file.
fn warnings(source: &StudioSource) -> Vec<String> {
    [engine_warning(source), tip_warning(source), pattern_warning(source)].into_iter().flatten().collect()
}

fn engine_warning(source: &StudioSource) -> Option<String> {
    (!source.loaded.engine_supported).then(|| format!("engine {} is not supported", source.settings.paintop_id))
}

fn tip_warning(source: &StudioSource) -> Option<String> {
    match source.settings.tip.as_ref().map(|tip| &tip.shape) {
        Some(TipShape::Predefined { filename, .. }) if source.tip_file_missing => {
            Some(format!("tip file {filename} is missing"))
        }
        _ => None,
    }
}

fn pattern_warning(source: &StudioSource) -> Option<String> {
    let texture = source.settings.texture.as_ref()?;
    source.pattern_missing.then(|| format!("pattern file {} is missing", texture.pattern_file))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sketch_core::brush::kpp::{CurvePoint, KppDocument};
    use sketch_core::brush::preset_load::{load_brush, BrushAssets};
    use sketch_core::brush::BrushConfig;

    const STUDIO_PEN: &[u8] = include_bytes!("../../resources/presets/studio_pen.kpp");
    const GRAINY: &[u8] = include_bytes!("../../crates/sketch_core/fixtures/krita/sketch_v2_sketch_grainy.kpp");

    fn fixture_settings(bytes: &[u8]) -> KppSettings {
        KppDocument::parse(bytes).unwrap().settings().unwrap()
    }

    fn loaded_for(settings: &KppSettings) -> LoadedBrush {
        let mut loaded = load_brush(settings, &BrushConfig::default(), &BrushAssets::default());
        loaded.spacing_pair = SpacingPair::default();
        loaded
    }

    /// Snapshot with no files found: tip and pattern counted as missing, no image width.
    fn snapshot_of(settings: &KppSettings) -> StudioSnapshotDto {
        let loaded = loaded_for(settings);
        let source = StudioSource {
            preset_id: "test.kpp",
            settings,
            loaded: &loaded,
            tip_image_width: None,
            tip_file_missing: true,
            pattern_missing: true,
        };
        studio_snapshot(&source)
    }

    fn plain_settings(tip: Option<Tip>) -> KppSettings {
        KppSettings {
            name: "Plain".to_string(),
            paintop_id: "paintbrush".to_string(),
            tip,
            airbrush: false,
            erase: false,
            scatter_axis_x: true,
            scatter_axis_y: true,
            options: Vec::new(),
            texture: None,
            paint_op_action: None,
            laya_smoothing: None,
            laya_tags: None,
            precision_level: None,
            precision_auto: None,
        }
    }

    fn auto_tip() -> Tip {
        Tip {
            shape: TipShape::Auto {
                diameter: 12.0,
                ratio: 1.0,
                hfade: 0.5,
                vfade: 0.5,
                mask_id: "default".to_string(),
                shape_type: "circle".to_string(),
                antialias: true,
                spikes: 2.0,
            },
            spacing: 0.1,
            auto_spacing: false,
            angle: 0.5,
            density: 1.0,
            randomness: 0.0,
        }
    }

    fn option(checked: bool, sensors: Vec<Sensor>) -> CurveOption {
        CurveOption { checked, use_curve: checked, strength: 0.75, mode: 1, sensors }
    }

    fn sensor(id: &str, curve: Vec<CurvePoint>) -> Sensor {
        Sensor { id: id.to_string(), curve, angle_offset_deg: 0.0 }
    }

    #[test]
    fn studio_pen_snapshot_has_every_option_in_krita_order() {
        let snapshot = snapshot_of(&fixture_settings(STUDIO_PEN));
        let kinds: Vec<&str> = snapshot.options.iter().map(|option| option.kind).collect();
        assert_eq!(kinds, ["Size", "Opacity", "Flow", "Rotation", "Scatter", "Softness", "Spacing", "Ratio", "Texture/Strength"]);
        assert!(snapshot.engine_supported);
        assert_eq!(snapshot.revision, 0);
        assert_eq!(snapshot.preset_id, "test.kpp");
    }

    #[test]
    fn studio_pen_tip_is_auto_with_angle_and_density() {
        let snapshot = snapshot_of(&fixture_settings(STUDIO_PEN));
        let tip = snapshot.tip.expect("studio pen has a tip");
        assert!(matches!(tip.shape, TipShapeDto::Auto { .. }));
        let json = serde_json::to_value(&tip).unwrap();
        assert_eq!(json["kind"], "auto");
        assert!(json["angleRadians"].is_number());
        assert!(json["maskId"].is_string());
        assert!(json["randomness"].is_number());
    }

    #[test]
    fn absent_options_are_marked_not_present_with_neutral_values() {
        let mut settings = plain_settings(Some(auto_tip()));
        settings.options = vec![(OptionKind::Size, option(true, vec![sensor("pressure", vec![])]))];
        let snapshot = snapshot_of(&settings);
        let size = &snapshot.options[0];
        assert!(size.present && size.checked && size.use_curve);
        assert_eq!(size.curve_mode, 1);
        let opacity = &snapshot.options[1];
        assert_eq!((opacity.kind, opacity.present, opacity.checkable), ("Opacity", false, false));
        assert_eq!((opacity.checked, opacity.use_curve, opacity.strength, opacity.curve_mode), (false, false, 1.0, 0));
        assert!(opacity.sensors.is_empty());
        assert!(snapshot.options[4].checkable, "Scatter has a checkbox");
    }

    #[test]
    fn multiple_sensors_are_all_kept_in_file_order_with_curve_points() {
        let mut settings = plain_settings(Some(auto_tip()));
        let sensors = vec![
            sensor("pressure", vec![CurvePoint::new(0.0, 0.0), CurvePoint::new(0.5, 0.25), CurvePoint::new(1.0, 1.0)]),
            sensor("fuzzy", vec![]),
            sensor("drawingangle", vec![CurvePoint::new(0.2, 0.8)]),
        ];
        settings.options = vec![(OptionKind::Rotation, option(true, sensors))];
        let rotation = &snapshot_of(&settings).options[3];
        let ids: Vec<&str> = rotation.sensors.iter().map(|sensor| sensor.id.as_str()).collect();
        assert_eq!(ids, ["pressure", "fuzzy", "drawingangle"]);
        assert_eq!(rotation.sensors[0].curve.len(), 3);
        assert_eq!((rotation.sensors[0].curve[1].input, rotation.sensors[0].curve[1].output), (0.5, 0.25));
        assert!(rotation.sensors[1].curve.is_empty(), "empty curve stays empty (linear)");
    }

    #[test]
    fn no_tip_gives_null_tip_and_no_auto_spacing() {
        let snapshot = snapshot_of(&plain_settings(None));
        assert!(snapshot.tip.is_none());
        assert!(!snapshot.spacing.auto);
        assert!(snapshot.warnings.is_empty(), "no tip is not a warning: {:?}", snapshot.warnings);
    }

    #[test]
    fn missing_predefined_tip_file_is_flagged_and_warned() {
        let tip = Tip {
            shape: TipShape::Predefined { brush_type: "img".to_string(), filename: "tip.gbr".to_string(), scale: 1.5, image: Default::default() },
            ..auto_tip()
        };
        let snapshot = snapshot_of(&plain_settings(Some(tip)));
        let json = serde_json::to_value(snapshot.tip.as_ref().unwrap()).unwrap();
        assert_eq!(json["kind"], "predefined");
        assert_eq!(json["fileMissing"], true);
        assert!(json["imageWidth"].is_null());
        assert_eq!(snapshot.warnings, vec!["tip file tip.gbr is missing".to_string()]);
    }

    #[test]
    fn present_predefined_tip_reports_image_width_and_no_warning() {
        let tip = Tip {
            shape: TipShape::Predefined { brush_type: "img".to_string(), filename: "tip.gbr".to_string(), scale: 1.0, image: Default::default() },
            ..auto_tip()
        };
        let settings = plain_settings(Some(tip));
        let loaded = loaded_for(&settings);
        let source = StudioSource {
            preset_id: "a.kpp",
            settings: &settings,
            loaded: &loaded,
            tip_image_width: Some(32),
            tip_file_missing: false,
            pattern_missing: false,
        };
        let snapshot = studio_snapshot(&source);
        let json = serde_json::to_value(snapshot.tip.unwrap()).unwrap();
        assert_eq!(json["imageWidth"], 32);
        assert_eq!(json["fileMissing"], false);
        assert!(!snapshot.warnings.iter().any(|warning| warning.contains("tip file")));
    }

    #[test]
    fn missing_pattern_file_is_flagged_and_warned() {
        let mut settings = plain_settings(Some(auto_tip()));
        settings.texture = Some(Texture {
            enabled: true,
            pattern_file: "paper.pat".to_string(),
            scale: 1.0,
            brightness: 0.0,
            contrast: 1.0,
            invert: false,
            mode: 1,
            offset_x: 0,
            offset_y: 0,
            random_offset_x: false,
            random_offset_y: false,
            neutral_point: 0.5,
            cutoff_left: 0.0,
            cutoff_right: 255.0,
            cutoff_policy: 0,
            use_soft_texturing: false,
            auto_invert_on_erase: false,
            pattern_md5: None,
        });
        let snapshot = snapshot_of(&settings);
        assert!(snapshot.texture.as_ref().unwrap().pattern_missing);
        assert_eq!(snapshot.warnings, vec!["pattern file paper.pat is missing".to_string()]);
    }

    #[test]
    fn unsupported_engine_is_reported_as_not_supported() {
        let mut settings = plain_settings(Some(auto_tip()));
        settings.paintop_id = "colorsmudge".to_string();
        let loaded = loaded_for(&settings);
        let source = StudioSource {
            preset_id: "smudge.kpp",
            settings: &settings,
            loaded: &loaded,
            tip_image_width: None,
            tip_file_missing: false,
            pattern_missing: false,
        };
        let snapshot = studio_snapshot(&source);
        assert!(!snapshot.engine_supported);
        assert_eq!(snapshot.warnings, vec!["engine colorsmudge is not supported".to_string()]);
        assert!(snapshot.ignored.iter().any(|line| line.contains("colorsmudge")));
    }

    #[test]
    fn erase_and_wash_map_to_named_modes_and_tags_split() {
        let mut settings = plain_settings(None);
        settings.erase = true;
        settings.paint_op_action = Some(2);
        settings.laya_tags = Some("ink, pen ,,".to_string());
        let snapshot = snapshot_of(&settings);
        assert_eq!((snapshot.blend_mode, snapshot.erase), ("erase", true));
        assert_eq!(snapshot.painting_mode, "wash");
        assert_eq!(snapshot.paint_op_action, Some(2));
        assert_eq!(snapshot.tags, ["ink", "pen"]);
    }

    #[test]
    fn texture_dto_lists_the_painted_modes_and_copies_every_field() {
        let mut settings = plain_settings(Some(auto_tip()));
        settings.texture = Some(Texture {
            enabled: true,
            pattern_file: "paper.pat".to_string(),
            scale: 0.5,
            brightness: -0.25,
            contrast: 1.04,
            invert: true,
            mode: 4,
            offset_x: 95,
            offset_y: 30,
            random_offset_x: true,
            random_offset_y: false,
            neutral_point: 0.7,
            cutoff_left: 10.0,
            cutoff_right: 200.0,
            cutoff_policy: 2,
            use_soft_texturing: true,
            auto_invert_on_erase: true,
            pattern_md5: None,
        });
        let texture = snapshot_of(&settings).texture.unwrap();
        assert_eq!(texture.painted_modes, vec![0, 1, 4, 5]);
        assert_eq!((texture.mode, texture.scale, texture.brightness, texture.contrast, texture.neutral_point), (4, 0.5, -0.25, 1.04, 0.7));
        assert_eq!((texture.offset_x, texture.offset_y, texture.random_offset_x, texture.random_offset_y), (95, 30, true, false));
        assert_eq!((texture.cutoff_left, texture.cutoff_right, texture.cutoff_policy), (10.0, 200.0, 2));
        assert!(texture.invert && texture.auto_invert_on_erase && texture.use_soft_texturing);
    }

    #[test]
    fn grainy_fixture_keeps_auto_spacing_and_scatter_axes() {
        let snapshot = snapshot_of(&fixture_settings(GRAINY));
        assert_eq!(snapshot.options.len(), OptionKind::ALL.len());
        let settings = fixture_settings(GRAINY);
        assert_eq!((snapshot.scatter.axis_x, snapshot.scatter.axis_y), (settings.scatter_axis_x, settings.scatter_axis_y));
        assert!(snapshot.spacing.fixed > 0.0 && snapshot.spacing.auto_coeff > 0.0);
    }

    #[test]
    fn auto_tip_dto_gives_the_size_the_shape_and_what_the_engine_paints() {
        let snapshot = snapshot_of(&fixture_settings(GRAINY));
        let tip = snapshot.tip.expect("grainy has a tip");
        let TipShapeDto::Auto { diameter, mask_id, shape_type, painted, .. } = tip.shape else {
            panic!("grainy has an auto tip");
        };
        assert_eq!(tip.size, Some(diameter));
        assert_eq!(shape_type, "circle");
        // Only the ids the engine draws count as painted masks; any other id is drawn as a circle.
        assert_eq!(painted.masks.contains(&mask_id.as_str()), matches!(mask_id.as_str(), "default" | "gauss"));
        assert_eq!(painted.shapes, vec!["circle"]);
        assert_eq!((painted.vertical_fade, painted.spikes, painted.density, painted.randomness), (false, false, false, false));
    }

    #[test]
    fn predefined_tip_dto_size_is_scale_times_image_width() {
        let mut settings = plain_settings(Some(Tip {
            shape: TipShape::Predefined { brush_type: "png_brush".to_string(), filename: "tip.png".to_string(), scale: 0.5, image: Default::default() },
            ..auto_tip()
        }));
        settings.texture = None;
        let loaded = loaded_for(&settings);
        let source = StudioSource {
            preset_id: "test.kpp",
            settings: &settings,
            loaded: &loaded,
            tip_image_width: Some(64),
            tip_file_missing: false,
            pattern_missing: false,
        };
        assert_eq!(studio_snapshot(&source).tip.unwrap().size, Some(32.0));
        assert_eq!(snapshot_of(&settings).tip.unwrap().size, None, "unknown width gives no size");
    }
}
