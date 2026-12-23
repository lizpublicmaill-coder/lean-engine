# Engine API (planned, M4)

The browser shell (Lean, or any other shell) should drive the engine through a small contract that maps onto
what a `WebContents`-style view exposes. M1 already produces the data behind most of it; M4 packages it as a
stateful, event-driven API. This file is a sketch, not a stable interface yet.

```rust
// One engine process can host many sessions; a session owns cookies, cache and storage.
let engine = Engine::new(EngineConfig::default())?;
let session = engine.session("persist:main");

// A view is one tab's page. It owns a DOM, layout and (from M3) a JS context.
let view = session.create_view(ViewOptions { width: 1280, height: 800 })?;
view.navigate("https://example.com/")?;
```

## Events the shell needs

| Event | Payload | Used for |
|---|---|---|
| `url-changed` | url, can_go_back, can_go_forward | address bar |
| `title-changed` | title | tab title |
| `favicon-changed` | url | tab icon |
| `loading` | started / stopped | spinner, reload/stop button |
| `crashed` | reason | tab crash recovery |

## Methods the shell needs

- `navigate(url)`, `back()`, `forward()`, `reload()`, `stop()`
- `set_bounds(x, y, w, h)`, `set_visible(bool)`, `focus()`
- `history()` / `restore_history(entries, index)` — for discarded tabs
- `has_unsaved_input()` — typed values in inputs/textareas/contenteditable (discard guard)
- `freeze()` / `resume()` — pause timers, animation frames and media while a background tab is idle
- `discard()` — drop DOM/layout/JS, keep URL/title/favicon/history; restoring re-navigates
- `memory_usage()` — engine-attributable bytes for the shell's Memory Saver and benchmarks
- `capture_png(width, height, scroll_y)` — current M1 pipeline, useful for tests and previews

## Mapping to M1 code

| API concept | M1 building block |
|---|---|
| navigation | `net::fetch`, `engine::render_url` |
| document | `dom::Document` |
| layout / paint | `layout::layout_document`, `paint::Canvas` |
| link hit testing | `layout::LinkRect` |
| `capture_png` | `engine::render_source` |

M4 wraps these in long-lived `Session` / `View` objects with an event queue, incremental relayout and
resource limits. Until then the shell can use the CLI or call `render_*` directly for previews.
