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
}

/// Fetch a URL with GET. HTTP error statuses (4xx/5xx) are returned as normal
/// results so the caller can render an error page or inspect the body.
pub fn fetch(url: &Url, max_bytes: usize) -> Result<FetchResult, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(30))
        .user_agent(USER_AGENT)
        .build();

    let resp = match agent.get(url.as_str()).call() {
        Ok(r) => r,
        Err(ureq::Error::Status(_, r)) => r,
        Err(e) => return Err(format!("request failed for {url}: {e}")),
    };

    let status = resp.status();
    let content_type = resp.header("content-type").map(|s| s.to_string());
    let final_url = Url::parse(resp.get_url()).unwrap_or_else(|_| url.clone());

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
    })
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
