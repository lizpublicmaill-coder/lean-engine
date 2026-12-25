//! M4 integration tests: `Engine` / `Session` / `View` lifecycle, events,
//! history, cookies, HTTP cache, storage, timers, input and security against
//! real local HTTP servers.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use lean_engine::{
    Engine, EngineConfig, EngineEvent, HistoryEntry, LoadingState, View, ViewId, ViewOptions,
};
use url::Url;

// ---------------------------------------------------------------------------
// Local test HTTP server
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct Req {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: String,
}

impl Req {
    fn header(&self, name: &str) -> &str {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(|s| s.as_str())
            .unwrap_or("")
    }
}

#[derive(Clone, Debug)]
struct Resp {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Resp {
    fn html(body: impl Into<String>) -> Resp {
        Resp {
            status: 200,
            headers: vec![(
                "Content-Type".to_string(),
                "text/html; charset=utf-8".to_string(),
            )],
            body: body.into().into_bytes(),
        }
    }

    fn text(status: u16, body: &str) -> Resp {
        Resp {
            status,
            headers: vec![(
                "Content-Type".to_string(),
                "text/plain; charset=utf-8".to_string(),
            )],
            body: body.as_bytes().to_vec(),
        }
    }

    fn bytes(content_type: &str, body: Vec<u8>) -> Resp {
        Resp {
            status: 200,
            headers: vec![("Content-Type".to_string(), content_type.to_string())],
            body,
        }
    }

    fn header(mut self, name: &str, value: &str) -> Resp {
        self.headers.push((name.to_string(), value.to_string()));
        self
    }

    fn no_store(self) -> Resp {
        self.header("Cache-Control", "no-store")
    }
}

struct TestServer {
    addr: String,
    log: Arc<Mutex<Vec<Req>>>,
    shutdown: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl TestServer {
    fn start<F>(handler: F) -> TestServer
    where
        F: Fn(&Req) -> Resp + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test server");
        let addr = listener.local_addr().expect("local addr").to_string();
        listener
            .set_nonblocking(true)
            .expect("nonblocking listener");
        let log = Arc::new(Mutex::new(Vec::new()));
        let shutdown = Arc::new(AtomicBool::new(false));
        let log_thread = log.clone();
        let shutdown_thread = shutdown.clone();
        let handler = Arc::new(handler);
        let handle = thread::spawn(move || {
            while !shutdown_thread.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        handle_conn(stream, handler.as_ref(), &log_thread);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
        });
        TestServer {
            addr,
            log,
            shutdown,
            handle: Some(handle),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{}", self.addr, path)
    }

    fn requests(&self) -> Vec<Req> {
        self.log.lock().unwrap().clone()
    }

    fn requests_for(&self, path: &str) -> Vec<Req> {
        self.log
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.path.split('?').next().unwrap_or("") == path)
            .cloned()
            .collect()
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn handle_conn<F: Fn(&Req) -> Resp>(mut stream: TcpStream, handler: &F, log: &Mutex<Vec<Req>>) {
    // The listener is non-blocking; make sure the accepted socket blocks for
    // the request bytes instead of racing an immediate `WouldBlock`.
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let mut buf = Vec::new();
    let mut tmp = [0u8; 1024];
    let mut retries = 0u32;
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break Some(pos + 4);
        }
        match stream.read(&mut tmp) {
            Ok(0) => {
                retries += 1;
                if retries > 100 {
                    break None;
                }
                thread::sleep(Duration::from_millis(1));
            }
            Ok(n) => {
                retries = 0;
                buf.extend_from_slice(&tmp[..n]);
                if buf.len() > 65536 {
                    break None;
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) =>
            {
                retries += 1;
                if retries > 100 {
                    break None;
                }
                thread::sleep(Duration::from_millis(1));
            }
            Err(_) => break None,
        }
    };
    let Some(header_end) = header_end else {
        return;
    };
    let header_text = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut lines = header_text.split("\r\n");
    let req_line = lines.next().unwrap_or("");
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("GET").to_string();
    let path = parts.next().unwrap_or("/").to_string();
    let mut headers = HashMap::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    let content_length = headers
        .get("content-length")
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(0);
    retries = 0;
    while buf.len() < header_end + content_length {
        match stream.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => {
                retries = 0;
                buf.extend_from_slice(&tmp[..n]);
                if buf.len() > 65536 + content_length {
                    break;
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) =>
            {
                retries += 1;
                if retries > 100 {
                    break;
                }
                thread::sleep(Duration::from_millis(1));
            }
            Err(_) => break,
        }
    }
    let body_end = (header_end + content_length).min(buf.len());
    let body = String::from_utf8_lossy(&buf[header_end..body_end]).to_string();
    let req = Req {
        method,
        path,
        headers,
        body,
    };
    log.lock().unwrap().push(req.clone());
    let resp = handler(&req);
    let reason = match resp.status {
        200 => "OK",
        204 => "No Content",
        301 => "Moved Permanently",
        302 => "Found",
        404 => "Not Found",
        500 => "Internal Server Error",
        _ => "OK",
    };
    let mut out = format!("HTTP/1.1 {} {}\r\n", resp.status, reason);
    let mut has_ct = false;
    for (k, v) in &resp.headers {
        if k.eq_ignore_ascii_case("content-type") {
            has_ct = true;
        }
        out.push_str(&format!("{k}: {v}\r\n"));
    }
    if !has_ct {
        out.push_str("Content-Type: text/html; charset=utf-8\r\n");
    }
    out.push_str(&format!(
        "Content-Length: {}\r\nConnection: close\r\n\r\n",
        resp.body.len()
    ));
    let _ = stream.write_all(out.as_bytes());
    let _ = stream.write_all(&resp.body);
    let _ = stream.flush();
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn engine() -> Engine {
    Engine::new(EngineConfig::default()).expect("engine")
}

fn default_view(engine: &Engine, session: &str) -> View {
    engine.session(session).create_view(ViewOptions::default())
}

fn page(title: &str, body: &str) -> String {
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>{title}</title></head><body>{body}</body></html>"
    )
}

fn page_head(title: &str, head_extra: &str, body: &str) -> String {
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>{title}</title>{head_extra}</head><body>{body}</body></html>"
    )
}

/// Minimal input-test page: zero body margin, no default spacing.
fn input_page(body: &str) -> String {
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>Input</title><style>html,body{{margin:0;padding:0}}</style></head><body>{body}</body></html>"
    )
}

fn tags(events: &[EngineEvent]) -> Vec<&'static str> {
    events
        .iter()
        .map(|e| match e {
            EngineEvent::Loading {
                state: LoadingState::Started,
                ..
            } => "started",
            EngineEvent::Loading {
                state: LoadingState::Stopped,
                ..
            } => "stopped",
            EngineEvent::UrlChanged { .. } => "url",
            EngineEvent::TitleChanged { .. } => "title",
            EngineEvent::FaviconChanged { .. } => "favicon",
            EngineEvent::Crashed { .. } => "crashed",
        })
        .collect()
}

fn event_view(e: &EngineEvent) -> ViewId {
    match e {
        EngineEvent::Loading { view, .. }
        | EngineEvent::UrlChanged { view, .. }
        | EngineEvent::TitleChanged { view, .. }
        | EngineEvent::FaviconChanged { view, .. }
        | EngineEvent::Crashed { view, .. } => *view,
    }
}

fn last_url_changed(events: &[EngineEvent]) -> Option<(ViewId, String, bool, bool)> {
    events.iter().rev().find_map(|e| match e {
        EngineEvent::UrlChanged {
            view,
            url,
            can_go_back,
            can_go_forward,
        } => Some((*view, url.clone(), *can_go_back, *can_go_forward)),
        _ => None,
    })
}

fn title_changed(events: &[EngineEvent], title: &str) -> bool {
    events
        .iter()
        .any(|e| matches!(e, EngineEvent::TitleChanged { title: t, .. } if t == title))
}

fn png_size(png: &[u8]) -> (u32, u32) {
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n", "valid PNG signature");
    let decoder = png::Decoder::new(png);
    let reader = decoder.read_info().expect("valid png");
    let info = reader.info();
    (info.width, info.height)
}

// ---------------------------------------------------------------------------
// Engine / Session / View basics
// ---------------------------------------------------------------------------

#[test]
fn config_defaults_view_ids_clamping_and_event_queue() {
    let cfg = EngineConfig::default();
    assert_eq!(cfg.doc_size_max, 16 * 1024 * 1024);
    assert_eq!(cfg.script_size_max, 2 * 1024 * 1024);
    assert_eq!(cfg.js_heap_max, 64 * 1024 * 1024);
    assert_eq!(cfg.cache_size_max, 16 * 1024 * 1024);
    assert_eq!(
        ViewOptions::default(),
        ViewOptions {
            width: 1280,
            height: 800
        }
    );

    let engine = Engine::new(EngineConfig::default()).expect("engine");
    let session = engine.session("s1");
    assert_eq!(session.name(), "s1");
    let session_again = engine.session("s1");
    assert_eq!(session_again.name(), "s1");

    let v1 = session.create_view(ViewOptions::default());
    assert_eq!(v1.bounds(), (0.0, 0.0, 1280.0, 800.0));
    assert_eq!(engine.views().len(), 1);
    assert_eq!(session.view_count(), 1);
    assert_eq!(v1.id().into_usize(), usize::from(v1.id()));
    assert!(!v1.is_discarded());
    assert!(!v1.is_frozen());
    assert!(v1.is_visible());
    assert!(!v1.is_focused());
    assert_eq!(v1.url(), "");
    assert_eq!(v1.title(), "");
    assert_eq!(v1.favicon_url(), "");
    assert_eq!(v1.status(), 0);
    assert_eq!(v1.scroll_y(), 0.0);
    assert_eq!(v1.document_height(), 0.0);
    assert!(v1.history().is_empty());
    assert_eq!(v1.history_index(), 0);
    assert!(!v1.has_unsaved_input());
    assert!(!v1.stop());

    let v_clamp = session.create_view(ViewOptions {
        width: 0,
        height: 99999,
    });
    assert_eq!(v_clamp.bounds(), (0.0, 0.0, 1.0, 8192.0));
    let v_clamp2 = session.create_view(ViewOptions {
        width: 9000,
        height: 0,
    });
    assert_eq!(v_clamp2.bounds(), (0.0, 0.0, 8192.0, 1.0));
    assert_ne!(v1.id(), v_clamp.id());
    assert_ne!(v_clamp.id(), v_clamp2.id());
    assert_eq!(session.view_count(), 3);
    assert_eq!(engine.views().len(), 3);
    assert_eq!(engine.view_ids().len(), 3);
    assert_eq!(engine.view(v1.id()).map(|v| v.id()), Some(v1.id()));
    assert!(engine.view(ViewId::new(999_999)).is_none());

    // Events from different views stay FIFO and carry their own ViewId.
    let a = session.create_view(ViewOptions::default());
    let b = session.create_view(ViewOptions::default());
    assert!(engine.poll_events().is_empty());
    a.load_html("<title>One</title><p>1</p>", None);
    b.load_html("<title>Two</title><p>2</p>", None);
    let events = engine.poll_events();
    assert_eq!(
        tags(&events),
        vec!["started", "url", "title", "stopped", "started", "url", "title", "stopped"]
    );
    for ev in &events[..4] {
        assert_eq!(event_view(ev), a.id());
    }
    for ev in &events[4..] {
        assert_eq!(event_view(ev), b.id());
    }
    assert!(title_changed(&events, "One"));
    assert!(title_changed(&events, "Two"));
    assert!(engine.poll_events().is_empty());

    // Closing a view drops it from the engine registry and discards content.
    assert!(engine.close_view(v1.id()));
    assert!(!engine.close_view(v1.id()));
    assert!(engine.view(v1.id()).is_none());
    assert_eq!(engine.views().len(), 4);
    let closed = v1.clone();
    assert!(closed.is_discarded());
    assert!(closed.navigate("").is_err());
    assert_eq!(session.view_count(), 4);
}

#[test]
fn events_order_favicon_and_status() {
    let server = TestServer::start(|req| match req.path.split('?').next().unwrap_or("") {
        "/home" => Resp::html(&page_head(
            "Home Page",
            "<link rel=\"icon\" href=\"/favicon.ico\">",
            "<p>Home body</p>",
        ))
        .no_store(),
        "/about" => Resp::html(&page("About", "<p>About body</p>")).no_store(),
        "/favicon.ico" => Resp {
            status: 204,
            headers: vec![],
            body: Vec::new(),
        },
        _ => Resp::text(404, "missing"),
    });
    let engine = engine();
    let view = default_view(&engine, "events");
    let view_id = view.id();
    let home = server.url("/home");
    let about = server.url("/about");

    assert!(engine.poll_events().is_empty());
    view.navigate(&home).unwrap();
    let events = engine.poll_events();
    assert_eq!(
        tags(&events),
        vec!["started", "url", "title", "favicon", "stopped"]
    );
    assert_eq!(
        last_url_changed(&events),
        Some((view_id, home.clone(), false, false))
    );
    assert!(title_changed(&events, "Home Page"));
    assert!(events.iter().any(|e| matches!(
        e,
        EngineEvent::FaviconChanged { view, url } if *view == view_id && *url == server.url("/favicon.ico")
    )));
    assert!(events.iter().all(|e| event_view(e) == view_id));
    assert_eq!(view.url(), home);
    assert_eq!(view.title(), "Home Page");
    assert_eq!(view.favicon_url(), server.url("/favicon.ico"));
    assert_eq!(view.status(), 200);
    let frame = view.rendered();
    assert_eq!(frame.final_url, home);
    assert_eq!(frame.title, "Home Page");
    assert_eq!(frame.status, 200);
    assert_eq!(png_size(&frame.png), (1280, 800));
    assert!(frame.text.contains("Home body"));
    assert!(engine.poll_events().is_empty());

    view.navigate(&about).unwrap();
    let events = engine.poll_events();
    assert_eq!(
        tags(&events),
        vec!["started", "url", "title", "favicon", "stopped"]
    );
    assert_eq!(
        last_url_changed(&events),
        Some((view_id, about.clone(), true, false))
    );
    assert!(title_changed(&events, "About"));
    assert!(events.iter().any(|e| matches!(
        e,
        EngineEvent::FaviconChanged { view, url } if *view == view_id && url.is_empty()
    )));
    assert_eq!(view.url(), about);
    assert_eq!(view.title(), "About");
    assert_eq!(view.favicon_url(), "");
    assert_eq!(view.rendered().text, "About body");
}

// ---------------------------------------------------------------------------
// Navigation / history / lifecycle
// ---------------------------------------------------------------------------

#[test]
fn navigate_error_pages_and_local_paths() {
    let dead = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = dead.local_addr().unwrap().port();
    drop(dead);
    let dead_url = format!("http://127.0.0.1:{port}/gone");

    let engine = engine();
    let view = default_view(&engine, "errors");
    assert!(view.navigate("").is_err());
    assert!(view.navigate("   ").is_err());
    assert_eq!(view.url(), "");
    assert!(engine.poll_events().is_empty());

    assert!(view.navigate(&dead_url).is_ok());
    assert_eq!(view.url(), dead_url);
    assert_eq!(view.title(), "Error");
    assert_eq!(view.status(), 0);
    assert!(view.rendered().text.contains("Could not load"));
    let events = engine.poll_events();
    assert_eq!(tags(&events), vec!["started", "url", "title", "stopped"]);
    assert_eq!(
        last_url_changed(&events),
        Some((view.id(), dead_url.clone(), false, false))
    );
    assert!(title_changed(&events, "Error"));
    assert_eq!(view.history().len(), 1);
    assert_eq!(view.history_index(), 0);
    assert_eq!(view.history()[0].title, "Error");

    assert!(view.navigate("ftp://example.com/data").is_ok());
    assert_eq!(view.title(), "Error");
    assert_eq!(view.status(), 0);
    assert_eq!(view.url(), "ftp://example.com/data");
    assert!(view.rendered().text.contains("Invalid or unsupported URL"));
    let events = engine.poll_events();
    // The title was already "Error" from the previous error page, so no
    // TitleChanged event is emitted for the second one.
    assert_eq!(tags(&events), vec!["started", "url", "stopped"]);
    assert!(!title_changed(&events, "Error"));
    assert_eq!(
        last_url_changed(&events),
        Some((view.id(), "ftp://example.com/data".into(), true, false))
    );
    assert_eq!(view.history().len(), 2);
    assert_eq!(view.history_index(), 1);

    // A local file path is accepted and loaded as a file: URL.
    let path: PathBuf = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("pages")
        .join("simple.html");
    view.navigate(&path.to_string_lossy()).unwrap();
    assert_eq!(view.title(), "Lean Engine - Simple");
    assert!(view.url().starts_with("file://"), "url={}", view.url());
    assert_eq!(view.status(), 0);
    assert!(view.rendered().text.contains("Lean Engine"));
    assert_eq!(view.history().len(), 3);
    assert_eq!(view.history_index(), 2);
}

#[test]
fn history_back_forward_reload_and_truncation() {
    let server = TestServer::start(|req| match req.path.split('?').next().unwrap_or("") {
        "/a" => Resp::html(&page("A", "<p>page a</p>")).no_store(),
        "/b" => Resp::html(&page("B", "<p>page b</p>")).no_store(),
        "/c" => Resp::html(&page("C", "<p>page c</p>")).no_store(),
        _ => Resp::text(404, "missing"),
    });
    let engine = engine();
    let view = default_view(&engine, "history");
    let a = server.url("/a");
    let b = server.url("/b");
    let c = server.url("/c");

    view.navigate(&a).unwrap();
    assert_eq!(view.title(), "A");
    assert_eq!(view.history().len(), 1);
    assert_eq!(view.history_index(), 0);
    assert!(!view.back());
    assert!(!view.forward());
    view.navigate(&b).unwrap();
    assert_eq!(view.title(), "B");
    assert_eq!(view.history().len(), 2);
    assert_eq!(view.history_index(), 1);
    let events = engine.poll_events();
    assert_eq!(
        last_url_changed(&events),
        Some((view.id(), b.clone(), true, false))
    );

    assert!(view.back());
    assert_eq!(view.url(), a);
    assert_eq!(view.title(), "A");
    assert_eq!(view.history_index(), 0);
    assert_eq!(view.history().len(), 2);
    assert_eq!(view.history()[0].title, "A");
    assert_eq!(view.history()[1].title, "B");
    let events = engine.poll_events();
    assert_eq!(tags(&events), vec!["started", "url", "title", "stopped"]);
    assert_eq!(
        last_url_changed(&events),
        Some((view.id(), a.clone(), false, true))
    );
    assert!(title_changed(&events, "A"));
    assert!(!view.back());
    assert!(engine.poll_events().is_empty(), "no-op back emits nothing");

    assert!(view.forward());
    assert_eq!(view.url(), b);
    assert_eq!(view.title(), "B");
    assert_eq!(view.history_index(), 1);
    let events = engine.poll_events();
    assert_eq!(
        last_url_changed(&events),
        Some((view.id(), b.clone(), true, false))
    );
    assert!(!view.forward());

    // Navigating after going back truncates the forward entry.
    assert!(view.back());
    let _ = engine.poll_events();
    view.navigate(&c).unwrap();
    assert_eq!(view.url(), c);
    assert_eq!(view.title(), "C");
    assert_eq!(view.history().len(), 2);
    assert_eq!(view.history_index(), 1);
    assert_eq!(
        view.history(),
        vec![
            HistoryEntry {
                url: a.clone(),
                title: "A".to_string()
            },
            HistoryEntry {
                url: c.clone(),
                title: "C".to_string()
            },
        ]
    );
    assert!(!view.forward());
    let events = engine.poll_events();
    assert_eq!(
        last_url_changed(&events),
        Some((view.id(), c.clone(), true, false))
    );

    // reload() bypasses the cache and re-fetches the current entry.
    let before = server.requests_for("/c").len();
    assert!(view.reload());
    assert_eq!(server.requests_for("/c").len(), before + 1);
    assert_eq!(view.url(), c);
    assert_eq!(view.title(), "C");
    assert_eq!(view.history().len(), 2);
    assert_eq!(view.history_index(), 1);
    let events = engine.poll_events();
    assert_eq!(tags(&events), vec!["started", "url", "stopped"]);
    assert_eq!(last_url_changed(&events), Some((view.id(), c, true, false)));
}

#[test]
fn restore_history_discard_restore_and_memory() {
    let heavy_body = format!(
        "<div id=\"out\">heavy</div><script>\
         var big = []; for (var i = 0; i < 20000; i++) big.push('item-' + i); \
         document.getElementById('out').textContent = 'heavy done ' + big.length;\
         </script>{}",
        "<p style=\"height:20px\">filler text here</p>".repeat(200)
    );
    let heavy_page = page("Heavy", &heavy_body);
    let server = TestServer::start(move |req| match req.path.split('?').next().unwrap_or("") {
        "/heavy" => Resp::html(&heavy_page).no_store(),
        "/a" => Resp::html(&page("A", "<p>page a</p>")).no_store(),
        _ => Resp::text(404, "missing"),
    });
    let engine = engine();
    let session = engine.session("lifecycle");
    let view = session.create_view(ViewOptions {
        width: 400,
        height: 300,
    });
    let heavy = server.url("/heavy");
    let a = server.url("/a");

    view.navigate(&heavy).unwrap();
    assert_eq!(view.title(), "Heavy");
    assert_eq!(view.status(), 200);
    assert_eq!(view.history().len(), 1);
    assert_eq!(view.history_index(), 0);
    assert!(view.rendered().text.contains("heavy done 20000"));
    assert!(view.document_height() > 400.0);
    assert!(view.set_scroll(50.0));
    assert_eq!(view.scroll_y(), 50.0);

    let live_mem = view.memory_usage();
    assert!(live_mem > 200_000, "live memory too small: {live_mem}");
    let _ = engine.poll_events();

    view.discard();
    assert!(view.is_discarded());
    assert_eq!(view.url(), heavy);
    assert_eq!(view.title(), "Heavy");
    assert_eq!(view.status(), 200);
    assert_eq!(view.history().len(), 1);
    assert_eq!(view.history_index(), 0);
    assert_eq!(view.scroll_y(), 50.0);
    assert_eq!(view.document_height(), 0.0);
    let dead_frame = view.rendered();
    assert!(dead_frame.png.is_empty());
    assert!(dead_frame.rgba.is_empty());
    assert_eq!(dead_frame.width, 0);
    assert_eq!(dead_frame.height, 0);
    assert_eq!(dead_frame.title, "Heavy");
    assert_eq!(dead_frame.final_url, heavy);
    assert_eq!(dead_frame.status, 200);
    assert!(!view.advance_time(100));
    assert!(!view.has_unsaved_input());
    let discarded_mem = view.memory_usage();
    assert!(
        discarded_mem < live_mem / 2 && discarded_mem < 200_000,
        "memory did not drop sharply: live={live_mem} discarded={discarded_mem}"
    );

    // restore_history() installs saved entries without loading (clamped index).
    let entries = vec![
        HistoryEntry {
            url: a.clone(),
            title: "A".to_string(),
        },
        HistoryEntry {
            url: heavy.clone(),
            title: "Heavy".to_string(),
        },
    ];
    view.restore_history(entries, 99);
    assert!(view.is_discarded());
    assert_eq!(view.history().len(), 2);
    assert_eq!(view.history_index(), 1);
    assert_eq!(view.url(), heavy);
    assert_eq!(view.title(), "Heavy");
    let events = engine.poll_events();
    assert_eq!(
        last_url_changed(&events),
        Some((view.id(), heavy.clone(), true, false))
    );

    // restore() re-navigates the current entry and keeps history + scroll.
    assert!(view.restore());
    assert!(!view.is_discarded());
    assert_eq!(view.url(), heavy);
    assert_eq!(view.title(), "Heavy");
    assert_eq!(view.status(), 200);
    assert_eq!(view.history().len(), 2);
    assert_eq!(view.history_index(), 1);
    assert_eq!(view.scroll_y(), 50.0);
    assert!(view.rendered().text.contains("heavy done 20000"));
    assert!(!view.restore(), "restore on a live view returns false");

    assert!(view.back());
    assert_eq!(view.url(), a);
    assert_eq!(view.title(), "A");
    assert_eq!(view.history_index(), 0);
    assert_eq!(view.history().len(), 2);
    assert_eq!(view.history()[1].title, "Heavy");
}

#[test]
fn load_html_bounds_capture_snapshot_and_rendered() {
    let engine = engine();
    let session = engine.session("frames");
    let view = session.create_view(ViewOptions {
        width: 300,
        height: 200,
    });
    let html = "<!doctype html><html><head><title>Inline</title></head><body>\
                <p id=\"p\">Hello inline</p>\
                <script>document.title = 'Inline JS';</script></body></html>";
    view.load_html(html, None);
    let events = engine.poll_events();
    assert_eq!(tags(&events), vec!["started", "url", "title", "stopped"]);
    assert_eq!(
        last_url_changed(&events),
        Some((view.id(), "about:blank".to_string(), false, false))
    );
    assert!(title_changed(&events, "Inline JS"));
    assert!(!view.is_discarded());
    assert_eq!(view.url(), "about:blank");
    assert_eq!(view.title(), "Inline JS");
    assert_eq!(view.history().len(), 1);
    assert_eq!(view.history_index(), 0);
    assert_eq!(view.history()[0].url, "about:blank");
    assert_eq!(view.history()[0].title, "Inline JS");

    let frame = view.rendered();
    assert_eq!(frame.final_url, "about:blank");
    assert_eq!(frame.title, "Inline JS");
    assert_eq!(frame.width, 300);
    assert_eq!(frame.height, 200);
    assert_eq!(frame.rgba.len(), 300 * 200 * 4);
    assert_eq!(png_size(&frame.png), (300, 200));
    assert_eq!(frame.text, "Hello inline");

    // snapshot() renders at any viewport without touching view state.
    let snap = view.snapshot(320, 240, 0.0);
    assert_eq!(snap.width, 320);
    assert_eq!(snap.height, 240);
    assert_eq!(snap.rgba.len(), 320 * 240 * 4);
    assert_eq!(png_size(&snap.png), (320, 240));
    assert_eq!(snap.title, "Inline JS");
    assert!(snap.text.contains("Hello inline"));
    assert_eq!(view.bounds(), (0.0, 0.0, 300.0, 200.0));
    assert_eq!(view.scroll_y(), 0.0);
    assert_eq!(view.rendered().width, 300);

    // set_bounds() repaints on size changes only.
    assert!(view.set_bounds(10.0, 20.0, 500.0, 400.0));
    assert_eq!(view.bounds(), (10.0, 20.0, 500.0, 400.0));
    let frame = view.rendered();
    assert_eq!((frame.width, frame.height), (500, 400));
    assert_eq!(frame.rgba.len(), 500 * 400 * 4);
    assert!(!view.set_bounds(30.0, 40.0, 500.0, 400.0));
    assert_eq!(view.bounds(), (30.0, 40.0, 500.0, 400.0));
    assert!(view.set_bounds(0.0, 0.0, 0.0, 0.0));
    assert_eq!(view.bounds(), (0.0, 0.0, 1.0, 1.0));
    assert_eq!((view.rendered().width, view.rendered().height), (1, 1));
    assert!(view.set_bounds(0.0, 0.0, 500.0, 400.0));

    let png = view.capture_png(280, 180, 0.0);
    assert_eq!(png_size(&png), (280, 180));
    assert_eq!(view.bounds(), (0.0, 0.0, 500.0, 400.0));

    // load_html with a URL uses it as document URL and history entry.
    let with_url = session.create_view(ViewOptions {
        width: 320,
        height: 240,
    });
    with_url.load_html(
        "<!doctype html><html><head><title>Second</title></head><body><p>two</p></body></html>",
        Some("http://inline.test/page"),
    );
    assert_eq!(with_url.url(), "http://inline.test/page");
    assert_eq!(with_url.title(), "Second");
    assert_eq!(with_url.history().len(), 1);
    assert_eq!(with_url.history()[0].url, "http://inline.test/page");
    assert_eq!(with_url.rendered().final_url, "http://inline.test/page");
    assert!(with_url.rendered().text.contains("two"));
    let snap = with_url.snapshot(200, 150, 0.0);
    assert_eq!(png_size(&snap.png), (200, 150));
    assert_eq!(with_url.bounds(), (0.0, 0.0, 320.0, 240.0));

    // A discarded about:blank view still yields an empty frame; snapshot
    // restores it first and returns the requested-size image.
    view.discard();
    let dead = view.rendered();
    assert!(dead.png.is_empty());
    assert_eq!(dead.title, "Inline JS");
    assert_eq!(dead.final_url, "about:blank");
    let png = view.capture_png(200, 150, 0.0);
    assert_eq!(png_size(&png), (200, 150));
    assert!(!view.is_discarded());
    assert_eq!(view.url(), "about:blank");
    assert_eq!(view.history().len(), 1);
    assert_eq!(view.bounds(), (0.0, 0.0, 500.0, 400.0));
}

#[test]
fn scroll_clamping_and_scroll_by() {
    let tall = "<!doctype html><html><head><title>Tall</title>\
                <style>html,body{margin:0;padding:0}</style></head><body>\
                <div style=\"height:900px;width:100px;background:#f00\"></div>\
                <p id=\"bottom\">bottom</p></body></html>";
    let engine = engine();
    let view = engine.session("scroll").create_view(ViewOptions {
        width: 400,
        height: 300,
    });
    view.load_html(tall, None);
    let doc_h = view.document_height();
    assert!(doc_h >= 900.0, "document_height={doc_h}");
    let max_scroll = (doc_h - 300.0).max(0.0);
    assert_eq!(view.scroll_y(), 0.0);

    assert!(view.set_scroll(100.0));
    assert_eq!(view.scroll_y(), 100.0);
    assert!(!view.set_scroll(100.0));
    assert!(view.scroll_by(50.0));
    assert_eq!(view.scroll_y(), 150.0);
    assert!(view.scroll_by(-25.0));
    assert_eq!(view.scroll_y(), 125.0);

    assert!(view.set_scroll(999_999.0));
    assert!((view.scroll_y() - max_scroll).abs() < 0.01);
    assert!(view.set_scroll(-100.0));
    assert_eq!(view.scroll_y(), 0.0);
    assert!(!view.set_scroll(-5.0));
    assert!(!view.scroll_by(-10.0));
    assert_eq!(view.scroll_y(), 0.0);
    assert!(!view.set_scroll(f32::NAN));
    assert!(!view.set_scroll(f32::INFINITY));
    assert!(!view.scroll_by(f32::NAN));
    assert_eq!(view.scroll_y(), 0.0);

    assert!(view.set_scroll(50.0));
    assert_eq!(view.scroll_y(), 50.0);
    // A taller viewport reduces the maximum scroll and the offset is clamped.
    assert!(view.set_bounds(0.0, 0.0, 400.0, 800.0));
    let tall_max = (doc_h - 800.0).max(0.0);
    assert!(view.scroll_y() <= tall_max + 0.01);
}

// ---------------------------------------------------------------------------
// Timers, freezing and crash isolation
// ---------------------------------------------------------------------------

#[test]
fn advance_time_timers_freeze_navigation_and_cap() {
    let server = TestServer::start(|req| {
        match req.path.split('?').next().unwrap_or("") {
        "/start" => Resp::html(&page(
            "StartNav",
            "<div id=\"x\">waiting</div><script>setTimeout(function () { location.href = '/target'; }, 1500);</script>",
        ))
        .no_store(),
        "/target" => Resp::html(&page("Timer Target", "<p>arrived by timer</p>")).no_store(),
        _ => Resp::text(404, "missing"),
    }
    });
    let engine = engine();
    let session = engine.session("timers");

    // 1. A timer-driven JS navigation is applied by advance_time().
    let nav_view = session.create_view(ViewOptions {
        width: 500,
        height: 400,
    });
    nav_view.navigate(&server.url("/start")).unwrap();
    assert_eq!(nav_view.title(), "StartNav");
    let _ = engine.poll_events();
    assert!(!nav_view.advance_time(1000));
    assert_eq!(nav_view.title(), "StartNav");
    assert!(!nav_view.advance_time(400));
    assert_eq!(nav_view.url(), server.url("/start"));
    assert!(nav_view.advance_time(100));
    assert_eq!(nav_view.url(), server.url("/target"));
    assert_eq!(nav_view.title(), "Timer Target");
    assert!(nav_view.rendered().text.contains("arrived by timer"));
    assert_eq!(nav_view.history().len(), 2);
    assert_eq!(nav_view.history_index(), 1);
    let events = engine.poll_events();
    assert_eq!(tags(&events), vec!["started", "url", "title", "stopped"]);
    assert_eq!(
        last_url_changed(&events),
        Some((nav_view.id(), server.url("/target"), true, false))
    );
    assert!(title_changed(&events, "Timer Target"));

    // 2. Chained timers via load_html, advancing the virtual clock.
    let chain = r#"<!doctype html><html><head><title>Start</title></head><body>
<div id="out">idle</div>
<script>
var n = 0;
function step() {
  n++;
  document.getElementById('out').textContent = 'tick' + n;
  document.title = 'Timer ' + n;
  if (n < 3) setTimeout(step, 100);
}
setTimeout(step, 1500);
</script></body></html>"#;
    let tv = session.create_view(ViewOptions {
        width: 400,
        height: 300,
    });
    tv.load_html(chain, None);
    assert_eq!(tv.title(), "Start");
    assert!(tv.rendered().text.contains("idle"));
    let _ = engine.poll_events();
    assert!(!tv.advance_time(1000));
    assert_eq!(tv.title(), "Start");
    assert!(tv.advance_time(500));
    assert_eq!(tv.title(), "Timer 1");
    assert!(tv.rendered().text.contains("tick1"));
    let events = engine.poll_events();
    assert!(title_changed(&events, "Timer 1"));
    assert!(tv.advance_time(100));
    assert_eq!(tv.title(), "Timer 2");
    assert!(tv.rendered().text.contains("tick2"));
    assert!(tv.advance_time(100));
    assert_eq!(tv.title(), "Timer 3");
    assert!(tv.rendered().text.contains("tick3"));
    let _ = engine.poll_events();
    assert!(!tv.advance_time(5000));
    assert_eq!(tv.title(), "Timer 3");

    // 3. Freeze: advance_time() and input are ignored until resume().
    let frozen_src = r#"<!doctype html><html><head><title>FrozenStart</title></head><body>
<button id="b" style="display:block;width:200px;height:50px">B</button>
<div id="out">idle</div>
<script>
var b = document.getElementById('b');
b.addEventListener('click', function () { document.title = 'Clicked'; });
setTimeout(function () {
  document.getElementById('out').textContent = 'fired';
  document.title = 'Fired';
}, 1500);
</script></body></html>"#;
    let fv = session.create_view(ViewOptions {
        width: 400,
        height: 300,
    });
    fv.load_html(frozen_src, None);
    assert_eq!(fv.title(), "FrozenStart");
    let _ = engine.poll_events();
    fv.freeze();
    assert!(fv.is_frozen());
    assert!(!fv.advance_time(5000));
    assert_eq!(fv.title(), "FrozenStart");
    assert!(!fv.rendered().text.contains("fired"));
    fv.click(30.0, 20.0);
    fv.key_down("a");
    assert_eq!(fv.title(), "FrozenStart");
    fv.resume();
    assert!(!fv.is_frozen());
    fv.click(30.0, 20.0);
    assert_eq!(fv.title(), "Clicked");
    assert!(fv.advance_time(1500));
    assert_eq!(fv.title(), "Fired");
    assert!(fv.rendered().text.contains("fired"));

    // 4. At most 256 timer callbacks per advance_time() call.
    let cap_src = r#"<!doctype html><html><head><title>Cap</title></head><body>
<script>
var k = 0;
setInterval(function () { k++; document.title = 'K' + k; }, 2000);
</script></body></html>"#;
    let cv = session.create_view(ViewOptions {
        width: 300,
        height: 200,
    });
    cv.load_html(cap_src, None);
    assert_eq!(cv.title(), "Cap");
    let _ = engine.poll_events();
    assert!(cv.advance_time(2000 * 300));
    assert_eq!(cv.title(), "K256");
    assert!(cv.advance_time(2000));
    assert_eq!(cv.title(), "K257");
    cv.discard();
    assert!(
        !cv.advance_time(2000),
        "discarded views ignore advance_time"
    );

    // 5. A fresh view without a runtime ignores advance_time().
    let fresh = session.create_view(ViewOptions::default());
    assert!(!fresh.advance_time(1000));
}

#[test]
fn crash_isolation_with_tiny_heap_renders_html_without_js() {
    let cfg = EngineConfig {
        js_heap_max: 1,
        ..EngineConfig::default()
    };
    let engine = Engine::new(cfg).expect("engine");
    let view = engine.session("crash").create_view(ViewOptions {
        width: 320,
        height: 200,
    });
    let html = "<!doctype html><html><head><title>NoJS</title></head><body>\
                <div id=\"out\">plain html</div>\
                <script>document.getElementById('out').textContent = 'script ran';</script>\
                </body></html>";
    view.load_html(html, None);
    let events = engine.poll_events();
    let crash = events.iter().find_map(|e| match e {
        EngineEvent::Crashed { view: v, reason } if *v == view.id() => Some(reason.clone()),
        _ => None,
    });
    let reason = crash.expect("runtime/context creation failure should emit Crashed");
    assert!(!reason.is_empty(), "crash reason should be non-empty");
    assert_eq!(view.title(), "NoJS");
    assert!(!view.is_discarded());
    let frame = view.rendered();
    assert!(frame.text.contains("plain html"), "text={:?}", frame.text);
    assert!(!frame.text.contains("script ran"));
    assert_eq!(png_size(&frame.png), (320, 200));
    assert!(!view.advance_time(100));
    assert!(view.memory_usage() > 0);
}

// ---------------------------------------------------------------------------
// Input: mouse, keyboard, form controls
// ---------------------------------------------------------------------------

#[test]
fn click_events_prevent_default_and_link_navigation() {
    let server = TestServer::start(|req| match req.path.split('?').next().unwrap_or("") {
        "/next" => Resp::html(&page("Next Page", "<p>arrived</p>")).no_store(),
        "/never" => Resp::html(&page("Never", "<p>should not load</p>")).no_store(),
        "/base" => Resp::html(&page("Base", "<p>base</p>")).no_store(),
        _ => Resp::text(404, "missing"),
    });
    let engine = engine();
    let session = engine.session("clicks");
    let base = server.url("/base");

    // Trusted mouse event order, isTrusted, coordinates, preventDefault.
    let button_html = input_page(
        r#"<button id="b" type="submit" style="display:block;width:200px;height:50px">Go</button>
<script>
var log = [];
var b = document.getElementById('b');
['mousedown', 'mouseup', 'click'].forEach(function (t) {
  b.addEventListener(t, function (e) {
    log.push(t + ':' + e.isTrusted + ':' + e.clientX + ',' + e.clientY);
    if (t === 'click') {
      e.preventDefault();
      document.title = log.join('|');
    }
  });
});
</script>"#,
    );
    let bv = session.create_view(ViewOptions {
        width: 600,
        height: 400,
    });
    bv.load_html(&button_html, Some(&base));
    let _ = engine.poll_events();
    bv.click(30.0, 20.0);
    assert_eq!(
        bv.title(),
        "mousedown:true:30,20|mouseup:true:30,20|click:true:30,20"
    );
    assert_eq!(bv.url(), base, "prevented submit must not navigate");
    assert_eq!(server.requests_for("/base").len(), 0);
    let events = engine.poll_events();
    assert!(title_changed(
        &events,
        "mousedown:true:30,20|mouseup:true:30,20|click:true:30,20"
    ));
    assert!(last_url_changed(&events).is_none());

    // Clicking a link navigates unless the click is default-prevented.
    let link_html = input_page(
        "<a id=\"lnk\" href=\"/next\" style=\"display:block;width:300px;height:60px;background:#ddd\">Go next</a>",
    );
    let lv = session.create_view(ViewOptions {
        width: 600,
        height: 400,
    });
    lv.load_html(&link_html, Some(&base));
    let _ = engine.poll_events();
    lv.click(50.0, 30.0);
    assert_eq!(lv.url(), server.url("/next"));
    assert_eq!(lv.title(), "Next Page");
    assert_eq!(lv.history().len(), 2);
    assert_eq!(lv.history_index(), 1);
    assert!(lv.rendered().text.contains("arrived"));
    let events = engine.poll_events();
    assert_eq!(tags(&events), vec!["started", "url", "title", "stopped"]);
    assert_eq!(
        last_url_changed(&events),
        Some((lv.id(), server.url("/next"), true, false))
    );
    assert!(title_changed(&events, "Next Page"));

    let prevented_html = input_page(
        r#"<a id="p" href="/never" style="display:block;width:300px;height:60px">Stay</a>
<script>document.getElementById('p').addEventListener('click', function (e) { e.preventDefault(); document.title = 'prevented'; });</script>"#,
    );
    let pv = session.create_view(ViewOptions {
        width: 600,
        height: 400,
    });
    pv.load_html(&prevented_html, Some(&base));
    let _ = engine.poll_events();
    pv.click(50.0, 30.0);
    assert_eq!(pv.title(), "prevented");
    assert_eq!(pv.url(), base);
    assert_eq!(server.requests_for("/never").len(), 0);
    let events = engine.poll_events();
    assert!(title_changed(&events, "prevented"));
    assert!(last_url_changed(&events).is_none());
}

#[test]
fn checkbox_label_space_key_and_select() {
    let engine = engine();
    let session = engine.session("controls");

    // Checkbox click toggles exactly once and fires input + change.
    let cb_html = input_page(
        r#"<input id="cb" type="checkbox"><script>
var c = document.getElementById('cb');
var ev = [];
['input', 'change'].forEach(function (t) {
  c.addEventListener(t, function () { ev.push(t); document.title = ev.join(',') + '=' + c.checked; });
});
c.addEventListener('keydown', function (e) { ev.push('kd:' + e.key); });
</script>"#,
    );
    let cv = session.create_view(ViewOptions {
        width: 500,
        height: 400,
    });
    cv.load_html(&cb_html, None);
    assert_eq!(cv.title(), "Input");
    cv.click(5.0, 5.0);
    assert_eq!(cv.title(), "input,change=true");
    assert!(
        !cv.has_unsaved_input(),
        "checkbox toggles are not text-like unsaved input"
    );
    cv.key_down(" ");
    assert_eq!(cv.title(), "input,change,kd: ,input,change=false");
    cv.key_down(" ");
    assert_eq!(
        cv.title(),
        "input,change,kd: ,input,change,kd: ,input,change=true"
    );
    assert_eq!(cv.title().matches("change").count(), 3);

    // Clicking a label activates its associated checkbox once.
    let label_html = input_page(
        r#"<label for="cb" style="display:block;width:200px;height:60px">Toggle</label>
<input id="cb" type="checkbox"><script>
var c = document.getElementById('cb');
c.addEventListener('change', function () { document.title = 'cb=' + c.checked; });
</script>"#,
    );
    let lv = session.create_view(ViewOptions {
        width: 500,
        height: 400,
    });
    lv.load_html(&label_html, None);
    lv.click(50.0, 30.0);
    assert_eq!(lv.title(), "cb=true");
    lv.click(50.0, 30.0);
    assert_eq!(lv.title(), "cb=false");

    // Select: click cycles, arrow keys change the selection and fire change.
    let select_html = input_page(
        r#"<select id="s"><option value="a">A</option><option value="b">B</option><option value="c">C</option></select>
<script>
var s = document.getElementById('s');
s.addEventListener('change', function () { document.title = 'sel=' + s.value + '@' + s.selectedIndex; });
</script>"#,
    );
    let sv = session.create_view(ViewOptions {
        width: 500,
        height: 400,
    });
    sv.load_html(&select_html, None);
    sv.click(30.0, 12.0);
    assert_eq!(sv.title(), "sel=b@1");
    sv.key_down("ArrowDown");
    assert_eq!(sv.title(), "sel=c@2");
    sv.key_down("ArrowUp");
    assert_eq!(sv.title(), "sel=b@1");
}

#[test]
fn text_input_keyboard_tab_enter_and_form_submission() {
    let server = TestServer::start(|req| match req.path.split('?').next().unwrap_or("") {
        "/echo" => Resp::html(&page("Echo", "<p>echo page</p>")).no_store(),
        _ => Resp::text(404, "missing"),
    });
    let engine = engine();
    let session = engine.session("forms");
    let html = input_page(
        r#"<form action="/echo" method="get">
<input id="q" name="q" value="attr">
<input id="r" name="r">
</form>
<script>
var q = document.getElementById('q');
var r = document.getElementById('r');
q.value = 'pre';
var log = [];
q.addEventListener('keydown', function (e) {
  log.push('d:' + e.key + ':' + e.isTrusted);
  if (e.key === 'x') e.preventDefault();
  document.title = log.join('|');
});
q.addEventListener('keyup', function (e) {
  log.push('u:' + e.key + ':' + e.isTrusted);
  document.title = log.join('|');
});
r.addEventListener('input', function () { document.title = 'r=' + r.value; });
</script>"#,
    );
    let view = session.create_view(ViewOptions {
        width: 600,
        height: 400,
    });
    view.load_html(&html, Some(&server.url("/form")));
    assert_eq!(view.title(), "Input");
    assert!(
        !view.has_unsaved_input(),
        "script-assigned input values must not count as unsaved"
    );

    // Click focuses the text input without counting as an edit.
    view.click(30.0, 10.0);
    assert_eq!(view.title(), "Input");
    assert!(!view.has_unsaved_input());

    view.input_text("hi");
    assert!(view.has_unsaved_input());
    assert_eq!(view.title(), "Input");

    view.key_down("Backspace");
    assert_eq!(view.title(), "d:Backspace:true|u:Backspace:true");
    view.key_down("x");
    assert_eq!(
        view.title(),
        "d:Backspace:true|u:Backspace:true|d:x:true|u:x:true"
    );
    view.key_down("a");
    assert_eq!(
        view.title(),
        "d:Backspace:true|u:Backspace:true|d:x:true|u:x:true|d:a:true|u:a:true"
    );

    // Tab moves focus from q to r; IME input then goes to r.
    view.key_down("Tab");
    assert_eq!(
        view.title(),
        "d:Backspace:true|u:Backspace:true|d:x:true|u:x:true|d:a:true|u:a:true|d:Tab:true|u:Tab:true"
    );
    view.input_text("Z");
    assert_eq!(view.title(), "r=Z");
    assert!(view.has_unsaved_input());

    // Enter in an input submits the form (GET) and queues navigation.
    view.key_down("Enter");
    let echoed = server.url("/echo?q=preha&r=Z");
    assert_eq!(view.url(), echoed);
    assert_eq!(view.title(), "Echo");
    assert!(view.rendered().text.contains("echo page"));
    assert_eq!(view.history().len(), 2);
    assert_eq!(view.history_index(), 1);
    assert!(
        !view.has_unsaved_input(),
        "a fresh page has no unsaved input"
    );
    let reqs = server.requests_for("/echo");
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].path, "/echo?q=preha&r=Z");
}

#[test]
fn contenteditable_input_and_unsaved_flag() {
    let engine = engine();
    let view = engine.session("editable").create_view(ViewOptions {
        width: 500,
        height: 400,
    });
    let html = input_page(
        r#"<div id="ed" contenteditable="true" style="display:block;width:300px;height:60px;font-size:16px">A</div>
<script>
var ed = document.getElementById('ed');
ed.addEventListener('input', function () { document.title = 'txt=' + ed.textContent; });
</script>"#,
    );
    view.load_html(&html, None);
    assert_eq!(view.title(), "Input");
    assert!(!view.has_unsaved_input());
    view.click(150.0, 45.0);
    assert!(!view.has_unsaved_input());
    view.input_text("B");
    assert_eq!(view.title(), "txt=AB");
    assert!(view.rendered().text.contains("AB"));
    assert!(view.has_unsaved_input());
    view.key_down("Backspace");
    assert_eq!(view.title(), "txt=A");
    view.key_down("C");
    assert_eq!(view.title(), "txt=AC");
    assert!(view.has_unsaved_input());
    view.discard();
    assert!(!view.has_unsaved_input());
}

#[test]
fn mouse_move_down_up_and_window_focus_events() {
    let engine = engine();
    let session = engine.session("mousefocus");

    let mouse_html = input_page(
        r#"<div id="box" style="display:block;width:300px;height:100px;background:#eee">zone</div>
<script>
var ev = [];
var b = document.getElementById('box');
['mousemove', 'mousedown', 'mouseup'].forEach(function (t) {
  b.addEventListener(t, function (e) {
    ev.push(t + '@' + e.clientX + ',' + e.clientY + ':' + e.isTrusted);
    document.title = ev.join('|');
  });
});
</script>"#,
    );
    let mv = session.create_view(ViewOptions {
        width: 500,
        height: 400,
    });
    mv.load_html(&mouse_html, None);
    mv.mouse_move(10.0, 20.0);
    assert_eq!(mv.title(), "mousemove@10,20:true");
    mv.mouse_down(15.0, 25.0);
    assert_eq!(mv.title(), "mousemove@10,20:true|mousedown@15,25:true");
    mv.mouse_up(15.0, 25.0);
    assert_eq!(
        mv.title(),
        "mousemove@10,20:true|mousedown@15,25:true|mouseup@15,25:true"
    );

    let focus_html = input_page(
        r#"<script>
console.log('init:' + document.hasFocus());
window.addEventListener('focus', function () {
  console.log('focus:' + document.hasFocus());
  document.title = 'focus:' + document.hasFocus();
});
window.addEventListener('blur', function () {
  console.log('blur:' + document.hasFocus());
  document.title = 'blur:' + document.hasFocus();
});
</script>"#,
    );
    let fv = session.create_view(ViewOptions {
        width: 400,
        height: 300,
    });
    fv.load_html(&focus_html, None);
    assert!(!fv.is_focused());
    assert!(fv
        .rendered()
        .console_output
        .iter()
        .any(|l| l == "log: init:false"));
    fv.focus();
    assert!(fv.is_focused());
    assert_eq!(fv.title(), "focus:true");
    let console = fv.rendered().console_output;
    assert_eq!(
        console.iter().filter(|l| *l == "log: focus:true").count(),
        1,
        "console={console:?}"
    );
    fv.focus();
    assert_eq!(
        fv.rendered()
            .console_output
            .iter()
            .filter(|l| *l == "log: focus:true")
            .count(),
        1,
        "focusing an already focused view is a no-op"
    );
    fv.blur();
    assert!(!fv.is_focused());
    assert_eq!(fv.title(), "blur:false");
    assert!(fv
        .rendered()
        .console_output
        .iter()
        .any(|l| l == "log: blur:false"));
    fv.blur();
    assert_eq!(fv.title(), "blur:false");

    // A view focused before loading dispatches focus into the new page.
    let pre = session.create_view(ViewOptions {
        width: 400,
        height: 300,
    });
    pre.focus();
    assert!(pre.is_focused());
    pre.load_html(&focus_html, None);
    assert_eq!(pre.title(), "focus:true");
    let console = pre.rendered().console_output;
    assert!(
        console.iter().any(|l| l == "log: init:false"),
        "{console:?}"
    );
    assert!(
        console.iter().any(|l| l == "log: focus:true"),
        "{console:?}"
    );
}

// ---------------------------------------------------------------------------
// Cookies, HTTP cache, storage
// ---------------------------------------------------------------------------

#[test]
fn cookies_session_jar_httponly_fetch_and_script() {
    let server = TestServer::start(|req| {
        let path = req.path.split('?').next().unwrap_or("");
        match path {
            "/set" => Resp::html(&page_head(
                "Set",
                "",
                "<p>set</p><script>document.title = 'cookie=' + document.cookie;</script>",
            ))
            .header("Set-Cookie", "sid=abc; Path=/")
            .header("Set-Cookie", "hid=secret; HttpOnly; Path=/")
            .no_store(),
            "/api" => Resp::text(200, "api-ok").no_store(),
            "/check" => Resp::html(&page_head(
                "Check",
                "",
                r#"<div id="o">none</div><script>
fetch('/api').then(function (r) { return r.text(); }).then(function (t) {
  document.getElementById('o').textContent = 'api=' + t;
  document.title = 'api=' + t;
});
</script>"#,
            ))
            .no_store(),
            "/js-set" => Resp::html(&page_head(
                "JsSet",
                "",
                "<script>document.cookie = 'js=1; path=/'; document.title = 'after=' + document.cookie;</script>",
            ))
            .no_store(),
            "/js-check" => Resp::html(&page_head(
                "JsCheck",
                "",
                "<script>document.title = 'got=' + document.cookie;</script>",
            ))
            .no_store(),
            _ => Resp::text(404, "missing"),
        }
    });
    let engine = engine();
    let session = engine.session("cookies");
    let view = session.create_view(ViewOptions::default());

    view.navigate(&server.url("/set")).unwrap();
    assert_eq!(
        view.title(),
        "cookie=sid=abc",
        "HttpOnly cookies must be hidden from document.cookie"
    );
    assert_eq!(server.requests_for("/set").len(), 1);

    view.navigate(&server.url("/check")).unwrap();
    assert_eq!(view.title(), "api=api-ok");
    assert!(view.rendered().text.contains("api=api-ok"));
    let check_reqs = server.requests_for("/check");
    assert_eq!(check_reqs.len(), 1);
    let cookie = check_reqs[0].header("cookie");
    assert!(cookie.contains("sid=abc"), "cookie={cookie:?}");
    assert!(cookie.contains("hid=secret"), "cookie={cookie:?}");
    let api_reqs = server.requests_for("/api");
    assert_eq!(api_reqs.len(), 1);
    let api_cookie = api_reqs[0].header("cookie");
    assert!(api_cookie.contains("sid=abc"), "cookie={api_cookie:?}");
    assert!(api_cookie.contains("hid=secret"), "cookie={api_cookie:?}");

    view.navigate(&server.url("/js-set")).unwrap();
    assert_eq!(view.title(), "after=sid=abc; js=1");
    assert!(
        !view.title().contains("hid="),
        "HttpOnly cookie leaked through document.cookie: {}",
        view.title()
    );

    view.navigate(&server.url("/js-check")).unwrap();
    assert_eq!(view.title(), "got=sid=abc; js=1");
    let js_reqs = server.requests_for("/js-check");
    assert_eq!(js_reqs.len(), 1);
    let js_cookie = js_reqs[0].header("cookie");
    assert!(js_cookie.contains("js=1"), "cookie={js_cookie:?}");
    assert!(js_cookie.contains("sid=abc"), "cookie={js_cookie:?}");
    assert!(js_cookie.contains("hid=secret"), "cookie={js_cookie:?}");

    // Session cookies survive discard/restore of a view.
    view.discard();
    assert!(view.restore());
    assert_eq!(view.title(), "got=sid=abc; js=1");
    let js_reqs = server.requests_for("/js-check");
    assert_eq!(js_reqs.len(), 2);
    assert!(js_reqs[1].header("cookie").contains("js=1"));

    // Another session has its own empty cookie jar.
    let other = engine
        .session("cookies-other")
        .create_view(ViewOptions::default());
    other.navigate(&server.url("/js-check")).unwrap();
    assert_eq!(other.title(), "got=");
    let js_reqs = server.requests_for("/js-check");
    assert_eq!(js_reqs.len(), 3);
    assert_eq!(js_reqs[2].header("cookie"), "");
}

#[test]
fn http_cache_session_scope_reload_and_cookie_bypass() {
    let cached_hits = Arc::new(AtomicUsize::new(0));
    let counter = cached_hits.clone();
    let server = TestServer::start(move |req| match req.path.split('?').next().unwrap_or("") {
        "/cached" => {
            let n = counter.fetch_add(1, Ordering::SeqCst) + 1;
            Resp::html(&page(
                &format!("Cached hit {n}"),
                &format!("<p id=\"hit\">cached body {n}</p>"),
            ))
            .header("Cache-Control", "max-age=3600")
        }
        "/setcookie" => Resp::html(&page_head(
            "SetCookie done",
            "",
            "<script>document.cookie = 'c=1; path=/'; document.title = 'SetCookie done';</script>",
        ))
        .no_store(),
        _ => Resp::text(404, "missing"),
    });
    let engine = engine();
    let session_a = engine.session("cache-a");
    let v1 = session_a.create_view(ViewOptions::default());
    let v2 = session_a.create_view(ViewOptions::default());
    let v3 = engine
        .session("cache-b")
        .create_view(ViewOptions::default());
    let cached = server.url("/cached");

    v1.navigate(&cached).unwrap();
    assert_eq!(cached_hits.load(Ordering::SeqCst), 1);
    assert_eq!(v1.title(), "Cached hit 1");

    // Shared per-session cache: a second view does not hit the network.
    v2.navigate(&cached).unwrap();
    assert_eq!(cached_hits.load(Ordering::SeqCst), 1);
    assert_eq!(v2.title(), "Cached hit 1");

    // A different session has its own cache.
    v3.navigate(&cached).unwrap();
    assert_eq!(cached_hits.load(Ordering::SeqCst), 2);
    assert_eq!(v3.title(), "Cached hit 2");

    // Still fresh in session A.
    v1.navigate(&cached).unwrap();
    assert_eq!(cached_hits.load(Ordering::SeqCst), 2);
    assert_eq!(v1.title(), "Cached hit 1");

    // reload() bypasses the cache and refreshes the stored entry.
    assert!(v1.reload());
    assert_eq!(cached_hits.load(Ordering::SeqCst), 3);
    assert_eq!(v1.title(), "Cached hit 3");
    v1.navigate(&cached).unwrap();
    assert_eq!(cached_hits.load(Ordering::SeqCst), 3);
    assert_eq!(v1.title(), "Cached hit 3");

    // Requests that send a Cookie header bypass the cache and are not stored.
    v1.navigate(&server.url("/setcookie")).unwrap();
    assert_eq!(v1.title(), "SetCookie done");
    v1.navigate(&cached).unwrap();
    assert_eq!(cached_hits.load(Ordering::SeqCst), 4);
    assert_eq!(v1.title(), "Cached hit 4");
    let cached_reqs = server.requests_for("/cached");
    assert_eq!(cached_reqs.len(), 4);
    assert!(
        cached_reqs[3].header("cookie").contains("c=1"),
        "last cookie={:?}",
        cached_reqs[3].header("cookie")
    );
    assert!(cached_reqs[0].header("cookie").is_empty());
}

#[test]
fn storage_session_origin_scoping() {
    let server1 = TestServer::start(|req| {
        match req.path.split('?').next().unwrap_or("") {
        "/seed" => Resp::html(&page_head(
            "Seed",
            "",
            "<script>localStorage.setItem('shared', '1'); sessionStorage.setItem('tok', 'A'); document.title = 'Seeded';</script>",
        ))
        .no_store(),
        "/probe" => Resp::html(&page_head(
            "Probe",
            "",
            r#"<script>
var l = localStorage.getItem('shared');
var s = sessionStorage.getItem('tok');
document.title = 'L=' + l + ';S=' + s;
localStorage.setItem('probed', 'yes');
</script>"#,
        ))
        .no_store(),
        _ => Resp::text(404, "missing"),
    }
    });
    let server2 = TestServer::start(|req| match req.path.split('?').next().unwrap_or("") {
        "/probe2" => Resp::html(&page_head(
            "Probe2",
            "",
            "<script>document.title = 'otherL=' + localStorage.getItem('shared');</script>",
        ))
        .no_store(),
        _ => Resp::text(404, "missing"),
    });
    let engine = engine();
    let session1 = engine.session("storage-1");
    let v1 = session1.create_view(ViewOptions::default());
    let v2 = session1.create_view(ViewOptions::default());

    v1.navigate(&server1.url("/seed")).unwrap();
    assert_eq!(v1.title(), "Seeded");
    v1.navigate(&server1.url("/probe")).unwrap();
    assert_eq!(v1.title(), "L=1;S=A");

    // Another view in the session shares localStorage but not sessionStorage.
    v2.navigate(&server1.url("/probe")).unwrap();
    assert_eq!(v2.title(), "L=1;S=null");

    // sessionStorage does not survive discard(); localStorage does.
    v1.discard();
    assert!(v1.restore());
    assert_eq!(v1.title(), "L=1;S=null");
    v1.navigate(&server1.url("/probe")).unwrap();
    assert_eq!(v1.title(), "L=1;S=null");

    // Another session has a separate localStorage.
    let other = engine
        .session("storage-2")
        .create_view(ViewOptions::default());
    other.navigate(&server1.url("/probe")).unwrap();
    assert_eq!(other.title(), "L=null;S=null");

    // localStorage is keyed by origin (port included).
    let v4 = session1.create_view(ViewOptions::default());
    v4.navigate(&server2.url("/probe2")).unwrap();
    assert_eq!(v4.title(), "otherL=null");
    v4.navigate(&server1.url("/probe")).unwrap();
    assert_eq!(v4.title(), "L=1;S=null");
}

// ---------------------------------------------------------------------------
// Added: subresource cookies/cache, security and POST
// ---------------------------------------------------------------------------

fn tiny_png() -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, 1, 1);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().expect("png header");
        writer
            .write_image_data(&[255, 0, 0, 255])
            .expect("png data");
    }
    out
}

fn temp_file(ext: &str, bytes: &[u8]) -> PathBuf {
    let n = TEMP_SEQ.fetch_add(1, Ordering::SeqCst);
    let path = std::env::temp_dir().join(format!(
        "lean-engine-test-{}-{}.{}",
        std::process::id(),
        n,
        ext
    ));
    std::fs::write(&path, bytes).expect("write temp fixture");
    path
}

static TEMP_SEQ: AtomicUsize = AtomicUsize::new(1);

#[test]
fn subresources_send_session_cookies_and_use_session_cache() {
    let server = TestServer::start(|req| {
        match req.path.split('?').next().unwrap_or("") {
        "/page1" => Resp::html(&page_head(
            "Sub 1",
            r#"<link rel="stylesheet" href="/cookied/s.css"><link rel="stylesheet" href="/plain/s.css">"#,
            r#"<p>subresources</p><img src="/img/p.png" width="1" height="1">"#,
        ))
        .header("Set-Cookie", "theme=dark; Path=/cookied")
        .no_store(),
        "/page2" => Resp::html(&page_head(
            "Sub 2",
            r#"<link rel="stylesheet" href="/cookied/s.css"><link rel="stylesheet" href="/plain/s.css">"#,
            r#"<p>subresources</p><img src="/img/p.png" width="1" height="1">"#,
        ))
        .no_store(),
        "/cookied/s.css" => {
            Resp::bytes("text/css", b"p { color: rgb(200, 0, 0); }".to_vec())
                .header("Cache-Control", "max-age=3600")
        }
        "/plain/s.css" => {
            Resp::bytes("text/css", b"p { color: rgb(0, 0, 200); }".to_vec())
                .header("Cache-Control", "max-age=3600")
        }
        "/img/p.png" => Resp::bytes("image/png", tiny_png())
            .header("Cache-Control", "max-age=3600"),
        _ => Resp::text(404, "missing"),
    }
    });
    let engine = engine();
    let session = engine.session("subresources");
    let view = session.create_view(ViewOptions {
        width: 400,
        height: 300,
    });

    view.navigate(&server.url("/page1")).unwrap();
    assert_eq!(view.title(), "Sub 1");
    assert_eq!(server.requests_for("/cookied/s.css").len(), 1);
    assert_eq!(server.requests_for("/plain/s.css").len(), 1);
    assert_eq!(server.requests_for("/img/p.png").len(), 1);
    let css1 = &server.requests_for("/cookied/s.css")[0];
    assert!(
        css1.header("cookie").contains("theme=dark"),
        "stylesheet must receive session cookies, got {:?}",
        css1.header("cookie")
    );
    assert!(
        server.requests_for("/plain/s.css")[0]
            .header("cookie")
            .is_empty(),
        "path-scoped cookie must not leak to /plain"
    );

    view.navigate(&server.url("/page2")).unwrap();
    assert_eq!(view.title(), "Sub 2");
    // Cookie-carrying stylesheet responses bypass the cache and are refetched.
    let cookied = server.requests_for("/cookied/s.css");
    assert_eq!(
        cookied.len(),
        2,
        "cookie-bearing subresource should not be cached"
    );
    assert!(cookied[1].header("cookie").contains("theme=dark"));
    // Cookie-free fresh stylesheet and image responses come from the session cache.
    assert_eq!(
        server.requests_for("/plain/s.css").len(),
        1,
        "fresh stylesheet should be served from the session cache"
    );
    assert_eq!(
        server.requests_for("/img/p.png").len(),
        1,
        "fresh image should be served from the session cache"
    );
}

#[test]
fn web_page_cannot_load_local_file_stylesheet_or_image() {
    let css_path = temp_file(
        "css",
        b"html, body { background-color: rgb(255, 0, 0) !important; margin: 0; padding: 0; }",
    );
    let img_path = temp_file("png", &tiny_png());
    let css_url = Url::from_file_path(&css_path).unwrap().to_string();
    let img_url = Url::from_file_path(&img_path).unwrap().to_string();
    let body = format!(
        r#"<p>local files must stay blocked</p><img src="{}" width="4" height="4">"#,
        img_url
    );
    let head_extra = format!(r#"<link rel="stylesheet" href="{}">"#, css_url);
    let html = page_head("Local block", &head_extra, &body);
    let server = TestServer::start(move |_req| Resp::html(html.clone()).no_store());
    let engine = engine();
    let view = engine.session("local-block").create_view(ViewOptions {
        width: 320,
        height: 200,
    });

    view.navigate(&server.url("/page")).unwrap();
    assert_eq!(view.title(), "Local block");
    let rendered = view.rendered();
    assert_eq!(
        rendered.images_rendered, 0,
        "a web page must not render local file images"
    );
    let red_pixels = rendered
        .rgba
        .chunks_exact(4)
        .filter(|px| px[0] > 200 && px[1] < 50 && px[2] < 50)
        .count();
    assert_eq!(
        red_pixels, 0,
        "a web page must not apply a local file stylesheet"
    );
    let _ = std::fs::remove_file(css_path);
    let _ = std::fs::remove_file(img_path);
}

#[test]
fn post_form_submission_sends_urlencoded_body_and_is_not_cached() {
    let server = TestServer::start(|req| {
        let path = req.path.split('?').next().unwrap_or("");
        match (req.method.as_str(), path) {
            ("GET", "/form") => Resp::html(&page_head(
                "Post Form",
                "",
                r#"<form method="post" action="/submit">
<input name="q" value="hello world">
<input name="n" value="a&amp;b">
<input type="checkbox" name="cb" value="yes" checked>
</form>
<script>document.forms[0].requestSubmit();</script>"#,
            ))
            .no_store(),
            ("POST", "/submit") => Resp::html(&page("Posted", "<p id=\"out\">posted</p>"))
                .header("Set-Cookie", "posted=1; Path=/")
                .header("Cache-Control", "max-age=3600"),
            ("GET", "/check") => Resp::html(&page_head(
                "Check",
                "",
                "<script>document.title = 'cookie=' + document.cookie;</script>",
            ))
            .no_store(),
            _ => Resp::text(404, "missing"),
        }
    });
    let engine = engine();
    let session = engine.session("post-forms");
    let view = session.create_view(ViewOptions {
        width: 500,
        height: 300,
    });

    view.navigate(&server.url("/form")).unwrap();
    assert_eq!(view.title(), "Posted");
    assert_eq!(view.url(), server.url("/submit"));
    assert!(view.rendered().text.contains("posted"));
    assert_eq!(view.history().len(), 2);
    assert_eq!(view.history()[1].url, server.url("/submit"));

    let posts = server.requests_for("/submit");
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0].method, "POST");
    assert_eq!(posts[0].path, "/submit");
    assert_eq!(posts[0].body, "q=hello%20world&n=a%26b&cb=yes");
    assert!(posts[0]
        .header("content-type")
        .to_ascii_lowercase()
        .contains("application/x-www-form-urlencoded"));

    // Set-Cookie on the POST response is applied to the session jar.
    view.navigate(&server.url("/check")).unwrap();
    assert_eq!(view.title(), "cookie=posted=1");

    // A POST response with max-age is never stored/served from the HTTP cache:
    // submitting the form again must reach the server again.
    view.navigate(&server.url("/form")).unwrap();
    assert_eq!(view.title(), "Posted");
    assert_eq!(
        server.requests_for("/submit").len(),
        2,
        "POST responses must not be served from the HTTP cache"
    );
}
