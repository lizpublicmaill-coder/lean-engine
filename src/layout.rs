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

use crate::dom::{self, Document};
use crate::net;
use crate::paint::{Color, DecodedImage};
use crate::style::{compute_style, Display, Style, TextAlign};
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

pub struct LayoutResult {
    pub items: Vec<DisplayItem>,
    pub links: Vec<LinkRect>,
    /// Total document height (content may extend below the viewport).
    pub height: f32,
}

struct Ctx<'a> {
    fonts: &'a Fonts,
    base_url: Option<Url>,
    images: HashMap<String, Option<Arc<DecodedImage>>>,
}

/// Lay out a whole document at `viewport_width` CSS pixels.
pub fn layout_document(doc: &Document, viewport_width: f32, fonts: &Fonts) -> LayoutResult {
    let mut ctx = Ctx {
        fonts,
        base_url: doc.url.clone(),
        images: HashMap::new(),
    };
    let mut out = LayoutResult {
        items: Vec::new(),
        links: Vec::new(),
        height: 0.0,
    };

    if let Some(html) = dom::find_first(&doc.dom.document, "html") {
        let mut style = compute_style(&html, &Style::root());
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
        );
        out.height = h;
    }
    out
}

fn text_style(s: &Style) -> TextStyle {
    TextStyle {
        font: s.font_kind(),
        size: s.font_size,
        color: s.color,
        underline: s.underline,
    }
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
) -> f32 {
    let tag = dom::tag_of(node).unwrap_or_default();

    // Horizontal rule: a 2px grey line with vertical margins.
    if tag == "hr" {
        items.push(DisplayItem::Rect {
            x,
            y: y + 8.0,
            w: border_width,
            h: 2.0,
            color: Color::rgb(200, 200, 200),
        });
        return 18.0;
    }

    let content_x = x + style.padding_left;
    let content_y = y + style.padding_top;
    let content_w = (border_width - style.padding_left - style.padding_right).max(0.0);

    let mut local: Vec<DisplayItem> = Vec::new();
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
                    pre: style.pre,
                });
            }
            NodeData::Element { .. } => {
                let cs = compute_style(&child, style);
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
                            &mut local,
                            links,
                        );
                        y_cursor += h;
                    }
                    y_cursor += cs.margin_top.max(prev_mb);
                    prev_mb = 0.0;

                    let child_x = content_x + cs.margin_left;
                    let child_w = (content_w - cs.margin_left - cs.margin_right).max(0.0);

                    let marker = if cs.list_item {
                        li_index += 1;
                        match dom::tag_of(node).as_deref() {
                            Some("ul") | Some("menu") => Some("•".to_string()),
                            Some("ol") => Some(format!("{li_index}.")),
                            _ => None,
                        }
                    } else {
                        None
                    };

                    let child_link = child_link_for(&child, link.as_deref(), ctx);
                    let h = layout_block(
                        &child,
                        &cs,
                        child_x,
                        y_cursor,
                        child_w,
                        marker,
                        child_link,
                        ctx,
                        &mut local,
                        links,
                    );
                    y_cursor += h;
                    prev_mb = cs.margin_bottom;
                } else {
                    let child_link = child_link_for(&child, link.as_deref(), ctx);
                    collect_inline(&child, &cs, child_link.as_deref(), &mut pending, content_w, ctx);
                }
            }
            _ => {}
        }
    }

    if !pending.is_empty() {
        y_cursor += prev_mb;
        prev_mb = 0.0;
        let h = layout_inline(pending, content_x, y_cursor, content_w, style.align, ctx, &mut local, links);
        y_cursor += h;
    }
    y_cursor += prev_mb;

    let content_h = (y_cursor - content_y).max(0.0);
    let border_h = content_h + style.padding_top + style.padding_bottom;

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
        });
    }

    // Background first, then the block's own content on top of it.
    if let Some(bg) = style.background {
        items.push(DisplayItem::Rect {
            x,
            y,
            w: border_width,
            h: border_h,
            color: bg,
        });
    }
    items.extend(local);
    border_h
}

enum InlineItem {
    Text {
        text: String,
        style: TextStyle,
        link: Option<String>,
        pre: bool,
    },
    Break,
    Image {
        image: Arc<DecodedImage>,
        w: f32,
        h: f32,
        link: Option<String>,
    },
    Box {
        w: f32,
        h: f32,
        bg: Color,
        link: Option<String>,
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
    let url = match ctx.base_url.as_ref().and_then(|base| net::resolve(base, &src)) {
        Some(u) => u,
        None => return,
    };
    let key = url.to_string();
    if !ctx.images.contains_key(&key) {
        let decoded = net::load(&url, 16 * 1024 * 1024)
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
    });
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
            if let Some((w, h)) = style.replaced {
                out.push(InlineItem::Box {
                    w,
                    h,
                    bg: Color::rgb(232, 234, 237),
                    link: link.map(|s| s.to_string()),
                });
            }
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
                    pre: style.pre,
                });
            }
            NodeData::Element { .. } => {
                let cs = compute_style(&child, style);
                if cs.display == Display::None {
                    continue;
                }
                if cs.display == Display::InlineBlock {
                    let child_tag = dom::tag_of(&child).unwrap_or_default();
                    if child_tag == "img" {
                        collect_image(&child, child_link.as_deref(), out, avail_w, ctx);
                    } else if let Some((w, h)) = cs.replaced {
                        out.push(InlineItem::Box {
                            w,
                            h,
                            bg: Color::rgb(232, 234, 237),
                            link: child_link.clone(),
                        });
                    }
                    continue;
                }
                // Block boxes nested inside inline content are laid out inline.
                collect_inline(&child, &cs, child_link.as_deref(), out, avail_w, ctx);
            }
            _ => {}
        }
    }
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
        nowrap: bool,
    },
    Space {
        style: TextStyle,
        link: Option<String>,
    },
    Break,
    Image {
        image: Arc<DecodedImage>,
        w: f32,
        h: f32,
        link: Option<String>,
    },
    Box {
        w: f32,
        h: f32,
        bg: Color,
        link: Option<String>,
    },
}

fn tokenize(items: Vec<InlineItem>) -> Vec<Tok> {
    let mut toks = Vec::new();
    for item in items {
        match item {
            InlineItem::Break => toks.push(Tok::Break),
            InlineItem::Image { image, w, h, link } => toks.push(Tok::Image { image, w, h, link }),
            InlineItem::Box { w, h, bg, link } => toks.push(Tok::Box { w, h, bg, link }),
            InlineItem::Text { text, style, link, pre } => {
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
                                nowrap: false,
                            });
                        }
                        if i < last {
                            toks.push(Tok::Space {
                                style: style.clone(),
                                link: link.clone(),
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
    },
    Image {
        image: Arc<DecodedImage>,
        w: f32,
        h: f32,
        link: Option<String>,
    },
    Box {
        w: f32,
        h: f32,
        bg: Color,
        link: Option<String>,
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
) -> f32 {
    let fonts = ctx.fonts;
    let max_width = max_width.max(1.0);
    let toks = tokenize(items);

    let mut lines: Vec<Line> = Vec::new();
    let mut cur = Line::default();

    for tok in toks {
        match tok {
            Tok::Break => lines.push(std::mem::take(&mut cur)),
            Tok::Space { style, link } => {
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
                    },
                );
            }
            Tok::Word { text, style, link, nowrap } => {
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
                        },
                    );
                }
            }
            Tok::Image { image, w, h, link } => {
                if !cur.pieces.is_empty() && cur.width + w > max_width {
                    trim_trailing_space(&mut cur);
                    lines.push(std::mem::take(&mut cur));
                }
                push_piece(&mut cur, w, PieceKind::Image { image, w, h, link });
            }
            Tok::Box { w, h, bg, link } => {
                if !cur.pieces.is_empty() && cur.width + w > max_width {
                    trim_trailing_space(&mut cur);
                    lines.push(std::mem::take(&mut cur));
                }
                push_piece(&mut cur, w, PieceKind::Box { w, h, bg, link });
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
                PieceKind::Image { h, .. } | PieceKind::Box { h, .. } => {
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
                PieceKind::Text { text, style, link } => {
                    items_out.push(DisplayItem::Glyphs {
                        x: px,
                        baseline,
                        text: text.clone(),
                        style: style.clone(),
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
                PieceKind::Image { image, w, h, link } => {
                    let iy = baseline - *h;
                    items_out.push(DisplayItem::Image {
                        x: px,
                        y: iy,
                        w: *w,
                        h: *h,
                        image: image.clone(),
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
                PieceKind::Box { w, h, bg, link } => {
                    let by = baseline - *h;
                    items_out.push(DisplayItem::Rect {
                        x: px,
                        y: by,
                        w: *w,
                        h: *h,
                        color: *bg,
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
            }
        }
        line_top += height;
    }

    line_top - y
}
