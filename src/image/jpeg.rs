//! JPEG. Photos that are shown much smaller than they are get decoded at a
//! half, quarter or eighth of their size, which skips most of the work.

use super::Bitmap;
use super::scale::Scaler;
use super::turn::Turn;
use zune_jpeg::zune_core::bytestream::ZCursor;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::{DecoderOptions, JpegScale};
use zune_jpeg::{JpegDecoder, ScanlineReadStatus};

type Decoder<'a> = JpegDecoder<ZCursor<&'a [u8]>>;

/// How many rows to decode at a time.
const ROWS: usize = 16;

fn open(bytes: &[u8]) -> Option<(Decoder<'_>, (u32, u32), Turn)> {
    let options = DecoderOptions::default()
        .jpeg_set_out_colorspace(ColorSpace::RGB)
        .set_strict_mode(false)
        .set_max_width(usize::from(u16::MAX))
        .set_max_height(usize::from(u16::MAX));
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    decoder.decode_headers().ok()?;
    let info = decoder.info()?;
    let turn = decoder.exif().and_then(|exif| Turn::from_exif(exif)).unwrap_or_default();
    Some((decoder, (u32::from(info.width), u32::from(info.height)), turn))
}

pub fn size(bytes: &[u8]) -> Option<(u32, u32)> {
    let (_, size, turn) = open(bytes)?;
    Some(turn.size(size))
}

pub fn decode(bytes: &[u8], to: (u32, u32)) -> Option<Bitmap> {
    let (mut decoder, size, turn) = open(bytes)?;
    let to = turn.size(to);
    for scale in [JpegScale::Eighth, JpegScale::Quarter, JpegScale::Half] {
        let Some((width, height)) = decoder.scaled_dimensions(scale) else { continue };
        let scaled = (width as u32, height as u32);
        if scaled.0 >= to.0 && scaled.1 >= to.1 {
            decoder.set_options(decoder.options().jpeg_set_scale(scale));
            let pixels = decoder.decode().ok()?;
            let mut scaler = Scaler::new(scaled, to);
            pixels.chunks_exact(width * 3).for_each(|row| scaler.push::<3>(row));
            return scaler.finish().map(|b| turn.apply(b));
        }
    }

    let mut scaler = Scaler::new(size, to);
    let stride = size.0 as usize * 3;
    let mut rows = vec![0; stride * ROWS];
    let mut session = decoder.scanline_output();
    // Damaged files are shown as far as they go.
    while let Ok(ScanlineReadStatus::RowsProcessed { rows: count @ 1.. }) = session.read_scanlines(&mut rows, stride) {
        rows.chunks_exact(stride).take(count).for_each(|row| scaler.push::<3>(row));
    }
    scaler.finish().map(|b| turn.apply(b))
}
