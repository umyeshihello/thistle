//! A loaded page: its document plus what is needed to show it again.

use crate::dom::{Document, NodeId, ROOT};
use crate::font::Fonts;
use crate::html::{decode_bytes, escape, parse, parse_xhtml};
use crate::image::Image;
use crate::images::Images;
use crate::layout::Layout;
use crate::net::Response;
use crate::style::{Sheet, Styles, Window, compute};
use crate::url::{Url, percent_decode};

pub struct Page {
    pub url: Url,
    pub title: String,
    pub doc: Document,
    /// The `<base>` of the document. Links are resolved whenever the mouse
    /// moves, which is too often to look for it each time.
    base: Option<NodeId>,
    pub sheets: Vec<Sheet>,
    pub images: Images,
    /// These two are created on demand and dropped while the page is not shown.
    styles: Option<Styles>,
    layout: Option<Layout>,
    pub scroll: f32,
}

impl Page {
    /// The style sheets still have to be loaded.
    pub fn from_html(url: Url, html: &str) -> Page {
        Page::from_document(url, parse(html))
    }

    fn from_document(url: Url, mut doc: Document) -> Page {
        doc.target = target(&doc, &url);
        let title = doc.find("title").map(|t| doc.text_content(t)).unwrap_or_default();
        let base = doc.descendants(ROOT).find(|n| doc.tag(*n) == "base" && doc.attr(*n, "href").is_some());
        let images = Images::new(resolve_base(&doc, base, &url));
        Page { url, title, doc, base, sheets: Vec::new(), images, styles: None, layout: None, scroll: 0.0 }
    }

    pub fn message(url: Url, heading: &str, detail: &str) -> Page {
        let (shown_url, detail) = (escape(&url.to_string()), escape(detail));
        let html =
            format!("<title>{heading}</title><h1>{heading}</h1><p>{detail}<p><a href=\"{shown_url}\">Try again</a>");
        Page::from_html(url, &html)
    }

    pub fn from_response(url: Url, response: Response) -> Page {
        let content_type = response.header("content-type").unwrap_or("text/html").to_string();
        let mime = content_type.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
        if response.body.is_empty() && response.status != 200 {
            return Page::message(url, "The server sent an empty page", &format!("HTTP status {}", response.status));
        }
        match mime.as_str() {
            "text/html" => Page::from_html(url, &decode_bytes(response.body, &content_type)),
            "application/xhtml+xml" => {
                Page::from_document(url, parse_xhtml(&decode_bytes(response.body, &content_type)))
            }
            _ if mime.starts_with("image/") => match Image::new(response.body.into()) {
                Some(image) => Page::from_image(url, image),
                None => Page::message(url, "This type of image cannot be shown", &mime),
            },
            _ if mime.starts_with("text/") || mime.ends_with("json") || mime.ends_with("xml") => {
                let text = decode_bytes(response.body, &content_type);
                Page::from_html(url, &format!("<pre>\n{}</pre>", escape(&text)))
            }
            _ => Page::message(url, "This type of file cannot be shown", &mime),
        }
    }

    fn from_image(url: Url, image: Image) -> Page {
        let name = url.path.rsplit('/').next().unwrap_or_default();
        let (name, address) = (escape(&percent_decode(name)), escape(&url.to_string()));
        let title = format!("{name} ({} × {})", image.width.round(), image.height.round());
        let html =
            format!("<title>{title}</title><body style='margin:0'><img src=\"{address}\" style='max-width:100%'>");
        let mut page = Page::from_html(url.clone(), &html);
        page.images.add_loaded(url, image);
        page
    }

    /// Lays the page out unless that has been done already.
    pub fn layout(&mut self, fonts: &mut Fonts, window: Window) -> &Layout {
        let styles = self.styles.get_or_insert_with(|| {
            let styles = compute(&mut self.doc, &self.sheets, window);
            fonts.use_set(&styles.fonts);
            styles
        });
        self.layout.get_or_insert_with(|| Layout::new(&self.doc, styles, fonts, &mut self.images, window))
    }

    /// Whether an element goes from right to left.
    pub fn is_rtl(&self, node: NodeId) -> bool {
        self.styles.as_ref().is_some_and(|styles| styles.get(node).rtl)
    }

    pub fn current_layout(&self) -> Option<&Layout> {
        self.layout.as_ref()
    }

    /// For when images have changed, which the styles do not depend on.
    pub fn drop_layout(&mut self) {
        self.layout = None;
    }

    /// For when anything else has changed.
    pub fn drop_styles(&mut self) {
        (self.styles, self.layout) = (None, None);
        self.doc.remove_generated();
    }

    /// Frees what is only needed while the page is shown.
    pub fn sleep(&mut self) {
        self.drop_styles();
        self.images.sleep();
    }

    /// Resolves a link, taking `<base>` into account.
    pub fn resolve(&self, href: &str) -> Result<Url, String> {
        self.base().join(href)
    }

    pub fn base(&self) -> Url {
        resolve_base(&self.doc, self.base, &self.url)
    }

    /// The link that a node is part of.
    pub fn link_at(&self, node: NodeId) -> Option<&str> {
        self.doc.ancestors(node).filter(|n| self.doc.tag(*n) == "a").find_map(|n| self.doc.attr(n, "href"))
    }

    /// Changes to a URL that differs only in the fragment, and returns the old
    /// one. The page needs a new layout if it has no current one afterwards.
    pub fn jump(&mut self, url: Url) -> Url {
        let target = target(&self.doc, &url);
        if std::mem::replace(&mut self.doc.target, target) != target
            && self.sheets.iter().flat_map(|sheet| &sheet.rules.rules).any(|rule| rule.selector.uses_target())
        {
            self.drop_styles();
        }
        std::mem::replace(&mut self.url, url)
    }

    /// Where the URL's fragment points to, if anywhere.
    pub fn fragment_position(&self) -> Option<f32> {
        let fragment = self.url.fragment.as_deref()?;
        match self.doc.target {
            Some(target) => self.layout.as_ref()?.anchor(target),
            None => (fragment.is_empty() || fragment.eq_ignore_ascii_case("top")).then_some(0.0),
        }
    }
}

/// The element that the fragment of a URL refers to (WHATWG HTML section
/// 7.4.6.4).
fn target(doc: &Document, url: &Url) -> Option<NodeId> {
    let fragment = url.fragment.as_deref().filter(|f| !f.is_empty())?;
    let decoded = percent_decode(fragment);
    let find = |name: &str| {
        let with_id = doc.descendants(ROOT).find(|n| doc.attr(*n, "id") == Some(name));
        with_id.or_else(|| doc.descendants(ROOT).find(|n| doc.tag(*n) == "a" && doc.attr(*n, "name") == Some(name)))
    };
    find(fragment).or_else(|| find(&decoded))
}

/// What addresses in a document are relative to.
fn resolve_base(doc: &Document, base: Option<NodeId>, url: &Url) -> Url {
    let href = base.and_then(|n| doc.attr(n, "href"));
    href.and_then(|href| url.join(href).ok()).unwrap_or_else(|| url.clone())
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
        assert!(page("font/ttf", "x").title.contains("cannot be shown"));
        let image = page("image/svg+xml", "<svg width='30' height='20'/>");
        assert_eq!(image.title, "c (30 × 20)");
        assert!(!image.images.is_new(0));
    }
}
