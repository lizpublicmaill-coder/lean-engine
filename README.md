# lean-engine

A lightweight browser engine written in Rust: fetch → HTML → DOM → JS → style → layout → paint → PNG.
Built and tested entirely on GitHub Actions (`windows-latest`); the resulting `lean-engine.exe` and rendered
pages are attached to every CI run as artifacts.

**Status: M4 (Engine API + session semantics) done on branch `m4-engine-api`** (CI green, not yet merged to
`main`). It loads a page over HTTP(S) or from disk, parses it with html5ever, runs its scripts in an embedded
QuickJS runtime, applies user-agent defaults plus author CSS, lays out block and inline content with word
wrapping, script font fallback and local images, and paints the viewport to a PNG. On Windows the same pipeline
can be shown in a native window (`lean-engine view`). M4 adds the long-lived `Engine` / `Session` / `View` API
with events, history, cookies/cache, session storage, live JS timers, freeze/discard and trusted input — see
[Engine API (M4)](#engine-api--session-semantics-m4), [`docs/m4-engine-api.md`](docs/m4-engine-api.md) and
[`docs/shell-integration.md`](docs/shell-integration.md).

### CSS support (M2)

- **Sources**: `<style>` blocks and `<link rel="stylesheet" href>` sheets (resolved against the document URL,
  fetched synchronously at render time, 2 MB cap, failures ignored) in document order, then inline `style=""`.
- **Selectors**: type, universal, `#id`, `.class`; attribute selectors `=`, `~=`, `|=`, `^=`, `$=`, `*=` with the
  `[x i]` flag; combinators descendant, `>`, `+`, `~`; structural pseudo-classes `:first-child`, `:last-child`,
  `:only-child`, `:first-of-type`, `:last-of-type`, `:only-of-type`, `:nth-child()`, `:nth-last-child()`,
  `:nth-of-type()`, `:nth-last-of-type()` (odd/even/An+B), `:empty`, `:root`, `:not()`, `:is()`, `:where()`,
  `:link`/`:any-link`, `:checked`, `:disabled`/`:enabled`, `:lang()`.
- **Cascade**: UA defaults as code, author sheets and inline styles; normal rules by specificity then source order,
  then normal inline, then `!important` sheets, then `!important` inline. Specificity `(id, class/attr/pseudo-class,
  type/pseudo-element)`; `:where()` adds zero, `:is()`/`:not()` take their most specific argument.
- **Media queries**: `all`/`screen` (with `not`/`only`), `width`, `min-width`, `max-width`, `height`, `min-height`,
  `max-height`, `orientation`, `prefers-color-scheme: light`, `min-resolution`/`max-resolution`/
  `-webkit-min-device-pixel-ratio`; comma lists are ORed, `and`/nested `@media` are ANDed; unknown features or
  media types do not match. Unknown at-rules are skipped.
- **Computed style** (resolved to CSS px at style time): `display` (block/inline/inline-block/none; `flex`, `grid`,
  `table`, `table-row` and similar map to block, `inline-flex`/`inline-grid`/`table-cell`/`inline-table` to
  inline-block), `visibility`, `color`, `background-color`/`background` (colour part), `font-size` (px, em, rem,
  %, pt/pc/in/cm/mm/q/ch/ex, keywords, `inherit`), `font-weight` (normal/bold/bolder/lighter/100–900; bold is
  ≥ 600), `font-style`, `font-family` (monospace vs proportional only), `font`, `text-decoration`/
  `text-decoration-line` (underline/none), `text-align` (left/center/right/start/end/justify), `white-space`
  (normal/nowrap/pre/pre-wrap/break-spaces/pre-line), `margin` and `padding` (4 sides; `auto` → 0), `border` and
  per-side shorthands, `border-width`/`border-style`/`border-color`, `width`, `height`, `min-width`, `max-width`,
  `min-height`, `max-height` (content-box; percentage heights become auto), `list-style-type` and `list-style`
  (disc, circle, square, decimal, lower/upper-alpha, lower/upper-roman, none). `inherit` is honoured for the common
  inherited properties.
- **Rendering**: real box model (content = border box minus border and padding; background paints the border box,
  borders paint as four solid rects), inline-block cells and `td`/`th` shrink-to-fit, `white-space: nowrap`,
  `visibility: hidden` keeps space and paints nothing, `hr` is a normal block with a 2 px grey top border.

**Not implemented**: table layout (tables, rows and cells are blocks/inline-blocks that simply flow), floats,
positioning (`position` is ignored), flex/grid layout, `line-height`, `letter-spacing`, `text-indent`,
`text-transform`, `opacity`, `border-radius`, `box-shadow`, `background-image`/gradients, `@import`, `@font-face`,
`@supports`, `@keyframes`, generated content (`::before`/`::after`), padding/background/border on non-replaced
inline boxes, `margin: auto` centring, `box-sizing: border-box`, `calc()`, CSS custom properties (`var()`), user
stylesheets, UA `!important`, and any CSSOM beyond `el.style` writing the inline attribute. Pseudo-elements and
dynamic pseudo-classes (`:hover`, `:visited`, `:focus`, `:active`) parse but never match a static document.

### JavaScript (M3)

- **Runtime**: QuickJS (QuickJS-NG) via `rquickjs` 0.15, one fresh runtime/context per document render with a
  64 MB memory limit. The browser environment lives in `src/js/prelude.js`; Rust only registers low-level
  natives on a global `__lean` object. The design is written down in [`docs/m3-js-contract.md`](docs/m3-js-contract.md).
- **Scripts**: every `<script>` in document order, inline or external (`src`, fetched with `net::load`, 2 MB cap,
  UTF-8 lossy). `nomodule` and non-JavaScript `type` values are skipped. Failures are recorded per script
  (`"script #<n>: <message>"` / `"script <url>: <message>"`) instead of aborting the render.
- **Load sequence**: scripts run after parsing, then `DOMContentLoaded` on `document` and `load` on `window` are
  dispatched, then timers run on a virtual clock (due within 1 s, in due order, intervals re-queued, at most 256
  callbacks), then the QuickJS job queue is drained so `fetch(...).then(...)` chains complete. Title/text
  extraction, style, layout and paint then run on the mutated DOM, so script changes are rendered.
- **Browser environment** (`prelude.js`): `window`/`self`/`top`/`parent`, `document`, `location`, `navigator`,
  `console`, `localStorage`/`sessionStorage`, `fetch`/`Response`, `Event`/`CustomEvent`/`EventTarget` with
  capture/target/bubble phases and inline `on*` attributes and properties, `Node`/`Element`/`HTMLElement`/`Text`/
  `Comment`/`Document` wrappers, attributes, `classList`, `style` (inline attribute), `dataset`, selectors
  (`querySelector`/`querySelectorAll`/`matches`/`closest`), `innerHTML`/`outerHTML`, timers,
  `alert`/`confirm`/`prompt`, `atob`/`btoa`, `queueMicrotask`, `requestAnimationFrame`, `getComputedStyle`.
- **fetch**: synchronous GET under the hood, wrapped in a JS Promise; resolves a Response-like object (`ok`,
  `status`, `text()`, `json()`), rejects with `TypeError` on transport failure, unsupported scheme or missing
  base URL. Relative URLs resolve against the document URL (or `<base href>`); `file:` URLs work.
- **Output**: `Rendered` gains `scripts_run`, `js_errors`, `console_output` (`"<level>: <text>"` per call) and
  `local_storage` (sorted key/value pairs); `js::ScriptOutput` additionally reports `timers_run`, `fetch_count`,
  `session_storage` and `dialogs`.

**Not implemented in M3**: ES modules (`type="module"`, `import`/`export`, dynamic `import()`), workers, a real
event loop (timers run once during load within a 1 s virtual window; DOM changes from event handlers after load
are not re-rendered — that is M4), `fetch` options (GET only, synchronous under the hood, no headers, credentials,
CORS or cookies), `XMLHttpRequest`, `MutationObserver`, `iframe`, `document.write`, `history.pushState`, CSSOM
(`el.style` only writes the inline attribute; layout reads it), execution of scripts inserted after parsing,
`defer`/`async` (ignored; all scripts run in document order after parsing), persistent storage (in-memory for one
document render), script timeouts or watchdogs beyond the memory limit, and structured error stacks (CSS, DOM and
JS errors are reported as messages only).

### Engine API + session semantics (M4)

- **Handles**: `Engine` (sessions, views, event queue) → `Session` (cookie jar, HTTP cache, shared `localStorage`) → `View` (history, document, live QuickJS runtime, layout/paint, input). Cheap/cloneable `Rc<RefCell>` handles, single-threaded.
- **Events**: `Engine::poll_events()` drains FIFO `EngineEvent::{Loading, UrlChanged, TitleChanged, FaviconChanged, Crashed}` values tagged with `ViewId` (`Loading(Started)` → `UrlChanged` → `TitleChanged` → `FaviconChanged` → `Loading(Stopped)`).
- **View lifecycle**: `navigate`, `load_html`, `back`/`forward`/`reload`/`stop`, `history`/`history_index`/`restore_history`, `discard`/`restore`, `freeze`/`resume`, `set_bounds`/`bounds`/`set_visible`, `focus`/`blur`, `set_scroll`/`scroll_by`, `capture_png`/`snapshot`/`rendered`, `advance_time`, `memory_usage`, `has_unsaved_input`.
- **Input**: `mouse_move`/`mouse_down`/`mouse_up`/`click`, `key_down`, `input_text` using layout hit boxes; trusted DOM events, form controls (inputs, textarea, select, checkbox/radio, labels, contenteditable) with caret/selection editing (`selectionStart`/`End`, `setSelectionRange`, `select`, arrows/Home/End/Backspace/Delete), focus/Tab/Enter submission, `GET` + `POST` form submission, and JS `location`/`history` navigation.
- **Session semantics**: cookies (`Set-Cookie`/`Cookie` on main documents, scripts, `fetch` and CSS/image subresources; HttpOnly hidden from `document.cookie`), fresh-only HTTP cache (`Cache-Control: max-age`/`Expires`; bypass on reload/cookie-bearing requests; `POST` never cached), `localStorage` shared per session + origin, `sessionStorage` per view (cleared by `discard()`).
- **Security**: http/https pages cannot read `file:` URLs (fetch, scripts, images, redirects); endless scripts are interrupted by a 2000 ms time limit.
- **Crash isolation**: runtime/context creation failure emits `Crashed { reason }` and the view still renders its HTML without JS (tested with a tiny JS heap).

**Now covered in M4**: form `POST` (urlencoded body, cookies applied, never cached), caret/selection editing on text controls, session cookies/cache for CSS/image subresources, a `file:` subresource origin block, and the native `ViewerModel`/Win32 viewer backed by `Engine`/`View` (live timers via a 16 ms timer, keyboard/text input).

**Not implemented in M4** (documented M5 work): async loads/wakeup (`stop()` is a no-op, no `pending_timers` query), file uploads, `<select multiple>` values, IME composition, clipboard, `window.open`, downloads, permission prompts, `beforeunload`; JS-level crash isolation only (no per-view process/thread, no sandboxing); no DPR/device-pixel buffers.

## Usage

```powershell
# inspect a URL
lean-engine fetch https://example.com
# inspect the parsed document
lean-engine dom tests/pages/simple.html --text
# render a page or a local file to a PNG
lean-engine render https://example.com --out out/example.png --width 1000 --height 760
lean-engine render tests/pages/article.html --out out/article.png --scroll 300
# interactive native window (Windows): wheel / PgUp / PgDn / Home / End scroll,
# click a link to follow it, Backspace = back, F5 = reload, resize re-layouts
lean-engine view tests/pages/article.html --width 1000 --height 760
```

`render` prints a summary (title, document height, display items, images, links, font status) and writes an
RGBA PNG. `LEAN_ENGINE_FONT_DIR` overrides where system fonts are looked up (default: `%WINDIR%\Fonts`,
Segoe UI → Arial → Tahoma → Verdana, Consolas → Courier New for monospace). Characters missing from the
primary font fall back lazily to CJK / Indic / Thai / symbol fonts (Microsoft YaHei, SimSun, Yu Gothic,
Malgun Gothic, Nirmala UI, Leelawadee UI, Segoe UI Symbol) when those files exist.

The viewer's navigation, history, scrolling, resize and link-hit-test logic lives in `ViewerModel`
(`src/viewer.rs`) and is covered by headless tests; `src/viewer_win32.rs` is only the Win32 message loop and
DIB blit.

## Build

Local builds need the MSVC toolchain (Visual Studio Build Tools or `xwin`). CI already has it:

```powershell
cargo build --release --locked
cargo test --release --locked
```

Every push to `main` runs [`.github/workflows/ci.yml`](.github/workflows/ci.yml): release build, tests, fixture
renders, and best-effort renders of example.com / wikipedia.org. Download the `render-out` artifact from the
run to see the pages. The test suite is the existing suites plus the new JavaScript suite (`tests/js.rs`), which
covers script discovery/execution, DOM + rendering, events, timers, storage/fetch and the fixture
`tests/pages/js.html` (loads `tests/pages/assets/app.js` and fetches `tests/pages/assets/data.json`). CI renders
that fixture like the others.

## Architecture

```
src/net.rs     HTTP(S) via ureq, file:// loading, URL resolution
src/dom.rs     html5ever -> RcDom, helpers (tag_of, attr, find_first, title, text_content)
src/js/mod.rs  ScriptOutput, run_document: script discovery, execution, load/timer/job drain
src/js/native.rs  QuickJS runtime (rquickjs), __lean native functions, node-id interning, capture
src/js/fragment.rs  DOM helpers: create/clone/mutate nodes, HTML fragment parse/serialize, selectors
src/js/prelude.js  browser environment in JavaScript, embedded with include_str!
src/css.rs     CSS tokenizer, stylesheet/declaration/media-query parser
src/selector.rs  selector parsing, matching, specificity
src/colors.rs  hex, rgb()/rgba(), hsl()/hsla(), 148 named colours, transparent
src/style.rs   UA defaults as code, cascade, computed style
src/text.rs    font loading (fontdue), measuring, line metrics
src/layout.rs  box model, block flow + inline formatting contexts, inline-blocks, images, link rects
src/paint.rs   RGBA canvas, alpha blending, glyphs, image scaling, PNG encoding
src/engine.rs  render_source / render_url / render_file -> Rendered { png, rgba, title, text, links, ... }
src/session.rs Engine / Session / View: events, history, lifecycle, cookies/cache/storage, input, snapshots
src/cache.rs   per-session fresh-only HTTP cache
src/cookies.rs per-session cookie jar (parsing, matching, HttpOnly, document.cookie)
src/viewer.rs  ViewerModel: history, scrolling, link clicks, resize (headless-testable)
src/viewer_win32.rs  Win32 window, message loop, mouse/keyboard input, DIB blit
src/main.rs    CLI: fetch | dom | render | view | version
```

Plain data flows between stages: `Document` → (scripts mutate the DOM) → `Style` tree → `Vec<DisplayItem>` +
`Vec<LinkRect>` → pixels. That keeps later stages (an embedding API, a real window) additive.

## Roadmap

| # | Deliverable | State |
|---|---|---|
| M0 | Workspace, CLI, CI on GitHub Actions | done |
| M1 | Fetch → DOM → block/inline layout → PNG | done |
| M2 | CSS: selectors, cascade, colours, backgrounds, borders, spacing, media queries | done (tables degrade to inline-block cells; see limitations above) |
| M3 | JavaScript (QuickJS), DOM bindings, events, fetch, storage | done (load-time scripts only; see JavaScript (M3) above) |
| M4 | Engine API + session semantics: views, history, cookies/cache, freeze/discard, memory accounting | done on branch `m4-engine-api` (CI green; awaiting merge to `main`) |
| M5 | Ad/tracker filter engine (host list + EasyList network/cosmetic rules) | next |
| M6 | Extension runtime: manifests, content scripts, `chrome.*` APIs, DNR | planned |
| M7 | Viewer window, input, scrolling, devtools | minimal viewer done; address bar, tabs, devtools next |

Details and rationale are in [`docs/decisions.md`](docs/decisions.md); the M3 JavaScript design and internal
contract is [`docs/m3-js-contract.md`](docs/m3-js-contract.md); the M4 shell API contract is
[`docs/m4-engine-api.md`](docs/m4-engine-api.md) and the native shell integration guide (pixels, threading,
events, input, crash isolation, sandboxing blockers) is [`docs/shell-integration.md`](docs/shell-integration.md);
[`docs/engine-api.md`](docs/engine-api.md) is the original API sketch.

## License

MIT OR Apache-2.0
