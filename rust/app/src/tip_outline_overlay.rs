//! Brush cursor outline for the native overlay: the tip's contour, cached until the brush changes.
//!
//! The outline is built at dab angle 0 and cached. Rebuilds happen only when the tip shape, size, softness or
//! mask shape changes, checked against the engine config on each sync. Live rotation is not in the cache: the
//! native side turns the cached path by `rust_overlay_get_dab_angle`.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

use sketch_core::brush::krita_mask::AutoMaskShape;
use sketch_core::brush::tip::{BrushTipType, PredefinedTipData};
use sketch_core::brush::tip_outline::{outline_radius, tip_outline_points};
use sketch_core::brush::BrushConfig;

use crate::brush_commands::GLOBAL_SESSION;
use crate::settings::CursorStyle;

/// Which tip the outline was built from. Image tips compare by `Arc` identity, so no pixel data is compared per event.
#[derive(Clone)]
enum CachedShape {
    Auto { aspect_bits: u32 },
    Image { tip: Arc<PredefinedTipData>, scale_bits: u32 },
}

#[derive(Clone)]
struct OutlineKey {
    shape: CachedShape,
    diameter_bits: u32,
    softness_bits: u32,
    antialias: bool,
    mask_shape: AutoMaskShape,
}

#[derive(Default)]
pub struct TipOutlineCache {
    key: Option<OutlineKey>,
    /// Outline in canvas px at dab angle 0, relative to the dab centre, y up.
    points: Vec<(f32, f32)>,
    /// Farthest outline point from the centre, canvas px. Used to size invalidation rects.
    radius: f32,
    /// Bumps on each rebuild, so the native side can rebuild its path only when this changes.
    generation: u32,
}

static TIP_OUTLINE: Mutex<TipOutlineCache> = Mutex::new(TipOutlineCache { key: None, points: Vec::new(), radius: 0.0, generation: 0 });

fn shape_matches(cached: &CachedShape, tip: &BrushTipType) -> bool {
    match (cached, tip) {
        (CachedShape::Auto { aspect_bits }, BrushTipType::Auto { aspect_ratio, .. }) => *aspect_bits == aspect_ratio.to_bits(),
        (CachedShape::Image { tip: cached_tip, scale_bits }, BrushTipType::Predefined { tip_data, scale, .. }) => {
            Arc::ptr_eq(cached_tip, tip_data) && *scale_bits == scale.to_bits()
        }
        _ => false,
    }
}

/// True when the cache was built from the same tip, size, softness and mask shape as `config`.
fn key_matches(key: &OutlineKey, config: &BrushConfig) -> bool {
    shape_matches(&key.shape, &config.tip_type)
        && key.diameter_bits == config.diameter.to_bits()
        && key.softness_bits == config.softness.to_bits()
        && key.antialias == config.antialias
        && key.mask_shape == config.auto_mask
}

fn key_for(config: &BrushConfig) -> OutlineKey {
    let shape = match &config.tip_type {
        BrushTipType::Auto { aspect_ratio, .. } => CachedShape::Auto { aspect_bits: aspect_ratio.to_bits() },
        BrushTipType::Predefined { tip_data, scale, .. } => CachedShape::Image { tip: Arc::clone(tip_data), scale_bits: scale.to_bits() },
    };
    OutlineKey {
        shape,
        diameter_bits: config.diameter.to_bits(),
        softness_bits: config.softness.to_bits(),
        antialias: config.antialias,
        mask_shape: config.auto_mask,
    }
}

impl TipOutlineCache {
    /// Rebuilds the outline when `config` differs from the cached key. Otherwise does nothing.
    pub fn sync(&mut self, config: &BrushConfig) {
        if self.key.as_ref().is_some_and(|key| key_matches(key, config)) {
            return;
        }
        self.points = tip_outline_points(&config.tip_type, config.diameter, config.softness, config.antialias, config.auto_mask, 0.0);
        self.radius = outline_radius(&self.points);
        self.key = Some(key_for(config));
        self.generation = self.generation.wrapping_add(1);
    }
}

/// Brings the cached outline up to date with the active brush. Returns the generation; the native side rebuilds its
/// path when it changes. Writes the outline's farthest radius (canvas px) to `out_radius` when that is not null.
#[unsafe(no_mangle)]
pub extern "C" fn rust_overlay_sync_tip_outline(out_radius: *mut f32) -> u32 {
    let guard = GLOBAL_SESSION.lock().unwrap();
    let mut cache = TIP_OUTLINE.lock().unwrap();
    if let Some(session) = guard.as_ref() {
        cache.sync(&session.engine.config);
    }
    if !out_radius.is_null() {
        unsafe { *out_radius = cache.radius };
    }
    cache.generation
}

/// Outline points shared with the GPU cursor, as `(generation, points)`. Copied only when the generation changes.
static SHARED_OUTLINE: Mutex<Option<(u32, Option<Arc<[(f32, f32)]>>)>> = Mutex::new(None);

/// The cached outline as shared points, synced with the active brush first. `None` when there is no outline (a tiny brush,
/// no tip, or fewer than three points), so the caller draws the ring. Takes the session lock, so call it on the main
/// thread only, never from the render thread.
pub fn shared_outline() -> Option<Arc<[(f32, f32)]>> {
    let generation = rust_overlay_sync_tip_outline(std::ptr::null_mut());
    let mut shared = SHARED_OUTLINE.lock().ok()?;
    if let Some((cached, points)) = shared.as_ref() {
        if *cached == generation {
            return points.clone();
        }
    }
    let points = {
        let cache = TIP_OUTLINE.lock().ok()?;
        (cache.points.len() >= 3).then(|| Arc::from(cache.points.as_slice()))
    };
    *shared = Some((generation, points.clone()));
    points
}

/// Copies the cached outline as interleaved x, y pairs into `dst` (up to `capacity` pairs). Returns the pair count.
/// Pass null `dst` to get the count only.
#[unsafe(no_mangle)]
pub extern "C" fn rust_overlay_copy_tip_outline(dst: *mut f32, capacity: u32) -> u32 {
    let cache = TIP_OUTLINE.lock().unwrap();
    copy_points(&cache.points, dst, capacity)
}

fn copy_points(points: &[(f32, f32)], dst: *mut f32, capacity: u32) -> u32 {
    if !dst.is_null() {
        for (index, &(x, y)) in points.iter().take(capacity as usize).enumerate() {
            unsafe {
                *dst.add(index * 2) = x;
                *dst.add(index * 2 + 1) = y;
            }
        }
    }
    points.len() as u32
}

/// Cursor style the native overlay draws. Set from settings at startup and when the user switches it.
static CURSOR_STYLE: AtomicU8 = AtomicU8::new(CursorStyle::TipOutline as u8);

pub fn set_cursor_style(style: CursorStyle) {
    CURSOR_STYLE.store(style as u8, Ordering::Relaxed);
}

/// Active cursor style as a `CursorStyle` discriminant: 0 tip outline, 1 circle, 2 crosshair dot (see native_overlay.h).
#[unsafe(no_mangle)]
pub extern "C" fn rust_overlay_get_cursor_style() -> u8 {
    CURSOR_STYLE.load(Ordering::Relaxed)
}

/// Dab rotation (radians, engine convention) the cursor outline turns by. Counter-clockwise in the y-up outline frame.
#[unsafe(no_mangle)]
pub extern "C" fn rust_overlay_get_dab_angle() -> f32 {
    let guard = GLOBAL_SESSION.lock().unwrap();
    guard.as_ref().map_or(0.0, |session| session.engine.live_dab_angle_radians())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sketch_core::brush::tip::BrushTipType;

    #[test]
    fn cursor_style_discriminants_match_the_native_constants() {
        assert_eq!(CursorStyle::TipOutline as u8, 0);
        assert_eq!(CursorStyle::Circle as u8, 1);
        assert_eq!(CursorStyle::CrosshairDot as u8, 2);
        set_cursor_style(CursorStyle::CrosshairDot);
        assert_eq!(rust_overlay_get_cursor_style(), 2);
        set_cursor_style(CursorStyle::TipOutline);
    }

    fn round_config(diameter: f32) -> BrushConfig {
        BrushConfig { diameter, tip_type: BrushTipType::Auto { aspect_ratio: 1.0, angle_radians: 0.0 }, ..BrushConfig::default() }
    }

    #[test]
    fn repeated_sync_with_the_same_brush_does_not_rebuild() {
        let config = round_config(40.0);
        let mut cache = TipOutlineCache::default();
        cache.sync(&config);
        let generation = cache.generation;
        for _ in 0..1000 {
            cache.sync(&config);
        }
        assert_eq!(cache.generation, generation);
        assert!(!cache.points.is_empty());
    }

    #[test]
    fn size_ratio_and_tip_changes_rebuild_and_static_angle_does_not() {
        let mut cache = TipOutlineCache::default();
        cache.sync(&round_config(40.0));
        let first = cache.generation;

        cache.sync(&round_config(50.0));
        assert_eq!(cache.generation, first + 1, "size change rebuilds");

        let flat = BrushConfig { tip_type: BrushTipType::Auto { aspect_ratio: 0.3, angle_radians: 0.0 }, ..round_config(50.0) };
        cache.sync(&flat);
        assert_eq!(cache.generation, first + 2, "ratio change rebuilds");

        let turned = BrushConfig { tip_type: BrushTipType::Auto { aspect_ratio: 0.3, angle_radians: 1.0 }, ..round_config(50.0) };
        cache.sync(&turned);
        assert_eq!(cache.generation, first + 2, "static angle is applied live, not cached");
    }

    #[test]
    fn tiny_brush_caches_an_empty_outline_so_the_circle_stays() {
        let mut cache = TipOutlineCache::default();
        cache.sync(&round_config(2.0));
        assert!(cache.points.is_empty());
        assert_eq!(cache.radius, 0.0);
    }

    #[test]
    fn copy_reports_count_and_respects_capacity() {
        let points = [(1.0, 2.0), (3.0, 4.0), (5.0, 6.0)];
        assert_eq!(copy_points(&points, std::ptr::null_mut(), 0), 3);
        let mut out = vec![0.0_f32; 4];
        assert_eq!(copy_points(&points, out.as_mut_ptr(), 2), 3);
        assert_eq!(out, vec![1.0, 2.0, 3.0, 4.0]);
    }
}
