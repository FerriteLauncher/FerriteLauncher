//! Percent-encoding and query strings for the URLs the launcher builds.
//!
//! Web APIs take search text, ids and JSON-encoded filters in the query
//! string and in path segments. This module encodes them so that user input
//! can never change the shape of a URL (add a parameter, leave the path,
//! point at another host). It does no I/O.

/// Percent-encode a string for use as one path segment or one query
/// component. Only RFC 3986 unreserved characters stay as they are, so
/// `/`, `?`, `&`, `=`, `#`, `%` and spaces are always encoded.
pub fn encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Join a base URL and path segments. Each segment is encoded with
/// [`encode_component`], and the dot segments `.` and `..` are encoded
/// too, so a segment can never move the URL to another path. The base
/// keeps its own path, with exactly one `/` between it and the first
/// segment.
pub fn join(base: &str, segments: &[&str]) -> String {
    let mut url = base.trim_end_matches('/').to_owned();
    for s in segments {
        url.push('/');
        if *s == "." || *s == ".." {
            url.push_str(&"%2E".repeat(s.len()));
        } else {
            url.push_str(&encode_component(s));
        }
    }
    url
}

/// Builds `base?key=value&...` with every key and value encoded.
#[derive(Debug, Clone)]
pub struct UrlBuilder {
    url: String,
    has_query: bool,
}

impl UrlBuilder {
    /// Start from `base` joined with `segments` (see [`join`]).
    pub fn new(base: &str, segments: &[&str]) -> Self {
        Self {
            url: join(base, segments),
            has_query: false,
        }
    }

    /// Append a query parameter.
    pub fn query(mut self, key: &str, value: impl AsRef<str>) -> Self {
        self.url.push(if self.has_query { '&' } else { '?' });
        self.has_query = true;
        self.url.push_str(&encode_component(key));
        self.url.push('=');
        self.url.push_str(&encode_component(value.as_ref()));
        self
    }

    /// Append a query parameter when `value` is `Some`.
    pub fn query_opt(self, key: &str, value: Option<impl AsRef<str>>) -> Self {
        match value {
            Some(v) => self.query(key, v),
            None => self,
        }
    }

    pub fn build(self) -> String {
        self.url
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_reserved_characters() {
        assert_eq!(
            encode_component("a b/c?d&e=f#g%"),
            "a%20b%2Fc%3Fd%26e%3Df%23g%25"
        );
        assert_eq!(encode_component("Sodium-0.5_x~"), "Sodium-0.5_x~");
        assert_eq!(encode_component("é"), "%C3%A9");
        assert_eq!(encode_component("1.20.1+build"), "1.20.1%2Bbuild");
    }

    #[test]
    fn joins_segments() {
        assert_eq!(
            join("https://x/v2/", &["project", "a/b"]),
            "https://x/v2/project/a%2Fb"
        );
        assert_eq!(join("https://x/v2", &[]), "https://x/v2");
        assert_eq!(join("https://x", &["..", "."]), "https://x/%2E%2E/%2E");
    }

    #[test]
    fn builds_queries() {
        let url = UrlBuilder::new("https://x/v2", &["search"])
            .query("query", "fast & light")
            .query("facets", r#"[["versions:1.21.1"]]"#)
            .query_opt("limit", Some("5"))
            .query_opt("offset", None::<&str>)
            .build();
        assert_eq!(
            url,
            "https://x/v2/search?query=fast%20%26%20light&facets=%5B%5B%22versions%3A1.21.1%22%5D%5D&limit=5"
        );
    }
}
