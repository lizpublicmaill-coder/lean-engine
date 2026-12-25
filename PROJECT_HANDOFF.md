# Lean Engine — Project Handoff (for the app agent)

This file is a handoff for the agent building the **Lean** app. It describes what `lean-engine` is today, how it is built/tested, what APIs exist, and what the integration-facing work (M4) delivers.

## 1) What this is

`lean-engine` is a lightweight, from-scratch browser engine written in Rust.

Pipeline: **fetch → HTML parse → DOM → JS (QuickJS) → style/cascade → layout → paint → PNG**.
The long-lived M4 API additionally keeps the DOM + QuickJS runtime alive per view and applies input/timers/navigation incrementally.

- Repo: `https://github.com/lizpublicmaill-coder/lean-engine`
- `main` is at M3 (`43383a7`, CI green).
- M4 work is on branch **`m4-engine-api`** (not yet merged into `main`).
- License: MIT OR Apache-2.0 (`Cargo.toml`)
- Platform focus: Windows first (CI is `windows-latest`), but the core render pipeline is portable Rust.

**Hard constraint:** this is *not* Blink/Gecko/WebView2/Servo/Electron/CEF. Rendering/layout/style/JS bindings are engine-owned. QuickJS is embedded via `rquickjs` 0.15.

## 2) Current status (important)

- **M0–M3 are done and green on `main`.**
- **M4 (Engine API + session semantics) is implemented on branch `m4-engine-api` and CI-verified.**
  - Code commit verified: `6a8df05` (CI run `51723108169`, job `completed/success`): release build, all tests, CLI `version`, fixture PNG renders and both artifact uploads succeeded.
  - Test result: **111 tests, 0 failed** across lib + `tests/*` (includes 17 new `tests/session.rs` tests and 3 new security/time-limit tests in `tests/js.rs`).
  - Artifacts on that run: `lean-engine-windows` (`target/release/lean-engine.exe`) and `render-out` (fixture PNGs).
  - CI trigger: workflow `.github/workflows/ci.yml` runs on push to `main`, PRs and `workflow_dispatch` (dispatch with `ref: m4-engine-api` for branch runs). `cargo test --release --locked --no-fail-fast`.
- The branch is **not merged** to `main`; merge/PR is a pending decision for the repo owner.
- `docs/m4-engine-api.md` is the authoritative API contract; `docs/shell-integration.md` documents shell integration (pixels, threading, events/timers, input, navigation, crash isolation, sandbox blockers).

## 3) How to build / test (CI-driven)

Development is intentionally done on GitHub Actions (the dev machine has no MSVC linker).

- Workflow: `.github/workflows/ci.yml`.
- Runner: `windows-latest`.
- CI does: `cargo build --release --locked` → `cargo test --release --locked --no-fail-fast` → `lean-engine.exe version` → renders fixture pages to PNG → (non-blocking) renders `example.com` / `wikipedia.org` / `google.com` → uploads `render-out` and `lean-engine-windows` artifacts.
- Build/test locally (only where toolchain works): `cargo build --release` / `cargo test`.
- Useful local checks without linking: `rustfmt --edition 2021 <files>`, `node --check src/js/prelude.js`, and the JS prelude mock harness (not in this repo).

CLI (from `src/main.rs`):
```text
lean-engine fetch  <url> [--max-bytes N]
lean-engine dom    <url|file> [--text]
lean-engine render <url|file> --out out.png [--width N] [--height N] [--scroll N]
lean-engine view   <url|file> [--width N] [--height N]   (Windows, native window)
lean-engine version
```

## 4) Architecture (current code on `m4-engine-api`)

`Document` (html5ever RcDom) → JS mutates DOM (`src/js`) → style/cascade (`src/style.rs` + `css.rs` + `selector.rs`) → layout (`Vec<DisplayItem>` + `Vec<LinkRect>` + `Vec<HitBox>`) → paint (`src/paint.rs`) → PNG/RGBA.

Key modules:
- `src/session.rs` — **M4 Engine/Session/View**: registry, event queue, navigation/history, lifecycle (freeze/discard/restore), loading/error pages, cookies + cache + storage wiring, input dispatch into live JS, snapshot/capture, memory accounting.
- `src/cache.rs` — per-session fresh-only HTTP cache (`HttpCache`).
- `src/cookies.rs` — per-session cookie jar (`CookieJar`): parsing, matching, `document.cookie` rules, HttpOnly.
- `src/net.rs` — HTTP(S) GET via `ureq` (rustls) + file loading; `fetch_with_headers` (request headers, capped body, final URL, response headers).
- `src/dom.rs` — parse HTML with `html5ever` into `markup5ever_rcdom::RcDom`; helpers (`title`, `text_content`, `find_first`, attr access).
- `src/css.rs` / `src/selector.rs` / `src/colors.rs` — CSS tokenizer/parser, selector matching/specificity, color parsing.
- `src/style.rs` — UA defaults + cascade + computed style (`StyleEngine` / `compute_style`).
- `src/layout.rs` — block/inline layout, line wrapping, inline-blocks, replaced images/form placeholders, link rects, display list, `HitBox` records for DOM hit testing.
- `src/paint.rs` — software RGBA canvas, glyph raster/blend, image draw, PNG encode.
- `src/text.rs` — font loading (`fontdue`), measurement, fallback/glyph cache.
- `src/js/` — JavaScript:
  - `mod.rs`: `ScriptOutput`, `start_document` (live runtime path returning `(ScriptOutput, Option<JsRuntime>, Option<crash reason>)`), `run_document(&Document)` (one-shot wrapper), `JsRuntime` (`state`, `tick`, `call_runtime`, `memory_usage`), time-limit interrupt handler.
  - `native.rs`: `JsState` + `__lean` native bridge (DOM ops, storage, fetch with cookies/cache, dialogs, console, cookie/state/history natives), hooks into session state.
  - `prelude.js`: browser JS environment (Event/DOM wrappers, form controls, timers, storage, fetch, location/history, focus, `__leanRuntime` trusted input entry points).
  - `fragment.rs`: pure DOM mutation/serialization/query helpers for the RcDom tree.
- `src/engine.rs` — one-shot `render_source` / `render_url` / `render_file` returning `Rendered`; thin wrappers over the same primitives.
- `src/viewer.rs` / `src/viewer_win32.rs` — interactive viewer model + Win32 window, now backed by `Engine`/`Session`/`View` (history, scroll, link clicks, resize, live timers/animations via a 16 ms `WM_TIMER` → `advance_time`, keyboard/text input). One-shot `render_*` unchanged.
- `src/main.rs` — CLI.

Docs:
- `README.md` — status, support/limits, usage.
- `docs/decisions.md` — architecture decisions (D1–D15).
- `docs/engine-api.md` — original M4 API sketch (superseded in detail by `docs/m4-engine-api.md`).
- `docs/m3-js-contract.md` — M3 JS runtime/bridge contract.
- `docs/m4-engine-api.md` — **M4 contract/spec** (authoritative for the shell API).
- `docs/shell-integration.md` — **shell integration guide**: pixels, threading, events/timers, input, navigation/new windows/downloads/permissions, crash isolation, sandboxing blockers.

## 5) Public Rust API

Exported from `src/lib.rs`:
- One-shot: `render_file`, `render_source`, `render_url`, `RenderOptions`, `Rendered`, `LinkRect`, plus `viewer::run`.
- M4: `Engine`, `EngineConfig`, `EngineEvent`, `HistoryEntry`, `LoadingState`, `Session`, `View`, `ViewId`, `ViewOptions`.
- Re-exported JS types (`pub use js::*`) include `ScriptOutput`, `ScriptLimits`, `JsOptions`, `JsState`, `RuntimeHooks`, `NavRequest`, etc.
- `Rendered` fields: `final_url, title, status, png, rgba, width, height, text, links, document_height, display_items, images_rendered, fonts_loaded, scripts_run, js_errors, console_output, local_storage`.

`Rendered.rgba` is viewport RGBA8 (top-left origin). See `docs/m4-engine-api.md` for all `Engine`/`Session`/`View` methods and event ordering:
`Loading(Started)` → `UrlChanged` → `TitleChanged` (if changed) → `FaviconChanged` (if changed) → `Loading(Stopped)`; `Crashed { reason }` after `UrlChanged` when runtime creation fails.

## 6) JavaScript — what works

- Scripts run once at load time, in document order; runtime is kept alive per M4 view so timers, input events, DOM events and queued JS navigation mutate the displayed page.
- Inline `<script>` and external `<script src>` (http/https/file, resolved against document URL / `<base>`). `nomodule` and non-JS `type` skipped.
- DOM: `document`/`window`, node traversal/mutation, attributes/classes/styles (inline), `querySelector(All)`, `matches/closest`, `innerHTML`/`outerHTML`/`textContent`, `createElement/Text/Comment`, events (`addEventListener`/`dispatchEvent`, bubbling/capture, inline `on*`), `CustomEvent`, `MouseEvent`/`KeyboardEvent`/`InputEvent`/`FocusEvent`.
- Form controls: `HTMLInputElement`, `HTMLTextAreaElement`, `HTMLSelectElement`, `HTMLOptionElement`, `HTMLButtonElement`, `HTMLFormElement`, `HTMLAnchorElement`; `value`/`checked`/`selectedIndex`, `form.elements`, `submit()`/`requestSubmit()`/`reset()`, GET submission, `contentEditable`.
- Timers on a virtual clock; `requestAnimationFrame`/`queueMicrotask`; drain of promise jobs. `View::advance_time(ms)` advances virtual time and runs due timers (cap 256 per call).
- `console.*`, `alert/confirm/prompt` (recorded; confirm=false, prompt=null).
- Storage: `localStorage` shared per session + origin; `sessionStorage` per view (cleared by `discard()`).
- `fetch()` (GET, synchronous under the hood) for http/https/file with session cookies/cache; returns Response-like object with `text()`/`json()`.
- `location`/`history` with working `href/assign/replace/reload/hash`, `history.pushState/replaceState/back/forward/go/length`.
- **Security**: `file:` access from http/https pages (fetch, script src, images, redirects) is blocked; endless scripts are stopped by a 2000 ms QuickJS interrupt time limit. Covered by tests in `tests/js.rs` (`web_page_fetch_cannot_read_local_files`, `web_page_script_src_and_image_cannot_read_local_files`, `endless_script_is_stopped_by_the_time_limit`).

## 7) M4 (Engine API + session semantics) — delivered on `m4-engine-api`

- `Engine` (sessions, views, event queue) → `Session` (cookie jar + HTTP cache + shared localStorage) → `View` (history, document, live QuickJS runtime, layout/paint, input).
- Events: `EngineEvent::{Loading, UrlChanged, TitleChanged, FaviconChanged, Crashed}` via `Engine::poll_events()`; handles are cheap/cloneable `Rc<RefCell>` (single-threaded).
- Lifecycle: `navigate`, `load_html`, `back`/`forward`/`reload`/`stop`, `history`/`history_index`/`restore_history`, `discard`/`restore`/`is_discarded`, `freeze`/`resume`/`is_frozen`, `set_bounds`/`bounds`/`set_visible`, `focus`/`blur`, `set_scroll`/`scroll_by`, `capture_png`/`snapshot`/`rendered`, `advance_time`, `memory_usage`, `has_unsaved_input`.
- Input: `mouse_move`/`mouse_down`/`mouse_up`/`click`, `key_down`, `input_text` (viewport CSS pixels, layout `hits` topmost box, else `<body>`).
- Crash isolation: runtime/context creation failure (e.g. `EngineConfig { js_heap_max: 1, .. }`) emits `Crashed { reason }`; HTML still renders without JS.
- Session semantics: cookies (Set-Cookie/Cookie on main docs, scripts, `fetch` **and CSS/image subresources**; HttpOnly hidden from `document.cookie`), fresh-only HTTP cache (`Cache-Control: max-age`/`Expires`; bypass+cookie rules; `POST` never cached), origin-scoped shared localStorage, per-view sessionStorage. Web pages cannot load `file:` subresources (stylesheets/images) — the same origin gate scripts/`fetch` use.
- **Newly finished this pass**: form `POST` (urlencoded body via `L.navigatePost`/`NavRequest::NavigatePost`/`SessionNet::post`); caret/selection editing on text-like inputs/textareas (`selectionStart`/`End`, `setSelectionRange`, `select`, `setRangeText`, Arrow/Home/End/Backspace/Delete/Enter-newline); subresource cookies + cache + `file:` block; and the native `ViewerModel`/Win32 viewer ported onto `Engine`/`View` (16 ms `WM_TIMER` → `advance_time`, keyboard/text input).

Known M4 limitations / not done yet (documented M5 work):
- Loads and `fetch` are synchronous; no event-loop thread and no OS-level wakeup/callback; shell drives `advance_time`. `stop()` is effectively a no-op returning `false`.
- No `pending_timers` API; the shell (and the native Win32 viewer, which uses a fixed 16 ms timer) chooses its `advance_time` cadence.
- No file uploads, no `<select multiple>` value lists, no IME composition events or clipboard APIs.
- `window.open`, downloads, permission prompts and `beforeunload` dialogs are not implemented.
- Crash isolation is JS-level only (no `catch_unwind` around Rust panics, no per-view process/thread). All views share one OS process; `Rc<RefCell>` and in-memory session state are the blockers for per-view sandbox processes (see `docs/shell-integration.md`).
- No device-pixel/DPR buffers (CSS pixels only).
- Local Windows build without MSVC linker is not possible in this workspace; all Rust compile/test verification is via GitHub Actions.

## 8) Constraints / gotchas

- **Do not build locally unless a linker/toolchain is confirmed; use CI.** The repo is developed by pushing branches and reading GitHub Actions logs/artifacts.
- **Do not commit secrets.** A PAT was used only transiently for git/curl auth during development; never write tokens into files or URLs.
- **Keep changes lightweight/from-scratch.** No browser engine embedding.
- **RcDom/html5ever quirks matter:** nodes are `Rc`-graph (`markup5ever_rcdom`); keep parent/child links consistent when extracting parsed fragment nodes.
- **rquickjs 0.15:** closures take `Ctx<'js>` by value; `ctx.eval` source must be `&str`/`String` (not `&String`); `catch(&ctx)` for exceptions; drain promise jobs explicitly. Avoid holding a `RefCell` borrow across a tail expression that returns a temporary borrowing it (bind the result to a local first).
- **`run_document` / render paths must not panic** on bad JS/HTML/network; errors go into `js_errors`/`ScriptOutput.errors`.
- Test HTTP servers on Windows: accepted sockets from a non-blocking listener can misbehave; tests set the accepted stream to blocking and retry transient `WouldBlock`/`TimedOut` (see `handle_conn` in `tests/session.rs`).
- `L.fireLoad()` runs due timers ≤1000 ms during load; M4 timer tests use delays >1000 ms and drive `advance_time`.
- Git push from this machine uses a transient `http.extraheader` (never persist the token).

## 9) Test/fixture map

- `tests/engine.rs` — render smoke tests (dimensions, png header, title/text, links, image decode).
- `tests/css.rs` — CSS parsing/cascade/layout/paint behavior.
- `tests/js.rs` — M3 JS/runtime/DOM/events/storage/fetch/timers tests + M4 security/time-limit tests + `tests/pages/js.html`.
- `tests/session.rs` — **M4 integration tests** using a local `TcpListener` test server (now parses `method` + request `body`): engine/session/view lifecycle and events, favicon/status, error pages and local paths, history/back/forward/reload/truncation, restore_history/discard/restore/memory, load_html/bounds/capture/snapshot/rendered, scroll clamping, timers/freeze/timer cap/timer-driven navigation, crash isolation, clicks/preventDefault/link navigation, checkbox/label/select, text input/Tab/Enter/form GET submission, contenteditable/unsaved flag, mouse/focus events, cookies/HttpOnly/fetch, HTTP cache/reload/cookie bypass, storage origin scoping, **plus new: subresource (CSS/image) session cookies + cache, web-page `file:` subresource block, and form `POST` submission (urlencoded body, cookies, not cached)**.
- `tests/viewer.rs` — viewer model behavior, now on `Engine`/`View` (history/scroll/resize/click/restore; live frame via `view.rendered()`).
- `tests/pages/` — HTML fixtures (`simple`, `article`, `css`, `image`, `formatting`, `edge`, `js` + assets).

## 10) Suggested next steps

1. Review and merge `m4-engine-api` into `main` (CI push run on `main` then verifies it there).
2. **Done**: ported `ViewerModel` / `viewer_win32` onto `Engine`/`Session`/`View`; finished subresource cookies/cache + `file:` block; form `POST`; caret/selection editing. Remaining M4 gaps: async load/wakeup, `stop()` semantics, downloads/`window.open`, process isolation design (documented as M5).
3. Polish: multi-tab/address-bar viewer shell on top of the ported `ViewerModel`; a `pending_timers` query so the shell can drive `advance_time` without a fixed cadence.
4. Then M5 (ad/tracker filter engine) / M6 (MV3 extensions) / M7 (viewer/devtools polish).

---
*Updated 2026-12-25 — M4 gap-closing pass on branch `m4-engine-api`: native viewer ported onto `Engine`/`View`, subresource session cookies/cache + `file:` block, form `POST`, caret/selection editing. Previous milestone state: CI run `51723884507` on commit `548df30`. Verify against `git log` / CI for the authoritative commit.*
