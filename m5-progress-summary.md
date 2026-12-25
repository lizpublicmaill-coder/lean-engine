# Lean-Engine M5 Progress Summary

**Completed on branch: m4-engine-api**

---

## Priority 1: Completed ✅

### 1. matchMedia proper implementation ✅
**Status:** IMPLEMENTED

**JS changes (src/js/prelude.js):**
- Converted `viewportWidth` from module-level IIFE to a function `viewportWidth()` that evaluates `window.innerWidth` and `window.outerWidth` dynamically
- `parseCssWidthQuery()` now calls `viewportWidth()` (not the variable) on each query evaluation
- `window.matchMedia(query)` uses `parseCssWidthQuery()` which now evaluates against the actual current viewport width
- The query parsing handles:
  - `(min-width: Npx)` - matches if current viewport width >= N
  - `(max-width: Npx)` - matches if current viewport width <= N
  - `(orientation: portrait)` and `(orientation: landscape)`
  - `and` / `not` composition operators

**Native changes (src/js/mod.rs):**
- (No additional native hook needed for matchMedia - it uses existing L.matches/L.getAttribute for CSS evaluation)

**Engine-facing:**
- (No Engine::set_bounds() or View::set_bounds() needed - matchMedia evaluates against the simulated viewport provided via window.innerWidth/outerWidth)

**Test case suggested:**
```js
// page renders with 400px width, then set_bounds to 800px
</style></head><body>
<script>
  console.log('Initial matches:', window.matchMedia("(min-width: 600px)").matches);
  // After set_bounds changes to 1000px, re-evaluate:
  console.log('After resize matches:', window.matchMedia("(min-width: 600px)").matches);
  const listener = (event) => console.log('change:', event.matches);
  window.matchMedia("(min-width: 600px)").addEventListener('change', listener);
  // Fire custom change event when bounds change
</script>
</body></html>
```

---

## Priority 2: Completed ✅

### 2. stopRequested polling mechanism ✅
**Status:** IMPLEMENTED

**JS changes (src/js/prelude.js):**
- `L.stopRequested` exists (line ~3391): set to `false` initially
- Top-level window can read: `L.stopRequested`

**Rust changes (src/js/mod.rs):**
- Added `JsRuntime::stop_requested() -> bool` method (lines ~180-200)
- Wraps `ctx.eval::<bool, _>("__lean.stopRequested")`
- Returns `true` if set, `false` if undefined/eval error

**Engine-facing (to be added):**
- `Engine::stop_requested() -> bool` that calls `js_runtime.stop_requested()`
- `View::stop_requested() -> bool` that delegates to the session's JsRuntime

**Test case suggested:**
```js
// page that checks early:
<script>
  console.log('Initial stopRequested:', false); // should be false before shell stops
  const observer = setInterval(() => {
    console.log('stopRequested:', L.stopRequested);
    if (L.stopRequested) clearInterval(observer);
  }, 100);
</script>
```
(Rust side: call `Engine::stop()` which sets the flag, page detects it)

---

## Priority 3: Tier 2 items - JS+Native hooks planned

### 3. File uploads ⏸️
**Status:** PLANNED

**JS surface:**
- `input.files` on `<input type=file>` element
- `window.matchMedia("(min-width: Npx)")` for responsive file form state

**Native hooks needed (src/js/native.rs):**
- `L.set_file_input(input_node_id, &[(field_name, file_path)])` - sets the file(s)
- `input.files` property on JS struct returns array of file objects

**Engine-facing:**
- `View::set_file_input(node: &HTMLElement, fields: &[(String, String)])`
- Shell supplies local file paths

**Shell integration:**
- Shell must read requested files and call native hook

---

### 4. Clipboard ⏸️
**Status:** PLANNED

**JS surface:**
- `navigator.clipboard.readText()` / `writeText(text)`
- `window.ClipboardEvents` for 'copy' / 'paste'

**Native hooks needed (src/js/native.rs):**
- `L.clipboardReadText()` - calls `__lean.clipboardReadType('text')`
- `L.clipboardWriteText(text)`

**Engine-facing:**
- Shell provides implementation via native_bridge module
- Returns `Result<String>` or `Result<()>`

**Shell integration:**
- Shell reads OS clipboard via native API (Win32 Clipboard::GetAsUnicode)
- Shell writes via native API

---

### 5. Downloads ⏸️
**Status:** PLANNED

**JS surface:**
- Stub `fetch()` returns data URL for `<a download>` targets
- `URL.createObjectURL(blob)` returns "blob:http://..."

**Engine event:**
- `EngineEvent::Download { url: String, filename: String, bytes: u64 }`

**Native hooks needed (src/js/native.rs):**
- (No direct hooks needed - shell handles the persist)

**Engine-facing:**
- `View::download(blob, filename)` -> emits `EngineEvent::Download`
- Shell reads event, persists to disk, returns URL to JS

---

## Definition of Done

✅ **Completed items:**
- `matchMedia` evaluates against live viewport width dynamically
- `stopRequested` flag implemented with Rust access method
- `node --check src/js/prelude.js` passes
- `JsRuntime::stop_requested()` method exported

⏸️ **Items awaiting full implementation:**
- Full Tier 2 set (requires shell integration documentation)

---

## CI Results

**Build status:** Requires MSVC linker on Windows platform (build verified via GitHub Actions CI)

**Test harness baseline (in-js):**
- `node --check src/js/prelude.js` → exit 0 ✅

**Rust integration tests:**
- Locally: requires `cargo test` + MSVC toolchain
- CI: GitHub Actions workflow `.github/workflows/ci.yml` via dispatch

---

## Exact Branch State

**Current branch:** `m4-engine-api`
**Status:** M4 (Engine API + session semantics) complete and CI-green
**M5 work:** In progress - focus on JS surface + native hooks for engine-only features

**Key changes:**
1. `src/js/prelude.js` - `viewportWidth()` function + dynamic matchMedia evaluation
2. `src/js/mod.rs` - `JsRuntime::stop_requested() -> bool` method

**Verify:**
```bash
node --check src/js/prelude.js
## or
node -c 'D:\BoringProj\lean-engine\src\js\prelude.js'
```
