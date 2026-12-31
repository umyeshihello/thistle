//! HTTP/2 (RFC 9113). One thread drives a connection, with any number of
//! requests on it at the same time.

use super::{Error, Header, MAX_BODY, Request, Response, header, hpack, protocol_error, request_headers};
use std::io::{BufReader, Read, Write};

const PREFACE: &[u8] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";
/// The default, and the most we accept since we never raise it.
const MAX_FRAME_SIZE: usize = 16384;
const DEFAULT_WINDOW: i64 = 65535;
/// Our receive window. Large enough that the server rarely waits for updates.
const RECEIVE_WINDOW: u32 = 4 << 20;
/// How many requests to send at the same time at most.
const MAX_STREAMS: usize = 64;
const MAX_HEADER_BLOCK: usize = 256 * 1024;

// Frame types (section 6).
const DATA: u8 = 0;
const HEADERS: u8 = 1;
const RST_STREAM: u8 = 3;
const SETTINGS: u8 = 4;
const PUSH_PROMISE: u8 = 5;
const PING: u8 = 6;
const GOAWAY: u8 = 7;
const WINDOW_UPDATE: u8 = 8;
const CONTINUATION: u8 = 9;

// Flags.
const END_STREAM: u8 = 0x1;
const ACK: u8 = 0x1;
const END_HEADERS: u8 = 0x4;
const PADDED: u8 = 0x8;
const PRIORITY: u8 = 0x20;

// Settings (section 6.5.2) and error codes (section 7).
const ENABLE_PUSH: u16 = 2;
const MAX_CONCURRENT_STREAMS: u16 = 3;
const INITIAL_WINDOW_SIZE: u16 = 4;
const PEER_MAX_FRAME_SIZE: u16 = 5;
const NO_ERROR: u32 = 0;
const REFUSED_STREAM: u32 = 7;

struct Frame {
    kind: u8,
    flags: u8,
    stream: u32,
    payload: Vec<u8>,
}

pub struct Connection<S> {
    io: BufReader<S>,
    decoder: hpack::Decoder,
    next_stream: u32,
    /// How much we may send on the connection.
    send_window: i64,
    /// Received bytes not yet returned to the peer's connection window.
    unacknowledged: u32,
    peer_initial_window: i64,
    peer_max_frame: usize,
    /// How many requests the server accepts at the same time.
    max_streams: usize,
    /// Whether another request may be sent on this connection.
    pub reusable: bool,
}

/// The state of one stream.
#[derive(Default)]
struct Exchange {
    id: u32,
    send_window: i64,
    unacknowledged: u32,
    /// The header block being collected from HEADERS and CONTINUATION frames.
    block: Option<Vec<u8>>,
    ends_after_block: bool,
    headers: Option<(u16, Vec<Header>)>,
    body: Vec<u8>,
    done: bool,
    /// Why the server gave up on this stream.
    failed: Option<Error>,
}

impl Exchange {
    fn finish(self) -> Result<Response, Error> {
        if let Some(error) = self.failed {
            return Err(error);
        }
        let (status, headers) = self.headers.ok_or_else(|| protocol_error("body without headers"))?;
        let expected = header(&headers, "content-length").and_then(|l| l.parse().ok());
        if expected.is_some_and(|l: usize| l != self.body.len()) && status != 304 {
            return Err(protocol_error("wrong content-length"));
        }
        Ok(Response { status, headers, body: self.body })
    }
}

impl<S: Read + Write> Connection<S> {
    pub fn new(stream: S) -> Result<Self, Error> {
        let mut connection = Connection {
            io: BufReader::with_capacity(MAX_FRAME_SIZE + 9, stream),
            decoder: hpack::Decoder::default(),
            next_stream: 1,
            send_window: DEFAULT_WINDOW,
            unacknowledged: 0,
            peer_initial_window: DEFAULT_WINDOW,
            peer_max_frame: MAX_FRAME_SIZE,
            max_streams: MAX_STREAMS,
            reusable: true,
        };
        let mut hello = PREFACE.to_vec();
        let mut settings = Vec::new();
        for (id, value) in [(ENABLE_PUSH, 0), (INITIAL_WINDOW_SIZE, RECEIVE_WINDOW)] {
            settings.extend(id.to_be_bytes());
            settings.extend(value.to_be_bytes());
        }
        push_frame(&mut hello, SETTINGS, 0, 0, &settings);
        let extra = RECEIVE_WINDOW - DEFAULT_WINDOW as u32;
        push_frame(&mut hello, WINDOW_UPDATE, 0, 0, &extra.to_be_bytes());
        // Sent together with the first request.
        connection.io.get_mut().write_all(&hello)?;
        Ok(connection)
    }

    pub fn send(&mut self, request: &Request) -> Result<Response, Error> {
        let (mut pending, mut result) = (Some(request), None);
        let (_, error) = self.run(&mut || pending.take(), &mut |_, response| result = Some(response));
        result.or(error.map(Err)).unwrap_or_else(|| Err(protocol_error("no response")))
    }

    /// Sends requests as long as `next` has some, many at the same time, and
    /// passes each response to `done` as soon as it is complete. If the
    /// connection breaks, returns what was not answered along with the reason.
    pub fn run<T: AsRef<Request>>(
        &mut self,
        next: &mut dyn FnMut() -> Option<T>,
        done: &mut dyn FnMut(T, Result<Response, Error>),
    ) -> (Vec<T>, Option<Error>) {
        self.reusable = false;
        let mut active = Vec::new();
        let mut waiting = Vec::new();
        loop {
            let error = match self.advance(next, &mut active, &mut waiting) {
                Ok(true) => None,
                Ok(false) => {
                    self.reusable = !self.going_away();
                    return (Vec::new(), None);
                }
                Err(error) => Some(error),
            };
            // Also after an error, as some may have been answered before it.
            for i in (0..active.len()).rev().filter(|i| active[*i].done).collect::<Vec<_>>() {
                done(waiting.swap_remove(i), active.swap_remove(i).finish());
            }
            if let Some(error) = error {
                if matches!(error, Error::Protocol(_)) {
                    // Say why before hanging up: last stream 0, PROTOCOL_ERROR.
                    let _ = self.write_frame(GOAWAY, 0, 0, &[0, 0, 0, 0, 0, 0, 0, 1]);
                }
                return (waiting, Some(error));
            }
        }
    }

    /// Sends new requests and then handles one frame. Returns false when there
    /// is nothing left to do.
    fn advance<T: AsRef<Request>>(
        &mut self,
        next: &mut dyn FnMut() -> Option<T>,
        active: &mut Vec<Exchange>,
        waiting: &mut Vec<T>,
    ) -> Result<bool, Error> {
        while active.len() < self.max_streams && !self.going_away() {
            let Some(ticket) = next() else { break };
            active.push(Exchange {
                id: self.next_stream,
                send_window: self.peer_initial_window,
                ..Exchange::default()
            });
            self.next_stream += 2;
            waiting.push(ticket);
            let last = active.len() - 1;
            self.send_request(waiting[last].as_ref(), active)?;
        }
        if active.is_empty() {
            return Ok(false);
        }
        self.receive(active)?;
        Ok(true)
    }

    /// GOAWAY is recorded by using up the stream ids.
    fn going_away(&self) -> bool {
        self.next_stream >= 1 << 31
    }

    /// Sends the request for the last of the active streams.
    fn send_request(&mut self, request: &Request, active: &mut [Exchange]) -> Result<(), Error> {
        let current = active.len() - 1;
        let id = active[current].id;
        let (authority, target) = (request.url.authority(), request.url.target());
        let mut headers = vec![
            (":method", request.method()),
            (":scheme", &request.url.scheme),
            (":authority", &authority),
            (":path", &target),
        ];
        let common = request_headers(request);
        headers.extend(common.iter().map(|(name, value)| (*name, value.as_str())));

        let mut body = request.body.as_deref().unwrap_or_default().as_bytes();
        let block = hpack::encode(&headers);
        let mut frames = Vec::new();
        let mut chunks = block.chunks(self.peer_max_frame).peekable();
        let mut kind = HEADERS;
        let mut flags = if body.is_empty() { END_STREAM } else { 0 };
        while let Some(chunk) = chunks.next() {
            if chunks.peek().is_none() {
                flags |= END_HEADERS;
            }
            push_frame(&mut frames, kind, flags, id, chunk);
            (kind, flags) = (CONTINUATION, 0);
        }
        self.io.get_mut().write_all(&frames)?;
        self.io.get_mut().flush()?;

        while !body.is_empty() && !active[current].done {
            let window = self.send_window.min(active[current].send_window).max(0) as usize;
            if window == 0 {
                self.receive(active)?;
                continue;
            }
            let (chunk, rest) = body.split_at(body.len().min(window).min(self.peer_max_frame));
            body = rest;
            self.send_window -= chunk.len() as i64;
            active[current].send_window -= chunk.len() as i64;
            let flags = if body.is_empty() { END_STREAM } else { 0 };
            self.write_frame(DATA, flags, id, chunk)?;
        }
        Ok(())
    }

    /// Reads and handles one frame.
    fn receive(&mut self, active: &mut [Exchange]) -> Result<(), Error> {
        let frame = self.read_frame()?;
        let open_block = active.iter().find(|e| e.block.is_some()).map(|e| e.id);
        if open_block.is_some_and(|id| frame.kind != CONTINUATION || frame.stream != id) {
            return Err(protocol_error("interrupted header block"));
        }
        // Whether the frame type belongs to a stream or to the connection.
        let on_stream = match frame.kind {
            DATA | HEADERS | RST_STREAM | CONTINUATION => Some(true),
            SETTINGS | PING | GOAWAY => Some(false),
            _ => None,
        };
        if on_stream.is_some_and(|s| s != (frame.stream != 0)) || frame.stream >= self.next_stream {
            return Err(protocol_error("frame on the wrong stream"));
        }
        let index = active.iter().position(|e| e.id == frame.stream);
        match frame.kind {
            DATA => {
                let len = frame.payload.len() as u32;
                let data = strip_padding(&frame)?;
                if let Some(exchange) = index.map(|i| &mut active[i]) {
                    if exchange.headers.is_none() || exchange.body.len() + data.len() > MAX_BODY {
                        return Err(protocol_error("unexpected or oversized body"));
                    }
                    exchange.body.extend_from_slice(data);
                    exchange.done = frame.flags & END_STREAM != 0;
                    exchange.unacknowledged += len;
                    if exchange.unacknowledged > RECEIVE_WINDOW / 2 && !exchange.done {
                        self.update_window(exchange.id, exchange.unacknowledged)?;
                        exchange.unacknowledged = 0;
                    }
                }
                self.unacknowledged += len;
                if self.unacknowledged > RECEIVE_WINDOW / 2 {
                    self.update_window(0, self.unacknowledged)?;
                    self.unacknowledged = 0;
                }
            }
            HEADERS => {
                let mut block = strip_padding(&frame)?;
                if frame.flags & PRIORITY != 0 {
                    block = block.get(5..).ok_or_else(|| protocol_error("short HEADERS frame"))?;
                }
                // Header blocks change the decoder's state, so none may be skipped.
                let exchange = index.map(|i| &mut active[i]);
                let exchange = exchange.ok_or_else(|| protocol_error("HEADERS on a closed stream"))?;
                exchange.block = Some(block.to_vec());
                exchange.ends_after_block = frame.flags & END_STREAM != 0;
                self.finish_block(&frame, exchange)?;
            }
            CONTINUATION => {
                let unexpected = || protocol_error("unexpected CONTINUATION");
                let exchange = index.map(|i| &mut active[i]).ok_or_else(unexpected)?;
                let block = exchange.block.as_mut().ok_or_else(unexpected)?;
                block.extend_from_slice(&frame.payload);
                if block.len() > MAX_HEADER_BLOCK {
                    return Err(protocol_error("headers too large"));
                }
                self.finish_block(&frame, exchange)?;
            }
            RST_STREAM => {
                let code = be32(&frame.payload, 0)?;
                if let Some(exchange) = index.map(|i| &mut active[i]).filter(|e| !e.done) {
                    exchange.done = true;
                    exchange.failed = Some(match code {
                        REFUSED_STREAM => Error::Unprocessed,
                        _ => Error::Protocol(format!("stream reset by server (HTTP/2 error {code})")),
                    });
                }
            }
            SETTINGS if frame.flags & ACK == 0 => {
                if frame.payload.len() % 6 != 0 {
                    return Err(protocol_error("malformed SETTINGS"));
                }
                for setting in frame.payload.as_chunks::<6>().0 {
                    let id = u16::from_be_bytes([setting[0], setting[1]]);
                    match (id, be32(setting, 2)?) {
                        (INITIAL_WINDOW_SIZE, value @ 0..0x8000_0000) => {
                            // Applies to open streams too (section 6.9.2).
                            let change = i64::from(value) - self.peer_initial_window;
                            active.iter_mut().for_each(|e| e.send_window += change);
                            self.peer_initial_window = i64::from(value);
                        }
                        (MAX_CONCURRENT_STREAMS, value) => self.max_streams = MAX_STREAMS.min(value as usize),
                        (PEER_MAX_FRAME_SIZE, value @ 0x4000..0x100_0000) => self.peer_max_frame = value as usize,
                        (INITIAL_WINDOW_SIZE | PEER_MAX_FRAME_SIZE, _) => {
                            return Err(protocol_error("invalid setting"));
                        }
                        _ => {}
                    }
                }
                self.write_frame(SETTINGS, ACK, 0, &[])?;
            }
            PUSH_PROMISE => return Err(protocol_error("push was disabled")),
            PING if frame.payload.len() != 8 => return Err(protocol_error("malformed PING")),
            PING if frame.flags & ACK == 0 => self.write_frame(PING, ACK, 0, &frame.payload)?,
            GOAWAY => {
                let last_stream = be32(&frame.payload, 0)? & 0x7fff_ffff;
                let code = be32(&frame.payload, 4)?;
                self.next_stream = 1 << 31;
                for exchange in active.iter_mut().filter(|e| e.id > last_stream) {
                    (exchange.done, exchange.failed) = (true, Some(Error::Unprocessed));
                }
                if code != NO_ERROR {
                    return Err(Error::Protocol(format!("closed by server (HTTP/2 error {code})")));
                }
            }
            WINDOW_UPDATE => {
                let increment = i64::from(be32(&frame.payload, 0)? & 0x7fff_ffff);
                let mut unused = 0;
                let window = match index {
                    _ if frame.stream == 0 => &mut self.send_window,
                    Some(index) => &mut active[index].send_window,
                    None => &mut unused,
                };
                *window += increment;
                if increment == 0 || *window >= 1 << 31 {
                    return Err(protocol_error("invalid WINDOW_UPDATE"));
                }
            }
            // Acknowledgements, and types we do not know, which must be ignored.
            _ => {}
        }
        Ok(())
    }

    fn finish_block(&mut self, frame: &Frame, exchange: &mut Exchange) -> Result<(), Error> {
        if frame.flags & END_HEADERS == 0 {
            return Ok(());
        }
        let block = exchange.block.take().unwrap_or_default();
        let headers = self.decoder.decode(&block).ok_or_else(|| protocol_error("bad header compression"))?;
        exchange.done = exchange.ends_after_block;
        if exchange.headers.is_some() {
            return Ok(()); // Trailers.
        }
        let status = header(&headers, ":status").and_then(|s| s.parse().ok());
        match status.ok_or_else(|| protocol_error("missing :status"))? {
            // Interim responses are followed by the real one.
            100..200 if exchange.done => Err(protocol_error("missing final response")),
            100..200 => Ok(()),
            status => {
                exchange.headers = Some((status, headers));
                Ok(())
            }
        }
    }

    fn update_window(&mut self, stream: u32, increment: u32) -> Result<(), Error> {
        self.write_frame(WINDOW_UPDATE, 0, stream, &increment.to_be_bytes())
    }

    fn write_frame(&mut self, kind: u8, flags: u8, stream: u32, payload: &[u8]) -> Result<(), Error> {
        let mut frame = Vec::with_capacity(9 + payload.len());
        push_frame(&mut frame, kind, flags, stream, payload);
        self.io.get_mut().write_all(&frame)?;
        self.io.get_mut().flush()?;
        Ok(())
    }

    fn read_frame(&mut self) -> Result<Frame, Error> {
        let mut head = [0; 9];
        self.io.read_exact(&mut head)?;
        let len = be32(&[0, head[0], head[1], head[2]], 0)? as usize;
        if len > MAX_FRAME_SIZE {
            return Err(protocol_error("frame too large"));
        }
        let mut payload = vec![0; len];
        self.io.read_exact(&mut payload)?;
        Ok(Frame { kind: head[3], flags: head[4], stream: be32(&head, 5)? & 0x7fff_ffff, payload })
    }
}

/// Section 4.1.
fn push_frame(out: &mut Vec<u8>, kind: u8, flags: u8, stream: u32, payload: &[u8]) {
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes()[1..]);
    out.extend_from_slice(&[kind, flags]);
    out.extend_from_slice(&stream.to_be_bytes());
    out.extend_from_slice(payload);
}

fn strip_padding(frame: &Frame) -> Result<&[u8], Error> {
    if frame.flags & PADDED == 0 {
        return Ok(&frame.payload);
    }
    let content = frame.payload.split_first().and_then(|(&padding, rest)| {
        let len = rest.len().checked_sub(usize::from(padding))?;
        Some(&rest[..len])
    });
    content.ok_or_else(|| protocol_error("invalid padding"))
}

fn be32(bytes: &[u8], at: usize) -> Result<u32, Error> {
    let bytes = bytes.get(at..at + 4).and_then(|b| b.try_into().ok());
    bytes.map(u32::from_be_bytes).ok_or_else(|| protocol_error("short frame"))
}

#[cfg(test)]
mod tests {
    use super::super::stream::Script;
    use super::*;
    use crate::url::Url;

    type Raw<'a> = (u8, u8, u32, &'a [u8]);

    fn exchange(body: Option<String>, frames: &[Raw]) -> (Result<Response, Error>, Connection<Script>) {
        let mut input = Vec::new();
        for (kind, flags, stream, payload) in frames {
            push_frame(&mut input, *kind, *flags, *stream, payload);
        }
        let mut connection = Connection::new(Script::new(input)).unwrap();
        let mut request = Request::get(Url::parse("https://example.com/x").unwrap());
        request.body = body;
        (connection.send(&request), connection)
    }

    fn sent(connection: &Connection<Script>) -> Vec<Frame> {
        let output = &connection.io.get_ref().output;
        assert!(output.starts_with(PREFACE));
        let mut reader = Connection::new(Script::new(&output[PREFACE.len()..])).unwrap();
        std::iter::from_fn(|| reader.read_frame().ok()).collect()
    }

    const OK: &[u8] = &[0x88]; // ":status: 200" from the static table.

    #[test]
    fn full_exchange() {
        let hello = hpack::encode(&[(":status", "200"), ("content-length", "5")]);
        let (result, mut connection) = exchange(
            None,
            &[
                (SETTINGS, 0, 0, &[]),
                (PING, 0, 0, b"12345678"),
                (HEADERS, END_HEADERS, 1, &hpack::encode(&[(":status", "103")])),
                (HEADERS, PADDED | PRIORITY, 1, &[&[2, 0, 0, 0, 0, 9], &hello[..4], &[0, 0]].concat()),
                (CONTINUATION, END_HEADERS, 1, &hello[4..]),
                (0xbe, 0, 1, b"unknown type"),
                (DATA, 0, 1, b"he"),
                (DATA, PADDED, 1, &[&[3][..], b"llo", &[0; 3]].concat()),
                (HEADERS, END_HEADERS | END_STREAM, 1, &hpack::encode(&[("trailer", "1")])),
                // Second response, on the same connection.
                (HEADERS, END_HEADERS | END_STREAM, 3, OK),
            ],
        );
        assert_eq!(result.unwrap().body, b"hello");
        assert!(connection.reusable);
        let request = Request::get(Url::parse("https://example.com/y").unwrap());
        assert_eq!(connection.send(&request).unwrap().status, 200);

        let sent = sent(&connection);
        assert!(sent.iter().any(|f| f.kind == PING && f.flags == ACK && f.payload == b"12345678"));
        assert!(sent.iter().any(|f| f.kind == SETTINGS && f.flags == ACK));
        let headers = sent.iter().find(|f| f.kind == HEADERS).unwrap();
        assert_eq!(headers.flags, END_HEADERS | END_STREAM);
        let headers = hpack::Decoder::default().decode(&headers.payload).unwrap();
        assert_eq!(header(&headers, ":authority"), Some("example.com"));
        assert_eq!(header(&headers, ":path"), Some("/x"));
    }

    #[test]
    fn many_requests_at_once() {
        let mut input = Vec::new();
        let frames: &[Raw] = &[
            (SETTINGS, 0, 0, &[0, 3, 0, 0, 0, 2]),
            (HEADERS, END_HEADERS, 3, OK),
            (HEADERS, END_HEADERS, 1, OK),
            (DATA, 0, 1, b"on"),
            (DATA, END_STREAM, 3, b"two"),
            (RST_STREAM, 0, 5, &REFUSED_STREAM.to_be_bytes()),
            (DATA, END_STREAM, 1, b"e"),
            (HEADERS, 5, 7, OK),
        ];
        for (kind, flags, stream, payload) in frames {
            push_frame(&mut input, *kind, *flags, *stream, payload);
        }
        let mut connection = Connection::new(Script::new(input)).unwrap();
        connection.max_streams = 3;
        let requests: Vec<_> = ["1", "2", "3", "4", "5"]
            .map(|path| Request::get(Url::parse(&format!("https://a/{path}")).unwrap()))
            .into();
        let mut queue = requests.iter();
        let mut log = Vec::new();
        let (left, error) = connection.run(&mut || queue.next(), &mut |request, response| {
            let body = response.map(|r| String::from_utf8(r.body).unwrap()).unwrap_or("refused".into());
            log.push(format!("{} {body}", request.url.path));
        });
        assert_eq!(log, ["/2 two", "/3 refused", "/1 one", "/4 "]);
        // The input ends before the last request is answered.
        assert_eq!(left.iter().map(|r| r.url.path.as_str()).collect::<Vec<_>>(), ["/5"]);
        assert!(matches!(error, Some(Error::Io(_))) && !connection.reusable);
    }

    #[test]
    fn uploads_respect_flow_control() {
        let small_window = [0, 4, 0, 0, 0, 10];
        let body = "x".repeat(70_000);
        let (result, connection) = exchange(
            Some(body.clone()),
            &[
                // Arrives when the 65535 byte window is used up, making it negative.
                (SETTINGS, 0, 0, &small_window),
                (WINDOW_UPDATE, 0, 0, &100_000u32.to_be_bytes()),
                (WINDOW_UPDATE, 0, 1, &100_000u32.to_be_bytes()),
                (HEADERS, END_HEADERS | END_STREAM, 1, OK),
            ],
        );
        result.unwrap();
        let data: Vec<_> = sent(&connection).into_iter().filter(|f| f.kind == DATA).collect();
        assert_eq!(data.iter().map(|f| f.payload.len()).sum::<usize>(), body.len());
        assert!(data.iter().all(|f| f.payload.len() <= MAX_FRAME_SIZE));
        assert_eq!(data.last().unwrap().flags, END_STREAM);
    }

    #[test]
    fn retryable_failures() {
        for frame in [(RST_STREAM, 0, 1, &REFUSED_STREAM.to_be_bytes()[..]), (GOAWAY, 0, 0, &[0; 8])] {
            let (result, connection) = exchange(None, &[frame]);
            assert!(matches!(result, Err(Error::Unprocessed)));
            // One refused stream says nothing about the next.
            assert_eq!(connection.reusable, frame.0 == RST_STREAM);
        }
    }

    #[test]
    fn graceful_goaway_finishes_the_response() {
        let (result, connection) = exchange(None, &[(GOAWAY, 0, 0, &[0, 0, 0, 1, 0, 0, 0, 0]), (HEADERS, 5, 1, OK)]);
        assert_eq!(result.unwrap().status, 200);
        assert!(!connection.reusable);
    }

    #[test]
    fn protocol_violations() {
        let cases: &[&[Raw]] = &[
            &[(DATA, END_STREAM, 1, b"no headers")],
            &[(DATA, 0, 0, b"stream 0")],
            &[(HEADERS, 5, 3, OK)],
            &[(HEADERS, 0, 1, OK), (PING, 0, 0, &[0; 8])],
            &[(CONTINUATION, END_HEADERS, 1, OK)],
            &[(HEADERS, 5 | PADDED, 1, &[9, 0x88])],
            &[(HEADERS, 5, 1, &[0x80])],
            &[(PUSH_PROMISE, 0, 1, &[0; 8])],
            &[(WINDOW_UPDATE, 0, 0, &[0; 4])],
            &[(SETTINGS, 0, 0, &[0; 5])],
            &[(PING, 0, 0, &[0; 7])],
            &[(DATA, 0, 1, &[0; MAX_FRAME_SIZE + 1])],
        ];
        for frames in cases {
            let (result, connection) = exchange(None, frames);
            assert!(matches!(result, Err(Error::Protocol(_))), "{frames:?}");
            assert_eq!(sent(&connection).last().unwrap().kind, GOAWAY);
        }
    }
}
