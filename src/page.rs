//! A loaded page: its document plus what is needed to show it again.

use crate::dom::{Document, NodeId, ROOT};
use crate::font::Fonts;
use crate::html::{decode_bytes, escape, parse};
use crate::layout::Layout;
use crate::net::{Client, Request, Response};
use crate::url::{Url, percent_decode};

pub struct Page {
    pub url: Url,
    pub title: String,
    pub doc: Document,
    /// Created on demand and dropped while the page is not shown.
    layout: Option<Layout>,
    pub scroll: f32,
}

impl Page {
    pub fn from_html(url: Url, html: &str) -> Page {
        let doc = parse(html);
        let title = doc.find("title").map(|t| doc.text_content(t)).unwrap_or_default();
        Page { url, title, doc, layout: None, scroll: 0.0 }
    }

    /// Fetches a page. Failures become pages that describe them.
    pub fn load(client: &Client, request: Request) -> Page {
        let url = request.url.clone();
        match client.fetch(request) {
            Ok((url, response)) => Page::from_response(url, response),
            Err(error) => Page::message(url, "This page could not be loaded", &error.to_string()),
        }
    }

    fn message(url: Url, heading: &str, detail: &str) -> Page {
        let (shown_url, detail) = (escape(&url.to_string()), escape(detail));
        let html =
            format!("<title>{heading}</title><h1>{heading}</h1><p>{detail}<p><a href=\"{shown_url}\">Try again</a>");
        Page::from_html(url, &html)
    }

    fn from_response(url: Url, response: Response) -> Page {
        let content_type = response.header("content-type").unwrap_or("text/html").to_string();
        let mime = content_type.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
        if response.body.is_empty() && response.status != 200 {
            return Page::message(url, "The server sent an empty page", &format!("HTTP status {}", response.status));
        }
        match mime.as_str() {
            "text/html" | "application/xhtml+xml" => Page::from_html(url, &decode_bytes(response.body, &content_type)),
            _ if mime.starts_with("text/") || mime.ends_with("json") || mime.ends_with("xml") => {
                let text = decode_bytes(response.body, &content_type);
                Page::from_html(url, &format!("<pre>\n{}</pre>", escape(&text)))
            }
            _ => Page::message(url, "This type of file cannot be shown", &mime),
        }
    }

    /// Lays the page out unless that has been done already.
    pub fn layout(&mut self, fonts: &mut Fonts, width: f32, scale: f32) -> &Layout {
        self.layout.get_or_insert_with(|| Layout::new(&self.doc, fonts, width, scale))
    }

    pub fn current_layout(&self) -> Option<&Layout> {
        self.layout.as_ref()
    }

    pub fn drop_layout(&mut self) {
        self.layout = None;
    }

    /// Resolves a link, taking `<base>` into account.
    pub fn resolve(&self, href: &str) -> Result<Url, String> {
        self.base().join(href)
    }

    pub fn base(&self) -> Url {
        let bases = self.doc.descendants(ROOT).filter(|n| self.doc.tag(*n) == "base");
        let href = bases.filter_map(|n| self.doc.attr(n, "href")).next();
        href.and_then(|href| self.url.join(href).ok()).unwrap_or_else(|| self.url.clone())
    }

    /// The link that a node is part of.
    pub fn link_at(&self, node: NodeId) -> Option<&str> {
        self.doc.ancestors(node).filter(|n| self.doc.tag(*n) == "a").find_map(|n| self.doc.attr(n, "href"))
    }

    /// Where the URL's fragment points to, if anywhere.
    pub fn fragment_position(&self) -> Option<f32> {
        let fragment = percent_decode(self.url.fragment.as_deref()?);
        let anchor = self.layout.as_ref()?.anchor(&self.doc, &fragment);
        anchor.or((fragment.is_empty() || fragment == "top").then_some(0.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_types() {
        let page = |content_type: &str, body: &str| {
            let headers = vec![("content-type".into(), content_type.into())];
            let response = Response { status: 200, headers, body: body.into() };
            Page::from_response(Url::parse("http://a/b/c").unwrap(), response)
        };
        let html = page("text/html", "<title> A  b</title><base href=/x/><a href=y>z</a>");
        assert_eq!(html.title, "A b");
        assert_eq!(html.resolve("y").unwrap().to_string(), "http://a/x/y");
        let text = page("text/plain; charset=utf-8", "<b>\n");
        assert_eq!(text.doc.text_content(ROOT), "<b>");
        assert!(page("image/png", "x").title.contains("cannot be shown"));
    }
}
