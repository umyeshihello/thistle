//! HTML parsing: decoding, tokenizing and tree construction.

mod entities;
mod parser;
mod tokenizer;

pub use parser::{parse, parse_xhtml};

/// Escapes text for use in HTML content or attributes.
pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('"', "&quot;")
}

/// Decodes a response body using its byte order mark, `Content-Type` header or
/// `<meta>` tag. Supports UTF-8 and windows-1252, which also covers Latin-1.
pub fn decode_bytes(mut bytes: Vec<u8>, content_type: &str) -> String {
    if bytes.starts_with(b"\xef\xbb\xbf") {
        bytes.drain(..3);
    }
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(1024)]).to_ascii_lowercase();
    let charset = find_charset(&content_type.to_ascii_lowercase()).or_else(|| find_charset(&head));
    let latin = matches!(charset.as_deref(), Some("windows-1252" | "iso-8859-1" | "latin1" | "us-ascii"));
    match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(e) if latin || charset.is_none() => e.as_bytes().iter().map(|b| windows_1252(*b)).collect(),
        Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
    }
}

fn find_charset(s: &str) -> Option<String> {
    let value = s.split_once("charset=")?.1.trim_start_matches(['"', '\'', ' ']);
    let end = value.find(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_');
    Some(value[..end.unwrap_or(value.len())].to_string())
}

fn windows_1252(b: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}', '\u{90}', '‘',
        '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
    ];
    match b {
        0x80..=0x9f => HIGH[usize::from(b - 0x80)],
        _ => b as char,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn charsets() {
        assert_eq!(decode_bytes(b"\xef\xbb\xbfa\xc3\xa9".to_vec(), ""), "a\u{e9}");
        assert_eq!(decode_bytes(b"\xe9\x80".to_vec(), "text/html; charset=ISO-8859-1"), "\u{e9}\u{20ac}");
        assert_eq!(decode_bytes(b"<meta charset=\"utf-8\">\xff".to_vec(), ""), "<meta charset=\"utf-8\">\u{fffd}");
    }
}
