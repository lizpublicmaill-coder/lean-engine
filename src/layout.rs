//! Layout: turns a DOM + styles into a flat display list.
//!
//! M1 implements normal flow with block boxes and inline formatting contexts:
//! block children stack vertically (with simple margin collapsing), inline
//! children are collected into lines that wrap at word boundaries, images and
//! form-control placeholders are inline replaced boxes, and links are recorded
//! as rectangles for hit testing.

use std::collections::HashMap;
use std::sync::Arc;

use markup5ever_rcdom::{Handle, NodeData};
use url::Url;

use crate::cache::SessionNet;
use crate::dom::{self, Document};
use crate::net;
use crate::paint::{Color, DecodedImage};
use crate::style::{compute_style, Display, Style, StyleEngine, TextAlign};
use crate::text::{FontKind, Fonts};

#[derive(Clone, Debug)]
pub struct TextStyle {
    pub font: FontKind,
    pub size: f32,
    pub color: Color,
    pub underline: bool,
}

#[derive(Clone, Debug)]
pub enum DisplayItem {
    Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        color: Color,
    },
    Glyphs {
        x: f32,
        baseline: f32,
        text: String,
        style: TextStyle,
        /// Advance width of the run, used to measure shrink-to-fit boxes.
        width: f32,
    },
    Image {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        image: Arc<DecodedImage>,
    },
}

#[derive(Clone, Debug)]
pub struct LinkRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub url: String,
}

#[derive(Clone, Debug)]
pub struct HitBox {
    /// The element that owns this box (never a text/comment node).
    pub node: Handle,
    /// Document coordinates (same space as LinkRect: y is unshifted by scroll).
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

pub struct LayoutResult {
    pub items: Vec<DisplayItem>,
    pub links: Vec<LinkRect>,
    /// Total document height (content may extend below the viewport).
    pub height: f32,
    pub hits: Vec<HitBox>,
}

struct Ctx<'a> {
    fonts: &'a Fonts,
    engine: &'a StyleEngine,
    base_url: Option<Url>,
    session: Option<&'a SessionNet>,
    images: HashMap<String, Option<Arc<DecodedImage>>>,
}

/// Lay out a whole document in a `viewport_width` x `viewport_height` viewport.
pub fn layout_document(
    doc: &Document,
    viewport_width: f32,
    viewport_height: f32,
    fonts: &Fonts,
) -> LayoutResult {
    layout_document_with_session(doc, viewport_width, viewport_height, fonts, None)
}

/// Like [`layout_document`], fetching external stylesheets and images through
/// the session's cookie jar / HTTP cache when `session` is provided.
pub fn layout_document_with_session(
    doc: &Document,
    viewport_width: f32,
    viewport_height: f32,
    fonts: &Fonts,
    session: Option<&SessionNet>,
) -> LayoutResult {
    let vw = viewport_width.max(1.0);
    let engine = StyleEngine::collect_with_session(doc, vw, viewport_height.max(1.0), session);
    let mut ctx = Ctx {
        fonts,
        engine: &engine,
        base_url: doc.url.clone(),
        session,
        images: HashMap::new(),
    };
    let mut out = LayoutResult {
        items: Vec::new(),
        links: Vec::new(),
        height: 0.0,
        hits: Vec::new(),
    };

    if let Some(html) = dom::find_first(&doc.dom.document, "html") {
        let mut style = compute_style(&engine, &html, &Style::root(), vw);
        style.margin_top = 0.0;
        style.margin_right = 0.0;
        style.margin_bottom = 0.0;
        style.margin_left = 0.0;
        let h = layout_block(
            &html,
            &style,
            0.0,
            0.0,
            viewport_width.max(1.0),
            None,
            None,
            &mut ctx,
            &mut out.items,
            &mut out.links,
            &mut out.hits,
        );
        out.height = h;
    }
    out
}

fn text_style(s: &Style) -> TextStyle {
    let mut color = s.color;
    if !s.visible {
        color.a = 0;
    }
    TextStyle {
        font: s.font_kind(),
        size: s.font_size,
        color,
        underline: s.underline,
    }
}

/// Push a block's background and borders into `items`.
fn push_background_and_borders(
    items: &mut Vec<DisplayItem>,
    style: &Style,
    width: f32,
    height: f32,
) {
    if !style.visible {
        return;
    }
    if let Some(bg) = style.background {
        items.push(DisplayItem::Rect {
            x: 0.0,
            y: 0.0,
            w: width,
            h: height,
            color: bg,
        });
    }
    let bc = style.border_color;
    if style.border_top > 0.0 {
        items.push(DisplayItem::Rect {
            x: 0.0,
            y: 0.0,
            w: width,
            h: style.border_top,
            color: bc,
        });
    }
    if style.border_bottom > 0.0 {
        items.push(DisplayItem::Rect {
            x: 0.0,
            y: height - style.border_bottom,
            w: width,
            h: style.border_bottom,
            color: bc,
        });
    }
    if style.border_left > 0.0 {
        items.push(DisplayItem::Rect {
            x: 0.0,
            y: 0.0,
            w: style.border_left,
            h: height,
            color: bc,
        });
    }
    if style.border_right > 0.0 {
        items.push(DisplayItem::Rect {
            x: width - style.border_right,
            y: 0.0,
            w: style.border_right,
            h: height,
            color: bc,
        });
    }
}

/// Horizontal extent (border box) of a block-level child: margins push it in,
/// an explicit `width` (content box) sets its size, otherwise it fills the
/// available space. Returns the child's left edge and border-box width.
fn block_extent(cs: &Style, content_x: f32, content_w: f32) -> (f32, f32) {
    let bp = cs.border_left + cs.border_right + cs.padding_left + cs.padding_right;
    let avail = (content_w - cs.margin_left - cs.margin_right).max(0.0);
    let mut w = match cs.width {
        Some(cw) => (cw + bp).max(0.0),
        None => avail,
    };
    if let Some(max) = cs.max_width {
        w = w.min((max + bp).max(0.0));
    }
    if let Some(min) = cs.min_width {
        w = w.max(min + bp);
    }
    if cs.width.is_none() {
        w = w.min(avail);
    }
    (content_x + cs.margin_left, w)
}

/// Link context for a child element: `<a href>` starts a new link, anything
/// else inherits the current one.
fn child_link_for(node: &Handle, inherited: Option<&str>, ctx: &Ctx) -> Option<String> {
    if dom::tag_of(node).as_deref() == Some("a") {
        if let (Some(href), Some(base)) = (dom::attr(node, "href"), ctx.base_url.as_ref()) {
            if let Some(url) = net::resolve(base, &href) {
                return Some(url.to_string());
            }
        }
        return None;
    }
    inherited.map(|s| s.to_string())
}

/// Lay out one block-level element. `x` / `y` are the top-left of its border
/// box, `border_width` its border-box width. Returns the border-box height.
#[allow(clippy::too_many_arguments)]
fn layout_block(
    node: &Handle,
    style: &Style,
    x: f32,
    y: f32,
    border_width: f32,
    marker: Option<String>,
    link: Option<String>,
    ctx: &mut Ctx,
    items: &mut Vec<DisplayItem>,
    links: &mut Vec<LinkRect>,
    hits: &mut Vec<HitBox>,
) -> f32 {
    let border_width = border_width.max(0.0);
    let content_x = x + style.border_left + style.padding_left;
    let content_y = y + style.border_top + style.padding_top;
    let content_w = (border_width
        - style.border_left
        - style.border_right
        - style.padding_left
        - style.padding_right)
        .max(0.0);

    let hit_index = hits.len();
    let mut local: Vec<DisplayItem> = Vec::new();
    let natural_h = layout_block_contents(
        node, style, content_x, content_y, content_w, link, ctx, &mut local, links, hits,
    );
    let mut content_h = style.height.unwrap_or(natural_h);
    if let Some(min) = style.min_height {
        content_h = content_h.max(min);
    }
    if let Some(max) = style.max_height {
        content_h = content_h.min(max.max(0.0));
    }
    let border_h = content_h
        + style.padding_top
        + style.padding_bottom
        + style.border_top
        + style.border_bottom;
    hits.insert(
        hit_index,
        HitBox {
            node: node.clone(),
            x,
            y,
            w: border_width,
            h: border_h,
        },
    );

    // List markers are drawn in the parent's padding area.
    if let Some(m) = &marker {
        let ts = text_style(style);
        let w = ctx.fonts.text_width(ts.font, ts.size, m);
        let baseline = content_y + ctx.fonts.ascent(ts.font, ts.size);
        local.push(DisplayItem::Glyphs {
            x: content_x - w - 6.0,
            baseline,
            text: m.clone(),
            style: ts,
            width: w,
        });
    }

    // Background first, then borders, then the block's own content on top.
    let mut box_items: Vec<DisplayItem> = Vec::new();
    push_background_and_borders(&mut box_items, style, border_width, border_h);
    for it in box_items {
        items.push(shift_item(&it, x, y));
    }
    items.extend(local);
    border_h
}

/// Lay out the children of a block into `items` / `links`, with the content
/// box starting at (`content_x`, `content_y`) and `content_w` pixels wide.
/// Returns the natural content height.
#[allow(clippy::too_many_arguments)]
fn layout_block_contents(
    node: &Handle,
    style: &Style,
    content_x: f32,
    content_y: f32,
    content_w: f32,
    link: Option<String>,
    ctx: &mut Ctx,
    items: &mut Vec<DisplayItem>,
    links: &mut Vec<LinkRect>,
    hits: &mut Vec<HitBox>,
) -> f32 {
    let mut y_cursor = content_y;
    let mut pending: Vec<InlineItem> = Vec::new();
    let mut prev_mb = 0.0f32;
    let mut li_index = 0usize;

    let children: Vec<Handle> = node.children.borrow().iter().cloned().collect();
    for child in children {
        match &child.data {
            NodeData::Text { contents } => {
                let text = contents.borrow().to_string();
                if text.is_empty() {
                    continue;
                }
                // Whitespace between block boxes does not create line boxes.
                if !style.pre && text.trim().is_empty() {
                    continue;
                }
                pending.push(InlineItem::Text {
                    text,
                    style: text_style(style),
                    link: link.clone(),
                    node: node.clone(),
                    pre: style.pre,
                    nowrap: style.nowrap,
                });
            }
            NodeData::Element { .. } => {
                let cs = compute_style(ctx.engine, &child, style, content_w);
                if cs.display == Display::None {
                    continue;
                }
                if cs.display == Display::Block || cs.list_item {
                    if !pending.is_empty() {
                        y_cursor += prev_mb;
                        prev_mb = 0.0;
                        let h = layout_inline(
                            std::mem::take(&mut pending),
                            content_x,
                            y_cursor,
                            content_w,
                            style.align,
                            ctx,
                            items,
                            links,
                            hits,
                        );
                        y_cursor += h;
                    }
                    y_cursor += cs.margin_top.max(prev_mb);

                    let child_tag = dom::tag_of(&child).unwrap_or_default();
                    let child_link = child_link_for(&child, link.as_deref(), ctx);
                    // A block-level replaced form control must paint its control
                    // box rather than fall through to the generic block layout
                    // (which treats it as an empty container and draws nothing).
                    if matches!(
                        child_tag.as_str(),
                        "input" | "button" | "select" | "textarea"
                    ) && cs.replaced.is_some()
                    {
                        let h = layout_block_control(
                            &child,
                            child_tag.as_str(),
                            &cs,
                            content_x,
                            y_cursor,
                            content_w,
                            child_link.as_deref(),
                            ctx,
                            items,
                            links,
                            hits,
                        );
                        y_cursor += h;
                        prev_mb = cs.margin_bottom;
                        continue;
                    }

                    let (child_x, child_w) = block_extent(&cs, content_x, content_w);

                    let marker = if cs.list_item {
                        li_index += 1;
                        cs.list_style.marker(li_index)
                    } else {
                        None
                    };

                    let h = layout_block(
                        &child, &cs, child_x, y_cursor, child_w, marker, child_link, ctx, items,
                        links, hits,
                    );
                    y_cursor += h;
                    prev_mb = cs.margin_bottom;
                } else {
                    let child_link = child_link_for(&child, link.as_deref(), ctx);
                    if cs.display == Display::InlineBlock {
                        // A direct inline-block child of a block: emit its box
                        // within the inline formatting context being collected.
                        collect_inline_box(
                            &child,
                            &cs,
                            child_link.as_deref(),
                            &mut pending,
                            content_w,
                            ctx,
                        );
                    } else {
                        collect_inline(
                            &child,
                            &cs,
                            child_link.as_deref(),
                            &mut pending,
                            content_w,
                            ctx,
                        );
                    }
                }
            }
            _ => {}
        }
    }

    if !pending.is_empty() {
        y_cursor += prev_mb;
        prev_mb = 0.0;
        let h = layout_inline(
            pending,
            content_x,
            y_cursor,
            content_w,
            style.align,
            ctx,
            items,
            links,
            hits,
        );
        y_cursor += h;
    }
    y_cursor += prev_mb;

    (y_cursor - content_y).max(0.0)
}

enum InlineItem {
    Text {
        text: String,
        style: TextStyle,
        link: Option<String>,
        node: Handle,
        pre: bool,
        nowrap: bool,
    },
    Break,
    Image {
        image: Arc<DecodedImage>,
        w: f32,
        h: f32,
        link: Option<String>,
        node: Handle,
    },
    Box {
        w: f32,
        h: f32,
        bg: Color,
        link: Option<String>,
        node: Handle,
    },
    /// A laid-out inline-block box: internal display items relative to its top-left.
    Block {
        w: f32,
        h: f32,
        items: Vec<DisplayItem>,
        links: Vec<LinkRect>,
        hits: Vec<HitBox>,
        link: Option<String>,
        node: Handle,
    },
}

fn parse_dim(value: &str) -> Option<f32> {
    let v = value.trim().trim_end_matches("px").trim();
    v.parse::<f32>().ok().filter(|n| n.is_finite() && *n > 0.0)
}

fn collect_image(
    node: &Handle,
    link: Option<&str>,
    out: &mut Vec<InlineItem>,
    avail_w: f32,
    ctx: &mut Ctx,
) {
    let src = match dom::attr(node, "src") {
        Some(s) => s,
        None => return,
    };
    let url = match ctx
        .base_url
        .as_ref()
        .and_then(|base| net::resolve(base, &src))
    {
        Some(u) => u,
        None => return,
    };
    // Origin gating + session cookies/cache are handled by `load_resource`:
    // an http/https page may not pull file: images into the render, and
    // failures are cached as `None` in the per-layout image map.
    let key = url.to_string();
    if !ctx.images.contains_key(&key) {
        let decoded =
            net::load_resource(ctx.session, &url, 16 * 1024 * 1024, ctx.base_url.as_ref())
                .ok()
                .and_then(|bytes| DecodedImage::decode(&bytes))
                .map(Arc::new);
        ctx.images.insert(key.clone(), decoded);
    }
    let image = match ctx.images.get(&key).and_then(|entry| entry.clone()) {
        Some(img) => img,
        None => return,
    };

    let iw = image.width as f32;
    let ih = image.height as f32;
    let attr_w = dom::attr(node, "width").and_then(|v| parse_dim(&v));
    let attr_h = dom::attr(node, "height").and_then(|v| parse_dim(&v));
    let (mut w, mut h) = match (attr_w, attr_h) {
        (Some(w), Some(h)) => (w, h),
        (Some(w), None) => (w, if iw > 0.0 { w * ih / iw } else { ih }),
        (None, Some(h)) => (if ih > 0.0 { h * iw / ih } else { iw }, h),
        (None, None) => (iw, ih),
    };
    if avail_w > 0.0 && w > avail_w {
        let scale = avail_w / w;
        w *= scale;
        h *= scale;
    }
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    out.push(InlineItem::Image {
        image,
        w,
        h,
        link: link.map(|s| s.to_string()),
        node: node.clone(),
    });
}

fn collect_descendant_text(node: &Handle, out: &mut String) {
    for child in node.children.borrow().iter() {
        if let NodeData::Text { contents } = &child.data {
            let t = contents.borrow();
            let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
            if !t.is_empty() {
                if !out.is_empty() {
                    out.push(' ');
                }
                out.push_str(&t);
            }
        } else if dom::tag_of(child).is_some() {
            collect_descendant_text(child, out);
        }
    }
}

/// First `<option>` of a `<select>` (or the first one marked `selected`).
fn first_option(node: &Handle, want_selected: bool) -> Option<Handle> {
    for child in node.children.borrow().iter() {
        if dom::tag_of(child).as_deref() == Some("option") {
            if !want_selected || dom::attr(child, "selected").is_some() {
                return Some(child.clone());
            }
        }
        if let Some(found) = first_option(child, want_selected) {
            return Some(found);
        }
    }
    None
}

/// The text a form control displays, without mutating its DOM state.
fn control_display_text(node: &Handle, tag: &str) -> String {
    match tag {
        "button" | "textarea" => {
            let mut text = String::new();
            collect_descendant_text(node, &mut text);
            text
        }
        "select" => {
            let option = first_option(node, true).or_else(|| first_option(node, false));
            match option {
                Some(opt) => {
                    let mut text = String::new();
                    collect_descendant_text(&opt, &mut text);
                    text
                }
                None => String::new(),
            }
        }
        _ => {
            let kind = dom::attr(node, "type")
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase();
            match kind.as_str() {
                "checkbox" | "radio" | "hidden" | "image" | "file" | "range" => String::new(),
                "submit" => dom::attr(node, "value")
                    .filter(|v| !v.is_empty())
                    .unwrap_or_else(|| "Submit".to_string()),
                "reset" => dom::attr(node, "value")
                    .filter(|v| !v.is_empty())
                    .unwrap_or_else(|| "Reset".to_string()),
                "button" => dom::attr(node, "value")
                    .filter(|v| !v.is_empty())
                    .unwrap_or_else(|| "Button".to_string()),
                _ => dom::attr(node, "value").unwrap_or_default(),
            }
        }
    }
}

/// Display items for one form-control box of size `w` x `h`: background box,
/// its displayed text clipped to the box, and (for text controls) a 1px caret
/// after the text. Coordinates are relative to the box's top-left.
fn control_box_items(
    node: &Handle,
    tag: &str,
    style: &Style,
    w: f32,
    h: f32,
    ctx: &mut Ctx,
) -> Vec<DisplayItem> {
    let text = control_display_text(node, tag);
    let ts = text_style(style);
    let mut items: Vec<DisplayItem> = Vec::new();
    let bg = style.background.unwrap_or(Color::rgb(232, 234, 237));
    items.push(DisplayItem::Rect {
        x: 0.0,
        y: 0.0,
        w,
        h,
        color: bg,
    });
    if !text.is_empty() {
        let pad = 4.0f32;
        let max_w = (w - pad * 2.0).max(0.0);
        let mut visible = String::new();
        let mut vis_w = 0.0f32;
        for ch in text.chars() {
            let cw = ctx.fonts.measure(ts.font, ts.size, ch);
            if vis_w + cw > max_w && !visible.is_empty() {
                break;
            }
            visible.push(ch);
            vis_w += cw;
        }
        if !visible.is_empty() {
            let line_h = ctx.fonts.line_height(ts.font, ts.size);
            let baseline = ((h - line_h) / 2.0).max(0.0) + ctx.fonts.ascent(ts.font, ts.size);
            items.push(DisplayItem::Glyphs {
                x: pad,
                baseline,
                text: visible,
                style: ts.clone(),
                width: vis_w,
            });
            if tag != "button" && tag != "select" {
                let caret_h = (ts.size * 1.2).min((h - 4.0).max(1.0)).max(1.0);
                let caret_x = (pad + vis_w + 1.0).min((w - 2.0).max(1.0)).max(1.0);
                items.push(DisplayItem::Rect {
                    x: caret_x,
                    y: ((h - caret_h) / 2.0).max(0.0),
                    w: 1.0,
                    h: caret_h,
                    color: Color::rgb(0, 0, 0),
                });
            }
        }
    }
    items
}

/// Emit one form control as an inline-block: background box, its displayed
/// text laid out inside the box, and (for text controls) a 1px caret after
/// the text. Keeps text, box and caret at the same inline position, unlike
/// the old separate top-level items that pushed the text after the box.
fn push_control(
    node: &Handle,
    tag: &str,
    style: &Style,
    link: Option<&str>,
    out: &mut Vec<InlineItem>,
    ctx: &mut Ctx,
) {
    let (w, h) = match style.replaced {
        Some(v) => v,
        None => return,
    };
    let items = control_box_items(node, tag, style, w, h, ctx);
    out.push(InlineItem::Block {
        w,
        h,
        items,
        links: Vec::new(),
        hits: Vec::new(),
        link: link.map(|s| s.to_string()),
        node: node.clone(),
    });
}

/// Border-box size of a block-level replaced form control. Auto width/height
/// use the control's intrinsic replaced size; explicit CSS width/height and
/// min/max limits follow the same content-box math as block boxes.
fn block_control_size(style: &Style, avail_w: f32) -> Option<(f32, f32)> {
    let (rw, rh) = style.replaced?;
    let bp_h = style.border_left + style.border_right + style.padding_left + style.padding_right;
    let bp_v = style.border_top + style.border_bottom + style.padding_top + style.padding_bottom;
    let avail = (avail_w - style.margin_left - style.margin_right).max(0.0);
    let mut w = match style.width {
        Some(cw) => (cw + bp_h).max(0.0),
        None => rw,
    };
    if let Some(max) = style.max_width {
        w = w.min((max + bp_h).max(0.0));
    }
    if let Some(min) = style.min_width {
        w = w.max(min + bp_h);
    }
    if style.width.is_none() {
        w = w.min(avail);
    }
    let mut h = match style.height {
        Some(ch) => (ch + bp_v).max(0.0),
        None => rh,
    };
    if let Some(min) = style.min_height {
        h = h.max(min + bp_v);
    }
    if let Some(max) = style.max_height {
        h = h.min((max + bp_v).max(0.0));
    }
    Some((w.max(0.0), h.max(0.0)))
}

/// Lay out one block-level form control at (`content_x + margin-left`, `y`)
/// in its parent's content box. Paints the same control box as the inline
/// path, records its hit box/link, and returns its border-box height.
#[allow(clippy::too_many_arguments)]
fn layout_block_control(
    node: &Handle,
    tag: &str,
    style: &Style,
    content_x: f32,
    y: f32,
    content_w: f32,
    link: Option<&str>,
    ctx: &mut Ctx,
    items: &mut Vec<DisplayItem>,
    links: &mut Vec<LinkRect>,
    hits: &mut Vec<HitBox>,
) -> f32 {
    let (w, h) = match block_control_size(style, content_w) {
        Some(size) => size,
        None => return 0.0,
    };
    if w <= 0.0 || h <= 0.0 {
        return 0.0;
    }
    let x = content_x + style.margin_left;
    let local = control_box_items(node, tag, style, w, h, ctx);
    for it in local {
        items.push(shift_item(&it, x, y));
    }
    hits.push(HitBox {
        node: node.clone(),
        x,
        y,
        w,
        h,
    });
    if let Some(url) = link {
        links.push(LinkRect {
            x,
            y,
            w,
            h,
            url: url.to_string(),
        });
    }
    h
}

fn collect_inline(
    node: &Handle,
    style: &Style,
    link: Option<&str>,
    out: &mut Vec<InlineItem>,
    avail_w: f32,
    ctx: &mut Ctx,
) {
    let tag = dom::tag_of(node).unwrap_or_default();
    match tag.as_str() {
        "br" => {
            out.push(InlineItem::Break);
            return;
        }
        "img" => {
            collect_image(node, link, out, avail_w, ctx);
            return;
        }
        "input" | "button" | "select" | "textarea" => {
            push_control(node, tag.as_str(), style, link, out, ctx);
            return;
        }
        _ => {}
    }

    let child_link = child_link_for(node, link, ctx);
    let children: Vec<Handle> = node.children.borrow().iter().cloned().collect();
    for child in children {
        match &child.data {
            NodeData::Text { contents } => {
                let text = contents.borrow().to_string();
                if text.is_empty() {
                    continue;
                }
                out.push(InlineItem::Text {
                    text,
                    style: text_style(style),
                    link: child_link.clone(),
                    node: node.clone(),
                    pre: style.pre,
                    nowrap: style.nowrap,
                });
            }
            NodeData::Element { .. } => {
                let cs = compute_style(ctx.engine, &child, style, avail_w);
                if cs.display == Display::None {
                    continue;
                }
                if cs.display == Display::InlineBlock {
                    collect_inline_box(&child, &cs, child_link.as_deref(), out, avail_w, ctx);
                    continue;
                }
                // Block boxes nested inside inline content are laid out inline.
                collect_inline(&child, &cs, child_link.as_deref(), out, avail_w, ctx);
            }
            _ => {}
        }
    }
}

/// Translate a display item by (`dx`, `dy`).
fn shift_item(item: &DisplayItem, dx: f32, dy: f32) -> DisplayItem {
    match item {
        DisplayItem::Rect { x, y, w, h, color } => DisplayItem::Rect {
            x: x + dx,
            y: y + dy,
            w: *w,
            h: *h,
            color: *color,
        },
        DisplayItem::Glyphs {
            x,
            baseline,
            text,
            style,
            width,
        } => DisplayItem::Glyphs {
            x: x + dx,
            baseline: baseline + dy,
            text: text.clone(),
            style: style.clone(),
            width: *width,
        },
        DisplayItem::Image { x, y, w, h, image } => DisplayItem::Image {
            x: x + dx,
            y: y + dy,
            w: *w,
            h: *h,
            image: image.clone(),
        },
    }
}

/// Natural (max-content) right edge of the items produced by a probe layout.
fn content_extent(items: &[DisplayItem], links: &[LinkRect]) -> f32 {
    let mut right = 0.0f32;
    for it in items {
        let r = match it {
            DisplayItem::Rect { x, w, .. } => x + w,
            DisplayItem::Glyphs { x, width, .. } => x + width,
            DisplayItem::Image { x, w, .. } => x + w,
        };
        if r.is_finite() {
            right = right.max(r);
        }
    }
    for l in links {
        let r = l.x + l.w;
        if r.is_finite() {
            right = right.max(r);
        }
    }
    right
}

/// Emit one inline-level child that has `display: inline-block`: images and
/// replaced controls become their own items, anything else is laid out as a
/// shrink-to-fit box.
fn collect_inline_box(
    child: &Handle,
    cs: &Style,
    link: Option<&str>,
    out: &mut Vec<InlineItem>,
    avail_w: f32,
    ctx: &mut Ctx,
) {
    let child_tag = dom::tag_of(child).unwrap_or_default();
    if child_tag == "img" {
        collect_image(child, link, out, avail_w, ctx);
    } else if cs.replaced.is_some() {
        push_control(child, child_tag.as_str(), cs, link, out, ctx);
    } else {
        collect_inline_block(child, cs, link, out, avail_w, ctx);
    }
}

/// Lay out an `inline-block` element (or any non-replaced inline-level box
/// with a box model). Returns it as one inline item: first pass measures the
/// natural width with a wide probe, then the real pass lays it out at the
/// final width.
fn collect_inline_block(
    node: &Handle,
    style: &Style,
    link: Option<&str>,
    out: &mut Vec<InlineItem>,
    avail_w: f32,
    ctx: &mut Ctx,
) {
    let bp_h = style.border_left + style.border_right + style.padding_left + style.padding_right;
    let bp_v = style.border_top + style.border_bottom + style.padding_top + style.padding_bottom;
    let max_avail = if avail_w > 0.0 { avail_w } else { 1.0 };
    let link_owned = link.map(|s| s.to_string());

    let border_w = match style.width {
        Some(w) => (w + bp_h).max(0.0).min(max_avail),
        None => {
            let probe_avail = max_avail.max(100_000.0);
            let mut probe_items = Vec::new();
            let mut probe_links = Vec::new();
            let mut probe_hits = Vec::new();
            layout_block_contents(
                node,
                style,
                0.0,
                0.0,
                probe_avail,
                link_owned.clone(),
                ctx,
                &mut probe_items,
                &mut probe_links,
                &mut probe_hits,
            );
            let natural = content_extent(&probe_items, &probe_links);
            let mut bw = natural + bp_h;
            if let Some(max) = style.max_width {
                bw = bw.min(max + bp_h);
            }
            if let Some(min) = style.min_width {
                bw = bw.max(min + bp_h);
            }
            bw.clamp(0.0, max_avail)
        }
    };
    if border_w <= 0.0 {
        return;
    }
    let inner_x = style.border_left + style.padding_left;
    let inner_y = style.border_top + style.padding_top;
    let content_w = (border_w - bp_h).max(0.0);
    let mut inner_items = Vec::new();
    let mut inner_links = Vec::new();
    let mut inner_hits = Vec::new();
    let natural_h = layout_block_contents(
        node,
        style,
        inner_x,
        inner_y,
        content_w,
        link_owned.clone(),
        ctx,
        &mut inner_items,
        &mut inner_links,
        &mut inner_hits,
    );
    let mut content_h = style.height.unwrap_or(natural_h);
    if let Some(min) = style.min_height {
        content_h = content_h.max(min);
    }
    if let Some(max) = style.max_height {
        content_h = content_h.min(max.max(0.0));
    }
    let border_h = content_h + bp_v;

    let mut items: Vec<DisplayItem> = Vec::new();
    push_background_and_borders(&mut items, style, border_w, border_h);
    items.extend(inner_items);
    if border_h <= 0.0 {
        return;
    }
    out.push(InlineItem::Block {
        w: border_w,
        h: border_h,
        items,
        links: inner_links,
        hits: inner_hits,
        link: link_owned,
        node: node.clone(),
    });
}

fn normalize_ws(s: &str) -> String {
    let mut out = String::new();
    let mut in_ws = false;
    for ch in s.chars() {
        if ch.is_whitespace() {
            if !in_ws {
                out.push(' ');
                in_ws = true;
            }
        } else {
            out.push(ch);
            in_ws = false;
        }
    }
    out
}

enum Tok {
    Word {
        text: String,
        style: TextStyle,
        link: Option<String>,
        node: Handle,
        nowrap: bool,
    },
    Space {
        style: TextStyle,
        link: Option<String>,
        node: Handle,
    },
    Break,
    Image {
        image: Arc<DecodedImage>,
        w: f32,
        h: f32,
        link: Option<String>,
        node: Handle,
    },
    Box {
        w: f32,
        h: f32,
        bg: Color,
        link: Option<String>,
        node: Handle,
    },
    Block {
        w: f32,
        h: f32,
        items: Vec<DisplayItem>,
        links: Vec<LinkRect>,
        hits: Vec<HitBox>,
        link: Option<String>,
        node: Handle,
    },
}

fn tokenize(items: Vec<InlineItem>) -> Vec<Tok> {
    let mut toks = Vec::new();
    for item in items {
        match item {
            InlineItem::Break => toks.push(Tok::Break),
            InlineItem::Image {
                image,
                w,
                h,
                link,
                node,
            } => toks.push(Tok::Image {
                image,
                w,
                h,
                link,
                node,
            }),
            InlineItem::Box {
                w,
                h,
                bg,
                link,
                node,
            } => toks.push(Tok::Box {
                w,
                h,
                bg,
                link,
                node,
            }),
            InlineItem::Block {
                w,
                h,
                items,
                links,
                hits,
                link,
                node,
            } => toks.push(Tok::Block {
                w,
                h,
                items,
                links,
                hits,
                link,
                node,
            }),
            InlineItem::Text {
                text,
                style,
                link,
                node,
                pre,
                nowrap,
            } => {
                if pre {
                    let mut rest: &str = &text;
                    while !rest.is_empty() {
                        match rest.find('\n') {
                            Some(i) => {
                                if i > 0 {
                                    toks.push(Tok::Word {
                                        text: rest[..i].to_string(),
                                        style: style.clone(),
                                        link: link.clone(),
                                        node: node.clone(),
                                        nowrap: true,
                                    });
                                }
                                toks.push(Tok::Break);
                                rest = &rest[i + 1..];
                            }
                            None => {
                                toks.push(Tok::Word {
                                    text: rest.to_string(),
                                    style: style.clone(),
                                    link: link.clone(),
                                    node: node.clone(),
                                    nowrap: true,
                                });
                                rest = "";
                            }
                        }
                    }
                } else {
                    let norm = normalize_ws(&text);
                    let parts: Vec<&str> = norm.split(' ').collect();
                    let last = parts.len().saturating_sub(1);
                    for (i, part) in parts.iter().enumerate() {
                        if !part.is_empty() {
                            toks.push(Tok::Word {
                                text: (*part).to_string(),
                                style: style.clone(),
                                link: link.clone(),
                                node: node.clone(),
                                nowrap,
                            });
                        }
                        if i < last {
                            toks.push(Tok::Space {
                                style: style.clone(),
                                link: link.clone(),
                                node: node.clone(),
                            });
                        }
                    }
                }
            }
        }
    }
    toks
}

fn break_word(text: &str, style: &TextStyle, max_width: f32, fonts: &Fonts) -> Vec<String> {
    if max_width <= 0.0 {
        return vec![text.to_string()];
    }
    let mut chunks = Vec::new();
    let mut cur = String::new();
    let mut cur_w = 0.0f32;
    for ch in text.chars() {
        let cw = fonts.measure(style.font, style.size, ch);
        if !cur.is_empty() && cur_w + cw > max_width {
            chunks.push(std::mem::take(&mut cur));
            cur_w = 0.0;
        }
        cur.push(ch);
        cur_w += cw;
    }
    if !cur.is_empty() {
        chunks.push(cur);
    }
    chunks
}

#[derive(Clone)]
enum PieceKind {
    Text {
        text: String,
        style: TextStyle,
        link: Option<String>,
        node: Handle,
    },
    Image {
        image: Arc<DecodedImage>,
        w: f32,
        h: f32,
        link: Option<String>,
        node: Handle,
    },
    Box {
        w: f32,
        h: f32,
        bg: Color,
        link: Option<String>,
        node: Handle,
    },
    Block {
        h: f32,
        items: Vec<DisplayItem>,
        links: Vec<LinkRect>,
        hits: Vec<HitBox>,
        link: Option<String>,
        node: Handle,
    },
}

struct Piece {
    x: f32,
    w: f32,
    kind: PieceKind,
}

#[derive(Default)]
struct Line {
    pieces: Vec<Piece>,
    width: f32,
}

fn push_piece(line: &mut Line, w: f32, kind: PieceKind) {
    let x = line.width;
    line.pieces.push(Piece { x, w, kind });
    line.width += w;
}

fn trim_trailing_space(line: &mut Line) {
    while let Some(last) = line.pieces.last() {
        let is_space = matches!(&last.kind, PieceKind::Text { text, .. } if text == " ");
        if is_space {
            let w = last.w;
            line.pieces.pop();
            line.width = (line.width - w).max(0.0);
        } else {
            break;
        }
    }
}

/// Lay out a run of inline items into lines starting at (`x`, `y`). Appends
/// display items / link rects and returns the height consumed.
#[allow(clippy::too_many_arguments)]
fn layout_inline(
    items: Vec<InlineItem>,
    x: f32,
    y: f32,
    max_width: f32,
    align: TextAlign,
    ctx: &Ctx,
    items_out: &mut Vec<DisplayItem>,
    links: &mut Vec<LinkRect>,
    hits: &mut Vec<HitBox>,
) -> f32 {
    let fonts = ctx.fonts;
    let max_width = max_width.max(1.0);
    let toks = tokenize(items);

    let mut lines: Vec<Line> = Vec::new();
    let mut cur = Line::default();

    for tok in toks {
        match tok {
            Tok::Break => lines.push(std::mem::take(&mut cur)),
            Tok::Space { style, link, node } => {
                if cur.pieces.is_empty() {
                    continue;
                }
                let w = fonts.text_width(style.font, style.size, " ");
                push_piece(
                    &mut cur,
                    w,
                    PieceKind::Text {
                        text: " ".to_string(),
                        style,
                        link,
                        node,
                    },
                );
            }
            Tok::Word {
                text,
                style,
                link,
                node,
                nowrap,
            } => {
                let w = fonts.text_width(style.font, style.size, &text);
                if !nowrap && !cur.pieces.is_empty() && cur.width + w > max_width {
                    trim_trailing_space(&mut cur);
                    lines.push(std::mem::take(&mut cur));
                }
                if !nowrap && w > max_width {
                    for chunk in break_word(&text, &style, max_width, fonts) {
                        let cw = fonts.text_width(style.font, style.size, &chunk);
                        if !cur.pieces.is_empty() && cur.width + cw > max_width {
                            trim_trailing_space(&mut cur);
                            lines.push(std::mem::take(&mut cur));
                        }
                        push_piece(
                            &mut cur,
                            cw,
                            PieceKind::Text {
                                text: chunk,
                                style: style.clone(),
                                link: link.clone(),
                                node: node.clone(),
                            },
                        );
                    }
                } else {
                    push_piece(
                        &mut cur,
                        w,
                        PieceKind::Text {
                            text,
                            style,
                            link,
                            node,
                        },
                    );
                }
            }
            Tok::Image {
                image,
                w,
                h,
                link,
                node,
            } => {
                if !cur.pieces.is_empty() && cur.width + w > max_width {
                    trim_trailing_space(&mut cur);
                    lines.push(std::mem::take(&mut cur));
                }
                push_piece(
                    &mut cur,
                    w,
                    PieceKind::Image {
                        image,
                        w,
                        h,
                        link,
                        node,
                    },
                );
            }
            Tok::Box {
                w,
                h,
                bg,
                link,
                node,
            } => {
                if !cur.pieces.is_empty() && cur.width + w > max_width {
                    trim_trailing_space(&mut cur);
                    lines.push(std::mem::take(&mut cur));
                }
                push_piece(
                    &mut cur,
                    w,
                    PieceKind::Box {
                        w,
                        h,
                        bg,
                        link,
                        node,
                    },
                );
            }
            Tok::Block {
                w,
                h,
                items,
                links,
                hits,
                link,
                node,
            } => {
                if !cur.pieces.is_empty() && cur.width + w > max_width {
                    trim_trailing_space(&mut cur);
                    lines.push(std::mem::take(&mut cur));
                }
                push_piece(
                    &mut cur,
                    w,
                    PieceKind::Block {
                        h,
                        items,
                        links,
                        hits,
                        link,
                        node,
                    },
                );
            }
        }
    }

    trim_trailing_space(&mut cur);
    if !cur.pieces.is_empty() {
        lines.push(cur);
    }
    if lines.is_empty() {
        return 0.0;
    }

    let mut line_top = y;
    for line in &lines {
        // Line box metrics: text contributes its font's line height and ascent;
        // images and boxes sit on the baseline and stretch the line if taller.
        let mut height = 0.0f32;
        let mut ascent = 0.0f32;
        for p in &line.pieces {
            match &p.kind {
                PieceKind::Text { style, .. } => {
                    height = height.max(fonts.line_height(style.font, style.size));
                    ascent = ascent.max(fonts.ascent(style.font, style.size));
                }
                PieceKind::Image { h, .. }
                | PieceKind::Box { h, .. }
                | PieceKind::Block { h, .. } => {
                    ascent = ascent.max(*h);
                    height = height.max(*h + 4.0);
                }
            }
        }
        if height <= 0.0 {
            height = fonts.line_height(FontKind::Regular, 16.0);
        }
        ascent = ascent.min(height);
        let baseline = line_top + ascent;

        let offset = match align {
            TextAlign::Left => 0.0,
            TextAlign::Center => ((max_width - line.width) / 2.0).max(0.0),
            TextAlign::Right => (max_width - line.width).max(0.0),
        };

        for p in &line.pieces {
            let px = x + offset + p.x;
            match &p.kind {
                PieceKind::Text {
                    text,
                    style,
                    link,
                    node,
                } => {
                    items_out.push(DisplayItem::Glyphs {
                        x: px,
                        baseline,
                        text: text.clone(),
                        style: style.clone(),
                        width: p.w,
                    });
                    hits.push(HitBox {
                        node: node.clone(),
                        x: px,
                        y: baseline - ascent,
                        w: p.w,
                        h: height,
                    });
                    if let Some(url) = link {
                        links.push(LinkRect {
                            x: px,
                            y: baseline - ascent,
                            w: p.w,
                            h: height,
                            url: url.clone(),
                        });
                    }
                }
                PieceKind::Image {
                    image,
                    w,
                    h,
                    link,
                    node,
                } => {
                    let iy = baseline - *h;
                    items_out.push(DisplayItem::Image {
                        x: px,
                        y: iy,
                        w: *w,
                        h: *h,
                        image: image.clone(),
                    });
                    hits.push(HitBox {
                        node: node.clone(),
                        x: px,
                        y: iy,
                        w: *w,
                        h: *h,
                    });
                    if let Some(url) = link {
                        links.push(LinkRect {
                            x: px,
                            y: iy,
                            w: *w,
                            h: *h,
                            url: url.clone(),
                        });
                    }
                }
                PieceKind::Box {
                    w,
                    h,
                    bg,
                    link,
                    node,
                } => {
                    let by = baseline - *h;
                    items_out.push(DisplayItem::Rect {
                        x: px,
                        y: by,
                        w: *w,
                        h: *h,
                        color: *bg,
                    });
                    hits.push(HitBox {
                        node: node.clone(),
                        x: px,
                        y: by,
                        w: *w,
                        h: *h,
                    });
                    if let Some(url) = link {
                        links.push(LinkRect {
                            x: px,
                            y: by,
                            w: *w,
                            h: *h,
                            url: url.clone(),
                        });
                    }
                }
                PieceKind::Block {
                    h,
                    items,
                    links: block_links,
                    hits: block_hits,
                    link,
                    node,
                } => {
                    let by = baseline - *h;
                    for it in items {
                        items_out.push(shift_item(it, px, by));
                    }
                    hits.push(HitBox {
                        node: node.clone(),
                        x: px,
                        y: by,
                        w: p.w,
                        h: *h,
                    });
                    for hb in block_hits {
                        let mut shifted = hb.clone();
                        shifted.x += px;
                        shifted.y += by;
                        hits.push(shifted);
                    }
                    for l in block_links {
                        let mut shifted = l.clone();
                        shifted.x += px;
                        shifted.y += by;
                        links.push(shifted);
                    }
                    if let Some(url) = link {
                        links.push(LinkRect {
                            x: px,
                            y: by,
                            w: p.w,
                            h: *h,
                            url: url.clone(),
                        });
                    }
                }
            }
        }
        line_top += height;
    }

    line_top - y
}
