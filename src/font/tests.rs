use super::*;

fn run(text: &str, rtl: bool) -> Run<'_> {
    Run { text, face: Face::REGULAR, size: 10.0, rtl, context: Context::default(), spacing: 0.0 }
}

/// The glyphs of some text from left to right.
fn glyphs(fonts: &mut Fonts, run: Run) -> Vec<u16> {
    let mut places = Vec::new();
    fonts.place(run, &mut places);
    places.iter().map(|p| p.glyph).collect()
}

#[test]
fn metrics_and_glyphs() {
    let mut fonts = Fonts::default();
    let m = fonts.width(Face::REGULAR, 10.0, "m");
    assert!((m - 9.74).abs() < 0.01, "{m}");
    let mono = Face::new(Base::Mono, 0);
    assert_eq!(fonts.width(mono, 10.0, "il"), fonts.width(mono, 10.0, "MW"));
    assert_eq!(fonts.width(Face::REGULAR, 10.0, "\u{200b}\u{ad}"), 0.0);
    let mut places = Vec::new();
    fonts.place(run("H g", false), &mut places);
    assert_eq!(places.len(), 2);
    let glyph = fonts.image(places[0], 20.0).unwrap();
    assert!(glyph.top < -13 && glyph.coverage.contains(&255));
    assert_eq!(glyph.top + (glyph.coverage.len() / glyph.width) as i32, 0, "stands on the baseline");
    // Must not fail whatever fonts are installed.
    assert!(fonts.width(Face::REGULAR, 10.0, "語\u{10ffff}") > 0.0);
}

#[test]
fn arabic_letters_are_joined() {
    let mut fonts = Fonts::default();
    let beh = |fonts: &mut Fonts, context: Context| glyphs(fonts, Run { context, ..run("ب", true) })[0];
    let (letter, reh) = (Some('ب'), Some('ر'));
    let alone = beh(&mut fonts, Context::default());
    let first = beh(&mut fonts, Context { before: None, after: letter });
    let middle = beh(&mut fonts, Context { before: letter, after: letter });
    let last = beh(&mut fonts, Context { before: letter, after: None });
    let forms = [alone, first, middle, last];
    assert!((0..4).all(|i| (0..i).all(|j| forms[i] != forms[j])), "{forms:?}");
    // From left to right, so the last letter comes first.
    assert_eq!(glyphs(&mut fonts, run("ببب", true)), [last, middle, first]);
    // Reh is joined to what is before it, but not to what follows.
    assert_eq!(beh(&mut fonts, Context { before: reh, after: None }), alone);
    // The words are in reverse order too, and not joined.
    assert_eq!(glyphs(&mut fonts, run("بب ب", true)), [alone, last, first]);
    // Lam and alef share a glyph.
    assert_eq!(glyphs(&mut fonts, run("لا", true)).len(), 1);
}

#[test]
fn positions_in_text() {
    let mut fonts = Fonts::default();
    let arabic = run("سلام لك", true);
    let width = fonts.run_width(arabic);
    assert!((fonts.x_of(arabic, 0) - width).abs() < 0.01 && fonts.x_of(arabic, arabic.text.len()).abs() < 0.01);
    for (at, _) in arabic.text.char_indices() {
        let x = fonts.x_of(arabic, at);
        assert_eq!(fonts.offset_at(arabic, x), at, "{at} at {x}");
    }
    let (left, w) = fonts.extent(arabic, 0..8);
    assert!(left > 0.0 && (left + w - width).abs() < 0.01, "the first word is on the right");
    let latin = run("mim", false);
    assert_eq!((fonts.offset_at(latin, -5.0), fonts.offset_at(latin, 11.0), fonts.offset_at(latin, 99.0)), (0, 1, 3));
    // Marks are on top of letters and take no space.
    let marks = fonts.run_width(run("e\u{301}", false));
    assert!((marks - fonts.run_width(run("e", false))).abs() < 0.01);
    // The width does not depend on how text is put together.
    let mixed = fonts.width(Face::REGULAR, 10.0, "abc سلام 12");
    let parts = ["abc ", "سلام ", "12"].map(|t| fonts.width(Face::REGULAR, 10.0, t)).iter().sum::<f32>();
    assert!((mixed - parts).abs() < 0.01);
}

#[test]
fn font_files() {
    let files: [&[u8]; 4] = [
        include_bytes!("../../tests/fonts/wide.ttf"),
        include_bytes!("../../tests/fonts/wide.woff"),
        include_bytes!("../../tests/fonts/wide.woff2"),
        include_bytes!("../../tests/fonts/variable.woff2"),
    ];
    let mut fonts = Fonts::default();
    for file in files {
        assert!(decode(file.to_vec()).unwrap().charmap().map_unicode('a').is_some());
        // Whatever is broken in a file, nothing may crash.
        let mut seed = 0x2545_f491u32;
        let mut random = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as usize % n
        };
        for _ in 0..300 {
            let start = std::time::Instant::now();
            let mut file = file.to_vec();
            for _ in 0..=random(6) {
                let at = random(file.len());
                file[at] = random(256) as u8;
            }
            let Some(font) = decode(file) else { continue };
            let face = crate::css::FontFace::parse("font-family:x;src:url(x)").unwrap();
            let mut set = FontSet::new(vec![face]);
            let families = Arc::new(crate::css::Families { names: vec!["x".into()], is_mono: false });
            let face = Face::new(Base::Regular, set.group(&families, 700, true));
            fonts.leave_page();
            fonts.use_set(&Arc::new(set));
            fonts.width(face, 10.0, "ab");
            assert_eq!(fonts.take_wanted().len(), 1);
            fonts.loaded("x", Some(font));
            let mut places = Vec::new();
            fonts.place(Run { face, ..run("abc fi", false) }, &mut places);
            places.into_iter().for_each(|place| _ = fonts.image(place, 20.0));
            assert!(start.elapsed().as_secs() < 2);
        }
    }
    assert!(decode(Vec::new()).is_none() && decode(b"wOF2".to_vec()).is_none());
}
