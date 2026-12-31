//! Animated images, one frame at a time.
//!
//! Frames of most formats only change a part of the ones before them, so there
//! is a stage in the size of the image that they are put on. Besides that,
//! nothing but the file is kept: frames are decoded again in every round.

use super::scale::Scaler;
use super::{Bitmap, Format, avif, gif, png, survive, webp};
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

/// What is as fast as this or faster is slowed down, as in all browsers. Many
/// old files say 0 and rely on it.
const TOO_FAST: Duration = Duration::from_millis(10);
const SLOWED_DOWN: Duration = Duration::from_millis(100);

/// What a file says about its frames.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frames {
    pub are_many: bool,
    /// How often to play all of them. `None` is forever.
    pub plays: Option<u32>,
}

pub struct Frame {
    pub bitmap: Bitmap,
    /// How long to show it.
    pub delay: Duration,
}

/// Puts one frame after the other on a stage.
pub trait Painter: Send {
    /// Returns how long the frame lasts, or `None` after the last one.
    fn paint(&mut self, stage: &mut Stage) -> Option<Duration>;

    /// Goes back to the first frame.
    fn rewind(&mut self);
}

enum Decoder {
    Painter(Box<dyn Painter>, Stage),
    /// Its frames are always complete.
    Avif(Box<avif::Sequence>),
}

/// Something that is playing.
pub struct Animation {
    decoder: Decoder,
    /// How many times are left after this one. `None` is forever.
    rounds: Option<u32>,
    /// Whether this round has had any frames.
    has_frames: bool,
}

impl Animation {
    pub(super) fn new(file: Arc<[u8]>, format: Format, size: (u32, u32), plays: Option<u32>) -> Option<Animation> {
        let painter: Box<dyn Painter> = match format {
            Format::Gif => Box::new(gif::Painter::new(file)?),
            Format::Png => Box::new(png::Painter::new(file)),
            Format::WebP => Box::new(webp::Painter::new(file)),
            _ => {
                let decoder = Decoder::Avif(Box::new(avif::Sequence::open(file)?));
                return Some(Animation { decoder, rounds: plays.map(|p| p.max(1) - 1), has_frames: false });
            }
        };
        let decoder = Decoder::Painter(painter, Stage::new(size));
        Some(Animation { decoder, rounds: plays.map(|p| p.max(1) - 1), has_frames: false })
    }

    /// The next frame in a size that is not larger than the image. `None` once
    /// it is over. The memory of `pixels`, from an earlier frame, is reused.
    pub fn next(&mut self, size: (u32, u32), pixels: Vec<u32>) -> Option<Frame> {
        survive(|| {
            let mut frame = self.decoder.next(size, pixels);
            if let Err(pixels) = frame {
                // An empty round would be followed by nothing but empty ones.
                if !self.has_frames || self.rounds == Some(0) {
                    return None;
                }
                self.rounds = self.rounds.map(|r| r - 1);
                self.has_frames = false;
                self.decoder.rewind();
                frame = self.decoder.next(size, pixels);
            }
            let mut frame = frame.ok()?;
            self.has_frames = true;
            if frame.delay <= TOO_FAST {
                frame.delay = SLOWED_DOWN;
            }
            Some(frame)
        })
    }

    /// Only the first frame, for which less memory is needed.
    pub(super) fn first(mut self, size: (u32, u32)) -> Option<Bitmap> {
        if let Decoder::Painter(painter, stage) = &mut self.decoder
            && stage.size == size
        {
            painter.paint(stage)?;
            let pixels = std::mem::take(&mut stage.pixels);
            return Some(Bitmap { width: size.0, height: size.1, is_opaque: is_opaque(&pixels), pixels });
        }
        self.decoder.next(size, Vec::new()).ok().map(|f| f.bitmap)
    }
}

impl Decoder {
    /// Hands the memory back if there are no more frames.
    fn next(&mut self, size: (u32, u32), pixels: Vec<u32>) -> Result<Frame, Vec<u32>> {
        match self {
            Decoder::Painter(painter, stage) => match painter.paint(stage) {
                Some(delay) => stage.bitmap(size, pixels).map(|bitmap| Frame { bitmap, delay }).ok_or_else(Vec::new),
                None => Err(pixels),
            },
            Decoder::Avif(sequence) => sequence.next(size, pixels),
        }
    }

    fn rewind(&mut self) {
        match self {
            Decoder::Painter(painter, stage) => {
                painter.rewind();
                stage.clear();
            }
            Decoder::Avif(sequence) => sequence.rewind(),
        }
    }
}

/// A part of the stage.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}

/// What happens to the area of a frame before the next one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Dispose {
    Keep,
    /// It becomes transparent.
    Clear,
    /// It goes back to what it was before the frame.
    Restore,
}

pub struct Stage {
    size: (u32, u32),
    /// Like in `Bitmap`.
    pixels: Vec<u32>,
    /// What to do before the next frame. The pixels are to be restored, and
    /// empty if the area has to be cleared.
    undo: Option<(Area, Vec<u32>)>,
}

impl Stage {
    fn new(size: (u32, u32)) -> Stage {
        Stage { size, pixels: vec![0; size.0 as usize * size.1 as usize], undo: None }
    }

    fn clear(&mut self) {
        self.pixels.fill(0);
        self.undo = None;
    }

    /// Has to be called before a frame is painted. Returns the part of its
    /// area that is on the stage.
    pub fn begin(&mut self, area: Area, dispose: Dispose) -> Area {
        if let Some((area, saved)) = self.undo.take() {
            for i in 0..area.height {
                let row = self.row(area, i);
                match saved.get(i * area.width..(i + 1) * area.width) {
                    Some(saved) => row.copy_from_slice(saved),
                    None => row.fill(0),
                }
            }
        }
        let (width, height) = (self.size.0 as usize, self.size.1 as usize);
        let (x, y) = (area.x.min(width), area.y.min(height));
        let area = Area { x, y, width: area.width.min(width - x), height: area.height.min(height - y) };
        self.undo = match dispose {
            Dispose::Keep => None,
            Dispose::Clear => Some((area, Vec::new())),
            Dispose::Restore => {
                let mut saved = Vec::with_capacity(area.width * area.height);
                (0..area.height).for_each(|i| saved.extend_from_slice(self.row(area, i)));
                Some((area, saved))
            }
        };
        area
    }

    /// One row of an area that is on the stage.
    pub fn row(&mut self, area: Area, row: usize) -> &mut [u32] {
        let start = self.range(area, row);
        &mut self.pixels[start]
    }

    /// The pixels from the start of an area, and how many there are per row.
    pub fn from(&mut self, area: Area) -> (&mut [u32], usize) {
        let start = self.range(area, 0).start;
        (&mut self.pixels[start..], self.size.0 as usize)
    }

    pub fn contains(&self, area: Area) -> bool {
        area.x + area.width <= self.size.0 as usize && area.y + area.height <= self.size.1 as usize
    }

    fn range(&self, area: Area, row: usize) -> Range<usize> {
        let start = (area.y + row) * self.size.0 as usize + area.x;
        start..start + area.width
    }

    fn bitmap(&self, size: (u32, u32), mut pixels: Vec<u32>) -> Option<Bitmap> {
        if size == self.size {
            pixels.clear();
            pixels.extend_from_slice(&self.pixels);
            return Some(Bitmap { width: size.0, height: size.1, is_opaque: is_opaque(&pixels), pixels });
        }
        let mut scaler = Scaler::reusing(self.size, size, pixels);
        self.pixels.chunks_exact(self.size.0 as usize).for_each(|row| scaler.push_pixels(row));
        scaler.finish()
    }
}

pub fn is_opaque(pixels: &[u32]) -> bool {
    pixels.iter().fold(u32::MAX, |all, p| all & p) >> 24 == 255
}

/// Puts pixels on top of others. Both have premultiplied colours.
pub fn blend(below: &mut [u32], above: &[u32]) {
    const EVEN: u32 = 0x00ff_00ff;
    for (below, above) in below.iter_mut().zip(above) {
        let rest = 255 - (above >> 24);
        // Two channels at a time, correctly rounded, so that what is opaque
        // stays opaque.
        let fade = |pair: u32| {
            let product = pair * rest + 0x0080_0080;
            (product + (product >> 8 & EVEN)) >> 8 & EVEN
        };
        let faded = fade(*below & EVEN) | fade(*below >> 8 & EVEN) << 8;
        // Damaged files can have colours that are brighter than their alpha.
        *below = above.saturating_add(faded);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disposal() {
        let mut stage = Stage::new((3, 1));
        let area = |x, width| Area { x, y: 0, width, height: 1 };
        let mut paint = |x, width, dispose, color| {
            let area = stage.begin(area(x, width), dispose);
            stage.row(area, 0).fill(color);
            stage.pixels.clone()
        };
        assert_eq!(paint(0, 3, Dispose::Keep, 1), [1, 1, 1]);
        assert_eq!(paint(1, 1, Dispose::Restore, 2), [1, 2, 1]);
        assert_eq!(paint(2, 9, Dispose::Clear, 3), [1, 1, 3], "cut off at the edge");
        assert_eq!(paint(0, 1, Dispose::Keep, 4), [4, 1, 0]);
        assert_eq!(paint(7, 7, Dispose::Restore, 5), [4, 1, 0]);
        assert_eq!(paint(0, 0, Dispose::Clear, 6), [4, 1, 0]);
    }

    #[test]
    fn blending() {
        let mut pixels = [0xffff_ffff, 0xff00_0000, 0, 0x8000_0000, 0xff12_3456];
        blend(&mut pixels, &[0x8000_0000, 0x8080_0000, 0x4010_2030, 0x8000_0000, 0]);
        assert_eq!(pixels, [0xff7f_7f7f, 0xff80_0000, 0x4010_2030, 0xc000_0000, 0xff12_3456]);
        blend(&mut pixels, &[0x00ff_ffff; 5]);
    }
}
