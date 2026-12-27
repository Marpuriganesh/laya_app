//! PNG previews of a preset's predefined tip and texture pattern for the read-only Brush Studio.
//! Decoding is sketch_core's (`decode_tip_file`, `decode_pattern_file`); this file only encodes the result as PNG.

use sketch_core::brush::preset_load::{decode_pattern_file, decode_tip_file};
use sketch_core::brush::texture::PatternData;
use sketch_core::brush::tip::PredefinedTipData;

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

/// Grayscale PNG of a pattern's luminance bytes.
pub fn pattern_png(pattern: &PatternData) -> Result<Vec<u8>, String> {
    encode_png(pattern.width, pattern.height, png::ColorType::Grayscale, &pattern.bytes)
}

/// Each mask byte becomes one RGBA pixel: ink colour with the mask value as alpha.
fn mask_to_rgba(mask: &[u8]) -> Vec<u8> {
    mask.iter().flat_map(|&alpha| [MASK_INK_RGB[0], MASK_INK_RGB[1], MASK_INK_RGB[2], alpha]).collect()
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
}
