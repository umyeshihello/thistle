//! Splits HTML into tags and text (WHATWG HTML section 13.2.5, simplified).
//! Tokens borrow from the source; character references are still encoded.

use super::entities::ENTITIES;

#[derive(Debug, PartialEq)]
pub enum Token<'a> {
    /// The attributes are in `Tokenizer::attrs`.
    Start {
        name: &'a str,
        self_closing: bool,
    },
    End(&'a str),
    Text(&'a str),
    /// Text in which nothing has a special meaning. Only in XHTML.
    Cdata(&'a str),
}

pub struct Tokenizer<'a> {
    rest: &'a str,
    /// Whether this is XHTML, which is XML.
    pub is_xml: bool,
    pub attrs: Vec<(&'a str, &'a str)>,
}

const WHITESPACE: [char; 5] = [' ', '\t', '\n', '\r', '\x0c'];

impl<'a> Tokenizer<'a> {
    pub fn new(html: &'a str, is_xml: bool) -> Self {
        Tokenizer { rest: html, is_xml, attrs: Vec::new() }
    }

    /// Splits off the first `n` bytes.
    fn take(&mut self, n: usize) -> &'a str {
        let (taken, rest) = self.rest.split_at(n.min(self.rest.len()));
        self.rest = rest;
        taken
    }

    fn take_until(&mut self, stop: impl Fn(char) -> bool) -> &'a str {
        self.take(self.rest.find(stop).unwrap_or(self.rest.len()))
    }

    /// Skips up to and including `end`, or everything if it is missing.
    fn skip_past(&mut self, end: &str) {
        self.take(self.rest.find(end).map_or(self.rest.len(), |i| i + end.len()));
    }

    /// Everything up to the end tag of a `<script>`, `<title>` etc., whose
    /// contents are not markup.
    pub fn raw_text(&mut self, tag: &str) -> &'a str {
        let ends = self.rest.match_indices("</").map(|(i, _)| i);
        let end = ends.into_iter().find(|i| {
            let name = &self.rest.as_bytes()[i + 2..];
            name.get(..tag.len()).is_some_and(|n| n.eq_ignore_ascii_case(tag.as_bytes()))
                && name.get(tag.len()).is_none_or(|b| b" \t\n\r\x0c/>".contains(b))
        });
        self.take(end.unwrap_or(self.rest.len()))
    }

    /// The newline right after `<pre>` is not part of its contents.
    pub fn skip_newline(&mut self) {
        self.rest = strip_newline(self.rest);
    }

    /// Reads up to the end of the tag and returns whether it was self-closing.
    fn read_attrs(&mut self) -> bool {
        self.attrs.clear();
        loop {
            self.take_until(|c| !WHITESPACE.contains(&c));
            if self.rest.is_empty() || self.rest.starts_with('>') {
                self.take(1);
                return false;
            }
            if self.rest.starts_with("/>") {
                self.take(2);
                return true;
            }
            if self.rest.starts_with('/') {
                self.take(1);
                continue;
            }
            // A name may start with "=", so look for its end after one character.
            let first = self.rest.chars().next().map_or(0, char::len_utf8);
            let end = |c: char| WHITESPACE.contains(&c) || "/>=".contains(c);
            let len = self.rest[first..].find(end).map_or(self.rest.len(), |i| first + i);
            let name = self.take(len);
            let after_space = self.rest.trim_start_matches(WHITESPACE);
            let mut value = "";
            if let Some(rest) = after_space.strip_prefix('=') {
                self.rest = rest.trim_start_matches(WHITESPACE);
                value = match self.rest.chars().next() {
                    Some(quote @ ('"' | '\'')) => {
                        self.take(1);
                        let value = self.take_until(|c| c == quote);
                        self.take(1);
                        value
                    }
                    _ => self.take_until(|c| WHITESPACE.contains(&c) || c == '>'),
                };
            }
            self.attrs.push((name, value));
        }
    }
}

impl<'a> Iterator for Tokenizer<'a> {
    type Item = Token<'a>;

    fn next(&mut self) -> Option<Token<'a>> {
        loop {
            let mut chars = self.rest.chars();
            if chars.next()? != '<' {
                return Some(Token::Text(self.take_until(|c| c == '<')));
            }
            let name_end = |c: char| WHITESPACE.contains(&c) || c == '/' || c == '>';
            match chars.next() {
                Some(c) if c.is_ascii_alphabetic() => {
                    self.take(1);
                    let name = self.take_until(name_end);
                    let self_closing = self.read_attrs();
                    return Some(Token::Start { name, self_closing });
                }
                Some('/') if chars.next().is_some_and(|c| c.is_ascii_alphabetic()) => {
                    self.take(2);
                    let name = self.take_until(name_end);
                    self.read_attrs();
                    return Some(Token::End(name));
                }
                Some('!') if self.rest.starts_with("<!-->") => self.skip_past(">"),
                Some('!') if self.rest.starts_with("<!--") => {
                    self.take(4);
                    self.skip_past("-->");
                }
                Some('!') if self.is_xml && self.rest.starts_with("<![CDATA[") => {
                    self.take(9);
                    let text = self.take(self.rest.find("]]>").unwrap_or(self.rest.len()));
                    self.take(3);
                    if !text.is_empty() {
                        return Some(Token::Cdata(text));
                    }
                }
                // Doctypes, and markup errors that become comments.
                Some('!' | '?' | '/') => self.skip_past(">"),
                // A lone "<" is text.
                _ => {
                    let end = self.rest[1..].find('<').map_or(self.rest.len(), |i| i + 1);
                    return Some(Token::Text(self.take(end)));
                }
            }
        }
    }
}

pub fn strip_newline(s: &str) -> &str {
    s.strip_prefix("\r\n").or(s.strip_prefix('\n')).unwrap_or(s)
}

/// Appends `raw` to `out` with character references decoded.
pub fn decode_text(raw: &str, out: &mut String) {
    decode(raw, false, out);
}

pub fn decode_attr(raw: &str, out: &mut String) {
    decode(raw, true, out);
}

fn decode(mut raw: &str, in_attr: bool, out: &mut String) {
    while let Some(i) = raw.find('&') {
        out.push_str(&raw[..i]);
        raw = &raw[i..];
        let (c, len) = reference(raw, in_attr).unwrap_or(('&', 1));
        out.push(c);
        raw = &raw[len..];
    }
    out.push_str(raw);
}

/// Decodes the reference at the start of `s`, returning also its length.
fn reference(s: &str, in_attr: bool) -> Option<(char, usize)> {
    let body = &s[1..];
    if let Some(number) = body.strip_prefix('#') {
        let (digits, radix) = match number.strip_prefix(['x', 'X']) {
            Some(hex) => (hex, 16),
            None => (number, 10),
        };
        let len = digits.find(|c: char| !c.is_digit(radix)).unwrap_or(digits.len());
        let code = digits[..len]
            .chars()
            .fold(0u32, |n, c| n.saturating_mul(radix).saturating_add(c.to_digit(radix).unwrap_or(0)));
        let semicolon = usize::from(digits[len..].starts_with(';'));
        let c = match code {
            0 => char::REPLACEMENT_CHARACTER,
            0x80..=0x9f => super::windows_1252(code as u8),
            _ => char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER),
        };
        return (len > 0).then_some((c, s.len() - digits.len() + len + semicolon));
    }
    let len = body.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(body.len());
    let next = body[len..].chars().next();
    // "?a=1&copy=2" in an attribute is a URL, not a copyright sign.
    if in_attr && next == Some('=') {
        return None;
    }
    let index = ENTITIES.binary_search_by_key(&&body[..len], |(name, _)| name).ok()?;
    Some((ENTITIES[index].1, 1 + len + usize::from(next == Some(';'))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_and_text() {
        let mut t = Tokenizer::new("<!DOCTYPE html><!-- <b> --><A HREF=x/y Class='a b' off>1 < 2</a ><br/>", false);
        assert_eq!(t.next(), Some(Token::Start { name: "A", self_closing: false }));
        assert_eq!(t.attrs, [("HREF", "x/y"), ("Class", "a b"), ("off", "")]);
        assert_eq!(t.next(), Some(Token::Text("1 ")));
        assert_eq!(t.next(), Some(Token::Text("< 2")));
        assert_eq!(t.next(), Some(Token::End("a")));
        assert_eq!(t.next(), Some(Token::Start { name: "br", self_closing: true }));
        assert_eq!(t.next(), None);
    }

    #[test]
    fn raw_text() {
        let mut t = Tokenizer::new("if (a</b) '</scripty>' </SCRIPT >x", false);
        assert_eq!(t.raw_text("script"), "if (a</b) '</scripty>' ");
        assert_eq!(t.next(), Some(Token::End("SCRIPT")));
    }

    #[test]
    fn xhtml() {
        let mut t = Tokenizer::new("<p/><![CDATA[<b>&amp;]]><![CDATA[]]>x<![CDATA[y", true);
        assert_eq!(t.next(), Some(Token::Start { name: "p", self_closing: true }));
        assert_eq!(t.next(), Some(Token::Cdata("<b>&amp;")));
        assert_eq!((t.next(), t.next(), t.next()), (Some(Token::Text("x")), Some(Token::Cdata("y")), None));
    }

    #[test]
    fn character_references() {
        let decoded = |s| {
            let mut out = String::new();
            decode_text(s, &mut out);
            out
        };
        assert_eq!(
            decoded("&lt;&#65;&#x42;&eacute;&amp;amp; &nope; & &#; &#x80;"),
            "<AB\u{e9}&amp; &nope; & &#; \u{20ac}"
        );
        assert_eq!(decoded("&#0;&#99999999999;&copy"), "\u{fffd}\u{fffd}\u{a9}");
        let mut attr = String::new();
        decode_attr("?a&copy=1&amp;b", &mut attr);
        assert_eq!(attr, "?a&copy=1&b");
    }

    #[test]
    fn unfinished_input() {
        for html in ["<", "</", "<a", "<a b", "<a b=", "<a b='c", "<!--", "<!", "&", "&#", "<é"] {
            for token in Tokenizer::new(html, false) {
                assert_ne!(token, Token::Text(""));
            }
        }
    }
}
