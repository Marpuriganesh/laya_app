//! Layer thumbnail IPC. The UI polls a revision counter and fetches a layer's thumbnail only when it moved.
//!
//! The revision moves when layer pixels or the layer stack change: a stroke ends, a layer command runs, a vector edit
//! lands, the canvas is replaced. It does not move while a stroke is painting, so the UI never fetches mid-stroke.

use std::sync::atomic::{AtomicU64, Ordering};

use tauri::ipc::Response;

use crate::brush_commands::GLOBAL_SESSION;
use sketch_core::composite::thumbnail::{layer_mask_thumbnail, layer_thumbnail, Thumbnail};

/// Bumped on every change that can alter a layer's pixels or the stack. Read without a lock.
static LAYER_REVISION: AtomicU64 = AtomicU64::new(0);

/// Records that layer pixels or the layer stack changed. Call after the change, from the thread that made it.
pub fn note_layers_changed() {
    LAYER_REVISION.fetch_add(1, Ordering::AcqRel);
}

/// Current revision. The UI compares it with the last one it fetched.
#[tauri::command]
pub async fn rust_layer_thumbnail_revision() -> u64 {
    LAYER_REVISION.load(Ordering::Acquire)
}

/// Raw response: width and height as little-endian u32, then `width * height * 4` straight RGBA8 bytes.
/// `mask` selects the layer's mask instead of its pixels; a layer without a mask is an error.
/// Refused while a GPU stroke is painting, since the CPU layer is not the truth then. The UI retries on the next poll.
#[tauri::command]
pub async fn rust_layer_thumbnail(id: String, max_edge: u32, mask: bool) -> Result<Response, String> {
    let mut guard = GLOBAL_SESSION.lock().map_err(|error| error.to_string())?;
    let session = guard.as_mut().ok_or("no brush session")?;
    #[cfg(target_os = "macos")]
    {
        if crate::gpu_stroke::gpu_stroke_active() {
            return Err("a stroke is in progress".into());
        }
        // Lands any readback still in flight, so the CPU layer holds the last stroke.
        crate::gpu_stroke::settle_session(session);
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

    #[test]
    fn revision_moves_on_each_note() {
        let before = LAYER_REVISION.load(Ordering::Acquire);
        note_layers_changed();
        assert!(LAYER_REVISION.load(Ordering::Acquire) > before);
    }
}
