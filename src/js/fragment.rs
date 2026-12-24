//! Pure DOM helpers used by the M3 JavaScript bindings: element / text /
//! comment creation, HTML fragment parsing, serialization, tree mutation
//! keeping `children` and `parent` consistent, attributes and selector queries.
//!
//! Nothing here references QuickJS; `native.rs` maps node ids to `Handle`s.

use std::cell::RefCell;
use std::rc::Rc;

use html5ever::parse_fragment;
use html5ever::tendril::TendrilSink;
use markup5ever::tendril::StrTendril;
use markup5ever::{ns, Attribute, LocalName, QualName};
use markup5ever_rcdom::{Handle, Node, NodeData, RcDom};

use crate::css;
use crate::selector;

const VOID_ELEMENTS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

fn is_void_element(tag: &str) -> bool {
    VOID_ELEMENTS.contains(&tag)
}

fn element_name(node: &Handle) -> Option<String> {
    match &node.data {
        NodeData::Element { name, .. } => Some(name.local.to_string()),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Creation and fragment parsing
// ---------------------------------------------------------------------------

/// Parse an HTML fragment in the context of `context_tag` and return the
/// parsed nodes detached (`parent = None`) in document order.
fn parse_fragment_in_context(html: &str, context_tag: &str) -> Vec<Handle> {
    if html.is_empty() {
        return Vec::new();
    }
    let context = QualName::new(None, ns!(html), LocalName::from(context_tag));
    let sink = RcDom::default();
    let mut input = html.as_bytes();
    let dom = parse_fragment(sink, Default::default(), context, Vec::new(), false)
        .from_utf8()
        .read_from(&mut input)
        .unwrap_or_default();

    // The fragment tree is: document -> html (parser root) -> parsed nodes.
    //
    // Important: `RcDom`'s `Drop` steals the children of every node it visits
    // (`mem::take`), so the parser root must not still own the nodes we hand
    // out: dropping it would empty the surviving top-level nodes. Sever the
    // root's child list (and the document's in the fallback path) first.
    let root = {
        let children = dom.document.children.borrow();
        children
            .iter()
            .find(|n| element_name(n).as_deref() == Some("html"))
            .cloned()
    };
    let mut out = Vec::new();
    if let Some(root) = root {
        let kids: Vec<Handle> = std::mem::take(&mut *root.children.borrow_mut());
        for k in kids {
            k.parent.set(None);
            out.push(k);
        }
    } else {
        let kids: Vec<Handle> = std::mem::take(&mut *dom.document.children.borrow_mut());
        for k in kids {
            k.parent.set(None);
            out.push(k);
        }
    }
    out
}

/// Parse an HTML fragment with a `<body>` context element.
pub fn parse_fragment_children(html: &str) -> Vec<Handle> {
    parse_fragment_in_context(html, "body")
}

/// Pick a parser context element in which `tag` is allowed, so creating
/// table cells / rows / list items / options works like in a browser.
fn context_for_tag(lower_tag: &str) -> &'static str {
    match lower_tag {
        "tr" => "tbody",
        "td" | "th" => "tr",
        "tbody" | "thead" | "tfoot" | "caption" | "colgroup" => "table",
        "col" => "colgroup",
        "option" | "optgroup" => "select",
        "li" => "ul",
        "dt" | "dd" => "dl",
        "legend" => "fieldset",
        "summary" => "details",
        "source" => "video",
        "track" => "video",
        _ => "body",
    }
}

fn valid_tag_name(tag: &str) -> bool {
    let mut chars = tag.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// Create a detached element node. `None` when `tag` is not a valid element
/// name or cannot be parsed.
pub fn create_element(tag: &str) -> Option<Handle> {
    if !valid_tag_name(tag) {
        return None;
    }
    let lower = tag.to_ascii_lowercase();
    let markup = format!("<{lower}></{lower}>");
    let context = context_for_tag(&lower);
    let kids = parse_fragment_in_context(&markup, context);
    if kids.is_empty() && context != "body" {
        // Fall back to the plain body context before giving up.
        let kids = parse_fragment_children(&markup);
        return kids.into_iter().find(|n| element_name(n).is_some());
    }
    kids.into_iter().find(|n| element_name(n).is_some())
}

pub fn create_text(text: &str) -> Handle {
    Node::new(NodeData::Text {
        contents: RefCell::new(StrTendril::from_slice(text)),
    })
}

pub fn create_comment(text: &str) -> Handle {
    Node::new(NodeData::Comment {
        contents: StrTendril::from_slice(text),
    })
}

// ---------------------------------------------------------------------------
// Serialization
// ---------------------------------------------------------------------------

fn escape_text(text: &str, out: &mut String) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
}

fn escape_attr(value: &str, out: &mut String) {
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            _ => out.push(ch),
        }
    }
}

fn serialize_into(node: &Handle, out: &mut String) {
    match &node.data {
        NodeData::Document => {
            let kids: Vec<Handle> = node.children.borrow().clone();
            for k in kids {
                serialize_into(&k, out);
            }
        }
        NodeData::Doctype { name, .. } => {
            out.push_str("<!DOCTYPE ");
            out.push_str(name);
            out.push('>');
        }
        NodeData::Text { contents } => {
            escape_text(&contents.borrow().to_string(), out);
        }
        NodeData::Comment { contents } => {
            out.push_str("<!--");
            out.push_str(contents);
            out.push_str("-->");
        }
        NodeData::ProcessingInstruction { .. } => {}
        NodeData::Element { name, attrs, .. } => {
            let tag = name.local.to_ascii_lowercase();
            out.push('<');
            out.push_str(&tag);
            let attr_list: Vec<(String, String)> = attrs
                .borrow()
                .iter()
                .map(|a| (a.name.local.to_string(), a.value.to_string()))
                .collect();
            for (key, value) in attr_list {
                out.push(' ');
                out.push_str(&key);
                out.push_str("=\"");
                escape_attr(&value, out);
                out.push('"');
            }
            out.push('>');
            if !is_void_element(&tag) {
                let kids: Vec<Handle> = node.children.borrow().clone();
                for k in kids {
                    serialize_into(&k, out);
                }
                out.push_str("</");
                out.push_str(&tag);
                out.push('>');
            }
        }
    }
}

/// Serialized children of a node (`innerHTML`).
pub fn serialize_children(node: &Handle) -> String {
    let mut out = String::new();
    let kids: Vec<Handle> = node.children.borrow().clone();
    for k in kids {
        serialize_into(&k, &mut out);
    }
    out
}

/// Serialized node itself (`outerHTML`); for a document, its children.
pub fn serialize_node(node: &Handle) -> String {
    let mut out = String::new();
    serialize_into(node, &mut out);
    out
}

// ---------------------------------------------------------------------------
// Text content
// ---------------------------------------------------------------------------

fn collect_text(node: &Handle, out: &mut String) {
    match &node.data {
        NodeData::Text { contents } => out.push_str(&contents.borrow().to_string()),
        NodeData::Comment { .. } | NodeData::Doctype { .. } | NodeData::ProcessingInstruction { .. } => {}
        _ => {
            let kids: Vec<Handle> = node.children.borrow().clone();
            for k in kids {
                collect_text(&k, out);
            }
        }
    }
}

/// Concatenated text of all `Text` descendants (no separators).
pub fn text_content(node: &Handle) -> String {
    let mut out = String::new();
    collect_text(node, &mut out);
    out
}

/// Set the data of a `Text` node in place. Returns false for other nodes.
pub fn set_text_node_data(node: &Handle, text: &str) -> bool {
    if let NodeData::Text { contents } = &node.data {
        *contents.borrow_mut() = StrTendril::from_slice(text);
        true
    } else {
        false
    }
}

/// Replace a comment node with a fresh comment carrying `text`, splicing the
/// new node into the parent at the same position. Returns the new handle
/// (detached when the old node had no parent).
pub fn replace_comment(node: &Handle, text: &str) -> Handle {
    let replacement = create_comment(text);
    let weak = node.parent.take();
    let parent = weak.as_ref().and_then(|w| w.upgrade());
    if let Some(p) = parent {
        let mut children = p.children.borrow_mut();
        if let Some(pos) = children.iter().position(|c| Rc::ptr_eq(c, node)) {
            replacement.parent.set(Some(Rc::downgrade(&p)));
            children[pos] = replacement.clone();
        }
    }
    node.parent.set(None);
    replacement
}

/// Replace the content of a node: for text/comment nodes their data; for
/// elements/documents one text child (or none for empty text).
pub fn set_text_content(node: &Handle, text: &str) {
    match &node.data {
        NodeData::Text { .. } => {
            set_text_node_data(node, text);
        }
        NodeData::Comment { .. } => {
            let _ = replace_comment(node, text);
        }
        NodeData::Element { .. } | NodeData::Document => {
            let old: Vec<Handle> = {
                let mut ch = node.children.borrow_mut();
                std::mem::take(&mut *ch)
            };
            for k in &old {
                k.parent.set(None);
            }
            if !text.is_empty() {
                let t = create_text(text);
                t.parent.set(Some(Rc::downgrade(node)));
                node.children.borrow_mut().push(t);
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Cloning
// ---------------------------------------------------------------------------

/// Detached copy of a node. Elements copy their attributes; `deep` copies
/// descendants too.
pub fn clone_node(node: &Handle, deep: bool) -> Handle {
    match &node.data {
        NodeData::Element { name, attrs, .. } => {
            let tag = &name.local;
            let attr_list: Vec<(String, String)> = attrs
                .borrow()
                .iter()
                .map(|a| (a.name.local.to_string(), a.value.to_string()))
                .collect();
            match create_element(tag) {
                Some(clone) => {
                    for (key, value) in &attr_list {
                        set_attribute(&clone, key, value);
                    }
                    if deep {
                        let kids: Vec<Handle> = node.children.borrow().clone();
                        for k in kids {
                            let c = clone_node(&k, true);
                            append_child(&clone, &c);
                        }
                    }
                    clone
                }
                None => create_comment(""),
            }
        }
        NodeData::Text { contents } => create_text(&contents.borrow().to_string()),
        NodeData::Comment { contents } => create_comment(contents),
        NodeData::Document => Node::new(NodeData::Document),
        _ => create_comment(""),
    }
}

// ---------------------------------------------------------------------------
// Tree mutation
// ---------------------------------------------------------------------------

/// True when `ancestor` is `node` itself or one of its ancestors.
pub fn is_ancestor_of(ancestor: &Handle, node: &Handle) -> bool {
    let mut cur = node.clone();
    for _ in 0..100_000 {
        if Rc::ptr_eq(&cur, ancestor) {
            return true;
        }
        let weak = cur.parent.take();
        let parent = weak.as_ref().and_then(|w| w.upgrade());
        cur.parent.set(weak);
        match parent {
            Some(p) => cur = p,
            None => return false,
        }
    }
    false
}

/// Remove `node` from its parent (if any) and clear its parent pointer.
pub fn detach(node: &Handle) {
    let weak = node.parent.take();
    let parent = weak.as_ref().and_then(|w| w.upgrade());
    if let Some(p) = parent {
        let mut children = p.children.borrow_mut();
        if let Some(pos) = children.iter().position(|c| Rc::ptr_eq(c, node)) {
            children.remove(pos);
        }
    }
    node.parent.set(None);
}

/// Append `child` to `parent`, detaching it from any previous parent first.
/// No-op when `child` is `parent` or one of its ancestors.
pub fn append_child(parent: &Handle, child: &Handle) {
    if Rc::ptr_eq(parent, child) || is_ancestor_of(child, parent) {
        return;
    }
    detach(child);
    child.parent.set(Some(Rc::downgrade(parent)));
    parent.children.borrow_mut().push(child.clone());
}

/// Insert `child` into `parent` before `reference`. Returns true when it was
/// inserted before `reference`; when `reference` is not a child of `parent`
/// (or is `child` itself) the child is appended and false is returned.
pub fn insert_before(parent: &Handle, child: &Handle, reference: &Handle) -> bool {
    if Rc::ptr_eq(parent, child) || Rc::ptr_eq(child, reference) || is_ancestor_of(child, parent) {
        return false;
    }
    detach(child);
    let mut children = parent.children.borrow_mut();
    if let Some(pos) = children.iter().position(|c| Rc::ptr_eq(c, reference)) {
        children.insert(pos, child.clone());
        drop(children);
        child.parent.set(Some(Rc::downgrade(parent)));
        true
    } else {
        children.push(child.clone());
        drop(children);
        child.parent.set(Some(Rc::downgrade(parent)));
        false
    }
}

/// Remove `child` from `parent` when it is a direct child.
pub fn remove_child(parent: &Handle, child: &Handle) -> bool {
    let mut children = parent.children.borrow_mut();
    if let Some(pos) = children.iter().position(|c| Rc::ptr_eq(c, child)) {
        children.remove(pos);
        drop(children);
        child.parent.set(None);
        true
    } else {
        false
    }
}

/// Replace all children of `parent` with `new_children`, fixing parent cells.
pub fn replace_children(parent: &Handle, new_children: Vec<Handle>) {
    let old: Vec<Handle> = {
        let mut ch = parent.children.borrow_mut();
        std::mem::replace(&mut *ch, Vec::new())
    };
    for k in &old {
        k.parent.set(None);
    }
    {
        let mut ch = parent.children.borrow_mut();
        for k in &new_children {
            k.parent.set(Some(Rc::downgrade(parent)));
            ch.push(k.clone());
        }
    }
}

// ---------------------------------------------------------------------------
// Attributes
// ---------------------------------------------------------------------------

/// Value of the first attribute matching `name` ASCII-case-insensitively.
pub fn get_attribute(node: &Handle, name: &str) -> Option<String> {
    if let NodeData::Element { attrs, .. } = &node.data {
        for a in attrs.borrow().iter() {
            if (&*a.name.local).eq_ignore_ascii_case(name) {
                return Some(a.value.to_string());
            }
        }
    }
    None
}

/// Set an attribute (name lowercased), replacing an existing value or
/// appending a new attribute at the end.
pub fn set_attribute(node: &Handle, name: &str, value: &str) {
    let lower = name.to_ascii_lowercase();
    if lower.is_empty() {
        return;
    }
    if let NodeData::Element { attrs, .. } = &node.data {
        let mut attrs = attrs.borrow_mut();
        for a in attrs.iter_mut() {
            if (&*a.name.local).eq_ignore_ascii_case(&lower) {
                a.value = StrTendril::from_slice(value);
                return;
            }
        }
        attrs.push(Attribute {
            name: QualName::new(None, ns!(), LocalName::from(lower.as_str())),
            value: StrTendril::from_slice(value),
        });
    }
}

pub fn remove_attribute(node: &Handle, name: &str) {
    if let NodeData::Element { attrs, .. } = &node.data {
        attrs
            .borrow_mut()
            .retain(|a| !(&*a.name.local).eq_ignore_ascii_case(name));
    }
}

/// Attribute names in document order.
pub fn attribute_names(node: &Handle) -> Vec<String> {
    if let NodeData::Element { attrs, .. } = &node.data {
        attrs
            .borrow()
            .iter()
            .map(|a| a.name.local.to_string())
            .collect()
    } else {
        Vec::new()
    }
}

// ---------------------------------------------------------------------------
// Selector queries
// ---------------------------------------------------------------------------

fn parse_selector(selector: &str) -> Vec<selector::Complex> {
    selector::parse_selector_list(&css::tokenize(selector))
}

fn collect_matches(node: &Handle, sels: &[selector::Complex], out: &mut Vec<Handle>) {
    let kids: Vec<Handle> = node.children.borrow().clone();
    for child in kids {
        if selector::is_element(&child) && sels.iter().any(|s| selector::matches(s, &child)) {
            out.push(child.clone());
        }
        collect_matches(&child, sels, out);
    }
}

/// All descendant elements (root excluded) matching `selector`, in document
/// order. Invalid selectors match nothing.
pub fn query_selector_all(root: &Handle, selector: &str) -> Vec<Handle> {
    let sels = parse_selector(selector);
    if sels.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    collect_matches(root, &sels, &mut out);
    out
}

/// First descendant element (root excluded) matching `selector`.
pub fn query_selector(root: &Handle, selector: &str) -> Option<Handle> {
    let sels = parse_selector(selector);
    if sels.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    collect_matches(root, &sels, &mut out);
    out.into_iter().next()
}

pub fn matches_selector(node: &Handle, selector: &str) -> bool {
    if !selector::is_element(node) {
        return false;
    }
    let sels = parse_selector(selector);
    if sels.is_empty() {
        return false;
    }
    sels.iter().any(|s| selector::matches(s, node))
}

/// First element in `node` or its ancestors matching `selector`.
pub fn closest(node: &Handle, selector: &str) -> Option<Handle> {
    let sels = parse_selector(selector);
    if sels.is_empty() {
        return None;
    }
    let mut cur = Some(node.clone());
    let mut guard = 0usize;
    while let Some(n) = cur {
        if selector::is_element(&n) && sels.iter().any(|s| selector::matches(s, &n)) {
            return Some(n);
        }
        guard += 1;
        if guard > 100_000 {
            break;
        }
        cur = selector::parent_of(&n);
    }
    None
}
