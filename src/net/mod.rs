//! Fetching: connection reuse, redirects and content decoding on top of the
//! HTTP/1.1 and HTTP/2 implementations.

mod hpack;
mod hpack_tables;
mod http1;
mod http2;
mod inflate;
mod queue;
mod stream;

pub use queue::Cancel;

use crate::url::Url;
use rustls::ClientConfig;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::{fmt, io};
use stream::Stream;

/// Header names are lowercase.
pub type Header = (String, String);

const USER_AGENT: &str = concat!("Thistle/", env!("CARGO_PKG_VERSION"), " (+https://github.com/umyeshihello/thistle)");
const MAX_BODY: usize = 64 << 20;
const MAX_REDIRECTS: usize = 20;
const MAX_IDLE_CONNECTIONS: usize = 4;

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Protocol(String),
    /// The server says it did not act on the request, so it is safe to retry.
    Unprocessed,
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Io(e)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Error::Io(e) => e.fmt(f),
            Error::Protocol(message) => f.write_str(message),
            Error::Unprocessed => f.write_str("the server refused the request"),
        }
    }
}

fn protocol_error(message: &str) -> Error {
    Error::Protocol(message.into())
}

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub url: Url,
    pub kind: Kind,
    /// A URL-encoded form. Requests with a body are POSTs, all others GETs.
    pub body: Option<String>,
}

/// What the response is for. Servers can choose a format by it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Kind {
    #[default]
    Page,
    Style,
    Image,
    Font,
}

impl Request {
    pub fn get(url: Url) -> Request {
        Request { url, kind: Kind::Page, body: None }
    }

    fn method(&self) -> &'static str {
        if self.body.is_some() { "POST" } else { "GET" }
    }
}

impl AsRef<Request> for Request {
    fn as_ref(&self) -> &Request {
        self
    }
}

#[derive(Debug)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<Header>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        header(&self.headers, name)
    }
}

fn header<'a>(headers: &'a [Header], name: &str) -> Option<&'a str> {
    headers.iter().find(|h| h.0 == name).map(|h| h.1.as_str())
}

/// The headers that are the same in every HTTP version.
fn request_headers(request: &Request) -> Vec<(&'static str, String)> {
    let accept = match request.kind {
        Kind::Page => "text/html,text/*;q=0.9,*/*;q=0.1",
        Kind::Style => "text/css,*/*;q=0.1",
        Kind::Font => "font/woff2,font/woff,font/ttf,font/otf,*/*;q=0.5",
        Kind::Image => "image/avif,image/webp,image/png,image/jpeg,image/gif,image/svg+xml,image/*;q=0.5",
    };
    let mut headers = vec![
        ("user-agent", USER_AGENT.to_string()),
        ("accept", accept.into()),
        ("accept-encoding", "gzip".into()),
        ("accept-language", "en".into()),
    ];
    if let Some(body) = &request.body {
        headers.push(("content-type", "application/x-www-form-urlencoded".into()));
        headers.push(("content-length", body.len().to_string()));
    }
    headers
}

enum Connection {
    Http1(http1::Connection<Stream>),
    Http2(Box<http2::Connection<Stream>>),
}

impl Connection {
    fn send(&mut self, request: &Request) -> Result<Response, Error> {
        match self {
            Connection::Http1(c) => c.send(request),
            Connection::Http2(c) => c.send(request),
        }
    }

    fn reusable(&self) -> bool {
        match self {
            Connection::Http1(c) => c.reusable,
            Connection::Http2(c) => c.reusable,
        }
    }
}

/// An HTTP client that can be shared between threads.
pub struct Client {
    tls: Arc<ClientConfig>,
    /// Idle connections by origin.
    idle: Mutex<HashMap<String, Connection>>,
    queues: queue::Queues,
}

impl Default for Client {
    fn default() -> Self {
        Client { tls: stream::tls_config(), idle: Mutex::default(), queues: Default::default() }
    }
}

/// What to do after a response.
enum Next {
    Redirect(Request),
    Done(Url, Response),
}

impl Client {
    /// Follows redirects and undoes content encoding. The returned URL is the
    /// one that produced the response.
    pub fn fetch(&self, mut request: Request) -> Result<(Url, Response), Error> {
        for _ in 0..=MAX_REDIRECTS {
            check_scheme(&request)?;
            let response = self.exchange(&request)?;
            match next_step(request, response)? {
                Next::Redirect(next) => request = next,
                Next::Done(url, response) => return Ok((url, response)),
            }
        }
        Err(protocol_error("too many redirects"))
    }

    /// Sends one request, preferring an idle connection to the same origin.
    fn exchange(&self, request: &Request) -> Result<Response, Error> {
        let origin = origin(&request.url);
        // The server may have closed an idle connection at any time. Repeating a
        // GET is harmless, but a POST must not risk being sent twice.
        if let Some(mut connection) = self.take_idle(&origin).filter(|_| request.body.is_none()) {
            match connection.send(request) {
                Err(Error::Io(_) | Error::Unprocessed) => {}
                result => {
                    self.keep(origin, connection);
                    return result;
                }
            }
        }
        for retry in [true, false] {
            let mut connection = self.connect(&request.url)?;
            let result = connection.send(request);
            if retry && matches!(result, Err(Error::Unprocessed)) {
                continue;
            }
            self.keep(origin, connection);
            return result;
        }
        unreachable!("the last attempt always returns")
    }

    fn connect(&self, url: &Url) -> Result<Connection, Error> {
        Ok(match Stream::connect(url, &self.tls)? {
            (stream, true) => Connection::Http2(Box::new(http2::Connection::new(stream)?)),
            (stream, false) => Connection::Http1(http1::Connection::new(stream)),
        })
    }

    fn take_idle(&self, origin: &str) -> Option<Connection> {
        self.idle.lock().unwrap().remove(origin)
    }

    fn keep(&self, origin: String, connection: Connection) {
        if connection.reusable() {
            let mut idle = self.idle.lock().unwrap();
            if idle.len() >= MAX_IDLE_CONNECTIONS {
                idle.clear();
            }
            idle.insert(origin, connection);
        }
    }
}

/// Requests to the same origin can share a connection.
fn origin(url: &Url) -> String {
    format!("{}://{}", url.scheme, url.authority())
}

fn check_scheme(request: &Request) -> Result<(), Error> {
    match request.url.is_http() {
        true => Ok(()),
        false => Err(Error::Protocol(format!("cannot open {}: links", request.url.scheme))),
    }
}

fn next_step(mut request: Request, mut response: Response) -> Result<Next, Error> {
    // RFC 9110 section 15.4.
    let location = response.header("location");
    if let (301 | 302 | 303 | 307 | 308, Some(location)) = (response.status, location) {
        let mut url = request.url.join(location).map_err(Error::Protocol)?;
        if url.fragment.is_none() {
            url.fragment = request.url.fragment.take();
        }
        if response.status < 307 {
            request.body = None;
        }
        return Ok(Next::Redirect(Request { url, ..request }));
    }
    let encoding = response.header("content-encoding").unwrap_or("identity").to_ascii_lowercase();
    match encoding.as_str() {
        "identity" => {}
        _ if response.body.is_empty() => {}
        "gzip" | "x-gzip" => {
            response.body =
                inflate::gunzip(&response.body, MAX_BODY).ok_or_else(|| protocol_error("damaged gzip data"))?;
        }
        other => return Err(Error::Protocol(format!("unsupported content-encoding: {other}"))),
    }
    Ok(Next::Done(request.url, response))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    /// Answers each request with the next response, reconnecting when told to.
    fn serve(responses: Vec<&'static str>) -> (Url, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = Url::parse(&format!("http://{}/start", listener.local_addr().unwrap())).unwrap();
        let server = std::thread::spawn(move || {
            let mut requests = Vec::new();
            let mut stream = None;
            for response in responses {
                if response == "DROP" {
                    stream = None;
                    continue;
                }
                let stream = stream.get_or_insert_with(|| BufReader::new(listener.accept().unwrap().0));
                let mut lines = stream.by_ref().lines().map(Result::unwrap).take_while(|l| !l.is_empty());
                requests.push(lines.next().unwrap());
                lines.for_each(drop);
                stream.get_mut().write_all(response.as_bytes()).unwrap();
            }
            requests
        });
        (url, server)
    }

    use std::io::Read;

    #[test]
    fn redirects_reuse_connections_and_keep_fragments() {
        let (mut url, server) = serve(vec![
            "HTTP/1.1 302 Found\r\nLocation: next?x\r\nContent-Length: 0\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok",
        ]);
        url.fragment = Some("top".into());
        let (url, response) = Client::default().fetch(Request::get(url)).unwrap();
        assert_eq!(response.body, b"ok");
        assert_eq!((url.target().as_str(), url.fragment.as_deref()), ("/next?x", Some("top")));
        assert_eq!(server.join().unwrap(), ["GET /start HTTP/1.1", "GET /next?x HTTP/1.1"]);
    }

    #[test]
    fn retries_on_a_stale_connection() {
        let ok = "HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n";
        let (url, server) = serve(vec![ok, "DROP", ok]);
        let client = Client::default();
        client.fetch(Request::get(url.clone())).unwrap();
        client.fetch(Request::get(url)).unwrap();
        assert_eq!(server.join().unwrap().len(), 2);
    }
}
