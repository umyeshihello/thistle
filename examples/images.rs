//! Times decoding image files, in full and at the width of a column of text:
//! `cargo run --release --example images <file>...`

use std::time::{Duration, Instant};
use thistle::image::Image;

fn main() {
    for path in std::env::args().skip(1) {
        let bytes = std::fs::read(&path).expect("can be read").into();
        let start = Instant::now();
        let Some(image) = Image::new(bytes) else {
            println!("{path}: not supported");
            continue;
        };
        println!("{path}: {} * {}, header {:.2} ms", image.width, image.height, start.elapsed().as_secs_f64() * 1e3);
        for width in [image.width, 700.0, 250.0] {
            let size = image.best_size(width, width * image.height / image.width);
            let start = Instant::now();
            let result = if image.decode(size).is_some() { "" } else { " (failed)" };
            println!("  {:4} * {:4}: {:6.1} ms{result}", size.0, size.1, start.elapsed().as_secs_f64() * 1e3);
            if let Some(mut animation) = image.animation().filter(|_| image.is_animated()) {
                let start = Instant::now();
                let (mut count, mut pixels, mut length) = (0, Vec::new(), Duration::ZERO);
                while count < 200
                    && let Some(frame) = animation.next(size, pixels)
                {
                    (count, pixels, length) = (count + 1, frame.bitmap.pixels, length + frame.delay);
                }
                let each = start.elapsed().as_secs_f64() * 1e3 / f64::from(count.max(1));
                let shown = length.as_secs_f64() * 1e3 / f64::from(count.max(1));
                println!("               {each:6.2} ms for each of {count} frames, which last {shown:.0} ms");
            }
        }
    }
}
