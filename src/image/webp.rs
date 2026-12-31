//! WebP. Of animations, only the first image is shown.

use super::Bitmap;
use super::scale::Scaler;
use libwebp_sys::*;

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
    let features = features(bytes)?;
    if features.has_animation != 0 {
        return decode_animation(bytes, to);
    }
    let mut pixels = vec![0u32; to.0 as usize * to.1 as usize];
    // SAFETY: the output is described with its real size, and libwebp checks
    // that the image fits before writing. It does not keep any pointers.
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
            WebPRGBABuffer { rgba: pixels.as_mut_ptr().cast(), stride: to.0 as i32 * 4, size: pixels.len() * 4 };
        WebPDecode(bytes.as_ptr(), bytes.len(), &mut config)
    };
    // Incomplete files are shown as far as they go.
    let is_incomplete =
        matches!(status, VP8StatusCode::VP8_STATUS_SUSPENDED | VP8StatusCode::VP8_STATUS_NOT_ENOUGH_DATA);
    if status != VP8StatusCode::VP8_STATUS_OK && !is_incomplete {
        return None;
    }
    let is_opaque = pixels.iter().fold(u32::MAX, |all, p| all & p) >> 24 == 255;
    Some(Bitmap { width: to.0, height: to.1, is_opaque, pixels })
}

fn decode_animation(bytes: &[u8], to: (u32, u32)) -> Option<Bitmap> {
    // SAFETY: the decoder is deleted on every path after it was created, and
    // the frame, which belongs to it, is only used before that.
    unsafe {
        let mut options = std::mem::zeroed();
        if WebPAnimDecoderOptionsInit(&mut options) == 0 {
            return None;
        }
        options.color_mode = WEBP_CSP_MODE::MODE_RGBA;
        let data = WebPData { bytes: bytes.as_ptr(), size: bytes.len() };
        let decoder = WebPAnimDecoderNew(&data, &options);
        if decoder.is_null() {
            return None;
        }
        let mut info = std::mem::zeroed();
        let (mut frame, mut time) = (std::ptr::null_mut(), 0);
        let mut bitmap = None;
        if WebPAnimDecoderGetInfo(decoder, &mut info) != 0
            && WebPAnimDecoderGetNext(decoder, &mut frame, &mut time) != 0
        {
            let stride = info.canvas_width as usize * 4;
            let mut scaler = Scaler::new((info.canvas_width, info.canvas_height), to);
            let frame = std::slice::from_raw_parts(frame, stride * info.canvas_height as usize);
            frame.chunks_exact(stride).for_each(|row| scaler.push::<4>(row));
            bitmap = scaler.finish();
        }
        WebPAnimDecoderDelete(decoder);
        bitmap
    }
}
