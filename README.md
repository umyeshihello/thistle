<p align="center">
  <img src="assets/logo.png" width="180" alt="Thistle logo: a thistle in dithered beige dots with a thick black border">
</p>

# Thistle

A small web browser with its own engine, written from scratch in Rust. No
WebView, Chromium or WebKit. It runs on Linux and Windows.

It loads Wikipedia, and you can follow links, search and go back and forward.
It understands basic CSS, including external style sheets. There is no JavaScript
or image support yet.

```sh
cargo run --release -- wikipedia.com
```

On Linux you need X11 or Wayland. Building on either system needs a C compiler,
for the TLS library.

## Controls

- **Ctrl+L**: address bar. Anything that isn't an address is searched on Wikipedia.
- **Mouse**: drag to select text, double-click for a word, triple-click for a paragraph
- **Ctrl+C / Ctrl+X / Ctrl+V / Ctrl+A**: copy, cut, paste, select all
- **Alt+Left / Alt+Right**: back and forward
- **F5** or **Ctrl+R**: reload
- **Esc**: stop loading
- **↑ / ↓ or a letter**: change a focused select box

## How it works

| Module | Job |
|---|---|
| `url` | URL parsing and resolution (RFC 3986, WHATWG URL) |
| `net` | HTTP/1.1 (RFC 9112), HTTP/2 (RFC 9113), HPACK (RFC 7541), gzip (RFC 1951/1952), redirects, connection reuse |
| `loader` | Loading pages with their style sheets, `@import`, style sheet cache |
| `html` | Tokenizer and tree builder, with the error recovery of the HTML standard |
| `dom` | The document tree |
| `css` | CSS parsing: syntax, selectors, properties, media queries |
| `style` | The cascade: which rules apply to an element, and its resulting style. `ua.css` has the defaults. |
| `layout` | Block, inline, float, flexbox, table and positioned layout, one file each |
| `canvas`, `font` | Drawing pixels and text |
| `editor`, `field`, `selection` | Editing text fields and selecting page text |
| `form`, `page`, `browser` | Forms, navigation, history and input |
| `main.rs` | The only part that knows about windows |

Libraries are used only for TLS (`rustls`), opening a window (`winit`,
`softbuffer`), the clipboard (`arboard`) and reading font files (`ab_glyph`, `memmap2`).

`cargo run --release --example bench <url>` times each stage for a page.

## CSS support

- **Syntax**: error recovery as in CSS Syntax Level 3, so broken rules are
  skipped without affecting others. `@media`, `@import`, `@supports`, `var()`, `calc()`.
- **Selectors**: types, classes, ids, attributes, all combinators, `:is()`,
  `:not()`, `:where()`, `:nth-child()` and similar.
- **Properties**: colours, fonts, text, backgrounds, borders, box sizes, lists,
  `display` (block, inline, flex, table), `float`, `position`, `overflow`,
  `visibility`, `opacity: 0`, and `translate`.
- **Not supported yet**: grid, `::before` and `::after`, `:hover`, animations,
  background images, `z-index`, rounded corners, shadows, sticky and fixed
  positioning (fixed elements scroll with the page), cascade layer order.

## Limitations

- No cookies, cache, downloads or file uploads.
- Right-to-left text is drawn left to right, and Arabic letters are not joined.
- Host names must be ASCII. Pages must be UTF-8 or windows-1252.
- Pages cannot be scrolled sideways, so `white-space: pre` wraps.

## License

MIT. The bundled DejaVu fonts have [their own license](assets/fonts/LICENSE-DejaVu.txt).
