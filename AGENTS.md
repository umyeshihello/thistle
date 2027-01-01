# Working on Thistle

Guidelines for anyone changing this code, human or AI agent. `README.md`
explains what Thistle is, what it supports and how to build it.

## Goals

In this order when they conflict:

1. **Correct and safe.** Pages are untrusted input. Nothing a server sends may
   crash the browser, hang it or read local files.
2. **Fast, with as little memory as possible.** This is why Thistle exists.
   Every change is judged by it.
3. **Simple.** Small, organized code that is easy to extend. Leave a feature out
   and say so in the README rather than half-building it.

The engine is our own: no WebView, Chromium, WebKit or other existing engine.
Linux and Windows are both supported.

## Speed and memory

Reference numbers, from a 2.5 GHz Xeon E5-2680 v3 in December 2026:

| What | Result |
|---|---|
| Parse the HTML of Wikipedia's Rust article (1 MB) | 28 ms |
| Compute its styles | 35 ms |
| Lay it out again (8,900 items) | 13 ms |
| Lay out the Arabic article about cats again (5,600 items) | 57 ms |
| Redraw it at 1920 × 1080 | 6 ms |
| RAM with a simple page | 25 MB |
| RAM with Wikipedia's Cat article | 30 MB |
| Peak RAM while scrolling a gallery of hundreds of photos | 83 MB |
| Release binary on Linux | 15 MB |

These are for spotting regressions, not hard limits. Live pages change, so
compare before and after on the same machine and the same day.

**Measure, do not guess.** For anything that could affect speed or memory:

```sh
cargo run --release --example bench <url>       # each stage for a page
cargo run --release --example images <file>...  # decoding image files
grep -E 'VmRSS|VmHWM' /proc/$(pgrep -x thistle)/status  # RAM now and at its peak
```

Run it more than once, and put the numbers in the commit message if speed or
memory was the point. A full release build takes minutes because of LTO. This is
close enough for comparisons:

```sh
CARGO_PROFILE_RELEASE_LTO=off cargo build --release --examples --bins
```

Do not raise `codegen-units` when measuring. It made pixel loops up to 8 times
slower.

### Memory

- Store things once and refer to them by index or range. The document is one
  array of nodes and one string, and layout items point into it. Do not copy
  text out of it.
- Equal styles are shared between elements. New per-element data undoes that.
- `Item`, `Node`, `Value` and `Declaration` exist in the thousands. Keep them
  small, and put rare, large data behind a pointer or an index.
- Stream when possible. Image rows go straight from the decoder into the scaler,
  so a full-size copy never exists.
- Drop what can be made again. Pages in the history keep no layout, styles or
  pixels, and images far from the visible part keep only their file.
- Never keep all frames of an animation. Decode the next one while the current
  one is shown, and reuse its memory.
- Every cache needs a limit, and so does everything a page can make grow.

### Speed

- The user interface thread never waits for the network, a decoder or a lock
  that is held for long. Slow work goes through `Loader::start`.
- Processor-heavy work goes to `pool`. Network threads only move bytes, because
  one of them serves every request on an HTTP/2 connection.
- Do no work for what cannot be seen, and none at all when idle: no polling and
  no timers without a reason.
- Avoid allocating inside loops over nodes, rules or pixels.
- Avoid quadratic algorithms. Pages with 100,000 nodes exist.
- Prefer a better algorithm to clever code. If clever code wins by a
  measurement, say so in a comment.

## Structure

A page moves through the modules in one direction:

```
net → html → dom → style → layout → canvas
             css ↗          ↑
                 image → images
```

| Layer | Modules | Rule |
|---|---|---|
| Window | `main.rs` | The only code that knows about windows, the event loop or the clipboard |
| User interface | `browser`, `page`, `editor`, `field`, `selection` | Runs without a window, so tests can drive it |
| Background work | `loader`, `pool` | Connects the engine to the network and to threads |
| Engine | `html`, `dom`, `css`, `style`, `layout`, `images`, `form` | Never performs I/O or starts threads |
| Basics | `net`, `url`, `image`, `font`, `bidi`, `canvas`, `memory` | Know nothing about pages |

Lower layers do not use higher ones. There are two exceptions today: `editor`
takes its `Key` type from `browser`, and `font` takes `FontFace` from `css` and
asks `bidi`, which also knows the document, about directions. Do not add others.

### Where things go

- **A CSS property**: name and accepted values in `css/property.rs`, shorthands
  in `css/shorthand.rs`, its meaning in `style/computed.rs` (both `apply` and
  `copy`), and its effect in `layout` or `browser/draw.rs`.
- **Boxes that only style sheets know about** (`::before`, `::after`):
  `style/generated.rs`. They are real nodes in the document that are taken out
  before styles are computed again, so do not keep their `NodeId`s.
- **Default looks of elements**: `style/ua.css`, not Rust code.
- **Attributes that act like CSS**, such as `width`: `style/hints.rs`.
- **A kind of layout**: its own file in `layout/`, plus its widths in
  `layout/measure.rs`.
- **An image format**: its own file in `image/`, recognized in `image/mod.rs`,
  with samples in `tests/images`. If it can be animated, it also has a `Painter`
  for `image/animation.rs`, with samples in `tests/animations`.
- **Anything with a left and a right side** has to work in both directions. Check
  `Style::rtl`, or `Flow::rtl` for the block that something is in.
- **A kind of background work**: a `Task` and an `Event` in `loader.rs`.

### Files

- One subject per file. Each module starts with a `//!` comment that says what it does
  and which standard it follows.
- Split a file when it covers a second subject. Around 500 lines without tests
  is a good moment to ask, not a limit.
- Extend an existing module before adding one. No `utils` or `helpers`.
- Keep things private, then `pub(super)`, and `pub` only when needed.
- Unit tests go at the end of the file, or in `tests.rs` next to it if long.

## Code

- Follow the standard: RFCs for the network, WHATWG for HTML and URLs, W3C for
  CSS. Name the section where it is not obvious, and mark simplifications.
- Comments say why, in plain English. Do not repeat the code.
- Name every limit as a constant with a comment on why it has that value.
- Skip what is not understood, as browsers do. A bad declaration must not affect
  the ones around it.
- No `unwrap`, `expect`, unchecked index or overflowing arithmetic that input
  can reach. `expect` is fine for what the code itself guarantees.
- Bound recursion on page content. The main thread has 1 MB of stack on Windows.
- Avoid `unsafe`. If a system or C library needs it, keep it small and explain
  in a `// SAFETY:` comment why it is sound.
- Put platform code behind `cfg`, with something that works everywhere else.
- Remove dead code instead of commenting it out. No TODOs without a reason.

### Dependencies

Protocols, parsing, styles, layout and drawing are written here. Libraries are
for what is dangerous or pointless to redo: encryption, windows, the clipboard,
font files and image codecs. Before adding one:

- Compare speed, RAM and binary size with the alternatives.
- Turn off default features that are not used.
- Check that it builds on Windows, and that it cannot read files or use the
  network on behalf of a page.
- Add it to the list in the README.

## Before you commit

```sh
cargo fmt
cargo clippy --all-targets   # no warnings
cargo test
```

CI runs only the tests and the release build, on Linux and Windows, so format
and lint yourself.

- Every fix and feature gets a test that fails without it. Tests must not need
  the internet or a particular installed font.
- For parsing, styles or layout, let `tests/fuzz.rs` run longer once: raise the
  number of seeds, then put it back. Extend its lists with new tags, attributes
  and properties.
- For decoders, the same goes for `damaged_files` in `src/image/tests.rs`.
- Check against the web-platform-tests, which CI does too. Those in
  `tests/standards/passing.txt` have to keep passing, and every improvement should
  add some:
  `tests/standards/fetch.sh ../wpt`, then
  `cargo run --release --example wpt -- ../wpt`. `examples/wpt.rs` explains the
  options. Our own tests only cover what we thought of.
- Test what should not be there as well: missing, misplaced and wrongly nested
  parts. Nothing that a page contains may disappear.
- Look at real pages in the real window. Wikipedia, GitHub, BBC and Hacker News
  cover a lot. Passing tests do not show that a page looks right.
- Update the README when something becomes supported, or its limits change.
- One subject per commit, with a message like "Add text selection".
- To release, raise the version in `Cargo.toml` and push the commit and
  a tag like `v0.1.0` together. CI tests and builds everything, and publishes
  only if all of it has worked. It offers the Windows program both as it is and
  compressed with UPX.
- Report honestly what was tested, what was not, and what is left out.
