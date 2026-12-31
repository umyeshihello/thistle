//! URL parsing and reference resolution (RFC 3986, with the WHATWG URL rules
//! that real pages depend on, such as treating `\` as `/`).

use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Url {
    pub scheme: String,
    /// Empty for schemes without an authority, such as `mailto:`.
    pub host: String,
    /// Only set when it is not the scheme's default.
    pub port: Option<u16>,
    pub path: String,
    pub query: Option<String>,
    pub fragment: Option<String>,
}

fn default_port(scheme: &str) -> Option<u16> {
    match scheme {
        "http" => Some(80),
        "https" => Some(443),
        _ => None,
    }
}

/// Splits `scheme:rest` if the input starts with a valid scheme.
fn split_scheme(s: &str) -> Option<(String, &str)> {
    let (scheme, rest) = s.split_once(':')?;
    let ok = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b));
    ok.then(|| (scheme.to_ascii_lowercase(), rest))
}

/// Percent-encodes everything outside visible ASCII, plus the bytes in `extra`.
fn encode(s: &str, extra: &[u8]) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_graphic() && !extra.contains(&b) {
            out.push(b as char);
        } else {
            push_escaped(&mut out, b);
        }
    }
    out
}

fn push_escaped(out: &mut String, b: u8) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    out.push('%');
    out.push(HEX[usize::from(b >> 4)] as char);
    out.push(HEX[usize::from(b & 15)] as char);
}

/// RFC 3986 section 5.2.4.
fn remove_dot_segments(path: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    let mut segments = path.split('/').skip(1).peekable();
    while let Some(segment) = segments.next() {
        let last = segments.peek().is_none();
        match segment {
            "." => {}
            ".." => {
                out.pop();
            }
            _ => {
                out.push(segment);
                continue;
            }
        }
        if last {
            out.push("");
        }
    }
    format!("/{}", out.join("/"))
}

impl Url {
    /// Parses an absolute URL.
    pub fn parse(input: &str) -> Result<Url, String> {
        let input = clean(input);
        let (scheme, rest) = split_scheme(&input).ok_or_else(|| format!("not a URL: {input}"))?;
        if default_port(&scheme).is_none() {
            return Ok(Url { scheme, path: rest.to_string(), ..Url::default() });
        }
        let rest = rest.trim_start_matches(['/', '\\']);
        Url::with_authority(scheme, rest)
    }

    /// Resolves a reference such as an `href` against this URL.
    pub fn join(&self, reference: &str) -> Result<Url, String> {
        let reference = clean(reference);
        if let Some((scheme, rest)) = split_scheme(&reference) {
            // "http:page" is relative when the base has the same scheme.
            if scheme != self.scheme || rest.starts_with(['/', '\\']) || self.host.is_empty() {
                return Url::parse(&reference);
            }
            return self.join(rest);
        }
        if self.host.is_empty() && !reference.starts_with('#') {
            return Err(format!("cannot resolve {reference} against {self}"));
        }
        let mut url = self.clone();
        let (before_fragment, fragment) = split_at(&reference, '#');
        url.fragment = fragment.map(|f| encode(f, b"\"<>`"));
        if before_fragment.is_empty() {
            return Ok(url);
        }
        let (path, query) = split_at(before_fragment, '?');
        let path = path.replace('\\', "/");
        if let Some(rest) = path.strip_prefix("//") {
            let rest = format!("{rest}{}", &reference[path.len()..]);
            return Url::with_authority(self.scheme.clone(), &rest);
        }
        if query.is_some() || !path.is_empty() {
            url.query = query.map(|q| encode(q, b"\"<>'"));
        }
        if path.starts_with('/') {
            url.path = remove_dot_segments(&encode(&path, b"\"<>`{}"));
        } else if !path.is_empty() {
            let dir = &self.path[..=self.path.rfind('/').unwrap_or(0)];
            url.path = remove_dot_segments(&format!("{dir}{}", encode(&path, b"\"<>`{}")));
        }
        Ok(url)
    }

    /// `rest` starts right after the `//`.
    fn with_authority(scheme: String, rest: &str) -> Result<Url, String> {
        let end = rest.find(['/', '\\', '?', '#']).unwrap_or(rest.len());
        let (authority, tail) = rest.split_at(end);
        let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        let (host, port) = match host_port.rsplit_once(':') {
            // The colon can also be inside an IPv6 literal.
            Some((host, port)) if !port.contains(']') => (host, port),
            _ => (host_port, ""),
        };
        let port = match port {
            "" => None,
            p => Some(p.parse::<u16>().map_err(|_| format!("bad port: {p}"))?),
        };
        let valid = |b: u8| b.is_ascii_alphanumeric() || b"-._[]:".contains(&b);
        if host.is_empty() || !host.bytes().all(valid) {
            // Non-ASCII hosts would need IDNA (RFC 5891).
            return Err(format!("unsupported host name: {host:?}"));
        }
        let base = Url {
            port: port.filter(|p| Some(*p) != default_port(&scheme)),
            host: host.to_ascii_lowercase(),
            scheme,
            path: "/".into(),
            query: None,
            fragment: None,
        };
        if tail.starts_with("//") || tail.starts_with("\\\\") {
            // An absolute path that must not be read as another authority.
            return base.join(&format!("/.{tail}"));
        }
        base.join(tail)
    }

    pub fn is_http(&self) -> bool {
        default_port(&self.scheme).is_some()
    }

    pub fn port_or_default(&self) -> u16 {
        self.port.or(default_port(&self.scheme)).unwrap_or(0)
    }

    /// Host and explicit port, as sent in `Host` and `:authority`.
    pub fn authority(&self) -> String {
        match self.port {
            Some(port) => format!("{}:{port}", self.host),
            None => self.host.clone(),
        }
    }

    /// Path and query, as sent in the request line and `:path`.
    pub fn target(&self) -> String {
        match &self.query {
            Some(query) => format!("{}?{query}", self.path),
            None => self.path.clone(),
        }
    }

    pub fn same_document(&self, other: &Url) -> bool {
        self.scheme == other.scheme
            && self.host == other.host
            && self.port == other.port
            && self.path == other.path
            && self.query == other.query
    }
}

impl fmt::Display for Url {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}:", self.scheme)?;
        if !self.host.is_empty() {
            write!(f, "//{}", self.authority())?;
        }
        f.write_str(&self.target())?;
        if let Some(fragment) = &self.fragment {
            write!(f, "#{fragment}")?;
        }
        Ok(())
    }
}

/// WHATWG: strip surrounding whitespace, and tabs and newlines anywhere.
fn clean(s: &str) -> String {
    s.trim_matches(|c: char| c <= ' ').chars().filter(|c| !matches!(c, '\t' | '\n' | '\r')).collect()
}

fn split_at(s: &str, separator: char) -> (&str, Option<&str>) {
    match s.split_once(separator) {
        Some((a, b)) => (a, Some(b)),
        None => (s, None),
    }
}

/// `application/x-www-form-urlencoded` serialising.
pub fn form_encode<'a>(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> String {
    let mut out = String::new();
    let push = |out: &mut String, s: &str| {
        for b in s.bytes() {
            match b {
                b' ' => out.push('+'),
                b if b.is_ascii_alphanumeric() || b"*-._".contains(&b) => out.push(b as char),
                b => push_escaped(out, b),
            }
        }
    };
    for (name, value) in pairs {
        if !out.is_empty() {
            out.push('&');
        }
        push(&mut out, name);
        out.push('=');
        push(&mut out, value);
    }
    out
}

pub fn is_data_url(url: &str) -> bool {
    url.trim_start().get(..5).is_some_and(|scheme| scheme.eq_ignore_ascii_case("data:"))
}

/// The contents of a `data:` URL (RFC 2397).
pub fn decode_data_url(url: &str) -> Option<Vec<u8>> {
    let (kind, data) = url.trim().get(5..).filter(|_| is_data_url(url))?.split_once(',')?;
    let data = percent_decode_bytes(data);
    let is_base64 = kind.rsplit(';').next().is_some_and(|last| last.trim().eq_ignore_ascii_case("base64"));
    if is_base64 { decode_base64(&data) } else { Some(data) }
}

/// RFC 4648, but also accepts the URL-safe alphabet, spaces and missing padding.
fn decode_base64(data: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(data.len() / 4 * 3);
    let (mut bits, mut count) = (0u32, 0);
    for byte in data {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            _ if byte.is_ascii_whitespace() => continue,
            _ => return None,
        };
        bits = bits << 6 | u32::from(value);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    Some(out)
}

pub fn percent_decode(s: &str) -> String {
    String::from_utf8_lossy(&percent_decode_bytes(s)).into_owned()
}

fn percent_decode_bytes(s: &str) -> Vec<u8> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |i: usize| bytes.get(i).and_then(|b| (*b as char).to_digit(16));
        if let (b'%', Some(hi), Some(lo)) = (bytes[i], hex(i + 1), hex(i + 2)) {
            out.push((hi * 16 + lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_urls() {
        let decode = |url: &str| decode_data_url(url).map(|d| String::from_utf8(d).unwrap());
        assert_eq!(decode("data:,a%20b").unwrap(), "a b");
        assert_eq!(decode(" DATA:image/svg+xml;charset=utf-8,<svg fill='%23fff'>").unwrap(), "<svg fill='#fff'>");
        assert_eq!(decode("data:text/plain;base64,aGk/\n Pg==").unwrap(), "hi?>");
        assert_eq!(decode("data:;base64,aGk%2FPg").unwrap(), "hi?>");
        assert!(decode("data:;base64,!").is_none() && decode("data:x").is_none() && decode("http://a,b").is_none());
    }

    #[test]
    fn parses() {
        let url = Url::parse(" HTTPS://User:pw@Example.COM:443/a b/../ü?q=1 2#top\n").unwrap();
        assert_eq!(url.to_string(), "https://example.com/%C3%BC?q=1%202#top");
        assert_eq!(url.port_or_default(), 443);
        assert_eq!(Url::parse("http://[::1]:8080").unwrap().to_string(), "http://[::1]:8080/");
        assert_eq!(Url::parse("mailto:a@b.c").unwrap().to_string(), "mailto:a@b.c");
        assert_eq!(Url::parse("http://a//b//c").unwrap().path, "//b//c");
        for bad in ["", "foo", "http://", "http://a:99999/", "http://a b/"] {
            assert!(Url::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn resolves_rfc3986_examples() {
        let base = Url::parse("http://a/b/c/d;p?q").unwrap();
        for (reference, expected) in [
            ("g", "http://a/b/c/g"),
            ("./g", "http://a/b/c/g"),
            ("g/", "http://a/b/c/g/"),
            ("/g", "http://a/g"),
            ("//g", "http://g/"),
            ("//g?y#s", "http://g/?y#s"),
            ("?y", "http://a/b/c/d;p?y"),
            ("g?y", "http://a/b/c/g?y"),
            ("#s", "http://a/b/c/d;p?q#s"),
            ("g#s", "http://a/b/c/g#s"),
            (";x", "http://a/b/c/;x"),
            ("", "http://a/b/c/d;p?q"),
            (".", "http://a/b/c/"),
            ("..", "http://a/b/"),
            ("../g", "http://a/b/g"),
            ("../../../g", "http://a/g"),
            ("/./g", "http://a/g"),
            ("/../g", "http://a/g"),
            ("g.", "http://a/b/c/g."),
            ("..g", "http://a/b/c/..g"),
            ("g;x=1/../y", "http://a/b/c/y"),
            ("g?y/../x", "http://a/b/c/g?y/../x"),
            ("http:g", "http://a/b/c/g"),
            ("https://x/y", "https://x/y"),
        ] {
            assert_eq!(base.join(reference).unwrap().to_string(), expected, "{reference}");
        }
    }

    #[test]
    fn form_encoding() {
        assert_eq!(form_encode([("q", "a b&ü"), ("x", "")]), "q=a+b%26%C3%BC&x=");
        assert_eq!(percent_decode("a%20%C3%BC%zz"), "a ü%zz");
    }
}
