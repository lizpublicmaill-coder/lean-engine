//! DOM layer: parses HTML with html5ever into an RcDom tree and offers
//! read-only helpers used by the layout engine.

use html5ever::parse_document;
use html5ever::tendril::TendrilSink;
use markup5ever_rcdom::{Handle, NodeData, RcDom};
use url::Url;

pub struct Document {
    pub dom: RcDom,
    /// Base URL used to resolve links and images (the page URL).
    pub url: Option<Url>,
}

impl Document {
    /// Parse an HTML string. `url` is the document URL used as the base for
    /// relative links and subresources.
    pub fn parse_html(html: &str, url: Option<Url>) -> Document {
        let mut input = html.as_bytes();
        let dom = parse_document(RcDom::default(), Default::default())
            .from_utf8()
            .read_from(&mut input)
            .unwrap_or_default();
        Document { dom, url }
    }

    /// Text of the first `<title>` element, trimmed.
    pub fn title(&self) -> String {
        match find_first(&self.dom.document, "title") {
            Some(node) => {
                let mut title = String::new();
                collect_text(&node, &mut title);
                title.split_whitespace().collect::<Vec<_>>().join(" ")
            }
            None => String::new(),
        }
    }

    /// Visible text of the document with whitespace collapsed.
    pub fn text_content(&self) -> String {
        let mut raw = String::new();
        collect_text(&self.dom.document, &mut raw);
        raw.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// Number of element nodes in the document.
    pub fn element_count(&self) -> usize {
        count_elements(&self.dom.document)
    }
}

/// Local name of an element node, or `None` for non-element nodes.
pub fn tag_of(node: &Handle) -> Option<String> {
    match &node.data {
        NodeData::Element { name, .. } => {
            let local: &str = name.local.as_ref();
            Some(local.to_string())
        }
        _ => None,
    }
}

/// Value of an attribute on an element node.
pub fn attr(node: &Handle, key: &str) -> Option<String> {
    if let NodeData::Element { attrs, .. } = &node.data {
        for a in attrs.borrow().iter() {
            let name: &str = a.name.local.as_ref();
            if name == key {
                return Some(a.value.to_string());
            }
        }
    }
    None
}

/// Text content of a text node.
pub fn text_of(node: &Handle) -> Option<String> {
    match &node.data {
        NodeData::Text { contents } => Some(contents.borrow().to_string()),
        _ => None,
    }
}

/// Depth-first search for the first element with the given local name.
pub fn find_first(node: &Handle, name: &str) -> Option<Handle> {
    if tag_of(node).as_deref() == Some(name) {
        return Some(node.clone());
    }
    for child in node.children.borrow().iter() {
        if let Some(found) = find_first(child, name) {
            return Some(found);
        }
    }
    None
}

const BLOCKISH_TAGS: &[&str] = &[
    "address", "article", "aside", "blockquote", "br", "caption", "dd", "div", "dl", "dt", "fieldset", "figcaption",
    "figure", "footer", "form", "h1", "h2", "h3", "h4", "h5", "h6", "header", "hr", "html", "body", "li", "main", "nav",
    "ol", "p", "pre", "section", "table", "td", "th", "tr", "ul",
];

fn collect_text(node: &Handle, out: &mut String) {
    match &node.data {
        NodeData::Text { contents } => {
            let s = contents.borrow().to_string();
            out.push_str(&s);
        }
        NodeData::Element { name, .. } => {
            let tag: &str = name.local.as_ref();
            if matches!(tag, "script" | "style" | "noscript" | "template" | "head") || attr(node, "hidden").is_some() {
                return;
            }
            // Separate block-level text runs so "Heading" and "Some" do not merge.
            let block = BLOCKISH_TAGS.contains(&tag);
            if block {
                out.push(' ');
            }
            for child in node.children.borrow().iter() {
                collect_text(child, out);
            }
            if block {
                out.push(' ');
            }
        }
        _ => {
            for child in node.children.borrow().iter() {
                collect_text(child, out);
            }
        }
    }
}

fn count_elements(node: &Handle) -> usize {
    let mut n = if tag_of(node).is_some() { 1 } else { 0 };
    for child in node.children.borrow().iter() {
        n += count_elements(child);
    }
    n
}
