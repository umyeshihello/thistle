//! Backgrounds and masks (CSS Backgrounds and Borders Level 3). Both are placed
//! by the same properties, as hardly any element has both. Of several images,
//! only the first is used, and gradients are skipped.

use super::property::{Keyword, Property, Sum, Unit, Value};
use super::shorthand::Longhands;
use super::tokenizer::{Token, Tokenizer};
use std::sync::Arc;

#[derive(Default)]
struct Layer {
    image: Option<Value>,
    color: Option<Value>,
    placement: Longhands,
}

/// `background` or `mask`. `image` is the property that the image goes to.
pub fn background(css: &str, image: Property) -> Option<Longhands> {
    let mut tokens = Tokenizer::new(css);
    let mut color = Value::Color(crate::canvas::TRANSPARENT);
    let mut chosen: Option<Layer> = None;
    loop {
        let (css, comma) = tokens.take_until(|t| *t == Token::Delim(','));
        let mut layer = layer(css)?;
        // Only the last one can have a colour.
        color = layer.color.take().unwrap_or(color);
        if chosen.is_none() && layer.image.is_some() {
            chosen = Some(layer);
        }
        if comma.is_none() {
            break;
        }
    }
    let mut longhands = Vec::new();
    if image == Property::BackgroundImage {
        longhands.push((Property::BackgroundColor, color));
    }
    // Without an image, it does not matter where it would go.
    let Some(layer) = chosen else {
        longhands.push((image, Value::Keyword(Keyword::None)));
        return Some(longhands);
    };
    longhands.extend(layer.image.map(|url| (image, url)));
    for property in super::shorthand::PLACEMENT {
        let found = layer.placement.iter().find(|(p, _)| p == property).map(|(_, value)| value.clone());
        longhands.push((*property, found.unwrap_or(Value::Keyword(Keyword::Initial))));
    }
    Some(longhands)
}

fn layer(css: &str) -> Option<Layer> {
    let mut tokens = Tokenizer::new(css);
    let mut layer = Layer::default();
    let mut any = false;
    while let Some(token) = tokens.clone().next_solid() {
        any = true;
        let mut attempt = tokens.clone();
        if let Some(color) = Property::BackgroundColor.parse(&mut attempt) {
            (layer.color, tokens) = (Some(color), attempt);
        } else if let Some(position) = position(&mut tokens) {
            layer.placement.extend(position);
        } else if let Some(repeat) = repeat(&mut tokens) {
            layer.placement.extend(repeat);
        } else {
            tokens.next_solid();
            if let Some(url) = url(&token, &mut tokens) {
                layer.image = Some(url);
                continue;
            }
            match token {
                Token::Delim('/') => layer.placement.extend(size(&mut tokens)?),
                Token::Bad | Token::Open(_) | Token::Close(_) => return None,
                Token::Function(_) => _ = tokens.take_block(')'),
                _ => {}
            }
        }
    }
    any.then_some(layer)
}

/// The address in a token, which is followed by it if there are quotes.
fn url(token: &Token, tokens: &mut Tokenizer) -> Option<Value> {
    let url = match token {
        Token::Url(url) => url.to_string(),
        Token::Function(name) if name.eq_ignore_ascii_case("url") => {
            let mut inside = Tokenizer::new(tokens.take_block(')'));
            let Some(Token::String(url)) = inside.next_solid() else { return None };
            url.into_owned()
        }
        _ => return None,
    };
    Some(Value::Url(Arc::new(url)))
}

/// `background-image` or `mask-image`.
pub fn image(css: &str, property: Property) -> Option<Longhands> {
    let mut found = Value::Keyword(Keyword::None);
    let mut tokens = Tokenizer::new(css);
    let mut any = false;
    while let Some(token) = tokens.next_solid() {
        any = true;
        if let Some(url) = url(&token, &mut tokens) {
            found = url;
            break;
        }
        match token {
            Token::Function(_) => _ = tokens.take_block(')'),
            Token::Bad | Token::Open(_) | Token::Close(_) => return None,
            _ => {}
        }
    }
    any.then(|| vec![(property, found)])
}

/// Parses the values of a property for the first image.
pub fn placement(css: &str, parse: fn(&mut Tokenizer) -> Option<Longhands>) -> Option<Longhands> {
    let mut tokens = Tokenizer::new(css);
    let parsed = parse(&mut tokens)?;
    matches!(tokens.next_solid(), None | Some(Token::Delim(','))).then_some(parsed)
}

pub fn position(tokens: &mut Tokenizer) -> Option<Longhands> {
    use Keyword as K;
    // Each is a side and how far from it, which for lengths is the left or top.
    let mut parts: Vec<(Option<K>, Option<Value>)> = Vec::new();
    for _ in 0..4 {
        let mut attempt = tokens.clone();
        if let Some(value) = Property::BackgroundX.parse(&mut attempt) {
            match parts.last_mut() {
                // "right 10px", but in "right 10px" alone it is the height.
                Some((Some(_), offset @ None)) => *offset = Some(value),
                _ => parts.push((None, Some(value))),
            }
        } else if let Some(Token::Ident(word)) = {
            attempt = tokens.clone();
            attempt.next_solid()
        } && let Some(keyword @ (K::Left | K::Right | K::Top | K::Bottom | K::Center)) =
            Keyword::from_css(&word.to_ascii_lowercase())
        {
            parts.push((Some(keyword), None));
        } else {
            break;
        }
        *tokens = attempt;
    }
    let is_vertical = |side: Option<K>| matches!(side, Some(K::Top | K::Bottom));
    let center = || (Some(K::Center), None);
    let (x, y) = match &mut parts[..] {
        [] => return None,
        [(Some(side), offset @ Some(_))] if !is_vertical(Some(*side)) => ((Some(*side), None), (None, offset.take())),
        [(side, _)] if is_vertical(*side) => (center(), parts.remove(0)),
        [_] => (parts.remove(0), center()),
        [(first, _), (second, _), ..] => {
            let swapped = is_vertical(*first) || matches!(second, Some(K::Left | K::Right));
            let (first, second) = (parts.remove(0), parts.remove(0));
            if swapped { (second, first) } else { (first, second) }
        }
    };
    let value = |(side, offset): (Option<K>, Option<Value>)| match (side, offset) {
        (Some(K::Right | K::Bottom), Some(offset)) => from_end(offset),
        (Some(K::Right | K::Bottom), None) => Value::Length(100.0, Unit::Percent),
        (Some(K::Center), _) => Value::Length(50.0, Unit::Percent),
        (_, offset) => offset.unwrap_or(Value::Length(0.0, Unit::Percent)),
    };
    Some(vec![(Property::BackgroundX, value(x)), (Property::BackgroundY, value(y))])
}

/// 100% minus a length.
fn from_end(offset: Value) -> Value {
    let mut sum: Sum = match offset {
        Value::Calc(sum) => *sum,
        Value::Length(n, unit) => {
            let mut sum = Sum::default();
            sum[unit as usize] = n;
            sum
        }
        _ => Sum::default(),
    };
    sum.iter_mut().for_each(|n| *n = -*n);
    sum[Unit::Percent as usize] += 100.0;
    Value::Calc(Box::new(sum))
}

pub fn size(tokens: &mut Tokenizer) -> Option<Longhands> {
    let width = Property::BackgroundWidth.parse(tokens)?;
    let mut attempt = tokens.clone();
    let mut height = Value::Keyword(Keyword::Auto);
    if let Some(value) = Property::BackgroundHeight.parse(&mut attempt) {
        (height, *tokens) = (value, attempt);
    }
    Some(vec![(Property::BackgroundWidth, width), (Property::BackgroundHeight, height)])
}

pub fn repeat(tokens: &mut Tokenizer) -> Option<Longhands> {
    let mut next = || {
        let mut attempt = tokens.clone();
        let Some(Token::Ident(word)) = attempt.next_solid() else { return None };
        let axes = match &*word.to_ascii_lowercase() {
            "repeat" | "round" | "space" => (true, true),
            "no-repeat" => (false, false),
            "repeat-x" => (true, false),
            "repeat-y" => (false, true),
            _ => return None,
        };
        *tokens = attempt;
        Some(axes)
    };
    let (x, y) = next()?;
    let (x, y) = next().map_or((x, y), |(second, _)| (x, second));
    let value = |on| Value::Keyword(if on { Keyword::Repeat } else { Keyword::NoRepeat });
    Some(vec![(Property::BackgroundRepeatX, value(x)), (Property::BackgroundRepeatY, value(y))])
}

#[cfg(test)]
mod tests {
    use super::super::shorthand::parse;
    use super::*;

    /// The value of one property after parsing a declaration.
    fn value(name: &str, css: &str, property: Property) -> Option<Value> {
        parse(name, css)?.into_iter().find(|(p, _)| *p == property).map(|(_, value)| value)
    }

    #[test]
    fn shorthands() {
        use Property::*;
        let url = |s: &str| Some(Value::Url(Arc::new(s.to_string())));
        let css = "url('a b.png') no-repeat right 5px top/20px, linear-gradient(red, blue) #123456";
        let get = |property| value("background", css, property);
        assert_eq!(get(BackgroundImage), url("a b.png"));
        assert_eq!(get(BackgroundColor), Some(Value::Color(0x123456)));
        assert_eq!(get(BackgroundRepeatY), Some(Value::Keyword(Keyword::NoRepeat)));
        assert_eq!(get(BackgroundX), Some(from_end(Value::Length(5.0, Unit::Px))));
        assert_eq!(get(BackgroundWidth), Some(Value::Length(20.0, Unit::Px)));
        assert_eq!(value("background", "red", BackgroundImage), Some(Value::Keyword(Keyword::None)));
        assert_eq!(value("background-image", "none, url(x)", BackgroundImage), url("x"));
        assert_eq!(value("mask", "url(x) center/contain", MaskImage), url("x"));
        assert_eq!(value("-webkit-mask-image", "url(\"x\")", MaskImage), url("x"));
        for bad in ["", "url(a b) red", "red }"] {
            assert!(parse("background", bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn positions() {
        let percent = |n| Value::Length(n, Unit::Percent);
        let px = |n| Value::Length(n, Unit::Px);
        for (css, x, y) in [
            ("left", percent(0.0), percent(50.0)),
            ("bottom", percent(50.0), percent(100.0)),
            ("top right", percent(100.0), percent(0.0)),
            ("-5px 50%", px(-5.0), percent(50.0)),
            ("right 3px", percent(100.0), px(3.0)),
            ("left 3px top 4px", px(3.0), px(4.0)),
            ("bottom 4px left 3px", px(3.0), from_end(px(4.0))),
            ("7px, 9px 9px", px(7.0), percent(50.0)),
        ] {
            let parsed = parse("background-position", css).unwrap();
            assert_eq!((&parsed[0].1, &parsed[1].1), (&x, &y), "{css}");
        }
        assert!(parse("background-position", "red").is_none() && parse("background-size", "-5px").is_none());
    }
}
