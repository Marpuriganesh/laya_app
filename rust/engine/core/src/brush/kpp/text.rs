//! Preset text that is not entirely valid UTF-8.
//!
//! Some real presets hold single Latin-1 bytes (e.g. `å` as 0xE5) in otherwise
//! UTF-8 XML. Each such byte is held in memory as a private-use stand-in, so it
//! can be written back exactly as it was.

use super::KppError;

/// Stand-in for byte `b` is `STAND_IN + b`, in the plane 16 private-use area.
const STAND_IN: u32 = 0x10_FF00;

/// Stand-ins for bytes 0x80..=0xFF. Valid input in this range would be written back as raw bytes, so it is rejected.
const RESERVED: std::ops::RangeInclusive<u32> = 0x10_FF80..=0x10_FFFF;

pub(super) fn decode(bytes: &[u8]) -> Result<String, KppError> {
    let mut text = String::with_capacity(bytes.len());
    for chunk in bytes.utf8_chunks() {
        if chunk.valid().chars().any(|character| RESERVED.contains(&u32::from(character))) {
            return Err(KppError::BadXml("text uses reserved private-use characters".into()));
        }
        text.push_str(chunk.valid());
        text.extend(chunk.invalid().iter().filter_map(|&byte| char::from_u32(STAND_IN + u32::from(byte))));
    }
    Ok(text)
}

pub(super) fn encode(text: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(text.len());
    for character in text.chars() {
        match raw_byte(character) {
            Some(byte) => bytes.push(byte),
            None => bytes.extend_from_slice(character.encode_utf8(&mut [0; 4]).as_bytes()),
        }
    }
    bytes
}

/// Readable form for the UI: stand-ins are shown as their Latin-1 characters.
pub(super) fn display(text: &str) -> String {
    text.chars().map(|character| raw_byte(character).map_or(character, char::from)).collect()
}

fn raw_byte(character: char) -> Option<u8> {
    u32::from(character).checked_sub(STAND_IN).and_then(|offset| u8::try_from(offset).ok()).filter(|byte| !byte.is_ascii())
}
