use super::*;
use crate::css::Stylesheet;
use crate::html::parse;
use crate::style::{Sheet, compute};
use crate::url::Url;
use std::sync::Arc;

fn layout(html: &str, css: &str, width: f32) -> (Document, Layout) {
    let mut doc = parse(html);
    let sheet = Sheet { rules: Arc::new(Stylesheet::parse(css)), media: Vec::new() };
    let window = Window { width, height: 500.0, scale: 1.0 };
    let styles = compute(&mut doc, &[sheet], window);
    let mut images = Images::new(Url::parse("http://a/").unwrap());
    let layout = Layout::new(&doc, &styles, &mut Fonts::default(), &mut images, window);
    (doc, layout)
}

/// Describes each item as "text@x,y" in whole pixels, and boxes with their
/// size as "fill@x,y,w,h".
fn styled(html: &str, css: &str, width: f32) -> Vec<String> {
    let (doc, layout) = layout(html, css, width);
    let describe = |item: &Item| {
        let Rect { x, y, w, h } = item.rect;
        let [x, y, w, h] = [x, y, w, h].map(|n| n.round() as i32);
        match item.kind {
            ItemKind::Text { text: Text::Document(span) | Text::Generated(span), .. } => {
                format!("{}@{x},{y}", doc.str(span))
            }
            ItemKind::Text { text: Text::Static(text), .. } => format!("{text}@{x},{y}"),
            ItemKind::Text { text: Text::Number(n), .. } => format!("{n}.@{x},{y}"),
            ItemKind::Control(control) => format!("{control:?}@{x},{y}"),
            ItemKind::Fill(_) => format!("fill@{x},{y},{w},{h}"),
            ItemKind::Border { .. } => format!("border@{x},{y},{w},{h}"),
            ItemKind::Image(_) => format!("image@{x},{y},{w},{h}"),
        }
    };
    layout.painted().map(|(_, item)| describe(item)).collect()
}

fn texts(html: &str, width: f32) -> Vec<String> {
    styled(html, "", width).into_iter().map(|s| s.split('@').next().unwrap().to_string()).collect()
}

/// Boxes without margins and with round numbers.
const PLAIN: &str = "body{margin:0} *{line-height:20px} ";

fn plain(html: &str, css: &str) -> Vec<String> {
    styled(html, &format!("{PLAIN}{css}"), 400.0)
}

#[test]
fn wraps_lines() {
    assert_eq!(texts("aaa bbb  ccc", 85.0), ["aaa bbb", "ccc"]);
    assert_eq!(texts("aaa <a href=x>bbb</a>, c", 80.0), ["aaa", "bbb", ", c"]);
    // "bbb," moves to the next line as one.
    let items = styled("aaa <a href=x>bbb</a>,", "", 75.0);
    assert!(items[1].starts_with("bbb@8,27") && items[2].contains(",27"), "{items:?}");
    assert_eq!(texts("wwwwwwwwww", 60.0), ["www", "www", "www", "w"]);
    // Room for two and a half characters, whichever font they come from.
    let character = Fonts::default().width(Face::REGULAR, 16.0, "日");
    assert_eq!(texts("日本語日本語", 16.0 + 2.5 * character).len(), 3);
    assert_eq!(styled("a b c d", "body{white-space:nowrap}", 30.0).len(), 1);
}

#[test]
fn blocks_and_margins() {
    // Lines are 19 pixels high, and adjoining margins of 16 collapse, also
    // with that of the body.
    let html = "<p>a</p><div><p>b</div>c<br><br>d";
    assert_eq!(styled(html, "", 300.0), ["a@8,16", "b@8,51", "c@8,86", "d@8,124"]);
    assert_eq!(layout(html, "", 300.0).1.height as i32, 151);
    assert_eq!(texts("<pre>a  b\n\n c</pre>", 300.0), ["a  b", " c"]);
    assert_eq!(texts("<p hidden>x<title>y</title>z", 300.0), Vec::<String>::new());
}

#[test]
fn box_model() {
    let html = "<div><p>a</div>b";
    assert_eq!(
        plain(html, "div{margin:10px;padding:5px;border:1px solid;background:red;width:100px} p{margin:3px}"),
        ["fill@10,10,112,38", "border@10,10,112,38", "a@19,19", "b@0,58"]
    );
    // Without a frame, the margin of the child is outside of the parent.
    assert_eq!(plain(html, "div{background:red} p{margin:10px 0}"), ["fill@0,10,400,20", "a@0,10", "b@0,40"]);
    assert_eq!(
        plain("<div>a</div>", "div{box-sizing:border-box;width:50%;padding:10px;margin:0 auto;background:red}")[0],
        "fill@100,0,200,40"
    );
    assert_eq!(
        plain("<div>a</div>b", "div{max-width:100px;margin-left:auto;height:50px;background:red}"),
        ["fill@300,0,100,50", "a@300,0", "b@0,50"]
    );
    assert_eq!(plain("<div>a</div>b", "div{margin-bottom:-5px}")[1], "b@0,15");
}

#[test]
fn lists() {
    let items = styled("<ol start=9><li>a<li>b<ul><li>c</ul><li value=3>d</ol>", "", 300.0);
    let names: Vec<_> = items.iter().map(|i| i.split('@').next().unwrap()).collect();
    assert_eq!(names, ["9.", "a", "10.", "b", "•", "c", "3.", "d"]);
    assert!(items[1].starts_with("a@48,") && items[5].starts_with("c@88,"));
    assert_eq!(styled("<ul><li>a", "ul{list-style:none;padding:0}", 300.0), ["a@8,16"]);
}

#[test]
fn inline_boxes() {
    let css = "span{margin:0 10px;padding:0 5px} b{display:inline-block;width:50px;height:40px;background:red}";
    let items = plain("<span>a</span>b<b>c</b>d", css);
    assert_eq!(items[0], "a@15,0");
    assert!(items[2].starts_with("fill@") && items[2].ends_with(",0,50,40"), "{items:?}");
    // Without text, the bottom of the box is on the baseline.
    let items = plain("<span>a</span>b<b></b>d", css);
    assert_eq!((items[0].as_str(), items[2].ends_with(",0,50,40")), ("a@15,25", true), "{items:?}");
    assert_eq!(plain("<code>a b</code>", "code{background:red;font-size:10px}").len(), 2);
}

#[test]
fn floats() {
    let css = "i{float:left;width:100px;height:30px;background:red} u{float:right;width:50px;height:50px}";
    let items = plain("<i></i><u></u><p>a<br>b<br>c", &format!("{css} p{{margin:0}}"));
    assert_eq!(items[..3], ["a@100,0", "b@100,20", "c@0,40"]);
    assert_eq!(items[3], "fill@0,0,100,30");
    // Floats side by side, wrapping, and cleared.
    let boxes = plain("<i></i><i></i><i></i><i></i><i></i><p>a", &format!("{css} p{{clear:both}}"));
    assert_eq!(boxes[0], "a@0,60");
    assert_eq!(boxes[4..], ["fill@300,0,100,30", "fill@0,30,100,30"]);
    // In the middle of a line, floats go below it.
    assert_eq!(plain("a <i></i>b", css)[2], "fill@0,20,100,30");
    // A box with its own context goes beside a float and contains its own.
    let css = format!("{css} div{{overflow:hidden;background:blue}}");
    assert_eq!(plain("<i></i><div>a<i></i></div>", &css)[..2], ["fill@100,0,300,50", "a@100,0"]);
}

#[test]
fn tables() {
    let items = styled("<table border=1><tr><td rowspan=2>a<td>b<td>c<tr><td colspan=2>d<tr><td>e</table>", "", 500.0);
    let at = |name: &str| {
        let item = items.iter().find(|i| i.starts_with(&format!("{name}@"))).unwrap();
        let (x, y) = item[2..].split_once(',').unwrap();
        (x.parse::<i32>().unwrap(), y.parse::<i32>().unwrap())
    };
    assert_eq!(at("b").1, at("c").1);
    assert_eq!(at("b").0, at("d").0);
    assert_eq!(at("a").0, at("e").0);
    assert!(at("b").0 > at("a").0 && at("c").0 > at("b").0);
    assert!(at("b").1 < at("a").1 && at("a").1 < at("d").1, "centred across two rows");
    assert_eq!(items.iter().filter(|i| i.starts_with("border")).count(), 6);
}

#[test]
fn table_widths() {
    let words = "word ".repeat(50);
    let (_, narrow) = layout(&format!("<table><tr><td>{words}<td>{words}<td>x</table>"), "", 200.0);
    assert!(narrow.items.iter().all(|i| i.rect.x + i.rect.w <= 193.0));
    let css = "table{width:100%;border-collapse:collapse} td{padding:0;background:red}";
    let items = plain("<table><tr><td width=100>a<td>b<td width=25%>c</table>", css);
    assert_eq!([&items[0], &items[2], &items[4]], ["fill@0,0,100,20", "fill@100,0,200,20", "fill@300,0,100,20"]);
    // Cells are at least as wide as their longest word.
    let items = plain("<table><tr><td width=5>word<td>b</table>", css);
    assert!(items[1] == "word@0,0" && !items[2].starts_with("fill@5,"), "{items:?}");
    let items = plain(
        "<table width=50><tr><td><p>a</table>",
        "table{float:left;border-spacing:0} td{padding:0} p{margin:0;width:90px;background:red}",
    );
    assert_eq!(items[0], "fill@0,0,90,20", "{items:?}");
    let items = plain("<table width=50><tr><td>word</table>", "table{background:red;float:right} td{width:90px}");
    assert!(items[0].starts_with("fill@30"), "grows to the left: {items:?}");
    // Boxes can be tables too, and cells do without rows.
    let items = plain("<div><p>a</p><p>b</p></div>", "div{display:table;width:200px} p{display:table-cell}");
    assert_eq!(items, ["a@0,0", "b@98,0"]);
}

#[test]
fn flex_rows() {
    let html = "<div><p>a</p><p>b</p><p>c</p></div>";
    let row = |css: &str| {
        plain(html, &format!("p{{margin:0;background:red;width:50px}} {css}"))
            .into_iter()
            .step_by(2)
            .collect::<Vec<_>>()
    };
    let lefts = |css: &str| {
        let left = |s: String| s[5..].split(',').next().unwrap().parse::<i32>().unwrap();
        row(css).into_iter().map(left).collect::<Vec<_>>()
    };
    assert_eq!(lefts("div{display:flex}"), [0, 50, 100]);
    assert_eq!(lefts("div{display:flex;gap:10px;justify-content:center}"), [115, 175, 235]);
    assert_eq!(lefts("div{display:flex;justify-content:space-between}"), [0, 175, 350]);
    assert_eq!(lefts("div{display:flex} p:last-child{margin-left:auto}"), [0, 50, 350]);
    assert_eq!(lefts("div{display:flex;flex-direction:row-reverse}"), [0, 50, 100]);
    assert_eq!(row("div{display:flex} p{flex:1} p:first-child{flex:2}")[0], "fill@0,0,200,20");
    assert_eq!(row("div{display:flex} p{width:200px;min-width:0} p+p{flex-shrink:0}")[0], "fill@0,0,0,20");
    assert_eq!(row("div{display:flex;flex-wrap:wrap;width:120px;gap:5px}")[2], "fill@0,25,50,20");
    let tall = row("div{display:flex} p:first-child{height:60px} p:last-child{align-self:flex-end}");
    assert_eq!(tall, ["fill@0,0,50,60", "fill@50,0,50,60", "fill@100,40,50,20"]);
}

#[test]
fn flex_columns() {
    let css = "div{display:flex;flex-direction:column;row-gap:10px;align-items:center} p{margin:0;background:red}";
    let items = plain("<div>x<p style=width:100px>a</p><p style=align-self:stretch>b</p></div>", css);
    assert_eq!([&items[1], &items[3]], ["fill@150,30,100,20", "fill@0,60,400,20"]);
}

#[test]
fn flex_rows_have_limits() {
    let css = "main{display:flex;max-height:50px} p{margin:0;background:red;width:20px} b{display:block;height:90px}";
    assert_eq!(plain("<main><p><b></b></p></main>a", css), ["fill@0,0,20,50", "a@0,50"]);
    let auto =
        "main{display:flex;height:60px} p{margin:0;background:red;width:20px} .a{margin:auto 0} .b{margin-top:auto}";
    let items = plain("<main><p class=a>a<p class=b>b<p>c", auto);
    assert_eq!([&items[0], &items[2], &items[4]], ["fill@0,20,20,20", "fill@20,40,20,20", "fill@40,0,20,60"]);
}

/// An image of 40 * 20 pixels.
const IMAGE: &str = "src=\"data:,<svg width='40' height='20'/>\"";

#[test]
fn image_sizes() {
    let one = |attrs: &str, css: &str| plain(&format!("<img {IMAGE} {attrs}>"), css).join(" ");
    assert_eq!(one("", ""), "image@0,0,40,20");
    assert_eq!(one("width=20", ""), "image@0,5,20,10");
    assert_eq!(one("height=10", ""), "image@0,5,20,10");
    assert_eq!(one("width=100 height=100", ""), "image@0,0,100,100");
    assert_eq!(one("width=100 height=100", "img{height:auto}"), "image@0,0,100,50");
    assert_eq!(one("width=1000 height=500", "img{max-width:100%;height:auto}"), "image@0,0,400,200");
    assert_eq!(one("", "img{width:50%;display:block}"), "image@0,0,200,100");
    assert_eq!(one("", "img{max-height:10px}"), "image@0,5,20,10");
    assert_eq!(one("", "img{min-width:80px}"), "image@0,0,80,40");
    assert_eq!(one("", "img{padding:5px;box-sizing:border-box;width:50px}"), "image@5,5,40,20");
    assert_eq!(
        one("", "img{padding:1px;border:1px solid;background:red}"),
        "fill@0,0,44,24 border@0,0,44,24 image@2,2,40,20"
    );
    assert_eq!(one("", "img{position:absolute;right:0;top:5px}"), "image@360,5,40,20");
    assert_eq!(one("", "img{display:block;margin:0 auto}"), "image@180,0,40,20");
    assert_eq!(one("hidden", ""), "");
    assert_eq!(one("", "img{visibility:hidden}"), "");
}

#[test]
fn images_among_text() {
    // On the baseline, and in the middle of lowercase letters.
    let items = plain(&format!("a<img {IMAGE}>b"), "");
    assert_eq!(items[0], "a@0,5");
    assert!(items[1].ends_with(",0,40,20") && items[2].ends_with(",5"), "{items:?}");
    let items = plain(&format!("a<img {IMAGE} style=vertical-align:middle>"), "");
    assert!(items[0] == "a@0,0" && items[1].ends_with(",1,40,20"), "{items:?}");
    let items = plain(&format!("<img {IMAGE} align=left><p>a"), "p{margin:0}");
    assert_eq!(items, ["a@40,0", "image@0,0,40,20"]);
    let items = plain(&format!("<div><img {IMAGE}><p>a</div>"), "div{display:flex} p{margin:0}");
    assert_eq!(items, ["image@0,0,40,20", "a@40,0"]);
    let items = plain(&format!("<table><tr><td><img {IMAGE}><td>a</table>"), "table{border-spacing:0} td{padding:0}");
    assert_eq!(items[0], "image@0,0,40,20");
    assert!(items[1].starts_with("a@4"), "next to it: {items:?}");
}

#[test]
fn images_without_a_size() {
    assert_eq!(plain("<img src=x width=100 height=50 style='width:50px;height:auto'>", ""), ["image@0,0,50,25"]);
    assert_eq!(plain("<img src=x>a", ""), ["image@0,15,0,0", "a@0,0"], "takes no space yet");
    assert_eq!(plain("<img src='data:,x' alt='some text'>", ""), ["some text@0,0"]);
    assert_eq!(plain("<img src='data:,x' alt=''>a", ""), ["a@0,0"]);
}

#[test]
fn inline_svg() {
    assert_eq!(plain("<svg width=16 height=16><title>t</title></svg>", ""), ["image@0,0,16,16"]);
    assert_eq!(plain("<svg viewBox='0 0 4 1'></svg>", "svg{display:block}"), ["image@0,0,400,100"]);
    assert_eq!(plain("<svg viewBox='0 0 4 1'></svg>", "svg{width:2em;height:1em;font-size:10px}"), ["image@0,5,20,10"]);
    assert_eq!(plain("<svg style=display:none></svg>a", ""), ["a@0,0"]);
}

#[test]
fn background_images() {
    let place = |css: &str| {
        let (_, layout) = layout("<p>", &format!("{PLAIN}p{{width:100px;height:50px;{css}}}"), 400.0);
        let item = layout.items.iter().find(|i| matches!(i.kind, ItemKind::Image(_))).unwrap();
        let ItemKind::Image(index) = item.kind else { unreachable!() };
        let Rect { x, y, w, h } = layout.images[index as usize].tile(Rect::new(0.0, 0.0, 100.0, 50.0), (40.0, 40.0));
        [x, y, w, h]
    };
    assert_eq!(place("background:url(x)"), [0.0, 0.0, 40.0, 40.0]);
    assert_eq!(place("background:url(x) right 10px bottom"), [50.0, 10.0, 40.0, 40.0]);
    assert_eq!(place("background:url(x) center/cover"), [0.0, -25.0, 100.0, 100.0]);
    assert_eq!(place("background:url(x) center/contain"), [25.0, 0.0, 50.0, 50.0]);
    assert_eq!(place("background-image:url(x);background-size:50%"), [0.0, 0.0, 50.0, 50.0]);
    assert_eq!(place("background:url(x);background-size:auto 10px"), [0.0, 0.0, 10.0, 10.0]);
    let kinds = |css: &str| plain("<p>a", &format!("p{{margin:0;{css}}}")).join(" ");
    assert_eq!(
        kinds("background:url(x) red;border:1px solid"),
        "fill@0,0,400,22 image@0,0,400,22 border@0,0,400,22 a@1,1"
    );
    assert_eq!(kinds("background:red;mask-image:url(x)"), "image@0,0,400,20 a@0,0");
}

#[test]
fn controls_as_boxes() {
    let css = "div{display:flex} input{border:1px solid red;height:50px} tr{background:red}";
    assert_eq!(plain("<div><input><p>a</div>", css)[0], "Text@0,0");
    let loose = "form{display:table-row}";
    assert_eq!(plain("<div style=display:table><form><input><input type=submit></form></div>", loose).len(), 2);
}

#[test]
fn positioned_boxes() {
    let css = "div{position:relative;margin:50px;height:100px} p{position:absolute;margin:0;background:red}";
    let items = |extra: &str| plain("<div>a<p>b</p>c</div>d", &format!("{css} {extra}"));
    assert_eq!(items("p{top:10px;left:20px;width:30px}")[3..], ["fill@70,60,30,20", "b@70,60"]);
    assert_eq!(items("p{top:0;right:0;width:30px}")[3], "fill@320,50,30,20");
    // Without an offset, a block goes below the line before it.
    assert_eq!(items("p{left:0;right:0}")[3], "fill@50,70,300,20");
    // Relative to the height, which is only known at the end.
    assert_eq!(items("p{bottom:10px;left:0;width:30px}")[3], "fill@50,120,30,20");
    assert_eq!(items("div{height:auto} p{top:50%;left:0;width:30px}")[3], "fill@50,60,30,20");
    assert_eq!(items("p{left:0;top:0;width:30px;transform:translate(-100%,50%)}")[3], "fill@20,60,30,20");
    let moved = plain("<p>a</p>b", "p{position:relative;top:5px;left:7px;margin:0}");
    assert_eq!(moved, ["b@0,20", "a@7,5"], "drawn on top");
}

#[test]
fn hidden_things() {
    assert_eq!(plain("<p>a</p>b", "p{visibility:hidden;background:red;margin:0}"), ["b@0,20"]);
    assert_eq!(plain("<p>a</p>b", "p{opacity:0;margin:0}"), ["b@0,20"]);
    let screen_reader = "p{position:absolute;width:1px;height:1px;overflow:hidden;clip:rect(0 0 0 0)}";
    assert_eq!(plain("<p>a</p>b", screen_reader), ["b@0,0"]);
    let (doc, page) = layout("<p>aaaaaaaaaa", "p{width:20px;white-space:nowrap;overflow:hidden}", 400.0);
    assert_eq!(page.clip(&page.items[0]).unwrap().w, 20.0);
    assert!(page.hit(20.0, 20.0).is_some() && page.hit(40.0, 20.0).is_none_or(|n| doc.text_span(n).is_none()));
}

#[test]
fn page_background() {
    assert_eq!(plain("a", "body{background:red}"), ["a@0,0"], "not drawn twice");
    assert_eq!(plain("<p>a", "p{background:red;mask:linear-gradient(red,blue)}"), ["fill@0,16,400,20", "a@0,16"]);
    assert_eq!(layout("", "", 100.0).1.background, 0xffffff);
    assert_eq!(layout("", "body{background:#123456}", 100.0).1.background, 0x123456);
}

#[test]
fn anchors_and_hits() {
    let (doc, layout) = layout("<p>a<p id=x>b<a name=y href=z>link</a>", "", 300.0);
    let link = layout.hit(30.0, 62.0).unwrap();
    assert!(doc.ancestors(link).any(|n| doc.tag(n) == "a"));
    assert_eq!(layout.hit(200.0, 62.0), None);
}

/// The main thread has only 1 MB of stack on Windows.
#[test]
fn deep_nesting_fits_the_stack() {
    for (html, css) in [
        ("<div>", ""),
        ("<div>", "div{display:flex}"),
        ("<div>", "div{float:left}"),
        ("<div>", "div{position:absolute}"),
        ("<div>", "div{display:inline-block;overflow:hidden}"),
        ("<table><td>", ""),
        ("<b>", ""),
        ("<ul><li>", ""),
    ] {
        let html = html.repeat(1000) + "x";
        let run = move || layout(&html, css, 500.0).1.height;
        let height = std::thread::Builder::new().stack_size(1 << 20).spawn(run).unwrap().join();
        assert!(height.unwrap() >= 0.0);
    }
}

#[test]
fn text_from_right_to_left() {
    // Everything starts on the right, and lines keep the order of the text.
    let items = plain("<p dir=rtl>אב <b>ג</b>", "p{margin:0}");
    let x = |item: &String| item.split(['@', ',']).nth(1).unwrap().parse::<i32>().unwrap();
    assert!(items[0].starts_with("אב@") && items[1].starts_with("ג@"), "{items:?}");
    assert!(x(&items[0]) > 370 && x(&items[1]) < x(&items[0]), "{items:?}");
    // In a line from left to right, only the Hebrew words change places, and
    // each part is one item.
    let items = plain("<p>ab אב גד cd", "p{margin:0}");
    let names: Vec<_> = items.iter().map(|i| i.split('@').next().unwrap().trim()).collect();
    assert_eq!(names, ["ab", "אב גד", "cd"]);
    assert!(x(&items[0]) == 0 && x(&items[0]) < x(&items[1]) && x(&items[1]) < x(&items[2]));
    // Numbers after it are on its left, unless they are isolated.
    let order = |html: &str| {
        let items = plain(html, "p{margin:0}");
        let mut items: Vec<_> = items.iter().map(|i| (x(i), i.split('@').next().unwrap().trim().to_string())).collect();
        items.sort();
        items.into_iter().map(|i| i.1).collect::<Vec<_>>().join("|")
    };
    assert_eq!(order("<p><span>א</span> <i>1</i> x"), "1|א|x");
    assert_eq!(order("<p><bdi>א</bdi> <i>1</i> x"), "א|1|x");
    assert_eq!(order("<p>a <bdo dir=rtl><b>b</b><i>c</i></bdo> d"), "a|c|b|d");
}

#[test]
fn boxes_from_right_to_left() {
    let css =
        "body{direction:rtl} div,li,td{background:red;height:10px} ul{margin:0;padding:0 30px 0 0;list-style:none}";
    let fills = |html: &str, more: &str| {
        let items = plain(html, &format!("{css}{more}"));
        items.into_iter().filter(|i| i.starts_with("fill")).collect::<Vec<_>>()
    };
    assert_eq!(fills("<div style=width:100px>", ""), ["fill@300,0,100,10"]);
    assert_eq!(fills("<div style='width:100px;margin-right:auto'>", ""), ["fill@0,0,100,10"]);
    assert_eq!(
        fills("<main><div class=a></div><div class=b>", "main{display:flex;gap:5px} .a{width:50px} .b{width:20px}"),
        ["fill@350,0,50,10", "fill@325,0,20,10"]
    );
    assert_eq!(fills("<ul><li>", ""), ["fill@0,0,370,10"]);
    let cells = fills(
        "<table><tr><td class=a><td class=b>",
        "table{border-collapse:collapse} td{padding:0} .a{width:50px} .b{width:20px}",
    );
    let left = |cell: &str| cell.split(['@', ',']).nth(1).unwrap().parse::<i32>().unwrap();
    assert!(left(&cells[0]) >= 340 && left(&cells[1]) < left(&cells[0]), "{cells:?}");
    let items = plain("<ol><li>x", "body{direction:rtl} ol{margin:0;padding:0 30px}");
    assert!(left(&items[0]) > 370, "the number is on the right: {items:?}");
}

#[test]
fn inline_list_items_are_separate_words() {
    let html = "<ul><li>aaa</li>\n<li>bbb</li>\n<li>ccc</li></ul>";
    let css = "ul{padding:0;margin:0} li{display:inline}";
    assert_eq!(plain(html, css), ["aaa@0,0", "bbb@35,0", "ccc@70,0"]);
    // They wrap, so a table around them can have the width it asks for.
    let table = format!("<table><tr><td>{html}</table>");
    let items = plain(&table, &format!("{css} table{{width:80px;border:1px solid}}"));
    assert!(items[0].contains(",82,") && items.last().unwrap().starts_with("ccc"), "{items:?}");
    // Between blocks, it makes no difference.
    assert_eq!(plain(html, "ul{list-style:none;margin:0}"), ["aaa@40,0", "bbb@40,20", "ccc@40,40"]);
    assert_eq!(plain(html, "ul{display:flex;margin:0} li{display:block;width:50px}").len(), 3);
}

/// The texts from left to right and top to bottom, put together.
fn joined(html: &str, css: &str) -> String {
    plain(html, css).iter().map(|i| i.split('@').next().unwrap()).collect::<Vec<_>>().join("|")
}

#[test]
fn generated_text() {
    let css = r"li{display:inline} ul{padding:0} li::after{content:'\a0·';font-weight:bold} li:last-child:after{content:none}";
    assert_eq!(joined("<ul><li>a</li>\n<li>b</li>\n<li>c</ul>", css), "a|\u{a0}·|b|\u{a0}·|c");
    assert_eq!(joined("<p title='x  y'>b", "p::before{content:'a' attr(title) attr(no) ' '}"), "ax|y|b");
    assert_eq!(joined("<p>a<q>b<q>c</q></q>", ""), "a|“|b|‘|c|’”".replace("’”", "’|”"));
    assert_eq!(joined("<p>a", "p::before{content:'x';display:none} p::after{color:red}"), "a");
    // They are inside of the element, but selectors do not see them.
    let css = "p:empty::before{content:'x'} b:first-child::after{content:'y'} p b:last-child::before{content:'z'}";
    assert_eq!(joined("<p></p><p><b>a</b></p>", css), "x|z|a|y");
    // Images and form controls have no room for any.
    assert_eq!(
        joined("<p>a<br>b<svg><g></svg>", "*::before{content:'x'} html::before,body::before{content:none}"),
        "x|a|b|image"
    );
}

#[test]
fn generated_boxes() {
    let css = "p{position:relative;margin:0;height:30px} p::after{content:'';background:red;height:10px;";
    let one = |more: &str| plain("<p>a", &format!("{css}{more}}}"));
    assert_eq!(one("display:block"), ["a@0,0", "fill@0,20,400,10"]);
    assert_eq!(one("position:absolute;left:5px;bottom:0;width:7px"), ["a@0,0", "fill@5,20,7,10"]);
    assert_eq!(one("position:absolute;left:5px;bottom:0;width:7px;z-index:-1"), ["fill@5,20,7,10", "a@0,0"]);
    assert_eq!(one("display:block;transform:scaleX(0)"), ["a@0,0"]);
    assert_eq!(one("display:inline"), ["a@0,0"], "nothing to show");
    let items = plain("<div>a</div>", "div{display:flex;justify-content:space-between} div::after{content:'b'}");
    assert!(items[0] == "a@0,0" && items[1].starts_with("b@390"), "{items:?}");
    // Clears floats.
    let html = "<div><p>a</div>b";
    let float = "p{float:left;margin:0;height:50px}";
    assert_eq!(plain(html, float)[0], "b@10,0");
    assert_eq!(plain(html, &format!("{float} div::after{{content:'';display:table;clear:both}}"))[0], "b@0,50");
}

#[test]
fn counters() {
    let css = "ol{counter-reset:i;list-style:none} li{counter-increment:i} li::before{content:counters(i,'.') ' '}";
    let html = "<ol><li>a<ol><li>b<li>c</ol><li>d</ol><ol><li>e</ol>";
    assert_eq!(joined(html, css), "1|a|1.1|b|1.2|c|2|d|1|e");
    let css = "body{counter-reset:a 3} b{counter-increment:a -1 n} b::after{content:counter(a,upper-roman) counter(n) counter(no)}";
    assert_eq!(joined("<b>x</b><i hidden><b></b></i><b>y</b>", css), "x|II10|y|I20");
}

#[test]
fn generated_text_is_not_copied() {
    let css = "li{display:inline} li::after{content:' ·'} p::before{content:'x'}";
    let copy = |css| {
        let (doc, layout) = layout("<ul><li>a</li>\n<li>b</li></ul><p>c", css, 300.0);
        assert!(layout.items.iter().all(|i| !doc.is_generated(i.node)));
        crate::selection::Selection::all(&layout).unwrap().text(&layout, &doc)
    };
    assert_eq!((copy(css), copy("li{display:inline}")), ("a b\nc".into(), "a b\nc".into()));
}

/// Where the element with the id "x" starts.
fn anchor(html: &str, css: &str) -> i32 {
    let (doc, layout) = layout(html, &format!("{PLAIN}{css}"), 400.0);
    let node = doc.descendants(ROOT).find(|n| doc.attr(*n, "id") == Some("x")).unwrap();
    layout.anchor(node).map_or(-1, |y| y.round() as i32)
}

#[test]
fn anchors_are_at_the_top_of_their_boxes() {
    let page = |element: &str, style: &str| {
        anchor(&format!("<div class=s></div>{element}"), &format!(".s{{height:50px}} #x{{{style}}}"))
    };
    // Margins are not part of it, also if they come from a child.
    assert_eq!(page("<p id=x>a", "margin:30px 0"), 80);
    assert_eq!(page("<p id=x>a", "margin:30px 0;padding:5px"), 80);
    assert_eq!(page("<div id=x><p>a", "margin:10px"), 66);
    assert_eq!(page("<p>a <b id=x>b", ""), 66);
    assert_eq!(page("<p><b id=x></b>a", ""), 66);
    assert_eq!(page("<p id=x>a", "margin:30px 0;display:flex"), 80);
    assert_eq!(page("<div style=display:flex><p id=x>a", "margin:30px 0"), 80);
    assert_eq!(page("a<p id=x>a", "margin:30px 0;float:left"), 100);
    assert_eq!(page("<p id=x>a", "margin:30px 0;display:inline-block"), 80);
    assert_eq!(page("<table><tr><td>a<tr id=x><td>b", "") / 10, 7);
    // It moves along with positioned boxes and those around it.
    let inside =
        |style: &str| page("<div style=position:relative;height:200px><p id=x>a", &format!("margin:0;{style}"));
    assert_eq!(inside("position:absolute;top:100px"), 150);
    assert_eq!(inside("position:absolute;bottom:0"), 230);
    assert_eq!(inside("position:absolute;top:100px;margin-top:7px"), 157);
    assert_eq!(inside("position:relative;top:15px"), 65);
    assert_eq!(inside("transform:translateY(-50%)"), 40);
    assert_eq!(page("<div style=position:absolute;top:300px>a<br><i id=x>b", ""), 320);
    assert_eq!(page("<input id=x>", ""), 50);
    assert_eq!(page("<p id=x>a", "display:none"), -1);
}

#[test]
fn missing_table_parts() {
    let css = "main{display:table} .r{display:table-row} .c{display:table-cell} .t{display:table-caption} p{margin:0}";
    let at = |html: &str| plain(html, css);
    // As on Wikipedia: an image and a caption, but no cell.
    assert_eq!(at("<main><p>a</p><p class=t>b</p></main>"), ["b@0,0", "a@0,20"]);
    assert_eq!(at("<main style=caption-side:bottom><p>a</p>\n<p class=t>b</p></main>c"), ["a@0,0", "b@0,20", "c@0,40"]);
    assert_eq!(at("<main><p class=t>b</p></main>"), ["b@0,0"]);
    let image = "<main style=caption-side:bottom><a style=display:block><img width=50 height=30 src=x></a><p class=t>b";
    assert_eq!(at(image)[0], "image@0,0,50,30");
    // Neighbours share a cell, and those outside of a row share that too.
    let y =
        |html: &str| at(html).iter().map(|i| i.split(',').nth(1).unwrap().to_string()).collect::<Vec<_>>().join(" ");
    assert_eq!(y("<main><div class=r>a<b>b</b></div></main>"), "0 0");
    assert_eq!(y("<main>a<p>b</p><div class=r><p class=c>c</p></div><p>d</main>"), "0 20 40 60");
    assert_eq!(y("<main>a<p class=c>b</p>c</main>"), "0 0 0");
    assert_eq!(y("<main><div class=r>a<p class=c>b</p> <p class=c>c</p><p>d</p><p>e</p></div></main>"), "0 0 0 0 20");
    // Wrappers around rows do not get in the way.
    assert_eq!(y("<main><div><div class=r><p class=c>a</p><p class=c>b</p></div></div></main>"), "0 0");
    // The table does not get narrower than the words of the caption.
    assert_eq!(at("<main><p>a</p><p class=t>caption caption</p></main>").len(), 3);
    assert_eq!(plain("<table><form></form><tr><td>a</table>", "td{padding:0}table{border-spacing:0}"), ["a@0,0"]);
}

#[test]
fn inline_borders_and_padding() {
    // Lines do not get higher, so the box sticks out of them.
    let css = "b{font-weight:400;border:2px solid;padding:3px 5px;margin:0 10px;background:red}";
    let items = plain("a<b>b</b>c<br>d", css);
    assert_eq!(items[..4], ["fill@20,-5,24,29", "border@20,-5,24,29", "a@0,0", "b@27,0"], "{items:?}");
    assert_eq!(items[5], "d@0,20");
    assert!(items[4].starts_with("c@54,"), "{items:?}");
    // Where it is broken, it has no border. Its end stays with its last word.
    let wide = format!("{css} p{{margin:0;width:60px}}");
    let items = plain("<p><b>bb cc</b> d", &wide);
    assert_eq!(items[0], "fill@10,-5,27,29");
    let borders = items.iter().filter(|i| i.starts_with("fill") && (i.contains(",2,29") || i.ends_with(",2")));
    assert_eq!(borders.count(), 6, "{items:?}");
    let right = plain("<p>aaa <b>b</b>c", &format!("{wide} p{{width:62px}}"));
    assert!(right.last().unwrap().ends_with(",20") && right[1] == "fill@10,15,24,29", "{right:?}");
    // Background images, empty elements, and spaces at the edges.
    assert_eq!(plain("<i>b</i>", "i{background:url(x);padding:4px 0}")[0], "image@0,-4,10,27");
    assert_eq!(plain("<i></i>a", "i{background:red;padding:5px}"), ["fill@0,-5,10,29", "a@10,0"]);
    assert_eq!(plain("<i></i>", "i{background:red;border-top:1px solid}"), Vec::<String>::new());
    let gaps = plain("a <i></i> b", "i{border-left:9px solid}");
    assert_eq!(gaps[2], "b@24,0", "only one space: {gaps:?}");
    assert_eq!(plain("<i>a </i>b", "i{background:red}")[0], "fill@0,0,15,19");
    // The same boxes inside of each other, from the outside.
    let nested =
        plain("<i>a<u>b</u></i>", "i{background:red;padding:0 5px} u{background:blue;margin:0 2px;padding:1px}");
    assert_eq!(nested[..2], ["fill@0,0,36,19", "fill@17,-1,12,21"]);
    assert_eq!(plain("<i>a</i>", "i{display:contents;border:1px solid;padding:9px}"), ["a@0,0"]);
}

#[test]
fn inline_boxes_around_blocks() {
    // Edges that take up space get lines of their own around the block, which
    // has no background from outside.
    let html = "<i><p>a</p></i>b";
    let css = "p{margin:0} i{background:red;";
    assert_eq!(plain(html, &format!("{css}}}")), ["a@0,0", "b@0,20"]);
    let items = plain(html, &format!("{css}padding:5px}}"));
    assert_eq!(items, ["fill@0,-5,5,29", "a@0,20", "fill@0,35,5,29", "b@5,40"]);
}

#[test]
fn inline_boxes_from_right_to_left() {
    let css = "p{margin:0;direction:rtl} b{font-weight:400;background:red;padding-left:20px;margin-right:5px}";
    // The sides stay, whichever direction the text has.
    for (html, right) in [("<p><b>אב</b>", 395), ("<p><b>ab</b>", 395), ("<p>ג<b>אב</b>", 388), ("<p><b>ג ab</b>", 395)]
    {
        let items = plain(html, css);
        let fill = items.iter().find(|i| i.starts_with("fill")).unwrap();
        let sides: Vec<i32> = fill[5..].split(',').map(|n| n.parse().unwrap()).collect();
        let text = items.iter().find(|i| i.starts_with("אב") || i.starts_with("ab")).unwrap();
        let x: i32 = text.split(['@', ',']).nth(1).unwrap().parse().unwrap();
        assert!((sides[0] + sides[2] - right).abs() <= 1 && x - sides[0] == 20, "{items:?}");
    }
}

#[test]
fn default_border_width() {
    assert_eq!(plain("<p>a", "p{margin:0;border-style:solid}"), ["border@0,0,400,26", "a@3,3"]);
    assert_eq!(plain("<p>a", "p{margin:0;border-left:dotted}"), ["fill@0,0,3,20", "a@3,0"]);
    assert_eq!(plain("<p>a", "p{margin:0;border:solid;border-width:initial}")[1], "a@3,3");
    assert_eq!(plain("<p>a", "p{margin:0;border-color:red}"), ["a@0,0"]);
}

#[test]
fn percentages_of_heights() {
    let css = "main{display:block;height:200px} p{margin:0;background:red;";
    let one = |html: &str, more: &str| plain(html, &format!("{css}{more}}}"))[0].clone();
    let html = "<main><p>a</main>";
    assert_eq!(one(html, "height:50%"), "fill@0,0,400,100");
    assert_eq!(one(html, "min-height:100%"), "fill@0,0,400,200");
    assert_eq!(one(html, "height:300px;max-height:25%"), "fill@0,0,400,50");
    assert_eq!(one(html, "height:calc(100% - 20px);padding:5px"), "fill@0,0,400,190");
    assert_eq!(one(html, "height:50%;padding:5px;box-sizing:border-box"), "fill@0,0,400,100");
    for display in ["float:left", "display:inline-block", "display:flex", "position:absolute} main{position:relative"] {
        assert!(one(html, &format!("height:50%;{display}")).ends_with(",100"), "{display}");
    }
    // Without a height around it, they mean nothing.
    assert_eq!(one("<div><p>a</div>", "height:50%"), "fill@0,0,400,20");
    assert_eq!(one("<main><div><p>a</div></main>", "min-height:50%"), "fill@0,0,400,20");
    // The window has one, which is 500 pixels high here.
    assert_eq!(one("<p>a", "height:50%} html,body{height:100%"), "fill@0,0,400,250");
    assert_eq!(layout("a", "html{height:100%}", 400.0).1.height, 500.0);
    let image = format!("<main><img {IMAGE}></main>");
    assert_eq!(plain(&image, "main{height:100px} img{display:block;height:50%}"), ["image@0,0,100,50"]);
    // The margin of the child still collapses with that of its parent.
    assert_eq!(plain(html, "main{height:100px;background:red} p{margin:10px 0}"), ["fill@0,10,400,100", "a@0,10"]);
}

#[test]
fn boxes_that_would_scroll_show_everything() {
    let html = "<main><p>a<br>b<br>c</main>";
    let clipped = |css: &str| {
        let (_, layout) = layout(html, &format!("{PLAIN} p{{margin:0}} {css}"), 400.0);
        // Items that are cut off completely are dropped.
        let is_whole = |i: &&Item| layout.clip(i).is_none_or(|c| c.y + c.h >= i.rect.y + i.rect.h);
        3 - layout.items.iter().filter(is_whole).count()
    };
    // The overflow of the page is that of the window.
    assert_eq!(clipped("html,body{height:5%;overflow:hidden}"), 0);
    assert_eq!(clipped("html,body{height:100%} main{display:block;height:5%;overflow:auto}"), 0);
    let column = "body{display:flex;flex-direction:column;height:30px}";
    assert_eq!(clipped(&format!("{column} main{{flex:1;overflow:auto}}")), 0);
    assert_eq!(clipped("html,body{height:5%} body{display:flex} main{overflow:auto}"), 0);
    // This is meant to be cut off.
    assert_eq!(clipped("html,body{height:100%} main{display:block;height:5%;overflow:hidden}"), 2);
}

#[test]
fn flex_columns_share_their_height() {
    let css = "main{display:flex;flex-direction:column;height:200px} p{margin:0;background:red} ";
    let fills = |html: &str, more: &str| {
        let items = plain(html, &format!("{css}{more}"));
        items.into_iter().filter(|i| i.starts_with("fill")).collect::<Vec<_>>()
    };
    let two = "<main><p>a</p><p id=x>b</p></main>";
    assert_eq!(fills(two, "#x{flex:1}"), ["fill@0,0,400,20", "fill@0,20,400,180"]);
    assert_eq!(fills(two, "p{flex:1} main{gap:10px}"), ["fill@0,0,400,95", "fill@0,105,400,95"]);
    assert_eq!(fills(two, "#x{flex:1;max-height:50px}"), ["fill@0,0,400,20", "fill@0,20,400,50"]);
    assert_eq!(fills(two, "p{height:150px}"), ["fill@0,0,400,100", "fill@0,100,400,100"]);
    assert_eq!(fills(two, "#x{margin-top:auto}"), ["fill@0,0,400,20", "fill@0,180,400,20"]);
    assert_eq!(fills(two, "main{height:auto;min-height:100px} #x{flex:1}")[1], "fill@0,20,400,80");
    let tops = |justify: &str| {
        let boxes = fills(two, &format!("main{{justify-content:{justify}}}"));
        boxes.iter().map(|f| f.split(',').nth(1).unwrap().parse::<i32>().unwrap()).collect::<Vec<_>>()
    };
    assert_eq!(tops("center"), [80, 100]);
    assert_eq!(tops("flex-end"), [160, 180]);
    assert_eq!(tops("space-between"), [0, 180]);
    assert_eq!(tops("space-around"), [40, 140]);
    assert_eq!(tops("center;height:10px"), [0, 20], "nothing goes above the top");
    // Reversed columns start at the bottom.
    assert_eq!(tops("flex-start;flex-direction:column-reverse"), [160, 180]);
    assert_eq!(tops("start;flex-direction:column-reverse"), [0, 20]);
    // What is inside gets to know the height: another column, and a percentage.
    let inner = "<main><div><p>a</div></main>";
    assert_eq!(fills(inner, "div{flex:1;display:flex;align-items:center}"), ["fill@0,90,10,20"]);
    assert_eq!(fills(inner, "div{flex:1} p{height:50%}"), ["fill@0,0,400,100"]);
    // The same in a row whose height comes from one of its items.
    let row = "main{flex-direction:row;height:auto} div{display:flex;flex-direction:column;justify-content:flex-end}";
    let items = fills("<main><div><p>a</p></div><p id=x>b</p></main>", &format!("{row} #x{{height:100px}}"));
    assert_eq!(items[0], "fill@0,80,10,20");
    // Positioned elements at its bottom move along.
    let bottom = "div{flex:1;position:relative} p{position:absolute;bottom:0;width:50px}";
    assert_eq!(fills("<main><div>c<p>a</div></main>", bottom), ["fill@0,180,50,20"]);
}

/// Each level asks for the heights of those inside twice.
#[test]
fn nested_flex_boxes_take_little_time() {
    let start = std::time::Instant::now();
    for css in [
        "div{display:flex;flex-direction:column;flex:1;min-height:1px} body{display:flex;height:900px}",
        "div{display:flex;height:50%} b{height:900px}",
        "div{display:flex;flex-wrap:wrap;min-height:50%} b{height:10px}",
        "div{display:flex} div>div{flex-direction:column} div>div>div{flex-direction:row} b{height:10px}",
    ] {
        layout(&"<div><b>x</b>".repeat(95), css, 500.0);
    }
    assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
}

#[test]
fn positioned_elements_are_on_top() {
    let css = "p{margin:0;height:20px} .r{position:relative} .b{margin-top:-10px}";
    let order = |html: &str| joined(html, css);
    assert_eq!(order("<p class=r>a<p class=b>b"), "b|a");
    assert_eq!(order("<p>a<p class='r b'>b<p class=b>c"), "a|c|b");
    assert_eq!(order("<p>a <b class=r>b</b> c<p>d"), "a|c|d|b");
    // In their own order, unless they have a z-index.
    assert_eq!(order("<p class=r>a<p class='r b'>b"), "a|b");
    assert_eq!(order("<p class=r style=z-index:1>a<p class='r b'>b"), "b|a");
    assert_eq!(order("<p class=r style=z-index:0.5>a<p class='r b'>b"), "a|b", "not valid");
    assert_eq!(order("<p style=z-index:1>a<p>b"), "a|b", "not positioned");
    assert_eq!(order("<p class=r style=z-index:-1>a<p>b"), "a|b");
    // It only counts inside of the closest one that has one.
    let inner = "<p class=r style=z-index:INDEX><b class=r style=z-index:9>a</b><p class='r b'>b";
    assert_eq!(
        (order(&inner.replace("INDEX", "0")), order(&inner.replace("INDEX", "auto"))),
        ("a|b".into(), "b|a".into())
    );
    // Below the contents of what it is in, but above the background.
    let below =
        plain("<p>a<i>b", "p{margin:0;position:relative;z-index:0;background:red} i{position:absolute;z-index:-1}");
    assert!(below[0].starts_with("fill") && below[1].starts_with("b@") && below[2].starts_with("a@"), "{below:?}");
    // Selected text keeps the order of the page, and clicks reach what is on top.
    let (doc, layout) = layout("<p>a <b class=r>b</b> c<p>d", css, 300.0);
    assert_eq!(crate::selection::Selection::all(&layout).unwrap().text(&layout, &doc), "a b c\nd");
    let hit = layout.hit(28.0, 18.0).unwrap();
    assert!(doc.ancestors(hit).any(|n| doc.tag(n) == "b"), "{}", doc.tag(hit));
    // Offsets also work inside of lines, and for other kinds of boxes.
    let moved = "b{position:relative;left:5px;top:3px;font-weight:400}";
    assert_eq!(plain("a<b>b</b>", moved), ["a@0,0", "b@15,3"]);
    assert_eq!(plain("a<b>b</b>", &format!("{moved} b{{display:inline-block}}")), ["a@0,0", "b@15,3"]);
    assert_eq!(plain("<b>b</b>", &format!("{moved} b{{float:left}}")), ["b@5,3"]);
}

#[test]
fn positioned_elements_without_offsets_stay_in_place() {
    let css = "i{position:absolute} p{margin:0;width:200px}";
    let at = |html: &str| plain(html, css).pop().unwrap();
    assert_eq!(at("<p>aaaa <i>x</i>b"), "x@44,0");
    assert_eq!(at("<p>a<br>aaaa<i>x</i>"), "x@39,20");
    assert_eq!(at("<p><i>x</i>aaaa"), "x@0,0");
    assert_eq!(at("<p style=text-align:center><i>x</i>"), "x@100,0");
    assert_eq!(at("<p style=width:60px>aaaa <i>x</i>bbbbb"), "x@44,0");
    assert_eq!(at("<p>a <i style=top:50px>x</i>b"), "x@15,50");
    assert_eq!(at("<p>a <i style=left:50px>x</i>b"), "x@50,0");
    assert_eq!(at("<p>a <b style=display:inline-block>b <i>x</i></b>"), "x@32,0");
    // Blocks go below the line that they would have ended.
    assert_eq!(at("<p>aaaa <i style=display:block;margin:5px>x</i>b"), "x@5,25");
    assert_eq!(at("<p>a<p><i style=display:block>x</i>b"), "x@0,20");
    let right = plain("<p dir=rtl>אב<i>x</i>", css);
    let x = |item: &String| item.split(['@', ',']).nth(1).unwrap().parse::<i32>().unwrap();
    assert!((x(&right[0]) - x(&right[1]) - 9).abs() <= 1, "{right:?}");
}

#[test]
fn line_heights_follow_the_font() {
    // 0.928 + 0.236 em, each in whole pixels.
    for (size, height) in [(16, 19), (13, 15), (32, 38), (100, 117)] {
        let css = format!("body{{margin:0}} div{{font-size:{size}px}}");
        assert_eq!(layout("<div>a</div>", &css, 400.0).1.height, height as f32, "{size}");
    }
    let (_, page) = layout("<p>a", "body,p{margin:0} p{line-height:30px}", 400.0);
    assert_eq!((page.height, page.items[0].rect.y, page.items[0].rect.h), (30.0, 5.0, 19.0));
}

#[test]
fn justified_text() {
    let (doc, page) = layout("<p>aa bb cc&nbsp;dd ee<br>ff gg<p>hh", "p{width:100px;text-align:justify}", 400.0);
    let mut fonts = Fonts::default();
    let lines: Vec<_> = page.items.iter().map(|i| (i.rect.w, i.run(&doc, &mut fonts).unwrap())).collect();
    let texts: Vec<_> = lines.iter().map(|(_, run)| run.text).collect();
    assert_eq!(texts, ["aa bb cc\u{a0}dd", "ee", "ff gg", "hh"]);
    for (i, (width, run)) in lines.into_iter().enumerate() {
        // Full lines fill the width, the others do not.
        assert_eq!(((width - 100.0).abs() < 0.01, run.spacing > 0.0), (i == 0, i == 0), "{i}");
        assert!((fonts.run_width(run) - width).abs() < 0.01);
        let end = run.text.len();
        assert!((fonts.x_of(run, end) - width).abs() < 0.01 && fonts.offset_at(run, width) == end);
    }
    let css = "p{margin:0;width:100px;text-align:justify} b{font-weight:400}";
    let parts = plain("<p>aa <b>bb</b> cc dd ee", css);
    assert_eq!(parts, ["aa@0,0", "bb@27,0", "cc dd@55,0", "ee@0,20"]);
    assert_eq!(plain("<p>aaaaaaaaa bb", css), ["aaaaaaaaa@0,0", "bb@0,20"]);
}

#[test]
fn boxes_are_exactly_as_wide_as_their_contents() {
    let mut fonts = Fonts::default();
    for text in ["a", "some words, and more", "iiii W.", "日本 b"] {
        let width = fonts.width(Face::REGULAR, 16.0, text);
        for css in ["float:left", "display:inline-block", "position:absolute", "display:table;border-spacing:0"] {
            let (_, page) = layout(&format!("<p>{text}"), &format!("p{{background:red;{css}}}"), 900.0);
            let fill = page.items.iter().find(|i| matches!(i.kind, ItemKind::Fill(_))).unwrap();
            assert!((fill.rect.w - width).abs() < 0.01, "{text} {css}: {} {width}", fill.rect.w);
            // It still fits on one line.
            assert!(fill.rect.h < 40.0, "{text} {css}");
        }
    }
    // The ends of inline elements belong to the last word.
    let items = plain("<table width=1><tr><td><b>a wwww</b></table>", "b{padding:0 20px}");
    assert_eq!(items.len(), 2, "{items:?}");
}
