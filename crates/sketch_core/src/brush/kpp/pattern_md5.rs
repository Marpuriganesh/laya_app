//! The `Texture/Pattern/PatternMD5` value Krita writes beside a pattern file name.
//!
//! Krita stores the MD5 digest of the pattern file, base64-encoded, and then base64-encodes that text again. Only the
//! text is kept in the preset, so this module computes the digest and the two encodings itself.

/// Per-round shift amounts of MD5 (RFC 1321).
const SHIFTS: [u32; 64] = [
    7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, //
    5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, //
    4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, //
    6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
];

/// `K[i] = floor(|sin(i + 1)| * 2^32)` (RFC 1321). Computed here rather than typed in, so each constant is checked by its formula.
fn constants() -> [u32; 64] {
    let mut table = [0u32; 64];
    for (index, slot) in table.iter_mut().enumerate() {
        *slot = ((index as f64 + 1.0).sin().abs() * 4_294_967_296.0) as u32;
    }
    table
}

/// The 16-byte MD5 digest of `input`.
pub fn md5_digest(input: &[u8]) -> [u8; 16] {
    let table = constants();
    let (mut a0, mut b0, mut c0, mut d0) = (0x6745_2301u32, 0xefcd_ab89u32, 0x98ba_dcfeu32, 0x1032_5476u32);
    for block in padded(input).chunks_exact(64) {
        let words: Vec<u32> = block.chunks_exact(4).map(|bytes| u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])).collect();
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for round in 0..64 {
            let (mixed, word_index) = round_function(round, b, c, d);
            let mixed = mixed.wrapping_add(a).wrapping_add(table[round]).wrapping_add(words[word_index]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(mixed.rotate_left(SHIFTS[round]));
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }
    let mut digest = [0u8; 16];
    for (index, word) in [a0, b0, c0, d0].into_iter().enumerate() {
        digest[index * 4..index * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
    digest
}

/// The MD5 round function and the message word it uses, for round `round` of 0 to 63.
fn round_function(round: usize, b: u32, c: u32, d: u32) -> (u32, usize) {
    match round / 16 {
        0 => ((b & c) | (!b & d), round),
        1 => ((d & b) | (!d & c), (5 * round + 1) % 16),
        2 => (b ^ c ^ d, (3 * round + 5) % 16),
        _ => (c ^ (b | !d), (7 * round) % 16),
    }
}

/// The message with its padding: a 0x80 byte, zeros, then the bit length as 64 little-endian bits.
fn padded(input: &[u8]) -> Vec<u8> {
    let mut message = input.to_vec();
    let bit_length = (input.len() as u64).wrapping_mul(8);
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&bit_length.to_le_bytes());
    message
}

/// Standard base64 (RFC 4648) with `=` padding.
pub fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for group in bytes.chunks(3) {
        let b0 = group[0] as u32;
        let b1 = group.get(1).copied().unwrap_or(0) as u32;
        let b2 = group.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        for index in 0..4 {
            if index <= group.len() {
                text.push(ALPHABET[((triple >> (18 - 6 * index)) & 63) as usize] as char);
            } else {
                text.push('=');
            }
        }
    }
    text
}

/// The `PatternMD5` text of a pattern file: base64 of the base64 of its MD5 digest.
pub fn krita_pattern_md5(pattern_bytes: &[u8]) -> String {
    base64_encode(base64_encode(&md5_digest(pattern_bytes)).as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn md5_matches_the_rfc_vectors() {
        assert_eq!(hex(&md5_digest(b"")), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(hex(&md5_digest(b"abc")), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(hex(&md5_digest(b"The quick brown fox jumps over the lazy dog")), "9e107d9d372bb6826bd81d3542a419d6");
    }

    #[test]
    fn md5_handles_a_message_that_needs_two_blocks() {
        let long = vec![b'a'; 100];
        assert_eq!(hex(&md5_digest(&long)), "36a92cc94a9e0fa21f625f8bfb007adf");
    }

    #[test]
    fn base64_matches_rfc_vectors_and_padding() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn pattern_md5_is_base64_of_base64_of_the_digest() {
        assert_eq!(krita_pattern_md5(b"abc"), "a0FGUW1EelNUN0RXbGo5OUtPRi9jZz09");
        assert_eq!(krita_pattern_md5(b""), "MUIyTTJZOEFzZ1RwZ0FtWTdQaENmZz09");
    }

    #[test]
    fn pattern_md5_matches_the_value_krita_stored_for_sand_fine() {
        // Sand_fine.png (Krita 4 default bundle) has MD5 d15b10533b17a96bf75dc6ae82a2d543, and its preset stores this text.
        let digest: [u8; 16] = [209, 91, 16, 83, 59, 23, 169, 107, 247, 93, 198, 174, 130, 162, 213, 67];
        assert_eq!(base64_encode(base64_encode(&digest).as_bytes()), "MFZzUVV6c1hxV3YzWGNhdWdxTFZRdz09");
    }
}
