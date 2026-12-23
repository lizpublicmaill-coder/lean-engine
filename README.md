# lean-engine

A lightweight browser engine written in Rust: fetch → HTML → DOM → style → layout → paint → PNG.
Built and tested entirely on GitHub Actions (`windows-latest`); the resulting `lean-engine.exe` and rendered
pages are attached to every CI run as artifacts.

**Status: M1 (walking skeleton).** It loads a page over HTTP(S) or from disk, parses it with html5ever,
applies browser-style defaults (headings, paragraphs, lists, links, bold/italic/monospace, `<pre>`, `<hr>`,
form-control placeholders), lays out block and inline content with word wrapping and local images, and paints
the viewport to a PNG. No JavaScript, no CSS cascade yet, no interactive window yet — see [Roadmap](#roadmap).

## Usage

```powershell
# inspect a URL
lean-engine fetch https://example.com
# inspect the parsed document
lean-engine dom tests/pages/simple.html --text
# render a page or a local file to a PNG
lean-engine render https://example.com --out out/example.png --width 1000 --height 760
lean-engine render tests/pages/article.html --out out/article.png --scroll 300
```

`render` prints a summary (title, document height, display items, images, links, font status) and writes an
RGBA PNG. `LEAN_ENGINE_FONT_DIR` overrides where system fonts are looked up (default: `%WINDIR%\Fonts`,
Segoe UI → Arial → Tahoma → Verdana, Consolas → Courier New for monospace).

## Build

Local builds need the MSVC toolchain (Visual Studio Build Tools or `xwin`). CI already has it:

```powershell
cargo build --release --locked
cargo test --release --locked
```

Every push to `main` runs [`.github/workflows/ci.yml`](.github/workflows/ci.yml): release build, tests, fixture
renders, and best-effort renders of example.com / wikipedia.org. Download the `render-out` artifact from the
run to see the pages.

## Architecture

```
src/net.rs     HTTP(S) via ureq, file:// loading, URL resolution
src/dom.rs     html5ever -> RcDom, helpers (tag_of, attr, find_first, title, text_content)
src/style.rs   user-agent styles expressed as code, inherited properties
src/text.rs    font loading (fontdue), measuring, line metrics
src/layout.rs  block flow + inline formatting contexts, line breaking, images, link rects
src/paint.rs   RGBA canvas, alpha blending, glyphs, image scaling, PNG encoding
src/engine.rs  render_source / render_url / render_file -> Rendered { png, title, text, links, ... }
src/main.rs    CLI: fetch | dom | render | version
```

Plain data flows between stages: `Document` → `Style` tree → `Vec<DisplayItem>` + `Vec<LinkRect>` → pixels.
That keeps later stages (CSS cascade, JavaScript, an embedding API, a real window) additive.

## Roadmap

| # | Deliverable | State |
|---|---|---|
| M0 | Workspace, CLI, CI on GitHub Actions | done |
| M1 | Fetch → DOM → block/inline layout → PNG | done |
| M2 | CSS: selectors, cascade, colours, backgrounds, borders, spacing, tables | next |
| M3 | JavaScript (QuickJS), DOM bindings, events, fetch, forms, storage | planned |
| M4 | Engine API + session semantics: views, history, cookies/cache, freeze/discard, memory accounting | planned |
| M5 | Ad/tracker filter engine (host list + EasyList network/cosmetic rules) | planned |
| M6 | Extension runtime: manifests, content scripts, `chrome.*` APIs, DNR | planned |
| M7 | Native viewer window, input, scrolling, devtools | planned |

Details and rationale are in [`docs/decisions.md`](docs/decisions.md); the contract the browser shell will use
is sketched in [`docs/engine-api.md`](docs/engine-api.md).

## License

MIT OR Apache-2.0
