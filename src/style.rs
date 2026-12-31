//! How each element looks. For now this is only the user agent style sheet
//! (WHATWG HTML section 15), written as code; author CSS would be applied on
//! top of it in `compute`.

use crate::canvas::Color;
use crate::dom::{Document, NodeId};
use crate::font::Face;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Display {
    None,
    Inline,
    Block,
    ListItem,
    Table,
}

/// The properties that children inherit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    /// Font size in pixels.
    pub size: f32,
    pub color: Color,
    pub align: Align,
    pub bold: bool,
    pub italic: bool,
    pub mono: bool,
    pub underline: bool,
    pub strike: bool,
    /// Whether whitespace is preserved.
    pub pre: bool,
    /// How far text is raised above the baseline, in pixels.
    pub raise: f32,
}

/// The properties that apply to one element only. Lengths are in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoxStyle {
    pub display: Display,
    /// Space above and below.
    pub margin: f32,
    /// Space on the left, and on the right.
    pub indent: (f32, f32),
}

const LINK_COLOR: Color = 0x0645ad;

impl Style {
    pub fn root(font_size: f32) -> Style {
        Style {
            size: font_size,
            color: 0x202122,
            align: Align::Left,
            bold: false,
            italic: false,
            mono: false,
            underline: false,
            strike: false,
            pre: false,
            raise: 0.0,
        }
    }

    pub fn face(&self) -> Face {
        match self {
            Style { mono: true, .. } => Face::Mono,
            Style { bold: true, .. } => Face::Bold,
            Style { italic: true, .. } => Face::Italic,
            _ => Face::Regular,
        }
    }
}

/// Computes an element's style from its parent's.
pub fn compute(doc: &Document, id: NodeId, parent: &Style) -> (Style, BoxStyle) {
    use Display::*;
    let mut s = *parent;
    let em = parent.size;
    let mut display = Block;
    let mut margin = 0.0;
    let mut indent = (0.0, 0.0);
    match doc.tag(id) {
        "head" | "title" | "meta" | "link" | "base" | "template" | "datalist" | "iframe" | "svg" | "math" | "audio"
        | "video" | "canvas" | "object" | "col" | "colgroup" | "area" | "param" | "rp" | "source" | "track"
        | "noembed" | "noframes" | "dialog" => display = None,

        "html" | "body" | "address" | "article" | "aside" | "div" | "footer" | "form" | "header" | "hgroup"
        | "main" | "nav" | "section" | "search" | "legend" | "details" | "summary" | "figcaption" | "optgroup"
        | "tbody" | "thead" | "tfoot" | "tr" | "td" => {}
        "p" | "dl" => margin = em,
        "blockquote" | "figure" => (margin, indent) = (em, (2.5 * em, 2.5 * em)),
        "fieldset" => indent = (0.5 * em, 0.5 * em),
        "ul" | "ol" | "menu" | "dir" => {
            // Lists inside lists have no margins.
            let nested = doc.ancestors(id).skip(1).any(|a| matches!(doc.tag(a), "ul" | "ol" | "menu" | "dir"));
            margin = if nested { 0.0 } else { em };
            indent.0 = 2.5 * em;
        }
        "li" => display = ListItem,
        "dd" => indent.0 = 2.5 * em,
        "center" | "caption" => s.align = Align::Center,
        "h1" => heading(&mut s, &mut margin, 2.0, 0.67),
        "h2" => heading(&mut s, &mut margin, 1.5, 0.83),
        "h3" => heading(&mut s, &mut margin, 1.17, 1.0),
        "h4" => heading(&mut s, &mut margin, 1.0, 1.33),
        "h5" => heading(&mut s, &mut margin, 0.83, 1.67),
        "h6" => heading(&mut s, &mut margin, 0.75, 2.0),
        "pre" | "listing" | "xmp" | "plaintext" => {
            (s.pre, s.mono, s.size) = (true, true, em * 0.85);
            margin = em;
        }
        "hr" => margin = 0.5 * em,
        "table" => {
            // Alignment does not carry over into tables.
            (display, s.align) = (Table, Align::Left);
        }
        "th" => (s.bold, s.align) = (true, Align::Center),

        tag => {
            display = Inline;
            match tag {
                "a" if doc.attr(id, "href").is_some() => (s.color, s.underline) = (LINK_COLOR, true),
                "b" | "strong" => s.bold = true,
                "i" | "em" | "cite" | "dfn" | "var" => s.italic = true,
                "u" | "ins" => s.underline = true,
                "s" | "strike" | "del" => s.strike = true,
                "code" | "kbd" | "samp" | "tt" => (s.mono, s.size) = (true, em * 0.85),
                "small" => s.size = em * 0.83,
                "big" => s.size = em * 1.2,
                "sup" => (s.size, s.raise) = (em * 0.75, s.raise + em * 0.35),
                "sub" => (s.size, s.raise) = (em * 0.75, s.raise - em * 0.15),
                _ => {}
            }
        }
    }
    if doc.attr(id, "hidden").is_some() {
        display = None;
    }
    if display != Inline {
        match doc.attr(id, "align").map(str::to_ascii_lowercase).as_deref() {
            Some("center" | "middle") if display != Table => s.align = Align::Center,
            Some("right") if display != Table => s.align = Align::Right,
            Some("left") => s.align = Align::Left,
            _ => {}
        }
    }
    (s, BoxStyle { display, margin, indent })
}

fn heading(style: &mut Style, margin: &mut f32, size: f32, margin_ems: f32) {
    style.size *= size;
    style.bold = true;
    *margin = style.size * margin_ems;
}
