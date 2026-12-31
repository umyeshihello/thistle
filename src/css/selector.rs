//! Parsing and matching selectors (Selectors Level 4, the common part).

use super::tokenizer::{Token, Tokenizer};
use crate::dom::{Document, NodeId};
use std::cell::Cell;

/// `:is()` and `:not()` can contain each other this deep.
const MAX_NESTING: usize = 8;

#[derive(Debug, PartialEq)]
pub enum Part {
    Tag(Box<str>),
    Id(Box<str>),
    Class(Box<str>),
    Attr {
        name: Box<str>,
        test: AttrTest,
        ignore_case: bool,
    },
    /// `:is()` and `:where()`.
    Is(Box<[Selector]>),
    Not(Box<[Selector]>),
    /// `:nth-child(an+b)` and its relatives.
    Nth {
        a: i32,
        b: i32,
        from_end: bool,
        of_type: bool,
    },
    Root,
    /// The element that the fragment of the URL refers to.
    Target,
    Empty,
    /// `:link` and `:any-link`.
    Link,
    Checked,
    Disabled,
    Enabled,
    /// `::before` or `::after`. Moved to `Selector::pseudo` if it is where it
    /// belongs, and never matches otherwise.
    Pseudo(Pseudo),
    /// States that never apply here, such as `:hover` or `::selection`.
    Never,
    // Combinators.
    Descendant,
    Child,
    NextSibling,
    LaterSibling,
}

impl Part {
    pub fn is_combinator(&self) -> bool {
        matches!(self, Part::Descendant | Part::Child | Part::NextSibling | Part::LaterSibling)
    }
}

#[derive(Debug, PartialEq)]
pub enum AttrTest {
    Exists,
    Equals(Box<str>),
    HasWord(Box<str>),
    /// Equal, or starting with the value and "-".
    Lang(Box<str>),
    StartsWith(Box<str>),
    EndsWith(Box<str>),
    Contains(Box<str>),
}

/// A box that style sheets add inside of an element.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Pseudo {
    Before,
    After,
}

/// The parts are stored from right to left, in the order they are matched.
#[derive(Debug, PartialEq)]
pub struct Selector {
    pub parts: Box<[Part]>,
    /// Ids, classes and types, in 10 bits each.
    pub specificity: u32,
    /// Set if this is about a box inside of the element that matches.
    pub pseudo: Option<Pseudo>,
}

impl Selector {
    /// Whether it depends on the fragment of the URL.
    pub fn uses_target(&self) -> bool {
        self.parts.iter().any(|part| match part {
            Part::Target => true,
            Part::Is(list) | Part::Not(list) => list.iter().any(Selector::uses_target),
            _ => false,
        })
    }
}

/// Parses a comma-separated list. One invalid selector invalidates them all.
pub fn parse_list(css: &str) -> Option<Vec<Selector>> {
    parse_nested(css, 0, false)
}

/// `forgiving` lists, as in `:is()`, skip invalid selectors instead.
fn parse_nested(css: &str, depth: usize, forgiving: bool) -> Option<Vec<Selector>> {
    let mut tokens = Tokenizer::new(css);
    let mut selectors = Vec::new();
    loop {
        let (one, comma) = tokens.take_until(|t| *t == Token::Delim(','));
        match parse_one(one, depth) {
            Some(selector) => selectors.push(selector),
            None if forgiving => {}
            None => return None,
        }
        if comma.is_none() {
            return Some(selectors);
        }
    }
}

fn parse_one(css: &str, depth: usize) -> Option<Selector> {
    let mut tokens = Tokenizer::new(css.trim());
    // Compound selectors with the combinator in front of each.
    let mut compounds: Vec<(Option<Part>, Vec<Part>)> = vec![(None, Vec::new())];
    let mut specificity = [0u32; 3];
    let mut combinator = None;
    while let Some(token) = tokens.next() {
        let found = match token {
            Token::Whitespace => Some(Part::Descendant),
            Token::Delim('>') => Some(Part::Child),
            Token::Delim('+') => Some(Part::NextSibling),
            Token::Delim('~') => Some(Part::LaterSibling),
            _ => None,
        };
        if let Some(found) = found {
            // Whitespace around another combinator means nothing.
            match combinator {
                None | Some(Part::Descendant) => combinator = Some(found),
                Some(_) if found == Part::Descendant => {}
                Some(_) => return None,
            }
            continue;
        }
        if combinator.is_some() {
            if compounds.last()?.1.is_empty() {
                return None; // Starts with a combinator.
            }
            compounds.push((combinator.take(), Vec::new()));
        }
        let compound = &mut compounds.last_mut()?.1;
        let part = match token {
            // A type can only come first.
            Token::Ident(name) if compound.is_empty() => {
                specificity[2] += 1;
                Part::Tag(name.to_ascii_lowercase().into())
            }
            Token::Delim('*') if compound.is_empty() => Part::Is([].into()),
            Token::Hash(id) => {
                specificity[0] += 1;
                Part::Id(id.into())
            }
            Token::Delim('.') => {
                let Some(Token::Ident(class)) = tokens.next() else { return None };
                specificity[1] += 1;
                Part::Class(class.into())
            }
            Token::Open('[') => {
                specificity[1] += 1;
                parse_attr(tokens.take_block(']'))?
            }
            Token::Delim(':') => parse_pseudo(&mut tokens, &mut specificity, depth)?,
            _ => return None,
        };
        compound.push(part);
    }
    if combinator.is_some_and(|c| c != Part::Descendant) || compounds.last()?.1.is_empty() {
        return None;
    }
    // It has to be the very last thing, and is not allowed inside of `:is()`.
    let last = &mut compounds.last_mut()?.1;
    let pseudo = match last.last() {
        Some(Part::Pseudo(pseudo)) if depth == 0 => Some(*pseudo),
        _ => None,
    };
    if pseudo.is_some() {
        last.pop();
    }
    let mut parts = Vec::new();
    for (combinator, compound) in compounds.into_iter().rev() {
        // "*" matches everything, so it needs no part of its own.
        parts.extend(compound.into_iter().filter(|p| !matches!(p, Part::Is(list) if list.is_empty())));
        parts.extend(combinator);
    }
    let [ids, classes, types] = specificity.map(|n| n.min(1023));
    Some(Selector { parts: parts.into(), specificity: ids << 20 | classes << 10 | types, pseudo })
}

/// Parses what is between the brackets of an attribute selector.
fn parse_attr(css: &str) -> Option<Part> {
    let mut tokens = Tokenizer::new(css);
    let Some(Token::Ident(name)) = tokens.next_solid() else { return None };
    let name = name.to_ascii_lowercase().into();
    let operator = match tokens.next_solid() {
        None => return Some(Part::Attr { name, test: AttrTest::Exists, ignore_case: false }),
        Some(Token::Delim('=')) => '=',
        Some(Token::Delim(c)) if tokens.next() == Some(Token::Delim('=')) => c,
        _ => return None,
    };
    let Some(Token::Ident(value) | Token::String(value)) = tokens.next_solid() else { return None };
    let value: Box<str> = value.into();
    let test = match operator {
        '=' => AttrTest::Equals(value),
        '~' => AttrTest::HasWord(value),
        '|' => AttrTest::Lang(value),
        '^' => AttrTest::StartsWith(value),
        '$' => AttrTest::EndsWith(value),
        '*' => AttrTest::Contains(value),
        _ => return None,
    };
    let ignore_case = match tokens.next_solid() {
        None => false,
        Some(Token::Ident(flag)) if flag.eq_ignore_ascii_case("i") => true,
        Some(Token::Ident(flag)) if flag.eq_ignore_ascii_case("s") => false,
        _ => return None,
    };
    Some(Part::Attr { name, test, ignore_case })
}

/// The first colon was just consumed.
fn parse_pseudo(tokens: &mut Tokenizer, specificity: &mut [u32; 3], depth: usize) -> Option<Part> {
    let nth = |a, b, from_end, of_type| Part::Nth { a, b, from_end, of_type };
    let mut token = tokens.next()?;
    let is_element = token == Token::Delim(':');
    if is_element {
        token = tokens.next()?;
    }
    if let Token::Function(name) = &token {
        let name = name.to_ascii_lowercase();
        let arguments = tokens.take_block(')');
        if is_element {
            return Some(Part::Never);
        }
        return Some(match name.as_str() {
            "is" | "where" | "not" | "matches" | "-webkit-any" | "-moz-any" => {
                if depth >= MAX_NESTING {
                    return None;
                }
                let list = parse_nested(arguments, depth + 1, name != "not")?;
                if name != "where" {
                    let highest = list.iter().map(|s| s.specificity).max().unwrap_or(0);
                    for (i, count) in specificity.iter_mut().enumerate() {
                        *count += highest >> (20 - 10 * i) & 1023;
                    }
                }
                match name.as_str() {
                    "not" => Part::Not(list.into()),
                    _ if list.is_empty() => Part::Never,
                    _ => Part::Is(list.into()),
                }
            }
            "nth-child" | "nth-last-child" | "nth-of-type" | "nth-last-of-type" => {
                specificity[1] += 1;
                let (a, b) = parse_nth(arguments)?;
                nth(a, b, name.contains("last"), name.ends_with("type"))
            }
            "lang" | "dir" | "has" | "host" | "host-context" | "state" => {
                specificity[1] += 1;
                Part::Never
            }
            _ => return None,
        });
    }
    let Token::Ident(name) = token else { return None };
    let name = name.to_ascii_lowercase();
    let is_vendor = name.starts_with("-webkit-");
    let pseudo = match name.as_str() {
        "before" => Some(Pseudo::Before),
        "after" => Some(Pseudo::After),
        _ => None,
    };
    // Old style sheets only have one colon.
    if let Some(pseudo) = pseudo {
        specificity[2] += 1;
        return Some(Part::Pseudo(pseudo));
    }
    if is_element {
        let known = matches!(
            name.as_str(),
            "first-line"
                | "first-letter"
                | "selection"
                | "placeholder"
                | "marker"
                | "backdrop"
                | "file-selector-button"
                | "cue"
        );
        return (known || is_vendor).then_some(Part::Never);
    }
    specificity[1] += 1;
    Some(match name.as_str() {
        "root" => Part::Root,
        "target" => Part::Target,
        "empty" => Part::Empty,
        "link" | "any-link" => Part::Link,
        "checked" => Part::Checked,
        "disabled" => Part::Disabled,
        "enabled" => Part::Enabled,
        "first-child" => nth(0, 1, false, false),
        "last-child" => nth(0, 1, true, false),
        "first-of-type" => nth(0, 1, false, true),
        "last-of-type" => nth(0, 1, true, true),
        "only-child" => Part::Not([only_of(false)].into()),
        "only-of-type" => Part::Not([only_of(true)].into()),
        "hover" | "active" | "focus" | "focus-within" | "focus-visible" | "visited" | "first-line" | "first-letter"
        | "required" | "optional" | "valid" | "invalid" | "user-valid" | "user-invalid" | "in-range"
        | "out-of-range" | "read-only" | "read-write" | "placeholder-shown" | "default" | "indeterminate"
        | "autofill" | "fullscreen" | "modal" | "popover-open" | "open" | "defined" | "playing" | "paused"
        | "scope" | "host" => Part::Never,
        _ if is_vendor => Part::Never,
        _ => return None,
    })
}

/// `:only-child` is "not one that has siblings": this matches those that do.
fn only_of(of_type: bool) -> Selector {
    let second = |from_end| Selector {
        // At least the second from this side.
        parts: [Part::Nth { a: 1, b: 2, from_end, of_type }].into(),
        specificity: 0,
        pseudo: None,
    };
    Selector { parts: [Part::Is([second(false), second(true)].into())].into(), specificity: 0, pseudo: None }
}

/// Parses "odd", "even", "3" or "2n + 1".
fn parse_nth(css: &str) -> Option<(i32, i32)> {
    let text: String = css.chars().filter(|c| !c.is_ascii_whitespace()).collect::<String>().to_ascii_lowercase();
    let number = |s: &str| s.parse::<i32>().ok();
    match text.as_str() {
        "odd" => return Some((2, 1)),
        "even" => return Some((2, 0)),
        _ => {}
    }
    let Some((a, b)) = text.split_once('n') else { return Some((0, number(&text)?)) };
    let a = match a {
        "" | "+" => 1,
        "-" => -1,
        a => number(a)?,
    };
    Some((a, if b.is_empty() { 0 } else { number(b)? }))
}

#[derive(PartialEq)]
enum Match {
    Yes,
    No,
    /// Trying other ancestors cannot help. This keeps matching from taking
    /// exponential time.
    Impossible,
}

/// Matches selectors against one document.
pub struct Matcher<'a> {
    doc: &'a Document,
    /// The last element whose position among its siblings was needed. Styles
    /// are computed in document order, so the next one is usually beside it.
    last_index: Cell<(NodeId, i32)>,
}

impl<'a> Matcher<'a> {
    pub fn new(doc: &'a Document) -> Self {
        Matcher { doc, last_index: Cell::new((0, 0)) }
    }

    pub fn matches(&self, selector: &Selector, node: NodeId) -> bool {
        self.run(&selector.parts, node) == Match::Yes
    }

    fn run(&self, parts: &[Part], node: NodeId) -> Match {
        let doc = self.doc;
        for (i, part) in parts.iter().enumerate() {
            let rest = &parts[i + 1..];
            match part {
                Part::Descendant => {
                    for ancestor in self.element_ancestors(node) {
                        match self.run(rest, ancestor) {
                            Match::No => {}
                            result => return result,
                        }
                    }
                    return Match::Impossible;
                }
                Part::Child => {
                    return self.element_ancestors(node).next().map_or(Match::Impossible, |p| self.run(rest, p));
                }
                Part::NextSibling => {
                    return doc.previous_elements(node).next().map_or(Match::No, |s| self.run(rest, s));
                }
                Part::LaterSibling => {
                    for sibling in doc.previous_elements(node) {
                        match self.run(rest, sibling) {
                            Match::No => {}
                            result => return result,
                        }
                    }
                    return Match::No;
                }
                simple if !self.simple(simple, node) => return Match::No,
                _ => {}
            }
        }
        Match::Yes
    }

    fn element_ancestors(&self, node: NodeId) -> impl Iterator<Item = NodeId> {
        self.doc.ancestors(node).skip(1).filter(|n| *n != crate::dom::ROOT)
    }

    fn simple(&self, part: &Part, node: NodeId) -> bool {
        let doc = self.doc;
        match part {
            Part::Tag(tag) => doc.tag(node) == &**tag,
            Part::Id(id) => doc.attr(node, "id") == Some(id),
            Part::Class(class) => {
                doc.attr(node, "class").is_some_and(|c| c.split_ascii_whitespace().any(|c| c == &**class))
            }
            Part::Attr { name, test, ignore_case } => {
                doc.attr(node, name).is_some_and(|value| test.matches(value, *ignore_case))
            }
            Part::Is(list) => list.iter().any(|s| self.matches(s, node)),
            Part::Not(list) => !list.iter().any(|s| self.matches(s, node)),
            Part::Nth { a, b, from_end, of_type } => {
                let offset = self.position(node, *from_end, *of_type) - b;
                if *a == 0 { offset == 0 } else { offset % a == 0 && offset / a >= 0 }
            }
            Part::Root => doc.parent(node) == Some(crate::dom::ROOT),
            Part::Target => doc.target == Some(node),
            Part::Empty => doc.children(node).next().is_none(),
            Part::Link => doc.tag(node) == "a" && doc.attr(node, "href").is_some(),
            Part::Checked => doc.tag(node) != "option" && crate::form::is_checked(doc, node),
            Part::Disabled => crate::form::is_disabled(doc, node),
            Part::Enabled => crate::form::control(doc, node).is_some() && !crate::form::is_disabled(doc, node),
            _ => false,
        }
    }

    /// Counts from 1.
    fn position(&self, node: NodeId, from_end: bool, of_type: bool) -> i32 {
        let doc = self.doc;
        let same = |n: &NodeId| !of_type || doc.tag(*n) == doc.tag(node);
        if from_end {
            return 1 + doc.next_elements(node).filter(same).count() as i32;
        }
        if of_type {
            return 1 + doc.previous_elements(node).filter(same).count() as i32;
        }
        let (last, last_index) = self.last_index.get();
        let mut index = 1;
        if last == node {
            return last_index;
        }
        for sibling in doc.previous_elements(node) {
            if sibling == last {
                index += last_index;
                break;
            }
            index += 1;
        }
        self.last_index.set((node, index));
        index
    }
}

impl AttrTest {
    fn matches(&self, value: &str, ignore_case: bool) -> bool {
        if ignore_case {
            let lower = |s: &str| s.to_ascii_lowercase().into_boxed_str();
            let test = match self {
                AttrTest::Exists => return true,
                AttrTest::Equals(v) => AttrTest::Equals(lower(v)),
                AttrTest::HasWord(v) => AttrTest::HasWord(lower(v)),
                AttrTest::Lang(v) => AttrTest::Lang(lower(v)),
                AttrTest::StartsWith(v) => AttrTest::StartsWith(lower(v)),
                AttrTest::EndsWith(v) => AttrTest::EndsWith(lower(v)),
                AttrTest::Contains(v) => AttrTest::Contains(lower(v)),
            };
            return test.matches(&lower(value), false);
        }
        match self {
            AttrTest::Exists => true,
            AttrTest::Equals(v) => value == &**v,
            AttrTest::HasWord(v) => value.split_ascii_whitespace().any(|w| w == &**v),
            AttrTest::Lang(v) => value.strip_prefix(&**v).is_some_and(|rest| rest.is_empty() || rest.starts_with('-')),
            // An empty value matches nothing.
            AttrTest::StartsWith(v) => !v.is_empty() && value.starts_with(&**v),
            AttrTest::EndsWith(v) => !v.is_empty() && value.ends_with(&**v),
            AttrTest::Contains(v) => !v.is_empty() && value.contains(&**v),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dom::ROOT;
    use crate::html::parse;

    /// The ids of the elements that match.
    fn select(html: &str, selector: &str) -> String {
        let doc = parse(html);
        let list = parse_list(selector).unwrap_or_else(|| panic!("{selector}"));
        let matcher = Matcher::new(&doc);
        let hits = doc.descendants(ROOT).filter(|n| list.iter().any(|s| matcher.matches(s, *n)));
        hits.filter_map(|n| doc.attr(n, "id")).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn matching() {
        let html = "<div id=a class='x y' lang=en-US><p id=b>1</p><p id=c class=x><a id=d href='/w/i.PNG'>2</a></p>
            <p id=e></p></div><ul id=f><li id=g><li id=h><li id=i><li id=j></ul>";
        for (selector, expected) in [
            ("#a", "a"),
            (".x.y", "a"),
            ("div p", "b c e"),
            ("div > a, p > a", "d"),
            ("div a", "d"),
            ("body p.x a[href]", "d"),
            ("p + p", "c e"),
            ("#b ~ p", "c e"),
            ("#b~p a", "d"),
            ("[lang|=en]", "a"),
            ("[class~=y]", "a"),
            ("a[href$='.png' i]", "d"),
            ("a[href$='.png']", ""),
            ("[href^='/w'][href*=i]", "d"),
            ("li:first-child, li:last-child", "g j"),
            ("li:nth-child(odd)", "g i"),
            ("li:nth-child(-n + 2)", "g h"),
            ("li:nth-last-child(2)", "i"),
            ("p:nth-of-type(3)", "e"),
            ("a:only-child", "d"),
            ("li:not(:first-child, #j)", "h i"),
            (":is(ul, div) > :where(p):empty", "e"),
            ("p:hover, a::selection, a:link", "d"),
            (":is(a::before), a::before:hover, a::before b", ""),
            ("*#e", "e"),
            ("UL", "f"),
            (":root > body > ul", "f"),
        ] {
            assert_eq!(select(html, selector), expected, "{selector}");
        }
    }

    #[test]
    fn invalid_selectors() {
        for bad in [
            "",
            "a,,b",
            "a,",
            "> a",
            "a >",
            "a > > b",
            ".1",
            "a..b",
            "[=x]",
            ":nope",
            "::nope",
            "a:nth-child(x)",
            "a{",
            "&",
            "#",
        ] {
            assert!(parse_list(bad).is_none(), "{bad}");
        }
        assert!(parse_list(":is(:nope, a)").is_some());
        assert!(parse_list(&":not(".repeat(10_000)).is_none());
    }

    #[test]
    fn specificity() {
        let of = |s| parse_list(s).unwrap()[0].specificity;
        assert!(of("#a") > of(".a.b.c") && of(".a") > of("ul li a") && of("a") > of("*"));
        assert_eq!(of(":where(#a) p"), of("p"));
        assert_eq!(of(":not(#a, b) p"), of("#a p"));
    }

    #[test]
    fn pseudo_elements() {
        let one = |s| parse_list(s).unwrap().remove(0);
        assert_eq!(one("a::before").pseudo, Some(Pseudo::Before));
        assert_eq!(
            (one("a b > .c:AFTER").pseudo, one("a b > .c:AFTER").parts),
            (Some(Pseudo::After), one("a b > .c").parts)
        );
        assert!(one("::after").parts.is_empty());
        assert_eq!((one("a").pseudo, one("a::before b").pseudo), (None, None));
        assert!(one("a::before").specificity > one("a").specificity);
    }

    #[test]
    fn long_selectors_stay_fast() {
        let html = "<div>".repeat(150) + "<p id=a>";
        assert_eq!(select(&html, &("b ".to_string() + &"div ".repeat(100) + "p")), "");
    }
}
