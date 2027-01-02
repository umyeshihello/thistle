<p align="center">
  <img src="assets/logo.png" width="180" alt="Thistle logo: a thistle in dithered beige dots with a thick black border">
</p>

# Thistle

A small web browser with its own engine, written from scratch in Rust. No
WebView, Chromium or WebKit. It runs on Linux and Windows.

It loads Wikipedia, and you can follow links, search and go back and forward.
It understands basic CSS, including external style sheets, and shows SVG, PNG,
JPEG, GIF, WebP and AVIF images, animated or not. There is no JavaScript yet.

Download it from the [releases](https://github.com/umyeshihello/thistle/releases),
or build it yourself:

```sh
cargo run --release -- wikipedia.com
```

On Linux you need X11 or Wayland. Building on either system needs a C compiler,
for the TLS and WebP libraries, and [NASM](https://nasm.us) for the AVIF decoder
(`apt install nasm` or `winget install nasm`). Without NASM, build with
`--no-default-features`, which makes AVIF images several times slower.

## Controls

- **Ctrl+L**: address bar. Anything that isn't an address is searched on Wikipedia.
- **Mouse**: drag to select text, double-click for a word, triple-click for a paragraph
- **Middle mouse button** (Windows only): click and move the mouse to scroll, and
  click again to stop, or hold the button while scrolling
- **Ctrl+C / Ctrl+X / Ctrl+V / Ctrl+A**: copy, cut, paste, select all
- **Alt+Left / Alt+Right**: back and forward
- **F5** or **Ctrl+R**: reload
- **Esc**: stop loading
- **↑ / ↓ or a letter**: change a focused select box

## How it works

| Module | Job |
|---|---|
| `url` | URL parsing and resolution (RFC 3986, WHATWG URL) |
| `net` | HTTP/1.1 (RFC 9112), HTTP/2 (RFC 9113), HPACK (RFC 7541), gzip (RFC 1952), redirects, connection reuse, many requests at once |
| `loader`, `pool` | Loading pages, style sheets and images in the background, and the cache (RFC 9111) |
| `image` | Decoding image files, straight to the size they are shown at |
| `images` | The images of a page: `srcset`, `<picture>`, inline SVG, and what is loaded and in memory |
| `html` | Tokenizer and tree builder, with the error recovery of the HTML standard |
| `dom` | The document tree |
| `css` | CSS parsing: syntax, selectors, properties, media queries |
| `style` | The cascade: which rules apply to an element, its resulting style, and the boxes of `::before` and `::after`. `ua.css` has the defaults. |
| `layout` | Block, inline, float, flexbox, table, image and positioned layout, one file each |
| `canvas`, `font` | Drawing pixels and text, joining letters, and the fonts of pages |
| `bidi` | Text from right to left, alone or mixed with other text (UAX #9) |
| `editor`, `field`, `selection` | Editing text fields and selecting page text |
| `form`, `page`, `browser` | Forms, navigation, history and input |
| `main.rs` | The only part that knows about windows |

Libraries are used only for TLS (`rustls`), opening a window (`winit`,
`softbuffer`), the clipboard (`arboard`), fonts (`harfrust`, `wuff`,
`ab_glyph_rasterizer`, `memmap2`), the order of right-to-left text (`unicode-bidi`),
the compression of gzip (`flate2`) and that inside image files (`png`, `zune-jpeg`,
`libwebp-sys`, `weezl`, `re_rav1d`, `resvg`).

`cargo run --release --example bench <url>` times each stage for a page, and
`--example images <file>` does so for image files. `--example wpt` checks the
engine against the [web-platform-tests](https://web-platform-tests.org).

## Images

- Image files are loaded when they come close to the visible part of the page,
  all at the same time where the server speaks HTTP/2.
- They are decoded on up to 8 threads, directly to the size they are shown at.
  Large JPEGs are decoded at a fraction of their size to begin with.
- Only images in or near the visible part of the page stay in memory as pixels.
- Of an animation, only the file, the current frame and the next one are in
  memory, plus one picture in full size that frames are put together on. Each
  frame is decoded on another thread, and only its part of the window is drawn.
- Animations pause where they are when they are not visible.
- If a page has more than 16 MB of image files, those far away are dropped and
  loaded again when needed.
- **Supported**: animated GIF, PNG, WebP and AVIF, `<img>`, `srcset`, `<picture>`,
  `loading=lazy`, `data:` URLs, inline `<svg>` with `<use>`, `background-image`,
  `mask-image`, `object-fit`.
- **Not supported yet**: colour profiles, HDR, AVIF images made of a grid, and more
  than one background image.

## Text

- Arabic, Hebrew and other text from right to left, also mixed with text in the
  other direction. `dir`, `<bdi>`, `<bdo>`, `direction`, `unicode-bidi` and
  logical properties such as `margin-inline-start` work, and lists, tables,
  flexbox, form fields and text selection follow the direction.
- Letters are joined, stacked and combined by the rules in the fonts.
- `@font-face` with WOFF2, WOFF, TrueType and OpenType files, variable weights
  and `unicode-range`. A font is only loaded if the page has text for it, and
  the text is readable in another font until then.

## CSS support

- **Syntax**: error recovery as in CSS Syntax Level 3, so broken rules are
  skipped without affecting others. `@media`, `@import`, `@supports`, `var()`, `calc()`.
- **Selectors**: types, classes, ids, attributes, all combinators, `:is()`,
  `:not()`, `:where()`, `:nth-child()`, `:target` and similar.
- **Properties**: colours, fonts, text, backgrounds, borders, box sizes, lists,
  `display` (block, inline, flex, table), `float`, `position`, `z-index`,
  `overflow`, `visibility`, `opacity: 0`, and `translate`.
- `::before` and `::after` with text, `attr()`, counters, quotes and images. Their
  text cannot be selected, as in other browsers.
- **Not supported yet**: grid, `:hover`, CSS animations,
  gradients, rounded corners, shadows, sticky and fixed
  positioning (fixed elements scroll with the page), cascade layer order,
  `align-content`, flex columns that wrap, rows of tables that fill a height,
  `min-content` and the like, `text-align-last`, and the offsets of positioned
  elements inside of inline ones with `position: relative`, which refer to the
  block around them.

## Limitations

- No cookies, downloads or file uploads.
- In lines that mix directions, numbers and punctuation at the start of a
  wrapped line do not take the text of the line before into account.
- Of web fonts, `local()`, `font-stretch` and `font-feature-settings` are ignored.
- Host names must be ASCII. Pages must be UTF-8 or windows-1252.
- Pages cannot be scrolled sideways, so `white-space: pre` wraps.
- Nothing inside of a page can be scrolled either. Boxes that would need it grow
  with their contents if their height is a percentage or comes from flexbox.
- Justified text only gets wider spaces, so Chinese and Japanese stay as they are.

## License

MIT. The bundled DejaVu fonts have [their own license](assets/fonts/LICENSE-DejaVu.txt).
