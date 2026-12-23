# Decisions

Short architecture decision records. Newest last.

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
the tag in `style.rs`. `<style>` and `style=""` are ignored until M2, when the cascade replaces this.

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
