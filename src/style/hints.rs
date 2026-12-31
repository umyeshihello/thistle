//! Attributes from before CSS, such as `width` and `bgcolor`, turned into
//! declarations (WHATWG HTML section 15).

use crate::bidi::first_direction;
use crate::css::{Declaration, parse_declarations};
use crate::dom::{Document, NodeId};

pub fn declarations(doc: &Document, id: NodeId) -> Vec<Declaration> {
    let tag = doc.tag(id);
    let dir = doc.attr(id, "dir");
    if dir.is_some_and(|d| d.trim().eq_ignore_ascii_case("auto")) || tag == "bdi" && dir.is_none() {
        let texts = doc.descendants(id).filter_map(|n| doc.text_span(n)).map(|span| doc.str(span));
        let direction = if first_direction(texts) == Some(true) { "rtl" } else { "ltr" };
        return parse_declarations(&format!("direction:{direction}"));
    }
    if !matches!(
        tag,
        "table" | "tr" | "td" | "th" | "tbody" | "thead" | "tfoot" | "body" | "font" | "hr" | "img" | "svg"
    ) {
        return Vec::new();
    }
    let mut css = String::new();
    let mut add = |property: &str, value: &str| {
        // Nothing in an attribute may start another declaration.
        if !value.is_empty() && !value.contains([';', '{', '}']) {
            css += &format!("{property}:{value};");
        }
    };
    let attr = |name| doc.attr(id, name).map(str::trim);
    if tag != "font" {
        add("background-color", attr("bgcolor").unwrap_or_default());
    }
    if matches!(tag, "table" | "td" | "th" | "hr" | "img" | "svg") {
        add("width", &dimension(attr("width")));
    }
    match tag {
        "table" => add("border-spacing", &dimension(attr("cellspacing"))),
        "td" | "th" => {
            let table = doc.ancestors(id).find(|n| doc.tag(*n) == "table");
            add("padding", &dimension(table.and_then(|t| doc.attr(t, "cellpadding"))));
        }
        "img" | "svg" => {
            add("height", &dimension(attr("height")));
            let border = dimension(attr("border"));
            if tag == "img" && !border.is_empty() {
                add("border", &format!("{border} solid"));
            }
            if let Some(side) =
                attr("align").filter(|a| a.eq_ignore_ascii_case("left") || a.eq_ignore_ascii_case("right"))
            {
                add("float", side);
            }
        }
        "body" => add("color", attr("text").unwrap_or_default()),
        "font" => {
            add("color", attr("color").unwrap_or_default());
            add("font-size", font_size(attr("size").unwrap_or_default()));
        }
        _ => {}
    }
    if css.is_empty() { Vec::new() } else { parse_declarations(&css) }
}

/// Parses "5", "5px" and "5%".
fn dimension(value: Option<&str>) -> String {
    let value = value.unwrap_or_default().trim();
    let end = value.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(value.len());
    let (number, unit) = value.split_at(end);
    match (number.is_empty(), unit.starts_with('%')) {
        (true, _) => String::new(),
        (_, true) => format!("{number}%"),
        (_, false) => format!("{number}px"),
    }
}

fn font_size(size: &str) -> &'static str {
    match size {
        "1" => "10px",
        "2" | "-1" => "13px",
        "3" => "16px",
        "4" | "+1" => "18px",
        "5" | "+2" => "24px",
        "6" | "+3" => "32px",
        "7" | "+4" => "48px",
        _ => "",
    }
}
