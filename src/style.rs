//! Computed style and the CSS cascade.
//!
//! The user-agent defaults are expressed as code (`ua_style`), matching what
//! browsers apply to plain HTML. Author stylesheets collected from `<style>`
//! and `<link rel="stylesheet">` plus inline `style=""` attributes are then
//! applied on top in cascade order (origin, `!important`, specificity, source
//! order). Values are resolved to CSS pixels at style-computation time; the
//! containing block width is passed in so percentages work.

use markup5ever_rcdom::{Handle, NodeData};

use crate::cache::SessionNet;
use crate::colors::parse_color;
use crate::css::{self, Declaration, Stylesheet};
use crate::dom::{self, Document};
use crate::net;
use crate::paint::Color;
use crate::selector::{self, Specificity};
use crate::text::FontKind;

const MAX_STYLESHEET_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Display {
    Block,
    Inline,
    InlineBlock,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListStyle {
    Disc,
    Circle,
    Square,
    Decimal,
    LowerAlpha,
    UpperAlpha,
    LowerRoman,
    UpperRoman,
    None,
}

impl ListStyle {
    /// The marker text for the `n`th (1-based) list item.
    pub fn marker(self, n: usize) -> Option<String> {
        match self {
            ListStyle::Disc => Some("\u{2022}".to_string()),
            ListStyle::Circle => Some("\u{25e6}".to_string()),
            ListStyle::Square => Some("\u{25aa}".to_string()),
            ListStyle::Decimal => Some(format!("{n}.")),
            ListStyle::LowerAlpha => Some(format!("{}.", alpha_label(n, false))),
            ListStyle::UpperAlpha => Some(format!("{}.", alpha_label(n, true))),
            ListStyle::LowerRoman => Some(format!("{}.", roman(n).to_lowercase())),
            ListStyle::UpperRoman => Some(format!("{}.", roman(n))),
            ListStyle::None => None,
        }
    }
}

fn alpha_label(n: usize, upper: bool) -> String {
    let mut n = n.max(1);
    let mut out = Vec::new();
    while n > 0 {
        let rem = (n - 1) % 26;
        out.push((if upper { b'A' } else { b'a' } + rem as u8) as char);
        n = (n - 1) / 26;
    }
    out.iter().rev().collect()
}

fn roman(mut n: usize) -> String {
    if n == 0 || n > 3999 {
        return n.to_string();
    }
    let table: &[(usize, &str)] = &[
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let mut out = String::new();
    for (v, sym) in table {
        while n >= *v {
            out.push_str(sym);
            n -= *v;
        }
    }
    out
}

#[derive(Clone, Debug)]
pub struct Style {
    pub display: Display,
    pub font_size: f32,
    pub bold: bool,
    pub italic: bool,
    pub mono: bool,
    pub color: Color,
    pub background: Option<Color>,
    pub underline: bool,
    pub align: TextAlign,
    /// White-space: pre (preserve spaces and newlines, no wrapping).
    pub pre: bool,
    /// White-space: nowrap (collapse spaces, never wrap).
    pub nowrap: bool,
    pub margin_top: f32,
    pub margin_right: f32,
    pub margin_bottom: f32,
    pub margin_left: f32,
    pub padding_top: f32,
    pub padding_right: f32,
    pub padding_bottom: f32,
    pub padding_left: f32,
    pub border_top: f32,
    pub border_right: f32,
    pub border_bottom: f32,
    pub border_left: f32,
    pub border_color: Color,
    /// Content-box width / height when specified (`auto` is `None`).
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub min_width: Option<f32>,
    pub max_width: Option<f32>,
    pub min_height: Option<f32>,
    pub max_height: Option<f32>,
    /// `<li>`: the parent draws a marker in the padding area.
    pub list_item: bool,
    pub list_style: ListStyle,
    /// Fixed size for replaced placeholder controls (inputs, buttons, ...).
    pub replaced: Option<(f32, f32)>,
    /// `visibility`: hidden boxes keep their space but paint nothing.
    pub visible: bool,
    /// Font size of the root element, for `rem` units.
    pub root_font_size: f32,
}

impl Style {
    pub fn root() -> Style {
        Style {
            display: Display::Block,
            font_size: 16.0,
            bold: false,
            italic: false,
            mono: false,
            color: Color::rgb(26, 26, 26),
            background: None,
            underline: false,
            align: TextAlign::Left,
            pre: false,
            nowrap: false,
            margin_top: 0.0,
            margin_right: 0.0,
            margin_bottom: 0.0,
            margin_left: 0.0,
            padding_top: 0.0,
            padding_right: 0.0,
            padding_bottom: 0.0,
            padding_left: 0.0,
            border_top: 0.0,
            border_right: 0.0,
            border_bottom: 0.0,
            border_left: 0.0,
            border_color: Color::BLACK,
            width: None,
            height: None,
            min_width: None,
            max_width: None,
            min_height: None,
            max_height: None,
            list_item: false,
            list_style: ListStyle::Disc,
            replaced: None,
            visible: true,
            root_font_size: 16.0,
        }
    }

    pub fn font_kind(&self) -> FontKind {
        if self.mono {
            FontKind::Mono
        } else {
            match (self.bold, self.italic) {
                (false, false) => FontKind::Regular,
                (true, false) => FontKind::Bold,
                (false, true) => FontKind::Italic,
                (true, true) => FontKind::BoldItalic,
            }
        }
    }
}

const BLOCK_TAGS: &[&str] = &[
    "html",
    "body",
    "div",
    "p",
    "section",
    "article",
    "header",
    "footer",
    "main",
    "nav",
    "aside",
    "form",
    "fieldset",
    "figure",
    "figcaption",
    "address",
    "details",
    "summary",
    "dl",
    "dt",
    "dd",
    "ul",
    "ol",
    "li",
    "blockquote",
    "pre",
    "hr",
    "table",
    "thead",
    "tbody",
    "tfoot",
    "tr",
    "caption",
    "center",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "search",
    "menu",
    "dialog",
    "legend",
];

const HIDDEN_TAGS: &[&str] = &[
    "head", "script", "style", "title", "meta", "link", "noscript", "template", "base", "param",
    "source", "track", "area", "map",
];

/// User-agent defaults, expressed as code. These are the starting point that
/// author declarations override.
fn ua_style(node: &Handle, parent: &Style) -> Style {
    let mut s = parent.clone();
    // Properties that are not inherited.
    s.background = None;
    s.margin_top = 0.0;
    s.margin_right = 0.0;
    s.margin_bottom = 0.0;
    s.margin_left = 0.0;
    s.padding_top = 0.0;
    s.padding_right = 0.0;
    s.padding_bottom = 0.0;
    s.padding_left = 0.0;
    s.border_top = 0.0;
    s.border_right = 0.0;
    s.border_bottom = 0.0;
    s.border_left = 0.0;
    s.border_color = s.color;
    s.width = None;
    s.height = None;
    s.min_width = None;
    s.max_width = None;
    s.min_height = None;
    s.max_height = None;
    s.list_item = false;
    s.replaced = None;
    s.display = Display::Inline;

    let tag = match dom::tag_of(node) {
        Some(t) => t,
        None => return s,
    };

    if attr_hidden(node) {
        s.display = Display::None;
        return s;
    }
    if HIDDEN_TAGS.contains(&tag.as_str()) {
        s.display = Display::None;
        return s;
    }
    if BLOCK_TAGS.contains(&tag.as_str()) {
        s.display = Display::Block;
    }
    if tag == "html" {
        s.font_size = 16.0;
        s.root_font_size = 16.0;
    }

    let parent_size = parent.font_size;
    match tag.as_str() {
        "html" => {}
        "body" => {
            s.margin_top = 8.0;
            s.margin_right = 8.0;
            s.margin_bottom = 8.0;
            s.margin_left = 8.0;
            // The canvas is already white; body stays transparent like in browsers.
        }
        "h1" => {
            s.font_size = parent_size * 2.0;
            s.bold = true;
            s.margin_top = 0.67 * s.font_size;
            s.margin_bottom = 0.67 * s.font_size;
        }
        "h2" => {
            s.font_size = parent_size * 1.5;
            s.bold = true;
            s.margin_top = 0.83 * s.font_size;
            s.margin_bottom = 0.83 * s.font_size;
        }
        "h3" => {
            s.font_size = parent_size * 1.17;
            s.bold = true;
            s.margin_top = 1.0 * s.font_size;
            s.margin_bottom = 1.0 * s.font_size;
        }
        "h4" => {
            s.font_size = parent_size;
            s.bold = true;
            s.margin_top = 1.33 * s.font_size;
            s.margin_bottom = 1.33 * s.font_size;
        }
        "h5" => {
            s.font_size = parent_size * 0.83;
            s.bold = true;
            s.margin_top = 1.67 * s.font_size;
            s.margin_bottom = 1.67 * s.font_size;
        }
        "h6" => {
            s.font_size = parent_size * 0.67;
            s.bold = true;
            s.margin_top = 2.33 * s.font_size;
            s.margin_bottom = 2.33 * s.font_size;
        }
        "p" => {
            s.margin_top = 1.0 * s.font_size;
            s.margin_bottom = 1.0 * s.font_size;
        }
        "ul" | "menu" => {
            s.margin_top = 1.0 * s.font_size;
            s.margin_bottom = 1.0 * s.font_size;
            s.padding_left = 40.0;
            s.list_style = ListStyle::Disc;
        }
        "ol" => {
            s.margin_top = 1.0 * s.font_size;
            s.margin_bottom = 1.0 * s.font_size;
            s.padding_left = 40.0;
            s.list_style = ListStyle::Decimal;
        }
        "li" => {
            s.list_item = true;
        }
        "dd" => {
            s.margin_left = 40.0;
        }
        "blockquote" => {
            s.margin_top = 1.0 * s.font_size;
            s.margin_bottom = 1.0 * s.font_size;
            s.margin_left = 40.0;
            s.margin_right = 40.0;
        }
        "figure" => {
            s.margin_top = 1.0 * s.font_size;
            s.margin_bottom = 1.0 * s.font_size;
            s.margin_left = 40.0;
            s.margin_right = 40.0;
        }
        "pre" => {
            s.pre = true;
            s.mono = true;
            s.font_size = 13.0;
            s.margin_top = 13.0;
            s.margin_bottom = 13.0;
        }
        "hr" => {
            s.margin_top = 8.0;
            s.margin_bottom = 8.0;
            s.height = Some(0.0);
            s.border_top = 2.0;
            s.border_color = Color::rgb(200, 200, 200);
        }
        "center" => {
            s.align = TextAlign::Center;
        }
        "b" | "strong" => {
            s.bold = true;
        }
        "i" | "em" | "cite" | "var" | "dfn" => {
            s.italic = true;
        }
        "code" | "kbd" | "samp" | "tt" => {
            s.mono = true;
        }
        "small" | "sub" | "sup" => {
            s.font_size = parent_size * 0.83;
        }
        "big" => {
            s.font_size = parent_size * 1.17;
        }
        "u" | "ins" => {
            s.underline = true;
        }
        "mark" => {
            s.background = Some(Color::rgb(255, 255, 0));
            s.color = Color::BLACK;
        }
        "a" => {
            if dom::attr(node, "href").is_some() {
                s.color = Color::rgb(6, 69, 173);
                s.underline = true;
            }
        }
        "th" => {
            s.display = Display::InlineBlock;
            s.bold = true;
            s.align = TextAlign::Center;
            s.padding_top = 1.0;
            s.padding_right = 1.0;
            s.padding_bottom = 1.0;
            s.padding_left = 1.0;
        }
        "td" => {
            s.display = Display::InlineBlock;
            s.padding_top = 1.0;
            s.padding_right = 1.0;
            s.padding_bottom = 1.0;
            s.padding_left = 1.0;
        }
        "img" => {
            s.display = Display::InlineBlock;
        }
        "input" => {
            let kind = dom::attr(node, "type")
                .unwrap_or_default()
                .to_ascii_lowercase();
            match kind.as_str() {
                "hidden" => {
                    s.display = Display::None;
                }
                "checkbox" | "radio" => {
                    s.display = Display::InlineBlock;
                    s.replaced = Some((14.0, 14.0));
                }
                "submit" | "button" | "reset" | "image" => {
                    s.display = Display::InlineBlock;
                    s.replaced = Some((84.0, 26.0));
                }
                _ => {
                    s.display = Display::InlineBlock;
                    s.replaced = Some((170.0, 24.0));
                }
            }
        }
        "button" => {
            s.display = Display::InlineBlock;
            s.replaced = Some((84.0, 26.0));
        }
        "select" => {
            s.display = Display::InlineBlock;
            s.replaced = Some((120.0, 24.0));
        }
        "textarea" => {
            s.display = Display::InlineBlock;
            s.replaced = Some((180.0, 60.0));
        }
        _ => {}
    }
    s
}

fn attr_hidden(node: &Handle) -> bool {
    dom::attr(node, "hidden").is_some()
}

// ---------------------------------------------------------------------------
// Style sheet collection
// ---------------------------------------------------------------------------

/// Author stylesheets of a document plus the viewport used for media queries.
pub struct StyleEngine {
    pub sheets: Vec<Stylesheet>,
    pub viewport_w: f32,
    pub viewport_h: f32,
}

impl StyleEngine {
    /// Collect `<style>` blocks and `<link rel="stylesheet">` sheets in
    /// document order. Network failures are ignored (the page still renders
    /// with whatever else is available).
    pub fn collect(doc: &Document, viewport_w: f32, viewport_h: f32) -> StyleEngine {
        Self::collect_with_session(doc, viewport_w, viewport_h, None)
    }

    /// Like [`StyleEngine::collect`], using the session's cookies and HTTP
    /// cache for external stylesheets when `session` is provided.
    pub fn collect_with_session(
        doc: &Document,
        viewport_w: f32,
        viewport_h: f32,
        session: Option<&SessionNet>,
    ) -> StyleEngine {
        let mut sheets = Vec::new();
        collect_sheets(&doc.dom.document, doc.url.as_ref(), session, &mut sheets);
        StyleEngine {
            sheets,
            viewport_w,
            viewport_h,
        }
    }

    pub fn empty(viewport_w: f32, viewport_h: f32) -> StyleEngine {
        StyleEngine {
            sheets: Vec::new(),
            viewport_w,
            viewport_h,
        }
    }
}

fn collect_sheets(
    node: &Handle,
    base: Option<&url::Url>,
    session: Option<&SessionNet>,
    out: &mut Vec<Stylesheet>,
) {
    if let NodeData::Element { name, .. } = &node.data {
        let tag: &str = name.local.as_ref();
        match tag {
            "style" => {
                if media_attr_allows(node) {
                    let mut css_text = String::new();
                    collect_raw_text(node, &mut css_text);
                    let sheet = css::parse_stylesheet(&css_text);
                    if !sheet.rules.is_empty() {
                        out.push(sheet);
                    }
                }
                return;
            }
            "link" => {
                let rel = dom::attr(node, "rel")
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                let is_stylesheet = rel.split_whitespace().any(|r| r == "stylesheet");
                if is_stylesheet && dom::attr(node, "disabled").is_none() && media_attr_allows(node)
                {
                    if let (Some(href), Some(base)) = (dom::attr(node, "href"), base) {
                        let href = href.trim();
                        if !href.is_empty() && !href.to_ascii_lowercase().starts_with("data:") {
                            if let Ok(url) = base.join(href) {
                                if let Ok(bytes) = net::load_resource(
                                    session,
                                    &url,
                                    MAX_STYLESHEET_BYTES,
                                    Some(base),
                                ) {
                                    let text = String::from_utf8_lossy(&bytes);
                                    let sheet = css::parse_stylesheet(&text);
                                    if !sheet.rules.is_empty() {
                                        out.push(sheet);
                                    }
                                }
                            }
                        }
                    }
                }
                return;
            }
            "script" | "template" | "noscript" => return,
            _ => {}
        }
    }
    let children: Vec<Handle> = node.children.borrow().iter().cloned().collect();
    for child in children {
        collect_sheets(&child, base, session, out);
    }
}

fn media_attr_allows(node: &Handle) -> bool {
    match dom::attr(node, "media") {
        None => true,
        Some(m) => {
            let m = m.trim();
            if m.is_empty() {
                return true;
            }
            let toks = css::tokenize(m);
            let q = css::parse_media_query(&toks);
            // Media attributes are evaluated without a known viewport here;
            // only the media type matters (screen / all pass, print fails).
            q.groups.iter().all(|alts| {
                alts.is_empty()
                    || alts.iter().any(|c| {
                        let type_ok = match &c.media_type {
                            None => true,
                            Some(t) => t == "all" || t == "screen",
                        };
                        let feats_ok = c.features.iter().all(|f| {
                            !matches!(
                                f.name.as_str(),
                                "min-width"
                                    | "max-width"
                                    | "width"
                                    | "min-height"
                                    | "max-height"
                                    | "height"
                            ) && f.matches(1280.0, 800.0)
                        });
                        let r = type_ok && feats_ok;
                        if c.negated {
                            !r
                        } else {
                            r
                        }
                    })
            })
        }
    }
}

fn collect_raw_text(node: &Handle, out: &mut String) {
    for child in node.children.borrow().iter() {
        if let NodeData::Text { contents } = &child.data {
            out.push_str(&contents.borrow());
        }
    }
}

// ---------------------------------------------------------------------------
// Cascade
// ---------------------------------------------------------------------------

/// Compute the style of an element. `parent` is the computed style of the
/// parent element (or `Style::root()` for the root element); `cb_width` is the
/// width of the containing block used to resolve percentages.
pub fn compute_style(engine: &StyleEngine, node: &Handle, parent: &Style, cb_width: f32) -> Style {
    let mut style = ua_style(node, parent);
    if style.display == Display::None {
        return style;
    }

    // (important, inline, specificity, source order, declaration)
    let mut matched: Vec<(bool, bool, Specificity, usize, Declaration)> = Vec::new();
    let mut order = 0usize;
    for sheet in &engine.sheets {
        for rule in &sheet.rules {
            if !rule.media_matches(engine.viewport_w, engine.viewport_h) {
                continue;
            }
            let mut best: Option<Specificity> = None;
            for sel in &rule.selectors {
                if selector::matches(sel, node) {
                    let spec = selector::specificity(sel);
                    if best.map(|b| spec > b).unwrap_or(true) {
                        best = Some(spec);
                    }
                }
            }
            if let Some(spec) = best {
                for d in &rule.declarations {
                    matched.push((d.important, false, spec, order, d.clone()));
                    order += 1;
                }
            }
        }
    }
    if let Some(inline) = dom::attr(node, "style") {
        for d in css::parse_declaration_list(&inline) {
            matched.push((d.important, true, Specificity(0, 0, 0), order, d));
            order += 1;
        }
    }
    matched.sort_by(|a, b| (a.0, a.1, a.2, a.3).cmp(&(b.0, b.1, b.2, b.3)));
    for (_, _, _, _, d) in &matched {
        apply_declaration(&mut style, parent, &d.name, &d.value, cb_width);
    }
    // `rem` is relative to the root element's computed font size.
    if dom::tag_of(node).as_deref() == Some("html") {
        style.root_font_size = style.font_size;
    }
    style
}

// ---------------------------------------------------------------------------
// Declaration application
// ---------------------------------------------------------------------------

fn split_values(value: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    for ch in value.chars() {
        if let Some(q) = quote {
            cur.push(ch);
            if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => {
                quote = Some(ch);
                cur.push(ch);
            }
            '(' => {
                depth += 1;
                cur.push(ch);
            }
            ')' => {
                depth -= 1;
                cur.push(ch);
            }
            c if c.is_whitespace() && depth <= 0 => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            _ => cur.push(ch),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Resolve a CSS length token to pixels. `em_base` is the font size used for
/// `em`, `rem_base` the root font size, `percent_base` the value 100% maps to.
pub fn parse_length(tok: &str, em_base: f32, rem_base: f32, percent_base: f32) -> Option<f32> {
    let t = tok.trim().to_ascii_lowercase();
    if t.is_empty() {
        return None;
    }
    let num = |s: &str| -> Option<f32> { s.trim().parse::<f32>().ok().filter(|v| v.is_finite()) };
    if let Some(n) = t.strip_suffix("px") {
        return num(n);
    }
    if let Some(n) = t.strip_suffix("rem") {
        return num(n).map(|v| v * rem_base);
    }
    if let Some(n) = t.strip_suffix("em") {
        return num(n).map(|v| v * em_base);
    }
    if let Some(n) = t.strip_suffix('%') {
        return num(n).map(|v| v / 100.0 * percent_base);
    }
    if let Some(n) = t.strip_suffix("pt") {
        return num(n).map(|v| v * 96.0 / 72.0);
    }
    if let Some(n) = t.strip_suffix("pc") {
        return num(n).map(|v| v * 16.0);
    }
    if let Some(n) = t.strip_suffix("in") {
        return num(n).map(|v| v * 96.0);
    }
    if let Some(n) = t.strip_suffix("cm") {
        return num(n).map(|v| v * 96.0 / 2.54);
    }
    if let Some(n) = t.strip_suffix("mm") {
        return num(n).map(|v| v * 96.0 / 25.4);
    }
    if let Some(n) = t.strip_suffix('q') {
        return num(n).map(|v| v * 96.0 / 101.6);
    }
    if let Some(n) = t.strip_suffix("ch").or_else(|| t.strip_suffix("ex")) {
        return num(n).map(|v| v * em_base * 0.5);
    }
    if t == "0" {
        return Some(0.0);
    }
    None
}

fn box_values(vals: &[f32]) -> Option<[f32; 4]> {
    match vals.len() {
        1 => Some([vals[0], vals[0], vals[0], vals[0]]),
        2 => Some([vals[0], vals[1], vals[0], vals[1]]),
        3 => Some([vals[0], vals[1], vals[2], vals[1]]),
        4 => Some([vals[0], vals[1], vals[2], vals[3]]),
        _ => None,
    }
}

fn is_mono_family(family: &str) -> bool {
    let f = family
        .to_ascii_lowercase()
        .replace('"', " ")
        .replace('\'', " ");
    const MONO: &[&str] = &[
        "monospace",
        "courier",
        "consolas",
        "monaco",
        "menlo",
        "lucida console",
        "ui-monospace",
        "source code",
        "fira code",
        "dejavu sans mono",
        "liberation mono",
        "cascadia",
        "andale mono",
        "fixedsys",
        "terminal",
    ];
    MONO.iter().any(|m| f.contains(m))
}

fn apply_font_size(style: &mut Style, parent: &Style, token: &str) {
    let t = token.trim().to_ascii_lowercase();
    let base = parent.font_size;
    let rem = style.root_font_size;
    let size = match t.as_str() {
        "inherit" => Some(base),
        "xx-small" => Some(base * 0.6),
        "x-small" => Some(base * 0.75),
        "small" => Some(base * 0.89),
        "medium" => Some(16.0),
        "large" => Some(base * 1.2),
        "x-large" => Some(base * 1.5),
        "xx-large" => Some(base * 2.0),
        "smaller" => Some(base / 1.2),
        "larger" => Some(base * 1.2),
        _ => parse_length(&t, base, rem, base),
    };
    if let Some(sz) = size {
        if sz.is_finite() && sz > 0.0 {
            style.font_size = sz.clamp(1.0, 512.0);
        }
    }
}

fn apply_font_weight(style: &mut Style, parent: &Style, token: &str) {
    let t = token.trim().to_ascii_lowercase();
    match t.as_str() {
        "normal" => style.bold = false,
        "bold" | "bolder" => style.bold = true,
        "lighter" => style.bold = false,
        "inherit" => style.bold = parent.bold,
        _ => {
            if let Ok(n) = t.parse::<f32>() {
                if n.is_finite() && (1.0..=1000.0).contains(&n) {
                    style.bold = n >= 600.0;
                }
            }
        }
    }
}

fn apply_border(style: &mut Style, value: &str, sides: [bool; 4]) {
    let toks = split_values(value);
    if toks.is_empty() {
        return;
    }
    let mut width: Option<f32> = None;
    let mut style_seen = false;
    let mut none = false;
    let mut color: Option<Color> = None;
    for tok in &toks {
        let l = tok.to_ascii_lowercase();
        match l.as_str() {
            "none" | "hidden" => {
                none = true;
                style_seen = true;
            }
            "solid" | "dashed" | "dotted" | "double" | "groove" | "ridge" | "inset" | "outset" => {
                style_seen = true;
            }
            "thin" => width = Some(1.0),
            "medium" => width = Some(3.0),
            "thick" => width = Some(5.0),
            "currentcolor" => color = Some(style.color),
            _ => {
                if let Some(c) = parse_color(tok) {
                    color = Some(c);
                } else if let Some(w) =
                    parse_length(tok, style.font_size, style.root_font_size, 0.0)
                {
                    width = Some(w.max(0.0));
                }
            }
        }
    }
    // Border style defaults to `none`, so a width without a style draws nothing.
    let w = if none || !style_seen {
        0.0
    } else {
        width.unwrap_or(3.0)
    };
    if sides[0] {
        style.border_top = w;
    }
    if sides[1] {
        style.border_right = w;
    }
    if sides[2] {
        style.border_bottom = w;
    }
    if sides[3] {
        style.border_left = w;
    }
    if let Some(c) = color {
        style.border_color = c;
    }
}

fn parse_list_style_type(tok: &str) -> Option<ListStyle> {
    Some(match tok {
        "disc" => ListStyle::Disc,
        "circle" => ListStyle::Circle,
        "square" => ListStyle::Square,
        "decimal" => ListStyle::Decimal,
        "lower-alpha" | "lower-latin" => ListStyle::LowerAlpha,
        "upper-alpha" | "upper-latin" => ListStyle::UpperAlpha,
        "lower-roman" => ListStyle::LowerRoman,
        "upper-roman" => ListStyle::UpperRoman,
        "none" => ListStyle::None,
        _ => return None,
    })
}

fn border_width_token(tok: &str, em: f32, rem: f32) -> Option<f32> {
    match tok.trim().to_ascii_lowercase().as_str() {
        "thin" => Some(1.0),
        "medium" => Some(3.0),
        "thick" => Some(5.0),
        other => parse_length(other, em, rem, 0.0).map(|w| w.max(0.0)),
    }
}

fn apply_declaration(style: &mut Style, parent: &Style, name: &str, value: &str, cb_width: f32) {
    let v = value.trim();
    if v.is_empty() {
        return;
    }
    let lower = v.to_ascii_lowercase();
    let fs = style.font_size;
    let rem = style.root_font_size;
    let len = |tok: &str, percent_base: f32| parse_length(tok, fs, rem, percent_base);

    match name {
        "display" => {
            style.display = match lower.as_str() {
                "none" => Display::None,
                "block" | "flex" | "grid" | "table" | "table-row" | "table-row-group"
                | "table-header-group" | "table-footer-group" | "table-caption" | "list-item"
                | "flow-root" => Display::Block,
                "inline-block" | "inline-flex" | "inline-grid" | "table-cell" | "inline-table" => {
                    Display::InlineBlock
                }
                "inline" | "contents" => Display::Inline,
                _ => style.display,
            };
            if lower == "list-item" {
                style.list_item = true;
            }
        }
        "visibility" => {
            style.visible = match lower.as_str() {
                "hidden" | "collapse" => false,
                "visible" => true,
                _ => style.visible,
            };
        }
        "color" => {
            if lower == "inherit" || lower == "currentcolor" {
                style.color = parent.color;
            } else if let Some(c) = parse_color(v) {
                style.color = c;
            }
        }
        "background-color" => {
            if lower == "inherit" {
                style.background = parent.background;
            } else if lower == "transparent" || lower == "none" {
                style.background = None;
            } else if let Some(c) = parse_color(v) {
                style.background = if c.a == 0 { None } else { Some(c) };
            }
        }
        "background" => {
            if lower == "inherit" {
                style.background = parent.background;
            } else {
                for tok in split_values(v) {
                    let l = tok.to_ascii_lowercase();
                    if l == "none" || l == "transparent" {
                        style.background = None;
                    } else if let Some(c) = parse_color(&tok) {
                        style.background = if c.a == 0 { None } else { Some(c) };
                    }
                }
            }
        }
        "font-size" => apply_font_size(style, parent, v),
        "font-weight" => apply_font_weight(style, parent, v),
        "font-style" => match lower.as_str() {
            "italic" | "oblique" => style.italic = true,
            "normal" => style.italic = false,
            "inherit" => style.italic = parent.italic,
            _ => {}
        },
        "font-family" => {
            style.mono = if lower == "inherit" {
                parent.mono
            } else {
                is_mono_family(v)
            };
        }
        "font" => {
            if lower == "inherit" {
                style.font_size = parent.font_size;
                style.bold = parent.bold;
                style.italic = parent.italic;
                style.mono = parent.mono;
            } else {
                let toks = split_values(v);
                let mut family_start = None;
                for (i, tok) in toks.iter().enumerate() {
                    let t = tok.to_ascii_lowercase();
                    match t.as_str() {
                        "italic" | "oblique" => style.italic = true,
                        "normal" | "small-caps" => {}
                        "bold" | "bolder" => style.bold = true,
                        "lighter" => style.bold = false,
                        "xx-small" | "x-small" | "small" | "medium" | "large" | "x-large"
                        | "xx-large" | "smaller" | "larger" => apply_font_size(style, parent, &t),
                        _ => {
                            if let Some(n) =
                                t.parse::<f32>().ok().filter(|n| (1.0..=1000.0).contains(n))
                            {
                                style.bold = n >= 600.0;
                                continue;
                            }
                            let size_part = t.split('/').next().unwrap_or("");
                            if let Some(sz) =
                                parse_length(size_part, parent.font_size, rem, parent.font_size)
                            {
                                if sz > 0.0 {
                                    style.font_size = sz.clamp(1.0, 512.0);
                                }
                                family_start = Some(i + 1);
                                break;
                            }
                            family_start = Some(i);
                            break;
                        }
                    }
                }
                if let Some(start) = family_start {
                    let fam = toks[start.min(toks.len())..].join(" ");
                    // Skip a standalone `/line-height` or line-height token after the size.
                    let fam_clean: String = fam
                        .split_whitespace()
                        .filter(|t| !t.starts_with('/') && t.parse::<f32>().is_err())
                        .collect::<Vec<_>>()
                        .join(" ");
                    style.mono = is_mono_family(&fam_clean);
                }
            }
        }
        "text-decoration" | "text-decoration-line" => {
            if lower == "inherit" {
                style.underline = parent.underline;
            } else if v
                .split_whitespace()
                .any(|t| t.eq_ignore_ascii_case("underline"))
            {
                style.underline = true;
            } else if v.split_whitespace().any(|t| t.eq_ignore_ascii_case("none")) {
                style.underline = false;
            }
        }
        "text-align" => {
            style.align = match lower.as_str() {
                "center" | "center-block" | "-webkit-center" | "-moz-center" => TextAlign::Center,
                "right" | "end" | "-webkit-right" | "-moz-right" => TextAlign::Right,
                "left" | "start" | "justify" | "-webkit-left" | "-moz-left" => TextAlign::Left,
                "inherit" => parent.align,
                _ => style.align,
            };
        }
        "white-space" => match lower.as_str() {
            "pre" | "pre-wrap" | "break-spaces" => {
                style.pre = true;
                style.nowrap = false;
            }
            "nowrap" => {
                style.pre = false;
                style.nowrap = true;
            }
            "normal" | "pre-line" => {
                style.pre = false;
                style.nowrap = false;
            }
            "inherit" => {
                style.pre = parent.pre;
                style.nowrap = parent.nowrap;
            }
            _ => {}
        },
        "margin" | "padding" => {
            let is_margin = name == "margin";
            let toks = split_values(v);
            if toks.len() > 4 || toks.is_empty() {
                return;
            }
            let mut vals = Vec::new();
            for t in &toks {
                let lc = t.to_ascii_lowercase();
                if lc == "auto" {
                    vals.push(0.0);
                } else if let Some(n) = len(t, cb_width) {
                    vals.push(if is_margin { n } else { n.max(0.0) });
                } else {
                    return;
                }
            }
            if let Some([t, r, b, l]) = box_values(&vals) {
                if is_margin {
                    style.margin_top = t;
                    style.margin_right = r;
                    style.margin_bottom = b;
                    style.margin_left = l;
                } else {
                    style.padding_top = t;
                    style.padding_right = r;
                    style.padding_bottom = b;
                    style.padding_left = l;
                }
            }
        }
        "margin-top" => {
            style.margin_top = if lower == "inherit" {
                parent.margin_top
            } else if let Some(n) = len(v, cb_width) {
                n
            } else {
                style.margin_top
            }
        }
        "margin-right" => {
            style.margin_right = if lower == "inherit" {
                parent.margin_right
            } else if let Some(n) = len(v, cb_width) {
                n
            } else {
                style.margin_right
            }
        }
        "margin-bottom" => {
            style.margin_bottom = if lower == "inherit" {
                parent.margin_bottom
            } else if let Some(n) = len(v, cb_width) {
                n
            } else {
                style.margin_bottom
            }
        }
        "margin-left" => {
            style.margin_left = if lower == "inherit" {
                parent.margin_left
            } else if let Some(n) = len(v, cb_width) {
                n
            } else {
                style.margin_left
            }
        }
        "padding-top" => {
            style.padding_top = if lower == "inherit" {
                parent.padding_top
            } else if let Some(n) = len(v, cb_width) {
                n.max(0.0)
            } else {
                style.padding_top
            }
        }
        "padding-right" => {
            style.padding_right = if lower == "inherit" {
                parent.padding_right
            } else if let Some(n) = len(v, cb_width) {
                n.max(0.0)
            } else {
                style.padding_right
            }
        }
        "padding-bottom" => {
            style.padding_bottom = if lower == "inherit" {
                parent.padding_bottom
            } else if let Some(n) = len(v, cb_width) {
                n.max(0.0)
            } else {
                style.padding_bottom
            }
        }
        "padding-left" => {
            style.padding_left = if lower == "inherit" {
                parent.padding_left
            } else if let Some(n) = len(v, cb_width) {
                n.max(0.0)
            } else {
                style.padding_left
            }
        }
        "border" => apply_border(style, v, [true, true, true, true]),
        "border-top" => apply_border(style, v, [true, false, false, false]),
        "border-right" => apply_border(style, v, [false, true, false, false]),
        "border-bottom" => apply_border(style, v, [false, false, true, false]),
        "border-left" => apply_border(style, v, [false, false, false, true]),
        "border-width" => {
            let toks = split_values(v);
            let mut vals = Vec::new();
            for t in &toks {
                match border_width_token(t, fs, rem) {
                    Some(w) => vals.push(w),
                    None => return,
                }
            }
            if let Some([t, r, b, l]) = box_values(&vals) {
                style.border_top = t;
                style.border_right = r;
                style.border_bottom = b;
                style.border_left = l;
            }
        }
        "border-style" => {
            let toks = split_values(v);
            let mut vals = Vec::new();
            for t in &toks {
                let l = t.to_ascii_lowercase();
                vals.push(match l.as_str() {
                    "none" | "hidden" => 0.0,
                    "solid" | "dashed" | "dotted" | "double" | "groove" | "ridge" | "inset"
                    | "outset" => -1.0,
                    _ => return,
                });
            }
            if let Some([t, r, b, l]) = box_values(&vals) {
                if t >= 0.0 {
                    style.border_top = 0.0;
                }
                if r >= 0.0 {
                    style.border_right = 0.0;
                }
                if b >= 0.0 {
                    style.border_bottom = 0.0;
                }
                if l >= 0.0 {
                    style.border_left = 0.0;
                }
            }
        }
        "border-color"
        | "border-top-color"
        | "border-right-color"
        | "border-bottom-color"
        | "border-left-color" => {
            if lower == "inherit" {
                style.border_color = parent.border_color;
            } else if lower == "currentcolor" {
                style.border_color = style.color;
            } else if let Some(c) =
                parse_color(v).or_else(|| parse_color(v.split_whitespace().next().unwrap_or("")))
            {
                style.border_color = c;
            }
        }
        "width" | "height" | "min-width" | "max-width" | "min-height" | "max-height" => {
            let is_width = name.contains("width");
            if lower == "inherit" {
                let pv = match name {
                    "width" => parent.width,
                    "height" => parent.height,
                    "min-width" => parent.min_width,
                    "max-width" => parent.max_width,
                    "min-height" => parent.min_height,
                    _ => parent.max_height,
                };
                set_size(style, name, pv);
                return;
            }
            if lower == "auto" || lower == "none" || lower == "initial" {
                set_size(style, name, None);
                return;
            }
            // Percentage heights need a definite containing block height, which
            // this layout does not track; they behave as `auto`.
            if !is_width && v.trim().ends_with('%') {
                return;
            }
            if let Some(n) = len(v, if is_width { cb_width } else { 0.0 }) {
                set_size(style, name, Some(n.max(0.0)));
            }
        }
        "list-style-type" => {
            if let Some(ls) = parse_list_style_type(&lower) {
                style.list_style = ls;
            }
        }
        "list-style" => {
            for tok in split_values(v) {
                if let Some(ls) = parse_list_style_type(&tok.to_ascii_lowercase()) {
                    style.list_style = ls;
                }
            }
        }
        _ => {}
    }
}

fn set_size(style: &mut Style, name: &str, value: Option<f32>) {
    match name {
        "width" => style.width = value,
        "height" => style.height = value,
        "min-width" => style.min_width = value,
        "max-width" => style.max_width = value,
        "min-height" => style.min_height = value,
        "max-height" => style.max_height = value,
        _ => {}
    }
}
