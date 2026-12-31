//! HTTP/1.1 message exchange (RFC 9112).

use super::{Error, Header, MAX_BODY, Request, Response, header, protocol_error, request_headers};
use std::io::{self, BufRead, BufReader, Read, Write};

/// Limit for one line, and for a whole header section.
const MAX_HEADER_BYTES: u64 = 256 * 1024;

pub struct Connection<S> {
    io: BufReader<S>,
    /// Whether another request may be sent on this connection.
    pub reusable: bool,
}

impl<S: Read + Write> Connection<S> {
    pub fn new(stream: S) -> Self {
        Connection { io: BufReader::with_capacity(16 * 1024, stream), reusable: true }
    }

    pub fn send(&mut self, request: &Request) -> Result<Response, Error> {
        // Becomes true again once the response has been read to its end.
        self.reusable = false;
        let target = request.url.target();
        let mut head = format!("{} {target} HTTP/1.1\r\nhost: {}\r\n", request.method(), request.url.authority());
        for (name, value) in request_headers(request) {
            head += &format!("{name}: {value}\r\n");
        }
        head += "\r\n";
        let mut message = head.into_bytes();
        message.extend_from_slice(request.body.as_deref().unwrap_or_default().as_bytes());
        self.io.get_mut().write_all(&message)?;
        self.io.get_mut().flush()?;

        let (http11, status, headers) = loop {
            let line = self.read_line(&mut { MAX_HEADER_BYTES })?;
            let (http11, status) = parse_status_line(&line)?;
            let headers = self.read_headers()?;
            // 1xx responses are interim; the real one follows.
            if status >= 200 {
                break (http11, status, headers);
            }
            if status == 101 {
                return Err(protocol_error("unexpected protocol switch"));
            }
        };
        let connection = header(&headers, "connection").unwrap_or_default().to_ascii_lowercase();
        let mut options = connection.split(',').map(str::trim);
        let keep_alive = match http11 {
            true => !options.any(|o| o == "close"),
            false => options.any(|o| o == "keep-alive"),
        };
        let (body, delimited) = self.read_body(status, &headers)?;
        self.reusable = keep_alive && delimited;
        Ok(Response { status, headers, body })
    }

    /// Section 6.3. Also returns whether the body had an explicit end.
    fn read_body(&mut self, status: u16, headers: &[Header]) -> Result<(Vec<u8>, bool), Error> {
        if matches!(status, 204 | 304) {
            return Ok((Vec::new(), true));
        }
        if let Some(encoding) = header(headers, "transfer-encoding") {
            if !encoding.trim().eq_ignore_ascii_case("chunked") {
                return Err(protocol_error("unsupported transfer-encoding"));
            }
            let body = self.read_chunked()?;
            // Both headers at once can be an attempt at response smuggling.
            return Ok((body, header(headers, "content-length").is_none()));
        }
        let mut lengths = headers.iter().filter(|h| h.0 == "content-length").flat_map(|h| h.1.split(','));
        let mut body = Vec::new();
        if let Some(first) = lengths.next().map(str::trim) {
            if lengths.any(|l| l.trim() != first) {
                return Err(protocol_error("conflicting content-length"));
            }
            self.read_exactly(parse_length(first, 10)?, &mut body)?;
            return Ok((body, true));
        }
        // The body runs until the connection closes. Like other browsers, accept
        // a TLS stream that ends without close_notify here.
        match self.io.by_ref().take(MAX_BODY as u64 + 1).read_to_end(&mut body) {
            Err(e) if e.kind() != io::ErrorKind::UnexpectedEof => Err(e.into()),
            _ if body.len() > MAX_BODY => Err(protocol_error("response too large")),
            _ => Ok((body, false)),
        }
    }

    /// Section 7.1.
    fn read_chunked(&mut self) -> Result<Vec<u8>, Error> {
        let mut body = Vec::new();
        loop {
            let line = self.read_line(&mut { MAX_HEADER_BYTES })?;
            let size = line.split(';').next().unwrap_or_default().trim();
            let size = parse_length(size, 16)?;
            if size == 0 {
                self.read_headers()?; // Trailers.
                return Ok(body);
            }
            self.read_exactly(size, &mut body)?;
            if !self.read_line(&mut 2)?.is_empty() {
                return Err(protocol_error("malformed chunk"));
            }
        }
    }

    fn read_exactly(&mut self, len: usize, body: &mut Vec<u8>) -> Result<(), Error> {
        if len > MAX_BODY - body.len() {
            return Err(protocol_error("response too large"));
        }
        let read = self.io.by_ref().take(len as u64).read_to_end(body)?;
        if read < len {
            return Err(Error::Io(io::ErrorKind::UnexpectedEof.into()));
        }
        Ok(())
    }

    fn read_headers(&mut self) -> Result<Vec<Header>, Error> {
        let mut budget = MAX_HEADER_BYTES;
        let mut headers = Vec::new();
        loop {
            let line = self.read_line(&mut budget)?;
            if line.is_empty() {
                return Ok(headers);
            }
            // This also rejects obsolete line folding (section 5.2).
            match line.split_once(':') {
                Some((name, value)) if !name.is_empty() && !name.contains([' ', '\t']) => {
                    headers.push((name.to_ascii_lowercase(), value.trim().to_string()));
                }
                _ => return Err(protocol_error("malformed header")),
            }
        }
    }

    fn read_line(&mut self, budget: &mut u64) -> Result<String, Error> {
        let mut line = Vec::new();
        *budget -= self.io.by_ref().take(*budget).read_until(b'\n', &mut line)? as u64;
        if line.pop() != Some(b'\n') {
            return Err(match budget {
                0 => protocol_error("line too long"),
                _ => Error::Io(io::ErrorKind::UnexpectedEof.into()),
            });
        }
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        Ok(String::from_utf8(line).unwrap_or_else(|e| e.as_bytes().iter().map(|&b| b as char).collect()))
    }
}

fn parse_status_line(line: &str) -> Result<(bool, u16), Error> {
    let mut parts = line.splitn(3, ' ');
    let version = parts.next().and_then(|v| v.strip_prefix("HTTP/1."));
    let status = parts.next().filter(|s| s.len() == 3).and_then(|s| s.parse().ok());
    match (version, status) {
        (Some(minor), Some(status @ 100..)) => Ok((minor != "0", status)),
        _ => Err(protocol_error("malformed status line")),
    }
}

/// Digits only: `from_str_radix` alone would also accept a sign.
fn parse_length(s: &str, radix: u32) -> Result<usize, Error> {
    let digits = s.chars().all(|c| c.is_digit(radix));
    let length = usize::from_str_radix(s, radix).ok().filter(|_| digits);
    length.ok_or_else(|| protocol_error("invalid length"))
}

#[cfg(test)]
mod tests {
    use super::super::stream::Script;
    use super::*;
    use crate::url::Url;

    fn request() -> Request {
        Request::get(Url::parse("http://example.com:81/a?b#c").unwrap())
    }

    fn exchange(response: &str) -> (Result<Response, Error>, bool) {
        let mut connection = Connection::new(Script::new(response));
        let result = connection.send(&request());
        (result, connection.reusable)
    }

    #[test]
    fn writes_requests() {
        let mut connection = Connection::new(Script::new("HTTP/1.1 204 No Content\r\n\r\n"));
        let mut post = request();
        post.body = Some("x=1".into());
        connection.send(&post).unwrap();
        let sent = String::from_utf8(connection.io.get_ref().output.clone()).unwrap();
        assert!(sent.starts_with("POST /a?b HTTP/1.1\r\nhost: example.com:81\r\n"), "{sent}");
        assert!(sent.contains("\r\ncontent-length: 3\r\n") && sent.ends_with("\r\n\r\nx=1"), "{sent}");
    }

    #[test]
    fn reads_bodies() {
        for (response, body, reusable) in [
            ("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nhiEXTRA", "hi", true),
            ("HTTP/1.1 200 OK\r\nContent-Length: 2, 2\r\nConnection: Close\r\n\r\nhi", "hi", false),
            ("HTTP/1.0 200 OK\r\nContent-Length: 2\r\n\r\nhi", "hi", false),
            ("HTTP/1.1 200\r\n\r\nuntil close", "until close", false),
            ("HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n", "", true),
            (
                "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3;x=y\r\nabc\r\nA\r\n0123456789\r\n0\r\nT: 1\r\n\r\n",
                "abc0123456789",
                true,
            ),
        ] {
            let (result, reuse) = exchange(response);
            assert_eq!(result.unwrap().body, body.as_bytes(), "{response}");
            assert_eq!(reuse, reusable, "{response}");
        }
    }

    #[test]
    fn rejects_malformed_responses() {
        for response in [
            "",
            "HTP/1.1 200 OK\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhi",
            "HTTP/1.1 200 OK\r\nContent-Length: +2\r\n\r\nhi",
            "HTTP/1.1 200 OK\r\nContent-Length: 2, 3\r\n\r\nhi",
            "HTTP/1.1 200 OK\r\nContent-Length: 99999999999\r\n\r\nhi",
            "HTTP/1.1 200 OK\r\nBad Name: 2\r\n\r\n",
            "HTTP/1.1 200 OK\r\nA: 1\r\n folded\r\n\r\n",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nabc\r\n0\r\n\r\n",
        ] {
            let (result, reusable) = exchange(response);
            assert!(result.is_err() && !reusable, "{response}");
        }
    }
}
