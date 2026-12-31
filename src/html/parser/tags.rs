//! Groups of tags that the parsing rules refer to.

pub fn is_void(tag: &str) -> bool {
    matches!(
        tag,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "frame"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

/// Elements whose start tag ends an open `<p>`.
pub fn closes_p(tag: &str) -> bool {
    matches!(
        tag,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "center"
            | "details"
            | "dialog"
            | "dir"
            | "div"
            | "dl"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hgroup"
            | "hr"
            | "main"
            | "menu"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "search"
            | "section"
            | "summary"
            | "table"
            | "ul"
            | "li"
            | "dd"
            | "dt"
            | "plaintext"
            | "listing"
            | "xmp"
    )
}

/// Elements that end tags of enclosing elements do not see past.
pub fn is_scope(tag: &str) -> bool {
    matches!(tag, "html" | "table" | "td" | "th" | "caption" | "template" | "object" | "marquee" | "applet")
}

/// Elements in which formatting from outside does not get reopened.
pub fn has_own_formatting(tag: &str) -> bool {
    is_scope(tag) && !matches!(tag, "html" | "table")
}

pub fn is_heading(tag: &str) -> bool {
    matches!(tag, "h1" | "h2" | "h3" | "h4" | "h5" | "h6")
}

/// Elements that hold only other table parts.
pub fn is_table_context(tag: &str) -> bool {
    matches!(tag, "table" | "tbody" | "thead" | "tfoot" | "tr" | "colgroup")
}

pub fn is_table_part(tag: &str) -> bool {
    is_table_context(tag) && tag != "table" || matches!(tag, "td" | "th" | "caption" | "col")
}

/// Mostly block-level elements, which inline end tags do not close.
pub fn is_special(tag: &str) -> bool {
    closes_p(tag) && tag != "dialog" && tag != "search"
        || is_scope(tag)
        || is_table_part(tag)
        || is_void(tag)
        || matches!(tag, "body" | "head" | "button" | "select" | "textarea" | "iframe" | "noscript" | "title")
}

/// Elements that are reopened after a block element closes them.
pub fn is_formatting(tag: &str) -> bool {
    matches!(
        tag,
        "a" | "b" | "big" | "code" | "em" | "font" | "i" | "nobr" | "s" | "small" | "strike" | "strong" | "tt" | "u"
    )
}

/// Inline content, in front of which formatting is reopened.
pub fn reopens_formatting(tag: &str) -> bool {
    let is_block = closes_p(tag) || is_table_part(tag);
    !is_block
        && !matches!(
            tag,
            "base"
                | "link"
                | "meta"
                | "title"
                | "template"
                | "param"
                | "source"
                | "track"
                | "textarea"
                | "iframe"
                | "noembed"
                | "noframes"
                | "noscript"
                | "rb"
                | "rp"
                | "rt"
                | "rtc"
                | "frame"
        )
        || tag == "xmp"
}

/// Elements whose end tag may always be left out.
pub fn closes_implicitly(tag: &str) -> bool {
    matches!(tag, "dd" | "dt" | "li" | "optgroup" | "option" | "p" | "rb" | "rp" | "rt" | "rtc")
}
