//! Byte-range edits on XML, so untouched content stays exactly as it was.

use super::KppError;
use roxmltree::{Document, Node, ParsingOptions};
use std::ops::Range;

pub(super) fn parse_xml(xml: &str) -> Result<Document<'_>, KppError> {
    let options = ParsingOptions { allow_dtd: true, ..ParsingOptions::default() };
    Document::parse_with_options(xml, options).map_err(|error| KppError::BadXml(error.to_string()))
}

/// The `<param name="...">` directly under the preset root.
pub(super) fn find_param<'a, 'input>(document: &'a Document<'input>, name: &str) -> Option<Node<'a, 'input>> {
    document
        .root_element()
        .children()
        .find(|node| node.has_tag_name("param") && node.attribute("name") == Some(name))
}

pub(super) fn param_text(document: &Document, name: &str) -> Option<String> {
    let node = find_param(document, name)?;
    let text: String = node.children().filter_map(|child| child.text()).collect();
    Some(text.trim().to_string())
}

/// Collects edits against one parsed document and applies them in a single pass.
pub(super) struct Editor<'a, 'input> {
    xml: &'input str,
    document: &'a Document<'input>,
    edits: Vec<Edit>,
}

struct Edit {
    /// What is being set. Setting it again replaces the earlier edit.
    key: String,
    range: Range<usize>,
    replacement: String,
}

impl<'a, 'input> Editor<'a, 'input> {
    pub fn new(xml: &'input str, document: &'a Document<'input>) -> Self {
        Self { xml, document, edits: Vec::new() }
    }

    /// Replaces (or appends) a parameter. `internal` follows Krita's `type`
    /// attribute for numbers and booleans; other values are wrapped in CDATA.
    pub fn set_param(&mut self, name: &str, value: &str, internal: bool) -> Result<(), KppError> {
        self.set_typed_param(name, if internal { "internal" } else { "string" }, value)
    }

    /// Replaces (or appends) a parameter with Krita's `type` attribute, e.g. `bytearray` for `PatternMD5`.
    /// Only `internal` is written unwrapped; every other type is CDATA, which is how Krita writes strings.
    pub fn set_typed_param(&mut self, name: &str, kind: &str, value: &str) -> Result<(), KppError> {
        // "]]>" would close the CDATA section early, so split it across two sections.
        let body = if kind == "internal" || kind == "bytearray" {
            escape(value)
        } else {
            format!("<![CDATA[{}]]>", value.replace("]]>", "]]]]><![CDATA[>"))
        };
        let element = format!("<param name=\"{}\" type=\"{kind}\">{body}</param>", escape(name));
        let range = match find_param(self.document, name) {
            Some(node) => node.range(),
            None => {
                let end = closing_tag_start(self.xml, self.document.root_element())?;
                end..end
            }
        };
        self.push(format!("param {name}"), range, element);
        Ok(())
    }

    /// Replaces (or adds) one attribute on the root element.
    pub fn set_root_attribute(&mut self, name: &str, value: &str) {
        self.set_attribute(self.document.root_element(), name, value);
    }

    /// Replaces (or adds) one attribute on the first element named `tag`, if any.
    pub fn set_element_attribute(&mut self, tag: &str, name: &str, value: &str) {
        if let Some(node) = self.document.descendants().find(|node| node.has_tag_name(tag)) {
            self.set_attribute(node, name, value);
        }
    }

    fn set_attribute(&mut self, node: Node, name: &str, value: &str) {
        let tag = node.tag_name().name();
        let key = format!("attribute {tag} {name}");
        match node.attribute_node(name) {
            Some(attribute) => self.push(key, attribute.range_value(), escape(value)),
            None => {
                let after_tag_name = node.range().start + 1 + tag.len();
                let added = format!(" {name}=\"{}\"", escape(value));
                self.push(key, after_tag_name..after_tag_name, added);
            }
        }
    }

    fn push(&mut self, key: String, range: Range<usize>, replacement: String) {
        self.edits.retain(|edit| edit.key != key);
        self.edits.push(Edit { key, range, replacement });
    }

    /// The XML with every edit applied; bytes outside the edits are copied as is.
    pub fn finish(mut self) -> String {
        // Stable sort: insertions at the same position keep the order they were made in.
        self.edits.sort_by_key(|edit| edit.range.start);
        let mut output = String::with_capacity(self.xml.len());
        let mut copied = 0;
        for edit in &self.edits {
            output.push_str(&self.xml[copied..edit.range.start]);
            output.push_str(&edit.replacement);
            copied = edit.range.end;
        }
        output.push_str(&self.xml[copied..]);
        output
    }
}

fn closing_tag_start(xml: &str, node: Node) -> Result<usize, KppError> {
    xml[node.range()]
        .rfind("</")
        .map(|offset| node.range().start + offset)
        .ok_or_else(|| KppError::BadXml("preset element is empty".into()))
}

pub(super) fn escape(value: &str) -> String {
    // Line breaks and tabs become spaces when read back as attribute values, so they are written as character references.
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\n', "&#10;")
        .replace('\r', "&#13;")
        .replace('\t', "&#9;")
}
