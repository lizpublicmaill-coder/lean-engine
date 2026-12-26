//! Cookie jar used by the M4 session layer: RFC 6265-style parsing and
//! matching for `Set-Cookie` / `document.cookie`, scoped to one [`crate::session::Session`].
//!
//! Cookies are in-memory for the lifetime of the session. `Expires` is parsed
//! with a small RFC 1123 reader (the only format servers and our tests emit);
//! `Max-Age` always wins over `Expires`.

use std::time::{SystemTime, UNIX_EPOCH};

use url::Url;

const MAX_COOKIES: usize = 512;

/// SameSite attribute of a cookie (RFC 6265bis). Cookies without an explicit
/// attribute default to `Lax`, matching current browsers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SameSite {
    Strict,
    Lax,
    None,
}

impl Default for SameSite {
    fn default() -> SameSite {
        SameSite::Lax
    }
}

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
    pub samesite: SameSite,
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

/// Public-suffix check backed by the embedded Public Suffix List: a server
/// may not set a cookie for a bare TLD ("com") or any other public suffix
/// ("co.uk", "github.io", ...), which would let one site plant cookies for
/// every site under that suffix.
fn is_public_suffix(d: &str) -> bool {
    crate::psl::is_public_suffix(d)
}

/// The "site" of a URL for SameSite purposes: scheme plus registrable domain
/// (eTLD+1). Returns `"null"` for URLs without a host.
pub fn site_of(url: &Url) -> String {
    let scheme = url.scheme();
    match url.host_str() {
        Some(host) if !host.is_empty() => {
            format!("{scheme}://{}", crate::psl::registrable_domain(host))
        }
        _ => format!("{scheme}://"),
    }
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
        samesite: SameSite::Lax,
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
                    let d = crate::psl::normalize_host(d.trim_start_matches('.'));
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
            "samesite" => {
                if let Some(v) = val {
                    cookie.samesite = match v.trim().to_ascii_lowercase().as_str() {
                        "strict" => SameSite::Strict,
                        "none" => SameSite::None,
                        // "lax" and any unrecognised value fall back to Lax.
                        _ => SameSite::Lax,
                    };
                }
            }
            _ => {}
        }
    }
    // A Secure cookie may only be created by a secure origin; otherwise an
    // on-path attacker on plain HTTP could plant a cookie that is then sent
    // over HTTPS.
    if cookie.secure && !matches!(url.scheme(), "https" | "wss") {
        return None;
    }
    // SameSite=None must also be Secure, otherwise browsers reject it (a
    // non-Secure None cookie would be sent on cross-site requests and could be
    // injected over plain HTTP).
    if cookie.samesite == SameSite::None && !cookie.secure {
        return None;
    }
    // Cookie name prefixes (draft cookie-prefixes):
    //   __Secure-  requires Secure
    //   __Host-    requires Secure, no Domain attribute, and Path=/
    let lower_name = cookie.name.to_ascii_lowercase();
    if lower_name.starts_with("__secure-") && !cookie.secure {
        return None;
    }
    if lower_name.starts_with("__host-")
        && (!cookie.secure || !cookie.host_only || cookie.path != "/")
    {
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
    /// for HTTP requests and false for `document.cookie`. No SameSite filtering
    /// is applied (callers that know the initiating document should use
    /// [`CookieJar::header_for_request`]).
    pub fn header_for(&self, url: &Url, include_http_only: bool) -> String {
        self.header_for_request(url, include_http_only, None, false)
    }

    /// Cookie header value for a network request.
    ///
    /// `initiator_site` is the [`site_of`] value of the document that triggers
    /// the request (`None` when unknown, e.g. a shell-initiated load, which is
    /// treated as same-site). `top_level` is true for main-document
    /// navigations. SameSite rules:
    /// * `Strict` cookies are only sent same-site;
    /// * `Lax` cookies are sent same-site or on top-level cross-site GET
    ///   navigations (the default when no SameSite attribute is present);
    /// * `None` cookies are sent cross-site over secure connections only.
    pub fn header_for_request(
        &self,
        url: &Url,
        include_http_only: bool,
        initiator_site: Option<&str>,
        top_level: bool,
    ) -> String {
        let host = match host_of(url) {
            Some(h) => h,
            None => return String::new(),
        };
        let req_path = request_path(url);
        let is_secure = matches!(url.scheme(), "https" | "wss");
        let cross_site = match initiator_site {
            Some(site) if !site.is_empty() => site != site_of(url),
            _ => false,
        };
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
            match c.samesite {
                SameSite::Strict if cross_site => continue,
                SameSite::Lax if cross_site && !top_level => continue,
                // SameSite=None is only stored with Secure and is already
                // restricted to secure requests above.
                _ => {}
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
        // Unicode Domain attributes are IDNA-normalized before comparing with
        // the punycode URL host and the PSL.
        let uni = parse_set_cookie(
            &u("http://www.bücher.example/"),
            "u=1; Domain=bücher.example",
            now,
        )
        .unwrap();
        assert_eq!(uni.domain, "xn--bcher-kva.example");
        assert!(
            parse_set_cookie(&u("http://www.xn--55qx5d.cn/"), "x=1; Domain=公司.cn", now).is_none()
        );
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
            samesite: SameSite::Lax,
            expires: None,
        });
        assert!(jar.is_empty());
        assert_eq!(jar.header_for(&u("http://a.com/"), true), "");
    }

    #[test]
    fn samesite_rules_and_default_lax() {
        let now = 1_700_000_000;
        let origin = "https://app.example.com/";
        let c_default = parse_set_cookie(&u(origin), "d=1; Domain=example.com", now).unwrap();
        assert_eq!(c_default.samesite, SameSite::Lax);
        let c_strict =
            parse_set_cookie(&u(origin), "s=1; Domain=example.com; SameSite=Strict", now).unwrap();
        assert_eq!(c_strict.samesite, SameSite::Strict);
        let c_none = parse_set_cookie(
            &u(origin),
            "n=1; Domain=example.com; SameSite=None; Secure",
            now,
        )
        .unwrap();
        assert_eq!(c_none.samesite, SameSite::None);
        // SameSite=None without Secure is rejected.
        assert!(parse_set_cookie(&u(origin), "n=1; SameSite=None", now).is_none());
        // Unrecognised SameSite values fall back to Lax.
        let weird = parse_set_cookie(&u(origin), "w=1; SameSite=Whatever", now).unwrap();
        assert_eq!(weird.samesite, SameSite::Lax);

        let mut jar = CookieJar::new();
        jar.store_cookie(c_default);
        jar.store_cookie(c_strict);
        jar.store_cookie(c_none);

        let target = u("https://example.com/page");
        let same_site = site_of(&u("https://app.example.com/other"));
        let sibling_site = site_of(&u("https://sub.example.com/other"));
        let cross_site = site_of(&u("https://evil.com/"));
        assert_eq!(same_site, "https://example.com");
        assert_eq!(sibling_site, "https://example.com");
        assert_eq!(cross_site, "https://evil.com");
        assert_eq!(
            site_of(&u("https://www.example.co.uk/")),
            "https://example.co.uk"
        );

        // Same-site subresource: all cookies sent.
        assert_eq!(
            jar.header_for_request(&target, true, Some(&same_site), false),
            "d=1; s=1; n=1"
        );
        // A sibling subdomain is still same-site under the PSL.
        assert_eq!(
            jar.header_for_request(&target, true, Some(&sibling_site), false),
            "d=1; s=1; n=1"
        );
        // Cross-site subresource: only SameSite=None.
        assert_eq!(
            jar.header_for_request(&target, true, Some(&cross_site), false),
            "n=1"
        );
        // Cross-site top-level navigation: Lax + None (Strict withheld).
        assert_eq!(
            jar.header_for_request(&target, true, Some(&cross_site), true),
            "d=1; n=1"
        );
        // Different scheme is cross-site under schemeful same-site.
        assert_eq!(
            jar.header_for_request(&target, true, Some("http://example.com"), false),
            "n=1"
        );
    }

    #[test]
    fn cookie_name_prefixes_are_enforced() {
        let now = 1_700_000_000;
        assert!(parse_set_cookie(&u("https://example.com/"), "__Secure-a=1", now).is_none());
        assert!(
            parse_set_cookie(&u("https://example.com/"), "__Secure-a=1; Secure", now).is_some()
        );
        assert!(parse_set_cookie(
            &u("https://example.com/"),
            "__Host-a=1; Secure; Path=/",
            now
        )
        .is_some());
        assert!(parse_set_cookie(
            &u("https://example.com/"),
            "__Host-a=1; Secure; Domain=example.com; Path=/",
            now
        )
        .is_none());
        assert!(parse_set_cookie(
            &u("https://example.com/"),
            "__Host-a=1; Secure; Path=/sub",
            now
        )
        .is_none());
        assert!(parse_set_cookie(&u("https://example.com/"), "__Host-a=1; Path=/", now).is_none());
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
