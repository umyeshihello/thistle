//! Turning and mirroring, which cameras leave to whoever shows the image.

use super::Bitmap;

/// A number of clockwise quarter turns, and then mirroring left and right.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Turn {
    pub quarters: u8,
    pub mirror: bool,
}

impl Turn {
    /// The size after turning, or the size before that leads to it.
    pub fn size(self, (width, height): (u32, u32)) -> (u32, u32) {
        if self.quarters % 2 == 1 { (height, width) } else { (width, height) }
    }

    pub fn apply(self, bitmap: Bitmap) -> Bitmap {
        if self.quarters == 0 && !self.mirror {
            return bitmap;
        }
        let (old_width, old_height) = (bitmap.width as usize, bitmap.height as usize);
        let (width, height) = self.size((bitmap.width, bitmap.height));
        let mut pixels = Vec::with_capacity(bitmap.pixels.len());
        for y in 0..height as usize {
            for x in 0..width as usize {
                let x = if self.mirror { width as usize - 1 - x } else { x };
                let (from_x, from_y) = match self.quarters {
                    0 => (x, y),
                    1 => (y, old_height - 1 - x),
                    2 => (old_width - 1 - x, old_height - 1 - y),
                    _ => (old_width - 1 - y, x),
                };
                pixels.push(bitmap.pixels[from_y * old_width + from_x]);
            }
        }
        Bitmap { width, height, pixels, ..bitmap }
    }

    /// Reads the orientation from Exif data, which has the structure of a TIFF
    /// file (CIPA DC-008 section 4.6).
    pub fn from_exif(exif: &[u8]) -> Option<Turn> {
        let is_little = exif.starts_with(b"II");
        let number = |at: usize, len: usize| {
            let bytes = exif.get(at..at.checked_add(len)?)?.iter();
            let add = |n: usize, b: &u8| n << 8 | usize::from(*b);
            Some(if is_little { bytes.rev().fold(0, add) } else { bytes.fold(0, add) })
        };
        let directory = number(4, 4)?;
        let count = number(directory, 2)?;
        let entry = (0..count).map(|i| directory + 2 + i * 12).find(|at| number(*at, 2) == Some(0x112))?;
        let (quarters, mirror) = match number(entry + 8, 2)? {
            2 => (0, true),
            3 => (2, false),
            4 => (2, true),
            5 => (1, true),
            6 => (1, false),
            7 => (3, true),
            8 => (3, false),
            _ => (0, false),
        };
        Some(Turn { quarters, mirror })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_orientations() {
        // A picture that says 1 2 3 / 4 5 6 when it is upright, as stored with
        // each of the orientations.
        let stored: [(&[u32], u32); 8] = [
            (&[1, 2, 3, 4, 5, 6], 3),
            (&[3, 2, 1, 6, 5, 4], 3),
            (&[6, 5, 4, 3, 2, 1], 3),
            (&[4, 5, 6, 1, 2, 3], 3),
            (&[1, 4, 2, 5, 3, 6], 2),
            (&[3, 6, 2, 5, 1, 4], 2),
            (&[6, 3, 5, 2, 4, 1], 2),
            (&[4, 1, 5, 2, 6, 3], 2),
        ];
        for (i, (pixels, width)) in stored.into_iter().enumerate() {
            let mut exif = b"MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\0\0\0".to_vec();
            exif[19] = i as u8 + 1;
            let turn = Turn::from_exif(&exif).unwrap();
            let bitmap = Bitmap { width, height: 6 / width, is_opaque: true, pixels: pixels.into() };
            let upright = turn.apply(bitmap);
            assert_eq!((upright.width, &*upright.pixels), (3, &[1, 2, 3, 4, 5, 6][..]), "orientation {}", i + 1);
        }
    }

    #[test]
    fn damaged_exif() {
        for exif in [&b""[..], b"II", b"II*\0\xff\xff\xff\xff", b"MM\0*\0\0\0\x08\xff\xff"] {
            assert_eq!(Turn::from_exif(exif), None);
        }
    }
}
