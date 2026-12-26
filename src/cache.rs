//! Fresh-only HTTP cache for the M4 session layer. GET responses with a
//! positive `Cache-Control: max-age` or a future `Expires` are stored and
//! reused without revalidation until they go stale. Everything else
//! (`no-store`, `no-cache`, private responses, cookie-carrying requests,
//! cookie-setting responses) bypasses the cache.
//!
//! The cache lives in memory for the lifetime of the session and is capped
//! by both a per-entry and a session byte budget (see `EngineConfig`).

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use url::Url;

use crate::cookies::CookieJar;
use crate::net::FetchResult;

#[derive(Clone, Debug)]
struct Entry {
    url: String,
    stored_at: u64,
    fresh_for: u64,
    status: u16,
    content_type: Option<String>,
    body: Vec<u8>,
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Read a comma/space separated directive list and return the integer value
/// of `name=...` (max-age, s-maxage). `no-store` / `no-cache` are detected
/// separately because they forbid caching entirely.
fn directive_u64(lower: &str, name: &str) -> Option<u64> {
    for part in lower.split(',') {
        let part = part.trim();
        let (key, val) = match part.find('=') {
            Some(i) => (part[..i].trim(), Some(part[i + 1..].trim())),
            None => (part, None),
        };
        if key.eq_ignore_ascii_case(name) {
            if let Some(v) = val {
                if let Ok(n) = v.parse::<u64>() {
                    return Some(n);
                }
            }
        }
    }
    None
}

fn has_directive(lower: &str, name: &str) -> bool {
    lower.split(',').any(|p| {
        p.trim()
            .split('=')
            .next()
            .map(|k| k.trim().eq_ignore_ascii_case(name))
            .unwrap_or(false)
    })
}

/// Decide how long a response may be served from the cache.
fn freshness(lower_headers: &[String], now: u64) -> Option<u64> {
    for h in lower_headers {
        if let Some(rest) = h.strip_prefix("cache-control:") {
            let rest = rest.trim();
            if has_directive(rest, "no-store") || has_directive(rest, "no-cache") {
                return None;
            }
            // `s-maxage` only applies to shared caches; this is a private
            // per-session cache, so only `max-age` is honoured.
            if let Some(age) = directive_u64(rest, "max-age") {
                return Some(age);
            }
        }
    }
    for h in lower_headers {
        if let Some(rest) = h.strip_prefix("expires:") {
            if let Some(t) = crate::cookies::parse_http_date(rest.trim()) {
                return Some(t.saturating_sub(now));
            }
        }
    }
    None
}

/// In-memory HTTP cache of one session.
#[derive(Debug)]
pub struct HttpCache {
    entries: Vec<Entry>,
    max_entry_bytes: usize,
    max_total_bytes: usize,
    bytes: usize,
}

impl HttpCache {
    pub fn new(max_entry_bytes: usize, max_total_bytes: usize) -> HttpCache {
        HttpCache {
            entries: Vec::new(),
            max_entry_bytes,
            max_total_bytes,
            bytes: 0,
        }
    }

    fn evict(&mut self) {
        while self.bytes > self.max_total_bytes {
            match self.entries.first() {
                Some(e) => {
                    self.bytes = self.bytes.saturating_sub(e.body.len());
                    self.entries.remove(0);
                }
                None => break,
            }
        }
    }

    fn find(&self, url: &Url) -> Option<usize> {
        self.entries.iter().position(|e| e.url == url.as_str())
    }

    /// A fresh cached response for `url`, or `None`.
    pub fn lookup(&self, url: &Url) -> Option<FetchResult> {
        let now = now_unix();
        let idx = self.find(url)?;
        let e = &self.entries[idx];
        if now >= e.stored_at.saturating_add(e.fresh_for) {
            return None;
        }
        Some(FetchResult {
            final_url: url.clone(),
            status: e.status,
            content_type: e.content_type.clone(),
            body: e.body.clone(),
            truncated: false,
            headers: Vec::new(),
        })
    }

    /// Store a response if it is cacheable.
    ///
    /// `sent_cookie` / `set_cookie` describe the request: requests that
    /// carried a Cookie header and responses that set cookies are never
    /// cached, because a second viewer could otherwise read the first
    /// viewer's personalised content.
    pub fn store(
        &mut self,
        url: &Url,
        result: &FetchResult,
        lower_headers: &[String],
        sent_cookie: bool,
        set_cookie: bool,
    ) {
        if sent_cookie || set_cookie {
            return;
        }
        // Only complete 200 responses are cached. Caching a redirect, 204,
        // 206 or 5xx response under the request URL would poison later loads
        // of that URL with the wrong body/status.
        if result.status != 200 {
            return;
        }
        let now = now_unix();
        let Some(fresh_for) = freshness(lower_headers, now) else {
            return;
        };
        if fresh_for == 0 || result.body.len() > self.max_entry_bytes || result.body.is_empty() {
            return;
        }
        let url_key = url.as_str().to_string();
        let entry = Entry {
            url: url_key,
            stored_at: now,
            fresh_for,
            status: result.status,
            content_type: result.content_type.clone(),
            body: result.body.clone(),
        };
        if let Some(idx) = self.find(url) {
            let old = self.entries.remove(idx);
            self.bytes = self.bytes.saturating_sub(old.body.len());
        }
        self.bytes += entry.body.len();
        self.entries.push(entry);
        self.evict();
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Session-scoped network helper: uses one [`CookieJar`] and [`HttpCache`]
/// for main documents, scripts, `fetch()`, stylesheets and images.
///
/// Cloneable and cheap; the jar and cache are shared with the session.
#[derive(Clone)]
pub struct SessionNet {
    pub cookies: Rc<RefCell<CookieJar>>,
    pub cache: Rc<RefCell<HttpCache>>,
}

impl SessionNet {
    pub fn new(cookies: Rc<RefCell<CookieJar>>, cache: Rc<RefCell<HttpCache>>) -> SessionNet {
        SessionNet { cookies, cache }
    }

    /// Fetch an `http(s)` resource with session cookies and the fresh-only
    /// cache. When `bypass_cache` is true (reload) the lookup is skipped but a
    /// cacheable response still refreshes the cache. No initiating document is
    /// known here, so SameSite cookie filtering is not applied.
    pub fn fetch(
        &self,
        url: &Url,
        max_bytes: usize,
        bypass_cache: bool,
    ) -> Result<FetchResult, String> {
        self.fetch_with_context(url, max_bytes, bypass_cache, None, false)
    }

    /// Like [`SessionNet::fetch`], but with the [`crate::cookies::site_of`]
    /// value of the initiating document (`None` when unknown) and whether the
    /// request is a top-level navigation, so SameSite rules can be enforced.
    pub fn fetch_with_context(
        &self,
        url: &Url,
        max_bytes: usize,
        bypass_cache: bool,
        initiator_site: Option<&str>,
        top_level: bool,
    ) -> Result<FetchResult, String> {
        let max_bytes = max_bytes.max(1);
        let cookie_hdr =
            self.cookies
                .borrow()
                .header_for_request(url, true, initiator_site, top_level);
        let sent_cookie = !cookie_hdr.is_empty();
        if !bypass_cache && !sent_cookie {
            if let Some(hit) = self.cache.borrow().lookup(url) {
                let mut result = hit;
                if result.body.len() > max_bytes {
                    result.body.truncate(max_bytes);
                    result.truncated = true;
                }
                return Ok(result);
            }
        }
        let extra: Vec<(&str, &str)> = if sent_cookie {
            vec![("Cookie", cookie_hdr.as_str())]
        } else {
            Vec::new()
        };
        let result = crate::net::fetch_with_headers(url, max_bytes, &extra)?;
        let mut set_cookie = false;
        {
            let mut jar = self.cookies.borrow_mut();
            for (name, value) in &result.headers {
                if name.eq_ignore_ascii_case("set-cookie") {
                    jar.store(&result.final_url, value);
                    set_cookie = true;
                }
            }
        }
        {
            let lower_headers: Vec<String> = result
                .headers
                .iter()
                .map(|(k, v)| format!("{k}: {v}"))
                .collect();
            self.cache
                .borrow_mut()
                .store(url, &result, &lower_headers, sent_cookie, set_cookie);
        }
        Ok(result)
    }

    /// POST an `application/x-www-form-urlencoded` (or other) body with the
    /// session cookies. POST responses are never served from or stored in the
    /// HTTP cache, but `Set-Cookie` headers are applied to the jar.
    pub fn post(
        &self,
        url: &Url,
        max_bytes: usize,
        content_type: &str,
        body: &[u8],
    ) -> Result<FetchResult, String> {
        self.post_with_context(url, max_bytes, content_type, body, None, false)
    }

    /// Like [`SessionNet::post`], with SameSite context for the initiating
    /// document (forms are top-level navigations).
    pub fn post_with_context(
        &self,
        url: &Url,
        max_bytes: usize,
        content_type: &str,
        body: &[u8],
        initiator_site: Option<&str>,
        top_level: bool,
    ) -> Result<FetchResult, String> {
        let cookie_hdr =
            self.cookies
                .borrow()
                .header_for_request(url, true, initiator_site, top_level);
        let mut extra: Vec<(&str, &str)> = vec![("Content-Type", content_type)];
        if !cookie_hdr.is_empty() {
            extra.push(("Cookie", cookie_hdr.as_str()));
        }
        let result = crate::net::fetch_with_body(url, max_bytes.max(1), &extra, body)?;
        let mut jar = self.cookies.borrow_mut();
        for (name, value) in &result.headers {
            if name.eq_ignore_ascii_case("set-cookie") {
                jar.store(&result.final_url, value);
            }
        }
        Ok(result)
    }

    /// Load an `http(s)`/`file` subresource for a document whose URL is
    /// `doc_url`. Web (`http(s)`/non-file) documents may not read `file:` URLs;
    /// file resources are truncated to `max_bytes`.
    pub fn load(
        &self,
        url: &Url,
        max_bytes: usize,
        doc_url: Option<&Url>,
    ) -> Result<Vec<u8>, String> {
        match url.scheme() {
            "file" => {
                if !crate::net::file_scheme_allowed(doc_url) {
                    return Err("file: URLs are blocked for web pages".to_string());
                }
                let path = url
                    .to_file_path()
                    .map_err(|_| format!("invalid file url: {url}"))?;
                let mut bytes = std::fs::read(&path)
                    .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
                if bytes.len() > max_bytes {
                    bytes.truncate(max_bytes);
                }
                Ok(bytes)
            }
            "http" | "https" => {
                let initiator = doc_url.map(crate::cookies::site_of);
                Ok(self
                    .fetch_with_context(url, max_bytes, false, initiator.as_deref(), false)?
                    .body)
            }
            other => Err(format!("unsupported scheme: {other}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(body: &str) -> FetchResult {
        FetchResult {
            final_url: Url::parse("http://127.0.0.1:8080/x").unwrap(),
            status: 200,
            content_type: Some("text/html".to_string()),
            body: body.as_bytes().to_vec(),
            truncated: false,
            headers: Vec::new(),
        }
    }

    #[test]
    fn max_age_is_cached_and_served() {
        let mut c = HttpCache::new(1024, 4096);
        let url = Url::parse("http://127.0.0.1:8080/x").unwrap();
        c.store(
            &url,
            &result("hi"),
            &["cache-control: max-age=60".to_string()],
            false,
            false,
        );
        assert_eq!(c.len(), 1);
        let hit = c.lookup(&url).unwrap();
        assert_eq!(String::from_utf8_lossy(&hit.body), "hi");
    }

    #[test]
    fn no_store_and_cookie_requests_are_not_cached() {
        let mut c = HttpCache::new(1024, 4096);
        let url = Url::parse("http://127.0.0.1:8080/x").unwrap();
        c.store(
            &url,
            &result("a"),
            &["cache-control: no-store".to_string()],
            false,
            false,
        );
        assert!(c.is_empty());
        c.store(
            &url,
            &result("b"),
            &["cache-control: max-age=60".to_string()],
            true,
            false,
        );
        assert!(c.is_empty());
        c.store(
            &url,
            &result("c"),
            &["cache-control: max-age=60".to_string()],
            false,
            true,
        );
        assert!(c.is_empty());
        c.store(
            &url,
            &result("d"),
            &["cache-control: max-age=0".to_string()],
            false,
            false,
        );
        assert!(c.is_empty());
    }

    #[test]
    fn non_200_and_s_maxage_are_not_cached() {
        let mut c = HttpCache::new(1024, 4096);
        let url = Url::parse("http://127.0.0.1:8080/x").unwrap();
        let mut r = result("err");
        r.status = 500;
        c.store(
            &url,
            &r,
            &["cache-control: max-age=60".to_string()],
            false,
            false,
        );
        assert!(c.is_empty(), "a 500 response must not be cached");
        let mut r2 = result("partial");
        r2.status = 206;
        c.store(
            &url,
            &r2,
            &["cache-control: max-age=60".to_string()],
            false,
            false,
        );
        assert!(c.is_empty(), "a 206 response must not be cached");
        c.store(
            &url,
            &result("shared"),
            &["cache-control: s-maxage=60".to_string()],
            false,
            false,
        );
        assert!(c.is_empty(), "s-maxage is for shared caches only");
    }

    #[test]
    fn expires_header_sets_freshness() {
        let mut c = HttpCache::new(1024, 4096);
        let url = Url::parse("http://127.0.0.1:8080/x").unwrap();
        let future = now_unix() + 3600;
        let date = crate::cookies::parse_http_date("Thu, 01 Jan 1970 00:00:00 GMT").unwrap();
        let _ = date;
        let hdr = format!("expires: {}", http_date(future));
        c.store(&url, &result("e"), &[hdr], false, false);
        assert_eq!(c.len(), 1, "a future Expires must be cacheable");
    }

    fn http_date(t: u64) -> String {
        // Only used to build a plausible header; the parser accepts the
        // `day mon year hh:mm:ss` shape regardless of the weekday.
        let days = t / 86_400;
        let rem = t % 86_400;
        let (h, mi, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
        let mut year = 1970i64;
        let mut d = days as i64;
        loop {
            let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
            let len = if leap { 366 } else { 365 };
            if d >= len {
                d -= len;
                year += 1;
            } else {
                break;
            }
        }
        let months = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
        let mut m = 0usize;
        while d >= months[m] as i64 {
            d -= months[m] as i64;
            m += 1;
        }
        format!(
            "Fri, {:02} {} {year} {h:02}:{mi:02}:{s:02} GMT",
            d + 1,
            ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][m]
        )
    }

    #[test]
    fn session_budget_evicts_oldest() {
        let mut c = HttpCache::new(100, 150);
        let a = Url::parse("http://127.0.0.1:8080/a").unwrap();
        let b = Url::parse("http://127.0.0.1:8080/b").unwrap();
        let r = || FetchResult {
            final_url: Url::parse("http://127.0.0.1:8080/a").unwrap(),
            status: 200,
            content_type: None,
            body: vec![b'x'; 100],
            truncated: false,
            headers: Vec::new(),
        };
        c.store(
            &a,
            &r(),
            &["cache-control: max-age=60".to_string()],
            false,
            false,
        );
        c.store(
            &b,
            &r(),
            &["cache-control: max-age=60".to_string()],
            false,
            false,
        );
        assert_eq!(c.len(), 1);
        assert!(c.lookup(&b).is_some());
        assert!(
            c.lookup(&a).is_none(),
            "the oldest entry must be evicted first"
        );
    }
}
