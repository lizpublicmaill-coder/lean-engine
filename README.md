# lean-engine

A lightweight browser engine written in Rust: fetch → HTML → DOM → style → layout → paint → PNG.
Built and tested entirely on GitHub Actions (`windows-latest`); the resulting `lean-engine.exe` and rendered
pages are attached to every CI run as artifacts.

**Status: M2 (CSS engine) done.** It loads a page over HTTP(S) or from disk, parses it with html5ever, applies
user-agent defaults plus author CSS, lays out block and inline content with word wrapping, script font fallback and
local images, and paints the viewport to a PNG. On Windows the same pipeline can be shown in a native window
(`lean-engine view`). No JavaScript yet — see [Roadmap](#roadmap).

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
stylesheets, UA `!important`, and any CSSOM/JS mutation. Pseudo-elements and dynamic pseudo-classes (`:hover`,
`:visited`, `:focus`, `:active`) parse but never match a static document.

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
run to see the pages. The test suite is the existing 21 engine/viewer tests plus the new CSS suite (`tests/css.rs`,
which covers the tokenizer/parser, selectors and specificity, colours, cascade, media queries and pixel rendering);
CI also renders the fixture `tests/pages/css.html` with `tests/pages/assets/theme.css`.

## Architecture

```
src/net.rs     HTTP(S) via ureq, file:// loading, URL resolution
src/dom.rs     html5ever -> RcDom, helpers (tag_of, attr, find_first, title, text_content)
src/css.rs     CSS tokenizer, stylesheet/declaration/media-query parser
src/selector.rs  selector parsing, matching, specificity
src/colors.rs  hex, rgb()/rgba(), hsl()/hsla(), 148 named colours, transparent
src/style.rs   UA defaults as code, cascade, computed style
src/text.rs    font loading (fontdue), measuring, line metrics
src/layout.rs  box model, block flow + inline formatting contexts, inline-blocks, images, link rects
src/paint.rs   RGBA canvas, alpha blending, glyphs, image scaling, PNG encoding
src/engine.rs  render_source / render_url / render_file -> Rendered { png, rgba, title, text, links, ... }
src/viewer.rs  ViewerModel: history, scrolling, link clicks, resize (headless-testable)
src/viewer_win32.rs  Win32 window, message loop, mouse/keyboard input, DIB blit
src/main.rs    CLI: fetch | dom | render | view | version
```

Plain data flows between stages: `Document` → `Style` tree → `Vec<DisplayItem>` + `Vec<LinkRect>` → pixels.
That keeps later stages (JavaScript, an embedding API, a real window) additive.

## Roadmap

| # | Deliverable | State |
|---|---|---|
| M0 | Workspace, CLI, CI on GitHub Actions | done |
| M1 | Fetch → DOM → block/inline layout → PNG | done |
| M2 | CSS: selectors, cascade, colours, backgrounds, borders, spacing, media queries | done (tables degrade to inline-block cells; see limitations above) |
| M3 | JavaScript (QuickJS), DOM bindings, events, fetch, forms, storage | next |
| M4 | Engine API + session semantics: views, history, cookies/cache, freeze/discard, memory accounting | planned |
| M5 | Ad/tracker filter engine (host list + EasyList network/cosmetic rules) | planned |
| M6 | Extension runtime: manifests, content scripts, `chrome.*` APIs, DNR | planned |
| M7 | Viewer window, input, scrolling, devtools | minimal viewer done; address bar, tabs, devtools next |

Details and rationale are in [`docs/decisions.md`](docs/decisions.md); the contract the browser shell will use
is sketched in [`docs/engine-api.md`](docs/engine-api.md).

## License

MIT OR Apache-2.0
