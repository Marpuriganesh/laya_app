//! Sparse 64x64 RGBA8 tiled canvas (Krita-style `tiles3` layout).
//!
//! Each tile slot is `Option<Tile>`. `None` means "unallocated": every pixel in it
//! reads as the transparent default. A tile is allocated only on the first write
//! whose color differs from the default, so empty canvas costs no pixel memory.

use crate::brush::canvas::CanvasView;
use crate::brush::pixel_surface::PixelSurface;

/// Tile edge length in pixels (Krita uses 64x64 tiles).
pub const TILE_SIZE: u32 = 64;
/// Bytes per tile: 64 * 64 pixels * 4 channels.
const TILE_BYTES: usize = (TILE_SIZE as usize) * (TILE_SIZE as usize) * 4;
/// Color returned by unallocated pixels.
const DEFAULT_PIXEL: [u8; 4] = [0, 0, 0, 0];

/// One allocated 64x64 RGBA8 tile, row-major, stride `TILE_SIZE * 4`.
#[derive(Debug, Clone, PartialEq)]
pub struct Tile {
    pub pixels: Vec<u8>,
}

impl Tile {
    /// RGBA8 at (x, y) for coordinates inside this tile's slot. One bounds check per pixel.
    #[inline(always)]
    fn pixel_at(&self, x: u32, y: u32) -> [u8; 4] {
        let idx = tile_byte_offset(x, y);
        let bytes: [u8; 4] = self.pixels[idx..idx + 4].try_into().expect("4-byte pixel slice");
        bytes
    }

    /// Writes RGBA8 at (x, y) for coordinates inside this tile's slot.
    #[inline(always)]
    fn set_pixel_at(&mut self, x: u32, y: u32, color: [u8; 4]) {
        let idx = tile_byte_offset(x, y);
        self.pixels[idx..idx + 4].copy_from_slice(&color);
    }

    /// Creates a tile with every pixel set to `color`.
    fn filled(color: [u8; 4]) -> Self {
        if color == DEFAULT_PIXEL {
            // Zeroed allocation: the default color is all zero bytes, so no fill loop is needed.
            return Self { pixels: vec![0u8; TILE_BYTES] };
        }
        let mut pixels = vec![0u8; TILE_BYTES];
        for pixel in pixels.chunks_exact_mut(4) {
            pixel.copy_from_slice(&color);
        }
        Self { pixels }
    }
}

/// Pixels of one tile row, borrowed from the canvas by `TiledCanvas::run_in_tile`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TileRun<'a> {
    /// The tile is unallocated: every pixel is the transparent default.
    Transparent,
    /// RGBA8 bytes of consecutive pixels in one tile row (`count * 4` bytes).
    Bytes(&'a [u8]),
}

impl TileRun<'_> {
    /// RGBA8 of the `index`-th pixel of the run. Caller keeps `index` below the run's pixel count.
    pub fn pixel(&self, index: usize) -> [u8; 4] {
        match self {
            TileRun::Transparent => DEFAULT_PIXEL,
            TileRun::Bytes(bytes) => bytes[index * 4..index * 4 + 4].try_into().expect("4-byte pixel slice"),
        }
    }
}

/// Sparse RGBA8 canvas of `width` x `height` pixels split into 64x64 tiles.
///
/// Every write marks the tiles it touches as dirty, inside this type. A mirror (the GPU layer) takes the dirty
/// rects with `take_dirty_rects` and copies only those, so a write path cannot forget to report itself.
#[derive(Debug, Clone, PartialEq)]
pub struct TiledCanvas {
    pub width: u32,
    pub height: u32,
    tiles_x: u32,
    tiles_y: u32,
    tiles: Vec<Option<Tile>>,
    /// One flag per tile slot: written since the last `take_dirty_rects` or `clear_dirty`.
    dirty: Vec<bool>,
}

impl TiledCanvas {
    /// Creates an empty canvas of the given size. No tiles are allocated.
    pub fn new(width: u32, height: u32) -> Self {
        let tiles_x = width.div_ceil(TILE_SIZE);
        let tiles_y = height.div_ceil(TILE_SIZE);
        let tile_count = (tiles_x as usize) * (tiles_y as usize);
        Self {
            width,
            height,
            tiles_x,
            tiles_y,
            tiles: vec![None; tile_count],
            dirty: vec![false; tile_count],
        }
    }

    /// Creates a canvas filled with `fill`. The transparent default allocates no tiles;
    /// any other color allocates every tile.
    pub fn with_color(width: u32, height: u32, fill: [u8; 4]) -> Self {
        let mut canvas = Self::new(width, height);
        canvas.clear(fill);
        canvas
    }

    /// Fills the whole canvas with `color`. Clearing to the default frees every tile,
    /// so an empty layer returns to zero pixel memory.
    pub fn clear(&mut self, color: [u8; 4]) {
        if color == DEFAULT_PIXEL {
            self.tiles.iter_mut().for_each(|slot| *slot = None);
        } else {
            self.tiles.iter_mut().for_each(|slot| *slot = Some(Tile::filled(color)));
        }
        self.dirty.iter_mut().for_each(|flag| *flag = true);
    }

    /// Dirty rects since the last call, as `[x, y, w, h]` in canvas pixels, and clears the dirty flags. Each rect is a
    /// run of dirty tiles in one tile row, clipped to the canvas. Empty when nothing was written.
    pub fn take_dirty_rects(&mut self) -> Vec<[u32; 4]> {
        let mut rects = Vec::new();
        for tile_y in 0..self.tiles_y {
            let mut run_start: Option<u32> = None;
            // One extra column past the edge closes a run that reaches the right side.
            for tile_x in 0..=self.tiles_x {
                let dirty = tile_x < self.tiles_x && self.dirty[(tile_y * self.tiles_x + tile_x) as usize];
                match (dirty, run_start) {
                    (true, None) => run_start = Some(tile_x),
                    (false, Some(first)) => {
                        rects.push(self.tile_span_rect(first, tile_x, tile_y));
                        run_start = None;
                    }
                    _ => {}
                }
            }
        }
        self.clear_dirty();
        rects
    }

    /// Forgets every dirty flag without reporting it. Only for a writer whose result the mirror already holds, such as
    /// a GPU readback that was just written into this canvas.
    pub fn clear_dirty(&mut self) {
        self.dirty.iter_mut().for_each(|flag| *flag = false);
    }

    /// Canvas rect of tile columns `first_x..end_x` in tile row `tile_y`, clipped to the canvas edges.
    fn tile_span_rect(&self, first_x: u32, end_x: u32, tile_y: u32) -> [u32; 4] {
        let x0 = first_x * TILE_SIZE;
        let y0 = tile_y * TILE_SIZE;
        let x1 = (end_x * TILE_SIZE).min(self.width);
        let y1 = ((tile_y + 1) * TILE_SIZE).min(self.height);
        [x0, y0, x1 - x0, y1 - y0]
    }

    /// Copies the RGBA8 rect (x, y, w, h) into a new tightly packed buffer (`w * 4` bytes per row). `None` when the rect
    /// is empty or leaves the canvas. Unallocated tiles copy as transparent.
    pub fn copy_rgba_rect(&self, x: u32, y: u32, w: u32, h: u32) -> Option<Vec<u8>> {
        if w == 0 || h == 0 || u64::from(x) + u64::from(w) > u64::from(self.width) || u64::from(y) + u64::from(h) > u64::from(self.height) {
            return None;
        }
        let mut out = Vec::with_capacity(w as usize * h as usize * 4);
        for row in y..y + h {
            let mut column = x;
            while column < x + w {
                // A span stops at the next tile edge, so `run_in_tile` accepts it.
                let count = (TILE_SIZE - column % TILE_SIZE).min(x + w - column);
                match self.run_in_tile(column, row, count)? {
                    TileRun::Transparent => out.resize(out.len() + count as usize * 4, 0),
                    TileRun::Bytes(bytes) => out.extend_from_slice(bytes),
                }
                column += count;
            }
        }
        Some(out)
    }

    /// Returns the RGBA color at (x, y), or None if out of bounds.
    /// Unallocated tiles read as transparent.
    pub fn get_pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let slot = self.slot_index(x, y);
        match &self.tiles[slot] {
            None => Some(DEFAULT_PIXEL),
            Some(tile) => Some(read_tile_pixel(tile, x, y)),
        }
    }

    /// Sets the RGBA color at (x, y). Returns false if out of bounds.
    /// Writing the default color to an unallocated tile is a no-op, so no tile is allocated.
    pub fn set_pixel(&mut self, x: u32, y: u32, color: [u8; 4]) -> bool {
        if x >= self.width || y >= self.height {
            return false;
        }
        let slot = self.slot_index(x, y);
        if self.tiles[slot].is_none() {
            if color == DEFAULT_PIXEL {
                return true;
            }
            self.tiles[slot] = Some(Tile::filled(DEFAULT_PIXEL));
        }
        if let Some(tile) = self.tiles[slot].as_mut() {
            write_tile_pixel(tile, x, y, color);
        }
        self.dirty[slot] = true;
        true
    }

    /// Borrows `count` pixels of row `y` starting at column `x`, when they all lie in one tile.
    /// Returns None for an empty span, a span that leaves the canvas, or one that crosses a tile edge.
    /// An unallocated tile yields `TileRun::Transparent`, so no bytes are copied either way.
    pub fn run_in_tile(&self, x: u32, y: u32, count: u32) -> Option<TileRun<'_>> {
        if count == 0 || x >= self.width || y >= self.height || u64::from(x) + u64::from(count) > u64::from(self.width) {
            return None;
        }
        if x % TILE_SIZE + count > TILE_SIZE {
            return None;
        }
        match &self.tiles[self.slot_index(x, y)] {
            None => Some(TileRun::Transparent),
            Some(tile) => {
                let start = tile_byte_offset(x, y);
                Some(TileRun::Bytes(&tile.pixels[start..start + count as usize * 4]))
            }
        }
    }

    /// Writes the RGBA8 rect (x, y, w, h) from `pixels`, where each row starts `stride` bytes after the last. Returns false
    /// and writes nothing when the rect leaves the canvas, is empty, or the buffer is too short. Default pixels never
    /// allocate a tile, so a transparent region stays unallocated.
    pub fn write_rgba_rect(&mut self, x: u32, y: u32, w: u32, h: u32, pixels: &[u8], stride: usize) -> bool {
        let fits = w > 0 && h > 0 && u64::from(x) + u64::from(w) <= u64::from(self.width) && u64::from(y) + u64::from(h) <= u64::from(self.height);
        let row_bytes = w as usize * 4;
        if !fits || stride < row_bytes || pixels.len() < stride * (h as usize - 1) + row_bytes {
            return false;
        }
        for row in 0..h {
            let start = row as usize * stride;
            let source = &pixels[start..start + row_bytes];
            self.update_row(x, y + row, w, |index, _| Some([source[index * 4], source[index * 4 + 1], source[index * 4 + 2], source[index * 4 + 3]]));
        }
        true
    }

    /// Number of tiles that currently hold pixel memory.
    pub fn allocated_tile_count(&self) -> usize {
        self.tiles.iter().filter(|slot| slot.is_some()).count()
    }

    /// Bytes of pixel memory held by allocated tiles.
    pub fn allocated_bytes(&self) -> usize {
        self.allocated_tile_count() * TILE_BYTES
    }

    /// Flattens the canvas into a contiguous `CanvasView` (same layout as `CanvasView::with_color`).
    pub fn to_flat(&self) -> CanvasView {
        let mut flat = CanvasView::with_color(self.width, self.height, DEFAULT_PIXEL);
        for y in 0..self.height {
            for x in 0..self.width {
                let slot = self.slot_index(x, y);
                if let Some(tile) = &self.tiles[slot] {
                    flat.set_pixel(x, y, read_tile_pixel(tile, x, y));
                }
            }
        }
        flat
    }

    /// Index into `tiles` for the tile containing pixel (x, y). Caller checks bounds.
    #[inline(always)]
    fn slot_index(&self, x: u32, y: u32) -> usize {
        let tile_x = x / TILE_SIZE;
        let tile_y = y / TILE_SIZE;
        (tile_y as usize) * (self.tiles_x as usize) + (tile_x as usize)
    }
}

impl PixelSurface for TiledCanvas {
    fn surface_width(&self) -> u32 {
        self.width
    }

    fn surface_height(&self) -> u32 {
        self.height
    }

    #[inline(always)]
    fn read_pixel(&self, x: u32, y: u32) -> [u8; 4] {
        match &self.tiles[self.slot_index(x, y)] {
            None => DEFAULT_PIXEL,
            Some(tile) => tile.pixel_at(x, y),
        }
    }

    #[inline(always)]
    fn update_row(&mut self, x: u32, y: u32, count: u32, mut update: impl FnMut(usize, [u8; 4]) -> Option<[u8; 4]>) {
        let mut index = 0usize;
        let mut column = x;
        while index < count as usize {
            // One run never crosses a tile edge, so its tile is looked up once.
            let run = (TILE_SIZE - column % TILE_SIZE).min(count - index as u32) as usize;
            let slot = self.slot_index(column, y);
            self.dirty[slot] = true;
            match self.tiles[slot].as_mut() {
                Some(tile) => {
                    // The run is contiguous bytes in one tile row: walk them without per-pixel index math.
                    let start = tile_byte_offset(column, y);
                    let bytes = &mut tile.pixels[start..start + run * 4];
                    for (k, pixel) in bytes.chunks_exact_mut(4).enumerate() {
                        let current: [u8; 4] = [pixel[0], pixel[1], pixel[2], pixel[3]];
                        if let Some(color) = update(index + k, current) {
                            pixel.copy_from_slice(&color);
                        }
                    }
                }
                None => {
                    // Build the tile locally and attach it only if a non-default pixel is written.
                    let mut fresh: Option<Tile> = None;
                    for k in 0..run {
                        let px = column + k as u32;
                        let current = fresh.as_ref().map_or(DEFAULT_PIXEL, |tile| tile.pixel_at(px, y));
                        if let Some(color) = update(index + k, current) {
                            if color != DEFAULT_PIXEL || fresh.is_some() {
                                fresh.get_or_insert_with(|| Tile::filled(DEFAULT_PIXEL)).set_pixel_at(px, y, color);
                            }
                        }
                    }
                    self.tiles[slot] = fresh;
                }
            }
            index += run;
            column += run as u32;
        }
    }

    #[inline(always)]
    fn write_pixel(&mut self, x: u32, y: u32, color: [u8; 4]) {
        let slot = self.slot_index(x, y);
        if self.tiles[slot].is_none() {
            if color == DEFAULT_PIXEL {
                return;
            }
            self.tiles[slot] = Some(Tile::filled(DEFAULT_PIXEL));
        }
        if let Some(tile) = self.tiles[slot].as_mut() {
            tile.set_pixel_at(x, y, color);
        }
        self.dirty[slot] = true;
    }
}

/// Byte offset of pixel (x, y) inside its tile. Uses the local position within the tile.
#[inline(always)]
fn tile_byte_offset(x: u32, y: u32) -> usize {
    let local_x = (x % TILE_SIZE) as usize;
    let local_y = (y % TILE_SIZE) as usize;
    (local_y * (TILE_SIZE as usize) + local_x) * 4
}

fn read_tile_pixel(tile: &Tile, x: u32, y: u32) -> [u8; 4] {
    let idx = tile_byte_offset(x, y);
    [
        tile.pixels[idx],
        tile.pixels[idx + 1],
        tile.pixels[idx + 2],
        tile.pixels[idx + 3],
    ]
}

fn write_tile_pixel(tile: &mut Tile, x: u32, y: u32, color: [u8; 4]) {
    let idx = tile_byte_offset(x, y);
    tile.pixels[idx..idx + 4].copy_from_slice(&color);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_canvas_reads_transparent_and_allocates_nothing() {
        let canvas = TiledCanvas::new(130, 70);
        assert_eq!(canvas.get_pixel(0, 0), Some([0, 0, 0, 0]));
        assert_eq!(canvas.get_pixel(129, 69), Some([0, 0, 0, 0]));
        assert_eq!(canvas.allocated_tile_count(), 0);
        assert_eq!(canvas.allocated_bytes(), 0);
    }

    #[test]
    fn zero_size_canvas_has_no_pixels() {
        let mut canvas = TiledCanvas::new(0, 0);
        assert_eq!(canvas.get_pixel(0, 0), None);
        assert!(!canvas.set_pixel(0, 0, [1, 2, 3, 4]));
        assert_eq!(canvas.to_flat().buffer.len(), 0);
    }

    #[test]
    fn out_of_range_coordinates_are_rejected() {
        let mut canvas = TiledCanvas::new(100, 50);
        assert_eq!(canvas.get_pixel(100, 0), None);
        assert_eq!(canvas.get_pixel(0, 50), None);
        assert_eq!(canvas.get_pixel(u32::MAX, u32::MAX), None);
        assert!(!canvas.set_pixel(100, 0, [9, 9, 9, 9]));
        assert!(!canvas.set_pixel(0, 50, [9, 9, 9, 9]));
        assert_eq!(canvas.allocated_tile_count(), 0);
    }

    #[test]
    fn default_color_write_does_not_allocate() {
        let mut canvas = TiledCanvas::new(64, 64);
        assert!(canvas.set_pixel(3, 3, [0, 0, 0, 0]));
        assert_eq!(canvas.allocated_tile_count(), 0);
    }

    #[test]
    fn tile_boundary_pixels_land_in_correct_tiles() {
        let mut canvas = TiledCanvas::new(130, 130);
        assert!(canvas.set_pixel(63, 63, [1, 1, 1, 255]));
        assert!(canvas.set_pixel(64, 63, [2, 2, 2, 255]));
        assert!(canvas.set_pixel(63, 64, [3, 3, 3, 255]));
        assert!(canvas.set_pixel(129, 129, [4, 4, 4, 255]));
        assert_eq!(canvas.get_pixel(63, 63), Some([1, 1, 1, 255]));
        assert_eq!(canvas.get_pixel(64, 63), Some([2, 2, 2, 255]));
        assert_eq!(canvas.get_pixel(63, 64), Some([3, 3, 3, 255]));
        assert_eq!(canvas.get_pixel(129, 129), Some([4, 4, 4, 255]));
        assert_eq!(canvas.get_pixel(64, 64), Some([0, 0, 0, 0]));
        assert_eq!(canvas.allocated_tile_count(), 4);
        assert_eq!(canvas.allocated_bytes(), 4 * TILE_BYTES);
    }

    #[test]
    fn non_multiple_of_tile_size_matches_canvas_view() {
        let (w, h) = (97u32, 65u32);
        let mut tiled = TiledCanvas::new(w, h);
        let mut flat = CanvasView::with_color(w, h, [0, 0, 0, 0]);
        for &(x, y, c) in &[
            (0u32, 0u32, [10u8, 20, 30, 40]),
            (96, 64, [50, 60, 70, 80]),
            (70, 10, [1, 2, 3, 4]),
            (5, 60, [0, 0, 0, 0]),
        ] {
            assert_eq!(tiled.set_pixel(x, y, c), flat.set_pixel(x, y, c));
        }
        assert_eq!(tiled.to_flat(), flat);
        assert_eq!(tiled.to_flat().buffer, flat.buffer);
    }

    #[test]
    fn get_pixel_matches_canvas_view_everywhere() {
        let (w, h) = (70u32, 3u32);
        let mut tiled = TiledCanvas::new(w, h);
        let mut flat = CanvasView::with_color(w, h, [0, 0, 0, 0]);
        for x in 0..w {
            let c = [x as u8, 255 - x as u8, 7, 128];
            tiled.set_pixel(x, 2, c);
            flat.set_pixel(x, 2, c);
        }
        for y in 0..h {
            for x in 0..w {
                assert_eq!(tiled.get_pixel(x, y), flat.get_pixel(x, y));
            }
        }
    }

    #[test]
    fn run_in_tile_matches_per_pixel_reads_inside_one_tile() {
        let mut canvas = TiledCanvas::new(200, 130);
        for x in 0..200u32 {
            canvas.set_pixel(x, 70, [x as u8, 1, 2, 255]);
        }
        for &(x, count) in &[(0u32, 64u32), (60, 4), (63, 1), (64, 64), (128, 64), (136, 3)] {
            let run = canvas.run_in_tile(x, 70, count).expect("span inside one tile");
            for index in 0..count as usize {
                assert_eq!(run.pixel(index), canvas.get_pixel(x + index as u32, 70).unwrap(), "span {x}+{count}, index {index}");
            }
        }
    }

    #[test]
    fn run_in_tile_unallocated_tile_is_transparent_without_allocating() {
        let canvas = TiledCanvas::new(200, 200);
        assert_eq!(canvas.run_in_tile(64, 64, 64), Some(TileRun::Transparent));
        assert_eq!(canvas.allocated_tile_count(), 0);
    }

    #[test]
    fn run_in_tile_rejects_empty_out_of_range_and_tile_crossing_spans() {
        let canvas = TiledCanvas::new(100, 50);
        assert_eq!(canvas.run_in_tile(0, 0, 0), None, "empty span");
        assert_eq!(canvas.run_in_tile(0, 50, 1), None, "row past the bottom");
        assert_eq!(canvas.run_in_tile(100, 0, 1), None, "column past the right edge");
        assert_eq!(canvas.run_in_tile(96, 0, 8), None, "span past the right edge");
        assert_eq!(canvas.run_in_tile(u32::MAX, 0, 1), None, "start far outside");
        assert_eq!(canvas.run_in_tile(60, 0, 8), None, "span crosses the tile edge at 64");
        assert!(canvas.run_in_tile(56, 0, 8).is_some(), "span ends exactly on the tile edge");
    }

    #[test]
    fn clear_to_default_frees_every_tile() {
        let mut canvas = TiledCanvas::new(130, 70);
        canvas.set_pixel(0, 0, [1, 2, 3, 4]);
        canvas.set_pixel(129, 69, [5, 6, 7, 8]);
        assert_eq!(canvas.allocated_tile_count(), 2);
        canvas.clear([0, 0, 0, 0]);
        assert_eq!(canvas.allocated_tile_count(), 0);
        assert_eq!(canvas.get_pixel(0, 0), Some([0, 0, 0, 0]));
        assert_eq!(canvas.get_pixel(129, 69), Some([0, 0, 0, 0]));
    }

    #[test]
    fn clear_to_color_fills_all_tiles_including_partial_edges() {
        let mut canvas = TiledCanvas::new(70, 65);
        canvas.clear([9, 8, 7, 255]);
        assert_eq!(canvas.allocated_tile_count(), 4);
        assert_eq!(canvas.to_flat(), CanvasView::with_color(70, 65, [9, 8, 7, 255]));
    }

    #[test]
    fn with_color_default_allocates_nothing_and_other_colors_match_flat() {
        assert_eq!(TiledCanvas::with_color(500, 500, [0, 0, 0, 0]).allocated_tile_count(), 0);
        let tiled = TiledCanvas::with_color(97, 65, [10, 20, 30, 40]);
        assert_eq!(tiled.to_flat(), CanvasView::with_color(97, 65, [10, 20, 30, 40]));
    }

    #[test]
    fn with_color_zero_size_has_no_tiles_or_pixels() {
        let canvas = TiledCanvas::with_color(0, 0, [1, 1, 1, 255]);
        assert_eq!(canvas.allocated_tile_count(), 0);
        assert_eq!(canvas.get_pixel(0, 0), None);
    }

    #[test]
    fn overwriting_with_default_keeps_tile_allocated_and_transparent() {
        let mut canvas = TiledCanvas::new(64, 64);
        canvas.set_pixel(1, 1, [5, 5, 5, 5]);
        assert!(canvas.set_pixel(1, 1, [0, 0, 0, 0]));
        assert_eq!(canvas.get_pixel(1, 1), Some([0, 0, 0, 0]));
        assert_eq!(canvas.allocated_tile_count(), 1);
    }
}

#[cfg(test)]
mod write_rect_tests {
    use super::*;

    fn bytes_of(w: u32, h: u32, color: [u8; 4]) -> Vec<u8> {
        (0..w * h).flat_map(|_| color).collect()
    }

    #[test]
    fn writes_a_rect_that_crosses_tile_edges() {
        let mut canvas = TiledCanvas::new(150, 130);
        let rect = bytes_of(70, 70, [9, 8, 7, 200]);
        assert!(canvas.write_rgba_rect(50, 40, 70, 70, &rect, 70 * 4));
        assert_eq!(canvas.get_pixel(50, 40), Some([9, 8, 7, 200]));
        assert_eq!(canvas.get_pixel(119, 109), Some([9, 8, 7, 200]));
        assert_eq!(canvas.get_pixel(120, 110), Some([0, 0, 0, 0]), "just past the rect is untouched");
        assert_eq!(canvas.get_pixel(49, 40), Some([0, 0, 0, 0]), "left of the rect is untouched");
    }

    #[test]
    fn padded_stride_reads_only_the_rect_bytes() {
        let mut canvas = TiledCanvas::new(8, 2);
        let mut buffer = vec![0xEEu8; 64];
        for row in 0..2usize {
            for x in 0..2usize {
                buffer[row * 32 + x * 4..row * 32 + x * 4 + 4].copy_from_slice(&[row as u8 + 1, x as u8, 3, 255]);
            }
        }
        assert!(canvas.write_rgba_rect(0, 0, 2, 2, &buffer, 32));
        assert_eq!(canvas.get_pixel(1, 1), Some([2, 1, 3, 255]));
    }

    #[test]
    fn transparent_rect_allocates_nothing() {
        let mut canvas = TiledCanvas::new(128, 128);
        assert!(canvas.write_rgba_rect(0, 0, 128, 128, &bytes_of(128, 128, [0, 0, 0, 0]), 128 * 4));
        assert_eq!(canvas.allocated_tile_count(), 0);
    }

    #[test]
    fn zero_negative_and_out_of_range_rects_write_nothing() {
        let mut canvas = TiledCanvas::new(10, 10);
        let pixels = bytes_of(10, 10, [5, 5, 5, 255]);
        assert!(!canvas.write_rgba_rect(0, 0, 0, 5, &pixels, 40), "zero width");
        assert!(!canvas.write_rgba_rect(0, 0, 5, 0, &pixels, 40), "zero height");
        assert!(!canvas.write_rgba_rect(8, 0, 5, 1, &pixels, 40), "past the right edge");
        assert!(!canvas.write_rgba_rect(0, 10, 1, 1, &pixels, 40), "past the bottom edge");
        assert!(!canvas.write_rgba_rect(0, 0, 10, 10, &pixels[..399], 40), "buffer too short");
        assert!(!canvas.write_rgba_rect(0, 0, 10, 10, &pixels, 39), "stride shorter than a row");
        assert_eq!(canvas.allocated_tile_count(), 0, "failed writes leave the canvas alone");
    }
}


#[cfg(test)]
mod dirty_tests {
    use super::*;

    #[test]
    fn a_new_canvas_has_nothing_dirty() {
        let mut canvas = TiledCanvas::new(200, 200);
        assert!(canvas.take_dirty_rects().is_empty());
    }

    #[test]
    fn a_write_marks_only_its_tile_and_take_clears_it() {
        let mut canvas = TiledCanvas::new(200, 200);
        canvas.set_pixel(70, 5, [1, 2, 3, 4]);
        assert_eq!(canvas.take_dirty_rects(), vec![[64, 0, 64, 64]]);
        assert!(canvas.take_dirty_rects().is_empty(), "take clears the flags");
    }

    #[test]
    fn default_writes_to_unallocated_tiles_are_not_dirty() {
        let mut canvas = TiledCanvas::new(128, 128);
        canvas.set_pixel(3, 3, [0, 0, 0, 0]);
        canvas.write_pixel(100, 100, [0, 0, 0, 0]);
        assert!(canvas.take_dirty_rects().is_empty());
    }

    #[test]
    fn every_write_path_marks_dirty() {
        let mut canvas = TiledCanvas::new(64, 64);
        canvas.write_pixel(1, 1, [9, 9, 9, 9]);
        canvas.take_dirty_rects();
        canvas.update_row(0, 2, 4, |_, _| Some([5, 5, 5, 5]));
        assert_eq!(canvas.take_dirty_rects(), vec![[0, 0, 64, 64]]);
        let rect = vec![7u8; 4 * 4 * 4];
        assert!(canvas.write_rgba_rect(0, 0, 4, 4, &rect, 16));
        assert_eq!(canvas.take_dirty_rects(), vec![[0, 0, 64, 64]], "a rect write marks its tile");
    }

    #[test]
    fn clear_marks_the_whole_canvas() {
        let mut canvas = TiledCanvas::new(130, 70);
        canvas.clear([0, 0, 0, 0]);
        assert_eq!(canvas.take_dirty_rects(), vec![[0, 0, 130, 64], [0, 64, 130, 6]], "edge tiles are clipped to the canvas");
        canvas.clear([1, 1, 1, 255]);
        assert_eq!(canvas.take_dirty_rects(), vec![[0, 0, 130, 64], [0, 64, 130, 6]]);
    }

    #[test]
    fn adjacent_dirty_tiles_in_a_row_merge_into_one_rect() {
        let mut canvas = TiledCanvas::new(256, 256);
        canvas.set_pixel(0, 0, [1, 1, 1, 1]);
        canvas.set_pixel(64, 0, [1, 1, 1, 1]);
        canvas.set_pixel(192, 0, [1, 1, 1, 1]);
        canvas.set_pixel(10, 130, [1, 1, 1, 1]);
        assert_eq!(canvas.take_dirty_rects(), vec![[0, 0, 128, 64], [192, 0, 64, 64], [0, 128, 64, 64]]);
    }

    #[test]
    fn clear_dirty_forgets_without_reporting() {
        let mut canvas = TiledCanvas::new(64, 64);
        canvas.set_pixel(1, 1, [1, 1, 1, 1]);
        canvas.clear_dirty();
        assert!(canvas.take_dirty_rects().is_empty());
    }

    #[test]
    fn copy_rect_round_trips_across_tile_edges_and_reads_transparent_tiles() {
        let mut source = TiledCanvas::new(150, 130);
        let pixels: Vec<u8> = (0..70 * 70).flat_map(|i| [i as u8, 3, 7, 255]).collect();
        assert!(source.write_rgba_rect(50, 40, 70, 70, &pixels, 70 * 4));
        let copied = source.copy_rgba_rect(50, 40, 70, 70).expect("rect in bounds");
        assert_eq!(copied, pixels);
        let empty = source.copy_rgba_rect(128, 0, 20, 20).expect("unallocated tile is still a valid rect");
        assert_eq!(empty, vec![0u8; 20 * 20 * 4]);
        assert_eq!(source.allocated_tile_count(), 4, "copying allocates nothing");
    }

    #[test]
    fn copy_rect_rejects_empty_and_out_of_range_rects() {
        let canvas = TiledCanvas::new(100, 50);
        assert_eq!(canvas.copy_rgba_rect(0, 0, 0, 5), None, "zero width");
        assert_eq!(canvas.copy_rgba_rect(0, 0, 5, 0), None, "zero height");
        assert_eq!(canvas.copy_rgba_rect(96, 0, 8, 1), None, "past the right edge");
        assert_eq!(canvas.copy_rgba_rect(0, 50, 1, 1), None, "past the bottom edge");
        assert_eq!(canvas.copy_rgba_rect(u32::MAX, 0, 2, 1), None, "overflowing start");
    }
}
