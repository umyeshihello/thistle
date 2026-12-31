//! Colour values (CSS Color Module Level 4, the sRGB part).

use super::tokenizer::{Token, Tokenizer};
use crate::canvas::{Color, TRANSPARENT, rgba};

/// Parses a colour that is not `currentcolor`.
pub fn parse(token: &Token, rest: &mut Tokenizer) -> Option<Color> {
    match token {
        Token::Hash(hex) => parse_hex(hex),
        Token::Ident(name) if name.eq_ignore_ascii_case("transparent") => Some(TRANSPARENT),
        Token::Ident(name) => {
            let name = name.to_ascii_lowercase();
            let index = NAMES.binary_search_by_key(&name.as_str(), |(name, _)| name).ok()?;
            Some(NAMES[index].1)
        }
        Token::Function(name) => {
            let arguments = rest.take_block(')');
            match name.to_ascii_lowercase().as_str() {
                "rgb" | "rgba" => parse_rgb(arguments),
                "hsl" | "hsla" => parse_hsl(arguments),
                // Pages are always shown in light mode.
                "light-dark" => {
                    let mut arguments = Tokenizer::new(arguments);
                    let token = arguments.next_solid()?;
                    parse(&token, &mut arguments)
                }
                _ => None,
            }
        }
        _ => None,
    }
}

fn parse_hex(hex: &str) -> Option<Color> {
    let digits: Vec<u32> = hex.chars().map(|c| c.to_digit(16)).collect::<Option<_>>()?;
    let channels: Vec<f32> = match digits.len() {
        3 | 4 => digits.iter().map(|d| (d * 17) as f32).collect(),
        6 | 8 => digits.chunks(2).map(|d| (d[0] * 16 + d[1]) as f32).collect(),
        _ => return None,
    };
    Some(rgba(channels[0], channels[1], channels[2], channels.get(3).map_or(1.0, |a| a / 255.0)))
}

/// Reads three components and the optional alpha value. Both the comma and
/// the space-separated syntax are accepted.
fn components(css: &str) -> Option<([Token<'_>; 3], f32)> {
    let mut values = Vec::new();
    for token in Tokenizer::new(css) {
        match token {
            Token::Whitespace | Token::Delim(',' | '/') => {}
            Token::Ident(name) if name.eq_ignore_ascii_case("none") => values.push(Token::Number(0.0)),
            Token::Number(_) | Token::Percentage(_) | Token::Dimension(..) => values.push(token),
            _ => return None,
        }
    }
    let alpha = match values.get(3) {
        None => 1.0,
        Some(Token::Number(a)) => *a,
        Some(Token::Percentage(a)) => a / 100.0,
        Some(_) => return None,
    };
    let mut values = values.into_iter();
    let first = [values.next()?, values.next()?, values.next()?];
    (values.count() <= 1).then_some((first, alpha))
}

fn parse_rgb(css: &str) -> Option<Color> {
    let (values, alpha) = components(css)?;
    let channel = |t: &Token| match t {
        Token::Number(n) => Some(*n),
        Token::Percentage(p) => Some(p * 2.55),
        _ => None,
    };
    Some(rgba(channel(&values[0])?, channel(&values[1])?, channel(&values[2])?, alpha))
}

fn parse_hsl(css: &str) -> Option<Color> {
    let (values, alpha) = components(css)?;
    let hue = match &values[0] {
        Token::Number(n) => *n,
        Token::Dimension(n, unit) => match unit.to_ascii_lowercase().as_str() {
            "deg" => *n,
            "turn" => n * 360.0,
            "rad" => n.to_degrees(),
            "grad" => n * 0.9,
            _ => return None,
        },
        _ => return None,
    };
    let fraction = |t: &Token| match t {
        Token::Percentage(n) | Token::Number(n) => Some((n / 100.0).clamp(0.0, 1.0)),
        _ => None,
    };
    let (saturation, lightness) = (fraction(&values[1])?, fraction(&values[2])?);
    let channel = |n: f32| {
        let k = (n + hue.rem_euclid(360.0) / 30.0) % 12.0;
        let a = saturation * lightness.min(1.0 - lightness);
        255.0 * (lightness - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0))
    };
    Some(rgba(channel(0.0), channel(8.0), channel(4.0), alpha))
}

/// Sorted for binary search.
const NAMES: [(&str, Color); 148] = [
    ("aliceblue", 0xf0f8ff),
    ("antiquewhite", 0xfaebd7),
    ("aqua", 0x00ffff),
    ("aquamarine", 0x7fffd4),
    ("azure", 0xf0ffff),
    ("beige", 0xf5f5dc),
    ("bisque", 0xffe4c4),
    ("black", 0x000000),
    ("blanchedalmond", 0xffebcd),
    ("blue", 0x0000ff),
    ("blueviolet", 0x8a2be2),
    ("brown", 0xa52a2a),
    ("burlywood", 0xdeb887),
    ("cadetblue", 0x5f9ea0),
    ("chartreuse", 0x7fff00),
    ("chocolate", 0xd2691e),
    ("coral", 0xff7f50),
    ("cornflowerblue", 0x6495ed),
    ("cornsilk", 0xfff8dc),
    ("crimson", 0xdc143c),
    ("cyan", 0x00ffff),
    ("darkblue", 0x00008b),
    ("darkcyan", 0x008b8b),
    ("darkgoldenrod", 0xb8860b),
    ("darkgray", 0xa9a9a9),
    ("darkgreen", 0x006400),
    ("darkgrey", 0xa9a9a9),
    ("darkkhaki", 0xbdb76b),
    ("darkmagenta", 0x8b008b),
    ("darkolivegreen", 0x556b2f),
    ("darkorange", 0xff8c00),
    ("darkorchid", 0x9932cc),
    ("darkred", 0x8b0000),
    ("darksalmon", 0xe9967a),
    ("darkseagreen", 0x8fbc8f),
    ("darkslateblue", 0x483d8b),
    ("darkslategray", 0x2f4f4f),
    ("darkslategrey", 0x2f4f4f),
    ("darkturquoise", 0x00ced1),
    ("darkviolet", 0x9400d3),
    ("deeppink", 0xff1493),
    ("deepskyblue", 0x00bfff),
    ("dimgray", 0x696969),
    ("dimgrey", 0x696969),
    ("dodgerblue", 0x1e90ff),
    ("firebrick", 0xb22222),
    ("floralwhite", 0xfffaf0),
    ("forestgreen", 0x228b22),
    ("fuchsia", 0xff00ff),
    ("gainsboro", 0xdcdcdc),
    ("ghostwhite", 0xf8f8ff),
    ("gold", 0xffd700),
    ("goldenrod", 0xdaa520),
    ("gray", 0x808080),
    ("green", 0x008000),
    ("greenyellow", 0xadff2f),
    ("grey", 0x808080),
    ("honeydew", 0xf0fff0),
    ("hotpink", 0xff69b4),
    ("indianred", 0xcd5c5c),
    ("indigo", 0x4b0082),
    ("ivory", 0xfffff0),
    ("khaki", 0xf0e68c),
    ("lavender", 0xe6e6fa),
    ("lavenderblush", 0xfff0f5),
    ("lawngreen", 0x7cfc00),
    ("lemonchiffon", 0xfffacd),
    ("lightblue", 0xadd8e6),
    ("lightcoral", 0xf08080),
    ("lightcyan", 0xe0ffff),
    ("lightgoldenrodyellow", 0xfafad2),
    ("lightgray", 0xd3d3d3),
    ("lightgreen", 0x90ee90),
    ("lightgrey", 0xd3d3d3),
    ("lightpink", 0xffb6c1),
    ("lightsalmon", 0xffa07a),
    ("lightseagreen", 0x20b2aa),
    ("lightskyblue", 0x87cefa),
    ("lightslategray", 0x778899),
    ("lightslategrey", 0x778899),
    ("lightsteelblue", 0xb0c4de),
    ("lightyellow", 0xffffe0),
    ("lime", 0x00ff00),
    ("limegreen", 0x32cd32),
    ("linen", 0xfaf0e6),
    ("magenta", 0xff00ff),
    ("maroon", 0x800000),
    ("mediumaquamarine", 0x66cdaa),
    ("mediumblue", 0x0000cd),
    ("mediumorchid", 0xba55d3),
    ("mediumpurple", 0x9370db),
    ("mediumseagreen", 0x3cb371),
    ("mediumslateblue", 0x7b68ee),
    ("mediumspringgreen", 0x00fa9a),
    ("mediumturquoise", 0x48d1cc),
    ("mediumvioletred", 0xc71585),
    ("midnightblue", 0x191970),
    ("mintcream", 0xf5fffa),
    ("mistyrose", 0xffe4e1),
    ("moccasin", 0xffe4b5),
    ("navajowhite", 0xffdead),
    ("navy", 0x000080),
    ("oldlace", 0xfdf5e6),
    ("olive", 0x808000),
    ("olivedrab", 0x6b8e23),
    ("orange", 0xffa500),
    ("orangered", 0xff4500),
    ("orchid", 0xda70d6),
    ("palegoldenrod", 0xeee8aa),
    ("palegreen", 0x98fb98),
    ("paleturquoise", 0xafeeee),
    ("palevioletred", 0xdb7093),
    ("papayawhip", 0xffefd5),
    ("peachpuff", 0xffdab9),
    ("peru", 0xcd853f),
    ("pink", 0xffc0cb),
    ("plum", 0xdda0dd),
    ("powderblue", 0xb0e0e6),
    ("purple", 0x800080),
    ("rebeccapurple", 0x663399),
    ("red", 0xff0000),
    ("rosybrown", 0xbc8f8f),
    ("royalblue", 0x4169e1),
    ("saddlebrown", 0x8b4513),
    ("salmon", 0xfa8072),
    ("sandybrown", 0xf4a460),
    ("seagreen", 0x2e8b57),
    ("seashell", 0xfff5ee),
    ("sienna", 0xa0522d),
    ("silver", 0xc0c0c0),
    ("skyblue", 0x87ceeb),
    ("slateblue", 0x6a5acd),
    ("slategray", 0x708090),
    ("slategrey", 0x708090),
    ("snow", 0xfffafa),
    ("springgreen", 0x00ff7f),
    ("steelblue", 0x4682b4),
    ("tan", 0xd2b48c),
    ("teal", 0x008080),
    ("thistle", 0xd8bfd8),
    ("tomato", 0xff6347),
    ("turquoise", 0x40e0d0),
    ("violet", 0xee82ee),
    ("wheat", 0xf5deb3),
    ("white", 0xffffff),
    ("whitesmoke", 0xf5f5f5),
    ("yellow", 0xffff00),
    ("yellowgreen", 0x9acd32),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn color(css: &str) -> Option<Color> {
        let mut tokens = Tokenizer::new(css);
        let first = tokens.next()?;
        parse(&first, &mut tokens)
    }

    #[test]
    fn parses() {
        for (css, expected) in [
            ("#1aF", 0x11aaff),
            ("#12345678", 0x87123456), // The first byte is transparency.
            ("RebeccaPurple", 0x663399),
            ("transparent", TRANSPARENT),
            ("rgb(1, 2, 300)", 0x0102ff),
            ("rgb(100% 0 0 / 50%)", 0x7fff0000),
            ("rgba(0,0,0,0)", TRANSPARENT),
            ("hsl(120, 100%, 25%)", 0x008000),
            ("hsl(-120deg 100% 50%)", 0x0000ff),
            ("light-dark(white, black)", 0xffffff),
        ] {
            assert_eq!(color(css), Some(expected), "{css}");
        }
        for bad in
            ["#12", "#ggg", "nocolor", "rgb(1,2)", "rgb(a,b,c)", "rgb(1 2 3 4 5)", "color-mix(in srgb, red, blue)"]
        {
            assert_eq!(color(bad), None, "{bad}");
        }
    }
}
