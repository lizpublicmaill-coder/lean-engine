//! Interactive viewer: a platform-independent page model (history, scrolling,
//! link hit testing, resizing) plus a thin native window layer.
//!
//! The model is unit-testable without a display. It owns an `Engine`, a
//! `Session` and a live `View`, and mirrors the view's visible state into the
//! public fields the native layer and tests read. `viewer_win32.rs` only pumps
//! window messages, feeds input into the view and blits [`ViewerModel::bgra`]
//! into the client area.

#[cfg(windows)]
#[path = "viewer_win32.rs"]
mod win32;

use url::Url;

use crate::engine::Rendered;
use crate::session::{Engine, EngineConfig, Session, View, ViewOptions};

const MIN_WIDTH: u32 = 200;
const MIN_HEIGHT: u32 = 150;
const MAX_DIMENSION: u32 = 8192;

/// One entry in the viewer's session history.
#[derive(Clone, Debug)]
pub struct HistoryEntry {
    /// What was navigated to (URL string or file path); kept for compatibility.
    pub target: String,
    /// Source is owned by the live [`View`] now; kept empty for compatibility.
    pub source: String,
    pub url: Option<Url>,
    pub title: String,
}

/// Platform-independent viewer state, backed by a live engine view.
pub struct ViewerModel {
    pub width: u32,
    pub height: u32,
    pub scroll_y: f32,
    pub history: Vec<HistoryEntry>,
    pub index: usize,
    pub current: Rendered,
    pub title: String,
    pub url: String,
    pub document_height: f32,
    /// Viewport pixels in BGRA order, ready for a 32-bit top-down DIB.
    pub bgra: Vec<u8>,
    engine: Engine,
    session: Session,
    view: View,
}

impl ViewerModel {
    fn from_view(engine: Engine, session: Session, view: View) -> ViewerModel {
        let current = view.rendered();
        let bgra = rgba_to_bgra(&current.rgba);
        let mut model = ViewerModel {
            width: 0,
            height: 0,
            scroll_y: 0.0,
            history: Vec::new(),
            index: 0,
            current,
            title: String::new(),
            url: String::new(),
            document_height: 0.0,
            bgra,
            engine,
            session,
            view,
        };
        model.sync();
        model
    }

    /// Mirror the live view into the public fields and drain engine events.
    fn sync(&mut self) {
        let _ = self.engine.poll_events();
        let rendered = self.view.rendered();
        let (_, _, width, height) = self.view.bounds();
        self.width = width.round().clamp(1.0, MAX_DIMENSION as f32) as u32;
        self.height = height.round().clamp(1.0, MAX_DIMENSION as f32) as u32;
        self.scroll_y = self.view.scroll_y();
        self.title = self.view.title();
        self.url = self.view.url();
        self.document_height = self.view.document_height();
        self.history = self
            .view
            .history()
            .into_iter()
            .map(|entry| {
                let url = Url::parse(&entry.url)
                    .ok()
                    .filter(|u| matches!(u.scheme(), "http" | "https" | "file"));
                HistoryEntry {
                    target: entry.url,
                    source: String::new(),
                    url,
                    title: entry.title,
                }
            })
            .collect();
        self.index = self.view.history_index();
        self.bgra = rgba_to_bgra(&rendered.rgba);
        self.current = rendered;
    }

    /// Open a URL or local file and show it at `width` x `height`.
    pub fn open(target: &str, width: u32, height: u32) -> ViewerModel {
        let width = width.clamp(MIN_WIDTH, MAX_DIMENSION);
        let height = height.clamp(MIN_HEIGHT, MAX_DIMENSION);
        let engine = Engine::new(EngineConfig::default()).expect("creating an engine cannot fail");
        let session = engine.session("viewer");
        let view = session.create_view(ViewOptions { width, height });
        let mut model = ViewerModel::from_view(engine, session, view);
        model.navigate(target);
        model
    }

    /// Show an in-memory document (used by tests and embedders).
    pub fn open_html(source: &str, url: Option<Url>, width: u32, height: u32) -> ViewerModel {
        let width = width.clamp(MIN_WIDTH, MAX_DIMENSION);
        let height = height.clamp(MIN_HEIGHT, MAX_DIMENSION);
        let engine = Engine::new(EngineConfig::default()).expect("creating an engine cannot fail");
        let session = engine.session("viewer");
        let view = session.create_view(ViewOptions { width, height });
        let url = url.as_ref().map(|u| u.to_string());
        let mut model = ViewerModel::from_view(engine, session, view);
        model.view.load_html(source, url.as_deref());
        model.sync();
        model
    }

    pub fn can_go_back(&self) -> bool {
        self.index > 0
    }

    pub fn can_go_forward(&self) -> bool {
        self.index + 1 < self.history.len()
    }

    /// True when the view is showing an engine-generated load/invalid-target
    /// error document without the viewer's "could not be loaded" wording.
    fn needs_error_repair(&self) -> bool {
        self.title == "Error"
            && !self.current.text.contains("could not be loaded")
            && (self.current.text.contains("Could not load")
                || self.current.text.contains("Invalid or unsupported URL"))
    }

    /// Replace an engine error document with the viewer's error document while
    /// keeping the same history (prior entries plus the failed entry).
    fn repair_error_page(&mut self) {
        if !self.needs_error_repair() {
            return;
        }
        let display = self.url.clone();
        let detail = if display.is_empty() {
            "no address given".to_string()
        } else {
            format!("Could not load {display}")
        };
        let html = error_html(&detail);
        let entries = self.view.history();
        let index = self.view.history_index().min(entries.len());
        let prior: Vec<_> = entries.into_iter().take(index).collect();
        let view = self.session.create_view(ViewOptions {
            width: self.width,
            height: self.height,
        });
        if !prior.is_empty() {
            let restore_index = prior.len() - 1;
            view.restore_history(prior, restore_index);
        }
        let url = if display.is_empty() {
            None
        } else {
            Some(display.as_str())
        };
        view.load_html(&html, url);
        let old_id = self.view.id();
        self.engine.close_view(old_id);
        self.view = view;
        self.sync();
    }

    /// Navigate to a URL or local path, discarding any forward history.
    pub fn navigate(&mut self, target: &str) {
        if self.view.navigate(target).is_err() {
            // `View::navigate` only rejects an empty target (or a closed view).
            let display = if target.trim().is_empty() {
                None
            } else {
                Some(target.trim())
            };
            self.view
                .load_html(&error_html("no address given"), display);
        }
        self.sync();
        self.repair_error_page();
    }

    pub fn go_back(&mut self) -> bool {
        let changed = self.view.back();
        self.sync();
        if changed {
            self.repair_error_page();
        }
        changed
    }

    pub fn go_forward(&mut self) -> bool {
        let changed = self.view.forward();
        self.sync();
        if changed {
            self.repair_error_page();
        }
        changed
    }

    /// Re-fetch the current history entry and render it again.
    pub fn reload(&mut self) -> bool {
        let changed = self.view.reload();
        self.sync();
        if changed {
            self.repair_error_page();
        }
        changed
    }

    /// Resize the viewport and re-layout the page.
    pub fn resize(&mut self, width: u32, height: u32) -> bool {
        let width = width.clamp(MIN_WIDTH, MAX_DIMENSION);
        let height = height.clamp(MIN_HEIGHT, MAX_DIMENSION);
        if width == self.width && height == self.height {
            return false;
        }
        self.view.set_bounds(0.0, 0.0, width as f32, height as f32);
        self.sync();
        true
    }

    pub fn max_scroll(&self) -> f32 {
        (self.document_height - self.height as f32).max(0.0)
    }

    /// Scroll to an absolute offset (clamped to the document). Returns whether
    /// the image changed.
    pub fn scroll_to(&mut self, y: f32) -> bool {
        let changed = self.view.set_scroll(y);
        self.sync();
        changed
    }

    /// Scroll by a pixel delta (positive scrolls down).
    pub fn scroll_by(&mut self, dy: f32) -> bool {
        let changed = self.view.scroll_by(dy);
        self.sync();
        changed
    }

    /// Click at viewport coordinates. Follows a link when one is hit.
    pub fn click(&mut self, x: f32, y: f32) -> bool {
        let before_len = self.history.len();
        let before_index = self.index;
        let before_url = self.url.clone();
        self.view.click(x, y);
        self.sync();
        let navigated = self.history.len() != before_len
            || self.index != before_index
            || self.url != before_url;
        self.repair_error_page();
        navigated
    }

    /// Advance the page's JS clock (timers, animations, promise jobs) by `ms`
    /// and refresh the frame. Returns the view's "something changed" flag.
    pub fn advance_time(&mut self, ms: u64) -> bool {
        let changed = self.view.advance_time(ms);
        self.sync();
        if changed {
            self.repair_error_page();
        }
        changed
    }

    /// Forward a key press to the page (e.g. `"ArrowLeft"`, `"Enter"`,
    /// `"Tab"`, `"Delete"`, `"Escape"`). Returns whether the view accepted
    /// input; a visual/DOM change is only known after `sync`, so this is
    /// conservatively `true` unless the view is frozen or discarded.
    pub fn key_down(&mut self, key: &str) -> bool {
        let active = !self.view.is_frozen() && !self.view.is_discarded();
        self.view.key_down(key);
        self.sync();
        if active {
            self.repair_error_page();
        }
        active
    }

    /// Insert text into the focused editable (WM_CHAR / paste path). Returns
    /// conservatively `true` unless the view is frozen or discarded.
    pub fn input_text(&mut self, text: &str) -> bool {
        let active = !self.view.is_frozen() && !self.view.is_discarded();
        self.view.input_text(text);
        self.sync();
        if active {
            self.repair_error_page();
        }
        active
    }
}

/// Convert RGBA8 pixels to BGRA8 for a 32-bit Windows DIB.
pub fn rgba_to_bgra(rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgba.len());
    for px in rgba.chunks_exact(4) {
        out.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
    }
    out
}

fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn error_html(message: &str) -> String {
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>Error</title></head>\
         <body><h1>This page could not be loaded</h1><p>{}</p></body></html>",
        escape_html(message)
    )
}

/// Open the native viewer window. Blocks until the window is closed.
#[cfg(windows)]
pub fn run(target: &str, width: u32, height: u32) -> Result<(), String> {
    win32::run(target, width, height)
}

/// Open the native viewer window. Blocks until the window is closed.
#[cfg(not(windows))]
pub fn run(target: &str, width: u32, height: u32) -> Result<(), String> {
    let _ = (target, width, height);
    Err("the interactive viewer is currently Windows-only; use `lean-engine render` on this platform".to_string())
}
