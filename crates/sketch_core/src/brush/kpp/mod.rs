//! Reader and writer for Krita brush presets (`.kpp`).
//!
//! A `.kpp` is a PNG thumbnail with the preset XML in a text chunk. Saving keeps
//! the original XML and replaces only the values that changed, so settings this
//! app does not understand survive untouched.

mod pattern_md5;
mod png;
mod read;
mod settings;
mod splice;
mod text;
mod write;

#[cfg(test)]
mod tests;

pub use pattern_md5::krita_pattern_md5;
pub use settings::{is_known_sensor_id, CurveOption, CurvePoint, ImageTipAttributes, KppSettings, OptionKind, Sensor, SpacingPair, Texture, Tip, TipShape, KRITA_SENSOR_IDS};

/// Why a `.kpp` could not be read or written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KppError {
    NotPng,
    Truncated,
    MissingPreset,
    BadCompression,
    BadXml(String),
}

impl std::fmt::Display for KppError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotPng => write!(formatter, "not a PNG file"),
            Self::Truncated => write!(formatter, "file is truncated"),
            Self::MissingPreset => write!(formatter, "no brush preset inside the PNG"),
            Self::BadCompression => write!(formatter, "preset data could not be decompressed"),
            Self::BadXml(reason) => write!(formatter, "invalid preset XML: {reason}"),
        }
    }
}

impl std::error::Error for KppError {}

/// One loaded preset file: the PNG chunks plus the preset XML.
#[derive(Debug, Clone)]
pub struct KppDocument {
    png: png::PresetPng,
    xml: String,
}

impl KppDocument {
    pub fn parse(bytes: &[u8]) -> Result<Self, KppError> {
        let (png, xml) = png::PresetPng::parse(bytes)?;
        splice::parse_xml(&xml)?;
        Ok(Self { png, xml })
    }

    /// The preset XML. Bytes that are not UTF-8 appear as private-use characters.
    pub fn xml(&self) -> &str {
        &self.xml
    }

    /// Both spacing values of the tip, whichever one is in use.
    pub fn spacing_pair(&self) -> SpacingPair {
        match splice::parse_xml(&self.xml) {
            Ok(document) => read::read_spacing_pair(&document),
            Err(_) => SpacingPair::default(),
        }
    }

    /// The settings this app understands.
    pub fn settings(&self) -> Result<KppSettings, KppError> {
        Ok(read::read_settings(&splice::parse_xml(&self.xml)?))
    }

    /// Writes the fields of `settings` that differ from the current ones.
    pub fn apply(&mut self, settings: &KppSettings) -> Result<(), KppError> {
        let document = splice::parse_xml(&self.xml)?;
        let current = read::read_settings(&document);
        self.xml = write::apply_changes(&self.xml, &document, &current, settings)?;
        Ok(())
    }

    /// A copy of the `.kpp` bytes `template` with its preset XML replaced by `xml` and the PNG chunks kept.
    /// Lets tests build presets the editor does not write, such as shared curves.
    pub fn with_xml(template: &[u8], xml: &str) -> Result<Vec<u8>, KppError> {
        let (png, _) = png::PresetPng::parse(template)?;
        splice::parse_xml(xml)?;
        Ok(png.write(xml))
    }

    /// Serializes back to `.kpp`. An unchanged document returns its original bytes.
    pub fn to_bytes(&self) -> Vec<u8> {
        self.png.write(&self.xml)
    }
}
