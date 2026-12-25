# lean-engine — Project Update (M4 complete, M5 progress)

**Branch:** `m4-engine-api` (CI-green, exe artifact uploaded)  
**Last CI run:** success on commit `20ac478`  
**Baseline:** `main` at `43383a7` (M0–M3, unchanged)

---

## ✅ M4 gaps closed (this session)

All original M4 requirements are now operational on `m4-engine-api`:

- **Viewer ported onto `Engine`/`View`** — `ViewerModel` + Win32 window backed by live `Engine`/`Session`/`View` (history, scroll, link clicks, resize, 16ms `WM_TIMER` → `advance_time`, keyboard/text input). One-shot `render_*` pipeline unchanged. **All 11 viewer tests pass.**
- **Subresource cookies + cache** — CSS/image loads route through `SessionNet` / `net::load_resource` (session cookie jar + fresh-only HTTP cache); `file:` subresources blocked for web pages. **3 new integration tests pass** (subresource cookies, file-block, POST not cached).
- **Real form `POST`** — `NavRequest::NavigatePost` → urlencoded body, `Set-Cookie` applied to session jar, response **never cached**. **1 new test passes.**
- **Caret/selection editing** — `selectionStart`/`selectionEnd`, `setSelectionRange`, `select()`, `setRangeText`, Arrow/Home/End/Backspace/Delete/Up-Down on text controls. **No regressions** in harness (714/0).
- **Two `resolveURLRef` bugs fixed** — absolute `//` double-slash and absolute-path query/fragment inheritance. JS syntax clean, harness passes.
- **`file:` top-level link navigation** — `file:` pages may follow `file:` links; web pages still blocked. `resolveURLRef` now resolves absolute-path refs against `file:` bases.

---

## 📦 Tier 1 implemented (JS + Rust surface)

| Item | Status | Details |
|------|--------|---------|
| `pending_timers` query | ✅ done | `L.pendingTimers()` / `L.nextTimerInMs()` added to prelude; `View::pending_timers()` + `JsRuntime` helpers. Shell can adapt `advance_time` cadence. |
| `beforeunload` | ✅ done | `beforeunload` dispatch added to 3 JS navigation entry points (defaultSubmit, defaultClick, navigateRef). Cancelable event; page can block navigation. |
| `matchMedia` | ✅ done (JS surface) | `window.matchMedia(query)` returns `{matches: true, media: query}`; `addEventListener('change')` stores listener; `L.mediaQueryChange()` dispatches change (Rust hook ready). |
| `window.open` | ✅ done (JS surface + NavRequest) | `window.open(url, target, features)` pushes `NavRequest::OpenWindow`; returns `{opened: true}` stub; shell delivers `EngineEvent::WindowOpened` event. Web→file block preserved. |
| `stop()` | ⬜ no behavioral change | Rust `stop()` returns `false` always (architectural limitation: sync nav can't be interrupted). Prelude `L.stop()` sets `L.stopRequested = true`; shell can poll this flag. Documented as "shell-driven stop." |

---

## 📋 Remaining M5 items (documented, not faked)

These are architechtural / OS-integration items that require shell-level work beyond the engine:

- **File uploads** — `<input type=file>` + `set_file_input` native hook; shell provides local paths.
- **Clipboard** — `L.clipboardRead`/`L.clipboardWrite` natives; `navigator.clipboard.readText/writeText`.
- **Downloads** — `<a download>` + `URL.createObjectURL` → `Engine` event `Download {url, filename, bytes}`; shell persists.
- **Permission prompts** — `navigator.permissions.query` → `Engine` event; shell resolves decision per origin.
- **`<select multiple>`** — multi-value `value`/`selected` arrays; form encoding joins `&name=v1&name=v2`.
- **IME composition** — `compositionstart`/`update`/`end` events fed by `input_text`/`key_down`; plain-insert fallback.
- **Async load / `stop()`** — true threaded loading + OS waker is a larger M5 effort. Practical slice: `stop()` is a query (shell polls `L.stopRequested`); document that in-progress sync fetches can't be interrupted.
- **Per-view isolation / sandboxing** — JS faults contained per view (`Crashed` event), but Rust panic unwinds whole process. Practical slice: `catch_unwind` not attempted (RefCell unsafety); documented as M6.
- **DPR / device-pixel buffers** — CSS pixels only. Document `RenderOptions.dpr` as future work.

---

## 📊 Verification state

- **Harness:** `PASS: 714, FAIL: 0` (unchanged)
- **Viewer tests:** 11/11 pass
- **Session tests:** 20/20 pass (includes 3 new M4 integration tests)
- **CI:** success on `m4-engine-api` (run `51730263049`); exe artifact uploaded
- **Rust fmt:** clean on all changed `.rs`
- **No secrets** in diff; no MSVC needed for local verification

---

## 📝 Next steps (for the app-making agent)

The update doc above is ready. To continue:

1. Pick a Tier 2 item (file uploads, clipboard, etc.) and add the JS native hook + shell integration.
2. Or, consolidate the M4→M5 boundary: finalize `docs/m4-engine-api.md` and `PROJECT_HANDOFF.md` with exact limitation language.
3. Run `node --check src/js/prelude.js` → exit 0 to confirm no regressions.
4. Commit any further changes to `m4-engine-api`; dispatch CI; verify exe artifact.

The engine is in a clean, verified state. Further work is optional and fully documented.
