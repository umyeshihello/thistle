//! Splits CSS into tokens (CSS Syntax Module Level 3, section 4).

use std::borrow::Cow;

#[derive(Clone, Debug, PartialEq)]
pub enum Token<'a> {
    Ident(Cow<'a, str>),
    /// A name followed by "(".
    Function(Cow<'a, str>),
    At(Cow<'a, str>),
    Hash(Cow<'a, str>),
    String(Cow<'a, str>),
    Url(Cow<'a, str>),
    /// A string or `url()` that is broken beyond use.
    Bad,
    Number(f32),
    Percentage(f32),
    Dimension(f32, Cow<'a, str>),
    Whitespace,
    /// `<!--` or `-->`, which are ignored between rules.
    CommentMark,
    /// "(", "[" or "{".
    Open(char),
    Close(char),
    /// Any other single character, including ":", ";" and ",".
    Delim(char),
}

/// No real length is larger, and it keeps layout away from infinities.
const MAX_NUMBER: f32 = 1e7;

#[derive(Clone)]
pub struct Tokenizer<'a> {
    pub rest: &'a str,
}

fn is_name_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_' || !c.is_ascii()
}

fn is_name(c: char) -> bool {
    is_name_start(c) || c.is_ascii_digit() || c == '-'
}

fn is_escape(s: &str) -> bool {
    s.starts_with('\\') && !s[1..].starts_with(['\n', '\r', '\x0c'])
}

fn starts_name(s: &str) -> bool {
    let rest = s.strip_prefix('-').unwrap_or(s);
    rest.starts_with(is_name_start) || is_escape(rest) || s.starts_with("--")
}

impl<'a> Tokenizer<'a> {
    pub fn new(css: &'a str) -> Self {
        Tokenizer { rest: css }
    }

    /// Whether there is a broken string or `url()`.
    pub fn any_bad(mut self) -> bool {
        self.any(|token| token == Token::Bad)
    }

    fn take(&mut self, n: usize) -> &'a str {
        let (taken, rest) = self.rest.split_at(n);
        self.rest = rest;
        taken
    }

    fn take_while(&mut self, accept: impl Fn(char) -> bool) -> &'a str {
        self.take(self.rest.find(|c| !accept(c)).unwrap_or(self.rest.len()))
    }

    fn skip_comments(&mut self) {
        while let Some(comment) = self.rest.strip_prefix("/*") {
            self.rest = comment.find("*/").map_or("", |end| &comment[end + 2..]);
        }
    }

    pub fn skip_whitespace(&mut self) {
        self.skip_comments();
        while self.rest.starts_with(|c: char| c.is_ascii_whitespace()) {
            self.take_while(|c| c.is_ascii_whitespace());
            self.skip_comments();
        }
    }

    /// The next token that is not whitespace.
    pub fn next_solid(&mut self) -> Option<Token<'a>> {
        self.skip_whitespace();
        self.next()
    }

    /// Skips over tokens until `stop` accepts one, which is consumed too but
    /// not part of the returned text. Bracketed blocks are skipped as a whole.
    pub fn take_until(&mut self, stop: impl Fn(&Token) -> bool) -> (&'a str, Option<Token<'a>>) {
        let start = self.rest;
        let mut nesting = Vec::new();
        loop {
            let before = self.rest;
            let Some(token) = self.next() else { return (start, None) };
            if nesting.is_empty() && stop(&token) {
                return (&start[..start.len() - before.len()], Some(token));
            }
            match token {
                Token::Function(_) => nesting.push(')'),
                Token::Open(c) => nesting.push(match c {
                    '(' => ')',
                    '[' => ']',
                    _ => '}',
                }),
                Token::Close(c) if nesting.last() == Some(&c) => _ = nesting.pop(),
                _ => {}
            }
        }
    }

    /// The contents of a block whose opening bracket was just consumed. The end
    /// of the file closes everything.
    pub fn take_block(&mut self, close: char) -> &'a str {
        self.take_until(|t| *t == Token::Close(close)).0
    }

    /// The address in a token that was just consumed, which is followed by it
    /// if there are quotes.
    pub fn url_in(&mut self, token: &Token<'a>) -> Option<Cow<'a, str>> {
        match token {
            Token::Url(url) => Some(url.clone()),
            Token::Function(name) if name.eq_ignore_ascii_case("url") => {
                match Tokenizer::new(self.take_block(')')).next_solid()? {
                    Token::String(url) => Some(url),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// Section 4.3.7. The backslash is next.
    fn escape(&mut self) -> char {
        self.take(1);
        let digits = self.rest.bytes().take(6).take_while(u8::is_ascii_hexdigit).count();
        if digits == 0 {
            let c = self.rest.chars().next().unwrap_or(char::REPLACEMENT_CHARACTER);
            self.take(c.len_utf8().min(self.rest.len()));
            return c;
        }
        let code = u32::from_str_radix(self.take(digits), 16).unwrap_or(0);
        // One whitespace character may separate the digits from what follows.
        if self.rest.starts_with("\r\n") {
            self.take(2);
        } else if self.rest.starts_with(|c: char| c.is_ascii_whitespace()) {
            self.take(1);
        }
        char::from_u32(code).filter(|c| *c != '\0').unwrap_or(char::REPLACEMENT_CHARACTER)
    }

    fn name(&mut self) -> Cow<'a, str> {
        let mut name = Cow::Borrowed(self.take_while(is_name));
        while is_escape(self.rest) {
            let c = self.escape();
            let name = name.to_mut();
            name.push(c);
            name.push_str(self.take_while(is_name));
        }
        name
    }

    /// The quote was just consumed.
    fn string(&mut self, quote: char) -> Token<'a> {
        let plain = |c: char| c != quote && !matches!(c, '\\' | '\n' | '\r' | '\x0c');
        let mut text = Cow::Borrowed(self.take_while(plain));
        loop {
            if self.rest.starts_with(quote) {
                self.take(1);
                return Token::String(text);
            }
            match self.rest.as_bytes() {
                [] | [b'\\'] => {
                    self.rest = "";
                    return Token::String(text);
                }
                // A backslash at the end of a line continues the string.
                [b'\\', b'\r', b'\n', ..] => _ = self.take(3),
                [b'\\', b'\n' | b'\r' | b'\x0c', ..] => _ = self.take(2),
                [b'\\', ..] => {
                    let c = self.escape();
                    text.to_mut().push(c);
                }
                // An unescaped line break: the string was never closed.
                _ => return Token::Bad,
            }
            let more = self.take_while(plain);
            if !more.is_empty() {
                text.to_mut().push_str(more);
            }
        }
    }

    /// The contents of `url(` without quotes.
    fn url(&mut self) -> Token<'a> {
        let plain = |c: char| !c.is_ascii_whitespace() && !matches!(c, ')' | '\\' | '"' | '\'' | '(');
        let mut url = Cow::Borrowed(self.take_while(plain));
        while is_escape(self.rest) {
            let c = self.escape();
            let url = url.to_mut();
            url.push(c);
            url.push_str(self.take_while(plain));
        }
        self.take_while(|c| c.is_ascii_whitespace());
        if self.rest.is_empty() || self.rest.starts_with(')') {
            self.take(1.min(self.rest.len()));
            return Token::Url(url);
        }
        while !self.rest.is_empty() && !self.rest.starts_with(')') {
            if is_escape(self.rest) {
                self.escape();
            } else {
                let c = self.rest.chars().next().map_or(0, char::len_utf8);
                self.take(c);
            }
        }
        self.take(1.min(self.rest.len()));
        Token::Bad
    }

    /// The length of the number that is next, or 0.
    fn number_length(&self) -> usize {
        let bytes = self.rest.as_bytes();
        let digits = |from: usize| bytes[from.min(bytes.len())..].iter().take_while(|b| b.is_ascii_digit()).count();
        let mut len = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
        let whole = digits(len);
        len += whole;
        let fraction = if bytes.get(len) == Some(&b'.') { digits(len + 1) } else { 0 };
        if fraction > 0 {
            len += 1 + fraction;
        }
        if whole + fraction == 0 {
            return 0;
        }
        if matches!(bytes.get(len), Some(b'e' | b'E')) {
            let sign = usize::from(matches!(bytes.get(len + 1), Some(b'+' | b'-')));
            let exponent = digits(len + 1 + sign);
            if exponent > 0 {
                len += 1 + sign + exponent;
            }
        }
        len
    }
}

impl<'a> Iterator for Tokenizer<'a> {
    type Item = Token<'a>;

    fn next(&mut self) -> Option<Token<'a>> {
        self.skip_comments();
        let c = self.rest.chars().next()?;
        if c.is_ascii_whitespace() {
            self.skip_whitespace();
            return Some(Token::Whitespace);
        }
        let number = self.number_length();
        if number > 0 {
            let value: f32 = self.take(number).parse().unwrap_or(0.0);
            let value = value.clamp(-MAX_NUMBER, MAX_NUMBER);
            return Some(if self.rest.starts_with('%') {
                self.take(1);
                Token::Percentage(value)
            } else if starts_name(self.rest) {
                Token::Dimension(value, self.name())
            } else {
                Token::Number(value)
            });
        }
        for mark in ["<!--", "-->"] {
            if self.rest.starts_with(mark) {
                self.take(mark.len());
                return Some(Token::CommentMark);
            }
        }
        if starts_name(self.rest) {
            let name = self.name();
            if !self.rest.starts_with('(') {
                return Some(Token::Ident(name));
            }
            self.take(1);
            if name.eq_ignore_ascii_case("url") {
                let contents = self.rest.trim_start_matches(|c: char| c.is_ascii_whitespace());
                if !contents.starts_with(['"', '\'']) {
                    self.rest = contents;
                    return Some(self.url());
                }
            }
            return Some(Token::Function(name));
        }
        self.take(c.len_utf8());
        Some(match c {
            '"' | '\'' => self.string(c),
            '#' if self.rest.starts_with(is_name) || is_escape(self.rest) => Token::Hash(self.name()),
            '@' if starts_name(self.rest) => Token::At(self.name()),
            '(' | '[' | '{' => Token::Open(c),
            ')' | ']' | '}' => Token::Close(c),
            _ => Token::Delim(c),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(css: &str) -> Vec<Token<'_>> {
        Tokenizer::new(css).collect()
    }

    #[test]
    fn basics() {
        use Token::*;
        assert_eq!(
            tokens("a/**/:-1.5e1px 50% #0af url( x.png ) @media f(1)"),
            [
                Ident("a".into()),
                Delim(':'),
                Dimension(-15.0, "px".into()),
                Whitespace,
                Percentage(50.0),
                Whitespace,
                Hash("0af".into()),
                Whitespace,
                Url("x.png".into()),
                Whitespace,
                At("media".into()),
                Whitespace,
                Function("f".into()),
                Number(1.0),
                Close(')'),
            ]
        );
        assert_eq!(
            tokens("--x -y -- >-->"),
            [
                Ident("--x".into()),
                Whitespace,
                Ident("-y".into()),
                Whitespace,
                Ident("--".into()),
                Whitespace,
                Delim('>'),
                CommentMark
            ]
        );
    }

    #[test]
    fn escapes_and_strings() {
        assert_eq!(tokens(r"md\:w-1\/2"), [Token::Ident("md:w-1/2".into())]);
        assert_eq!(tokens(r"\32 xl"), [Token::Ident("2xl".into())]);
        assert_eq!(tokens("'a\\'b\\\nc\\41'"), [Token::String("a'bcA".into())]);
        assert_eq!(tokens("'open"), [Token::String("open".into())]);
        assert_eq!(tokens("'broken\nb"), [Token::Bad, Token::Whitespace, Token::Ident("b".into())]);
        assert_eq!(tokens("url(a b)c"), [Token::Bad, Token::Ident("c".into())]);
    }

    #[test]
    fn never_stops_early_or_panics() {
        for css in
            ["\\", "'\\", "url(", "url(\\", "url(a (", "/*", "#", "@", "-", "+", ".", "1e", "\\é", "é\\", "1e99px"]
        {
            let _ = tokens(css);
            let mut tokenizer = Tokenizer::new(css);
            tokenizer.take_until(|_| false);
            assert_eq!(tokenizer.rest, "", "{css}");
        }
    }
}
