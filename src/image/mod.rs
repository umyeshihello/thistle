//! Decoding images.
//!
//! Images are kept as the files they came from and decoded to the size they
//! are shown at, which is usually far smaller. Where the format allows it,
//! rows go from the decoder straight into the `scale` module, so that the
//! image never exists in full.

mod animation;
mod avif;
mod gif;
mod jpeg;
mod png;
mod scale;
mod svg;
mod turn;
mod webp;

use animation::Frames;
pub use animation::{Animation, Frame};
use std::sync::Arc;

/// Anything larger is more likely an attack than an image.
const MAX_PIXELS: u64 = 100_000_000;
/// Of anything larger, only the first frame is shown, because an animation
/// needs memory for all of its pixels as long as it plays.
const MAX_ANIMATED_PIXELS: f32 = 16_000_000.0;
/// SVG images have no size of their own to limit how large they are drawn.
const MAX_SVG_PIXELS: f32 = 16_000_000.0;

/// Pixels as `0xAARRGGBB`, with the colours already multiplied by alpha.
pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub is_opaque: bool,
    pub pixels: Vec<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Format {
    Avif,
    Gif,
    Jpeg,
    Png,
    Svg,
    WebP,
}

/// An image file whose header has been read.
#[derive(Clone)]
pub struct Image {
    bytes: Arc<[u8]>,
    format: Format,
    /// `None` for formats and files that only have a single picture.
    frames: Option<Frames>,
    /// The size in CSS pixels that it has by itself.
    pub width: f32,
    pub height: f32,
}

impl Image {
    /// Recognises the format by its first bytes (WHATWG MIME Sniffing), as
    /// servers often name the wrong one. `None` if the image is not usable.
    pub fn new(bytes: Arc<[u8]>) -> Option<Image> {
        survive(|| Image::open(bytes))
    }

    fn open(bytes: Arc<[u8]>) -> Option<Image> {
        let format = match &*bytes {
            [0x89, b'P', b'N', b'G', ..] => Format::Png,
            [b'G', b'I', b'F', b'8', ..] => Format::Gif,
            [0xff, 0xd8, 0xff, ..] => Format::Jpeg,
            [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Format::WebP,
            [_, _, _, _, b'f', b't', b'y', b'p', ..] => Format::Avif,
            _ => Format::Svg,
        };
        let ((width, height), frames) = match format {
            Format::Svg => {
                let (width, height) = svg::size(&bytes)?;
                return (width > 0.0 && height > 0.0).then_some(Image { bytes, format, frames: None, width, height });
            }
            Format::Avif => avif::info(&bytes)?,
            Format::Gif => gif::info(&bytes).map(|(size, frames)| (size, Some(frames)))?,
            Format::Jpeg => (jpeg::size(&bytes)?, None),
            Format::Png => (png::size(&bytes)?, png::frames(&bytes)),
            Format::WebP => (webp::size(&bytes)?, webp::frames(&bytes)),
        };
        let is_usable = width > 0 && height > 0 && u64::from(width) * u64::from(height) <= MAX_PIXELS;
        is_usable.then_some(Image { bytes, format, frames, width: width as f32, height: height as f32 })
    }

    pub fn is_animated(&self) -> bool {
        self.frames.is_some_and(|f| f.are_many) && self.width * self.height <= MAX_ANIMATED_PIXELS
    }

    /// Starts an animation from the beginning.
    pub fn animation(&self) -> Option<Animation> {
        let size = (self.width as u32, self.height as u32);
        survive(|| Animation::new(self.bytes.clone(), self.format, size, self.frames?.plays))
    }

    /// The size of the file.
    pub fn bytes(&self) -> usize {
        self.bytes.len()
    }

    /// The size to decode to for a place of `width * height` pixels. Only SVG
    /// images gain anything from being larger than they are.
    pub fn best_size(&self, width: f32, height: f32) -> (u32, u32) {
        let (mut width, mut height) = (width.round().max(1.0), height.round().max(1.0));
        if self.format == Format::Svg {
            let excess = (width * height / MAX_SVG_PIXELS).sqrt().max(1.0);
            (width, height) = (width / excess, height / excess);
        } else {
            (width, height) = (width.min(self.width), height.min(self.height));
        }
        (width.max(1.0) as u32, height.max(1.0) as u32)
    }

    /// Decodes to a size from `best_size`. Of animations, this is the first
    /// frame.
    pub fn decode(&self, size: (u32, u32)) -> Option<Bitmap> {
        if self.frames.is_some() {
            let animation = self.animation()?;
            return survive(|| animation.first(size));
        }
        survive(|| match self.format {
            Format::Avif => avif::decode(&self.bytes, size),
            Format::Gif => None, // These always have frames.
            Format::Jpeg => jpeg::decode(&self.bytes, size),
            Format::Png => png::decode(&self.bytes, size),
            Format::Svg => svg::decode(&self.bytes, size),
            Format::WebP => webp::decode(&self.bytes, size),
        })
    }
}

/// Damaged files make some decoders panic, which must not reach the browser. This
/// is also for fonts.
pub fn survive<T>(decode: impl FnOnce() -> Option<T>) -> Option<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(decode)).ok().flatten()
}

#[cfg(test)]
mod tests;
