//! Prints the element tree of each line of HTML on standard input, for
//! comparing the parser with others.

use thistle::dom::{Document, NodeId, ROOT};

fn write(doc: &Document, id: NodeId, out: &mut String) {
    if let Some(span) = doc.text_span(id) {
        out.push_str(doc.str(span));
        return;
    }
    out.push_str(doc.tag(id));
    out.push('(');
    doc.children(id).for_each(|child| write(doc, child, out));
    out.push(')');
}

fn main() {
    for line in std::io::stdin().lines() {
        let doc = thistle::html::parse(&line.expect("UTF-8"));
        let mut out = String::new();
        doc.children(ROOT).for_each(|child| write(&doc, child, &mut out));
        println!("{out}");
    }
}
