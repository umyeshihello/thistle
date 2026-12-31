//! Playing animated images. One frame is shown and the next one is decoded
//! ahead of time, and that is all there ever is in memory.

use super::{ImageId, Images, State};
use crate::image::{Animation, Bitmap, Frame};
use std::time::{Duration, Instant};

pub(super) struct Player {
    /// Tells apart what is still being decoded for an earlier one.
    number: u32,
    pub(super) size: (u32, u32),
    pub(super) is_visible: bool,
    /// Once it is decoded, and never after the end.
    next: Option<(Animation, Frame)>,
    /// When the next frame has to be shown. `None` before the first one.
    due: Option<Instant>,
}

/// Decodes the next frame of an animation in the background.
pub struct FrameJob {
    image: ImageId,
    player: u32,
    animation: Animation,
    size: (u32, u32),
    /// Memory of an earlier frame.
    pixels: Vec<u32>,
}

impl FrameJob {
    pub fn run(&mut self) -> Option<Frame> {
        self.animation.next(self.size, std::mem::take(&mut self.pixels))
    }
}

impl Images {
    /// Starts to play an image, from the beginning.
    pub(super) fn play(&mut self, id: ImageId, size: (u32, u32)) -> Option<FrameJob> {
        let entry = &mut self.entries[id as usize];
        let State::Ready(image) = &entry.state else { return None };
        let animation = image.animation()?;
        self.last_player += 1;
        let number = self.last_player;
        entry.player = Some(Player { number, size, is_visible: true, next: None, due: None });
        Some(FrameJob { image: id, player: number, animation, size, pixels: Vec::new() })
    }

    /// Animations that are not visible stop where they are.
    pub fn set_visible(&mut self, id: ImageId, is_visible: bool) {
        if let Some(player) = &mut self.entries[id as usize].player {
            player.is_visible = is_visible;
        }
    }

    /// Takes in a frame. Returns whether the page needs a new layout.
    pub fn frame_decoded(&mut self, job: FrameJob, frame: Option<Frame>, now: Instant) -> bool {
        let entry = &mut self.entries[job.image as usize];
        let Some(player) = entry.player.as_mut().filter(|p| p.number == job.player) else { return false };
        match frame {
            Some(frame) => {
                player.next = Some((job.animation, frame));
                player.due.get_or_insert(now);
            }
            // It is over, and the last frame stays.
            None if player.due.is_some() => {}
            None => {
                (entry.player, entry.bitmap) = (None, None);
                entry.state = State::Failed;
                return true;
            }
        }
        false
    }

    /// When the next frame of any animation has to be shown.
    pub fn next_frame_at(&self) -> Option<Instant> {
        let players = self.entries.iter().filter_map(|e| e.player.as_ref());
        players.filter(|p| p.is_visible && p.next.is_some()).filter_map(|p| p.due).min()
    }

    /// Shows all frames that are due. Returns which images have changed, and
    /// what has to be decoded next.
    pub fn advance(&mut self, now: Instant) -> (Vec<ImageId>, Vec<FrameJob>) {
        let (mut changed, mut jobs) = (Vec::new(), Vec::new());
        for (id, entry) in (0..).zip(&mut self.entries) {
            let Some(player) = entry.player.as_mut().filter(|p| p.is_visible) else { continue };
            let Some(due) = player.due.filter(|due| *due <= now) else { continue };
            let Some((animation, frame)) = player.next.take() else { continue };
            // Small delays are made up for, but not those from being paused.
            let is_late = now - due > frame.delay.max(Duration::from_millis(50));
            player.due = Some(if is_late { now } else { due } + frame.delay);
            let old: Option<Bitmap> = entry.bitmap.replace(frame.bitmap);
            changed.push(id);
            jobs.push(FrameJob {
                image: id,
                player: player.number,
                animation,
                size: player.size,
                pixels: old.map_or_else(Vec::new, |b| b.pixels),
            });
        }
        (changed, jobs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::Image;
    use crate::url::Url;

    #[test]
    fn timing() {
        let mut images = Images::new(Url::parse("http://a/").unwrap());
        let id = images.for_url("x").unwrap();
        // Three frames of 100 ms, two times.
        images.loaded(id, Image::new(include_bytes!("../../tests/animations/twice.gif")[..].into()));
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut job = images.play(id, (4, 4)).unwrap();
        let mut shown = Vec::new();
        for ms in [0, 100, 210, 300, 400, 500] {
            let frame = job.run();
            assert!(!images.frame_decoded(job, frame, at(ms)));
            assert!(images.next_frame_at().unwrap() <= at(ms));
            let (changed, mut jobs) = images.advance(at(ms));
            assert_eq!(changed, [id]);
            assert!(images.advance(at(ms + 50)).0.is_empty(), "the next one is not decoded yet");
            job = jobs.pop().unwrap();
            shown.push(images.bitmap(id).unwrap().pixels[0]);
        }
        assert_eq!(shown[..3], shown[3..]);
        assert!(shown[0] != shown[1] && shown[1] != shown[2]);
        let frame = job.run();
        assert!(frame.is_none());
        assert!(!images.frame_decoded(job, frame, at(600)));
        assert_eq!(images.next_frame_at(), None);
        assert_eq!(images.bitmap(id).unwrap().pixels[0], shown[5], "stays at the end");
    }

    #[test]
    fn pausing() {
        let mut images = Images::new(Url::parse("http://a/").unwrap());
        let id = images.for_url("x").unwrap();
        images.loaded(id, Image::new(include_bytes!("../../tests/animations/twice.gif")[..].into()));
        let start = Instant::now();
        let mut job = images.play(id, (4, 4)).unwrap();
        for _ in 0..2 {
            let frame = job.run();
            images.frame_decoded(job, frame, start);
            job = match images.advance(start).1.pop() {
                Some(job) => job,
                None => break,
            };
        }
        images.set_visible(id, false);
        assert_eq!(images.next_frame_at(), None);
        let later = start + Duration::from_secs(60);
        assert!(images.advance(later).0.is_empty());
        images.set_visible(id, true);
        // The rest does not happen all at once.
        assert_eq!(images.advance(later).0, [id]);
        let due = images.entries[id as usize].player.as_ref().unwrap().due;
        assert_eq!(due, Some(later + Duration::from_millis(100)));
        images.sleep();
        assert!(images.entries[id as usize].player.is_none());
    }
}
