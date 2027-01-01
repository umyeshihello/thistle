//! The supported properties and the values they accept.

use super::calc::{Calc, calc, is_calc, length};
use super::color;
use super::content::{Content, Counts};
use super::font_face::Families;
use super::tokenizer::{Token, Tokenizer};
use crate::canvas::Color;
use std::sync::Arc;

/// Defines an enum whose variants have a CSS name.
macro_rules! named {
    ($(#[$doc:meta])* $name:ident { $($variant:ident $css:literal,)* }) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum $name { $($variant,)* }

        impl $name {
            /// Expects lowercase.
            pub fn from_css(name: &str) -> Option<$name> {
                match name {
                    $($css => Some($name::$variant),)*
                    _ => None,
                }
            }

            /// A list of just this one.
            pub fn alone(self) -> &'static [$name] {
                match self {
                    $($name::$variant => &[$name::$variant],)*
                }
            }
        }
    };
}

named! {
    /// Every keyword that some property accepts.
    Keyword {
        Auto "auto", None "none", Normal "normal", Inherit "inherit", Initial "initial", Unset "unset",
        CurrentColor "currentcolor",
        Block "block", Inline "inline", InlineBlock "inline-block", ListItem "list-item", FlowRoot "flow-root",
        Flex "flex", InlineFlex "inline-flex", Contents "contents",
        Table "table", InlineTable "inline-table", TableRow "table-row", TableCell "table-cell",
        TableRowGroup "table-row-group", TableHeaderGroup "table-header-group",
        TableFooterGroup "table-footer-group", TableCaption "table-caption",
        TableColumn "table-column", TableColumnGroup "table-column-group",
        Static "static", Relative "relative", Absolute "absolute", Fixed "fixed", Sticky "sticky",
        Left "left", Right "right", Both "both", Center "center", Justify "justify",
        // Also centres blocks, for `<center>` and `align=center`.
        LegacyCenter "-webkit-center",
        Start "start", End "end", FlexStart "flex-start", FlexEnd "flex-end", Stretch "stretch",
        SpaceBetween "space-between", SpaceAround "space-around", SpaceEvenly "space-evenly",
        Row "row", RowReverse "row-reverse", Column "column", ColumnReverse "column-reverse",
        Wrap "wrap", Nowrap "nowrap", WrapReverse "wrap-reverse",
        Bold "bold", Bolder "bolder", Lighter "lighter", Italic "italic", Oblique "oblique",
        Monospace "monospace", XxSmall "xx-small", XSmall "x-small", Small "small", Medium "medium",
        Large "large", XLarge "x-large", XxLarge "xx-large", Smaller "smaller", Larger "larger",
        Underline "underline", LineThrough "line-through",
        Pre "pre", PreWrap "pre-wrap", PreLine "pre-line", BreakSpaces "break-spaces",
        Baseline "baseline", Sub "sub", Super "super", Top "top", Middle "middle", Bottom "bottom",
        TextTop "text-top", TextBottom "text-bottom",
        Disc "disc", Circle "circle", Square "square", Decimal "decimal",
        Visible "visible", Hidden "hidden", Collapse "collapse", Scroll "scroll", Clip "clip",
        Ltr "ltr", Rtl "rtl", Embed "embed", Isolate "isolate", BidiOverride "bidi-override",
        IsolateOverride "isolate-override", Plaintext "plaintext",
        Separate "separate", ContentBox "content-box", BorderBox "border-box",
        Solid "solid", Dashed "dashed", Dotted "dotted", Double "double",
        Cover "cover", Contain "contain", Fill "fill", ScaleDown "scale-down",
        Repeat "repeat", NoRepeat "no-repeat",
        Groove "groove", Ridge "ridge", Inset "inset", Outset "outset", Thin "thin", Thick "thick",
    }
}

named! {
    Property {
        Display "display", Position "position", Float "float", Clear "clear",
        Color "color", BackgroundColor "background-color",
        BackgroundImage "background-image", MaskImage "mask-image",
        // Where either of them goes. The width can also be "cover" and "contain".
        BackgroundX "background-position-x", BackgroundY "background-position-y",
        BackgroundWidth "-thistle-background-width", BackgroundHeight "-thistle-background-height",
        BackgroundRepeatX "-thistle-background-repeat-x", BackgroundRepeatY "-thistle-background-repeat-y",
        ObjectFit "object-fit", Fill "fill", Stroke "stroke",
        FontSize "font-size", FontWeight "font-weight", FontStyle "font-style", FontFamily "font-family",
        LineHeight "line-height", TextAlign "text-align", TextDecoration "text-decoration",
        WhiteSpace "white-space", VerticalAlign "vertical-align", ListStyle "list-style-type",
        Visibility "visibility", Opacity "opacity", Overflow "overflow", BoxSizing "box-sizing",
        Width "width", Height "height",
        MinWidth "min-width", MinHeight "min-height", MaxWidth "max-width", MaxHeight "max-height",
        // The four sides are always in this order.
        MarginTop "margin-top", MarginRight "margin-right", MarginBottom "margin-bottom", MarginLeft "margin-left",
        PaddingTop "padding-top", PaddingRight "padding-right",
        PaddingBottom "padding-bottom", PaddingLeft "padding-left",
        BorderTopWidth "border-top-width", BorderRightWidth "border-right-width",
        BorderBottomWidth "border-bottom-width", BorderLeftWidth "border-left-width",
        BorderTopStyle "border-top-style", BorderRightStyle "border-right-style",
        BorderBottomStyle "border-bottom-style", BorderLeftStyle "border-left-style",
        BorderTopColor "border-top-color", BorderRightColor "border-right-color",
        BorderBottomColor "border-bottom-color", BorderLeftColor "border-left-color",
        Top "top", Right "right", Bottom "bottom", Left "left",
        // These become one of the above once the direction is known.
        MarginStart "margin-inline-start", MarginEnd "margin-inline-end",
        PaddingStart "padding-inline-start", PaddingEnd "padding-inline-end",
        BorderStartWidth "border-inline-start-width", BorderEndWidth "border-inline-end-width",
        BorderStartStyle "border-inline-start-style", BorderEndStyle "border-inline-end-style",
        BorderStartColor "border-inline-start-color", BorderEndColor "border-inline-end-color",
        InsetStart "inset-inline-start", InsetEnd "inset-inline-end",
        Direction "direction", UnicodeBidi "unicode-bidi",
        Content "content", CounterReset "counter-reset", CounterIncrement "counter-increment", CounterSet "counter-set",
        TranslateX "-thistle-translate-x", TranslateY "-thistle-translate-y", Scale "-thistle-scale",
        ZIndex "z-index",
        CaptionSide "caption-side",
        BorderCollapse "border-collapse", BorderSpacing "border-spacing",
        FlexDirection "flex-direction", FlexWrap "flex-wrap",
        FlexGrow "flex-grow", FlexShrink "flex-shrink", FlexBasis "flex-basis",
        JustifyContent "justify-content", AlignItems "align-items", AlignSelf "align-self",
        RowGap "row-gap", ColumnGap "column-gap",
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Unit {
    Px,
    Em,
    Rem,
    Percent,
    Vw,
    Vh,
}

/// A length for each unit, indexed by `Unit`, that are added up.
pub type Sum = [f32; 6];

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Keyword(Keyword),
    Number(f32),
    Length(f32, Unit),
    /// The result of `calc()`.
    Calc(Box<Sum>),
    Color(Color),
    /// In a thin pointer, because it would make all other values larger too.
    Url(Arc<String>),
    Families(Arc<Families>),
    Content(Arc<Content>),
    Counts(Arc<Counts>),
}

impl Value {
    /// A length or the result of a calculation with one.
    pub fn sum(&self) -> Option<Sum> {
        match self {
            Value::Length(n, unit) => {
                let mut sum = Sum::default();
                sum[*unit as usize] = *n;
                Some(sum)
            }
            Value::Calc(sum) => Some(**sum),
            _ => None,
        }
    }
}

// What a property accepts besides its keywords.
const LENGTH: u8 = 1;
const PERCENT: u8 = 2;
const NUMBER: u8 = 4;
const COLOR: u8 = 8;
const NEGATIVE: u8 = 16;

impl Property {
    /// The side that a logical property is about (CSS Logical Properties).
    pub fn physical(self, rtl: bool) -> Property {
        use Property::*;
        let pick = |left, right| if rtl { right } else { left };
        match self {
            MarginStart => pick(MarginLeft, MarginRight),
            MarginEnd => pick(MarginRight, MarginLeft),
            PaddingStart => pick(PaddingLeft, PaddingRight),
            PaddingEnd => pick(PaddingRight, PaddingLeft),
            BorderStartWidth => pick(BorderLeftWidth, BorderRightWidth),
            BorderEndWidth => pick(BorderRightWidth, BorderLeftWidth),
            BorderStartStyle => pick(BorderLeftStyle, BorderRightStyle),
            BorderEndStyle => pick(BorderRightStyle, BorderLeftStyle),
            BorderStartColor => pick(BorderLeftColor, BorderRightColor),
            BorderEndColor => pick(BorderRightColor, BorderLeftColor),
            InsetStart => pick(Left, Right),
            InsetEnd => pick(Right, Left),
            property => property,
        }
    }

    pub fn is_inherited(self) -> bool {
        use Property::*;
        matches!(
            self,
            Color
                | Fill
                | Stroke
                | FontSize
                | FontWeight
                | FontStyle
                | FontFamily
                | LineHeight
                | TextAlign
                | Direction
                | WhiteSpace
                | ListStyle
                | Visibility
                | BorderCollapse
                | CaptionSide
                | BorderSpacing
        )
    }

    pub fn accepts(self) -> (&'static [Keyword], u8) {
        use Keyword as K;
        use Property::*;
        const SIZE: u8 = LENGTH | PERCENT;
        match self.physical(false) {
            Display => (
                &[
                    K::None,
                    K::Block,
                    K::Inline,
                    K::InlineBlock,
                    K::ListItem,
                    K::FlowRoot,
                    K::Flex,
                    K::InlineFlex,
                    K::Contents,
                    K::Table,
                    K::InlineTable,
                    K::TableRow,
                    K::TableCell,
                    K::TableRowGroup,
                    K::TableHeaderGroup,
                    K::TableFooterGroup,
                    K::TableCaption,
                    K::TableColumn,
                    K::TableColumnGroup,
                ],
                0,
            ),
            Position => (&[K::Static, K::Relative, K::Absolute, K::Fixed, K::Sticky], 0),
            Float => (&[K::None, K::Left, K::Right], 0),
            Clear => (&[K::None, K::Left, K::Right, K::Both], 0),
            Color | BackgroundColor | BorderTopColor | BorderRightColor | BorderBottomColor | BorderLeftColor => {
                (&[K::CurrentColor], COLOR)
            }
            Fill | Stroke => (&[K::None, K::CurrentColor], COLOR),
            BackgroundImage | MaskImage => (&[K::None], 0),
            BackgroundX | BackgroundY => (&[], SIZE | NEGATIVE),
            BackgroundWidth => (&[K::Auto, K::Cover, K::Contain], SIZE),
            BackgroundHeight => (&[K::Auto], SIZE),
            BackgroundRepeatX | BackgroundRepeatY => (&[K::Repeat, K::NoRepeat], 0),
            ObjectFit => (&[K::Fill, K::Contain, K::Cover, K::None, K::ScaleDown], 0),
            FontSize => (
                &[K::XxSmall, K::XSmall, K::Small, K::Medium, K::Large, K::XLarge, K::XxLarge, K::Smaller, K::Larger],
                SIZE,
            ),
            FontWeight => (&[K::Normal, K::Bold, K::Bolder, K::Lighter], NUMBER),
            FontStyle => (&[K::Normal, K::Italic, K::Oblique], 0),
            FontFamily => (&[K::Normal, K::Monospace], 0),
            LineHeight => (&[K::Normal], SIZE | NUMBER),
            TextAlign => (&[K::Left, K::Right, K::Center, K::Justify, K::Start, K::End, K::LegacyCenter], 0),
            TextDecoration => (&[K::None, K::Underline, K::LineThrough, K::Both], 0),
            WhiteSpace => (&[K::Normal, K::Nowrap, K::Pre, K::PreWrap, K::PreLine, K::BreakSpaces], 0),
            VerticalAlign => (
                &[K::Baseline, K::Sub, K::Super, K::Top, K::Middle, K::Bottom, K::TextTop, K::TextBottom],
                SIZE | NEGATIVE,
            ),
            ListStyle => (&[K::None, K::Disc, K::Circle, K::Square, K::Decimal], 0),
            Visibility => (&[K::Visible, K::Hidden, K::Collapse], 0),
            Opacity => (&[], NUMBER | PERCENT),
            Overflow => (&[K::Visible, K::Hidden, K::Clip, K::Scroll, K::Auto], 0),
            BoxSizing => (&[K::ContentBox, K::BorderBox], 0),
            Width | Height => (&[K::Auto], SIZE),
            MinWidth | MinHeight => (&[K::Auto], SIZE),
            MaxWidth | MaxHeight => (&[K::None], SIZE),
            MarginTop | MarginRight | MarginBottom | MarginLeft | Top | Right | Bottom | Left => {
                (&[K::Auto], SIZE | NEGATIVE)
            }
            TranslateX | TranslateY => (&[], SIZE | NEGATIVE),
            Scale => (&[], NUMBER),
            ZIndex => (&[K::Auto], NUMBER | NEGATIVE),
            PaddingTop | PaddingRight | PaddingBottom | PaddingLeft => (&[], SIZE),
            BorderTopWidth | BorderRightWidth | BorderBottomWidth | BorderLeftWidth => {
                (&[K::Thin, K::Medium, K::Thick], LENGTH)
            }
            BorderTopStyle | BorderRightStyle | BorderBottomStyle | BorderLeftStyle => (
                &[
                    K::None,
                    K::Hidden,
                    K::Solid,
                    K::Dashed,
                    K::Dotted,
                    K::Double,
                    K::Groove,
                    K::Ridge,
                    K::Inset,
                    K::Outset,
                ],
                0,
            ),
            CaptionSide => (&[K::Top, K::Bottom], 0),
            BorderCollapse => (&[K::Collapse, K::Separate], 0),
            BorderSpacing => (&[], LENGTH),
            FlexDirection => (&[K::Row, K::RowReverse, K::Column, K::ColumnReverse], 0),
            FlexWrap => (&[K::Nowrap, K::Wrap, K::WrapReverse], 0),
            FlexGrow | FlexShrink => (&[], NUMBER),
            FlexBasis => (&[K::Auto], SIZE),
            JustifyContent => (
                &[
                    K::Normal,
                    K::Start,
                    K::End,
                    K::FlexStart,
                    K::FlexEnd,
                    K::Center,
                    K::Left,
                    K::Right,
                    K::SpaceBetween,
                    K::SpaceAround,
                    K::SpaceEvenly,
                    K::Stretch,
                ],
                0,
            ),
            AlignItems => {
                (&[K::Normal, K::Start, K::End, K::FlexStart, K::FlexEnd, K::Center, K::Baseline, K::Stretch], 0)
            }
            AlignSelf => (
                &[K::Auto, K::Normal, K::Start, K::End, K::FlexStart, K::FlexEnd, K::Center, K::Baseline, K::Stretch],
                0,
            ),
            RowGap | ColumnGap => (&[K::Normal], SIZE),
            Content => (&[K::Normal, K::None], 0),
            CounterReset | CounterIncrement | CounterSet => (&[K::None], 0),
            Direction => (&[K::Ltr, K::Rtl], 0),
            UnicodeBidi => (&[K::Normal, K::Embed, K::Isolate, K::BidiOverride, K::IsolateOverride, K::Plaintext], 0),
            // Replaced by the physical ones above.
            MarginStart | MarginEnd | PaddingStart | PaddingEnd | InsetStart | InsetEnd | BorderStartWidth
            | BorderEndWidth | BorderStartStyle | BorderEndStyle | BorderStartColor | BorderEndColor => (&[], 0),
        }
    }

    /// Reads one value of this property. Without one, nothing is consumed.
    pub fn parse(self, tokens: &mut Tokenizer) -> Option<Value> {
        let mut attempt = tokens.clone();
        let value = self.parse_next(&mut attempt)?;
        *tokens = attempt;
        Some(value)
    }

    fn parse_next(self, tokens: &mut Tokenizer) -> Option<Value> {
        let (keywords, accepts) = self.accepts();
        let has = |flag| accepts & flag != 0;
        let in_range = |n: f32| n >= 0.0 || has(NEGATIVE);
        let token = tokens.next_solid()?;
        if let Token::Ident(name) = &token
            && let Some(keyword) = Keyword::from_css(&name.to_ascii_lowercase())
            && keywords.contains(&keyword)
        {
            return Some(Value::Keyword(keyword));
        }
        match token {
            Token::Number(n) if has(NUMBER) && in_range(n) => Some(Value::Number(n)),
            // Lengths need a unit unless they are 0.
            Token::Number(0.0) if has(LENGTH) => Some(Value::Length(0.0, Unit::Px)),
            Token::Percentage(n) if has(PERCENT) && in_range(n) => Some(Value::Length(n, Unit::Percent)),
            Token::Dimension(n, unit) if has(LENGTH) && in_range(n) => length(n, &unit),
            Token::Function(name) if has(LENGTH | NUMBER) && is_calc(&name) => match calc(tokens.take_block(')'), 0)? {
                Calc::Length(sum) => has(LENGTH).then(|| Value::Calc(Box::new(sum))),
                Calc::Number(n) => has(NUMBER).then_some(Value::Number(n)),
            },
            token if has(COLOR) => color::parse(&token, tokens).map(Value::Color),
            _ => None,
        }
    }
}
