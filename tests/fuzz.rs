//! Random HTML and CSS, broken in every way, must never crash the engine or
//! give it more than a moment's work.

use std::sync::Arc;
use std::time::{Duration, Instant};
use thistle::css::Stylesheet;
use thistle::font::Fonts;
use thistle::html::parse;
use thistle::layout::Layout;
use thistle::selection::Selection;
use thistle::style::{Sheet, Window};

/// A small generator (xorshift), so that failures can be repeated.
struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }

    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.below(from.len())]
    }
}

const TAGS: &[&str] = &[
    "div", "p", "b", "a", "span", "ul", "li", "table", "tr", "td", "tbody", "caption", "form", "input", "button", "br",
    "img", "h1", "i", "select", "option", "textarea", "pre", "center", "svg", "style", "title", "template", "col",
];
const ATTRS: &[&str] = &[
    "class=a",
    "class='b c'",
    "id=x",
    "href=y",
    "colspan=3",
    "rowspan=0",
    "rowspan=9",
    "width=50%",
    "width=20",
    "hidden",
    "align=right",
    "type=hidden",
    "type=checkbox",
    "alt='some words'",
    "style='float:left;width:30px'",
    "border=1",
    "'",
    "=",
    "style=\"position:absolute;top:50%\"",
    "start=-5",
    "value=2147483647",
    "size=99999999",
    "cols=-1",
];
const PROPERTIES: &[&str] = &[
    "display",
    "position",
    "float",
    "clear",
    "width",
    "height",
    "min-width",
    "max-width",
    "max-height",
    "margin",
    "padding",
    "border",
    "top",
    "left",
    "right",
    "bottom",
    "font-size",
    "line-height",
    "white-space",
    "overflow",
    "flex",
    "flex-direction",
    "flex-wrap",
    "gap",
    "justify-content",
    "align-items",
    "vertical-align",
    "text-align",
    "opacity",
    "box-sizing",
    "border-spacing",
    "border-collapse",
    "font",
    "background",
    "--v",
    "color",
    "list-style",
    "visibility",
    "transform",
];
const VALUES: &[&str] = &[
    "none",
    "block",
    "inline",
    "inline-block",
    "flex",
    "inline-flex",
    "table",
    "table-row",
    "table-cell",
    "list-item",
    "absolute",
    "relative",
    "left",
    "right",
    "both",
    "0",
    "10px",
    "-20px",
    "1e30px",
    "-1e30px",
    "50%",
    "300%",
    "-50%",
    "auto",
    "2em",
    "calc(100% - 10px)",
    "calc(",
    "column",
    "row-reverse",
    "wrap",
    "nowrap",
    "pre",
    "hidden",
    "center",
    "stretch",
    "space-between",
    "1",
    "0.5",
    "1 1 0",
    "var(--v)",
    "var(--w, 5px)",
    "red",
    "1px solid red",
    "'",
    "\"",
    "{",
    "}",
    "/*",
    "url(",
    "!important",
    "border-box",
    "collapse",
    "0 auto",
    "decimal",
    "super",
    "bottom",
];

fn random_html(random: &mut Random) -> String {
    let mut html = String::new();
    for _ in 0..random.below(60) {
        match random.below(10) {
            0..=4 => {
                html += &format!("<{}", random.pick(TAGS));
                for _ in 0..random.below(3) {
                    html += &format!(" {}", random.pick(ATTRS));
                }
                html += random.pick(&[">", ">", ">", ">", "/>", " ", ""]);
            }
            5..=6 => html += &format!("</{}>", random.pick(TAGS)),
            _ => {
                html +=
                    random.pick(&["word ", "two words", "日本", "\n", " ", "&amp;", "&", "<", "looooooooooong", "é"])
            }
        }
    }
    html
}

fn random_css(random: &mut Random) -> String {
    let mut css = String::new();
    for _ in 0..random.below(12) {
        css += random.pick(&[
            "",
            "",
            "",
            "@media (min-width: 100px) {",
            "@import 'x';",
            "}",
            "<!--",
            "@supports (width: 1px) {",
        ]);
        css += random.pick(TAGS);
        css += random.pick(&[
            "",
            ".a",
            "#x",
            ":first-child",
            " .b",
            " > *",
            "+ p",
            ":not(.a)",
            ":nth-child(2n)",
            ",",
            "::before",
        ]);
        css += "{";
        for _ in 0..random.below(6) {
            css += &format!("{}:{}", random.pick(PROPERTIES), random.pick(VALUES));
            css += random.pick(&[";", ";", ";", ";", "", " "]);
        }
        css += random.pick(&["}", "}", "}", "}", ""]);
    }
    css
}

#[test]
fn random_pages() {
    let mut fonts = Fonts::default();
    for seed in 1..=4000 {
        let mut random = Random(0x9e37_79b9_7f4a_7c15u64.wrapping_mul(seed));
        let (html, css) = (random_html(&mut random), random_css(&mut random));
        let width = [1.0, 50.0, 400.0, 2000.0][random.below(4)];
        let start = Instant::now();
        let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let doc = parse(&html);
            let sheets = [Sheet { rules: Arc::new(Stylesheet::parse(&css)), media: Vec::new() }];
            let window = Window { width, height: 300.0, scale: 1.5 };
            let layout = Layout::new(&doc, &sheets, &mut fonts, window);
            assert!(layout.height.is_finite());
            assert!(layout.items.iter().all(|i| i.rect.x.is_finite() && i.rect.y.is_finite() && i.rect.w.is_finite()));
            if let Some(selection) = Selection::all(&layout) {
                selection.text(&layout, &doc);
            }
        }));
        assert!(run.is_ok(), "seed {seed}\n{html}\n{css}");
        assert!(start.elapsed() < Duration::from_secs(2), "slow: seed {seed}\n{html}\n{css}");
    }
}
