//! `http:`/`https:` URLs as used by the fetch core.
//!
//! Thin wrapper around the WHATWG-compliant [`url::Url`] that only admits
//! `http`/`https`, never keeps a fragment (fetch's response URL excludes it and
//! it is never sent on the wire) and exposes exactly what the request code
//! needs: connect target, `Host` header, origin-/absolute-form request targets,
//! origin comparison and redirect `Location` resolution.

use std::fmt;

/// Errors produced while parsing or resolving a URL.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UrlError {
    /// The string is not a valid absolute URL.
    #[error("Invalid URL: {0}")]
    Invalid(String),

    /// The URL is valid but its scheme is not `http` or `https`
    /// (same wording as Workers `fetch()`).
    #[error("Fetch API cannot load: {0}")]
    UnsupportedScheme(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpUrl(url::Url);

impl HttpUrl {
    /// Parse an absolute `http:`/`https:` URL.
    pub fn parse(input: &str) -> Result<Self, UrlError> {
        let url = url::Url::parse(input).map_err(|_| UrlError::Invalid(input.to_string()))?;
        Self::from_url(url)
    }

    /// Resolve a redirect `Location` value against this URL.
    ///
    /// Returns `UrlError::Invalid` when the location cannot be parsed and
    /// `UrlError::UnsupportedScheme` when it resolves to a non-HTTP(S) URL.
    pub fn resolve(&self, location: &str) -> Result<Self, UrlError> {
        let url = self
            .0
            .join(location)
            .map_err(|_| UrlError::Invalid(location.to_string()))?;
        Self::from_url(url)
    }

    fn from_url(mut url: url::Url) -> Result<Self, UrlError> {
        url.set_fragment(None);
        match url.scheme() {
            "http" | "https" => {}
            _ => return Err(UrlError::UnsupportedScheme(url.to_string())),
        }
        if url.host().is_none() {
            return Err(UrlError::Invalid(url.to_string()));
        }
        Ok(Self(url))
    }

    pub fn is_https(&self) -> bool {
        self.0.scheme() == "https"
    }

    pub fn scheme(&self) -> &str {
        self.0.scheme()
    }

    /// Host to connect to. IPv6 literals are returned without brackets.
    pub fn connect_host(&self) -> String {
        match self.0.host() {
            Some(url::Host::Ipv6(addr)) => addr.to_string(),
            Some(host) => host.to_string(),
            None => String::new(),
        }
    }

    /// Port to connect to (explicit port or the scheme default).
    pub fn port(&self) -> u16 {
        self.0
            .port_or_known_default()
            .unwrap_or(if self.is_https() { 443 } else { 80 })
    }

    /// Value of the `Host` request header: host (IPv6 bracketed) plus the
    /// port when it is not the scheme default.
    pub fn host_header(&self) -> String {
        let host = self.0.host_str().unwrap_or_default();
        match self.0.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_string(),
        }
    }

    /// Origin-form request target: path plus optional query.
    pub fn origin_form(&self) -> String {
        match self.0.query() {
            Some(query) => format!("{}?{}", self.0.path(), query),
            None => self.0.path().to_string(),
        }
    }

    /// Absolute-form request target (used for plain-HTTP requests sent to an
    /// HTTP proxy without CONNECT).
    pub fn absolute_form(&self) -> String {
        let mut url = self.0.clone();
        let _ = url.set_username("");
        let _ = url.set_password(None);
        url.to_string()
    }

    /// Whether both URLs have the same origin (scheme, host, port).
    pub fn same_origin(&self, other: &HttpUrl) -> bool {
        self.0.origin() == other.0.origin()
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl fmt::Display for HttpUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> HttpUrl {
        HttpUrl::parse(s).unwrap()
    }

    #[test]
    fn parses_http_and_https() {
        assert!(!u("http://example.com/").is_https());
        assert!(u("https://example.com/").is_https());
    }

    #[test]
    fn rejects_other_schemes_with_fetch_message() {
        let err = HttpUrl::parse("ftp://example.com/x").unwrap_err();
        assert_eq!(err, UrlError::UnsupportedScheme("ftp://example.com/x".into()));
        assert_eq!(err.to_string(), "Fetch API cannot load: ftp://example.com/x");
    }

    #[test]
    fn rejects_garbage() {
        assert!(matches!(HttpUrl::parse("not a url"), Err(UrlError::Invalid(_))));
        assert!(matches!(HttpUrl::parse("/relative"), Err(UrlError::Invalid(_))));
    }

    #[test]
    fn strips_fragment() {
        assert_eq!(u("http://a.com/p?q=1#frag").as_str(), "http://a.com/p?q=1");
    }

    #[test]
    fn default_ports() {
        assert_eq!(u("http://a.com/").port(), 80);
        assert_eq!(u("https://a.com/").port(), 443);
        assert_eq!(u("http://a.com:8080/").port(), 8080);
    }

    #[test]
    fn host_header_omits_default_port() {
        assert_eq!(u("http://a.com/").host_header(), "a.com");
        assert_eq!(u("http://a.com:80/").host_header(), "a.com");
        assert_eq!(u("https://a.com:443/").host_header(), "a.com");
        assert_eq!(u("http://a.com:8080/").host_header(), "a.com:8080");
        assert_eq!(u("https://a.com:80/").host_header(), "a.com:80");
    }

    #[test]
    fn ipv6_host_bracketed_in_header_not_for_connect() {
        let url = u("http://[::1]:18080/get");
        assert_eq!(url.connect_host(), "::1");
        assert_eq!(url.host_header(), "[::1]:18080");
        assert_eq!(url.port(), 18080);
    }

    #[test]
    fn host_is_lowercased() {
        assert_eq!(u("http://EXAMPLE.com/").connect_host(), "example.com");
    }

    #[test]
    fn origin_form_has_path_and_query() {
        assert_eq!(u("http://a.com").origin_form(), "/");
        assert_eq!(u("http://a.com/p/q?x=1&y=2#f").origin_form(), "/p/q?x=1&y=2");
        assert_eq!(u("http://a.com/p?").origin_form(), "/p?");
    }

    #[test]
    fn absolute_form_is_full_url_without_fragment() {
        assert_eq!(u("http://a.com:81/p?x#f").absolute_form(), "http://a.com:81/p?x");
    }

    #[test]
    fn absolute_form_never_carries_url_credentials() {
        // Workers fetch() never sends URL userinfo; it must not leak to the
        // proxy either (squid would even turn it into an Authorization header).
        assert_eq!(u("http://user:pass@a.com/p").absolute_form(), "http://a.com/p");
        assert_eq!(u("http://user@a.com/").absolute_form(), "http://a.com/");
    }

    #[test]
    fn same_origin_compares_scheme_host_port() {
        assert!(u("http://a.com/x").same_origin(&u("http://a.com:80/y")));
        assert!(!u("http://a.com/").same_origin(&u("https://a.com/")));
        assert!(!u("http://a.com/").same_origin(&u("http://b.com/")));
        assert!(!u("http://a.com/").same_origin(&u("http://a.com:81/")));
        assert!(!u("http://localhost/").same_origin(&u("http://127.0.0.1/")));
    }

    #[test]
    fn resolve_absolute_location() {
        let base = u("http://a.com/old");
        assert_eq!(base.resolve("https://b.com/new").unwrap().as_str(), "https://b.com/new");
    }

    #[test]
    fn resolve_relative_locations() {
        let base = u("http://a.com/a/b/c?q=1");
        assert_eq!(base.resolve("/x").unwrap().as_str(), "http://a.com/x");
        assert_eq!(base.resolve("d").unwrap().as_str(), "http://a.com/a/b/d");
        assert_eq!(base.resolve("../d?y=2").unwrap().as_str(), "http://a.com/a/d?y=2");
        assert_eq!(base.resolve("?z").unwrap().as_str(), "http://a.com/a/b/c?z");
        assert_eq!(base.resolve("//cdn.com/p").unwrap().as_str(), "http://cdn.com/p");
    }

    #[test]
    fn resolve_drops_fragment() {
        let base = u("http://a.com/");
        assert_eq!(base.resolve("/ok#frag").unwrap().as_str(), "http://a.com/ok");
    }

    #[test]
    fn resolve_percent_encodes_like_browsers() {
        let base = u("http://a.com/");
        assert_eq!(base.resolve("/o k").unwrap().as_str(), "http://a.com/o%20k");
        assert_eq!(base.resolve("/é").unwrap().as_str(), "http://a.com/%C3%A9");
    }

    #[test]
    fn resolve_scheme_switch() {
        let base = u("https://a.com/");
        assert_eq!(base.resolve("http://a.com/x").unwrap().as_str(), "http://a.com/x");
    }

    #[test]
    fn resolve_non_http_scheme_is_unsupported() {
        let base = u("http://a.com/");
        assert_eq!(
            base.resolve("ftp://x/").unwrap_err(),
            UrlError::UnsupportedScheme("ftp://x/".into())
        );
    }

    #[test]
    fn resolve_invalid_location() {
        let base = u("http://a.com/");
        assert!(matches!(base.resolve("http://[bad/"), Err(UrlError::Invalid(_))));
    }
}
