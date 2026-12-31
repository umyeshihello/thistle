//! What `::before` and `::after` contain, and counters (CSS Generated Content
//! Level 3 and CSS Lists Level 3).

use super::tokenizer::{Token, Tokenizer};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub enum Piece {
    Text(Box<str>),
    /// The value of an attribute of the element.
    Attr(Box<str>),
    Counter {
        name: Box<str>,
        /// For `counters()`, which shows those of outer elements too.
        separator: Option<Box<str>>,
        style: CounterStyle,
    },
    /// The address of an image.
    Image(Box<str>),
    OpenQuote,
    CloseQuote,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CounterStyle {
    Decimal,
    LeadingZero,
    LowerAlpha,
    UpperAlpha,
    LowerRoman,
    UpperRoman,
    /// Always the same character, or nothing.
    Symbol(&'static str),
}

pub type Content = Vec<Piece>;
/// Counters with what to set them to or to add to them.
pub type Counts = Vec<(Box<str>, i32)>;

/// `None` if it is invalid or has a part that is not supported.
pub fn parse(css: &str) -> Option<Arc<Content>> {
    let mut tokens = Tokenizer::new(css);
    let mut pieces = Vec::new();
    while let Some(token) = tokens.next_solid() {
        pieces.push(match token {
            Token::String(text) => Piece::Text(text.into()),
            Token::Url(url) => Piece::Image(url.into()),
            Token::Ident(word) => match word.to_ascii_lowercase().as_str() {
                "open-quote" => Piece::OpenQuote,
                "close-quote" => Piece::CloseQuote,
                "no-open-quote" | "no-close-quote" => continue,
                _ => return None,
            },
            Token::Function(name) => function(&name.to_ascii_lowercase(), tokens.take_block(')'))?,
            // What follows is only for screen readers.
            Token::Delim('/') if !pieces.is_empty() => break,
            _ => return None,
        });
    }
    (!pieces.is_empty()).then(|| Arc::new(pieces))
}

fn function(name: &str, arguments: &str) -> Option<Piece> {
    let mut tokens = Tokenizer::new(arguments);
    let first = tokens.next_solid()?;
    if name == "url" {
        let Token::String(url) = first else { return None };
        return Some(Piece::Image(url.into()));
    }
    let Token::Ident(first) = first else { return None };
    match name {
        "attr" => Some(Piece::Attr(first.to_ascii_lowercase().into())),
        "counter" | "counters" => {
            let mut next = || match tokens.next_solid() {
                None => Some(None),
                Some(Token::Delim(',')) => tokens.next_solid().map(Some),
                _ => None,
            };
            let separator = match name {
                "counters" => {
                    let Some(Token::String(separator)) = next()? else { return None };
                    Some(separator.into())
                }
                _ => None,
            };
            let style = match next()? {
                Some(Token::Ident(style)) => counter_style(&style.to_ascii_lowercase()),
                None => CounterStyle::Decimal,
                _ => return None,
            };
            Some(Piece::Counter { name: first.into(), separator, style })
        }
        _ => None,
    }
}

fn counter_style(name: &str) -> CounterStyle {
    match name {
        "decimal-leading-zero" => CounterStyle::LeadingZero,
        "lower-alpha" | "lower-latin" => CounterStyle::LowerAlpha,
        "upper-alpha" | "upper-latin" => CounterStyle::UpperAlpha,
        "lower-roman" => CounterStyle::LowerRoman,
        "upper-roman" => CounterStyle::UpperRoman,
        "none" => CounterStyle::Symbol(""),
        "disc" => CounterStyle::Symbol("•"),
        "circle" => CounterStyle::Symbol("◦"),
        "square" => CounterStyle::Symbol("▪"),
        _ => CounterStyle::Decimal,
    }
}

/// Parses "a 3 b". `default` is for names without a number.
pub fn parse_counts(css: &str, default: i32) -> Option<Arc<Counts>> {
    let mut counts = Counts::new();
    let mut has_number = true;
    let mut tokens = Tokenizer::new(css);
    while let Some(token) = tokens.next_solid() {
        match token {
            Token::Ident(name) => {
                counts.push((name.into(), default));
                has_number = false;
            }
            Token::Number(n) if !has_number && n.fract() == 0.0 => {
                counts.last_mut()?.1 = n as i32;
                has_number = true;
            }
            _ => return None,
        }
    }
    (!counts.is_empty()).then(|| Arc::new(counts))
}

impl CounterStyle {
    pub fn write(self, n: i32, out: &mut String) {
        const ROMAN: [(i32, &str); 13] = [
            (1000, "m"),
            (900, "cm"),
            (500, "d"),
            (400, "cd"),
            (100, "c"),
            (90, "xc"),
            (50, "l"),
            (40, "xl"),
            (10, "x"),
            (9, "ix"),
            (5, "v"),
            (4, "iv"),
            (1, "i"),
        ];
        let start = out.len();
        match self {
            CounterStyle::Symbol(symbol) => out.push_str(symbol),
            CounterStyle::LeadingZero if (0..10).contains(&n) => *out += &format!("0{n}"),
            CounterStyle::LowerAlpha | CounterStyle::UpperAlpha if n > 0 => {
                let mut letters = Vec::new();
                let mut rest = n;
                while rest > 0 {
                    letters.push(char::from(b'a' + ((rest - 1) % 26) as u8));
                    rest = (rest - 1) / 26;
                }
                out.extend(letters.iter().rev());
            }
            CounterStyle::LowerRoman | CounterStyle::UpperRoman if (1..4000).contains(&n) => {
                let mut rest = n;
                for (value, letters) in ROMAN {
                    while rest >= value {
                        out.push_str(letters);
                        rest -= value;
                    }
                }
            }
            // Also for what cannot be written in the other styles.
            _ => *out += &n.to_string(),
        }
        if matches!(self, CounterStyle::UpperAlpha | CounterStyle::UpperRoman) {
            out[start..].make_ascii_uppercase();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contents() {
        let text = |s: &str| Piece::Text(s.into());
        assert_eq!(*parse(r#""\a0 · " attr(HREF) / 'alt'"#).unwrap(), [text("\u{a0}· "), Piece::Attr("href".into())]);
        assert_eq!(*parse("''").unwrap(), [text("")]);
        assert_eq!(
            *parse("url(a) url('b') open-quote").unwrap(),
            [Piece::Image("a".into()), Piece::Image("b".into()), Piece::OpenQuote]
        );
        let counter = Piece::Counter { name: "X".into(), separator: Some(".".into()), style: CounterStyle::UpperRoman };
        assert_eq!(*parse("counters(X, '.', upper-roman)").unwrap(), [counter]);
        for bad in [
            "",
            "a",
            "'a' b",
            "/ 'a'",
            "counter()",
            "counters(a)",
            "counter(a 'b')",
            "1px",
            "linear-gradient(red, blue)",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn counts() {
        assert_eq!(*parse_counts("a b -3 c", 1).unwrap(), [("a".into(), 1), ("b".into(), -3), ("c".into(), 1)]);
        for bad in ["", "3", "a 1 2", "a 1.5", "a, b"] {
            assert_eq!(parse_counts(bad, 0), None, "{bad}");
        }
    }

    #[test]
    fn numbers() {
        let write = |style: CounterStyle, n| {
            let mut out = String::new();
            style.write(n, &mut out);
            out
        };
        assert_eq!([1, 26, 27, 703, 0].map(|n| write(CounterStyle::LowerAlpha, n)), ["a", "z", "aa", "aaa", "0"]);
        assert_eq!([4, 1999, 4000].map(|n| write(CounterStyle::UpperRoman, n)), ["IV", "MCMXCIX", "4000"]);
        assert_eq!(write(CounterStyle::LeadingZero, 7) + &write(CounterStyle::Decimal, i32::MIN), "07-2147483648");
        assert!(write(CounterStyle::LowerAlpha, i32::MAX).len() < 10);
    }
}
