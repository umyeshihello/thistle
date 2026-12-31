//! Parses style sheets into rules (CSS Syntax Module Level 3, section 5).
//!
//! CSS is designed so that anything not understood can be skipped: an invalid
//! declaration ends at the next ";", an invalid rule at the end of its block,
//! and the end of the file closes whatever is still open.

use super::content::Piece;
use super::font_face::FontFace;
use super::index::Ancestors;
use super::media::{MediaList, supports};
use super::property::{Property, Value};
use super::selector::{self, Part, Selector};
use super::shorthand;
use super::tokenizer::{Token, Tokenizer};
use crate::url::{Url, is_data_url};
use std::ops::Range;
use std::sync::Arc;

/// `@media` and similar blocks inside each other.
const MAX_NESTING: usize = 10;

#[derive(Debug, PartialEq)]
pub enum Declaration {
    Known {
        property: Property,
        value: Value,
        important: bool,
    },
    /// Contains `var()`, so it can only be parsed once an element is known.
    Pending {
        name: Box<str>,
        value: Box<str>,
        important: bool,
    },
    /// A custom property. The name includes the "--".
    Custom {
        name: Box<str>,
        value: Box<str>,
        important: bool,
    },
}

impl Declaration {
    pub fn is_important(&self) -> bool {
        match self {
            Declaration::Known { important, .. }
            | Declaration::Pending { important, .. }
            | Declaration::Custom { important, .. } => *important,
        }
    }
}

#[derive(Debug)]
pub struct Rule {
    pub selector: Selector,
    /// A range of `Stylesheet::declarations`.
    pub declarations: Range<u32>,
    /// Index into `Stylesheet::media`.
    pub media: Option<u16>,
    pub ancestors: Ancestors,
}

#[derive(Debug)]
pub struct Media {
    pub query: MediaList,
    pub parent: Option<u16>,
}

#[derive(Debug)]
pub struct Import {
    pub url: String,
    pub media: MediaList,
}

#[derive(Debug, Default)]
pub struct Stylesheet {
    pub rules: Vec<Rule>,
    pub declarations: Vec<Declaration>,
    pub media: Vec<Media>,
    pub imports: Vec<Import>,
    pub fonts: Vec<FontFace>,
}

impl Stylesheet {
    pub fn declarations_of(&self, rule: &Rule) -> &[Declaration] {
        &self.declarations[rule.declarations.start as usize..rule.declarations.end as usize]
    }

    /// Addresses in a style sheet are relative to its own.
    pub fn resolve_urls(&mut self, base: &Url) {
        for declaration in &mut self.declarations {
            if let Declaration::Known { value: Value::Content(content), .. } = declaration
                && content.iter().any(|piece| matches!(piece, Piece::Image(_)))
            {
                for piece in Arc::make_mut(content) {
                    if let Piece::Image(url) = piece
                        && !is_data_url(url)
                        && let Ok(resolved) = base.join(url)
                    {
                        *url = resolved.to_string().into();
                    }
                }
            }
            if let Declaration::Known { value: Value::Url(url), .. } = declaration
                && !is_data_url(url)
                && let Ok(resolved) = base.join(url)
            {
                *url = Arc::new(resolved.to_string());
            }
        }
        for url in self.fonts.iter_mut().flat_map(|f| &mut f.sources) {
            if !is_data_url(url)
                && let Ok(resolved) = base.join(url)
            {
                *url = resolved.to_string().into();
            }
        }
    }

    pub fn parse(css: &str) -> Stylesheet {
        let mut sheet = Stylesheet::default();
        sheet.parse_rules(css, None, 0);
        sheet.rules.shrink_to_fit();
        sheet.declarations.shrink_to_fit();
        sheet.fonts.shrink_to_fit();
        sheet
    }

    fn parse_rules(&mut self, css: &str, media: Option<u16>, depth: usize) {
        let mut tokens = Tokenizer::new(css);
        loop {
            let start = tokens.clone();
            match tokens.next() {
                None => return,
                Some(Token::Whitespace | Token::CommentMark) => {}
                Some(Token::At(name)) => {
                    let name = name.to_ascii_lowercase();
                    let (prelude, end) = tokens.take_until(|t| matches!(t, Token::Delim(';') | Token::Open('{')));
                    if end == Some(Token::Open('{')) {
                        let block = tokens.take_block('}');
                        if depth < MAX_NESTING {
                            self.at_block(&name, prelude, block, media, depth);
                        }
                    } else if name == "import" && depth == 0 && self.rules.is_empty() {
                        self.imports.extend(parse_import(prelude));
                    }
                }
                Some(_) => {
                    tokens = start;
                    let (prelude, brace) = tokens.take_until(|t| *t == Token::Open('{'));
                    if brace.is_some() {
                        let block = tokens.take_block('}');
                        self.style_rule(prelude, block, media);
                    }
                }
            }
        }
    }

    fn at_block(&mut self, name: &str, prelude: &str, block: &str, media: Option<u16>, depth: usize) {
        match name {
            "media" => {
                if let Ok(index) = u16::try_from(self.media.len()) {
                    self.media.push(Media { query: MediaList::parse(prelude), parent: media });
                    self.parse_rules(block, Some(index), depth + 1);
                }
            }
            "supports" if supports(prelude) => self.parse_rules(block, media, depth + 1),
            // Simplification: layers have no order of their own.
            "layer" => self.parse_rules(block, media, depth + 1),
            "font-face" => self.fonts.extend(FontFace::parse(block).map(|face| FontFace { media, ..face })),
            // @keyframes, @page etc.
            _ => {}
        }
    }

    fn style_rule(&mut self, prelude: &str, block: &str, media: Option<u16>) {
        let Some(selectors) = selector::parse_list(prelude) else { return };
        // Drop what can never match, or would do nothing, to save memory.
        let selectors: Vec<_> = selectors.into_iter().filter(|s| !s.parts.contains(&Part::Never)).collect();
        if selectors.is_empty() {
            return;
        }
        let start = self.declarations.len() as u32;
        self.declarations.extend(parse_declarations(block));
        let declarations = start..self.declarations.len() as u32;
        if declarations.is_empty() {
            return;
        }
        for selector in selectors {
            let ancestors = Ancestors::of(&selector);
            self.rules.push(Rule { selector, declarations: declarations.clone(), media, ancestors });
        }
    }
}

/// Parses `url(x) [media]`. Conditions other than media are not supported.
fn parse_import(css: &str) -> Option<Import> {
    let mut tokens = Tokenizer::new(css);
    let url = match tokens.next_solid()? {
        Token::String(url) | Token::Url(url) => url,
        Token::Function(name) if name.eq_ignore_ascii_case("url") => {
            match Tokenizer::new(tokens.take_block(')')).next_solid()? {
                Token::String(url) => url,
                _ => return None,
            }
        }
        _ => return None,
    };
    tokens.skip_whitespace();
    let mut after = tokens.clone();
    match after.next() {
        Some(Token::Ident(name)) if name.eq_ignore_ascii_case("layer") => tokens = after,
        Some(Token::Function(name)) if name.eq_ignore_ascii_case("layer") => {
            after.take_block(')');
            tokens = after;
        }
        _ => {}
    }
    Some(Import { url: url.into_owned(), media: MediaList::parse(tokens.rest) })
}

/// Parses the contents of a block or a `style` attribute.
pub fn parse_declarations(css: &str) -> Vec<Declaration> {
    let mut declarations = Vec::new();
    let mut tokens = Tokenizer::new(css);
    loop {
        let start = tokens.clone();
        let Some(token) = tokens.next() else { return declarations };
        if matches!(token, Token::Whitespace | Token::Delim(';')) {
            continue;
        }
        if let Token::Ident(name) = &token
            && tokens.next_solid() == Some(Token::Delim(':'))
        {
            let is_custom = name.starts_with("--");
            let mut end = tokens.clone();
            let (value, _) = end.take_until(|t| *t == Token::Delim(';'));
            let has_block = !is_custom && Tokenizer::new(value).any(|t| t == Token::Open('{'));
            if !has_block {
                parse_declaration(name, value, &mut declarations);
                tokens = end;
                continue;
            }
        }
        // Not a declaration. It may be a nested rule, which ends with its block
        // and not at a semicolon; those are not supported.
        tokens = start;
        if tokens.take_until(|t| matches!(t, Token::Delim(';') | Token::Open('{'))).1 == Some(Token::Open('{')) {
            tokens.take_block('}');
        }
    }
}

fn parse_declaration(name: &str, value: &str, out: &mut Vec<Declaration>) {
    // A line break ends a string and makes it invalid, which would not be seen
    // any more without the line break.
    if value.contains(['"', '\'']) && Tokenizer::new(value).any_bad() {
        return;
    }
    let (value, important) = split_important(value.trim());
    if name.starts_with("--") {
        out.push(Declaration::Custom { name: name.into(), value: value.into(), important });
        return;
    }
    let name = name.to_ascii_lowercase();
    if contains_var(value) {
        if shorthand::longhands(&name).is_some() {
            out.push(Declaration::Pending { name: name.into(), value: value.into(), important });
        }
        return;
    }
    let known = shorthand::parse(&name, value).into_iter().flatten();
    out.extend(known.map(|(property, value)| Declaration::Known { property, value, important }));
}

pub fn contains_var(value: &str) -> bool {
    value.as_bytes().windows(4).any(|w| w.eq_ignore_ascii_case(b"var("))
}

fn split_important(value: &str) -> (&str, bool) {
    let split = value.rsplit_once('!').filter(|(_, word)| word.trim().eq_ignore_ascii_case("important"));
    split.map_or((value, false), |(value, _)| (value.trim_end(), true))
}

#[cfg(test)]
mod tests {
    use super::super::index::Key;
    use super::*;

    /// Writes rules as "specificity-free selector count: properties".
    fn summary(css: &str) -> Vec<String> {
        let sheet = Stylesheet::parse(css);
        let describe = |rule: &Rule| {
            let range = rule.declarations.start as usize..rule.declarations.end as usize;
            let names = sheet.declarations[range].iter().map(|d| match d {
                Declaration::Known { property, important, .. } => {
                    format!("{property:?}{}", if *important { "!" } else { "" })
                }
                Declaration::Pending { name, .. } | Declaration::Custom { name, .. } => name.to_string(),
            });
            let key = match Key::of(&rule.selector) {
                Key::Attr(s) => format!("[{s}]"),
                Key::Id(s) => format!("#{s}"),
                Key::Class(s) => format!(".{s}"),
                Key::Tag(s) => s.to_string(),
                Key::Any => "*".to_string(),
            };
            format!("{key}: {}", names.collect::<Vec<_>>().join(" "))
        };
        sheet.rules.iter().map(describe).collect()
    }

    #[test]
    fn rules() {
        assert_eq!(
            summary("a, p .b { color: red; FLOAT : left !important } #c{--x:{;};width:var(--x)}"),
            ["a: Color Float!", ".b: Color Float!", "#c: --x width"]
        );
        assert_eq!(summary("<!-- @charset 'x'; a{color:red} -->"), ["a: Color"]);
    }

    /// Each broken part must take as little as possible down with it.
    #[test]
    fn recovers_from_errors() {
        for (css, expected) in [
            ("a{color:red;colr:x;width:;:;height:1px}", &["a: Color Height"][..]),
            ("a{color:red;width 5px;height:1px}", &["a: Color Height"]),
            ("a{color:red;{width:1px}height:1px}", &["a: Color Height"]),
            ("a{color:red;&:hover{width:1px}b:hover{width:1px}height:1px}", &["a: Color Height"]),
            ("a{width:(;height:1px;)} b{color:red}", &["b: Color"]),
            ("a{color:red", &["a: Color"]),
            ("a{color:red;content:'x", &["a: Color Content"]),
            ("a{content:'x\n;color:red}", &["a: Color"]),
            ("a[{color:red} b{color:red}", &[]),
            ("a:nope,b{color:red} c{color:red}", &["c: Color"]),
            ("} a{color:red} b{color:red}", &["b: Color"]),
            ("a{color:red}} b{color:red} c{color:red}", &["a: Color", "c: Color"]),
            ("@nope x{a{color:red}} @nope; b{color:red}", &["b: Color"]),
            ("@media print{a{color:red}", &["a: Color"]),
            ("a{color:red/*} b{color:blue}*/;width:1px}", &["a: Color Width"]),
            ("a{}b{unknown:1}c::before{color:red}", &["c: Color"]),
            ("a", &[]),
            ("a{", &[]),
            ("@media", &[]),
            ("", &[]),
        ] {
            assert_eq!(summary(css), expected, "{css}");
        }
        Stylesheet::parse(&"@media all{".repeat(100_000));
        Stylesheet::parse(&"a{".repeat(100_000));
    }

    #[test]
    fn imports_come_first() {
        let sheet = Stylesheet::parse(
            "@import 'a.css'; @import url(b.css) print; @import url('c.css') layer(x) screen; a{color:red} @import 'd';",
        );
        let urls: Vec<_> = sheet.imports.iter().map(|i| i.url.as_str()).collect();
        assert_eq!(urls, ["a.css", "b.css", "c.css"]);
        assert_eq!(sheet.imports[1].media, MediaList::parse("print"));
        assert_eq!(sheet.imports[2].media, MediaList::parse("screen"));
    }
}
