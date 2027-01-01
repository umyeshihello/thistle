//! The computed style of an element: every supported property with units
//! resolved to device pixels and keywords turned into types.

use crate::canvas::{Color, TRANSPARENT};
use crate::css::{Content, Counts, Families, Keyword, Property, Sum, Unit, Value};
use crate::font::{Base, Face, Metrics};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Display {
    None,
    Inline,
    Block,
    InlineBlock,
    ListItem,
    Flex,
    InlineFlex,
    Table,
    InlineTable,
    RowGroup,
    Row,
    Cell,
    Caption,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Position {
    Static,
    Relative,
    /// Out of the flow. Fixed elements scroll with the page.
    Absolute,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Side {
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Align {
    /// Depends on the direction.
    Start,
    End,
    Left,
    Center,
    Right,
    /// Centres blocks too.
    CenterAll,
    /// Widens the spaces of every line but the last one.
    Justify,
}

impl Align {
    /// How far the start of a line moves when this much space is left over.
    pub fn offset(self, rtl: bool, free: f32) -> f32 {
        match self {
            Align::Center | Align::CenterAll => free / 2.0,
            Align::Left => 0.0,
            Align::Right => free,
            Align::Start | Align::Justify => {
                if rtl {
                    free
                } else {
                    0.0
                }
            }
            Align::End => {
                if rtl {
                    0.0
                } else {
                    free
                }
            }
        }
    }
}

/// How the text of an inline element fits in with other directions.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Embedding {
    None,
    Embed,
    /// Does not affect what is around it.
    Isolate,
    /// Everything goes in its direction, whatever the letters are.
    Override,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LineHeight {
    Normal,
    /// A multiple of the font size.
    Factor(f32),
    Pixels(f32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Marker {
    None,
    Bullet,
    Number,
}

/// How the contents of a flex container are distributed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Distribute {
    Start,
    Center,
    End,
    /// These depend on whether the order of the items is reversed.
    FlexStart,
    FlexEnd,
    /// The start of columns.
    Right,
    Between,
    Around,
    Evenly,
    Stretch,
}

/// Where a cell's contents go vertically.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Vertical {
    Top,
    Middle,
    Bottom,
}

/// How an image fills its place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fit {
    Fill,
    Cover,
    Contain,
    /// Like `Contain`, but never larger than the image is by itself.
    ScaleDown,
    /// What is `None` follows from the image.
    Size(Option<Length>, Option<Length>),
}

/// How a shape inside an SVG image is painted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Paint {
    None,
    Color(Color),
}

/// A length that can depend on the size of the containing block.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Length {
    pub pixels: f32,
    /// A fraction, so 1.0 is 100%.
    pub fraction: f32,
}

impl Length {
    pub const ZERO: Length = Length { pixels: 0.0, fraction: 0.0 };

    pub fn of(self, container: f32) -> f32 {
        self.pixels + self.fraction * container
    }

    /// The value, unless it depends on the container.
    pub fn fixed(self) -> Option<f32> {
        (self.fraction == 0.0).then_some(self.pixels)
    }
}

/// What percentages refer to: the size of the containing block.
#[derive(Clone, Copy, Debug)]
pub struct Space {
    pub width: f32,
    /// `None` if it depends on what is inside.
    pub height: Option<f32>,
}

/// `None` stands for `auto` or `none`. Arrays are top, right, bottom, left.
#[derive(Clone, Debug, PartialEq)]
pub struct Style {
    // Inherited properties.
    pub size: f32,
    pub color: Color,
    /// From 1 to 1000. 400 is normal.
    pub weight: u16,
    pub italic: bool,
    pub mono: bool,
    /// The names of fonts that the page may have.
    pub families: Option<Arc<Families>>,
    /// The number of these in the page's `FontSet`, which follows from the
    /// other properties.
    pub web_fonts: u16,
    /// Whether text goes from right to left.
    pub rtl: bool,
    pub line_height: LineHeight,
    pub align: Align,
    /// Whether spaces and line breaks in the source are kept.
    pub keep_spaces: bool,
    pub keep_lines: bool,
    pub wrap: bool,
    pub marker: Marker,
    pub visible: bool,
    pub collapse_borders: bool,
    /// Where the caption of a table goes.
    pub caption_below: bool,
    pub border_spacing: f32,
    /// `None` leaves these to the attributes of the SVG elements.
    pub fill: Option<Paint>,
    pub stroke: Option<Paint>,

    // Not inherited, but parents affect their children in other ways.
    pub underline: bool,
    pub strike: bool,
    /// How far text is raised above the baseline.
    pub raise: f32,
    /// Because of `opacity: 0` here or further up.
    pub transparent: bool,
    /// Because of `transform: scale(0)` here or further up.
    pub flat: bool,
    pub z_index: Option<i32>,

    /// What is in a `::before` or `::after`, which only exist if it is set.
    pub content: Option<Arc<Content>>,
    pub counter_reset: Option<Arc<Counts>>,
    pub counter_increment: Option<Arc<Counts>>,
    pub counter_set: Option<Arc<Counts>>,
    pub embedding: Embedding,
    pub display: Display,
    /// Whether anything of an inline element shows or takes up space besides
    /// its contents. Follows from other properties.
    pub has_box: bool,
    /// From `display: contents`, which leaves only what is inside.
    pub boxless: bool,
    /// Whether it would be part of a line if it was not positioned.
    pub was_inline: bool,
    pub position: Position,
    pub float: Option<Side>,
    pub clear: (bool, bool),
    pub background: Color,
    /// The address of the background image.
    pub image: Option<Arc<String>>,
    /// The background colour only shows where this image is opaque, which is
    /// how pages draw icons.
    pub mask: Option<Arc<String>>,
    // Where the background image or mask goes.
    pub image_fit: Fit,
    pub image_position: (Length, Length),
    pub image_repeat: (bool, bool),
    /// For `<img>`.
    pub object_fit: Fit,
    pub width: Option<Length>,
    pub height: Option<Length>,
    pub min_width: Option<Length>,
    pub min_height: Option<Length>,
    pub max_width: Option<Length>,
    pub max_height: Option<Length>,
    pub border_box: bool,
    pub margin: [Option<Length>; 4],
    pub padding: [Length; 4],
    pub border_width: [f32; 4],
    pub border_visible: [bool; 4],
    /// `None` is `currentcolor`.
    pub border_color: [Option<Color>; 4],
    pub inset: [Option<Length>; 4],
    /// From `transform`. Fractions are of the size of the box itself.
    pub translate: (Length, Length),
    pub clip: bool,
    /// Whether it could be scrolled to see what is clipped.
    pub scrolls: bool,
    /// From `display: flow-root`: contains its floats and margins.
    pub flow_root: bool,
    pub vertical: Vertical,

    pub column: bool,
    pub reverse: bool,
    pub wrap_items: bool,
    pub grow: f32,
    pub shrink: f32,
    pub basis: Option<Length>,
    pub justify: Distribute,
    pub align_items: Distribute,
    pub align_self: Option<Distribute>,
    pub gap: (Length, Length),
}

/// What relative units refer to, in device pixels.
#[derive(Clone, Copy)]
pub struct Units {
    /// The size of a CSS pixel.
    pub scale: f32,
    /// The root element's font size.
    pub rem: f32,
    pub viewport_width: f32,
    pub viewport_height: f32,
}

impl Units {
    /// Before the font size of the root element is known.
    pub fn new(window: super::Window) -> Units {
        let super::Window { width, height, scale } = window;
        Units { scale, rem: 16.0 * scale, viewport_width: width, viewport_height: height }
    }
}

/// Fonts beyond this would only waste memory.
const MAX_FONT_SIZE: f32 = 1000.0;

impl Style {
    /// The style of the document, which the root element inherits from.
    /// `scale` is the size of a CSS pixel.
    pub fn root(scale: f32) -> Style {
        Style {
            size: 16.0 * scale,
            color: 0,
            weight: 400,
            italic: false,
            mono: false,
            families: None,
            web_fonts: 0,
            rtl: false,
            line_height: LineHeight::Normal,
            align: Align::Start,
            keep_spaces: false,
            keep_lines: false,
            wrap: true,
            marker: Marker::Bullet,
            visible: true,
            collapse_borders: false,
            caption_below: false,
            border_spacing: 0.0,
            fill: None,
            stroke: None,
            underline: false,
            strike: false,
            raise: 0.0,
            transparent: false,
            flat: false,
            z_index: None,
            content: None,
            counter_reset: None,
            counter_increment: None,
            counter_set: None,
            embedding: Embedding::None,
            display: Display::Inline,
            has_box: false,
            boxless: false,
            was_inline: false,
            position: Position::Static,
            float: None,
            clear: (false, false),
            background: TRANSPARENT,
            image: None,
            mask: None,
            image_fit: Fit::Size(None, None),
            image_position: (Length::ZERO, Length::ZERO),
            image_repeat: (true, true),
            object_fit: Fit::Fill,
            width: None,
            height: None,
            min_width: None,
            min_height: None,
            max_width: None,
            max_height: None,
            border_box: false,
            margin: [Some(Length::ZERO); 4],
            padding: [Length::ZERO; 4],
            // "medium", which only shows with a border style.
            border_width: [(3.0 * scale).max(1.0).floor(); 4],
            border_visible: [false; 4],
            border_color: [None; 4],
            inset: [None; 4],
            translate: (Length::ZERO, Length::ZERO),
            clip: false,
            scrolls: false,
            flow_root: false,
            vertical: Vertical::Top,
            column: false,
            reverse: false,
            wrap_items: false,
            grow: 0.0,
            shrink: 1.0,
            basis: None,
            justify: Distribute::FlexStart,
            align_items: Distribute::Stretch,
            align_self: None,
            gap: (Length::ZERO, Length::ZERO),
        }
    }

    /// What a child has before any of its own declarations apply.
    pub fn inherit(&self, scale: f32) -> Style {
        let initial = Style::root(scale);
        // Decorations of a box are drawn across everything inside it, except
        // in boxes that are not part of its lines.
        Style {
            size: self.size,
            color: self.color,
            weight: self.weight,
            italic: self.italic,
            mono: self.mono,
            families: self.families.clone(),
            web_fonts: self.web_fonts,
            rtl: self.rtl,
            line_height: self.line_height,
            align: self.align,
            keep_spaces: self.keep_spaces,
            keep_lines: self.keep_lines,
            wrap: self.wrap,
            marker: self.marker,
            visible: self.visible,
            collapse_borders: self.collapse_borders,
            caption_below: self.caption_below,
            border_spacing: self.border_spacing,
            fill: self.fill,
            stroke: self.stroke,
            underline: self.underline,
            strike: self.strike,
            raise: if self.display == Display::Inline { self.raise } else { 0.0 },
            transparent: self.transparent,
            flat: self.flat,
            ..initial
        }
    }

    pub fn face(&self) -> Face {
        let base = match self {
            Style { mono: true, .. } => Base::Mono,
            Style { weight: 600.., .. } => Base::Bold,
            Style { italic: true, .. } => Base::Italic,
            _ => Base::Regular,
        };
        Face::new(base, self.web_fonts)
    }

    /// The extent of a line above and below the baseline, given those of its
    /// font.
    pub fn line_extent(&self, font: Metrics) -> (f32, f32) {
        let line = match self.line_height {
            LineHeight::Normal => return font.line_extent(),
            LineHeight::Factor(factor) => factor * self.size,
            LineHeight::Pixels(pixels) => pixels,
        };
        // Whole pixels above keep the text of all lines equally sharp.
        let ascent = font.ascent + ((line - font.ascent - font.descent) / 2.0).floor();
        (ascent, line - ascent)
    }

    /// Takes away everything that `display: contents` does not show.
    pub fn remove_box(&mut self) {
        (self.background, self.image, self.mask) = (TRANSPARENT, None, None);
        (self.border_visible, self.padding, self.margin) = ([false; 4], [Length::ZERO; 4], [Some(Length::ZERO); 4]);
        (self.position, self.float) = (Position::Static, None);
    }

    pub fn is_hidden(&self) -> bool {
        !self.visible || self.transparent || self.flat
    }

    pub fn is_out_of_flow(&self) -> bool {
        self.position == Position::Absolute
    }

    pub fn is_inline(&self) -> bool {
        use Display::*;
        matches!(self.display, Inline | InlineBlock | InlineFlex | InlineTable) && self.float.is_none()
    }

    /// The width of a border, which is 0 without a border style.
    pub fn border(&self, side: usize) -> f32 {
        if self.border_visible[side] { self.border_width[side] } else { 0.0 }
    }

    pub fn border_color(&self, side: usize) -> Color {
        self.border_color[side].unwrap_or(self.color)
    }

    /// Border and padding on one side. Percentages refer to `container`.
    pub fn frame(&self, side: usize, container: f32) -> f32 {
        self.border(side) + self.padding[side].of(container)
    }

    /// Border and padding on the left and right together.
    pub fn frame_width(&self, container: f32) -> f32 {
        self.frame(1, container) + self.frame(3, container)
    }

    pub fn frame_height(&self, container: f32) -> f32 {
        self.frame(0, container) + self.frame(2, container)
    }

    /// Turns a `width` value into the width including border and padding.
    pub fn outer_width(&self, width: Length, container: f32) -> f32 {
        let (width, frame) = (width.of(container), self.frame_width(container));
        if self.border_box { width.max(frame) } else { width.max(0.0) + frame }
    }

    /// Applies `min-width` and `max-width` to a width including the frame.
    pub fn clamp_width(&self, width: f32, container: f32) -> f32 {
        let max = self.max_width.map_or(f32::MAX, |w| self.outer_width(w, container));
        let min = self.min_width.map_or(0.0, |w| self.outer_width(w, container));
        width.min(max).max(min)
    }

    /// Turns a `height` value into the height including border and padding.
    /// `None` if it is a percentage of something that is not known.
    pub fn resolve_height(&self, height: Option<Length>, space: Space) -> Option<f32> {
        let height = match space.height {
            Some(container) => height?.of(container),
            None => height?.fixed()?,
        };
        let frame = self.frame_height(space.width);
        Some(if self.border_box { height.max(frame) } else { height.max(0.0) + frame })
    }

    /// `min-height` and `max-height` including border and padding.
    pub fn height_limits(&self, space: Space) -> (f32, f32) {
        let max = self.resolve_height(self.max_height, space).unwrap_or(f32::MAX);
        (self.resolve_height(self.min_height, space).unwrap_or(0.0), max)
    }

    /// The height including border and padding, if it does not depend on the
    /// contents.
    pub fn definite_height(&self, space: Space) -> Option<f32> {
        let (min, max) = self.height_limits(space);
        Some(self.resolve_height(self.height, space)?.min(max).max(min))
    }

    /// The height including border and padding, given that of the contents.
    pub fn outer_height(&self, content: f32, space: Space) -> f32 {
        let (min, max) = self.height_limits(space);
        let height = self.resolve_height(self.height, space);
        height.unwrap_or_else(|| content + self.frame_height(space.width)).min(max).max(min)
    }

    /// Whether its height depends on that of the container.
    pub fn has_relative_height(&self) -> bool {
        [self.height, self.min_height, self.max_height].iter().flatten().any(|h| h.fraction != 0.0)
    }

    /// Finds out `has_box`, once everything else is known.
    pub fn check_box(&mut self) {
        let is_zero = |side: usize| self.margin[side].is_none_or(|m| m == Length::ZERO);
        self.has_box = self.background != TRANSPARENT
            || self.image.is_some()
            || self.mask.is_some()
            || self.border_visible != [false; 4]
            || self.padding != [Length::ZERO; 4]
            || !is_zero(1)
            || !is_zero(3);
    }

    /// Applies one declaration.
    pub fn apply(&mut self, property: Property, value: &Value, parent: &Style, units: &Units) {
        use Keyword as K;
        use Property as P;
        let keyword = if let Value::Keyword(keyword) = value { Some(*keyword) } else { None };
        match keyword {
            Some(K::Inherit) => return self.copy(property, parent),
            Some(K::Unset) if property.is_inherited() => return self.copy(property, parent),
            Some(K::Unset | K::Initial) => return self.copy(property, &Style::root(units.scale)),
            _ => {}
        }
        let em = if property == P::FontSize { parent.size } else { self.size };
        let length = resolve(value, em, units);
        let pixels = length.map_or(0.0, |l| l.pixels);
        let color = if let Value::Color(color) = value { Some(*color) } else { None };
        let url = if let Value::Url(url) = value { Some(url.clone()) } else { None };
        let paint = if keyword == Some(K::None) { Paint::None } else { Paint::Color(color.unwrap_or(self.color)) };
        let number = match value {
            Value::Number(n) => Some(*n),
            _ => length.filter(|l| l.fraction != 0.0).map(|l| l.fraction),
        };
        let side = |first: Property| property as usize - first as usize;
        match property {
            P::Display => self.set_display(keyword),
            P::Position => {
                self.position = match keyword {
                    Some(K::Absolute | K::Fixed) => Position::Absolute,
                    Some(K::Relative) => Position::Relative,
                    _ => Position::Static,
                }
            }
            P::Float => {
                self.float = match keyword {
                    Some(K::Left) => Some(Side::Left),
                    Some(K::Right) => Some(Side::Right),
                    _ => None,
                }
            }
            P::Clear => {
                self.clear = (matches!(keyword, Some(K::Left | K::Both)), matches!(keyword, Some(K::Right | K::Both)));
            }
            P::Color => self.color = color.unwrap_or(parent.color),
            P::BackgroundColor => self.background = color.unwrap_or(self.color),
            P::BackgroundImage => self.image = url,
            P::MaskImage => self.mask = url,
            P::BackgroundX => self.image_position.0 = length.unwrap_or_default(),
            P::BackgroundY => self.image_position.1 = length.unwrap_or_default(),
            P::BackgroundWidth => {
                self.image_fit = match keyword {
                    Some(K::Cover) => Fit::Cover,
                    Some(K::Contain) => Fit::Contain,
                    _ => Fit::Size(length, None),
                }
            }
            P::BackgroundHeight => {
                if let Fit::Size(_, height) = &mut self.image_fit {
                    *height = length;
                }
            }
            P::BackgroundRepeatX => self.image_repeat.0 = keyword == Some(K::Repeat),
            P::BackgroundRepeatY => self.image_repeat.1 = keyword == Some(K::Repeat),
            P::ObjectFit => {
                self.object_fit = match keyword {
                    Some(K::Contain) => Fit::Contain,
                    Some(K::Cover) => Fit::Cover,
                    Some(K::ScaleDown) => Fit::ScaleDown,
                    Some(K::None) => Fit::Size(None, None),
                    _ => Fit::Fill,
                }
            }
            P::Fill => self.fill = Some(paint),
            P::Stroke => self.stroke = Some(paint),
            P::FontSize => {
                let size = match keyword {
                    None => length.map_or(parent.size, |l| l.of(parent.size)),
                    Some(K::Smaller) => parent.size / 1.2,
                    Some(K::Larger) => parent.size * 1.2,
                    Some(keyword) => units.scale * named_size(keyword),
                };
                self.size = size.clamp(0.0, MAX_FONT_SIZE);
            }
            P::FontWeight => {
                self.weight = match (keyword, number) {
                    (Some(K::Bold), _) => 700,
                    // CSS Fonts Level 4 section 2.2.1.
                    (Some(K::Bolder), _) => match parent.weight {
                        ..350 => 400,
                        350..550 => 700,
                        weight => weight.max(900),
                    },
                    (Some(K::Lighter), _) => match parent.weight {
                        ..550 => parent.weight.min(100),
                        550..750 => 400,
                        _ => 700,
                    },
                    (_, Some(weight)) => weight.clamp(1.0, 1000.0) as u16,
                    _ => 400,
                }
            }
            P::FontStyle => self.italic = keyword != Some(K::Normal),
            P::FontFamily => {
                self.families = if let Value::Families(families) = value { Some(families.clone()) } else { None };
                self.mono = keyword == Some(K::Monospace) || self.families.as_ref().is_some_and(|f| f.is_mono);
            }
            P::LineHeight => {
                self.line_height = match (value, length) {
                    (Value::Number(n), _) => LineHeight::Factor(*n),
                    (_, Some(length)) => LineHeight::Pixels(length.of(self.size)),
                    _ => LineHeight::Normal,
                }
            }
            P::TextAlign => {
                self.align = match keyword {
                    Some(K::Left) => Align::Left,
                    Some(K::Right) => Align::Right,
                    Some(K::End) => Align::End,
                    Some(K::Center) => Align::Center,
                    Some(K::LegacyCenter) => Align::CenterAll,
                    Some(K::Justify) => Align::Justify,
                    _ => Align::Start,
                }
            }
            P::Direction => self.rtl = keyword == Some(K::Rtl),
            P::Content => self.content = if let Value::Content(content) = value { Some(content.clone()) } else { None },
            P::CounterReset => self.counter_reset = counts(value),
            P::CounterIncrement => self.counter_increment = counts(value),
            P::CounterSet => self.counter_set = counts(value),
            P::UnicodeBidi => {
                self.embedding = match keyword {
                    Some(K::Embed) => Embedding::Embed,
                    Some(K::Isolate | K::Plaintext) => Embedding::Isolate,
                    Some(K::BidiOverride | K::IsolateOverride) => Embedding::Override,
                    _ => Embedding::None,
                }
            }
            P::TextDecoration => {
                // The parent's lines cannot be switched off.
                self.underline = parent.underline || matches!(keyword, Some(K::Underline | K::Both));
                self.strike = parent.strike || matches!(keyword, Some(K::LineThrough | K::Both));
            }
            P::WhiteSpace => {
                self.keep_spaces = matches!(keyword, Some(K::Pre | K::PreWrap | K::BreakSpaces));
                self.keep_lines = self.keep_spaces || keyword == Some(K::PreLine);
                // "pre" wraps as well, because pages cannot be scrolled sideways.
                self.wrap = keyword != Some(K::Nowrap);
            }
            P::VerticalAlign => {
                self.vertical = match keyword {
                    Some(K::Middle) => Vertical::Middle,
                    Some(K::Bottom) => Vertical::Bottom,
                    _ => Vertical::Top,
                };
                let raise = match keyword {
                    Some(K::Super) => 0.35 * parent.size,
                    Some(K::Sub) => -0.15 * parent.size,
                    Some(_) => 0.0,
                    None => length.map_or(0.0, |l| l.of(self.size)),
                };
                self.raise = raise + if parent.display == Display::Inline { parent.raise } else { 0.0 };
            }
            P::ListStyle => {
                self.marker = match keyword {
                    Some(K::None) => Marker::None,
                    Some(K::Decimal) => Marker::Number,
                    _ => Marker::Bullet,
                }
            }
            P::Visibility => self.visible = keyword == Some(K::Visible),
            P::Opacity => self.transparent = parent.transparent || number.or(length.map(|l| l.pixels)) == Some(0.0),
            P::Overflow => {
                self.clip = keyword != Some(K::Visible);
                self.scrolls = matches!(keyword, Some(K::Auto | K::Scroll));
            }
            P::BoxSizing => self.border_box = keyword == Some(K::BorderBox),
            P::Width => self.width = length,
            P::Height => self.height = length,
            P::MinWidth => self.min_width = length,
            P::MinHeight => self.min_height = length,
            P::MaxWidth => self.max_width = length,
            P::MaxHeight => self.max_height = length,
            P::MarginTop | P::MarginRight | P::MarginBottom | P::MarginLeft => {
                self.margin[side(P::MarginTop)] = length;
            }
            P::PaddingTop | P::PaddingRight | P::PaddingBottom | P::PaddingLeft => {
                self.padding[side(P::PaddingTop)] = length.unwrap_or_default();
            }
            P::BorderTopWidth | P::BorderRightWidth | P::BorderBottomWidth | P::BorderLeftWidth => {
                let width = match keyword {
                    Some(K::Thin) => units.scale,
                    Some(K::Medium) => 3.0 * units.scale,
                    Some(_) => 5.0 * units.scale,
                    None => pixels,
                };
                // Any border is at least one device pixel wide.
                self.border_width[side(P::BorderTopWidth)] = if width > 0.0 { width.max(1.0).floor() } else { 0.0 };
            }
            P::BorderTopStyle | P::BorderRightStyle | P::BorderBottomStyle | P::BorderLeftStyle => {
                self.border_visible[side(P::BorderTopStyle)] = !matches!(keyword, Some(K::None | K::Hidden));
            }
            P::BorderTopColor | P::BorderRightColor | P::BorderBottomColor | P::BorderLeftColor => {
                self.border_color[side(P::BorderTopColor)] = color;
            }
            P::Top | P::Right | P::Bottom | P::Left => self.inset[side(P::Top)] = length,
            P::Scale => self.flat = parent.flat || number == Some(0.0),
            P::ZIndex => self.z_index = number.map(|n| n.round() as i32),
            P::TranslateX => self.translate.0 = length.unwrap_or_default(),
            P::TranslateY => self.translate.1 = length.unwrap_or_default(),
            P::BorderCollapse => self.collapse_borders = keyword == Some(K::Collapse),
            P::CaptionSide => self.caption_below = keyword == Some(K::Bottom),
            P::BorderSpacing => self.border_spacing = pixels,
            P::FlexDirection => {
                self.column = matches!(keyword, Some(K::Column | K::ColumnReverse));
                self.reverse = matches!(keyword, Some(K::RowReverse | K::ColumnReverse));
            }
            P::FlexWrap => self.wrap_items = keyword != Some(K::Nowrap),
            P::FlexGrow => self.grow = number.unwrap_or(0.0),
            P::FlexShrink => self.shrink = number.unwrap_or(1.0),
            P::FlexBasis => self.basis = length,
            P::JustifyContent => self.justify = justify(keyword),
            P::AlignItems => self.align_items = distribute(keyword).unwrap_or(Distribute::Stretch),
            P::AlignSelf => self.align_self = distribute(keyword),
            P::RowGap => self.gap.0 = length.unwrap_or_default(),
            P::ColumnGap => self.gap.1 = length.unwrap_or_default(),
            // Replaced by the physical ones before.
            P::MarginStart
            | P::MarginEnd
            | P::PaddingStart
            | P::PaddingEnd
            | P::InsetStart
            | P::InsetEnd
            | P::BorderStartWidth
            | P::BorderEndWidth
            | P::BorderStartStyle
            | P::BorderEndStyle
            | P::BorderStartColor
            | P::BorderEndColor => {}
        }
    }

    fn set_display(&mut self, keyword: Option<Keyword>) {
        use Keyword as K;
        self.flow_root = keyword == Some(K::FlowRoot);
        self.boxless = keyword == Some(K::Contents);
        self.display = match keyword {
            Some(K::None | K::TableColumn | K::TableColumnGroup) => Display::None,
            Some(K::Block | K::FlowRoot) => Display::Block,
            Some(K::InlineBlock) => Display::InlineBlock,
            Some(K::ListItem) => Display::ListItem,
            Some(K::Flex) => Display::Flex,
            Some(K::InlineFlex) => Display::InlineFlex,
            Some(K::Table) => Display::Table,
            Some(K::InlineTable) => Display::InlineTable,
            Some(K::TableRow) => Display::Row,
            Some(K::TableRowGroup | K::TableHeaderGroup | K::TableFooterGroup) => Display::RowGroup,
            Some(K::TableCell) => Display::Cell,
            Some(K::TableCaption) => Display::Caption,
            _ => Display::Inline,
        };
    }

    /// Takes over one property from another style.
    fn copy(&mut self, property: Property, from: &Style) {
        use Property as P;
        let side = |first: Property| property as usize - first as usize;
        match property {
            P::Display => {
                (self.display, self.flow_root, self.boxless) = (from.display, from.flow_root, from.boxless);
            }
            P::Position => self.position = from.position,
            P::Float => self.float = from.float,
            P::Clear => self.clear = from.clear,
            P::Color => self.color = from.color,
            P::BackgroundColor => self.background = from.background,
            P::BackgroundImage => self.image = from.image.clone(),
            P::MaskImage => self.mask = from.mask.clone(),
            P::BackgroundX => self.image_position.0 = from.image_position.0,
            P::BackgroundY => self.image_position.1 = from.image_position.1,
            P::BackgroundWidth | P::BackgroundHeight => self.image_fit = from.image_fit,
            P::BackgroundRepeatX => self.image_repeat.0 = from.image_repeat.0,
            P::BackgroundRepeatY => self.image_repeat.1 = from.image_repeat.1,
            P::ObjectFit => self.object_fit = from.object_fit,
            P::Fill => self.fill = from.fill,
            P::Stroke => self.stroke = from.stroke,
            P::FontSize => self.size = from.size,
            P::FontWeight => self.weight = from.weight,
            P::FontStyle => self.italic = from.italic,
            P::FontFamily => (self.mono, self.families) = (from.mono, from.families.clone()),
            P::Direction => self.rtl = from.rtl,
            P::UnicodeBidi => self.embedding = from.embedding,
            P::Content => self.content = from.content.clone(),
            P::CounterReset => self.counter_reset = from.counter_reset.clone(),
            P::CounterIncrement => self.counter_increment = from.counter_increment.clone(),
            P::CounterSet => self.counter_set = from.counter_set.clone(),
            P::LineHeight => self.line_height = from.line_height,
            P::TextAlign => self.align = from.align,
            P::TextDecoration => (self.underline, self.strike) = (from.underline, from.strike),
            P::WhiteSpace => {
                (self.keep_spaces, self.keep_lines, self.wrap) = (from.keep_spaces, from.keep_lines, from.wrap);
            }
            P::VerticalAlign => (self.vertical, self.raise) = (from.vertical, from.raise),
            P::ListStyle => self.marker = from.marker,
            P::Visibility => self.visible = from.visible,
            P::Opacity => self.transparent |= from.transparent,
            P::Overflow => (self.clip, self.scrolls) = (from.clip, from.scrolls),
            P::BoxSizing => self.border_box = from.border_box,
            P::Width => self.width = from.width,
            P::Height => self.height = from.height,
            P::MinWidth => self.min_width = from.min_width,
            P::MinHeight => self.min_height = from.min_height,
            P::MaxWidth => self.max_width = from.max_width,
            P::MaxHeight => self.max_height = from.max_height,
            P::MarginTop | P::MarginRight | P::MarginBottom | P::MarginLeft => {
                self.margin[side(P::MarginTop)] = from.margin[side(P::MarginTop)];
            }
            P::PaddingTop | P::PaddingRight | P::PaddingBottom | P::PaddingLeft => {
                self.padding[side(P::PaddingTop)] = from.padding[side(P::PaddingTop)];
            }
            P::BorderTopWidth | P::BorderRightWidth | P::BorderBottomWidth | P::BorderLeftWidth => {
                self.border_width[side(P::BorderTopWidth)] = from.border_width[side(P::BorderTopWidth)];
            }
            P::BorderTopStyle | P::BorderRightStyle | P::BorderBottomStyle | P::BorderLeftStyle => {
                self.border_visible[side(P::BorderTopStyle)] = from.border_visible[side(P::BorderTopStyle)];
            }
            P::BorderTopColor | P::BorderRightColor | P::BorderBottomColor | P::BorderLeftColor => {
                self.border_color[side(P::BorderTopColor)] = from.border_color[side(P::BorderTopColor)];
            }
            P::Top | P::Right | P::Bottom | P::Left => self.inset[side(P::Top)] = from.inset[side(P::Top)],
            P::Scale => self.flat |= from.flat,
            P::ZIndex => self.z_index = from.z_index,
            P::TranslateX => self.translate.0 = from.translate.0,
            P::TranslateY => self.translate.1 = from.translate.1,
            P::BorderCollapse => self.collapse_borders = from.collapse_borders,
            P::CaptionSide => self.caption_below = from.caption_below,
            P::BorderSpacing => self.border_spacing = from.border_spacing,
            P::FlexDirection => (self.column, self.reverse) = (from.column, from.reverse),
            P::FlexWrap => self.wrap_items = from.wrap_items,
            P::FlexGrow => self.grow = from.grow,
            P::FlexShrink => self.shrink = from.shrink,
            P::FlexBasis => self.basis = from.basis,
            P::JustifyContent => self.justify = from.justify,
            P::AlignItems => self.align_items = from.align_items,
            P::AlignSelf => self.align_self = from.align_self,
            P::RowGap => self.gap.0 = from.gap.0,
            P::ColumnGap => self.gap.1 = from.gap.1,
            // Replaced by the physical ones before.
            P::MarginStart
            | P::MarginEnd
            | P::PaddingStart
            | P::PaddingEnd
            | P::InsetStart
            | P::InsetEnd
            | P::BorderStartWidth
            | P::BorderEndWidth
            | P::BorderStartStyle
            | P::BorderEndStyle
            | P::BorderStartColor
            | P::BorderEndColor => {}
        }
    }
}

fn counts(value: &Value) -> Option<Arc<Counts>> {
    if let Value::Counts(counts) = value { Some(counts.clone()) } else { None }
}

pub fn resolve(value: &Value, em: f32, units: &Units) -> Option<Length> {
    let sum: Sum = match value {
        Value::Length(n, unit) => {
            let mut sum = [0.0; 6];
            sum[*unit as usize] = *n;
            sum
        }
        Value::Calc(sum) => **sum,
        _ => return None,
    };
    let of = |unit: Unit| sum[unit as usize];
    let viewport = of(Unit::Vw) * units.viewport_width + of(Unit::Vh) * units.viewport_height;
    let pixels = of(Unit::Px) * units.scale + of(Unit::Em) * em + of(Unit::Rem) * units.rem + viewport / 100.0;
    Some(Length { pixels, fraction: of(Unit::Percent) / 100.0 })
}

fn named_size(keyword: Keyword) -> f32 {
    match keyword {
        Keyword::XxSmall => 9.0,
        Keyword::XSmall => 10.0,
        Keyword::Small => 13.0,
        Keyword::Large => 18.0,
        Keyword::XLarge => 24.0,
        Keyword::XxLarge => 32.0,
        _ => 16.0,
    }
}

fn justify(keyword: Option<Keyword>) -> Distribute {
    match keyword {
        Some(Keyword::FlexStart) => Distribute::FlexStart,
        Some(Keyword::FlexEnd) => Distribute::FlexEnd,
        Some(Keyword::Right) => Distribute::Right,
        keyword => distribute(keyword).unwrap_or(Distribute::FlexStart),
    }
}

fn distribute(keyword: Option<Keyword>) -> Option<Distribute> {
    use Keyword as K;
    Some(match keyword? {
        K::Start | K::FlexStart | K::Left | K::Baseline => Distribute::Start,
        K::Center => Distribute::Center,
        K::End | K::FlexEnd | K::Right => Distribute::End,
        K::SpaceBetween => Distribute::Between,
        K::SpaceAround => Distribute::Around,
        K::SpaceEvenly => Distribute::Evenly,
        K::Stretch => Distribute::Stretch,
        _ => return None,
    })
}
