//! AVIF: AV1 pictures inside of ISO base media files (ISO/IEC 14496-12 and
//! 23008-12, and the AVIF specification of the AOM). Images made of a grid of
//! smaller ones are not supported.

mod movie;

use super::Bitmap;
use super::animation::{Frame, Frames};
use super::scale::Scaler;
use super::turn::Turn;
use movie::{Movie, Sample, Track};
use re_rav1d::dav1d::{Decoder, Error, Picture, PixelLayout, PlanarImageComponent as Component, Settings, pixel};
use std::ops::Range;
use std::sync::Arc;

/// Decoding a single image only gets faster with threads if it is large.
const PIXELS_PER_THREAD: u32 = 500_000;
const MAX_THREADS: u32 = 4;

/// Goes through the boxes in a range of a file.
struct Boxes<'a> {
    file: &'a [u8],
    range: Range<usize>,
}

impl Iterator for Boxes<'_> {
    type Item = ([u8; 4], Range<usize>);

    fn next(&mut self) -> Option<Self::Item> {
        let Range { start, end } = self.range;
        let kind = self.file.get(start + 4..start + 8)?.try_into().ok()?;
        let (header, size) = match number(self.file, start, 4)? {
            0 => (8, end.checked_sub(start)?),
            1 => (16, number(self.file, start + 8, 8)?),
            size => (8, size),
        };
        let box_end = start.checked_add(size).filter(|e| size >= header && *e <= end)?;
        self.range.start = box_end;
        Some((kind, start + header..box_end))
    }
}

fn number(bytes: &[u8], at: usize, len: usize) -> Option<usize> {
    Some(bytes.get(at..at.checked_add(len)?)?.iter().fold(0, |n, b| n << 8 | usize::from(*b)))
}

/// Reads numbers one after the other.
struct Reader<'a> {
    file: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn next(&mut self, len: usize) -> Option<usize> {
        let value = number(self.file, self.at, len)?;
        self.at += len;
        Some(value)
    }
}

#[derive(Clone, Debug)]
enum Property {
    Size(u32, u32),
    /// Clockwise quarter turns.
    Rotation(u8),
    /// Whether left and right are swapped, and not top and bottom.
    Mirror(bool),
    /// The matrix coefficients, and whether the full range is used.
    Color(u8, bool),
    /// An image that is the alpha channel of another.
    Alpha,
    Other,
}

impl Property {
    fn color(&self) -> Option<(u8, bool)> {
        if let Property::Color(matrix, is_full) = self { Some((*matrix, *is_full)) } else { None }
    }
}

struct Container<'a> {
    file: &'a [u8],
    primary: usize,
    /// Item numbers with where their data is.
    items: Vec<(usize, Vec<Range<usize>>)>,
    properties: Vec<Property>,
    /// Item numbers with an index into `properties`.
    associations: Vec<(usize, usize)>,
    /// Pairs of an auxiliary image and what it belongs to.
    auxiliary: Vec<(usize, usize)>,
}

impl<'a> Container<'a> {
    fn parse(file: &'a [u8]) -> Option<Container<'a>> {
        let mut top = Boxes { file, range: 0..file.len() };
        let (_, meta) = top.find(|(kind, _)| kind == b"meta")?;
        let mut container = Container {
            file,
            primary: 0,
            items: Vec::new(),
            properties: Vec::new(),
            associations: Vec::new(),
            auxiliary: Vec::new(),
        };
        // The first four bytes are its version and flags.
        let children: Vec<_> = Boxes { file, range: meta.start + 4..meta.end }.collect();
        let data = children.iter().find(|(kind, _)| kind == b"idat").map_or(0..0, |(_, range)| range.clone());
        for (kind, range) in children {
            let mut reader = Reader { file, at: range.start };
            let version = number(file, range.start, 1)?;
            match &kind {
                b"pitm" => {
                    reader.next(4)?;
                    container.primary = reader.next(if version == 0 { 2 } else { 4 })?;
                }
                b"iloc" => container.parse_locations(reader, version, &data)?,
                b"iprp" => {
                    for (kind, range) in (Boxes { file, range }) {
                        match &kind {
                            b"ipco" => {
                                let boxes = Boxes { file, range };
                                container.properties = boxes.map(|(kind, range)| property(file, kind, range)).collect();
                            }
                            b"ipma" => container.parse_associations(Reader { file, at: range.start })?,
                            _ => {}
                        }
                    }
                }
                b"iref" => {
                    let id_size = if version == 0 { 2 } else { 4 };
                    for (kind, range) in (Boxes { file, range: range.start + 4..range.end }) {
                        let mut reader = Reader { file, at: range.start };
                        let from = reader.next(id_size)?;
                        for _ in 0..reader.next(2)? {
                            let to = reader.next(id_size)?;
                            if &kind == b"auxl" {
                                container.auxiliary.push((from, to));
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        Some(container)
    }

    fn parse_locations(&mut self, mut reader: Reader, version: usize, data: &Range<usize>) -> Option<()> {
        reader.next(4)?;
        let sizes = reader.next(2)?;
        let (offset_size, length_size, base_size) = (sizes >> 12, sizes >> 8 & 15, sizes >> 4 & 15);
        let index_size = if version > 0 { sizes & 15 } else { 0 };
        if [offset_size, length_size, base_size, index_size].iter().any(|s| *s > 8) {
            return None;
        }
        let id_size = if version < 2 { 2 } else { 4 };
        for _ in 0..reader.next(id_size)? {
            let id = reader.next(id_size)?;
            let method = if version > 0 { reader.next(2)? & 15 } else { 0 };
            reader.next(2)?;
            let base = reader.next(base_size)?;
            let mut extents = Vec::new();
            for _ in 0..reader.next(2)? {
                reader.next(index_size)?;
                let start = base.checked_add(reader.next(offset_size)?)?;
                let length = reader.next(length_size)?;
                // Offsets are from the start of the file or of "idat".
                let area = if method == 1 { data.clone() } else { 0..self.file.len() };
                let start = area.start.checked_add(start)?;
                let end = if length == 0 { area.end } else { start.checked_add(length)?.min(area.end) };
                extents.push(start.min(end)..end);
            }
            self.items.push((id, extents));
        }
        Some(())
    }

    fn parse_associations(&mut self, mut reader: Reader) -> Option<()> {
        let version_and_flags = reader.next(4)?;
        let (id_size, index_size) =
            (if version_and_flags >> 24 == 0 { 2 } else { 4 }, if version_and_flags & 1 == 0 { 1 } else { 2 });
        for _ in 0..reader.next(4)? {
            let id = reader.next(id_size)?;
            for _ in 0..reader.next(1)? {
                // The highest bit says whether it is essential.
                let index = reader.next(index_size)? & ((1 << (index_size * 8 - 1)) - 1);
                if let Some(index) = index.checked_sub(1) {
                    self.associations.push((id, index));
                }
            }
        }
        Some(())
    }

    fn properties(&self, item: usize) -> impl Iterator<Item = &Property> {
        self.associations.iter().filter(move |(id, _)| *id == item).filter_map(|(_, i)| self.properties.get(*i))
    }

    /// The size that the main image is stored in.
    fn size(&self) -> Option<(u32, u32)> {
        self.properties(self.primary).find_map(|p| if let Property::Size(w, h) = p { Some((*w, *h)) } else { None })
    }

    fn turn(&self) -> Turn {
        let mut turn = Turn::default();
        for property in self.properties(self.primary) {
            match property {
                // Turning a mirror image goes the other way.
                Property::Rotation(quarters) => {
                    let quarters = if turn.mirror { 4 - quarters } else { *quarters };
                    turn.quarters = (turn.quarters + quarters) % 4;
                }
                Property::Mirror(horizontal) => {
                    turn.mirror = !turn.mirror;
                    if !horizontal {
                        turn.quarters = (turn.quarters + 2) % 4;
                    }
                }
                _ => {}
            }
        }
        turn
    }

    fn alpha_item(&self) -> Option<usize> {
        let is_alpha = |item: &usize| self.properties(*item).any(|p| matches!(p, Property::Alpha));
        self.auxiliary.iter().filter(|(_, to)| *to == self.primary).map(|(from, _)| *from).find(is_alpha)
    }

    fn data(&self, item: usize) -> Option<Vec<u8>> {
        let (_, extents) = self.items.iter().find(|(id, _)| *id == item)?;
        let mut data = Vec::new();
        for extent in extents {
            // Overlapping extents could make this much larger than the file.
            if data.len() + extent.len() > self.file.len() {
                return None;
            }
            data.extend_from_slice(&self.file[extent.clone()]);
        }
        // The decoder does not take an empty picture well.
        Some(data).filter(|d| !d.is_empty())
    }
}

fn property(file: &[u8], kind: [u8; 4], range: Range<usize>) -> Property {
    let at = |offset: usize, len: usize| number(file, range.start + offset, len).unwrap_or(0);
    match &kind {
        b"ispe" => Property::Size(at(4, 4) as u32, at(8, 4) as u32),
        b"irot" => Property::Rotation((4 - (at(0, 1) & 3) as u8) % 4),
        b"imir" => Property::Mirror(at(0, 1) & 1 == 1),
        b"colr" if file[range.clone()].starts_with(b"nclx") => Property::Color(at(9, 1) as u8, at(10, 1) >> 7 == 1),
        b"auxC" => {
            let name = file.get(range.start + 4..range.end).unwrap_or_default();
            let is_alpha = name.starts_with(b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha\0");
            if is_alpha { Property::Alpha } else { Property::Other }
        }
        _ => Property::Other,
    }
}

/// The size, and what there is to know about the frames if it is an animation.
pub fn info(bytes: &[u8]) -> Option<((u32, u32), Option<Frames>)> {
    if let Some(movie) = Movie::parse(bytes) {
        return Some((movie.color.size, Some(Frames { are_many: true, plays: movie.plays })));
    }
    let container = Container::parse(bytes)?;
    Some((container.turn().size(container.size()?), None))
}

pub fn decode(bytes: &[u8], to: (u32, u32)) -> Option<Bitmap> {
    let container = Container::parse(bytes)?;
    let size = container.size()?;
    let turn = container.turn();
    let decode = |item: usize| Av1::new(size)?.next(container.data(item)?);
    let picture = decode(container.primary)?;
    let alpha = container.alpha_item().and_then(decode);
    let color = container.properties(container.primary).find_map(Property::color);
    let scaler = Scaler::new(size, turn.size(to));
    render(&picture, alpha.as_ref(), color, scaler).map(|b| turn.apply(b))
}

fn render(picture: &Picture, alpha: Option<&Picture>, color: Option<(u8, bool)>, mut scaler: Scaler) -> Option<Bitmap> {
    let (width, height) = (picture.width() as usize, picture.height() as usize);
    let mut colors = Rows::new(picture, color);
    let mut rgb = vec![0; width * 3];
    if let Some(alpha) = alpha {
        let mut alphas = Rows::new(alpha, None);
        let (mut grey, mut rgba) = (vec![0; width * 3], vec![0; width * 4]);
        for y in 0..height {
            colors.read(y, &mut rgb);
            alphas.read(y, &mut grey);
            let (colors, alphas) = (rgb.as_chunks::<3>().0, grey.as_chunks::<3>().0);
            for ((out, [r, g, b]), [alpha, ..]) in rgba.as_chunks_mut::<4>().0.iter_mut().zip(colors).zip(alphas) {
                *out = [*r, *g, *b, *alpha];
            }
            scaler.push::<4>(&rgba);
        }
    } else {
        for y in 0..height {
            colors.read(y, &mut rgb);
            scaler.push::<3>(&rgb);
        }
    }
    scaler.finish()
}

/// Decodes pictures that can depend on earlier ones.
struct Av1 {
    decoder: Decoder,
    size: (u32, u32),
}

impl Av1 {
    fn new((width, height): (u32, u32)) -> Option<Av1> {
        let mut settings = Settings::new();
        let threads = (u64::from(width) * u64::from(height) / u64::from(PIXELS_PER_THREAD)) as u32;
        settings.set_n_threads(threads.clamp(1, MAX_THREADS));
        settings.set_max_frame_delay(1);
        settings.set_frame_size_limit(super::MAX_PIXELS as u32);
        settings.set_all_layers(false);
        Some(Av1 { decoder: Decoder::with_settings(&settings).ok()?, size: (width, height) })
    }

    /// `None` if the data is damaged or does not have the right size.
    fn next(&mut self, data: Vec<u8>) -> Option<Picture> {
        let mut sent = self.decoder.send_data(data, None, None, None);
        let mut last = None;
        loop {
            match self.decoder.get_picture() {
                Ok(picture) => last = Some(picture),
                Err(Error::Again) if matches!(sent, Err(Error::Again)) => sent = self.decoder.send_pending_data(),
                Err(Error::Again) => break,
                Err(_) => return None,
            }
        }
        last.filter(|p| (p.width(), p.height()) == self.size)
    }
}

/// An animation that is being decoded.
pub struct Sequence {
    file: Arc<[u8]>,
    color: Track,
    alpha: Option<Track>,
    decoder: Av1,
    alpha_decoder: Option<Av1>,
    /// The number of the next frame.
    next: usize,
}

impl Sequence {
    pub fn open(file: Arc<[u8]>) -> Option<Sequence> {
        let Movie { color, alpha, .. } = Movie::parse(&file)?;
        let decoder = Av1::new(color.size)?;
        let alpha_decoder = if alpha.is_some() { Some(Av1::new(color.size)?) } else { None };
        Some(Sequence { file, color, alpha, decoder, alpha_decoder, next: 0 })
    }

    /// Hands the memory back if there are no more frames.
    pub fn next(&mut self, size: (u32, u32), pixels: Vec<u32>) -> Result<Frame, Vec<u32>> {
        let Some(sample) = self.color.samples.get(self.next) else { return Err(pixels) };
        let data = |sample: &Sample| self.file[sample.range.clone()].to_vec();
        let picture = self.decoder.next(data(sample));
        let alpha = self.alpha.as_ref().and_then(|track| track.samples.get(self.next)).map(data);
        let alpha = alpha.zip(self.alpha_decoder.as_mut()).and_then(|(data, decoder)| decoder.next(data));
        self.next += 1;
        let picture = picture.ok_or_else(Vec::new)?;
        let scaler = Scaler::reusing(self.color.size, size, pixels);
        let bitmap = render(&picture, alpha.as_ref(), self.color.color, scaler).ok_or_else(Vec::new)?;
        Ok(Frame { bitmap, delay: sample.duration })
    }

    /// The first frame never depends on others.
    pub fn rewind(&mut self) {
        self.next = 0;
        self.decoder.decoder.flush();
        if let Some(alpha) = &mut self.alpha_decoder {
            alpha.decoder.flush();
        }
    }
}

/// Converts the rows of a picture to RGB (ITU-T H.273 section 8.3).
struct Rows {
    layout: PixelLayout,
    planes: Vec<(re_rav1d::dav1d::Plane, usize)>,
    is_wide: bool,
    /// Samples of the current row, if they have more than eight bits.
    wide: [Vec<u16>; 3],
    factors: Factors,
}

/// In units of 1/65536, going from the picture's range to 0..=255.
#[derive(Clone, Copy)]
struct Factors {
    black: i32,
    center: i32,
    luma: i32,
    red_v: i32,
    green_u: i32,
    green_v: i32,
    blue_u: i32,
    /// Whether the planes are green, blue and red.
    is_gbr: bool,
}

impl Rows {
    fn new(picture: &Picture, color: Option<(u8, bool)>) -> Rows {
        use pixel::MatrixCoefficients as Matrix;
        let bits = picture.bits_per_component().map_or(8, |b| b.0 as u32);
        let from_picture = match picture.matrix_coefficients() {
            Matrix::Identity => 0,
            Matrix::BT709 => 1,
            Matrix::BT2020NonConstantLuminance | Matrix::BT2020ConstantLuminance => 9,
            _ => 2,
        };
        let is_full = matches!(picture.color_range(), pixel::YUVRange::Full);
        let (matrix, is_full) = color.unwrap_or((from_picture, is_full));
        // How much red and blue contribute to the brightness.
        let (red, blue) = match matrix {
            1 => (0.2126, 0.0722),
            9 | 10 => (0.2627, 0.0593),
            _ => (0.299, 0.114),
        };
        let green = 1.0 - red - blue;
        let unit = f64::from(1u32 << (bits - 8));
        let max = f64::from((1u32 << bits) - 1);
        let (luma_range, chroma_range) = if is_full { (max, max) } else { (219.0 * unit, 224.0 * unit) };
        let fixed = |n: f64| (n * 255.0 * 65536.0).round() as i32;
        let chroma = |n: f64| fixed(2.0 * n / chroma_range);
        let factors = Factors {
            black: if is_full { 0 } else { 16 << (bits - 8) },
            center: 128 << (bits - 8),
            luma: fixed(1.0 / luma_range),
            red_v: chroma(1.0 - red),
            green_u: -chroma((1.0 - blue) * blue / green),
            green_v: -chroma((1.0 - red) * red / green),
            blue_u: chroma(1.0 - blue),
            is_gbr: matrix == 0,
        };
        let layout = picture.pixel_layout();
        let components = [Component::Y, Component::U, Component::V];
        let count = if layout == PixelLayout::I400 { 1 } else { 3 };
        let planes = components[..count].iter().map(|c| (picture.plane(*c), picture.stride(*c) as usize)).collect();
        Rows { layout, planes, is_wide: picture.bit_depth() > 8, wide: Default::default(), factors }
    }

    fn read(&mut self, y: usize, out: &mut [u8]) {
        let is_half = |i: usize| i > 0 && self.layout == PixelLayout::I420;
        let row = |i: usize| {
            let (plane, stride) = self.planes.get(i)?;
            let y = if is_half(i) { y / 2 } else { y };
            Some(&plane[y * stride..(y + 1) * stride])
        };
        let half_width = matches!(self.layout, PixelLayout::I420 | PixelLayout::I422);
        let rows = [row(0), row(1), row(2)].map(Option::unwrap_or_default);
        if self.is_wide {
            for (wide, row) in self.wide.iter_mut().zip(rows) {
                wide.clear();
                wide.extend(row.as_chunks::<2>().0.iter().map(|b| u16::from_ne_bytes(*b)));
            }
            let [y, u, v] = &self.wide;
            convert(y, u, v, half_width, self.factors, out);
        } else {
            let [y, u, v] = rows;
            convert(y, u, v, half_width, self.factors, out);
        }
    }
}

fn convert<T: Copy + Into<i32>>(y: &[T], u: &[T], v: &[T], half_width: bool, factors: Factors, out: &mut [u8]) {
    let (out, _) = out.as_chunks_mut::<3>();
    let byte = |n: i32| (n >> 16).clamp(0, 255) as u8;
    let f = factors;
    let luma = |y: T| (y.into() - f.black) * f.luma + (1 << 15);
    if u.is_empty() {
        out.iter_mut().zip(y).for_each(|(out, y)| *out = [byte(luma(*y)); 3]);
    } else if f.is_gbr {
        for ((out, g), (b, r)) in out.iter_mut().zip(y).zip(u.iter().zip(v)) {
            *out = [byte(luma(*r)), byte(luma(*g)), byte(luma(*b))];
        }
    } else {
        let color = |u: T, v: T| {
            let (u, v) = (u.into() - f.center, v.into() - f.center);
            [f.red_v * v, f.green_u * u + f.green_v * v, f.blue_u * u]
        };
        let pixel = |y: T, [r, g, b]: [i32; 3]| {
            let y = luma(y);
            [byte(y + r), byte(y + g), byte(y + b)]
        };
        if half_width {
            for ((out, y), (u, v)) in out.chunks_mut(2).zip(y.chunks(2)).zip(u.iter().zip(v)) {
                let color = color(*u, *v);
                out.iter_mut().zip(y).for_each(|(out, y)| *out = pixel(*y, color));
            }
        } else {
            for ((out, y), (u, v)) in out.iter_mut().zip(y).zip(u.iter().zip(v)) {
                *out = pixel(*y, color(*u, *v));
            }
        }
    }
}
