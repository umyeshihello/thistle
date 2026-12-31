//! The files in tests/images all show the same picture, 40 * 30 pixels: red
//! increases to the right and green downwards, and those with transparency
//! have more of it to the right.

use super::*;

/// Red, green, blue and alpha at a position.
fn expected(name: &str, x: f32, y: f32) -> [f32; 4] {
    let alpha = if name.contains("alpha") || name.contains("rgba") { 255.0 - 4.0 * x } else { 255.0 };
    match name.starts_with("grey") {
        true => [6.0 * x, 6.0 * x, 6.0 * x, alpha],
        false => [6.0 * x, 8.0 * y, 128.0, alpha],
    }
}

/// The average and the largest difference from what it should look like.
fn error(name: &str, bitmap: &Bitmap) -> (f32, f32) {
    let (scale_x, scale_y) = (40.0 / bitmap.width as f32, 30.0 / bitmap.height as f32);
    let (mut sum, mut max) = (0.0, 0.0f32);
    for (i, pixel) in bitmap.pixels.iter().enumerate() {
        let (x, y) = ((i as u32 % bitmap.width) as f32, (i as u32 / bitmap.width) as f32);
        // Positions are those of the centres of pixels.
        let [r, g, b, a] = expected(name, (x + 0.5) * scale_x - 0.5, (y + 0.5) * scale_y - 0.5);
        let channels = [r * a / 255.0, g * a / 255.0, b * a / 255.0, a];
        for (channel, shift) in channels.into_iter().zip([16, 8, 0, 24]) {
            let difference = (channel - (pixel >> shift & 255) as f32).abs();
            sum += difference;
            max = max.max(difference);
        }
    }
    (sum / bitmap.pixels.len() as f32 / 4.0, max)
}

fn files() -> Vec<(String, Arc<[u8]>)> {
    let directory = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/images");
    let files = std::fs::read_dir(directory).unwrap().map(|entry| entry.unwrap());
    files.map(|f| (f.file_name().into_string().unwrap(), std::fs::read(f.path()).unwrap().into())).collect()
}

#[test]
fn every_kind_of_file() {
    let files = files();
    assert!(files.len() > 20);
    for (name, bytes) in files {
        let image = Image::new(bytes).unwrap_or_else(|| panic!("{name} is not recognised"));
        assert_eq!((image.width, image.height), (40.0, 30.0), "{name}");
        for size in [(40, 30), (17, 11), (20, 15), (5, 3), (40, 1), (1, 1)] {
            let bitmap = image.decode(size).unwrap_or_else(|| panic!("{name} at {size:?}"));
            assert_eq!((bitmap.width, bitmap.height), size, "{name}");
            assert_eq!(bitmap.pixels.len() as u32, size.0 * size.1, "{name}");
            assert_eq!(bitmap.is_opaque, expected(&name, 9.0, 0.0)[3] == 255.0, "{name}");
            if size == (1, 1) && !bitmap.is_opaque {
                continue; // Here the average of products is not the product of averages.
            }
            let (average, max) = error(&name, &bitmap);
            assert!(average < 4.0 && max < 25.0, "{name} at {size:?} is off by {average} and up to {max}");
        }
    }
}

/// The AVIF decoder panics because of what this file says about its colours.
#[test]
fn survives_panics() {
    let image = Image::new(include_bytes!("../../tests/damaged/panics.avif")[..].into()).unwrap();
    assert!(image.decode((40, 30)).is_none());
}

/// Whatever is in a file, it must neither crash nor take forever.
#[test]
fn damaged_files() {
    for (name, bytes) in files() {
        let mut seed = 0x2545_f491u32;
        let mut random = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as usize % n
        };
        for round in 0..150 {
            let mut bytes = bytes.to_vec();
            if round % 3 == 0 {
                bytes.truncate(random(bytes.len()));
            }
            for _ in 0..random(8) {
                if !bytes.is_empty() {
                    let at = random(bytes.len());
                    bytes[at] = random(256) as u8;
                }
            }
            let start = std::time::Instant::now();
            // Headers can now claim to be huge, which is not the point here.
            if let Some(image) = Image::new(bytes.into()).filter(|i| i.width * i.height < 1e6) {
                image.decode(image.best_size(20.0, 15.0));
            }
            assert!(start.elapsed().as_secs() < 5, "{name}, round {round}");
        }
    }
}

#[test]
fn sizes_to_decode_to() {
    let find = |name: &str| Image::new(files().into_iter().find(|f| f.0 == name).unwrap().1).unwrap();
    assert_eq!(find("rgb.png").best_size(10.4, 1e9), (10, 30));
    assert_eq!(find("rgb.png").best_size(0.0, -5.0), (1, 1));
    let svg = Image::new(b"<svg width='10' height='10'>"[..].into()).unwrap();
    assert_eq!(svg.best_size(100.0, 50.0), (100, 50));
    assert_eq!(svg.best_size(1e5, 1e5), (4000, 4000));
    assert!(Image::new(b"GIF89a"[..].into()).is_none());
}
