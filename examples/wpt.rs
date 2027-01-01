//! Checks Thistle against the web-platform-tests. Those used here are pages that
//! have to look exactly like a reference page:
//!
//! ```sh
//! tests/standards/fetch.sh ../wpt
//! cargo run --release --example wpt -- ../wpt                    # all that should pass
//! cargo run --release --example wpt -- ../wpt --all css-flexbox  # whatever contains this
//! cargo run --release --example wpt -- ../wpt --update           # after an improvement
//! ```
//!
//! `--save <directory>` also writes each test that failed as an image, with its
//! reference on the right. `--results <file>` writes one line for each test.

use std::collections::{BTreeSet, HashMap};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};
use thistle::browser::Browser;
use thistle::dom::ROOT;
use thistle::html::parse;
use thistle::loader::{Event, Loader, Task};
use thistle::net::Request;
use thistle::url::Url;

/// The tests are made for a window with room for 800 * 600 pixels, to which the
/// scroll bar and the toolbar are added.
const WIDTH: usize = 812;
const TOOLBAR: usize = 40;
const HEIGHT: usize = 600 + TOOLBAR;
const PASSING: &str = "tests/standards/passing.txt";
/// Tests whose result depends on which fonts are installed.
const NEEDS_FONTS: &str = "tests/standards/needs-fonts.txt";

struct Test {
    path: String,
    reference: String,
    /// Whether it has to look like the reference, or must not.
    matches: bool,
    /// How much a pixel may differ, and how many may.
    fuzzy: (i32, usize),
}

enum Outcome {
    Pass,
    /// Would also pass if nothing was shown.
    PassBlank,
    Fail(usize),
    Panic,
}

fn main() {
    let mut args = std::env::args().skip(1);
    let root = PathBuf::from(args.next().expect("the directory of web-platform-tests"));
    let (mut update, mut all, mut save, mut results, mut filter) = (false, false, None, None, String::new());
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--all" => all = true,
            "--update" => update = true,
            "--save" => save = args.next().map(PathBuf::from),
            "--results" => results = args.next(),
            _ => filter = arg,
        }
    }
    let passing = std::fs::read_to_string(PASSING).unwrap_or_default();
    let passing: BTreeSet<&str> = passing.lines().collect();
    let ignored = std::fs::read_to_string(NEEDS_FONTS).unwrap_or_default();
    let ignored: BTreeSet<&str> = ignored.lines().collect();
    let mut tests = Vec::new();
    find(&root, &root.join("css"), &mut tests);
    tests.retain(|t| t.path.contains(&filter) && (all || update || passing.contains(t.path.as_str())));
    tests.retain(|t| !ignored.contains(t.path.as_str()));
    tests.sort_by(|a, b| a.path.cmp(&b.path));
    if let Some(save) = &save {
        std::fs::create_dir_all(save).expect("can be created");
    }

    let server = serve(root);
    let next = AtomicUsize::new(0);
    let outcomes: Mutex<Vec<(usize, Outcome)>> = Mutex::new(Vec::new());
    // Panics are counted below.
    std::panic::set_hook(Box::new(|_| {}));
    std::thread::scope(|scope| {
        for _ in 0..std::thread::available_parallelism().map_or(4, usize::from).min(16) {
            let work = || {
                let loader = Arc::new(Loader::default());
                let mut references = HashMap::new();
                while let Some((i, test)) =
                    Some(next.fetch_add(1, Ordering::Relaxed)).and_then(|i| Some((i, tests.get(i)?)))
                {
                    let run = || run(&loader, &server, test, &mut references, save.as_deref());
                    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).unwrap_or(Outcome::Panic);
                    outcomes.lock().unwrap().push((i, outcome));
                }
            };
            std::thread::Builder::new().stack_size(8 << 20).spawn_scoped(scope, work).unwrap();
        }
    });

    let mut outcomes = outcomes.into_inner().unwrap();
    outcomes.sort_by_key(|(i, _)| *i);
    let mut lines = String::new();
    let mut new: BTreeSet<&str> = passing.iter().copied().filter(|p| !p.contains(&filter)).collect();
    let (mut passed, mut broken, mut fixed) = (0, Vec::new(), 0);
    for (i, outcome) in &outcomes {
        let path = tests[*i].path.as_str();
        let text = match outcome {
            Outcome::Pass => "pass".to_string(),
            Outcome::PassBlank => "pass (blank)".into(),
            Outcome::Fail(pixels) => format!("fail ({pixels} pixels)"),
            Outcome::Panic => "panic".into(),
        };
        lines += &format!("{path}\t{text}\n");
        if matches!(outcome, Outcome::Pass) {
            new.insert(path);
            fixed += usize::from(!passing.contains(path));
        } else if passing.contains(path) {
            broken.push(format!("{path}: {text}"));
        }
        passed += usize::from(matches!(outcome, Outcome::Pass | Outcome::PassBlank));
    }
    if let Some(results) = results {
        std::fs::write(results, lines).expect("can be written");
    }
    println!("{passed} of {} pass, {fixed} of them are not in the list yet", outcomes.len());
    if !broken.is_empty() {
        println!("{} that should pass do not:\n  {}", broken.len(), broken.join("\n  "));
    }
    if update {
        let list: String = new.iter().map(|path| format!("{path}\n")).collect();
        std::fs::write(PASSING, list).expect("can be written");
    } else if !broken.is_empty() || outcomes.is_empty() {
        std::process::exit(1);
    }
}

// Finding tests

fn find(root: &Path, directory: &Path, tests: &mut Vec<Test>) {
    for entry in std::fs::read_dir(directory).into_iter().flatten().flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            if !matches!(name.as_str(), "reference" | "support" | "resources" | "tools" | "crashtests") {
                find(root, &path, tests);
            }
        } else if matches!(extension(&name), "html" | "htm" | "xht" | "xhtml") && !name.contains("-ref.") {
            tests.extend(read_test(root, &path));
        }
    }
}

fn extension(name: &str) -> &str {
    name.rsplit_once('.').map_or("", |(_, extension)| extension)
}

/// `None` if the page is not a test, or needs scripts.
fn read_test(root: &Path, file: &Path) -> Option<Test> {
    let needs_scripts = |source: &str| source.contains("<script") || source.contains("reftest-wait");
    let source = String::from_utf8_lossy(&std::fs::read(file).ok()?).into_owned();
    if needs_scripts(&source) || !source.contains("match") {
        return None;
    }
    let path = format!("/{}", file.strip_prefix(root).ok()?.to_str()?.replace('\\', "/"));
    let doc = parse(&source);
    let links = doc.descendants(ROOT).filter(|n| doc.tag(*n) == "link");
    let (reference, matches) = links.into_iter().find_map(|link| {
        let matches = match doc.attr(link, "rel")?.trim() {
            "match" => true,
            "mismatch" => false,
            _ => return None,
        };
        let url = Url::parse(&format!("http://a{path}")).ok()?.join(doc.attr(link, "href")?).ok()?;
        Some((url.path, matches))
    })?;
    if needs_scripts(&String::from_utf8_lossy(&std::fs::read(root.join(reference.trim_start_matches('/'))).ok()?)) {
        return None;
    }
    let fuzzy = doc.descendants(ROOT).find(|n| doc.tag(*n) == "meta" && doc.attr(*n, "name") == Some("fuzzy"));
    let fuzzy = fuzzy.and_then(|n| read_fuzzy(doc.attr(n, "content")?)).unwrap_or((0, 0));
    Some(Test { path, reference, matches, fuzzy })
}

/// Reads "maxDifference=0-3;totalPixels=0-50", where the names can be missing.
fn read_fuzzy(content: &str) -> Option<(i32, usize)> {
    let (_, content) = content.rsplit_once(':').unwrap_or(("", content));
    let mut limits = content.split(';').map(|part| part.rsplit(['-', '=']).next().unwrap_or_default().trim());
    Some((limits.next()?.parse().ok()?, limits.next()?.parse().ok()?))
}

// Showing pages

fn run(
    loader: &Arc<Loader>,
    server: &str,
    test: &Test,
    references: &mut HashMap<String, Vec<u32>>,
    save: Option<&Path>,
) -> Outcome {
    let shown = show(loader, &format!("{server}{}", test.path));
    // Many tests in a row have the same one, but all of them together are large.
    if references.len() > 20 {
        references.clear();
    }
    let reference = references
        .entry(test.reference.clone())
        .or_insert_with(|| show(loader, &format!("{server}{}", test.reference)));
    let differences = shown.iter().zip(&*reference).map(|(a, b)| {
        let channel = |shift: u32| ((a >> shift & 255) as i32 - (b >> shift & 255) as i32).abs();
        channel(0).max(channel(8)).max(channel(16))
    });
    // Rounding can make colours a little different.
    let (count, highest) =
        differences.filter(|d| *d > 2).fold((0, 0), |(count, highest), d| (count + 1, highest.max(d)));
    let is_same = count == 0 || highest <= test.fuzzy.0 && count <= test.fuzzy.1;
    if is_same == test.matches {
        let is_blank = reference.iter().all(|pixel| pixel & 0xffffff == 0xffffff);
        return if is_blank { Outcome::PassBlank } else { Outcome::Pass };
    }
    if let Some(directory) = save {
        let name = test.path.trim_start_matches('/').replace('/', "_") + ".png";
        write_png(&directory.join(name), &shown, reference);
    }
    Outcome::Fail(count)
}

/// The pixels of a page below the toolbar, once everything has been loaded.
fn show(loader: &Arc<Loader>, url: &str) -> Vec<u32> {
    let (sender, receiver) = mpsc::channel::<(u64, Event)>();
    let running = Arc::new(AtomicUsize::new(0));
    let page_id = Arc::new(Mutex::new(0));
    let (background, count, id) = (loader.clone(), running.clone(), page_id.clone());
    let mut browser = Browser::new(move |visit, cancel, task| {
        if matches!(task, Task::Page(_)) {
            *id.lock().unwrap() = visit;
            return;
        }
        count.fetch_add(1, Ordering::SeqCst);
        let sender = sender.clone();
        background.start(task, cancel, move |event| _ = sender.send((visit, event)));
    });
    browser.resize(WIDTH, HEIGHT, 1.0);
    browser.open(url);
    let page = loader.load(Request::get(Url::parse(url).expect("a valid URL")));
    let id = *page_id.lock().unwrap();
    browser.loaded(id, page);

    let mut pixels = vec![0; WIDTH * HEIGHT];
    browser.draw(&mut pixels);
    let deadline = Instant::now() + Duration::from_secs(8);
    while running.load(Ordering::SeqCst) > 0 && Instant::now() < deadline {
        while let Ok((visit, event)) = receiver.recv_timeout(Duration::from_millis(100)) {
            running.fetch_sub(1, Ordering::SeqCst);
            browser.handle(visit, event);
            if running.load(Ordering::SeqCst) == 0 {
                break;
            }
        }
        // The page is laid out again some time after something has arrived.
        std::thread::sleep(Duration::from_millis(260));
        browser.tick();
        browser.draw(&mut pixels);
    }
    pixels.drain(..WIDTH * TOOLBAR);
    pixels
}

fn write_png(path: &Path, left: &[u32], right: &[u32]) {
    let rows = left.chunks(WIDTH).zip(right.chunks(WIDTH));
    let pixels = rows.flat_map(|(left, right)| left.iter().chain(right));
    let bytes: Vec<u8> = pixels.flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
    let file = std::fs::File::create(path).expect("can be written");
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), 2 * WIDTH as u32, (HEIGHT - TOOLBAR) as u32);
    encoder.set_color(png::ColorType::Rgb);
    encoder.write_header().and_then(|mut writer| writer.write_image_data(&bytes)).expect("can be written");
}

// A server for the files

/// Returns its address.
fn serve(root: PathBuf) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
    let address = format!("http://{}", listener.local_addr().expect("has an address"));
    let root = Arc::new(root);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let root = root.clone();
            std::thread::spawn(move || answer(&root, stream));
        }
    });
    address
}

fn answer(root: &Path, stream: TcpStream) {
    let mut stream = BufReader::new(stream);
    loop {
        let mut line = String::new();
        if stream.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let path = line.split(' ').nth(1).unwrap_or("/").split('?').next().unwrap_or_default().to_string();
        while line.trim() != "" {
            line.clear();
            if stream.read_line(&mut line).unwrap_or(0) == 0 {
                return;
            }
        }
        let path = thistle::url::percent_decode(path.trim_start_matches('/'));
        let file = if path.split('/').any(|part| part == "..") { None } else { std::fs::read(root.join(&path)).ok() };
        let status = if file.is_some() { "200 OK" } else { "404 Not Found" };
        let mime = match extension(&path) {
            "html" | "htm" => "text/html",
            "xht" | "xhtml" => "application/xhtml+xml",
            "css" => "text/css",
            "svg" => "image/svg+xml",
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "gif" => "image/gif",
            _ => "application/octet-stream",
        };
        let body = file.unwrap_or_default();
        let head = format!("HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\n\r\n", body.len());
        if stream.get_mut().write_all(&[head.as_bytes(), &body].concat()).is_err() {
            return;
        }
    }
}
