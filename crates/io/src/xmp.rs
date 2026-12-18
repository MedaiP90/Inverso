//! Small XMP packet builder: one `rdf:Description` with simple properties.

use std::fmt::Write as _;

/// Namespaces of the properties that Inverso writes.
const NAMESPACES: &str = concat!(
    "    xmlns:dc=\"http://purl.org/dc/elements/1.1/\"\n",
    "    xmlns:tiff=\"http://ns.adobe.com/tiff/1.0/\"\n",
    // The AnalogExif schema, so analog photography tools can read the film data.
    "    xmlns:AnalogExif=\"http://analogexif.sourceforge.net/ns#\"",
);

/// The properties of one XMP packet. Empty values are not written.
#[derive(Clone, Debug, Default)]
pub(crate) struct XmpProperties(String);

impl XmpProperties {
    /// Adds a simple text property, for example `tiff:Make`.
    pub(crate) fn text(&mut self, name: &str, value: &str) {
        if !value.is_empty() {
            self.push(name, &escape(value));
        }
    }

    /// Adds an ordered list with one item, for example `dc:creator`.
    pub(crate) fn sequence(&mut self, name: &str, value: &str) {
        if !value.is_empty() {
            let item = format!("<rdf:Seq><rdf:li>{}</rdf:li></rdf:Seq>", escape(value));
            self.push(name, &item);
        }
    }

    /// Adds a language alternative with the default language only, for
    /// example `dc:rights`.
    pub(crate) fn default_language(&mut self, name: &str, value: &str) {
        if !value.is_empty() {
            let item = format!(
                "<rdf:Alt><rdf:li xml:lang=\"x-default\">{}</rdf:li></rdf:Alt>",
                escape(value)
            );
            self.push(name, &item);
        }
    }

    /// The full packet, ready to embed in a file.
    pub(crate) fn packet(&self) -> String {
        format!(
            "<?xpacket begin=\"\u{FEFF}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
             <x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n\
             \x20<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n\
             \x20 <rdf:Description rdf:about=\"\"\n{NAMESPACES}>\n\
             {}\
             \x20 </rdf:Description>\n\
             \x20</rdf:RDF>\n\
             </x:xmpmeta>\n\
             <?xpacket end=\"w\"?>",
            self.0
        )
    }

    /// `content` must be escaped already.
    fn push(&mut self, name: &str, content: &str) {
        // Writing to a String cannot fail.
        let _ = writeln!(self.0, "   <{name}>{content}</{name}>");
    }
}

/// Escapes text for XML element content and attributes. Control characters
/// that XML 1.0 does not allow are removed.
fn escape(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            '\t' | '\n' | '\r' => escaped.push(character),
            _ if character.is_control() => {}
            _ => escaped.push(character),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_replaces_markup_characters_and_quotes() {
        assert_eq!(
            escape(r#"<a href="x">Tom & Jerry's</a>"#),
            "&lt;a href=&quot;x&quot;&gt;Tom &amp; Jerry&apos;s&lt;/a&gt;"
        );
    }

    #[test]
    fn escape_keeps_non_ascii_and_drops_invalid_control_characters() {
        assert_eq!(
            escape("Ilford Delta 3200 – Zürich 東京"),
            "Ilford Delta 3200 – Zürich 東京"
        );
        assert_eq!(escape("a\u{0}b\u{1b}c\td\ne"), "abc\td\ne");
    }

    #[test]
    fn empty_values_are_not_written() {
        let mut properties = XmpProperties::default();
        properties.text("tiff:Make", "");
        properties.sequence("dc:creator", "");
        properties.default_language("dc:rights", "");
        assert!(!properties.packet().contains("<tiff:Make"));
        assert!(!properties.packet().contains("<dc:"));
    }

    #[test]
    fn packet_holds_escaped_properties() {
        let mut properties = XmpProperties::default();
        properties.sequence("dc:creator", "Anna & Bo");
        properties.default_language("dc:rights", "© 2026 <me>");
        let packet = properties.packet();
        assert!(packet.contains(
            "<dc:creator><rdf:Seq><rdf:li>Anna &amp; Bo</rdf:li></rdf:Seq></dc:creator>"
        ));
        assert!(packet.contains("<rdf:li xml:lang=\"x-default\">© 2026 &lt;me&gt;</rdf:li>"));
        assert!(packet.starts_with("<?xpacket begin="));
        assert!(packet.ends_with("<?xpacket end=\"w\"?>"));
    }
}
