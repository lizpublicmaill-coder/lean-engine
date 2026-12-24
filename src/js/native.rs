//! Native bridge for the M3 JavaScript environment: the `JsState` behind the
//! global `__lean` object and the rquickjs registrations of every `__lean.*`
//! function described in `docs/m3-js-contract.md`.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use markup5ever_rcdom::{Handle, NodeData};
use rquickjs::{Ctx, Function, Object};
use url::Url;

use crate::dom::Document;
use crate::js::fragment;

const FETCH_MAX_BYTES: usize = 2 * 1024 * 1024;

/// State shared by every native closure of one document's QuickJS runtime.
pub struct JsState {
    /// The RcDom document node (the integration document, id 1).
    pub doc: Handle,
    /// Document URL (page URL), if any.
    pub doc_url: Option<Url>,
    /// `<base href>` resolved against the document URL, else the document URL.
    pub base_url: Option<Url>,
    /// Node table; index = JS node id. Index 0 is unused (0 means "none").
    nodes: Vec<Option<Handle>>,
    /// Reverse map: `Rc::as_ptr` address -> node id.
    by_ptr: HashMap<usize, i32>,
    pub console: Vec<String>,
    pub errors: Vec<String>,
    pub dialogs: Vec<String>,
    pub fetch_count: usize,
    pub local: BTreeMap<String, String>,
    pub session: BTreeMap<String, String>,
}

impl JsState {
    pub fn new(doc: &Document) -> JsState {
        let doc_url = doc.url.clone();
        let base_url = match crate::dom::find_first(&doc.dom.document, "base")
            .and_then(|b| crate::dom::attr(&b, "href"))
        {
            Some(href) if !href.trim().is_empty() => doc_url
                .as_ref()
                .and_then(|u| u.join(href.trim()).ok())
                .or_else(|| doc_url.clone()),
            _ => doc_url.clone(),
        };
        let document = doc.dom.document.clone();
        let mut st = JsState {
            doc: document.clone(),
            doc_url,
            base_url,
            nodes: vec![None],
            by_ptr: HashMap::new(),
            console: Vec::new(),
            errors: Vec::new(),
            dialogs: Vec::new(),
            fetch_count: 0,
            local: BTreeMap::new(),
            session: BTreeMap::new(),
        };
        st.intern(&document);
        st
    }

    /// Intern a node handle, returning its stable JS id.
    pub fn intern(&mut self, node: &Handle) -> i32 {
        let ptr = Rc::as_ptr(node) as usize;
        if let Some(&id) = self.by_ptr.get(&ptr) {
            if let Some(Some(existing)) = self.nodes.get(id as usize) {
                if Rc::ptr_eq(existing, node) {
                    return id;
                }
            }
        }
        self.nodes.push(Some(node.clone()));
        let id = (self.nodes.len() - 1) as i32;
        self.by_ptr.insert(ptr, id);
        id
    }

    /// Id of the document node (always the first interned node).
    pub fn document_id(&self) -> i32 {
        let ptr = Rc::as_ptr(&self.doc) as usize;
        self.by_ptr.get(&ptr).copied().unwrap_or(0)
    }

    /// Replace the node stored under `id` (used when a comment must be
    /// re-created to change its data); updates the pointer map too.
    pub fn replace_node(&mut self, id: i32, old: &Handle, new: &Handle) {
        if id <= 0 || id as usize >= self.nodes.len() {
            return;
        }
        let old_ptr = Rc::as_ptr(old) as usize;
        if self.by_ptr.get(&old_ptr) == Some(&id) {
            self.by_ptr.remove(&old_ptr);
        }
        self.nodes[id as usize] = Some(new.clone());
        self.by_ptr.insert(Rc::as_ptr(new) as usize, id);
    }

    pub fn get(&self, id: i32) -> Option<Handle> {
        if id <= 0 {
            return None;
        }
        self.nodes.get(id as usize).and_then(|o| o.clone())
    }
}

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn fetch_json(status: u16, url: &str, body: &str, error: &str) -> String {
    format!(
        "{{\"status\":{},\"url\":\"{}\",\"body\":\"{}\",\"error\":\"{}\"}}",
        status,
        json_escape(url),
        json_escape(body),
        json_escape(error)
    )
}

fn resolve_fetch_url(raw: &str, base: Option<&Url>) -> Result<Url, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Err("empty URL".to_string());
    }
    // Absolute URL with a scheme? (`scheme:` before any `/`, `?` or `#`.)
    let mut scheme_end: Option<usize> = None;
    for (i, ch) in s.char_indices() {
        if ch == ':' {
            scheme_end = Some(i);
            break;
        }
        if ch == '/' || ch == '?' || ch == '#' {
            break;
        }
    }
    if let Some(colon) = scheme_end {
        let scheme = &s[..colon];
        let valid_scheme = !scheme.is_empty()
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '-' || c == '.')
            && scheme
                .chars()
                .next()
                .map(|c| c.is_ascii_alphabetic())
                .unwrap_or(false);
        if valid_scheme {
            let lower = scheme.to_ascii_lowercase();
            match lower.as_str() {
                "http" | "https" | "file" => {
                    return Url::parse(s).map_err(|e| format!("invalid URL: {e}"));
                }
                other => return Err(format!("unsupported scheme: {other}")),
            }
        }
    }
    let base = base.ok_or_else(|| "no base URL".to_string())?;
    base.join(s).map_err(|e| format!("invalid URL: {e}"))
}

fn native_fetch(state: &Rc<RefCell<JsState>>, raw_url: &str) -> String {
    let (doc_url, base_url) = {
        let mut st = state.borrow_mut();
        st.fetch_count += 1;
        (st.doc_url.clone(), st.base_url.clone())
    };
    let resolved = match resolve_fetch_url(raw_url, base_url.as_ref().or(doc_url.as_ref())) {
        Ok(u) => u,
        Err(e) => return fetch_json(0, "", "", &e),
    };
    match resolved.scheme() {
        "http" | "https" => match crate::net::fetch(&resolved, FETCH_MAX_BYTES) {
            Ok(r) => {
                let body = String::from_utf8_lossy(&r.body);
                fetch_json(r.status, r.final_url.as_str(), &body, "")
            }
            Err(e) => fetch_json(0, "", "", &e),
        },
        "file" => {
            let path = match resolved.to_file_path() {
                Ok(p) => p,
                Err(_) => return fetch_json(0, "", "", &format!("invalid file url: {resolved}")),
            };
            match std::fs::read(&path) {
                Ok(mut bytes) => {
                    if bytes.len() > FETCH_MAX_BYTES {
                        bytes.truncate(FETCH_MAX_BYTES);
                    }
                    let body = String::from_utf8_lossy(&bytes);
                    fetch_json(200, resolved.as_str(), &body, "")
                }
                Err(e) => fetch_json(0, "", "", &format!("cannot read {}: {e}", path.display())),
            }
        }
        other => fetch_json(0, "", "", &format!("unsupported scheme: {other}")),
    }
}

fn location_strings(url: Option<&Url>) -> Vec<(&'static str, String)> {
    match url {
        None => vec![
            ("locationHref", "about:blank".to_string()),
            ("locationProtocol", "about:".to_string()),
            ("locationHost", String::new()),
            ("locationHostname", String::new()),
            ("locationPort", String::new()),
            ("locationPathname", "blank".to_string()),
            ("locationSearch", String::new()),
            ("locationHash", String::new()),
            ("locationOrigin", String::new()),
        ],
        Some(u) => {
            let scheme = u.scheme();
            let hostname = u.host_str().unwrap_or("").to_string();
            let port = u.port().map(|p| p.to_string()).unwrap_or_default();
            let host = if port.is_empty() {
                hostname.clone()
            } else {
                format!("{hostname}:{port}")
            };
            let search = u.query().map(|q| format!("?{q}")).unwrap_or_default();
            let hash = u.fragment().map(|f| format!("#{f}")).unwrap_or_default();
            let origin = match scheme {
                "http" | "https" => u.origin().ascii_serialization(),
                _ => String::new(),
            };
            vec![
                ("locationHref", u.as_str().to_string()),
                ("locationProtocol", format!("{scheme}:")),
                ("locationHost", host),
                ("locationHostname", hostname),
                ("locationPort", port),
                ("locationPathname", u.path().to_string()),
                ("locationSearch", search),
                ("locationHash", hash),
                ("locationOrigin", origin),
            ]
        }
    }
}

fn node_type_of(node: &Handle) -> i32 {
    match &node.data {
        NodeData::Element { .. } => 1,
        NodeData::Text { .. } => 3,
        NodeData::Comment { .. } => 8,
        NodeData::Document => 9,
        _ => 0,
    }
}

fn node_name_of(node: &Handle) -> String {
    match &node.data {
        NodeData::Element { name, .. } => name.local.to_string(),
        NodeData::Text { .. } => "#text".to_string(),
        NodeData::Comment { .. } => "#comment".to_string(),
        NodeData::Document => "#document".to_string(),
        _ => String::new(),
    }
}

fn is_element(node: &Handle) -> bool {
    matches!(&node.data, NodeData::Element { .. })
}

fn sibling_id(state: &Rc<RefCell<JsState>>, id: i32, next: bool) -> i32 {
    let node = match state.borrow().get(id) {
        Some(n) => n,
        None => return 0,
    };
    let weak = node.parent.take();
    let parent = weak.as_ref().and_then(|w| w.upgrade());
    node.parent.set(weak);
    let parent = match parent {
        Some(p) => p,
        None => return 0,
    };
    let sibling = {
        let children = parent.children.borrow();
        match children.iter().position(|c| Rc::ptr_eq(c, &node)) {
            Some(pos) => {
                if next {
                    children.get(pos + 1).cloned()
                } else if pos > 0 {
                    children.get(pos - 1).cloned()
                } else {
                    None
                }
            }
            None => None,
        }
    };
    match sibling {
        Some(s) => state.borrow_mut().intern(&s),
        None => 0,
    }
}

// ---------------------------------------------------------------------------
// Registration
// ---------------------------------------------------------------------------

/// Create the `__lean` object with its environment properties and every
/// native function, and install it on the context's global object.
pub fn install<'js>(ctx: &Ctx<'js>, state: &Rc<RefCell<JsState>>) -> rquickjs::Result<()> {
    let lean = Object::new(ctx.clone())?;

    // ----- environment properties -----
    let (document_id, doc_url_string, base_url_string, doc_url) = {
        let st = state.borrow();
        let doc_url = st.doc_url.clone();
        (
            st.document_id(),
            st.doc_url.as_ref().map(|u| u.to_string()).unwrap_or_default(),
            st.base_url.as_ref().map(|u| u.to_string()).unwrap_or_default(),
            doc_url,
        )
    };
    lean.set("documentId", document_id)?;
    lean.set("docURL", doc_url_string)?;
    lean.set("baseURL", base_url_string)?;
    lean.set("userAgent", crate::net::USER_AGENT)?;
    for (key, value) in location_strings(doc_url.as_ref()) {
        lean.set(key, value)?;
    }

    // ----- console / dialogs -----
    {
        let st = state.clone();
        lean.set(
            "log",
            Function::new(ctx.clone(), move |level: String, text: String| {
                st.borrow_mut().console.push(format!("{level}: {text}"));
            })?,
        )?;
    }
    {
        let st = state.clone();
        lean.set(
            "dialog",
            Function::new(ctx.clone(), move |_kind: String, message: String| {
                st.borrow_mut().dialogs.push(message);
            })?,
        )?;
    }

    // ----- fetch -----
    {
        let st = state.clone();
        lean.set(
            "fetch",
            Function::new(
                ctx.clone(),
                move |_method: String, url: String, _body: Option<String>| -> String {
                    native_fetch(&st, &url)
                },
            )?,
        )?;
    }

    // ----- storage -----
    {
        let st = state.clone();
        lean.set(
            "storageGet",
            Function::new(ctx.clone(), move |kind: String, key: String| -> Option<String> {
                let st = st.borrow();
                if kind == "local" {
                    st.local.get(&key).cloned()
                } else {
                    st.session.get(&key).cloned()
                }
            })?,
        )?;
    }
    {
        let st = state.clone();
        lean.set(
            "storageSet",
            Function::new(ctx.clone(), move |kind: String, key: String, value: String| {
                let mut st = st.borrow_mut();
                if kind == "local" {
                    st.local.insert(key, value);
                } else {
                    st.session.insert(key, value);
                }
            })?,
        )?;
    }
    {
        let st = state.clone();
        lean.set(
            "storageRemove",
            Function::new(ctx.clone(), move |kind: String, key: String| {
                let mut st = st.borrow_mut();
                if kind == "local" {
                    st.local.remove(&key);
                } else {
                    st.session.remove(&key);
                }
            })?,
        )?;
    }
    {
        let st = state.clone();
        lean.set(
            "storageKeys",
            Function::new(ctx.clone(), move |kind: String| -> Vec<String> {
                let st = st.borrow();
                if kind == "local" {
                    st.local.keys().cloned().collect()
                } else {
                    st.session.keys().cloned().collect()
                }
            })?,
        )?;
    }

    // ----- node inspection -----
    {
        let st = state.clone();
        lean.set(
            "nodeType",
            Function::new(ctx.clone(), move |id: i32| -> i32 {
                let node = match st.borrow().get(id) {
                    Some(n) => n,
                    None => return 0,
                };
                node_type_of(&node)
            })?,
        )?;
    }
    {
        let st = state.clone();
        lean.set(
            "nodeName",
            Function::new(ctx.clone(), move |id: i32| -> String {
                let node = match st.borrow().get(id) {
                    Some(n) => n,
                    None => return String::new(),
                };
                node_name_of(&node)
            })?,
        )?;
    }
    {
        let st = state.clone();
        lean.set(
            "createElement",
            Function::new(ctx.clone(), move |tag: String| -> i32 {
                match fragment::create_element(&tag) {
                    Some(node) => st.borrow_mut().intern(&node),
                    None => 0,
                }
            })?,
        )?;
    }
    {
        let st = state.clone();
        lean.set(
            "createTextNode",
            Function::new(ctx.clone(), move |text: String| -> i32 {
                let node = fragment::create_text(&text);
                st.borrow_mut().intern(&node)
            })?,
        )?;
    }
    {
        let st = state.clone();
        lean.set(
            "createComment",
            Function::new(ctx.clone(), move |text: String| -> i32 {
                let node = fragment::create_comment(&text);
                st.borrow_mut().intern(&node)
            })?,
        )?;
    }

    // ----- attributes -----
    {
        let st = state.clone();
        lean.set(
            "getAttribute",
            Function::new(ctx.clone(), move |id: i32, name: String| -> Option<String> {
                let node = st.borrow().get(id)?;
                fragment::get_attribute(&node, &name)
            })?,
        )?;
    }
    {
        let st = state.clone();
        lean.set(
            "setAttribute",
            Function::new(ctx.clone(), move |id: i32, name: String, value: String| {
                if let Some(node) = st.borrow().get(id) {
                    fragment::set_attribute(&node, &name, &value);
                }
            })?,
        )?;
    }
    {
        let st = state.clone();
        lean.set(
            "removeAttribute",
            Function::new(ctx.clone(), move |id: i32, name: String| {
                if let Some(node) = st.borrow().get(id) {
                    fragment::remove_attribute(&node, &name);
                }
            })?,
        )?;
    }
    {
        let st = state.clone();
        lean.set(
            "attributeNames",
            Function::new(ctx.clone(), move |id: i32| -> Vec<String> {
                match st.borrow().get(id) {
                    Some(node) => fragment::attribute_names(&node),
                    None => Vec::new(),
                }
            })?,
        )?;
    }

    // ----- tree navigation -----
    {
        let st = state.clone();
        lean.set(
            "parentNode",
            Function::new(ctx.clone(), move |id: i32| -> i32 {
                let node = match st.borrow().get(id) {
                    Some(n) => n,
                    None => return 0,
                };
                let weak = node.parent.take();
                let parent = weak.as_ref().and_then(|w| w.upgrade());
                node.parent.set(weak);
                match parent {
                    Some(p) => st.borrow_mut().intern(&p),
                    None => 0,
                }
            })?,
        )?;
    }
    {
        let st = state.clone();
        lean.set(
            "firstChild",
            Function::new(ctx.clone(), move |id: i32| -> i32 {
                let node = match st.borrow().get(id) {
                    Some(n) => n,
                    None => return 0,
                };
                let child = node.children.borrow().first().cloned();
                match child {
                    Some(c) => st.borrow_mut().intern(&c),
                    None => 0,
                }
            })?,
        )?;
    }
    {
        let st = state.clone();
        lean.set(
            "lastChild",
            Function::new(ctx.clone(), move |id: i32| -> i32 {
                let node = match st.borrow().get(id) {
                    Some(n) => n,
                    None => return 0,
                };
                let child = node.children.borrow().last().cloned();
                match child {
                    Some(c) => st.borrow_mut().intern(&c),
                    None => 0,
                }
            })?,
        )?;
    }
    {
        let st = state.clone();
        lean.set(
            "nextSibling",
            Function::new(ctx.clone(), move |id: i32| -> i32 { sibling_id(&st, id, true) })?,
        )?;
    }
    {
        let st = state.clone();
        lean.set(
            "previousSibling",
            Function::new(ctx.clone(), move |id: i32| -> i32 { sibling_id(&st, id, false) })?,
        )?;
    }
    {
        let st = state.clone();
        lean.set(
            "appendChild",
            Function::new(ctx.clone(), move |parent_id: i32, child_id: i32| -> i32 {
                let (parent, child) = {
                    let st = st.borrow();
                    (st.get(parent_id), st.get(child_id))
                };
                let (parent, child) = match (parent, child) {
                    (Some(p), Some(c)) => (p, c),
                    _ => return 0,
                };
                if Rc::ptr_eq(&parent, &child) || fragment::is_ancestor_of(&child, &parent) {
                    return 0;
                }
                fragment::append_child(&parent, &child);
                child_id
            })?,
        )?;
    }
    {
        let st = state.clone();
        lean.set(
            "insertBefore",
            Function::new(
                ctx.clone(),
                move |parent_id: i32, child_id: i32, ref_id: i32| -> i32 {
                    let (parent, child, reference) = {
                        let st = st.borrow();
                        (st.get(parent_id), st.get(child_id), st.get(ref_id))
                    };
                    let (parent, child) = match (parent, child) {
                        (Some(p), Some(c)) => (p, c),
                        _ => return 0,
                    };
                    if Rc::ptr_eq(&parent, &child) || fragment::is_ancestor_of(&child, &parent) {
                        return 0;
                    }
                    match reference {
                        Some(r) if !Rc::ptr_eq(&r, &child) => {
                            if fragment::insert_before(&parent, &child, &r) {
                                child_id
                            } else {
                                child_id
                            }
                        }
                        _ => {
                            fragment::append_child(&parent, &child);
                            child_id
                        }
                    }
                },
            )?,
        )?;
    }
    {
        let st = state.clone();
        lean.set(
            "removeChild",
            Function::new(ctx.clone(), move |parent_id: i32, child_id: i32| -> i32 {
                let (parent, child) = {
                    let st = st.borrow();
                    (st.get(parent_id), st.get(child_id))
                };
                match (parent, child) {
                    (Some(p), Some(c)) => {
                        if fragment::remove_child(&p, &c) {
                            child_id
                        } else {
                            0
                        }
                    }
                    _ => 0,
                }
            })?,
        )?;
    }
    {
        let st = state.clone();
        lean.set(
            "cloneNode",
            Function::new(ctx.clone(), move |id: i32, deep: bool| -> i32 {
                let node = match st.borrow().get(id) {
                    Some(n) => n,
                    None => return 0,
                };
                if matches!(&node.data, NodeData::Document) {
                    return 0;
                }
                if node_type_of(&node) == 0 {
                    return 0;
                }
                let copy = fragment::clone_node(&node, deep);
                st.borrow_mut().intern(&copy)
            })?,
        )?;
    }

    // ----- text data -----
    {
        let st = state.clone();
        lean.set(
            "textData",
            Function::new(ctx.clone(), move |id: i32| -> Option<String> {
                let node = st.borrow().get(id)?;
                match &node.data {
                    NodeData::Text { contents } => Some(contents.borrow().to_string()),
                    NodeData::Comment { contents } => Some(contents.to_string()),
                    _ => None,
                }
            })?,
        )?;
    }
    {
        let st = state.clone();
        lean.set(
            "setTextData",
            Function::new(ctx.clone(), move |id: i32, text: String| {
                let node = match st.borrow().get(id) {
                    Some(n) => n,
                    None => return,
                };
                if fragment::set_text_node_data(&node, &text) {
                    return;
                }
                if matches!(&node.data, NodeData::Comment { .. }) {
                    let replacement = fragment::replace_comment(&node, &text);
                    st.borrow_mut().replace_node(id, &node, &replacement);
                }
            })?,
        )?;
    }

    // ----- HTML serialization / parsing -----
    {
        let st = state.clone();
        lean.set(
            "innerHTML",
            Function::new(ctx.clone(), move |id: i32| -> String {
                let node = match st.borrow().get(id) {
                    Some(n) => n,
                    None => return String::new(),
                };
                if is_element(&node) {
                    fragment::serialize_children(&node)
                } else {
                    String::new()
                }
            })?,
        )?;
    }
    {
        let st = state.clone();
        lean.set(
            "setInnerHTML",
            Function::new(ctx.clone(), move |id: i32, html: String| {
                let node = match st.borrow().get(id) {
                    Some(n) => n,
                    None => return,
                };
                if !is_element(&node) {
                    return;
                }
                let children = fragment::parse_fragment_children(&html);
                fragment::replace_children(&node, children);
            })?,
        )?;
    }
    {
        let st = state.clone();
        lean.set(
            "outerHTML",
            Function::new(ctx.clone(), move |id: i32| -> String {
                let node = match st.borrow().get(id) {
                    Some(n) => n,
                    None => return String::new(),
                };
                if is_element(&node) {
                    fragment::serialize_node(&node)
                } else {
                    String::new()
                }
            })?,
        )?;
    }

    // ----- selectors -----
    {
        let st = state.clone();
        lean.set(
            "querySelector",
            Function::new(ctx.clone(), move |root_id: i32, selector: String| -> i32 {
                let root = match st.borrow().get(root_id) {
                    Some(n) => n,
                    None => return 0,
                };
                match fragment::query_selector(&root, &selector) {
                    Some(found) => st.borrow_mut().intern(&found),
                    None => 0,
                }
            })?,
        )?;
    }
    {
        let st = state.clone();
        lean.set(
            "querySelectorAll",
            Function::new(ctx.clone(), move |root_id: i32, selector: String| -> Vec<i32> {
                let root = match st.borrow().get(root_id) {
                    Some(n) => n,
                    None => return Vec::new(),
                };
                let found = fragment::query_selector_all(&root, &selector);
                let mut out = Vec::with_capacity(found.len());
                let mut st = st.borrow_mut();
                for node in &found {
                    out.push(st.intern(node));
                }
                out
            })?,
        )?;
    }
    {
        let st = state.clone();
        lean.set(
            "matches",
            Function::new(ctx.clone(), move |id: i32, selector: String| -> bool {
                let node = match st.borrow().get(id) {
                    Some(n) => n,
                    None => return false,
                };
                fragment::matches_selector(&node, &selector)
            })?,
        )?;
    }
    {
        let st = state.clone();
        lean.set(
            "closest",
            Function::new(ctx.clone(), move |id: i32, selector: String| -> i32 {
                let node = match st.borrow().get(id) {
                    Some(n) => n,
                    None => return 0,
                };
                match fragment::closest(&node, &selector) {
                    Some(found) => st.borrow_mut().intern(&found),
                    None => 0,
                }
            })?,
        )?;
    }

    ctx.globals().set("__lean", lean)?;
    Ok(())
}
