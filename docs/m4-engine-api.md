# Engine API and session semantics (M4)

M4 turns the one-shot pipeline (`render_url` / `render_source`) into a long-lived, event-driven engine
that a browser shell drives. The one-shot entry points stay and are implemented on top of the same
primitives.

```rust
use lean_engine::{Engine, EngineConfig, EngineEvent, ViewOptions};

let engine = Engine::new(EngineConfig::default())?;
let session = engine.session("persist:main");      // cookies + cache + localStorage
let view = session.create_view(ViewOptions { width: 1280, height: 800 });
view.navigate("https://example.com/")?;

for event in engine.poll_events() {
    // update tabs / address bar / spinner
}
```

All handles (`Engine`, `Session`, `View`) are cheap, cloneable, single-threaded (`Rc`/`RefCell`), like
the rest of the engine.

## Objects

| Type | Role |
|---|---|
| `Engine` | Owns sessions, live views and the event queue. `session(name)`, `poll_events()`, `view(id)`, `views()`, `close_view(id)` |
| `Session` | One browsing profile: cookie jar, HTTP cache and `localStorage`. `create_view(ViewOptions)` |
| `View` | One tab: history, document, live QuickJS runtime, layout/paint, input. |

### `EngineConfig`

`EngineConfig::default()`: 16 MB document cap, 2 MB script / fetch cap, 64 MB JS heap per view, 16 MB
session HTTP cache. Fields are public so tests and shells can lower limits.

### `ViewOptions { width, height }`

Viewport size, clamped to 1..=8192. Default 1280x800.

## View lifecycle

| Method | Behaviour |
|---|---|
| `navigate(target)` | Load an `http(s)://`, `file://` URL or local path. Network/parse/read errors become an error page (title `Error`), not an `Err`. Truncates forward history, pushes one entry, resets scroll. Returns `Err` only for an empty target. |
| `load_html(source, url)` | Embedder/test helper: commits an in-memory document as a new history entry (URL = `url` or `about:blank`). |
| `back()` / `forward()` | Move in history; returns `false` at the ends. |
| `reload()` | Re-fetch the current entry (bypassing the cache) and replace it. |
| `stop()` | Cancels an in-progress load when the engine is driven asynchronously. Loading is synchronous in M4, so this is normally a no-op returning `false`. |
| `history()` / `history_index()` | `Vec<HistoryEntry { url, title }>` and the current index. |
| `restore_history(entries, index)` | Install a saved history (e.g. for a discarded tab) without loading; the view becomes discarded until `restore()` or another load. Index is clamped. |
| `discard()` | Drop DOM, JS runtime, layout and pixels. URL, title, favicon, history, index and scroll survive. |
| `restore()` | Re-navigate the current history entry after `discard()`. Returns `false` when the view was not discarded. |
| `is_discarded()` | Whether the page content is currently dropped. |
| `freeze()` / `resume()` | Background-tab throttling: while frozen, `advance_time()` and input are ignored and the JS clock does not move. |
| `is_frozen()` | |
| `set_bounds(x, y, w, h)` | Position and size. A size change re-lays out and repaints immediately; returns `true` when the size changed. |
| `bounds()` | `(x, y, width, height)` |
| `set_visible(bool)` / `is_visible()` | Visibility flag (no implicit freeze: a visible frozen tab stays frozen until `resume()`). |
| `focus()` / `blur()` | Focus flag; window `focus` / `blur` events are dispatched into the page. |
| `is_focused()` | |
| `url()`, `title()`, `favicon_url()`, `status()`, `scroll_y()`, `document_height()` | Current page state. |
| `set_scroll(y)` / `scroll_by(dy)` | Clamped to `0..=(document_height - height)`. Returns whether the offset changed. |
| `capture_png(width, height, scroll_y)` | Render the live DOM at any viewport/scroll without changing view state. Restores a discarded view first. |
| `snapshot(width, height, scroll_y)` | Same, but returns the full `Rendered` struct. |
| `rendered()` | Clone of the current viewport frame (`Rendered`) if the view is live. |
| `advance_time(ms)` | Advance the virtual JS clock by `ms`, run due timers (cap 256 per call), drain promise jobs, process navigation/DOM changes. Returns `true` when the frame/title/URL changed. Ignored while frozen or discarded. |
| `memory_usage()` | Engine-attributable bytes for this view (JS heap via QuickJS `memory_usage`, DOM estimate, source, frame pixels/PNG/layout). Drops sharply after `discard()`. |
| `has_unsaved_input()` | `true` when the user typed into a text-like input, textarea or `contenteditable` element (script-assigned values do not count). |
| `set_crashed_for_test` / crash path | Runtime/context creation failure (e.g. `js_heap_max` too small) emits `Crashed { reason }`; the view still renders its HTML without JS. |

### Events (`EngineEvent`)

Queued on the engine, drained by `Engine::poll_events()` (FIFO, each carries the `ViewId`):

| Variant | When |
|---|---|
| `Loading { view, state: LoadingState::Started / Stopped }` | Around every load (navigate, back/forward, reload, restore, JS navigation). |
| `UrlChanged { view, url, can_go_back, can_go_forward }` | After a commit, error page, `history.pushState/replaceState`, hash change, back/forward or history restore. |
| `TitleChanged { view, title }` | Whenever the document title changes (including `document.title = ...` from script). |
| `FaviconChanged { view, url }` | When the `<link rel="icon">` URL resolved against the document URL changes ("" when none). |
| `Crashed { view, reason }` | JS runtime/context could not be created. |

Order for a successful navigation: `Loading(Started)`, `UrlChanged`, `TitleChanged`, `FaviconChanged`
(only if changed), `Loading(Stopped)`.

## Input

Coordinates are viewport CSS pixels; hit testing uses the element hit boxes recorded by layout
(block border boxes, inline text/image/placeholder pieces, inline-block contents). The topmost box
containing `(x, y + scroll_y)` wins; otherwise the target is `<body>`.

| Method | Behaviour |
|---|---|
| `mouse_move(x, y)` | Dispatches `mousemove` on the hit target. |
| `mouse_down(x, y)` / `mouse_up(x, y)` | Dispatches `mousedown` / `mouseup`. |
| `click(x, y)` | Full trusted click: `mousedown`, focus default action, toggle checkbox/radio, `mouseup`, `click`, then if not default-prevented: submit/reset button, label activation, or link navigation. |
| `key_down(key)` | Dispatches `keydown` then default action then `keyup`: printable keys and `Backspace` edit the focused text control / `contenteditable` (firing `input`, marking the control user-dirty), `Enter` submits an input's form or activates a button/link (newline in textarea), `Space` toggles checkbox or activates button/select, arrows change a focused `<select>`, `Tab` moves focus, `Escape` blurs. |
| `input_text(text)` | Inserts text directly (IME/paste path) into the focused editable and fires `input`. |

Clicking an `<a href>` navigates the view to the resolved URL unless the click event is
default-prevented. JS navigation (`location.href = ...`, `location.assign/replace/reload`,
`history.back/forward/go`, form submission) is queued in the runtime and applied after the current
script/timer/event callback returns.

## Session semantics

* **Cookies** (`cookies.rs`): per-session jar. `Set-Cookie` is parsed for every main-document,
  script, `fetch` and subresource (stylesheet/image) response; matching cookies are sent as
  `Cookie`. Name/value, `Domain` (host-only vs suffix), `Path`, `Max-Age`, `Expires` (rough),
  `Secure`, `HttpOnly` are honoured. `document.cookie` exposes non-HttpOnly cookies for the page
  URL and stores script cookies with default path.
* **HTTP cache** (`cache.rs`): per-session, fresh-only. GET responses with `Cache-Control:
  max-age>0` or a future `Expires` and without `no-store` are cached (per-entry cap 2 MB, session
  cap from `EngineConfig`). Cached responses are reused for navigation, scripts, `fetch` and
  subresources; `reload()` and reload-style requests bypass the cache and refresh it. Responses to
  requests carrying `Cookie` and responses that set cookies are not cached. Form `POST` responses
  are never cached.
* **Origin gate**: a web (`http(s)`) page may not load `file:` subresources (stylesheets/images) —
  the same restriction the scripts and `fetch()` apply. `file:` documents may load `file:` files.
* **Storage**: `localStorage` is shared by every view of a session, keyed by origin
  (`scheme://host[:port]`, `file://` for files, `null` for no URL). `sessionStorage` is per view and
  survives navigations in that view, but not `discard()` or other views. A discarded/reloaded page
  sees the same persisted values.
* **Favicon**: first `<link rel="icon">` / `shortcut icon` resolved against the document URL.

## Live JavaScript runtime (`src/js`)

The M3 prelude and `__lean` bridge are reused. `JsRuntime` keeps `Runtime` + `Context` alive for the
lifetime of a live page. `run_document(doc)` (one-shot M3 API) is now a thin wrapper around it.

Runtime additions to `__lean`:

| Native | Purpose |
|---|---|
| `resolveURL(raw) -> string \| null` | Resolve against `<base>`/document URL (http, https, file only). |
| `navigate(raw, replace)` | Queue a navigation request. |
| `reloadPage()`, `historyBack()`, `historyForward()`, `historyGo(delta)` | Queue history actions. |
| `historyPush(state, url, replace) -> string \| null` | `history.pushState/replaceState`: update the runtime document URL, return the new absolute URL (`null` url keeps it and returns the current URL). |
| `cookieGet() -> string`, `cookieSet(string)` | `document.cookie`. |
| `getState(id, name) -> string \| null`, `setState(id, name, value)`, `clearState(id, name)` | Per-node control state (`value`, `checked`, `selectedIndex`, `dirty`). Mutations bump the DOM mutation counter. |
| storage natives | Now read/write the session/view storage maps (same signatures). |

`__leanRuntime` (installed by the prelude, invoked by Rust): `mouseClick(nodeId, x, y)`,
`mouseMove(nodeId, x, y)`, `keyDown(key)`, `inputText(text)`, `windowFocus(focused)`.
Every call is wrapped by Rust: jobs are drained, the virtual clock is shared with `L.tick(ms)`, and
DOM/URL/title changes are turned into events and a fresh frame.

### Prelude additions

* `MouseEvent`, `KeyboardEvent`, `InputEvent`, `FocusEvent`; `Element.focus()/blur()/click()`.
* Form controls: `HTMLInputElement`, `HTMLTextAreaElement`, `HTMLSelectElement`, `HTMLOptionElement`,
  `HTMLButtonElement`, `HTMLFormElement`, `HTMLAnchorElement` returned by `__wrap` by tag name.
  `value`/`checked`/`selectedIndex`/`selected` live in native per-node state with attribute/DOM
  defaults; `form.elements`, `submit()`, `requestSubmit()`, `reset()`, `GET` submission.
* `document.activeElement`, `document.forms`, `document.cookie`, `form`/`name`/`disabled`/`type`
  reflected properties, `contentEditable` + `isContentEditable`.
* `window.history` (`length`, `pushState`, `replaceState`, `back`, `forward`, `go`) and a working
  `location` (`href`/`assign`/`replace`/`reload`/`hash`, parts parsed in JS).

### What M4 now covers (this milestone)

* **Form POST** submits with an `application/x-www-form-urlencoded` body (`L.navigatePost` →
  `NavRequest::NavigatePost` → `SessionNet::post`). POST responses are never served from or stored
  in the HTTP cache, but their `Set-Cookie` headers are applied to the session jar. GET still uses
  a query string.
* **Caret / selection editing** for text-like `<input>` and `<textarea>`: `selectionStart`/
  `selectionEnd`, `setSelectionRange`, `select()` and `setRangeText`, plus `ArrowLeft/Right`,
  `Home`/`End`, `Backspace` (delete selection or one code unit before the caret) and `Delete`
  (forward). `ArrowUp`/`ArrowDown` move between lines preserving the column (clamped); `Enter`
  inserts a newline at the caret in a textarea. Shift-extending and selection replacement work.
* **Subresource cookies + cache**: external stylesheets and images are fetched through the session
  cookie jar and fresh-only HTTP cache (`SessionNet` / `net::load_resource`), exactly like main
  documents, scripts and `fetch`. A `Cookie`-bearing or `Set-Cookie` subresource is not cached.
* **`file:` subresource block**: a web (`http(s)`) page cannot load `file:` stylesheets or images
  (the same origin gate the scripts and `fetch()` use); `file:` pages may.
* **`file:` top-level link navigation**: a `file:` (or schemeless) page may follow `file:` links
  (`<a href>` click → `L.navigate`), which is how the native viewer walks a local site. A web
  page still cannot drive top-level navigation into the local filesystem; `mailto:`/`javascript:`
  links remain ignored.
* **Native viewer on the live engine**: `ViewerModel` and the Win32 window are backed by
  `Engine`/`Session`/`View` (history, scroll, link clicks, resize, live timers/animations via a
  16 ms `WM_TIMER` → `advance_time`, and keyboard/text input). The one-shot `render_*` pipeline is
  unchanged.

### Known M4 limitations (left as documented, M5 work)

* Navigation and `fetch` are synchronous; there is no event loop thread. The shell drives timers
  with `advance_time` (there is no `pending_timers` query), and `stop()` cannot interrupt an
  in-flight request.
* No per-view process/thread isolation or sandboxing: JS faults are contained per view
  (`Crashed` event) but a Rust panic unwinds the whole process.
* Not implemented: file uploads, `<select multiple>` value lists, IME composition, clipboard,
  `window.open`, downloads, permission prompts, `beforeunload`, device-pixel-ratio / device-pixel
  buffers, and `matchMedia`.
* CSS `visibility`/`display` changes from script are picked up on the next frame.
* `navigator.cookieEnabled` is `true`.
