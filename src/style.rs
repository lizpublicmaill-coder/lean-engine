//! Computed style: a small user-agent stylesheet expressed as code.
//!
//! M1 supports the presentational defaults browsers apply to HTML (block vs
//! inline, heading sizes, margins, lists, links, bold/italic/monospace, pre,
//! form control placeholders). A real CSS cascade arrives in M2.

use markup5ever_rcdom::Handle;

use crate::dom::{attr, tag_of};
use crate::paint::Color;
use crate::text::FontKind;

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
    pub margin_top: f32,
    pub margin_right: f32,
    pub margin_bottom: f32,
    pub margin_left: f32,
    pub padding_top: f32,
    pub padding_right: f32,
    pub padding_bottom: f32,
    pub padding_left: f32,
    /// `<li>`: the parent draws a marker in the padding area.
    pub list_item: bool,
    /// Fixed size for replaced placeholder controls (inputs, buttons, ...).
    pub replaced: Option<(f32, f32)>,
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
            margin_top: 0.0,
            margin_right: 0.0,
            margin_bottom: 0.0,
            margin_left: 0.0,
            padding_top: 0.0,
            padding_right: 0.0,
            padding_bottom: 0.0,
            padding_left: 0.0,
            list_item: false,
            replaced: None,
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
    "html", "body", "div", "p", "section", "article", "header", "footer", "main", "nav", "aside", "form", "fieldset",
    "figure", "figcaption", "address", "details", "summary", "dl", "dt", "dd", "ul", "ol", "li", "blockquote", "pre",
    "hr", "table", "thead", "tbody", "tfoot", "tr", "caption", "center", "h1", "h2", "h3", "h4", "h5", "h6", "search",
    "menu", "dialog",
];

const HIDDEN_TAGS: &[&str] = &[
    "head", "script", "style", "title", "meta", "link", "noscript", "template", "base", "param", "source", "track",
    "area", "map",
];

/// Compute the style of an element node from its parent's style.
pub fn compute_style(node: &Handle, parent: &Style) -> Style {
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
    s.list_item = false;
    s.replaced = None;
    s.display = Display::Inline;

    let tag = match tag_of(node) {
        Some(t) => t,
        None => return s,
    };

    if attr(node, "hidden").is_some() {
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

    let parent_size = parent.font_size;
    match tag.as_str() {
        "html" => {
            s.font_size = 16.0;
        }
        "body" => {
            s.margin_top = 8.0;
            s.margin_right = 8.0;
            s.margin_bottom = 8.0;
            s.margin_left = 8.0;
            s.background = Some(Color::WHITE);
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
        "ul" | "ol" | "menu" => {
            s.margin_top = 1.0 * s.font_size;
            s.margin_bottom = 1.0 * s.font_size;
            s.padding_left = 40.0;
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
        "a" => {
            if attr(node, "href").is_some() {
                s.color = Color::rgb(6, 69, 173);
                s.underline = true;
            }
        }
        "th" => {
            s.bold = true;
            s.align = TextAlign::Center;
        }
        "img" => {
            s.display = Display::InlineBlock;
        }
        "input" => {
            let kind = attr(node, "type").unwrap_or_default().to_ascii_lowercase();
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
