//! Tile store checks. Grid, rect and slot logic run everywhere. GPU checks print and return early when the machine has
//! no adapter, so CI without Metal skips them. Tiles are 256x256 RGBA8; canvases here stay small to save memory.

use sketch_gpu::tile_store::{Rect, Region, SlotPool, TileGrid, TileStoreError, TILES_PER_PAGE, TILE_BYTES, TILE_SIZE};
use sketch_gpu::tile_store::TileCapture;
use sketch_gpu::{request_device, TileSnapshot, TileStore};

fn rect(x: i32, y: i32, width: u32, height: u32) -> Rect {
    Rect { x, y, width, height }
}

fn region(x: u32, y: u32, width: u32, height: u32) -> Region {
    Region { x, y, width, height }
}

#[test]
fn a2480x3508_canvas_has_10_by_14_tiles_with_partial_edges() {
    let grid = TileGrid::new(2480, 3508).unwrap();
    assert_eq!((grid.tiles_x, grid.tiles_y), (10, 14));
    assert_eq!(grid.tile_count(), 140);
    let corner = grid.overlaps(region(2470, 3498, 10, 10));
    assert_eq!(corner.len(), 1);
    assert_eq!((corner[0].tile_x, corner[0].tile_y), (9, 13));
    let last_tile = grid.overlaps(region(2304, 3328, 176, 180));
    assert_eq!((last_tile[0].width, last_tile[0].height), (176, 180));
}

#[test]
fn zero_canvas_size_is_rejected() {
    assert_eq!(TileGrid::new(0, 10), Err(TileStoreError::InvalidSize { width: 0, height: 10 }));
    assert_eq!(TileGrid::new(10, 0), Err(TileStoreError::InvalidSize { width: 10, height: 0 }));
}

#[test]
fn zero_and_negative_rects_are_rejected() {
    let grid = TileGrid::new(512, 512).unwrap();
    assert!(matches!(grid.validate_rect(rect(0, 0, 0, 5)), Err(TileStoreError::InvalidRect { .. })));
    assert!(matches!(grid.validate_rect(rect(0, 0, 5, 0)), Err(TileStoreError::InvalidRect { .. })));
    assert!(matches!(grid.validate_rect(rect(-1, 0, 5, 5)), Err(TileStoreError::InvalidRect { .. })));
    assert!(matches!(grid.validate_rect(rect(0, -3, 5, 5)), Err(TileStoreError::InvalidRect { .. })));
}

#[test]
fn out_of_range_rects_are_rejected_without_overflow() {
    let grid = TileGrid::new(512, 512).unwrap();
    assert!(grid.validate_rect(rect(500, 0, 13, 1)).is_err());
    assert!(grid.validate_rect(rect(0, 500, 1, 13)).is_err());
    assert!(grid.validate_rect(rect(i32::MAX, 0, u32::MAX, 1)).is_err());
    assert_eq!(grid.validate_rect(rect(500, 500, 12, 12)), Ok(region(500, 500, 12, 12)));
}

#[test]
fn rect_spanning_tile_boundary_splits_into_overlaps() {
    let grid = TileGrid::new(512, 512).unwrap();
    let parts = grid.overlaps(region(250, 250, 12, 12));
    assert_eq!(parts.len(), 4);
    assert_eq!(parts.iter().map(|p| p.width * p.height).sum::<u32>(), 144);
    assert_eq!(parts[0], sketch_gpu::tile_store::TileOverlap { tile_x: 0, tile_y: 0, local_x: 250, local_y: 250, canvas_x: 250, canvas_y: 250, width: 6, height: 6 });
}

#[test]
fn tile_index_rejects_out_of_grid_tiles() {
    let grid = TileGrid::new(512, 256).unwrap();
    assert_eq!(grid.tile_index(1, 0), Some(1));
    assert_eq!(grid.tile_index(2, 0), None);
    assert_eq!(grid.tile_index(0, 1), None);
}

#[test]
fn slot_pool_reuses_freed_slots_and_opens_pages_in_order() {
    let mut pool = SlotPool::new(2).unwrap();
    assert!(pool.opens_new_page());
    let first = pool.allocate();
    assert_eq!(first.page, 0);
    assert!(!pool.opens_new_page());
    let second = pool.allocate();
    assert_eq!((second.page, second.layer), (0, 1));
    assert!(pool.opens_new_page());
    let third = pool.allocate();
    assert_eq!((third.page, third.layer), (1, 0));
    assert_eq!((pool.live(), pool.page_count()), (3, 2));
    pool.release(second);
    assert_eq!(pool.live(), 2);
    assert!(!pool.opens_new_page());
    assert_eq!(pool.allocate(), second);
}

#[test]
fn zero_layers_per_page_is_an_error() {
    assert!(matches!(SlotPool::new(0), Err(TileStoreError::NoLayers)));
}

fn gpu() -> Option<(wgpu::Device, wgpu::Queue)> {
    match request_device() {
        Ok((device, queue, _)) => Some((device, queue)),
        Err(error) => {
            eprintln!("skipping GPU tile store test: {error}");
            None
        }
    }
}

fn solid_rgba(width: u32, height: u32, value: u8) -> Vec<u8> {
    (0..width * height * 4).map(|i| value.wrapping_add((i % 251) as u8)).collect()
}

#[test]
fn empty_store_holds_no_gpu_memory() {
    let Some((device, queue)) = gpu() else { return };
    let store = TileStore::new(&device, &queue, 2480, 3508).unwrap();
    assert_eq!((store.allocated_tiles(), store.page_count(), store.allocated_bytes()), (0, 0, 0));
    assert!(!store.is_allocated(0, 0));
    let blank = store.readback_rect(rect(0, 0, 64, 64)).unwrap();
    assert!(blank.iter().all(|&b| b == 0));
    assert_eq!(store.allocated_tiles(), 0);
}

#[test]
fn upload_allocates_only_touched_tiles_and_round_trips_across_edges() {
    let Some((device, queue)) = gpu() else { return };
    let mut store = TileStore::new(&device, &queue, 600, 300).unwrap();
    let pixels = solid_rgba(300, 100, 7);
    store.upload_rect(rect(200, 150, 300, 100), &pixels).unwrap();
    assert_eq!(store.allocated_tiles(), 2);
    assert_eq!(store.readback_rect(rect(200, 150, 300, 100)).unwrap(), pixels);
    assert!(store.readback_rect(rect(0, 0, 50, 50)).unwrap().iter().all(|&b| b == 0));
    assert!(matches!(store.upload_rect(rect(0, 0, 2, 2), &[0u8; 3]), Err(TileStoreError::BufferSize { .. })));
    assert!(matches!(store.upload_rect(rect(590, 0, 20, 2), &[0u8; 160]), Err(TileStoreError::OutOfBounds { .. })));
}

#[test]
fn free_and_reuse_clears_old_pixels() {
    let Some((device, queue)) = gpu() else { return };
    let mut store = TileStore::new(&device, &queue, 512, 256).unwrap();
    store.upload_rect(rect(0, 0, 256, 256), &solid_rgba(256, 256, 9)).unwrap();
    assert!(store.free_tile(0, 0).unwrap());
    assert!(!store.free_tile(0, 0).unwrap());
    assert_eq!(store.allocated_tiles(), 0);
    store.ensure_tile(1, 0).unwrap();
    assert!(store.readback_rect(rect(256, 0, 256, 256)).unwrap().iter().all(|&b| b == 0));
    assert!(matches!(store.free_tile(5, 0), Err(TileStoreError::TileOutOfRange { .. })));
}

#[test]
fn snapshot_and_restore_undo_a_stroke() {
    let Some((device, queue)) = gpu() else { return };
    let mut store = TileStore::new(&device, &queue, 512, 256).unwrap();
    let before = solid_rgba(100, 100, 3);
    store.upload_rect(rect(10, 10, 100, 100), &before).unwrap();
    let snapshot = store.snapshot_rect(rect(0, 0, 300, 100)).unwrap();
    assert_eq!(snapshot.captures().len(), 2);
    assert_eq!(snapshot.byte_len(), TILE_BYTES, "only the present tile holds bytes");
    store.upload_rect(rect(10, 10, 100, 100), &solid_rgba(100, 100, 200)).unwrap();
    store.upload_rect(rect(300, 0, 10, 10), &solid_rgba(10, 10, 5)).unwrap();
    store.restore(&snapshot).unwrap();
    assert_eq!(store.readback_rect(rect(10, 10, 100, 100)).unwrap(), before);
    assert!(!store.is_allocated(1, 0));
}

#[test]
fn restore_rejects_bad_snapshot_before_changing_anything() {
    let Some((device, queue)) = gpu() else { return };
    let mut store = TileStore::new(&device, &queue, 256, 256).unwrap();
    let pattern = solid_rgba(8, 8, 1);
    store.upload_rect(rect(0, 0, 8, 8), &pattern).unwrap();
    let absent_tile = TileCapture { tile_x: 0, tile_y: 0, pixels: None };
    let out_of_grid = TileSnapshot::new(vec![absent_tile.clone(), TileCapture { tile_x: 4, tile_y: 0, pixels: None }]);
    assert_eq!(store.restore(&out_of_grid), Err(TileStoreError::TileOutOfRange { tile_x: 4, tile_y: 0 }));
    let short = TileSnapshot::new(vec![absent_tile, TileCapture { tile_x: 0, tile_y: 0, pixels: Some(vec![0; 10]) }]);
    assert_eq!(store.restore(&short), Err(TileStoreError::BufferSize { expected: TILE_BYTES, actual: 10 }));
    assert_eq!(store.readback_rect(rect(0, 0, 8, 8)).unwrap(), pattern, "failed restore leaves tiles untouched");
    assert!(matches!(store.snapshot_rect(rect(0, 0, 0, 8)), Err(TileStoreError::InvalidRect { .. })));
}

#[test]
fn canvas_texture_copies_in_and_out_of_tiles() {
    let Some((device, queue)) = gpu() else { return };
    let (w, h) = (600u32, 300u32);
    let usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST;
    let canvas = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test_canvas"),
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let pixels = solid_rgba(w, h, 42);
    queue.write_texture(
        canvas.as_image_copy(),
        &pixels,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: Some(h) },
        wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
    );
    let mut store = TileStore::new(&device, &queue, w, h).unwrap();
    store.copy_from_texture(&canvas, rect(100, 100, 400, 150)).unwrap();
    assert_eq!(store.allocated_tiles(), 2);
    assert_eq!(store.readback_rect(rect(100, 100, 400, 150)).unwrap(), {
        let mut out = Vec::new();
        for y in 100..250u32 {
            let start = ((y * w + 100) * 4) as usize;
            out.extend_from_slice(&pixels[start..start + 400 * 4]);
        }
        out
    });
    let blank = device.create_texture(&wgpu::TextureDescriptor { usage, ..texture_desc(w, h) });
    queue.write_texture(
        blank.as_image_copy(),
        &vec![255u8; (w * h * 4) as usize],
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: Some(h) },
        wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
    );
    store.copy_to_texture(&blank, rect(100, 100, 400, 150)).unwrap();
    store.copy_to_texture(&blank, rect(0, 0, 50, 50)).unwrap();
    let out = store.readback_rect(rect(0, 0, 50, 50)).unwrap();
    assert!(out.iter().all(|&b| b == 0), "absent tiles copy out as transparent");
    assert!(matches!(store.copy_from_texture(&canvas, rect(590, 0, 20, 2)), Err(TileStoreError::OutOfBounds { .. })));
}

fn texture_desc(w: u32, h: u32) -> wgpu::TextureDescriptor<'static> {
    wgpu::TextureDescriptor {
        label: Some("test_texture"),
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    }
}

#[test]
fn layers_beyond_one_page_open_a_second_page() {
    let Some((device, queue)) = gpu() else { return };
    let tiles = TILES_PER_PAGE.min(device.limits().max_texture_array_layers) + 1;
    let mut store = TileStore::new(&device, &queue, TILE_SIZE * tiles, TILE_SIZE).unwrap();
    for tile_x in 0..tiles {
        store.ensure_tile(tile_x, 0).unwrap();
    }
    assert_eq!(store.page_count(), 2);
    assert_eq!(store.allocated_tiles(), tiles);
    let marker = solid_rgba(1, 1, 77);
    store.upload_rect(rect((tiles - 1) as i32 * TILE_SIZE as i32, 0, 1, 1), &marker).unwrap();
    assert_eq!(store.readback_rect(rect((tiles - 1) as i32 * TILE_SIZE as i32, 0, 1, 1)).unwrap(), marker);
    assert!(store.tile_view(tiles - 1, 0).is_some());
    assert!(store.tile_view(tiles, 0).is_none());
}
