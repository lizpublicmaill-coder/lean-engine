//! Integration tests for the M1 pipeline: DOM -> style -> layout -> paint -> PNG.

use std::path::PathBuf;

use lean_engine::dom::Document;
use lean_engine::{render_file, render_source, RenderOptions, Rendered};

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

fn png_size(png: &[u8]) -> (u32, u32) {
    let decoder = png::Decoder::new(png);
    let reader = decoder.read_info().expect("valid png");
    let info = reader.info();
    (info.width, info.height)
}

fn non_white_pixels(png: &[u8]) -> usize {
    let mut decoder = png::Decoder::new(png);
    let mut reader = decoder.read_info().expect("valid png");
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).expect("png frame");
    let bytes = &buf[..info.buffer_size()];
    bytes
        .chunks_exact(4)
        .filter(|px| px[0] < 250 || px[1] < 250 || px[2] < 250)
        .count()
}

fn render_fixture(name: &str) -> Rendered {
    let path = fixture(name);
    render_file(&path, &opts()).unwrap_or_else(|e| panic!("render {}: {e}", path.display()))
}

#[test]
fn parses_title_and_text() {
    let html = "<!doctype html><html><head><title>  Hello  World </title></head>\
                <body><h1>Heading</h1><p>Some <b>bold</b> text.</p><script>var x = 1;</script></body></html>";
    let doc = Document::parse_html(html, None);
    assert_eq!(doc.title(), "Hello World");
    assert_eq!(doc.text_content(), "Heading Some bold text.");
    assert!(doc.element_count() >= 6);
}

#[test]
fn skips_script_and_style_text() {
    let html = "<html><head><style>p { color: red }</style></head>\
                <body><style>.x{}</style><p>Visible</p><script>alert('no')</script><noscript>hidden</noscript></body></html>";
    let doc = Document::parse_html(html, None);
    assert_eq!(doc.text_content(), "Visible");
}

#[test]
fn renders_png_with_requested_size() {
    let r = render_fixture("simple.html");
    assert_eq!(&r.png[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(png_size(&r.png), (1000, 760));
    assert_eq!(r.title, "Lean Engine - Simple");
    assert!(r.fonts_loaded, "no system font found; expected Segoe UI or Arial on Windows");
    assert!(r.display_items > 20, "expected many display items, got {}", r.display_items);
    assert!(r.document_height > 300.0, "document height {}", r.document_height);
    let painted = non_white_pixels(&r.png);
    assert!(painted > 5_000, "expected visible text pixels, got {painted}");
}

#[test]
fn resolves_links_against_the_document_url() {
    let r = render_fixture("simple.html");
    let urls: Vec<&str> = r.links.iter().map(|l| l.url.as_str()).collect();
    assert!(
        urls.iter().any(|u| *u == "https://example.com/roadmap"),
        "absolute link missing: {urls:?}"
    );
    assert!(
        urls.iter().any(|u| u.ends_with("/docs/decisions") && u.starts_with("file:")),
        "relative link should resolve against the file URL: {urls:?}"
    );
    for link in &r.links {
        assert!(link.w > 0.0 && link.h > 0.0, "empty link rect: {link:?}");
    }
}

#[test]
fn renders_every_fixture_without_panicking() {
    for name in ["simple.html", "article.html", "formatting.html", "edge.html", "image.html"] {
        let r = render_fixture(name);
        assert_eq!(&r.png[..8], b"\x89PNG\r\n\x1a\n", "{name}");
        assert_eq!(png_size(&r.png), (1000, 760), "{name}");
        assert!(!r.title.is_empty(), "{name} has no title");
        assert!(r.display_items > 5, "{name} rendered too little: {}", r.display_items);
        assert!(non_white_pixels(&r.png) > 1_000, "{name} rendered a blank image");
    }
}

#[test]
fn ignores_hidden_and_script_content_when_rendering() {
    let r = render_fixture("formatting.html");
    assert!(!r.text.contains("script content"), "script text leaked: {}", r.text);
    assert!(!r.text.contains("hidden paragraph"), "hidden text leaked: {}", r.text);
    assert!(!r.text.contains("Noscript"), "noscript text leaked: {}", r.text);
    assert!(r.text.contains("Entities: & < >"), "entities not decoded: {}", r.text);
    assert!(r.text.contains('\u{00a9}'), "expected copyright sign from &copy;");
    assert!(r.text.contains('\u{2014}'), "expected em dash from &mdash;");
    assert!(r.text.contains("Plain text, bold text, italic text"), "inline runs merged: {}", r.text);
}

#[test]
fn renders_local_images_and_linked_images() {
    let r = render_fixture("image.html");
    assert_eq!(r.images_rendered, 3, "expected 3 images drawn");
    assert!(
        r.links.iter().any(|l| l.url == "https://example.com/image-target"),
        "linked image should produce a link rect"
    );
}

#[test]
fn narrow_viewport_makes_the_document_taller() {
    let html = "<html><body><p>The quick brown fox jumps over the lazy dog while the engine wraps words into lines of text that fit the available width.</p></body></html>";
    let wide = render_source(html, None, &RenderOptions { width: 1000, height: 400, scroll_y: 0.0 }).unwrap();
    let narrow = render_source(html, None, &RenderOptions { width: 240, height: 400, scroll_y: 0.0 }).unwrap();
    assert!(
        narrow.document_height > wide.document_height,
        "narrow {} should be taller than wide {}",
        narrow.document_height,
        wide.document_height
    );
}

#[test]
fn empty_document_renders_white() {
    let r = render_source("<html><body></body></html>", None, &opts()).unwrap();
    assert_eq!(png_size(&r.png), (1000, 760));
    assert_eq!(non_white_pixels(&r.png), 0, "blank page should be pure white");
}

#[test]
fn scroll_offset_changes_the_image() {
    let path = fixture("article.html");
    let top = render_file(&path, &RenderOptions { width: 1000, height: 760, scroll_y: 0.0 }).unwrap();
    let down = render_file(&path, &RenderOptions { width: 1000, height: 760, scroll_y: 400.0 }).unwrap();
    assert_ne!(top.png, down.png, "scrolling should change the rendered image");
}
