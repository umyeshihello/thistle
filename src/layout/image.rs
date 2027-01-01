//! Images and other places that are filled by one (CSS 2 sections 10.3.2 and
//! 10.6.2, and the sizing rules of CSS Images Level 3).

use super::{Gap, ItemKind, Layouter};
use crate::canvas::{Color, Rect, TRANSPARENT};
use crate::dom::NodeId;
use crate::images::{ImageId, view_box_ratio};
use crate::style::{Fit, Length, Space, Style};

/// An image inside of an item, which can be smaller, larger or repeated.
#[derive(Clone, Copy, Debug)]
pub struct Placed {
    pub image: ImageId,
    fit: Fit,
    position: (Length, Length),
    pub repeat: (bool, bool),
    /// If set, only the opacity of the image matters.
    pub tint: Option<Color>,
}

impl Placed {
    /// Where the image goes, or where one of them goes if it is repeated.
    /// `natural` is its own size in device pixels.
    pub fn tile(&self, area: Rect, natural: (f32, f32)) -> Rect {
        let scaled = |factor: f32| (natural.0 * factor, natural.1 * factor);
        let (across, down) = (area.w / natural.0, area.h / natural.1);
        let (w, h) = match self.fit {
            Fit::Fill => (area.w, area.h),
            Fit::Cover => scaled(across.max(down)),
            Fit::Contain => scaled(across.min(down)),
            Fit::ScaleDown => scaled(across.min(down).min(1.0)),
            Fit::Size(width, height) => match (width.map(|w| w.of(area.w)), height.map(|h| h.of(area.h))) {
                (Some(width), Some(height)) => (width, height),
                (Some(width), None) => scaled(width / natural.0),
                (None, Some(height)) => scaled(height / natural.1),
                (None, None) => natural,
            },
        };
        // Percentages are of the space that is left over.
        let (x, y) = (self.position.0.of(area.w - w), self.position.1.of(area.h - h));
        Rect::new(area.x + x, area.y + y, w, h)
    }
}

/// An element that shows an image instead of its contents.
pub(super) struct Replaced {
    /// `None` for `<svg>`, which only turns into one when its size is known.
    image: Option<ImageId>,
    /// In device pixels.
    natural: Option<(f32, f32)>,
    /// Width divided by height.
    ratio: Option<f32>,
}

impl Layouter<'_> {
    /// `None` for other elements, and for images that could not be loaded.
    pub(super) fn image(&mut self, id: NodeId) -> Option<Replaced> {
        match self.doc.tag(id) {
            "svg" => Some(Replaced { image: None, natural: None, ratio: view_box_ratio(self.doc, id) }),
            "img" => {
                let image = self.images.for_element(self.doc, id, self.window)?;
                let natural = self.images.size(image).map(|(w, h)| (w * self.window.scale, h * self.window.scale));
                let ratio = natural.or_else(|| {
                    let number = |name| self.doc.attr(id, name)?.trim().parse::<f32>().ok().filter(|n| *n > 0.0);
                    number("width").zip(number("height"))
                });
                Some(Replaced { image: Some(image), natural, ratio: ratio.map(|(w, h)| w / h) })
            }
            _ => None,
        }
    }

    /// The size without border and padding. Percentages count as `auto` if the
    /// container is not known.
    pub(super) fn image_size(&mut self, style: &Style, image: &Replaced, container: Option<Space>) -> (f32, f32) {
        let known = |length: &Length| container.is_some() || length.fraction == 0.0;
        let space = container.unwrap_or(Space { width: 0.0, height: None });
        let frame = style.frame_width(space.width);
        let across = |length: Option<Length>| Some(style.outer_width(length.filter(known)?, space.width) - frame);
        let (width, height) = (across(style.width), self.fixed_height(style, style.height, space));
        if let Some(id) = image.image.filter(|_| image.natural.is_none() && (width.is_none() || height.is_none())) {
            self.images.guess(id, image.ratio);
        }
        let scale = self.window.scale;
        let (mut w, mut h) = match (width, height, image.ratio) {
            (Some(w), Some(h), _) => (w, h),
            (Some(w), None, Some(ratio)) => (w, w / ratio),
            (None, Some(h), Some(ratio)) => (h * ratio, h),
            _ => {
                // An SVG image without a size takes all the space there is.
                let natural = image.natural.unwrap_or(match (image.image, image.ratio, container) {
                    (None, Some(ratio), Some(container)) => {
                        let width = (container.width - frame).max(0.0);
                        (width, width / ratio)
                    }
                    (None, ..) => (300.0 * scale, 150.0 * scale),
                    _ => (0.0, 0.0),
                });
                (width.unwrap_or(natural.0), height.unwrap_or(natural.1))
            }
        };
        let clamped = w.min(across(style.max_width).unwrap_or(f32::MAX)).max(across(style.min_width).unwrap_or(0.0));
        if clamped != w {
            w = clamped;
            h = image.ratio.filter(|_| height.is_none()).map_or(h, |ratio| w / ratio);
        }
        let clamped = self.clamp_image_height(style, h, space);
        if clamped != h {
            h = clamped;
            w = image.ratio.filter(|_| width.is_none()).map_or(w, |ratio| h * ratio);
        }
        (w, h)
    }

    /// A height without border and padding, if it is known.
    fn fixed_height(&self, style: &Style, height: Option<Length>, space: Space) -> Option<f32> {
        Some(style.resolve_height(height, space)? - style.frame_height(space.width))
    }

    fn clamp_image_height(&self, style: &Style, height: f32, space: Space) -> f32 {
        let limit = |limit| self.fixed_height(style, limit, space);
        height.min(limit(style.max_height).unwrap_or(f32::MAX)).max(limit(style.min_height).unwrap_or(0.0))
    }

    /// The width of a box, including the frame, that `width: auto` leads to
    /// outside of the normal flow.
    pub(super) fn auto_width(&mut self, id: NodeId, style: &Style, available: f32, space: Space) -> f32 {
        match self.image(id) {
            Some(image) => self.image_size(style, &image, Some(space)).0 + style.frame_width(space.width),
            None => self.shrink_to_fit(id, available),
        }
    }

    /// Lays out an image in a box of a given width, and maybe height, and
    /// returns its height.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn place_image(
        &mut self,
        id: NodeId,
        style: &Style,
        image: Replaced,
        (x, y): (f32, f32),
        width: f32,
        space: Space,
        height: Option<f32>,
    ) -> f32 {
        let container = space.width;
        let from = self.mark();
        let start = self.begin_box(id, style);
        let w = (width - style.frame_width(container)).max(0.0);
        let h = match (height, self.fixed_height(style, style.height, space), image.ratio) {
            (Some(height), ..) => (height - style.frame_height(container)).max(0.0),
            (_, None, Some(ratio)) => self.clamp_image_height(style, w / ratio, space),
            _ => {
                let height = self.image_size(style, &image, Some(space)).1;
                self.clamp_image_height(style, height, space)
            }
        };
        let area = Rect::new(x + style.frame(3, container), y + style.frame(0, container), w, h);
        if !style.is_hidden() {
            let svg = |layouter: &mut Self| layouter.images.for_svg(layouter.doc, layouter.styles, id, (w, h));
            let image = image.image.unwrap_or_else(|| svg(self));
            let half = Length { pixels: 0.0, fraction: 0.5 };
            let (fit, position) = (style.object_fit, (half, half));
            let kind = self.add_placed(Placed { image, fit, position, repeat: (false, false), tint: None });
            self.push(area, id, kind, Gap::None);
        }
        let height = h + style.frame_height(container);
        self.end_box(start, id, style, Rect::new(x, y, width, height));
        self.shift(from, self.mark(), style.translate.0.of(width), style.translate.1.of(height));
        height
    }

    /// The background image of a box, or its colour in the shape of an image.
    pub(super) fn background_image(&mut self, style: &Style) -> Option<ItemKind> {
        let (url, tint) = match (&style.mask, &style.image) {
            (Some(mask), _) if style.background != TRANSPARENT => (mask, Some(style.background)),
            (_, Some(image)) => (image, None),
            _ => return None,
        };
        let image = self.images.for_url(url)?;
        let (fit, position, repeat) = (style.image_fit, style.image_position, style.image_repeat);
        Some(self.add_placed(Placed { image, fit, position, repeat, tint }))
    }

    fn add_placed(&mut self, placed: Placed) -> ItemKind {
        self.out.images.push(placed);
        ItemKind::Image(self.out.images.len() as u32 - 1)
    }
}
