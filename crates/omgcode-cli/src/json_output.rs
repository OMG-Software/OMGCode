//! JSON output that escapes every terminal-active character.
//!
//! `serde_json` escapes only U+0000 to U+001F, the quote, and the backslash.
//! C1 controls (such as U+009B, a single-byte CSI), DEL, and bidirectional or
//! zero-width characters would reach the terminal raw. This formatter writes
//! each of them as a `\uXXXX` escape (a surrogate pair for a character above
//! U+FFFF), which stays valid JSON and parses back to the same string.

use std::io::{self, Write};

use omgcode_core::turn::is_hidden_format;
use serde::Serialize;
use serde_json::ser::{Formatter, Serializer};

/// A compact formatter that escapes controls and hidden format characters.
#[derive(Clone, Copy, Debug, Default)]
pub struct EscapingFormatter;

fn needs_escape(character: char) -> bool {
    character.is_control() || is_hidden_format(character)
}

impl Formatter for EscapingFormatter {
    fn write_string_fragment<W>(&mut self, writer: &mut W, fragment: &str) -> io::Result<()>
    where
        W: ?Sized + Write,
    {
        let mut plain_from = 0;
        for (index, character) in fragment.char_indices() {
            if !needs_escape(character) {
                continue;
            }
            writer.write_all(&fragment.as_bytes()[plain_from..index])?;
            let mut units = [0_u16; 2];
            for unit in character.encode_utf16(&mut units) {
                write!(writer, "\\u{unit:04x}")?;
            }
            plain_from = index + character.len_utf8();
        }
        writer.write_all(&fragment.as_bytes()[plain_from..])
    }
}

/// Write `value` as compact JSON with every terminal-active character escaped.
pub fn to_writer<W: Write, T: ?Sized + Serialize>(writer: W, value: &T) -> serde_json::Result<()> {
    let mut serializer = Serializer::with_formatter(writer, EscapingFormatter);
    value.serialize(&mut serializer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn encode(value: &Value) -> String {
        let mut bytes = Vec::new();
        to_writer(&mut bytes, value).expect("encode");
        String::from_utf8(bytes).expect("utf-8")
    }

    #[test]
    fn controls_and_hidden_format_characters_are_escaped_and_round_trip() {
        let text = "a\u{9b}b\u{9d}c\u{9c}d\u{7f}e\u{202e}f\u{200b}g\u{1b}h\u{e0001}i\"\\é😀";
        let value = json!({ "k\u{9b}ey": [text] });
        let encoded = encode(&value);
        assert!(encoded.is_ascii() || !encoded.chars().any(needs_escape));
        for escaped in [
            "\\u009b", "\\u009d", "\\u009c", "\\u007f", "\\u202e", "\\u200b",
        ] {
            assert!(encoded.contains(escaped), "{escaped} in {encoded}");
        }
        // An astral hidden character is a surrogate pair.
        assert!(encoded.contains("\\udb40\\udc01"), "{encoded}");
        assert!(encoded.contains('é') && encoded.contains('😀'));
        let parsed: Value = serde_json::from_str(&encoded).expect("valid JSON");
        assert_eq!(parsed, value);
    }
}
