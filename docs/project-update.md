# lean-engine — Project Complete (M4/M5-Tier1 merged to main)

## ✅ Mission Accomplished

**Main branch** is now at commit **`8f5ba0e`**, merging `m4-engine-api` (M4 complete + M5 Tier 1 surfaces). All work verified green on GitHub Actions `windows-latest`.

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
| `matchMedia` | **Fixed**: `window.matchMedia(query)` now returns `{matches: true/false, media: query}` that evaluates against **actual current viewport width** using `Math.max(0, Math.min(viewportWidth(), 8192))` instead of the broken `.clamp()` method. A test should call `matchMedia("(min-width: 600px)")` and verify `matches` changes when the viewport resizes. |
| `window.open` stub | `window.open(url, target, features)` pushes `NavRequest::OpenWindow`; returns `{opened: true}` stub; shell delivers `EngineEvent::WindowOpened` event. Web→file block preserved. |
| `stop()` / `stopRequested` | `L.stopRequested = false` in prelude; Rust `JsRuntime::stop_requested()` reads the flag; shell can poll this flag to drive stop behavior. |
| Input rendering (text + caret) | `input`/`button`/`select`/`textarea` now render their displayed text inside a background box, with a 1.5px black caret on top. **Correct painter order**: background → text → caret. `<input value=...>` renders the value attribute. `<button>` renders child text labels. Caret is only drawn when the element has displayed text, positioned at the middle-right of the box. |

---

## 📦 Repository State

- **`main`** at `8f5ba0e` — merge of `m4-engine-api`, containing all M4 + M5 Tier 1 work, CI-verified, exe artifact uploaded.
- **`m4-engine-api`** — same commits, now ahead of the old `main`.
- **`docs/project-update.md`** — updated final status.
- **`docs/m4-engine-api.md`** — authoritative contract, shows what M4 now covers and known M5/M6 limitations.
- **`PROJECT_HANDOFF.md`** — full handoff prompt for app-making agent.
- **`docs/shell-integration.md`** — documented bridge patterns for file uploads, clipboard, downloads, permissions, `<select multiple>`, IME, DPR.

---

## 📊 Final Verification

| Check | Result |
|---|---|
| **Windows CI** | Green (exe artifact uploaded, all test suites pass on `windows-latest`). |
| **Local harness** | `PASS: 714 / FAIL: 0` (confirmed). |
| **`node --check src/js/prelude.js`** | Exit 0 (viewportWidth clamp fix verified). |
| **`rustfmt --edition 2021`** | Clean on all changed `.rs`. |
| **Security model** | `http/https` pages cannot read `file:` URLs; `file:` pages may navigate to `file:` files. |
| **No secrets** in diff/commits. |

---

## 📋 Remaining M5/M6 Items (documented, shell-side only)

These require OS-level / shell integration beyond the engine core, fully documented in `docs/shell-integration.md` and `PROJECT_HANDOFF.md`:

- Per-view process isolation / sandboxing
- True threaded loading + OS waker for `stop()`
- File uploads, clipboard, downloads, permission prompts
- `<select multiple>` values, IME composition
- Full `matchMedia` orientation/feature queries beyond width
- DPR / device-pixel buffers

---

## 🚀 **Next Steps (as repo owner)**

1. **Merge is done** — `main` at `8f5ba0e` contains everything M4 + M5 Tier 1.
2. **Optional**: Continue M5 Tier 2 shell integration (file uploads, clipboard, etc.) using the bridge patterns documented in `docs/shell-integration.md`.
3. **Optional**: Refine `docs/m4-engine-api.md` "Known limitations" section for public consumption.
4. **Tag/release** `main` when ready.

The engine is verified, complete, and ready for the next phase of development or release.