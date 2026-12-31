//! `@font-face` rules (CSS Fonts Level 4, section 4).

use super::tokenizer::{Token, Tokenizer};
use std::sync::Arc;

/// The families of an element, in the order they should be tried in.
#[derive(Debug, PartialEq, Eq, Hash)]
pub struct Families {
    /// In lowercase.
    pub names: Vec<Box<str>>,
    pub is_mono: bool,
}

/// A font that can be loaded.
#[derive(Clone, Debug, PartialEq)]
pub struct FontFace {
    /// In lowercase.
    pub family: Box<str>,
    /// The first and the last weight that it has.
    pub weights: (u16, u16),
    pub italic: bool,
    /// The characters that it is meant for. Empty if there is no limit.
    pub ranges: Box<[(u32, u32)]>,
    /// Addresses, the best first.
    pub sources: Box<[Arc<str>]>,
    /// Index into `Stylesheet::media`.
    pub media: Option<u16>,
}

impl FontFace {
    /// `None` if there is no name, or no file in a supported format.
    pub fn parse(css: &str) -> Option<FontFace> {
        let mut family = None;
        let mut face = FontFace {
            family: Box::default(),
            weights: (400, 400),
            italic: false,
            ranges: Box::default(),
            sources: Box::default(),
            media: None,
        };
        let mut tokens = Tokenizer::new(css);
        while let Some(token) = tokens.next_solid() {
            let Token::Ident(name) = token else { continue };
            if tokens.next_solid() != Some(Token::Delim(':')) {
                tokens.take_until(|t| *t == Token::Delim(';'));
                continue;
            }
            let (value, _) = tokens.take_until(|t| *t == Token::Delim(';'));
            match name.to_ascii_lowercase().as_str() {
                "font-family" => family = super::shorthand::family_names(value).into_iter().next(),
                "font-weight" => face.weights = weights(value).unwrap_or(face.weights),
                "font-style" => {
                    let style = Tokenizer::new(value).next_solid();
                    face.italic = matches!(style, Some(Token::Ident(s)) if !s.eq_ignore_ascii_case("normal"));
                }
                "unicode-range" => face.ranges = value.split(',').filter_map(range).collect(),
                // Later lists are for browsers that understand more.
                "src" => {
                    let sources = sources(value);
                    if !sources.is_empty() {
                        face.sources = sources.into();
                    }
                }
                _ => {}
            }
        }
        face.family = family?.into();
        (!face.sources.is_empty()).then_some(face)
    }

    pub fn covers(&self, c: char) -> bool {
        self.ranges.is_empty() || self.ranges.iter().any(|(first, last)| (*first..=*last).contains(&u32::from(c)))
    }
}

fn weights(css: &str) -> Option<(u16, u16)> {
    let mut tokens = Tokenizer::new(css);
    let mut next = || match tokens.next_solid()? {
        Token::Number(n) if (1.0..=1000.0).contains(&n) => Some(n as u16),
        Token::Ident(word) if word.eq_ignore_ascii_case("bold") => Some(700),
        Token::Ident(word) if word.eq_ignore_ascii_case("normal") => Some(400),
        _ => None,
    };
    let first = next()?;
    let second = next().unwrap_or(first);
    Some((first.min(second), first.max(second)))
}

/// Parses "U+26", "U+0-7F" and "U+4??".
fn range(css: &str) -> Option<(u32, u32)> {
    let css = css.trim();
    let digits = css.strip_prefix("U+").or_else(|| css.strip_prefix("u+"))?;
    let (first, last) = match digits.split_once('-') {
        Some((first, last)) => (first.to_string(), last.to_string()),
        None => (digits.replace('?', "0"), digits.replace('?', "F")),
    };
    let number = |digits: &str| u32::from_str_radix(digits, 16).ok();
    Some((number(&first)?, number(&last)?)).filter(|(first, last)| first <= last)
}

fn sources(css: &str) -> Vec<Arc<str>> {
    let mut found = Vec::new();
    let mut tokens = Tokenizer::new(css);
    loop {
        let (source, end) = tokens.take_until(|t| *t == Token::Delim(','));
        found.extend(source_url(source));
        if end.is_none() {
            return found;
        }
    }
}

/// Parses `url(x) [format(y)]`. Fonts on the system are not looked for.
fn source_url(css: &str) -> Option<Arc<str>> {
    let mut tokens = Tokenizer::new(css);
    let url: Arc<str> = match tokens.next_solid()? {
        Token::Url(url) => (*url).into(),
        Token::Function(name) if name.eq_ignore_ascii_case("url") => {
            match Tokenizer::new(tokens.take_block(')')).next_solid()? {
                Token::String(url) => (*url).into(),
                _ => return None,
            }
        }
        _ => return None,
    };
    while let Some(token) = tokens.next_solid() {
        let Token::Function(name) = token else { continue };
        let argument = tokens.take_block(')');
        if name.eq_ignore_ascii_case("format") {
            let (Token::String(format) | Token::Ident(format)) = Tokenizer::new(argument).next_solid()? else {
                return None;
            };
            let format = format.to_ascii_lowercase();
            let known = ["woff2", "woff", "truetype", "opentype"];
            return known.contains(&format.strip_suffix("-variations").unwrap_or(&format)).then_some(url);
        }
    }
    // Files for old browsers often come without a format.
    let path = url.split(['?', '#']).next().unwrap_or_default().to_ascii_lowercase();
    (!path.ends_with(".eot") && !path.ends_with(".svg")).then_some(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptors() {
        let face = FontFace::parse(
            "font-family: \"Open Sans\"; font-style: italic; font-weight: 300 800; font-stretch: 100%; oops; font-display: swap;
             src: url(a.eot); src: local('x'), url('a.eot?#iefix') format('embedded-opentype'), url(a.woff2) format(\"woff2\"),
               url( \"b,c.ttf\" ) format(truetype) tech(variations), url(d.woff), url(data:font/woff2;base64,AA==);
             unicode-range: U+0000-00FF, u+131, U+4??, nonsense, U+9-1",
        )
        .unwrap();
        assert_eq!((&*face.family, face.weights, face.italic), ("open sans", (300, 800), true));
        assert_eq!(
            face.sources.iter().map(|s| &**s).collect::<Vec<_>>(),
            ["a.woff2", "b,c.ttf", "d.woff", "data:font/woff2;base64,AA=="]
        );
        assert_eq!(*face.ranges, [(0, 0xff), (0x131, 0x131), (0x400, 0x4ff)]);
        assert!(face.covers('é') && face.covers('Я') && !face.covers('ب'));
    }

    #[test]
    fn unusable_rules() {
        for css in [
            "font-family:a",
            "src:url(a.woff)",
            "font-family:a;src:local(b)",
            "font-family:a;src:url(a) format(svg)",
            "",
        ] {
            assert_eq!(FontFace::parse(css), None, "{css}");
        }
        assert_eq!(FontFace::parse("font-family:a b;src:url(x);font-weight:bold").unwrap().weights, (700, 700));
    }
}
