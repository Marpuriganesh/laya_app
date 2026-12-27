//! Unsaved Brush Studio edits of the four quick settings (size, opacity, flow, spacing), kept per preset id in
//! Tauri managed state. They survive switching brushes and are lost only when the app exits.
//! Each change bumps one monotonically increasing revision, so the UI can tell snapshots apart.

use crate::brush_commands::KRITA_SPACING_RANGE;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Mutex;

/// Krita's brush size limit (`KisSizeOption`), in pixels. Zero would make the dab vanish.
pub const SIZE_RANGE: (f32, f32) = (0.01, 1000.0);
/// Opacity and flow are fractions.
pub const UNIT_RANGE: (f32, f32) = (0.0, 1.0);

/// One requested edit from the UI, e.g. `{"field":"spacing","value":0.1,"auto":false}`.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(tag = "field", rename_all = "camelCase")]
pub enum StudioChange {
    Size { value: f32 },
    Opacity { value: f32 },
    Flow { value: f32 },
    Spacing { value: f32, auto: bool },
}

/// Spacing edit: `value` is the fixed spacing, or the auto coefficient when `auto` is on (Krita `useAutoSpacing`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpacingEdit {
    pub value: f32,
    pub auto: bool,
}

/// Unsaved values of one preset. `None` means the file's value is kept.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PresetEdits {
    pub size: Option<f32>,
    pub opacity: Option<f32>,
    pub flow: Option<f32>,
    pub spacing: Option<SpacingEdit>,
}

impl PresetEdits {
    /// True when nothing is unsaved for this preset.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Stores one already clamped change in its field.
    fn record(&mut self, change: StudioChange) {
        match change {
            StudioChange::Size { value } => self.size = Some(value),
            StudioChange::Opacity { value } => self.opacity = Some(value),
            StudioChange::Flow { value } => self.flow = Some(value),
            StudioChange::Spacing { value, auto } => self.spacing = Some(SpacingEdit { value, auto }),
        }
    }
}

/// Unsaved edits per preset id, and the revision counter.
#[derive(Debug, Default)]
pub struct StudioSession {
    revision: u64,
    edits: HashMap<String, PresetEdits>,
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
        self.edits.get(preset_id).copied().unwrap_or_default()
    }

    /// Stores a change (already clamped by `sanitize_change`). Returns the new revision.
    pub fn record(&mut self, preset_id: &str, change: StudioChange) -> u64 {
        self.edits.entry(preset_id.to_string()).or_default().record(change);
        self.bump()
    }

    /// Drops the unsaved edits of `preset_id`. Returns the new revision.
    pub fn clear(&mut self, preset_id: &str) -> u64 {
        self.edits.remove(preset_id);
        self.bump()
    }

    /// Increments the revision: each change gets a larger number than the one before.
    fn bump(&mut self) -> u64 {
        self.revision += 1;
        self.revision
    }
}

/// Rejects NaN and infinite values, then clamps the number into Krita's range.
/// Zero and negative values clamp to the range minimum, so they never reach the file.
pub fn sanitize_change(change: StudioChange) -> Result<StudioChange, String> {
    Ok(match change {
        StudioChange::Size { value } => StudioChange::Size { value: clamp_finite(value, SIZE_RANGE)? },
        StudioChange::Opacity { value } => StudioChange::Opacity { value: clamp_finite(value, UNIT_RANGE)? },
        StudioChange::Flow { value } => StudioChange::Flow { value: clamp_finite(value, UNIT_RANGE)? },
        StudioChange::Spacing { value, auto } => {
            StudioChange::Spacing { value: clamp_finite(value, KRITA_SPACING_RANGE)?, auto }
        }
    })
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

    fn size(value: f32) -> Result<f32, String> {
        match sanitize_change(StudioChange::Size { value })? {
            StudioChange::Size { value } => Ok(value),
            _ => unreachable!(),
        }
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
    fn non_finite_values_are_rejected_for_every_field() {
        for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert!(sanitize_change(StudioChange::Size { value }).is_err());
            assert!(sanitize_change(StudioChange::Opacity { value }).is_err());
            assert!(sanitize_change(StudioChange::Flow { value }).is_err());
            assert!(sanitize_change(StudioChange::Spacing { value, auto: false }).is_err());
        }
    }

    #[test]
    fn change_json_uses_field_tag() {
        let spacing: StudioChange = serde_json::from_str(r#"{"field":"spacing","value":0.2,"auto":true}"#).unwrap();
        assert_eq!(spacing, StudioChange::Spacing { value: 0.2, auto: true });
        let size: StudioChange = serde_json::from_str(r#"{"field":"size","value":9}"#).unwrap();
        assert_eq!(size, StudioChange::Size { value: 9.0 });
        assert!(serde_json::from_str::<StudioChange>(r#"{"field":"hardness","value":1}"#).is_err());
    }

    #[test]
    fn every_change_bumps_the_revision_and_never_goes_back() {
        let mut session = StudioSession::default();
        let first = session.record("a.kpp", StudioChange::Opacity { value: 0.5 });
        let second = session.clear("a.kpp");
        let third = session.record("b.kpp", StudioChange::Flow { value: 0.3 });
        assert_eq!((first, second, third), (1, 2, 3));
        assert_eq!(session.revision(), 3);
    }

    #[test]
    fn edits_are_per_preset_and_revert_drops_only_that_preset() {
        let mut session = StudioSession::default();
        session.record("a.kpp", StudioChange::Size { value: 20.0 });
        session.record("b.kpp", StudioChange::Opacity { value: 0.4 });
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
        let mut session = StudioSession::default();
        session.record("a.kpp", StudioChange::Spacing { value: 0.1, auto: false });
        session.record("a.kpp", StudioChange::Spacing { value: 0.7, auto: true });
        assert_eq!(session.edits_of("a.kpp").spacing, Some(SpacingEdit { value: 0.7, auto: true }));
    }
}
