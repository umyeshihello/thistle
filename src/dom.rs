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
    previous_sibling: NodeId,
    next_sibling: NodeId,
    kind: Kind,
}

/// A `<style>` element or a `<link rel=stylesheet>`.
#[derive(Debug, PartialEq)]
pub struct StyleSource {
    /// The CSS itself, or the address to load it from.
    pub text: String,
    pub is_link: bool,
    pub media: String,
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
    /// Style sheets in document order. Loading the page takes them out.
    pub style_sources: Vec<StyleSource>,
    pub checked: HashMap<NodeId, bool>,
    /// The element that the fragment of the URL refers to.
    pub target: Option<NodeId>,
    generated: Option<Generated>,
}

/// How much there was before the boxes of `::before` and `::after` were added.
#[derive(Clone, Copy)]
struct Generated {
    nodes: usize,
    text: usize,
    attrs: usize,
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
            style_sources: Vec::new(),
            checked: HashMap::new(),
            target: None,
            generated: None,
        };
        doc.add_node(Kind::Document);
        doc
    }
}

impl Document {
    fn add_node(&mut self, kind: Kind) -> NodeId {
        self.nodes.push(Node {
            parent: NONE,
            first_child: NONE,
            last_child: NONE,
            previous_sibling: NONE,
            next_sibling: NONE,
            kind,
        });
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

    /// Adds a detached node as the last child.
    pub fn append(&mut self, parent: NodeId, child: NodeId) {
        let last = std::mem::replace(&mut self.nodes[parent as usize].last_child, child);
        match self.nodes.get_mut(last as usize) {
            Some(last) => last.next_sibling = child,
            None => self.nodes[parent as usize].first_child = child,
        }
        self.nodes[child as usize].previous_sibling = last;
        self.nodes[child as usize].parent = parent;
    }

    /// Adds a detached node in front of one that has a parent.
    pub fn insert_before(&mut self, sibling: NodeId, child: NodeId) {
        let parent = self.nodes[sibling as usize].parent;
        let previous = std::mem::replace(&mut self.nodes[sibling as usize].previous_sibling, child);
        match self.nodes.get_mut(previous as usize) {
            Some(previous) => previous.next_sibling = child,
            None => self.nodes[parent as usize].first_child = child,
        }
        let child = &mut self.nodes[child as usize];
        (child.parent, child.previous_sibling, child.next_sibling) = (parent, previous, sibling);
    }

    /// Adds text in front of a node, extending the text already there if possible.
    pub fn insert_text_before(&mut self, sibling: NodeId, write: impl FnOnce(&mut String)) {
        let start = self.text.len() as u32;
        write(&mut self.text);
        let end = self.text.len() as u32;
        let previous = self.nodes[sibling as usize].previous_sibling;
        if let Some(Node { kind: Kind::Text(span), .. }) = self.nodes.get_mut(previous as usize)
            && span.end == start
        {
            span.end = end;
        } else if start < end {
            let node = self.add_node(Kind::Text(Span { start, end }));
            self.insert_before(sibling, node);
        }
    }

    /// Takes a node and everything below it out of the tree.
    pub fn detach(&mut self, id: NodeId) {
        let Node { parent, previous_sibling, next_sibling, .. } = self.nodes[id as usize];
        match self.nodes.get_mut(previous_sibling as usize) {
            Some(previous) => previous.next_sibling = next_sibling,
            None if parent != NONE => self.nodes[parent as usize].first_child = next_sibling,
            None => {}
        }
        match self.nodes.get_mut(next_sibling as usize) {
            Some(next) => next.previous_sibling = previous_sibling,
            None if parent != NONE => self.nodes[parent as usize].last_child = previous_sibling,
            None => {}
        }
        let node = &mut self.nodes[id as usize];
        (node.parent, node.previous_sibling, node.next_sibling) = (NONE, NONE, NONE);
    }

    /// A new element with the same name and attributes, but no children.
    pub fn clone_element(&mut self, id: NodeId) -> NodeId {
        self.add_node(self.nodes[id as usize].kind)
    }

    pub fn same_name_and_attrs(&self, a: NodeId, b: NodeId) -> bool {
        let (Kind::Element { name: a_name, attrs: a }, Kind::Element { name: b_name, attrs: b }) =
            (self.nodes[a as usize].kind, self.nodes[b as usize].kind)
        else {
            return false;
        };
        let list = |span: Span| self.attrs[span.start as usize..span.end as usize].iter();
        let same = |x: &(u16, Span), y: &(u16, Span)| x.0 == y.0 && self.str(x.1) == self.str(y.1);
        a_name == b_name && a.end - a.start == b.end - b.start && list(a).all(|x| list(b).any(|y| same(x, y)))
    }

    /// Gives an element that has no attributes those of another element.
    pub fn copy_attrs(&mut self, from: NodeId, to: NodeId) {
        let Kind::Element { attrs: new, .. } = self.nodes[from as usize].kind else { return };
        if let Kind::Element { attrs, .. } = &mut self.nodes[to as usize].kind
            && attrs.start == attrs.end
        {
            *attrs = new;
        }
    }

    /// Adds an attribute without a value, or removes the attribute if it exists.
    pub fn toggle_attr(&mut self, id: NodeId, name: &str) {
        let had = self.attr(id, name).is_some();
        let (name, _) = self.intern(name);
        let Kind::Element { attrs: old, .. } = self.nodes[id as usize].kind else { return };
        // Elements can share attributes, so this one gets its own.
        let start = self.attrs.len() as u32;
        for i in old.start..old.end {
            let attr = self.attrs[i as usize];
            if attr.0 != name {
                self.attrs.push(attr);
            }
        }
        if !had {
            self.attrs.push((name, Span { start: 0, end: 0 }));
        }
        let end = self.attrs.len() as u32;
        if let Kind::Element { attrs, .. } = &mut self.nodes[id as usize].kind {
            *attrs = Span { start, end };
        }
    }

    /// Everything added from here on goes away with `remove_generated`. Expects
    /// how much there will be.
    pub fn start_generated(&mut self, nodes: usize, text: usize) {
        self.remove_generated();
        self.generated = Some(Generated { nodes: self.nodes.len(), text: self.text.len(), attrs: self.attrs.len() });
        self.nodes.reserve_exact(nodes);
        self.text.reserve_exact(text);
    }

    /// Takes out what style sheets have added.
    pub fn remove_generated(&mut self) {
        let Some(old) = self.generated.take() else { return };
        for id in old.nodes..self.nodes.len() {
            if (self.nodes[id].parent as usize) < old.nodes {
                self.detach(id as NodeId);
            }
        }
        self.nodes.truncate(old.nodes);
        self.text.truncate(old.text);
        // Attributes that the user has changed since then come after them.
        let is_used = |node: &Node| matches!(node.kind, Kind::Element { attrs, .. } if attrs.end as usize > old.attrs);
        if !self.nodes.iter().any(is_used) {
            self.attrs.truncate(old.attrs);
        }
    }

    pub fn is_generated(&self, id: NodeId) -> bool {
        self.generated.is_some_and(|old| id as usize >= old.nodes)
    }

    /// Whether a text comes from a style sheet.
    pub fn is_generated_text(&self, span: Span) -> bool {
        self.generated.is_some_and(|old| span.start as usize >= old.text)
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

    pub fn first_child(&self, id: NodeId) -> Option<NodeId> {
        Some(self.nodes[id as usize].first_child).filter(|n| *n != NONE)
    }

    pub fn next_sibling(&self, id: NodeId) -> Option<NodeId> {
        Some(self.nodes[id as usize].next_sibling).filter(|n| *n != NONE)
    }

    pub fn previous_sibling(&self, id: NodeId) -> Option<NodeId> {
        Some(self.nodes[id as usize].previous_sibling).filter(|n| *n != NONE)
    }

    pub fn children(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let mut next = self.nodes[id as usize].first_child;
        std::iter::from_fn(move || {
            let current = Some(next).filter(|n| *n != NONE)?;
            next = self.nodes[current as usize].next_sibling;
            Some(current)
        })
    }

    /// The elements before a node with the same parent, closest first.
    pub fn previous_elements(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        std::iter::successors(self.previous_sibling(id), |id| self.previous_sibling(*id))
            .filter(|n| !self.tag(*n).is_empty())
    }

    pub fn next_elements(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        std::iter::successors(self.next_sibling(id), |id| self.next_sibling(*id)).filter(|n| !self.tag(*n).is_empty())
    }

    /// The number of nodes. Ids are smaller than this.
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.len() <= 1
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

    pub fn attr_names(&self, id: NodeId) -> impl Iterator<Item = &str> {
        let attrs = match self.nodes[id as usize].kind {
            Kind::Element { attrs, .. } => &self.attrs[attrs.start as usize..attrs.end as usize],
            _ => &[],
        };
        attrs.iter().map(|a| &*self.names[usize::from(a.0)])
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
