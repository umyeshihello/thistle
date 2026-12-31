//! Single-line text editing, shared by the address bar and form fields.

use crate::browser::Key;

#[derive(Clone, Default)]
pub struct Editor {
    pub text: String,
    /// Byte position of the cursor.
    pub cursor: usize,
    /// Whether everything is selected. There are no partial selections.
    pub all_selected: bool,
}

impl Editor {
    pub fn new(text: String) -> Editor {
        Editor { cursor: text.len(), text, all_selected: false }
    }

    /// Handles a key and returns whether the text changed.
    pub fn key(&mut self, key: &Key) -> bool {
        let previous = || self.text[..self.cursor].chars().next_back().map_or(0, char::len_utf8);
        let next = || self.text[self.cursor..].chars().next().map_or(0, char::len_utf8);
        let had_selection = self.all_selected && !self.text.is_empty();
        match key {
            Key::Left => self.cursor = if had_selection { 0 } else { self.cursor - previous() },
            Key::Right => self.cursor = if had_selection { self.text.len() } else { self.cursor + next() },
            Key::Home => self.cursor = 0,
            Key::End => self.cursor = self.text.len(),
            Key::Backspace | Key::Delete if had_selection => self.clear(),
            Key::Backspace => {
                let start = self.cursor - previous();
                let changed = start < self.cursor;
                self.text.drain(start..self.cursor);
                self.cursor = start;
                return changed;
            }
            Key::Delete => {
                let end = self.cursor + next();
                self.text.drain(self.cursor..end);
                return end > self.cursor;
            }
            Key::Text(text) => {
                if had_selection {
                    self.clear();
                }
                self.text.insert_str(self.cursor, text);
                self.cursor += text.len();
                self.all_selected = false;
                return true;
            }
            _ => return false,
        }
        self.all_selected = false;
        had_selection && self.text.is_empty()
    }

    fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits() {
        let mut e = Editor::new("aé".into());
        for key in [Key::Left, Key::Text("x".into()), Key::Delete, Key::Left, Key::Left, Key::Left, Key::Delete] {
            e.key(&key);
        }
        assert_eq!((e.text.as_str(), e.cursor), ("x", 0));
        assert!(!e.key(&Key::Backspace));
        e.all_selected = true;
        assert!(e.key(&Key::Text("new".into())));
        assert_eq!((e.text.as_str(), e.cursor), ("new", 3));
        e.all_selected = true;
        assert!(e.key(&Key::Backspace));
        assert_eq!(e.text, "");
    }
}
