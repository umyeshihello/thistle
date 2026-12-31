//! GIF (CompuServe, version 89a). Only the LZW compression is left to a library.

use super::animation::{self, Area, Dispose, Frames, Stage};
use std::sync::Arc;
use std::time::Duration;
use weezl::{BitOrder, LzwStatus, decode};

/// How many pixels to unpack at once, at least.
const BUFFER: usize = 8192;

/// Colours like in `Bitmap`. Colours that are missing in a file are black.
type Palette = [u32; 256];

fn u16_at(file: &[u8], at: usize) -> Option<usize> {
    Some(usize::from(u16::from_le_bytes(file.get(at..at + 2)?.try_into().ok()?)))
}

/// The number of bytes of the palette that some flags announce.
fn palette_len(flags: u8) -> usize {
    if flags & 0x80 != 0 { 3 << ((flags & 7) + 1) } else { 0 }
}

/// The position after the header, which is where the first block starts.
fn start(file: &[u8]) -> Option<usize> {
    Some(13 + palette_len(*file.get(10)?))
}

/// The sub-blocks of data from a position on, which moves behind them.
struct Data<'a> {
    file: &'a [u8],
    at: &'a mut usize,
    /// What follows the end is something else.
    is_over: bool,
}

impl<'a> Data<'a> {
    fn new(file: &'a [u8], at: &'a mut usize) -> Data<'a> {
        Data { file, at, is_over: false }
    }
}

impl<'a> Iterator for Data<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<&'a [u8]> {
        if self.is_over {
            return None;
        }
        let len = usize::from(*self.file.get(*self.at)?);
        self.is_over = len == 0;
        let start = *self.at + 1;
        *self.at = start + len;
        // The last one of an incomplete file is cut off.
        let data = self.file.get(start..self.file.len().min(start + len))?;
        (len > 0).then_some(data)
    }
}

/// What is in front of the data of a frame.
struct Header {
    area: Area,
    is_interlaced: bool,
    delay: Duration,
    dispose: Dispose,
    transparent: Option<u8>,
    /// Where its palette is, if it has one.
    palette: Option<(usize, usize)>,
}

enum Block {
    Frame(Header),
    /// How often to play the animation.
    Plays(Option<u32>),
}

/// Reads blocks until one that matters, and moves behind it. The data of a
/// frame is left to the caller.
fn next_block(file: &[u8], at: &mut usize) -> Option<Block> {
    let (mut delay, mut dispose, mut transparent) = (0, Dispose::Keep, None);
    loop {
        match *file.get(*at)? {
            0x21 => {
                let label = *file.get(*at + 1)?;
                *at += 2;
                let mut data = Data::new(file, at);
                match (label, data.next()) {
                    (0xf9, Some(&[flags, low, high, index, ..])) => {
                        delay = u64::from(u16::from_le_bytes([low, high]));
                        dispose = match flags >> 2 & 7 {
                            0 | 1 => Dispose::Keep,
                            2 => Dispose::Clear,
                            _ => Dispose::Restore,
                        };
                        transparent = (flags & 1 == 1).then_some(index);
                    }
                    // Not in the standard, but in every browser.
                    (0xff, Some(b"NETSCAPE2.0" | b"ANIMEXTS1.0")) => {
                        if let Some(&[1, low, high, ..]) = data.next() {
                            data.for_each(drop);
                            let repeats = u32::from(u16::from_le_bytes([low, high]));
                            return Some(Block::Plays((repeats > 0).then_some(repeats + 1)));
                        }
                    }
                    (_, None) => continue,
                    _ => {}
                }
                data.for_each(drop);
            }
            0x2c => {
                let number = |i: usize| u16_at(file, *at + 1 + i * 2);
                let area = Area { x: number(0)?, y: number(1)?, width: number(2)?, height: number(3)? };
                let flags = *file.get(*at + 9)?;
                *at += 10;
                let palette = Some((*at, palette_len(flags))).filter(|(_, len)| *len > 0);
                *at += palette_len(flags);
                return Some(Block::Frame(Header {
                    area,
                    is_interlaced: flags & 0x40 != 0,
                    delay: Duration::from_millis(delay * 10),
                    dispose,
                    transparent,
                    palette,
                }));
            }
            _ => return None,
        }
    }
}

/// The size, and what there is to know about the frames.
pub fn info(file: &[u8]) -> Option<((u32, u32), Frames)> {
    let (mut width, mut height) = (u16_at(file, 6)?, u16_at(file, 8)?);
    let mut at = start(file)?;
    let mut frames = Frames { are_many: false, plays: Some(1) };
    let mut has_first = false;
    while let Some(block) = next_block(file, &mut at) {
        match block {
            Block::Plays(plays) => frames.plays = plays,
            Block::Frame(_) if has_first => {
                frames.are_many = true;
                break;
            }
            Block::Frame(header) => {
                has_first = true;
                // Some files have the wrong size at the start.
                (width, height) = (width.max(header.area.width), height.max(header.area.height));
                at += 1;
                Data::new(file, &mut at).for_each(drop);
            }
        }
    }
    has_first.then_some(((width as u32, height as u32), frames))
}

pub struct Painter {
    file: Arc<[u8]>,
    palette: Box<Palette>,
    start: usize,
    at: usize,
    /// With the size of codes that it was made for. Its tables are worth
    /// keeping for the next frame.
    decoder: Option<(u8, decode::Decoder)>,
}

impl Painter {
    pub fn new(file: Arc<[u8]>) -> Option<Painter> {
        let start = start(&file)?;
        let palette = Box::new(palette(&file, 13, start - 13));
        Some(Painter { file, palette, start, at: start, decoder: None })
    }
}

fn palette(file: &[u8], at: usize, len: usize) -> Palette {
    let mut palette = [0xff00_0000; 256];
    let colors = file.get(at..file.len().min(at + len)).unwrap_or_default();
    for (color, [red, green, blue]) in palette.iter_mut().zip(colors.as_chunks::<3>().0) {
        *color = u32::from_be_bytes([255, *red, *green, *blue]);
    }
    palette
}

impl animation::Painter for Painter {
    fn paint(&mut self, stage: &mut Stage) -> Option<Duration> {
        let file = &*self.file;
        let header = loop {
            if let Block::Frame(header) = next_block(file, &mut self.at)? {
                break header;
            }
        };
        let own_palette = header.palette.map(|(at, len)| palette(file, at, len));
        let palette = own_palette.as_ref().unwrap_or(&self.palette);
        let visible = stage.begin(header.area, header.dispose);
        let code_size = *file.get(self.at)?;
        self.at += 1;
        let mut data = Data::new(file, &mut self.at);
        let (width, height) = (header.area.width, header.area.height);
        if width == 0 || height == 0 || !(1..=8).contains(&code_size) {
            data.for_each(drop);
            return Some(header.delay);
        }

        match &mut self.decoder {
            Some((size, decoder)) if *size == code_size => decoder.reset(),
            decoder => *decoder = Some((code_size, decode::Decoder::new(BitOrder::Lsb, code_size))),
        }
        let (_, decoder) = self.decoder.as_mut()?;
        let mut rows = Rows::new(height, header.is_interlaced);
        // Always whole rows.
        let mut buffer = vec![0; (BUFFER.div_ceil(width)).min(height) * width];
        let mut input: &[u8] = &[];
        let mut is_over = false;
        while !is_over {
            let mut filled = 0;
            while filled < buffer.len() && !is_over {
                if input.is_empty() {
                    // The decoder can still have pixels after the end.
                    input = data.next().unwrap_or_default();
                }
                let result = decoder.decode_bytes(input, &mut buffer[filled..]);
                input = &input[result.consumed_in..];
                filled += result.consumed_out;
                let is_stuck = result.consumed_in == 0 && result.consumed_out == 0;
                is_over = is_stuck || !matches!(result.status, Ok(LzwStatus::Ok | LzwStatus::NoProgress));
            }
            // The rest of an incomplete row stays as it was.
            for indices in buffer[..filled].chunks(width) {
                let Some(y) = rows.next() else {
                    is_over = true;
                    break;
                };
                if y >= visible.height {
                    continue;
                }
                let pixels = stage.row(visible, y).iter_mut().zip(indices);
                match header.transparent {
                    Some(transparent) => pixels.for_each(|(pixel, index)| {
                        if *index != transparent {
                            *pixel = palette[usize::from(*index)];
                        }
                    }),
                    None => pixels.for_each(|(pixel, index)| *pixel = palette[usize::from(*index)]),
                }
            }
        }
        data.for_each(drop);
        Some(header.delay)
    }

    fn rewind(&mut self) {
        self.at = self.start;
    }
}

/// The order that rows are stored in.
struct Rows {
    height: usize,
    next: usize,
    /// The first row and the distance of the passes that are left.
    passes: std::slice::Iter<'static, (usize, usize)>,
    step: usize,
}

impl Rows {
    fn new(height: usize, is_interlaced: bool) -> Rows {
        let (step, passes): (_, &[_]) = if is_interlaced { (8, &[(4, 8), (2, 4), (1, 2)]) } else { (1, &[]) };
        Rows { height, next: 0, passes: passes.iter(), step }
    }
}

impl Iterator for Rows {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        while self.next >= self.height {
            (self.next, self.step) = *self.passes.next()?;
        }
        let row = self.next;
        self.next += self.step;
        Some(row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interlaced_rows() {
        assert_eq!(Rows::new(10, true).collect::<Vec<_>>(), [0, 8, 4, 2, 6, 1, 3, 5, 7, 9]);
        assert_eq!(Rows::new(2, true).collect::<Vec<_>>(), [0, 1]);
        assert_eq!(Rows::new(3, false).collect::<Vec<_>>(), [0, 1, 2]);
    }
}
