//! Turns `<svg>` elements of a page back into SVG files, so that they can be
//! drawn like any other image.

use crate::canvas::{Color, opacity};
use crate::dom::{Document, NodeId, ROOT};
use crate::html::escape;
use crate::style::{Display, Paint, Styles};
use std::collections::HashMap;
use std::fmt::Write;

/// Names that are not all lowercase, which HTML does not keep.
const NAMES: &[&str] = &[
    "attributeName",
    "baseFrequency",
    "clipPath",
    "clipPathUnits",
    "diffuseConstant",
    "edgeMode",
    "feBlend",
    "feColorMatrix",
    "feComponentTransfer",
    "feComposite",
    "feConvolveMatrix",
    "feDiffuseLighting",
    "feDisplacementMap",
    "feDistantLight",
    "feDropShadow",
    "feFlood",
    "feFuncA",
    "feFuncB",
    "feFuncG",
    "feFuncR",
    "feGaussianBlur",
    "feImage",
    "feMerge",
    "feMergeNode",
    "feMorphology",
    "feOffset",
    "fePointLight",
    "feSpecularLighting",
    "feSpotLight",
    "feTile",
    "feTurbulence",
    "filterUnits",
    "gradientTransform",
    "gradientUnits",
    "kernelMatrix",
    "lengthAdjust",
    "limitingConeAngle",
    "linearGradient",
    "markerHeight",
    "markerUnits",
    "markerWidth",
    "maskContentUnits",
    "maskUnits",
    "numOctaves",
    "pathLength",
    "patternContentUnits",
    "patternTransform",
    "patternUnits",
    "pointsAtX",
    "pointsAtY",
    "pointsAtZ",
    "preserveAlpha",
    "preserveAspectRatio",
    "primitiveUnits",
    "radialGradient",
    "refX",
    "refY",
    "specularConstant",
    "specularExponent",
    "spreadMethod",
    "startOffset",
    "stdDeviation",
    "stitchTiles",
    "surfaceScale",
    "tableValues",
    "targetX",
    "targetY",
    "textLength",
    "textPath",
    "viewBox",
    "xChannelSelector",
    "yChannelSelector",
];
/// Shapes can refer to others that refer to others, even in circles.
const MAX_REFERENCED: usize = 50;
const MAX_LENGTH: usize = 4 << 20;

/// All elements with an id that are part of an SVG image.
pub fn find_shapes(doc: &Document) -> HashMap<String, NodeId> {
    let mut shapes = HashMap::new();
    for svg in doc.descendants(ROOT).filter(|n| doc.tag(*n) == "svg") {
        for node in doc.descendants(svg) {
            if let Some(id) = doc.attr(node, "id") {
                shapes.entry(id.to_string()).or_insert(node);
            }
        }
    }
    shapes
}

/// Width divided by height, from the `viewBox` attribute.
pub fn view_box_ratio(doc: &Document, id: NodeId) -> Option<f32> {
    let numbers = doc.attr(id, "viewbox")?.split([' ', ',', '\n', '\t']).filter(|n| !n.is_empty());
    let mut size = numbers.skip(2).map(|n| n.parse::<f32>().ok().filter(|n| *n > 0.0));
    Some(size.next()?? / size.next()??)
}

pub fn serialize(
    doc: &Document,
    styles: &Styles,
    shapes: &HashMap<String, NodeId>,
    root: NodeId,
    (width, height): (f32, f32),
) -> String {
    let mut writer = Writer { doc, styles, out: String::new(), references: Vec::new() };
    let style = styles.get(root);
    let _ = write!(
        writer.out,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" \
         width=\"{width}\" height=\"{height}\""
    );
    writer.color("color", style.color);
    writer.attributes(root, true);
    writer.out.push('>');
    writer.children(root);

    // Icons are often defined once and then used everywhere.
    let mut written: Vec<NodeId> = Vec::new();
    while let Some(reference) = writer.references.pop() {
        let Some(node) = shapes.get(&reference).copied() else { continue };
        let is_there = doc.ancestors(node).any(|n| n == root || written.contains(&n));
        if !is_there && written.len() < MAX_REFERENCED {
            written.push(node);
            writer.out.push_str("<defs>");
            writer.element(node, None);
            writer.out.push_str("</defs>");
        }
    }
    writer.out.push_str("</svg>");
    writer.out
}

struct Writer<'a> {
    doc: &'a Document,
    styles: &'a Styles,
    out: String,
    /// The ids of shapes that are used somewhere.
    references: Vec<String>,
}

impl Writer<'_> {
    fn element(&mut self, id: NodeId, parent: Option<NodeId>) {
        let doc = self.doc;
        if let Some(span) = doc.text_span(id) {
            self.out.push_str(&escape(doc.str(span)));
            return;
        }
        // Everything inside a hidden image counts as hidden, but can be used.
        let is_hidden = |node| self.styles.get(node).display == Display::None;
        let hides_itself = is_hidden(id) && parent.is_some_and(|p| !is_hidden(p));
        let tag = doc.tag(id);
        if hides_itself || matches!(tag, "title" | "desc" | "metadata" | "foreignobject") || self.out.len() > MAX_LENGTH
        {
            return;
        }
        let name = original_name(tag);
        let _ = write!(self.out, "<{name}");
        self.attributes(id, false);
        self.out.push('>');
        self.children(id);
        let _ = write!(self.out, "</{name}>");
    }

    fn children(&mut self, id: NodeId) {
        let doc = self.doc;
        doc.children(id).for_each(|child| self.element(child, Some(id)));
    }

    fn attributes(&mut self, id: NodeId, is_root: bool) {
        let doc = self.doc;
        // Style sheets are stronger than attributes, but only if they say
        // something about this very element.
        let style = self.styles.get(id);
        let parent = doc.parent(id).map(|p| self.styles.get(p));
        let fill = style.fill.filter(|f| is_root || parent.is_none_or(|p| p.fill != Some(*f)));
        let stroke = style.stroke.filter(|s| is_root || parent.is_none_or(|p| p.stroke != Some(*s)));
        for (name, paint) in [("fill", fill), ("stroke", stroke)] {
            match paint {
                Some(Paint::Color(color)) => self.color(name, color),
                Some(Paint::None) => _ = write!(self.out, " {name}=\"none\""),
                None => {}
            }
        }
        for name in doc.attr_names(id) {
            let is_written = match name {
                "fill" => fill.is_some(),
                "stroke" => stroke.is_some(),
                "width" | "height" | "color" | "x" | "y" => is_root,
                _ => name == "class" || name.starts_with("xmlns") || name.starts_with("on"),
            };
            let is_plain = name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
            if is_written || !(is_plain || name == "xlink:href") {
                continue;
            }
            let value = doc.attr(id, name).unwrap_or_default();
            let _ = write!(self.out, " {}=\"{}\"", original_name(name), escape(value));
            if name.ends_with("href") {
                self.references.extend(value.trim().strip_prefix('#').map(str::to_string));
            } else if let Some((id, _)) = value.split_once("url(#").and_then(|(_, rest)| rest.split_once(')')) {
                self.references.push(id.to_string());
            }
        }
    }

    fn color(&mut self, name: &str, color: Color) {
        let _ = write!(self.out, " {name}=\"#{:06x}\"", color & 0xff_ffff);
        if name != "color" && opacity(color) < 255 {
            let _ = write!(self.out, " {name}-opacity=\"{}\"", opacity(color) as f32 / 255.0);
        }
    }
}

fn original_name(name: &str) -> &str {
    NAMES.iter().find(|n| n.eq_ignore_ascii_case(name)).copied().unwrap_or(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::css::Stylesheet;
    use crate::html::parse;
    use crate::style::{Sheet, Window, compute};

    fn svg(html: &str, css: &str) -> String {
        let mut doc = parse(html);
        let sheet = Sheet { rules: Stylesheet::parse(css).into(), media: Vec::new() };
        let styles = compute(&mut doc, &[sheet], Window { width: 100.0, height: 100.0, scale: 1.0 });
        let svg = serialize(&doc, &styles, &find_shapes(&doc), doc.find("svg").unwrap(), (4.0, 2.0));
        svg.split_once("height=\"2\"").unwrap().1.to_string()
    }

    #[test]
    fn restores_names_and_escapes() {
        let html = "<svg width=9 viewBox='0 0 2 1' onclick=x><title>t</title><linearGradient id=a></linearGradient><path d='M0 0' class=c fill=red data-x='&quot;&lt;'/>&lt;</svg>";
        let expected = " color=\"#000000\" viewBox=\"0 0 2 1\"><linearGradient id=\"a\"></linearGradient><path d=\"M0 0\" fill=\"red\" data-x=\"&quot;&lt;\"></path>&lt;</svg>";
        assert_eq!(svg(html, ""), expected);
    }

    #[test]
    fn style_sheets_beat_attributes() {
        let html = "<svg fill=red><g><path fill=blue /><path id=x fill=blue /><b hidden></b></g></svg>";
        let css = "svg{color:#123456;fill:currentColor} #x{fill:none;stroke:#0000ff80}";
        let expected = " color=\"#123456\" fill=\"#123456\"><g><path fill=\"blue\"></path>\
            <path fill=\"none\" stroke=\"#0000ff\" stroke-opacity=\"0.5019608\" id=\"x\"></path></g></svg>";
        assert_eq!(svg(html, css), expected);
    }

    #[test]
    fn brings_along_what_is_used() {
        let html = "<svg><use xlink:href='#a'/></svg>
            <svg style=display:none><symbol id=a><use href=#b /></symbol><g id=b><use href=#a /></g><g id=c /></svg>";
        let svg = svg(html, "");
        assert!(svg.contains("<defs><symbol id=\"a\">") && svg.contains("<defs><g id=\"b\">"), "{svg}");
        assert!(!svg.contains("id=\"c\"") && svg.matches("<defs>").count() == 2, "{svg}");
    }

    #[test]
    fn ratios() {
        let ratio = |html: &str| view_box_ratio(&parse(html), parse(html).find("svg").unwrap());
        assert_eq!(ratio("<svg viewBox='0 0, 30,10'>"), Some(3.0));
        assert_eq!(ratio("<svg viewBox='0 0 30 0'>"), None);
        assert_eq!(ratio("<svg>"), None);
    }
}
