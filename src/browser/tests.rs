use super::*;
use crate::image::Image;
use crate::layout::Item;
use std::cell::RefCell;
use std::rc::Rc;

struct Test {
    browser: Browser,
    requests: Rc<RefCell<Vec<(u64, Request)>>>,
    /// Tasks for images.
    tasks: Rc<RefCell<Vec<(u64, Cancel, Task)>>>,
}

impl Test {
    fn new() -> Test {
        let requests = Rc::new(RefCell::new(Vec::new()));
        let tasks = Rc::new(RefCell::new(Vec::new()));
        let (log, task_log) = (requests.clone(), tasks.clone());
        let mut browser = Browser::new(move |id, cancel, task| match task {
            Task::Page(request) => log.borrow_mut().push((id, request)),
            task => task_log.borrow_mut().push((id, cancel, task)),
        });
        browser.resize(400, 300, 1.0);
        Test { browser, requests, tasks }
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

impl Test {
    /// Does what the browser asked for, with SVG files of 20 * 100 pixels.
    /// Returns what it was.
    fn work(&mut self) -> Vec<String> {
        let tasks = std::mem::take(&mut *self.tasks.borrow_mut());
        let mut log = Vec::new();
        for (id, cancel, task) in tasks {
            assert!(!cancel.is_cancelled());
            let event = match task {
                Task::Image(image, request) => {
                    log.push(format!("load {}", request.url.path));
                    let svg = b"<svg xmlns='http://www.w3.org/2000/svg' width='20' height='100'/>";
                    let gif = include_bytes!("../../tests/animations/steps.gif");
                    let file = if request.url.path.contains("gif") { &gif[..] } else { svg };
                    let is_there = !request.url.path.contains("missing");
                    Event::Image(image, is_there.then(|| Image::new(file.into()).unwrap()))
                }
                Task::Decode(image, file, size) => {
                    log.push(format!("decode {}x{}", size.0, size.1));
                    Event::Bitmap(image, size, file.decode(size))
                }
                Task::Frame(mut job) => {
                    log.push("frame".into());
                    let frame = job.run();
                    Event::Frame(job, frame)
                }
                Task::Font(_, url) => {
                    log.push(format!("font {url}"));
                    let font = include_bytes!("../../tests/fonts/wide.woff2");
                    let is_there = !url.contains("missing");
                    Event::Font(url, is_there.then(|| crate::font::decode(font.to_vec()).unwrap()))
                }
                Task::Page(_) => unreachable!(),
            };
            self.browser.handle(id, event);
        }
        log
    }

    /// Lets the time pass that is left between two layouts.
    fn wait(&mut self) {
        if let Some(due) = self.browser.wake_at() {
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
            self.browser.tick();
        }
    }

    fn top_of(&self, id: &str) -> f32 {
        let page = &self.browser.page;
        page.current_layout()
            .unwrap()
            .anchor(page.doc.descendants(0).find(|n| page.doc.attr(*n, "id") == Some(id)).unwrap())
            .unwrap()
            - page.scroll
    }
}

#[test]
fn images_load_when_they_come_close() {
    let mut t = Test::new();
    t.browser.open("a.example");
    let space = "<div style=height:5000px></div>";
    t.respond(&format!(
        "<img src=near width=40 height=200><img src=near width=20 height=100>{space}<img src=far width=9 height=9>
         <img src=unsized><img src=lazy loading=lazy>"
    ));
    assert_eq!(t.work(), ["load /near", "load /unsized"]);
    assert_eq!(t.work(), ["decode 40x200"], "once, at the largest size");
    t.wait();
    assert_eq!(t.work(), Vec::<String>::new());
    t.browser.scroll_by(1e9);
    assert_eq!(t.work(), ["load /far", "decode 20x100", "load /lazy"]);
    let bitmaps = (0..4).filter(|i| t.browser.page.images.bitmap(*i).is_some()).count();
    assert_eq!(bitmaps, 1, "the one that is far away is gone");
}

#[test]
fn arriving_images_do_not_move_the_page() {
    let mut t = Test::new();
    t.browser.open("a.example");
    t.respond(&format!(
        "<img src=a><br><img src=missing alt=gone><p>x{}<p id=p>text{}",
        "<br>".repeat(20),
        "<br>".repeat(50)
    ));
    let y = t.top_of("p");
    t.browser.scroll_by(y);
    let before = (t.top_of("p"), t.browser.page.scroll);
    assert_eq!(t.work(), ["load /a", "load /missing"]);
    t.wait();
    assert!((t.top_of("p") - before.0).abs() < 1.0, "only whole pixels");
    assert!(t.browser.page.scroll > before.1 + 70.0, "the image takes space above");
    let page = &t.browser.page;
    let has_text = |i: &Item| page.doc.tag(i.node) == "img" && matches!(i.kind, ItemKind::Text { .. });
    assert!(page.current_layout().unwrap().items.iter().any(has_text), "the description of the missing image");
}

#[test]
fn images_and_history() {
    let mut t = Test::new();
    t.browser.open("a.example");
    t.respond("<img src=a>");
    t.work();
    t.wait();
    t.work();
    assert!(t.browser.page.images.bitmap(0).is_some());
    t.browser.open("b.example");
    t.respond("<img src=b>");
    let stale = t.tasks.borrow_mut().pop().unwrap();
    t.browser.key(Key::Back);
    assert!(stale.1.is_cancelled());
    t.browser.handle(stale.0, Event::Image(0, None));
    assert!(t.browser.page.images.bitmap(0).is_none(), "dropped while it was not shown");
    assert_eq!(t.work(), ["load /a"], "not affected by results for the other page");
    assert_eq!(t.work(), ["decode 20x100"]);
}

#[test]
fn selections_survive_images() {
    let mut t = Test::new();
    t.browser.open("a.example");
    t.respond("<img src=a><p>some text");
    t.browser.key(Key::SelectAll);
    t.work();
    t.wait();
    t.browser.key(Key::Copy);
    assert_eq!(t.browser.copied.as_deref(), Some("some text"));
}

#[test]
fn animations_play_while_they_are_visible() {
    let mut t = Test::new();
    t.browser.open("a.example");
    t.respond("<p>text <img src=gif width=20 height=10> text<img src=gif2 width=20 height=10 style='position:absolute;top:400px'><div style=height:5000px>");
    assert_eq!(t.work(), ["load /gif", "load /gif2"]);
    assert_eq!(t.work(), ["frame", "decode 20x10"], "one is only near the window");
    assert_eq!(t.work(), ["frame"], "the next one is decoded ahead");
    assert_eq!(t.work(), Vec::<String>::new());
    let mut pixels = vec![0; 400 * 300];
    t.browser.draw(&mut pixels);
    assert!(!t.browser.is_damaged());
    let before = pixels.clone();

    let due = t.browser.wake_at().unwrap();
    t.browser.tick();
    assert!(!t.browser.is_damaged(), "too early");
    std::thread::sleep(due.saturating_duration_since(Instant::now()));
    t.browser.tick();
    let damage = t.browser.take_damage().unwrap();
    assert!(damage.len() == 1 && damage[0].w <= 21.0 && damage[0].h <= 11.0, "{damage:?}");
    t.browser.draw_part(&mut pixels, damage[0]);
    let mut all = vec![0; 400 * 300];
    t.browser.draw(&mut all);
    assert!(pixels == all && pixels != before, "drawing a part or everything has the same result");

    assert_eq!(t.work(), ["frame"]);
    assert!(t.browser.wake_at().is_some());
    t.browser.set_hidden(true);
    assert!(t.browser.wake_at().is_none(), "nothing happens in hidden windows");
    t.browser.set_hidden(false);
    t.browser.scroll_by(200.0);
    assert_eq!(t.work(), ["frame"], "of the other one, which is visible now");
    t.browser.scroll_by(1e9);
    assert!(t.browser.wake_at().is_none());
    assert!(t.browser.page.images.bitmap(0).is_none());
}

/// Whatever part is drawn, the result is what is there in a complete drawing.
#[test]
fn parts_match_the_whole() {
    let mut t = Test::new();
    t.browser.open("a.example");
    t.respond(
        "<style>p{background:rgba(200,0,0,.3);border:3px solid rgba(0,9,200,.5);font-size:23px}</style><p>Some <a href=x>long</a>
         text with <input value=field> and <input type=checkbox checked> <img src=svg> and more of it<p>and more<hr><button>B</button>",
    );
    t.work();
    t.work();
    t.browser.key(Key::SelectAll);
    let mut whole = vec![0; 400 * 300];
    t.browser.draw(&mut whole);
    for i in 0..60 {
        let (x, y) = ((i * 53 % 390) as f32, (i * 37 % 290) as f32);
        let mut pixels = vec![0x123456; 400 * 300];
        t.browser.draw_part(&mut pixels, Rect::new(x, y, 1.0 + (i * 7 % 90) as f32, 1.0 + (i * 11 % 60) as f32));
        for (at, pixel) in pixels.iter().enumerate() {
            let is_inside = at % 400 >= x as usize
                && at % 400 < x as usize + 1 + i * 7 % 90
                && at / 400 >= y as usize
                && at / 400 < y as usize + 1 + i * 11 % 60;
            assert_eq!(*pixel, if is_inside { whole[at] } else { 0x123456 }, "part {i}, {} {}", at % 400, at / 400);
        }
    }
}

#[test]
fn web_fonts_replace_others_once_they_are_there() {
    let mut t = Test::new();
    t.browser.open("a.example");
    let css = "@font-face{font-family:w;src:url(missing.woff),url(w.woff2)}
         @font-face{font-family:w;font-weight:700;src:url(unused)} @font-face{font-family:w;src:url(y);unicode-range:U+400}
         p{font-family:w}";
    let (id, request) = t.requests.borrow().last().unwrap().clone();
    let mut page = Page::from_html(request.url, "<p>ab<p>ab");
    let mut rules = crate::css::Stylesheet::parse(css);
    rules.resolve_urls(&Url::parse("https://a.example/x/").unwrap());
    page.sheets = vec![crate::style::Sheet { rules: rules.into(), media: Vec::new() }];
    t.browser.loaded(id, page);
    let width = |t: &Test| t.browser.page.current_layout().unwrap().items[0].rect.w;
    let before = width(&t);
    assert_eq!(t.work(), ["font https://a.example/x/missing.woff"]);
    std::thread::sleep(Duration::from_millis(300));
    t.browser.tick();
    assert_eq!(width(&t), before);
    assert_eq!(t.work(), ["font https://a.example/x/w.woff2"], "the next one in the list");
    std::thread::sleep(Duration::from_millis(300));
    t.browser.tick();
    assert_eq!(width(&t), 2.0 * 2.0 * 16.0, "all letters are two ems wide");
    assert_eq!(t.work(), Vec::<String>::new());
    t.browser.resize(500, 300, 1.0);
    assert_eq!((width(&t), t.work().len()), (64.0, 0), "the font stays");
}

#[test]
fn target_styles_follow_the_fragment() {
    let mut t = Test::new();
    t.browser.open("http://a/1#%C3%A9");
    let css = "b:target{color:#111} p:not(:target) i{color:#222} #hidden{display:none} #hidden:target{display:block}";
    let links = "<a href=#x>1</a> <a href=#hidden>2</a> <a href=#nowhere>3</a><b id=\u{e9}>b</b><p id=x><i>i</i>";
    let long = "<br>".repeat(100);
    let (id, request) = t.requests.borrow().last().unwrap().clone();
    let mut page = Page::from_html(request.url, &format!("{links}{long}<p id=hidden>hidden{long}"));
    page.sheets = vec![crate::style::Sheet { rules: crate::css::Stylesheet::parse(css).into(), media: Vec::new() }];
    t.browser.loaded(id, page);
    let look = |t: &Test| {
        let layout = t.browser.page.current_layout().unwrap();
        let has = |wanted: u32| {
            layout
                .items
                .iter()
                .any(|i| matches!(i.kind, crate::layout::ItemKind::Text { color, .. } if color == wanted))
        };
        (has(0x111111), has(0x222222))
    };
    assert_eq!(look(&t), (true, true));
    t.browser.key(Key::Home);
    t.click_on("href", "#x");
    assert_eq!(look(&t), (false, false));
    t.browser.key(Key::Home);
    // Only there once it is the target.
    t.click_on("href", "#hidden");
    assert_eq!(look(&t), (false, true));
    let scroll = t.browser.page.scroll;
    assert!(scroll > 1000.0);
    t.browser.key(Key::Back);
    assert_eq!((look(&t), t.browser.page.scroll), ((false, false), 0.0));
    t.browser.key(Key::Forward);
    assert_eq!((look(&t), t.browser.page.scroll), ((false, true), scroll));
    t.browser.key(Key::Home);
    t.click_on("href", "#nowhere");
    assert_eq!((look(&t), t.browser.page.scroll), ((false, true), 0.0));
    assert_eq!(t.requests.borrow().len(), 1);
}

#[test]
fn middle_button_scrolls() {
    let mut t = Test::new();
    t.browser.open("http://a/");
    t.respond(&"<p><a href=b>a long link to something</a>".repeat(200));
    let later = |t: &mut Test, ms| {
        let Drag::Autoscroll(_) = t.browser.drag else { return };
        let due = t.browser.next_autoscroll_at().unwrap();
        t.browser.autoscroll(due + Duration::from_millis(ms));
    };
    // A click, which does nothing until the mouse has moved.
    t.browser.mouse_moved(20.0, 150.0);
    t.browser.middle_pressed();
    t.browser.middle_released();
    t.browser.mouse_moved(20.0, 160.0);
    assert!(t.browser.wake_at().is_none() && t.browser.pointer() == Pointer::Scroll);
    t.browser.mouse_moved(20.0, 250.0);
    assert!(t.browser.wake_at().is_some());
    later(&mut t, 0);
    let slow = t.browser.page.scroll;
    assert!(slow > 0.0 && t.browser.hovered.is_none());
    t.browser.mouse_moved(20.0, 290.0);
    later(&mut t, 0);
    assert!(t.browser.page.scroll > 2.0 * slow, "further away is faster");
    // After a break, it goes on from where it was.
    let before = t.browser.page.scroll;
    later(&mut t, 60_000);
    assert!(t.browser.page.scroll < before + 50.0);
    t.browser.set_hidden(true);
    assert!(t.browser.wake_at().is_none(), "nothing happens in hidden windows");
    t.browser.set_hidden(false);
    // Upwards, until the page ends.
    t.browser.mouse_moved(20.0, 50.0);
    for _ in 0..1000 {
        if t.browser.wake_at().is_some() {
            later(&mut t, 20);
        }
    }
    assert_eq!(t.browser.page.scroll, 0.0);
    assert!(t.browser.wake_at().is_none());
    // The click that ends it does not follow the link below it.
    t.browser.mouse_pressed();
    t.browser.mouse_released();
    assert!(t.browser.pointer() != Pointer::Scroll && t.requests.borrow().len() == 1);

    // Holding the button.
    t.browser.mouse_moved(20.0, 150.0);
    t.browser.middle_pressed();
    t.browser.mouse_moved(20.0, 200.0);
    t.browser.middle_released();
    assert!(matches!(t.browser.drag, Drag::Nothing));
    // Other ways to end it.
    let stops: [fn(&mut Browser); 3] = [|b| b.middle_pressed(), |b| b.key(Key::Escape), |b| b.wheel(1.0)];
    for stop in stops {
        t.browser.middle_pressed();
        assert!(matches!(t.browser.drag, Drag::Autoscroll(_)));
        stop(&mut t.browser);
        assert!(matches!(t.browser.drag, Drag::Nothing));
    }
    // Neither the toolbar nor short pages can be scrolled.
    t.browser.mouse_moved(20.0, 10.0);
    t.browser.middle_pressed();
    assert!(matches!(t.browser.drag, Drag::Nothing));
    t.browser.open("http://b/");
    t.respond("short");
    t.browser.mouse_moved(20.0, 150.0);
    t.browser.middle_pressed();
    assert!(matches!(t.browser.drag, Drag::Nothing));
}
