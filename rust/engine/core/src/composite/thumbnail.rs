//! Layer thumbnails: a layer (or its mask) area-averaged down to a small RGBA image of the whole canvas.
//!
//! The source is read tile by tile, so unallocated tiles are skipped without touching pixel memory. Each output pixel
//! averages the source pixels under it in premultiplied alpha, so transparent pixels do not darken the colour of
//! painted ones. The result is returned as straight (non-premultiplied) RGBA, ready for an image display.

use crate::brush::canvas::CanvasView;
use crate::brush::tiled_canvas::{TileRun, TiledCanvas, TILE_SIZE};
use crate::composite::layer::Layer;

/// A thumbnail as straight RGBA8, row-major, `width * height * 4` bytes. Empty when either side is zero.
#[derive(Debug, Clone, PartialEq)]
pub struct Thumbnail {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Read access to source rows in spans that never cross a tile edge.
trait SpanSource {
    /// `count` pixels of row `y` from column `x`, or None when the span is not readable.
    fn span(&self, x: u32, y: u32, count: u32) -> Option<TileRun<'_>>;
}

impl SpanSource for TiledCanvas {
    fn span(&self, x: u32, y: u32, count: u32) -> Option<TileRun<'_>> {
        self.run_in_tile(x, y, count)
    }
}

impl SpanSource for CanvasView {
    fn span(&self, x: u32, y: u32, count: u32) -> Option<TileRun<'_>> {
        if count == 0 || x >= self.width || y >= self.height || x + count > self.width {
            return None;
        }
        let start = y as usize * self.stride + x as usize * 4;
        self.buffer.get(start..start + count as usize * 4).map(TileRun::Bytes)
    }
}

/// Output size for a `src_width` x `src_height` source fitted into a `max_edge` box, keeping aspect ratio.
/// Never enlarges: a source that already fits keeps its size. Zero inputs give `(0, 0)`.
pub fn fit_box(src_width: u32, src_height: u32, max_edge: u32) -> (u32, u32) {
    if src_width == 0 || src_height == 0 || max_edge == 0 {
        return (0, 0);
    }
    let longest = src_width.max(src_height);
    if longest <= max_edge {
        return (src_width, src_height);
    }
    // Integer rounding to nearest, done in u64 so a huge source or edge cannot overflow.
    let scale = |side: u32| -> u32 {
        let scaled = (u64::from(side) * u64::from(max_edge) + u64::from(longest) / 2) / u64::from(longest);
        scaled.clamp(1, u64::from(max_edge)) as u32
    };
    (scale(src_width), scale(src_height))
}

/// Thumbnail of a layer's pixels, fitted into a `max_edge` box. Zero `max_edge` gives an empty thumbnail.
pub fn layer_thumbnail(layer: &Layer, max_edge: u32) -> Thumbnail {
    area_average(&layer.buffer, layer.buffer.width, layer.buffer.height, max_edge)
}

/// Thumbnail of a layer's mask, or None when the layer has no mask.
pub fn layer_mask_thumbnail(layer: &Layer, max_edge: u32) -> Option<Thumbnail> {
    let mask = layer.mask.as_ref()?;
    Some(area_average(&mask.buffer, mask.buffer.width, mask.buffer.height, max_edge))
}

fn area_average<S: SpanSource>(source: &S, src_width: u32, src_height: u32, max_edge: u32) -> Thumbnail {
    let (out_width, out_height) = fit_box(src_width, src_height, max_edge);
    let mut rgba = vec![0u8; out_width as usize * out_height as usize * 4];
    for out_y in 0..out_height {
        for out_x in 0..out_width {
            let cell = cell_bounds(out_x, out_y, (src_width, src_height), (out_width, out_height));
            let color = average_cell(source, cell);
            let index = (out_y as usize * out_width as usize + out_x as usize) * 4;
            rgba[index..index + 4].copy_from_slice(&color);
        }
    }
    Thumbnail { width: out_width, height: out_height, rgba }
}

/// Source rect `(x0, y0, x1, y1)` (exclusive end) that output pixel `(out_x, out_y)` covers. Never empty.
fn cell_bounds(out_x: u32, out_y: u32, src: (u32, u32), out: (u32, u32)) -> (u32, u32, u32, u32) {
    let span = |index: u32, src_side: u32, out_side: u32| -> (u32, u32) {
        let start = u64::from(index) * u64::from(src_side) / u64::from(out_side);
        let end = (u64::from(index) + 1) * u64::from(src_side) / u64::from(out_side);
        (start as u32, end.max(start + 1) as u32)
    };
    let (x0, x1) = span(out_x, src.0, out.0);
    let (y0, y1) = span(out_y, src.1, out.1);
    (x0, y0, x1, y1)
}

/// Premultiplied sums over one cell, then un-premultiplied. Unallocated spans count toward the area but add nothing.
fn average_cell<S: SpanSource>(source: &S, (x0, y0, x1, y1): (u32, u32, u32, u32)) -> [u8; 4] {
    let mut sums = [0u64; 4]; // premultiplied r, g, b, and alpha
    for y in y0..y1 {
        let mut x = x0;
        while x < x1 {
            // Stop each run at the next tile edge so run_in_tile accepts it.
            let run_end = ((x / TILE_SIZE + 1) * TILE_SIZE).min(x1);
            accumulate_run(source, x, y, run_end - x, &mut sums);
            x = run_end;
        }
    }
    let count = u64::from((x1 - x0) * (y1 - y0));
    let alpha_sum = sums[3];
    if alpha_sum == 0 {
        return [0, 0, 0, 0];
    }
    // Straight colour is the alpha-weighted mean: sum(c * a) / sum(a). Alpha is the plain mean over the cell.
    let unpremultiply = |premultiplied: u64| -> u8 { ((premultiplied * 255 + alpha_sum / 2) / alpha_sum).min(255) as u8 };
    let alpha = ((alpha_sum + count / 2) / count).min(255) as u8;
    [unpremultiply(sums[0]), unpremultiply(sums[1]), unpremultiply(sums[2]), alpha]
}

fn accumulate_run<S: SpanSource>(source: &S, x: u32, y: u32, count: u32, sums: &mut [u64; 4]) {
    match source.span(x, y, count) {
        None | Some(TileRun::Transparent) => {}
        Some(TileRun::Bytes(bytes)) => {
            for pixel in bytes.chunks_exact(4) {
                let alpha = u64::from(pixel[3]);
                for channel in 0..3 {
                    sums[channel] += (u64::from(pixel[channel]) * alpha + 127) / 255;
                }
                sums[3] += alpha;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layer(width: u32, height: u32) -> Layer {
        Layer::new("l".into(), "L".into(), width, height)
    }

    #[test]
    fn fit_box_keeps_aspect_and_never_enlarges() {
        assert_eq!(fit_box(2480, 3508, 80), (57, 80));
        assert_eq!(fit_box(200, 100, 80), (80, 40));
        assert_eq!(fit_box(30, 20, 80), (30, 20));
    }

    #[test]
    fn fit_box_zero_and_oversized_inputs() {
        assert_eq!(fit_box(0, 100, 80), (0, 0));
        assert_eq!(fit_box(100, 0, 80), (0, 0));
        assert_eq!(fit_box(100, 100, 0), (0, 0));
        assert_eq!(fit_box(100, 100, u32::MAX), (100, 100));
        assert_eq!(fit_box(u32::MAX, 1, 80), (80, 1));
        assert_eq!(fit_box(u32::MAX, u32::MAX, 1), (1, 1));
    }

    #[test]
    fn empty_layer_gives_transparent_thumbnail_of_fitted_size() {
        let thumb = layer_thumbnail(&layer(200, 100), 80);
        assert_eq!((thumb.width, thumb.height), (80, 40));
        assert!(thumb.rgba.iter().all(|&byte| byte == 0));
    }

    #[test]
    fn zero_sized_or_zero_edge_layer_gives_empty_thumbnail() {
        let zero_width = layer_thumbnail(&layer(0, 10), 80);
        assert_eq!((zero_width.width, zero_width.height, zero_width.rgba.len()), (0, 0, 0));
        let zero_edge = layer_thumbnail(&layer(10, 10), 0);
        assert_eq!((zero_edge.width, zero_edge.height, zero_edge.rgba.len()), (0, 0, 0));
    }

    #[test]
    fn oversized_edge_returns_source_size_without_upscaling() {
        let mut source = layer(3, 2);
        source.set_pixel(1, 1, [9, 8, 7, 255]);
        let thumb = layer_thumbnail(&source, u32::MAX);
        assert_eq!((thumb.width, thumb.height), (3, 2));
        assert_eq!(&thumb.rgba[(1 * 3 + 1) * 4..(1 * 3 + 1) * 4 + 4], &[9, 8, 7, 255]);
    }

    #[test]
    fn opaque_pixel_averages_with_transparent_neighbours_in_alpha() {
        // 2x2 source, one opaque red pixel, scaled to 1x1: alpha is 255 / 4, colour stays pure red.
        let mut source = layer(2, 2);
        source.set_pixel(0, 0, [255, 0, 0, 255]);
        let thumb = layer_thumbnail(&source, 1);
        assert_eq!((thumb.width, thumb.height), (1, 1));
        assert_eq!(thumb.rgba, vec![255, 0, 0, 64]);
    }

    #[test]
    fn transparent_pixels_do_not_darken_the_colour() {
        // Half-transparent white beside an empty pixel: straight colour is still white.
        let mut source = layer(2, 1);
        source.set_pixel(0, 0, [255, 255, 255, 128]);
        let thumb = layer_thumbnail(&source, 1);
        assert_eq!(thumb.rgba, vec![255, 255, 255, 64]);
    }

    #[test]
    fn colour_is_alpha_weighted_not_plain_mean() {
        // Opaque black and faint white averaged: the straight colour leans to the opaque pixel.
        let mut source = layer(2, 1);
        source.set_pixel(0, 0, [0, 0, 0, 255]);
        source.set_pixel(1, 0, [255, 255, 255, 51]);
        let thumb = layer_thumbnail(&source, 1);
        // sum(c*a)/sum(a) = (255*51/255) / (255 + 51) * 255 = 42.5 -> 43 after rounding.
        assert_eq!(thumb.rgba[0], 43);
        assert_eq!(thumb.rgba[3], 153);
    }

    #[test]
    fn painted_pixels_across_a_tile_edge_are_found() {
        // Pixel columns 63 and 64 sit in two different tiles; both must reach the thumbnail.
        let mut source = layer(130, 1);
        source.set_pixel(63, 0, [10, 20, 30, 255]);
        source.set_pixel(64, 0, [10, 20, 30, 255]);
        let thumb = layer_thumbnail(&source, 130);
        assert_eq!(thumb.rgba[63 * 4 + 3], 255);
        assert_eq!(thumb.rgba[64 * 4 + 3], 255);
        assert_eq!(thumb.rgba[62 * 4 + 3], 0);
    }

    #[test]
    fn mask_thumbnail_reads_the_mask_and_is_none_without_one() {
        let mut source = layer(4, 4);
        assert!(layer_mask_thumbnail(&source, 4).is_none());
        source.add_mask();
        let mask = source.mask.as_mut().unwrap();
        mask.buffer.set_pixel(0, 0, [0, 0, 0, 255]);
        let thumb = layer_mask_thumbnail(&source, 4).expect("mask present");
        assert_eq!((thumb.width, thumb.height), (4, 4));
        assert_eq!(&thumb.rgba[0..4], &[0, 0, 0, 255]);
        assert_eq!(&thumb.rgba[4..8], &[255, 255, 255, 255]);
    }

    #[test]
    fn mask_thumbnail_handles_zero_edge() {
        let mut source = layer(4, 4);
        source.add_mask();
        let thumb = layer_mask_thumbnail(&source, 0).expect("mask present");
        assert!(thumb.rgba.is_empty());
    }
}
