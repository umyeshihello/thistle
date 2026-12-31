//! Misnested formatting tags, such as `<b><p></b></p>` (WHATWG HTML sections
//! 13.2.4.3 and 13.2.6.4.7).

use super::Parser;
use super::tags::*;
use crate::dom::NodeId;

/// More open formatting elements than this are forgotten, oldest first, so
/// that a broken page cannot multiply them without end.
const MAX_FORMATTING: usize = 32;

impl Parser {
    /// The entries since the last marker, as a range start.
    fn formatting_start(&self) -> usize {
        self.formatting.iter().rposition(Option::is_none).map_or(0, |i| i + 1)
    }

    pub(super) fn find_formatting(&self, tag: &str) -> Option<NodeId> {
        let recent = &self.formatting[self.formatting_start()..];
        recent.iter().rev().flatten().copied().find(|n| self.doc.tag(*n) == tag)
    }

    pub(super) fn add_formatting(&mut self, id: NodeId) {
        // At most three identical elements are kept.
        let start = self.formatting_start();
        let same = |f: &&Option<NodeId>| f.is_some_and(|n| self.doc.same_name_and_attrs(n, id));
        if self.formatting[start..].iter().filter(same).count() >= 3
            && let Some(first) = self.formatting[start..].iter().position(|f| same(&f))
        {
            self.formatting.remove(start + first);
        }
        if self.formatting.len() - start > MAX_FORMATTING {
            self.formatting.remove(start);
        }
        self.formatting.push(Some(id));
    }

    pub(super) fn clear_formatting_to_marker(&mut self) {
        self.formatting.truncate(self.formatting_start().saturating_sub(1));
    }

    /// Opens copies of the formatting elements that were closed by the end of
    /// a block but not by their own end tag.
    pub(super) fn reopen_formatting(&mut self) {
        let is_open = |f: &Option<NodeId>| f.is_none_or(|n| self.stack.contains(&n));
        let first_closed = self.formatting.iter().rposition(is_open).map_or(0, |i| i + 1);
        for i in first_closed..self.formatting.len() {
            let Some(id) = self.formatting[i] else { continue };
            let copy = self.doc.clone_element(id);
            self.place(self.current(), copy);
            if !self.push(copy) {
                return;
            }
            self.formatting[i] = Some(copy);
        }
    }

    /// Handles the end tag of a formatting element. This is the standard's
    /// "adoption agency algorithm".
    pub(super) fn close_formatting(&mut self, tag: &str) {
        let current = self.current();
        if self.doc.tag(current) == tag && !self.formatting.contains(&Some(current)) {
            self.close_from(self.stack.len() - 1);
            return;
        }
        for _ in 0..8 {
            let Some(element) = self.find_formatting(tag) else {
                self.close(|t| t == tag, is_special);
                return;
            };
            let Some(index) = self.stack.iter().position(|n| *n == element) else {
                self.formatting.retain(|f| *f != Some(element));
                return;
            };
            if self.stack[index + 1..].iter().any(|n| is_scope(self.doc.tag(*n))) {
                return;
            }
            let block = self.stack[index + 1..].iter().position(|n| is_special(self.doc.tag(*n)));
            let Some(block_index) = block.map(|i| index + 1 + i) else {
                // The simple case: no block inside, so nothing is misnested.
                self.stack.truncate(index);
                self.formatting.retain(|f| *f != Some(element));
                return;
            };
            self.split_around_block(element, index, block_index);
        }
    }

    /// Ends `element` in front of a block that it contains, and continues it
    /// inside the block with a copy.
    fn split_around_block(&mut self, element: NodeId, index: usize, block_index: usize) {
        let block = self.stack[block_index];
        let parent = self.stack[index - 1];
        let position_of = |list: &[Option<NodeId>], id| list.iter().position(|f| *f == Some(id));
        let mut bookmark = position_of(&self.formatting, element).unwrap_or(0);

        // Go from the block outwards, wrapping it in copies of the inline
        // elements between it and the formatting element.
        let mut last = block;
        for (count, i) in (index + 1..block_index).rev().enumerate() {
            let node = self.stack[i];
            let listed = position_of(&self.formatting, node);
            if count >= 3
                && let Some(listed) = listed
            {
                self.formatting.remove(listed);
                bookmark -= usize::from(listed < bookmark);
                self.stack.remove(i);
                continue;
            }
            let Some(listed) = listed else {
                self.stack.remove(i);
                continue;
            };
            let copy = self.doc.clone_element(node);
            self.formatting[listed] = Some(copy);
            self.stack[i] = copy;
            if last == block {
                bookmark = listed + 1;
            }
            self.doc.detach(last);
            self.doc.append(copy, last);
            last = copy;
        }
        self.doc.detach(last);
        self.place(parent, last);

        let copy = self.doc.clone_element(element);
        while let Some(child) = self.doc.first_child(block) {
            self.doc.detach(child);
            self.doc.append(copy, child);
        }
        self.doc.append(block, copy);

        if let Some(old) = position_of(&self.formatting, element) {
            self.formatting.remove(old);
            bookmark -= usize::from(old < bookmark);
        }
        self.formatting.insert(bookmark, Some(copy));
        self.stack.retain(|n| *n != element);
        let below = self.stack.iter().position(|n| *n == block).map_or(self.stack.len(), |i| i + 1);
        self.stack.insert(below, copy);
    }
}
