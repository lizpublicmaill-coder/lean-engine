//! CSS syntax: tokenizer, stylesheet / declaration-list parser and media queries.
//!
//! The tokenizer follows the shape of CSS Syntax Level 3 (idents with escapes,
//! strings, numbers with units, hash, function tokens, the attribute match
//! operators). The parser handles qualified rules, selector lists, declaration
//! blocks with `!important`, `@media` (nested too) and skips unknown at-rules.

use crate::selector::{parse_selector_list, Complex};

// ---------------------------------------------------------------------------
// Tokens
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    Ident(String),
    Function(String),
    AtKeyword(String),
    Hash(String),
    Str(String),
    Number(f32),
    Dimension(f32, String),
    Percentage(f32),
    Ws,
    Colon,
    Semicolon,
    Comma,
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    IncludeMatch,
    DashMatch,
    PrefixMatch,
    SuffixMatch,
    SubstringMatch,
    Delim(char),
}

fn is_ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_' || c == '-' || !c.is_ascii()
}

fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-' || !c.is_ascii()
}

struct Lexer {
    chars: Vec<char>,
    pos: usize,
}

impl Lexer {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn peek_at(&self, off: usize) -> Option<char> {
        self.chars.get(self.pos + off).copied()
    }

    /// Consume an escape sequence (the backslash is already consumed).
    fn escape(&mut self) -> char {
        match self.peek() {
            None => '\u{fffd}',
            Some(c) if c.is_ascii_hexdigit() => {
                let mut hex = String::new();
                while hex.len() < 6 {
                    match self.peek() {
                        Some(h) if h.is_ascii_hexdigit() => {
                            hex.push(h);
                            self.pos += 1;
                        }
                        _ => break,
                    }
                }
                if matches!(self.peek(), Some(w) if w.is_whitespace()) {
                    self.pos += 1;
                }
                let cp = u32::from_str_radix(&hex, 16).unwrap_or(0xfffd);
                char::from_u32(cp).unwrap_or('\u{fffd}')
            }
            Some(c) => {
                self.pos += 1;
                c
            }
        }
    }

    fn ident(&mut self) -> String {
        let mut out = String::new();
        while let Some(c) = self.peek() {
            if c == '\\' {
                self.pos += 1;
                out.push(self.escape());
            } else if is_ident_char(c) {
                out.push(c);
                self.pos += 1;
            } else {
                break;
            }
        }
        out
    }

    fn number(&mut self) -> f32 {
        let start = self.pos;
        if matches!(self.peek(), Some('+') | Some('-')) {
            self.pos += 1;
        }
        while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
            self.pos += 1;
        }
        if self.peek() == Some('.') && matches!(self.peek_at(1), Some(c) if c.is_ascii_digit()) {
            self.pos += 1;
            while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some('e') | Some('E')) {
            let mut look = 1;
            if matches!(self.peek_at(look), Some('+') | Some('-')) {
                look += 1;
            }
            if matches!(self.peek_at(look), Some(c) if c.is_ascii_digit()) {
                self.pos += look;
                while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                    self.pos += 1;
                }
            }
        }
        let text: String = self.chars[start..self.pos].iter().collect();
        text.parse::<f32>().unwrap_or(0.0)
    }

    fn starts_ident(&self) -> bool {
        match self.peek() {
            Some('\\') => true,
            Some('-') => match self.peek_at(1) {
                Some(c) if c == '-' || is_ident_start(c) => true,
                Some('\\') => true,
                _ => false,
            },
            Some(c) => is_ident_start(c),
            None => false,
        }
    }

    fn starts_number(&self) -> bool {
        match self.peek() {
            Some(c) if c.is_ascii_digit() => true,
            Some('.') => matches!(self.peek_at(1), Some(c) if c.is_ascii_digit()),
            Some('+') | Some('-') => match self.peek_at(1) {
                Some(c) if c.is_ascii_digit() => true,
                Some('.') => matches!(self.peek_at(2), Some(c) if c.is_ascii_digit()),
                _ => false,
            },
            _ => false,
        }
    }

    fn string(&mut self, quote: char) -> String {
        let mut out = String::new();
        loop {
            match self.peek() {
                None => break,
                Some(c) if c == quote => {
                    self.pos += 1;
                    break;
                }
                Some('\n') => break, // bad string: terminate at newline
                Some('\\') => {
                    self.pos += 1;
                    if self.peek() == Some('\n') {
                        self.pos += 1;
                    } else if self.peek().is_some() {
                        out.push(self.escape());
                    }
                }
                Some(c) => {
                    out.push(c);
                    self.pos += 1;
                }
            }
        }
        out
    }
}

pub fn tokenize(src: &str) -> Vec<Tok> {
    let mut lx = Lexer {
        chars: src.chars().collect(),
        pos: 0,
    };
    let mut out = Vec::new();
    while let Some(c) = lx.peek() {
        // Comments.
        if c == '/' && lx.peek_at(1) == Some('*') {
            lx.pos += 2;
            while lx.pos < lx.chars.len() {
                if lx.chars[lx.pos] == '*' && lx.peek_at(1) == Some('/') {
                    lx.pos += 2;
                    break;
                }
                lx.pos += 1;
            }
            continue;
        }
        // HTML comment wrappers are ignored in embedded stylesheets.
        if c == '<' && lx.chars[lx.pos..].starts_with(&['<', '!', '-', '-']) {
            lx.pos += 4;
            continue;
        }
        if c == '-' && lx.chars[lx.pos..].starts_with(&['-', '-', '>']) {
            lx.pos += 3;
            continue;
        }
        if c.is_whitespace() {
            while matches!(lx.peek(), Some(w) if w.is_whitespace()) {
                lx.pos += 1;
            }
            if !matches!(out.last(), Some(Tok::Ws)) {
                out.push(Tok::Ws);
            }
            continue;
        }
        match c {
            '"' | '\'' => {
                lx.pos += 1;
                let s = lx.string(c);
                out.push(Tok::Str(s));
            }
            '#' => {
                lx.pos += 1;
                if matches!(lx.peek(), Some(n) if is_ident_char(n) || n == '\\') {
                    let name = lx.ident();
                    out.push(Tok::Hash(name));
                } else {
                    out.push(Tok::Delim('#'));
                }
            }
            '@' => {
                lx.pos += 1;
                if lx.starts_ident() {
                    let name = lx.ident().to_ascii_lowercase();
                    out.push(Tok::AtKeyword(name));
                } else {
                    out.push(Tok::Delim('@'));
                }
            }
            '~' | '|' | '^' | '$' | '*' if lx.peek_at(1) == Some('=') => {
                lx.pos += 2;
                out.push(match c {
                    '~' => Tok::IncludeMatch,
                    '|' => Tok::DashMatch,
                    '^' => Tok::PrefixMatch,
                    '$' => Tok::SuffixMatch,
                    _ => Tok::SubstringMatch,
                });
            }
            ':' => {
                lx.pos += 1;
                out.push(Tok::Colon);
            }
            ';' => {
                lx.pos += 1;
                out.push(Tok::Semicolon);
            }
            ',' => {
                lx.pos += 1;
                out.push(Tok::Comma);
            }
            '(' => {
                lx.pos += 1;
                out.push(Tok::LParen);
            }
            ')' => {
                lx.pos += 1;
                out.push(Tok::RParen);
            }
            '[' => {
                lx.pos += 1;
                out.push(Tok::LBracket);
            }
            ']' => {
                lx.pos += 1;
                out.push(Tok::RBracket);
            }
            '{' => {
                lx.pos += 1;
                out.push(Tok::LBrace);
            }
            '}' => {
                lx.pos += 1;
                out.push(Tok::RBrace);
            }
            _ => {
                if lx.starts_number() {
                    let n = lx.number();
                    if lx.peek() == Some('%') {
                        lx.pos += 1;
                        out.push(Tok::Percentage(n));
                    } else if lx.starts_ident() {
                        let unit = lx.ident().to_ascii_lowercase();
                        out.push(Tok::Dimension(n, unit));
                    } else {
                        out.push(Tok::Number(n));
                    }
                } else if lx.starts_ident() {
                    let name = lx.ident();
                    if lx.peek() == Some('(') {
                        lx.pos += 1;
                        out.push(Tok::Function(name.to_ascii_lowercase()));
                    } else {
                        out.push(Tok::Ident(name));
                    }
                } else {
                    lx.pos += 1;
                    out.push(Tok::Delim(c));
                }
            }
        }
    }
    out
}

/// Serialise value tokens back into a CSS value string.
pub fn value_to_string(toks: &[Tok]) -> String {
    let mut out = String::new();
    for t in toks {
        match t {
            Tok::Ident(s) => out.push_str(s),
            Tok::Function(s) => {
                out.push_str(s);
                out.push('(');
            }
            Tok::AtKeyword(s) => {
                out.push('@');
                out.push_str(s);
            }
            Tok::Hash(s) => {
                out.push('#');
                out.push_str(s);
            }
            Tok::Str(s) => {
                out.push('"');
                out.push_str(&s.replace('\\', "\\\\").replace('"', "\\\""));
                out.push('"');
            }
            Tok::Number(n) => out.push_str(&fmt_num(*n)),
            Tok::Dimension(n, u) => {
                out.push_str(&fmt_num(*n));
                out.push_str(u);
            }
            Tok::Percentage(n) => {
                out.push_str(&fmt_num(*n));
                out.push('%');
            }
            Tok::Ws => out.push(' '),
            Tok::Colon => out.push(':'),
            Tok::Semicolon => out.push(';'),
            Tok::Comma => out.push(','),
            Tok::LParen => out.push('('),
            Tok::RParen => out.push(')'),
            Tok::LBracket => out.push('['),
            Tok::RBracket => out.push(']'),
            Tok::LBrace => out.push('{'),
            Tok::RBrace => out.push('}'),
            Tok::IncludeMatch => out.push_str("~="),
            Tok::DashMatch => out.push_str("|="),
            Tok::PrefixMatch => out.push_str("^="),
            Tok::SuffixMatch => out.push_str("$="),
            Tok::SubstringMatch => out.push_str("*="),
            Tok::Delim(c) => out.push(*c),
        }
    }
    out.trim().to_string()
}

pub fn fmt_num(n: f32) -> String {
    if (n - n.round()).abs() < 1e-4 {
        format!("{}", n.round() as i64)
    } else {
        let s = format!("{:.4}", n);
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

// ---------------------------------------------------------------------------
// Stylesheet model
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
pub struct Stylesheet {
    pub rules: Vec<Rule>,
}

#[derive(Clone, Debug)]
pub struct Rule {
    pub selectors: Vec<Complex>,
    pub declarations: Vec<Declaration>,
    pub media: Option<MediaQuery>,
}

impl Rule {
    pub fn media_matches(&self, viewport_w: f32, viewport_h: f32) -> bool {
        match &self.media {
            Some(mq) => mq.matches(viewport_w, viewport_h),
            None => true,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Declaration {
    pub name: String,
    pub value: String,
    pub important: bool,
}

// ---------------------------------------------------------------------------
// Media queries
// ---------------------------------------------------------------------------

/// A media query list is a disjunction of `MediaCond`; nested `@media` blocks
/// are a conjunction of such lists (`groups`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaQuery {
    pub groups: Vec<Vec<MediaCond>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MediaCond {
    pub negated: bool,
    pub media_type: Option<String>,
    pub features: Vec<MediaFeature>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MediaFeature {
    pub name: String,
    pub value: Option<String>,
}

impl MediaQuery {
    pub fn matches(&self, w: f32, h: f32) -> bool {
        self.groups
            .iter()
            .all(|alts| alts.is_empty() || alts.iter().any(|c| c.matches(w, h)))
    }

    /// Conjunction of two queries (for nested `@media`).
    pub fn and(&self, other: &MediaQuery) -> MediaQuery {
        let mut groups = Vec::new();
        for a in &self.groups {
            for b in &other.groups {
                let mut g = a.clone();
                g.extend(b.iter().cloned());
                groups.push(g);
            }
        }
        MediaQuery { groups }
    }
}

impl MediaCond {
    fn matches(&self, w: f32, h: f32) -> bool {
        let type_ok = match &self.media_type {
            None => true,
            Some(t) => t == "all" || t == "screen",
        };
        let result = type_ok && self.features.iter().all(|f| f.matches(w, h));
        if self.negated {
            !result
        } else {
            result
        }
    }
}

fn px_value(v: &str) -> Option<f32> {
    let v = v.trim().to_ascii_lowercase();
    if let Some(n) = v.strip_suffix("px") {
        n.trim().parse::<f32>().ok()
    } else if let Some(n) = v.strip_suffix("em").or_else(|| v.strip_suffix("rem")) {
        n.trim().parse::<f32>().ok().map(|n| n * 16.0)
    } else if let Some(n) = v.strip_suffix("pt") {
        n.trim().parse::<f32>().ok().map(|n| n * 96.0 / 72.0)
    } else {
        None
    }
}

impl MediaFeature {
    pub fn matches(&self, w: f32, h: f32) -> bool {
        let val = self.value.as_deref().unwrap_or("").trim().to_ascii_lowercase();
        let v = || self.value.as_deref().and_then(px_value);
        match self.name.as_str() {
            "width" => v() == Some(w),
            "min-width" => v().map(|n| w >= n - 0.01).unwrap_or(false),
            "max-width" => v().map(|n| w <= n + 0.01).unwrap_or(false),
            "height" => v() == Some(h),
            "min-height" => v().map(|n| h >= n - 0.01).unwrap_or(false),
            "max-height" => v().map(|n| h <= n + 0.01).unwrap_or(false),
            "orientation" => match val.as_str() {
                "portrait" => h >= w,
                "landscape" => w > h,
                _ => false,
            },
            "prefers-color-scheme" => val == "light",
            "prefers-reduced-motion" => val == "no-preference",
            "min-resolution" | "max-resolution" | "-webkit-min-device-pixel-ratio"
            | "-webkit-max-device-pixel-ratio" => {
                let ratio = if let Some(n) = val.strip_suffix("dpi") {
                    n.trim().parse::<f32>().ok().map(|n| n / 96.0)
                } else if let Some(n) = val.strip_suffix("dppx").or_else(|| val.strip_suffix('x')) {
                    n.trim().parse::<f32>().ok()
                } else {
                    val.parse::<f32>().ok()
                };
                match (self.name.starts_with("min") || self.name.contains("min"), ratio) {
                    (true, Some(r)) => 1.0 >= r - 0.001,
                    (false, Some(r)) => 1.0 <= r + 0.001,
                    _ => false,
                }
            }
            _ => false,
        }
    }
}

// ---------------------------------------------------------------------------
// Parser
// ---------------------------------------------------------------------------

struct Parser<'a> {
    toks: &'a [Tok],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&'a Tok> {
        self.toks.get(self.pos)
    }

    fn next(&mut self) -> Option<&'a Tok> {
        let t = self.toks.get(self.pos);
        if t.is_some() {
            self.pos += 1;
        }
        t
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(Tok::Ws)) {
            self.pos += 1;
        }
    }

    /// Skip the block that follows an already consumed `{` (handles nesting).
    fn skip_block(&mut self) {
        let mut depth = 1usize;
        while let Some(t) = self.next() {
            match t {
                Tok::LBrace => depth += 1,
                Tok::RBrace => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
        }
    }

    fn parse_rules(&mut self, media: Option<&MediaQuery>, out: &mut Vec<Rule>) {
        loop {
            self.skip_ws();
            while matches!(self.peek(), Some(Tok::Semicolon)) {
                self.pos += 1;
                self.skip_ws();
            }
            let tok = match self.peek() {
                None => break,
                Some(Tok::RBrace) => {
                    self.pos += 1;
                    break;
                }
                Some(t) => t.clone(),
            };
            if let Tok::AtKeyword(name) = tok {
                self.pos += 1;
                match name.as_str() {
                    "media" => {
                        let mut prelude = Vec::new();
                        while let Some(t) = self.peek() {
                            if matches!(t, Tok::LBrace) {
                                self.pos += 1;
                                break;
                            }
                            if matches!(t, Tok::RBrace) {
                                break;
                            }
                            prelude.push(t.clone());
                            self.pos += 1;
                        }
                        if matches!(self.toks.get(self.pos.wrapping_sub(1)), Some(Tok::LBrace)) {
                            let mq = parse_media_query(&prelude);
                            let combined = match media {
                                Some(parent) => parent.and(&mq),
                                None => mq,
                            };
                            self.parse_rules(Some(&combined), out);
                        }
                    }
                    _ => {
                        // Unknown at-rule: skip prelude, then block or up to `;`.
                        loop {
                            match self.peek() {
                                None | Some(Tok::RBrace) => break,
                                Some(Tok::LBrace) => {
                                    self.pos += 1;
                                    self.skip_block();
                                    break;
                                }
                                Some(Tok::Semicolon) => {
                                    self.pos += 1;
                                    break;
                                }
                                _ => self.pos += 1,
                            }
                        }
                    }
                }
                continue;
            }

            // Qualified rule: prelude up to `{`.
            let start = self.pos;
            let mut found_brace = false;
            while let Some(t) = self.peek() {
                match t {
                    Tok::LBrace => {
                        found_brace = true;
                        break;
                    }
                    Tok::RBrace | Tok::Semicolon => break,
                    _ => self.pos += 1,
                }
            }
            let prelude = &self.toks[start..self.pos];
            if !found_brace {
                if matches!(self.peek(), Some(Tok::RBrace)) {
                    self.pos += 1;
                } else if matches!(self.peek(), Some(Tok::Semicolon)) {
                    self.pos += 1;
                }
                continue;
            }
            self.pos += 1; // consume `{`
            let declarations = self.parse_declarations();
            let selectors = parse_selector_list(prelude);
            if !selectors.is_empty() && !declarations.is_empty() {
                out.push(Rule {
                    selectors,
                    declarations,
                    media: media.cloned(),
                });
            }
        }
    }

    /// Parse declarations until the closing `}` (consumed) or end of input.
    fn parse_declarations(&mut self) -> Vec<Declaration> {
        let mut out = Vec::new();
        loop {
            self.skip_ws();
            match self.peek() {
                None => break,
                Some(Tok::RBrace) => {
                    self.pos += 1;
                    break;
                }
                Some(Tok::Semicolon) => {
                    self.pos += 1;
                    continue;
                }
                Some(Tok::AtKeyword(_)) => {
                    // Nested at-rule inside a declaration block: skip it.
                    while let Some(t) = self.next() {
                        match t {
                            Tok::Semicolon => break,
                            Tok::LBrace => {
                                self.skip_block();
                                break;
                            }
                            Tok::RBrace => {
                                self.pos -= 1;
                                break;
                            }
                            _ => {}
                        }
                    }
                    continue;
                }
                _ => {}
            }
            // Property name up to `:`.
            let mut name_toks = Vec::new();
            let mut has_colon = false;
            while let Some(t) = self.peek() {
                match t {
                    Tok::Colon => {
                        has_colon = true;
                        self.pos += 1;
                        break;
                    }
                    Tok::Semicolon | Tok::RBrace => break,
                    Tok::LBrace => {
                        // Malformed; skip the block.
                        self.pos += 1;
                        self.skip_block();
                        break;
                    }
                    other => {
                        name_toks.push(other.clone());
                        self.pos += 1;
                    }
                }
            }
            if !has_colon {
                if matches!(self.peek(), Some(Tok::Semicolon)) {
                    self.pos += 1;
                }
                continue;
            }
            let name = name_toks
                .iter()
                .filter_map(|t| match t {
                    Tok::Ident(s) => Some(s.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("");
            if name_toks.iter().any(|t| !matches!(t, Tok::Ident(_) | Tok::Ws)) || name.is_empty() {
                // Not a property name: skip to the next `;` or `}`.
                self.skip_declaration();
                continue;
            }

            // Value tokens up to `;` or `}` at nesting depth zero.
            let mut value_toks: Vec<Tok> = Vec::new();
            let mut depth = 0i32;
            let mut terminated_by_rbrace = false;
            while let Some(t) = self.peek() {
                match t {
                    Tok::LParen | Tok::LBracket | Tok::LBrace => {
                        depth += 1;
                        value_toks.push(t.clone());
                        self.pos += 1;
                    }
                    Tok::RParen | Tok::RBracket => {
                        depth -= 1;
                        value_toks.push(t.clone());
                        self.pos += 1;
                    }
                    Tok::RBrace => {
                        if depth > 0 {
                            depth -= 1;
                            value_toks.push(t.clone());
                            self.pos += 1;
                        } else {
                            terminated_by_rbrace = true;
                            break;
                        }
                    }
                    Tok::Semicolon if depth <= 0 => {
                        self.pos += 1;
                        break;
                    }
                    other => {
                        value_toks.push(other.clone());
                        self.pos += 1;
                    }
                }
            }
            let _ = terminated_by_rbrace;

            // Trailing `!important`.
            let mut important = false;
            let mut end = value_toks.len();
            while end > 0 && matches!(value_toks[end - 1], Tok::Ws) {
                end -= 1;
            }
            if end >= 2 {
                if let Tok::Ident(flag) = &value_toks[end - 1] {
                    if flag.eq_ignore_ascii_case("important") {
                        // Whitespace is allowed between the flag and `!`.
                        let mut bang = end - 1;
                        while bang > 0 && matches!(value_toks[bang - 1], Tok::Ws) {
                            bang -= 1;
                        }
                        if bang > 0 && matches!(value_toks[bang - 1], Tok::Delim('!')) {
                            important = true;
                            end = bang - 1;
                        }
                    }
                }
            }
            let value = value_to_string(&value_toks[..end]);
            if !value.is_empty() {
                out.push(Declaration {
                    name: name.to_ascii_lowercase(),
                    value,
                    important,
                });
            }
        }
        out
    }

    fn skip_declaration(&mut self) {
        let mut depth = 0i32;
        while let Some(t) = self.peek() {
            match t {
                Tok::LParen | Tok::LBracket | Tok::LBrace => {
                    depth += 1;
                    self.pos += 1;
                }
                Tok::RParen | Tok::RBracket => {
                    depth -= 1;
                    self.pos += 1;
                }
                Tok::RBrace => {
                    if depth <= 0 {
                        break;
                    }
                    depth -= 1;
                    self.pos += 1;
                }
                Tok::Semicolon if depth <= 0 => {
                    self.pos += 1;
                    break;
                }
                _ => self.pos += 1,
            }
        }
    }
}

/// Parse a full stylesheet.
pub fn parse_stylesheet(src: &str) -> Stylesheet {
    let toks = tokenize(src);
    let mut p = Parser { toks: &toks, pos: 0 };
    let mut rules = Vec::new();
    p.parse_rules(None, &mut rules);
    Stylesheet { rules }
}

/// Parse the contents of a `style=""` attribute into declarations.
pub fn parse_declaration_list(src: &str) -> Vec<Declaration> {
    let toks = tokenize(src);
    let mut p = Parser { toks: &toks, pos: 0 };
    p.parse_declarations()
}

/// Parse a comma-separated media query list.
pub fn parse_media_query(toks: &[Tok]) -> MediaQuery {
    let mut alts = Vec::new();
    let mut cur: Vec<Tok> = Vec::new();
    let mut depth = 0i32;
    for t in toks {
        match t {
            Tok::LParen => {
                depth += 1;
                cur.push(t.clone());
            }
            Tok::RParen => {
                depth -= 1;
                cur.push(t.clone());
            }
            Tok::Comma if depth <= 0 => {
                alts.push(std::mem::take(&mut cur));
            }
            _ => cur.push(t.clone()),
        }
    }
    if !cur.is_empty() {
        alts.push(cur);
    }
    // Alternatives separated by commas are OR-ed, so they live in one group;
    // groups exist only to AND nested `@media` blocks together.
    let mut conds = Vec::new();
    for alt in alts {
        if let Some(cond) = parse_media_cond(&alt) {
            conds.push(cond);
        }
    }
    let groups = if conds.is_empty() { Vec::new() } else { vec![conds] };
    MediaQuery { groups }
}

fn parse_media_cond(toks: &[Tok]) -> Option<MediaCond> {
    let toks: Vec<&Tok> = toks.iter().filter(|t| !matches!(t, Tok::Ws)).collect();
    if toks.is_empty() {
        return Some(MediaCond {
            negated: false,
            media_type: Some("all".to_string()),
            features: Vec::new(),
        });
    }
    let mut cond = MediaCond {
        negated: false,
        media_type: None,
        features: Vec::new(),
    };
    let mut i = 0;
    let mut expect_type = true;
    while i < toks.len() {
        match toks[i] {
            Tok::Ident(s) if s.eq_ignore_ascii_case("not") && cond.media_type.is_none() && cond.features.is_empty() => {
                cond.negated = true;
                i += 1;
            }
            Tok::Ident(s) if s.eq_ignore_ascii_case("only") && cond.media_type.is_none() => {
                i += 1;
            }
            Tok::Ident(s) if s.eq_ignore_ascii_case("and") => {
                i += 1;
                expect_type = false;
            }
            Tok::Ident(s) if expect_type && cond.media_type.is_none() => {
                cond.media_type = Some(s.to_ascii_lowercase());
                i += 1;
            }
            Tok::Function(name) if expect_type && cond.media_type.is_none() => {
                // `@media screen and (width)` style function notation, or `not(...)`.
                let mut inner = Vec::new();
                let mut depth = 1;
                i += 1;
                while i < toks.len() {
                    match toks[i] {
                        Tok::LParen => {
                            depth += 1;
                            inner.push(Tok::LParen);
                        }
                        Tok::RParen => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                            inner.push(Tok::RParen);
                        }
                        other => inner.push(other.clone()),
                    }
                    i += 1;
                }
                i += 1;
                if name == "not" {
                    let sub = parse_media_query(&inner);
                    if let Some(first) = sub.groups.first().and_then(|g| g.first()) {
                        let mut c = first.clone();
                        c.negated = !c.negated;
                        cond.features.extend(c.features);
                        if cond.media_type.is_none() {
                            cond.media_type = c.media_type;
                        }
                    }
                    continue;
                }
                // Unknown functional media type.
                return None;
            }
            Tok::LParen => {
                let mut inner = Vec::new();
                let mut depth = 1;
                i += 1;
                while i < toks.len() {
                    match toks[i] {
                        Tok::LParen => {
                            depth += 1;
                            inner.push(Tok::LParen);
                        }
                        Tok::RParen => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                            inner.push(Tok::RParen);
                        }
                        other => inner.push(other.clone()),
                    }
                    i += 1;
                }
                i += 1;
                let text = value_to_string(&inner);
                let mut parts = text.splitn(2, ':');
                let name = parts.next().unwrap_or("").trim().to_ascii_lowercase();
                let value = parts.next().map(|v| v.trim().to_string());
                if name.is_empty() {
                    return None;
                }
                cond.features.push(MediaFeature { name, value });
            }
            _ => return None,
        }
    }
    Some(cond)
}
