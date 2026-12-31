//! The browser window's behaviour: navigation, history, input and drawing.
//! It knows nothing about the windowing system, so tests can drive it.

use crate::canvas::{Canvas, Color, Rect};
use crate::dom::NodeId;
use crate::editor::{Editor, word_at};
use crate::field::{Colors, Field};
use crate::font::{ASCENT, DESCENT, Face, Fonts};
use crate::form::{self, Control};
use crate::layout::{Item, ItemKind, Text};
use crate::net::Request;
use crate::page::Page;
use crate::selection::{Position, Selection};
use crate::url::Url;
use std::time::{Duration, Instant};

const START_PAGE: &str = "<title>New tab</title><h1>Thistle</h1>
    <p>Type an address above, or try <a href=\"https://www.wikipedia.com/\">Wikipedia</a>.";
const MAX_HISTORY: usize = 10;

// Sizes in unscaled pixels.
const TOOLBAR: f32 = 40.0;
const BUTTON: f32 = 36.0;
const SCROLLBAR: f32 = 12.0;
const FONT_SIZE: f32 = 14.0;
const LINE_SCROLL: f32 = 50.0;

const WHITE: Color = 0xffffff;
const TEXT: Color = 0x202122;
const FAINT: Color = 0xa2a9b1;
const CHROME: Color = 0xeaecf0;
const FOCUS: Color = 0x3366cc;
const SELECTION: Color = 0xb3d4fc;
const FIELD_COLORS: Colors =
    Colors { background: WHITE, text: TEXT, border: FAINT, focused_border: FOCUS, selection: SELECTION };

const DOUBLE_CLICK_TIME: Duration = Duration::from_millis(400);
/// How far the mouse may move, in unscaled pixels, before a click is a drag.
const CLICK_DISTANCE: f32 = 4.0;

#[derive(Clone, Debug, PartialEq)]
pub enum Key {
    Text(String),
    Enter,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    Escape,
    /// Browser commands, whatever keys they are bound to.
    Back,
    Forward,
    Reload,
    EditAddress,
    SelectAll,
    /// Puts the selected text into `Browser::copied`.
    Copy,
    Cut,
    Paste(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pointer {
    Default,
    Hand,
    Text,
}

/// Where the keyboard input goes.
enum Focus {
    Page,
    Address(Editor),
    /// A form control. Only text fields use the editor.
    Control(NodeId, Editor),
}

/// A step in the history.
#[allow(clippy::large_enum_variant)] // There are only a few of them.
enum Entry {
    Page(Page),
    /// A different position on the page that is current when this is reached.
    Position(Url, f32),
}

/// What moving the mouse does while its button is down.
#[derive(Clone, Copy)]
enum Drag {
    Nothing,
    /// Moves the scroll bar, held this far from the top of its thumb.
    ScrollBar(f32),
    /// Selects text on the page. Without a drag, `clicked` is clicked.
    Page {
        clicked: Option<NodeId>,
    },
    /// Selects text in the focused field.
    Field {
        select_all: bool,
    },
}

/// The last time the mouse button was pressed.
struct Press {
    at: (f32, f32),
    time: Instant,
    /// 1, 2 or 3 for a single, double or triple click.
    count: u8,
    /// Whether it has turned into a drag.
    moved: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Navigation {
    New,
    Reload,
}

struct Loading {
    id: u64,
    url: Url,
    navigation: Navigation,
}

pub struct Browser {
    fonts: Fonts,
    page: Page,
    back: Vec<Entry>,
    forward: Vec<Entry>,
    focus: Focus,
    loading: Option<Loading>,
    last_id: u64,
    /// Starts loading in the background; `loaded` must be called with the id.
    load: Box<dyn Fn(u64, Request)>,
    width: usize,
    height: usize,
    scale: f32,
    mouse: (f32, f32),
    drag: Drag,
    last_press: Option<Press>,
    /// Selected text on the page. Fields keep their own selection.
    selection: Option<Selection>,
    /// The link under the mouse.
    hovered: Option<String>,
    /// Whether the Shift key is down.
    pub shift: bool,
    /// Text for the caller to put on the clipboard.
    pub copied: Option<String>,
    pub needs_redraw: bool,
}

impl Browser {
    pub fn new(load: impl Fn(u64, Request) + 'static) -> Browser {
        let url = Url::parse("about:start").expect("valid URL");
        Browser {
            fonts: Fonts::default(),
            page: Page::from_html(url, START_PAGE),
            back: Vec::new(),
            forward: Vec::new(),
            focus: Focus::Page,
            loading: None,
            last_id: 0,
            load: Box::new(load),
            width: 800,
            height: 600,
            scale: 1.0,
            mouse: (0.0, 0.0),
            drag: Drag::Nothing,
            last_press: None,
            selection: None,
            hovered: None,
            shift: false,
            copied: None,
            needs_redraw: true,
        }
    }

    pub fn page(&self) -> &Page {
        &self.page
    }

    pub fn is_loading(&self) -> bool {
        self.loading.is_some()
    }

    pub fn window_title(&self) -> String {
        match self.page.title.as_str() {
            "" => format!("{} - Thistle", self.page.url),
            title => format!("{title} - Thistle"),
        }
    }

    pub fn pointer(&self) -> Pointer {
        let (x, y) = self.mouse;
        if self.hovered.is_some() {
            return Pointer::Hand;
        }
        let node = self.hit(x, y);
        match node.and_then(|n| form::control(&self.page.doc, n)) {
            Some(control) if control.is_editable() => Pointer::Text,
            Some(_) => Pointer::Hand,
            None if self.address_rect().contains(x, y) => Pointer::Text,
            None if node.is_some_and(|n| self.page.doc.text_span(n).is_some()) => Pointer::Text,
            None => Pointer::Default,
        }
    }

    // Navigation

    /// Opens what was typed into the address bar.
    pub fn open(&mut self, input: &str) {
        let input = input.trim();
        let url = Url::parse(input).ok().filter(|u| u.is_http());
        match url.ok_or(()).or_else(|()| Url::parse(&format!("https://{input}"))) {
            Ok(url) => self.navigate(Request::get(url), Navigation::New),
            Err(_) => {
                // Not an address, so look it up.
                let mut url = Url::parse("https://en.wikipedia.org/w/index.php").expect("valid URL");
                url.query = Some(crate::url::form_encode([("search", input)]));
                self.navigate(Request::get(url), Navigation::New);
            }
        }
    }

    fn navigate(&mut self, request: Request, navigation: Navigation) {
        self.needs_redraw = true;
        self.focus = Focus::Page;
        let url = request.url.clone();
        let is_jump = url.fragment.is_some() && request.body.is_none() && url.same_document(&self.page.url);
        if navigation == Navigation::New && is_jump {
            let previous = std::mem::replace(&mut self.page.url, url);
            self.remember(Entry::Position(previous, self.page.scroll));
            self.loading = None;
            self.scroll_to_fragment();
            return;
        }
        self.last_id += 1;
        self.loading = Some(Loading { id: self.last_id, url, navigation });
        (self.load)(self.last_id, request);
    }

    /// Shows a page that has arrived, unless the user has moved on since.
    pub fn loaded(&mut self, id: u64, page: Page) {
        let Some(loading) = self.loading.take_if(|l| l.id == id) else { return };
        let mut old = std::mem::replace(&mut self.page, page);
        self.page_changed();
        if loading.navigation == Navigation::Reload {
            self.page.scroll = old.scroll;
            self.scroll_by(0.0);
        } else {
            old.drop_layout();
            self.remember(Entry::Page(old));
            self.scroll_to_fragment();
        }
    }

    fn page_changed(&mut self) {
        self.drag = Drag::Nothing;
        self.last_press = None;
        // Someone typing an address is not done with it yet.
        if matches!(self.focus, Focus::Control(..)) {
            self.focus = Focus::Page;
        }
        self.relayout();
    }

    fn remember(&mut self, entry: Entry) {
        self.forward.clear();
        self.back.push(entry);
        if self.back.len() > MAX_HISTORY {
            self.back.remove(0);
        }
    }

    fn go(&mut self, forward: bool) {
        let (from, to) = match forward {
            true => (&mut self.forward, &mut self.back),
            false => (&mut self.back, &mut self.forward),
        };
        let Some(entry) = from.pop() else { return };
        self.loading = None;
        self.focus = Focus::Page;
        match entry {
            Entry::Position(url, scroll) => {
                let old_url = std::mem::replace(&mut self.page.url, url);
                to.push(Entry::Position(old_url, self.page.scroll));
                self.page.scroll = scroll;
                self.scroll_by(0.0);
            }
            Entry::Page(page) => {
                let mut old = std::mem::replace(&mut self.page, page);
                old.drop_layout();
                to.push(Entry::Page(old));
                self.page_changed();
            }
        }
    }

    fn reload(&mut self) {
        if self.page.url.is_http() {
            self.navigate(Request::get(self.page.url.clone()), Navigation::Reload);
        }
    }

    fn follow(&mut self, href: &str) {
        // Links to other schemes, such as javascript: or mailto:, do nothing.
        if let Ok(url) = self.page.resolve(href)
            && url.is_http()
        {
            self.navigate(Request::get(url), Navigation::New);
        }
    }

    // Geometry and scrolling

    pub fn resize(&mut self, width: usize, height: usize, scale: f32) {
        if (self.width, self.height, self.scale) != (width, height, scale) {
            // Keep the same part of the page in view.
            let progress = self.page.scroll / self.content_height().max(1.0);
            let reflow = self.width != width || self.scale != scale;
            (self.width, self.height, self.scale) = (width, height, scale);
            if reflow {
                self.page.drop_layout();
                self.relayout();
                self.page.scroll = progress * self.content_height();
            }
            self.scroll_by(0.0);
        }
    }

    fn relayout(&mut self) {
        let width = self.width as f32 - SCROLLBAR * self.scale;
        self.page.layout(&mut self.fonts, width, self.scale);
        self.selection = None;
        self.scroll_by(0.0);
    }

    fn view(&self) -> Rect {
        let top = TOOLBAR * self.scale;
        Rect::new(0.0, top, self.width as f32, (self.height as f32 - top).max(0.0))
    }

    fn address_rect(&self) -> Rect {
        let s = self.scale;
        let left = 3.0 * BUTTON * s + 6.0 * s;
        Rect::new(left, 6.0 * s, self.width as f32 - left - 6.0 * s, (TOOLBAR - 12.0) * s)
    }

    fn content_height(&self) -> f32 {
        self.page.current_layout().map_or(0.0, |l| l.height)
    }

    /// The scroll bar's thumb, unless everything fits.
    fn thumb(&self) -> Option<Rect> {
        let (view, content) = (self.view(), self.content_height());
        let width = SCROLLBAR * self.scale;
        let height = (view.h * view.h / content).max(24.0 * self.scale);
        let progress = self.page.scroll / (content - view.h);
        let y = view.y + (view.h - height) * progress;
        (content > view.h).then(|| Rect::new(view.w - width, y, width, height))
    }

    pub fn scroll_by(&mut self, distance: f32) {
        let max = (self.content_height() - self.view().h).max(0.0);
        self.page.scroll = (self.page.scroll + distance).clamp(0.0, max).round();
        self.update_hover();
        self.needs_redraw = true;
    }

    /// Scrolls by a number of mouse wheel notches or lines.
    pub fn wheel(&mut self, lines: f32) {
        self.scroll_by(lines * LINE_SCROLL * self.scale);
    }

    fn scroll_to_fragment(&mut self) {
        if let Some(y) = self.page.fragment_position() {
            self.page.scroll = y;
        }
        self.scroll_by(0.0);
    }

    fn hit(&self, x: f32, y: f32) -> Option<NodeId> {
        let view = self.view();
        if !view.contains(x, y) {
            return None;
        }
        self.page.current_layout()?.hit(x, y - view.y + self.page.scroll)
    }

    // Input

    fn update_hover(&mut self) {
        let link = self.hit(self.mouse.0, self.mouse.1).and_then(|n| self.page.link_at(n));
        let link = link.and_then(|href| self.page.resolve(href).ok()).map(|url| url.to_string());
        if link != self.hovered {
            self.hovered = link;
            self.needs_redraw = true;
        }
    }

    pub fn mouse_moved(&mut self, x: f32, y: f32) {
        self.mouse = (x, y);
        if let Some(press) = &mut self.last_press {
            let distance = (x - press.at.0).abs().max((y - press.at.1).abs());
            press.moved |= distance > CLICK_DISTANCE * self.scale;
        }
        match self.drag {
            Drag::Nothing => self.update_hover(),
            Drag::ScrollBar(grip) => {
                let Some(thumb) = self.thumb() else { return };
                let view = self.view();
                let progress = (y - grip - view.y) / (view.h - thumb.h).max(1.0);
                self.page.scroll = progress * (self.content_height() - view.h);
                self.scroll_by(0.0);
            }
            Drag::Page { .. } | Drag::Field { .. } if !self.is_dragging() => {}
            Drag::Page { .. } => {
                // Past the edge, scroll by how far past it the mouse is.
                let view = self.view();
                self.scroll_by((y - view.y).min(0.0) + (y - view.y - view.h).max(0.0));
                self.select_to_mouse();
            }
            Drag::Field { .. } => self.move_cursor_to_mouse(true),
        }
    }

    fn is_dragging(&self) -> bool {
        self.last_press.as_ref().is_some_and(|p| p.moved)
    }

    pub fn mouse_released(&mut self) {
        let drag = std::mem::replace(&mut self.drag, Drag::Nothing);
        match drag {
            Drag::Page { clicked: Some(node) } if !self.is_dragging() => self.click(node),
            Drag::Field { select_all: true } if !self.is_dragging() => {
                if let Focus::Address(editor) = &mut self.focus {
                    editor.select_all();
                    self.needs_redraw = true;
                }
            }
            _ => {}
        }
        self.update_hover();
    }

    /// Records a press and returns whether it is a single, double or triple click.
    fn count_clicks(&mut self) -> u8 {
        let (at, now) = (self.mouse, Instant::now());
        let repeated = self.last_press.take().filter(|p| {
            let near = (at.0 - p.at.0).abs().max((at.1 - p.at.1).abs()) <= CLICK_DISTANCE * self.scale;
            near && !p.moved && now - p.time < DOUBLE_CLICK_TIME
        });
        let count = repeated.map_or(1, |p| p.count % 3 + 1);
        self.last_press = Some(Press { at, time: now, count, moved: false });
        count
    }

    pub fn mouse_pressed(&mut self) {
        let (x, y) = self.mouse;
        let clicks = self.count_clicks();
        self.needs_redraw = true;
        if y < self.view().y {
            if self.address_rect().contains(x, y) {
                let was_focused = matches!(self.focus, Focus::Address(_));
                self.edit_address();
                self.press_field(clicks, was_focused);
                // The first click selects everything, unless it becomes a drag.
                self.drag = Drag::Field { select_all: !was_focused };
                return;
            }
            self.focus = Focus::Page;
            match (x / (BUTTON * self.scale)) as usize {
                0 => self.go(false),
                1 => self.go(true),
                2 => self.reload(),
                _ => {}
            }
            return;
        }
        if let Some(thumb) = self.thumb()
            && x >= thumb.x
        {
            if thumb.contains(x, y) {
                self.drag = Drag::ScrollBar(y - thumb.y);
            } else {
                self.scroll_by(self.view().h * if y < thumb.y { -0.9 } else { 0.9 });
            }
            return;
        }
        let node = self.hit(x, y);
        if let Some(id) = node
            && let Some(control) = form::control(&self.page.doc, id)
        {
            self.selection = None;
            let was_focused = matches!(self.focus, Focus::Control(focused, _) if focused == id);
            if !was_focused {
                self.focus = Focus::Page;
                self.activate(id);
            } else if !control.is_editable() {
                self.activate(id);
            }
            if control.is_editable() && matches!(self.focus, Focus::Control(..)) {
                self.press_field(clicks, was_focused);
                self.drag = Drag::Field { select_all: false };
            }
            return;
        }
        self.focus = Focus::Page;
        self.press_page(clicks, node);
    }

    /// Starts selecting text on the page.
    fn press_page(&mut self, clicks: u8, node: Option<NodeId>) {
        // Only the first of several clicks follows a link.
        self.drag = Drag::Page { clicked: node.filter(|_| clicks == 1 && !self.shift) };
        if self.shift && self.selection.is_some() {
            self.select_to_mouse();
            return;
        }
        let at = self.position_at_mouse();
        let (Some(at), Some(layout)) = (at, self.page.current_layout()) else { return };
        self.selection = match clicks {
            1 => Some(Selection { anchor: at, focus: at }),
            2 => Selection::word(layout, &self.page.doc, at),
            _ => Selection::paragraph(layout, at),
        };
    }

    fn position_at_mouse(&mut self) -> Option<Position> {
        let ((x, y), view) = (self.mouse, self.view());
        let y = y.clamp(view.y, view.y + view.h) - view.y + self.page.scroll;
        Position::at(self.page.current_layout()?, &self.page.doc, &mut self.fonts, x, y)
    }

    fn select_to_mouse(&mut self) {
        let position = self.position_at_mouse();
        if let (Some(selection), Some(position)) = (&mut self.selection, position) {
            selection.focus = position;
            self.needs_redraw = true;
        }
    }

    /// Places the cursor in the focused field.
    fn press_field(&mut self, clicks: u8, was_focused: bool) {
        self.move_cursor_to_mouse(self.shift && was_focused);
        if let Focus::Address(editor) | Focus::Control(_, editor) = &mut self.focus {
            match clicks {
                2 => editor.select(word_at(&editor.text, editor.cursor)),
                3 => editor.select_all(),
                _ => {}
            }
        }
    }

    fn move_cursor_to_mouse(&mut self, extend: bool) {
        let Some(field) = self.focused_field() else { return };
        if let Focus::Address(editor) | Focus::Control(_, editor) = &mut self.focus {
            let offset = field.offset_at(&mut self.fonts, editor, self.mouse.0, self.mouse.1);
            editor.move_to(offset, extend);
            self.needs_redraw = true;
        }
    }

    /// Where the text field with the focus is, if there is one.
    fn focused_field(&self) -> Option<Field> {
        match &self.focus {
            Focus::Page => None,
            Focus::Address(_) => Some(self.address_field()),
            Focus::Control(id, _) => {
                let item = self.page.current_layout()?.items.iter().find(|i| i.node == *id)?;
                let ItemKind::Control(control) = item.kind else { return None };
                let y = item.rect.y + self.view().y - self.page.scroll;
                control.is_editable().then(|| control_field(control, Rect { y, ..item.rect }, self.scale))
            }
        }
    }

    fn address_field(&self) -> Field {
        let (rect, scale) = (self.address_rect(), self.scale);
        Field { rect, size: FONT_SIZE * scale, scale, multiline: false, password: false }
    }

    /// Puts the selected text into `copied`. Returns whether there was any.
    fn copy(&mut self) -> bool {
        let field = match &self.focus {
            Focus::Address(editor) => Some(editor),
            Focus::Control(id, editor) => {
                // Copying a password would reveal it.
                if form::control(&self.page.doc, *id) == Some(Control::Password) {
                    return false;
                }
                Some(editor)
            }
            Focus::Page => None,
        };
        let text = match (field, self.selection, self.page.current_layout()) {
            (Some(editor), ..) => editor.text[editor.selection()].to_string(),
            (None, Some(selection), Some(layout)) => selection.text(layout, &self.page.doc),
            _ => return false,
        };
        // An empty selection leaves the clipboard alone.
        if text.is_empty() {
            return false;
        }
        self.copied = Some(text);
        true
    }

    fn edit_address(&mut self) {
        if !matches!(self.focus, Focus::Address(_)) {
            let mut editor = Editor::new(self.shown_url());
            editor.select_all();
            self.focus = Focus::Address(editor);
            self.selection = None;
        }
    }

    fn shown_url(&self) -> String {
        let url = self.loading.as_ref().map_or(&self.page.url, |l| &l.url);
        if url.is_http() { url.to_string() } else { String::new() }
    }

    fn click(&mut self, node: NodeId) {
        let doc = &self.page.doc;
        // The innermost control, link or label counts.
        let is_target = |n: &NodeId| match doc.tag(*n) {
            "a" => doc.attr(*n, "href").is_some(),
            "label" => true,
            _ => form::control(doc, *n).is_some(),
        };
        let Some(target) = doc.ancestors(node).find(is_target) else { return };
        match doc.tag(target) {
            "a" => {
                let href = doc.attr(target, "href").unwrap_or_default().to_string();
                self.follow(&href);
            }
            "label" => {
                if let Some(control) = form::labelled_control(doc, target) {
                    self.activate(control);
                }
            }
            _ => self.activate(target),
        }
    }

    fn activate(&mut self, id: NodeId) {
        let doc = &mut self.page.doc;
        let Some(control) = form::control(doc, id).filter(|_| !form::is_disabled(doc, id)) else { return };
        match control {
            Control::Submit => self.submit(id),
            Control::Checkbox | Control::Radio => form::toggle(doc, id),
            Control::Text | Control::Password | Control::TextArea => {
                self.focus = Focus::Control(id, Editor::new(form::value(doc, id)));
            }
            Control::Select => self.focus = Focus::Control(id, Editor::default()),
            Control::Button | Control::Hidden => {}
        }
    }

    fn submit(&mut self, id: NodeId) {
        if let Some(request) = form::submit(&self.page.doc, &self.page.base(), id) {
            self.navigate(request, Navigation::New);
        }
    }

    pub fn key(&mut self, key: Key) {
        self.needs_redraw = true;
        match key {
            Key::Back => return self.go(false),
            Key::Forward => return self.go(true),
            Key::Reload => return self.reload(),
            Key::EditAddress => {
                self.focus = Focus::Page;
                return self.edit_address();
            }
            Key::Escape => {
                self.focus = Focus::Page;
                self.loading = None;
                return;
            }
            Key::Copy => {
                self.copy();
                return;
            }
            // Cutting is copying and then deleting the selection.
            Key::Cut => {
                let in_field = self.focused_field().is_some();
                return if in_field && self.copy() {
                    self.key(Key::Delete)
                };
            }
            Key::Paste(text) => {
                let multiline = match self.focused_field() {
                    Some(field) => field.multiline,
                    None => return,
                };
                let text = text.replace("\r\n", "\n");
                let text = if multiline { text } else { text.replace(['\n', '\r'], "") };
                return self.key(Key::Text(text));
            }
            _ => {}
        }
        let shift = self.shift;
        match &mut self.focus {
            Focus::Address(editor) => match key {
                Key::Enter => {
                    let input = editor.text.clone();
                    if !input.trim().is_empty() {
                        self.open(&input);
                    }
                }
                key => _ = editor.key(&key, shift),
            },
            Focus::Control(id, editor) => {
                let id = *id;
                let control = form::control(&self.page.doc, id);
                match key {
                    _ if control == Some(Control::Select) => self.select_key(id, &key),
                    Key::Enter if control == Some(Control::TextArea) => {
                        editor.key(&Key::Text("\n".into()), shift);
                        self.page.doc.values.insert(id, editor.text.clone());
                    }
                    Key::Enter => self.submit(id),
                    key => {
                        if editor.key(&key, shift) {
                            self.page.doc.values.insert(id, editor.text.clone());
                        }
                    }
                }
            }
            Focus::Page => {
                let page = self.view().h * 0.9;
                match key {
                    Key::Up => self.wheel(-1.0),
                    Key::Down => self.wheel(1.0),
                    Key::PageUp => self.scroll_by(-page),
                    Key::PageDown => self.scroll_by(page),
                    Key::Text(text) if text == " " => self.scroll_by(page),
                    Key::Home => self.scroll_by(-f32::MAX),
                    Key::End => self.scroll_by(f32::MAX),
                    Key::Backspace => self.go(false),
                    Key::SelectAll => self.selection = self.page.current_layout().and_then(Selection::all),
                    _ => {}
                }
            }
        }
    }

    /// Arrow keys step through a select box; letters jump to an option.
    fn select_key(&mut self, id: NodeId, key: &Key) {
        let doc = &mut self.page.doc;
        let options = form::options(doc, id);
        let selected = form::selected_option(doc, id);
        let Some(current) = options.iter().position(|o| Some(*o) == selected) else { return };
        let target = match key {
            Key::Enter => return self.submit(id),
            Key::Up => current.saturating_sub(1),
            Key::Down => (current + 1).min(options.len() - 1),
            Key::Home => 0,
            Key::End => options.len() - 1,
            Key::Text(text) => {
                let prefix = text.to_lowercase();
                let matches = |i: &usize| doc.text_content(options[*i]).to_lowercase().starts_with(&prefix);
                // Start after the current one, so repeated presses move on.
                (current + 1..options.len()).chain(0..=current).find(matches).unwrap_or(current)
            }
            _ => current,
        };
        form::choose_option(doc, id, options[target]);
    }

    // Drawing

    /// Draws everything into a buffer of `width * height` pixels.
    pub fn draw(&mut self, pixels: &mut [u32]) {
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
        let view = self.view();
        canvas.set_clip(view);
        canvas.fill(view, WHITE);
        let offset = view.y - self.page.scroll;
        let items = self.page.current_layout().map_or(&[][..], |l| &l.items);
        for (i, item) in items.iter().enumerate() {
            let y = item.rect.y + offset;
            if y < view.y + view.h && y + item.rect.h > view.y {
                let rect = Rect { y, ..item.rect };
                if let Some(range) = self.selection.and_then(|s| s.range_in(i, item))
                    && let ItemKind::Text { text: Text::Document(span), size, face, .. } = item.kind
                {
                    let text = &self.page.doc.str(span);
                    let left = self.fonts.width(face, size, &text[..range.start]);
                    let w = self.fonts.width(face, size, &text[range]);
                    canvas.fill(Rect { x: rect.x + left, w, ..rect }, SELECTION);
                }
                draw_item(&mut canvas, &mut self.fonts, &self.page, &self.focus, self.scale, view, item, rect);
            }
        }
        if let Some(thumb) = self.thumb() {
            canvas.fill(Rect { y: view.y, h: view.h, ..thumb }, CHROME);
            canvas.fill(thumb.inset(2.0 * self.scale), FAINT);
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
            let x = (i as f32 + 0.5) * BUTTON * s - self.fonts.width(Face::Regular, size, icon) / 2.0;
            let color = if enabled { TEXT } else { FAINT };
            canvas.text(&mut self.fonts, (x, 27.0 * s), Face::Regular, size, color, icon);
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
        let width = self.fonts.width(Face::Regular, size, &status) + 12.0 * s;
        let height = 20.0 * s;
        let rect = Rect::new(0.0, self.height as f32 - height, width.min(self.width as f32), height);
        canvas.set_clip(rect);
        canvas.fill(rect, CHROME);
        canvas.border(rect, s, FAINT);
        let at = (6.0 * s, rect.y + 14.0 * s);
        canvas.text(&mut self.fonts, at, Face::Regular, size, TEXT, &status);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_item(
    canvas: &mut Canvas,
    fonts: &mut Fonts,
    page: &Page,
    focus: &Focus,
    scale: f32,
    view: Rect,
    item: &Item,
    rect: Rect,
) {
    let line = scale.max(1.0).round();
    match item.kind {
        ItemKind::Frame => canvas.border(rect, line, FAINT),
        ItemKind::Text { text, size, color, face, underline, strike } => {
            let number;
            let text = match text {
                Text::Document(span) => page.doc.str(span),
                Text::Static(text) => text,
                Text::Number(n) => {
                    number = format!("{n}.");
                    &number
                }
            };
            let baseline = rect.y + ASCENT * size;
            canvas.text(fonts, (rect.x, baseline), face, size, color, text);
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
                    let field = control_field(control, rect, scale);
                    field.draw(canvas, fonts, view, &FIELD_COLORS, &value, editor);
                    if let (true, Some(hint)) = (value.is_empty(), doc.attr(item.node, "placeholder")) {
                        let at = (rect.x + 6.0 * scale, baseline(rect, size));
                        canvas.text(fonts, at, Face::Regular, size, FAINT, hint);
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
                    canvas.text(fonts, (rect.x + 0.6 * size, y), Face::Regular, size, color, &label);
                    if control == Control::Select {
                        canvas.text(fonts, (rect.x + rect.w - 1.2 * size, y), Face::Regular, size, color, "▾");
                    }
                }
            }
        }
    }
}

/// Centres a line of text vertically.
fn baseline(rect: Rect, size: f32) -> f32 {
    rect.y + (rect.h - (ASCENT + DESCENT) * size) / 2.0 + ASCENT * size
}

/// Describes an editable control. `rect` is where it is in the window.
fn control_field(control: Control, rect: Rect, scale: f32) -> Field {
    let multiline = control == Control::TextArea;
    let size = if multiline { 16.0 * scale } else { rect.h / 1.7 };
    Field { rect, size, scale, multiline, password: control == Control::Password }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    struct Test {
        browser: Browser,
        requests: Rc<RefCell<Vec<(u64, Request)>>>,
    }

    impl Test {
        fn new() -> Test {
            let requests = Rc::new(RefCell::new(Vec::new()));
            let log = requests.clone();
            let mut browser = Browser::new(move |id, request| log.borrow_mut().push((id, request)));
            browser.resize(400, 300, 1.0);
            Test { browser, requests }
        }

        /// Answers the last request.
        fn respond(&mut self, html: &str) -> String {
            let (id, request) = self.requests.borrow().last().unwrap().clone();
            self.browser.loaded(id, Page::from_html(request.url.clone(), html));
            self.browser.draw(&mut vec![0; 400 * 300]);
            request.url.to_string()
        }

        fn click_on(&mut self, attr: &str, value: &str) {
            let page = &self.browser.page;
            let layout = page.current_layout().unwrap();
            let is_target = |i: &&Item| page.doc.ancestors(i.node).any(|n| page.doc.attr(n, attr) == Some(value));
            let rect = layout.items.iter().find(is_target).unwrap().rect;
            let y = rect.y + 3.0 + TOOLBAR - page.scroll;
            self.browser.mouse_moved(rect.x + 3.0, y);
            self.browser.mouse_pressed();
            self.browser.mouse_released();
        }

        fn type_text(&mut self, text: &str) {
            text.chars().for_each(|c| self.browser.key(Key::Text(c.into())));
        }
    }

    #[test]
    fn address_bar() {
        let mut t = Test::new();
        for (input, url) in [
            ("wikipedia.com", "https://wikipedia.com/"),
            ("http://localhost:1/x", "http://localhost:1/x"),
            ("localhost:8000", "https://localhost:8000/"),
            ("two words", "https://en.wikipedia.org/w/index.php?search=two+words"),
        ] {
            t.browser.key(Key::EditAddress);
            t.type_text(input);
            t.browser.key(Key::Enter);
            assert_eq!(t.respond(""), url);
        }
    }

    #[test]
    fn links_history_and_fragments() {
        let mut t = Test::new();
        t.browser.open("http://a/1");
        let long = "<p>x".repeat(50);
        t.respond(&format!("<title>One</title><a href=#end>end</a> <a href='2?q'>two</a>{long}<p id=end>end{long}"));
        t.click_on("href", "#end");
        assert_eq!(t.requests.borrow().len(), 1, "no request for a fragment");
        let scroll = t.browser.page.scroll;
        assert!(scroll > 1000.0);
        t.browser.key(Key::Back);
        assert_eq!((t.browser.page.scroll, t.browser.page.url.to_string()), (0.0, "http://a/1".into()));
        t.browser.key(Key::Forward);
        assert_eq!(t.browser.page.scroll, scroll);
        t.browser.key(Key::Home);
        t.click_on("href", "2?q");
        assert_eq!(t.browser.hovered.as_deref(), Some("http://a/2?q"));
        assert_eq!(t.browser.window_title(), "One - Thistle");
        assert_eq!(t.respond("<title>Two</title>"), "http://a/2?q");
        assert_eq!(t.browser.window_title(), "Two - Thistle");
        t.browser.key(Key::Back);
        assert_eq!(t.browser.window_title(), "One - Thistle");
        t.browser.key(Key::Back);
        t.browser.key(Key::Back);
        assert_eq!(t.browser.window_title(), "New tab - Thistle");
        t.browser.key(Key::Forward);
        assert_eq!(t.browser.window_title(), "One - Thistle");
    }

    #[test]
    fn search_form() {
        let mut t = Test::new();
        t.browser.open("https://www.wikipedia.org/");
        t.respond(
            "<form action=//www.wikipedia.org/search-redirect.php><input type=hidden name=family value=wikipedia>
             <label for=q>Search</label><input id=q name=search type=search>
             <select name=language><option value=de>Deutsch<option value=en selected>English</select>
             <button type=submit><i>Search</i></button></form>",
        );
        t.click_on("for", "q");
        t.type_text("rust lang");
        t.click_on("name", "language");
        t.type_text("d");
        t.click_on("type", "submit");
        let url = "https://www.wikipedia.org/search-redirect.php?family=wikipedia&search=rust+lang&language=de";
        assert_eq!(t.respond("<input name=q autofocus>"), url);
        t.browser.key(Key::Back);
        t.click_on("id", "q");
        t.browser.key(Key::End);
        t.browser.key(Key::Backspace);
        t.browser.key(Key::Enter);
        assert!(t.respond("").contains("search=rust+lan&"), "form state survives going back");
    }

    #[test]
    fn copy_and_paste_in_fields() {
        let mut t = Test::new();
        t.browser.open("a.example");
        t.respond("<input id=a><input id=p type=password><textarea id=t></textarea>");
        t.click_on("id", "a");
        t.browser.key(Key::Paste("one\r\ntwo".into()));
        t.browser.key(Key::SelectAll);
        t.browser.key(Key::Cut);
        assert_eq!(t.browser.copied.take().as_deref(), Some("onetwo"));
        t.browser.key(Key::Copy);
        assert_eq!(t.browser.copied, None, "nothing is selected");
        t.click_on("id", "t");
        t.browser.key(Key::Paste("one\r\ntwo".into()));
        assert!(t.browser.page.doc.values.values().any(|v| v == "one\ntwo"));
        t.click_on("id", "p");
        t.type_text("secret");
        t.browser.key(Key::SelectAll);
        t.browser.key(Key::Copy);
        t.browser.key(Key::Cut);
        assert_eq!(t.browser.copied, None);

        t.browser.mouse_moved(200.0, 20.0);
        t.browser.mouse_pressed();
        t.browser.mouse_released();
        t.browser.key(Key::Copy);
        assert_eq!(t.browser.copied.take().as_deref(), Some("https://a.example/"));
        t.browser.key(Key::Paste("b.example\n".into()));
        t.browser.key(Key::Enter);
        assert_eq!(t.respond(""), "https://b.example/");
    }

    #[test]
    fn selecting_on_a_page() {
        let mut t = Test::new();
        t.browser.open("a.example");
        let more = "<p>more".repeat(50);
        t.respond(&format!("<p id=a>one two <a href=x>link</a></p><p id=b>last</p>{more}"));
        // Dragging across a link selects it and does not follow it.
        t.browser.mouse_moved(300.0, TOOLBAR + 30.0);
        t.browser.mouse_pressed();
        t.browser.mouse_moved(0.0, TOOLBAR + 30.0);
        t.browser.mouse_released();
        t.browser.key(Key::Copy);
        assert_eq!(t.browser.copied.take().as_deref(), Some("one two link"));
        // Dragging that starts on a link does not follow it either.
        t.browser.mouse_moved(80.0, TOOLBAR + 30.0);
        t.browser.mouse_pressed();
        t.browser.mouse_moved(80.0, 400.0);
        assert!(t.browser.page.scroll > 0.0, "scrolls at the edge");
        t.browser.mouse_released();
        assert_eq!(t.requests.borrow().len(), 1);
        t.browser.draw(&mut vec![0; 400 * 300]);

        t.browser.key(Key::Home);
        t.browser.mouse_moved(15.0, TOOLBAR + 30.0);
        for expected in ["one", "one two link"] {
            t.browser.mouse_pressed();
            t.browser.mouse_released();
            t.browser.mouse_pressed();
            t.browser.mouse_released();
            t.browser.key(Key::Copy);
            assert_eq!(t.browser.copied.take().as_deref(), Some(expected));
            t.browser.last_press.as_mut().unwrap().count = 1;
        }
    }

    #[test]
    fn stale_responses_are_ignored() {
        let mut t = Test::new();
        t.browser.open("a.example");
        t.browser.open("b.example");
        let page = |title: &str| Page::from_html(Url::parse("http://x/").unwrap(), &format!("<title>{title}</title>"));
        t.browser.loaded(1, page("a"));
        assert!(t.browser.is_loading());
        t.browser.loaded(2, page("b"));
        assert_eq!(t.browser.page.title, "b");
        t.browser.key(Key::Reload);
        t.browser.key(Key::Escape);
        t.browser.loaded(3, page("c"));
        assert_eq!(t.browser.page.title, "b");
    }

    #[test]
    fn scroll_bar_and_tiny_windows() {
        let mut t = Test::new();
        t.browser.open("a.example");
        t.respond(&"<p>x<input type=password value=abc><textarea>a\nb</textarea><hr>".repeat(100));
        let thumb = t.browser.thumb().unwrap();
        t.browser.mouse_moved(thumb.x + 1.0, thumb.y + 1.0);
        t.browser.mouse_pressed();
        t.browser.mouse_moved(0.0, 1e6);
        t.browser.mouse_released();
        let bottom = t.browser.content_height() - t.browser.view().h;
        assert_eq!(t.browser.page.scroll, bottom.round());
        for (width, height) in [(1, 1), (30, 45), (0, 0), (2000, 50)] {
            t.browser.resize(width, height, 1.5);
            t.browser.draw(&mut vec![0; width * height]);
        }
    }
}
