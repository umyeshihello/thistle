//! PNG. Of animations, only the first image is shown.

use super::Bitmap;
use super::scale::Scaler;
use png::{ColorType, Decoder, Limits, Reader, Transformations};
use std::io::Cursor;

const MEMORY_LIMIT: usize = 512 << 20;

fn open(bytes: &[u8]) -> Option<Reader<Cursor<&[u8]>>> {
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
