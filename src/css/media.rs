//! Media queries (Media Queries Level 4) and `@supports` conditions.

use super::parser::parse_declarations;
use super::tokenizer::{Token, Tokenizer};

/// What the queries are evaluated against, in CSS pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    pub width: f32,
    pub height: f32,
}

/// A comma-separated list, of which one query has to match.
#[derive(Clone, Debug, PartialEq)]
pub struct MediaList(Vec<Query>);

#[derive(Clone, Debug, Default, PartialEq)]
struct Query {
    negated: bool,
    /// Set if a condition is known to be false whatever the viewport.
    never: bool,
    ranges: Vec<Range>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Range {
    feature: Feature,
    min: f32,
    max: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Feature {
    Width,
    Height,
    /// Width divided by height.
    Ratio,
}

impl MediaList {
    pub fn parse(css: &str) -> MediaList {
        let mut tokens = Tokenizer::new(css);
        let mut queries = Vec::new();
        loop {
            let (query, comma) = tokens.take_until(|t| *t == Token::Delim(','));
            let blank = query.trim().is_empty();
            if !(blank && queries.is_empty() && comma.is_none()) {
                // A query with an error is the same as "not all".
                queries.push(Query::parse(query).unwrap_or(Query { never: true, ..Query::default() }));
            }
            if comma.is_none() {
                return MediaList(queries);
            }
        }
    }

    /// Whether there is a window that this matches, unlike for `print`.
    pub fn can_match(&self) -> bool {
        self.0.is_empty() || self.0.iter().any(|q| q.negated || !q.never)
    }

    pub fn matches(&self, viewport: Viewport) -> bool {
        self.0.is_empty() || self.0.iter().any(|q| q.matches(viewport))
    }
}

impl Query {
    fn parse(css: &str) -> Option<Query> {
        let mut query = Query::default();
        let mut tokens = Tokenizer::new(css);
        let mut first = true;
        while let Some(token) = tokens.next_solid() {
            match token {
                Token::Ident(word) => match word.to_ascii_lowercase().as_str() {
                    "not" if first => query.negated = true,
                    "only" | "and" => {}
                    "all" | "screen" => {}
                    "or" | "layer" | "not" => return None,
                    // Other media types, such as "print".
                    _ => query.never = true,
                },
                Token::Open('(') => query.condition(tokens.take_block(')'))?,
                _ => return None,
            }
            first = false;
        }
        (!first).then_some(query)
    }

    /// Adds what is between a pair of parentheses.
    fn condition(&mut self, css: &str) -> Option<()> {
        if css.trim_start().starts_with('(') {
            // Extra parentheses around one condition.
            let inner = Query::parse(css)?;
            self.never |= inner.never;
            self.ranges.extend(inner.ranges);
            return (!inner.negated).then_some(());
        }
        if css.contains(['<', '>', '=']) {
            return self.comparison(css);
        }
        let (name, value) = css.split_once(':').map_or((css, None), |(name, value)| (name, Some(value.trim())));
        let name = name.trim().to_ascii_lowercase();
        let (min, max) = (name.starts_with("min-"), name.starts_with("max-"));
        let base = name.trim_start_matches("min-").trim_start_matches("max-");
        if let Some(feature) = Feature::parse(base) {
            let (low, high) = match value {
                None => (f32::MIN_POSITIVE, f32::MAX),
                Some(value) => {
                    let number = feature.value(value)?;
                    (if max { 0.0 } else { number }, if min { f32::MAX } else { number })
                }
            };
            self.ranges.push(Range { feature, min: low, max: high });
            return Some(());
        }
        let value = value.map(str::to_ascii_lowercase);
        let holds = match (name.as_str(), value.as_deref()) {
            ("orientation", Some("landscape")) => {
                self.ranges.push(Range { feature: Feature::Ratio, min: 1.0, max: f32::MAX });
                true
            }
            ("orientation", Some("portrait")) => {
                self.ranges.push(Range { feature: Feature::Ratio, min: 0.0, max: 1.0 });
                true
            }
            ("prefers-color-scheme", Some(scheme)) => scheme == "light",
            ("prefers-reduced-motion", Some(value)) => value == "reduce",
            ("prefers-reduced-motion" | "color", None) => true,
            ("hover" | "any-hover", value) => value != Some("none"),
            ("pointer" | "any-pointer", value) => matches!(value, None | Some("fine")),
            ("scripting", value) => value == Some("none"),
            _ => false,
        };
        self.never |= !holds;
        Some(())
    }

    /// Parses "width >= 600px" and "400px < width <= 600px".
    fn comparison(&mut self, css: &str) -> Option<()> {
        let mut parts: Vec<&str> = Vec::new();
        let mut operators = Vec::new();
        let mut rest = css;
        while let Some(i) = rest.find(['<', '>', '=']) {
            parts.push(rest[..i].trim());
            let len = if rest[i..].starts_with("<=") || rest[i..].starts_with(">=") { 2 } else { 1 };
            operators.push(&rest[i..i + len]);
            rest = &rest[i + len..];
        }
        parts.push(rest.trim());
        let position = parts.iter().position(|p| Feature::parse(&p.to_ascii_lowercase()).is_some())?;
        let feature = Feature::parse(&parts[position].to_ascii_lowercase())?;
        let mut range = Range { feature, min: 0.0, max: f32::MAX };
        for (i, operator) in operators.into_iter().enumerate() {
            // Each operator compares the feature with the value on its other side.
            let (value, feature_first) = if i == position {
                (parts.get(i + 1)?, true)
            } else if i + 1 == position {
                (parts.get(i)?, false)
            } else {
                return None;
            };
            let value = feature.value(value)?;
            const STEP: f32 = 0.01;
            match (operator, feature_first) {
                ("=", _) => (range.min, range.max) = (value, value),
                (">=", true) | ("<=", false) => range.min = value,
                (">", true) | ("<", false) => range.min = value + STEP,
                ("<=", true) | (">=", false) => range.max = value,
                _ => range.max = value - STEP,
            }
        }
        self.ranges.push(range);
        Some(())
    }

    fn matches(&self, viewport: Viewport) -> bool {
        let holds = |range: &Range| {
            let value = match range.feature {
                Feature::Width => viewport.width,
                Feature::Height => viewport.height,
                Feature::Ratio => viewport.width / viewport.height.max(1.0),
            };
            range.min <= value && value <= range.max
        };
        (!self.never && self.ranges.iter().all(holds)) != self.negated
    }
}

impl Feature {
    fn parse(name: &str) -> Option<Feature> {
        match name {
            "width" | "device-width" => Some(Feature::Width),
            "height" | "device-height" => Some(Feature::Height),
            "aspect-ratio" => Some(Feature::Ratio),
            _ => None,
        }
    }

    fn value(self, css: &str) -> Option<f32> {
        if self == Feature::Ratio {
            let (a, b) = css.split_once('/').unwrap_or((css, "1"));
            return Some(a.trim().parse::<f32>().ok()? / b.trim().parse::<f32>().ok()?);
        }
        match Tokenizer::new(css).next_solid()? {
            Token::Number(0.0) => Some(0.0),
            Token::Dimension(n, unit) => match unit.to_ascii_lowercase().as_str() {
                "px" => Some(n),
                // Relative to the default font size, not the page's.
                "em" | "rem" => Some(n * 16.0),
                _ => None,
            },
            _ => None,
        }
    }
}

/// Evaluates the condition of an `@supports` rule.
pub fn supports(css: &str) -> bool {
    supports_nested(css, 0)
}

fn supports_nested(css: &str, depth: usize) -> bool {
    let mut tokens = Tokenizer::new(css);
    let mut result: Option<bool> = None;
    let (mut negate, mut is_or) = (false, false);
    while let Some(token) = tokens.next_solid() {
        let holds = match token {
            Token::Ident(word) => {
                match word.to_ascii_lowercase().as_str() {
                    "not" => negate = true,
                    "or" => is_or = true,
                    "and" => is_or = false,
                    _ => return false,
                }
                continue;
            }
            Token::Function(name) => {
                let arguments = tokens.take_block(')');
                name.eq_ignore_ascii_case("selector") && super::selector::parse_list(arguments).is_some()
            }
            Token::Open('(') => {
                let inner = tokens.take_block(')');
                let is_condition =
                    matches!(Tokenizer::new(inner).next_solid(), Some(Token::Open('(')) | Some(Token::Function(_)))
                        || inner.trim_start().get(..4).is_some_and(|s| s.eq_ignore_ascii_case("not "));
                if is_condition {
                    depth < 8 && supports_nested(inner, depth + 1)
                } else {
                    !parse_declarations(inner).is_empty()
                }
            }
            _ => return false,
        };
        let holds = holds != std::mem::take(&mut negate);
        result = Some(match result {
            None => holds,
            Some(before) if is_or => before || holds,
            Some(before) => before && holds,
        });
    }
    result.unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_queries() {
        let viewport = Viewport { width: 800.0, height: 600.0 };
        for (css, expected) in [
            ("", true),
            ("all", true),
            ("print", false),
            ("not print", true),
            ("only screen and (min-width: 800px)", true),
            ("(max-width:799px)", false),
            ("print, (min-width: 50em)", true),
            ("(min-width: 100px) and (max-width: 500px)", false),
            ("(width >= 640px)", true),
            ("(400px < width <= 800px)", true),
            ("(800px < width)", false),
            ("(orientation: landscape)", true),
            ("(prefers-color-scheme: dark)", false),
            ("not all and (min-width: 1px)", false),
            ("(unknown-thing: 3)", false),
            ("((min-width: 1px))", true),
            ("&&, screen", true),
            ("&&", false),
            ("screen and (min-width:", false),
        ] {
            assert_eq!(MediaList::parse(css).matches(viewport), expected, "{css}");
        }
    }

    #[test]
    fn supports_conditions() {
        for (css, expected) in [
            ("(display: flex)", true),
            ("(display: grid)", false),
            ("not (display: grid)", true),
            ("(display: flex) and (float: left)", true),
            ("(display: grid) or ((color: red) and (width: 1px))", true),
            ("selector(a > b)", true),
            ("selector(::nope)", false),
            ("", false),
            ("(", false),
        ] {
            assert_eq!(supports(css), expected, "{css}");
        }
    }
}
