//! TCP connections, optionally wrapped in TLS.

use super::Error;
use crate::url::Url;
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::Duration;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const IO_TIMEOUT: Duration = Duration::from_secs(30);

pub enum Stream {
    Plain(TcpStream),
    Tls(Box<StreamOwned<ClientConnection, TcpStream>>),
}

/// Uses ring because it is small and builds without extra tools on Windows. It
/// is marked deprecated only for its lack of post-quantum key exchange.
#[expect(deprecated)]
pub fn tls_config() -> Arc<ClientConfig> {
    let roots = RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = ClientConfig::builder_with_provider(provider).with_safe_default_protocol_versions();
    let builder = builder.expect("ring supports the default TLS versions");
    let mut config = builder.with_root_certificates(roots).with_no_client_auth();
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Arc::new(config)
}

impl Stream {
    /// Connects to the URL's origin. Also returns whether HTTP/2 was negotiated.
    pub fn connect(url: &Url, tls: &Arc<ClientConfig>) -> Result<(Stream, bool), Error> {
        let host = url.host.trim_matches(['[', ']']);
        let mut result = Err(Error::Protocol(format!("{host} has no address")));
        for address in (host, url.port_or_default()).to_socket_addrs()? {
            result = TcpStream::connect_timeout(&address, CONNECT_TIMEOUT).map_err(Error::Io);
            if result.is_ok() {
                break;
            }
        }
        let mut tcp = result?;
        tcp.set_read_timeout(Some(IO_TIMEOUT))?;
        tcp.set_write_timeout(Some(IO_TIMEOUT))?;
        tcp.set_nodelay(true)?;
        if url.scheme != "https" {
            return Ok((Stream::Plain(tcp), false));
        }
        let name = ServerName::try_from(host.to_string())
            .map_err(|_| Error::Protocol(format!("invalid TLS server name: {host}")))?;
        let mut session = ClientConnection::new(tls.clone(), name).map_err(io::Error::other)?;
        while session.is_handshaking() {
            session.complete_io(&mut tcp)?;
        }
        let http2 = session.alpn_protocol() == Some(b"h2");
        Ok((Stream::Tls(Box::new(StreamOwned::new(session, tcp))), http2))
    }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Stream::Plain(s) => s.read(buf),
            Stream::Tls(s) => s.read(buf),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Stream::Plain(s) => s.write(buf),
            Stream::Tls(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Stream::Plain(s) => s.flush(),
            Stream::Tls(s) => s.flush(),
        }
    }
}

/// An in-memory peer: reads come from a script, writes are recorded.
#[cfg(test)]
pub struct Script {
    pub input: io::Cursor<Vec<u8>>,
    pub output: Vec<u8>,
}

#[cfg(test)]
impl Script {
    pub fn new(input: impl Into<Vec<u8>>) -> Script {
        Script { input: io::Cursor::new(input.into()), output: Vec::new() }
    }
}

#[cfg(test)]
impl Read for Script {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.input.read(buf)
    }
}

#[cfg(test)]
impl Write for Script {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.output.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
