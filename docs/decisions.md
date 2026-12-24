# Decisions

Short architecture decision records. Newest last.

Status: M0–M3 are done (M3 = JavaScript via QuickJS with DOM bindings, events, fetch and storage). Next is M4: engine
API and session semantics (`create_view`, `navigate`, bounds/visibility/focus, title/url/loading/favicon events,
back/forward/reload/stop, `has_unsaved_input`, freeze/resume, discard/restore, `memory_usage`, plus dispatching real
viewer input events into the live JS runtime, form controls and navigation); then M5 ad/tracker blocker (host list +
EasyList), M6 MV3 extension runtime, M7 viewer/input/devtools polish.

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

## D13 — JavaScript via rquickjs with a JS prelude (M3)

QuickJS (QuickJS-NG) through `rquickjs = "0.15.0"` (default `std` feature; prebuilt bindings for
`x86_64-pc-windows-msvc`, C sources built by `cc` on the Windows runner) is a small embeddable engine with no
external runtime to ship, so it fits a from-scratch browser. The new `src/js/` module has four parts: `mod.rs`
(public `ScriptOutput`, `run_document(&Document) -> ScriptOutput`, orchestration), `native.rs` (QuickJS runtime,
the `__lean` native function table, node-id interning, capture of console/dialog/fetch/storage), `fragment.rs`
(pure DOM helpers, no rquickjs) and `prelude.js` (the browser environment, embedded with `include_str!`).

Almost all of the browser environment is written in JavaScript in `prelude.js`: `window`/`self`/`top`/`parent`
(=== `globalThis`), `document`, `location`, `navigator`, `console`, `localStorage`/`sessionStorage`,
`fetch`/`Response`, `Event`/`CustomEvent`/`EventTarget` (capture, target and bubble phases, inline `on*`
attributes and `on*` properties), `Node`/`Element`/`HTMLElement`/`Text`/`Comment`/`Document` wrappers,
attributes, `classList`, the `style` object (writes the inline `style` attribute), `dataset`, timers,
`alert`/`confirm`/`prompt`, `atob`/`btoa`, `queueMicrotask`, `requestAnimationFrame` and `getComputedStyle`.
Rust exposes only low-level natives as plain closures on one global object, `__lean`. This keeps the Rust/QuickJS
glue small (no per-property bindings) and makes the DOM behaviour testable in Node with a mock `__lean`.

JS node ids are `i32` with `0` meaning "none"; `native.rs` interns `RcDom` handles in both directions so wrappers
can be cached per id. All mutable interpreter state (document handle, intern table, storage maps, counters, log
buffers) sits in a `Rc<RefCell<JsState>>` shared by the native closures. Every DOM mutation keeps `node.children`
and `node.parent` consistent, and selector queries reuse the M2 selector engine (`css::tokenize`,
`selector::parse_selector_list`, `selector::matches`). The full internal interface is in
[`m3-js-contract.md`](m3-js-contract.md).

## D14 — Script execution and load sequence (M3)

`render_source` parses HTML, then calls `js::run_document(&doc)`, which creates a fresh QuickJS `Runtime` and
`Context` per document (64 MB memory limit), evaluates the prelude and walks the DOM in document order. Each
`<script>` is skipped if it has `nomodule` or a `type` attribute whose trimmed, lowercased value is not one of
`""`, `text/javascript`, `application/javascript`, `application/ecmascript`, `text/ecmascript`. External scripts are
resolved against the document URL and fetched with the existing `net::load` (2 MB cap, UTF-8 lossy); inline
scripts use their concatenated text. Failures never abort the render: they are recorded in `js_errors` as
`"script #<n>: <message>"` or `"script <url>: <message>"`, and `scripts_run` counts attempted executions.

After the scripts, `__lean.fireLoad()` sets `readyState` to `"interactive"`, dispatches `DOMContentLoaded` on
`document`, sets it to `"complete"`, dispatches `load` on `window`, and then drains timers on a virtual clock
starting at 0: timers due at or before 1000 ms run in due order, intervals are re-queued at `due + interval`,
nested `setTimeout` calls are honoured, and at most 256 callbacks run in total. The QuickJS job queue is then
drained so `fetch(...).then(...)` chains complete. Only after that do title/text extraction, style collection,
layout and paint run on the mutated DOM, so script changes are rendered. `Rendered` gains `scripts_run`,
`js_errors`, `console_output` (`"<level>: <text>"` per console call) and `local_storage` (sorted key/value pairs);
`ScriptOutput` additionally reports `timers_run`, `fetch_count`, `session_storage` and `dialogs`.

## D15 — fetch, storage and the M3 limits (M3)

`fetch` is a synchronous GET under the hood, wrapped in a JS Promise: the native side calls `net::fetch` for
`http`/`https` (2 MB cap, lossy UTF-8; HTTP error statuses are returned as status and body, not rejections) or
reads the file for `file:` URLs. Relative URLs resolve against the document URL or the first `<base href>`. The
Promise resolves a Response-like object (`ok`, `status`, `text()`, `json()`) and rejects with `TypeError` on
transport failure, an unsupported scheme or a missing base URL. `localStorage` and `sessionStorage` are in-memory
maps for one document render and are reported in the output; `alert`/`confirm`/`prompt` record their messages
instead of blocking.

Elements cannot be constructed directly because `NodeData::Element` has private fields in
`markup5ever_rcdom`, so `fragment.rs` creates them (and `innerHTML`) with html5ever's `parse_fragment`, validating
tag names before building markup. `markup5ever = "0.40"` is a direct dependency for constructing attributes.

Known M3 limits: no ES modules (`type="module"`, `import`/`export`, dynamic `import()`) and no workers; no real
event loop — timers run once during load within a 1 s virtual window, and DOM changes from event handlers after
load are not re-rendered (M4); `fetch` is GET-only and synchronous under the hood, with no headers, credentials,
CORS or cookies; no `XMLHttpRequest`, `MutationObserver`, `iframe`, `document.write`, `history.pushState` or CSSOM
(`el.style` only writes the inline attribute; layout reads it); scripts inserted after parsing are not executed;
`defer`/`async` are ignored (all scripts run in document order after parsing); storage is not persistent; there
are no script timeouts or watchdogs beyond the memory limit; and CSS, DOM and JS errors are reported as messages
only, without structured stacks. Tests are the existing suites plus the new `tests/js.rs` suite (script
discovery/execution, DOM + rendering, events, timers, storage/fetch, and the `tests/pages/js.html` fixture that
loads `tests/pages/assets/app.js` and fetches `tests/pages/assets/data.json`); CI renders that fixture like the
others.
