//! Conversion between Plato's EPUB byte offsets and protocol positions.
//!
//! A protocol position is (spine index, fraction of that spine document's text).
//! Text count rule (approximate, see the design spec): walk the parsed XHTML, skipping
//! `<head>`, `<script>` and `<style>`; count the Unicode code points of text nodes, with an
//! entity (`&amp;`) counting as one, runs of ASCII whitespace collapsed to one space (leading
//! whitespace not counted), and one separator at the start of each block element (or
//! anonymous block wrapping stray inlines), collapsed with adjacent whitespace.

use crate::document::epub::EpubDocument;
use crate::document::html::dom::{NodeData, NodeRef};
use crate::document::html::xml::XmlParser;
use crate::reader_hub::domain::types::Position;

pub fn to_protocol(doc: &mut EpubDocument, version: &str, offset: usize) -> Option<Position> {
    let (spine, start) = doc.vertebra_coordinates(offset)?;
    let (_, source) = doc.spine_source(spine)?;
    let units = text_units(&source);
    let before = units.partition_point(|&b| b < offset - start);
    let fraction = if units.is_empty() { 0.0 } else { before as f64 / units.len() as f64 };
    Some(Position { format: 1, file: version.to_string(), spine, fraction, approximate: true })
}

/// None for a position in another format than 1, the only one this client reads.
pub fn to_native(doc: &mut EpubDocument, pos: &Position) -> Option<usize> {
    if pos.format != 1 {
        return None;
    }
    let (start, source) = doc.spine_source(pos.spine)?;
    let units = text_units(&source);
    let Some(last) = units.len().checked_sub(1) else { return Some(start) };
    let index = (pos.fraction.clamp(0.0, 1.0) * units.len() as f64).round() as usize;
    Some(start + units[index.min(last)])
}

/// Byte offset in `source` of each counted text unit, in increasing order.
fn text_units(source: &str) -> Vec<usize> {
    let mut tree = XmlParser::new(source).parse();
    tree.wrap_lost_inlines();
    let mut units = Vec::new();
    let mut after_space = true;
    walk(tree.root(), &mut units, &mut after_space);
    units
}

fn walk(node: NodeRef, units: &mut Vec<usize>, after_space: &mut bool) {
    match node.data() {
        NodeData::Element(e) if matches!(e.name.as_str(), "head" | "script" | "style") => return,
        NodeData::Text(t) | NodeData::Whitespace(t) => {
            let mut chars = t.text.char_indices();
            while let Some((i, c)) = chars.next() {
                if c.is_ascii_whitespace() {
                    if !*after_space {
                        units.push(t.offset + i);
                        *after_space = true;
                    }
                    continue;
                }
                // The XML parser leaves entities encoded: `&amp;` is one code point.
                if c == '&' {
                    let entity = t.text[i..].find(';')
                                  .filter(|&end| end <= 10 && !t.text[i..i+end].contains(char::is_whitespace));
                    if let Some(end) = entity {
                        chars.nth(end - 1);
                    }
                }
                units.push(t.offset + i);
                *after_space = false;
            }
            return;
        },
        _ => {},
    }
    if node.is_block() && !*after_space {
        units.push(node.offset());
        *after_space = true;
    }
    for child in node.children() {
        walk(child, units, after_space);
    }
}

#[cfg(test)]
mod tests {
    use super::text_units;

    #[test]
    fn counts_text_per_rule() {
        let source = "<html><head><title>no</title></head><body>\n  <p>a \n b</p><p>c&amp;</p><script>no</script>d</body></html>";
        // "a b" + separator + "c&" + separator (wrapper around "d") + "d"
        assert_eq!(text_units(source).len(), 8);
    }
}
