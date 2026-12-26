# Lean Engine — Agent Handoff (current `main`)

> Self-contained handoff for the next agent working on **Lean** / `lean-engine`.
> Source of truth is the code and green CI; several older docs contain stale M5
> claims (see "Stale docs" below).

## 1. Mission and verified state

- Repo: `https://github.com/lizpublicmaill-coder/lean-engine`
- Branch: `main`
- Last verified commit: `1d75dc5` (`test(psl): fix expected eTLD+1 for www.<public-suffix>`)
- CI: **success**, run `51906127577` (`windows-latest`)
  - Release build, 122 tests, CLI `version`, fixture rendering, and artifact upload all passed.
  - Test breakdown: 17 lib unit tests + 31 CSS + 10 engine + 33 JS + 20 session + 11 viewer.
- `lean-engine` is a from-scratch lightweight browser engine in Rust:
  **fetch → HTML parse → DOM → QuickJS JS → style/cascade → layout → paint → PNG**.
- The app layer consumes the long-lived `Engine → Session → View` API and supplies
  native UI/OS integration (window, input, event loop, dialogs, etc.).

### Hard constraints

1. **Engine-owned implementation.** This is not Blink/Gecko/WebView2/Servo/Electron/CEF.
   Keep the one-shot `render_*` API thin; put browser semantics in the engine, not the shell.
2. **No secrets in files, URLs, commits, or logs.** Never write a PAT/token into this repo.
   If authentication is needed, use transient process-level credentials only.
3. **Local Rust compilation is unavailable on the dev machine** (no MSVC `link.exe`).
   GitHub Actions is the only Rust build/test verification. Locally you can run:
   - `node --check src/js/prelude.js`
   - `rustfmt --edition 2021 <changed .rs files>`
   - `git diff --check`
4. **Do not mark work done without a green CI run and a proving test.**
   Push to `main` (CI runs automatically) or dispatch `.github/workflows/ci.yml`,
   wait for `completed/success`, and verify the relevant tests in the logs.
5. **Keep existing behavior and tests passing.** Current green baseline is **122 tests**.
6. **Be honest about gaps.** Do not fake architectural features with stubs that lie;
   implement the largest verifiable slice and document the rest.

## 2. Build, test, and CI

CI workflow: `.github/workflows/ci.yml` on `windows-latest`

```text
cargo build --release --locked
cargo test --release --locked --no-fail-fast
./target/release/lean-engine.exe version
# render fixture pages to out/*.png
# upload rendered pages + Windows executable artifacts
```

- Trigger: push to `main`, pull requests, or `workflow_dispatch`.
- Useful local checks:

```powershell
node --check src/js/prelude.js
rustfmt --edition 2021 src\session.rs src\cookies.rs
git diff --check
```

- `cargo check` locally still tries to link build-script/proc-macro crates and fails
  because `link.exe` is missing; do not treat that as a code failure.
- The old local JS prelude mock harness is gone. Do not claim its old
  `PASS: 714, FAIL: 0` result. Use `node --check` plus Rust integration tests.
- Test files:
  - `tests/session.rs` — Engine/Session/View behavior, local TCP `TestServer` style.
  - `tests/js.rs` — one-shot JS/DOM/fetch/time-limit behavior.
  - `tests/css.rs`, `tests/engine.rs`, `tests/viewer.rs` — style/layout/render/viewer.
  - Unit tests live in `src/*.rs` (cookies, cache, net, psl, css, etc.).

## 3. Source map

| Path | Responsibility |
|---|---|
| `src/session.rs` | `Engine`, `Session`, `View`, events, history, load lifecycle, input dispatch, timers, `pending_timers`, `set_bounds`/viewport sync, crash isolation, cookies/cache wiring |
| `src/js/prelude.js` | In-page browser JS environment: DOM wrappers/events, forms, timers, storage, fetch, `location`/`history`, `matchMedia`, `__leanRuntime` trusted hooks |
| `src/js/native.rs` | `RuntimeHooks`, `JsState`, native `__lean` bridge (DOM, fetch, cookies, storage, history, etc.) |
| `src/js/mod.rs` | `JsRuntime` (`tick`, `call_runtime`, interrupt deadline, pending timer queries, `stop_requested`), `start_document`, one-shot `run_document` |
| `src/js/fragment.rs` | Pure DOM mutation/query/serialization helpers |
| `src/cache.rs` | Per-session fresh-only `HttpCache`, `SessionNet` (`fetch`, `post`, context-aware variants) |
| `src/cookies.rs` | RFC 6265-style `CookieJar`, SameSite/prefix/security rules, request headers, `document.cookie` |
| `src/psl.rs` + `src/public_suffix_list.dat` | Embedded Public Suffix List parser/algorithm with IDNA normalization (exact/wildcard/exception rules) |
| `src/net.rs` | HTTP(S)/file fetching; `resolve` scheme gating; resource loading; fetch with headers |
| `src/dom.rs` | HTML parse via html5ever into RcDom; DOM helpers |
| `src/css.rs`, `src/selector.rs`, `src/style.rs`, `src/colors.rs` | CSS parsing, selectors/specificity, UA defaults/cascade, computed styles |
| `src/layout.rs` | Block/inline layout, inline-blocks, images, form-control boxes, link rects/hit boxes/display list |
| `src/paint.rs`, `src/text.rs` | Software RGBA canvas/PNG encoding; font measurement/glyph cache |
| `src/engine.rs` | One-shot `render_source` / `render_url` / `render_file` wrappers |
| `src/viewer.rs`, `src/viewer_win32.rs` | Reference Win32 shell/viewer built on `Engine`/`Session`/`View` |
| `src/main.rs` | CLI: `fetch`, `dom`, `render`, `view`, `version` |
| `src/lib.rs` | Public module exports |

Authoritative integration references:
- `docs/m4-engine-api.md` — `Engine`/`Session`/`View` contract.
- `docs/shell-integration.md` — shell patterns (pixels, threading/events, input, crash isolation, etc.).

## 4. Public API snapshot

One-shot rendering:
- `render_file`, `render_source`, `render_url`, `RenderOptions`, `Rendered`, `LinkRect`.

Long-lived API:
- `Engine`: `new(EngineConfig)`, `session(name)`, `view(id)`, `views()`, `view_ids()`,
  `poll_events()`, `close_view(id)`.
- `Session`: `name()`, `create_view(ViewOptions)`, `view_count()`, shared cookie jar/cache/storage.
- `View`: `navigate`, `load_html`, `back`, `forward`, `reload`, `stop`,
  `history`, `history_index`, `restore_history`, `discard`, `restore`,
  `is_discarded`, `freeze`, `resume`, `is_frozen`, `set_bounds`, `bounds`,
  `set_visible`, `is_visible`, `focus`, `blur`, `is_focused`, `url`, `title`,
  `favicon_url`, `status`, `scroll_y`, `document_height`, `set_scroll`,
  `scroll_by`, `snapshot`, `capture_png`, `rendered`, `advance_time`,
  `pending_timers`, `memory_usage`, `has_unsaved_input`,
  `mouse_move`, `mouse_down`, `mouse_up`, `click`, `key_down`, `input_text`.
- `EngineEvent`: `Loading { view, state }`, `UrlChanged { view, url, can_go_back, can_go_forward }`,
  `TitleChanged { view, title }`, `FaviconChanged { view, url }`, `Crashed { view, reason }`.
- `ViewOptions::default()` is `1280x800`; dimensions clamp to `1..=8192`.
- `EngineConfig` defaults: 16 MiB document cap, 2 MiB script/fetch cap,
  64 MiB JS heap per view, 16 MiB session HTTP cache.

Handles are cheap cloneable `Rc`/`RefCell` wrappers and are **single-threaded**.

## 5. Implemented behavior and security invariants (verified by current tests)

### Core engine / JS
- Inline and external scripts, document-order execution, per-view live QuickJS runtime.
- DOM traversal/mutation, attributes/classes/styles, `querySelector(All)`,
  `innerHTML`/`outerHTML`/`textContent`, events (capture/bubble/cancel), custom events.
- Forms: input/textarea/select/option/button/form, `.value`/`.checked`/`.selectedIndex`,
  `form.elements`, submit/requestSubmit/reset, GET and URL-encoded POST, contentEditable,
  caret/selection editing.
- Timers on a virtual clock, `requestAnimationFrame`, `queueMicrotask`,
  `View::advance_time(ms)` (capped per call), storage (`localStorage` per session+origin,
  `sessionStorage` per view), `location`/`history`, `fetch()`, console/dialog recording.
- Endless scripts interrupted by the QuickJS time limit (2000 ms).
- Crash isolation: runtime creation failure emits `Crashed { reason }` and still renders HTML.
- `file:`/web security: web (`http`/`https`) documents cannot read or navigate to `file:`
  URLs (fetch, scripts, stylesheets, images, links, script-initiated top-level navigation).
  `file:` documents may load local files. External-script blocking preserves the specific
  `"file: URLs are blocked for web pages"` error.

### Cookies (hardened)
- Full Public Suffix List in `src/public_suffix_list.dat`, parsed by `src/psl.rs`
  (exact, `*.wildcard`, `!exception`, implicit `*` fallback; case/trailing-dot normalization).
- IDNA normalization: PSL rules, Unicode hosts, and Unicode `Domain=` attributes are
  converted via `idna::domain_to_ascii` (A-label/punycode), so IDN suffixes and cookies work.
- Reject `Domain` attributes targeting a public suffix (`com`, `co.uk`, `github.io`, IDN
  equivalents); IP hosts ignore `Domain` and remain host-only.
- Reject control characters in cookie names/values.
- `Secure` cookies only accepted from `https:`/`wss:` origins.
- `SameSite=Strict|Lax|None`, default `Lax`; `SameSite=None` requires `Secure`;
  unknown/duplicate values fall back to `Lax`.
- Cookie prefixes `__Secure-` and `__Host-` enforced.
- Schemeful same-site (`http://example.com` differs from `https://example.com`).
- `CookieJar::header_for_request(url, include_http_only, initiator_site, top_level)`
  applies SameSite rules. Context is threaded through:
  main GET/POST navigations (top-level), JS `fetch`/external scripts (subresource),
  CSS/image subresources (document site). `document.cookie` getter is not filtered.

### Cache (hardened)
- Only fresh responses are served; only `200` responses are stored; `Set-Cookie` or
  sent cookies bypass/avoid caching; POST responses are never cached.
- Only `max-age` is honored for freshness in this private per-session cache;
  `s-maxage` (shared caches only) is ignored.
- Session-scoped cache, 16 MiB default cap.

### URL / navigation safety
- `net::resolve` strips control characters before scheme checks, allows only
  `http`/`https`/`file`, blocks `javascript:`, `vbscript:`, `mailto:`, `tel:`, `data:`,
  `blob:`, `about:`, and only resolves `file:` from a `file:` base.
- Script-initiated top-level navigation from web pages cannot target `file:` URLs.

### Viewport / media queries
- `src/js/prelude.js` exposes `window.innerWidth/innerHeight/outerWidth/outerHeight`
  and `window.matchMedia(query)` backed by live `__lean.viewportWidth/Height`.
- Query parser supports `(min|max)-(width|height): Npx`, orientation portrait/landscape,
  comma-separated lists, `not`, and `and`-style requirement checks.
- `View::set_bounds` clamps dimensions, updates JS viewport via
  `__leanRuntime.setViewport(w, h)`, relayouts/repaints on size change.
- **Limitation:** `matchMedia(...).addEventListener('change', ...)` and `onchange` are
  currently no-op stubs; change events are not yet dispatched on resize.

### Pending timers
- `L.pendingTimers()` / `L.nextTimerInMs()` exist in prelude.
- `JsRuntime::pending_timer_count()` / `next_timer_in_ms()` are internal helpers.
- `View::pending_timers() -> (usize, u32)` returns `(0, u32::MAX)` when no runtime or
  nothing pending, else `(count, ms_until_next)`.
- **Gap:** there is currently no dedicated integration test for `pending_timers`; add one
  when touching this area.

### Form-control rendering
- Inputs/buttons/selects/textareas render as inline-block boxes with background, text
  inside the box (button from child text, select from selected option, input from
  `value`/default submit labels), and a 1px caret for text controls.

## 6. Known gaps / verified source reality (read before planning)

These are **not implemented in current source**, even if older docs claim they are:

- **`beforeunload` event:** no implementation found in `prelude.js`/Rust. Navigation does
  not dispatch a cancelable `beforeunload`.
- **`window.open`:** no implementation / no `OpenWindow` nav request or window-opened event.
- **`View::stop()`:** hardcoded no-op returning `false` (loads are synchronous).
  - `L.stopRequested = false` exists in prelude and `JsRuntime::stop_requested()` reads it,
    but it is a private helper not wired to an `Engine`/`View` API or setter.
- **`matchMedia` change listeners:** no-op (see above).
- **Tier 2 shell-bridge features absent:** file uploads (`input.files`), clipboard APIs,
  downloads / `EngineEvent::Download`, permission prompts, `<select multiple>` value lists,
  IME composition events, DPR/device-pixel buffers.
- **Async/threaded loading, per-view process isolation, OS wakeup callbacks:** not present;
  loads and `fetch` are synchronous, views share an in-process `Rc<RefCell>` session.
- **No full per-view panic containment** yet; JS faults are contained, Rust panics are not
  converted to `Crashed`.
- **Public suffix coverage:** PSL is embedded at build time; update the `.dat` file if
  refreshing the list. IDNA uses UTS #46 via `idna::domain_to_ascii`; unusual invalid
  Unicode host input falls back to the original string.

### Stale docs to correct when relevant

- `docs/m4-engine-api.md` still says there is no `pending_timers` query and lists
  `beforeunload` etc. as not implemented (the latter is still true; the former is now stale).
- `docs/project-update.md` and `m5-progress-summary.md` claim `beforeunload`, `window.open`,
  and stop-flag wiring that are **not present in source**. Do not rely on them; fix them
  when doing the corresponding work.
- `PROJECT_HANDOFF.md` still describes old branch state (`main` at M3, M4 on a side branch).
  Current reality: everything is on `main` at `1d75dc5`.
- `docs/shell-integration.md` mixes older M4 gaps with newer claims; verify against code.

## 7. Recommended next work (in order)

1. **Add tests for already-present M5 slices and fix any failures**
   - `pending_timers` after scheduling a timer and after advancing time.
   - `matchMedia` at two viewport widths after `set_bounds`.
   - Viewport getters (`innerWidth` etc.) before/after resize.
2. **Finish `matchMedia` change events**
   - Track created `MediaQueryList` objects in prelude; on `__leanRuntime.setViewport`,
     re-evaluate and dispatch `change` events (and `onchange`) when `matches` flips.
   - Add an integration test: 400 wide → false; `set_bounds` to 800 → true + listener fires.
3. **Wire stopping honestly**
   - Either make `stop()` set/propagate a real cancellation flag for any future async work
     and expose it correctly, or keep the documented no-op and remove misleading dead code.
   - Decide how `L.stopRequested` is set/read; add tests if exposed.
4. **Implement `beforeunload`**
   - Dispatch cancelable `beforeunload` on JS-initiated top-level navigations (link clicks,
     `location.*`, form submits as appropriate); support `returnValue`/`preventDefault`.
   - If canceled, do not navigate and surface an event the shell can use for a confirm UI.
   - Add a test that a listener can block navigation.
5. **Implement `window.open`**
   - Add a `NavRequest::OpenWindow` path; create a new live view; block web→`file:` opens.
   - Surface child view ids to the shell/JS and test file-page vs web-page behavior.
6. **Tier 2 bridges only with shell integration**
   - Add JS surface + native hooks + shell-facing methods for uploads, clipboard, downloads,
     permissions, `<select multiple>`, IME, DPR. Keep OS work in the shell.
7. **Documentation truth pass**
   - Update the stale docs above to match verified source and CI.

## 8. Working protocol for every change

1. Inspect current source and tests; do not trust stale docs.
2. Make surgical changes. Preserve one-shot API thinness and security invariants.
3. Run local checks:
   - `node --check src/js/prelude.js`
   - `rustfmt --edition 2021 <changed .rs files>`
   - `git diff --check`
4. Add/adjust a Rust integration or unit test that proves the behavior.
5. Commit to `main` with a clear message; push (CI triggers automatically).
6. Poll the Actions run until `completed/success`; on failure, inspect logs
   (`/actions/runs/<id>/logs` zip), fix, and repeat.
7. Verify the specific new test names passed in `Run tests` logs and that the exe
   artifact was uploaded.
8. Update docs only for work that is actually verified.

### Windows/PowerShell notes

- Use `;` and separate commands; do not rely on `&&` / `||`.
- `Select-String`, `Get-Content`, `Get-ChildItem` are available; there is no Unix `head`/`grep`.
- `git show main:src/js/mod.rs` needs forward slashes.
- CRLF warnings from git on changed files are benign.
- Do not redirect through `/tmp`; use a temp directory under
  `C:\Users\ASUS\AppData\Local\Temp\...` if needed.

## 9. First concrete step for the app agent

Start by reading `src/session.rs` (public `Engine`/`Session`/`View` surface and tests in
`tests/session.rs`) and `docs/m4-engine-api.md`. Then implement item 1–2 above
(tests for `pending_timers`/`matchMedia` and real `change` events) and get a green CI run
before moving to `beforeunload`/`window.open`.
