//! Loads pages together with their style sheets.

use crate::css::{MediaList, Stylesheet};
use crate::dom::Document;
use crate::html::decode_bytes;
use crate::net::{Client, Request, Response};
use crate::page::Page;
use crate::style::Sheet;
use crate::url::Url;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

/// How long a page waits for its style sheets before it is shown without them.
const STYLE_TIMEOUT: Duration = Duration::from_secs(8);
/// How deep style sheets can `@import` each other.
const MAX_IMPORT_DEPTH: usize = 4;
const MAX_SHEETS: usize = 64;
const MAX_CACHED: usize = 32;
/// Style sheets from one server are split over this many connections.
const CONNECTIONS_PER_SERVER: usize = 4;

/// Can be shared between threads.
#[derive(Default)]
pub struct Loader {
    client: Client,
    /// Parsed style sheets by URL, and when they expire. The pages of a site
    /// mostly use the same ones.
    cache: Mutex<HashMap<String, (Arc<Stylesheet>, Instant)>>,
}

/// The style sheets of a page by URL. Those that failed are missing.
type Loaded = HashMap<String, Arc<Stylesheet>>;

impl Loader {
    /// Loads a page. Failures become pages that describe them.
    pub fn load(self: &Arc<Self>, request: Request) -> Page {
        let url = request.url.clone();
        let mut page = match self.client.fetch(request) {
            Ok((url, response)) => Page::from_response(url, response),
            Err(error) => Page::message(url, "This page could not be loaded", &error.to_string()),
        };
        let base = page.base();
        page.sheets = self.load_styles(&mut page.doc, &base);
        page
    }

    /// Takes the style sheets out of a document and loads the external ones.
    fn load_styles(self: &Arc<Self>, doc: &mut Document, base: &Url) -> Vec<Sheet> {
        let deadline = Instant::now() + STYLE_TIMEOUT;
        // What to use in the end, in order: an address or a parsed sheet.
        let mut top_level = Vec::new();
        for source in std::mem::take(&mut doc.style_sources) {
            let media = MediaList::parse(&source.media);
            if !source.is_link {
                top_level.push((base.clone(), Some(Arc::new(Stylesheet::parse(&source.text))), media));
            } else if let Ok(url) = base.join(&source.text) {
                top_level.push((url, None, media));
            }
        }

        let mut loaded = Loaded::new();
        let mut wanted: Vec<Url> = Vec::new();
        for (url, sheet, _) in top_level.iter().filter(|(.., media)| media.can_match()) {
            match sheet {
                Some(sheet) => wanted.extend(imports(url, sheet).map(|(url, _)| url)),
                None => wanted.push(url.clone()),
            }
        }
        for _ in 0..MAX_IMPORT_DEPTH {
            wanted.retain(|url| is_allowed(base, url) && !loaded.contains_key(&key(url)));
            wanted.sort_by_key(key);
            wanted.dedup_by_key(|url| key(url));
            wanted.truncate(MAX_SHEETS.saturating_sub(loaded.len()));
            if wanted.is_empty() {
                break;
            }
            let new = self.fetch_styles(std::mem::take(&mut wanted), deadline);
            for (url, sheet) in new {
                wanted.extend(imports(&url, &sheet).map(|(url, _)| url));
                loaded.insert(key(&url), sheet);
            }
        }

        let mut sheets = Vec::new();
        for (url, sheet, media) in top_level {
            if let Some(sheet) = sheet.or_else(|| loaded.get(&key(&url)).cloned()) {
                add_with_imports(&url, &sheet, &[media], &loaded, 0, &mut sheets);
            }
        }
        sheets
    }

    /// Loads style sheets in parallel, until the deadline.
    fn fetch_styles(self: &Arc<Self>, urls: Vec<Url>, deadline: Instant) -> Vec<(Url, Arc<Stylesheet>)> {
        let mut found = Vec::new();
        let mut servers: HashMap<String, Vec<Url>> = HashMap::new();
        for url in urls {
            match self.cached(&url) {
                Some(sheet) => found.push((url, sheet)),
                None => servers.entry(url.authority()).or_default().push(url),
            }
        }
        let (sender, receiver) = mpsc::channel();
        for urls in servers.into_values() {
            // A few are fastest one after the other on a connection that is
            // already open.
            let per_connection = urls.len().div_ceil(CONNECTIONS_PER_SERVER).max(3);
            for urls in urls.chunks(per_connection) {
                let (loader, sender, urls) = (self.clone(), sender.clone(), urls.to_vec());
                std::thread::spawn(move || {
                    for url in urls {
                        if let Some(sheet) = loader.fetch_style(&url)
                            && sender.send((url, sheet)).is_err()
                        {
                            return; // Too late.
                        }
                    }
                });
            }
        }
        drop(sender);
        while let Ok(result) = receiver.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            found.push(result);
        }
        found
    }

    fn fetch_style(&self, url: &Url) -> Option<Arc<Stylesheet>> {
        let (_, response) = self.client.fetch(Request::get(url.clone())).ok()?;
        let sheet = Arc::new(parse_style(&response)?);
        if let Some(lifetime) = lifetime(&response) {
            let mut cache = self.cache.lock().unwrap();
            let now = Instant::now();
            cache.retain(|_, (_, expires)| *expires > now);
            if cache.len() >= MAX_CACHED
                && let Some(first) = cache.iter().min_by_key(|(_, (_, expires))| *expires).map(|(url, _)| url.clone())
            {
                cache.remove(&first);
            }
            cache.insert(key(url), (sheet.clone(), now + lifetime));
        }
        Some(sheet)
    }

    fn cached(&self, url: &Url) -> Option<Arc<Stylesheet>> {
        let cache = self.cache.lock().unwrap();
        cache.get(&key(url)).filter(|(_, expires)| *expires > Instant::now()).map(|(sheet, _)| sheet.clone())
    }
}

fn key(url: &Url) -> String {
    Url { fragment: None, ..url.clone() }.to_string()
}

/// Secure pages must not use insecure style sheets (W3C Mixed Content).
fn is_allowed(page: &Url, url: &Url) -> bool {
    url.is_http() && !(page.scheme == "https" && url.scheme == "http")
}

fn parse_style(response: &Response) -> Option<Stylesheet> {
    // Error pages are not style sheets, and neither is anything that does not
    // say it is one (RFC 2318, and the HTML standard's "text/css" check).
    let content_type = response.header("content-type").unwrap_or("text/css");
    let mime = content_type.split(';').next().unwrap_or_default().trim();
    if !(200..300).contains(&response.status) || !mime.eq_ignore_ascii_case("text/css") {
        return None;
    }
    Some(Stylesheet::parse(&decode_bytes(response.body.clone(), content_type)))
}

/// How long a response stays fresh (RFC 9111 section 4.2). `None` if it must
/// not be stored.
fn lifetime(response: &Response) -> Option<Duration> {
    let control = response.header("cache-control")?.to_ascii_lowercase();
    let mut seconds = None;
    for directive in control.split(',').map(str::trim) {
        match directive.split_once('=') {
            Some(("max-age", value)) => seconds = value.trim_matches('"').parse::<u64>().ok(),
            None if matches!(directive, "no-store" | "no-cache") => return None,
            _ => {}
        }
    }
    let age = response.header("age").and_then(|a| a.trim().parse().ok()).unwrap_or(0);
    let left = seconds?.saturating_sub(age).min(365 * 24 * 60 * 60);
    (left > 0).then(|| Duration::from_secs(left))
}

fn imports<'a>(base: &'a Url, sheet: &'a Stylesheet) -> impl Iterator<Item = (Url, &'a MediaList)> {
    let usable = sheet.imports.iter().filter(|import| import.media.can_match());
    usable.filter_map(|import| Some((base.join(&import.url).ok()?, &import.media)))
}

/// Imported rules come before those of the sheet itself.
fn add_with_imports(
    url: &Url,
    sheet: &Arc<Stylesheet>,
    media: &[MediaList],
    loaded: &Loaded,
    depth: usize,
    out: &mut Vec<Sheet>,
) {
    if depth < MAX_IMPORT_DEPTH {
        for (url, import_media) in imports(url, sheet) {
            if let Some(imported) = loaded.get(&key(&url)).filter(|_| out.len() < MAX_SHEETS) {
                let media = [media, std::slice::from_ref(import_media)].concat();
                add_with_imports(&url, imported, &media, loaded, depth + 1, out);
            }
        }
    }
    out.push(Sheet { rules: sheet.clone(), media: media.to_vec() });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    /// A server with fixed files that remembers what was requested.
    fn serve(files: &'static [(&'static str, &'static str, &'static str)]) -> (Url, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let log = Arc::new(Mutex::new(Vec::new()));
        let requests = log.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = BufReader::new(stream.unwrap());
                let mut lines = stream.by_ref().lines().map(Result::unwrap).take_while(|l| !l.is_empty());
                let path = lines.next().unwrap().split(' ').nth(1).unwrap().to_string();
                lines.for_each(drop);
                let (status, headers, body) = match files.iter().find(|f| f.0 == path) {
                    Some((_, headers, body)) => ("200 OK", *headers, *body),
                    None => ("404 Not Found", "Content-Type: text/css", "p{color:red}"),
                };
                let head = format!("HTTP/1.1 {status}\r\n{headers}\r\nContent-Length: {}", body.len());
                write!(stream.get_mut(), "{head}\r\nConnection: close\r\n\r\n{body}").unwrap();
                requests.lock().unwrap().push(path);
            }
        });
        (url, log)
    }

    #[test]
    fn loads_external_styles() {
        let (url, log) = serve(&[
            (
                "/",
                "Content-Type: text/html",
                "<base href=/css/><link rel=stylesheet href=a.css><style>@import 'b.css' print;s{top:0}</style>
                 <link rel=stylesheet href=/html media=screen><link rel=stylesheet href=missing.css><style></style>",
            ),
            ("/css/a.css", "Content-Type: text/css\r\nCache-Control: max-age=60", "@import url(../c.css);a{top:0}"),
            ("/css/b.css", "Content-Type: text/css; charset=utf-8", "b{top:0}b{top:0}"),
            (
                "/c.css",
                "Content-Type: text/css\r\nCache-Control: no-store, max-age=60",
                "@import 'css/a.css';c{top:0}c{top:0}c{top:0}",
            ),
            ("/html", "Content-Type: text/html", "p{color:red}"),
        ]);
        let loader = Arc::new(Loader::default());
        let page = loader.load(Request::get(url.clone()));
        let summary: Vec<_> = page.sheets.iter().map(|s| (s.rules.rules.len(), s.media.len())).collect();
        // a.css and c.css import each other, which ends at the depth limit.
        assert_eq!(summary[summary.len() - 4..], [(3, 2), (1, 1), (1, 1), (0, 1)]);
        assert!(page.doc.style_sources.is_empty());

        log.lock().unwrap().clear();
        loader.load(Request::get(url));
        let mut requests = log.lock().unwrap().clone();
        requests.sort();
        assert_eq!(requests, ["/", "/c.css", "/css/missing.css", "/html"], "a.css is cached");
    }

    #[test]
    fn lifetimes() {
        let of = |headers: &[(&str, &str)]| {
            let headers = headers.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect();
            lifetime(&Response { status: 200, headers, body: Vec::new() }).map(|d| d.as_secs())
        };
        assert_eq!(of(&[("cache-control", "public, max-age=300"), ("age", "100")]), Some(200));
        assert_eq!(of(&[("cache-control", "max-age=300, No-Store")]), None);
        assert_eq!(of(&[("cache-control", "max-age=5"), ("age", "100")]), None);
        assert_eq!(of(&[]), None);
    }

    #[test]
    fn mixed_content() {
        let url = |s| Url::parse(s).unwrap();
        assert!(!is_allowed(&url("https://a/"), &url("http://a/x.css")));
        assert!(is_allowed(&url("http://a/"), &url("https://b/x.css")));
        assert!(!is_allowed(&url("http://a/"), &url("data:text/css,x")));
    }
}
