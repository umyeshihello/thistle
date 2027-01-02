//! Drawing the page and the browser's own interface.

use super::{BUTTON, Browser, Drag, Focus, TOOLBAR, control_field};
use crate::bidi::Line;
use crate::canvas::{Canvas, Color, Rect};
use crate::field::Colors;
use crate::font::{ASCENT, DESCENT, Face, Fonts};
use crate::form::{self, Control};
use crate::layout::{Item, ItemKind, Text};
use crate::page::Page;

/// How far things can be drawn outside of their boxes.
const MARGIN: f32 = 16.0;

const WHITE: Color = 0xffffff;
const TEXT: Color = 0x202122;
const FAINT: Color = 0xa2a9b1;
const CHROME: Color = 0xeaecf0;
const FOCUS: Color = 0x3366cc;
const SELECTION: Color = 0xb3d4fc;
const FIELD_COLORS: Colors =
    Colors { background: WHITE, text: TEXT, border: FAINT, focused_border: FOCUS, selection: SELECTION };

impl Browser {
    /// Draws everything into a buffer of `width * height` pixels.
    pub fn draw(&mut self, pixels: &mut [u32]) {
        self.damage.clear();
        self.draw_part(pixels, Rect::new(0.0, 0.0, self.width as f32, self.height as f32));
    }

    /// What has changed since the last call. `None` if it is everything.
    pub fn take_damage(&mut self) -> Option<Vec<Rect>> {
        let damage = std::mem::take(&mut self.damage);
        (!std::mem::take(&mut self.needs_redraw)).then_some(damage)
    }

    pub fn is_damaged(&self) -> bool {
        self.needs_redraw || !self.damage.is_empty()
    }

    /// Draws only a part, in whole pixels, and leaves the rest as it is.
    pub fn draw_part(&mut self, pixels: &mut [u32], part: Rect) {
        self.needs_redraw = false;
        if self.page.current_layout().is_none() {
            self.relayout();
            self.needs_redraw = false;
        }
        if let Some(field) = self.focused_field()
            && let Focus::Address(editor) | Focus::Control(_, editor) = &mut self.focus
        {
            field.reveal_cursor(&mut self.fonts, editor);
        }
        let mut canvas = Canvas::new(pixels, self.width);
        canvas.set_limit(part);
        let view = self.view();
        canvas.set_clip(view);
        let Some(layout) = self.page.current_layout() else { return };
        if layout.background > 0xffffff {
            // Whatever is behind a transparent background is white.
            canvas.fill(view, WHITE);
        }
        canvas.fill(view, layout.background);
        let offset = view.y - self.page.scroll;
        // Text can stick out of its box a little.
        let seen = view.intersect(part.inset(-MARGIN * self.scale));
        for (i, item) in layout.painted() {
            let y = item.rect.y + offset;
            if y < seen.y + seen.h && y + item.rect.h > seen.y {
                let rect = Rect { y, ..item.rect };
                let clip = layout.clip(item).map_or(view, |c| view.intersect(Rect { y: c.y + offset, ..c }));
                canvas.set_clip(clip);
                if let Some(range) = self.selection.and_then(|s| s.range_in(i, item))
                    && let Some(run) = item.run(&self.page.doc, &mut self.fonts)
                {
                    let (left, w) = self.fonts.extent(run, range);
                    canvas.fill(Rect { x: rect.x + left, w, ..rect }, SELECTION);
                }
                draw_item(&mut canvas, &mut self.fonts, &self.page, &self.focus, self.scale, clip, item, rect);
            }
        }
        canvas.set_clip(view);
        if let Some(thumb) = self.thumb() {
            canvas.fill(Rect { y: view.y, h: view.h, ..thumb }, CHROME);
            canvas.fill(thumb.inset(2.0 * self.scale), FAINT);
        }
        if let Drag::Autoscroll(scroll) = self.drag {
            // Marks where the mouse has to be for the page to rest.
            let (s, (x, y)) = (self.scale, scroll.origin);
            let (rect, size) = (Rect::new(x - 12.0 * s, y - 12.0 * s, 24.0 * s, 24.0 * s), 18.0 * s);
            canvas.fill(rect, WHITE);
            canvas.border(rect, s, FAINT);
            let left = x - self.fonts.width(Face::REGULAR, size, "↕") / 2.0;
            canvas.text(&mut self.fonts, (left, baseline(rect, size)), Face::REGULAR, size, TEXT, "↕");
        }
        self.draw_status(&mut canvas);
        self.draw_toolbar(&mut canvas);
    }

    fn draw_toolbar(&mut self, canvas: &mut Canvas) {
        let s = self.scale;
        let bar = Rect::new(0.0, 0.0, self.width as f32, TOOLBAR * s);
        canvas.set_clip(bar);
        canvas.fill(bar, CHROME);
        let buttons = [("←", !self.back.is_empty()), ("→", !self.forward.is_empty()), ("↻", self.page.url.is_http())];
        for (i, (icon, enabled)) in buttons.into_iter().enumerate() {
            let size = 20.0 * s;
            let x = (i as f32 + 0.5) * BUTTON * s - self.fonts.width(Face::REGULAR, size, icon) / 2.0;
            let color = if enabled { TEXT } else { FAINT };
            canvas.text(&mut self.fonts, (x, 27.0 * s), Face::REGULAR, size, color, icon);
        }
        let url = self.shown_url();
        let editor = if let Focus::Address(editor) = &self.focus { Some(editor) } else { None };
        self.address_field().draw(canvas, &mut self.fonts, bar, &FIELD_COLORS, &url, editor);
    }

    /// Shows what is loading or where a link leads, in the bottom corner.
    fn draw_status(&mut self, canvas: &mut Canvas) {
        let on_select = matches!(&self.focus, Focus::Control(id, _) if self.page.doc.tag(*id) == "select");
        let status = match (&self.loading, &self.hovered) {
            (Some(loading), _) => format!("Loading {}", loading.url),
            (None, Some(link)) => link.clone(),
            (None, None) if on_select => "Press ↑ and ↓ or a letter to choose".into(),
            (None, None) => return,
        };
        let (s, size) = (self.scale, 12.0 * self.scale);
        let width = self.fonts.width(Face::REGULAR, size, &status) + 12.0 * s;
        let height = 20.0 * s;
        let rect = Rect::new(0.0, self.height as f32 - height, width.min(self.width as f32), height);
        canvas.set_clip(rect);
        canvas.fill(rect, CHROME);
        canvas.border(rect, s, FAINT);
        let at = (6.0 * s, rect.y + 14.0 * s);
        canvas.text(&mut self.fonts, at, Face::REGULAR, size, TEXT, &status);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_item(
    canvas: &mut Canvas,
    fonts: &mut Fonts,
    page: &Page,
    focus: &Focus,
    scale: f32,
    clip: Rect,
    item: &Item,
    rect: Rect,
) {
    let line = scale.max(1.0).round();
    match item.kind {
        ItemKind::Image(index) => {
            let Some(placed) = page.current_layout().and_then(|l| l.images.get(index as usize)) else { return };
            // Until it is there, the place stays empty.
            let (Some(bitmap), Some((w, h))) = (page.images.bitmap(placed.image), page.images.size(placed.image))
            else {
                return;
            };
            canvas.set_clip(clip.intersect(rect));
            canvas.image(bitmap, placed.tile(rect, (w * scale, h * scale)), placed.repeat, placed.tint);
        }
        ItemKind::Fill(color) => canvas.fill(rect, color),
        ItemKind::Border { width, color } => canvas.border(rect, width, color),
        ItemKind::Text { text, size, color, face, rtl, underline, strike, .. } => {
            let baseline = rect.y + fonts.metrics(face, size).ascent;
            match text {
                Text::Document(_) | Text::Generated(_) => {
                    if let Some(run) = item.run(&page.doc, fonts) {
                        canvas.run(fonts, (rect.x, baseline), color, run);
                    }
                }
                Text::Static(text) => canvas.text(fonts, (rect.x, baseline), face, size, color, text),
                Text::Number(number) => {
                    let text = format!("{number}.");
                    let line = Line::new(fonts, face, size, &text, rtl);
                    canvas.line(fonts, (rect.x, baseline), color, &line);
                }
            }
            for (enabled, y) in [(underline, baseline + 0.12 * size), (strike, baseline - 0.28 * size)] {
                if enabled {
                    canvas.fill(Rect::new(rect.x, y.round(), rect.w, line), color);
                }
            }
        }
        ItemKind::Control(control) => {
            let doc = &page.doc;
            let editor = match focus {
                Focus::Control(id, editor) if *id == item.node => Some(editor),
                _ => None,
            };
            let size = match control {
                Control::Checkbox | Control::Radio => rect.h,
                _ => rect.h / 1.7,
            };
            match control {
                Control::Hidden => {}
                Control::Text | Control::Password | Control::TextArea => {
                    let value = form::value(doc, item.node);
                    let field = control_field(control, rect, scale, page.is_rtl(item.node));
                    field.draw(canvas, fonts, clip, &FIELD_COLORS, &value, editor);
                    if let (true, Some(hint)) = (value.is_empty(), doc.attr(item.node, "placeholder")) {
                        let line = Line::new(fonts, Face::REGULAR, size, hint, field.rtl);
                        let edge = 6.0 * scale;
                        let x = if field.rtl { rect.x + rect.w - edge - line.width } else { rect.x + edge };
                        canvas.line(fonts, (x, baseline(rect, size)), FAINT, &line);
                    }
                }
                Control::Checkbox | Control::Radio => {
                    canvas.fill(rect, WHITE);
                    canvas.border(rect, line, TEXT);
                    if form::is_checked(doc, item.node) {
                        canvas.fill(rect.inset(rect.w * 0.25), FOCUS);
                    }
                }
                Control::Submit | Control::Button | Control::Select => {
                    canvas.fill(rect, CHROME);
                    canvas.border(rect, line, if editor.is_some() { FOCUS } else { FAINT });
                    let color = if form::is_disabled(doc, item.node) { FAINT } else { TEXT };
                    let y = baseline(rect, size);
                    let label = form::label(doc, item.node);
                    let rtl = page.is_rtl(item.node);
                    let line = Line::new(fonts, Face::REGULAR, size, &label, rtl);
                    let (left, right) = (rect.x + 0.6 * size, rect.x + rect.w - 0.6 * size);
                    if control == Control::Select {
                        let arrow = if rtl { left } else { right - 0.6 * size };
                        canvas.text(fonts, (arrow, y), Face::REGULAR, size, color, "▾");
                    }
                    let x = if rtl { right - line.width } else { left };
                    canvas.line(fonts, (x, y), color, &line);
                }
            }
        }
    }
}

/// Centres a line of text vertically.
fn baseline(rect: Rect, size: f32) -> f32 {
    rect.y + (rect.h - (ASCENT + DESCENT) * size) / 2.0 + ASCENT * size
}
