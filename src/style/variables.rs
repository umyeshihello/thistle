//! Custom properties and `var()` (CSS Custom Properties Level 1).

use crate::css::{Token, Tokenizer, contains_var};
use std::collections::HashMap;
use std::rc::Rc;

/// Limits for pages where variables refer to each other in circles, or
/// multiply their size with each step.
const MAX_DEPTH: usize = 16;
const MAX_LENGTH: usize = 64 * 1024;

/// The custom properties set on one element, and those it inherits.
pub struct Scope {
    pub parent: Option<Rc<Scope>>,
    pub values: HashMap<Box<str>, Box<str>>,
}

/// A variable's value, together with the scope it was set in.
fn find<'a>(mut scope: Option<&'a Scope>, name: &str) -> Option<(&'a str, &'a Scope)> {
    while let Some(current) = scope {
        if let Some(value) = current.values.get(name) {
            return Some((value, current));
        }
        scope = current.parent.as_deref();
    }
    None
}

/// Replaces every `var()`. `None` makes the declaration invalid.
pub fn substitute(value: &str, scope: Option<&Scope>) -> Option<String> {
    let mut out = String::new();
    expand(value, scope, 0, &mut out)?;
    Some(out)
}

fn expand(value: &str, scope: Option<&Scope>, depth: usize, out: &mut String) -> Option<()> {
    if depth > MAX_DEPTH {
        return None;
    }
    let mut tokens = Tokenizer::new(value);
    let mut copied = value;
    loop {
        let before = tokens.rest;
        let Some(token) = tokens.next() else { break };
        let Token::Function(name) = token else { continue };
        if !name.eq_ignore_ascii_case("var") {
            continue;
        }
        out.push_str(&copied[..copied.len() - before.len()]);
        let arguments = tokens.take_block(')');
        copied = tokens.rest;

        let mut arguments = Tokenizer::new(arguments);
        let Some(Token::Ident(name)) = arguments.next_solid() else { return None };
        let start = out.len();
        let found = find(scope, &name).filter(|(value, scope)| {
            // Nested variables were resolved where they were set.
            let done = !value.is_empty() && !value.eq_ignore_ascii_case("initial");
            done && if contains_var(value) {
                expand(value, Some(scope), depth + 1, out).is_some()
            } else {
                out.push_str(value);
                true
            }
        });
        if found.is_none() {
            out.truncate(start);
            if arguments.next_solid() != Some(Token::Delim(',')) {
                return None;
            }
            expand(arguments.rest, scope, depth + 1, out)?;
        }
        if out.len() > MAX_LENGTH {
            return None;
        }
    }
    out.push_str(copied);
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn substitutes() {
        let scope = |parent, values: &[(&str, &str)]| {
            let values = values.iter().map(|(n, v)| ((*n).into(), (*v).into())).collect();
            Rc::new(Scope { parent, values })
        };
        let outer = scope(None, &[("--a", "1px"), ("--b", "var(--a) solid"), ("--loop", "var(--loop)")]);
        let inner = scope(Some(outer), &[("--a", "2px"), ("--big", &"var(--b)".repeat(20))]);
        let run = |css| substitute(css, Some(&inner));
        assert_eq!(run("var(--a) red").as_deref(), Some("2px red"));
        assert_eq!(run("VAR( --b )").as_deref(), Some("1px solid"), "uses the outer --a");
        assert_eq!(run("calc(1px + var(--no, var(--a)))").as_deref(), Some("calc(1px +  2px)"));
        assert_eq!(run("var(--no,)").as_deref(), Some(""));
        for bad in ["var(--no)", "var(--loop)", "var()", "var(--no, var(--no))"] {
            assert_eq!(run(bad), None, "{bad}");
        }
    }

    #[test]
    fn growth_is_limited() {
        let values = (0..30).map(|i| (format!("--v{}", i + 1).into(), format!("var(--v{i})").repeat(10).into()));
        let mut values: HashMap<Box<str>, Box<str>> = values.collect();
        values.insert("--v0".into(), "xxxxxxxxxx".into());
        assert_eq!(substitute("var(--v12)", Some(&Scope { parent: None, values })), None);
    }
}
