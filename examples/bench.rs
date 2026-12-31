//! Times each stage for a page: `cargo run --release --example bench <url>`.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use thistle::browser::Browser;
use thistle::font::Fonts;
use thistle::images::Images;
use thistle::layout::Layout;
use thistle::loader::{Event, Loader, Task};
use thistle::{html, net, style, url::Url};

fn time<T>(what: &str, f: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let result = f();
    println!("{what:>14}: {:7.1} ms", start.elapsed().as_secs_f64() * 1000.0);
    result
}

fn main() {
    let url = std::env::args().nth(1).unwrap_or("https://en.wikipedia.org/wiki/Rust_(programming_language)".into());
    let request = net::Request::get(Url::parse(&url).expect("an absolute URL"));
    let (_, response) = net::Client::default().fetch(request.clone()).expect("loads");
    println!("{:>14}: {:7} KB", "HTML", response.body.len() / 1024);
    let source = html::decode_bytes(response.body, "text/html; charset=utf-8");
    time("parse HTML", || html::parse(&source));

    let loader = Arc::new(Loader::default());
    time("first load", || loader.load(request.clone()));
    let mut page = time("second load", || loader.load(request));
    let rules: usize = page.sheets.iter().map(|s| s.rules.rules.len()).sum();
    println!("{:>14}: {rules:7} rules in {} sheets", "CSS", page.sheets.len());
    let window = style::Window { width: 1000.0, height: 700.0, scale: 1.0 };
    let mut fonts = time("open fonts", Fonts::default);
    let styles = time("styles", || style::compute(&mut page.doc, &page.sheets, window));
    let mut images = Images::new(page.base());
    time("first layout", || Layout::new(&page.doc, &styles, &mut fonts, &mut images, window));
    let layout = time("second layout", || Layout::new(&page.doc, &styles, &mut fonts, &mut images, window));
    println!("{:>14}: {:7}", "items", layout.items.len());

    // Images, in the order that a user would see them.
    let (sender, receiver) = mpsc::channel();
    let started = Arc::new(AtomicUsize::new(0));
    let count = started.clone();
    let background = loader.clone();
    let mut browser = Browser::new(move |id, cancel, task| {
        if !matches!(task, Task::Page(_)) {
            count.fetch_add(1, Ordering::Relaxed);
            let sender = sender.clone();
            background.start(task, cancel, move |event| _ = sender.send((id, event)));
        }
    });
    browser.resize(1920, 1080, 1.0);
    browser.open(&page.url.to_string());
    let start = Instant::now();
    browser.loaded(1, page);
    let mut pixels = vec![0; 1920 * 1080];
    time("first draw", || browser.draw(&mut pixels));
    let (mut done, mut failed) = (0, 0);
    while done < started.load(Ordering::Relaxed) {
        let Ok((id, event)) = receiver.recv_timeout(Duration::from_secs(20)) else {
            println!("some images took too long");
            break;
        };
        done += 1;
        failed += usize::from(matches!(event, Event::Image(_, None) | Event::Bitmap(_, _, None)));
        browser.handle(id, event);
    }
    println!(
        "{:>14}: {:7.1} ms, {done} loaded or decoded, {failed} failed",
        "images",
        start.elapsed().as_secs_f64() * 1e3
    );
    std::thread::sleep(Duration::from_millis(200));
    browser.tick();
    time("next draw", || browser.draw(&mut pixels));
}
