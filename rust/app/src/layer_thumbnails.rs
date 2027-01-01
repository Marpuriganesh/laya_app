//! Layer thumbnail IPC. The UI polls revisions and fetches only the layers whose revision moved.
//!
//! A revision moves after a change is visible to a fetch: a CPU edit is noted while its lock is still held, and a GPU
//! stroke is noted after it ends. A GPU stroke that has not landed on the CPU layer refuses fetches, so a fetch never
//! caches pixels that a later readback would change. Nothing here runs per dab, so the paint path is untouched.

use std::collections::BTreeMap;
use std::sync::Mutex;

use serde::Serialize;
use tauri::ipc::Response;

use crate::brush_commands::GLOBAL_SESSION;
use sketch_core::composite::thumbnail::{layer_mask_thumbnail, layer_thumbnail, Thumbnail};

/// `all` moves on changes that may touch any layer. `per_layer` moves for one layer id. A layer's effective revision is
/// `all + per_layer[id]`, so it moves on any change that touches it and never goes back.
struct Revisions {
    all: u64,
    per_layer: BTreeMap<String, u64>,
}

static REVISIONS: Mutex<Revisions> = Mutex::new(Revisions { all: 0, per_layer: BTreeMap::new() });

fn lock_revisions() -> std::sync::MutexGuard<'static, Revisions> {
    REVISIONS.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Records that any layer's pixels or the layer stack may have changed. Call after the change is visible.
pub fn note_layers_changed() {
    lock_revisions().all += 1;
}

/// Records that one layer's pixels changed. Call after the change is visible, with the layer's lock still held.
pub fn note_layer_changed(layer_id: &str) {
    *lock_revisions().per_layer.entry(layer_id.to_string()).or_insert(0) += 1;
}

/// Revisions the UI compares with the ones it last fetched. `layers` lists only layers noted on their own.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LayerRevisions {
    pub all: u64,
    pub layers: BTreeMap<String, u64>,
}

/// Copy of the current revisions. The lock is held only for the copy.
pub fn revisions_snapshot() -> LayerRevisions {
    let revisions = lock_revisions();
    LayerRevisions { all: revisions.all, layers: revisions.per_layer.clone() }
}

#[tauri::command]
pub async fn rust_layer_thumbnail_revisions() -> LayerRevisions {
    revisions_snapshot()
}

/// Raw response: width and height as little-endian u32, then `width * height * 4` straight RGBA8 bytes.
/// `mask` selects the layer's mask instead of its pixels; a layer without a mask is an error.
/// Refused while the GPU owns the pixels (a stroke is painting, or its readback has not landed). The UI retries on the
/// next poll, so a fetch never waits on the GPU.
#[tauri::command]
pub async fn rust_layer_thumbnail(id: String, max_edge: u32, mask: bool) -> Result<Response, String> {
    let guard = GLOBAL_SESSION.lock().map_err(|error| error.to_string())?;
    let session = guard.as_ref().ok_or("no brush session")?;
    #[cfg(target_os = "macos")]
    if crate::gpu_stroke::gpu_owns_pixels() {
        return Err("the GPU has not landed the last stroke yet".into());
    }
    let layer = session.stack.get_layer(&id).ok_or_else(|| format!("no layer {id}"))?;
    let thumbnail = if mask {
        layer_mask_thumbnail(layer, max_edge).ok_or_else(|| format!("layer {id} has no mask"))?
    } else {
        layer_thumbnail(layer, max_edge)
    };
    Ok(Response::new(encode_thumbnail(&thumbnail)))
}

/// Header (width, height as little-endian u32) followed by the straight RGBA8 pixels.
fn encode_thumbnail(thumbnail: &Thumbnail) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(8 + thumbnail.rgba.len());
    bytes.extend_from_slice(&thumbnail.width.to_le_bytes());
    bytes.extend_from_slice(&thumbnail.height.to_le_bytes());
    bytes.extend_from_slice(&thumbnail.rgba);
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_writes_dimensions_then_pixels() {
        let thumbnail = Thumbnail { width: 2, height: 1, rgba: vec![1, 2, 3, 4, 5, 6, 7, 8] };
        let bytes = encode_thumbnail(&thumbnail);
        assert_eq!(&bytes[0..4], &2u32.to_le_bytes());
        assert_eq!(&bytes[4..8], &1u32.to_le_bytes());
        assert_eq!(&bytes[8..], &[1, 2, 3, 4, 5, 6, 7, 8]);
    }

    #[test]
    fn encode_empty_thumbnail_is_header_only() {
        let bytes = encode_thumbnail(&Thumbnail { width: 0, height: 0, rgba: Vec::new() });
        assert_eq!(bytes, vec![0u8; 8]);
    }

    /// Effective revision of one layer, as the UI computes it.
    fn effective(revisions: &LayerRevisions, id: &str) -> u64 {
        revisions.all + revisions.layers.get(id).copied().unwrap_or(0)
    }

    #[test]
    fn a_layer_note_moves_only_that_layer() {
        let before = revisions_snapshot();
        note_layer_changed("rev-test-a");
        let after = revisions_snapshot();
        assert!(effective(&after, "rev-test-a") > effective(&before, "rev-test-a"));
        // Other layers' own counters are untouched; `all` may move under parallel tests, so compare only per-layer.
        assert_eq!(after.layers.get("rev-test-b"), before.layers.get("rev-test-b"));
    }

    #[test]
    fn an_all_note_moves_every_layer() {
        let before = revisions_snapshot();
        note_layers_changed();
        let after = revisions_snapshot();
        assert!(effective(&after, "rev-test-c") > effective(&before, "rev-test-c"));
    }

    #[test]
    fn a_fresh_layer_reads_zero_until_noted() {
        assert_eq!(revisions_snapshot().layers.get("rev-test-never-noted"), None);
    }
}
