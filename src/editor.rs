//! Text editing, shared by the address bar and form fields.

use crate::bidi::is_rtl;
use crate::browser::Key;
use std::ops::Range;

#[derive(Default)]
pub struct Editor {
    pub text: String,
    /// Byte position of the cursor.
    pub cursor: usize,
    /// The other end of the selection, or the same as `cursor`.
    pub anchor: usize,
    /// How far the text is scrolled to the left, in pixels.
    pub scroll: f32,
}

impl Editor {
    pub fn new(text: String) -> Editor {
        Editor { cursor: text.len(), anchor: text.len(), text, scroll: 0.0 }
    }

    pub fn selection(&self) -> Range<usize> {
        self.cursor.min(self.anchor)..self.cursor.max(self.anchor)
    }

    pub fn select(&mut self, range: Range<usize>) {
        (self.anchor, self.cursor) = (range.start, range.end);
    }

    pub fn select_all(&mut self) {
        self.select(0..self.text.len());
    }

    /// Moves the cursor. `extend` keeps the other end of the selection.
    pub fn move_to(&mut self, cursor: usize, extend: bool) {
        self.cursor = cursor;
        if !extend {
            self.anchor = cursor;
        }
    }

    /// Handles a key and returns whether the text changed.
    pub fn key(&mut self, key: &Key, shift: bool) -> bool {
        let previous = self.text[..self.cursor].chars().next_back().map_or(0, char::len_utf8);
        let next = self.text[self.cursor..].chars().next().map_or(0, char::len_utf8);
        let selection = self.selection();
        // The arrows go where they point to, also in text from right to left.
        let around = [self.text[..self.cursor].chars().next_back(), self.text[self.cursor..].chars().next()];
        let is_rtl = around.into_iter().flatten().any(is_rtl);
        let key = match key {
            Key::Left if is_rtl => &Key::Right,
            Key::Right if is_rtl => &Key::Left,
            key => key,
        };
        // Without Shift, the arrow keys first collapse the selection.
        let collapse = !selection.is_empty() && !shift;
        match key {
            Key::Left if collapse => self.move_to(selection.start, false),
            Key::Left => self.move_to(self.cursor - previous, shift),
            Key::Right if collapse => self.move_to(selection.end, false),
            Key::Right => self.move_to(self.cursor + next, shift),
            Key::Home => self.move_to(0, shift),
            Key::End => self.move_to(self.text.len(), shift),
            Key::SelectAll => self.select_all(),
            Key::Text(text) => {
                self.replace(selection, text);
                return true;
            }
            Key::Backspace | Key::Delete => {
                let range = match key {
                    _ if !selection.is_empty() => selection,
                    Key::Backspace => self.cursor - previous..self.cursor,
                    _ => self.cursor..self.cursor + next,
                };
                let changed = !range.is_empty();
                self.replace(range, "");
                return changed;
            }
            _ => {}
        }
        false
    }

    fn replace(&mut self, range: Range<usize>, text: &str) {
        self.text.replace_range(range.clone(), text);
        self.move_to(range.start + text.len(), false);
    }
}

/// The word, space or punctuation around a byte position, for double clicks.
pub fn word_at(text: &str, offset: usize) -> Range<usize> {
    let class = |c: char| if c.is_alphanumeric() || c == '_' { 0 } else { 1 + u8::from(c.is_whitespace()) };
    let (before, after) = text.split_at(offset);
    let Some(kind) = after.chars().next().or(before.chars().next_back()).map(class) else { return 0..0 };
    let start = before.trim_end_matches(|c| class(c) == kind).len();
    let end = text.len() - after.trim_start_matches(|c| class(c) == kind).len();
    start..end
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits() {
        let mut e = Editor::new("aé".into());
        for key in [Key::Left, Key::Text("x".into()), Key::Delete, Key::Left, Key::Left, Key::Left, Key::Delete] {
            e.key(&key, false);
        }
        assert_eq!((e.text.as_str(), e.cursor), ("x", 0));
        assert!(!e.key(&Key::Backspace, false));
        e.key(&Key::SelectAll, false);
        assert!(e.key(&Key::Text("new".into()), false));
        assert_eq!((e.text.as_str(), e.cursor), ("new", 3));
    }

    #[test]
    fn arrows_in_rtl_text() {
        let mut e = Editor::new("אב".into());
        e.key(&Key::Left, false);
        assert_eq!(e.cursor, 4, "already at the left end");
        e.key(&Key::Right, false);
        assert_eq!(e.cursor, 2);
        e.key(&Key::Right, true);
        assert_eq!(e.selection(), 0..2);
        e.key(&Key::Left, false);
        assert_eq!(e.cursor, 2);
    }

    #[test]
    fn selections() {
        let mut e = Editor::new("aébc".into());
        e.key(&Key::Left, true);
        e.key(&Key::Left, true);
        assert_eq!(e.selection(), 3..5);
        e.key(&Key::Right, false);
        assert_eq!((e.selection(), e.cursor), (5..5, 5));
        e.key(&Key::Home, true);
        e.key(&Key::Right, true);
        assert!(e.key(&Key::Delete, false));
        assert_eq!((e.text.as_str(), e.cursor), ("a", 1));
    }

    #[test]
    fn words() {
        assert_eq!(word_at("one  two_é, x", 6), 5..11);
        assert_eq!(word_at("one  two", 3), 3..5);
        assert_eq!(word_at("one", 3), 0..3);
        assert_eq!(word_at("", 0), 0..0);
    }
}
