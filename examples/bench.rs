//! Times each stage for a page: `cargo run --release --example bench <url>`.

use std::sync::Arc;
use std::time::Instant;
use thistle::{browser::Browser, font::Fonts, html, layout::Layout, loader::Loader, net, style, url::Url};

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
    let page = time("second load", || loader.load(request));
    let rules: usize = page.sheets.iter().map(|s| s.rules.rules.len()).sum();
    println!("{:>14}: {rules:7} rules in {} sheets", "CSS", page.sheets.len());
    let window = style::Window { width: 1000.0, height: 700.0, scale: 1.0 };
    let mut fonts = time("open fonts", Fonts::default);
    time("styles", || style::compute(&page.doc, &page.sheets, window));
    time("first layout", || Layout::new(&page.doc, &page.sheets, &mut fonts, window));
    let layout = time("second layout", || Layout::new(&page.doc, &page.sheets, &mut fonts, window));
    println!("{:>14}: {:7}", "items", layout.items.len());

    let mut browser = Browser::new(|_, _| {});
    browser.resize(1920, 1080, 1.0);
    browser.open(&page.url.to_string());
    browser.loaded(1, page);
    let mut pixels = vec![0; 1920 * 1080];
    time("first draw", || browser.draw(&mut pixels));
    time("next draw", || browser.draw(&mut pixels));
}
