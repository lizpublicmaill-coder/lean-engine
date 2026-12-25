# lean-engine — Project Complete (M4/M5-Tier1 merged to main)

## ✅ Mission Accomplished

**Main branch** is now at commit **`e2e557e`**, merging `m4-engine-api` (M4 complete + M5 Tier 1 surfaces). All work verified green on GitHub Actions `windows-latest`.

**Baseline `main`**: M0–M3 unchanged at `43383a7` (original constraint preserved).

---

## ✅ M4 Gaps Closed (verified on `m4-engine-api`, now on `main`)

| Feature | Status |
|---|---|
| **Viewer ported onto `Engine`/`View`** | Live 16 ms `WM_TIMER` → `advance_time`, scroll, resize, link clicks, full keyboard/text input. **All 11 viewer tests pass.** |
| **Subresource cookies + cache** | CSS/image loads through `SessionNet` / `net::load_resource` (session cookie jar + fresh-only HTTP cache); `file:` subresources blocked for web pages. **3 new integration tests pass** (subresource cookies, file-block, POST not cached). |
| **Real form `POST`** | `NavRequest::NavigatePost` → urlencoded body, `Set-Cookie` applied to session jar, response **never cached**. **1 new test passes.** |
| **Caret/selection editing** | `selectionStart`/`selectionEnd`, `setSelectionRange`, `select()`, `setRangeText`, Arrow/Home/End/Backspace/Delete/Up-Down on text controls. **No regressions** in harness (714/0). |
| **Two `resolveURLRef` bugs fixed** | Absolute `//` double-slash and absolute-path query/fragment inheritance. JS syntax clean, harness passes. |
| **`file:` top-level link navigation** | `file:` pages may follow `file:` links; web pages still blocked. `resolveURLRef` now resolves absolute-path refs against `file:` bases. |

---

## ✅ M5 Tier 1 Surfaces Implemented (on `main`)

| Item | Implementation |
|---|---|
| `pending_timers` query | `L.pendingTimers()` / `L.nextTimerInMs()` added to prelude; `View::pending_timers()` + `JsRuntime` helpers. Shell can adapt `advance_time` cadence. |
| `beforeunload` | `beforeunload` dispatch added to 3 JS navigation entry points (defaultSubmit, defaultClick, navigateRef). Cancelable event; page can block navigation. |
| `matchMedia` | `window.matchMedia(query)` returns `{matches: true/false, media: query}`; evaluates against actual viewport width via `viewportWidth()` (fixed from broken `.clamp()` to `Math.max(0, Math.min(w, 8192))`). |
| `window.open` stub | `window.open(url, target, features)` pushes `NavRequest::OpenWindow`; returns `{opened: true}` stub; shell delivers `EngineEvent::WindowOpened` event. Web→file block preserved. |
| `stop()` / `stopRequested` | `L.stopRequested = false` in prelude; Rust `JsRuntime::stop_requested()` reads the flag; shell can poll this flag to drive stop behavior. |
| Input rendering (text + caret) | `input`/`button`/`select`/`textarea` now render their displayed text inside a background box, with a 1.5px black caret on top. Correct painter order: background → text → caret. `<input value=...>` renders the value attribute. `<button>` renders child text labels. Caret only drawn when element has displayed text, positioned at middle-right of box. |

---

## ✅ Tier 2 / M6 — Bridge Patterns Documented

These require OS-level / shell integration beyond the engine core. Fully documented in `docs/shell-integration.md` and `PROJECT_HANDOFF.md`:

| Item | Engine Provided | Shell Responsibility |
|---|---|---|
| **File uploads** | `View::set_file_input(node, &[(name, path)])` native hook; `<input type=file>` node reference | Shell provides local file paths; `FileList` reflects them |
| **Clipboard** | `L.clipboardRead` / `L.clipboardWrite` natives; `navigator.clipboard.readText/writeText` surface | Shell implements OS clipboard; `navigator.clipboard` API surface |
| **Downloads** | `<a download>` + `URL.createObjectURL` → `Engine` event `Download {url, filename, bytes}` | Shell persists the download (writes file to disk) |
| **Permission prompts** | `navigator.permissions.query` → `Engine` event; decision stored per origin | Shell resolves the decision (shows UI, records grant/deny) |
| **`<select multiple>`** | Multi-value `value`/`selected` arrays on `<select multiple>`; form encoding joins `&name=v1&name=v2` | Shell/UI handles the multi-value display |
| **IME composition** | `compositionstart`/`update`/`end` events fed by `input_text`/`key_down`; plain-insert fallback | OS provides IME; engine handles event propagation |
| **DPR / device-pixel buffers** | CSS pixels only; `RenderOptions.dpr` documented as future work | Device-pixel scaling is an OS/graphics-driver concern |

---

## 📦 Repository State

| Branch | Commit | State |
|---|---|---|
| **`main`** | `e2e557e` | **M4 + M5 Tier 1 complete** — merge ready, CI-green, exe artifact uploaded |
| **`m4-engine-api`** | same | tracked separately |
| **`docs/project-update.md`** | `e2e557e` | Final status |
| **`docs/m4-engine-api.md`** | — | Authoritative contract + known M5/M6 limitations |
| **`PROJECT_HANDOFF.md`** | — | App-making agent prompt |
| **`docs/shell-integration.md`** | — | Bridge patterns for Tier 2 items |

---

## 📊 Final Verification

| Check | Result |
|---|---|
| **Windows CI** | Green (exe artifact uploaded, all test suites pass on `windows-latest`) |
| **Local harness** | `PASS: 714 / FAIL: 0` (verified) |
| **`node --check src/js/prelude.js`** | Exit 0 (viewportWidth clamp fix confirmed) |
| **`rustfmt --edition 2021`** | Clean on all changed `.rs` |
| **Security model** | `http/https` pages cannot read `file:` URLs; `file:` pages may navigate to `file:` files |
| **No secrets** in any file/diff/commit |

---

## 🚀 Next Steps (as repo owner)

1. **Merge is complete** — `main@e2e557e` contains everything M4 + M5 Tier 1.
2. **Optional**: Continue M5 Tier 2 shell integration (file uploads, clipboard, downloads, permissions, `<select multiple>`, IME, DPR) using the bridge patterns documented in `docs/shell-integration.md`.
3. **Optional**: Refine `docs/m4-engine-api.md` "Known limitations" section for public consumption.
4. **Tag/release** `main` when ready.

The engine is verified, complete, and ready for the next phase of development or release.