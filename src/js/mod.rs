//! M3/M4: JavaScript execution through QuickJS (`rquickjs`).
//!
//! Rust owns the document tree and embeds QuickJS. The browser environment
//! (`window`, `document`, DOM wrappers, events, timers, storage, `fetch`) is
//! plain JavaScript in `prelude.js`, evaluated before any page script; it talks
//! to Rust only through the global `__lean` object registered by `native.rs`
//! and calls back into the host through `globalThis.__leanRuntime`.
//! See `docs/m3-js-contract.md` and `docs/m4-engine-api.md`.

mod fragment;
mod native;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use markup5ever_rcdom::{Handle, NodeData};
use rquickjs::{CatchResultExt, CaughtError, Context, Ctx, Runtime, Value};
use url::Url;

use crate::dom::Document;

pub(crate) use crate::js::native::{JsState, NavRequest, RuntimeHooks};

const PRELUDE: &str = include_str!("prelude.js");
const MEMORY_LIMIT: usize = 64 * 1024 * 1024;
const SCRIPT_MAX_BYTES: usize = 2 * 1024 * 1024;
/// Maximum wall-clock time a single script/callback evaluation may run before
/// QuickJS' interrupt handler stops it.
const SCRIPT_TIME_LIMIT_MS: u64 = 2000;

/// Result of running one document's scripts.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScriptOutput {
    /// Number of `<script>` elements executed (inline or external, whether or
    /// not they threw).
    pub scripts_run: usize,
    /// Script-level failures, one string per failure.
    pub errors: Vec<String>,
    /// `console.*` output, one entry per call as `"<level>: <text>"`.
    pub console: Vec<String>,
    /// Number of timer callbacks run by the load drain.
    pub timers_run: usize,
    /// Number of `fetch()` calls made by scripts (successful or not).
    pub fetch_count: usize,
    /// Final localStorage contents, sorted by key.
    pub local_storage: Vec<(String, String)>,
    /// Final sessionStorage contents, sorted by key.
    pub session_storage: Vec<(String, String)>,
    /// alert/confirm/prompt messages in call order.
    pub dialogs: Vec<String>,
}

/// Limits passed to [`start_document`] for a live view.
#[derive(Clone, Copy, Debug)]
pub(crate) struct JsOptions {
    pub memory_limit: usize,
    pub script_max_bytes: usize,
}

impl Default for JsOptions {
    fn default() -> Self {
        JsOptions {
            memory_limit: MEMORY_LIMIT,
            script_max_bytes: SCRIPT_MAX_BYTES,
        }
    }
}

/// A live QuickJS runtime that stays alive for the lifetime of a live view.
/// Keeps `Runtime`, `Context`, the shared [`JsState`] and the per-evaluation
/// time-limit deadline together.
pub struct JsRuntime {
    runtime: Runtime,
    context: Context,
    state: Rc<RefCell<JsState>>,
    deadline: Rc<RefCell<Option<Instant>>>,
}

impl JsRuntime {
    /// Shared native/DOM state behind this runtime (crate-internal).
    pub(crate) fn state(&self) -> Rc<RefCell<JsState>> {
        self.state.clone()
    }

    /// Approximate QuickJS heap usage in bytes.
    pub fn memory_usage(&self) -> usize {
        let m = self.runtime.memory_usage();
        m.malloc_size.max(m.memory_used_size).max(0) as usize
    }

    fn begin(&self) {
        *self.deadline.borrow_mut() =
            Some(Instant::now() + Duration::from_millis(SCRIPT_TIME_LIMIT_MS));
    }

    fn timed_out(&self) -> bool {
        self.deadline
            .borrow()
            .as_ref()
            .map_or(false, |d| Instant::now() >= *d)
    }

    fn clear_deadline(&self) {
        *self.deadline.borrow_mut() = None;
    }

    fn record_error(&self, message: String) {
        self.state.borrow_mut().errors.push(message);
    }

    fn eval_js(&self, ctx: &Ctx<'_>, source: &str) -> Result<(), String> {
        self.begin();
        let result = match ctx.eval::<Value, _>(source).catch(ctx) {
            Ok(_) => Ok(()),
            Err(caught) => Err(describe_caught(caught)),
        };
        let result = result.map_err(|mut msg| {
            if !msg.to_ascii_lowercase().contains("interrupt") && self.timed_out() {
                msg = format!("{msg} (interrupted by the {SCRIPT_TIME_LIMIT_MS}ms time limit)");
            }
            msg
        });
        self.clear_deadline();
        result
    }

    fn drain_jobs_js(&self, ctx: &Ctx<'_>) {
        self.begin();
        if let Err(e) = ctx.drain_jobs() {
            let mut msg = format!("jobs: {e:?}");
            if self.timed_out() {
                msg = format!("{msg} (interrupted by the {SCRIPT_TIME_LIMIT_MS}ms time limit)");
            }
            self.record_error(msg);
        }
        self.clear_deadline();
    }

    /// Call one of the trusted host hooks on `globalThis.__leanRuntime`.
    /// `args` is a pre-built JavaScript argument list (numbers / quoted strings).
    pub(crate) fn call_runtime(&self, method: &str, args: &str) -> Result<(), String> {
        let source = format!(
            "if (globalThis.__leanRuntime && typeof __leanRuntime.{method} === 'function') {{ __leanRuntime.{method}({args}); }}"
        );
        self.context.with(|ctx| {
            let r = self.eval_js(&ctx, &source);
            self.drain_jobs_js(&ctx);
            if let Err(ref msg) = r {
                self.record_error(format!("runtime {method}: {msg}"));
            }
            r
        })
    }

    /// Advance the virtual JS clock by `ms` and run due timers (capped by the
    /// prelude at 256). Returns the number of timer callbacks run.
    pub(crate) fn tick(&self, ms: u64) -> usize {
        let source = format!("__lean.tick({ms})");
        self.context.with(|ctx| {
            self.begin();
            let value = match ctx.eval::<i32, _>(source.as_str()).catch(&ctx) {
                Ok(n) => n.max(0) as usize,
                Err(caught) => {
                    let mut msg = describe_caught(caught);
                    if self.timed_out() {
                        msg = format!(
                            "{msg} (interrupted by the {SCRIPT_TIME_LIMIT_MS}ms time limit)"
                        );
                    }
                    self.record_error(format!("tick: {msg}"));
                    0
                }
            };
            self.clear_deadline();
            self.drain_jobs_js(&ctx);
            value
        })
    }

    /// Query whether the shell has requested engine stop (via `Engine::stop()`).
    /// Returns `true` if `L.stopRequested` is set, `false` otherwise.
    pub(crate) fn stop_requested(&self) -> bool {
        let source = "__lean.stopRequested";
        self.context.with(|ctx| {
            self.begin();
            let value = ctx.eval::<bool, _>(source).catch(&ctx);
            self.clear_deadline();
            // If eval returns an error (e.g. undefined), treat as false.
            match value {
                Ok(b) => b,
                Err(_) => false,
            }
        })
    }

    /// Number of pending (non‑cancelled) JS timers. `0` when the runtime has
    /// nothing scheduled or the helper is absent.
    pub(crate) fn pending_timer_count(&self) -> usize {
        let n = self.context.with(|ctx| {
            let source =
                "(function(){var L=globalThis.__lean;return (L&&typeof L.pendingTimers==='function')?L.pendingTimers():0;})()";
            match ctx.eval::<i32, _>(source).catch(&ctx) {
                Ok(v) => v.max(0),
                Err(_) => 0,
            }
        });
        n as usize
    }

    /// Milliseconds until the next pending timer fires; `u32::MAX` when
    /// nothing is pending (or the runtime is absent).
    pub(crate) fn next_timer_in_ms(&self) -> u32 {
        let n = self.context.with(|ctx| {
            let source =
                "(function(){var L=globalThis.__lean;return (L&&typeof L.nextTimerInMs==='function')?L.nextTimerInMs():-1;})()";
            match ctx.eval::<i32, _>(source).catch(&ctx) {
                Ok(v) => v,
                Err(_) => -1,
            }
        });
        if n < 0 {
            u32::MAX
        } else {
            n.min(u32::MAX as i32) as u32
        }
    }
}

// ---------------------------------------------------------------------------
// Script discovery
// ---------------------------------------------------------------------------

fn collect_scripts(node: &Handle, out: &mut Vec<Handle>) {
    let children: Vec<Handle> = node.children.borrow().clone();
    for child in children {
        let is_script = match &child.data {
            NodeData::Element { name, .. } => (&*name.local).eq_ignore_ascii_case("script"),
            _ => false,
        };
        if is_script {
            out.push(child);
        } else {
            collect_scripts(&child, out);
        }
    }
}

fn script_is_executable(node: &Handle) -> bool {
    if crate::dom::attr(node, "nomodule").is_some() {
        return false;
    }
    match crate::dom::attr(node, "type") {
        Some(t) => {
            let ty = t.trim().to_ascii_lowercase();
            matches!(
                ty.as_str(),
                "" | "text/javascript"
                    | "application/javascript"
                    | "application/ecmascript"
                    | "text/ecmascript"
            )
        }
        None => true,
    }
}

fn script_text(node: &Handle) -> String {
    let mut out = String::new();
    for child in node.children.borrow().iter() {
        if let NodeData::Text { contents } = &child.data {
            out.push_str(&contents.borrow().to_string());
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Evaluation helpers
// ---------------------------------------------------------------------------

fn describe_caught(caught: CaughtError<'_>) -> String {
    match caught {
        CaughtError::Exception(ex) => {
            let name = ex
                .as_object()
                .get::<_, Option<String>>("name")
                .ok()
                .flatten();
            match (name, ex.message()) {
                (Some(n), Some(m)) if !n.is_empty() && n != "Error" => format!("{n}: {m}"),
                (_, Some(m)) => m,
                (Some(n), None) => n,
                (None, None) => ex.stack().unwrap_or_else(|| "exception".to_string()),
            }
        }
        other => format!("{other}"),
    }
}

/// Load one external script through the session's cookies/cache (http/https)
/// or read a local file (only allowed for file-origin/URL-less documents).
fn load_external_script(
    state: &Rc<RefCell<JsState>>,
    url: &Url,
    max_bytes: usize,
) -> Result<String, String> {
    match url.scheme() {
        "http" | "https" => {
            let (_, _, body) = native::session_fetch(state, url, max_bytes)?;
            Ok(String::from_utf8_lossy(&body).into_owned())
        }
        "file" => {
            let path = url
                .to_file_path()
                .map_err(|_| format!("invalid file url: {url}"))?;
            let mut bytes =
                std::fs::read(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
            if bytes.len() > max_bytes {
                bytes.truncate(max_bytes);
            }
            Ok(String::from_utf8_lossy(&bytes).into_owned())
        }
        other => Err(format!("unsupported scheme: {other}")),
    }
}

// ---------------------------------------------------------------------------
// Entry points
// ---------------------------------------------------------------------------

/// One-shot M3 entry point: run every script of the document in order,
/// dispatch `DOMContentLoaded` and `load`, drain timers and promise jobs.
/// Mutates the document tree in place. Never panics; failures are recorded in
/// `errors`.
pub fn run_document(doc: &Document) -> ScriptOutput {
    let (output, _runtime, _crash) =
        start_document(doc, RuntimeHooks::default(), JsOptions::default());
    output
}

/// Start a document in a fresh QuickJS runtime.
///
/// Returns `(output, Some(runtime), None)` on success. When the QuickJS
/// runtime or context cannot be created, `runtime` is `None` and the third
/// element is `Some(reason)`; the caller renders the (unscripted) HTML and
/// emits a `Crashed` event. Never panics.
pub(crate) fn start_document(
    doc: &Document,
    hooks: RuntimeHooks,
    options: JsOptions,
) -> (ScriptOutput, Option<JsRuntime>, Option<String>) {
    let state = Rc::new(RefCell::new(JsState::new(doc)));
    state.borrow_mut().configure(hooks);

    let memory_limit = if options.memory_limit > 0 {
        options.memory_limit
    } else {
        MEMORY_LIMIT
    };
    let script_max_bytes = if options.script_max_bytes > 0 {
        options.script_max_bytes
    } else {
        SCRIPT_MAX_BYTES
    };

    let runtime = match Runtime::new() {
        Ok(rt) => rt,
        Err(e) => {
            let reason = format!("runtime: {e}");
            let output = ScriptOutput {
                errors: vec![reason.clone()],
                ..ScriptOutput::default()
            };
            return (output, None, Some(reason));
        }
    };
    runtime.set_memory_limit(memory_limit);

    let deadline: Rc<RefCell<Option<Instant>>> = Rc::new(RefCell::new(None));
    {
        let handler = deadline.clone();
        runtime.set_interrupt_handler(Some(Box::new(move || {
            handler
                .borrow()
                .as_ref()
                .map_or(false, |d| Instant::now() >= *d)
        })));
    }

    let context = match Context::full(&runtime) {
        Ok(c) => c,
        Err(e) => {
            let reason = format!("context: {e}");
            let output = ScriptOutput {
                errors: vec![reason.clone()],
                ..ScriptOutput::default()
            };
            return (output, None, Some(reason));
        }
    };

    let js_runtime = JsRuntime {
        runtime,
        context,
        state: state.clone(),
        deadline,
    };
    let mut scripts_run = 0usize;
    let mut timers_run = 0usize;

    js_runtime.context.with(|ctx| {
        // Snapshot the scripts before running any of them.
        let mut scripts = Vec::new();
        collect_scripts(&doc.dom.document, &mut scripts);

        if let Err(e) = native::install(&ctx, &state) {
            state
                .borrow_mut()
                .errors
                .push(format!("prelude: cannot install native bridge: {e}"));
        }
        if let Err(msg) = js_runtime.eval_js(&ctx, PRELUDE) {
            state.borrow_mut().errors.push(format!("prelude: {msg}"));
        }
        js_runtime.drain_jobs_js(&ctx);

        for node in &scripts {
            if !script_is_executable(node) {
                continue;
            }
            let (label, source) = if let Some(src_attr) = crate::dom::attr(node, "src") {
                let src_trimmed = src_attr.trim();
                if src_trimmed.is_empty() {
                    // `<script src="">` has no external source to load.
                    let text = script_text(node);
                    scripts_run += 1;
                    let label = format!("script #{scripts_run}");
                    (label, text)
                } else {
                    let resolved: Result<Url, String> = match doc.url.as_ref() {
                        Some(base) => match crate::net::resolve(base, src_trimmed) {
                            Some(u) => Ok(u),
                            None => {
                                // Give file: scripts on web pages their specific
                                // "blocked" error even though `resolve` already
                                // refuses to hand back a file: URL there.
                                match base.join(src_trimmed) {
                                    Ok(u)
                                        if u.scheme() == "file"
                                            && !crate::net::file_scheme_allowed(
                                                doc.url.as_ref(),
                                            ) =>
                                    {
                                        Err("file: URLs are blocked for web pages".to_string())
                                    }
                                    _ => Err("invalid or unsupported URL".to_string()),
                                }
                            }
                        },
                        None => match Url::parse(src_trimmed) {
                            Ok(u) if matches!(u.scheme(), "http" | "https" | "file") => Ok(u),
                            Ok(u) => Err(format!("unsupported scheme: {}", u.scheme())),
                            Err(_) => Err("no base URL".to_string()),
                        },
                    };
                    let url = match resolved {
                        Ok(u) => u,
                        Err(e) => {
                            state
                                .borrow_mut()
                                .errors
                                .push(format!("script {src_trimmed}: {e}"));
                            continue;
                        }
                    };
                    // Origin gating: a document with a web URL may not pull local
                    // files in as external scripts; record the block and skip.
                    if url.scheme() == "file" && !crate::net::file_scheme_allowed(doc.url.as_ref())
                    {
                        state.borrow_mut().errors.push(format!(
                            "script {src_trimmed}: file: URLs are blocked for web pages"
                        ));
                        continue;
                    }
                    match load_external_script(&state, &url, script_max_bytes) {
                        Ok(source) => {
                            scripts_run += 1;
                            (url.to_string(), source)
                        }
                        Err(e) => {
                            state.borrow_mut().errors.push(format!("script {url}: {e}"));
                            continue;
                        }
                    }
                }
            } else {
                let text = script_text(node);
                scripts_run += 1;
                (format!("script #{scripts_run}"), text)
            };

            if let Err(msg) = js_runtime.eval_js(&ctx, &source) {
                state.borrow_mut().errors.push(format!("{label}: {msg}"));
            }
            js_runtime.drain_jobs_js(&ctx);
        }

        // `L.fireLoad()` returns the number of timer callbacks it ran.
        js_runtime.begin();
        match ctx.eval::<i32, _>("__lean.fireLoad()").catch(&ctx) {
            Ok(n) => timers_run = if n > 0 { n as usize } else { 0 },
            Err(caught) => {
                let mut msg = describe_caught(caught);
                if js_runtime.timed_out() {
                    msg = format!("{msg} (interrupted by the {SCRIPT_TIME_LIMIT_MS}ms time limit)");
                }
                state.borrow_mut().errors.push(format!("load: {msg}"));
            }
        }
        js_runtime.clear_deadline();
        js_runtime.drain_jobs_js(&ctx);
    });

    let output = {
        let st = state.borrow();
        let local_storage: Vec<(String, String)> = st
            .local
            .borrow()
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let session_storage: Vec<(String, String)> = st
            .session
            .borrow()
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        ScriptOutput {
            scripts_run,
            errors: st.errors.clone(),
            console: st.console.clone(),
            timers_run,
            fetch_count: st.fetch_count,
            local_storage,
            session_storage,
            dialogs: st.dialogs.clone(),
        }
    };

    (output, Some(js_runtime), None)
}
