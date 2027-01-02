//! Scrolling with the middle mouse button, as programs on Windows do. The
//! further the mouse is from where the button was pressed, the faster it goes.
//!
//! A click keeps scrolling until the next one. Holding the button while moving
//! the mouse scrolls until it is released.

use super::{Browser, Drag};
use std::time::{Duration, Instant};

/// How far the mouse has to be away, in unscaled pixels, for anything to happen.
const REST_DISTANCE: f32 = 15.0;
/// Enough for most screens to show something new each time.
const FRAME: Duration = Duration::from_millis(16);
/// The longest time to catch up on, so that nothing jumps after a break.
const MAX_STEP: Duration = Duration::from_millis(50);

#[derive(Clone, Copy)]
pub(super) struct Autoscroll {
    /// Where the button was pressed.
    pub origin: (f32, f32),
    last_step: Instant,
    /// The part of a pixel that is still to be scrolled.
    rest: f32,
    /// Whether the mouse has been far enough away to scroll.
    has_moved: bool,
}

impl Browser {
    pub fn middle_pressed(&mut self) {
        if self.stop_autoscroll() || !matches!(self.drag, Drag::Nothing) {
            return;
        }
        let origin = self.mouse;
        // Without a scroll bar, there is nothing to scroll.
        if self.view().contains(origin.0, origin.1) && self.thumb().is_some() {
            self.drag = Drag::Autoscroll(Autoscroll { origin, last_step: Instant::now(), rest: 0.0, has_moved: false });
            self.hovered = None;
            self.needs_redraw = true;
        }
    }

    pub fn middle_released(&mut self) {
        if let Drag::Autoscroll(Autoscroll { has_moved: true, .. }) = self.drag {
            self.stop_autoscroll();
        }
    }

    /// Returns whether there was anything to stop.
    pub fn stop_autoscroll(&mut self) -> bool {
        let is_active = matches!(self.drag, Drag::Autoscroll(_));
        if is_active {
            self.drag = Drag::Nothing;
            self.needs_redraw = true;
            self.update_hover();
        }
        is_active
    }

    /// Notices when the mouse leaves the place where it was pressed.
    pub(super) fn aim_autoscroll(&mut self) {
        let is_moving = self.autoscroll_speed() != 0.0;
        if let Drag::Autoscroll(scroll) = &mut self.drag {
            scroll.has_moved |= is_moving;
        }
    }

    /// In pixels per second, downwards.
    fn autoscroll_speed(&self) -> f32 {
        let Drag::Autoscroll(scroll) = self.drag else { return 0.0 };
        let distance = (self.mouse.1 - scroll.origin.1) / self.scale;
        if distance.abs() < REST_DISTANCE {
            return 0.0;
        }
        // Slow enough for reading when close, and about 2,300 at a distance of 300.
        (0.008 * distance.abs().powf(2.2)).copysign(distance) * self.scale
    }

    /// When to scroll next. Never while the mouse rests or the page is at its end.
    pub(super) fn next_autoscroll_at(&self) -> Option<Instant> {
        let Drag::Autoscroll(scroll) = self.drag else { return None };
        let speed = self.autoscroll_speed();
        let has_room = if speed < 0.0 { self.page.scroll > 0.0 } else { self.page.scroll < self.max_scroll() };
        (speed != 0.0 && has_room && !self.is_hidden).then(|| scroll.last_step + FRAME)
    }

    pub(super) fn autoscroll(&mut self, now: Instant) {
        if self.next_autoscroll_at().is_none_or(|due| due > now) {
            return;
        }
        let speed = self.autoscroll_speed();
        let Drag::Autoscroll(scroll) = &mut self.drag else { return };
        let distance = scroll.rest + speed * now.duration_since(scroll.last_step).min(MAX_STEP).as_secs_f32();
        (scroll.last_step, scroll.rest) = (now, distance.fract());
        // The position on the page is always a whole number.
        if distance.trunc() != 0.0 {
            self.scroll_by(distance.trunc());
        }
    }
}
