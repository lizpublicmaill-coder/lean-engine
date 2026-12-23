//! Interactive viewer: a platform-independent page model (history, scrolling,
//! link hit testing, resizing) plus a thin native window layer.
//!
//! The model is unit-testable without a display; `viewer_win32.rs` only pumps
//! window messages and blits [`ViewerModel::bgra`] into the client area.

#[cfg(windows)]
#[path = "viewer_win32.rs"]
mod win32;

use std::path::Path;

use url::Url;

use crate::dom::Document;
use crate::engine::{render_source, Rendered, RenderOptions};
use crate::net;

const MAX_DOCUMENT_BYTES: usize = 16 * 1024 * 1024;
const MIN_WIDTH: u32 = 200;
const MIN_HEIGHT: u32 = 150;
const MAX_DIMENSION: u32 = 8192;

/// One entry in the viewer's session history.
#[derive(Clone, Debug)]
pub struct HistoryEntry {
    /// What was navigated to (URL string or file path); used by reload.
    pub target: String,
    pub source: String,
    pub url: Option<Url>,
    pub title: String,
}

/// Platform-independent viewer state.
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
}

impl ViewerModel {
    /// Open a URL or local file and show it at `width` x `height`.
    pub fn open(target: &str, width: u32, height: u32) -> ViewerModel {
        let width = width.clamp(MIN_WIDTH, MAX_DIMENSION);
        let height = height.clamp(MIN_HEIGHT, MAX_DIMENSION);
        let opts = RenderOptions {
            width,
            height,
            scroll_y: 0.0,
        };
        let blank = render_source("<html><body></body></html>", None, &opts)
            .expect("rendering an empty document cannot fail");
        let mut model = ViewerModel {
            width,
            height,
            scroll_y: 0.0,
            history: Vec::new(),
            index: 0,
            title: String::new(),
            url: String::new(),
            document_height: 0.0,
            bgra: rgba_to_bgra(&blank.rgba),
            current: blank,
        };
        model.navigate(target);
        model
    }

    /// Show an in-memory document (used by tests and embedders).
    pub fn open_html(source: &str, url: Option<Url>, width: u32, height: u32) -> ViewerModel {
        let width = width.clamp(MIN_WIDTH, MAX_DIMENSION);
        let height = height.clamp(MIN_HEIGHT, MAX_DIMENSION);
        let target = url.as_ref().map(|u| u.to_string()).unwrap_or_default();
        let entry = HistoryEntry {
            target,
            source: source.to_string(),
            title: Document::parse_html(source, url.clone()).title(),
            url,
        };
        let opts = RenderOptions {
            width,
            height,
            scroll_y: 0.0,
        };
        let current = render_source(source, entry.url.clone(), &opts)
            .unwrap_or_else(|_| render_source("<html><body></body></html>", None, &opts).expect("blank page"));
        let mut model = ViewerModel {
            width,
            height,
            scroll_y: 0.0,
            history: vec![entry],
            index: 0,
            title: String::new(),
            url: String::new(),
            document_height: 0.0,
            bgra: Vec::new(),
            current,
        };
        model.render_current();
        model
    }

    pub fn can_go_back(&self) -> bool {
        self.index > 0
    }

    pub fn can_go_forward(&self) -> bool {
        self.index + 1 < self.history.len()
    }

    /// Navigate to a URL or local path, discarding any forward history.
    pub fn navigate(&mut self, target: &str) {
        let entry = load_entry(target);
        self.history.truncate(self.index + 1);
        self.history.push(entry);
        self.index = self.history.len() - 1;
        self.scroll_y = 0.0;
        self.render_current();
    }

    pub fn go_back(&mut self) -> bool {
        if !self.can_go_back() {
            return false;
        }
        self.index -= 1;
        self.scroll_y = 0.0;
        self.render_current();
        true
    }

    pub fn go_forward(&mut self) -> bool {
        if !self.can_go_forward() {
            return false;
        }
        self.index += 1;
        self.scroll_y = 0.0;
        self.render_current();
        true
    }

    /// Re-fetch the current history entry and render it again.
    pub fn reload(&mut self) -> bool {
        if self.history.is_empty() {
            return false;
        }
        let target = self.history[self.index].target.clone();
        self.history[self.index] = load_entry(&target);
        self.rerender_and_clamp();
        true
    }

    /// Resize the viewport and re-layout the page.
    pub fn resize(&mut self, width: u32, height: u32) -> bool {
        let width = width.clamp(MIN_WIDTH, MAX_DIMENSION);
        let height = height.clamp(MIN_HEIGHT, MAX_DIMENSION);
        if width == self.width && height == self.height {
            return false;
        }
        self.width = width;
        self.height = height;
        self.rerender_and_clamp();
        true
    }

    /// Re-render and make sure the scroll offset still lies inside the new
    /// document height (pages get shorter when the viewport gets wider).
    fn rerender_and_clamp(&mut self) {
        self.render_current();
        let clamped = self.clamp_scroll(self.scroll_y);
        if (clamped - self.scroll_y).abs() >= 0.5 {
            self.scroll_y = clamped;
            self.render_current();
        }
    }

    pub fn max_scroll(&self) -> f32 {
        (self.document_height - self.height as f32).max(0.0)
    }

    fn clamp_scroll(&self, y: f32) -> f32 {
        if !y.is_finite() {
            return 0.0;
        }
        y.clamp(0.0, self.max_scroll())
    }

    /// Scroll to an absolute offset (clamped to the document). Returns whether
    /// the image changed.
    pub fn scroll_to(&mut self, y: f32) -> bool {
        let target = self.clamp_scroll(y);
        if (target - self.scroll_y).abs() < 0.5 {
            return false;
        }
        self.scroll_y = target;
        self.render_current();
        true
    }

    /// Scroll by a pixel delta (positive scrolls down).
    pub fn scroll_by(&mut self, dy: f32) -> bool {
        self.scroll_to(self.scroll_y + dy)
    }

    /// Click at viewport coordinates. Follows a link when one is hit.
    pub fn click(&mut self, x: f32, y: f32) -> bool {
        let content_y = y + self.scroll_y;
        let hit = self
            .current
            .links
            .iter()
            .rev()
            .find(|l| x >= l.x && x < l.x + l.w && content_y >= l.y && content_y < l.y + l.h)
            .map(|l| l.url.clone());
        match hit {
            Some(url) => {
                self.navigate(&url);
                true
            }
            None => false,
        }
    }

    fn render_current(&mut self) {
        let entry = match self.history.get(self.index) {
            Some(e) => e.clone(),
            None => return,
        };
        let opts = RenderOptions {
            width: self.width,
            height: self.height,
            scroll_y: self.scroll_y,
        };
        let rendered = match render_source(&entry.source, entry.url.clone(), &opts) {
            Ok(r) => r,
            Err(err) => match render_source(&error_html(&err), None, &opts) {
                Ok(r) => r,
                Err(_) => self.current.clone(),
            },
        };

        self.url = entry
            .url
            .as_ref()
            .map(|u| u.to_string())
            .unwrap_or_else(|| entry.target.clone());
        self.title = if !rendered.title.is_empty() {
            rendered.title.clone()
        } else if !entry.title.is_empty() {
            entry.title.clone()
        } else {
            self.url.clone()
        };
        self.document_height = rendered.document_height;
        self.bgra = rgba_to_bgra(&rendered.rgba);
        self.current = rendered;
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

fn load_entry(target: &str) -> HistoryEntry {
    match fetch_page(target) {
        Ok((source, url, title)) => HistoryEntry {
            target: target.to_string(),
            source,
            url,
            title,
        },
        Err(err) => HistoryEntry {
            target: target.to_string(),
            source: error_html(&err),
            url: None,
            title: "Error".to_string(),
        },
    }
}

/// Fetch a page and return `(source, final url, title)`. Network and file
/// errors become an error page instead of aborting the viewer.
fn fetch_page(target: &str) -> Result<(String, Option<Url>, String), String> {
    let target = target.trim();
    if target.is_empty() {
        return Err("no address given".to_string());
    }
    let lower = target.to_ascii_lowercase();
    let (source, url) = if lower.starts_with("http://") || lower.starts_with("https://") {
        let url = Url::parse(target).map_err(|e| format!("invalid address: {e}"))?;
        let fetched = net::fetch(&url, MAX_DOCUMENT_BYTES)?;
        let source = String::from_utf8_lossy(&fetched.body).to_string();
        (source, fetched.final_url)
    } else if lower.starts_with("file://") {
        let url = Url::parse(target).map_err(|e| format!("invalid address: {e}"))?;
        let path = url
            .to_file_path()
            .map_err(|_| format!("invalid file address: {target}"))?;
        let bytes = std::fs::read(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        (String::from_utf8_lossy(&bytes).to_string(), url)
    } else {
        let path = Path::new(target);
        let abs = path
            .canonicalize()
            .map_err(|e| format!("cannot open {target}: {e}"))?;
        let bytes = std::fs::read(&abs).map_err(|e| format!("cannot read {}: {e}", abs.display()))?;
        let url = Url::from_file_path(&abs).map_err(|_| format!("cannot build a file address for {}", abs.display()))?;
        (String::from_utf8_lossy(&bytes).to_string(), url)
    };
    let title = Document::parse_html(&source, Some(url.clone())).title();
    Ok((source, Some(url), title))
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
