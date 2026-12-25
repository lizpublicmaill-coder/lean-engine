//! Integration tests for the M3 JavaScript layer: script discovery and error
//! handling, DOM mutation rendered to pixels and text, events, the virtual
//! timer clock, storage, fetch and the `tests/pages/js.html` fixture.

use std::path::PathBuf;

use lean_engine::dom::Document;
use lean_engine::js::{run_document, ScriptOutput};
use lean_engine::{render_file, render_source, RenderOptions, Rendered};
use url::Url;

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

fn lines(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

fn pairs(items: &[(&str, &str)]) -> Vec<(String, String)> {
    items
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

/// A minimal HTML document with the given inline head style and body markup.
fn page_with(style: &str, body: &str) -> String {
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>JS Test</title><style>html,body{{margin:0}}{style}</style></head><body>{body}</body></html>"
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

/// Render a body fragment (no base URL) with a margin reset.
fn render_body(body: &str) -> Rendered {
    render_html(&page_with("", body), 800, 600)
}

/// Render a body fragment with extra CSS in the head (no base URL).
fn render_styled(style: &str, body: &str) -> Rendered {
    render_html(&page_with(style, body), 800, 600)
}

/// Render a document fragment with a base URL (no network resources are used).
fn render_at(html: &str, url: &str) -> Rendered {
    render_source(
        html,
        Some(Url::parse(url).expect("valid test URL")),
        &opts(),
    )
    .expect("render_source should succeed")
}

fn run(html: &str) -> ScriptOutput {
    run_document(&Document::parse_html(html, None))
}

/// Run the scripts of a body fragment without rendering.
fn run_body(body: &str) -> ScriptOutput {
    run(&page_with("", body))
}

fn render_fixture(name: &str) -> Rendered {
    let path = fixture(name);
    render_file(&path, &opts()).unwrap_or_else(|e| panic!("render {}: {e}", path.display()))
}

/// Number of opaque viewport pixels that are exactly `rgb`.
fn count_color(r: &Rendered, rgb: [u8; 3]) -> usize {
    assert_eq!(
        r.rgba.len(),
        (r.width as usize) * (r.height as usize) * 4,
        "unexpected rgba buffer size"
    );
    r.rgba
        .chunks_exact(4)
        .filter(|px| px[3] == 255 && px[0] == rgb[0] && px[1] == rgb[1] && px[2] == rgb[2])
        .count()
}

const GREEN: [u8; 3] = [0, 255, 0];
const ORANGE: [u8; 3] = [255, 136, 0];
const BLUE: [u8; 3] = [0, 0, 255];
const MAGENTA: [u8; 3] = [255, 0, 255];

/// Create a unique temporary directory for tests that need real files.
fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lean_engine_js_{}_{}", std::process::id(), tag));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

// ---------------------------------------------------------------------------
// A. Execution, ordering and error handling
// ---------------------------------------------------------------------------

#[test]
fn inline_script_runs_and_console_is_captured() {
    let r = render_body(
        r#"<div id="out">static text</div>
<script>
  console.log('hello', 42);
  console.info('two', 'args');
  console.debug('value=' + (1 + 2));
  console.warn('careful');
  console.error('bad', true, null, { x: 1 });
  document.getElementById('out').textContent = 'set by js';
</script>"#,
    );
    assert_eq!(r.scripts_run, 1);
    assert!(
        r.js_errors.is_empty(),
        "unexpected errors: {:?}",
        r.js_errors
    );
    assert_eq!(
        r.console_output,
        lines(&[
            "log: hello 42",
            "info: two args",
            "debug: value=3",
            "warn: careful",
            "error: bad true null {\"x\":1}",
        ])
    );
    assert!(r.text.contains("set by js"), "text: {}", r.text);
    assert!(!r.text.contains("static text"), "text: {}", r.text);
}

#[test]
fn scripts_run_in_document_order_and_share_globals() {
    let out = run_body(
        r#"<script>
  console.log('one');
  window.__order = ['first'];
</script>
<div id="between">between</div>
<script>
  window.__order.push('second');
  console.log('two ' + window.__order.join(','));
</script>
<script>
  console.log('three ' + (self === window) + ' ' + (top === window) + ' ' + (parent === window) + ' ' + (typeof window.__order));
</script>"#,
    );
    assert_eq!(out.scripts_run, 3);
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    assert_eq!(
        out.console,
        lines(&[
            "log: one",
            "log: two first,second",
            "log: three true true true object",
        ])
    );
}

#[test]
fn non_executable_scripts_are_skipped() {
    let r = render_body(
        r#"<script type="application/json">{"not":"executed"}</script>
<script type="module">console.log('module must not run');</script>
<script type="text/template">console.log('template must not run');</script>
<script type="importmap">{"imports":{}}</script>
<script nomodule>console.log('nomodule must not run');</script>
<script type=" text/javascript ">console.log('normal ran');</script>
<script type="application/javascript">console.log('application js ran');</script>
<script type="application/ecmascript">console.log('ecmascript ran');</script>
<script type="text/ecmascript">console.log('text ecmascript ran');</script>
<script type="">console.log('empty type ran');</script>"#,
    );
    assert_eq!(
        r.scripts_run, 5,
        "only the five accepted MIME types execute"
    );
    assert!(r.js_errors.is_empty(), "{:?}", r.js_errors);
    assert_eq!(
        r.console_output,
        lines(&[
            "log: normal ran",
            "log: application js ran",
            "log: ecmascript ran",
            "log: text ecmascript ran",
            "log: empty type ran",
        ])
    );
    for skipped in [
        "module must not run",
        "template must not run",
        "nomodule must not run",
        "not\":\"executed",
    ] {
        assert!(
            !r.console_output.iter().any(|l| l.contains(skipped)),
            "skipped script ran: {skipped:?} in {:?}",
            r.console_output
        );
    }
}

#[test]
fn throwing_and_syntax_error_scripts_are_recorded_and_later_scripts_still_run() {
    let r = render_body(
        r#"<script>
  console.log('before');
  missingFunction();
  console.log('unreachable');
</script>
<script>
  var = ;
</script>
<script>
  console.log('after ' + typeof missingFunction);
</script>"#,
    );
    assert_eq!(r.scripts_run, 3, "a throwing script is still counted");
    assert_eq!(r.js_errors.len(), 2, "errors: {:?}", r.js_errors);
    let first = &r.js_errors[0];
    assert!(first.contains("script #1"), "first error: {first}");
    assert!(first.contains("ReferenceError"), "first error: {first}");
    assert!(first.contains("missingFunction"), "first error: {first}");
    let second = &r.js_errors[1];
    assert!(second.contains("script #2"), "second error: {second}");
    assert!(second.contains("SyntaxError"), "second error: {second}");
    assert_eq!(
        r.console_output,
        lines(&["log: before", "log: after undefined"])
    );
    assert!(
        !r.console_output.iter().any(|l| l.contains("unreachable")),
        "code after the throw must not run: {:?}",
        r.console_output
    );
}

#[test]
fn external_script_runs_and_missing_external_is_reported() {
    let dir = temp_dir("external");
    std::fs::write(
        dir.join("ext.js"),
        "console.log('external ran');\ndocument.getElementById('out').textContent = 'external wrote this';\n",
    )
    .unwrap();
    let html = "<!doctype html><html><head><title>Ext</title></head><body>\
        <div id=\"out\">none</div>\
        <script src=\"ext.js\"></script>\
        <script src=\"missing.js\"></script>\
        <script>console.log('inline after missing');</script>\
        </body></html>";
    std::fs::write(dir.join("page.html"), html).unwrap();

    let r = render_file(&dir.join("page.html"), &opts()).expect("render temp page");
    assert_eq!(
        r.scripts_run, 2,
        "external script plus inline; missing external is not counted"
    );
    assert_eq!(r.js_errors.len(), 1, "errors: {:?}", r.js_errors);
    let err = &r.js_errors[0];
    assert!(err.contains("script"), "error: {err}");
    assert!(err.contains("missing.js"), "error: {err}");
    assert_eq!(
        r.console_output,
        lines(&["log: external ran", "log: inline after missing"])
    );
    assert!(r.text.contains("external wrote this"), "text: {}", r.text);
    assert!(
        !r.text.contains("external ran"),
        "external script text leaked: {}",
        r.text
    );
    let _ = std::fs::remove_dir_all(&dir);

    // Without a base URL a relative script src cannot be resolved: it is recorded, not counted, not fatal.
    let r = render_body(
        r#"<script src="relative.js"></script><script>console.log('ran after bad src');</script>"#,
    );
    assert_eq!(r.scripts_run, 1);
    assert_eq!(r.js_errors.len(), 1, "errors: {:?}", r.js_errors);
    assert!(
        r.js_errors[0].contains("relative.js"),
        "error: {}",
        r.js_errors[0]
    );
    assert_eq!(r.console_output, lines(&["log: ran after bad src"]));
}

#[test]
fn script_source_text_never_appears_in_rendered_text() {
    let r = render_body(
        r#"<p>visible paragraph</p>
<script>
  var secretInlineToken = 'INLINE_SCRIPT_SECRET_TOKEN';
  console.log('script source hidden');
</script>"#,
    );
    assert_eq!(r.scripts_run, 1);
    assert!(r.js_errors.is_empty(), "{:?}", r.js_errors);
    assert!(r.text.contains("visible paragraph"), "text: {}", r.text);
    assert!(
        !r.text.contains("INLINE_SCRIPT_SECRET_TOKEN"),
        "inline script text leaked: {}",
        r.text
    );
    assert!(
        !r.text.contains("var secretInlineToken"),
        "inline script text leaked: {}",
        r.text
    );
    assert_eq!(r.console_output, lines(&["log: script source hidden"]));

    let fixture_r = render_fixture("js.html");
    for secret in [
        "demo.theme",
        "demo.session",
        "actionResult",
        "response.json",
        "app.js loaded",
        "inline head ran",
        "window.__inlineHead",
        "NOMODULE MUST NOT RUN",
        "not\":\"executed",
        "fetch status=",
    ] {
        assert!(
            !fixture_r.text.contains(secret),
            "script source text {secret:?} leaked into rendered text: {}",
            fixture_r.text
        );
    }
}

#[test]
fn document_title_set_by_script_is_rendered() {
    let html = "<!doctype html><html><head><title>Before</title></head><body><p>text</p>\
                <script>document.title = 'Changed By JS';</script></body></html>";
    let r = render_html(html, 800, 600);
    assert_eq!(r.scripts_run, 1);
    assert!(r.js_errors.is_empty(), "{:?}", r.js_errors);
    assert_eq!(r.title, "Changed By JS");
    assert!(r.text.contains("text"), "text: {}", r.text);

    // Setting document.title when the document has no <title> creates one in <head>.
    let html = "<!doctype html><html><head><style>html,body{margin:0}</style></head><body><p>no title yet</p>\
                <script>document.title = 'Created By JS';</script></body></html>";
    let r = render_html(html, 800, 600);
    assert_eq!(r.scripts_run, 1);
    assert!(r.js_errors.is_empty(), "{:?}", r.js_errors);
    assert_eq!(r.title, "Created By JS");
    assert!(r.text.contains("no title yet"), "text: {}", r.text);
}

// ---------------------------------------------------------------------------
// B. DOM manipulation and rendering
// ---------------------------------------------------------------------------

#[test]
fn create_element_text_node_and_append_are_rendered() {
    let r = render_body(
        r#"<div id="app">placeholder</div>
<script>
  var app = document.getElementById('app');
  app.textContent = '';
  var heading = document.createElement('h2');
  heading.id = 'created-heading';
  heading.textContent = 'Created Heading';
  app.appendChild(heading);
  var p = document.createElement('p');
  p.appendChild(document.createTextNode('First '));
  p.appendChild(document.createTextNode('Second'));
  app.appendChild(p);
  var comment = document.createComment('hidden comment text');
  app.appendChild(comment);
  console.log('heading=' + document.getElementById('created-heading').tagName + ' children=' + app.children.length);
</script>"#,
    );
    assert!(r.js_errors.is_empty(), "{:?}", r.js_errors);
    assert_eq!(r.scripts_run, 1);
    assert!(r.text.contains("Created Heading"), "text: {}", r.text);
    assert!(r.text.contains("First Second"), "text: {}", r.text);
    assert!(
        !r.text.contains("placeholder"),
        "textContent should remove old children: {}",
        r.text
    );
    assert!(
        !r.text.contains("hidden comment text"),
        "comments are not text: {}",
        r.text
    );
    assert_eq!(r.console_output, lines(&["log: heading=H2 children=2"]));
}

#[test]
fn inner_html_and_text_content_replace_dom_content() {
    let r = render_body(
        r#"<div id="box"><span>old child</span></div>
<script>
  var box = document.getElementById('box');
  box.innerHTML = '<p class="a">Alpha <b>Bold</b></p><p class="b">Beta</p>';
  console.log('count=' + box.children.length + ' first=' + box.querySelector('.a').textContent);
  console.log('html=' + box.innerHTML);
  var second = box.children[1];
  second.textContent = 'Gamma';
  console.log('after=' + box.textContent);
  console.log('second=' + second.innerHTML);
</script>"#,
    );
    assert!(r.js_errors.is_empty(), "{:?}", r.js_errors);
    assert_eq!(r.scripts_run, 1);
    assert!(r.text.contains("Alpha Bold"), "text: {}", r.text);
    assert!(r.text.contains("Gamma"), "text: {}", r.text);
    assert!(
        !r.text.contains("Beta"),
        "textContent should replace children: {}",
        r.text
    );
    assert!(
        !r.text.contains("old child"),
        "innerHTML should replace old children: {}",
        r.text
    );
    assert_eq!(
        r.console_output,
        lines(&[
            "log: count=2 first=Alpha Bold",
            "log: html=<p class=\"a\">Alpha <b>Bold</b></p><p class=\"b\">Beta</p>",
            "log: after=Alpha BoldGamma",
            "log: second=Gamma",
        ])
    );

    // Setting innerHTML on <body> replaces the whole page content.
    let r = render_body(
        r#"<p id="old">Old content here</p>
<script>
  document.body.innerHTML = '<h2 id="fresh">Fresh body heading</h2><p>Fresh paragraph text</p>';
  console.log('old=' + (document.getElementById('old') === null) + ' fresh=' + document.getElementById('fresh').textContent + ' count=' + document.body.children.length);
</script>"#,
    );
    assert!(r.js_errors.is_empty(), "{:?}", r.js_errors);
    assert_eq!(r.scripts_run, 1);
    assert!(r.text.contains("Fresh body heading"), "text: {}", r.text);
    assert!(r.text.contains("Fresh paragraph text"), "text: {}", r.text);
    assert!(!r.text.contains("Old content here"), "text: {}", r.text);
    assert_eq!(
        r.console_output,
        lines(&["log: old=true fresh=Fresh body heading count=2"])
    );
}

#[test]
fn insert_before_remove_child_replace_child_and_clone_node() {
    let r = render_body(
        r##"<ul id="list"><li id="one">One</li><li id="three">Three</li></ul>
<script>
  var list = document.getElementById('list');
  var two = document.createElement('li');
  two.id = 'two';
  two.textContent = 'Two';
  list.insertBefore(two, document.getElementById('three'));
  var zero = document.createElement('li');
  zero.textContent = 'Zero';
  list.replaceChild(zero, document.getElementById('one'));
  list.removeChild(document.getElementById('three'));
  var clone = two.cloneNode(true);
  clone.id = 'two-clone';
  clone.textContent = 'Two clone';
  list.appendChild(clone);
  var shallow = list.cloneNode(false);
  console.log('shallow-before=' + shallow.tagName + ':' + shallow.children.length + ' deep=' + list.children.length + ' id=' + list.id);
  shallow.id = 'list-copy';
  var extra = document.createElement('li');
  extra.textContent = 'Copied';
  shallow.appendChild(extra);
  document.body.appendChild(shallow);
  console.log('list=' + list.textContent);
  console.log('copy=' + document.getElementById('list-copy').textContent);
  console.log('contains=' + list.contains(two) + ' ' + list.contains(shallow) + ' ' + document.body.contains(shallow));
</script>"##,
    );
    assert!(r.js_errors.is_empty(), "{:?}", r.js_errors);
    assert_eq!(r.scripts_run, 1);
    assert_eq!(
        r.console_output,
        lines(&[
            "log: shallow-before=UL:0 deep=3 id=list",
            "log: list=ZeroTwoTwo clone",
            "log: copy=Copied",
            "log: contains=true false true",
        ])
    );
    assert!(r.text.contains("Zero"), "text: {}", r.text);
    assert!(r.text.contains("Two clone"), "text: {}", r.text);
    assert!(r.text.contains("Copied"), "text: {}", r.text);
    assert!(
        !r.text.contains("One"),
        "replaced child should not render: {}",
        r.text
    );
    assert!(
        !r.text.contains("Three"),
        "removed child should not render: {}",
        r.text
    );
}

#[test]
fn class_list_and_stylesheet_rules_are_painted() {
    let r = render_styled(
        "#box1, #box2 { width: 240px; height: 50px; background-color: #ffffff; } \
         #box1.painted { background-color: #00ff00; } \
         #box2.custom { background-color: #ff8800; }",
        r#"<div id="box1"></div>
<div id="box2" class="base"></div>
<script>
  var b1 = document.getElementById('box1');
  var b2 = document.getElementById('box2');
  console.log('initial=' + b1.classList.contains('painted'));
  console.log('toggle=' + b1.classList.toggle('painted') + ' ' + b1.classList.contains('painted'));
  b1.classList.add('extra');
  b1.classList.remove('extra');
  console.log('final=' + b1.className + ' len=' + b2.classList.length + ' item0=' + b2.classList.item(0));
  console.log('toggle-force=' + b2.classList.toggle('custom', true) + ' ' + b2.className);
  console.log('contains=' + b2.classList.contains('custom') + ' ' + b2.classList.contains('painted'));
</script>"#,
    );
    assert!(r.js_errors.is_empty(), "{:?}", r.js_errors);
    assert_eq!(r.scripts_run, 1);
    assert_eq!(
        r.console_output,
        lines(&[
            "log: initial=false",
            "log: toggle=true true",
            "log: final=painted len=1 item0=base",
            "log: toggle-force=true base custom",
            "log: contains=true false",
        ])
    );
    let green = count_color(&r, GREEN);
    let orange = count_color(&r, ORANGE);
    assert!(
        green >= 240 * 40,
        "expected the class-painted #00ff00 box, got {green} green pixels"
    );
    assert!(
        orange >= 240 * 40,
        "expected the class-painted #ff8800 box, got {orange} orange pixels"
    );
}

#[test]
fn style_properties_write_inline_css_and_are_painted() {
    let r = render_styled(
        "#a, #b { width: 150px; height: 40px; } \
         #a { background-color: #ffffff; } \
         #b { background-color: #eeeeee; }",
        r##"<div id="a"></div>
<div id="b"></div>
<script>
  var a = document.getElementById('a');
  a.style.backgroundColor = '#0000ff';
  a.style.height = 64;
  a.style.width = '300px';
  a.style.opacity = 1;
  console.log('bg=' + a.style.backgroundColor);
  console.log('h=' + a.style.height + ' w=' + a.style.width + ' o=' + a.style.opacity);
  console.log('attr=' + a.getAttribute('style'));
  var b = document.getElementById('b');
  b.setAttribute('style', 'background-color: #ff00ff; height: 30px;');
  console.log('b=' + b.style.getPropertyValue('background-color') + ' h=' + b.style.height + ' w=' + b.style.width);
  console.log('cssText=' + b.style.cssText);
</script>"##,
    );
    assert!(r.js_errors.is_empty(), "{:?}", r.js_errors);
    assert_eq!(r.scripts_run, 1);
    assert_eq!(r.console_output.len(), 5, "{:?}", r.console_output);
    assert_eq!(r.console_output[0], "log: bg=#0000ff");
    assert_eq!(r.console_output[1], "log: h=64px w=300px o=1");
    let attr = &r.console_output[2];
    assert!(attr.starts_with("log: attr="), "{attr}");
    assert!(attr.contains("background-color: #0000ff"), "{attr}");
    assert!(attr.contains("height: 64px"), "{attr}");
    assert!(attr.contains("width: 300px"), "{attr}");
    assert_eq!(r.console_output[3], "log: b=#ff00ff h=30px w=");
    let css_text = &r.console_output[4];
    assert!(css_text.starts_with("log: cssText="), "{css_text}");
    assert!(css_text.contains("background-color: #ff00ff"), "{css_text}");
    assert!(css_text.contains("height: 30px"), "{css_text}");

    let blue = count_color(&r, BLUE);
    let magenta = count_color(&r, MAGENTA);
    assert!(
        blue >= 300 * 60,
        "expected the 300x64 blue box, got {blue} blue pixels"
    );
    assert!(
        magenta >= 150 * 28,
        "expected the 150x30 magenta box, got {magenta} magenta pixels"
    );
}

#[test]
fn query_selector_matches_closest_attributes_and_dataset() {
    let r = render_body(
        r#"<div id="root">
  <ul id="menu" class="list main" data-kind="nav">
    <li class="item first" data-kind="a"><span class="label">One</span></li>
    <li class="item" data-kind="b"><span class="label special">Two</span></li>
    <li class="item last" data-kind="c"><span class="label">Three</span></li>
  </ul>
</div>
<p class="item outside">Outside item</p>
<script>
  var root = document.getElementById('root');
  console.log('counts=' + root.querySelectorAll('.item').length + ',' + document.getElementsByClassName('label').length + ',' + root.getElementsByTagName('li').length + ',' + root.getElementsByTagName('*').length);
  console.log('first=' + root.querySelector('.item.first .label').textContent);
  console.log('special=' + root.querySelector('span.special').textContent);
  var two = root.querySelectorAll('.item')[1];
  console.log('matches=' + two.matches('.item') + ' ' + two.matches('.first') + ' ' + two.querySelector('.label').matches('.special'));
  console.log('closest=' + two.closest('ul').id + ' ' + two.closest('#root').id + ' ' + (two.closest('.missing') === null));
  console.log('datas=' + root.querySelector('.item').dataset.kind + ',' + root.querySelectorAll('.item')[2].getAttribute('data-kind'));
  root.querySelector('.item').dataset.state = 'ready';
  console.log('dataset-set=' + root.querySelector('.item').getAttribute('data-state') + ' ' + root.querySelector('.item').dataset.state);
  console.log('items=' + Array.prototype.map.call(root.querySelectorAll('.item'), function (el) { return el.textContent; }).join('|'));
  console.log('missing=' + document.getElementById('nope') + ' ' + root.querySelector('.nope') + ' ' + document.querySelector('.outside').textContent);

  var menu = document.getElementById('menu');
  console.log('attr=' + menu.getAttribute('CLASS') + ' has=' + menu.hasAttribute('missing') + ' ' + menu.hasAttribute('data-x'));
  menu.setAttribute('Data-Role', 'nav');
  console.log('set=' + menu.getAttribute('data-role') + ' ' + menu.hasAttribute('data-role'));
  menu.removeAttribute('class');
  console.log('removed=' + menu.hasAttribute('class') + ' ' + menu.getAttribute('class'));
  menu.hidden = true;
  console.log('hidden=' + menu.hidden + ' ' + menu.hasAttribute('hidden'));
  menu.hidden = false;
  console.log('unhidden=' + menu.hidden + ' ' + menu.hasAttribute('hidden'));
</script>"#,
    );
    assert!(r.js_errors.is_empty(), "{:?}", r.js_errors);
    assert_eq!(r.scripts_run, 1);
    assert_eq!(
        r.console_output,
        lines(&[
            "log: counts=3,3,3,7",
            "log: first=One",
            "log: special=Two",
            "log: matches=true false true",
            "log: closest=menu root true",
            "log: datas=a,c",
            "log: dataset-set=ready ready",
            "log: items=One|Two|Three",
            "log: missing=null null Outside item",
            "log: attr=list main has=false false",
            "log: set=nav true",
            "log: removed=false null",
            "log: hidden=true true",
            "log: unhidden=false false",
        ])
    );
}

// ---------------------------------------------------------------------------
// C. Events
// ---------------------------------------------------------------------------

#[test]
fn click_listener_mutates_dom_and_mutation_is_painted() {
    let r = render_styled(
        "#box { width: 200px; height: 60px; background-color: #ffffff; }",
        r##"<div id="panel"><div id="box"></div><span id="msg">initial</span></div>
<script>
  var panel = document.getElementById('panel');
  var box = document.getElementById('box');
  var msg = document.getElementById('msg');
  var btn = document.createElement('button');
  btn.id = 'go';
  btn.textContent = 'Go';
  panel.appendChild(btn);
  var clicks = 0;
  btn.addEventListener('click', function (e) {
    clicks++;
    msg.textContent = 'clicked ' + clicks;
    box.style.backgroundColor = '#00ff00';
    e.currentTarget.setAttribute('data-clicks', String(clicks));
  });
  btn.dispatchEvent(new Event('click', { bubbles: true }));
  console.log('after1=' + msg.textContent);
  btn.dispatchEvent(new Event('click', { bubbles: false }));
  console.log('after2=' + msg.textContent + ' attr=' + btn.getAttribute('data-clicks'));
</script>"##,
    );
    assert!(r.js_errors.is_empty(), "{:?}", r.js_errors);
    assert_eq!(r.scripts_run, 1);
    assert!(r.text.contains("clicked 2"), "text: {}", r.text);
    assert!(!r.text.contains("initial"), "text: {}", r.text);
    let green = count_color(&r, GREEN);
    assert!(
        green >= 200 * 55,
        "expected the listener-styled green box, got {green} green pixels"
    );
    assert_eq!(
        r.console_output,
        lines(&["log: after1=clicked 1", "log: after2=clicked 2 attr=2"])
    );
}

#[test]
fn event_propagation_order_capture_target_bubble_and_prevent_default() {
    let r = render_body(
        r#"<div id="outer"><div id="inner"><span id="leaf">leaf</span></div></div>
<script>
  var outer = document.getElementById('outer');
  var inner = document.getElementById('inner');
  var leaf = document.getElementById('leaf');
  var seq = [];
  outer.addEventListener('click', function () { seq.push('outer-capture'); }, true);
  outer.addEventListener('click', function () { seq.push('outer-bubble'); });
  inner.addEventListener('click', function () { seq.push('inner-capture'); }, { capture: true });
  inner.addEventListener('click', function () { seq.push('inner-bubble'); });
  leaf.addEventListener('click', function (e) {
    seq.push('leaf-target');
    console.log('target=' + e.target.id + ' current=' + e.currentTarget.id);
    e.preventDefault();
  });
  window.addEventListener('click', function () { seq.push('window-bubble'); });
  var ev = new Event('click', { bubbles: true, cancelable: true });
  leaf.dispatchEvent(ev);
  console.log('seq=' + seq.join(','));
  console.log('meta=' + ev.target.id + ' bubbles=' + ev.bubbles + ' cancelable=' + ev.cancelable + ' trusted=' + ev.isTrusted + ' prevented=' + ev.defaultPrevented);
  seq.length = 0;
  var plain = new Event('click');
  leaf.dispatchEvent(plain);
  console.log('nobubble=' + seq.join(',') + ' prevented=' + plain.defaultPrevented + ' cancelable=' + plain.cancelable);
</script>"#,
    );
    assert!(r.js_errors.is_empty(), "{:?}", r.js_errors);
    assert_eq!(r.scripts_run, 1);
    assert_eq!(
        r.console_output,
        lines(&[
            "log: target=leaf current=leaf",
            "log: seq=outer-capture,inner-capture,leaf-target,inner-bubble,outer-bubble,window-bubble",
            "log: meta=leaf bubbles=true cancelable=true trusted=false prevented=true",
            "log: target=leaf current=leaf",
            "log: nobubble=outer-capture,inner-capture,leaf-target prevented=false cancelable=false",
        ])
    );
}

#[test]
fn add_event_listener_once_remove_and_duplicate_registration() {
    let out = run_body(
        r#"<button id="b">B</button>
<script>
  var b = document.getElementById('b');
  var onceCount = 0;
  var removedCount = 0;
  function removedHandler() { removedCount++; }
  b.addEventListener('ping', function () { onceCount++; console.log('once fired'); }, { once: true });
  b.addEventListener('ping', removedHandler);
  b.removeEventListener('ping', removedHandler);
  b.dispatchEvent(new Event('ping'));
  b.dispatchEvent(new Event('ping'));
  b.dispatchEvent(new Event('ping'));
  console.log('once-count=' + onceCount + ' removed-count=' + removedCount);
  var dup = 0;
  function dupHandler() { dup++; }
  b.addEventListener('dup', dupHandler);
  b.addEventListener('dup', dupHandler);
  b.dispatchEvent(new Event('dup'));
  console.log('dup=' + dup);
</script>"#,
    );
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    assert_eq!(
        out.console,
        lines(&[
            "log: once fired",
            "log: once-count=1 removed-count=0",
            "log: dup=1",
        ])
    );
}

#[test]
fn stop_propagation_and_stop_immediate_propagation() {
    let out = run_body(
        r#"<div id="outer"><button id="inner">press</button></div>
<script>
  var outer = document.getElementById('outer');
  var inner = document.getElementById('inner');
  var trail = [];
  outer.addEventListener('ping', function () { trail.push('outer-bubble'); });
  inner.addEventListener('ping', function (e) { trail.push('inner-1'); e.stopPropagation(); });
  inner.addEventListener('ping', function () { trail.push('inner-2'); });
  inner.dispatchEvent(new Event('ping', { bubbles: true }));
  console.log('stop=' + trail.join(','));
  trail.length = 0;
  inner.addEventListener('pong', function (e) { trail.push('pong-1'); e.stopImmediatePropagation(); });
  inner.addEventListener('pong', function () { trail.push('pong-2'); });
  outer.addEventListener('pong', function () { trail.push('outer-pong'); });
  inner.dispatchEvent(new Event('pong', { bubbles: true }));
  console.log('immediate=' + trail.join(','));
</script>"#,
    );
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    assert_eq!(
        out.console,
        lines(&["log: stop=inner-1,inner-2", "log: immediate=pong-1"])
    );
}

#[test]
fn inline_onclick_attribute_and_onclick_property() {
    let out = run_body(
        r#"<button id="a" onclick="window.__hits = (window.__hits || 0) + 1; this.setAttribute('data-inline', String(window.__hits));">A</button>
<button id="b">B</button>
<script>
  var a = document.getElementById('a');
  var b = document.getElementById('b');
  a.dispatchEvent(new Event('click'));
  a.dispatchEvent(new Event('click'));
  console.log('inline=' + window.__hits + ' attr=' + a.getAttribute('data-inline'));
  var propHits = 0;
  b.onclick = function () {
    propHits++;
    this.setAttribute('data-prop', String(propHits));
  };
  b.dispatchEvent(new Event('click'));
  b.dispatchEvent(new Event('click'));
  console.log('prop=' + propHits + ' attr=' + b.getAttribute('data-prop'));
</script>"#,
    );
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    assert_eq!(
        out.console,
        lines(&["log: inline=2 attr=2", "log: prop=2 attr=2"])
    );
}

#[test]
fn custom_event_detail_and_ready_state_with_load_events() {
    let r = render_body(
        r##"<div id="host"></div>
<script>
  var host = document.getElementById('host');
  host.addEventListener('greet', function (e) {
    host.setAttribute('data-greeting', e.detail.name + ':' + e.detail.n);
    console.log('custom ' + e.detail.name + ' n=' + e.detail.n + ' type=' + e.type);
  });
  host.dispatchEvent(new CustomEvent('greet', { detail: { name: 'ada', n: 7 } }));
  document.addEventListener('DOMContentLoaded', function (e) {
    console.log('dcl target=' + (e.target === document) + ' state=' + document.readyState);
    host.appendChild(document.createTextNode(' dcl-ran'));
  });
  window.addEventListener('load', function () {
    console.log('load target=' + (this === window) + ' state=' + document.readyState);
    host.appendChild(document.createTextNode(' load-ran'));
  });
  console.log('script state=' + document.readyState + ' greeting=' + host.getAttribute('data-greeting'));
</script>"##,
    );
    assert!(r.js_errors.is_empty(), "{:?}", r.js_errors);
    assert_eq!(r.scripts_run, 1);
    assert_eq!(
        r.console_output,
        lines(&[
            "log: custom ada n=7 type=greet",
            "log: script state=loading greeting=ada:7",
            "log: dcl target=true state=interactive",
            "log: load target=true state=complete",
        ])
    );
    assert!(r.text.contains("dcl-ran"), "text: {}", r.text);
    assert!(r.text.contains("load-ran"), "text: {}", r.text);
}

#[test]
fn throwing_event_listener_logs_and_dispatch_continues() {
    let r = render_body(
        r#"<div id="outer"><button id="b">x</button></div>
<script>
  var outer = document.getElementById('outer');
  var b = document.getElementById('b');
  outer.addEventListener('ping', function () { console.log('outer still ran'); });
  b.addEventListener('ping', function () { throw new Error('listener boom'); });
  b.addEventListener('ping', function () { console.log('second listener ran'); });
  b.dispatchEvent(new Event('ping', { bubbles: true }));
  console.log('done');
</script>"#,
    );
    assert_eq!(r.scripts_run, 1);
    assert!(
        r.js_errors.is_empty(),
        "listener errors belong to console.error, not script errors: {:?}",
        r.js_errors
    );
    let out = &r.console_output;
    assert_eq!(out.len(), 4, "{out:?}");
    assert!(
        out[0].starts_with("error:"),
        "expected console.error first: {out:?}"
    );
    assert!(out[0].contains("listener boom"), "{out:?}");
    assert_eq!(out[1], "log: second listener ran");
    assert_eq!(out[2], "log: outer still ran");
    assert_eq!(out[3], "log: done");
}

// ---------------------------------------------------------------------------
// D. Timers (virtual clock)
// ---------------------------------------------------------------------------

#[test]
fn timer_ordering_and_nested_set_timeout() {
    let out = run_body(
        r#"<script>
  setTimeout(function () { console.log('t500'); }, 500);
  setTimeout(function () {
    console.log('t50');
    setTimeout(function () { console.log('nested-50'); }, 50);
  }, 50);
  setTimeout(function () { console.log('t0'); }, 0);
  console.log('sync');
</script>"#,
    );
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    assert_eq!(
        out.console,
        lines(&[
            "log: sync",
            "log: t0",
            "log: t50",
            "log: nested-50",
            "log: t500"
        ])
    );
    assert_eq!(out.timers_run, 4, "three timeouts plus the nested one");
}

#[test]
fn timer_cancellation_boundaries_and_timers_run_count() {
    let out = run_body(
        r#"<script>
  var cancelled = setTimeout(function () { console.log('cancelled-fired'); }, 10);
  clearTimeout(cancelled);
  setTimeout(function () { console.log('late-fired'); }, 5000);
  var tick = 0;
  var id = setInterval(function () {
    tick++;
    console.log('tick ' + tick);
    if (tick === 2) clearInterval(id);
  }, 400);
  setTimeout(function () { console.log('at-1000'); }, 1000);
  setTimeout(function () { console.log('at-1001'); }, 1001);
</script>"#,
    );
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    assert_eq!(
        out.console,
        lines(&["log: tick 1", "log: tick 2", "log: at-1000"])
    );
    assert_eq!(
        out.timers_run, 3,
        "two interval ticks plus the timer due exactly at the 1000ms boundary"
    );
}

#[test]
fn timer_callback_errors_go_to_console_error_and_do_not_abort_drain() {
    let out = run_body(
        r#"<script>
  setTimeout(function () { console.log('first timer'); }, 0);
  setTimeout(function () { throw new Error('timer boom'); }, 5);
  setTimeout(function () { console.log('third timer'); }, 10);
</script>"#,
    );
    assert!(
        out.errors.is_empty(),
        "timer callback errors are logged through console.error, not script errors: {:?}",
        out.errors
    );
    assert_eq!(
        out.timers_run, 3,
        "the throwing callback still counts as executed"
    );
    assert_eq!(out.console.len(), 3, "{:?}", out.console);
    assert_eq!(out.console[0], "log: first timer");
    assert!(
        out.console[1].starts_with("error:"),
        "expected a console.error entry: {:?}",
        out.console
    );
    assert!(out.console[1].contains("timer boom"), "{:?}", out.console);
    assert_eq!(out.console[2], "log: third timer");
}

// ---------------------------------------------------------------------------
// E. Storage, fetch, dialogs and web platform globals
// ---------------------------------------------------------------------------

#[test]
fn storage_operations_and_reported_contents() {
    let out = run_body(
        r#"<script>
  localStorage.setItem('zeta', 'last');
  localStorage.setItem('alpha', 'first');
  localStorage.setItem('middle', 'temp');
  localStorage.setItem('num', 42);
  console.log('alpha=' + localStorage.getItem('alpha'));
  console.log('missing=' + localStorage.getItem('nope'));
  localStorage.setItem('zeta', 'updated');
  localStorage.removeItem('middle');
  console.log('len=' + localStorage.length + ' key0=' + localStorage.key(0) + ' key1=' + localStorage.key(1) + ' key2=' + localStorage.key(2) + ' key9=' + localStorage.key(9));
  console.log('has=' + (localStorage.getItem('middle') === null) + ' ' + localStorage.getItem('zeta'));
  sessionStorage.setItem('sid', 's-1');
  sessionStorage.setItem('tmp', 'gone');
  sessionStorage.removeItem('tmp');
  sessionStorage.setItem('other', 'x');
  console.log('session=' + sessionStorage.getItem('sid') + ' len=' + sessionStorage.length);
</script>"#,
    );
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    assert_eq!(out.fetch_count, 0);
    assert_eq!(
        out.local_storage,
        pairs(&[("alpha", "first"), ("num", "42"), ("zeta", "updated")])
    );
    assert_eq!(
        out.session_storage,
        pairs(&[("other", "x"), ("sid", "s-1")])
    );
    assert_eq!(
        out.console,
        lines(&[
            "log: alpha=first",
            "log: missing=null",
            "log: len=3 key0=alpha key1=num key2=zeta key9=null",
            "log: has=true updated",
            "log: session=s-1 len=2",
        ])
    );

    // clear() removes everything, and new writes after it are kept.
    let out = run_body(
        r#"<script>
  localStorage.setItem('a', '1');
  localStorage.setItem('b', '2');
  console.log('before=' + localStorage.length);
  localStorage.clear();
  console.log('after=' + localStorage.length + ' gone=' + (localStorage.getItem('a') === null));
  localStorage.setItem('k', 'v');
</script>"#,
    );
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    assert_eq!(out.local_storage, pairs(&[("k", "v")]));
    assert_eq!(
        out.console,
        lines(&["log: before=2", "log: after=0 gone=true"])
    );

    // Rendered exposes the final localStorage contents, sorted by key.
    let r = render_body(
        r#"<script>
  localStorage.setItem('theme', 'dark');
  localStorage.setItem('count', '3');
</script>"#,
    );
    assert!(r.js_errors.is_empty(), "{:?}", r.js_errors);
    assert_eq!(r.local_storage, pairs(&[("count", "3"), ("theme", "dark")]));
}

#[test]
fn fetch_relative_file_asset_with_json_promise_chain() {
    let dir = temp_dir("fetch");
    std::fs::write(
        dir.join("data.json"),
        "{\"greeting\":\"hi from temp json\",\"count\":5,\"items\":[1,2,3]}",
    )
    .unwrap();
    let html = r#"<!doctype html><html><head><title>Fetch</title></head><body>
<p id="out">none</p>
<script>
  fetch('data.json')
    .then(function (response) {
      console.log('status=' + response.status + ' ok=' + response.ok + ' text=' + response.statusText);
      console.log('headers=' + response.headers.get('Content-Type'));
      return response.json();
    })
    .then(function (data) {
      document.getElementById('out').textContent = data.greeting + ' n=' + data.count + ' sum=' + (data.items[0] + data.items[1] + data.items[2]);
      console.log('json=' + JSON.stringify(data));
    })
    .catch(function (err) {
      console.error('failed ' + err);
    });
</script></body></html>"#;
    std::fs::write(dir.join("page.html"), html).unwrap();

    let r = render_file(&dir.join("page.html"), &opts()).expect("render temp fetch page");
    assert!(r.js_errors.is_empty(), "{:?}", r.js_errors);
    assert_eq!(r.scripts_run, 1);
    assert_eq!(
        r.console_output,
        lines(&[
            "log: status=200 ok=true text=OK",
            "log: headers=null",
            "log: json={\"greeting\":\"hi from temp json\",\"count\":5,\"items\":[1,2,3]}",
        ])
    );
    assert!(
        r.text.contains("hi from temp json n=5 sum=6"),
        "fetched JSON was not applied before layout: {}",
        r.text
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn fetch_rejections_without_base_url_unsupported_scheme_and_missing_file() {
    let out = run_body(
        r#"<script>
  fetch('x.json').catch(function (e) { console.log('no-base=' + (e instanceof TypeError) + ' name=' + e.name); });
  fetch('ftp://example.com/data.json').then(function () { console.log('unexpected ftp success'); }).catch(function (e) { console.log('ftp=' + (e instanceof TypeError)); });
  fetch('file:///definitely/not/a/real/file.json').catch(function (e) { console.log('missing-file=' + (e instanceof TypeError)); });
</script>"#,
    );
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    assert_eq!(out.fetch_count, 3, "failed fetch() calls are still counted");
    assert_eq!(
        out.console,
        lines(&[
            "log: no-base=true name=TypeError",
            "log: missing-file=true",
            "log: ftp=true",
        ])
    );

    // Same thing through render_source with no document URL.
    let r = render_html(
        r#"<script>fetch('x.json').catch(e => console.log('caught', e instanceof TypeError));</script>"#,
        800,
        600,
    );
    assert!(r.js_errors.is_empty(), "{:?}", r.js_errors);
    assert_eq!(r.console_output, lines(&["log: caught true"]));
}

#[test]
fn alert_confirm_prompt_recorded_and_return_values() {
    let out = run_body(
        r#"<script>
  var a = alert('hello alert');
  var c = confirm('are you sure?');
  var p = prompt('your name?', 'default');
  console.log('returns=' + (a === undefined) + ' ' + c + ' ' + (p === null));
  alert('second alert');
  console.log('after');
</script>"#,
    );
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    assert_eq!(
        out.dialogs,
        lines(&["hello alert", "are you sure?", "your name?", "second alert"])
    );
    assert_eq!(
        out.console,
        lines(&["log: returns=true false true", "log: after"])
    );
}

#[test]
fn location_navigator_base64_and_computed_style_globals() {
    let r = render_at(
        r#"<div id="box" style="color: #123456; width: 120px;">x</div>
<script>
  console.log('href=' + location.href);
  console.log('parts=' + location.protocol + '|' + location.host + '|' + location.hostname + '|' + location.port + '|' + location.pathname + '|' + location.search + '|' + location.hash + '|' + location.origin);
  console.log('doc=' + document.URL + ' base=' + document.baseURI + ' str=' + String(location));
  console.log('ua=' + (navigator.userAgent.indexOf('LeanEngine') >= 0) + ' lang=' + navigator.language);
  console.log('b64=' + btoa('hello') + ' ' + atob('aGVsbG8='));
  console.log('b64b=' + btoa('a') + ',' + btoa('ab') + ',' + btoa('abc') + ' ' + atob('YQ==') + atob('YWI=') + atob('YWJj'));
  console.log('roundtrip=' + (atob(btoa('Latin1-~!')) === 'Latin1-~!'));
  console.log('computed=' + getComputedStyle(document.getElementById('box')).getPropertyValue('color') + ' w=' + document.getElementById('box').style.width);
</script>"#,
        "https://example.com:8080/dir/page.html?x=1#h",
    );
    assert!(r.js_errors.is_empty(), "{:?}", r.js_errors);
    assert_eq!(r.scripts_run, 1);
    assert_eq!(
        r.console_output,
        lines(&[
            "log: href=https://example.com:8080/dir/page.html?x=1#h",
            "log: parts=https:|example.com:8080|example.com|8080|/dir/page.html|?x=1|#h|https://example.com:8080",
            "log: doc=https://example.com:8080/dir/page.html?x=1#h base=https://example.com:8080/dir/page.html?x=1#h str=https://example.com:8080/dir/page.html?x=1#h",
            "log: ua=true lang=en-US",
            "log: b64=aGVsbG8= hello",
            "log: b64b=YQ==,YWI=,YWJj aababc",
            "log: roundtrip=true",
            "log: computed=#123456 w=120px",
        ])
    );

    // Without a document URL the location defaults follow the contract.
    let r = render_body(
        r#"<script>
  console.log('href=' + location.href + ' proto=' + location.protocol + ' path=' + location.pathname + ' host=[' + location.host + '] origin=[' + location.origin + '] doc=' + document.URL);
</script>"#,
    );
    assert_eq!(
        r.console_output,
        lines(&["log: href=about:blank proto=about: path=blank host=[] origin=[] doc=about:blank"])
    );
}

// ---------------------------------------------------------------------------
// F. Fixture: tests/pages/js.html + assets/app.js + assets/data.json
// ---------------------------------------------------------------------------

/// Console output expected from the fixture, in order. The fixture has exactly
/// three executable scripts (two inline, one external); the JSON block and the
/// nomodule script are skipped.
fn fixture_expected_console() -> Vec<String> {
    lines(&[
        "log: inline head ran",
        "warn: inline head warning",
        "log: app.js loaded",
        "log: stored theme=light",
        "log: fetch status=200 ok=true",
        "log: fetch greeting=hello from data.json",
        "log: inline late ran",
        "info: inline late info",
        "error: demo error message",
        "log: session=shared",
        "log: DOMContentLoaded fired",
        "log: load fired",
        "log: timer 0 fired",
        "log: timeout 50 fired",
        "log: interval tick 1",
        "log: interval tick 2",
    ])
}

#[test]
fn fixture_script_output_via_run_document() {
    let path = fixture("js.html");
    let url = Url::from_file_path(&path).expect("file URL for fixture");
    let html = std::fs::read_to_string(&path).expect("read js.html");
    let doc = Document::parse_html(&html, Some(url));
    let out = run_document(&doc);

    assert_eq!(out.scripts_run, 3, "two inline scripts plus assets/app.js");
    assert!(
        out.errors.is_empty(),
        "unexpected script errors: {:?}",
        out.errors
    );
    assert_eq!(out.fetch_count, 1, "app.js fetches assets/data.json once");
    assert_eq!(
        out.timers_run, 4,
        "timeout 0, timeout 50 and two interval ticks"
    );
    assert_eq!(
        out.local_storage,
        pairs(&[("demo.theme", "light"), ("demo.visits", "1")])
    );
    assert_eq!(out.session_storage, pairs(&[("demo.session", "shared")]));
    assert!(
        out.dialogs.is_empty(),
        "fixture uses no alert/confirm/prompt: {:?}",
        out.dialogs
    );
    assert_eq!(out.console, fixture_expected_console());
    assert_eq!(doc.title(), "JavaScript Demo");
    assert!(doc
        .text_content()
        .contains("hello from data.json (count=3)"));
}

#[test]
fn fixture_js_html_renders_png_with_scripts_applied() {
    let r = render_fixture("js.html");
    assert_eq!(&r.png[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!((r.width, r.height), (1000, 760));
    assert_eq!(r.title, "JavaScript Demo");
    assert_eq!(r.scripts_run, 3, "two inline scripts plus assets/app.js");
    assert!(
        r.js_errors.is_empty(),
        "unexpected script errors: {:?}",
        r.js_errors
    );
    assert!(
        r.document_height > 0.0,
        "document height {}",
        r.document_height
    );
    assert!(r.display_items > 20, "display items {}", r.display_items);
    assert_eq!(r.console_output, fixture_expected_console());
    assert_eq!(
        r.local_storage,
        pairs(&[("demo.theme", "light"), ("demo.visits", "1")])
    );
    for skipped in ["NOMODULE", "module must not run", "not\":\"executed"] {
        assert!(
            !r.console_output.iter().any(|l| l.contains(skipped)),
            "skipped script ran: {skipped:?}"
        );
    }

    // Text inserted or replaced by JavaScript before layout.
    for marker in [
        "JavaScript is enabled: intro text replaced by the first inline script.",
        "script running",
        "Created by assets/app.js",
        "innerHTML note: parsed markup",
        "hello from data.json (count=3)",
        "Output rebuilt by inline script",
        "DOM markers:",
        "marker alpha",
        "marker beta",
        "marker gamma",
        "button clicked",
        "click handled",
        "timer marker from setTimeout 0",
        "timeout 50 marker",
    ] {
        assert!(
            r.text.contains(marker),
            "missing JS-applied marker {marker:?} in text: {}",
            r.text
        );
    }
    for stale in [
        "Static intro: this sentence",
        "waiting for scripts",
        "app.js has not run yet",
        "has not been fetched yet",
        "nothing clicked yet",
        "static output placeholder",
    ] {
        assert!(
            !r.text.contains(stale),
            "stale static text {stale:?} still rendered: {}",
            r.text
        );
    }

    // Distinctive exact colours applied by JavaScript through classList and inline style.
    let green = count_color(&r, GREEN);
    let orange = count_color(&r, ORANGE);
    assert!(
        green >= 3000,
        "expected the JS-painted #00ff00 action result, got {green} green pixels"
    );
    assert!(
        orange >= 3000,
        "expected the JS-applied .status #ff8800 card, got {orange} orange pixels"
    );
}

// ---------------------------------------------------------------------------
// M4 security: web pages must not read local files; endless scripts time out
// ---------------------------------------------------------------------------

#[test]
fn web_page_fetch_cannot_read_local_files() {
    let dir = temp_dir("m4_fetch_block");
    let secret_path = dir.join("secret.json");
    std::fs::write(&secret_path, r#"{"secret":"TOP-SECRET-LOCAL-FILE"}"#).unwrap();
    let file_url = Url::from_file_path(&secret_path).unwrap().to_string();
    let html = format!(
        r#"<!doctype html><html><head><title>Blocked fetch</title></head><body>
<p id="out">safe</p>
<script>
  fetch('{file_url}')
    .then(function (r) {{ return r.text(); }})
    .then(function (t) {{
      console.log('LEAK:' + t);
      document.getElementById('out').textContent = 'LEAK:' + t;
    }})
    .catch(function (e) {{
      const msg = String((e && e.message) || e);
      console.log('blocked=' + (msg.toLowerCase().indexOf('blocked') >= 0));
    }});
</script></body></html>"#
    );
    let r = render_at(&html, "http://web-page.test/index.html");
    assert!(
        r.console_output.iter().any(|l| l == "log: blocked=true"),
        "fetch(file:) from a web page should reject with a blocked error: {:?}",
        r.console_output
    );
    assert!(
        !r.console_output.iter().any(|l| l.contains("LEAK"))
            && !r.text.contains("TOP-SECRET-LOCAL-FILE")
            && !r.text.contains("LEAK"),
        "local file contents leaked to a web page: console={:?} text={:?}",
        r.console_output,
        r.text
    );
    assert_eq!(r.images_rendered, 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn web_page_script_src_and_image_cannot_read_local_files() {
    let dir = temp_dir("m4_script_block");
    let script_path = dir.join("local.js");
    std::fs::write(
        &script_path,
        "console.log('LEAKED-SCRIPT'); document.getElementById('out').textContent = 'LEAKED-SCRIPT';",
    )
    .unwrap();
    let script_url = Url::from_file_path(&script_path).unwrap().to_string();
    let html = format!(
        r#"<!doctype html><html><head><title>Blocked script</title></head><body>
<div id="out">safe</div>
<script src="{script_url}"></script>
</body></html>"#
    );
    let r = render_at(&html, "http://web-page.test/index.html");
    assert!(
        r.js_errors.iter().any(|e| e.contains("blocked")),
        "external file: script should be blocked with a recorded error: {:?}",
        r.js_errors
    );
    assert!(
        !r.console_output.iter().any(|l| l.contains("LEAKED"))
            && r.text.contains("safe")
            && !r.text.contains("LEAKED-SCRIPT"),
        "local script ran on a web page: console={:?} text={:?}",
        r.console_output,
        r.text
    );

    // A local image referenced by a web page is not loaded either.
    let img_path = fixture("assets/logo.png");
    let img_url = Url::from_file_path(&img_path).unwrap().to_string();
    let img_html = format!(
        r#"<!doctype html><html><body><img src="{img_url}" width="64" height="64"><p>image check</p></body></html>"#
    );
    let r_img = render_at(&img_html, "http://web-page.test/index.html");
    assert_eq!(
        r_img.images_rendered, 0,
        "file: image must not be rendered on an http page"
    );
    assert!(r_img.text.contains("image check"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn endless_script_is_stopped_by_the_time_limit() {
    let html = r#"<!doctype html><html><head><title>Time limit</title></head><body>
<div id="out">before</div>
<script>
  document.getElementById('out').textContent = 'started';
  while (true) {}
</script>
</body></html>"#;
    let start = std::time::Instant::now();
    let r = render_at(html, "http://time-limit.test/index.html");
    let elapsed = start.elapsed();
    assert!(
        r.js_errors
            .iter()
            .any(|e| e.to_ascii_lowercase().contains("interrupt")),
        "endless script should be interrupted by the time limit: {:?}",
        r.js_errors
    );
    assert_eq!(r.scripts_run, 1);
    assert!(
        r.text.contains("started"),
        "DOM work before the endless loop should still render: {:?}",
        r.text
    );
    assert!(
        elapsed.as_secs() < 30,
        "time limit took implausibly long: {elapsed:?}"
    );
}
