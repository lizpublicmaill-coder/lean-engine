//! M3: JavaScript execution through QuickJS (`rquickjs`).
//!
//! Rust owns the document tree and embeds QuickJS. The browser environment
//! (`window`, `document`, DOM wrappers, events, timers, storage, `fetch`) is
//! plain JavaScript in `prelude.js`, evaluated before any page script; it talks
//! to Rust only through the global `__lean` object registered by `native.rs`.
//! See `docs/m3-js-contract.md` for the full contract.

mod fragment;
mod native;

use std::cell::RefCell;
use std::rc::Rc;

use markup5ever_rcdom::{Handle, NodeData};
use rquickjs::{CaughtError, CatchResultExt, Context, Ctx, Runtime, Value};
use url::Url;

use crate::dom::Document;
use crate::js::native::JsState;

const PRELUDE: &str = include_str!("prelude.js");
const MEMORY_LIMIT: usize = 64 * 1024 * 1024;
const SCRIPT_MAX_BYTES: usize = 2 * 1024 * 1024;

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
                "" | "text/javascript" | "application/javascript" | "application/ecmascript" | "text/ecmascript"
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

fn eval_source(ctx: &Ctx<'_>, source: &str) -> Result<(), String> {
    match ctx.eval::<Value, _>(source).catch(ctx) {
        Ok(_) => Ok(()),
        Err(caught) => Err(describe_caught(caught)),
    }
}

fn drain_jobs(ctx: &Ctx<'_>, state: &Rc<RefCell<JsState>>) {
    if let Err(e) = ctx.drain_jobs() {
        state.borrow_mut().errors.push(format!("jobs: {e:?}"));
    }
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

/// Run every script of the document in order, dispatch `DOMContentLoaded` and
/// `load`, drain timers and promise jobs. Mutates the document tree in place.
/// Never panics; failures are recorded in `errors`.
pub fn run_document(doc: &Document) -> ScriptOutput {
    let state = Rc::new(RefCell::new(JsState::new(doc)));

    let runtime = match Runtime::new() {
        Ok(rt) => rt,
        Err(e) => {
            return ScriptOutput {
                errors: vec![format!("runtime: {e}")],
                ..ScriptOutput::default()
            }
        }
    };
    runtime.set_memory_limit(MEMORY_LIMIT);

    let context = match Context::full(&runtime) {
        Ok(c) => c,
        Err(e) => {
            return ScriptOutput {
                errors: vec![format!("context: {e}")],
                ..ScriptOutput::default()
            }
        }
    };

    let mut scripts_run = 0usize;
    let mut timers_run = 0usize;

    context.with(|ctx| {
        // Snapshot the scripts before running any of them.
        let mut scripts = Vec::new();
        collect_scripts(&doc.dom.document, &mut scripts);

        if let Err(e) = native::install(&ctx, &state) {
            state
                .borrow_mut()
                .errors
                .push(format!("prelude: cannot install native bridge: {e}"));
            return;
        }
        if let Err(msg) = eval_source(&ctx, PRELUDE) {
            state.borrow_mut().errors.push(format!("prelude: {msg}"));
            return;
        }
        drain_jobs(&ctx, &state);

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
                        Some(base) => crate::net::resolve(base, src_trimmed)
                            .ok_or_else(|| "invalid or unsupported URL".to_string()),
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
                    match crate::net::load(&url, SCRIPT_MAX_BYTES) {
                        Ok(bytes) => {
                            scripts_run += 1;
                            let source = String::from_utf8_lossy(&bytes).into_owned();
                            (url.to_string(), source)
                        }
                        Err(e) => {
                            state
                                .borrow_mut()
                                .errors
                                .push(format!("script {url}: {e}"));
                            continue;
                        }
                    }
                }
            } else {
                let text = script_text(node);
                scripts_run += 1;
                (format!("script #{scripts_run}"), text)
            };

            if let Err(msg) = eval_source(&ctx, &source) {
                state.borrow_mut().errors.push(format!("{label}: {msg}"));
            }
            drain_jobs(&ctx, &state);
        }

        match ctx.eval::<i32, _>("__lean.fireLoad()").catch(&ctx) {
            Ok(n) => timers_run = if n > 0 { n as usize } else { 0 },
            Err(caught) => {
                state
                    .borrow_mut()
                    .errors
                    .push(format!("load: {}", describe_caught(caught)));
            }
        }
        drain_jobs(&ctx, &state);
    });

    let st = state.borrow();
    ScriptOutput {
        scripts_run,
        errors: st.errors.clone(),
        console: st.console.clone(),
        timers_run,
        fetch_count: st.fetch_count,
        local_storage: st.local.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        session_storage: st.session.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        dialogs: st.dialogs.clone(),
    }
}
