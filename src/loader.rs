//! Loads pages, their style sheets, images and fonts.

mod cache;

use crate::css::{MediaList, Stylesheet};
use crate::dom::Document;
use crate::font::{self, Font};
use crate::html::decode_bytes;
use crate::image::{Bitmap, Frame, Image};
use crate::images::{FrameJob, ImageId};
use crate::net::{Cancel, Client, Kind, Request, Response};
use crate::page::Page;
use crate::pool::Pool;
use crate::style::Sheet;
use crate::url::{Url, decode_data_url, is_data_url};
use cache::{Cache, key, lifetime};
use std::collections::HashMap;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

/// How long a page waits for its style sheets before it is shown without them.
const STYLE_TIMEOUT: Duration = Duration::from_secs(8);
/// How deep style sheets can `@import` each other.
const MAX_IMPORT_DEPTH: usize = 4;
const MAX_SHEETS: usize = 64;
/// How much memory to use for image files that no page needs right now.
const IMAGE_CACHE_SIZE: usize = 32 << 20;
/// Counts the files as they were sent, which are about half as large.
const FONT_CACHE_SIZE: usize = 4 << 20;
const STYLE_CACHE_SIZE: usize = 32;
/// How long images and fonts are kept if the server does not say. They rarely change.
const FILE_LIFETIME: Duration = Duration::from_secs(5 * 60);

/// What a page needs from the outside.
pub enum Task {
    Page(Request),
    Image(ImageId, Request),
    /// Decodes an image to a size.
    Decode(ImageId, Image, (u32, u32)),
    Frame(Box<FrameJob>),
    /// Loads a font from an address. The first is whether the page is secure.
    Font(bool, Arc<str>),
}

/// The result of a task. For images and fonts, `None` means that they are not usable.
pub enum Event {
    Page(Box<Page>),
    Image(ImageId, Option<Image>),
    Bitmap(ImageId, (u32, u32), Option<Bitmap>),
    /// `None` after the last frame.
    Frame(Box<FrameJob>, Option<Frame>),
    Font(Arc<str>, Option<Font>),
}

/// Can be shared between threads.
pub struct Loader {
    client: Arc<Client>,
    pool: Arc<Pool>,
    /// The pages of a site mostly use the same style sheets and icons.
    styles: Cache<Arc<Stylesheet>>,
    images: Cache<Image>,
    fonts: Cache<Font>,
}

impl Default for Loader {
    fn default() -> Self {
        Loader {
            client: Arc::default(),
            pool: Arc::default(),
            styles: Cache::new(STYLE_CACHE_SIZE),
            images: Cache::new(IMAGE_CACHE_SIZE),
            fonts: Cache::new(FONT_CACHE_SIZE),
        }
    }
}

/// The style sheets of a page by URL. Those that failed are missing.
type Loaded = HashMap<String, Arc<Stylesheet>>;

impl Loader {
    /// Works on a task in the background. `done` is called on another thread,
    /// or not at all after a cancellation.
    pub fn start(self: &Arc<Self>, task: Task, cancel: Cancel, done: impl FnOnce(Event) + Send + 'static) {
        let loader = self.clone();
        match task {
            Task::Page(request) => {
                std::thread::spawn(move || done(Event::Page(Box::new(loader.load(request)))));
            }
            Task::Image(id, request) => {
                if let Some(image) = self.images.get(&request.url) {
                    done(Event::Image(id, Some(image)));
                    return;
                }
                let url = request.url.clone();
                self.client.submit(request, cancel, move |result| {
                    done(Event::Image(id, result.ok().and_then(|(_, response)| loader.receive_image(&url, response))));
                });
            }
            Task::Decode(id, image, size) => self.pool.run(move || {
                if !cancel.is_cancelled() {
                    done(Event::Bitmap(id, size, image.decode(size)));
                }
            }),
            Task::Font(is_secure, address) => self.load_font(is_secure, address, cancel, done),
            Task::Frame(mut job) => self.pool.run(move || {
                if !cancel.is_cancelled() {
                    let frame = job.run();
                    done(Event::Frame(job, frame));
                }
            }),
        }
    }

    fn load_font(
        self: &Arc<Self>,
        is_secure: bool,
        address: Arc<str>,
        cancel: Cancel,
        done: impl FnOnce(Event) + Send + 'static,
    ) {
        let loader = self.clone();
        if is_data_url(&address) {
            self.pool.run(move || {
                let font = decode_data_url(&address).and_then(font::decode);
                done(Event::Font(address, font));
            });
            return;
        }
        let url = Url::parse(&address).ok().filter(|url| url.is_http() && (url.scheme == "https" || !is_secure));
        let Some(url) = url else { return done(Event::Font(address, None)) };
        if let Some(font) = self.fonts.get(&url) {
            return done(Event::Font(address, Some(font)));
        }
        let request = Request { kind: Kind::Font, ..Request::get(url.clone()) };
        self.client.submit(request, cancel, move |result| {
            // Unpacking takes too long for the network thread.
            loader.pool.clone().run(move || {
                let font = result.ok().and_then(|(_, response)| loader.receive_font(&url, response));
                done(Event::Font(address, font));
            });
        });
    }

    fn receive_font(&self, url: &Url, response: Response) -> Option<Font> {
        let lifetime = lifetime(&response, FILE_LIFETIME);
        if !(200..300).contains(&response.status) {
            return None;
        }
        let size = response.body.len();
        let font = font::decode(response.body)?;
        if let Some(lifetime) = lifetime {
            self.fonts.insert(url, font.clone(), size, lifetime);
        }
        Some(font)
    }

    fn receive_image(&self, url: &Url, response: Response) -> Option<Image> {
        let lifetime = lifetime(&response, FILE_LIFETIME);
        if !(200..300).contains(&response.status) {
            return None;
        }
        let image = Image::new(response.body.into())?;
        if let Some(lifetime) = lifetime {
            self.images.insert(url, image.clone(), image.bytes(), lifetime);
        }
        Some(image)
    }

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
                let mut sheet = Stylesheet::parse(&source.text);
                sheet.resolve_urls(base);
                top_level.push((base.clone(), Some(Arc::new(sheet)), media));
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
        let (sender, receiver) = mpsc::channel();
        for url in urls {
            if let Some(sheet) = self.styles.get(&url) {
                found.push((url, sheet));
                continue;
            }
            let (loader, sender) = (self.clone(), sender.clone());
            let request = Request { kind: Kind::Style, ..Request::get(url.clone()) };
            self.client.submit(request, Cancel::default(), move |result| {
                let Ok((final_url, response)) = result else { return };
                // The network thread has more to do than parsing.
                loader.pool.clone().run(move || {
                    let Some(mut sheet) = parse_style(&response) else { return };
                    sheet.resolve_urls(&final_url);
                    let sheet = Arc::new(sheet);
                    if let Some(lifetime) = lifetime(&response, Duration::ZERO) {
                        loader.styles.insert(&url, sheet.clone(), 1, lifetime);
                    }
                    // Fails if it is too late.
                    let _ = sender.send((url, sheet));
                });
            });
        }
        drop(sender);
        while let Ok(result) = receiver.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            found.push(result);
        }
        found
    }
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
    use std::net::{TcpListener, TcpStream};
    use std::sync::Mutex;

    /// Paths with headers and contents.
    type Files = &'static [(&'static str, &'static str, &'static str)];

    /// A server with fixed files that remembers what was requested.
    fn serve(files: Files) -> (Url, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let log = Arc::new(Mutex::new(Vec::new()));
        let requests = log.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let requests = requests.clone();
                // One thread for each, as spare connections can stay silent.
                std::thread::spawn(move || answer(BufReader::new(stream.unwrap()), files, &requests));
            }
        });
        (url, log)
    }

    fn answer(mut stream: BufReader<TcpStream>, files: Files, requests: &Mutex<Vec<String>>) {
        let mut lines = stream.by_ref().lines().map_while(Result::ok).take_while(|l| !l.is_empty());
        let Some(line) = lines.next() else { return };
        let path = line.split(' ').nth(1).unwrap().to_string();
        lines.for_each(drop);
        // Before the answer, after which the test can look at it.
        requests.lock().unwrap().push(path.clone());
        let (status, headers, body) = match files.iter().find(|f| f.0 == path) {
            Some((_, headers, body)) => ("200 OK", *headers, *body),
            None => ("404 Not Found", "Content-Type: text/css", "p{color:red}"),
        };
        let head = format!("HTTP/1.1 {status}\r\n{headers}\r\nContent-Length: {}", body.len());
        write!(stream.get_mut(), "{head}\r\nConnection: close\r\n\r\n{body}").unwrap();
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
    fn mixed_content() {
        let url = |s| Url::parse(s).unwrap();
        assert!(!is_allowed(&url("https://a/"), &url("http://a/x.css")));
        assert!(is_allowed(&url("http://a/"), &url("https://b/x.css")));
        assert!(!is_allowed(&url("http://a/"), &url("data:text/css,x")));
    }
}
