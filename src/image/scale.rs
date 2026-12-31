//! Shrinks images while they are being decoded, one row at a time. Every pixel
//! of the result is the average of the area it covers.

use super::Bitmap;
use std::ops::Range;

/// All weights of one pixel of the result add up to this.
/// A product with a colour then fits into what processors multiply fastest.
const ONE: u32 = 1 << 15;

/// Which pixels one pixel of the result covers, and how much of it each does.
struct Area {
    first: usize,
    /// Its part of `Areas::weights`.
    weights: Range<usize>,
}

struct Areas {
    areas: Vec<Area>,
    weights: Vec<u32>,
}

impl Areas {
    fn new(from: usize, to: usize) -> Areas {
        let mut result = Areas { areas: Vec::with_capacity(to), weights: Vec::with_capacity(from + to) };
        let scale = from as f64 / to as f64;
        for i in 0..to {
            let (start, end) = (i as f64 * scale, ((i + 1) as f64 * scale).min(from as f64));
            let first = (start as usize).min(from - 1);
            let weights = result.weights.len();
            let mut used = 0;
            // Rounding where each pixel ends, and not its weight, makes the
            // sum come out exactly.
            for pixel in first.. {
                let covered = ((pixel + 1) as f64 - start) / (end - start);
                let until = if covered > 0.99999 { ONE } else { (covered * f64::from(ONE)) as u32 };
                result.weights.push(until - used);
                used = until;
                if until == ONE {
                    break;
                }
            }
            result.areas.push(Area { first, weights: weights..result.weights.len() });
        }
        result
    }
}

pub struct Scaler {
    from: (usize, usize),
    to: (usize, usize),
    pixels: Vec<u32>,
    /// Bits that are set in all pixels, to notice any transparent one.
    all: u32,
    /// Empty if the size stays the same.
    columns: Areas,
    rows: Areas,
    /// The sum of the rows that belong to the next row of the result. Adding
    /// up whole rows first is fast, and leaves fewer of them to shrink.
    sums: Vec<[u32; 4]>,
    /// The current row, as the bytes of pixels like those of the result.
    /// Processors can work on many of them at once in this form.
    row: Vec<[u8; 4]>,
    y: usize,
}

impl Scaler {
    /// `to` must not be larger than `from` in any direction.
    pub fn new(from: (u32, u32), to: (u32, u32)) -> Scaler {
        Scaler::reusing(from, to, Vec::new())
    }

    /// Puts the result into memory that is no longer needed.
    pub fn reusing(from: (u32, u32), to: (u32, u32), mut pixels: Vec<u32>) -> Scaler {
        let wide = |(w, h): (u32, u32)| (w as usize, h as usize);
        let (from, to) = (wide(from), wide(to));
        pixels.clear();
        pixels.reserve_exact(to.0 * to.1);
        let changed = if from == to { (0, 0) } else { to };
        Scaler {
            from,
            to,
            pixels,
            all: u32::MAX,
            columns: Areas::new(from.0, changed.0),
            rows: Areas::new(from.1, changed.1),
            sums: vec![[0; 4]; if from == to { 0 } else { from.0 }],
            row: Vec::new(),
            y: 0,
        }
    }

    /// Adds the next row: `N` bytes per pixel, which are grey, grey and alpha,
    /// RGB or RGBA. The result has fewer rows if `from` was not reached.
    pub fn push<const N: usize>(&mut self, row: &[u8]) {
        let (row, _) = row[..self.from.0 * N].as_chunks::<N>();
        self.add(row.iter().map(|p| pack(premultiplied(*p))));
    }

    /// Adds the next row as pixels like those of the result.
    pub fn push_pixels(&mut self, row: &[u32]) {
        self.add(row[..self.from.0].iter().copied());
    }

    #[inline(always)]
    fn add(&mut self, row: impl Iterator<Item = u32>) {
        if self.y >= self.from.1 {
            return;
        }
        if self.columns.areas.is_empty() {
            let start = self.pixels.len();
            self.pixels.extend(row);
            self.all = self.pixels[start..].iter().fold(self.all, |all, p| all & p);
            self.y += 1;
            return;
        }
        self.row.clear();
        self.row.extend(row.map(u32::to_le_bytes));

        // This row can be the last of one row of the result and the first of
        // the next.
        while let Some(area) = self.rows.areas.get(self.pixels.len() / self.to.0) {
            let Some(index) = self.y.checked_sub(area.first).filter(|i| *i < area.weights.len()) else { break };
            // At most ONE, so nothing is lost.
            let weight = self.rows.weights[area.weights.start + index] as u16;
            let is_last = index + 1 == area.weights.len();
            for (sum, byte) in self.sums.as_flattened_mut().iter_mut().zip(self.row.as_flattened()) {
                *sum += u32::from(*byte) * u32::from(weight);
            }
            if !is_last {
                break;
            }
            self.finish_row();
        }
        self.y += 1;
    }

    /// Shrinks the sum of some rows horizontally.
    fn finish_row(&mut self) {
        for area in &self.columns.areas {
            // Two channels are added up in each number, 32 bits apart.
            let (mut blue_green, mut red_alpha) = (0u64, 0u64);
            for (sum, weight) in self.sums[area.first..].iter().zip(&self.columns.weights[area.weights.clone()]) {
                // Keeps 8 bits of fraction, which makes the result 31 bits long.
                let [b, g, r, a] = sum.map(|c| u64::from(c >> 7));
                let weight = u64::from(*weight);
                blue_green += (b << 32 | g) * weight;
                red_alpha += (r << 32 | a) * weight;
            }
            let round = |c: u64| ((c as u32) + (1 << 22)) >> 23;
            let pixel = pack([round(red_alpha >> 32), round(blue_green), round(blue_green >> 32), round(red_alpha)]);
            self.all &= pixel;
            self.pixels.push(pixel);
        }
        self.sums.fill([0; 4]);
    }

    /// What is missing, in damaged files, stays transparent.
    pub fn finish(mut self) -> Option<Bitmap> {
        if self.y == 0 {
            return None;
        }
        let (width, height) = self.to;
        if self.pixels.len() < width * height {
            self.pixels.resize(width * height, 0);
            self.all = 0;
        }
        let is_opaque = self.all >> 24 == 255;
        Some(Bitmap { width: width as u32, height: height as u32, is_opaque, pixels: self.pixels })
    }
}

/// Red, green, blue and alpha.
#[inline(always)]
pub fn premultiplied<const N: usize>(pixel: [u8; N]) -> [u32; 4] {
    let at = |i: usize| u32::from(pixel[i]);
    // Rounds correctly without a division.
    let times = |c: u32, alpha: u32| {
        let product = c * alpha + 128;
        (product + (product >> 8)) >> 8
    };
    match N {
        1 => [at(0), at(0), at(0), 255],
        2 => {
            let grey = times(at(0), at(1));
            [grey, grey, grey, at(1)]
        }
        3 => [at(0), at(1), at(2), 255],
        _ => [times(at(0), at(3)), times(at(1), at(3)), times(at(2), at(3)), at(3)],
    }
}

#[inline(always)]
pub fn pack([red, green, blue, alpha]: [u32; 4]) -> u32 {
    alpha << 24 | red << 16 | green << 8 | blue
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn averages_areas() {
        let mut scaler = Scaler::new((3, 3), (2, 2));
        for row in [[0u8, 90, 180], [30, 60, 90], [0, 0, 0]] {
            scaler.push::<1>(&row);
        }
        let bitmap = scaler.finish().unwrap();
        // The first is (0 + 90/2 + 30/2 + 60/4) / 2.25.
        let grey: Vec<_> = bitmap.pixels.iter().map(|p| p & 255).collect();
        assert_eq!(grey, [33, 127, 13, 27]);
        assert!(bitmap.is_opaque);
    }

    #[test]
    fn keeps_flat_colours() {
        for (from, to) in [((1000, 700), (333, 1)), ((7, 7), (7, 3)), ((1919, 1081), (640, 361)), ((5, 5), (5, 5))] {
            let mut scaler = Scaler::new(from, to);
            let row = [200u8, 100, 50].repeat(from.0 as usize);
            (0..from.1).for_each(|_| scaler.push::<3>(&row));
            let bitmap = scaler.finish().unwrap();
            assert_eq!(bitmap.pixels.len(), (to.0 * to.1) as usize);
            assert!(bitmap.is_opaque && bitmap.pixels.iter().all(|p| *p == 0xffc8_6432), "{from:?} {to:?}");
        }
    }

    #[test]
    fn transparent_pixels_have_no_colour() {
        let mut scaler = Scaler::new((2, 1), (1, 1));
        scaler.push::<4>(&[255, 0, 0, 255, 0, 255, 0, 0]);
        let bitmap = scaler.finish().unwrap();
        assert_eq!((bitmap.pixels[0], bitmap.is_opaque), (0x8080_0000, false));
    }

    #[test]
    fn missing_rows() {
        let mut scaler = Scaler::new((2, 4), (1, 2));
        scaler.push::<1>(&[9, 9]);
        scaler.push::<1>(&[9, 9]);
        let bitmap = scaler.finish().unwrap();
        assert_eq!((&*bitmap.pixels, bitmap.is_opaque), (&[0xff09_0909, 0][..], false));
        assert!(Scaler::new((2, 4), (1, 2)).finish().is_none());
    }
}
