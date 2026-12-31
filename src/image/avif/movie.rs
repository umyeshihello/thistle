//! Animated AVIF files, which are movies without sound (ISO/IEC 14496-12).

use super::{Boxes, Property, Reader, number, property};
use std::ops::Range;
use std::time::Duration;

/// Files can claim to have more frames than could ever be in them.
const MAX_FRAMES: usize = 100_000;

pub struct Movie {
    pub color: Track,
    pub alpha: Option<Track>,
    /// How often to play it. `None` is forever.
    pub plays: Option<u32>,
}

pub struct Track {
    id: usize,
    /// What it contains.
    handler: [u8; 4],
    /// The track that it is the alpha channel of.
    belongs_to: Option<usize>,
    plays: Option<u32>,
    pub size: (u32, u32),
    /// The matrix coefficients, and whether the full range is used.
    pub color: Option<(u8, bool)>,
    pub samples: Vec<Sample>,
}

/// One frame.
pub struct Sample {
    /// Where it is in the file.
    pub range: Range<usize>,
    pub duration: Duration,
}

impl Movie {
    /// `None` if the file has no more than one frame.
    pub fn parse(file: &[u8]) -> Option<Movie> {
        let movie = find(file, 0..file.len(), b"moov")?;
        let tracks = Boxes { file, range: movie }.filter(|(kind, _)| kind == b"trak");
        let mut tracks: Vec<Track> = tracks.filter_map(|(_, range)| Track::parse(file, range)).collect();
        let main = tracks.iter().position(|t| matches!(&t.handler, b"pict" | b"vide") && t.belongs_to.is_none())?;
        let color = tracks.swap_remove(main);
        let alpha = tracks.into_iter().find(|t| &t.handler == b"auxv" && t.belongs_to == Some(color.id));
        (color.samples.len() > 1).then_some(Movie { plays: color.plays, color, alpha })
    }
}

fn find(file: &[u8], range: Range<usize>, name: &[u8; 4]) -> Option<Range<usize>> {
    Boxes { file, range }.find(|(kind, _)| kind == name).map(|(_, range)| range)
}

/// The version of a box, and the numbers after it and the flags.
fn open(file: &[u8], range: Range<usize>) -> Option<(usize, Reader<'_>)> {
    Some((number(file, range.start, 1)?, Reader { file, at: range.start + 4 }))
}

impl Track {
    fn parse(file: &[u8], range: Range<usize>) -> Option<Track> {
        let inside = |range: &Range<usize>, path: &[&[u8; 4]]| {
            path.iter().try_fold(range.clone(), |range, name| find(file, range, name))
        };
        let (version, mut header) = open(file, inside(&range, &[b"tkhd"])?)?;
        // Times have twice the size in later versions.
        let time = if version == 0 { 4 } else { 8 };
        header.next(2 * time)?;
        let id = header.next(4)?;
        header.next(4)?;
        let length = header.next(time)?;
        let is_endless = length == number(&[255; 8], 0, time)?;

        let media = inside(&range, &[b"mdia"])?;
        let handler = inside(&media, &[b"hdlr"])?.start + 8;
        let handler = file.get(handler..handler + 4)?.try_into().ok()?;
        let (version, mut header) = open(file, inside(&media, &[b"mdhd"])?)?;
        header.next(if version == 0 { 8 } else { 16 })?;
        let units_per_second = header.next(4)?.max(1);

        let table = inside(&media, &[b"minf", b"stbl"])?;
        // Skips the version, the flags and the number of descriptions.
        let description = inside(&table, &[b"stsd"])?;
        let description = find(file, description.start + 8..description.end, b"av01")?;
        let side = |at: usize| number(file, description.start + at, 2).map(|n| n as u32);
        let size = (side(24)?, side(26)?);
        let extra = Boxes { file, range: (description.start + 78).min(description.end)..description.end };
        let color = extra.map(|(kind, range)| property(file, kind, range)).find_map(|p| Property::color(&p));

        let belongs_to = inside(&range, &[b"tref", b"auxl"]).and_then(|r| number(file, r.start, 4));
        let plays = inside(&range, &[b"edts", b"elst"]).and_then(|range| {
            let repeats = number(file, range.start + 3, 1)? & 1 == 1;
            let (version, mut edits) = open(file, range)?;
            edits.next(4)?;
            let part = edits.next(if version == 0 { 4 } else { 8 })?.max(1);
            match repeats {
                true if is_endless => None,
                true => Some(u32::try_from(length.div_ceil(part)).unwrap_or(u32::MAX)),
                false => Some(1),
            }
        });
        let samples = samples(file, &table, units_per_second)?;
        Some(Track { id, handler, belongs_to, plays, size, color, samples })
    }
}

/// Puts the tables together that say where frames are and how long they last.
fn samples(file: &[u8], table: &Range<usize>, units_per_second: usize) -> Option<Vec<Sample>> {
    let open = |name: &[u8; 4]| open(file, find(file, table.clone(), name)?).map(|(_, reader)| reader);
    let mut sizes = open(b"stsz")?;
    let common_size = sizes.next(4)?;
    let count = sizes.next(4)?.min(MAX_FRAMES);
    let mut durations = open(b"stts")?;
    durations.next(4)?;
    let (mut same_left, mut duration) = (0, Duration::ZERO);
    // Which chunk is the first to have some number of samples.
    let mut runs = open(b"stsc")?;
    let mut runs_left = runs.next(4)?;
    let mut run = |runs: &mut Reader| {
        runs_left = runs_left.checked_sub(1)?;
        let (first, count) = (runs.next(4)?, runs.next(4)?);
        runs.next(4)?;
        Some((first, count))
    };
    let (_, mut per_chunk) = run(&mut runs)?;
    let mut next_run = run(&mut runs);
    let (mut chunks, offset_size) = match open(b"stco") {
        Some(chunks) => (chunks, 4),
        None => (open(b"co64")?, 8),
    };

    let mut samples = Vec::new();
    for chunk in 1..=chunks.next(4)? {
        if let Some((_, count)) = next_run.filter(|(first, _)| *first == chunk) {
            per_chunk = count;
            next_run = run(&mut runs);
        }
        let mut at = chunks.next(offset_size)?;
        for _ in 0..per_chunk {
            if samples.len() == count {
                return Some(samples);
            }
            if same_left == 0 {
                // Without more of them, the last one is used again.
                if let (Some(count), Some(units)) = (durations.next(4), durations.next(4)) {
                    same_left = count;
                    duration = Duration::from_secs_f64(units as f64 / units_per_second as f64);
                }
            }
            same_left = same_left.saturating_sub(1);
            let size = if common_size > 0 { common_size } else { sizes.next(4)? };
            let end = at.checked_add(size)?;
            if size == 0 || end > file.len() {
                return Some(samples); // Incomplete files play as far as they go.
            }
            samples.push(Sample { range: at..end, duration });
            at = end;
        }
    }
    Some(samples)
}
