//! Networking: HTTP(S) fetching through ureq, plus local file loading.

use std::io::Read;
use std::time::Duration;
use url::Url;

pub const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) LeanEngine/0.1";

pub struct FetchResult {
    pub final_url: Url,
    pub status: u16,
    pub content_type: Option<String>,
    pub body: Vec<u8>,
    pub truncated: bool,
    /// Every response header, name lower-cased, in wire order (duplicates
    /// such as multiple `Set-Cookie` lines are kept). Used by the M4 session
    /// layer for cookies and caching; the render pipeline ignores it.
    pub headers: Vec<(String, String)>,
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(30))
        .user_agent(USER_AGENT)
        .build()
}

/// Fetch a URL with GET. HTTP error statuses (4xx/5xx) are returned as normal
/// results so the caller can render an error page or inspect the body.
pub fn fetch(url: &Url, max_bytes: usize) -> Result<FetchResult, String> {
    fetch_with_headers(url, max_bytes, &[])
}

/// Like [`fetch`], but sends extra request headers (e.g. `Cookie`).
pub fn fetch_with_headers(
    url: &Url,
    max_bytes: usize,
    extra_headers: &[(&str, &str)],
) -> Result<FetchResult, String> {
    fetch_request(url, max_bytes, extra_headers, None)
}

/// POST `body` with extra request headers (e.g. `Content-Type`, `Cookie`).
/// HTTP error statuses are returned as normal results like [`fetch`].
pub fn fetch_with_body(
    url: &Url,
    max_bytes: usize,
    extra_headers: &[(&str, &str)],
    body: &[u8],
) -> Result<FetchResult, String> {
    fetch_request(url, max_bytes, extra_headers, Some(body))
}

fn fetch_request(
    url: &Url,
    max_bytes: usize,
    extra_headers: &[(&str, &str)],
    body: Option<&[u8]>,
) -> Result<FetchResult, String> {
    let agent = agent();
    let mut request = match body {
        Some(_) => agent.post(url.as_str()),
        None => agent.get(url.as_str()),
    };
    for (name, value) in extra_headers {
        request = request.set(name, value);
    }

    let sent = match body {
        Some(bytes) => request.send_bytes(bytes),
        None => request.call(),
    };
    let resp = match sent {
        Ok(r) => r,
        Err(ureq::Error::Status(_, r)) => r,
        Err(e) => return Err(format!("request failed for {url}: {e}")),
    };

    let final_url = Url::parse(resp.get_url()).unwrap_or_else(|_| url.clone());

    // If a redirect (or any response) ends up pointing to a file: URL, block it
    // so a web page cannot be redirected onto the local filesystem.
    if final_url.scheme() == "file" {
        return Err("redirect to file: URL blocked".to_string());
    }

    let status = resp.status();
    let content_type = resp.header("content-type").map(|s| s.to_string());

    let mut headers = Vec::new();
    for name in resp.headers_names() {
        for value in resp.all(&name) {
            headers.push((name.clone(), value.to_string()));
        }
    }

    let mut body = Vec::new();
    let mut reader = resp.into_reader().take((max_bytes as u64) + 1);
    reader
        .read_to_end(&mut body)
        .map_err(|e| format!("reading response failed: {e}"))?;
    let truncated = body.len() > max_bytes;
    if truncated {
        body.truncate(max_bytes);
    }

    Ok(FetchResult {
        final_url,
        status,
        content_type,
        body,
        truncated,
        headers,
    })
}

/// Returns `true` when a document with `doc_url` is allowed to load `file:` URLs.
/// `true` when doc_url is `None` (no document URL, e.g. a purely local file page)
/// or when the document URL's scheme is `file`. `false` for `http`/`https` (web
/// pages block file access) and for any other non‑file scheme (treated as a web
/// origin).
pub fn file_scheme_allowed(doc_url: Option<&Url>) -> bool {
    match doc_url {
        None => true,                            // no URL → local-page, allow file:
        Some(u) if u.scheme() == "file" => true, // file:// page → allow file:
        Some(_) => false,                        // http/https or any other scheme → block
    }
}

/// Resolve a link / image reference against a base URL. Returns `None` for
/// fragments and non-fetchable schemes.
pub fn resolve(base: &Url, href: &str) -> Option<Url> {
    let href = href.trim();
    if href.is_empty() || href.starts_with('#') {
        return None;
    }
    let lower = href.to_ascii_lowercase();
    if lower.starts_with("javascript:")
        || lower.starts_with("mailto:")
        || lower.starts_with("tel:")
        || lower.starts_with("data:")
    {
        return None;
    }
    base.join(href).ok()
}

/// Load bytes from an `http`, `https` or `file` URL.
pub fn load(url: &Url, max_bytes: usize) -> Result<Vec<u8>, String> {
    match url.scheme() {
        "file" => {
            let path = url
                .to_file_path()
                .map_err(|_| format!("invalid file url: {url}"))?;
            std::fs::read(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))
        }
        "http" | "https" => Ok(fetch(url, max_bytes)?.body),
        other => Err(format!("unsupported scheme: {other}")),
    }
}

/// Load a subresource (stylesheet, image) with optional session cookies/cache.
/// Enforces the same `file:` origin restriction as page scripts and `fetch()`:
/// a non-`file` document (`http`/`https`) may not load `file:` subresources.
pub fn load_resource(
    session: Option<&crate::cache::SessionNet>,
    url: &Url,
    max_bytes: usize,
    doc_url: Option<&Url>,
) -> Result<Vec<u8>, String> {
    match session {
        Some(net) => net.load(url, max_bytes, doc_url),
        None => {
            if url.scheme() == "file" && !file_scheme_allowed(doc_url) {
                return Err("file: URLs are blocked for web pages".to_string());
            }
            load(url, max_bytes)
        }
    }
}
