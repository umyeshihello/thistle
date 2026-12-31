//! Times each stage for a page: `cargo run --release --example bench <url>`.

use std::time::Instant;
use thistle::{browser::Browser, font::Fonts, html, layout::Layout, net, page::Page, url::Url};

fn time<T>(what: &str, f: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let result = f();
    println!("{what:>14}: {:7.1} ms", start.elapsed().as_secs_f64() * 1000.0);
    result
}

fn main() {
    let url = std::env::args().nth(1).unwrap_or("https://en.wikipedia.org/wiki/Rust_(programming_language)".into());
    let request = net::Request::get(Url::parse(&url).expect("an absolute URL"));
    let client = net::Client::default();
    time("first fetch", || client.fetch(request.clone())).expect("loads");
    let (url, response) = time("second fetch", || client.fetch(request)).expect("loads");
    println!("{:>14}: {:7} KB", "HTML", response.body.len() / 1024);
    let html = time("decode", || html::decode_bytes(response.body, "text/html; charset=utf-8"));
    let doc = time("parse", || html::parse(&html));
    let mut fonts = time("open fonts", Fonts::default);
    time("first layout", || Layout::new(&doc, &mut fonts, 1000.0, 1.0));
    let layout = time("second layout", || Layout::new(&doc, &mut fonts, 1000.0, 1.0));
    println!("{:>14}: {:7}", "items", layout.items.len());

    let mut browser = Browser::new(|_, _| {});
    browser.resize(1920, 1080, 1.0);
    browser.open(&url.to_string());
    browser.loaded(1, Page::from_html(url, &html));
    let mut pixels = vec![0; 1920 * 1080];
    time("first draw", || browser.draw(&mut pixels));
    time("next draw", || browser.draw(&mut pixels));
}
