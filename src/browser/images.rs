//! Decides when the images of a page are loaded, decoded and dropped.

use super::{Browser, RELAYOUT_INTERVAL};
use crate::images::ImageId;
use crate::layout::ItemKind;
use crate::loader::Task;
use std::collections::HashMap;
use std::time::Instant;

// How far from the visible part of the page something happens, in multiples of
// the window's height.
const LOAD_DISTANCE: f32 = 3.0;
const DECODE_DISTANCE: f32 = 1.0;
const KEEP_DISTANCE: f32 = 2.0;

/// What is known about an image that is used on the page.
struct Use {
    /// Of the closest place where it is used.
    distance: f32,
    /// The largest of the sizes that are needed soon.
    size: (f32, f32),
    is_lazy: bool,
}

impl Browser {
    /// Starts whatever the current position on the page calls for.
    pub(super) fn update_images(&mut self) {
        let Some(layout) = self.page.current_layout() else { return };
        if layout.images.is_empty() {
            return;
        }
        let (top, height) = (self.page.scroll, self.view().h.max(1.0));
        let mut uses: HashMap<ImageId, Use> = HashMap::new();
        for item in &layout.items {
            let ItemKind::Image(index) = item.kind else { continue };
            let placed = &layout.images[index as usize];
            let gap = (item.rect.y - top - height).max(top - item.rect.y - item.rect.h).max(0.0);
            let distance = gap / height;
            let is_lazy =
                self.page.doc.attr(item.node, "loading").is_some_and(|l| l.trim().eq_ignore_ascii_case("lazy"));
            let used = uses.entry(placed.image).or_insert(Use { distance, size: (0.0, 0.0), is_lazy });
            used.distance = used.distance.min(distance);
            used.is_lazy &= is_lazy;
            if let Some((w, h)) = self.page.images.size(placed.image).filter(|_| distance <= DECODE_DISTANCE) {
                let tile = placed.tile(item.rect, (w * self.scale, h * self.scale));
                used.size = (used.size.0.max(tile.w), used.size.1.max(tile.h));
            }
        }

        let images = &mut self.page.images;
        images.retain_bitmaps(|id| uses.get(&id).is_some_and(|u| u.distance <= KEEP_DISTANCE));
        let mut uses: Vec<_> = uses.into_iter().collect();
        uses.sort_by(|a, b| a.1.distance.total_cmp(&b.1.distance).then(a.0.cmp(&b.0)));
        for (id, used) in uses {
            // Images of unknown size move what comes after them, so it is good
            // to have them early.
            let is_close = used.distance <= LOAD_DISTANCE || images.is_unsized(id) && !used.is_lazy;
            if is_close && let Some(request) = images.start_loading(id) {
                (self.start)(self.visit, self.cancel.clone(), Task::Image(id, request));
            }
            if used.size.0 > 0.0
                && used.size.1 > 0.0
                && let Some((image, size)) = images.start_decoding(id, used.size)
            {
                (self.start)(self.visit, self.cancel.clone(), Task::Decode(id, image, size));
            }
        }
    }

    /// Makes room for images that have arrived. Layouts are spaced out when
    /// many images arrive one after the other.
    pub(super) fn schedule_relayout(&mut self) {
        let due = self.last_relayout + RELAYOUT_INTERVAL;
        if due <= Instant::now() {
            self.relayout_in_place();
        } else {
            self.relayout_due = Some(due);
        }
    }

    /// When `tick` has to be called, if at all.
    pub fn wake_at(&self) -> Option<Instant> {
        self.relayout_due
    }

    /// Does what has been put off until now.
    pub fn tick(&mut self) {
        if self.relayout_due.is_some_and(|due| due <= Instant::now()) {
            self.relayout_in_place();
        }
    }

    /// Lays the page out again without moving what the user is looking at.
    fn relayout_in_place(&mut self) {
        let scroll = self.page.scroll;
        // The first thing that starts in view, which stays where it is.
        let anchor = self.page.current_layout().filter(|_| scroll > 0.0).and_then(|layout| {
            let item = layout.items.iter().find(|i| i.rect.y >= scroll && self.page.doc.text_span(i.node).is_some())?;
            Some((item.node, item.rect.y))
        });
        let selection = self.selection;
        self.page.drop_layout();
        self.relayout();
        let Some(layout) = self.page.current_layout() else { return };
        self.selection = selection.and_then(|s| s.moved(layout));
        let moved = anchor.and_then(|(node, y)| {
            let item = layout.items.iter().find(|i| i.node == node)?;
            Some(item.rect.y - y)
        });
        if let Some(distance) = moved.filter(|d| *d != 0.0) {
            self.page.scroll = scroll;
            self.scroll_by(distance);
        }
    }
}
