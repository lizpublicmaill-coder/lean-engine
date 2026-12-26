//! M4: long-lived Engine / Session / View API with session semantics.
//!
//! See `docs/m4-engine-api.md`. `Engine` owns sessions and the event queue,
//! `Session` owns the cookie jar, HTTP cache and per-origin `localStorage`, and
//! `View` is one live tab (history, DOM, QuickJS runtime, layout/paint, input).
//! Handles are cheap cloneable `Rc`/`RefCell` wrappers and are single-threaded
//! like the rest of the engine.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::path::Path;
use std::rc::Rc;

use markup5ever_rcdom::Handle;
use url::Url;

use crate::cache::{HttpCache, SessionNet};
use crate::cookies::CookieJar;
use crate::dom::Document;
use crate::engine::{render_document_with_session, RenderMeta, Rendered};
use crate::js::{start_document, JsOptions, JsRuntime, NavRequest, RuntimeHooks, ScriptOutput};
use crate::paint::{Canvas, Color};

type LocalMap = Rc<RefCell<BTreeMap<String, String>>>;
type OriginStorage = Rc<RefCell<BTreeMap<String, LocalMap>>>;

// ---------------------------------------------------------------------------
// Configuration and small public value types
// ---------------------------------------------------------------------------

/// Engine configuration: resource caps applied globally and per-view.
///
/// Defaults: 16 MiB document cap, 2 MiB script / fetch cap, 64 MiB JS heap per
/// view, 16 MiB session HTTP cache.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineConfig {
    /// Maximum main-document size in bytes. Default 16 MiB.
    pub doc_size_max: usize,
    /// Maximum script size / `fetch()` response size in bytes, and the
    /// per-entry HTTP cache cap. Default 2 MiB.
    pub script_size_max: usize,
    /// Maximum JS heap size in bytes per view. Default 64 MiB.
    pub js_heap_max: usize,
    /// Maximum session HTTP cache size in bytes. Default 16 MiB.
    pub cache_size_max: usize,
}

impl Default for EngineConfig {
    fn default() -> Self {
        EngineConfig {
            doc_size_max: 16 * 1024 * 1024,
            script_size_max: 2 * 1024 * 1024,
            js_heap_max: 64 * 1024 * 1024,
            cache_size_max: 16 * 1024 * 1024,
        }
    }
}

/// Viewport size for a new view, clamped to `1..=8192`. Default 1280x800.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewOptions {
    pub width: u32,
    pub height: u32,
}

impl Default for ViewOptions {
    fn default() -> Self {
        ViewOptions {
            width: 1280,
            height: 800,
        }
    }
}

/// A thin, cheap view identifier. Cloneable and comparable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ViewId(usize);

impl ViewId {
    pub const fn new(id: usize) -> Self {
        ViewId(id)
    }

    pub const fn into_usize(self) -> usize {
        self.0
    }
}

impl From<ViewId> for usize {
    fn from(id: ViewId) -> usize {
        id.0
    }
}

/// One history entry: URL and current document title.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryEntry {
    pub url: String,
    pub title: String,
}

/// Loading lifecycle state carried by [`EngineEvent::Loading`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LoadingState {
    Started,
    Stopped,
}

/// Events queued on the engine and drained by [`Engine::poll_events`].
#[derive(Clone, Debug, PartialEq)]
pub enum EngineEvent {
    Loading {
        view: ViewId,
        state: LoadingState,
    },
    UrlChanged {
        view: ViewId,
        url: String,
        can_go_back: bool,
        can_go_forward: bool,
    },
    TitleChanged {
        view: ViewId,
        title: String,
    },
    FaviconChanged {
        view: ViewId,
        url: String,
    },
    Crashed {
        view: ViewId,
        reason: String,
    },
}

// ---------------------------------------------------------------------------
// Engine
// ---------------------------------------------------------------------------

struct EngineInner {
    config: EngineConfig,
    sessions: RefCell<BTreeMap<String, Session>>,
    views: Rc<RefCell<BTreeMap<ViewId, View>>>,
    queue: Rc<RefCell<VecDeque<EngineEvent>>>,
    next_view: Rc<Cell<usize>>,
}

/// Owns sessions, live views and the event queue.
#[derive(Clone)]
pub struct Engine {
    inner: Rc<EngineInner>,
}

impl Engine {
    /// Create an engine with the given resource caps.
    pub fn new(config: EngineConfig) -> Result<Engine, String> {
        Ok(Engine {
            inner: Rc::new(EngineInner {
                config,
                sessions: RefCell::new(BTreeMap::new()),
                views: Rc::new(RefCell::new(BTreeMap::new())),
                queue: Rc::new(RefCell::new(VecDeque::new())),
                next_view: Rc::new(Cell::new(1)),
            }),
        })
    }

    /// Get (or create) a named session. The name selects a browsing profile
    /// ("persist:main" etc.); each session has its own cookies, cache and
    /// localStorage, and views created from it share those.
    pub fn session(&self, name: &str) -> Session {
        let mut sessions = self.inner.sessions.borrow_mut();
        if let Some(existing) = sessions.get(name) {
            return existing.clone();
        }
        let session = Session {
            inner: Rc::new(SessionInner {
                name: name.to_string(),
                config: self.inner.config.clone(),
                cookie_jar: Rc::new(RefCell::new(CookieJar::new())),
                http_cache: Rc::new(RefCell::new(HttpCache::new(
                    self.inner.config.script_size_max.max(1),
                    self.inner.config.cache_size_max,
                ))),
                storage: Rc::new(RefCell::new(BTreeMap::new())),
                views: self.inner.views.clone(),
                queue: self.inner.queue.clone(),
                next_view: self.inner.next_view.clone(),
            }),
        };
        sessions.insert(name.to_string(), session.clone());
        session
    }

    /// Drain all pending events in FIFO order.
    pub fn poll_events(&self) -> Vec<EngineEvent> {
        self.inner.queue.borrow_mut().drain(..).collect()
    }

    /// Look up a live view by id.
    pub fn view(&self, id: ViewId) -> Option<View> {
        self.inner.views.borrow().get(&id).cloned()
    }

    /// All live views, ordered by id.
    pub fn views(&self) -> Vec<View> {
        self.inner.views.borrow().values().cloned().collect()
    }

    /// Ids of all live views, ordered.
    pub fn view_ids(&self) -> Vec<ViewId> {
        self.inner.views.borrow().keys().copied().collect()
    }

    /// Close a view: drop its content and remove it from the engine. Returns
    /// `false` if no view with that id is live.
    pub fn close_view(&self, id: ViewId) -> bool {
        let removed = self.inner.views.borrow_mut().remove(&id);
        match removed {
            Some(view) => {
                view.discard();
                view.inner.borrow_mut().closed = true;
                true
            }
            None => false,
        }
    }
}

// ---------------------------------------------------------------------------
// Session
// ---------------------------------------------------------------------------

struct SessionInner {
    name: String,
    config: EngineConfig,
    cookie_jar: Rc<RefCell<CookieJar>>,
    http_cache: Rc<RefCell<HttpCache>>,
    storage: OriginStorage,
    views: Rc<RefCell<BTreeMap<ViewId, View>>>,
    queue: Rc<RefCell<VecDeque<EngineEvent>>>,
    next_view: Rc<Cell<usize>>,
}

/// One browsing profile: cookie jar, HTTP cache and localStorage.
#[derive(Clone)]
pub struct Session {
    inner: Rc<SessionInner>,
}

impl Session {
    /// Name this session was created with.
    pub fn name(&self) -> &str {
        &self.inner.name
    }

    /// Create a new view in this session and register it with the engine.
    pub fn create_view(&self, options: ViewOptions) -> View {
        let w = options.width.clamp(1, 8192);
        let h = options.height.clamp(1, 8192);
        let next = self.inner.next_view.get();
        self.inner.next_view.set(next.wrapping_add(1).max(1));
        let id = ViewId(next);
        let view = View {
            inner: Rc::new(RefCell::new(ViewInner::new(id, &self.inner, w, h))),
        };
        self.inner.views.borrow_mut().insert(id, view.clone());
        view
    }

    /// Number of views currently registered (live, not closed) for this
    /// session. Note closed views are removed from the engine registry.
    pub fn view_count(&self) -> usize {
        self.inner
            .views
            .borrow()
            .values()
            .filter(|v| v.inner.borrow().session_name() == self.inner.name.as_str())
            .count()
    }
}

// ---------------------------------------------------------------------------
// View
// ---------------------------------------------------------------------------

/// One tab: history, document, live QuickJS runtime, layout/paint and input.
#[derive(Clone)]
pub struct View {
    inner: Rc<RefCell<ViewInner>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LoadMode {
    /// Truncate forward history and push a new entry.
    Push,
    /// Replace the current entry (or push if history is empty).
    Replace,
    /// Keep the current index (back / forward / reload / restore).
    Keep,
}

struct ViewInner {
    id: ViewId,
    session_name: String,
    closed: bool,
    config: EngineConfig,
    cookie_jar: Rc<RefCell<CookieJar>>,
    http_cache: Rc<RefCell<HttpCache>>,
    /// Shared session cookie/cache network helper for documents, scripts,
    /// `fetch()` and subresources (stylesheets, images).
    net: SessionNet,
    storage: OriginStorage,
    queue: Rc<RefCell<VecDeque<EngineEvent>>>,
    bounds: (f32, f32, f32, f32),
    visible: bool,
    focused: bool,
    frozen: bool,
    discarded: bool,
    scroll_y: f32,
    url: String,
    title: String,
    favicon: String,
    status: u16,
    doc: Option<Document>,
    source_len: usize,
    session_storage: Rc<RefCell<BTreeMap<String, String>>>,
    js: Option<JsRuntime>,
    scripts_run: usize,
    js_output: Option<ScriptOutput>,
    frame: Option<Rendered>,
    layout: Option<crate::layout::LayoutResult>,
    doc_height: f32,
    history: Vec<HistoryEntry>,
    history_index: usize,
    pending_nav: VecDeque<NavRequest>,
    nav_running: bool,
}

// ---------------------------------------------------------------------------
// Small free helpers
// ---------------------------------------------------------------------------

fn clamp_dim(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(1.0, 8192.0)
    } else {
        1.0
    }
}

fn is_web_or_file(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https" | "file")
}

fn origin_key(url: Option<&Url>) -> String {
    match url {
        Some(u) if matches!(u.scheme(), "http" | "https") => u.origin().ascii_serialization(),
        Some(u) if u.scheme() == "file" => "file://".to_string(),
        _ => "null".to_string(),
    }
}

fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

fn error_page_html(message: &str) -> String {
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>Error</title></head>\
         <body><h1>Error</h1><p>{}</p></body></html>",
        html_escape(message)
    )
}

fn find_icon_link(node: &Handle, out: &mut Option<String>) {
    if out.is_some() {
        return;
    }
    if crate::dom::tag_of(node).as_deref() == Some("link") {
        let rel = crate::dom::attr(node, "rel").unwrap_or_default();
        let is_icon = rel
            .split_whitespace()
            .any(|tok| tok.eq_ignore_ascii_case("icon"));
        if is_icon {
            if let Some(href) = crate::dom::attr(node, "href") {
                if !href.trim().is_empty() {
                    *out = Some(href);
                    return;
                }
            }
        }
    }
    for child in node.children.borrow().iter() {
        find_icon_link(child, out);
        if out.is_some() {
            return;
        }
    }
}

/// First `<link rel="icon">` / `<link rel="shortcut icon">` resolved against
/// `base`, or `""` when the document has none.
fn compute_favicon(doc: &Document, base: Option<&Url>) -> String {
    let mut href = None;
    find_icon_link(&doc.dom.document, &mut href);
    let href = match href {
        Some(h) => h.trim().to_string(),
        None => return String::new(),
    };
    if href.is_empty() {
        return String::new();
    }
    match base {
        Some(b) => match b.join(&href) {
            Ok(u) => u.to_string(),
            Err(_) => String::new(),
        },
        None => match Url::parse(&href) {
            Ok(u) => u.to_string(),
            Err(_) => String::new(),
        },
    }
}

/// Fetch an `http(s)` main document with the session's cookies and fresh-only
/// cache. `bypass_cache` is used by `reload()` (and still refreshes the cache).
fn fetch_main(
    net: &SessionNet,
    url: &Url,
    max_bytes: usize,
    bypass_cache: bool,
    initiator_site: Option<&str>,
) -> Result<(u16, Url, Vec<u8>), String> {
    // Main-document loads are top-level navigations: SameSite=Lax cookies are
    // sent on cross-site GET navigations, Strict ones are not.
    let result =
        net.fetch_with_context(url, max_bytes.max(1), bypass_cache, initiator_site, true)?;
    Ok((result.status, result.final_url, result.body))
}

/// The site of the view's current document, used as the initiator for
/// SameSite checks. `None` for blank views and `about:blank` (no host).
fn current_site_for_cookies(url: &str) -> Option<String> {
    Url::parse(url)
        .ok()
        .filter(|u| u.host_str().map_or(false, |h| !h.is_empty()))
        .map(|u| crate::cookies::site_of(&u))
}

fn blank_rendered(width: u32, height: u32, url: &str, title: &str, status: u16) -> Rendered {
    let w = width.clamp(1, 8192);
    let h = height.clamp(1, 8192);
    let canvas = Canvas::new(w as usize, h as usize, Color::WHITE);
    let png = canvas.to_png().unwrap_or_default();
    let rgba = canvas.pixels.clone();
    Rendered {
        final_url: url.to_string(),
        title: title.to_string(),
        status,
        png,
        rgba,
        width: w,
        height: h,
        text: String::new(),
        links: Vec::new(),
        document_height: 0.0,
        display_items: 0,
        images_rendered: 0,
        fonts_loaded: false,
        scripts_run: 0,
        js_errors: Vec::new(),
        console_output: Vec::new(),
        local_storage: Vec::new(),
    }
}

fn js_num(v: f32) -> String {
    if v.is_finite() {
        format!("{v}")
    } else {
        "0".to_string()
    }
}

fn js_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 || c == '\u{2028}' || c == '\u{2029}' => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// True when `new` differs from `cur` only in the fragment.
fn is_hash_only_change(cur: &Url, new: &Url) -> bool {
    cur.scheme() == new.scheme()
        && cur.host_str() == new.host_str()
        && cur.port_or_known_default() == new.port_or_known_default()
        && cur.path() == new.path()
        && cur.query() == new.query()
        && cur.fragment() != new.fragment()
}

impl ViewInner {
    fn new(id: ViewId, session: &SessionInner, width: u32, height: u32) -> ViewInner {
        ViewInner {
            id,
            session_name: session.name.clone(),
            closed: false,
            config: session.config.clone(),
            cookie_jar: session.cookie_jar.clone(),
            http_cache: session.http_cache.clone(),
            net: SessionNet::new(session.cookie_jar.clone(), session.http_cache.clone()),
            storage: session.storage.clone(),
            queue: session.queue.clone(),
            bounds: (0.0, 0.0, width as f32, height as f32),
            visible: true,
            focused: false,
            frozen: false,
            discarded: false,
            scroll_y: 0.0,
            url: String::new(),
            title: String::new(),
            favicon: String::new(),
            status: 0,
            doc: None,
            source_len: 0,
            session_storage: Rc::new(RefCell::new(BTreeMap::new())),
            js: None,
            scripts_run: 0,
            js_output: None,
            frame: None,
            layout: None,
            doc_height: 0.0,
            history: Vec::new(),
            history_index: 0,
            pending_nav: VecDeque::new(),
            nav_running: false,
        }
    }

    fn session_name(&self) -> &str {
        &self.session_name
    }

    fn viewport(&self) -> (u32, u32) {
        let w = self.bounds.2.round().clamp(1.0, 8192.0) as u32;
        let h = self.bounds.3.round().clamp(1.0, 8192.0) as u32;
        (w, h)
    }

    fn emit(&self, event: EngineEvent) {
        self.queue.borrow_mut().push_back(event);
    }

    fn emit_loading(&self, state: LoadingState) {
        self.emit(EngineEvent::Loading {
            view: self.id,
            state,
        });
    }

    fn history_flags(&self) -> (bool, bool) {
        if self.history.is_empty() {
            (false, false)
        } else {
            let can_back = self.history_index > 0;
            let can_forward = self.history_index + 1 < self.history.len();
            (can_back, can_forward)
        }
    }

    fn emit_url_changed(&self) {
        let (can_go_back, can_go_forward) = self.history_flags();
        self.emit(EngineEvent::UrlChanged {
            view: self.id,
            url: self.url.clone(),
            can_go_back,
            can_go_forward,
        });
    }

    fn emit_title_changed(&self) {
        self.emit(EngineEvent::TitleChanged {
            view: self.id,
            title: self.title.clone(),
        });
    }

    fn emit_favicon_changed(&self) {
        self.emit(EngineEvent::FaviconChanged {
            view: self.id,
            url: self.favicon.clone(),
        });
    }

    fn local_map_for(&self, url: Option<&Url>) -> LocalMap {
        let key = origin_key(url);
        let mut st = self.storage.borrow_mut();
        st.entry(key)
            .or_insert_with(|| Rc::new(RefCell::new(BTreeMap::new())))
            .clone()
    }

    fn render_meta(&self, final_url: &str) -> RenderMeta {
        let (js_errors, console_output) = match &self.js {
            Some(js) => {
                let st = js.state();
                let b = st.borrow();
                (b.errors.clone(), b.console.clone())
            }
            None => match &self.js_output {
                Some(out) => (out.errors.clone(), out.console.clone()),
                None => (Vec::new(), Vec::new()),
            },
        };
        let map = self.local_map_for(self.doc.as_ref().and_then(|d| d.url.as_ref()));
        let local_storage: Vec<(String, String)> = map
            .borrow()
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        RenderMeta {
            status: self.status,
            final_url: final_url.to_string(),
            scripts_run: self.scripts_run,
            js_errors,
            console_output,
            local_storage,
        }
    }

    fn render_at(
        &self,
        width: u32,
        height: u32,
        scroll_y: f32,
        final_url: &str,
    ) -> Result<(Rendered, crate::layout::LayoutResult), String> {
        let doc = match &self.doc {
            Some(d) => d,
            None => return Err("no document".to_string()),
        };
        render_document_with_session(
            doc,
            width,
            height,
            scroll_y,
            self.render_meta(final_url),
            Some(&self.net),
        )
    }

    /// Re-layout and repaint the live document at the current viewport and
    /// scroll. Clamps the scroll offset to the (possibly new) document height.
    fn repaint(&mut self) {
        if self.doc.is_none() {
            self.frame = None;
            self.layout = None;
            self.doc_height = 0.0;
            return;
        }
        let (w, h) = self.viewport();
        let url = self.url.clone();
        let (rendered, layout) = match self.render_at(w, h, self.scroll_y, &url) {
            Ok(pair) => pair,
            Err(_) => return,
        };
        let max_scroll = (layout.height - h as f32).max(0.0);
        if self.scroll_y > max_scroll {
            self.scroll_y = max_scroll;
            if let Ok((r2, l2)) = self.render_at(w, h, self.scroll_y, &url) {
                self.doc_height = l2.height;
                self.frame = Some(r2);
                self.layout = Some(l2);
                return;
            }
        }
        self.doc_height = layout.height;
        self.frame = Some(rendered);
        self.layout = Some(layout);
    }

    fn update_entry_title(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let idx = self.history_index.min(self.history.len() - 1);
        self.history[idx].title = self.title.clone();
    }

    fn apply_history_load(&mut self, url_str: &str, mode: LoadMode) {
        match mode {
            LoadMode::Push => {
                let keep = if self.history.is_empty() {
                    0
                } else {
                    (self.history_index + 1).min(self.history.len())
                };
                self.history.truncate(keep);
                self.history.push(HistoryEntry {
                    url: url_str.to_string(),
                    title: String::new(),
                });
                self.history_index = self.history.len() - 1;
            }
            LoadMode::Replace => {
                if self.history.is_empty() {
                    self.history.push(HistoryEntry {
                        url: url_str.to_string(),
                        title: String::new(),
                    });
                    self.history_index = 0;
                } else {
                    let idx = self.history_index.min(self.history.len() - 1);
                    self.history[idx] = HistoryEntry {
                        url: url_str.to_string(),
                        title: String::new(),
                    };
                    self.history_index = idx;
                }
            }
            LoadMode::Keep => {
                if self.history.is_empty() {
                    self.history.push(HistoryEntry {
                        url: url_str.to_string(),
                        title: String::new(),
                    });
                    self.history_index = 0;
                } else {
                    let idx = self.history_index.min(self.history.len() - 1);
                    self.history_index = idx;
                    self.history[idx].url = url_str.to_string();
                    self.history[idx].title = String::new();
                }
            }
        }
    }

    fn collect_nav(&mut self) {
        let reqs: Vec<NavRequest> = match self.js.as_ref() {
            Some(js) => {
                let st = js.state();
                let mut b = st.borrow_mut();
                b.nav_requests.drain(..).collect()
            }
            None => Vec::new(),
        };
        self.pending_nav.extend(reqs);
    }

    fn run_pending(&mut self) {
        if self.nav_running {
            return;
        }
        self.nav_running = true;
        let mut guard = 0usize;
        loop {
            if self.closed {
                break;
            }
            self.collect_nav();
            let Some(req) = self.pending_nav.pop_front() else {
                break;
            };
            guard += 1;
            if guard > 32 {
                self.pending_nav.clear();
                break;
            }
            self.apply_nav_request(req);
        }
        self.nav_running = false;
    }

    fn apply_nav_request(&mut self, req: NavRequest) {
        match req {
            NavRequest::Navigate { url, replace } => {
                let mode = if replace {
                    LoadMode::Replace
                } else {
                    LoadMode::Push
                };
                let raw = url.trim();
                if raw == "about:blank" {
                    self.load_blank(mode, true);
                    return;
                }
                match self.resolve_nav_url(raw) {
                    Some(u) => self.goto_url(u, mode, false, true),
                    None => self.load_invalid_target(raw, mode),
                }
            }
            NavRequest::NavigatePost { url, body } => {
                let raw = url.trim();
                match self.resolve_nav_url(raw) {
                    Some(u) => self.load_post_url(u, body.into_bytes(), LoadMode::Push, true),
                    None => self.load_invalid_target(raw, LoadMode::Push),
                }
            }
            NavRequest::Reload => {
                let _ = self.reload_inner();
            }
            NavRequest::Back => {
                let _ = self.history_move(-1);
            }
            NavRequest::Forward => {
                let _ = self.history_move(1);
            }
            NavRequest::Go(delta) => {
                if delta == 0 {
                    let _ = self.reload_inner();
                } else {
                    let _ = self.history_move(delta as isize);
                }
            }
        }
    }

    /// True when a script-initiated navigation from the current page may go to
    /// `u`. A web page may not navigate to `file:` URLs (that would let page
    /// script read local files); only a `file:` page (or a blank/fresh view)
    /// may follow local links.
    fn script_nav_allowed(&self, u: &Url) -> bool {
        if u.scheme() != "file" {
            return true;
        }
        match Url::parse(&self.url) {
            Ok(cur) => matches!(cur.scheme(), "file") || self.url == "about:blank",
            Err(_) => self.url.is_empty() || self.url == "about:blank",
        }
    }

    fn resolve_nav_url(&self, raw: &str) -> Option<Url> {
        let t = raw.trim();
        if t.is_empty() {
            return None;
        }
        if let Ok(u) = Url::parse(t) {
            return if is_web_or_file(&u) && self.script_nav_allowed(&u) {
                Some(u)
            } else {
                None
            };
        }
        let base = Url::parse(&self.url).ok()?;
        if !is_web_or_file(&base) {
            return None;
        }
        let u = base.join(t).ok()?;
        if is_web_or_file(&u) && self.script_nav_allowed(&u) {
            Some(u)
        } else {
            None
        }
    }

    fn goto_url(&mut self, url: Url, mode: LoadMode, bypass_cache: bool, reset_scroll: bool) {
        if mode != LoadMode::Keep {
            if let Ok(cur) = Url::parse(&self.url) {
                if is_hash_only_change(&cur, &url) {
                    self.apply_hash_nav(url, mode == LoadMode::Replace);
                    return;
                }
            }
        }
        self.load_url(url, mode, bypass_cache, reset_scroll);
    }

    /// Same-document fragment navigation: no reload, just history + UrlChanged.
    fn apply_hash_nav(&mut self, url: Url, replace: bool) {
        let new_s = url.to_string();
        let old_s = self.url.clone();
        if replace {
            if self.history.is_empty() {
                self.history.push(HistoryEntry {
                    url: new_s.clone(),
                    title: self.title.clone(),
                });
                self.history_index = 0;
            } else {
                let idx = self.history_index.min(self.history.len() - 1);
                self.history[idx].url = new_s.clone();
                self.history[idx].title = self.title.clone();
                self.history_index = idx;
            }
        } else {
            let keep = if self.history.is_empty() {
                0
            } else {
                (self.history_index + 1).min(self.history.len())
            };
            self.history.truncate(keep);
            self.history.push(HistoryEntry {
                url: new_s.clone(),
                title: self.title.clone(),
            });
            self.history_index = self.history.len() - 1;
        }
        self.url = new_s.clone();
        if self.url != old_s || !self.history.is_empty() {
            self.emit_url_changed();
        }
        if let Some(js) = &self.js {
            let st = js.state();
            let mut b = st.borrow_mut();
            if let Ok(u) = Url::parse(&new_s) {
                b.current_url = Some(u);
            }
            b.history_length = self.history.len().max(1) as i32;
        }
    }

    /// Fetch/reload a URL and commit the result (or an error page).
    fn load_url(&mut self, url: Url, mode: LoadMode, bypass_cache: bool, reset_scroll: bool) {
        self.emit_loading(LoadingState::Started);
        let max_doc = self.config.doc_size_max.max(1);
        let initiator = current_site_for_cookies(&self.url);
        let outcome: Result<(u16, Url, Vec<u8>), String> = match url.scheme() {
            "http" | "https" => {
                fetch_main(&self.net, &url, max_doc, bypass_cache, initiator.as_deref())
            }
            "file" => {
                let path = url
                    .to_file_path()
                    .map_err(|_| format!("invalid file url: {url}"));
                match path {
                    Ok(p) => match std::fs::read(&p) {
                        Ok(mut bytes) => {
                            if bytes.len() > max_doc {
                                bytes.truncate(max_doc);
                            }
                            Ok((0u16, url.clone(), bytes))
                        }
                        Err(e) => Err(format!("cannot read {}: {e}", p.display())),
                    },
                    Err(e) => Err(e),
                }
            }
            other => Err(format!("unsupported scheme: {other}")),
        };
        match outcome {
            Ok((status, final_url, body)) => {
                let display = final_url.to_string();
                self.commit_loaded(status, Some(final_url), display, body, mode, reset_scroll);
            }
            Err(e) => {
                let html = error_page_html(&format!("Could not load {url}: {e}"));
                let display = url.to_string();
                self.commit_loaded(0, Some(url), display, html.into_bytes(), mode, reset_scroll);
            }
        }
    }

    /// Submit an `application/x-www-form-urlencoded` POST and commit the
    /// response (or an error page). Cookies are sent/stored via the session;
    /// POST responses bypass the HTTP cache.
    fn load_post_url(&mut self, url: Url, body: Vec<u8>, mode: LoadMode, reset_scroll: bool) {
        self.emit_loading(LoadingState::Started);
        let max_doc = self.config.doc_size_max.max(1);
        let initiator = current_site_for_cookies(&self.url);
        let outcome: Result<(u16, Url, Vec<u8>), String> = match url.scheme() {
            "http" | "https" => self
                .net
                .post_with_context(
                    &url,
                    max_doc,
                    "application/x-www-form-urlencoded",
                    &body,
                    initiator.as_deref(),
                    true,
                )
                .map(|result| (result.status, result.final_url, result.body)),
            "file" => Err("POST is not supported for file: URLs".to_string()),
            other => Err(format!("unsupported scheme: {other}")),
        };
        match outcome {
            Ok((status, final_url, body)) => {
                let display = final_url.to_string();
                self.commit_loaded(status, Some(final_url), display, body, mode, reset_scroll);
            }
            Err(e) => {
                let html = error_page_html(&format!("Could not load {url}: {e}"));
                let display = url.to_string();
                self.commit_loaded(0, Some(url), display, html.into_bytes(), mode, reset_scroll);
            }
        }
    }

    fn load_invalid_target(&mut self, target: &str, mode: LoadMode) {
        self.emit_loading(LoadingState::Started);
        let html = error_page_html(&format!("Invalid or unsupported URL: {target}"));
        let display = if target.trim().is_empty() {
            "about:blank".to_string()
        } else {
            target.to_string()
        };
        self.commit_loaded(0, None, display, html.into_bytes(), mode, true);
    }

    fn load_error_for(&mut self, url_str: &str, mode: LoadMode) {
        let display = url_str.to_string();
        let doc_url = Url::parse(url_str).ok().filter(is_web_or_file);
        self.emit_loading(LoadingState::Started);
        let html = error_page_html(&format!("Could not load {url_str}"));
        self.commit_loaded(0, doc_url, display, html.into_bytes(), mode, true);
    }

    fn load_blank(&mut self, mode: LoadMode, reset_scroll: bool) {
        self.emit_loading(LoadingState::Started);
        self.commit_loaded(
            0,
            None,
            "about:blank".to_string(),
            Vec::new(),
            mode,
            reset_scroll,
        );
    }

    /// Shared document commit: parse, update history, start the live JS
    /// runtime, emit UrlChanged/TitleChanged/FaviconChanged/Loading(Stopped),
    /// repaint, and process queued script navigations.
    fn commit_loaded(
        &mut self,
        status: u16,
        doc_url: Option<Url>,
        display_url: String,
        body: Vec<u8>,
        mode: LoadMode,
        reset_scroll: bool,
    ) {
        let source_len = body.len();
        let source = String::from_utf8_lossy(&body).into_owned();
        let doc = Document::parse_html(&source, doc_url.clone());
        self.apply_history_load(&display_url, mode);

        let local = self.local_map_for(doc_url.as_ref());
        let (vp_w, vp_h) = self.viewport();
        let hooks = RuntimeHooks {
            local: Some(local),
            session: Some(self.session_storage.clone()),
            cookie_jar: Some(self.cookie_jar.clone()),
            http_cache: Some(self.http_cache.clone()),
            history_length: self.history.len().max(1) as i32,
            fetch_max_bytes: self.config.script_size_max,
            viewport_w: vp_w as f32,
            viewport_h: vp_h as f32,
        };
        let options = JsOptions {
            memory_limit: self.config.js_heap_max,
            script_max_bytes: self.config.script_size_max,
        };
        let (output, runtime, crash) = start_document(&doc, hooks, options);
        // A view that is already focused notifies a freshly loaded page.
        if let Some(rt) = &runtime {
            if self.focused {
                let _ = rt.call_runtime("windowFocus", "true");
            }
        }
        let scripts_run = output.scripts_run;
        let new_title = doc.title();
        let new_favicon = compute_favicon(&doc, doc_url.as_ref());
        let prev_title = self.title.clone();
        let prev_favicon = self.favicon.clone();

        self.doc = Some(doc);
        self.source_len = source_len;
        self.scripts_run = scripts_run;
        self.status = status;
        self.discarded = false;
        self.doc_height = 0.0;
        self.url = display_url;
        self.title = new_title.clone();
        self.favicon = new_favicon.clone();
        self.update_entry_title();

        // UrlChanged first (after the commit).
        self.emit_url_changed();
        // Runtime creation failure.
        match crash {
            Some(reason) => {
                self.js = None;
                self.js_output = Some(output);
                self.emit(EngineEvent::Crashed {
                    view: self.id,
                    reason,
                });
            }
            None => {
                self.js = runtime;
                self.js_output = None;
            }
        }
        if new_title != prev_title {
            self.emit_title_changed();
        }
        if new_favicon != prev_favicon {
            self.emit_favicon_changed();
        }
        if reset_scroll {
            self.scroll_y = 0.0;
        }
        self.repaint();
        self.emit_loading(LoadingState::Stopped);

        self.collect_nav();
        self.run_pending();
    }

    /// After a JS callback (timer, input, focus): apply history.pushState ops,
    /// diff title/favicon/DOM, emit events and repaint. Returns whether
    /// anything visible/URL/title changed.
    fn sync_after_js(
        &mut self,
        prev_mut: u64,
        _prev_url: &str,
        prev_title: &str,
        prev_favicon: &str,
    ) -> bool {
        let mut changed = false;
        let ops: Vec<(String, bool)> = match self.js.as_ref() {
            Some(js) => {
                let st = js.state();
                let mut b = st.borrow_mut();
                b.history_ops.drain(..).collect()
            }
            None => Vec::new(),
        };
        for (raw, replace) in ops {
            if let Ok(u) = Url::parse(&raw) {
                self.apply_js_history_op(&u, replace);
                changed = true;
            }
        }
        let (cur_mut, new_title, new_favicon) = match &self.js {
            Some(js) => {
                let st = js.state();
                let b = st.borrow();
                let title = self
                    .doc
                    .as_ref()
                    .map(|d| d.title())
                    .unwrap_or_else(|| self.title.clone());
                let base = Url::parse(&self.url)
                    .ok()
                    .or_else(|| self.doc.as_ref().and_then(|d| d.url.clone()));
                let fav = self
                    .doc
                    .as_ref()
                    .map(|d| compute_favicon(d, base.as_ref()))
                    .unwrap_or_default();
                (b.mutation_count, title, fav)
            }
            None => return changed,
        };
        if new_title != prev_title {
            self.title = new_title.clone();
            self.update_entry_title();
            self.emit_title_changed();
            changed = true;
        } else if self.title != new_title {
            self.title = new_title.clone();
            self.update_entry_title();
        }
        if new_favicon != prev_favicon {
            self.favicon = new_favicon.clone();
            self.emit_favicon_changed();
            changed = true;
        } else if self.favicon != new_favicon {
            self.favicon = new_favicon;
        }
        if cur_mut != prev_mut {
            if !changed {
                // DOM-only change: URL/title didn't change but repaint needed.
            }
            self.repaint();
            changed = true;
        } else if changed {
            self.repaint();
        }
        changed
    }

    fn apply_js_history_op(&mut self, url: &Url, replace: bool) {
        let new_s = url.to_string();
        if replace {
            if self.history.is_empty() {
                self.history.push(HistoryEntry {
                    url: new_s.clone(),
                    title: self.title.clone(),
                });
                self.history_index = 0;
            } else {
                let idx = self.history_index.min(self.history.len() - 1);
                self.history[idx] = HistoryEntry {
                    url: new_s.clone(),
                    title: self.title.clone(),
                };
                self.history_index = idx;
            }
        } else {
            let keep = if self.history.is_empty() {
                0
            } else {
                (self.history_index + 1).min(self.history.len())
            };
            self.history.truncate(keep);
            self.history.push(HistoryEntry {
                url: new_s.clone(),
                title: self.title.clone(),
            });
            self.history_index = self.history.len() - 1;
        }
        self.url = new_s;
        self.emit_url_changed();
    }

    fn with_js_callback<F: FnOnce(&JsRuntime)>(&mut self, f: F) {
        let prev = match self.js.as_ref() {
            Some(js) => {
                let st = js.state();
                let b = st.borrow();
                Some((
                    b.mutation_count,
                    self.url.clone(),
                    self.title.clone(),
                    self.favicon.clone(),
                ))
            }
            None => None,
        };
        let Some((prev_mut, prev_url, prev_title, prev_favicon)) = prev else {
            return;
        };
        if let Some(js) = self.js.as_ref() {
            f(js);
        }
        let _ = self.sync_after_js(prev_mut, &prev_url, &prev_title, &prev_favicon);
        self.collect_nav();
        self.run_pending();
    }

    fn advance_inner(&mut self, ms: u64) -> bool {
        let prev = match self.js.as_ref() {
            Some(js) => {
                let st = js.state();
                let b = st.borrow();
                Some((
                    b.mutation_count,
                    self.url.clone(),
                    self.title.clone(),
                    self.favicon.clone(),
                ))
            }
            None => None,
        };
        let Some((prev_mut, prev_url, prev_title, prev_favicon)) = prev else {
            return false;
        };
        if let Some(js) = self.js.as_ref() {
            let _ = js.tick(ms);
        }
        let mut changed = self.sync_after_js(prev_mut, &prev_url, &prev_title, &prev_favicon);
        self.collect_nav();
        if !self.pending_nav.is_empty() {
            self.run_pending();
            changed = true;
        }
        changed
    }

    /// Load the history entry at `target` (index already validated).
    fn load_history_entry(&mut self, target: usize) -> bool {
        self.history_index = target;
        let url_s = self.history[target].url.clone();
        let title_s = self.history[target].title.clone();
        if self.discarded {
            let changed = self.url != url_s;
            self.url = url_s;
            self.title = title_s;
            self.favicon = String::new();
            if changed {
                self.emit_url_changed();
            }
            return true;
        }
        // Same-document fragment change: switch history entry without reload.
        if self.doc.is_some() {
            if let (Ok(cur), Ok(tgt)) = (Url::parse(&self.url), Url::parse(&url_s)) {
                if is_hash_only_change(&cur, &tgt) {
                    self.history_index = target;
                    let changed = self.url != url_s;
                    self.url = url_s.clone();
                    self.title = title_s;
                    if let Some(js) = &self.js {
                        let st = js.state();
                        let mut b = st.borrow_mut();
                        b.current_url = Some(tgt);
                        b.history_length = self.history.len().max(1) as i32;
                        b.bump();
                    }
                    self.repaint();
                    if changed {
                        self.emit_url_changed();
                    }
                    return true;
                }
            }
        }
        if url_s == "about:blank" || url_s.is_empty() {
            self.load_blank(LoadMode::Keep, true);
            return true;
        }
        match Url::parse(&url_s) {
            Ok(u) if is_web_or_file(&u) => {
                self.load_url(u, LoadMode::Keep, false, true);
            }
            _ => {
                self.load_error_for(&url_s, LoadMode::Keep);
            }
        }
        true
    }

    fn history_move(&mut self, delta: isize) -> bool {
        let len = self.history.len();
        if len == 0 {
            return false;
        }
        let cur = self.history_index.min(len - 1) as isize;
        let target = (cur + delta).clamp(0, len as isize - 1) as usize;
        if target == cur as usize {
            return false;
        }
        self.load_history_entry(target)
    }

    fn reload_inner(&mut self) -> bool {
        if self.url.is_empty() {
            return false;
        }
        if self.url == "about:blank" {
            if self.discarded {
                self.load_blank(LoadMode::Replace, false);
                return true;
            }
            return false;
        }
        match Url::parse(&self.url) {
            Ok(u) if is_web_or_file(&u) => {
                self.load_url(u, LoadMode::Replace, true, false);
                true
            }
            _ => {
                self.load_error_for(&self.url.clone(), LoadMode::Replace);
                true
            }
        }
    }

    fn drop_content(&mut self) {
        self.doc = None;
        self.js = None;
        self.js_output = None;
        self.frame = None;
        self.layout = None;
        self.doc_height = 0.0;
        self.source_len = 0;
        self.scripts_run = 0;
        self.discarded = true;
        self.pending_nav.clear();
        self.session_storage = Rc::new(RefCell::new(BTreeMap::new()));
    }

    fn restore_inner(&mut self) -> bool {
        if self.history.is_empty() {
            self.load_blank(LoadMode::Keep, false);
            return true;
        }
        let idx = self.history_index.min(self.history.len() - 1);
        let url_s = self.history[idx].url.clone();
        if url_s == "about:blank" || url_s.is_empty() {
            self.load_blank(LoadMode::Keep, false);
            return true;
        }
        match Url::parse(&url_s) {
            Ok(u) if is_web_or_file(&u) => {
                self.load_url(u, LoadMode::Keep, false, false);
                true
            }
            _ => {
                self.load_error_for(&url_s, LoadMode::Keep);
                true
            }
        }
    }

    fn set_scroll_inner(&mut self, y: f32) -> bool {
        if !y.is_finite() {
            return false;
        }
        let (_, h) = self.viewport();
        let max_scroll = (self.doc_height - h as f32).max(0.0);
        let y = y.max(0.0).min(max_scroll);
        if (y - self.scroll_y).abs() < f32::EPSILON {
            return false;
        }
        self.scroll_y = y;
        if self.doc.is_some() && !self.discarded {
            self.repaint();
        }
        true
    }

    fn hit_node(&self, x: f32, y: f32) -> Option<Handle> {
        let doc_y = y + self.scroll_y;
        if let Some(layout) = &self.layout {
            for hb in layout.hits.iter().rev() {
                if x >= hb.x && x < hb.x + hb.w && doc_y >= hb.y && doc_y < hb.y + hb.h {
                    return Some(hb.node.clone());
                }
            }
        }
        let doc = self.doc.as_ref()?;
        if let Some(body) = crate::dom::find_first(&doc.dom.document, "body") {
            return Some(body);
        }
        Some(doc.dom.document.clone())
    }

    fn hit_id(&self, x: f32, y: f32) -> Option<i32> {
        if self.discarded {
            return None;
        }
        let js = self.js.as_ref()?;
        let node = self.hit_node(x, y)?;
        let st = js.state();
        let id = st.borrow_mut().intern(&node);
        Some(id)
    }

    fn call_mouse(&mut self, method: &str, x: f32, y: f32) {
        if self.closed || self.frozen || self.discarded {
            return;
        }
        let Some(id) = self.hit_id(x, y) else {
            return;
        };
        let args = format!("{id}, {}, {}", js_num(x), js_num(y));
        self.with_js_callback(|js| {
            let _ = js.call_runtime(method, &args);
        });
    }
}

// ---------------------------------------------------------------------------
// Public View methods
// ---------------------------------------------------------------------------

impl View {
    /// Unique identifier of this view.
    pub fn id(&self) -> ViewId {
        self.inner.borrow().id
    }

    /// Navigate to an `http(s)://` / `file://` URL or local path. Network,
    /// parse and read errors become an error page (title `Error`). Returns
    /// `Err` only for an empty target (or a closed view).
    pub fn navigate(&self, target: &str) -> Result<(), String> {
        let mut inner = self.inner.borrow_mut();
        if inner.closed {
            return Err("view is closed".to_string());
        }
        let t = target.trim();
        if t.is_empty() {
            return Err("empty target".to_string());
        }
        match resolve_target(&inner, t) {
            Some(url) => {
                inner.goto_url(url, LoadMode::Push, false, true);
            }
            None => {
                inner.load_invalid_target(t, LoadMode::Push);
            }
        }
        Ok(())
    }

    /// Commit an in-memory HTML document as a new history entry. `url` is the
    /// document URL (`about:blank` when omitted).
    pub fn load_html(&self, source: &str, url: Option<&str>) {
        let mut inner = self.inner.borrow_mut();
        if inner.closed {
            return;
        }
        let display = match url {
            Some(s) if !s.trim().is_empty() => s.trim().to_string(),
            _ => "about:blank".to_string(),
        };
        let doc_url = Url::parse(&display).ok().filter(is_web_or_file);
        inner.emit_loading(LoadingState::Started);
        inner.commit_loaded(
            0,
            doc_url,
            display,
            source.as_bytes().to_vec(),
            LoadMode::Push,
            true,
        );
    }

    /// Move one step back in history; `false` at the beginning.
    pub fn back(&self) -> bool {
        let mut inner = self.inner.borrow_mut();
        if inner.closed {
            return false;
        }
        inner.history_move(-1)
    }

    /// Move one step forward in history; `false` at the end.
    pub fn forward(&self) -> bool {
        let mut inner = self.inner.borrow_mut();
        if inner.closed {
            return false;
        }
        inner.history_move(1)
    }

    /// Re-fetch the current history entry bypassing the cache (refreshing it).
    pub fn reload(&self) -> bool {
        let mut inner = self.inner.borrow_mut();
        if inner.closed {
            return false;
        }
        inner.reload_inner()
    }

    /// Cancel an in-progress load. Loading is synchronous in M4, so this is a
    /// no-op returning `false`.
    pub fn stop(&self) -> bool {
        false
    }

    /// Copy of the view's history entries.
    pub fn history(&self) -> Vec<HistoryEntry> {
        self.inner.borrow().history.clone()
    }

    /// Current index into [`View::history`].
    pub fn history_index(&self) -> usize {
        let inner = self.inner.borrow();
        if inner.history.is_empty() {
            0
        } else {
            inner.history_index.min(inner.history.len() - 1)
        }
    }

    /// Install a saved history without loading; the view becomes discarded
    /// until [`View::restore`] or another load. `index` is clamped.
    pub fn restore_history(&self, entries: Vec<HistoryEntry>, index: usize) {
        let mut inner = self.inner.borrow_mut();
        if inner.closed {
            return;
        }
        inner.history = entries;
        inner.history_index = if inner.history.is_empty() {
            0
        } else {
            index.min(inner.history.len() - 1)
        };
        inner.drop_content();
        let entry = inner
            .history
            .get(inner.history_index)
            .map(|e| (e.url.clone(), e.title.clone()));
        match entry {
            Some((url, title)) => {
                inner.url = url;
                inner.title = title;
            }
            None => {
                inner.url.clear();
                inner.title.clear();
                inner.favicon.clear();
            }
        }
        inner.emit_url_changed();
    }

    /// Drop DOM, JS runtime, layout and pixels. URL, title, favicon, history,
    /// index and scroll survive.
    pub fn discard(&self) {
        let mut inner = self.inner.borrow_mut();
        if inner.closed {
            return;
        }
        inner.drop_content();
    }

    /// Re-navigate the current history entry after [`View::discard`]. Returns
    /// `false` when the view was not discarded.
    pub fn restore(&self) -> bool {
        let mut inner = self.inner.borrow_mut();
        if inner.closed || !inner.discarded {
            return false;
        }
        inner.restore_inner()
    }

    /// Whether the page content is currently dropped.
    pub fn is_discarded(&self) -> bool {
        self.inner.borrow().discarded
    }

    /// Background-tab throttling: while frozen, `advance_time` and input are
    /// ignored and the JS clock does not move.
    pub fn freeze(&self) {
        let mut inner = self.inner.borrow_mut();
        if !inner.closed {
            inner.frozen = true;
        }
    }

    /// Resume from a frozen state.
    pub fn resume(&self) {
        let mut inner = self.inner.borrow_mut();
        if !inner.closed {
            inner.frozen = false;
        }
    }

    /// Whether the view is frozen.
    pub fn is_frozen(&self) -> bool {
        self.inner.borrow().frozen
    }

    /// Position and size. A size change re-lays out and repaints immediately;
    /// returns `true` when the size changed.
    pub fn set_bounds(&self, x: f32, y: f32, w: f32, h: f32) -> bool {
        let mut inner = self.inner.borrow_mut();
        if inner.closed {
            return false;
        }
        let nw = clamp_dim(w);
        let nh = clamp_dim(h);
        let old = inner.bounds;
        let changed = nw != old.2 || nh != old.3;
        inner.bounds = (x, y, nw, nh);
        if changed {
            if let Some(js) = &inner.js {
                let _ = js.call_runtime("setViewport", &format!("{nw}, {nh}"));
            }
        }
        if changed && inner.doc.is_some() && !inner.discarded {
            inner.repaint();
        }
        changed
    }

    /// Current bounds `(x, y, width, height)`.
    pub fn bounds(&self) -> (f32, f32, f32, f32) {
        self.inner.borrow().bounds
    }

    /// Visibility flag (no implicit freeze).
    pub fn set_visible(&self, visible: bool) {
        let mut inner = self.inner.borrow_mut();
        if !inner.closed {
            inner.visible = visible;
        }
    }

    /// Whether the view is visible.
    pub fn is_visible(&self) -> bool {
        self.inner.borrow().visible
    }

    /// Focus the view and dispatch a window `focus` event into the page.
    pub fn focus(&self) {
        let mut inner = self.inner.borrow_mut();
        if inner.closed || inner.focused {
            return;
        }
        inner.focused = true;
        if inner.discarded || inner.js.is_none() {
            return;
        }
        inner.with_js_callback(|js| {
            let _ = js.call_runtime("windowFocus", "true");
        });
    }

    /// Blur the view and dispatch a window `blur` event into the page.
    pub fn blur(&self) {
        let mut inner = self.inner.borrow_mut();
        if inner.closed || !inner.focused {
            return;
        }
        inner.focused = false;
        if inner.discarded || inner.js.is_none() {
            return;
        }
        inner.with_js_callback(|js| {
            let _ = js.call_runtime("windowFocus", "false");
        });
    }

    /// Whether the view has focus.
    pub fn is_focused(&self) -> bool {
        self.inner.borrow().focused
    }

    /// Current URL ("" for a fresh view, `about:blank` for URL-less HTML).
    pub fn url(&self) -> String {
        self.inner.borrow().url.clone()
    }

    /// Current document title.
    pub fn title(&self) -> String {
        self.inner.borrow().title.clone()
    }

    /// Resolved favicon URL, or `""` when the document has none.
    pub fn favicon_url(&self) -> String {
        self.inner.borrow().favicon.clone()
    }

    /// HTTP status of the current document (0 for file/HTML/error pages).
    pub fn status(&self) -> u16 {
        self.inner.borrow().status
    }

    /// Current vertical scroll offset in CSS pixels.
    pub fn scroll_y(&self) -> f32 {
        self.inner.borrow().scroll_y
    }

    /// Total document height from the last layout.
    pub fn document_height(&self) -> f32 {
        self.inner.borrow().doc_height
    }

    /// Set the vertical scroll offset, clamped to `0..=(document_height - height)`.
    /// Returns whether the offset changed.
    pub fn set_scroll(&self, y: f32) -> bool {
        let mut inner = self.inner.borrow_mut();
        if inner.closed {
            return false;
        }
        inner.set_scroll_inner(y)
    }

    /// Scroll by `dy` pixels; returns whether the offset changed.
    pub fn scroll_by(&self, dy: f32) -> bool {
        let mut inner = self.inner.borrow_mut();
        if inner.closed {
            return false;
        }
        let target = inner.scroll_y + dy;
        inner.set_scroll_inner(target)
    }

    /// Render the live DOM at any viewport/scroll without changing view state.
    /// Restores a discarded view first.
    pub fn snapshot(&self, width: u32, height: u32, scroll_y: f32) -> Rendered {
        let mut inner = self.inner.borrow_mut();
        if inner.closed {
            return blank_rendered(width, height, "", "", 0);
        }
        let w = width.clamp(1, 8192);
        let h = height.clamp(1, 8192);
        if inner.discarded {
            inner.restore_inner();
        }
        if inner.doc.is_some() {
            let url = inner.url.clone();
            if let Ok((rendered, _layout)) = inner.render_at(w, h, scroll_y, &url) {
                return rendered;
            }
        }
        blank_rendered(w, h, &inner.url, &inner.title, inner.status)
    }

    /// PNG bytes of the live DOM at `(width, height, scroll_y)`.
    pub fn capture_png(&self, width: u32, height: u32, scroll_y: f32) -> Vec<u8> {
        self.snapshot(width, height, scroll_y).png
    }

    /// Clone of the current viewport frame if the view is live. For a
    /// discarded/empty view returns an empty frame carrying URL/title/status.
    pub fn rendered(&self) -> Rendered {
        let inner = self.inner.borrow();
        if let Some(frame) = &inner.frame {
            return frame.clone();
        }
        Rendered {
            final_url: inner.url.clone(),
            title: inner.title.clone(),
            status: inner.status,
            png: Vec::new(),
            rgba: Vec::new(),
            width: 0,
            height: 0,
            text: String::new(),
            links: Vec::new(),
            document_height: 0.0,
            display_items: 0,
            images_rendered: 0,
            fonts_loaded: false,
            scripts_run: inner.scripts_run,
            js_errors: Vec::new(),
            console_output: Vec::new(),
            local_storage: Vec::new(),
        }
    }

    /// Advance the virtual JS clock by `ms`, run due timers (cap 256 per
    /// call), drain promise jobs and process navigation/DOM changes. Returns
    /// `true` when the frame/title/URL changed. Ignored while frozen or
    /// discarded (or for a view that has no runtime).
    pub fn advance_time(&self, ms: u64) -> bool {
        let mut inner = self.inner.borrow_mut();
        if inner.closed || inner.frozen || inner.discarded || inner.js.is_none() {
            return false;
        }
        inner.advance_inner(ms)
    }

    /// Engine-attributable bytes for this view: JS heap via QuickJS
    /// `memory_usage`, DOM estimate, source, frame pixels/PNG/layout. Drops
    /// sharply after [`View::discard`].
    pub fn memory_usage(&self) -> usize {
        let inner = self.inner.borrow();
        let mut bytes = std::mem::size_of::<ViewInner>();
        bytes += inner.url.len() + inner.title.len() + inner.favicon.len();
        for e in &inner.history {
            bytes += std::mem::size_of::<HistoryEntry>() + e.url.len() + e.title.len();
        }
        if let Some(doc) = &inner.doc {
            bytes += inner.source_len;
            bytes += doc.element_count().saturating_mul(192);
            bytes += doc.text_content().len().saturating_mul(2);
        }
        if let Some(js) = &inner.js {
            bytes += js.memory_usage();
        }
        if let Some(frame) = &inner.frame {
            bytes += frame.rgba.len() + frame.png.len() + frame.text.len();
            bytes += frame.js_errors.iter().map(|s| s.len() + 24).sum::<usize>();
            bytes += frame
                .console_output
                .iter()
                .map(|s| s.len() + 24)
                .sum::<usize>();
            bytes += frame.links.len() * std::mem::size_of::<crate::layout::LinkRect>();
        }
        if let Some(layout) = &inner.layout {
            bytes += layout.items.len() * std::mem::size_of::<crate::layout::DisplayItem>();
            bytes += layout.links.len() * std::mem::size_of::<crate::layout::LinkRect>();
            bytes += layout.hits.len() * std::mem::size_of::<crate::layout::HitBox>();
        }
        bytes
    }

    /// Query the live JS timer queue so a shell can drive [`View::advance_time`]
    /// adaptively instead of on a fixed cadence. Returns `(count, ms_until_next)`
    /// where `count` is the number of pending (non‑cancelled) timers and
    /// `ms_until_next` is the delay to the next due timer; when nothing is
    /// pending (or the view has no live runtime) it returns `(0, u32::MAX)`,
    /// which means the shell may stop polling.
    pub fn pending_timers(&self) -> (usize, u32) {
        let inner = self.inner.borrow();
        match inner.js.as_ref() {
            Some(js) => {
                let count = js.pending_timer_count();
                if count == 0 {
                    (0, u32::MAX)
                } else {
                    (count, js.next_timer_in_ms())
                }
            }
            None => (0, u32::MAX),
        }
    }

    /// `true` when the user typed into a text-like input, textarea or
    /// `contenteditable` element (script-assigned values do not count).
    pub fn has_unsaved_input(&self) -> bool {
        let inner = self.inner.borrow();
        match &inner.js {
            Some(js) => {
                let st = js.state();
                let b = st.borrow();
                !b.dirty_flags.is_empty()
            }
            None => false,
        }
    }

    // ----- input ---------------------------------------------------------

    /// Dispatch `mousemove` on the hit target at viewport `(x, y)`.
    pub fn mouse_move(&self, x: f32, y: f32) {
        let mut inner = self.inner.borrow_mut();
        if inner.closed {
            return;
        }
        inner.call_mouse("mouseMove", x, y);
    }

    /// Dispatch `mousedown` on the hit target at viewport `(x, y)`.
    pub fn mouse_down(&self, x: f32, y: f32) {
        let mut inner = self.inner.borrow_mut();
        if inner.closed {
            return;
        }
        inner.call_mouse("mouseDown", x, y);
    }

    /// Dispatch `mouseup` on the hit target at viewport `(x, y)`.
    pub fn mouse_up(&self, x: f32, y: f32) {
        let mut inner = self.inner.borrow_mut();
        if inner.closed {
            return;
        }
        inner.call_mouse("mouseUp", x, y);
    }

    /// Full trusted click at viewport `(x, y)`: `mousedown`, focus default
    /// action, checkbox/radio toggle, `mouseup`, `click`, then the click
    /// default action (submit/reset, label activation or link navigation).
    pub fn click(&self, x: f32, y: f32) {
        let mut inner = self.inner.borrow_mut();
        if inner.closed {
            return;
        }
        inner.call_mouse("mouseClick", x, y);
    }

    /// Dispatch `keydown`, run the key's default action, then dispatch
    /// `keyup` on the focused element (or `<body>`).
    pub fn key_down(&self, key: &str) {
        let mut inner = self.inner.borrow_mut();
        if inner.closed || inner.frozen || inner.discarded {
            return;
        }
        let args = js_str(key);
        inner.with_js_callback(|js| {
            let _ = js.call_runtime("keyDown", &args);
        });
    }

    /// Insert text directly (IME/paste path) into the focused editable and
    /// fire `input`.
    pub fn input_text(&self, text: &str) {
        let mut inner = self.inner.borrow_mut();
        if inner.closed || inner.frozen || inner.discarded {
            return;
        }
        let args = js_str(text);
        inner.with_js_callback(|js| {
            let _ = js.call_runtime("inputText", &args);
        });
    }
}

/// Resolve a public `navigate()` target: an existing local path, an absolute
/// `http`/`https`/`file` URL, or a relative URL against the current URL.
fn resolve_target(inner: &ViewInner, target: &str) -> Option<Url> {
    let path = Path::new(target);
    if path.is_file() {
        if let Ok(abs) = path.canonicalize() {
            if let Ok(u) = Url::from_file_path(&abs) {
                return Some(u);
            }
        }
    }
    match Url::parse(target) {
        Ok(u) => {
            if is_web_or_file(&u) {
                return Some(u);
            }
            return None;
        }
        Err(_) => {}
    }
    if let Ok(base) = Url::parse(&inner.url) {
        if is_web_or_file(&base) {
            if let Ok(u) = base.join(target) {
                if is_web_or_file(&u) {
                    return Some(u);
                }
            }
        }
    }
    None
}
