//! PNG previews of a preset's predefined tip and texture pattern for the read-only Brush Studio.
//! Decoding is sketch_core's (`decode_tip_file`, `decode_pattern_file`); this file only encodes the result as PNG.

use sketch_core::brush::kpp::{Tip, TipShape};
use sketch_core::brush::krita_mask::AutoMask;
use sketch_core::brush::preset_load::{decode_pattern_file, decode_tip_file, engine_auto_mask};
use sketch_core::brush::texture::PatternData;
use sketch_core::brush::tip::PredefinedTipData;

/// Side of the square auto-tip preview, in pixels.
const AUTO_PREVIEW_SIZE: u32 = 96;
/// Radius of the preview shape as a fraction of half the preview side, so the edge never touches the border.
const AUTO_PREVIEW_FILL: f32 = 0.9;

/// Ink colour shown for a tip that has only an alpha mask (no colour pixels to show).
const MASK_INK_RGB: [u8; 3] = [24, 24, 27];

/// PNG bytes of a predefined tip file. Full colour tips show their own pixels; mask-only tips show the
/// mask as alpha over a dark ink colour. Errors when the file cannot be decoded.
pub fn tip_png_for_file(file_name: &str, bytes: &[u8]) -> Result<Vec<u8>, String> {
    let tip = decode_tip_file(file_name, bytes)?;
    tip_png(&tip)
}

/// PNG bytes of a texture pattern file, as 8-bit grayscale. Errors when the file cannot be decoded.
pub fn pattern_png_for_file(file_name: &str, bytes: &[u8]) -> Result<Vec<u8>, String> {
    let pattern = decode_pattern_file(file_name, bytes)?;
    pattern_png(&pattern)
}

/// RGBA PNG for a tip: the colour pixels when the tip has them, otherwise the mask as alpha.
pub fn tip_png(tip: &PredefinedTipData) -> Result<Vec<u8>, String> {
    let rgba = match &tip.color_data {
        Some(color) => color.clone(),
        None => mask_to_rgba(&tip.mask),
    };
    encode_png(tip.width, tip.height, png::ColorType::Rgba, &rgba)
}

/// RGBA PNG of an auto tip's shape, drawn with the same mask generator the engine uses (`krita_mask`). The size is
/// not shown (the Size field does that), so the shape is fitted into the preview. Errors for a predefined tip.
pub fn auto_tip_png(tip: &Tip) -> Result<Vec<u8>, String> {
    let TipShape::Auto { hfade, ratio, mask_id, antialias, .. } = &tip.shape else {
        return Err("only an auto tip has a generated preview".to_string());
    };
    let size = AUTO_PREVIEW_SIZE;
    let radius = AUTO_PREVIEW_FILL * size as f32 / 2.0;
    // `softness = 1 - hfade`, as the loader sets it.
    let mask = AutoMask::new(engine_auto_mask(mask_id), radius, *ratio, tip.angle, 1.0 - hfade, *antialias);
    let half = size as f32 / 2.0;
    let alphas: Vec<u8> = (0..size * size)
        .map(|index| {
            let dx = (index % size) as f32 + 0.5 - half;
            let dy = (index / size) as f32 + 0.5 - half;
            mask.alpha_at_pixel(dx, dy)
        })
        .collect();
    encode_png(size, size, png::ColorType::Rgba, &mask_to_rgba(&alphas))
}

/// Grayscale PNG of a pattern's luminance bytes.
pub fn pattern_png(pattern: &PatternData) -> Result<Vec<u8>, String> {
    encode_png(pattern.width, pattern.height, png::ColorType::Grayscale, &pattern.bytes)
}

/// Each mask byte becomes one RGBA pixel: ink colour with the mask value as alpha.
fn mask_to_rgba(mask: &[u8]) -> Vec<u8> {
    mask.iter().flat_map(|&alpha| [MASK_INK_RGB[0], MASK_INK_RGB[1], MASK_INK_RGB[2], alpha]).collect()
}

/// A PNG no larger than `max_side` on either side, for the file pickers. Nearest-neighbour sampling of an RGBA or
/// grayscale PNG as `encode_png` writes it. Errors when the bytes are not such a PNG.
pub fn thumbnail_png(png_bytes: &[u8], max_side: u32) -> Result<Vec<u8>, String> {
    let mut reader = png::Decoder::new(std::io::Cursor::new(png_bytes)).read_info().map_err(|error| error.to_string())?;
    let mut buffer = vec![0; reader.output_buffer_size().ok_or("image is too large")?];
    let frame = reader.next_frame(&mut buffer).map_err(|error| error.to_string())?;
    buffer.truncate(frame.buffer_size());
    let color = frame.color_type;
    let channels = match color {
        png::ColorType::Rgba => 4,
        png::ColorType::Grayscale => 1,
        _ => return Err("thumbnails need an RGBA or grayscale PNG".to_string()),
    };
    let (width, height) = (frame.width, frame.height);
    let scale = (width.max(height) as f32 / max_side.max(1) as f32).max(1.0);
    let (out_width, out_height) = (((width as f32 / scale) as u32).max(1), ((height as f32 / scale) as u32).max(1));
    let mut pixels = Vec::with_capacity(out_width as usize * out_height as usize * channels);
    for y in 0..out_height {
        let source_y = ((y as f32 + 0.5) * scale) as u32;
        for x in 0..out_width {
            let source_x = ((x as f32 + 0.5) * scale) as u32;
            let start = ((source_y.min(height - 1) * width + source_x.min(width - 1)) as usize) * channels;
            pixels.extend_from_slice(&buffer[start..start + channels]);
        }
    }
    encode_png(out_width, out_height, color, &pixels)
}

/// Encodes 8-bit pixels as PNG. Refuses a buffer whose length does not match the size and channel count.
fn encode_png(width: u32, height: u32, color: png::ColorType, data: &[u8]) -> Result<Vec<u8>, String> {
    let channels = match color {
        png::ColorType::Rgba => 4,
        _ => 1,
    };
    let expected = width as usize * height as usize * channels;
    if width == 0 || height == 0 || data.len() != expected {
        return Err(format!("image {width}x{height} needs {expected} bytes, got {}", data.len()));
    }
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(color);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|error| error.to_string())?;
    writer.write_image_data(data).map_err(|error| error.to_string())?;
    writer.finish().map_err(|error| error.to_string())?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Decodes PNG bytes back to (width, height, colour type, pixels) with the png crate.
    fn decode(bytes: &[u8]) -> (u32, u32, png::ColorType, Vec<u8>) {
        let mut reader = png::Decoder::new(std::io::Cursor::new(bytes)).read_info().unwrap();
        let mut buffer = vec![0; reader.output_buffer_size().unwrap()];
        let frame = reader.next_frame(&mut buffer).unwrap();
        buffer.truncate(frame.buffer_size());
        (frame.width, frame.height, frame.color_type, buffer)
    }

    fn rgba_png_2x1() -> Vec<u8> {
        encode_png(2, 1, png::ColorType::Rgba, &[10, 20, 30, 255, 40, 50, 60, 128]).unwrap()
    }

    #[test]
    fn tip_png_round_trips_colour_pixels() {
        let tip = PredefinedTipData::from_rgba(2, 1, &[10, 20, 30, 255, 40, 50, 60, 128]);
        let (width, height, color, pixels) = decode(&tip_png(&tip).unwrap());
        assert_eq!((width, height, color), (2, 1, png::ColorType::Rgba));
        assert_eq!(pixels, [10, 20, 30, 255, 40, 50, 60, 128]);
    }

    #[test]
    fn mask_only_tip_uses_mask_as_alpha_over_ink() {
        let tip = PredefinedTipData { width: 2, height: 1, mask: vec![0, 200], color_data: None };
        let (_, _, _, pixels) = decode(&tip_png(&tip).unwrap());
        assert_eq!(pixels, [24, 24, 27, 0, 24, 24, 27, 200]);
    }

    #[test]
    fn pattern_png_is_grayscale_with_same_luminance() {
        let pattern = PatternData::from_grayscale(3, 1, vec![0, 128, 255]);
        let (width, height, color, pixels) = decode(&pattern_png(&pattern).unwrap());
        assert_eq!((width, height, color), (3, 1, png::ColorType::Grayscale));
        assert_eq!(pixels, [0, 128, 255]);
    }

    #[test]
    fn tip_png_for_file_decodes_a_png_tip_by_name() {
        let (width, height, _, _) = decode(&tip_png_for_file("tip.PNG", &rgba_png_2x1()).unwrap());
        assert_eq!((width, height), (2, 1));
    }

    #[test]
    fn pattern_png_for_file_decodes_a_png_pattern_by_name() {
        let rgba = rgba_png_2x1();
        let (width, height, color, _) = decode(&pattern_png_for_file("paper.png", &rgba).unwrap());
        assert_eq!((width, height, color), (2, 1, png::ColorType::Grayscale));
    }

    #[test]
    fn unsupported_or_corrupt_files_are_errors() {
        assert!(tip_png_for_file("tip.jpg", &rgba_png_2x1()).is_err());
        assert!(tip_png_for_file("tip.png", b"not a png").is_err());
        assert!(pattern_png_for_file("paper.pat", b"short").is_err());
    }

    #[test]
    fn mismatched_or_empty_pixel_buffers_are_refused() {
        assert!(encode_png(2, 2, png::ColorType::Rgba, &[0; 4]).is_err());
        assert!(encode_png(0, 1, png::ColorType::Grayscale, &[]).is_err());
        assert!(encode_png(2, 1, png::ColorType::Grayscale, &[0, 0, 0]).is_err());
    }

    #[test]
    fn auto_tip_preview_is_a_square_rgba_shape_with_the_edge_where_the_mask_puts_it() {
        let tip = Tip {
            shape: TipShape::Auto {
                diameter: 12.0,
                ratio: 1.0,
                hfade: 1.0,
                vfade: 1.0,
                mask_id: "default".to_string(),
                shape_type: "circle".to_string(),
                antialias: false,
                spikes: 2.0,
            },
            spacing: 0.1,
            auto_spacing: false,
            angle: 0.0,
            density: 1.0,
            randomness: 0.0,
        };
        let (width, height, color, pixels) = decode(&auto_tip_png(&tip).unwrap());
        assert_eq!((width, height, color), (AUTO_PREVIEW_SIZE, AUTO_PREVIEW_SIZE, png::ColorType::Rgba));
        let alpha_at = |x: u32, y: u32| pixels[((y * width + x) * 4 + 3) as usize];
        let centre = width / 2;
        assert_eq!(alpha_at(centre, centre), 255, "the centre is inside a hard circle");
        assert_eq!(alpha_at(0, 0), 0, "the corner is outside the circle");
    }

    #[test]
    fn auto_tip_preview_refuses_a_predefined_tip() {
        let tip = Tip {
            shape: TipShape::Predefined { brush_type: "png_brush".to_string(), filename: "tip.png".to_string(), scale: 1.0, image: Default::default() },
            spacing: 0.1,
            auto_spacing: false,
            angle: 0.0,
            density: 1.0,
            randomness: 0.0,
        };
        assert!(auto_tip_png(&tip).is_err());
    }
}
