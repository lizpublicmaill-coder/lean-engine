//! Integration tests for the M2 CSS engine: tokenizer / parser / media queries,
//! selectors and specificity, colours, the cascade and computed style, and the
//! visible result of author styling in rendered pixels.

use std::path::PathBuf;

use markup5ever_rcdom::Handle;

use lean_engine::colors::parse_color;
use lean_engine::css::{parse_declaration_list, parse_media_query, parse_stylesheet, tokenize, Declaration, Tok};
use lean_engine::dom::{attr, find_first, tag_of, Document};
use lean_engine::paint::Color;
use lean_engine::selector::{matches, parent_element, parse_anb, parse_selector_list, specificity, Complex, Specificity};
use lean_engine::style::{compute_style, parse_length, Display, ListStyle, Style, StyleEngine, TextAlign};
use lean_engine::{render_file, render_source, RenderOptions, Rendered};

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("pages")
        .join(name)
}

fn opts() -> RenderOptions {
    RenderOptions {
        width: 1000,
        height: 760,
        scroll_y: 0.0,
    }
}

/// Parse a selector that must contain exactly one complex selector.
fn sel(src: &str) -> Complex {
    let toks = tokenize(src);
    let mut list = parse_selector_list(&toks);
    assert_eq!(list.len(), 1, "expected exactly one selector in {src:?}, got {}", list.len());
    list.remove(0)
}

fn matches_sel(src: &str, node: &Handle) -> bool {
    matches(&sel(src), node)
}

fn find_by_id(node: &Handle, id: &str) -> Option<Handle> {
    if attr(node, "id").as_deref() == Some(id) {
        return Some(node.clone());
    }
    for child in node.children.borrow().iter() {
        if let Some(found) = find_by_id(child, id) {
            return Some(found);
        }
    }
    None
}

fn must_id(doc: &Document, id: &str) -> Handle {
    find_by_id(&doc.dom.document, id).unwrap_or_else(|| panic!("no element with id={id:?} in the document"))
}

/// Compute the style of the element with the given id, walking down from `<html>`.
/// Ancestors are computed with a nominal containing-block width; the target
/// itself is computed with `cb_width` as its containing-block width.
fn compute_for(engine: &StyleEngine, doc: &Document, id: &str, cb_width: f32) -> Style {
    let target = must_id(doc, id);
    let mut ancestors: Vec<Handle> = Vec::new();
    let mut cursor = parent_element(&target);
    while let Some(parent) = cursor {
        cursor = parent_element(&parent);
        ancestors.push(parent);
    }
    ancestors.reverse();
    let mut parent_style = Style::root();
    for ancestor in &ancestors {
        parent_style = compute_style(engine, ancestor, &parent_style, 1000.0);
    }
    compute_style(engine, &target, &parent_style, cb_width)
}

/// Parse `html`, collect its stylesheets for a 1000x800 viewport and compute the
/// style of the element with the given id.
fn style_for(html: &str, id: &str, cb_width: f32) -> Style {
    let doc = Document::parse_html(html, None);
    let engine = StyleEngine::collect(&doc, 1000.0, 800.0);
    compute_for(&engine, &doc, id, cb_width)
}

fn html_and_body(html: &str) -> (Style, Style) {
    let doc = Document::parse_html(html, None);
    let engine = StyleEngine::collect(&doc, 1000.0, 800.0);
    let html_node = find_first(&doc.dom.document, "html").expect("html element");
    let html_style = compute_style(&engine, &html_node, &Style::root(), 1000.0);
    let body_node = find_first(&html_node, "body").expect("body element");
    let body_style = compute_style(&engine, &body_node, &html_style, 1000.0);
    (html_style, body_style)
}

/// Wrap `body` in a small document whose only stylesheet is a margin reset plus `css`.
fn page(css: &str, body: &str) -> String {
    format!(
        "<!doctype html><html><head><style>html,body{{margin:0}} {css}</style></head><body>{body}</body></html>"
    )
}

fn render_html(html: &str, width: u32, height: u32) -> Rendered {
    render_source(
        html,
        None,
        &RenderOptions {
            width,
            height,
            scroll_y: 0.0,
        },
    )
    .expect("render_source should succeed")
}

fn pixel(r: &Rendered, x: u32, y: u32) -> [u8; 4] {
    assert!(x < r.width && y < r.height, "pixel ({x}, {y}) is outside the {}x{} viewport", r.width, r.height);
    let i = ((y * r.width + x) as usize) * 4;
    [r.rgba[i], r.rgba[i + 1], r.rgba[i + 2], r.rgba[i + 3]]
}

const WHITE: [u8; 4] = [255, 255, 255, 255];
const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

fn count_pixels(r: &Rendered, rgba: [u8; 4]) -> usize {
    r.rgba
        .chunks_exact(4)
        .filter(|px| px[0] == rgba[0] && px[1] == rgba[1] && px[2] == rgba[2] && px[3] == rgba[3])
        .count()
}

fn first_pixel_in_row(r: &Rendered, y: u32, rgba: [u8; 4]) -> Option<u32> {
    (0..r.width).find(|&x| pixel(r, x, y) == rgba)
}

// ===========================================================================
// A. Tokenizer, parser and media queries
// ===========================================================================

#[test]
fn tokenizer_produces_core_token_kinds() {
    let toks = tokenize("a#b 1.5em rgb(1, 2) 'x' 50%");
    assert_eq!(
        toks,
        vec![
            Tok::Ident("a".into()),
            Tok::Hash("b".into()),
            Tok::Ws,
            Tok::Dimension(1.5, "em".into()),
            Tok::Ws,
            Tok::Function("rgb".into()),
            Tok::Number(1.0),
            Tok::Comma,
            Tok::Ws,
            Tok::Number(2.0),
            Tok::RParen,
            Tok::Ws,
            Tok::Str("x".into()),
            Tok::Ws,
            Tok::Percentage(50.0),
        ]
    );

    // comments are dropped and surrounding whitespace collapses to one token
    assert_eq!(
        tokenize("a /* note */ b"),
        vec![Tok::Ident("a".into()), Tok::Ws, Tok::Ident("b".into())]
    );

    // attribute match operators
    let ops = tokenize("[a~=b][c|=d][e^=f][g$=h][i*=j]");
    for op in [Tok::IncludeMatch, Tok::DashMatch, Tok::PrefixMatch, Tok::SuffixMatch, Tok::SubstringMatch] {
        assert!(ops.contains(&op), "missing {op:?} in {ops:?}");
    }

    // at-keywords are lowercased, strings understand escapes
    assert_eq!(tokenize("@media")[0], Tok::AtKeyword("media".into()));
    assert_eq!(tokenize("\"a\\\"b\""), vec![Tok::Str("a\"b".into())]);
    assert_eq!(tokenize("\"line\" 'two'"), vec![Tok::Str("line".into()), Tok::Ws, Tok::Str("two".into())]);
}

#[test]
fn stylesheet_parses_comments_and_selector_lists() {
    let css = r#"
        /* a comment with { braces } and ; semicolons inside */
        h1, h2.title, #main > p { margin: 0; /* inline comment */ color: navy }
        .a, .b { color: red }
        .c { color: blue; }
    "#;
    let sheet = parse_stylesheet(css);
    assert_eq!(sheet.rules.len(), 3);
    assert!(sheet.rules.iter().all(|r| r.media.is_none()));

    // the comma separated selector list becomes three selectors on one rule
    assert_eq!(sheet.rules[0].selectors.len(), 3);
    assert_eq!(
        sheet.rules[0].declarations,
        vec![
            Declaration {
                name: "margin".into(),
                value: "0".into(),
                important: false
            },
            Declaration {
                name: "color".into(),
                value: "navy".into(),
                important: false
            },
        ]
    );
    assert_eq!(sheet.rules[1].selectors.len(), 2);
    assert_eq!(sheet.rules[2].selectors.len(), 1);

    // the three selectors really are h1, h2.title and #main > p
    let doc = Document::parse_html(
        "<html><body><div id=\"main\"><p>P</p><h1>T</h1></div><h2 class=\"title\">T</h2></body></html>",
        None,
    );
    let h1 = find_first(&doc.dom.document, "h1").expect("h1");
    let h2 = find_first(&doc.dom.document, "h2").expect("h2");
    let p = find_first(&doc.dom.document, "p").expect("p inside #main");
    let body = find_first(&doc.dom.document, "body").expect("body");
    assert!(matches(&sheet.rules[0].selectors[0], &h1));
    assert!(matches(&sheet.rules[0].selectors[1], &h2));
    assert!(matches(&sheet.rules[0].selectors[2], &p), "#main > p matches the p child of #main");
    assert!(!matches(&sheet.rules[0].selectors[2], &h1), "#main > p does not match an h1");
    assert!(!matches(&sheet.rules[0].selectors[2], &body));
}

#[test]
fn declarations_and_serialized_values() {
    let decls = parse_declaration_list("COLOR: Red; font-size: 14px; display: block");
    assert_eq!(decls.len(), 3);
    assert_eq!(decls[0].name, "color", "property names are lowercased");
    assert_eq!(decls[0].value, "Red", "values keep their text");
    assert!(!decls[0].important);
    assert_eq!(
        decls[1],
        Declaration {
            name: "font-size".into(),
            value: "14px".into(),
            important: false
        }
    );
    assert_eq!(decls[2].name, "display");
    assert_eq!(decls[2].value, "block");

    // !important is recognised with or without whitespace before `!`, and case-insensitively
    let imp = parse_declaration_list("color: red !important; margin: 0!important; padding: 1px !IMPORTANT; border: 0");
    assert_eq!(imp.len(), 4);
    assert!(imp[0].important && imp[1].important && imp[2].important);
    assert!(!imp[3].important);
    assert_eq!(imp[0].value, "red");
    assert_eq!(imp[1].value, "0");
    assert_eq!(imp[2].value, "1px");
    assert_eq!(imp[3].value, "0");

    // values are serialised back to a normalised CSS string
    let vals = parse_declaration_list(
        "border: 1px solid #000; font-family: \"Courier New\", monospace; background-color: rgb(10, 20, 30); list-style: square inside",
    );
    let got: Vec<&str> = vals.iter().map(|d| d.value.as_str()).collect();
    assert_eq!(
        got,
        vec!["1px solid #000", "\"Courier New\", monospace", "rgb(10, 20, 30)", "square inside"]
    );
}

#[test]
fn skips_malformed_declarations_and_unknown_at_rules() {
    // missing colon, empty name, empty value and a non-ident property name are skipped
    let decls = parse_declaration_list("color: red; broken; : 5px; font-size: ; background blue; margin: 1px; ; padding: 2px");
    let names: Vec<&str> = decls.iter().map(|d| d.name.as_str()).collect();
    let values: Vec<&str> = decls.iter().map(|d| d.value.as_str()).collect();
    assert_eq!(names, vec!["color", "margin", "padding"]);
    assert_eq!(values, vec!["red", "1px", "2px"]);

    let css = r#"
        @import url("other.css");
        @charset "utf-8";
        @font-face { font-family: "X"; src: url(x.woff); }
        @keyframes spin { from { color: red } to { color: blue } }
        @supports (display: grid) { p { color: green } }
        p { color: navy }
        .a { color: #ff0000 }
    "#;
    let sheet = parse_stylesheet(css);
    assert_eq!(sheet.rules.len(), 2, "only the two qualified rules should survive: {:?}", sheet.rules);
    assert_eq!(
        sheet.rules[0].declarations[0],
        Declaration {
            name: "color".into(),
            value: "navy".into(),
            important: false
        }
    );
    assert_eq!(sheet.rules[1].declarations[0].name, "color");
    assert_eq!(sheet.rules[1].declarations[0].value, "#ff0000");
}

fn mq_matches(src: &str, w: f32, h: f32) -> bool {
    parse_media_query(&tokenize(src)).matches(w, h)
}

#[test]
fn media_queries_parse_match_and_nest() {
    // width features
    assert!(mq_matches("(max-width: 500px)", 400.0, 800.0));
    assert!(mq_matches("(max-width: 500px)", 500.0, 800.0));
    assert!(!mq_matches("(max-width: 500px)", 501.0, 800.0));
    assert!(!mq_matches("(max-width: 500px)", 1000.0, 800.0));
    assert!(!mq_matches("(min-width: 600px)", 599.0, 800.0));
    assert!(mq_matches("(min-width: 600px)", 600.0, 800.0));
    assert!(mq_matches("(min-width: 600px)", 1000.0, 800.0));

    // media types
    assert!(mq_matches("screen", 1000.0, 800.0));
    assert!(mq_matches("all", 1000.0, 800.0));
    assert!(!mq_matches("print", 1000.0, 800.0));
    assert!(mq_matches("not print", 1000.0, 800.0));
    assert!(!mq_matches("not screen", 1000.0, 800.0));

    // and-combinations and comma separated lists
    assert!(mq_matches("screen and (max-width: 500px)", 450.0, 800.0));
    assert!(!mq_matches("screen and (max-width: 500px)", 900.0, 800.0));
    assert!(!mq_matches("print and (max-width: 500px)", 450.0, 800.0));
    assert!(mq_matches("print, (max-width: 500px)", 450.0, 800.0));
    assert!(!mq_matches("print, (max-width: 500px)", 900.0, 800.0));
    assert!(mq_matches("print, screen", 1000.0, 800.0));

    // parse_media_query directly
    let q = parse_media_query(&tokenize("(max-width: 500px)"));
    assert!(q.matches(400.0, 900.0));
    assert!(!q.matches(700.0, 900.0));

    // @media blocks produce rules carrying the query; nested @media blocks intersect
    let sheet = parse_stylesheet(
        r#"
        p { color: black }
        @media (max-width: 500px) { p { color: red } }
        @media (min-width: 600px) { p { color: green } }
        @media screen { @media (max-width: 500px) { p { color: blue } } }
        @media print { p { color: purple } }
        "#,
    );
    assert_eq!(sheet.rules.len(), 5);
    let rules = &sheet.rules;

    assert!(rules[0].media.is_none());
    assert!(rules[0].media_matches(1000.0, 800.0));

    assert!(rules[1].media.is_some());
    assert!(rules[1].media_matches(400.0, 800.0));
    assert!(rules[1].media_matches(500.0, 800.0));
    assert!(!rules[1].media_matches(1000.0, 800.0));
    assert_eq!(rules[1].declarations[0].value, "red");

    assert!(rules[2].media.is_some());
    assert!(!rules[2].media_matches(599.0, 800.0));
    assert!(rules[2].media_matches(600.0, 800.0));
    assert_eq!(rules[2].declarations[0].value, "green");

    // screen AND (max-width: 500px): both conditions must hold
    assert!(rules[3].media.is_some());
    assert!(rules[3].media_matches(400.0, 800.0));
    assert!(!rules[3].media_matches(1000.0, 800.0));
    assert_eq!(rules[3].declarations[0].value, "blue");

    // print never applies on screen
    assert!(rules[4].media.is_some());
    assert!(!rules[4].media_matches(1000.0, 800.0));
    assert!(!rules[4].media_matches(400.0, 800.0));
}

// ===========================================================================
// B. Selectors and specificity
// ===========================================================================

const SELECTOR_HTML: &str = r#"<!doctype html>
<html>
<body>
  <div id="top" class="box main b" data-kind="a" data-x="AbC" lang="en-US" title="in the middle">
    <h1 id="title">Title</h1>
    <p id="p1" class="lead skip">First</p>
    <p id="p2" class="lead">Second</p>
    <section id="sec">
      <p id="nested" class="deep">Nested</p>
      <span id="in-section">inline</span>
      <p id="deep3">Deep</p>
    </section>
    <a id="link1" href="https://example.com/a" title="middle link">link</a>
    <a id="link2" href="photo.png" class="btn primary">img</a>
    <a id="link3" href="/local">local</a>
    <ul id="list">
      <li id="li1" class="item">One</li>
      <li id="li2" class="item skip">Two</li>
      <li id="li3" class="item">Three</li>
      <li id="li4" class="item">Four</li>
    </ul>
    <div id="notes">
      <h2 id="h2a">A</h2>
      <p id="hp1">x</p>
      <h2 id="h2b">B</h2>
    </div>
    <p id="empty"></p>
    <p id="notempty"> </p>
    <input id="cb1" type="checkbox" checked>
    <input id="cb2" type="checkbox">
    <select id="sel">
      <option id="opt1" selected>a</option>
      <option id="opt2">b</option>
    </select>
    <button id="btn" disabled>Go</button>
  </div>
</body>
</html>"#;

fn selector_doc() -> Document {
    Document::parse_html(SELECTOR_HTML, None)
}

#[test]
fn selector_type_class_id_universal_and_combinators() {
    let doc = selector_doc();
    let top = must_id(&doc, "top");
    let p1 = must_id(&doc, "p1");
    let p2 = must_id(&doc, "p2");
    let nested = must_id(&doc, "nested");
    let deep3 = must_id(&doc, "deep3");
    let sec = must_id(&doc, "sec");
    let li2 = must_id(&doc, "li2");
    let link1 = must_id(&doc, "link1");

    // type, class, id, compound and universal selectors
    assert!(matches_sel("p", &p1));
    assert!(!matches_sel("div", &p1));
    assert!(matches_sel("P", &p1), "tag names compare case-insensitively");
    assert!(matches_sel(".lead", &p1));
    assert!(!matches_sel(".lead", &li2));
    assert!(matches_sel(".lead.skip", &p1));
    assert!(!matches_sel(".lead.skip", &p2));
    assert!(matches_sel("p.lead", &p2));
    assert!(matches_sel("#p2", &p2));
    assert!(!matches_sel("#p2", &p1));
    assert!(matches_sel("div#top.box.main", &top));
    assert!(matches_sel("*", &p1));
    assert!(matches_sel("*", &top));

    // a non-element node (here a whitespace text node) never matches anything
    let text_node = top
        .children
        .borrow()
        .iter()
        .find(|c| tag_of(c).is_none())
        .cloned()
        .expect("div#top should contain whitespace text nodes");
    assert!(!matches_sel("*", &text_node));
    assert!(!matches_sel("div", &text_node));

    // descendant vs child
    assert!(matches_sel("div p", &p1));
    assert!(matches_sel("div p", &nested));
    assert!(matches_sel("div > p", &p1));
    assert!(
        !matches_sel("div > p", &nested),
        "a p nested inside a section inside the div is not a child of the div"
    );
    assert!(matches_sel("div > section > p", &nested));
    assert!(matches_sel("body > div > section p", &nested));
    assert!(matches_sel("div section p", &nested));
    assert!(matches_sel("#sec > p.deep", &nested));
    assert!(matches_sel("section p", &deep3));
    assert!(!matches_sel("div > p", &deep3));
    assert!(!matches_sel("section > p.deep", &deep3));

    // adjacent sibling: h1 + p matches only the p directly after the h1
    assert!(matches_sel("h1 + p", &p1));
    assert!(!matches_sel("h1 + p", &p2));
    assert!(matches_sel("p + p", &p2));
    assert!(matches_sel("#sec + a", &link1));
    assert!(!matches_sel("h1 + section", &sec));

    // general sibling: h1 ~ p matches later p siblings, but never nested ones
    assert!(matches_sel("h1 ~ p", &p1));
    assert!(matches_sel("h1 ~ p", &p2));
    assert!(matches_sel("h1 ~ ul", &must_id(&doc, "list")));
    assert!(!matches_sel("h1 ~ p", &nested));
    assert!(!matches_sel("ul ~ h1", &must_id(&doc, "list")));
    assert!(matches_sel("h2 ~ h2", &must_id(&doc, "h2b")));
    assert!(!matches_sel("h2 + h2", &must_id(&doc, "h2b")));
}

#[test]
fn selector_attribute_operators_and_case_flag() {
    let doc = selector_doc();
    let top = must_id(&doc, "top");
    let p1 = must_id(&doc, "p1");
    let nested = must_id(&doc, "nested");
    let link1 = must_id(&doc, "link1");
    let link2 = must_id(&doc, "link2");
    let link3 = must_id(&doc, "link3");

    // [attr] existence
    assert!(matches_sel("[data-kind]", &top));
    assert!(!matches_sel("[data-kind]", &p1));
    assert!(matches_sel("[href]", &link1));
    assert!(!matches_sel("[href]", &p1));

    // [attr=value]
    assert!(matches_sel("[data-kind=\"a\"]", &top));
    assert!(matches_sel("[data-kind=a]", &top));
    assert!(!matches_sel("[data-kind=\"b\"]", &top));
    assert!(!matches_sel("[data-missing]", &top));
    assert!(!matches_sel("[data-missing=\"x\"]", &top));

    // [attr~=value] word match
    assert!(matches_sel("[class~=\"b\"]", &top));
    assert!(!matches_sel("[class~=\"bo\"]", &top));
    assert!(!matches_sel("[class~=\"box main\"]", &top), "~= matches one whole word, not a substring");
    assert!(matches_sel("p[class~=\"skip\"]", &p1));

    // [attr|=value] dash match
    assert!(matches_sel("[lang|=\"en\"]", &top));
    assert!(!matches_sel("[lang|=\"e\"]", &top));

    // prefix, suffix and substring
    assert!(matches_sel("a[href^=\"https\"]", &link1));
    assert!(!matches_sel("a[href^=\"https\"]", &link2));
    assert!(!matches_sel("a[href^=\"https\"]", &link3));
    assert!(matches_sel("a[href$=\".png\"]", &link2));
    assert!(!matches_sel("a[href$=\".png\"]", &link1));
    assert!(!matches_sel("a[href$=\".png\"]", &link3));
    assert!(matches_sel("[title*=\"mid\"]", &top));
    assert!(matches_sel("[title*=\"mid\"]", &link1));
    assert!(!matches_sel("[title*=\"mid\"]", &link3));

    // case-insensitive flag
    assert!(matches_sel("[data-x=\"ABC\" i]", &top));
    assert!(matches_sel("[data-x=\"abc\" i]", &top));
    assert!(!matches_sel("[data-x=\"ABC\"]", &top), "without the i flag the comparison is case-sensitive");
    assert!(matches_sel("[data-x=\"AbC\"]", &top));

    // combined with compounds and combinators
    assert!(matches_sel("div[data-kind=\"a\"][lang|=\"en\"]", &top));
    assert!(matches_sel("div > p[class~=\"lead\"].skip", &p1));
    assert!(!matches_sel("div > p[class~=\"lead\"]", &nested));
}

#[test]
fn selector_structural_pseudo_classes() {
    let doc = selector_doc();
    let title = must_id(&doc, "title");
    let p1 = must_id(&doc, "p1");
    let p2 = must_id(&doc, "p2");
    let nested = must_id(&doc, "nested");
    let deep3 = must_id(&doc, "deep3");
    let hp1 = must_id(&doc, "hp1");
    let h2a = must_id(&doc, "h2a");
    let h2b = must_id(&doc, "h2b");
    let li1 = must_id(&doc, "li1");
    let li2 = must_id(&doc, "li2");
    let li3 = must_id(&doc, "li3");
    let li4 = must_id(&doc, "li4");
    let html = find_first(&doc.dom.document, "html").expect("html element");

    // :first-child / :last-child / :only-child
    assert!(matches_sel("h1:first-child", &title));
    assert!(!matches_sel("p:first-child", &p1));
    assert!(matches_sel("p:first-child", &nested));
    assert!(!matches_sel("p:first-child", &p2));
    assert!(matches_sel("#list > li:last-child", &li4));
    assert!(!matches_sel("#list > li:last-child", &li3));
    assert!(matches_sel("button:last-child", &must_id(&doc, "btn")));
    assert!(matches_sel("#h2b:last-child", &h2b));
    assert!(!matches_sel("#p2:last-child", &p2));
    assert!(!matches_sel("#notes > p:only-child", &hp1), "hp1 has two h2 siblings");
    assert!(!matches_sel("#sec > span:only-child", &must_id(&doc, "in-section")), "the span has p siblings");
    assert!(matches_sel("#sec > span:only-of-type", &must_id(&doc, "in-section")), "but it is the only span");

    // :nth-child() with an+b expressions
    let lis = [&li1, &li2, &li3, &li4];
    let cases: [(&str, [bool; 4]); 5] = [
        ("li:nth-child(2n+1)", [true, false, true, false]),
        ("li:nth-child(odd)", [true, false, true, false]),
        ("li:nth-child(even)", [false, true, false, true]),
        ("li:nth-child(2n)", [false, true, false, true]),
        ("li:nth-child(3)", [false, false, true, false]),
    ];
    for (src, expected) in cases {
        for (i, node) in lis.iter().enumerate() {
            assert_eq!(
                matches_sel(src, node),
                expected[i],
                "{src} on #{}",
                attr(node, "id").unwrap_or_default()
            );
        }
    }

    // :nth-last-child() counts from the end
    assert!(matches_sel("#list > li:nth-last-child(1)", &li4));
    assert!(matches_sel("#list > li:nth-last-child(2)", &li3));
    assert!(!matches_sel("#list > li:nth-last-child(2)", &li4));
    assert!(matches_sel("#list > li:nth-last-child(4)", &li1));

    // :first-of-type / :last-of-type / :nth-of-type() / :nth-last-of-type() / :only-of-type
    assert!(matches_sel("p:first-of-type", &p1), "p1 is the first p even though h1 is the first child");
    assert!(!matches_sel("p:first-of-type", &p2));
    assert!(matches_sel("p:first-of-type", &nested));
    assert!(matches_sel("#notes > p:first-of-type", &hp1));
    assert!(matches_sel("h2:first-of-type", &h2a));
    assert!(!matches_sel("h2:first-of-type", &h2b));

    assert!(matches_sel("h2:nth-of-type(2)", &h2b));
    assert!(!matches_sel("h2:nth-of-type(2)", &h2a));
    assert!(matches_sel("p:nth-of-type(2)", &p2), "p2 is the second p of #top");
    assert!(matches_sel("p:nth-of-type(2)", &deep3), "deep3 is the second p of #sec");
    assert!(!matches_sel("p:nth-of-type(2)", &hp1));

    assert!(matches_sel("#notes > p:last-of-type", &hp1));
    assert!(matches_sel("h2:last-of-type", &h2b));
    assert!(matches_sel("#top > p:last-of-type", &must_id(&doc, "notempty")));
    assert!(!matches_sel("#top > p:last-of-type", &p2));
    assert!(matches_sel("h2:nth-last-of-type(1)", &h2b));
    assert!(matches_sel("p:nth-last-of-type(1)", &deep3));

    assert!(matches_sel("#notes > p:only-of-type", &hp1));
    assert!(!matches_sel("#top > p:only-of-type", &p1));

    // :root is the html element only
    assert!(matches_sel(":root", &html));
    assert!(matches_sel("html:root", &html));
    assert!(!matches_sel(":root", &must_id(&doc, "top")));
    assert!(!matches_sel(":root", &must_id(&doc, "title")));
}

#[test]
fn selector_logical_pseudos_and_never_matching_ones() {
    let doc = selector_doc();
    let p1 = must_id(&doc, "p1");
    let p2 = must_id(&doc, "p2");
    let nested = must_id(&doc, "nested");
    let deep3 = must_id(&doc, "deep3");
    let li2 = must_id(&doc, "li2");
    let empty = must_id(&doc, "empty");
    let notempty = must_id(&doc, "notempty");
    let cb1 = must_id(&doc, "cb1");
    let cb2 = must_id(&doc, "cb2");
    let opt1 = must_id(&doc, "opt1");
    let opt2 = must_id(&doc, "opt2");
    let link1 = must_id(&doc, "link1");

    // :not()
    assert!(matches_sel("p:not(.skip)", &p2));
    assert!(!matches_sel("p:not(.skip)", &p1));
    assert!(matches_sel("li:not(.skip)", &must_id(&doc, "li1")));
    assert!(!matches_sel("li:not(.skip)", &li2));
    assert!(matches_sel("p:not(.lead)", &nested));
    assert!(matches_sel("p:not(.lead):not(.skip)", &nested));
    assert!(!matches_sel("p:not(.lead):not(.skip)", &p2));

    // :is() and :where() match exactly like their arguments
    for src in ["p:is(.lead, .deep)", "p:where(.lead, .deep)"] {
        assert!(matches_sel(src, &p1));
        assert!(matches_sel(src, &p2));
        assert!(matches_sel(src, &nested));
        assert!(!matches_sel(src, &deep3));
    }
    assert!(matches_sel(":is(h1, h2, #h2b)", &must_id(&doc, "h2b")));
    assert!(matches_sel(":where(#nested)", &nested));
    assert!(!matches_sel(":where(#nested)", &p2));

    // :empty only matches elements without any children (whitespace text counts as content)
    assert!(matches_sel("p:empty", &empty));
    assert!(!matches_sel("p:empty", &notempty));
    assert!(!matches_sel("p:empty", &p1));

    // :checked
    assert!(matches_sel("input:checked", &cb1));
    assert!(!matches_sel("input:checked", &cb2));
    assert!(matches_sel("option:checked", &opt1));
    assert!(!matches_sel("option:checked", &opt2));

    // :link matches <a href>
    assert!(matches_sel("a:link", &link1));

    // pseudo-elements and dynamic pseudo-classes parse but never match a static document
    assert!(!matches_sel("p::before", &p1), "p::before must never match an element");
    assert!(!matches_sel("p::after", &p1));
    assert!(!matches_sel("p:first-line", &p1));
    assert!(!matches_sel("a:hover", &link1), "a:hover must never match a static document");
    assert!(!matches_sel("p:hover", &p1));
    assert!(!matches_sel("a:focus", &link1));
    assert!(!matches_sel("a:visited", &link1));
}

#[test]
fn specificity_order_and_anb_parsing() {
    let id = specificity(&sel("#a"));
    let two_classes = specificity(&sel(".a.b"));
    let one_class = specificity(&sel(".a"));
    let tag = specificity(&sel("p"));
    assert_eq!(id, Specificity(1, 0, 0));
    assert_eq!(two_classes, Specificity(0, 2, 0));
    assert_eq!(one_class, Specificity(0, 1, 0));
    assert_eq!(tag, Specificity(0, 0, 1));
    assert!(id > two_classes, "#a must beat .a.b");
    assert!(two_classes > one_class, ".a.b must beat .a");
    assert!(one_class > tag, ".a must beat p");

    // the universal selector adds nothing
    assert_eq!(specificity(&sel("*")), Specificity(0, 0, 0));

    // ids, classes, attributes and types accumulate across compounds
    assert_eq!(specificity(&sel("div > p.lead#x[data-kind]")), Specificity(1, 2, 2));

    // functional pseudo-classes
    assert_eq!(specificity(&sel(":not(#x)")), Specificity(1, 0, 0), ":not() counts its argument's id");
    assert_eq!(specificity(&sel("p:not(.a)")), Specificity(0, 1, 1));
    assert_eq!(specificity(&sel(":where(#x)")), Specificity(0, 0, 0), ":where() always counts 0");
    assert_eq!(specificity(&sel("p:where(#x, .y)")), Specificity(0, 0, 1));
    assert_eq!(specificity(&sel(":is(.a, #x)")), Specificity(1, 0, 0));

    // An+B parsing
    assert_eq!(parse_anb("odd"), Some((2, 1)));
    assert_eq!(parse_anb("even"), Some((2, 0)));
    assert_eq!(parse_anb("-n+3"), Some((-1, 3)));
    assert_eq!(parse_anb("n"), Some((1, 0)));
    assert_eq!(parse_anb("2n+1"), Some((2, 1)));
    assert_eq!(parse_anb("2n + 1"), Some((2, 1)));
    assert_eq!(parse_anb("3"), Some((0, 3)));
    assert_eq!(parse_anb("not-an-n"), None);
}

// ===========================================================================
// C. Colours
// ===========================================================================

#[test]
fn colors_parse_all_supported_notations() {
    let c = |s: &str| parse_color(s).unwrap_or_else(|| panic!("expected {s:?} to parse as a colour"));

    // hex: 3, 4, 6 and 8 digits
    assert_eq!(c("#f80"), Color::rgb(255, 136, 0));
    assert_eq!(c("#123456"), Color::rgb(0x12, 0x34, 0x56));
    assert_eq!(c("#11223380"), Color { r: 0x11, g: 0x22, b: 0x33, a: 0x80 });
    assert_eq!(c("#f008"), Color { r: 255, g: 0, b: 0, a: 0x88 });

    // rgb() / rgba() with integers, percentages and the space/slash syntax
    assert_eq!(c("rgb(255, 0, 0)"), Color::rgb(255, 0, 0));
    assert_eq!(c("rgb(100%, 0%, 0%)"), Color::rgb(255, 0, 0));
    assert_eq!(c("rgba(0, 0, 0, 0.5)"), Color { r: 0, g: 0, b: 0, a: 128 });
    assert_eq!(c("rgb(0 128 255 / 50%)"), Color { r: 0, g: 128, b: 255, a: 128 });

    // hsl()
    assert_eq!(c("hsl(120, 100%, 25%)"), Color::rgb(0, 128, 0));

    // named colours are case-insensitive and surrounding whitespace is ignored
    assert_eq!(c("rebeccapurple"), Color::rgb(0x66, 0x33, 0x99));
    assert_eq!(c("RED"), Color::rgb(255, 0, 0));
    assert_eq!(c("  Red  "), Color::rgb(255, 0, 0));
    assert_eq!(c("WHITE"), Color::rgb(255, 255, 255));

    // transparent has zero alpha
    assert_eq!(c("transparent").a, 0);

    // unknown or malformed values
    assert_eq!(parse_color("notacolor"), None);
    assert_eq!(parse_color(""), None);
    assert_eq!(parse_color("#12"), None);
    assert_eq!(parse_color("#ggg"), None);
    assert_eq!(parse_color("rgb(1, 2)"), None);
    assert_eq!(parse_color("hsl(120, 100%)"), None);
}

// ===========================================================================
// D. Cascade and computed style
// ===========================================================================

const UA_HTML: &str = r#"<html><body>
<h1 id="h">Title</h1>
<a id="a" href="https://example.com/">link</a>
<a id="anchornohref">anchor</a>
<ul id="ul"><li id="li">item</li></ul>
<ol id="ol"><li id="oli">item</li></ol>
<table><tr><th id="th">H</th><td id="td">D</td></tr></table>
<b id="b">b</b><strong id="strong">s</strong><i id="i">i</i><em id="em">e</em>
<code id="code">c</code><pre id="pre">p</pre><mark id="mark">m</mark>
</body></html>"#;

#[test]
fn ua_defaults_for_common_elements() {
    let (html_style, body_style) = html_and_body(UA_HTML);
    assert_eq!(html_style.display, Display::Block);
    assert_eq!(html_style.font_size, 16.0);
    assert_eq!(html_style.margin_left, 0.0);
    assert_eq!(body_style.display, Display::Block);
    assert_eq!(body_style.margin_top, 8.0);
    assert_eq!(body_style.margin_left, 8.0);
    // The body is transparent by default (the white canvas is the canvas, not the body);
    // author CSS can still paint it: `body { background-color: ... }`.
    assert_eq!(body_style.background, None);

    // h1 is a 2em bold block with vertical margins
    let h1 = style_for(UA_HTML, "h", 1000.0);
    assert_eq!(h1.display, Display::Block);
    assert_eq!(h1.font_size, 32.0);
    assert!(h1.bold);
    assert!(h1.margin_top > 0.0 && h1.margin_bottom > 0.0);

    // a[href] is a blue underlined link, a plain <a> is not
    let a = style_for(UA_HTML, "a", 1000.0);
    assert!(a.underline);
    assert_eq!(a.color, Color::rgb(6, 69, 173));
    let anchor = style_for(UA_HTML, "anchornohref", 1000.0);
    assert!(!anchor.underline, "an <a> without href is not a link");
    assert_eq!(anchor.color, body_style.color);

    // lists
    let ul = style_for(UA_HTML, "ul", 1000.0);
    assert_eq!(ul.display, Display::Block);
    assert_eq!(ul.padding_left, 40.0);
    assert_eq!(ul.list_style, ListStyle::Disc);
    assert!(!ul.list_item);
    let li = style_for(UA_HTML, "li", 1000.0);
    assert!(li.list_item);
    assert_eq!(li.list_style, ListStyle::Disc);

    let ol = style_for(UA_HTML, "ol", 1000.0);
    assert_eq!(ol.list_style, ListStyle::Decimal);
    assert_eq!(ol.padding_left, 40.0);
    let oli = style_for(UA_HTML, "oli", 1000.0);
    assert!(oli.list_item);
    assert_eq!(oli.list_style, ListStyle::Decimal);

    // table cells
    let th = style_for(UA_HTML, "th", 1000.0);
    assert!(th.bold);
    assert_eq!(th.align, TextAlign::Center);
    assert_eq!(
        (th.padding_top, th.padding_right, th.padding_bottom, th.padding_left),
        (1.0, 1.0, 1.0, 1.0)
    );
    let td = style_for(UA_HTML, "td", 1000.0);
    assert!(!td.bold);
    assert_eq!(td.padding_left, 1.0);
    assert_eq!(td.padding_top, 1.0);

    // inline phrasing elements
    assert!(style_for(UA_HTML, "b", 1000.0).bold);
    assert!(style_for(UA_HTML, "strong", 1000.0).bold);
    assert!(style_for(UA_HTML, "i", 1000.0).italic);
    assert!(style_for(UA_HTML, "em", 1000.0).italic);
    assert!(style_for(UA_HTML, "code", 1000.0).mono);

    let pre = style_for(UA_HTML, "pre", 1000.0);
    assert!(pre.pre && pre.mono);
    assert_eq!(pre.font_size, 13.0);
    assert_eq!(pre.display, Display::Block);

    let mark = style_for(UA_HTML, "mark", 1000.0);
    assert_eq!(mark.background, Some(Color::rgb(255, 255, 0)));
}

const CASCADE_HTML: &str = r#"<html><head>
<style>
  #target { color: #008000; }
  .note { color: #0000ff; }
  p { color: #ff0000; }
  p { font-size: 20px; }
  .note { font-size: 11px; }
  #tie { color: #800080; }
  #tie { color: #008080; }
  #cross { color: #800080; }
</style>
<style>
  h1 { font-size: 14px; font-weight: normal; }
  p { font-size: 20px; }
  #cross { color: #008080; }
</style>
</head><body>
<p id="target" class="note">target</p>
<p id="plain" class="note">plain</p>
<p id="tie">tie</p>
<p id="cross">cross</p>
<h1 id="head">heading</h1>
</body></html>"#;

#[test]
fn cascade_specificity_and_source_order() {
    // id beats class beats tag, even when the id rule comes first
    let target = style_for(CASCADE_HTML, "target", 1000.0);
    assert_eq!(target.color, Color::rgb(0, 0x80, 0), "the earliest #id rule must beat later class and tag rules");
    // a class rule in the first <style> beats a tag rule in the later <style>
    assert_eq!(target.font_size, 11.0, "class specificity beats a later tag rule from another sheet");

    let plain = style_for(CASCADE_HTML, "plain", 1000.0);
    assert_eq!(plain.color, Color::rgb(0, 0, 0xff));
    assert_eq!(plain.font_size, 11.0);

    // on equal specificity the later rule wins, in the same sheet and across sheets
    let tie = style_for(CASCADE_HTML, "tie", 1000.0);
    assert_eq!(tie.color, Color::rgb(0, 0x80, 0x80), "later of two equal #id rules wins");
    let cross = style_for(CASCADE_HTML, "cross", 1000.0);
    assert_eq!(cross.color, Color::rgb(0, 0x80, 0x80), "later stylesheet wins a tie");

    // an author class rule overrides the UA default for h1
    let head = style_for(CASCADE_HTML, "head", 1000.0);
    assert_eq!(head.display, Display::Block);
    assert_eq!(head.font_size, 14.0);
    assert!(!head.bold, "font-weight: normal overrides the UA bold for h1");
}

const INLINE_HTML: &str = r#"<html><head><style>
  p { color: #ff0000; font-size: 30px !important; }
  #x { color: #00ff00 !important; }
  .imp { color: #800080 !important; background-color: #ffff00 !important; }
  .normal { color: #000080; font-size: 12px; font-style: italic; }
</style></head><body>
<p id="x" class="imp" style="color: #0000ff; background-color: #ffffff; font-size: 10px">x</p>
<p id="y" class="imp" style="color: #ffa500 !important">y</p>
<p id="z" class="normal" style="color: #008080; padding: 7px">z</p>
</body></html>"#;

#[test]
fn cascade_inline_and_important() {
    // normal inline declarations beat normal stylesheet rules...
    let z = style_for(INLINE_HTML, "z", 1000.0);
    assert_eq!(z.color, Color::rgb(0, 0x80, 0x80), "inline style beats the .normal class rule");
    assert_eq!(z.font_size, 30.0, "the tag-level !important rule beats the .normal class rule too");
    assert!(z.italic, "the .normal class rule still applies where neither inline nor !important sets a value");
    assert_eq!(z.padding_left, 7.0);

    // ...but stylesheet !important rules beat normal inline declarations, including
    // the more specific #x !important over the less specific .imp !important
    let x = style_for(INLINE_HTML, "x", 1000.0);
    assert_eq!(x.color, Color::rgb(0, 0xff, 0), "stylesheet !important beats normal inline");
    assert_eq!(x.background, Some(Color::rgb(255, 255, 0)), "stylesheet !important beats normal inline");
    assert_eq!(x.font_size, 30.0, "tag-level !important beats normal inline");

    // inline !important beats stylesheet !important
    let y = style_for(INLINE_HTML, "y", 1000.0);
    assert_eq!(y.color, Color::rgb(255, 0xa5, 0), "inline !important beats stylesheet !important");
    assert_eq!(y.background, Some(Color::rgb(255, 255, 0)), "normal stylesheet !important still applies to background");
}

const INHERIT_HTML: &str = r#"<html><head><style>
  #outer { color: #112233; font-size: 20px; text-align: center; background-color: #ff0000; font-weight: bold; margin-left: 30px; }
  #bgcopy { background-color: inherit; }
  p { color: #ff00ff; }
  #reset { color: inherit; }
  #link { text-decoration: none; color: inherit; }
</style></head><body>
<div id="outer">
  <div id="mid"><span id="inner">x</span></div>
  <div id="bgcopy">bg</div>
  <p id="reset">r</p>
  <p id="plain">p</p>
  <a id="link" href="https://example.com/">l</a>
  <a id="ualink" href="https://example.com/">u</a>
</div>
</body></html>"#;

#[test]
fn inheritance_and_non_inherited_properties() {
    // color, font-size, text-align and bold inherit through intermediate elements
    let inner = style_for(INHERIT_HTML, "inner", 1000.0);
    assert_eq!(inner.color, Color::rgb(0x11, 0x22, 0x33));
    assert_eq!(inner.font_size, 20.0);
    assert_eq!(inner.align, TextAlign::Center);
    assert!(inner.bold, "font-weight inherits");

    // background, margins and borders do not inherit
    let mid = style_for(INHERIT_HTML, "mid", 1000.0);
    assert_eq!(mid.background, None, "background is not inherited");
    assert_eq!(mid.margin_left, 0.0, "margins are not inherited");
    assert_eq!(inner.background, None);
    assert_eq!(inner.margin_left, 0.0);
    assert_eq!(inner.border_left, 0.0);

    // ...unless asked to with `inherit`
    let bgcopy = style_for(INHERIT_HTML, "bgcopy", 1000.0);
    assert_eq!(bgcopy.background, Some(Color::rgb(255, 0, 0)));

    // p { color: #ff00ff } is overridden by #reset { color: inherit }
    let reset = style_for(INHERIT_HTML, "reset", 1000.0);
    assert_eq!(reset.color, Color::rgb(0x11, 0x22, 0x33));
    assert_eq!(reset.font_size, 20.0, "font-size still inherits");
    assert_eq!(reset.align, TextAlign::Center);
    let plain = style_for(INHERIT_HTML, "plain", 1000.0);
    assert_eq!(plain.color, Color::rgb(255, 0, 0xff));
    assert_eq!(plain.background, None);
    assert_eq!(plain.font_size, 20.0);

    // a { text-decoration: none; color: inherit } neutralises the UA link style
    let link = style_for(INHERIT_HTML, "link", 1000.0);
    assert!(!link.underline);
    assert_eq!(link.color, Color::rgb(0x11, 0x22, 0x33));
    // an unstyled link keeps the UA link colour and underline
    let ualink = style_for(INHERIT_HTML, "ualink", 1000.0);
    assert!(ualink.underline);
    assert_eq!(ualink.color, Color::rgb(6, 69, 173));
}

#[test]
fn font_size_units_em_rem_percent_and_keywords() {
    // parse_length on its own
    assert_eq!(parse_length("12px", 16.0, 16.0, 800.0), Some(12.0));
    assert_eq!(parse_length("1.5em", 20.0, 16.0, 800.0), Some(30.0));
    assert_eq!(parse_length("2rem", 20.0, 16.0, 800.0), Some(32.0));
    assert_eq!(parse_length("50%", 16.0, 16.0, 800.0), Some(400.0));
    assert_eq!(parse_length("12pt", 16.0, 16.0, 800.0), Some(16.0));
    assert_eq!(parse_length("0", 16.0, 16.0, 800.0), Some(0.0));
    assert_eq!(parse_length("auto", 16.0, 16.0, 800.0), None);
    assert_eq!(parse_length("garbage", 16.0, 16.0, 800.0), None);
    assert_eq!(parse_length("", 16.0, 16.0, 800.0), None);
    assert_eq!(parse_length(" 10PX ", 16.0, 16.0, 800.0), Some(10.0));

    // default root font size is 16px
    let html = r#"<html><head><style>
      #em { font-size: 1.5em; }
      #emchild { font-size: 2em; }
      #pct { font-size: 150%; }
      #pctchild { font-size: 50%; }
      #rem { font-size: 2rem; }
      #pt { font-size: 12pt; }
      #large { font-size: large; }
      h1 { font-size: 3rem; }
    </style></head><body>
      <div id="em"><span id="emchild">x</span></div>
      <div id="pct"><span id="pctchild">x</span></div>
      <div id="rem">r</div><div id="pt">p</div><div id="large">l</div>
      <h1 id="h1">H</h1>
    </body></html>"#;

    assert_eq!(style_for(html, "em", 1000.0).font_size, 24.0, "1.5em is relative to the 16px parent");
    assert_eq!(style_for(html, "emchild", 1000.0).font_size, 48.0, "2em is relative to the parent's computed 24px");
    assert_eq!(style_for(html, "pct", 1000.0).font_size, 24.0, "150% of the 16px parent");
    assert_eq!(style_for(html, "pctchild", 1000.0).font_size, 12.0, "50% of the parent's computed 24px");
    assert_eq!(style_for(html, "rem", 1000.0).font_size, 32.0, "2rem is relative to the root's 16px");
    assert_eq!(style_for(html, "pt", 1000.0).font_size, 16.0, "12pt = 16px");
    let large = style_for(html, "large", 1000.0).font_size;
    assert!((large - 19.2).abs() < 0.01, "large is 1.2 * 16 = 19.2px, got {large}");
    assert_eq!(style_for(html, "h1", 1000.0).font_size, 48.0, "h1 {{ font-size: 3rem }} is 3 * 16 = 48px");

    // rem follows the root element's font size; em and % follow the parent
    let rooted = r#"<html><head><style>
      html { font-size: 20px; }
      #em { font-size: 2em; }
      #rem { font-size: 2rem; }
      #pct { font-size: 50%; }
    </style></head><body>
      <div id="em">e</div><div id="rem">r</div><div id="pct">p</div><h1 id="h1">H</h1>
    </body></html>"#;
    assert_eq!(style_for(rooted, "em", 1000.0).font_size, 40.0);
    assert_eq!(style_for(rooted, "rem", 1000.0).font_size, 40.0, "rem uses the root's 20px, not the initial 16px");
    assert_eq!(style_for(rooted, "pct", 1000.0).font_size, 10.0);
    assert_eq!(style_for(rooted, "h1", 1000.0).font_size, 40.0, "UA h1 = 2em of the 20px parent");
}

#[test]
fn display_values_and_hidden_attribute() {
    let html = r#"<html><head><style>
      #flex { display: flex; } #grid { display: grid; } #ib { display: inline-block; }
      #none { display: none; } #inl { display: inline; } #tbl { display: table; }
      #cell { display: table-cell; } #listitem { display: list-item; } #iflex { display: inline-flex; }
    </style></head><body>
      <div id="flex">f</div><div id="grid">g</div><span id="ib">i</span><div id="none">n</div>
      <span id="inl">s</span><div id="tbl">t</div><span id="cell">c</span>
      <div id="listitem">l</div><span id="iflex">if</span>
      <div id="hidden" hidden>h</div>
      <p id="hiddenp" hidden>hp</p>
    </body></html>"#;

    assert_eq!(style_for(html, "flex", 1000.0).display, Display::Block, "flex falls back to block");
    assert_eq!(style_for(html, "grid", 1000.0).display, Display::Block, "grid falls back to block");
    assert_eq!(style_for(html, "ib", 1000.0).display, Display::InlineBlock);
    assert_eq!(style_for(html, "none", 1000.0).display, Display::None);
    assert_eq!(style_for(html, "inl", 1000.0).display, Display::Inline);
    assert_eq!(style_for(html, "tbl", 1000.0).display, Display::Block, "table falls back to block");
    assert_eq!(style_for(html, "cell", 1000.0).display, Display::InlineBlock, "table-cell falls back to inline-block");
    let li = style_for(html, "listitem", 1000.0);
    assert_eq!(li.display, Display::Block);
    assert!(li.list_item, "display: list-item sets list_item");
    assert_eq!(style_for(html, "iflex", 1000.0).display, Display::InlineBlock);
    assert_eq!(style_for(html, "hidden", 1000.0).display, Display::None, "[hidden] hides a div");
    assert_eq!(style_for(html, "hiddenp", 1000.0).display, Display::None, "[hidden] hides a p");

    // defaults without any author rules
    let plain = "<html><body><span id=\"s\">s</span><div id=\"d\">d</div></body></html>";
    assert_eq!(style_for(plain, "s", 1000.0).display, Display::Inline);
    assert_eq!(style_for(plain, "d", 1000.0).display, Display::Block);
}

#[test]
fn box_model_margins_padding_borders_and_auto() {
    let html = r#"<html><head><style>
      #m3 { margin: 1px 2px 3px; }
      #m4 { margin: 1px 2px 3px 4px; }
      #mauto { margin: 0 auto; }
      #p2 { padding: 10px 20px; }
      #b1 { border: 2px solid red; }
      #b2 { border: 2px solid red; border: none; }
      #b3 { border: 2px solid red; border-top: 1px dashed #00f; }
      #b4 { border: solid; }
      #b5 { border: 1px red; }
      #b6 { border: 2px solid #000; border-style: none; }
      #b7 { border: 2px solid #000; border-color: #ff0000; border-left-color: #0000ff; }
      #b8 { border-width: 1px 2px 3px 4px; border-style: solid; border-color: rgb(10, 20, 30); }
    </style></head><body>
      <div id="m3">a</div><div id="m4">b</div><div id="mauto">c</div><div id="p2">d</div>
      <div id="b1">1</div><div id="b2">2</div><div id="b3">3</div><div id="b4">4</div>
      <div id="b5">5</div><div id="b6">6</div><div id="b7">7</div><div id="b8">8</div>
    </body></html>"#;

    // margin / padding shorthands
    let m3 = style_for(html, "m3", 1000.0);
    assert_eq!((m3.margin_top, m3.margin_right, m3.margin_bottom, m3.margin_left), (1.0, 2.0, 3.0, 2.0));
    let m4 = style_for(html, "m4", 1000.0);
    assert_eq!((m4.margin_top, m4.margin_right, m4.margin_bottom, m4.margin_left), (1.0, 2.0, 3.0, 4.0));
    let mauto = style_for(html, "mauto", 1000.0);
    assert_eq!((mauto.margin_left, mauto.margin_right), (0.0, 0.0), "auto margins become 0");
    let p2 = style_for(html, "p2", 1000.0);
    assert_eq!((p2.padding_top, p2.padding_right, p2.padding_bottom, p2.padding_left), (10.0, 20.0, 10.0, 20.0));

    // border shorthand
    let b1 = style_for(html, "b1", 1000.0);
    assert_eq!((b1.border_top, b1.border_right, b1.border_bottom, b1.border_left), (2.0, 2.0, 2.0, 2.0));
    assert_eq!(b1.border_color, Color::rgb(255, 0, 0));
    let b2 = style_for(html, "b2", 1000.0);
    assert_eq!((b2.border_top, b2.border_right, b2.border_bottom, b2.border_left), (0.0, 0.0, 0.0, 0.0));

    // single-side border shorthand
    let b3 = style_for(html, "b3", 1000.0);
    assert_eq!((b3.border_top, b3.border_right, b3.border_bottom, b3.border_left), (1.0, 2.0, 2.0, 2.0));
    assert_eq!(b3.border_color, Color::rgb(0, 0, 255));

    // a style keyword without a width defaults to 3px; a width without a style draws nothing
    let b4 = style_for(html, "b4", 1000.0);
    assert_eq!((b4.border_top, b4.border_right, b4.border_bottom, b4.border_left), (3.0, 3.0, 3.0, 3.0));
    let b5 = style_for(html, "b5", 1000.0);
    assert_eq!(
        (b5.border_top, b5.border_right, b5.border_bottom, b5.border_left),
        (0.0, 0.0, 0.0, 0.0),
        "border shorthand without a style keyword draws nothing"
    );

    // border-style: none zeroes the widths
    let b6 = style_for(html, "b6", 1000.0);
    assert_eq!((b6.border_top, b6.border_right, b6.border_bottom, b6.border_left), (0.0, 0.0, 0.0, 0.0));

    // border-color and side colours
    let b7 = style_for(html, "b7", 1000.0);
    assert_eq!((b7.border_top, b7.border_left), (2.0, 2.0));
    assert_eq!(b7.border_color, Color::rgb(0, 0, 255), "the later border-left-color wins");

    // longhands together
    let b8 = style_for(html, "b8", 1000.0);
    assert_eq!((b8.border_top, b8.border_right, b8.border_bottom, b8.border_left), (1.0, 2.0, 3.0, 4.0));
    assert_eq!(b8.border_color, Color::rgb(10, 20, 30));
}

#[test]
fn width_height_percentages_and_limits() {
    let html = r#"<html><head><style>
      #half { width: 50%; }
      #wide { width: 600px; max-width: 300px; }
      #narrow { width: 100px; min-width: 150px; }
      #auto { width: auto; height: auto; }
      #box { width: 200px; height: 80px; padding: 10px; border: 5px solid red; margin: 4px 8px; }
      #hpct { height: 50%; }
      #units { width: 10em; min-width: 2em; max-width: 20rem; }
    </style></head><body>
      <div id="half">h</div><div id="wide">w</div><div id="narrow">n</div><div id="auto">a</div>
      <div id="box">b</div><div id="hpct">p</div><div id="units">u</div>
    </body></html>"#;

    // percentage widths resolve against the containing block width
    assert_eq!(style_for(html, "half", 800.0).width, Some(400.0));
    assert_eq!(style_for(html, "half", 500.0).width, Some(250.0));

    let wide = style_for(html, "wide", 1000.0);
    assert_eq!(wide.width, Some(600.0));
    assert_eq!(wide.max_width, Some(300.0));
    let narrow = style_for(html, "narrow", 1000.0);
    assert_eq!(narrow.width, Some(100.0));
    assert_eq!(narrow.min_width, Some(150.0));

    let auto = style_for(html, "auto", 1000.0);
    assert_eq!((auto.width, auto.height), (None, None));

    // content-box sizing: width/height are the content box, padding/border/margin sit around it
    let b = style_for(html, "box", 1000.0);
    assert_eq!(b.width, Some(200.0), "padding and border must not change the specified width");
    assert_eq!(b.height, Some(80.0));
    assert_eq!((b.margin_top, b.margin_right, b.margin_bottom, b.margin_left), (4.0, 8.0, 4.0, 8.0));
    assert_eq!((b.padding_top, b.padding_right, b.padding_bottom, b.padding_left), (10.0, 10.0, 10.0, 10.0));
    assert_eq!((b.border_top, b.border_right, b.border_bottom, b.border_left), (5.0, 5.0, 5.0, 5.0));

    // percentage heights are ignored (treated as auto)
    assert_eq!(style_for(html, "hpct", 1000.0).height, None);

    // em / rem on widths and limits
    let units = style_for(html, "units", 1000.0);
    assert_eq!(units.width, Some(160.0), "10em at 16px");
    assert_eq!(units.min_width, Some(32.0), "2em at 16px");
    assert_eq!(units.max_width, Some(320.0), "20rem at root 16px");
}

#[test]
fn font_weight_family_shorthand_and_list_styles() {
    let html = r#"<html><head><style>
      #w500 { font-weight: 500; } #w600 { font-weight: 600; } #w700 { font-weight: 700; }
      #wnormal { font-weight: normal; } #wbolder { font-weight: bolder; } #wlighter { font-weight: lighter; }
      #mono { font-family: monospace; } #mono2 { font-family: "Courier New", monospace; } #sans { font-family: Arial, sans-serif; }
      #italic { font-style: italic; } #oblique { font-style: oblique; }
      #shorthand { font: italic bold 20px monospace; }
      #sq { list-style: square inside; }
      #roman { list-style-type: upper-roman; }
      #none { list-style: none; }
      #circle { list-style-type: circle; }
      #alpha { list-style-type: lower-alpha; }
    </style></head><body>
      <b id="w500">b</b><b id="w600">b</b><b id="w700">b</b><b id="wnormal">b</b><i id="wbolder">b</i><b id="wlighter">b</b>
      <div id="mono">m</div><div id="mono2">m</div><div id="sans">s</div>
      <p id="italic">i</p><p id="oblique">o</p><p id="shorthand">s</p>
      <ul id="sq"><li id="sqli">a</li></ul>
      <ul id="roman"><li id="romli">a</li></ul>
      <ul id="none"><li id="noneli">a</li></ul>
      <ul id="circle"><li>a</li></ul>
      <ul id="alpha"><li>a</li></ul>
    </body></html>"#;

    // font-weight
    assert!(!style_for(html, "w500", 1000.0).bold, "500 is not bold");
    assert!(style_for(html, "w600", 1000.0).bold, "600 and above is bold");
    assert!(style_for(html, "w700", 1000.0).bold);
    assert!(!style_for(html, "wnormal", 1000.0).bold, "b {{ font-weight: normal }} is not bold");
    assert!(style_for(html, "wbolder", 1000.0).bold);
    assert!(!style_for(html, "wlighter", 1000.0).bold);

    // font-family: only mono vs proportional matters
    assert!(style_for(html, "mono", 1000.0).mono);
    assert!(style_for(html, "mono2", 1000.0).mono);
    assert!(!style_for(html, "sans", 1000.0).mono);

    // font-style
    assert!(style_for(html, "italic", 1000.0).italic);
    assert!(style_for(html, "oblique", 1000.0).italic);

    // font shorthand
    let shorthand = style_for(html, "shorthand", 1000.0);
    assert_eq!(shorthand.font_size, 20.0);
    assert!(shorthand.bold, "font shorthand sets bold");
    assert!(shorthand.italic, "font shorthand sets italic");
    assert!(shorthand.mono, "font shorthand sets the monospace family");

    // list-style shorthand and list-style-type, inherited by the list items
    let sq = style_for(html, "sq", 1000.0);
    assert_eq!(sq.list_style, ListStyle::Square);
    assert!(!sq.list_item);
    assert_eq!(sq.list_style.marker(1), Some("\u{25aa}".to_string()));
    let sqli = style_for(html, "sqli", 1000.0);
    assert!(sqli.list_item);
    assert_eq!(sqli.list_style, ListStyle::Square, "list-style is inherited by li");

    let roman = style_for(html, "roman", 1000.0);
    assert_eq!(roman.list_style, ListStyle::UpperRoman);
    assert_eq!(roman.list_style.marker(4), Some("IV.".to_string()));
    assert_eq!(roman.list_style.marker(9), Some("IX.".to_string()));
    assert_eq!(style_for(html, "romli", 1000.0).list_style, ListStyle::UpperRoman);

    let none = style_for(html, "none", 1000.0);
    assert_eq!(none.list_style, ListStyle::None);
    assert_eq!(none.list_style.marker(1), None);
    assert_eq!(style_for(html, "noneli", 1000.0).list_style, ListStyle::None);

    let circle = style_for(html, "circle", 1000.0);
    assert_eq!(circle.list_style, ListStyle::Circle);
    assert_eq!(circle.list_style.marker(1), Some("\u{25e6}".to_string()));
    let alpha = style_for(html, "alpha", 1000.0);
    assert_eq!(alpha.list_style, ListStyle::LowerAlpha);
    assert_eq!(alpha.list_style.marker(1), Some("a.".to_string()));
    assert_eq!(alpha.list_style.marker(27), Some("aa.".to_string()));

    // the other built-in markers
    assert_eq!(ListStyle::Disc.marker(1), Some("\u{2022}".to_string()));
    assert_eq!(ListStyle::Decimal.marker(3), Some("3.".to_string()));
    assert_eq!(ListStyle::UpperAlpha.marker(2), Some("B.".to_string()));
    assert_eq!(ListStyle::LowerRoman.marker(4), Some("iv.".to_string()));
}

#[test]
fn media_queries_apply_during_style_computation() {
    let html = r#"<html><head><style>
      #t { color: #000000; font-size: 10px; }
      @media (max-width: 500px) { #t { color: #ff0000; font-size: 12px; } }
      @media (min-width: 600px) { #t { background-color: #00ff00; } }
      @media print { #t { color: #800080 !important; font-size: 40px !important; } }
    </style></head><body><p id="t">x</p></body></html>"#;
    let doc = Document::parse_html(html, None);
    let at = |w: f32| compute_for(&StyleEngine::collect(&doc, w, 800.0), &doc, "t", 1000.0);

    let narrow = at(400.0);
    assert_eq!(narrow.color, Color::rgb(255, 0, 0), "max-width: 500px applies at 400px");
    assert_eq!(narrow.font_size, 12.0);
    assert_eq!(narrow.background, None, "min-width: 600px does not apply at 400px");

    let edge = at(500.0);
    assert_eq!(edge.color, Color::rgb(255, 0, 0), "max-width: 500px still applies at exactly 500px");
    assert_eq!(edge.font_size, 12.0);

    let just_over = at(501.0);
    assert_eq!(just_over.color, Color::rgb(0, 0, 0));
    assert_eq!(just_over.font_size, 10.0);

    let boundary = at(600.0);
    assert_eq!(boundary.background, Some(Color::rgb(0, 255, 0)), "min-width: 600px applies at exactly 600px");

    let wide = at(1000.0);
    assert_eq!(wide.color, Color::rgb(0, 0, 0), "max-width: 500px does not apply at 1000px");
    assert_eq!(wide.font_size, 10.0);
    assert_eq!(wide.background, Some(Color::rgb(0, 255, 0)));

    // the print-only block never applies on screen, not even its !important declarations
    for w in [320.0, 400.0, 500.0, 600.0, 800.0, 1000.0] {
        let s = at(w);
        assert_ne!(s.color, Color::rgb(0x80, 0, 0x80), "@media print must not apply on screen at width {w}");
        assert_ne!(s.font_size, 40.0, "@media print must not apply on screen at width {w}");
    }

    // an empty engine ignores author rules entirely
    let empty = compute_for(&StyleEngine::empty(1000.0, 800.0), &doc, "t", 1000.0);
    assert_eq!(empty.font_size, 16.0);
    assert_eq!(empty.color, Style::root().color);
}

#[test]
fn visibility_white_space_text_align_and_inline_colour() {
    let html = r#"<html><head><style>
      #v { visibility: hidden; }
      #v2 { visibility: hidden; visibility: visible; }
      #pre { white-space: pre; }
      #prewrap { white-space: pre-wrap; }
      #nw { white-space: nowrap; }
      #c { text-align: center; }
      #r { text-align: right; }
      #end { text-align: end; }
      #start { text-align: start; }
      #j { text-align: justify; }
    </style></head><body>
      <p id="v">hidden</p><p id="v2">visible</p><p id="normal">normal</p>
      <p id="pre">a  b</p><p id="prewrap">c  d</p><p id="nw">e  f</p>
      <p id="c">c</p><p id="r">r</p><p id="end">e</p><p id="start">s</p><p id="j">j</p>
      <p id="inline" style="color:#123456">inline</p>
    </body></html>"#;

    // visibility: hidden keeps the box but hides the painting
    let v = style_for(html, "v", 1000.0);
    assert!(!v.visible);
    assert_eq!(v.display, Display::Block, "visibility: hidden still generates a block box");
    assert!(style_for(html, "v2", 1000.0).visible, "a later visibility: visible wins");
    assert!(style_for(html, "normal", 1000.0).visible);

    // white-space
    let pre = style_for(html, "pre", 1000.0);
    assert!(pre.pre && !pre.nowrap);
    let prewrap = style_for(html, "prewrap", 1000.0);
    assert!(prewrap.pre);
    let nw = style_for(html, "nw", 1000.0);
    assert!(nw.nowrap && !nw.pre);
    let normal = style_for(html, "normal", 1000.0);
    assert!(!normal.pre && !normal.nowrap);

    // text-align
    assert_eq!(style_for(html, "c", 1000.0).align, TextAlign::Center);
    assert_eq!(style_for(html, "r", 1000.0).align, TextAlign::Right);
    assert_eq!(style_for(html, "end", 1000.0).align, TextAlign::Right);
    assert_eq!(style_for(html, "start", 1000.0).align, TextAlign::Left);
    assert_eq!(style_for(html, "j", 1000.0).align, TextAlign::Left);
    assert_eq!(normal.align, TextAlign::Left);

    // inline style="" colour
    assert_eq!(style_for(html, "inline", 1000.0).color, Color::rgb(0x12, 0x34, 0x56));
}

// ===========================================================================
// E. Rendering
// ===========================================================================

#[test]
fn render_block_background_pixels() {
    let html = page(
        "div.bar { width: 100px; height: 50px; background-color: #00ff00; }",
        "<div class=\"bar\"></div>",
    );
    let r = render_html(&html, 300, 200);
    assert_eq!(r.width, 300);
    assert_eq!(r.height, 200);
    assert_eq!(r.rgba.len(), 300 * 200 * 4);

    assert_eq!(pixel(&r, 10, 10), GREEN, "inside the green block");
    assert_eq!(pixel(&r, 99, 49), GREEN, "bottom-right corner of the block");
    assert_eq!(pixel(&r, 100, 10), WHITE, "just right of the 100px block");
    assert_eq!(pixel(&r, 150, 10), WHITE, "far right of the viewport");
    assert_eq!(pixel(&r, 10, 50), WHITE, "just below the 50px block");
    assert_eq!(pixel(&r, 10, 60), WHITE);
    assert_eq!(count_pixels(&r, GREEN), 100 * 50, "the green region is exactly 100 x 50 pixels");
    assert!(r.document_height >= 50.0, "document height {} should cover the 50px block", r.document_height);
}

#[test]
fn render_border_box_pixels() {
    let html = page(
        "div.box { width: 100px; height: 50px; background-color: #ff0000; border: 5px solid #0000ff; }",
        "<div class=\"box\"></div>",
    );
    let r = render_html(&html, 300, 200);

    // Border box is 110 x 60 at the origin: blue border rects over the red background.
    assert_eq!(pixel(&r, 2, 2), BLUE, "top-left border corner");
    assert_eq!(pixel(&r, 10, 10), RED, "inside the border, on the background");
    assert_eq!(pixel(&r, 5, 10), RED, "first content pixel right of the 5px left border");
    assert_eq!(pixel(&r, 104, 10), RED, "last content pixel left of the right border");
    assert_eq!(pixel(&r, 107, 30), BLUE, "inside the right border");
    assert_eq!(pixel(&r, 50, 57), BLUE, "inside the bottom border");
    assert_eq!(pixel(&r, 112, 58), WHITE, "outside the 110 x 60 border box");
    assert_eq!(pixel(&r, 115, 10), WHITE, "right of the border box");
    assert_eq!(pixel(&r, 50, 60), WHITE, "below the border box");
    assert_eq!(count_pixels(&r, RED), 100 * 50, "only the 100 x 50 content area stays red");
    assert!(r.document_height >= 60.0, "document height {} should cover the 60px border box", r.document_height);
}

#[test]
fn render_display_none_takes_no_space() {
    let css = "p { margin: 0; height: 20px; background-color: #00ff00; } p.gone { display: none; }";
    let with_hidden = render_html(&page(css, "<p></p><p class=\"gone\">HIDDEN</p><p></p>"), 200, 100);
    let without_hidden = render_html(&page(css, "<p></p><p></p>"), 200, 100);
    let shown = render_html(
        &page(
            "p { margin: 0; height: 20px; background-color: #00ff00; }",
            "<p></p><p class=\"gone\">HIDDEN</p><p></p>",
        ),
        200,
        100,
    );

    // display: none produces no box at all, so the layout equals the page without that element
    assert_eq!(with_hidden.document_height, 40.0, "the hidden paragraph must not consume height");
    assert_eq!(without_hidden.document_height, 40.0);
    assert_eq!(
        with_hidden.display_items, without_hidden.display_items,
        "display: none must not add display items"
    );
    assert_eq!(with_hidden.display_items, 2);

    // the second visible paragraph starts directly after the first at y = 20
    assert_eq!(pixel(&with_hidden, 10, 10), GREEN);
    assert_eq!(pixel(&with_hidden, 10, 30), GREEN);
    assert_eq!(pixel(&with_hidden, 10, 50), WHITE);

    // when the middle paragraph is not hidden it takes a 20px slot and adds a third item
    assert_eq!(shown.document_height, 60.0);
    assert_eq!(shown.display_items, 4, "three paragraph backgrounds plus one text run for HIDDEN");
    assert_eq!(pixel(&shown, 10, 10), GREEN);
    assert_eq!(pixel(&shown, 10, 30), GREEN);
    assert_eq!(pixel(&shown, 10, 50), GREEN);
    assert_eq!(pixel(&shown, 10, 70), WHITE);
}

#[test]
fn render_margin_left_and_auto_margins() {
    let html = page(
        "div.box { width: 200px; height: 40px; margin-left: 100px; background-color: #ff0000; }",
        "<div class=\"box\"></div>",
    );
    let r = render_html(&html, 400, 100);
    assert_eq!(pixel(&r, 10, 10), WHITE, "left of the offset block");
    assert_eq!(pixel(&r, 95, 10), WHITE);
    assert_eq!(pixel(&r, 110, 10), RED);
    assert_eq!(pixel(&r, 299, 39), RED);
    assert_eq!(pixel(&r, 300, 10), WHITE);
    assert_eq!(count_pixels(&r, RED), 200 * 40);

    // `margin: 0 auto` does not centre: auto becomes 0 and the block stays at the left edge
    let auto = render_html(
        &page(
            "div.box { width: 100px; height: 20px; margin: 0 auto; background-color: #ff0000; }",
            "<div class=\"box\"></div>",
        ),
        400,
        100,
    );
    assert_eq!(pixel(&auto, 10, 10), RED);
    assert_eq!(pixel(&auto, 150, 10), WHITE);
    assert_eq!(pixel(&auto, 200, 10), WHITE);
    assert_eq!(count_pixels(&auto, RED), 100 * 20);
}

#[test]
fn render_block_form_controls_pixels() {
    let css = "input, button, select, textarea { display: block; margin: 0; color: #000000; } \
               input { background-color: #ff0000; } \
               button { background-color: #00ff00; } \
               select { background-color: #0000ff; } \
               textarea { background-color: #ffff00; }";
    let body = "<input value=\"BLOCK INPUT\">\
                <button>BUTTON</button>\
                <select><option>SELECTED</option><option>OTHER</option></select>\
                <textarea>TEXTAREA</textarea>";
    let r = render_html(&page(css, body), 400, 200);
    let yellow: [u8; 4] = [255, 255, 0, 255];

    // display:block replaced controls keep their intrinsic width/height and
    // stack vertically instead of falling through to empty block containers.
    let boxes: [(&str, u32, u32, u32, u32, [u8; 4]); 4] = [
        ("input", 0, 0, 170, 24, RED),
        ("button", 0, 24, 84, 26, GREEN),
        ("select", 0, 50, 120, 24, BLUE),
        ("textarea", 0, 74, 180, 60, yellow),
    ];
    for (name, x, y, w, h, bg) in boxes {
        assert_eq!(
            pixel(&r, x + 1, y + 1),
            bg,
            "{name}: top-left of the control background"
        );
        assert_eq!(
            pixel(&r, x + w - 1, y + h - 1),
            bg,
            "{name}: bottom-right of the control background"
        );
        let mut has_ink = false;
        for yy in y..y + h {
            for xx in x..x + w {
                if pixel(&r, xx, yy) != bg {
                    has_ink = true;
                }
            }
        }
        assert!(has_ink, "{name}: control text/caret must be painted inside its box");
    }

    assert_eq!(pixel(&r, 170, 5), WHITE, "right of the auto-width input");
    assert_eq!(pixel(&r, 84, 30), WHITE, "right of the auto-width button");
    assert_eq!(pixel(&r, 120, 55), WHITE, "right of the auto-width select");
    assert_eq!(pixel(&r, 180, 100), WHITE, "right of the auto-width textarea");
    assert_eq!(pixel(&r, 10, 134), WHITE, "below the stacked block controls");
    assert!(
        r.document_height >= 134.0,
        "document height {} should cover all four controls",
        r.document_height
    );
}

#[test]
fn render_inline_block_boxes_sit_side_by_side() {
    let html = page(
        "span.box { display: inline-block; width: 80px; height: 30px; background-color: #ff0000; }",
        "<span class=\"box\"></span><span class=\"box\"></span>",
    );
    let r = render_html(&html, 300, 120);

    // two 80px inline-blocks without whitespace between them: x = 0..80 and x = 80..160
    assert_eq!(pixel(&r, 10, 10), RED, "first box");
    assert_eq!(pixel(&r, 79, 29), RED, "first box bottom-right");
    assert_eq!(pixel(&r, 90, 10), RED, "second box");
    assert_eq!(pixel(&r, 10, 50), WHITE, "below the 30px boxes");
    assert_eq!(pixel(&r, 10, 35), WHITE);
    assert_eq!(pixel(&r, 170, 10), WHITE, "right of both boxes");
    assert_eq!(count_pixels(&r, RED), 80 * 30 * 2, "both boxes are 80 x 30 and no taller");
    assert!(r.document_height >= 30.0, "document height {}", r.document_height);
}

#[test]
fn render_text_align_center_shifts_inline_block() {
    let box_css = "span.box { display: inline-block; width: 100px; height: 30px; background-color: #ff0000; }";
    let centered = render_html(
        &page(
            &format!("div.strip {{ text-align: center; }} {box_css}"),
            "<div class=\"strip\"><span class=\"box\"></span></div>",
        ),
        400,
        100,
    );
    let left = render_html(&page(box_css, "<div><span class=\"box\"></span></div>"), 400, 100);

    // a 100px box centred inside the 400px wide div starts at x = (400 - 100) / 2 = 150
    assert_eq!(first_pixel_in_row(&centered, 10, RED), Some(150), "centred 100px box in a 400px line starts at x = 150");
    assert_eq!(first_pixel_in_row(&left, 10, RED), Some(0), "without text-align: center the box starts at x = 0");
    assert_eq!(pixel(&centered, 10, 10), WHITE);
    assert_eq!(pixel(&centered, 149, 10), WHITE);
    assert_eq!(pixel(&centered, 150, 10), RED);
    assert_eq!(pixel(&centered, 249, 10), RED);
    assert_eq!(pixel(&centered, 250, 10), WHITE);
    assert_eq!(count_pixels(&centered, RED), 100 * 30, "the box keeps its 100 x 30 size");
}

#[test]
fn render_css_demo_fixture_applies_linked_stylesheet() {
    let path = fixture("css.html");
    let r = render_file(&path, &opts()).unwrap_or_else(|e| panic!("render {}: {e}", path.display()));

    assert_eq!(&r.png[..8], b"\x89PNG\r\n\x1a\n", "PNG signature");
    assert_eq!((r.width, r.height), (1000, 760));
    assert_eq!(r.title, "CSS Engine Demo");

    let non_white = r
        .rgba
        .chunks_exact(4)
        .filter(|px| px[0] < 250 || px[1] < 250 || px[2] < 250)
        .count();
    assert!(non_white > 5_000, "expected a richly painted page, got {non_white} non-white pixels");

    // links resolve against the document's file URL
    assert!(
        r.links.iter().any(|l| l.url.starts_with("file:") && l.url.ends_with("/assets/theme.css")),
        "expected a resolved link to theme.css, got {:?}",
        r.links.iter().map(|l| l.url.as_str()).collect::<Vec<_>>()
    );
    assert!(
        r.links.iter().any(|l| l.url.starts_with("file:") && l.url.ends_with("/simple.html")),
        "expected a resolved link to simple.html, got {:?}",
        r.links.iter().map(|l| l.url.as_str()).collect::<Vec<_>>()
    );
    for link in &r.links {
        assert!(link.w > 0.0 && link.h > 0.0, "empty link rect: {link:?}");
    }

    // the linked assets/theme.css painted the .banner element burlywood (#deb887)
    let burlywood = [222, 184, 135, 255];
    let banner_pixels = count_pixels(&r, burlywood);
    assert!(
        banner_pixels > 500,
        "expected the linked theme.css banner background (#deb887), found only {banner_pixels} burlywood pixels"
    );

    // Rendering the same HTML with the <link> removed leaves no stylesheet at all,
    // so no pixel may have the banner colour: no other rule in the page paints it.
    let html = include_str!("pages/css.html");
    let stripped = html.replace("<link rel=\"stylesheet\" href=\"assets/theme.css\">", "");
    assert_ne!(stripped, html, "the fixture must contain the exact <link> tag for this test to strip");
    let without = render_source(&stripped, None, &opts()).expect("render without the linked stylesheet");
    assert_eq!((without.width, without.height), (1000, 760));
    assert_eq!(without.title, "CSS Engine Demo");
    assert_eq!(
        count_pixels(&without, burlywood),
        0,
        "no rule other than the linked theme.css banner may paint #deb887"
    );
    let non_white_without = without
        .rgba
        .chunks_exact(4)
        .filter(|px| px[0] < 250 || px[1] < 250 || px[2] < 250)
        .count();
    assert!(
        non_white_without > 5_000,
        "the inline stylesheet alone should still paint a styled page, got {non_white_without} non-white pixels"
    );
}

#[test]
fn render_simple_fixture_still_works() {
    let path = fixture("simple.html");
    let r = render_file(&path, &opts()).unwrap_or_else(|e| panic!("render {}: {e}", path.display()));
    assert_eq!(&r.png[..8], b"\x89PNG\r\n\x1a\n", "PNG signature");
    assert_eq!((r.width, r.height), (1000, 760));
    assert_eq!(r.title, "Lean Engine - Simple");
    assert!(r.display_items > 20, "expected many display items, got {}", r.display_items);
    assert!(r.document_height > 300.0, "document height {}", r.document_height);
    let non_white = r
        .rgba
        .chunks_exact(4)
        .filter(|px| px[0] < 250 || px[1] < 250 || px[2] < 250)
        .count();
    assert!(non_white > 5_000, "expected visible text pixels, got {non_white}");
}

#[test]
fn selector_list_keeps_comma_separated_alternatives_inside_functional_pseudos() {
    // Regression: Function tokens imply an opening parenthesis, so a comma inside
    // :is()/:where()/:not() must not split the outer selector list.
    let list = parse_selector_list(&tokenize("p:is(.lead, .deep)"));
    assert_eq!(list.len(), 1, "the comma belongs to :is(), not to the outer selector list");
    assert_eq!(specificity(&list[0]), Specificity(0, 1, 1));

    let doc = selector_doc();
    let p1 = must_id(&doc, "p1");
    let nested = must_id(&doc, "nested");
    assert!(matches(&list[0], &p1));
    assert!(matches(&list[0], &nested));

    let list = parse_selector_list(&tokenize(":is(.a, #x)"));
    assert_eq!(specificity(&list[0]), Specificity(1, 0, 0), ":is() takes its most specific argument");
}
