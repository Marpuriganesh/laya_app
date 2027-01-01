//! Sparse RGBA8 tile store for GPU layers and undo snapshots.
//!
//! A layer is a grid of 256x256 tiles. A tile owns one array layer of a page texture and exists only once it has been
//! painted or uploaded, so an empty layer holds no GPU memory. Pages hold `TILES_PER_PAGE` layers, capped by the
//! device's `max_texture_array_layers`; a new page is created only when every existing layer is in use.
//!
//! Tile size 256: 256 KiB per RGBA8 tile. A row is 1024 bytes, already a multiple of the 256-byte copy alignment, so
//! whole-tile readback needs no padding. A 2480x3508 canvas is 10x14 tiles with partial edge tiles (176 and 180 px).
//! Smaller tiles raise the count of array layers and copy calls; larger tiles waste more memory on sparse edges.
//!
//! Pure grid and slot logic (`TileGrid`, `SlotPool`) needs no GPU and is unit-tested on its own. The store does not
//! validate canvas texture usage flags; callers must create the canvas with COPY_SRC/COPY_DST for copies.

use std::fmt;

pub const TILE_SIZE: u32 = 256;
pub const TILE_BYTES: usize = (TILE_SIZE as usize) * (TILE_SIZE as usize) * 4;
pub const TILES_PER_PAGE: u32 = 32;
pub const TILE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const COPY_ROW_ALIGN: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TileStoreError {
    InvalidSize { width: u32, height: u32 },
    InvalidRect { x: i32, y: i32, width: u32, height: u32 },
    OutOfBounds { x: i32, y: i32, width: u32, height: u32, canvas_width: u32, canvas_height: u32 },
    TileOutOfRange { tile_x: u32, tile_y: u32 },
    BufferSize { expected: usize, actual: usize },
    FormatMismatch,
    NoLayers,
    Gpu(String),
}

impl fmt::Display for TileStoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSize { width, height } => write!(f, "canvas size {width}x{height} must be non-zero"),
            Self::InvalidRect { x, y, width, height } => write!(f, "rect ({x},{y}) {width}x{height} must be non-negative and non-empty"),
            Self::OutOfBounds { x, y, width, height, canvas_width, canvas_height } => {
                write!(f, "rect ({x},{y}) {width}x{height} exceeds canvas {canvas_width}x{canvas_height}")
            }
            Self::TileOutOfRange { tile_x, tile_y } => write!(f, "tile ({tile_x},{tile_y}) is outside the grid"),
            Self::BufferSize { expected, actual } => write!(f, "buffer holds {actual} bytes, expected {expected}"),
            Self::FormatMismatch => write!(f, "texture must be {TILE_FORMAT:?} and 2D"),
            Self::NoLayers => write!(f, "device allows no texture array layers"),
            Self::Gpu(message) => write!(f, "GPU error: {message}"),
        }
    }
}

impl std::error::Error for TileStoreError {}

/// A canvas rect as the caller gives it. Signed origin so negative input is rejected, not wrapped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// A validated, non-empty rect fully inside the canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// One tile's overlap with a region: canvas origin and size of the overlap, and its offset inside the tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TileOverlap {
    pub tile_x: u32,
    pub tile_y: u32,
    pub local_x: u32,
    pub local_y: u32,
    pub canvas_x: u32,
    pub canvas_y: u32,
    pub width: u32,
    pub height: u32,
}

/// Grid geometry for a canvas. Pure math, no GPU.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TileGrid {
    pub width: u32,
    pub height: u32,
    pub tiles_x: u32,
    pub tiles_y: u32,
}

impl TileGrid {
    pub fn new(width: u32, height: u32) -> Result<Self, TileStoreError> {
        if width == 0 || height == 0 {
            return Err(TileStoreError::InvalidSize { width, height });
        }
        Ok(Self { width, height, tiles_x: width.div_ceil(TILE_SIZE), tiles_y: height.div_ceil(TILE_SIZE) })
    }

    pub fn tile_count(&self) -> usize {
        (self.tiles_x as usize) * (self.tiles_y as usize)
    }

    /// Index into a per-tile table, or `None` when the tile lies outside the grid.
    pub fn tile_index(&self, tile_x: u32, tile_y: u32) -> Option<usize> {
        (tile_x < self.tiles_x && tile_y < self.tiles_y).then(|| (tile_y as usize) * (self.tiles_x as usize) + tile_x as usize)
    }

    /// Checks sign, emptiness and canvas bounds. Uses u64 so `x + width` cannot wrap.
    pub fn validate_rect(&self, rect: Rect) -> Result<Region, TileStoreError> {
        if rect.width == 0 || rect.height == 0 || rect.x < 0 || rect.y < 0 {
            return Err(TileStoreError::InvalidRect { x: rect.x, y: rect.y, width: rect.width, height: rect.height });
        }
        let right = rect.x as u64 + rect.width as u64;
        let bottom = rect.y as u64 + rect.height as u64;
        if right > self.width as u64 || bottom > self.height as u64 {
            return Err(TileStoreError::OutOfBounds {
                x: rect.x,
                y: rect.y,
                width: rect.width,
                height: rect.height,
                canvas_width: self.width,
                canvas_height: self.height,
            });
        }
        Ok(Region { x: rect.x as u32, y: rect.y as u32, width: rect.width, height: rect.height })
    }

    /// Every tile the region touches, in row-major order, with the exact overlap in canvas and tile coordinates.
    pub fn overlaps(&self, region: Region) -> Vec<TileOverlap> {
        let right = region.x as u64 + region.width as u64;
        let bottom = region.y as u64 + region.height as u64;
        let tile = TILE_SIZE as u64;
        let mut out = Vec::new();
        for tile_y in (region.y / TILE_SIZE)..=((bottom - 1) / tile) as u32 {
            for tile_x in (region.x / TILE_SIZE)..=((right - 1) / tile) as u32 {
                let tile_left = tile_x as u64 * tile;
                let tile_top = tile_y as u64 * tile;
                let left = (region.x as u64).max(tile_left);
                let top = (region.y as u64).max(tile_top);
                let overlap_right = right.min(tile_left + tile);
                let overlap_bottom = bottom.min(tile_top + tile);
                out.push(TileOverlap {
                    tile_x,
                    tile_y,
                    local_x: (left - tile_left) as u32,
                    local_y: (top - tile_top) as u32,
                    canvas_x: left as u32,
                    canvas_y: top as u32,
                    width: (overlap_right - left) as u32,
                    height: (overlap_bottom - top) as u32,
                });
            }
        }
        out
    }
}

/// Location of a tile: page index and array layer inside that page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slot {
    pub page: u32,
    pub layer: u32,
}

/// Hands out layer slots. Reuses freed slots first, then grows through fresh slots in page order. Pure bookkeeping.
#[derive(Debug)]
pub struct SlotPool {
    layers_per_page: u32,
    next_fresh: u32,
    free: Vec<Slot>,
    live: u32,
}

impl SlotPool {
    pub fn new(layers_per_page: u32) -> Result<Self, TileStoreError> {
        if layers_per_page == 0 {
            return Err(TileStoreError::NoLayers);
        }
        Ok(Self { layers_per_page, next_fresh: 0, free: Vec::new(), live: 0 })
    }

    pub fn layers_per_page(&self) -> u32 {
        self.layers_per_page
    }

    pub fn live(&self) -> u32 {
        self.live
    }

    /// Pages that have been opened so far.
    pub fn page_count(&self) -> u32 {
        self.next_fresh.div_ceil(self.layers_per_page)
    }

    /// True when the next `allocate` needs a page that does not exist yet.
    pub fn opens_new_page(&self) -> bool {
        self.free.is_empty() && self.next_fresh % self.layers_per_page == 0
    }

    pub fn allocate(&mut self) -> Slot {
        self.live += 1;
        if let Some(slot) = self.free.pop() {
            return slot;
        }
        let slot = Slot { page: self.next_fresh / self.layers_per_page, layer: self.next_fresh % self.layers_per_page };
        self.next_fresh += 1;
        slot
    }

    pub fn release(&mut self, slot: Slot) {
        debug_assert!(self.live > 0, "release without a live slot");
        self.live = self.live.saturating_sub(1);
        self.free.push(slot);
    }
}

/// Copy of the tiles under a rect, for undo. `pixels` is the full 256x256 tile; `None` means the tile was absent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TileCapture {
    pub tile_x: u32,
    pub tile_y: u32,
    pub pixels: Option<Vec<u8>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TileSnapshot {
    captures: Vec<TileCapture>,
}

impl TileSnapshot {
    pub fn new(captures: Vec<TileCapture>) -> Self {
        Self { captures }
    }

    pub fn captures(&self) -> &[TileCapture] {
        &self.captures
    }

    /// CPU bytes held by this snapshot.
    pub fn byte_len(&self) -> usize {
        self.captures.iter().map(|capture| capture.pixels.as_ref().map_or(0, Vec::len)).sum()
    }
}

fn aligned_row_bytes(row_bytes: usize) -> usize {
    row_bytes.div_ceil(COPY_ROW_ALIGN) * COPY_ROW_ALIGN
}

/// Sparse layer storage on the GPU. Owns page textures and the tile-to-slot table.
pub struct TileStore {
    device: wgpu::Device,
    queue: wgpu::Queue,
    grid: TileGrid,
    pool: SlotPool,
    pages: Vec<wgpu::Texture>,
    slots: Vec<Option<Slot>>,
}

impl TileStore {
    /// Creates an empty store. No GPU memory is allocated until a tile is touched.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, width: u32, height: u32) -> Result<Self, TileStoreError> {
        let grid = TileGrid::new(width, height)?;
        let layers = TILES_PER_PAGE.min(device.limits().max_texture_array_layers);
        Ok(Self {
            device: device.clone(),
            queue: queue.clone(),
            grid,
            pool: SlotPool::new(layers)?,
            pages: Vec::new(),
            slots: vec![None; grid.tile_count()],
        })
    }

    pub fn grid(&self) -> TileGrid {
        self.grid
    }

    pub fn allocated_tiles(&self) -> u32 {
        self.pool.live()
    }

    pub fn page_count(&self) -> u32 {
        self.pool.page_count()
    }

    /// GPU bytes held by page textures, including unused layers in the last page.
    pub fn allocated_bytes(&self) -> u64 {
        self.pages.len() as u64 * self.pool.layers_per_page() as u64 * TILE_BYTES as u64
    }

    pub fn is_allocated(&self, tile_x: u32, tile_y: u32) -> bool {
        self.slot_of(tile_x, tile_y).is_some()
    }

    /// View of one tile's layer, for binding in a GPU pass. `None` if the tile is absent.
    pub fn tile_view(&self, tile_x: u32, tile_y: u32) -> Option<wgpu::TextureView> {
        let slot = self.slot_of(tile_x, tile_y)?;
        Some(self.pages[slot.page as usize].create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2),
            base_array_layer: slot.layer,
            array_layer_count: Some(1),
            ..Default::default()
        }))
    }

    /// Allocates and zeroes a tile if absent. Returns an error if the GPU refuses the page.
    pub fn ensure_tile(&mut self, tile_x: u32, tile_y: u32) -> Result<(), TileStoreError> {
        let index = self.index_of(tile_x, tile_y)?;
        if self.slots[index].is_some() {
            return Ok(());
        }
        if self.pool.opens_new_page() {
            let page = self.create_page()?;
            self.pages.push(page);
        }
        let slot = self.pool.allocate();
        self.write_region(slot, 0, 0, TILE_SIZE, TILE_SIZE, &vec![0u8; TILE_BYTES], TILE_SIZE * 4);
        self.slots[index] = Some(slot);
        Ok(())
    }

    /// Frees a tile for reuse. Returns false if it was already absent.
    pub fn free_tile(&mut self, tile_x: u32, tile_y: u32) -> Result<bool, TileStoreError> {
        let index = self.index_of(tile_x, tile_y)?;
        match self.slots[index].take() {
            Some(slot) => {
                self.pool.release(slot);
                Ok(true)
            }
            None => Ok(false),
        }
    }

    /// Writes tightly packed RGBA8 pixels for `rect`. Tiles the rect touches are allocated.
    pub fn upload_rect(&mut self, rect: Rect, rgba: &[u8]) -> Result<(), TileStoreError> {
        let region = self.grid.validate_rect(rect)?;
        let expected = region.width as usize * region.height as usize * 4;
        if rgba.len() != expected {
            return Err(TileStoreError::BufferSize { expected, actual: rgba.len() });
        }
        let row_bytes = region.width * 4;
        for overlap in self.grid.overlaps(region) {
            self.ensure_tile(overlap.tile_x, overlap.tile_y)?;
            let slot = self.expect_slot(overlap.tile_x, overlap.tile_y);
            let offset = (overlap.canvas_y - region.y) as usize * row_bytes as usize + (overlap.canvas_x - region.x) as usize * 4;
            self.write_region(slot, overlap.local_x, overlap.local_y, overlap.width, overlap.height, &rgba[offset..], row_bytes);
        }
        Ok(())
    }

    /// Reads `rect` back as tightly packed RGBA8. Absent tiles read as transparent. Blocks until the GPU finishes.
    pub fn readback_rect(&self, rect: Rect) -> Result<Vec<u8>, TileStoreError> {
        let region = self.grid.validate_rect(rect)?;
        let row_bytes = region.width as usize * 4;
        let mut out = vec![0u8; row_bytes * region.height as usize];
        for overlap in self.grid.overlaps(region) {
            let Some(slot) = self.slot_of(overlap.tile_x, overlap.tile_y) else { continue };
            let pixels = self.read_region(slot, overlap.local_x, overlap.local_y, overlap.width, overlap.height)?;
            let overlap_row = overlap.width as usize * 4;
            for row in 0..overlap.height as usize {
                let dst = (overlap.canvas_y - region.y) as usize + row;
                let dst_start = dst * row_bytes + (overlap.canvas_x - region.x) as usize * 4;
                out[dst_start..dst_start + overlap_row].copy_from_slice(&pixels[row * overlap_row..(row + 1) * overlap_row]);
            }
        }
        Ok(out)
    }

    /// Copies `rect` from a canvas texture into tiles (GPU to GPU). Tiles the rect touches are allocated.
    pub fn copy_from_texture(&mut self, source: &wgpu::Texture, rect: Rect) -> Result<(), TileStoreError> {
        let region = self.grid.validate_rect(rect)?;
        check_canvas_texture(source, region)?;
        let overlaps = self.grid.overlaps(region);
        for overlap in &overlaps {
            self.ensure_tile(overlap.tile_x, overlap.tile_y)?;
        }
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("tile_store_copy_in") });
        for overlap in &overlaps {
            let slot = self.expect_slot(overlap.tile_x, overlap.tile_y);
            encoder.copy_texture_to_texture(
                texel_info(source, overlap.canvas_x, overlap.canvas_y, 0),
                texel_info(&self.pages[slot.page as usize], overlap.local_x, overlap.local_y, slot.layer),
                wgpu::Extent3d { width: overlap.width, height: overlap.height, depth_or_array_layers: 1 },
            );
        }
        self.queue.submit(Some(encoder.finish()));
        Ok(())
    }

    /// Copies `rect` from tiles into a canvas texture (GPU to GPU). Absent tiles are written as transparent.
    pub fn copy_to_texture(&self, target: &wgpu::Texture, rect: Rect) -> Result<(), TileStoreError> {
        let region = self.grid.validate_rect(rect)?;
        check_canvas_texture(target, region)?;
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("tile_store_copy_out") });
        for overlap in self.grid.overlaps(region) {
            let extent = wgpu::Extent3d { width: overlap.width, height: overlap.height, depth_or_array_layers: 1 };
            match self.slot_of(overlap.tile_x, overlap.tile_y) {
                Some(slot) => encoder.copy_texture_to_texture(
                    texel_info(&self.pages[slot.page as usize], overlap.local_x, overlap.local_y, slot.layer),
                    texel_info(target, overlap.canvas_x, overlap.canvas_y, 0),
                    extent,
                ),
                None => {
                    let zeros = vec![0u8; overlap.width as usize * overlap.height as usize * 4];
                    self.queue.write_texture(
                        texel_info(target, overlap.canvas_x, overlap.canvas_y, 0),
                        &zeros,
                        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(overlap.width * 4), rows_per_image: Some(overlap.height) },
                        extent,
                    );
                }
            }
        }
        self.queue.submit(Some(encoder.finish()));
        Ok(())
    }

    /// Captures every tile under `rect` in full, for undo. Absent tiles are recorded as absent.
    pub fn snapshot_rect(&self, rect: Rect) -> Result<TileSnapshot, TileStoreError> {
        let region = self.grid.validate_rect(rect)?;
        let mut captures = Vec::new();
        for overlap in self.grid.overlaps(region) {
            let pixels = match self.slot_of(overlap.tile_x, overlap.tile_y) {
                Some(slot) => Some(self.read_region(slot, 0, 0, TILE_SIZE, TILE_SIZE)?),
                None => None,
            };
            captures.push(TileCapture { tile_x: overlap.tile_x, tile_y: overlap.tile_y, pixels });
        }
        Ok(TileSnapshot { captures })
    }

    /// Restores a snapshot: present tiles get their pixels back, absent ones are freed. All captures are validated
    /// before any tile changes, so a bad snapshot leaves the store untouched.
    pub fn restore(&mut self, snapshot: &TileSnapshot) -> Result<(), TileStoreError> {
        for capture in &snapshot.captures {
            if self.grid.tile_index(capture.tile_x, capture.tile_y).is_none() {
                return Err(TileStoreError::TileOutOfRange { tile_x: capture.tile_x, tile_y: capture.tile_y });
            }
            if let Some(pixels) = &capture.pixels {
                if pixels.len() != TILE_BYTES {
                    return Err(TileStoreError::BufferSize { expected: TILE_BYTES, actual: pixels.len() });
                }
            }
        }
        for capture in &snapshot.captures {
            match &capture.pixels {
                Some(pixels) => {
                    self.ensure_tile(capture.tile_x, capture.tile_y)?;
                    let slot = self.expect_slot(capture.tile_x, capture.tile_y);
                    self.write_region(slot, 0, 0, TILE_SIZE, TILE_SIZE, pixels, TILE_SIZE * 4);
                }
                None => {
                    self.free_tile(capture.tile_x, capture.tile_y)?;
                }
            }
        }
        Ok(())
    }

    fn index_of(&self, tile_x: u32, tile_y: u32) -> Result<usize, TileStoreError> {
        self.grid.tile_index(tile_x, tile_y).ok_or(TileStoreError::TileOutOfRange { tile_x, tile_y })
    }

    fn slot_of(&self, tile_x: u32, tile_y: u32) -> Option<Slot> {
        self.grid.tile_index(tile_x, tile_y).and_then(|index| self.slots[index])
    }

    /// Only for tiles just ensured by the caller; an absent tile here is a logic error.
    fn expect_slot(&self, tile_x: u32, tile_y: u32) -> Slot {
        self.slot_of(tile_x, tile_y).expect("tile ensured before use")
    }

    /// Creates a page with the device's layer count. An OOM from the device becomes an error, not a panic.
    fn create_page(&self) -> Result<wgpu::Texture, TileStoreError> {
        let scope = self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("tile_store_page"),
            size: wgpu::Extent3d { width: TILE_SIZE, height: TILE_SIZE, depth_or_array_layers: self.pool.layers_per_page() },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: TILE_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        match pollster::block_on(scope.pop()) {
            Some(error) => Err(TileStoreError::Gpu(error.to_string())),
            None => Ok(texture),
        }
    }

    /// Writes `data` (rows of `row_bytes`) into a sub-rect of one layer.
    fn write_region(&self, slot: Slot, x: u32, y: u32, width: u32, height: u32, data: &[u8], row_bytes: u32) {
        self.queue.write_texture(
            texel_info(&self.pages[slot.page as usize], x, y, slot.layer),
            data,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row_bytes), rows_per_image: Some(height) },
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        );
    }

    /// Reads a sub-rect of one layer as tight RGBA8. Copies into a padded buffer, then strips the padding.
    fn read_region(&self, slot: Slot, x: u32, y: u32, width: u32, height: u32) -> Result<Vec<u8>, TileStoreError> {
        let row_bytes = width as usize * 4;
        let padded_row = aligned_row_bytes(row_bytes);
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("tile_store_readback"),
            size: (padded_row * height as usize) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("tile_store_readback_copy") });
        encoder.copy_texture_to_buffer(
            texel_info(&self.pages[slot.page as usize], x, y, slot.layer),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded_row as u32), rows_per_image: Some(height) },
            },
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        );
        self.queue.submit(Some(encoder.finish()));
        let slice = buffer.slice(..);
        let (sender, receiver) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        self.device.poll(wgpu::PollType::wait_indefinitely()).map_err(|error| TileStoreError::Gpu(format!("poll: {error}")))?;
        receiver
            .recv()
            .map_err(|error| TileStoreError::Gpu(format!("map callback: {error}")))?
            .map_err(|error| TileStoreError::Gpu(format!("map: {error}")))?;
        let mapped = slice.get_mapped_range().map_err(|error| TileStoreError::Gpu(format!("mapped range: {error}")))?;
        let mut out = Vec::with_capacity(row_bytes * height as usize);
        for row in 0..height as usize {
            out.extend_from_slice(&mapped[row * padded_row..row * padded_row + row_bytes]);
        }
        drop(mapped);
        buffer.unmap();
        Ok(out)
    }
}

fn texel_info(texture: &wgpu::Texture, x: u32, y: u32, layer: u32) -> wgpu::TexelCopyTextureInfo<'_> {
    wgpu::TexelCopyTextureInfo { texture, mip_level: 0, origin: wgpu::Origin3d { x, y, z: layer }, aspect: wgpu::TextureAspect::All }
}

/// Canvas textures must be 2D, RGBA8, and large enough to hold the region.
fn check_canvas_texture(texture: &wgpu::Texture, region: Region) -> Result<(), TileStoreError> {
    if texture.format() != TILE_FORMAT || texture.dimension() != wgpu::TextureDimension::D2 {
        return Err(TileStoreError::FormatMismatch);
    }
    let size = texture.size();
    if region.x as u64 + region.width as u64 > size.width as u64 || region.y as u64 + region.height as u64 > size.height as u64 {
        return Err(TileStoreError::OutOfBounds {
            x: region.x as i32,
            y: region.y as i32,
            width: region.width,
            height: region.height,
            canvas_width: size.width,
            canvas_height: size.height,
        });
    }
    Ok(())
}
