//! WebP, including animations (RFC 9649).

use super::Bitmap;
use super::animation::{self, Area, Dispose, Frames, Stage, blend, is_opaque};
use libwebp_sys::*;
use std::sync::Arc;
use std::time::Duration;

fn features(bytes: &[u8]) -> Option<WebPBitstreamFeatures> {
    // SAFETY: all zeros are valid for this struct of integers, and the pointer
    // and length describe a slice.
    unsafe {
        let mut features = std::mem::zeroed();
        let status = WebPGetFeatures(bytes.as_ptr(), bytes.len(), &mut features);
        (status == VP8StatusCode::VP8_STATUS_OK && features.width > 0 && features.height > 0).then_some(features)
    }
}

pub fn size(bytes: &[u8]) -> Option<(u32, u32)> {
    features(bytes).map(|f| (f.width as u32, f.height as u32))
}

pub fn decode(bytes: &[u8], to: (u32, u32)) -> Option<Bitmap> {
    let mut pixels = vec![0; to.0 as usize * to.1 as usize];
    decode_into(bytes, to, &mut pixels, to.0 as usize)?;
    Some(Bitmap { width: to.0, height: to.1, is_opaque: is_opaque(&pixels), pixels })
}

/// Decodes to a size. `stride` is the number of pixels from one row to the next.
fn decode_into(bytes: &[u8], to: (u32, u32), pixels: &mut [u32], stride: usize) -> Option<()> {
    let features = features(bytes)?;
    let (width, height) = (to.0 as usize, to.1 as usize);
    assert!(width <= stride && height > 0 && (height - 1) * stride + width <= pixels.len());
    // SAFETY: the output is described with its real size, which was checked to
    // be enough. libwebp does not keep any pointers.
    let status = unsafe {
        let mut config = std::mem::zeroed();
        if !WebPInitDecoderConfig(&mut config) {
            return None;
        }
        config.options.use_threads = 1;
        config.options.use_scaling = i32::from(to != (features.width as u32, features.height as u32));
        config.options.scaled_width = to.0 as i32;
        config.options.scaled_height = to.1 as i32;
        // As little-endian numbers, these bytes are 0xAARRGGBB.
        config.output.colorspace = WEBP_CSP_MODE::MODE_bgrA;
        config.output.is_external_memory = 1;
        config.output.u.RGBA =
            WebPRGBABuffer { rgba: pixels.as_mut_ptr().cast(), stride: stride as i32 * 4, size: pixels.len() * 4 };
        WebPDecode(bytes.as_ptr(), bytes.len(), &mut config)
    };
    // Incomplete files are shown as far as they go.
    let is_usable = matches!(
        status,
        VP8StatusCode::VP8_STATUS_OK | VP8StatusCode::VP8_STATUS_SUSPENDED | VP8StatusCode::VP8_STATUS_NOT_ENOUGH_DATA
    );
    is_usable.then_some(())
}

/// The chunk at a position, which moves behind it.
fn next_chunk<'a>(file: &'a [u8], at: &mut usize) -> Option<(&'a [u8], &'a [u8])> {
    let name = file.get(*at..*at + 4)?;
    let len = u32::from_le_bytes(file.get(*at + 4..*at + 8)?.try_into().ok()?) as usize;
    let start = *at + 8;
    let end = start.checked_add(len)?;
    *at = end.checked_add(len % 2)?;
    // The last one of an incomplete file is cut off.
    Some((name, &file[start..end.min(file.len())]))
}

/// `None` if it is not an animation.
pub fn frames(file: &[u8]) -> Option<Frames> {
    if features(file)?.has_animation == 0 {
        return None;
    }
    let mut frames = Frames { are_many: false, plays: None };
    let mut has_first = false;
    let mut at = FIRST_CHUNK;
    while let Some((name, data)) = next_chunk(file, &mut at) {
        match name {
            b"ANIM" => {
                let plays = data.get(4..6).map_or(0, |b| u32::from(b[0]) | u32::from(b[1]) << 8);
                frames.plays = (plays > 0).then_some(plays);
            }
            b"ANMF" if has_first => {
                frames.are_many = true;
                break;
            }
            b"ANMF" => has_first = true,
            _ => {}
        }
    }
    Some(frames)
}

/// After "RIFF", the length and "WEBP".
const FIRST_CHUNK: usize = 12;

pub struct Painter {
    file: Arc<[u8]>,
    at: usize,
    /// The current frame, if it has to be blended.
    pixels: Vec<u32>,
}

impl Painter {
    pub fn new(file: Arc<[u8]>) -> Painter {
        Painter { file, at: FIRST_CHUNK, pixels: Vec::new() }
    }
}

impl animation::Painter for Painter {
    fn paint(&mut self, stage: &mut Stage) -> Option<Duration> {
        let data = loop {
            if let (b"ANMF", data) = next_chunk(&self.file, &mut self.at)? {
                break data;
            }
        };
        let (header, data) = data.split_at_checked(16)?;
        let number =
            |i: usize| usize::from(header[i]) | usize::from(header[i + 1]) << 8 | usize::from(header[i + 2]) << 16;
        let area = Area { x: number(0) * 2, y: number(3) * 2, width: number(6) + 1, height: number(9) + 1 };
        let flags = header[15];
        let features = features(data)?;
        let size = (area.width as u32, area.height as u32);
        if !stage.contains(area) || (features.width as u32, features.height as u32) != size {
            return None;
        }
        let area = stage.begin(area, if flags & 1 == 1 { Dispose::Clear } else { Dispose::Keep });
        if flags & 2 == 0 && features.has_alpha != 0 {
            self.pixels.clear();
            self.pixels.resize(area.width * area.height, 0);
            decode_into(data, size, &mut self.pixels, area.width)?;
            for (y, row) in self.pixels.chunks_exact(area.width).enumerate() {
                blend(stage.row(area, y), row);
            }
        } else {
            let (pixels, stride) = stage.from(area);
            decode_into(data, size, pixels, stride)?;
        }
        Some(Duration::from_millis(number(12) as u64))
    }

    fn rewind(&mut self) {
        self.at = FIRST_CHUNK;
    }
}
