//! Builds the document tree (WHATWG HTML section 13.2.6).
//!
//! Follows the standard's error recovery for unclosed and misnested tags and
//! for misplaced table content, so that broken pages come out as in other
//! browsers. Left out are quirks mode, framesets and scripting.

mod formatting;
mod tags;

use super::tokenizer::{Token, Tokenizer, decode_attr, decode_text, strip_newline};
use crate::dom::{Document, NodeId, ROOT, StyleSource};
use std::borrow::Cow;
use tags::*;

/// Deeper elements are added as siblings, so that code walking the tree can
/// recurse. Browsers do the same, with a limit of 512.
const MAX_DEPTH: usize = 200;

struct Parser {
    doc: Document,
    /// The open elements, outermost first.
    stack: Vec<NodeId>,
    /// Open formatting elements, such as `<b>`, that are reopened when
    /// something else closes them. `None` is a marker that hides earlier ones.
    formatting: Vec<Option<NodeId>>,
    html: NodeId,
    head: NodeId,
    body: NodeId,
    /// The form that has not been ended by its own end tag yet.
    form: Option<NodeId>,
    in_head: bool,
}

pub fn parse(html: &str) -> Document {
    parse_as(html, false)
}

/// XHTML has the same elements. Unlike in HTML, all of them can be closed like
/// `<p/>`, and no element has contents that are not markup.
pub fn parse_xhtml(xhtml: &str) -> Document {
    parse_as(xhtml, true)
}

fn parse_as(html: &str, is_xml: bool) -> Document {
    let mut parser = Parser::new();
    let mut tokens = Tokenizer::new(html, is_xml);
    while let Some(token) = tokens.next() {
        match token {
            Token::Text(text) => parser.text(text, decode_text),
            Token::Cdata(text) => parser.text(text, |text, out| out.push_str(text)),
            Token::End(name) => parser.end_tag(name),
            Token::Start { name, self_closing } => {
                parser.start_tag(name, self_closing, &mut tokens);
                if is_xml && self_closing && !is_void(&name.to_ascii_lowercase()) {
                    parser.end_tag(name);
                }
            }
        }
    }
    parser.doc.shrink();
    parser.doc
}

/// The contents of an element that has no markup inside, whose start tag was
/// just read. Also reads its end tag.
fn raw_text<'a>(tokens: &mut Tokenizer<'a>, tag: &str, self_closing: bool) -> Cow<'a, str> {
    if tokens.is_xml && self_closing {
        return "".into();
    }
    let raw = tokens.raw_text(tag);
    tokens.next();
    if !tokens.is_xml {
        return raw.into();
    }
    // In XML, this is text like any other.
    let mut text = String::new();
    for token in Tokenizer::new(raw, true) {
        match token {
            Token::Text(part) => decode_text(part, &mut text),
            Token::Cdata(part) => text.push_str(part),
            _ => {}
        }
    }
    text.into()
}

impl Parser {
    fn new() -> Parser {
        let mut doc = Document::default();
        let mut element = |parent, tag| {
            let (name, _) = doc.intern(tag);
            let id = doc.new_element(name, &[], decode_attr);
            doc.append(parent, id);
            id
        };
        let html = element(ROOT, "html");
        let (head, body) = (element(html, "head"), element(html, "body"));
        Parser { doc, stack: vec![html, head], formatting: Vec::new(), html, head, body, form: None, in_head: true }
    }

    // The stack of open elements

    fn current(&self) -> NodeId {
        self.stack[self.stack.len() - 1]
    }

    fn current_tag(&self) -> &str {
        self.doc.tag(self.current())
    }

    fn is_open(&self, tag: &str) -> bool {
        self.stack.iter().any(|n| self.doc.tag(*n) == tag)
    }

    fn enter_body(&mut self) {
        self.in_head = false;
        self.stack.truncate(1);
        self.stack.push(self.body);
    }

    /// Finds the innermost open element matching `target`, unless there is a
    /// `barrier` in between.
    fn find_open(&self, target: impl Fn(&str) -> bool, barrier: impl Fn(&str) -> bool) -> Option<usize> {
        // The first two elements, <html> and <head> or <body>, stay open.
        for i in (2..self.stack.len()).rev() {
            let tag = self.doc.tag(self.stack[i]);
            if target(tag) {
                return Some(i);
            }
            if barrier(tag) {
                return None;
            }
        }
        None
    }

    /// Closes the element at an index of the stack and everything inside it.
    fn close_from(&mut self, index: usize) {
        for node in self.stack.split_off(index) {
            if has_own_formatting(self.doc.tag(node)) {
                self.clear_formatting_to_marker();
            }
        }
    }

    /// Closes what `find_open` finds. Returns whether there was something.
    fn close(&mut self, target: impl Fn(&str) -> bool, barrier: impl Fn(&str) -> bool) -> bool {
        let found = self.find_open(target, barrier);
        if let Some(index) = found {
            self.close_from(index);
        }
        found.is_some()
    }

    fn push(&mut self, id: NodeId) -> bool {
        let fits = self.stack.len() < MAX_DEPTH;
        if fits {
            self.stack.push(id);
        }
        fits
    }

    // Inserting

    /// The table that content placed inside `parent` must be moved in front of.
    fn foster_table(&self, parent: NodeId) -> Option<NodeId> {
        if !is_table_context(self.doc.tag(parent)) {
            return None;
        }
        self.stack.iter().rev().copied().find(|n| self.doc.tag(*n) == "table")
    }

    /// Adds a detached element to `parent`, or where it belongs instead.
    fn place(&mut self, parent: NodeId, id: NodeId) {
        let tag = self.doc.tag(id);
        let fits_in_table = is_table_part(tag) || matches!(tag, "form" | "template") || self.is_hidden_input(id);
        match self.foster_table(parent).filter(|_| !fits_in_table) {
            Some(table) => self.doc.insert_before(table, id),
            None => self.doc.append(parent, id),
        }
    }

    fn is_hidden_input(&self, id: NodeId) -> bool {
        let is_hidden = |kind: &str| kind.eq_ignore_ascii_case("hidden");
        self.doc.tag(id) == "input" && self.doc.attr(id, "type").is_some_and(is_hidden)
    }

    fn insert(&mut self, tag: &str, attrs: &[(&str, &str)]) -> NodeId {
        let (name, _) = self.doc.intern(tag);
        let id = self.doc.new_element(name, attrs, decode_attr);
        self.place(self.current(), id);
        id
    }

    /// Opens an element whose start tag was left out.
    fn open_implied(&mut self, tag: &str) {
        let id = self.insert(tag, &[]);
        self.push(id);
    }

    fn text(&mut self, raw: &str, decode: fn(&str, &mut String)) {
        let blank = raw.bytes().all(|b| b.is_ascii_whitespace());
        if self.in_head && self.current() == self.head {
            if blank {
                return;
            }
            self.enter_body();
        }
        let tag = self.current_tag();
        // Whitespace that could not be displayed anyway.
        let is_dropped = is_table_context(tag) || matches!(tag, "select" | "html");
        if blank && is_dropped {
            return;
        }
        self.close_columns();
        if !self.in_head {
            self.reopen_formatting();
        }
        let keep_whitespace = self.is_open("pre") || self.is_open("listing");
        let write = |out: &mut String| {
            let start = out.len();
            decode(raw, out);
            if !keep_whitespace {
                collapse_whitespace(out, start);
            }
        };
        let parent = self.current();
        match self.foster_table(parent) {
            Some(table) => self.doc.insert_text_before(table, write),
            None => self.doc.append_text(parent, write),
        }
    }

    // Tags

    fn start_tag(&mut self, name: &str, self_closing: bool, tokens: &mut Tokenizer) {
        let (_, tag) = self.doc.intern(if name.eq_ignore_ascii_case("image") { "img" } else { name });
        let tag = &*tag;
        match tag {
            "html" => return self.keep_attrs(self.html, tokens),
            "head" => return,
            "body" => {
                if self.in_head {
                    self.enter_body();
                }
                return self.keep_attrs(self.body, tokens);
            }
            "script" => {
                // Dropped, as nothing uses scripts yet.
                raw_text(tokens, tag, self_closing);
                return;
            }
            "style" => return self.style_element(tokens, self_closing),
            _ => {}
        }
        let head_content = matches!(tag, "title" | "meta" | "link" | "base" | "noscript" | "template");
        if self.in_head && !head_content && !self.is_open("template") {
            self.enter_body();
        }
        let foreign = self.is_open("svg") || self.is_open("math");
        if !foreign && !self.prepare_for(tag) {
            return;
        }
        if !self.in_head && !foreign && reopens_formatting(tag) {
            self.reopen_formatting();
        }

        let id = self.insert(tag, &tokens.attrs);
        match tag {
            "link" => self.link_element(id),
            "form" => self.form = Some(id),
            _ => {}
        }
        let is_raw = matches!(tag, "title" | "textarea" | "iframe" | "noembed" | "noframes" | "xmp");
        if is_raw && !foreign {
            let raw = raw_text(tokens, tag, self_closing);
            match tag {
                "title" => self.doc.append_text(id, |out| decode_text(&raw, out)),
                "textarea" => self.doc.append_text(id, |out| decode_text(strip_newline(&raw), out)),
                "xmp" => self.doc.append_text(id, |out| out.push_str(&raw)),
                _ => {}
            }
            return;
        }
        if matches!(tag, "pre" | "listing") {
            tokens.skip_newline();
        }
        let is_complete = is_void(tag) || foreign && self_closing;
        if !is_complete && self.push(id) && !foreign {
            if is_formatting(tag) {
                self.add_formatting(id);
            } else if has_own_formatting(tag) {
                self.formatting.push(None);
            }
        }
    }

    /// Applies the attributes of `<html>` and `<body>`, which exist from the
    /// start. Only the first tag counts.
    fn keep_attrs(&mut self, element: NodeId, tokens: &Tokenizer) {
        let (name, _) = self.doc.intern("html");
        let source = self.doc.new_element(name, &tokens.attrs, decode_attr);
        self.doc.copy_attrs(source, element);
    }

    fn style_element(&mut self, tokens: &mut Tokenizer, self_closing: bool) {
        let attr = |name: &str| {
            let mut value = String::new();
            let found = tokens.attrs.iter().find(|(n, _)| n.eq_ignore_ascii_case(name));
            decode_attr(found.map_or("", |(_, value)| value), &mut value);
            value
        };
        let (media, kind) = (attr("media"), attr("type"));
        let text = raw_text(tokens, "style", self_closing).into_owned();
        let is_css = kind.is_empty() || kind.eq_ignore_ascii_case("text/css");
        if is_css && !self.is_open("template") && !self.is_open("svg") {
            self.doc.style_sources.push(StyleSource { text, is_link: false, media });
        }
    }

    fn link_element(&mut self, id: NodeId) {
        let attr = |name| self.doc.attr(id, name).unwrap_or_default();
        let has_rel = |rel: &str| attr("rel").split_ascii_whitespace().any(|r| r.eq_ignore_ascii_case(rel));
        let is_used = has_rel("stylesheet") && !has_rel("alternate") && self.doc.attr(id, "disabled").is_none();
        if is_used && !attr("href").trim().is_empty() && !self.is_open("template") {
            let source = StyleSource { text: attr("href").into(), is_link: true, media: attr("media").into() };
            self.doc.style_sources.push(source);
        }
    }

    /// Closes elements whose end tag may be left out before `tag`, and opens
    /// those whose start tag may be. Returns false if the tag is to be ignored.
    fn prepare_for(&mut self, tag: &str) -> bool {
        // Forms cannot contain other forms.
        if tag == "form" && self.form.is_some() && !self.is_open("template") {
            return false;
        }
        if tag != "col" {
            self.close_columns();
        }
        if closes_p(tag) {
            self.close_p();
        }
        let is = |t: &'static str| move |o: &str| o == t;
        match tag {
            "li" => _ = self.close(is("li"), |t| is_special(t) && !matches!(t, "address" | "div" | "p")),
            "dt" | "dd" => {
                _ = self.close(|t| t == "dt" || t == "dd", |t| is_special(t) && !matches!(t, "address" | "div" | "p"));
            }
            "option" | "optgroup" | "hr" => {
                if self.current_tag() == "option" {
                    self.close_from(self.stack.len() - 1);
                }
                if tag == "optgroup" && self.current_tag() == "optgroup" {
                    self.close_from(self.stack.len() - 1);
                }
            }
            "a" => {
                if let Some(id) = self.find_formatting("a") {
                    self.close_formatting("a");
                    self.formatting.retain(|f| *f != Some(id));
                    self.stack.retain(|n| *n != id);
                }
            }
            "nobr" => {
                self.reopen_formatting();
                if self.find_open(is("nobr"), is_scope).is_some() {
                    self.close_formatting("nobr");
                }
            }
            "button" => _ = self.close(is("button"), is_scope),
            _ if is_heading(tag) && is_heading(self.current_tag()) => self.close_from(self.stack.len() - 1),
            // A table inside another's row, without a cell, replaces it.
            "table" => _ = self.close(is("table"), |t| t != "table" && is_scope(t)),
            _ if is_table_part(tag) => return self.prepare_for_table_part(tag),
            _ => {}
        }
        true
    }

    fn prepare_for_table_part(&mut self, tag: &str) -> bool {
        if self.find_open(|t| t == "table", |t| t == "template").is_none() {
            return false;
        }
        // Which of the open table parts end before this one.
        let ends = |open: &str| match tag {
            "td" | "th" => !matches!(open, "tr" | "tbody" | "thead" | "tfoot"),
            "tr" => !matches!(open, "tbody" | "thead" | "tfoot"),
            "col" => open != "colgroup",
            _ => true,
        };
        while let Some(index) = self.find_open(is_table_part, |t| t == "table") {
            if !ends(self.doc.tag(self.stack[index])) {
                break;
            }
            self.close_from(index);
        }
        // Whatever else was open inside the table ends as well.
        if let Some(index) = self.find_open(|t| is_table_context(t) || is_table_part(t), |_| false) {
            self.close_from(index + 1);
        }
        let mut needed: &[&str] = match tag {
            "td" | "th" => &["tbody", "tr"],
            "tr" => &["tbody"],
            "col" => &["colgroup"],
            _ => &[],
        };
        match self.current_tag() {
            "tbody" | "thead" | "tfoot" => needed = needed.get(1..).unwrap_or_default(),
            "tr" | "colgroup" => needed = &[],
            _ => {}
        }
        needed.iter().for_each(|tag| self.open_implied(tag));
        true
    }

    /// A column group ends at anything that is not a column.
    fn close_columns(&mut self) {
        if self.current_tag() == "colgroup" {
            self.close_from(self.stack.len() - 1);
        }
    }

    fn close_p(&mut self) {
        self.close(|t| t == "p", |t| is_scope(t) || t == "button");
    }

    fn end_tag(&mut self, name: &str) {
        let (_, tag) = self.doc.intern(name);
        match &*tag {
            "head" if self.in_head => return self.enter_body(),
            "html" | "head" | "body" => return,
            _ => {}
        }
        if self.in_head && !matches!(&*tag, "title" | "noscript" | "template") {
            if &*tag != "br" {
                return;
            }
            self.enter_body();
        }
        match &*tag {
            "br" => {
                self.reopen_formatting();
                self.insert("br", &[]);
            }
            "p" => {
                // Without an open paragraph, this makes an empty one.
                if self.find_open(|t| t == "p", |t| is_scope(t) || t == "button").is_none() {
                    self.insert("p", &[]);
                } else {
                    self.close_p();
                }
            }
            "form" => {
                // Only the form itself ends. What is open inside stays open.
                self.form = None;
                if let Some(index) = self.find_open(|t| t == "form", is_scope) {
                    while closes_implicitly(self.current_tag()) {
                        self.close_from(self.stack.len() - 1);
                    }
                    if index < self.stack.len() {
                        self.stack.remove(index);
                    }
                }
            }
            "li" => _ = self.close(|t| t == "li", |t| is_scope(t) || matches!(t, "ul" | "ol")),
            t if is_heading(t) => _ = self.close(is_heading, is_scope),
            t if is_table_context(t) || is_table_part(t) => {
                _ = self.close(|o| o == t, |o| matches!(o, "table" | "template"));
            }
            t if is_formatting(t) => self.close_formatting(t),
            t if is_special(t) => _ = self.close(|o| o == t, is_scope),
            t => _ = self.close(|o| o == t, is_special),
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
        assert_eq!(tree("<div><b>a<div>b</b>c</div>d</b></div>e"), "div(b(a)div(b(b)c)d)e");
        assert_eq!(tree("</div>a<br></br>b</p>"), "abr()br()bp()");
        assert_eq!(tree("<a>1<a>2</a>3"), "a(1)a(2)3");
    }

    #[test]
    fn tables() {
        assert_eq!(tree("<table> <td>a<td>b<tr><th>c</table>d"), "table(tbody(tr(td(a)td(b))tr(th(c))))d");
        assert_eq!(tree("<table><tbody><tr><td><p>a</td></tr></table>"), "table(tbody(tr(td(p(a)))))");
        assert_eq!(tree("<table><tr><div>x</div><td>a</table>"), "div(x)table(tbody(tr(td(a))))");
        assert_eq!(tree("<table><td><table><td>a</table>b</table>"), "table(tbody(tr(td(table(tbody(tr(td(a))))b))))");
        assert_eq!(tree("<td>a"), "a");
    }

    #[test]
    fn broken_forms_and_blocks() {
        assert_eq!(tree("<div><form>a</div><form>b</form>c<form>d</form>"), "div(form(a))bcform(d)");
        assert_eq!(tree("<form><div></form>a</div>b"), "form(div(a))b");
        assert_eq!(tree("<b><p>a</b>b</p>c"), "b()p(b(a)b)c");
        assert_eq!(tree("<a href=x>1<div>2<a href=y>3</div>4"), "a(1)div(a(2)a(3))a(4)");
        assert_eq!(tree("<p><i>a<p>b"), "p(i(a))p(i(b))");
    }

    #[test]
    fn html_and_body_attributes() {
        let doc = parse("<html class=a><body class=b><p><body class=c id=d>");
        let class = |tag| doc.attr(doc.find(tag).unwrap(), "class");
        assert_eq!((class("html"), class("body")), (Some("a"), Some("b")));
    }

    #[test]
    fn style_sources() {
        let doc = parse(
            "<link rel='Stylesheet x' href=a.css media=print><link rel='alternate stylesheet' href=b.css>
             <style>p{content:'</p>'}</style><body><style type=text/less>x</style><link rel=stylesheet href=c.css>",
        );
        let sources: Vec<_> =
            doc.style_sources.iter().map(|s| (s.text.as_str(), s.is_link, s.media.as_str())).collect();
        assert_eq!(sources, [("a.css", true, "print"), ("p{content:'</p>'}", false, ""), ("c.css", true, "")]);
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

    #[test]
    fn xhtml() {
        let doc = parse_xhtml(
            "<?xml version='1.0'?><html><head><style><![CDATA[p>b{} ]]></style><style/><title/><script/></head>
             <body><div/><p>a &amp; <![CDATA[<b>]]></p><textarea/><br/>c</body></html>",
        );
        let sources: Vec<_> = doc.style_sources.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(sources, ["p>b{} ", ""]);
        let tags: Vec<_> = doc.children(doc.find("body").unwrap()).map(|n| doc.tag(n)).collect();
        assert_eq!(tags.concat(), "divptextareabr");
        assert_eq!(doc.text_content(ROOT), "a & <b>c");
    }
}
