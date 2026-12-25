# Native Shell Integration for lean-engine (M4)

*Documentation for a shell author writing a native Windows Rust app that links the
`lean_engine` crate. Descriptions reflect the M4 contract in `docs/m4-engine-api.md`
as implemented on branch `m4-engine-api` and verified on CI (all tests green,
Windows artifact uploaded). Gaps are marked `M4 gap / M5 work`.*

---

## 1. PIXELS — how a native window gets pixels

The engine returns an **owned** `Vec<u8>` of RGBA8 data per frame. Pixels are stored
top-left origin, stride = `width * 4`. The shell must copy this into its own surface
(e.g. a Win32 DIB, WGPU texture, or GDI bitmap) on every repaint.

```rust
use lean_engine::{Engine, EngineConfig, ViewOptions};

let engine = Engine::new(EngineConfig::default())?;
let session = engine.session("persist:main");
let view = session.create_view(ViewOptions { width: 1280, height: 800 });
view.navigate("https://example.com/")?;

// After navigation, poll for commit events:
for event in engine.poll_events() {
    match event {
        lean_engine::EngineEvent::UrlChanged { .. } => { /* update address bar */ }
        _ => {}
    }
}

// Request a frame:
let rendered = view.rendered();   // Clone of current viewport Rendered, if live
// rendered.rgba is RGBA8, top-left origin, length = rendered.width * rendered.height * 4
```

**Resize handling.** `View::set_bounds(x, y, w, h)` position-and-sizes the view. A
size change triggers an immediate relayout + repaint. The shell should:

1. Call `view.set_bounds(new_x, new_y, new_w, new_h)`.
2. On success, re‑allocate its surface to `new_w * new_h * 4` bytes.
3. Render the new frame (via `view.rendered()` or `view.capture_png`) and blit.

**DPI scale.** The engine works in **CSS pixels** only. The shell is responsible for
mapping CSS pixels to device pixels. M4 does **not** apply any fractional DPR or
device‑pixel buffers — the shell multiplies all viewport dimensions by its DPI scale
before presenting them to the window system. There is no way for the engine to know
the display's scaling factor.

> **M4 gap / M5 work:** no device‑pixel buffer, no fractional DPR, no per-view
> HiDPI awareness.

---

## 2. THREADING — single‑threaded ownership

All engine handles (`Engine`, `Session`, `View`) are **cheap, cloneable, single-threaded**
via `Rc<RefCell>`. They are **not** `Send`/`Sync`. A single UI thread must own and
drive the engine. QuickJS runs on that same thread.

```rust
// The engine must be driven from one thread (the UI thread).
// Cloning is cheap (Rc reference counting).
let engine = Engine::new(EngineConfig::default())?;
let session_a = engine.session("tab1");
let session_b = engine.session("tab2");   // independent cookie jar / cache
let view_a = session_a.create_view(ViewOptions { width: 1280, height: 800 });
let view_b = session_b.create_view(ViewOptions { width: 1024, height: 768 });
```

> **M4 gap / M5 work:** no `Send`/`Sync` impls, no multi‑process or worker‑thread
> support. All state lives on one UI thread.

---

## 3. EVENTS & TIMERS (POLLING MODEL)

M4 loads are **synchronous**. After every API call that may queue events, the shell
must call `Engine::poll_events()` to drain the FIFO queue. Events carry the
`ViewId`:

| Event               | When                                            |
|---------------------|--------------------------------------------------|
| `Loading { view, … }`      | Around every load (navigate, back/forward, reload, restore, JS navigation) |
| `UrlChanged { view, … }`   | After a commit, error page, history restore, pushState/replaceState, hash change |
| `TitleChanged { view, … }` | Whenever `document.title` changes (from script)  |
| `FaviconChanged { view, … }` | When `<link rel="icon">` URL resolved          |
| `Crashed { view, reason }` | JS runtime/context creation failure            |

**Timers** are virtual. M4 has **no OS‑level wakeup**. The shell must call
`View::advance_time(ms)` on its own tick:

- **1 s fallback** — if no animations or timers are pending, a 1‑second tick is
  sufficient to fire due `setTimeout`/`setInterval`.
- **16 ms when animations/timers are pending** — to keep the JS clock in step with
  animation frames and timers.
- One call runs at most **256** due timer callbacks (call again for more), and
  returns `true` when the frame, title or URL changed. Timers, `advance_time`
  and input are ignored while the view is frozen or discarded.

```rust
// Shell main loop (pseudo-code):
loop {
    // 1. Service OS messages, etc.

    // 2. Drive the engine:
    for event in engine.poll_events() {
        // update UI state (address bar, spinner, etc.)
    }

    // 3. Advance the virtual JS clock. The shell picks the cadence (M4 has no
    //    "pending timers" query): 16 ms while an animation/countdown is visible,
    //    otherwise the elapsed wall-clock time (or 1000 ms).
    //    One call runs at most 256 due timer callbacks.
    if active_view.advance_time(elapsed_ms) {
        // frame/title/URL changed; repaint the surface
    }
}
```

> **M4 gap / M5 work:** **no OS‑level wakeup**. The shell must actively poll and
> advance time. There is no callback, signal, or interrupt from the engine when
> timers fire or I/O completes.

---

## 4. INPUT

Coordinates are **viewport CSS pixels**. Hit‑testing uses the element hit boxes
recorded by layout (`LayoutResult.hits`). The topmost box containing
`(x, y + scroll_y)` wins; otherwise the target is `<body>`.

### Keyboard
`View::key_down(key)` dispatches a trusted `keydown` → default action → `keyup`.
Default actions:

- Printable keys insert at the caret of the focused text control / `contenteditable`
  (firing `input`, marking the control user‑dirty).
- `Backspace` deletes the current selection, or one character before the caret.
- `Delete` deletes the current selection, or one character at the caret.
- `ArrowLeft`/`ArrowRight` move the caret (or extend the selection with `Shift`);
  `Home`/`End` jump to the line bounds; `ArrowUp`/`ArrowDown` move between lines
  in a `textarea` (preserving the column, clamped) and act like `Home`/`End` in a
  single‑line input.
- `Enter` submits an input's form or activates a button/link (newline in `textarea`).
- `Space` toggles checkbox or activates button/`<select>`.
- Arrows change a focused `<select>`.
- `Tab` moves focus.
- `Escape` blurs.

Caret/selection state is per control: `selectionStart`/`selectionEnd`,
`setSelectionRange`, `select()` and `setRangeText` are available on text-like
`<input>` and `<textarea>`.

### Text / IME
`View::input_text(text)` inserts text at the current caret (IME/paste path) of
the focused editable and fires `input` with `inputType: 'insertText'`; a
non‑collapsed selection is replaced. **No composition events yet** — text is a
plain insert at the caret.

### Mouse
`mouse_move(x, y)`, `mouse_down(x, y)`, `mouse_up(x, y)`, `click(x, y)`.
Hit‑testing over `hits` as described above. `click` is a full trusted click:
`mousedown`, focus default action (focusable target becomes
`document.activeElement`), checkbox/radio toggle (fires `input` + `change`),
`mouseup`, `click`, then if not default‑prevented: submit/reset button, label
activation, or link navigation.

### Wheel
Map to `set_scroll(y)` / `scroll_by(dy)` — the engine clamps to
`0..=(document_height - height)`.

### Clipboard
**NOT in M4** — there is no `View::set_clipboard` / `View::get_clipboard`. The
shell may implement its own copy/paste path using OS APIs; the engine will not
sync it.

### Focus
`View::focus()` / `View::blur()` sets the focus flag; window `focus` / `blur`
events are dispatched into the page. `document.hasFocus()` reflects the same flag.

> **M4 gap / M5 work:** clipboard integration, composition events, IME support.

---

## 5. NAVIGATION / NEW WINDOWS / DOWNLOADS / PERMISSIONS

JS navigation requests are queued by the `__lean` bridge:

- `__lean.navigate(url, replace)` → `NavRequest` → applied by the session layer
- `__lean.navigatePost(url, body)` → `NavRequest::NavigatePost` (a real `POST`)
- `__lean.reloadPage()`, `historyBack()`, `historyForward()`, `historyGo(delta)`
- Form submission navigates the view to the resolved URL unless default‑prevented:
  `GET` appends a query string, `POST` sends an `application/x-www-form-urlencoded`
  body (its response is never served from the HTTP cache, but `Set-Cookie` is applied).

These produce `Loading` → `UrlChanged` → `TitleChanged` → `FaviconChanged`
events that the shell must handle to keep the address bar, tab title, and icon in sync.

**New windows.** `window.open` is **absent** in M4. Document as a gap.

**Downloads.** **Not supported** in M4. Document as a gap.

**Permission prompts.** Not applicable — `beforeunload` prompts and permission
dialogs (geolocation, media, etc.) are out of scope for M4.

> **M4 gap / M5 work:** `window.open`, downloads, permission dialogs.

---

## 6. CRASH ISOLATION

- **Rust panic.** A panic in one View's layout or native code **unwinds the entire
  process**. There is no `catch_unwind` around views; one view's crash kills the
  whole engine process.
- **JS OOM / exception.** JS faults are **contained per‑view** via rquickjs error
  propagation. A `Crashed { reason }` event is emitted; the view still renders its
  HTML without JS.
- **Per‑view isolation.** Each live view has its own QuickJS `Runtime` + `Context`,
  so JS faults between views are isolated at the JS level. However, there is **no
  process‑level isolation yet** — a single process hosts all views.

> **M4 gap / M5 work:** no process‑level sandboxing; all views share one OS process.

---

## 7. PATH TO SANDBOXED PROCESSES

Running each View in its own process later is blocked by several M4 architectural
choices:

| Blocking factor                | Description                                                                 |
|--------------------------------|-----------------------------------------------------------------------------|
| `Rc<RefCell>`                  | Not `Send`; state cannot be transferred across thread or process boundaries. |
| In‑memory session state        | Cookie jar, HTTP cache, and `localStorage` BTreeMaps are shared via
  `Rc<RefCell>` — no serialization or IPC layer exists. |
| QuickJS runtime not `Send`      | The JS runtime cannot be moved to a worker process without major refactoring. |
| No cross‑process pixel transport| Each view renders its own RGBA8 buffer; there is no shared pixel transport. |

**Recommended fix shape.** To enable per‑view sandboxing, the engine should:

1. **Serialize session state** (cookie jar, HTTP cache, localStorage maps) to a
   shared store that can be rebuilt in a child process.
2. **Message‑passing View proxy** — each process owns a `View` and communicates
   pixel buffers (RGBA8) and events back to a compositor process via IPC.
3. **Move View + QuickJS runtime into a worker process** — the runtime would need
   to be `Send`/`Sync`‑compatible, or the engine would need to separate the JS
   context from the layout/paint core.

Until these primitives exist, each `lean_engine` process hosts all tabs/views.

> **M4 gap / M5 work:** no IPC/serialization layer, no cross-process pixel
> transport, `Rc<RefCell>` root barrier, QuickJS not `Send`.

---

**Target audience:** shell authors writing a native Windows Rust app that links
`lean_engine`. Keep the file factual; every “gap” is explicitly marked `M4 gap / M5
work`. No marketing language. Approx. 150‑300 lines.