//! Decides how each element looks: finds the rules that match it and applies
//! them in order (CSS Cascading and Inheritance Level 4).

mod computed;
mod generated;
mod hints;
mod variables;

use crate::css::{
    Declaration, Filter, FontFace, Index, Key, Keyword, Matcher, MediaList, Property, Pseudo, Rule, Stylesheet, Value,
    Viewport, longhands, parse_declarations, parse_value,
};
use crate::dom::{Document, NodeId, ROOT};
use crate::font::FontSet;
use computed::Units;
pub use computed::{
    Align, Display, Distribute, Embedding, Fit, Length, LineHeight, Marker, Paint, Position, Side, Space, Style,
    Vertical,
};
use generated::Generator;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, LazyLock};
use variables::{Scope, substitute};

static DEFAULTS: LazyLock<Stylesheet> = LazyLock::new(|| Stylesheet::parse(include_str!("style/ua.css")));

/// A style sheet as used by one page. Pages can share the parsed rules.
#[derive(Clone)]
pub struct Sheet {
    pub rules: Arc<Stylesheet>,
    /// All of these have to match, from `<link media>` and `@import`.
    pub media: Vec<MediaList>,
}

/// The window that a page is shown in, in device pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Window {
    pub width: f32,
    pub height: f32,
    /// Device pixels per CSS pixel.
    pub scale: f32,
}

impl Window {
    pub fn viewport(self) -> Viewport {
        Viewport { width: self.width / self.scale, height: self.height / self.scale }
    }
}

/// The styles of all elements in a document. Equal ones are stored once.
pub struct Styles {
    /// Index into `unique` for each node.
    by_node: Vec<u32>,
    unique: Vec<Style>,
    /// What the numbers in `Style::web_fonts` stand for.
    pub fonts: Arc<FontSet>,
}

/// A length outside of a style sheet, in device pixels.
pub fn length(css: &str, window: Window) -> Option<f32> {
    let values = parse_value("width", css)?;
    let units = Units::new(window);
    computed::resolve(&values.first()?.1, units.rem, &units).map(|length| length.of(window.width))
}

impl Styles {
    pub fn get(&self, id: NodeId) -> &Style {
        &self.unique[self.by_node[id as usize] as usize]
    }
}

/// Also adds the boxes of `::before` and `::after` to the document, in place of
/// those from the last time. Selectors do not see them.
pub fn compute(doc: &mut Document, sheets: &[Sheet], window: Window) -> Styles {
    doc.remove_generated();
    let root = Style::root(window.scale);
    let units = Units::new(window);
    let viewport = window.viewport();
    let (mut rules, mut faces) = (Vec::new(), Vec::new());
    add_rules(&mut rules, &mut faces, &DEFAULTS, viewport);
    let default_count = rules.len() as u32;
    for sheet in sheets.iter().filter(|s| s.media.iter().all(|m| m.matches(viewport))) {
        add_rules(&mut rules, &mut faces, &sheet.rules, viewport);
    }
    let tree = &*doc;
    let mut cascade = Cascade {
        doc: tree,
        matcher: Matcher::new(tree),
        index: Index::new((0..).zip(rules.iter().map(|(rule, _)| &rule.selector))),
        adds_content: rules.iter().map(|rule| adds_content(*rule)).collect(),
        rules,
        default_count,
        units,
        unique: vec![root],
        fonts: FontSet::new(faces),
        scopes: vec![None],
        known: HashMap::new(),
        ancestors: Vec::new(),
        matched: Vec::new(),
        pseudo_rules: Default::default(),
    };

    let mut by_node = vec![0; tree.len()];
    let mut generator = Generator::default();
    for id in tree.descendants(ROOT) {
        let parent = by_node[tree.parent(id).unwrap_or(ROOT) as usize];
        // Text looks like its parent, and nothing inside a hidden element shows.
        if tree.tag(id).is_empty() || cascade.unique[parent as usize].display == Display::None {
            by_node[id as usize] = parent;
            continue;
        }
        let index = cascade.element(id, parent);
        by_node[id as usize] = index;
        if tree.parent(id) == Some(ROOT) {
            cascade.units.rem = cascade.unique[index as usize].size;
        }
        if cascade.unique[index as usize].display != Display::None {
            let [before, after] = [Pseudo::Before, Pseudo::After].map(|pseudo| cascade.pseudo(id, index, pseudo));
            generator.enter(tree, &cascade.unique, id, index, before, after);
        }
    }
    let boxes = generator.finish(tree, &cascade.unique);
    // Images look like the box they are in, but do not have its frame.
    let image_styles: Vec<u32> =
        boxes.iter().map(|b| if b.has_image() { cascade.compute(b.style, &[], &[], &[]) } else { 0 }).collect();
    let Cascade { unique, fonts, .. } = cascade;
    generated::add(doc, &boxes, &image_styles, &mut by_node);
    Styles { by_node, unique, fonts: Arc::new(fonts) }
}

/// A rule and the sheet that has its declarations.
type SheetRule<'a> = (&'a Rule, &'a Stylesheet);

/// Adds the rules and fonts of a sheet that apply in this window.
fn add_rules<'a>(rules: &mut Vec<SheetRule<'a>>, fonts: &mut Vec<FontFace>, sheet: &'a Stylesheet, viewport: Viewport) {
    let mut media: Vec<bool> = Vec::with_capacity(sheet.media.len());
    for block in &sheet.media {
        let parent = block.parent.is_none_or(|p| media[usize::from(p)]);
        media.push(parent && block.query.matches(viewport));
    }
    let applies = |block: Option<u16>| block.is_none_or(|m| media[usize::from(m)]);
    rules.extend(sheet.rules.iter().filter(|r| applies(r.media)).map(|rule| (rule, sheet)));
    fonts.extend(sheet.fonts.iter().filter(|f| applies(f.media)).cloned());
}

fn adds_content((rule, sheet): SheetRule) -> bool {
    rule.selector.pseudo.is_some()
        && sheet.declarations_of(rule).iter().any(|declaration| match declaration {
            Declaration::Known { property, value, .. } => {
                *property == Property::Content && matches!(value, Value::Content(_))
            }
            Declaration::Pending { name, .. } => &**name == "content",
            Declaration::Custom { .. } => false,
        })
}

struct Cascade<'a> {
    doc: &'a Document,
    matcher: Matcher<'a>,
    /// The rules of all sheets in order, starting with the defaults.
    rules: Vec<SheetRule<'a>>,
    default_count: u32,
    index: Index,
    units: Units,
    unique: Vec<Style>,
    fonts: FontSet,
    /// The custom properties that go with each unique style.
    scopes: Vec<Option<Rc<Scope>>>,
    /// Unique styles by parent style, matching rules and `style` attribute.
    /// Elements that agree in these look the same, which spares computing and
    /// storing most styles.
    known: HashMap<(u32, Box<[u32]>, &'a str), u32>,
    /// The element being styled and its ancestors, each with a filter of what
    /// there is from it upwards.
    ancestors: Vec<(NodeId, Filter)>,
    /// Matching rules as (is from the page, specificity, number), which sorts
    /// them by strength. Kept to reuse the memory.
    matched: Vec<(bool, u32, u32)>,
    /// Whether each rule can make a `::before` or `::after` exist.
    adds_content: Vec<bool>,
    /// Rules for `::before` and `::after` that may match.
    pseudo_rules: [Vec<u32>; 2],
}

impl<'a> Cascade<'a> {
    /// Returns the index of the element's style.
    fn element(&mut self, id: NodeId, parent: u32) -> u32 {
        self.match_rules(id);
        let rules: Box<[u32]> = self.matched.iter().map(|(_, _, rule)| *rule).collect();
        let hints = hints::declarations(self.doc, id);
        let inline = self.doc.attr(id, "style").unwrap_or_default();
        if hints.is_empty() {
            return self.known_or_new(parent, rules, inline);
        }
        self.compute(parent, &rules, &hints, &parse_declarations(inline))
    }

    /// The style that follows from nothing but rules.
    fn known_or_new(&mut self, parent: u32, rules: Box<[u32]>, inline: &'a str) -> u32 {
        let key = (parent, rules, inline);
        if let Some(&index) = self.known.get(&key) {
            return index;
        }
        let index = self.compute(parent, &key.1, &[], &parse_declarations(inline));
        self.known.insert(key, index);
        index
    }

    /// The style of a box that style sheets add to the element that was just
    /// styled, if there is one.
    fn pseudo(&mut self, id: NodeId, parent: u32, pseudo: Pseudo) -> Option<u32> {
        let matches = |number: &u32| self.matcher.matches(&self.rules[*number as usize].0.selector, id);
        let candidates = &self.pseudo_rules[pseudo as usize];
        // Many sheets have rules for all of them that do not add any, so look
        // for one that does first.
        if !candidates.iter().any(|n| self.adds_content[*n as usize] && matches(n))
            || !self.ancestors.last().is_some_and(|(_, filter)| generated::can_contain(self.doc, id, filter))
        {
            return None;
        }
        let mut matched: Vec<_> = candidates.iter().filter(|n| matches(n)).map(|n| self.strength(*n)).collect();
        matched.sort_unstable();
        matched.dedup();
        let rules: Box<[u32]> = matched.iter().map(|m| m.2).collect();
        let index = self.known_or_new(parent, rules, "");
        let style = &self.unique[index as usize];
        (style.content.is_some() && style.display != Display::None).then_some(index)
    }

    /// Fills `matched` with the rules for an element, the weakest first, and
    /// `pseudo_rules`.
    fn match_rules(&mut self, id: NodeId) {
        let doc = self.doc;
        self.matched.clear();
        self.pseudo_rules.iter_mut().for_each(Vec::clear);
        let classes = doc.attr(id, "class").unwrap_or_default();
        let named = [Key::Tag(doc.tag(id))]
            .into_iter()
            .chain(doc.attr(id, "id").map(Key::Id))
            .chain(classes.split_ascii_whitespace().map(Key::Class));

        // Elements come in document order, so everything up to the parent is
        // still on the stack.
        while self.ancestors.last().is_some_and(|(n, _)| Some(*n) != doc.parent(id)) {
            self.ancestors.pop();
        }
        let filter = self.ancestors.last().map_or(Filter::default(), |(_, filter)| *filter);
        let mut inner = filter;
        named.clone().for_each(|key| inner.add(key));
        self.ancestors.push((id, inner));

        for key in named.chain(doc.attr_names(id).map(Key::Attr)).chain([Key::Any]) {
            for number in self.index.candidates(key) {
                let (rule, _) = self.rules[number as usize];
                if !filter.may_match(&rule.ancestors) {
                    continue;
                }
                match rule.selector.pseudo {
                    Some(pseudo) => self.pseudo_rules[pseudo as usize].push(number),
                    None if self.matcher.matches(&rule.selector, id) => self.matched.push(self.strength(number)),
                    None => {}
                }
            }
        }
        self.matched.sort_unstable();
        // An element can list the same class twice.
        self.matched.dedup();
    }

    /// Sorts rules by how strong they are.
    fn strength(&self, number: u32) -> (bool, u32, u32) {
        // The defaults are weaker than any other rule.
        (number >= self.default_count, self.rules[number as usize].0.selector.specificity, number)
    }

    fn declarations(&self, number: u32) -> &'a [Declaration] {
        let (rule, sheet) = self.rules[number as usize];
        sheet.declarations_of(rule)
    }

    fn compute(&mut self, parent: u32, rules: &[u32], hints: &[Declaration], inline: &[Declaration]) -> u32 {
        let split = rules.partition_point(|n| *n < self.default_count);
        // From weakest to strongest: the defaults, attributes such as `width`,
        // the page's rules and the `style` attribute. Then again what is
        // marked as important.
        let mut ordered: Vec<&Declaration> = Vec::new();
        let page_rules = |important: bool| {
            let rules = rules[split..].iter().flat_map(|n| self.declarations(*n));
            rules.chain(inline).filter(move |d| d.is_important() == important)
        };
        ordered.extend(rules[..split].iter().flat_map(|n| self.declarations(*n)));
        ordered.extend(hints);
        ordered.extend(page_rules(false));
        ordered.extend(page_rules(true));

        let scope = self.scope(parent, &ordered);
        let parent_style = &self.unique[parent as usize];
        let mut style = parent_style.inherit(self.units.scale);
        // Other properties can be relative to the font size, borders and
        // backgrounds to the text colour, and "start" is a side that depends
        // on the direction, so these three come first.
        for only_first in [true, false] {
            for declaration in &ordered {
                let mut apply = |property, value: &Value| {
                    use Property::{Color, Direction, FontSize};
                    if matches!(property, FontSize | Color | Direction) == only_first {
                        let property = Property::physical(property, style.rtl);
                        style.apply(property, value, parent_style, &self.units);
                    }
                };
                match declaration {
                    Declaration::Known { property, value, .. } => apply(*property, value),
                    Declaration::Pending { name, value, .. } => {
                        let parsed = substitute(value, scope.as_deref()).and_then(|css| parse_value(name, &css));
                        match parsed {
                            Some(values) => values.iter().for_each(|(property, value)| apply(*property, value)),
                            // Too late to fall back to an earlier declaration.
                            None => {
                                let unset = Value::Keyword(Keyword::Unset);
                                longhands(name).into_iter().flatten().for_each(|p| apply(*p, &unset));
                            }
                        }
                    }
                    Declaration::Custom { .. } => {}
                }
            }
        }
        if style.boxless {
            style.remove_box();
        }
        style.was_inline = style.is_inline();
        style.check_box();
        // Floating and positioned elements are always blocks.
        if style.float.is_some() || style.is_out_of_flow() {
            style.display = match style.display {
                Display::Inline | Display::InlineBlock => Display::Block,
                Display::InlineFlex => Display::Flex,
                Display::InlineTable => Display::Table,
                display => display,
            };
        }
        if style.is_out_of_flow() {
            style.float = None;
        }
        style.web_fonts = match &style.families {
            Some(families) => self.fonts.group(families, style.weight, style.italic),
            None => 0,
        };
        self.unique.push(style);
        self.scopes.push(scope);
        self.unique.len() as u32 - 1
    }

    /// The custom properties of an element.
    fn scope(&self, parent: u32, declarations: &[&Declaration]) -> Option<Rc<Scope>> {
        let inherited = self.scopes[parent as usize].clone();
        let custom = |d: &&Declaration| match d {
            Declaration::Custom { name, value, .. } => Some((name.clone(), value.clone())),
            _ => None,
        };
        // Later ones replace earlier ones.
        let values: HashMap<_, _> = declarations.iter().filter_map(custom).collect();
        if values.is_empty() { inherited } else { Some(Rc::new(Scope { parent: inherited, values })) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::html::parse;

    fn sheet(css: &str) -> Sheet {
        Sheet { rules: Arc::new(Stylesheet::parse(css)), media: Vec::new() }
    }

    /// The style of the element with the id "x".
    fn style_of(html: &str, css: &[&str]) -> Style {
        let mut doc = parse(html);
        let sheets: Vec<_> = css.iter().map(|css| sheet(css)).collect();
        let styles = compute(&mut doc, &sheets, Window { width: 1600.0, height: 1200.0, scale: 2.0 });
        let id = doc.descendants(ROOT).find(|n| doc.attr(*n, "id") == Some("x")).unwrap();
        styles.get(id).clone()
    }

    #[test]
    fn shares_equal_styles() {
        let item = |style: &str| format!("<i style='{style}'>a</i>");
        let mut doc = parse(&[item("color:red"), item("color:red"), item("color:blue"), item("")].concat());
        let styles = compute(&mut doc, &[], Window { width: 800.0, height: 600.0, scale: 1.0 });
        let items: Vec<u32> = doc.descendants(ROOT).filter(|n| doc.tag(*n) == "i").collect();
        let indices: Vec<u32> = items.iter().map(|n| styles.by_node[*n as usize]).collect();
        assert_eq!(indices[0], indices[1]);
        assert!(indices[0] != indices[2] && indices[0] != indices[3] && indices[2] != indices[3]);
        assert_eq!(items.iter().map(|n| styles.get(*n).color).collect::<Vec<_>>(), [0xff0000, 0xff0000, 0xff, 0]);
    }

    #[test]
    fn cascade_order() {
        let color = |html, css: &[&str]| style_of(html, css).color;
        let html = "<p id=x class='a a'>";
        assert_eq!(color(html, &["p{color:#1} p{color:#111} p{color:#222}"]), 0x222222);
        assert_eq!(color(html, &["#x{color:#111} .a{color:#222} p{color:#333}"]), 0x111111);
        assert_eq!(color(html, &["p{color:#111}", "", "p{color:#222}"]), 0x222222);
        assert_eq!(color(html, &["p{color:#111!important} #x{color:#222}"]), 0x111111);
        assert_eq!(color("<p id=x style=color:#111>", &["#x{color:#222}"]), 0x111111);
        assert_eq!(color("<p id=x style=color:#111>", &["p{color:#222!important}"]), 0x222222);
        assert_eq!(color("<a href=y id=x>", &["a{color:#111}"]), 0x111111, "author rules beat the defaults");
        assert_eq!(color("<p id=x>", &["@media (max-width:700px){p{color:#111}}", "p{color:#222}"]), 0x222222);
        assert_eq!(color("<p id=x>", &["@media (min-width:700px){@media print{p{color:#111}}}"]), 0);
    }

    #[test]
    fn inheritance_and_units() {
        let style = style_of(
            "<div><p id=x>",
            &[
                "html{font-size:10px} div{font-size:2em;color:red;border:1px solid} p{margin:1em 1rem 10% 1vw;width:calc(50% - 5px)}",
            ],
        );
        assert_eq!((style.size, style.color), (40.0, 0xff0000));
        assert_eq!(style.border(0), 0.0, "borders are not inherited");
        let margins = style.margin.map(|m| m.unwrap());
        assert_eq!(
            (margins[0].pixels, margins[1].pixels, margins[2].fraction, margins[3].pixels),
            (40.0, 20.0, 0.1, 16.0)
        );
        assert_eq!(style.width, Some(Length { pixels: -10.0, fraction: 0.5 }));

        let style =
            style_of("<div><p id=x>", &["div{border:3px solid red;color:blue} p{border:inherit;color:initial}"]);
        assert_eq!((style.border(3), style.border_color(3), style.color), (6.0, 0xff0000, 0));
    }

    #[test]
    fn variables() {
        let css = ":root{--c:#123456;--pad:4px 8px} p{padding:var(--pad);color:red;color:var(--c)} \
            #x{background:var(--none,blue);display:inline;display:var(--none)}";
        let style = style_of("<p id=x>", &[css]);
        assert_eq!((style.color, style.background), (0x123456, 0x0000ff));
        assert_eq!((style.padding[0].pixels, style.padding[1].pixels), (8.0, 16.0));
        assert_eq!(style.display, Display::Inline);
    }

    #[test]
    fn presentational_attributes() {
        let html = "<table cellpadding=5><tr><td id=x width=50% bgcolor=#abc align=right nowrap>";
        let style = style_of(html, &[]);
        assert_eq!((style.background, style.align, style.wrap), (0xaabbcc, Align::Right, false));
        assert_eq!((style.padding[0].pixels, style.width.unwrap().fraction), (10.0, 0.5));
        assert_eq!(style_of(html, &["td{background:red;padding:0}"]).background, 0xff0000);
    }

    #[test]
    fn decorations_reach_children() {
        assert!(style_of("<u><b id=x style=text-decoration:none>", &[]).underline);
        assert!(!style_of("<a href=y id=x>", &["a{text-decoration:none}"]).underline);
        assert!(style_of("<div style=opacity:0><p id=x style=opacity:1>", &[]).is_hidden());
        assert!(!style_of("<div style=visibility:hidden><p id=x style=visibility:visible>", &[]).is_hidden());
    }

    #[test]
    fn equal_elements_share_a_style() {
        let mut doc = parse(&("<ul>".to_string() + &"<li class=a><a href=x>y</a>".repeat(1000)));
        let styles = compute(&mut doc, &[sheet(".a{color:red}")], Window { width: 100.0, height: 100.0, scale: 1.0 });
        assert!(styles.unique.len() < 10, "{}", styles.unique.len());
    }

    #[test]
    fn directions() {
        let sides = |style: &Style| (style.padding[3].pixels, style.padding[1].pixels);
        let html = "<div dir=rtl><p id=x>";
        let css = "p{padding-inline-start:5px;padding-left:1px;border-inline-end:2px solid;margin-inline:3px 4px}";
        let style = style_of(html, &[css]);
        assert!(style.rtl);
        assert_eq!(sides(&style), (2.0, 10.0));
        assert_eq!((style.border(3), style.margin[1].unwrap().pixels), (4.0, 6.0));
        assert_eq!(sides(&style_of("<ul dir=RTL id=x>", &[])), (0.0, 80.0));
        assert_eq!(sides(&style_of("<ul id=x>", &[])), (80.0, 0.0));
        assert!(!style_of("<div dir=rtl><p id=x dir=ltr>", &[]).rtl);
        assert!(
            style_of("<p id=x dir=auto>1 <b>ש", &[]).rtl && !style_of("<div dir=rtl><p id=x dir=auto>a ש", &[]).rtl
        );
        assert!(style_of("<p>a <bdi id=x>ש</bdi>", &[]).rtl);
        assert_eq!(style_of("<bdo id=x dir=rtl>a", &[]).embedding, Embedding::Override);
    }

    #[test]
    fn web_fonts() {
        let face = "@font-face{font-family:'My Font';src:url(a)} @media print{@font-face{font-family:b;src:url(b)}}";
        let group = |css: &str| style_of("<p><b id=x>", &[face, css]).web_fonts;
        // Normal and bold text are different groups.
        assert_eq!((group("p{font-family:Arial,my font}"), group("p{font-family:b,sans-serif}"), group("")), (2, 0, 0));
        assert_eq!(group("p{font-family:My Font} b{font-family:serif}"), 0);
    }
}
