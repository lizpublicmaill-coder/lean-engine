# Decisions

Short architecture decision records. Newest last.

Status: M0–M2 are done (M2 = CSS engine). Next is M3: JavaScript via QuickJS with DOM bindings, events, fetch and
storage; then M4 engine API/session semantics, M5 ad/tracker blocker, M6 MV3 extension runtime, M7 viewer/input/devtools
polish.

## D1 — Rust, pure-Rust dependencies (M0)

The engine is a Rust library plus a CLI harness. Builds run on GitHub Actions `windows-latest`; the
development machine has Rust but no MSVC linker, so nothing is compiled locally. CI has MSVC, which means
C-backed crates (e.g. QuickJS for M3) are possible later, but M1 sticks to pure-Rust crates so builds are
fast and reproducible: `ureq` (rustls) for HTTP, `html5ever` for HTML, `fontdue` for glyphs, `image` + `png`
for images, `url` for URL resolution.

## D2 — Plain data between stages (M0)

`Document` (RcDom) → layout (`Vec<DisplayItem>`, `Vec<LinkRect>`, height) → `Canvas` → PNG. Each stage is a
module with a narrow interface, so the CSS cascade, JavaScript, incremental repaint and a real window can be
added without rewriting earlier stages.

## D3 — Display list instead of a retained box tree (M1)

Layout emits a flat list of `Rect`, `Glyphs` (a run with position, baseline, text and style) and `Image`
items, plus link rectangles. The painter walks the list once. This is enough for M1, makes tests assert on
layout output directly, and is the shape incremental/scrolling repaint needs later.

## D4 — User-agent styles as code for now (M1)

M1 has no CSS parser. Default browser styles (block/inline display, heading sizes and margins, paragraph
margins, list indentation and markers, link colour/underline, `pre`, `hr`, form placeholders) are a `match` on
the tag in `style.rs`. `<style>` and `style=""` are ignored until M2, when the cascade replaces this. (M2 keeps the
defaults as code in `ua_style` and layers author CSS on top; see D11.)

## D5 — Fonts from the OS, with graceful degradation (M1)

`fontdue` loads Segoe UI / Arial / Consolas (or whatever exists) from the Windows font directory. Missing
fonts never fail a render: text is measured with fixed fallbacks and no glyphs are drawn. The CI runner has
the standard Windows fonts, so screenshots contain real text.

## D6 — Images are inline replaced boxes (M1)

`<img>` is fetched (relative to the document URL, `file://` or `http(s)://`), decoded with `image`, scaled
with HTML `width`/`height` attributes and constrained to the containing block width. Scaling is nearest
neighbour for now. Missing or undecodable images are skipped silently.

## D7 — GitHub Actions is the build system (M0)

Every push to `main` builds `--release --locked`, runs `cargo test --release`, renders all fixture pages and
(best effort) example.com and wikipedia.org, and uploads `render-out` as an artifact. No local toolchain
download is needed to develop the engine.

## D8 — Script fallback fonts, loaded lazily (M1)

The primary family (Segoe UI / Arial / Consolas) covers Latin and most European scripts but not CJK, Indic
or Thai. `Fonts::resolve` returns the primary font when it has the glyph, otherwise the first fallback with
the glyph. Fallback files (Microsoft YaHei, SimSun, Yu Gothic, Malgun Gothic, Nirmala UI, Leelawadee UI,
Ebrima, Segoe UI Symbol) are parsed on first use through a `OnceLock`, so Latin-only pages never pay for
them. Layout and paint both go through `resolve`, so advances and drawn glyphs always agree.

## D9 — Viewer = headless model + Win32 shell (M7 start)

`ViewerModel` owns history, scroll offset, the current `Rendered` frame and the BGRA copy blitted to the
window. It has no Win32 dependencies and is tested in CI (back/forward, truncation, reload, scroll
clamping, resize relayout, link hit testing). `viewer_win32.rs` is a raw `windows-sys` window: WM_SIZE
re-layout, WM_MOUSEWHEEL/keys scroll, WM_LBUTTONDOWN follows links, F5 reloads, Backspace goes back.
No tabs, address bar or editable input yet; those wait for the M4 session API.

## D10 — CSS engine in three modules (M2)

CSS is split by concern: `css.rs` owns syntax, `selector.rs` owns matching and specificity, `colors.rs` owns colour
values. `css.rs` is a tokenizer shaped after CSS Syntax 3 (idents with escapes, strings, hash, numbers with units,
function tokens, attribute match operators, comments, ignored `<!--`/`-->` wrappers) plus a stylesheet and
qualified-rule parser, declaration blocks with `!important`, nested `@media`, a `style=""` declaration-list parser
and a media-query parser/evaluator. Unknown at-rules are skipped. `selector.rs` parses and matches type, universal,
`#id`, `.class`, attribute selectors (`=`, `~=`, `|=`, `^=`, `$=`, `*=`, `[x i]`), the four combinators, structural
pseudo-classes (`:first-child`, `:last-child`, `:only-child`, `:first-of-type`, `:last-of-type`, `:only-of-type`,
the `:nth-*()` family with odd/even/An+B, `:empty`, `:root`, `:not()`, `:is()`, `:where()`, `:link`/`:any-link`,
`:checked`, `:disabled`/`:enabled`, `:lang()`). Pseudo-elements and dynamic pseudo-classes (`:hover`, `:visited`,
`:focus`, `:active`, ...) parse but never match a static document. `colors.rs` handles 3/4/6/8-digit hex,
`rgb()`/`rgba()` (legacy comma and space/slash syntax, numbers or percentages), `hsl()`/`hsla()`, the 148 named
colours and `transparent`. Not parsed: `@import`, `@font-face`, `@supports`, `@keyframes`, `calc()` and custom
properties (`var()`).

## D11 — Cascade and computed style (M2)

UA defaults stay as code (`ua_style` in `style.rs`; M2 adds `td`/`th` padding and inline-block cells, bold centred
`th`, yellow `mark`). Author origins are `<style>` blocks and `<link rel="stylesheet" href>` sheets (fetched via
`net` relative to the document URL, 2 MB cap, failures ignored) in document order, then inline `style=""`. Order:
normal stylesheet rules by specificity then source order → normal inline → `!important` stylesheet → `!important`
inline. Specificity is `(id, class/attr/pseudo-class, type/pseudo-element)`; `:where()` adds zero and `:is()`/
`:not()` take their most specific argument. Media queries support `all`/`screen` (with `not`/`only`), `width`,
`min-width`, `max-width`, `height`, `min-height`, `max-height`, `orientation`, `prefers-color-scheme: light` and
`min-resolution`/`max-resolution`/`-webkit-min-device-pixel-ratio`; comma lists OR, `and`/nesting AND, unknown
features or types do not match. `style::Style` is absolute CSS px, resolved at style time; percentage widths use the
passed-in containing-block width, and percentage heights become auto. `inherit` is honoured for the common
inherited properties. Flex/grid/table display values map to block or inline-block. No `line-height`,
`letter-spacing`, `text-indent`, `text-transform`, `opacity`, `border-radius`, `box-shadow`, `background-image`,
generated content, user stylesheets, UA `!important`, or CSSOM/JS mutation. Sheets are fetched synchronously once
at render time. `layout_document` now takes the viewport height so media queries can be evaluated.

## D12 — Box model and inline-blocks (M2)

Layout implements the real box model in content-box terms: the content box is the border box minus border and
padding; `width` sets content width or the box fills the containing block minus margins, clamped by min/max-width;
`height` sets content height, clamped by min/max-height. Backgrounds paint the border box; borders paint as four
solid rectangles (dashed/dotted/double and other styles are drawn solid; a style of `none`/`hidden` zeroes the
width, so a width alone draws nothing). Sibling margins still collapse. Inline-block boxes and `td`/`th` cells are
shrink-to-fit: a probe layout at a wide width finds the natural width, then the real layout runs and its display
items and link rects are translated into the line, bottom-aligned on the text baseline like images. `white-space:
nowrap`, `visibility: hidden` (space kept, nothing painted), list markers from `list-style`, and `hr` as a normal
block with a 2 px grey top border are also part of this. Tables degrade: there is no table layout algorithm, so
tables and rows are blocks and cells are wrapping inline-block boxes. Not implemented: floats, positioning, flex/grid
layout, `margin: auto` centring, `box-sizing: border-box`, padding/background/border on non-replaced inline boxes,
and percentage heights.
