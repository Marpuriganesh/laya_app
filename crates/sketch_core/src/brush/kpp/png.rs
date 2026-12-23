//! Just enough PNG to find and replace the `preset` text chunk.

use super::{KppError, text};
use flate2::{Compression, Crc, read::ZlibDecoder, write::ZlibEncoder};
use std::io::{Read, Write};

const SIGNATURE: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];
const KEYWORD: &[u8] = b"preset";
/// Upper bound for decompressed XML (embedded tips and patterns included), so a
/// hostile file cannot exhaust memory.
const MAX_XML_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone)]
pub(super) struct PresetPng {
    original: Vec<u8>,
    original_xml: String,
    /// Byte range of the whole preset chunk (length, type, data, CRC).
    chunk_start: usize,
    chunk_end: usize,
    chunk_type: [u8; 4],
}

impl PresetPng {
    pub fn parse(bytes: &[u8]) -> Result<(Self, String), KppError> {
        if !bytes.starts_with(&SIGNATURE) {
            return Err(KppError::NotPng);
        }
        let mut start = SIGNATURE.len();
        while start < bytes.len() {
            let header = bytes.get(start..start + 8).ok_or(KppError::Truncated)?;
            let length = u32::from_be_bytes(header[..4].try_into().unwrap()) as usize;
            let chunk_type: [u8; 4] = header[4..].try_into().unwrap();
            let end = start.saturating_add(12).saturating_add(length);
            let data = bytes.get(start + 8..end.saturating_sub(4)).ok_or(KppError::Truncated)?;
            if end > bytes.len() {
                return Err(KppError::Truncated);
            }
            if let Some(xml) = decode_preset(&chunk_type, data)? {
                let png = Self {
                    original: bytes.to_vec(),
                    original_xml: xml.clone(),
                    chunk_start: start,
                    chunk_end: end,
                    chunk_type,
                };
                return Ok((png, xml));
            }
            start = end;
        }
        Err(KppError::MissingPreset)
    }

    pub fn write(&self, xml: &str) -> Vec<u8> {
        if xml == self.original_xml {
            return self.original.clone();
        }
        let mut output = self.original[..self.chunk_start].to_vec();
        append_chunk(&mut output, &self.chunk_type, &encode_preset(&self.chunk_type, xml));
        output.extend_from_slice(&self.original[self.chunk_end..]);
        output
    }
}

/// Returns the XML if this chunk is the preset text chunk.
fn decode_preset(chunk_type: &[u8; 4], data: &[u8]) -> Result<Option<String>, KppError> {
    if !matches!(chunk_type, b"tEXt" | b"zTXt" | b"iTXt") {
        return Ok(None);
    }
    let Some(rest) = data.strip_prefix(KEYWORD).and_then(|rest| rest.strip_prefix(&[0])) else {
        return Ok(None);
    };
    let raw = match chunk_type {
        b"tEXt" => rest.to_vec(),
        // zTXt: compression method byte, then zlib data.
        b"zTXt" => inflate(rest.get(1..).ok_or(KppError::Truncated)?)?,
        // iTXt: compressed flag, method, language\0, translated keyword\0, text.
        _ => {
            let compressed = *rest.first().ok_or(KppError::Truncated)? == 1;
            let fields = rest.get(2..).ok_or(KppError::Truncated)?;
            let body = fields.splitn(3, |&byte| byte == 0).nth(2).ok_or(KppError::Truncated)?;
            if compressed { inflate(body)? } else { body.to_vec() }
        }
    };
    Ok(Some(text::decode(&raw)?))
}

fn encode_preset(chunk_type: &[u8; 4], xml: &str) -> Vec<u8> {
    let xml = text::encode(xml);
    let mut data = KEYWORD.to_vec();
    data.push(0);
    match chunk_type {
        b"tEXt" => data.extend(xml),
        b"zTXt" => {
            data.push(0);
            data.extend(deflate(&xml));
        }
        // Uncompressed iTXt with empty language and translated keyword.
        _ => {
            data.extend_from_slice(&[0, 0, 0, 0]);
            data.extend(xml);
        }
    }
    data
}

pub(super) fn append_chunk(output: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) {
    output.extend_from_slice(&(data.len() as u32).to_be_bytes());
    output.extend_from_slice(chunk_type);
    output.extend_from_slice(data);
    let mut crc = Crc::new();
    crc.update(chunk_type);
    crc.update(data);
    output.extend_from_slice(&crc.sum().to_be_bytes());
}

fn inflate(data: &[u8]) -> Result<Vec<u8>, KppError> {
    let mut output = Vec::new();
    ZlibDecoder::new(data)
        .take(MAX_XML_BYTES)
        .read_to_end(&mut output)
        .map_err(|_| KppError::BadCompression)?;
    Ok(output)
}

fn deflate(data: &[u8]) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    // Writing into a Vec cannot fail.
    encoder.write_all(data).expect("compress into memory");
    encoder.finish().expect("compress into memory")
}
