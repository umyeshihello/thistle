//! Drawing editable text fields, and finding positions in them.

use crate::canvas::{Canvas, Color, Rect};
use crate::editor::Editor;
use crate::font::{ASCENT, DESCENT, Face, Fonts};

const LINE_HEIGHT: f32 = 1.3;

pub struct Field {
    pub rect: Rect,
    /// Font size in pixels.
    pub size: f32,
    pub scale: f32,
    pub multiline: bool,
    /// Whether to show dots instead of the text.
    pub password: bool,
}

pub struct Colors {
    pub background: Color,
    pub text: Color,
    pub border: Color,
    pub focused_border: Color,
    pub selection: Color,
}

impl Field {
    fn inner(&self) -> Rect {
        self.rect.inset(6.0 * self.scale)
    }

    fn shown(&self, c: char) -> char {
        if self.password { '•' } else { c }
    }

    fn width(&self, fonts: &mut Fonts, text: &str) -> f32 {
        text.chars().map(|c| fonts.advance(Face::Regular, self.shown(c))).sum::<f32>() * self.size
    }

    /// The lines with the byte positions they start at.
    fn lines<'a>(&self, text: &'a str) -> impl Iterator<Item = (usize, &'a str)> + use<'a> {
        let multiline = self.multiline;
        let mut start = 0;
        text.split(move |c| multiline && c == '\n').map(move |line| {
            let line_start = start;
            start += line.len() + 1;
            (line_start, line)
        })
    }

    /// The baseline of the first line.
    fn baseline(&self) -> f32 {
        let line = (ASCENT + DESCENT) * self.size;
        let above = if self.multiline { 0.2 * self.size } else { (self.rect.h - line) / 2.0 };
        self.rect.y + above + ASCENT * self.size
    }

    /// The position in the text closest to a point.
    pub fn offset_at(&self, fonts: &mut Fonts, editor: &Editor, x: f32, y: f32) -> usize {
        let row = ((y - self.baseline() + self.size) / (LINE_HEIGHT * self.size)).max(0.0) as usize;
        let rows = self.lines(&editor.text).count();
        let Some((start, line)) = self.lines(&editor.text).nth(row.min(rows - 1)) else { return 0 };
        let chars = line.char_indices().map(|(i, c)| (i, self.shown(c)));
        start + fonts.offset_at(Face::Regular, (x - self.inner().x + editor.scroll) / self.size, chars, line.len())
    }

    /// Scrolls sideways as far as needed to show the cursor.
    pub fn reveal_cursor(&self, fonts: &mut Fonts, editor: &mut Editor) {
        let line_start = if self.multiline { editor.text[..editor.cursor].rfind('\n').map_or(0, |i| i + 1) } else { 0 };
        let cursor = self.width(fonts, &editor.text[line_start..editor.cursor]);
        editor.scroll = editor.scroll.max(cursor - self.inner().w).min(cursor).max(0.0);
    }

    /// Draws the field inside `clip`, which is restored afterwards. `editor` is
    /// used instead of `value` while the field has the focus.
    pub fn draw(
        &self,
        canvas: &mut Canvas,
        fonts: &mut Fonts,
        clip: Rect,
        colors: &Colors,
        value: &str,
        editor: Option<&Editor>,
    ) {
        let thin = self.scale.max(1.0).round();
        canvas.fill(self.rect, colors.background);
        canvas.border(self.rect, thin, if editor.is_some() { colors.focused_border } else { colors.border });
        let inner = self.inner();
        let text_area = Rect::new(inner.x, self.rect.y + thin, inner.w + 2.0 * thin, self.rect.h - 2.0 * thin);
        canvas.set_clip(text_area.intersect(clip));

        let x = inner.x - editor.map_or(0.0, |e| e.scroll);
        let selection = editor.map_or(0..0, Editor::selection);
        let mut baseline = self.baseline();
        for (start, line) in self.lines(editor.map_or(value, |e| &e.text)) {
            if baseline - self.size > self.rect.y + self.rect.h {
                break;
            }
            let bar = Rect::new(x, baseline - 0.95 * self.size, 0.0, 1.2 * self.size);
            // The part of the selection on this line.
            let from = selection.start.clamp(start, start + line.len()) - start;
            let to = selection.end.clamp(start, start + line.len()) - start;
            if from < to {
                let (left, w) = (self.width(fonts, &line[..from]), self.width(fonts, &line[from..to]));
                canvas.fill(Rect { x: x + left, w, ..bar }, colors.selection);
            }
            let shown: String;
            let text = if self.password {
                shown = line.chars().map(|c| self.shown(c)).collect();
                &shown
            } else {
                line
            };
            canvas.text(fonts, (x, baseline), Face::Regular, self.size, colors.text, text);
            let cursor = editor.and_then(|e| e.cursor.checked_sub(start)).filter(|c| *c <= line.len());
            if let Some(cursor) = cursor {
                let left = self.width(fonts, &line[..cursor]);
                canvas.fill(Rect { x: x + left, w: thin, ..bar }, colors.text);
            }
            baseline += LINE_HEIGHT * self.size;
        }
        canvas.set_clip(clip);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(multiline: bool, password: bool) -> Field {
        Field { rect: Rect::new(10.0, 10.0, 72.0, 60.0), size: 10.0, scale: 1.0, multiline, password }
    }

    #[test]
    fn finds_positions() {
        let fonts = &mut Fonts::default();
        let editor = Editor::new("mé\nmm".into());
        let area = field(true, false);
        assert_eq!(area.offset_at(fonts, &editor, 0.0, 0.0), 0);
        assert_eq!(area.offset_at(fonts, &editor, 26.0, 15.0), 1);
        assert_eq!(area.offset_at(fonts, &editor, 99.0, 15.0), 3);
        assert_eq!(area.offset_at(fonts, &editor, 26.0, 32.0), 5);
        assert_eq!(area.offset_at(fonts, &editor, 99.0, 99.0), 6);
        // Dots are 5.9 pixels wide, unlike the letters they stand for.
        assert_eq!(field(false, true).offset_at(fonts, &Editor::new("iiiii".into()), 28.0, 0.0), 2);
    }

    #[test]
    fn keeps_the_cursor_visible() {
        let fonts = &mut Fonts::default();
        let field = field(false, false);
        let mut editor = Editor::new("m".repeat(20));
        field.reveal_cursor(fonts, &mut editor);
        assert!((editor.scroll - (20.0 * 9.74 - 60.0)).abs() < 0.5, "{}", editor.scroll);
        assert_eq!(field.offset_at(fonts, &editor, 76.0, 0.0), 20);
        editor.move_to(1, false);
        field.reveal_cursor(fonts, &mut editor);
        assert!((editor.scroll - 9.74).abs() < 0.1);
    }
}
