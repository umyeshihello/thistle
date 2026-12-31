//! Choosing between the versions of an image that a page offers (WHATWG HTML
//! section 4.8.4).

use crate::css::MediaList;
use crate::dom::{Document, NodeId};
use crate::style::{Window, length};

const SUPPORTED: [&str; 7] =
    ["image/gif", "image/avif", "image/webp", "image/png", "image/apng", "image/jpeg", "image/svg+xml"];

/// The address of the best version for an `<img>` element.
pub fn choose(doc: &Document, id: NodeId, window: Window) -> Option<String> {
    let attr = |node, name| doc.attr(node, name).map(str::trim).filter(|v| !v.is_empty());
    if let Some(picture) = doc.parent(id).filter(|p| doc.tag(*p) == "picture") {
        let sources = doc.children(picture).take_while(|n| *n != id).filter(|n| doc.tag(*n) == "source");
        for source in sources {
            let is_supported = attr(source, "type").is_none_or(|t| SUPPORTED.iter().any(|s| s.eq_ignore_ascii_case(t)));
            let matches = attr(source, "media").is_none_or(|m| MediaList::parse(m).matches(window.viewport()));
            if is_supported
                && matches
                && let Some(srcset) = attr(source, "srcset")
                && let Some(url) = from_set(srcset, attr(source, "sizes"), window)
            {
                return Some(url.to_string());
            }
        }
    }
    let from_set = attr(id, "srcset").and_then(|srcset| from_set(srcset, attr(id, "sizes"), window));
    from_set.or(attr(id, "src")).map(str::to_string)
}

/// The smallest image that is not blurry, or else the largest.
fn from_set<'a>(srcset: &'a str, sizes: Option<&str>, window: Window) -> Option<&'a str> {
    let mut width = None;
    let mut best: Option<(&str, f32)> = None;
    for (url, descriptor) in candidates(srcset) {
        let number = |unit| descriptor.strip_suffix(unit).and_then(|n: &str| n.parse::<f32>().ok());
        let density = if let Some(pixels) = number('w') {
            // How many pixels there are for each that is shown.
            pixels / width.get_or_insert_with(|| shown_width(sizes, window)).max(1.0) * window.scale
        } else {
            number('x').unwrap_or(1.0)
        };
        // Widths are often off by a pixel or so.
        let is_enough = |density: f32| density >= window.scale * 0.95;
        let is_better = best.is_none_or(|(_, best)| match (is_enough(density), is_enough(best)) {
            (true, true) => density < best,
            (false, false) => density > best,
            (enough, _) => enough,
        });
        if is_better {
            best = Some((url, density));
        }
    }
    best.map(|(url, _)| url)
}

/// Splits a `srcset` into addresses, which can contain commas, and what comes
/// after each.
fn candidates(srcset: &str) -> impl Iterator<Item = (&str, &str)> {
    let mut rest = srcset;
    std::iter::from_fn(move || {
        rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == ',');
        let end = rest.find(|c: char| c.is_ascii_whitespace()).unwrap_or(rest.len());
        let (url, after) = rest.split_at(end);
        if url.is_empty() {
            return None;
        }
        if url.ends_with(',') {
            rest = after;
            return Some((url.trim_end_matches(','), ""));
        }
        let (descriptor, after) = after.split_once(',').unwrap_or((after, ""));
        rest = after;
        Some((url, descriptor.trim()))
    })
}

/// How wide the image is going to be in device pixels, according to `sizes`.
fn shown_width(sizes: Option<&str>, window: Window) -> f32 {
    let sizes = sizes.unwrap_or_default();
    let mut nesting = 0;
    let parts = sizes.split(|c| {
        nesting += match c {
            '(' => 1,
            ')' => -1,
            _ => 0,
        };
        c == ',' && nesting == 0
    });
    for part in parts.map(str::trim) {
        // The length is last and can contain spaces, but only in brackets.
        let mut nesting = 0;
        let start = part.rfind(|c: char| {
            nesting += match c {
                ')' => 1,
                '(' => -1,
                _ => 0,
            };
            c.is_ascii_whitespace() && nesting == 0
        });
        let (media, size) = part.split_at(start.unwrap_or(0));
        if (media.is_empty() || MediaList::parse(media).matches(window.viewport()))
            && let Some(width) = length(size, window)
        {
            return width;
        }
    }
    window.width
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::html::parse;

    fn chosen(html: &str, scale: f32) -> Option<String> {
        let doc = parse(html);
        choose(&doc, doc.find("img").unwrap(), Window { width: 1000.0 * scale, height: 500.0 * scale, scale })
    }

    #[test]
    fn densities() {
        let html = "<img src=a srcset='b 1.5x, c 2x,d 3x'>";
        assert_eq!(chosen(html, 1.0).unwrap(), "b");
        assert_eq!(chosen(html, 2.0).unwrap(), "c");
        assert_eq!(chosen(html, 4.0).unwrap(), "d");
        assert_eq!(chosen("<img srcset='x,y.png, z 2x'>", 1.0).unwrap(), "x,y.png");
        assert_eq!(chosen("<img src=' a ' srcset=''>", 1.0).unwrap(), "a");
        assert_eq!(chosen("<img src=''>", 1.0), None);
    }

    #[test]
    fn widths() {
        let set = "srcset='s 300w, m 600w, l 1200w'";
        assert_eq!(chosen(&format!("<img {set}>"), 1.0).unwrap(), "l");
        let sizes = "sizes='(max-width: 500px) 100vw, (min-width: 900px) calc(50vw - (2 * 10px)), 10px'";
        assert_eq!(chosen(&format!("<img {set} {sizes}>"), 1.0).unwrap(), "m");
        assert_eq!(chosen(&format!("<img {set} {sizes}>"), 2.0).unwrap(), "l");
        assert_eq!(chosen(&format!("<img {set} sizes=300px>"), 1.0).unwrap(), "s");
    }

    #[test]
    fn pictures() {
        let html = "<picture><source srcset=a type=image/jxl><source srcset=b media='(max-width: 500px)'>
            <source srcset='c, c2 2x' type=image/avif><img src=d></picture>";
        assert_eq!(chosen(html, 1.0).unwrap(), "c");
        assert_eq!(chosen("<picture><source srcset=a type=image/jxl><img src=d></picture>", 1.0).unwrap(), "d");
    }
}
