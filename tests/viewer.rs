//! Tests for the viewer model: history, scrolling, resizing and link clicks.
//! These run headless; the Win32 window layer only pumps messages and blits.

use std::path::PathBuf;

use lean_engine::viewer::{rgba_to_bgra, ViewerModel};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("pages")
        .join(name)
}

fn fixture_str(name: &str) -> String {
    fixture(name).to_string_lossy().to_string()
}

#[test]
fn converts_rgba_to_bgra() {
    assert_eq!(
        rgba_to_bgra(&[10, 20, 30, 255, 1, 2, 3, 4]),
        vec![30, 20, 10, 255, 3, 2, 1, 4]
    );
}

#[test]
fn opens_a_local_file_and_produces_a_frame() {
    let m = ViewerModel::open(&fixture_str("simple.html"), 800, 600);
    assert_eq!(m.title, "Lean Engine - Simple");
    assert!(
        m.url.starts_with("file:") && m.url.ends_with("/tests/pages/simple.html"),
        "unexpected url: {}",
        m.url
    );
    assert_eq!(m.bgra.len(), 800 * 600 * 4);
    assert_eq!((m.current.width, m.current.height), (800, 600));
    assert!(!m.can_go_back());
    assert!(!m.can_go_forward());
    assert_eq!(m.history.len(), 1);
    // The top-left corner is outside the body margin, so it is page white.
    assert_eq!(&m.bgra[0..4], &[255, 255, 255, 255]);
}

#[test]
fn shows_an_error_page_for_a_missing_target() {
    let m = ViewerModel::open("no-such-file-8f3a.html", 800, 600);
    assert_eq!(m.title, "Error");
    assert!(m.current.text.contains("could not be loaded"), "{}", m.current.text);
    assert_eq!(m.bgra.len(), 800 * 600 * 4);
    assert_eq!(m.history.len(), 1);
}

#[test]
fn blank_html_frame_is_all_white() {
    let m = ViewerModel::open_html("<html><body></body></html>", None, 320, 200);
    assert_eq!(m.bgra.len(), 320 * 200 * 4);
    assert!(m.bgra.iter().all(|&b| b == 255));
    assert!(!m.can_go_back());
    assert!(!m.can_go_forward());
}

#[test]
fn scrolling_is_clamped_and_changes_the_frame() {
    let mut m = ViewerModel::open(&fixture_str("article.html"), 800, 600);
    assert!(m.max_scroll() > 0.0, "article should be taller than the window");
    let top = m.bgra.clone();

    assert!(m.scroll_by(100.0));
    assert_eq!(m.scroll_y, 100.0);
    assert_ne!(m.bgra, top);

    assert!(m.scroll_by(100_000.0));
    assert_eq!(m.scroll_y, m.max_scroll());
    let bottom = m.bgra.clone();
    assert!(!m.scroll_by(100.0), "scrolling past the end should be a no-op");
    assert_eq!(m.bgra, bottom);

    assert!(m.scroll_to(-50.0));
    assert_eq!(m.scroll_y, 0.0);
    assert_eq!(m.bgra, top);
    assert!(!m.scroll_to(-10.0));
}

#[test]
fn back_forward_and_truncating_forward_history() {
    let mut m = ViewerModel::open(&fixture_str("simple.html"), 800, 600);
    m.navigate(&fixture_str("article.html"));
    assert_eq!(m.title, "The Engine Report - Issue 1");
    assert!(m.can_go_back());
    assert!(!m.can_go_forward());
    let article_frame = m.bgra.clone();

    assert!(m.go_back());
    assert_eq!(m.title, "Lean Engine - Simple");
    assert!(!m.can_go_back());
    assert!(m.can_go_forward());
    assert!(!m.go_back(), "back at the first entry is a no-op");

    assert!(m.go_forward());
    assert_eq!(m.title, "The Engine Report - Issue 1");
    assert_eq!(m.bgra, article_frame);

    // Navigating from the first entry replaces the forward entries.
    assert!(m.go_back());
    m.navigate(&fixture_str("formatting.html"));
    assert_eq!(m.title, "Formatting");
    assert!(!m.can_go_forward());
    assert_eq!(m.history.len(), 2);
    assert!(m.go_back());
    assert_eq!(m.title, "Lean Engine - Simple");
}

#[test]
fn reload_refetches_and_renders_the_same_page() {
    let mut m = ViewerModel::open(&fixture_str("simple.html"), 800, 600);
    m.navigate(&fixture_str("article.html"));
    let before = m.bgra.clone();
    assert!(m.reload());
    assert_eq!(m.title, "The Engine Report - Issue 1");
    assert_eq!(m.history.len(), 2);
    assert_eq!(m.bgra, before);
}

#[test]
fn resizing_relayouts_and_resizes_the_frame() {
    let mut m = ViewerModel::open(&fixture_str("simple.html"), 900, 600);
    let wide_height = m.document_height;
    assert!(m.resize(360, 600));
    assert_eq!(m.bgra.len(), 360 * 600 * 4);
    assert_eq!((m.current.width, m.current.height), (360, 600));
    assert!(
        m.document_height > wide_height,
        "narrow layout {} should be taller than wide layout {}",
        m.document_height,
        wide_height
    );
    assert!(!m.resize(360, 600), "same size is a no-op");
}

#[test]
fn shrinking_the_page_clamps_a_scrolled_offset() {
    let sentence = "The quick brown fox jumps over the lazy dog while the engine wraps words into lines of text that fit the available width. ";
    let html = format!("<html><body><p>{}</p></body></html>", sentence.repeat(2));
    let mut m = ViewerModel::open_html(&html, None, 200, 300);
    assert!(m.scroll_to(f32::MAX));
    let at_bottom = m.scroll_y;
    assert!(at_bottom > 0.0, "narrow page should be scrollable");
    assert!(m.resize(1000, 300));
    assert!(
        m.scroll_y <= m.max_scroll() + 0.01,
        "scroll {} exceeds new max {}",
        m.scroll_y,
        m.max_scroll()
    );
    assert_eq!(m.scroll_y, 0.0, "a short page should end up back at the top");
}

#[test]
fn clicking_a_link_follows_it() {
    let mut m = ViewerModel::open(&fixture_str("simple.html"), 900, 600);
    let link = m
        .current
        .links
        .iter()
        .find(|l| l.url.starts_with("file:") && l.url.ends_with("/docs/decisions"))
        .cloned()
        .expect("relative link should be recorded");
    let x = link.x + link.w / 2.0;
    let y = link.y + link.h / 2.0 - m.scroll_y;
    assert!(m.click(x, y), "click at ({x}, {y}) should hit the link");
    // The fixture's /docs/decisions does not exist, so the viewer shows an error page.
    assert_eq!(m.title, "Error");
    assert_eq!(m.history.len(), 2);
    assert!(m.can_go_back());
    assert!(m.current.text.contains("could not be loaded"));
    assert!(m.go_back());
    assert_eq!(m.title, "Lean Engine - Simple");
}

#[test]
fn clicking_empty_space_does_nothing() {
    let mut m = ViewerModel::open(&fixture_str("simple.html"), 900, 600);
    let before = m.history.len();
    assert!(!m.click(890.0, 590.0));
    assert_eq!(m.history.len(), before);
    assert_eq!(m.title, "Lean Engine - Simple");
}
