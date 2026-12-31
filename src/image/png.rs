//! PNG, including animations (W3C PNG Specification, third edition).

use super::Bitmap;
use super::animation::{self, Area, Dispose, Frames, Stage, blend};
use super::scale::{Scaler, pack, premultiplied};
use png::{BlendOp, ColorType, Decoder, DisposeOp, Limits, Reader, Transformations};
use std::io::Cursor;
use std::sync::Arc;
use std::time::Duration;

const MEMORY_LIMIT: usize = 512 << 20;

fn open<T: AsRef<[u8]>>(bytes: T) -> Option<Reader<Cursor<T>>> {
    let mut decoder = Decoder::new_with_limits(Cursor::new(bytes), Limits { bytes: MEMORY_LIMIT });
    decoder.set_transformations(Transformations::normalize_to_color8());
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    decoder.read_info().ok()
}

pub fn size(bytes: &[u8]) -> Option<(u32, u32)> {
    // The first chunk always has it.
    let header = bytes.get(12..24).filter(|h| h.starts_with(b"IHDR"))?;
    let number = |at: usize| Some(u32::from_be_bytes(header.get(at..at + 4)?.try_into().ok()?));
    Some((number(4)?, number(8)?))
}

pub fn decode(bytes: &[u8], to: (u32, u32)) -> Option<Bitmap> {
    let mut reader = open(bytes)?;
    let size = (reader.info().width, reader.info().height);
    let mut scaler = Scaler::new(size, to);
    let (color, _) = reader.output_color_type();
    let push = |scaler: &mut Scaler, row: &[u8]| match color {
        ColorType::Grayscale => scaler.push::<1>(row),
        ColorType::GrayscaleAlpha => scaler.push::<2>(row),
        ColorType::Rgba => scaler.push::<4>(row),
        _ => scaler.push::<3>(row),
    };
    if reader.info().interlaced {
        // Its rows are spread over the whole file.
        let mut pixels = vec![0; reader.output_buffer_size()?];
        let _ = reader.next_frame(&mut pixels);
        pixels.chunks_exact(reader.output_line_size(size.0)?).for_each(|row| push(&mut scaler, row));
    } else {
        while let Ok(Some(row)) = reader.next_row() {
            push(&mut scaler, row.data());
        }
    }
    scaler.finish()
}

/// `None` if it is not an animation.
pub fn frames(bytes: &[u8]) -> Option<Frames> {
    let number = |at: usize| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    let mut at = 8;
    loop {
        match bytes.get(at + 4..at + 8)? {
            b"acTL" => {
                let (count, plays) = (number(at + 8)?, number(at + 12)?);
                return (count > 1).then_some(Frames { are_many: true, plays: (plays > 0).then_some(plays) });
            }
            b"IDAT" => return None,
            // The length does not include itself, the name and the checksum.
            _ => at = at.checked_add(number(at)? as usize)?.checked_add(12)?,
        }
    }
}

pub struct Painter {
    file: Arc<[u8]>,
    /// Opened for the first frame, and again in every round.
    reader: Option<Reader<Cursor<Arc<[u8]>>>>,
    /// The current row, if it has to be blended.
    row: Vec<u32>,
}

impl Painter {
    pub fn new(file: Arc<[u8]>) -> Painter {
        Painter { file, reader: None, row: Vec::new() }
    }
}

impl animation::Painter for Painter {
    fn paint(&mut self, stage: &mut Stage) -> Option<Duration> {
        let is_first = self.reader.is_none();
        if is_first {
            self.reader = open(self.file.clone());
        }
        let reader = self.reader.as_mut()?;
        // What comes first can be a picture for programs without animations.
        if !is_first || reader.info().frame_control.is_none() {
            reader.next_frame_info().ok()?;
        }
        let control = *reader.info().frame_control.as_ref()?;
        let place = |n: u32| n as usize;
        let area = Area {
            x: place(control.x_offset),
            y: place(control.y_offset),
            width: place(control.width),
            height: place(control.height),
        };
        let visible = stage.begin(
            area,
            match control.dispose_op {
                DisposeOp::None => Dispose::Keep,
                DisposeOp::Background => Dispose::Clear,
                DisposeOp::Previous => Dispose::Restore,
            },
        );
        let (color, _) = reader.output_color_type();
        let has_alpha = matches!(color, ColorType::GrayscaleAlpha | ColorType::Rgba);
        let mut paint = |y: usize, row: &[u8]| {
            if y >= visible.height {
                return;
            }
            let below = stage.row(visible, y);
            if has_alpha && control.blend_op == BlendOp::Over {
                self.row.resize(below.len(), 0);
                convert(color, row, &mut self.row);
                blend(below, &self.row);
            } else {
                convert(color, row, below);
            }
        };
        if reader.info().interlaced {
            let mut pixels = vec![0; reader.output_buffer_size()?];
            let _ = reader.next_frame(&mut pixels);
            let line = reader.output_line_size(reader.info().width)?;
            pixels.chunks_exact(line).take(area.height).enumerate().for_each(|(y, row)| paint(y, row));
        } else {
            let mut y = 0;
            while let Ok(Some(row)) = reader.next_row() {
                paint(y, row.data());
                y += 1;
            }
        }
        let parts = if control.delay_den == 0 { 100 } else { u64::from(control.delay_den) };
        Some(Duration::from_micros(u64::from(control.delay_num) * 1_000_000 / parts))
    }

    fn rewind(&mut self) {
        self.reader = None;
    }
}

fn convert(color: ColorType, row: &[u8], out: &mut [u32]) {
    fn all<const N: usize>(row: &[u8], out: &mut [u32]) {
        out.iter_mut().zip(row.as_chunks::<N>().0).for_each(|(out, pixel)| *out = pack(premultiplied(*pixel)));
    }
    match color {
        ColorType::Grayscale => all::<1>(row, out),
        ColorType::GrayscaleAlpha => all::<2>(row, out),
        ColorType::Rgba => all::<4>(row, out),
        _ => all::<3>(row, out),
    }
}
