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
    /// Creates a tile filled with the default (transparent) color.
    fn new_default() -> Self {
        let mut pixels = vec![0u8; TILE_BYTES];
        for pixel in pixels.chunks_exact_mut(4) {
            pixel.copy_from_slice(&DEFAULT_PIXEL);
        }
        Self { pixels }
    }
}

/// Sparse RGBA8 canvas of `width` x `height` pixels split into 64x64 tiles.
#[derive(Debug, Clone, PartialEq)]
pub struct TiledCanvas {
    pub width: u32,
    pub height: u32,
    tiles_x: u32,
    tiles_y: u32,
    tiles: Vec<Option<Tile>>,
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
        }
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
            self.tiles[slot] = Some(Tile::new_default());
        }
        if let Some(tile) = self.tiles[slot].as_mut() {
            write_tile_pixel(tile, x, y, color);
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

    fn read_pixel(&self, x: u32, y: u32) -> [u8; 4] {
        self.get_pixel(x, y).unwrap_or(DEFAULT_PIXEL)
    }

    fn write_pixel(&mut self, x: u32, y: u32, color: [u8; 4]) {
        self.set_pixel(x, y, color);
    }
}

/// Byte offset of pixel (x, y) inside its tile. Uses the local position within the tile.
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
    fn overwriting_with_default_keeps_tile_allocated_and_transparent() {
        let mut canvas = TiledCanvas::new(64, 64);
        canvas.set_pixel(1, 1, [5, 5, 5, 5]);
        assert!(canvas.set_pixel(1, 1, [0, 0, 0, 0]));
        assert_eq!(canvas.get_pixel(1, 1), Some([0, 0, 0, 0]));
        assert_eq!(canvas.allocated_tile_count(), 1);
    }
}
