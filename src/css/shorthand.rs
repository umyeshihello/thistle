//! Parsing whole declarations, most of which can set several properties.

use super::background;
use super::content;
use super::font_face::Families;
use super::property::{Keyword, Property, Unit, Value};
use super::tokenizer::{Token, Tokenizer};
use std::sync::Arc;

pub type Longhands = Vec<(Property, Value)>;

/// Where a background or mask goes.
pub const PLACEMENT: &[Property] = &[
    Property::BackgroundX,
    Property::BackgroundY,
    Property::BackgroundWidth,
    Property::BackgroundHeight,
    Property::BackgroundRepeatX,
    Property::BackgroundRepeatY,
];

/// Parses the value of a property or shorthand. `None` means that the
/// declaration is invalid or not supported, and has to be ignored.
pub fn parse(name: &str, css: &str) -> Option<Longhands> {
    let longhands = longhands(name)?;
    let mut tokens = Tokenizer::new(css);
    if let Some(Token::Ident(word)) = tokens.clone().next_solid()
        && let Some(keyword @ (Keyword::Inherit | Keyword::Initial | Keyword::Unset)) =
            Keyword::from_css(&word.to_ascii_lowercase())
    {
        tokens.next_solid();
        let is_alone = tokens.next_solid().is_none();
        return is_alone.then(|| longhands.iter().map(|p| (*p, Value::Keyword(keyword))).collect());
    }
    let is_generated = matches!(name, "content" | "counter-reset" | "counter-increment" | "counter-set");
    if is_generated && (is_none(css) || css.trim().eq_ignore_ascii_case("normal")) {
        return Some(vec![(longhands[0], Value::Keyword(Keyword::None))]);
    }
    if let Some(parsed) = parse_special(name, css, longhands) {
        return parsed;
    }
    let mut values = Vec::new();
    while tokens.clone().next_solid().is_some() {
        values.push(longhands[values.len().min(longhands.len() - 1)].parse(&mut tokens)?);
        if values.len() > longhands.len() {
            return None;
        }
    }
    // Shorthands for sides fill in what is missing from the opposite side.
    let value = |i: usize| match (values.len(), i) {
        (0, _) => None,
        (len, i) if i < len => Some(values[i].clone()),
        (1, _) => Some(values[0].clone()),
        (_, 2) => Some(values[0].clone()),
        (_, _) => Some(values[1].clone()),
    };
    longhands.iter().enumerate().map(|(i, p)| Some((*p, value(i)?))).collect()
}

/// The properties that a name stands for, or `None` if it is unknown.
pub fn longhands(name: &str) -> Option<&'static [Property]> {
    use Property::*;
    const MARGIN: &[Property] = &[MarginTop, MarginRight, MarginBottom, MarginLeft];
    const PADDING: &[Property] = &[PaddingTop, PaddingRight, PaddingBottom, PaddingLeft];
    const INSET: &[Property] = &[Top, Right, Bottom, Left];
    const WIDTHS: &[Property] = &[BorderTopWidth, BorderRightWidth, BorderBottomWidth, BorderLeftWidth];
    const STYLES: &[Property] = &[BorderTopStyle, BorderRightStyle, BorderBottomStyle, BorderLeftStyle];
    const COLORS: &[Property] = &[BorderTopColor, BorderRightColor, BorderBottomColor, BorderLeftColor];
    const BORDER: &[Property] = &[
        BorderTopWidth,
        BorderTopStyle,
        BorderTopColor,
        BorderRightWidth,
        BorderRightStyle,
        BorderRightColor,
        BorderBottomWidth,
        BorderBottomStyle,
        BorderBottomColor,
        BorderLeftWidth,
        BorderLeftStyle,
        BorderLeftColor,
    ];
    Some(match name {
        "margin" => MARGIN,
        "padding" => PADDING,
        "inset" => INSET,
        "border-width" => WIDTHS,
        "border-style" => STYLES,
        "border-color" => COLORS,
        "border" => BORDER,
        "border-top" => &[BorderTopWidth, BorderTopStyle, BorderTopColor],
        "border-inline-start" => &[BorderStartWidth, BorderStartStyle, BorderStartColor],
        "border-inline-end" => &[BorderEndWidth, BorderEndStyle, BorderEndColor],
        "border-right" => &[BorderRightWidth, BorderRightStyle, BorderRightColor],
        "border-bottom" => &[BorderBottomWidth, BorderBottomStyle, BorderBottomColor],
        "border-left" => &[BorderLeftWidth, BorderLeftStyle, BorderLeftColor],
        "background" => &[
            BackgroundColor,
            BackgroundImage,
            BackgroundX,
            BackgroundY,
            BackgroundWidth,
            BackgroundHeight,
            BackgroundRepeatX,
            BackgroundRepeatY,
        ],
        "background-position" | "mask-position" | "-webkit-mask-position" => &[BackgroundX, BackgroundY],
        "background-size" | "mask-size" | "-webkit-mask-size" => &[BackgroundWidth, BackgroundHeight],
        "background-repeat" | "mask-repeat" | "-webkit-mask-repeat" => &[BackgroundRepeatX, BackgroundRepeatY],
        "font" => &[FontStyle, FontWeight, FontSize, LineHeight, FontFamily],
        "flex" => &[FlexGrow, FlexShrink, FlexBasis],
        "flex-flow" => &[FlexDirection, FlexWrap],
        "gap" | "grid-gap" => &[RowGap, ColumnGap],
        "transform" | "-webkit-transform" => &[TranslateX, TranslateY, Scale],
        "translate" => &[TranslateX, TranslateY],
        "list-style" => &[ListStyle],
        "mask" | "-webkit-mask" => &[
            MaskImage,
            BackgroundX,
            BackgroundY,
            BackgroundWidth,
            BackgroundHeight,
            BackgroundRepeatX,
            BackgroundRepeatY,
        ],
        "-webkit-mask-image" => &[MaskImage],
        "text-decoration-line" => &[TextDecoration],
        "overflow-x" | "overflow-y" => &[Overflow],
        "margin-inline" => &[MarginStart, MarginEnd],
        "inset-inline" => &[InsetStart, InsetEnd],
        "margin-block" => &[MarginTop, MarginBottom],
        "margin-block-start" => &[MarginTop],
        "margin-block-end" => &[MarginBottom],
        "padding-inline" => &[PaddingStart, PaddingEnd],
        "padding-block" => &[PaddingTop, PaddingBottom],
        "padding-block-start" => &[PaddingTop],
        "padding-block-end" => &[PaddingBottom],
        _ => return Property::from_css(name).map(Property::alone),
    })
}

fn is_none(css: &str) -> bool {
    css.trim().eq_ignore_ascii_case("none")
}

/// Values that need more than one parsed value per longhand. The outer `None`
/// means that the general rules apply.
fn parse_special(name: &str, css: &str, longhands: &[Property]) -> Option<Option<Longhands>> {
    Some(match name {
        "border"
        | "border-top"
        | "border-right"
        | "border-bottom"
        | "border-left"
        | "border-inline-start"
        | "border-inline-end" => border(css, longhands),
        "background" => background::background(css, Property::BackgroundImage),
        "background-image" => background::image(css, Property::BackgroundImage),
        "mask" | "-webkit-mask" => background::background(css, Property::MaskImage),
        "mask-image" | "-webkit-mask-image" => background::image(css, Property::MaskImage),
        "background-position" | "mask-position" | "-webkit-mask-position" => {
            background::placement(css, background::position)
        }
        "background-size" | "mask-size" | "-webkit-mask-size" => background::placement(css, background::size),
        "background-repeat" | "mask-repeat" | "-webkit-mask-repeat" => background::placement(css, background::repeat),
        "font" => font(css),
        "font-family" => Some(vec![(Property::FontFamily, font_family(css)?)]),
        "content" => Some(vec![(Property::Content, Value::Content(content::parse(css)?))]),
        "counter-reset" | "counter-increment" | "counter-set" => {
            let default = i32::from(name == "counter-increment");
            Some(vec![(longhands[0], Value::Counts(content::parse_counts(css, default)?))])
        }
        "flex" => flex(css),
        // Only whole numbers, but calculations are rounded.
        "z-index" if css.contains('.') && !css.contains('(') => None,
        "flex-flow" => each_once(css, longhands),
        "transform" | "-webkit-transform" => transform(css),
        "translate" => translate(css, false),
        "text-decoration" | "text-decoration-line" => text_decoration(css),
        "list-style" | "list-style-type" => list_style(css),
        "border-spacing" => {
            // Only one distance is supported, so use the horizontal one.
            Property::BorderSpacing.parse(&mut Tokenizer::new(css)).map(|v| vec![(Property::BorderSpacing, v)])
        }
        "overflow" => Property::Overflow.parse(&mut Tokenizer::new(css)).map(|v| vec![(Property::Overflow, v)]),
        _ => return None,
    })
}

/// Parses values that can come in any order, at most one for each property.
/// Those left out get their initial value.
fn each_once(css: &str, properties: &[Property]) -> Option<Longhands> {
    let mut tokens = Tokenizer::new(css);
    let mut found: Vec<Option<Value>> = vec![None; properties.len()];
    while tokens.clone().next_solid().is_some() {
        let matched = properties.iter().enumerate().filter(|(i, _)| found[*i].is_none()).find_map(|(i, p)| {
            let mut attempt = tokens.clone();
            p.parse(&mut attempt).map(|value| (i, value, attempt))
        });
        let (i, value, rest) = matched?;
        found[i] = Some(value);
        tokens = rest;
    }
    if found.iter().all(Option::is_none) {
        return None;
    }
    let or_initial = |value: Option<Value>| value.unwrap_or(Value::Keyword(Keyword::Initial));
    Some(properties.iter().copied().zip(found.into_iter().map(or_initial)).collect())
}

fn border(css: &str, longhands: &[Property]) -> Option<Longhands> {
    let one = each_once(css, &longhands[..3])?;
    Some(longhands.iter().enumerate().map(|(i, p)| (*p, one[i % 3].1.clone())).collect())
}

/// The names of a list of families, in lowercase. Those without quotes can
/// consist of several words.
pub fn family_names(css: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut words: Vec<String> = Vec::new();
    for token in Tokenizer::new(css).chain([Token::Delim(',')]) {
        match token {
            Token::Ident(word) | Token::String(word) => words.push(word.to_ascii_lowercase()),
            Token::Delim(',') if !words.is_empty() => names.push(std::mem::take(&mut words).join(" ")),
            _ => {}
        }
    }
    names
}

/// Families can be web fonts. Of all others, only the difference between
/// monospaced and other fonts matters.
fn font_family(css: &str) -> Option<Value> {
    const GENERIC: [&str; 10] = [
        "serif",
        "sans-serif",
        "monospace",
        "cursive",
        "fantasy",
        "system-ui",
        "ui-monospace",
        "ui-sans-serif",
        "ui-serif",
        "math",
    ];
    let names = family_names(css);
    let first = names.first()?;
    let is_mono = ["mono", "courier", "consolas", "menlo"].iter().any(|m| first.contains(m))
        || names.iter().any(|name| name == "monospace");
    // What comes after a generic family is never used.
    let names: Vec<Box<str>> =
        names.into_iter().take_while(|n| !GENERIC.contains(&n.as_str())).map(Into::into).collect();
    if names.is_empty() {
        return Some(Value::Keyword(if is_mono { Keyword::Monospace } else { Keyword::Normal }));
    }
    Some(Value::Families(Arc::new(Families { names, is_mono })))
}

/// `font: [style weight ...] size[/line-height] family`
fn font(css: &str) -> Option<Longhands> {
    use Property::*;
    let mut tokens = Tokenizer::new(css);
    let mut style = Value::Keyword(Keyword::Normal);
    let mut weight = Value::Keyword(Keyword::Normal);
    let size = loop {
        let mut attempt = tokens.clone();
        if let Some(size) = FontSize.parse(&mut attempt) {
            tokens = attempt;
            break size;
        }
        let mut attempt = tokens.clone();
        if let Some(value) = FontWeight.parse(&mut attempt) {
            tokens = attempt;
            if value != Value::Keyword(Keyword::Normal) {
                weight = value;
            }
            continue;
        }
        let mut attempt = tokens.clone();
        if let Some(value) = FontStyle.parse(&mut attempt) {
            (style, tokens) = (value, attempt);
            continue;
        }
        // Variants and widths are skipped.
        let Some(Token::Ident(_)) = tokens.next_solid() else { return None };
    };
    let mut attempt = tokens.clone();
    let mut line_height = Value::Keyword(Keyword::Normal);
    if attempt.next_solid() == Some(Token::Delim('/')) {
        line_height = LineHeight.parse(&mut attempt)?;
        tokens = attempt;
    }
    let family = font_family(tokens.rest)?;
    Some(vec![
        (FontStyle, style),
        (FontWeight, weight),
        (FontSize, size),
        (LineHeight, line_height),
        (FontFamily, family),
    ])
}

fn flex(css: &str) -> Option<Longhands> {
    let mut tokens = Tokenizer::new(css);
    let (mut grow, mut shrink, mut basis) = (None, None, None);
    while let Some(token) = tokens.clone().next_solid() {
        match token {
            Token::Ident(word) if word.eq_ignore_ascii_case("none") => {
                (grow, shrink, basis) = (Some(0.0), Some(0.0), Some(Value::Keyword(Keyword::Auto)));
                tokens.next_solid();
            }
            Token::Number(n) if n >= 0.0 && shrink.is_none() => {
                if grow.is_none() {
                    grow = Some(n)
                } else {
                    shrink = Some(n)
                }
                tokens.next_solid();
            }
            _ if basis.is_none() => {
                basis = Some(Property::FlexBasis.parse(&mut tokens)?);
                // "flex: auto" and "flex: 10px" grow.
                grow = grow.or(Some(1.0));
            }
            _ => return None,
        }
    }
    grow?;
    Some(vec![
        (Property::FlexGrow, Value::Number(grow.unwrap_or(1.0))),
        (Property::FlexShrink, Value::Number(shrink.unwrap_or(1.0))),
        (Property::FlexBasis, basis.unwrap_or(Value::Length(0.0, Unit::Px))),
    ])
}

/// Only moving is supported, which pages use to keep menus out of sight. Other
/// transformations are skipped.
fn transform(css: &str) -> Option<Longhands> {
    let mut tokens = Tokenizer::new(css);
    let mut found = None;
    let mut scale = 1.0;
    while let Some(token) = tokens.next_solid() {
        match token {
            Token::Function(name) => {
                let arguments = tokens.take_block(')');
                if name.to_ascii_lowercase().starts_with("scale") {
                    // Only whether anything is left matters.
                    let mut factors = Tokenizer::new(arguments);
                    while let Some(factor) = factors.next_solid() {
                        if matches!(factor, Token::Number(0.0) | Token::Percentage(0.0)) {
                            scale = 0.0;
                        }
                    }
                }
                match name.to_ascii_lowercase().as_str() {
                    "translate" | "translatex" | "translate3d" => found = Some(translate(arguments, false)?),
                    "translatey" => found = Some(translate(arguments, true)?),
                    _ => {}
                }
            }
            Token::Ident(word) if word.eq_ignore_ascii_case("none") => {}
            _ => return None,
        }
    }
    let zero = || Value::Length(0.0, Unit::Px);
    let mut longhands = found.unwrap_or_else(|| vec![(Property::TranslateX, zero()), (Property::TranslateY, zero())]);
    longhands.push((Property::Scale, Value::Number(scale)));
    Some(longhands)
}

/// Parses one or two lengths. A single one is the vertical distance if `only_y`.
fn translate(css: &str, only_y: bool) -> Option<Longhands> {
    let mut tokens = Tokenizer::new(css);
    let first = Property::TranslateX.parse(&mut tokens)?;
    let mut rest = tokens.clone();
    if tokens.next_solid() == Some(Token::Delim(',')) {
        rest = tokens;
    }
    let second = Property::TranslateY.parse(&mut rest).unwrap_or(Value::Length(0.0, Unit::Px));
    let (x, y) = if only_y { (second, first) } else { (first, second) };
    Some(vec![(Property::TranslateX, x), (Property::TranslateY, y)])
}

/// Styles and colours of lines are skipped.
fn text_decoration(css: &str) -> Option<Longhands> {
    let mut lines = (false, false);
    let mut any = false;
    for token in Tokenizer::new(css) {
        any |= token != Token::Whitespace;
        match token {
            Token::Ident(word) if word.eq_ignore_ascii_case("underline") => lines.0 = true,
            Token::Ident(word) if word.eq_ignore_ascii_case("line-through") => lines.1 = true,
            Token::Bad | Token::Open(_) => return None,
            _ => {}
        }
    }
    let keyword = match lines {
        (false, false) => Keyword::None,
        (true, false) => Keyword::Underline,
        (false, true) => Keyword::LineThrough,
        (true, true) => Keyword::Both,
    };
    any.then(|| vec![(Property::TextDecoration, Value::Keyword(keyword))])
}

/// Images and positions are skipped, and all kinds of numbering are decimal.
fn list_style(css: &str) -> Option<Longhands> {
    let mut found = None;
    let mut tokens = Tokenizer::new(css);
    while let Some(token) = tokens.next_solid() {
        match token {
            Token::Ident(word) => match word.to_ascii_lowercase().as_str() {
                "inside" | "outside" => {}
                word => {
                    let word = if word.ends_with("-roman") || word.ends_with("-alpha") || word.ends_with("-latin") {
                        "decimal"
                    } else {
                        word
                    };
                    let keyword = Keyword::from_css(word)?;
                    if !Property::ListStyle.accepts().0.contains(&keyword) {
                        return None;
                    }
                    found = Some(keyword);
                }
            },
            // A custom marker, in place of which the list gets none.
            Token::String(_) => found = Some(Keyword::None),
            Token::Url(_) => {}
            Token::Function(_) => _ = tokens.take_block(')'),
            _ => return None,
        }
    }
    Some(vec![(Property::ListStyle, Value::Keyword(found.unwrap_or(Keyword::Disc)))])
}

#[cfg(test)]
mod tests {
    use super::*;
    use Property::*;

    fn px(n: f32) -> Value {
        Value::Length(n, Unit::Px)
    }

    #[test]
    fn sides() {
        let sides = |css| parse("margin", css).map(|l| l.into_iter().map(|(_, v)| v).collect::<Vec<_>>());
        assert_eq!(sides("1px").unwrap(), [px(1.0), px(1.0), px(1.0), px(1.0)]);
        assert_eq!(sides("0 auto").unwrap()[1], Value::Keyword(Keyword::Auto));
        assert_eq!(sides("1px 2px 3px").unwrap(), [px(1.0), px(2.0), px(3.0), px(2.0)]);
        assert_eq!(sides("1px 2px 3px 4px").unwrap()[3], px(4.0));
        for bad in ["", "1", "1px 2px 3px 4px 5px", "1px,2px", "red", "1px inherit"] {
            assert!(sides(bad).is_none(), "{bad}");
        }
        assert!(parse("padding", "-1px").is_none());
    }

    #[test]
    fn shorthands() {
        let border = parse("border", "red solid 1px").unwrap();
        assert_eq!(border.len(), 12);
        assert!(
            border.contains(&(BorderLeftColor, Value::Color(0xff0000))) && border.contains(&(BorderTopWidth, px(1.0)))
        );
        assert_eq!(parse("border", "0").unwrap()[1], (BorderTopStyle, Value::Keyword(Keyword::Initial)));
        let background = parse("background", "url(x.png) no-repeat 0 0 / cover, #fff").unwrap();
        assert_eq!(background[0], (BackgroundColor, Value::Color(0xffffff)));
        assert_eq!(
            parse("background", "linear-gradient(red, blue)").unwrap()[0].1,
            Value::Color(crate::canvas::TRANSPARENT)
        );
        let font = parse("font", "italic small-caps bold 12px/1.5 Menlo, serif").unwrap();
        assert!(font.contains(&(FontWeight, Value::Keyword(Keyword::Bold))));
        assert!(font.contains(&(LineHeight, Value::Number(1.5))));
        let is_mono =
            |v: &Value| *v == Value::Keyword(Keyword::Monospace) || matches!(v, Value::Families(f) if f.is_mono);
        assert!(font.iter().any(|(property, value)| *property == FontFamily && is_mono(value)));
        assert_eq!(parse("flex", "1").unwrap()[2].1, px(0.0));
        assert_eq!(parse("flex", "none").unwrap()[1].1, Value::Number(0.0));
        assert_eq!(parse("text-decoration", "underline dotted red").unwrap()[0].1, Value::Keyword(Keyword::Underline));
        let half = Value::Length(-50.0, Unit::Percent);
        assert_eq!(
            parse("transform", "rotate(45deg) translate(-50%, 1px)").unwrap(),
            [(TranslateX, half), (TranslateY, px(1.0)), (Scale, Value::Number(1.0))]
        );
        assert_eq!(parse("transform", "translateY(1px)").unwrap()[1].1, px(1.0));
        assert_eq!(parse("transform", "none").unwrap()[0].1, px(0.0));
        assert_eq!(parse("transform", "scale(1, 0)").unwrap()[2].1, Value::Number(0.0));
        assert_eq!(parse("content", "none").unwrap()[0].1, Value::Keyword(Keyword::None));
        assert!(parse("content", "a").is_none() && parse("counter-reset", "none").is_some());
        assert_eq!(parse("list-style", "none inside").unwrap()[0].1, Value::Keyword(Keyword::None));
    }

    #[test]
    fn calculations() {
        let calc = |css| parse("width", css).map(|l| l[0].1.clone());
        let sum = |px, em, percent| Some(Value::Calc(Box::new([px, em, 0.0, percent, 0.0, 0.0])));
        assert_eq!(calc("calc(100% - 2 * (1em + 10px))"), sum(-20.0, -2.0, 100.0));
        assert_eq!(calc("calc(-1 * 5px / 2)"), sum(-2.5, 0.0, 0.0));
        for bad in
            ["calc()", "calc(1px * 1px)", "calc(1px / 0)", "calc(1px + 1)", "calc(3)", "min(1px, 2px)", "calc(1px *)"]
        {
            assert_eq!(calc(bad), None, "{bad}");
        }
    }
}
