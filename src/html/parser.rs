//! Builds the document tree (WHATWG HTML section 13.2.6, simplified).
//!
//! Left out: the adoption agency algorithm, reconstruction of formatting
//! elements, and quirks mode. Unclosed and misnested tags still end up in a
//! sensible place.

use super::tokenizer::{Token, Tokenizer, decode_attr, decode_text, strip_newline};
use crate::dom::{Document, NodeId, ROOT};

/// Deeper elements are added as siblings, so that code walking the tree can
/// recurse. Browsers do the same, with a limit of 512.
const MAX_DEPTH: usize = 200;

fn is_void(tag: &str) -> bool {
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
            | "source"
            | "track"
            | "wbr"
    )
}

/// Elements whose start tag ends an open `<p>`.
fn closes_p(tag: &str) -> bool {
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
fn is_scope(tag: &str) -> bool {
    matches!(tag, "html" | "table" | "td" | "th" | "caption" | "template" | "object" | "marquee" | "applet")
}

fn is_heading(tag: &str) -> bool {
    matches!(tag, "h1" | "h2" | "h3" | "h4" | "h5" | "h6")
}

/// Elements that hold only other table parts.
fn is_table_context(tag: &str) -> bool {
    matches!(tag, "table" | "tbody" | "thead" | "tfoot" | "tr" | "colgroup")
}

fn is_table_part(tag: &str) -> bool {
    is_table_context(tag) && tag != "table" || matches!(tag, "td" | "th" | "caption" | "col")
}

/// Block-level elements, which inline end tags do not close.
fn is_special(tag: &str) -> bool {
    closes_p(tag) || is_scope(tag) || is_table_part(tag) || matches!(tag, "body" | "button" | "select" | "textarea")
}

struct Parser {
    doc: Document,
    /// The open elements, outermost first.
    stack: Vec<NodeId>,
    head: NodeId,
    body: NodeId,
    in_head: bool,
}

pub fn parse(html: &str) -> Document {
    let mut parser = Parser { doc: Document::default(), stack: Vec::new(), head: 0, body: 0, in_head: true };
    let mut element = |parent, tag| {
        let (name, _) = parser.doc.intern(tag);
        let id = parser.doc.new_element(name, &[], decode_attr);
        parser.doc.append(parent, id);
        id
    };
    let root = element(ROOT, "html");
    let head = element(root, "head");
    let body = element(root, "body");
    (parser.head, parser.body) = (head, body);
    parser.stack = vec![root, head];

    let mut tokens = Tokenizer::new(html);
    while let Some(token) = tokens.next() {
        match token {
            Token::Text(text) => parser.text(text),
            Token::End(name) => parser.end_tag(name),
            Token::Start { name, self_closing } => parser.start_tag(name, self_closing, &mut tokens),
        }
    }
    parser.doc.shrink();
    parser.doc
}

impl Parser {
    fn current(&self) -> NodeId {
        self.stack[self.stack.len() - 1]
    }

    fn is_open(&self, tag: &str) -> bool {
        self.stack.iter().any(|n| self.doc.tag(*n) == tag)
    }

    fn enter_body(&mut self) {
        self.in_head = false;
        self.stack.truncate(1);
        self.stack.push(self.body);
    }

    /// Closes the innermost open element matching `target`, unless there is a
    /// `barrier` in between.
    fn close(&mut self, target: impl Fn(&str) -> bool, barrier: impl Fn(&str) -> bool) {
        // The first two elements, <html> and <head> or <body>, stay open.
        for i in (2..self.stack.len()).rev() {
            let tag = self.doc.tag(self.stack[i]);
            if target(tag) {
                self.stack.truncate(i);
                return;
            }
            if barrier(tag) {
                return;
            }
        }
    }

    /// The table that misplaced content must be moved in front of, if any.
    fn foster_table(&self) -> Option<NodeId> {
        if !is_table_context(self.doc.tag(self.current())) {
            return None;
        }
        self.stack.iter().rev().copied().find(|n| self.doc.tag(*n) == "table")
    }

    fn insert(&mut self, tag: &str, attrs: &[(&str, &str)]) -> NodeId {
        let (name, _) = self.doc.intern(tag);
        let id = self.doc.new_element(name, attrs, decode_attr);
        let belongs = is_table_part(tag) || matches!(tag, "form" | "input" | "template");
        match self.foster_table().filter(|_| !belongs) {
            Some(table) => self.doc.insert_before(table, id),
            None => self.doc.append(self.current(), id),
        }
        id
    }

    fn text(&mut self, raw: &str) {
        let blank = raw.bytes().all(|b| b.is_ascii_whitespace());
        if self.in_head && self.current() == self.head {
            if blank {
                return;
            }
            self.enter_body();
        }
        let mut parent = self.current();
        let tag = self.doc.tag(parent);
        if blank && (is_table_context(tag) || matches!(tag, "ul" | "ol" | "dl" | "select" | "html")) {
            return;
        }
        if let Some(table) = self.foster_table() {
            // Simplification: goes to the end of the table's parent.
            parent = self.doc.parent(table).unwrap_or(self.body);
        }
        if self.is_open("pre") || self.is_open("listing") {
            self.doc.append_text(parent, |out| decode_text(raw, out));
        } else {
            self.doc.append_text(parent, |out| {
                let start = out.len();
                decode_text(raw, out);
                collapse_whitespace(out, start);
            });
        }
    }

    fn start_tag(&mut self, name: &str, self_closing: bool, tokens: &mut Tokenizer) {
        let (_, tag) = self.doc.intern(name);
        let tag = &*tag;
        match tag {
            "html" | "head" => return,
            "body" => {
                if self.in_head {
                    self.enter_body();
                }
                return;
            }
            // Dropped, as nothing uses them yet.
            "script" | "style" => {
                tokens.raw_text(tag);
                return;
            }
            _ => {}
        }
        let head_content = matches!(tag, "title" | "meta" | "link" | "base" | "noscript" | "template");
        if self.in_head && !head_content && !self.is_open("template") {
            self.enter_body();
        }
        let foreign = self.is_open("svg") || self.is_open("math");
        if !foreign {
            self.close_implied(tag);
            if is_table_part(tag) && !self.is_open("table") {
                return;
            }
        }

        let id = self.insert(tag, &tokens.attrs);
        let is_raw = matches!(tag, "title" | "textarea" | "iframe" | "noembed" | "noframes" | "xmp");
        if is_raw && !foreign {
            let raw = tokens.raw_text(tag);
            match tag {
                "title" => self.doc.append_text(id, |out| decode_text(raw, out)),
                "textarea" => self.doc.append_text(id, |out| decode_text(strip_newline(raw), out)),
                "xmp" => self.doc.append_text(id, |out| out.push_str(raw)),
                _ => {}
            }
            // Close it right here; the end tag that follows then does nothing.
            return;
        }
        if matches!(tag, "pre" | "listing") {
            tokens.skip_newline();
        }
        if !is_void(tag) && !(foreign && self_closing) && self.stack.len() < MAX_DEPTH {
            self.stack.push(id);
        }
    }

    /// Closes elements whose end tag may be omitted before `tag`, and opens a
    /// table row when a cell needs one.
    fn close_implied(&mut self, tag: &str) {
        if closes_p(tag) {
            self.close(|t| t == "p", |t| is_scope(t) || t == "button");
        }
        match tag {
            "li" => self.close(|t| t == "li", |t| is_scope(t) || matches!(t, "ul" | "ol" | "menu" | "dir")),
            "dt" | "dd" => self.close(|t| t == "dt" || t == "dd", |t| is_scope(t) || t == "dl"),
            "option" => self.close(|t| t == "option", |t| t != "option"),
            "optgroup" => {
                self.close(|t| t == "option", |t| t != "option");
                self.close(|t| t == "optgroup", |t| t != "optgroup");
            }
            "a" | "nobr" => self.close(|t| t == tag, is_special),
            "button" => self.close(|t| t == "button", is_scope),
            _ if is_heading(tag) => {
                self.close(is_heading, |t| !is_heading(t));
            }
            _ if is_table_part(tag) => {
                self.close(|t| t == "caption" || t == "colgroup" && tag != "col", |t| t == "table");
                let cell = |t: &str| t == "td" || t == "th";
                match tag {
                    "td" | "th" => {
                        self.close(cell, |t| t == "table" || t == "tr");
                        let open = self.stack.iter().rev().map(|n| self.doc.tag(*n));
                        if open.into_iter().find(|t| *t == "tr" || *t == "table") == Some("table") {
                            let row = self.insert("tr", &[]);
                            self.stack.push(row);
                        }
                    }
                    "tr" => self.close(|t| t == "tr", |t| t == "table"),
                    "tbody" | "thead" | "tfoot" => {
                        self.close(|t| matches!(t, "tbody" | "thead" | "tfoot"), |t| t == "table");
                        self.close(|t| t == "tr", |t| t == "table");
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn end_tag(&mut self, name: &str) {
        let (_, tag) = self.doc.intern(name);
        match &*tag {
            "head" if self.in_head => self.enter_body(),
            "html" | "head" | "body" => {}
            "br" => {
                self.insert("br", &[]);
            }
            "table" => self.close(|t| t == "table", |t| t == "template"),
            t if is_heading(t) => self.close(is_heading, is_scope),
            t if is_table_part(t) => self.close(|o| o == t, |o| o == "table"),
            t if is_special(t) => self.close(|o| o == t, is_scope),
            t => self.close(|o| o == t, is_special),
        }
    }
}

/// Replaces each run of whitespace in `s[start..]` with one space. Outside
/// `<pre>` nothing can tell the difference, and it saves memory.
fn collapse_whitespace(s: &mut String, start: usize) {
    let is_space = |c: char| c.is_ascii_whitespace();
    let mut previous_space = false;
    let needed = s[start..].chars().any(|c| {
        let bad = is_space(c) && (previous_space || c != ' ');
        previous_space = is_space(c);
        bad
    });
    if needed {
        let mut previous_space = false;
        let tail = s.split_off(start);
        s.extend(tail.chars().filter_map(|c| {
            let skip = is_space(c) && previous_space;
            previous_space = is_space(c);
            (!skip).then_some(if previous_space { ' ' } else { c })
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes the body as nested `tag(...)` for comparison.
    fn tree(html: &str) -> String {
        fn write(doc: &Document, id: NodeId, out: &mut String) {
            if let Some(span) = doc.text_span(id) {
                out.push_str(doc.str(span));
                return;
            }
            out.push_str(doc.tag(id));
            out.push('(');
            doc.children(id).for_each(|c| write(doc, c, out));
            out.push(')');
        }
        let doc = parse(html);
        let mut out = String::new();
        write(&doc, doc.find("body").unwrap(), &mut out);
        out["body(".len()..out.len() - 1].to_string()
    }

    #[test]
    fn omitted_end_tags() {
        assert_eq!(tree("<p>a<p>b<div>c</div>"), "p(a)p(b)div(c)");
        assert_eq!(tree("<ul><li>a<ul><li>b</ul><li>c</ul>"), "ul(li(aul(li(b)))li(c))");
        assert_eq!(tree("<dl><dt>a<dd>b<dt>c</dl>"), "dl(dt(a)dd(b)dt(c))");
        assert_eq!(tree("<select><option>a<option>b</select>"), "select(option(a)option(b))");
        assert_eq!(tree("<h1>a</h2>b"), "h1(a)b");
    }

    #[test]
    fn misnested_tags() {
        assert_eq!(tree("<div><b>a<div>b</b>c</div>d</b></div>e"), "div(b(adiv(bc)d))e");
        assert_eq!(tree("</div>a<br></br>b</p>"), "abr()br()b");
        assert_eq!(tree("<a>1<a>2</a>3"), "a(1)a(2)3");
    }

    #[test]
    fn tables() {
        assert_eq!(tree("<table> <td>a<td>b<tr><th>c</table>d"), "table(tr(td(a)td(b))tr(th(c)))d");
        assert_eq!(tree("<table><tbody><tr><td><p>a</td></tr></table>"), "table(tbody(tr(td(p(a)))))");
        assert_eq!(tree("<table><tr><div>x</div><td>a</table>"), "div(x)table(tr(td(a)))");
        assert_eq!(tree("<table><td><table><td>a</table>b</table>"), "table(tr(td(table(tr(td(a)))b)))");
        assert_eq!(tree("<td>a"), "a");
    }

    #[test]
    fn head_and_raw_text() {
        let doc = parse("<head><title>a &amp; <b></title><base href=/x><script>'<p>'</script></head> <p id=1 ID=2>hi");
        assert_eq!(doc.text_content(doc.find("title").unwrap()), "a & <b>");
        assert_eq!(doc.attr(doc.find("base").unwrap(), "href"), Some("/x"));
        assert_eq!(doc.attr(doc.find("p").unwrap(), "id"), Some("1"));
        assert_eq!(tree("<title>x</title>y<svg><path/><title/></svg>z"), "ysvg(path()title())z");
    }

    #[test]
    fn whitespace() {
        assert_eq!(tree("a \n\t b<pre>\n a\n  b</pre><textarea>\n\nx</textarea>"), "a bpre( a\n  b)textarea(\nx)");
    }

    #[test]
    fn depth_is_limited() {
        let doc = parse(&"<div>".repeat(100_000));
        let deepest = doc.descendants(ROOT).map(|n| doc.ancestors(n).take(1000).count()).max();
        assert!(deepest.unwrap() <= MAX_DEPTH + 2);
    }
}
