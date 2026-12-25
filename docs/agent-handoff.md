# lean-engine — M5 handoff prompt (for the app-making agent)

> Copy everything below the rule into the app-making agent's prompt. It is
> self-contained: context, hard rules, verified state, and a precise per-item
> spec for the remaining work, plus the verification protocol.

---

## Mission

You are continuing **lean-engine**, a from-scratch lightweight browser engine in
Rust (GitHub `lizpublicmaill-coder/lean-engine`). M4 (Engine API + session
semantics) is **done and CI-green** on branch **`m4-engine-api`**. Your job is to
**finish the remaining documented M5 gaps** listed below, in tier order, without
breaking what already works. Work on `m4-engine-api` (do **not** touch `main`,
which stays at M0–M3). Keep the engine-only, one-shot `render_*` API thin.

## Hard rules (do not violate)

1. **Branch discipline:** commit to `m4-engine-api` only. Never push to `main`.
   Never commit, merge, or write the PAT/secret into any file, URL, or commit.
2. **Local verification is limited:** there is no MSVC linker here, so Rust
   compile/link is **only** verified by GitHub Actions. You **can** run
   locally: `node --check src/js/prelude.js`, the prelude harness, and
   `rustfmt --edition 2021 <changed .rs>`. Assume any Rust API change can have a
   small compile bug; keep Rust edits surgical and review types carefully.
3. **CI must stay green and upload `target/release/lean-engine.exe`.** After
   each tier, run CI (dispatch `m4-engine-api`) and get `success` before moving on.
4. **Never regress the existing tests:** the Rust integration suites
   (`tests/session.rs`, `tests/viewer.rs`, and the lib tests) plus the
   prelude harness must keep passing. The harness baseline is **PASS: 714, FAIL: 0**.
5. **Keep the security model:** `http/https` pages cannot read `file:` URLs
   (scripts, `fetch`, images, stylesheets, redirects, **and** top-level link
   navigation). `file:` pages may navigate to `file:` files.
6. **Don't fake architectural items.** If a gap is genuinely architectural
   (async event loop, per-view process isolation), implement the *practical,
   verifiable slice* and document the rest honestly instead of a stub that lies.

## Verified state at handoff

- Branch `m4-engine-api`, CI **success** (last run on the M4 gap-closing pass).
- `Engine → Session → View` live API; events via `Engine::poll_events()`.
- Cookies + fresh-only HTTP cache on main docs, scripts, `fetch` **and**
  CSS/image subresources; `file:` subresource block; `POST` forms (urlencoded,
  `Set-Cookie` applied, never cached).
- Caret/selection editing on text controls (`selectionStart/End`,
  `setSelectionRange`, `select`, `setRangeText`, Arrow/Home/End/Backspace/Delete/Up-Down).
- Native `ViewerModel` + Win32 window backed by `Engine`/`View` (live 16 ms timer
  → `advance_time`, keyboard/text input, link clicks incl. `file:` links).
- Prelude: `resolveURLRef` fixed (absolute `//`, absolute-path query/fragment).
- Pre-existing viewer tests: 11/11; session tests pass (incl. subresource/POST/file-block).

## Repo map (key files)

- `src/session.rs` — `Engine`/`Session`/`View`, `NavRequest` application,
  `stop()` (line ~1522), `advance_time`/`advance_inner`, `set_scroll`, `click`.
- `src/js/mod.rs` — `JsRuntime`: `call_runtime(method,args)` (return ignored),
  `tick(ms)` (reads a return). JS↔Rust value reads use `ctx.eval::<T,_>`.
- `src/js/native.rs` — `NavRequest` enum + native `L.*` registrations
  (`navigate`, `navigatePost`, `reloadPage`, `history*`, `fetch`, `cookie*`,
  `storage*`, `dialog`, `log`, …). Add new natives here.
- `src/js/prelude.js` — browser JS env: timers (`clock`, `timers` Map,
  `drainTimers`, `L.tick` @ ~3297), `__leanRuntime` host hooks (~3324),
  `defaultClick` (~2298), `resolveURLRef` (~1643), `parseURLParts` (~1567),
  `composeParts` (~1721), `currentLocationHref`.
- `src/viewer.rs` / `src/viewer_win32.rs` — interactive viewer (now live-engine).
- `tests/session.rs`, `tests/viewer.rs` — integration tests (local TCP test server).
- `docs/m4-engine-api.md` (authoritative contract), `docs/shell-integration.md`.

## Verification protocol (for every item)

1. `node --check src/js/prelude.js` → exit 0.
2. Prepend a focused case to the harness `tests.js` and run `node run.js`
   → still `PASS: N, FAIL: 0` (N ≥ 714).
3. `rustfmt --edition 2021` on changed `.rs`.
4. Add a Rust integration test where the behavior is observable from the
   engine API (mirror the `tests/session.rs` local-`TestServer` style).
5. Commit to `m4-engine-api` (author `lean-engine <lean-engine@users.noreply.github.com>`).
6. Dispatch CI for `m4-engine-api`, poll to `success`, confirm the exe artifact
   is uploaded and all test suites pass.
7. Update `docs/m4-engine-api.md` + `docs/shell-integration.md` +
   `PROJECT_HANDOFF.md` so the limitation is removed and the behavior is documented.

---

## TIER 1 — practical, self-contained (do first)

### 1. `pending_timers` query (adaptive timer cadence)
**Goal:** let a shell drive `advance_time` without a blind 16 ms cadence.
- **JS** (`prelude.js`): add `L.pendingTimers` returning a single encodable
  value. Recommended: return `count` if pending, else `-1`, plus a separate
  `L.nextTimerInMs` returning ms until the next due timer (`-1` if none).
  Derive both from the `timers` Map + `clock` (skip `cancelled`).
- **Rust** (`src/js/mod.rs` + `src/session.rs`): add
  `JsRuntime::pending_timers() -> (usize, u64)` that `eval`s the JS helpers and
  reads them back (mirror how `tick` reads `i32`; use `i32` for count and
  `nextInMs`, combine). Expose `View::pending_timers() -> (usize, u64)`
  (`(0, u64::MAX)` when no runtime or nothing pending).
- **Doc:** "shell may call `View::pending_timers()` to size its `advance_time`
  step; `(0, _)` means sleep/stop polling."
- **Test:** page with `setTimeout(...,50)`; `advance_time(30)` →
  `pending_timers() == (1, 20)`; `advance_time(50)` → `(0, u64::MAX)`.

### 2. `beforeunload` (event; shell honors cancel)
**Goal:** page scripts can react to top-level navigation.
- **JS** (`prelude.js`): before a JS-initiated top-level navigation
  (`defaultClick` link path, `location.href/assign/replace` setters, and the
  `L.navigate`/`navigatePost` entry points), dispatch a **cancelable**
  `beforeunload` on `window` with `returnValue` support. If the handler calls
  `event.preventDefault()` or sets `returnValue`, mark navigation cancelled.
- **Rust**: add `NavRequest::Navigate`/`NavigatePost` handling that checks the
  cancellation flag (JS sets a `JsState` field after the event) and, when
  cancelled, does **not** navigate (emit an `EngineEvent` so the shell can
  surface a confirm). Keep `reload`/hash nav firing `beforeunload` too.
- **Doc:** "shell must honor a cancelled `beforeunload`; a native confirm UI is
  a separate, optional feature."
- **Test:** page adds a `beforeunload` listener that `preventDefault()`s;
  clicking a link does not change URL/title; without the listener it navigates.

### 3. `window.open`
**Goal:** `window.open(url, target, features)` returns a live second view.
- **Rust**: add `NavRequest::OpenWindow { url: String }`. On application,
  `Session::create_view(ViewOptions)` + `navigate(url)`, capture the new
  `ViewId`; store it in `JsState` so the JS call can read it back (or return via
  a new `JsRuntime::open_window()->Option<ViewId>`). Expose on the owning
  `Engine` so a shell can enumerate child views.
- **JS** (`prelude.js`): implement `window.open`: blank/url → `L.openWindow`
  native → wrap the returned id in a minimal detached `window` object (or return
  `null` with a documented "windows are shell-managed" note if wrapping is out
  of scope — but **do** expose the new view to the shell).
- **Security:** a web (`http(s)`) `window.open` to `file:` must be blocked.
- **Test:** `window.open` from a `file:` page produces a second view that the
  shell can reach via `Engine`; a web page cannot `window.open` a `file:` URL.

### 4. `matchMedia` (minimal CSS media queries for scripts)
**Goal:** `window.matchMedia("(min-width: 600px)")` → `MediaQueryList.matches`.
- **JS** (`prelude.js`): expose `window.matchMedia(query)` returning a
  `MediaQueryList`-shaped object with `matches`, `media`, and
  `addEventListener('change')` (no-op or driven by resize).
- **Rust/engine**: evaluate a **minimal** set against the current viewport
  width: `(min-width: Npx)`, `(max-width: Npx)`, `(orientation: portrait|landscape)`,
  and comma/`and`/`not` composition. Drive `change` on `set_bounds`.
- **Test:** viewport 400 wide → `matchMedia("(min-width: 600px)").matches` is
  `false`; after `set_bounds` to 800 it is `true` and a `change` listener fires.

## TIER 2 — needs shell/native integration (JS bridge + one native call each)

For each, add the JS API **and** the native `L.*` hook **and** a shell-facing
`Engine`/`Session`/`View` method; keep the engine from doing OS work itself.

- **File uploads**: `View::set_file_input(view, node, &[(name, path)])`; the
  shell supplies local paths; `<input type=file>` `FileList` reflects them.
- **Clipboard**: `L.clipboardRead`/`L.clipboardWrite` natives; shell implements
  the OS clipboard; `navigator.clipboard.readText/writeText` surface to JS.
- **Downloads**: `<a download>` + `URL.createObjectURL` → `Engine` event
  `Download { url, filename, bytes }` the shell persists.
- **Permission prompts**: `navigator.permissions.query` → `Engine` event the
  shell resolves; store the decision per origin.
- **`<select multiple>`**: multi-value `value`/`selected` arrays on `<select
  multiple>`; form encoding joins with `&name=v1&name=v2`.
- **IME composition**: `compositionstart`/`compositionupdate`/`compositionend`
  events fed by `View::input_text`/`key_down`; keep plain-insert fallback.

## TIER 3 — architectural (implement the practical slice; document the rest)

- **Async load / OS wakeup / `stop()`**: today nav+`fetch` are synchronous and
  `stop()` is a no-op. Practical slice: make `stop()` actually mark an
  in-flight main-document fetch as aborted and skip its commit; document that
  true background-threaded loading + OS waker callback is a larger M5 effort.
  Add a `pending_timers`/`has_pending` shell query so a shell can stop polling.
- **Per-view isolation / sandboxing**: JS faults are contained per view
  (`Crashed` event), but a Rust panic unwinds the whole process. Practical
  slice: wrap per-view JS evaluation in `std::panic::catch_unwind` and convert
  a Rust panic to a `Crashed { reason }` instead of unwinding; document that
  per-view **processes** are blocked by `Rc<RefCell>` in-memory session state.
- **DPR / device-pixel buffers**: CSS pixels only today. Practical slice: add
  `RenderOptions.dpr` (or `EngineConfig`) so `rgba`/`bgra` scale to device
  pixels; document device-pixel *text* rendering as future work.

## Definition of done

- Each TIER 1 item: API implemented, tested in Rust integration suite + harness
  case, docs updated, **CI green on `m4-engine-api`** with the exe artifact.
- TIER 2/3: at minimum the JS surface + native hook + a documented
  shell-facing method; the parts that need OS/shell implementation are
  documented as "shell provides X" rather than left silently unimplemented.
- `docs/m4-engine-api.md` "Known limitations" and `PROJECT_HANDOFF.md` reflect
  exactly what is now done vs. still open. No secret in any file/URL/commit.

## First concrete step

Implement **`pending_timers`** (item 1) end-to-end, get it CI-green, then
proceed in order. If you hit a wall on a TIER 3 architectural item, implement
the largest honest slice, document the remainder, and move on.
