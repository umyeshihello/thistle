//! Units of length and `calc()` (CSS Values and Units Level 4).

use super::property::{Sum, Unit, Value};
use super::tokenizer::{Token, Tokenizer};

pub fn is_calc(name: &str) -> bool {
    name.eq_ignore_ascii_case("calc") || name.eq_ignore_ascii_case("-webkit-calc")
}

/// Converts absolute units to pixels.
pub fn length(n: f32, unit: &str) -> Option<Value> {
    let (factor, unit) = match unit.to_ascii_lowercase().as_str() {
        "px" => (1.0, Unit::Px),
        "em" => (1.0, Unit::Em),
        "rem" => (1.0, Unit::Rem),
        // Close enough for the bundled fonts.
        "ex" => (0.55, Unit::Em),
        "ch" => (0.64, Unit::Em),
        "vw" | "dvw" | "svw" | "lvw" => (1.0, Unit::Vw),
        "vh" | "dvh" | "svh" | "lvh" => (1.0, Unit::Vh),
        "pt" => (4.0 / 3.0, Unit::Px),
        "pc" => (16.0, Unit::Px),
        "in" => (96.0, Unit::Px),
        "cm" => (96.0 / 2.54, Unit::Px),
        "mm" => (9.6 / 2.54, Unit::Px),
        _ => return None,
    };
    Some(Value::Length(n * factor, unit))
}

pub enum Calc {
    Number(f32),
    Length(Sum),
}

/// Evaluates sums and products (CSS Values Level 4, section 10).
pub fn calc(css: &str, depth: usize) -> Option<Calc> {
    let mut tokens = Tokenizer::new(css);
    let mut total: Option<Calc> = None;
    let mut product: Option<Calc> = None;
    let mut subtract = false;
    let mut divide = None;
    let scale = |calc: Calc, by: f32| match calc {
        Calc::Number(n) => Calc::Number(n * by),
        Calc::Length(sum) => Calc::Length(sum.map(|n| n * by)),
    };
    let add = |a: Option<Calc>, b: Calc| match (a, b) {
        (None, b) => Some(b),
        (Some(Calc::Number(a)), Calc::Number(b)) => Some(Calc::Number(a + b)),
        (Some(Calc::Length(a)), Calc::Length(b)) => Some(Calc::Length(std::array::from_fn(|i| a[i] + b[i]))),
        _ => None,
    };
    while let Some(token) = tokens.next_solid() {
        let operand = match token {
            Token::Delim(c @ ('+' | '-')) => {
                total = Some(add(total, scale(product.take()?, if subtract { -1.0 } else { 1.0 }))?);
                subtract = c == '-';
                continue;
            }
            Token::Delim(c @ ('*' | '/')) if divide.is_none() && product.is_some() => {
                divide = Some(c == '/');
                continue;
            }
            Token::Number(n) => Calc::Number(n),
            Token::Percentage(n) => single(n, Unit::Percent),
            Token::Dimension(n, unit) => match length(n, &unit)? {
                Value::Length(n, unit) => single(n, unit),
                _ => return None,
            },
            Token::Open('(') if depth < 16 => calc(tokens.take_block(')'), depth + 1)?,
            Token::Function(name) if is_calc(&name) && depth < 16 => calc(tokens.take_block(')'), depth + 1)?,
            _ => return None,
        };
        product = Some(match (product.take(), divide.take(), operand) {
            (None, None, operand) => operand,
            (Some(a), Some(false), Calc::Number(b)) => scale(a, b),
            (Some(Calc::Number(a)), Some(false), b) => scale(b, a),
            (Some(a), Some(true), Calc::Number(b)) if b != 0.0 => scale(a, 1.0 / b),
            _ => return None,
        });
    }
    if divide.is_some() {
        return None;
    }
    add(total, scale(product?, if subtract { -1.0 } else { 1.0 }))
}

fn single(n: f32, unit: Unit) -> Calc {
    let mut sum = [0.0; 6];
    sum[unit as usize] = n;
    Calc::Length(sum)
}
