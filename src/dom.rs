//! The document tree.
//!
//! Nodes live in one array and refer to each other by index, and all their text
//! lives in one string that they hold ranges of. That keeps large pages small
//! in memory and lets layout refer to text without copying it.

use std::collections::HashMap;
use std::sync::Arc;

pub type NodeId = u32;
const NONE: NodeId = u32::MAX;
pub const ROOT: NodeId = 0;

/// A range of `Document::text`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: u32,
    pub end: u32,
}

#[derive(Clone, Copy)]
enum Kind {
    Document,
    Text(Span),
    /// `attrs` is a range of `Document::attrs`.
    Element {
        name: u16,
        attrs: Span,
    },
}

struct Node {
    parent: NodeId,
    first_child: NodeId,
    last_child: NodeId,
    next_sibling: NodeId,
    kind: Kind,
}

pub struct Document {
    nodes: Vec<Node>,
    attrs: Vec<(u16, Span)>,
    text: String,
    /// Tag and attribute names, each stored once.
    names: Vec<Arc<str>>,
    name_ids: HashMap<Arc<str>, u16>,
    /// What the user entered into form controls, overriding the attributes.
    pub values: HashMap<NodeId, String>,
    pub checked: HashMap<NodeId, bool>,
}

impl Default for Document {
    fn default() -> Self {
        let mut doc = Document {
            nodes: Vec::new(),
            attrs: Vec::new(),
            text: String::new(),
            names: Vec::new(),
            name_ids: HashMap::new(),
            values: HashMap::new(),
            checked: HashMap::new(),
        };
        doc.add_node(Kind::Document);
        doc
    }
}

impl Document {
    fn add_node(&mut self, kind: Kind) -> NodeId {
        let links = Node { parent: NONE, first_child: NONE, last_child: NONE, next_sibling: NONE, kind };
        self.nodes.push(links);
        self.nodes.len() as NodeId - 1
    }

    /// Returns the id and lowercase form of a name.
    pub fn intern(&mut self, name: &str) -> (u16, Arc<str>) {
        let lower;
        let name = if name.bytes().any(|b| b.is_ascii_uppercase()) {
            lower = name.to_ascii_lowercase();
            &lower
        } else {
            name
        };
        if let Some(&id) = self.name_ids.get(name) {
            return (id, self.names[usize::from(id)].clone());
        }
        if self.names.len() > usize::from(u16::MAX) {
            // Only a hostile page gets here. Reuse whichever name came last.
            return (u16::MAX, self.names[usize::from(u16::MAX)].clone());
        }
        let (id, name) = (self.names.len() as u16, Arc::<str>::from(name));
        self.names.push(name.clone());
        self.name_ids.insert(name.clone(), id);
        (id, name)
    }

    /// Creates a detached element. `write_value` appends an attribute's value.
    pub fn new_element<'a>(
        &mut self,
        name: u16,
        attrs: &[(&'a str, &'a str)],
        write_value: fn(&str, &mut String),
    ) -> NodeId {
        let first = self.attrs.len() as u32;
        for (name, value) in attrs {
            let (name, _) = self.intern(name);
            // The first of several attributes with the same name wins.
            if self.attrs[first as usize..].iter().all(|a| a.0 != name) {
                let start = self.text.len() as u32;
                write_value(value, &mut self.text);
                self.attrs.push((name, Span { start, end: self.text.len() as u32 }));
            }
        }
        let attrs = Span { start: first, end: self.attrs.len() as u32 };
        self.add_node(Kind::Element { name, attrs })
    }

    /// Appends text to `parent`, extending its last text node when possible.
    pub fn append_text(&mut self, parent: NodeId, write: impl FnOnce(&mut String)) {
        let start = self.text.len() as u32;
        write(&mut self.text);
        let end = self.text.len() as u32;
        if start == end {
            return;
        }
        let last = self.nodes[parent as usize].last_child;
        if let Some(last) = self.nodes.get_mut(last as usize)
            && let Kind::Text(span) = &mut last.kind
            && span.end == start
        {
            span.end = end;
            return;
        }
        let node = self.add_node(Kind::Text(Span { start, end }));
        self.append(parent, node);
    }

    pub fn append(&mut self, parent: NodeId, child: NodeId) {
        let last = self.nodes[parent as usize].last_child;
        match self.nodes.get_mut(last as usize) {
            Some(last) => last.next_sibling = child,
            None => self.nodes[parent as usize].first_child = child,
        }
        self.nodes[parent as usize].last_child = child;
        self.nodes[child as usize].parent = parent;
    }

    pub fn insert_before(&mut self, sibling: NodeId, child: NodeId) {
        let Some(parent) = self.parent(sibling) else { return };
        let previous = self.children(parent).take_while(|n| *n != sibling).last();
        match previous {
            Some(previous) => self.nodes[previous as usize].next_sibling = child,
            None => self.nodes[parent as usize].first_child = child,
        }
        self.nodes[child as usize].next_sibling = sibling;
        self.nodes[child as usize].parent = parent;
    }

    /// Releases memory that was reserved for growing.
    pub fn shrink(&mut self) {
        self.nodes.shrink_to_fit();
        self.attrs.shrink_to_fit();
        self.text.shrink_to_fit();
    }

    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        Some(self.nodes[id as usize].parent).filter(|p| *p != NONE)
    }

    pub fn children(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let mut next = self.nodes[id as usize].first_child;
        std::iter::from_fn(move || {
            let current = Some(next).filter(|n| *n != NONE)?;
            next = self.nodes[current as usize].next_sibling;
            Some(current)
        })
    }

    /// The node itself, then its ancestors.
    pub fn ancestors(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        std::iter::successors(Some(id), |id| self.parent(*id))
    }

    /// All nodes below `id`, in document order.
    pub fn descendants(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let mut current = id;
        std::iter::from_fn(move || {
            let mut next = self.nodes[current as usize].first_child;
            while next == NONE {
                if current == id {
                    return None;
                }
                next = self.nodes[current as usize].next_sibling;
                if next == NONE {
                    current = self.nodes[current as usize].parent;
                }
            }
            current = next;
            Some(next)
        })
    }

    /// The tag name, or an empty string if this is not an element.
    pub fn tag(&self, id: NodeId) -> &str {
        match self.nodes[id as usize].kind {
            Kind::Element { name, .. } => &self.names[usize::from(name)],
            _ => "",
        }
    }

    pub fn attr(&self, id: NodeId, name: &str) -> Option<&str> {
        self.attr_span(id, name).map(|span| self.str(span))
    }

    pub fn attr_span(&self, id: NodeId, name: &str) -> Option<Span> {
        let Kind::Element { attrs, .. } = self.nodes[id as usize].kind else { return None };
        let mut attrs = self.attrs[attrs.start as usize..attrs.end as usize].iter();
        attrs.find(|a| *self.names[usize::from(a.0)] == *name).map(|a| a.1)
    }

    /// The contents, if this is a text node.
    pub fn text_span(&self, id: NodeId) -> Option<Span> {
        match self.nodes[id as usize].kind {
            Kind::Text(span) => Some(span),
            _ => None,
        }
    }

    pub fn str(&self, span: Span) -> &str {
        &self.text[span.start as usize..span.end as usize]
    }

    /// All text below `id`, with whitespace collapsed.
    pub fn text_content(&self, id: NodeId) -> String {
        let text: String = self.descendants(id).filter_map(|n| self.text_span(n)).map(|s| self.str(s)).collect();
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    pub fn find(&self, tag: &str) -> Option<NodeId> {
        self.descendants(ROOT).find(|n| self.tag(*n) == tag)
    }
}
