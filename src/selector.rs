//! CSS selectors: parsing, specificity and matching against the DOM.
//!
//! Supported: type, universal, `#id`, `.class`, attribute selectors with all
//! CSS operators, descendant / child / next-sibling / later-sibling
//! combinators, the structural pseudo-classes (`:first-child`, `:nth-child()`,
//! `:nth-of-type()`, ...), `:empty`, `:root`, `:not()`, `:is()`, `:where()`,
//! `:link`, `:checked`, `:disabled`/`:enabled`. Pseudo-elements and dynamic
//! pseudo-classes parse but never match a static document.

use markup5ever_rcdom::{Handle, NodeData};

use crate::css::{value_to_string, Tok};
use crate::dom::{attr, tag_of};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Specificity(pub u32, pub u32, pub u32);

impl Specificity {
    pub fn add(self, other: Specificity) -> Specificity {
        Specificity(self.0 + other.0, self.1 + other.1, self.2 + other.2)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Combinator {
    Descendant,
    Child,
    NextSibling,
    LaterSibling,
}

#[derive(Clone, Debug)]
pub struct Complex {
    /// Left-to-right compounds; `parts[i].combinator` relates part `i-1` to `i`
    /// (ignored for `i == 0`).
    pub parts: Vec<CompoundPart>,
}

#[derive(Clone, Debug)]
pub struct CompoundPart {
    pub combinator: Combinator,
    pub compound: Compound,
}

#[derive(Clone, Debug, Default)]
pub struct Compound {
    pub tag: Option<String>,
    pub universal: bool,
    pub ids: Vec<String>,
    pub classes: Vec<String>,
    pub attrs: Vec<AttrSelector>,
    pub pseudos: Vec<Pseudo>,
    /// Pseudo-elements (`::before`, ...) never match an element.
    pub never: bool,
}

#[derive(Clone, Debug)]
pub struct AttrSelector {
    pub name: String,
    pub op: AttrOp,
    pub value: String,
    pub case_insensitive: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttrOp {
    Exists,
    Equals,
    Includes,
    DashMatch,
    Prefix,
    Suffix,
    Substring,
}

#[derive(Clone, Debug)]
pub enum Pseudo {
    FirstChild,
    LastChild,
    OnlyChild,
    FirstOfType,
    LastOfType,
    OnlyOfType,
    NthChild(i32, i32),
    NthLastChild(i32, i32),
    NthOfType(i32, i32),
    NthLastOfType(i32, i32),
    Empty,
    Root,
    Not(Vec<Complex>),
    Is(Vec<Complex>),
    Where(Vec<Complex>),
    Link,
    Checked,
    Disabled,
    Enabled,
    Lang(String),
    /// Parses but never matches (`:hover`, `:visited`, `:focus`, unknown).
    Never,
}

impl Pseudo {
    fn specificity(&self) -> Specificity {
        match self {
            Pseudo::Where(_) => Specificity(0, 0, 0),
            Pseudo::Not(list) | Pseudo::Is(list) => list
                .iter()
                .map(specificity)
                .max()
                .unwrap_or(Specificity(0, 0, 0)),
            _ => Specificity(0, 1, 0),
        }
    }
}

// ---------------------------------------------------------------------------
// DOM helpers
// ---------------------------------------------------------------------------

pub fn is_element(node: &Handle) -> bool {
    matches!(node.data, NodeData::Element { .. })
}

/// Parent node (restoring the rcdom parent cell, which `take()` empties).
pub fn parent_of(node: &Handle) -> Option<Handle> {
    let p = node.parent.take();
    let out = p.as_ref().and_then(|w| w.upgrade());
    node.parent.set(p);
    out
}

pub fn parent_element(node: &Handle) -> Option<Handle> {
    let mut cur = parent_of(node)?;
    loop {
        if is_element(&cur) {
            return Some(cur);
        }
        cur = parent_of(&cur)?;
    }
}

/// Element children of a node, in document order.
fn element_children(node: &Handle) -> Vec<Handle> {
    node.children
        .borrow()
        .iter()
        .filter(|c| is_element(c))
        .cloned()
        .collect()
}

/// Index of `node` among its element siblings and the list itself.
fn sibling_position(node: &Handle) -> (Vec<Handle>, usize) {
    let siblings = match parent_of(node) {
        Some(p) => element_children(&p),
        None => vec![node.clone()],
    };
    let idx = siblings.iter().position(|s| std::rc::Rc::ptr_eq(s, node)).unwrap_or(0);
    (siblings, idx)
}

fn is_document_root(node: &Handle) -> bool {
    match parent_of(node) {
        Some(p) => !is_element(&p),
        None => true,
    }
}

// ---------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------

/// Parse a comma-separated selector list. Invalid selectors are dropped.
pub fn parse_selector_list(toks: &[Tok]) -> Vec<Complex> {
    let mut out = Vec::new();
    let mut cur: Vec<Tok> = Vec::new();
    let mut depth = 0i32;
    for t in toks {
        match t {
            // A `Function` token already includes its opening parenthesis, so it
            // must raise the depth too (otherwise `:is(.a, .b)` splits at the comma).
            Tok::Function(_) | Tok::LParen | Tok::LBracket => {
                depth += 1;
                cur.push(t.clone());
            }
            Tok::RParen | Tok::RBracket => {
                depth -= 1;
                cur.push(t.clone());
            }
            Tok::Comma if depth <= 0 => {
                if let Some(sel) = parse_complex(&cur) {
                    out.push(sel);
                }
                cur.clear();
            }
            _ => cur.push(t.clone()),
        }
    }
    if !cur.is_empty() {
        if let Some(sel) = parse_complex(&cur) {
            out.push(sel);
        }
    }
    out
}

fn trim_ws(toks: &[Tok]) -> &[Tok] {
    let mut a = 0;
    let mut b = toks.len();
    while a < b && matches!(toks[a], Tok::Ws) {
        a += 1;
    }
    while b > a && matches!(toks[b - 1], Tok::Ws) {
        b -= 1;
    }
    &toks[a..b]
}

fn parse_complex(toks: &[Tok]) -> Option<Complex> {
    let toks = trim_ws(toks);
    if toks.is_empty() {
        return None;
    }
    let mut parts: Vec<CompoundPart> = Vec::new();
    let mut pos = 0usize;
    let mut pending_comb: Option<Combinator> = None;
    let mut saw_ws = false;
    while pos < toks.len() {
        match &toks[pos] {
            Tok::Ws => {
                saw_ws = true;
                pos += 1;
                continue;
            }
            Tok::Delim('>') => {
                if parts.is_empty() || pending_comb.is_some() {
                    return None;
                }
                pending_comb = Some(Combinator::Child);
                pos += 1;
                saw_ws = false;
                continue;
            }
            Tok::Delim('+') => {
                if parts.is_empty() || pending_comb.is_some() {
                    return None;
                }
                pending_comb = Some(Combinator::NextSibling);
                pos += 1;
                saw_ws = false;
                continue;
            }
            Tok::Delim('~') => {
                if parts.is_empty() || pending_comb.is_some() {
                    return None;
                }
                pending_comb = Some(Combinator::LaterSibling);
                pos += 1;
                saw_ws = false;
                continue;
            }
            _ => {}
        }
        let comb = match pending_comb.take() {
            Some(c) => c,
            None if parts.is_empty() => Combinator::Descendant,
            None if saw_ws => Combinator::Descendant,
            None => return None, // two compounds with no combinator
        };
        saw_ws = false;
        let (compound, next) = parse_compound(toks, pos)?;
        parts.push(CompoundPart { combinator: comb, compound });
        pos = next;
    }
    if pending_comb.is_some() || parts.is_empty() {
        return None;
    }
    Some(Complex { parts })
}

/// Parse one compound selector starting at `pos`. Returns the compound and the
/// index of the first token after it.
fn parse_compound(toks: &[Tok], mut pos: usize) -> Option<(Compound, usize)> {
    let mut c = Compound::default();
    let mut any = false;
    while pos < toks.len() {
        match &toks[pos] {
            Tok::Ident(name) => {
                if c.tag.is_some() || c.universal {
                    break;
                }
                c.tag = Some(name.to_ascii_lowercase());
                any = true;
                pos += 1;
            }
            Tok::Delim('*') => {
                if c.tag.is_some() || c.universal {
                    break;
                }
                c.universal = true;
                any = true;
                pos += 1;
            }
            Tok::Hash(id) => {
                c.ids.push(id.clone());
                any = true;
                pos += 1;
            }
            Tok::Delim('.') => {
                match toks.get(pos + 1) {
                    Some(Tok::Ident(cls)) => {
                        c.classes.push(cls.clone());
                        any = true;
                        pos += 2;
                    }
                    _ => return None,
                }
            }
            Tok::LBracket => {
                let (a, next) = parse_attr(toks, pos + 1)?;
                c.attrs.push(a);
                any = true;
                pos = next;
            }
            Tok::Colon => {
                let (p, next) = parse_pseudo(toks, pos + 1, &mut c.never)?;
                c.pseudos.push(p);
                any = true;
                pos = next;
            }
            _ => break,
        }
    }
    if !any {
        return None;
    }
    Some((c, pos))
}

fn parse_attr(toks: &[Tok], mut pos: usize) -> Option<(AttrSelector, usize)> {
    let skip_ws = |p: &mut usize| {
        while matches!(toks.get(*p), Some(Tok::Ws)) {
            *p += 1;
        }
    };
    skip_ws(&mut pos);
    let name = match toks.get(pos) {
        Some(Tok::Ident(s)) => s.to_ascii_lowercase(),
        _ => return None,
    };
    pos += 1;
    skip_ws(&mut pos);
    let op = match toks.get(pos) {
        Some(Tok::RBracket) => {
            return Some((
                AttrSelector {
                    name,
                    op: AttrOp::Exists,
                    value: String::new(),
                    case_insensitive: false,
                },
                pos + 1,
            ))
        }
        Some(Tok::Delim('=')) => AttrOp::Equals,
        Some(Tok::IncludeMatch) => AttrOp::Includes,
        Some(Tok::DashMatch) => AttrOp::DashMatch,
        Some(Tok::PrefixMatch) => AttrOp::Prefix,
        Some(Tok::SuffixMatch) => AttrOp::Suffix,
        Some(Tok::SubstringMatch) => AttrOp::Substring,
        _ => return None,
    };
    pos += 1;
    skip_ws(&mut pos);
    let value = match toks.get(pos) {
        Some(Tok::Ident(s)) | Some(Tok::Str(s)) => s.clone(),
        Some(t @ Tok::Number(_)) | Some(t @ Tok::Dimension(_, _)) | Some(t @ Tok::Percentage(_)) => {
            value_to_string(std::slice::from_ref(t))
        }
        _ => return None,
    };
    pos += 1;
    skip_ws(&mut pos);
    let mut case_insensitive = false;
    if let Some(Tok::Ident(flag)) = toks.get(pos) {
        if flag.eq_ignore_ascii_case("i") {
            case_insensitive = true;
            pos += 1;
            skip_ws(&mut pos);
        } else if flag.eq_ignore_ascii_case("s") {
            pos += 1;
            skip_ws(&mut pos);
        }
    }
    match toks.get(pos) {
        Some(Tok::RBracket) => Some((
            AttrSelector {
                name,
                op,
                value,
                case_insensitive,
            },
            pos + 1,
        )),
        _ => None,
    }
}

/// Parse a pseudo-class or pseudo-element. `pos` points just after the first
/// colon. A second colon marks a pseudo-element (never matches).
fn parse_pseudo(toks: &[Tok], mut pos: usize, never: &mut bool) -> Option<(Pseudo, usize)> {
    let mut pseudo_element = false;
    if matches!(toks.get(pos), Some(Tok::Colon)) {
        pseudo_element = true;
        pos += 1;
    }
    let name = match toks.get(pos) {
        Some(Tok::Ident(s)) => s.to_ascii_lowercase(),
        Some(Tok::Function(f)) => f.clone(),
        _ => return None,
    };
    let is_function = matches!(toks.get(pos), Some(Tok::Function(_)));
    pos += 1;

    // Collect the argument tokens of a function.
    let mut args: Vec<Tok> = Vec::new();
    if is_function {
        let mut depth = 1i32;
        while pos < toks.len() {
            match &toks[pos] {
                Tok::Function(_) | Tok::LParen => {
                    depth += 1;
                    args.push(toks[pos].clone());
                }
                Tok::RParen => {
                    depth -= 1;
                    if depth == 0 {
                        pos += 1;
                        break;
                    }
                    args.push(Tok::RParen);
                }
                other => args.push(other.clone()),
            }
            pos += 1;
        }
    }

    if pseudo_element {
        *never = true;
        return Some((Pseudo::Never, pos));
    }
    if matches!(
        name.as_str(),
        "before" | "after" | "first-line" | "first-letter" | "selection" | "placeholder" | "marker"
    ) {
        *never = true;
        return Some((Pseudo::Never, pos));
    }
    let pseudo = match name.as_str() {
        "first-child" if !is_function => Pseudo::FirstChild,
        "last-child" if !is_function => Pseudo::LastChild,
        "only-child" if !is_function => Pseudo::OnlyChild,
        "first-of-type" if !is_function => Pseudo::FirstOfType,
        "last-of-type" if !is_function => Pseudo::LastOfType,
        "only-of-type" if !is_function => Pseudo::OnlyOfType,
        "empty" if !is_function => Pseudo::Empty,
        "root" if !is_function => Pseudo::Root,
        "link" | "any-link" if !is_function => Pseudo::Link,
        "checked" if !is_function => Pseudo::Checked,
        "disabled" if !is_function => Pseudo::Disabled,
        "enabled" if !is_function => Pseudo::Enabled,
        "nth-child" if is_function => {
            let (a, b) = parse_anb(&value_to_string(&args))?;
            Pseudo::NthChild(a, b)
        }
        "nth-last-child" if is_function => {
            let (a, b) = parse_anb(&value_to_string(&args))?;
            Pseudo::NthLastChild(a, b)
        }
        "nth-of-type" if is_function => {
            let (a, b) = parse_anb(&value_to_string(&args))?;
            Pseudo::NthOfType(a, b)
        }
        "nth-last-of-type" if is_function => {
            let (a, b) = parse_anb(&value_to_string(&args))?;
            Pseudo::NthLastOfType(a, b)
        }
        "not" if is_function => Pseudo::Not(parse_selector_list(&args)),
        "is" | "matches" | "any" if is_function => Pseudo::Is(parse_selector_list(&args)),
        "where" if is_function => Pseudo::Where(parse_selector_list(&args)),
        "lang" if is_function => Pseudo::Lang(value_to_string(&args).trim_matches('"').to_ascii_lowercase()),
        _ => Pseudo::Never,
    };
    Some((pseudo, pos))
}

/// Parse `An+B` (`odd`, `even`, `3`, `2n`, `2n+1`, `-n+3`, `n`).
pub fn parse_anb(text: &str) -> Option<(i32, i32)> {
    let s: String = text.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
    if s == "odd" {
        return Some((2, 1));
    }
    if s == "even" {
        return Some((2, 0));
    }
    match s.find('n') {
        None => s.parse::<i32>().ok().map(|b| (0, b)),
        Some(idx) => {
            let a_part = &s[..idx];
            let a = match a_part {
                "" | "+" => 1,
                "-" => -1,
                other => other.parse::<i32>().ok()?,
            };
            let b_part = &s[idx + 1..];
            let b = if b_part.is_empty() {
                0
            } else {
                b_part.parse::<i32>().ok()?
            };
            Some((a, b))
        }
    }
}

// ---------------------------------------------------------------------------
// Specificity
// ---------------------------------------------------------------------------

pub fn specificity(sel: &Complex) -> Specificity {
    let mut s = Specificity(0, 0, 0);
    for part in &sel.parts {
        let c = &part.compound;
        s.0 += c.ids.len() as u32;
        s.1 += (c.classes.len() + c.attrs.len()) as u32;
        if c.tag.is_some() {
            s.2 += 1;
        }
        if c.never {
            s.2 += 1;
        }
        for p in &c.pseudos {
            s = s.add(p.specificity());
        }
    }
    s
}

// ---------------------------------------------------------------------------
// Matching
// ---------------------------------------------------------------------------

/// Does `node` match the complex selector?
pub fn matches(sel: &Complex, node: &Handle) -> bool {
    if !is_element(node) || sel.parts.is_empty() {
        return false;
    }
    match_from(sel, sel.parts.len() - 1, node)
}

fn match_from(sel: &Complex, idx: usize, node: &Handle) -> bool {
    let part = &sel.parts[idx];
    if !matches_compound(&part.compound, node) {
        return false;
    }
    if idx == 0 {
        return true;
    }
    match part.combinator {
        Combinator::Child => match parent_element(node) {
            Some(p) => match_from(sel, idx - 1, &p),
            None => false,
        },
        Combinator::Descendant => {
            let mut cur = parent_element(node);
            while let Some(p) = cur {
                if match_from(sel, idx - 1, &p) {
                    return true;
                }
                cur = parent_element(&p);
            }
            false
        }
        Combinator::NextSibling => {
            let (siblings, pos) = sibling_position(node);
            pos > 0 && match_from(sel, idx - 1, &siblings[pos - 1])
        }
        Combinator::LaterSibling => {
            let (siblings, pos) = sibling_position(node);
            siblings[..pos].iter().rev().any(|s| match_from(sel, idx - 1, s))
        }
    }
}

fn matches_compound(c: &Compound, node: &Handle) -> bool {
    if c.never {
        return false;
    }
    let tag = match tag_of(node) {
        Some(t) => t.to_ascii_lowercase(),
        None => return false,
    };
    if let Some(want) = &c.tag {
        if *want != tag {
            return false;
        }
    }
    if !c.ids.is_empty() {
        let id = attr(node, "id").unwrap_or_default();
        if c.ids.iter().any(|want| *want != id) {
            return false;
        }
    }
    if !c.classes.is_empty() {
        let class = attr(node, "class").unwrap_or_default();
        let list: Vec<&str> = class.split_whitespace().collect();
        if c.classes.iter().any(|want| !list.contains(&want.as_str())) {
            return false;
        }
    }
    for a in &c.attrs {
        if !matches_attr(a, node) {
            return false;
        }
    }
    for p in &c.pseudos {
        if !matches_pseudo(p, node) {
            return false;
        }
    }
    true
}

fn matches_attr(a: &AttrSelector, node: &Handle) -> bool {
    let actual = match attr(node, &a.name) {
        Some(v) => v,
        None => return false,
    };
    if a.op == AttrOp::Exists {
        return true;
    }
    let (actual_c, want_c) = if a.case_insensitive {
        (actual.to_ascii_lowercase(), a.value.to_ascii_lowercase())
    } else {
        (actual, a.value.clone())
    };
    match a.op {
        AttrOp::Exists => true,
        AttrOp::Equals => actual_c == want_c,
        AttrOp::Includes => !want_c.is_empty() && actual_c.split_whitespace().any(|w| w == want_c),
        AttrOp::DashMatch => actual_c == want_c || actual_c.starts_with(&format!("{want_c}-")),
        AttrOp::Prefix => !want_c.is_empty() && actual_c.starts_with(&want_c),
        AttrOp::Suffix => !want_c.is_empty() && actual_c.ends_with(&want_c),
        AttrOp::Substring => !want_c.is_empty() && actual_c.contains(&want_c),
    }
}

fn nth_matches(a: i32, b: i32, index: usize) -> bool {
    let idx = index as i32;
    if a == 0 {
        idx == b
    } else {
        let diff = idx - b;
        diff % a == 0 && diff / a >= 0
    }
}

fn matches_pseudo(p: &Pseudo, node: &Handle) -> bool {
    let (siblings, pos) = match p {
        Pseudo::FirstChild
        | Pseudo::LastChild
        | Pseudo::OnlyChild
        | Pseudo::NthChild(_, _)
        | Pseudo::NthLastChild(_, _)
        | Pseudo::FirstOfType
        | Pseudo::LastOfType
        | Pseudo::OnlyOfType
        | Pseudo::NthOfType(_, _)
        | Pseudo::NthLastOfType(_, _) => sibling_position(node),
        _ => (Vec::new(), 0),
    };
    let tag = tag_of(node).unwrap_or_default();
    let of_type = |siblings: &[Handle]| -> Vec<Handle> {
        siblings
            .iter()
            .filter(|s| tag_of(s).map(|t| t == tag).unwrap_or(false))
            .cloned()
            .collect()
    };
    match p {
        Pseudo::FirstChild => pos == 0,
        Pseudo::LastChild => pos + 1 == siblings.len(),
        Pseudo::OnlyChild => siblings.len() == 1,
        Pseudo::NthChild(a, b) => nth_matches(*a, *b, pos + 1),
        Pseudo::NthLastChild(a, b) => nth_matches(*a, *b, siblings.len() - pos),
        Pseudo::FirstOfType | Pseudo::LastOfType | Pseudo::OnlyOfType | Pseudo::NthOfType(_, _) | Pseudo::NthLastOfType(_, _) => {
            let typed = of_type(&siblings);
            let tpos = typed.iter().position(|s| std::rc::Rc::ptr_eq(s, node)).unwrap_or(0);
            match p {
                Pseudo::FirstOfType => tpos == 0,
                Pseudo::LastOfType => tpos + 1 == typed.len(),
                Pseudo::OnlyOfType => typed.len() == 1,
                Pseudo::NthOfType(a, b) => nth_matches(*a, *b, tpos + 1),
                Pseudo::NthLastOfType(a, b) => nth_matches(*a, *b, typed.len() - tpos),
                _ => false,
            }
        }
        Pseudo::Empty => node.children.borrow().iter().all(|c| match &c.data {
            NodeData::Element { .. } => false,
            NodeData::Text { contents } => contents.borrow().is_empty(),
            NodeData::Comment { .. } | NodeData::ProcessingInstruction { .. } | NodeData::Doctype { .. } => true,
            NodeData::Document => false,
        }),
        Pseudo::Root => is_document_root(node),
        Pseudo::Not(list) => !list.iter().any(|s| matches(s, node)),
        Pseudo::Is(list) | Pseudo::Where(list) => list.iter().any(|s| matches(s, node)),
        Pseudo::Link => matches!(tag.as_str(), "a" | "area") && attr(node, "href").is_some(),
        Pseudo::Checked => match tag.as_str() {
            "input" => {
                let kind = attr(node, "type").unwrap_or_default().to_ascii_lowercase();
                (kind == "checkbox" || kind == "radio") && attr(node, "checked").is_some()
            }
            "option" => attr(node, "selected").is_some(),
            _ => false,
        },
        Pseudo::Disabled => {
            matches!(tag.as_str(), "button" | "input" | "select" | "textarea" | "option" | "fieldset") && attr(node, "disabled").is_some()
        }
        Pseudo::Enabled => {
            matches!(tag.as_str(), "button" | "input" | "select" | "textarea" | "option" | "fieldset") && attr(node, "disabled").is_none()
        }
        Pseudo::Lang(want) => {
            let mut cur = Some(node.clone());
            while let Some(el) = cur {
                if let Some(lang) = attr(&el, "lang") {
                    let lang = lang.to_ascii_lowercase();
                    return lang == *want || lang.starts_with(&format!("{want}-"));
                }
                cur = parent_element(&el);
            }
            false
        }
        Pseudo::Never => false,
    }
}
