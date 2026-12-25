//! High-level entry points: render a URL, a file or an HTML string to a PNG.

use std::path::Path;

use url::Url;

use crate::cache::SessionNet;
use crate::dom::Document;
use crate::layout::{layout_document_with_session, DisplayItem, LayoutResult, LinkRect};
use crate::net;
use crate::paint::{self, Canvas, Color, GlyphCache};
use crate::text::Fonts;

const MAX_DOCUMENT_BYTES: usize = 16 * 1024 * 1024;

/// Extra metadata passed into [`render_document`] (everything in [`Rendered`]
/// that is not produced by layout/paint).
#[derive(Clone, Debug, Default)]
pub(crate) struct RenderMeta {
    pub status: u16,
    pub final_url: String,
    pub scripts_run: usize,
    pub js_errors: Vec<String>,
    pub console_output: Vec<String>,
    pub local_storage: Vec<(String, String)>,
}

#[derive(Clone, Debug)]
pub struct RenderOptions {
    pub width: u32,
    pub height: u32,
    /// Vertical scroll offset in CSS pixels.
    pub scroll_y: f32,
}

impl Default for RenderOptions {
    fn default() -> Self {
        RenderOptions {
            width: 1280,
            height: 800,
            scroll_y: 0.0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Rendered {
    pub final_url: String,
    pub title: String,
    pub status: u16,
    pub png: Vec<u8>,
    /// Raw RGBA8 pixels of the rendered viewport (top-left origin), used by the
    /// interactive viewer to blit straight into a window.
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub text: String,
    pub links: Vec<LinkRect>,
    pub document_height: f32,
    pub display_items: usize,
    pub images_rendered: usize,
    pub fonts_loaded: bool,
    /// <script> elements executed while loading the page.
    pub scripts_run: usize,
    /// Script failures (syntax errors, uncaught exceptions, failed loads).
    pub js_errors: Vec<String>,
    /// `console.*` output, one entry per call as "<level>: <text>".
    pub console_output: Vec<String>,
    /// localStorage contents after the scripts ran, sorted by key.
    pub local_storage: Vec<(String, String)>,
}

/// Render an already-parsed (and possibly script-mutated) document to a PNG,
/// raw RGBA pixels and the layout result (for hit testing).
pub(crate) fn render_document(
    doc: &Document,
    width: u32,
    height: u32,
    scroll_y: f32,
    meta: RenderMeta,
) -> Result<(Rendered, LayoutResult), String> {
    render_document_with_session(doc, width, height, scroll_y, meta, None)
}

/// Like [`render_document`], but resolves external stylesheets and images
/// through the session's cookie jar and HTTP cache when `session` is given.
pub(crate) fn render_document_with_session(
    doc: &Document,
    width: u32,
    height: u32,
    scroll_y: f32,
    meta: RenderMeta,
    session: Option<&SessionNet>,
) -> Result<(Rendered, LayoutResult), String> {
    let width = width.clamp(1, 8192) as usize;
    let height = height.clamp(1, 8192) as usize;
    let title = doc.title();
    let text = doc.text_content();

    let fonts = Fonts::load();
    let layout = layout_document_with_session(doc, width as f32, height as f32, &fonts, session);

    let mut canvas = Canvas::new(width, height, Color::WHITE);
    let mut cache = GlyphCache::new();
    let scroll = scroll_y;
    let mut images_rendered = 0usize;

    for item in &layout.items {
        match item {
            DisplayItem::Rect { x, y, w, h, color } => {
                canvas.fill_rect(*x, *y - scroll, *w, *h, *color);
            }
            DisplayItem::Glyphs {
                x,
                baseline,
                text,
                style,
                ..
            } => {
                paint::draw_text(
                    &mut canvas,
                    &fonts,
                    &mut cache,
                    style.font,
                    style.size,
                    *x,
                    *baseline - scroll,
                    text,
                    style.color,
                    style.underline,
                );
            }
            DisplayItem::Image { x, y, w, h, image } => {
                let dw = w.round().max(0.0) as usize;
                let dh = h.round().max(0.0) as usize;
                if dw > 0 && dh > 0 {
                    canvas.draw_rgba(
                        x.round() as i32,
                        (y - scroll).round() as i32,
                        dw,
                        dh,
                        image.width,
                        image.height,
                        &image.rgba,
                    );
                    images_rendered += 1;
                }
            }
        }
    }

    let png = canvas.to_png()?;
    let rgba = canvas.pixels.clone();
    let rendered = Rendered {
        final_url: meta.final_url,
        title,
        status: meta.status,
        png,
        rgba,
        width: width as u32,
        height: height as u32,
        text,
        links: layout.links.clone(),
        document_height: layout.height,
        display_items: layout.items.len(),
        images_rendered,
        fonts_loaded: fonts.has_fonts(),
        scripts_run: meta.scripts_run,
        js_errors: meta.js_errors,
        console_output: meta.console_output,
        local_storage: meta.local_storage,
    };
    Ok((rendered, layout))
}

/// Render an HTML source string. `url` is the base URL for relative resources.
pub fn render_source(
    source: &str,
    url: Option<Url>,
    opts: &RenderOptions,
) -> Result<Rendered, String> {
    let doc = Document::parse_html(source, url.clone());
    // Scripts run before style, layout and paint, so DOM changes they make are rendered.
    let js = crate::js::run_document(&doc);
    let meta = RenderMeta {
        status: 0,
        final_url: url.map(|u| u.to_string()).unwrap_or_default(),
        scripts_run: js.scripts_run,
        js_errors: js.errors,
        console_output: js.console,
        local_storage: js.local_storage,
    };
    let (rendered, _layout) = render_document(&doc, opts.width, opts.height, opts.scroll_y, meta)?;
    Ok(rendered)
}

/// Render a `http`, `https` or `file` URL.
pub fn render_url(input: &str, opts: &RenderOptions) -> Result<Rendered, String> {
    let url = Url::parse(input).map_err(|e| format!("invalid url {input}: {e}"))?;
    match url.scheme() {
        "http" | "https" => {
            let fetched = net::fetch(&url, MAX_DOCUMENT_BYTES)?;
            let source = String::from_utf8_lossy(&fetched.body);
            let mut rendered = render_source(&source, Some(fetched.final_url.clone()), opts)?;
            rendered.status = fetched.status;
            rendered.final_url = fetched.final_url.to_string();
            Ok(rendered)
        }
        "file" => {
            let path = url
                .to_file_path()
                .map_err(|_| format!("invalid file url: {url}"))?;
            let source =
                std::fs::read(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
            let source = String::from_utf8_lossy(&source);
            render_source(&source, Some(url), opts)
        }
        other => Err(format!("unsupported scheme: {other}")),
    }
}

/// Render a local HTML file.
pub fn render_file(path: &Path, opts: &RenderOptions) -> Result<Rendered, String> {
    let abs = path
        .canonicalize()
        .map_err(|e| format!("cannot resolve {}: {e}", path.display()))?;
    let url = Url::from_file_path(&abs)
        .map_err(|_| format!("cannot build file url for {}", abs.display()))?;
    render_url(url.as_str(), opts)
}
