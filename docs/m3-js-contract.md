# M3 JavaScript runtime — internal contract

This is the implementation contract for the M3 JavaScript layer (QuickJS via `rquickjs` 0.15).
It is written before the code so the pieces can be developed in parallel. Keep this file in sync
with the code if a signature has to change.

## Design in one paragraph

Rust embeds QuickJS (`rquickjs` 0.15, default `std` feature; prebuilt bindings exist for
`x86_64-pc-windows-msvc`, the C sources are built with `cc`). Almost all of the browser environment
(`window`, `document`, DOM wrapper classes, `EventTarget`/`Event`, `classList`, `style`, `console`,
timers, `localStorage`, `fetch` wrapper) is written in **JavaScript** in `src/js/prelude.js`. The
prelude talks to Rust through one global object, `__lean`, whose members are plain Rust closures
registered with `Function::new`. The Rust side keeps a `Rc<RefCell<JsState>>` with the document
handle, a node-id intern table, storage maps, counters and log buffers.

The DOM is the existing `markup5ever_rcdom` tree (`RcDom`). JS node ids are `i32`; **0 means
"none"**. Every mutation must keep both `node.children` and `node.parent` consistent
(`parent: Cell<Option<Weak<Node>>>` is public; set it with `Rc::downgrade(&parent)` / `None`).

## Files and owners

| file | contents |
| --- | --- |
| `src/js/mod.rs` | public API: `ScriptOutput`, `run_document`, orchestration; `mod native; mod fragment;` |
| `src/js/native.rs` | `JsState`, node-id interning, all `__lean.*` functions, rquickjs glue |
| `src/js/fragment.rs` | pure DOM helpers (no rquickjs): element/text creation, fragment parsing, serialization, attributes, tree mutation, selector queries |
| `src/js/prelude.js` | the browser environment in JavaScript; embedded with `include_str!("prelude.js")` |
| `src/engine.rs` | calls `crate::js::run_document(&doc)` after parsing, exposes results on `Rendered` |
| `tests/js.rs`, `tests/pages/js.html`, `tests/pages/assets/app.js` | integration tests and fixture |

## Public Rust API (`lean_engine::js`)

```rust
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScriptOutput {
    /// Number of <script> elements that were executed (inline or external, successfully or not).
    pub scripts_run: usize,
    /// Script-level failures, one string per failure, e.g. "inline script #2: ReferenceError: x is not defined".
    pub errors: Vec<String>,
    /// console.* output, one entry per call as "<level>: <text>" (level: log/info/warn/error/debug).
    pub console: Vec<String>,
    /// Number of timer callbacks executed by the load drain.
    pub timers_run: usize,
    /// Number of fetch() calls made by scripts (successful or not).
    pub fetch_count: usize,
    /// Final localStorage contents, sorted by key.
    pub local_storage: Vec<(String, String)>,
    /// Final sessionStorage contents, sorted by key.
    pub session_storage: Vec<(String, String)>,
    /// alert/confirm/prompt messages in call order.
    pub dialogs: Vec<String>,
}

/// Run every script of the document in order, then dispatch DOMContentLoaded + load and drain
/// timers. Mutates the document tree in place. Never panics; failures are recorded in `errors`.
pub fn run_document(doc: &Document) -> ScriptOutput;
```

`run_document` creates a fresh `Runtime` + `Context` per call. `Rendered` gains the fields
`scripts_run: usize`, `js_errors: Vec<String>`, `console_output: Vec<String>`,
`local_storage: Vec<(String, String)>` (copied from the `ScriptOutput`).

### Script discovery and execution

* Walk the DOM in document order and collect `<script>` elements.
* Skip a script when: it has a `nomodule` attribute; or its `type` attribute is present and (after
  trimming/lowercasing) is not one of `""`, `text/javascript`, `application/javascript`,
  `application/ecmascript`, `text/ecmascript` (so `application/json`, `module`, `importmap`, ... are
  not executed).
* External script (`src` attribute): resolve against the document URL (`doc.url`), fetch with
  `net::load(&url, 2 * 1024 * 1024)`; on failure record `"script <url>: <error>"` in `errors` and
  continue (do not count it in `scripts_run`). Decode as UTF-8 lossy.
* Inline script: its text children concatenated.
* Execute each script with `ctx.eval::<Value, _>(source)`; on error record
  `"script #<n>: <message>"` where `<n>` is the 1-based index among executed scripts (use
  `"<url>"` instead of `#<n>` for external scripts). `scripts_run` counts every attempted execution.
* After all scripts: evaluate `__lean.fireLoad()` which returns the number of timer callbacks run
  (`timers_run`). Then drain the QuickJS job queue (`ctx.drain_jobs()` / `execute_pending_job` loop)
  after the prelude, after every script, and after `fireLoad`.
* `Runtime::new()`, `runtime.set_memory_limit(64 * 1024 * 1024)`, `Context::full(&runtime)`, work in
  `ctx.with(|ctx| { ... })`. If the runtime or context cannot be created, return a `ScriptOutput`
  with the failure in `errors`.

## `__lean` native functions (registered by `native.rs`, called by `prelude.js`)

Node ids are `i32`, `0` = none/nothing. `Option<String>` None arrives in JS as `null`
(treat with `x == null`). `Vec<T>` arrives as a JS array.

### Environment properties (set on `__lean` before the prelude is evaluated)

| property | type | value |
| --- | --- | --- |
| `documentId` | number | id of the document node |
| `docURL` | string | document URL (`doc.url`), or `""` if none (e.g. `render_source(..., None, ...)`) |
| `baseURL` | string | first `<base href>` resolved against `docURL`, else `docURL` |
| `userAgent` | string | `crate::net::USER_AGENT` |
| `locationHref`, `locationProtocol`, `locationHost`, `locationHostname`, `locationPort`, `locationPathname`, `locationSearch`, `locationHash`, `locationOrigin` | string | parts of `doc.url` (`Url::protocol()` includes `:`, `pathname()` is the path, `origin()` for http(s), empty strings otherwise; when there is no URL: href `"about:blank"`, protocol `"about:"`, pathname `"blank"`, the rest `""`) |

### Functions

| name | Rust signature | notes |
| --- | --- | --- |
| `log` | `(level: String, text: String)` | pushes `"<level>: <text>"` to `console` |
| `dialog` | `(kind: String, message: String)` | pushes `message` to `dialogs` |
| `fetch` | `(method: String, url: String, body: Option<String>) -> String` | JSON object `{"status": u16, "url": String, "body": String, "error": String}`; increments `fetch_count`. Relative URLs resolve against `docURL` (base). `http`/`https`: `net::fetch` (2 MB cap, response body decoded lossy; HTTP error statuses are NOT transport errors: return their status and body; `method`/`body` are ignored for now, GET only). `file`: read the file, status 200. Anything else / no base URL: `{"status":0,"url":"","body":"","error":"<reason>"}`. Transport failure: `error` non-empty and `status` 0. |
| `storageGet` | `(kind: String, key: String) -> Option<String>` | `kind` is `"local"` or `"session"` |
| `storageSet` | `(kind: String, key: String, value: String)` | |
| `storageRemove` | `(kind: String, key: String)` | |
| `storageKeys` | `(kind: String) -> Vec<String>` | |
| `nodeType` | `(id: i32) -> i32` | 1 element, 3 text, 8 comment, 9 document, 0 unknown |
| `nodeName` | `(id: i32) -> String` | lowercase local tag for elements; `"#text"`, `"#comment"`, `"#document"`; `""` unknown |
| `createElement` | `(tag: String) -> i32` | 0 if the tag name is not a valid element name (`[A-Za-z][A-Za-z0-9-]*`) |
| `createTextNode` | `(text: String) -> i32` | |
| `createComment` | `(text: String) -> i32` | |
| `getAttribute` | `(id: i32, name: String) -> Option<String>` | attribute names are matched ASCII-case-insensitively and stored lowercased |
| `setAttribute` | `(id: i32, name: String, value: String)` | no-op for non-elements |
| `removeAttribute` | `(id: i32, name: String)` | |
| `attributeNames` | `(id: i32) -> Vec<String>` | in document order |
| `parentNode` | `(id: i32) -> i32` | 0 if none |
| `firstChild` / `lastChild` / `nextSibling` / `previousSibling` | `(id: i32) -> i32` | 0 if none |
| `appendChild` | `(parentId: i32, childId: i32) -> i32` | detaches `childId` from its current parent first (itself or an ancestor is a no-op returning 0); returns `childId`, 0 on failure |
| `insertBefore` | `(parentId: i32, childId: i32, refId: i32) -> i32` | `refId == 0` or `refId` not a child of `parentId` → append; otherwise insert before `refId`; returns `childId`, 0 on failure |
| `removeChild` | `(parentId: i32, childId: i32) -> i32` | returns `childId` if it was a child, else 0 |
| `cloneNode` | `(id: i32, deep: bool) -> i32` | deep clone of elements (attrs), text, comments; document → 0 |
| `textData` | `(id: i32) -> Option<String>` | text/comment data, None for others |
| `setTextData` | `(id: i32, text: String)` | no-op for non-text/comment |
| `innerHTML` | `(id: i32) -> String` | serialized children of an element ("" otherwise) |
| `setInnerHTML` | `(id: i32, html: String)` | for elements: replace all children with the parsed fragment's nodes |
| `outerHTML` | `(id: i32) -> String` | serialized element itself ("" for non-elements) |
| `querySelector` | `(rootId: i32, selector: String) -> i32` | first descendant element (not `rootId` itself) matching; 0 if none/invalid selector |
| `querySelectorAll` | `(rootId: i32, selector: String) -> Vec<i32>` | all descendant elements in document order |
| `matches` | `(id: i32, selector: String) -> bool` | |
| `closest` | `(id: i32, selector: String) -> i32` | self-or-ancestor element matching; 0 if none |

Selector strings are parsed with `crate::css::tokenize` + `crate::selector::parse_selector_list` +
`crate::selector::matches` (invalid selector → no matches, never panic).

## `src/js/fragment.rs` signatures (pure DOM helpers)

```rust
use markup5ever_rcdom::Handle;

pub fn create_element(tag: &str) -> Option<Handle>;      // None unless [A-Za-z][A-Za-z0-9-]*
pub fn create_text(text: &str) -> Handle;
pub fn create_comment(text: &str) -> Handle;
pub fn parse_fragment_children(html: &str) -> Vec<Handle>; // detached (parent = None), document order
pub fn serialize_children(node: &Handle) -> String;        // innerHTML
pub fn serialize_node(node: &Handle) -> String;            // outerHTML
pub fn text_content(node: &Handle) -> String;              // concatenated Text descendants, no separators
pub fn set_text_content(node: &Handle, text: &str);        // replace children with one text node (none if text is empty)
pub fn clone_node(node: &Handle, deep: bool) -> Handle;    // detached copy
pub fn detach(node: &Handle);
pub fn append_child(parent: &Handle, child: &Handle);      // detach first, then append (sets parent cell)
pub fn insert_before(parent: &Handle, child: &Handle, reference: &Handle) -> bool; // detach first; inserts before reference if reference is a child, else appends
pub fn remove_child(parent: &Handle, child: &Handle) -> bool;
pub fn replace_children(parent: &Handle, new_children: Vec<Handle>);
pub fn get_attribute(node: &Handle, name: &str) -> Option<String>;   // case-insensitive name
pub fn set_attribute(node: &Handle, name: &str, value: &str);        // lowercase name, replaces existing
pub fn remove_attribute(node: &Handle, name: &str);
pub fn attribute_names(node: &Handle) -> Vec<String>;
pub fn query_selector_all(root: &Handle, selector: &str) -> Vec<Handle>;     // descendants only, document order
pub fn query_selector(root: &Handle, selector: &str) -> Option<Handle>;
pub fn matches_selector(node: &Handle, selector: &str) -> bool;
pub fn closest(node: &Handle, selector: &str) -> Option<Handle>;
```

Implementation notes for `fragment.rs`:

* `NodeData::Element` has private fields in `markup5ever_rcdom`, so elements must be created by
  parsing: `html5ever::parse_fragment(RcDom::default(), Default::default(),
  QualName::new(None, ns!(html), LocalName::from("body")), Vec::new()).from_utf8()
  .read_from(&mut html.as_bytes()).unwrap_or_default()` then pull the parsed nodes out of the
  resulting tree (the fragment output root is a document → `html` element → parsed children).
  `create_element(tag)` parses `format!("<{tag}></{tag}>")` and takes the first child element.
  Validate the tag name first so the markup cannot be injected.
* `Node::new(NodeData::Text { contents: RefCell::new(StrTendril::from(text)) })` and
  `NodeData::Comment { contents: StrTendril::from(text) }` can be constructed directly.
* Keep `node.parent` and `node.children` consistent on every mutation; never hold a
  `children.borrow()` across a mutation of the same node.
* Serialization: void elements (`area base br col embed hr img input link meta param source track
  wbr`) have no end tag; escape text `& < >` and attribute values `& "` (and `<` in attributes is
  optional); comments as `<!--data-->`.
* Selector traversal must not descend into `<template>` contents (they are not in `children`, so
  nothing special is needed).

## `src/js/prelude.js` (the browser environment)

Plain ES2020 script (no modules), evaluated once per document before any page script. It must be
syntax-checkable with `node --check` and unit-testable in Node with a mock `__lean` object.

It defines on the global object: `window`, `self`, `top`, `parent` (all `globalThis`), `document`,
`location`, `navigator`, `console`, `localStorage`, `sessionStorage`, `setTimeout`, `clearTimeout`,
`setInterval`, `clearInterval`, `queueMicrotask`, `requestAnimationFrame`, `cancelAnimationFrame`,
`fetch`, `alert`, `confirm`, `prompt`, `atob`, `btoa`, `Event`, `CustomEvent`, `EventTarget`,
`Node`, `Element`, `HTMLElement`, `Text`, `Comment`, `Document`, and `__lean.fireLoad`.

Required behaviour:

* **Node wrappers**: wrappers are cached per id (`__wrap(id)`), elements are `HTMLElement` (extends
  `Element` extends `Node`), text nodes `Text`, comments `Comment`, the document `Document`.
  `nodeType`, `nodeName`, `tagName` (uppercase, elements only, else `undefined`), `nodeValue`
  (text/comment data, else `null`), `parentNode`, `parentElement`, `childNodes`, `children`
  (elements only), `firstChild`, `lastChild`, `firstElementChild`, `lastElementChild`,
  `nextSibling`, `previousSibling`, `nextElementSibling`, `previousElementSibling`,
  `childElementCount`, `hasChildNodes()`, `contains(other)`, `isConnected` (walk up to the document),
  `textContent` (get: concatenated text; set: replace children with one text node or none),
  `appendChild`, `removeChild`, `insertBefore(newNode, refNode)`, `replaceChild(newNode, oldNode)`,
  `cloneNode(deep)`, `addEventListener`, `removeEventListener`, `dispatchEvent`.
* **Attributes** (Element): `getAttribute`, `setAttribute`, `removeAttribute`, `hasAttribute`,
  `getAttributeNames`, `id`, `className`, `classList` (`add`, `remove`, `contains`, `toggle`
  (optional force), `replace`, `item`, `length`, `toString`), `style` (camelCase properties read and
  written through the `style` attribute; numeric values get `px` for all properties except
  `opacity`, `zIndex`, `fontWeight`, `lineHeight`, `flex`, `flexGrow`, `flexShrink`, `order`, `zoom`;
  `setProperty(name, value)` / `getPropertyValue(name)` / `removeProperty(name)` / `cssText`),
  `hidden` (reflects the attribute), `innerHTML`, `outerHTML`, `querySelector`, `querySelectorAll`,
  `matches`, `closest`, `getElementsByTagName`, `getElementsByClassName`, `dataset` (camelCase ↔
  `data-*`; optional if time allows).
* **Document**: `documentElement`, `head`, `body`, `title` (get/set through the `<title>` element,
  creating it in `<head>` when missing), `URL`, `documentURI`, `baseURI`, `readyState`
  (`"loading"` → `"interactive"` after scripts → `"complete"` after load), `getElementById`,
  `getElementsByTagName`, `getElementsByClassName`, `querySelector`, `querySelectorAll`,
  `createElement`, `createTextNode`, `createComment`, plus the `EventTarget` methods.
* **Events**: `new Event(type, {bubbles, cancelable})`, `new CustomEvent(type, {detail, bubbles,
  cancelable})`; properties `type`, `target`, `currentTarget`, `eventPhase`, `bubbles`, `cancelable`,
  `defaultPrevented`, `isTrusted` (false), `detail` (CustomEvent), `timeStamp`; methods
  `preventDefault()`, `stopPropagation()`, `stopImmediatePropagation()`.
  `dispatchEvent(event)` on a node: build the path (target → ancestors → document → window), run
  capture listeners, target listeners, then bubbling listeners (only while `bubbles` is true), at
  each target also calling `on<type>` property if it is a function and the inline `on<type>`
  attribute if present (`new Function('event', attrCode)` called with the wrapper as `this`).
  `addEventListener(type, fn, options)` supports `once` and `capture` in the options object or
  boolean; duplicate (type, fn, capture) registrations are ignored; `removeEventListener` removes.
  Listener exceptions are reported through `console.error` and do not abort dispatch.
  Dispatching the same event object again resets `target`/`currentTarget`/`defaultPrevented` state
  reasonably (keep it simple).
  `window.addEventListener` etc. work the same way on `globalThis` (also call `window.on<type>` if
  it is a function).
* **`__lean.fireLoad()`**: sets `document.readyState = "interactive"`, dispatches
  `DOMContentLoaded` on `document` (bubbles), then sets `document.readyState = "complete"`,
  dispatches `load` on `window` (not bubbling), then drains timers and returns the number of timer
  callbacks executed: timers are `{id, due, interval, fn, args}` with a virtual clock starting at 0;
  repeatedly take the pending non-cancelled timer with the smallest `due` whose `due <= 1000`; call
  it with `args`; if it is an interval (interval > 0), re-queue it at `due + interval`; at most 256
  callbacks in total. Timer callback errors are reported via `console.error` and do not abort the
  drain. Nested `setTimeout` calls made by timers are honoured (same virtual clock, due = current
  `due` + delay).
* **Timers**: `setTimeout(fn, delay, ...args)` and `setInterval` accept a function (a string is
  ignored); delay is coerced to a number, default 0, negative → 0; return a positive numeric id;
  `clearTimeout`/`clearInterval` cancel by id.
* **console**: `log`, `info`, `warn`, `error`, `debug` → `__lean.log(level, text)`; arguments are
  joined with a space: strings as-is, numbers/booleans via `String`, objects via `JSON.stringify`
  (fallback `String(x)`), `undefined`/`null` as `"undefined"`/`"null"`.
* **location**: object with `href`, `protocol`, `host`, `hostname`, `port`, `pathname`, `search`,
  `hash`, `origin`, `toString()` returning `href`; `assign`/`replace`/`reload` are no-ops.
* **navigator**: `userAgent` (`__lean.userAgent`), `language: "en-US"`, `languages: ["en-US"]`,
  `platform: "Win32"`, `onLine: true`, `cookieEnabled: true`.
* **Storage**: `localStorage` / `sessionStorage` objects with `getItem(key)` (string or `null`),
  `setItem(key, value)` (both coerced with `String`), `removeItem(key)`, `clear()`, `key(index)`,
  `length` (getter), backed by `__lean.storageGet/Set/Remove/Keys("local"|"session", ...)`.
* **fetch(input, init)**: returns a Promise; calls `__lean.fetch(method, String(input), body)`,
  parses the JSON result; on `error` non-empty rejects with `new TypeError(error)`; otherwise
  resolves with a Response-like object: `ok` (status 200–299), `status`, `statusText`,
  `url`, `headers.get(name)` (case-insensitive; the native result carries no headers, so return
  `null`), `text()` → Promise of the body, `json()` → Promise of `JSON.parse(body)` (rejects on
  invalid JSON), `clone()`.
* `alert(msg)` / `confirm(msg)` / `prompt(msg, def)` call `__lean.dialog(kind, String(msg))` and
  return `undefined` / `false` / `null`.
* `atob` / `btoa` (Latin-1 semantics, throw on invalid input), `queueMicrotask(fn)`,
  `requestAnimationFrame(fn)` → `setTimeout(() => fn(Date.now()), 16)`, `cancelAnimationFrame`.
* `document.currentScript` may be `null`; `document.write` is not supported.
* `window` also exposes `Event`, `CustomEvent`, `Node`, `Element`, `HTMLElement`, `Text`,
  `Comment`, `Document`, `getComputedStyle(el)` → an object whose `getPropertyValue(name)` reads
  `el.style.getPropertyValue(name)`.

## Engine integration (`src/engine.rs`)

```rust
let doc = Document::parse_html(source, url.clone());
let js = crate::js::run_document(&doc);
let title = doc.title();
let text = doc.text_content();
// ... existing layout/paint ...
Rendered { ..., scripts_run: js.scripts_run, js_errors: js.errors, console_output: js.console, local_storage: js.local_storage }
```

`Document::text_content()` skips `<script>`/`<style>`/`<head>` (already the case), so script text
never leaks into `Rendered.text`.

## Known limits for M3 (document, do not work around)

* No modules (`<script type="module">`, `import`/`export`), no dynamic `import()`, no workers.
* No real event loop: timers run once during load (virtual clock, 1 s window, 256 callbacks), then
  the runtime is discarded. DOM changes made by event handlers after load are M4.
* `fetch` is synchronous under the hood (GET only, no headers/credentials/CORS); promises resolve
  through the QuickJS job queue.
* No cookies, no `history.pushState`, no `XMLHttpRequest`, no `MutationObserver`, no `iframe`,
  no `document.write`, no CSSOM (`el.style` only writes the inline attribute; layout reads it).
* Scripts inserted after parsing (`appendChild(script)`) are not executed. `defer`/`async` ignored
  (all scripts run in document order after parsing).
* localStorage/sessionStorage are in-memory for one document render (reported in `ScriptOutput`).
