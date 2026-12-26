//! Public Suffix List support (https://publicsuffix.org).
//!
//! The list in `public_suffix_list.dat` is embedded at compile time. It is used
//! for two security decisions:
//! * rejecting `Domain` cookie attributes that target a public suffix, and
//! * computing the registrable domain ("site") used for SameSite checks.
//!
//! Rules follow the PSL algorithm: exact rules, wildcard rules (`*.foo`) and
//! exception rules (`!bar.foo`); the prevailing rule is the longest match and
//! an unlisted TLD falls back to the implicit `*` rule.

use std::collections::HashSet;
use std::sync::OnceLock;

const LIST: &str = include_str!("public_suffix_list.dat");

struct Psl {
    exact: HashSet<String>,
    wildcard: HashSet<String>,
    exceptions: HashSet<String>,
}

fn psl() -> &'static Psl {
    static PSL: OnceLock<Psl> = OnceLock::new();
    PSL.get_or_init(|| {
        let mut exact = HashSet::new();
        let mut wildcard = HashSet::new();
        let mut exceptions = HashSet::new();
        for raw in LIST.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with("//") {
                continue;
            }
            // The list is UTF-8; only inspect the rule token (trailing
            // whitespace/comments do not occur on rule lines).
            let rule = line.split_whitespace().next().unwrap_or("");
            if rule.is_empty() {
                continue;
            }
            if let Some(rest) = rule.strip_prefix('!') {
                exceptions.insert(normalize_host(rest));
            } else if let Some(rest) = rule.strip_prefix("*.") {
                wildcard.insert(normalize_host(rest));
            } else {
                exact.insert(normalize_host(rule));
            }
        }
        Psl {
            exact,
            wildcard,
            exceptions,
        }
    })
}

/// Normalize a host/domain to lower-case ASCII (A-label) form: trailing dot
/// and surrounding whitespace removed, Unicode labels converted through IDNA
/// (UTS #46) to punycode. URL hosts from the `url` crate are already A-labels,
/// while PSL rules and `Domain=` attributes may arrive in Unicode.
pub fn normalize_host(host: &str) -> String {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if host.is_ascii() || host.is_empty() {
        return host;
    }
    idna::domain_to_ascii(&host).unwrap_or(host)
}

fn norm_host(host: &str) -> String {
    normalize_host(host)
}

/// Length, in labels, of the public suffix of `host` (the prevailing PSL
/// rule). A leading `!` exception reduces the suffix by one label, as in the
/// PSL specification. Unlisted hosts fall back to the implicit `*` rule.
pub fn public_suffix_len(host: &str) -> usize {
    let host = norm_host(host);
    let labels: Vec<&str> = host.split('.').filter(|l| !l.is_empty()).collect();
    if labels.is_empty() {
        return 0;
    }
    let table = psl();
    let mut best = 1usize; // implicit "*" rule
                           // Exception rules: if the whole candidate matches an exception, the
                           // public suffix has one fewer label, and exceptions always win over the
                           // wildcard they carve out.
    for k in (1..=labels.len()).rev() {
        let candidate = labels[labels.len() - k..].join(".");
        if table.exceptions.contains(&candidate) {
            return k.saturating_sub(1).max(1);
        }
    }
    for k in 1..=labels.len() {
        let tail = &labels[labels.len() - k..];
        let candidate = tail.join(".");
        if table.exact.contains(&candidate) {
            best = best.max(k);
        } else if k >= 2 {
            // "*.foo" matches "<any label>.foo" (k labels) when "foo" is a
            // wildcard base.
            let base = tail[1..].join(".");
            if table.wildcard.contains(&base) {
                best = best.max(k);
            }
        }
    }
    best.min(labels.len())
}

/// True when `host` is itself a public suffix (so no registrable domain is
/// one label below it).
pub fn is_public_suffix(host: &str) -> bool {
    let host = norm_host(host);
    let labels: Vec<&str> = host.split('.').filter(|l| !l.is_empty()).collect();
    if labels.is_empty() {
        return true;
    }
    public_suffix_len(&host) >= labels.len()
}

/// The registrable domain (eTLD+1) of `host`. For IP addresses, single-label
/// hosts and public suffixes themselves, the normalized host is returned.
pub fn registrable_domain(host: &str) -> String {
    let host = norm_host(host);
    if host.is_empty() {
        return host;
    }
    if host.parse::<std::net::IpAddr>().is_ok() {
        return host;
    }
    let labels: Vec<&str> = host.split('.').filter(|l| !l.is_empty()).collect();
    if labels.len() <= 1 {
        return host;
    }
    let suffix_len = public_suffix_len(&host);
    if labels.len() <= suffix_len {
        return host;
    }
    labels[labels.len() - suffix_len - 1..].join(".")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn psl_handles_exact_wildcard_exception_and_default_rules() {
        assert_eq!(registrable_domain("www.example.com"), "example.com");
        assert_eq!(registrable_domain("a.b.example.co.uk"), "example.co.uk");
        assert!(is_public_suffix("com"));
        assert!(is_public_suffix("co.uk"));
        assert!(is_public_suffix("github.io"));
        assert!(!is_public_suffix("example.co.uk"));
        // Wildcard rule: *.ck makes every "x.ck" a public suffix.
        assert!(is_public_suffix("foo.ck"));
        assert_eq!(registrable_domain("a.foo.ck"), "a.foo.ck");
        // Exception rule: !www.ck makes www.ck registrable.
        assert_eq!(registrable_domain("www.ck"), "www.ck");
        assert_eq!(registrable_domain("a.www.ck"), "www.ck");
        assert!(!is_public_suffix("www.ck"));
        // IP addresses and single labels are returned unchanged.
        assert_eq!(registrable_domain("127.0.0.1"), "127.0.0.1");
        assert_eq!(registrable_domain("localhost"), "localhost");
        // Unlisted TLD falls back to the implicit "*" rule.
        assert_eq!(registrable_domain("a.b.internal"), "b.internal");
        // Case and trailing dot are normalized.
        assert_eq!(registrable_domain("WWW.Example.COM."), "example.com");
        // Unicode PSL rules are matched against punycode URL hosts (IDNA):
        // 中国 = xn--fiqs8s, 公司.cn = xn--55qx5d.cn, рф = xn--p1ai.
        assert!(is_public_suffix("xn--fiqs8s"));
        assert!(is_public_suffix("xn--55qx5d.cn"));
        assert!(is_public_suffix("xn--p1ai"));
        assert_eq!(
            registrable_domain("shop.xn--55qx5d.cn"),
            "shop.xn--55qx5d.cn"
        );
        assert_eq!(
            registrable_domain("www.shop.xn--55qx5d.cn"),
            "shop.xn--55qx5d.cn"
        );
        // Unicode inputs are converted to the same A-label form.
        assert_eq!(normalize_host("公司.cn"), "xn--55qx5d.cn");
        assert_eq!(registrable_domain("www.公司.cn"), "www.xn--55qx5d.cn");
        assert_eq!(normalize_host("EXAMPLE.COM."), "example.com");
    }
}
