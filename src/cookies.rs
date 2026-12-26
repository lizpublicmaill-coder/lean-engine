//! Cookie jar used by the M4 session layer: RFC 6265-style parsing and
//! matching for `Set-Cookie` / `document.cookie`, scoped to one [`crate::session::Session`].
//!
//! Cookies are in-memory for the lifetime of the session. `Expires` is parsed
//! with a small RFC 1123 reader (the only format servers and our tests emit);
//! `Max-Age` always wins over `Expires`.

use std::time::{SystemTime, UNIX_EPOCH};

use url::Url;

const MAX_COOKIES: usize = 512;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cookie {
    pub name: String,
    pub value: String,
    /// Lower-case domain without a leading dot.
    pub domain: String,
    /// True when the cookie may only be sent to exactly `domain` (no Domain attribute).
    pub host_only: bool,
    pub path: String,
    pub secure: bool,
    pub http_only: bool,
    /// Unix seconds after which the cookie is invalid; `None` = session cookie.
    pub expires: Option<u64>,
}

impl Cookie {
    fn is_expired(&self, now: u64) -> bool {
        matches!(self.expires, Some(t) if t <= now)
    }
}

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Parse an HTTP date such as `Thu, 01 Jan 1970 00:00:00 GMT` into Unix
/// seconds. Returns `None` for anything that does not look like that layout.
pub fn parse_http_date(text: &str) -> Option<u64> {
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let clean = text.trim().trim_end_matches("GMT").trim();
    let tokens: Vec<&str> = clean.split_whitespace().collect();
    if tokens.len() < 4 {
        return None;
    }
    // "Thu, 01 Jan 1970 00:00:00" -> day at 1, month at 2, year at 3, time at 4.
    let (day_tok, month_tok, year_tok, time_tok) = if tokens[0].ends_with(',')
        || tokens[0].len() <= 4 && !tokens[0].chars().all(|c| c.is_ascii_digit())
    {
        (
            tokens.get(1)?,
            tokens.get(2)?,
            tokens.get(3)?,
            tokens.get(4)?,
        )
    } else {
        (
            tokens.first()?,
            tokens.get(1)?,
            tokens.get(2)?,
            tokens.get(3)?,
        )
    };
    let day: i64 = day_tok.parse().ok()?;
    let mon = MONTHS
        .iter()
        .position(|m| m.eq_ignore_ascii_case(month_tok))? as i64
        + 1;
    let year: i64 = year_tok.parse().ok()?;
    let mut time = time_tok.split(':');
    let h: i64 = time.next()?.parse().ok()?;
    let mi: i64 = time.next()?.parse().ok()?;
    let s: i64 = time.next().unwrap_or("0").parse().ok()?;
    let days = days_from_civil(year, mon, day);
    let secs = days * 86_400 + h * 3600 + mi * 60 + s;
    Some(secs.max(0) as u64)
}

fn default_path(url_path: &str) -> String {
    if !url_path.starts_with('/') {
        return "/".to_string();
    }
    match url_path.rfind('/') {
        Some(0) | None => "/".to_string(),
        Some(pos) => url_path[..pos].to_string(),
    }
}

fn request_path(url: &Url) -> &str {
    let p = url.path();
    if p.is_empty() {
        "/"
    } else {
        p
    }
}

fn host_of(url: &Url) -> Option<String> {
    url.host_str().map(|h| h.to_ascii_lowercase())
}

fn path_matches(cookie_path: &str, req_path: &str) -> bool {
    if req_path == cookie_path {
        return true;
    }
    if !req_path.starts_with(cookie_path) {
        return false;
    }
    cookie_path.ends_with('/') || req_path.as_bytes().get(cookie_path.len()) == Some(&b'/')
}

/// Approximate public-suffix check for the `Domain` attribute. A server may
/// not set a cookie for a bare TLD ("com") or for a well-known shared hosting
/// suffix it does not own, which would let one site plant cookies for every
/// other site under that suffix. (A full Public Suffix List is future work.)
fn is_public_suffix(d: &str) -> bool {
    if !d.contains('.') {
        return true;
    }
    const SHARED: &[&str] = &[
        "co.uk",
        "org.uk",
        "ac.uk",
        "gov.uk",
        "me.uk",
        "com.au",
        "net.au",
        "org.au",
        "co.jp",
        "ne.jp",
        "or.jp",
        "com.br",
        "com.cn",
        "net.cn",
        "org.cn",
        "com.mx",
        "co.in",
        "co.nz",
        "co.za",
        "com.tr",
        "com.sg",
        "com.hk",
        "com.tw",
        "github.io",
        "gitlab.io",
        "appspot.com",
        "herokuapp.com",
        "blogspot.com",
        "pages.dev",
        "workers.dev",
        "vercel.app",
        "netlify.app",
        "cloudfront.net",
    ];
    SHARED.iter().any(|s| *s == d)
}

fn has_ctl(s: &str) -> bool {
    s.chars().any(|c| (c as u32) < 0x20 || c == '\x7f')
}

fn domain_matches(cookie: &Cookie, host: &str) -> bool {
    if cookie.host_only {
        host == cookie.domain
    } else {
        host == cookie.domain || host.ends_with(&format!(".{}", cookie.domain))
    }
}

/// Parse a `Set-Cookie` value in the context of the request URL. Returns
/// `None` for syntactically invalid cookies or for a `Domain` attribute the
/// request host does not belong to.
pub fn parse_set_cookie(url: &Url, header: &str, now: u64) -> Option<Cookie> {
    let host = host_of(url)?;
    let mut parts = header.split(';');
    let first = parts.next()?.trim();
    let eq = first.find('=')?;
    let name = first[..eq].trim();
    let value = first[eq + 1..].trim();
    if name.is_empty() || has_ctl(name) || has_ctl(value) {
        return None;
    }
    let mut cookie = Cookie {
        name: name.to_string(),
        value: value.to_string(),
        domain: host.clone(),
        host_only: true,
        path: default_path(request_path(url)),
        secure: false,
        http_only: false,
        expires: None,
    };
    for attr in parts {
        let attr = attr.trim();
        if attr.is_empty() {
            continue;
        }
        let (key, val) = match attr.find('=') {
            Some(i) => (
                attr[..i].trim().to_ascii_lowercase(),
                Some(attr[i + 1..].trim()),
            ),
            None => (attr.to_ascii_lowercase(), None),
        };
        match key.as_str() {
            "domain" => {
                if let Some(d) = val {
                    let d = d.trim_start_matches('.').to_ascii_lowercase();
                    if d.is_empty() {
                        continue;
                    }
                    // IP-address hosts: ignore the Domain attribute entirely.
                    if host.parse::<std::net::IpAddr>().is_ok() {
                        continue;
                    }
                    let allowed = host == d || host.ends_with(&format!(".{d}"));
                    if !allowed || is_public_suffix(&d) {
                        return None;
                    }
                    cookie.domain = d;
                    cookie.host_only = false;
                }
            }
            "path" => {
                if let Some(p) = val {
                    if p.starts_with('/') {
                        cookie.path = p.to_string();
                    }
                }
            }
            "max-age" => {
                if let Some(v) = val {
                    if let Ok(secs) = v.parse::<i64>() {
                        cookie.expires = Some(if secs <= 0 {
                            0
                        } else {
                            now.saturating_add(secs as u64)
                        });
                    }
                }
            }
            "expires" => {
                // Max-Age wins even when it appeared earlier; only fill in
                // when no Max-Age was accepted.
                if cookie.expires.is_none() {
                    if let Some(t) = val.and_then(parse_http_date) {
                        cookie.expires = Some(t);
                    }
                }
            }
            "secure" => cookie.secure = true,
            "httponly" => cookie.http_only = true,
            _ => {}
        }
    }
    // A Secure cookie may only be created by a secure origin; otherwise an
    // on-path attacker on plain HTTP could plant a cookie that is then sent
    // over HTTPS.
    if cookie.secure && !matches!(url.scheme(), "https" | "wss") {
        return None;
    }
    Some(cookie)
}

/// The cookies of one browsing session.
#[derive(Clone, Debug, Default)]
pub struct CookieJar {
    cookies: Vec<Cookie>,
}

impl CookieJar {
    pub fn new() -> CookieJar {
        CookieJar::default()
    }

    fn remove_matching(&mut self, c: &Cookie) {
        self.cookies.retain(|old| {
            !(old.name == c.name
                && old.domain == c.domain
                && old.path == c.path
                && old.host_only == c.host_only)
        });
    }

    /// Store a parsed cookie, deleting any cookie it replaces and dropping
    /// already-expired cookies.
    pub fn store_cookie(&mut self, c: Cookie) {
        // Defense in depth for cookies built without `parse_set_cookie`:
        // never let a control character reach a Cookie request header.
        if c.name.is_empty() || has_ctl(&c.name) || has_ctl(&c.value) {
            return;
        }
        let now = now_unix();
        self.remove_expired(now);
        self.remove_matching(&c);
        if c.is_expired(now) {
            return;
        }
        if self.cookies.len() >= MAX_COOKIES {
            self.cookies.remove(0);
        }
        self.cookies.push(c);
    }

    /// Apply a `Set-Cookie` header received from `url`.
    pub fn store(&mut self, url: &Url, set_cookie: &str) {
        if let Some(c) = parse_set_cookie(url, set_cookie, now_unix()) {
            self.store_cookie(c);
        }
    }

    /// Apply a `document.cookie = ...` assignment for a page at `url`.
    /// Scripts cannot mark cookies HttpOnly, and `Domain`/`Path` follow the
    /// same rules as a server-set cookie.
    pub fn set_script_cookie(&mut self, url: &Url, text: &str) {
        if let Some(mut c) = parse_set_cookie(url, text, now_unix()) {
            c.http_only = false;
            self.store_cookie(c);
        }
    }

    /// Cookie header value for a request to `url`. `include_http_only` is true
    /// for HTTP requests and false for `document.cookie`.
    pub fn header_for(&self, url: &Url, include_http_only: bool) -> String {
        let host = match host_of(url) {
            Some(h) => h,
            None => return String::new(),
        };
        let req_path = request_path(url);
        let is_secure = matches!(url.scheme(), "https" | "wss");
        let now = now_unix();
        let mut out = Vec::new();
        for c in &self.cookies {
            if c.is_expired(now) {
                continue;
            }
            if c.http_only && !include_http_only {
                continue;
            }
            if c.secure && !is_secure {
                continue;
            }
            if !domain_matches(c, &host) || !path_matches(&c.path, req_path) {
                continue;
            }
            out.push(format!("{}={}", c.name, c.value));
        }
        out.join("; ")
    }

    pub fn remove_expired(&mut self, now: u64) {
        self.cookies.retain(|c| !c.is_expired(now));
    }

    pub fn clear(&mut self) {
        self.cookies.clear();
    }

    pub fn len(&self) -> usize {
        self.cookies.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cookies.is_empty()
    }

    pub fn cookies(&self) -> &[Cookie] {
        &self.cookies
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn stores_and_matches_host_cookies() {
        let mut jar = CookieJar::new();
        let now = 1_700_000_000;
        let c = parse_set_cookie(&u("http://127.0.0.1:8080/a/b"), "sid=abc; Path=/", now).unwrap();
        jar.store_cookie(c);
        assert_eq!(
            jar.header_for(&u("http://127.0.0.1:8080/a/c"), true),
            "sid=abc"
        );
        let other = parse_set_cookie(&u("http://localhost:8080/"), "x=1", now).unwrap();
        jar.store_cookie(other);
        assert_eq!(
            jar.header_for(&u("http://127.0.0.1:8080/"), true),
            "sid=abc"
        );
        assert_eq!(jar.header_for(&u("http://localhost:8080/"), true), "x=1");
    }

    #[test]
    fn path_domain_secure_and_httponly_rules() {
        let now = 1_700_000_000;
        let c = parse_set_cookie(
            &u("http://example.com/app/page"),
            "p=1; Path=/app; HttpOnly; Max-Age=315360000",
            now,
        )
        .unwrap();
        assert_eq!(c.path, "/app");
        assert!(c.http_only);
        let mut jar = CookieJar::new();
        jar.store_cookie(c);
        assert_eq!(jar.header_for(&u("http://example.com/app/x"), true), "p=1");
        assert_eq!(jar.header_for(&u("http://example.com/app/x"), false), "");
        assert_eq!(
            jar.header_for(&u("http://example.com/application"), true),
            ""
        );
        assert_eq!(jar.header_for(&u("http://example.com/app"), true), "p=1");
    }

    #[test]
    fn expiry_and_max_age() {
        let now = 1_700_000_000;
        let expired = parse_set_cookie(&u("http://a.com/"), "x=1; Max-Age=0", now).unwrap();
        assert_eq!(expired.expires, Some(0));
        let mut jar = CookieJar::new();
        jar.store_cookie(expired);
        assert!(jar.is_empty());
        let future = parse_set_cookie(&u("http://a.com/"), "x=1; Max-Age=60", now).unwrap();
        assert_eq!(future.expires, Some(now + 60));
        let date = parse_set_cookie(
            &u("http://a.com/"),
            "x=1; Expires=Thu, 01 Jan 1970 00:00:00 GMT",
            now,
        )
        .unwrap();
        assert_eq!(date.expires, Some(0));
        let date2 = parse_set_cookie(
            &u("http://a.com/"),
            "x=1; Expires=Wed, 21 Oct 2015 07:28:00 GMT",
            now,
        )
        .unwrap();
        assert!(date2.expires.unwrap() > 0);
        assert_eq!(parse_http_date("Thu, 01 Jan 1970 00:00:00 GMT"), Some(0));
    }

    #[test]
    fn domain_attribute_must_match_host() {
        let now = 1_700_000_000;
        assert!(
            parse_set_cookie(&u("http://a.example.com/"), "x=1; Domain=example.com", now).is_some()
        );
        assert!(
            parse_set_cookie(&u("http://a.example.com/"), "x=1; Domain=other.com", now).is_none()
        );
        let c =
            parse_set_cookie(&u("http://a.example.com/"), "x=1; Domain=.example.com", now).unwrap();
        assert_eq!(c.domain, "example.com");
        assert!(!c.host_only);
        let mut jar = CookieJar::new();
        jar.store_cookie(c);
        assert_eq!(jar.header_for(&u("http://b.example.com/"), true), "x=1");
        assert_eq!(jar.header_for(&u("http://example.com/"), true), "x=1");
        assert_eq!(jar.header_for(&u("http://notexample.com/"), true), "");
    }

    #[test]
    fn rejects_public_suffix_and_ip_domain_attributes() {
        let now = 1_700_000_000;
        // A site under .com must not be able to set a cookie for all of .com.
        assert!(parse_set_cookie(&u("http://evil.com/"), "x=1; Domain=com", now).is_none());
        assert!(parse_set_cookie(&u("http://evil.co.uk/"), "x=1; Domain=co.uk", now).is_none());
        assert!(
            parse_set_cookie(&u("http://evil.github.io/"), "x=1; Domain=github.io", now).is_none()
        );
        // But the registrable host itself is still allowed.
        let ok = parse_set_cookie(
            &u("http://www.example.com/"),
            "x=1; Domain=example.com",
            now,
        );
        assert_eq!(ok.unwrap().domain, "example.com");
        // IP hosts ignore the Domain attribute (cookie stays host-only).
        let ip = parse_set_cookie(&u("http://127.0.0.1/"), "x=1; Domain=0.0.1", now).unwrap();
        assert!(ip.host_only);
    }

    #[test]
    fn secure_cookies_require_a_secure_origin() {
        let now = 1_700_000_000;
        assert!(parse_set_cookie(&u("http://example.com/"), "s=1; Secure", now).is_none());
        let c = parse_set_cookie(&u("https://example.com/"), "s=1; Secure", now).unwrap();
        assert!(c.secure);
        let mut jar = CookieJar::new();
        jar.store_cookie(c);
        assert_eq!(jar.header_for(&u("http://example.com/"), true), "");
        assert_eq!(jar.header_for(&u("https://example.com/"), true), "s=1");
    }

    #[test]
    fn rejects_control_characters_in_cookie_names_and_values() {
        let now = 1_700_000_000;
        assert!(parse_set_cookie(&u("http://a.com/"), "x=a\r\nSet-Cookie: y=2", now).is_none());
        assert!(parse_set_cookie(&u("http://a.com/"), "x\r\ny=1", now).is_none());
        let mut jar = CookieJar::new();
        jar.store_cookie(Cookie {
            name: "ok".to_string(),
            value: "bad\r\nvalue".to_string(),
            domain: "a.com".to_string(),
            host_only: true,
            path: "/".to_string(),
            secure: false,
            http_only: false,
            expires: None,
        });
        assert!(jar.is_empty());
        assert_eq!(jar.header_for(&u("http://a.com/"), true), "");
    }

    #[test]
    fn replaces_same_name_domain_path() {
        let now = 1_700_000_000;
        let mut jar = CookieJar::new();
        jar.store_cookie(parse_set_cookie(&u("http://a.com/"), "x=1", now).unwrap());
        jar.store_cookie(parse_set_cookie(&u("http://a.com/"), "x=2", now).unwrap());
        assert_eq!(jar.len(), 1);
        assert_eq!(jar.header_for(&u("http://a.com/"), true), "x=2");
    }
}
