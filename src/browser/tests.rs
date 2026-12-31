use super::*;
use crate::layout::Item;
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

#[test]
fn opening_details_and_checkbox_styles() {
    let mut t = Test::new();
    t.browser.open("a.example");
    let html = "<details><summary id=s>more</summary><p id=p>text</p></details><input type=checkbox id=c><p id=q>q</p>";
    t.respond(html);
    let shown = |t: &Test, id: &str| {
        let page = &t.browser.page;
        let is_target = |i: &Item| page.doc.ancestors(i.node).any(|n| page.doc.attr(n, "id") == Some(id));
        page.current_layout().unwrap().items.iter().any(is_target)
    };
    assert!(!shown(&t, "p"));
    t.click_on("id", "s");
    assert!(shown(&t, "p"));

    let rules = crate::css::Stylesheet::parse("#c:checked ~ #q {display: none}");
    t.browser.page.sheets.push(crate::style::Sheet { rules: rules.into(), media: Vec::new() });
    t.browser.mouse_moved(0.0, 299.0);
    t.click_on("id", "c");
    assert!(shown(&t, "p") && !shown(&t, "q"));
}
