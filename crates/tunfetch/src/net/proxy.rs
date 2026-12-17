#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyScheme {
    Http,
    Https,
    Socks5,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Proxy {
    pub scheme: ProxyScheme,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<String>,
}

impl std::fmt::Debug for Proxy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Proxy")
            .field("scheme", &self.scheme)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

/// Proxy URL errors. Messages never include the URL's userinfo (credentials).
#[derive(Debug, thiserror::Error)]
pub enum ProxyError {
    /// The URL's scheme is not supported (the scheme only, or a placeholder
    /// when it cannot be shown safely).
    #[error("invalid proxy scheme: {0} (expected http://, https://, socks5:// or socks5h://)")]
    InvalidScheme(String),

    #[error("proxy URL has no host")]
    MissingHost,

    #[error("invalid proxy URL: {0}")]
    InvalidUrl(String),
}

impl Proxy {
    pub fn from_url(url: &str) -> Result<Self, ProxyError> {
        let url = url.trim();

        // Extract scheme (case-insensitive). socks5h:// is accepted as an
        // alias: hostnames are always resolved by the SOCKS5 proxy.
        let (scheme_str, rest) = url
            .split_once("://")
            .ok_or_else(|| ProxyError::InvalidScheme(describe_scheme(url)))?;
        let scheme = match scheme_str.to_ascii_lowercase().as_str() {
            "socks5" | "socks5h" => ProxyScheme::Socks5,
            "https" => ProxyScheme::Https,
            "http" => ProxyScheme::Http,
            _ => return Err(ProxyError::InvalidScheme(describe_scheme(url))),
        };

        // Split off userinfo: it ends at the last '@'. Credentials may contain
        // unencoded '/', '?' or '#', so the authority only ends at the first of
        // those that follows the userinfo (anything after it, e.g. a trailing
        // slash, is ignored).
        let (userinfo, after_userinfo) = match rest.rfind('@') {
            Some(at_idx) => (Some(&rest[..at_idx]), &rest[at_idx + 1..]),
            None => (None, rest),
        };
        let host_part = after_userinfo.split(['/', '?', '#']).next().unwrap_or("");

        // Parse username:password from userinfo (percent-encoded in URLs)
        let (username, password) = match userinfo {
            Some(ui) => {
                if let Some(colon_idx) = ui.find(':') {
                    let user = percent_decode(&ui[..colon_idx]);
                    let pass = percent_decode(&ui[colon_idx + 1..]);
                    (Some(user), Some(pass))
                } else {
                    (Some(percent_decode(ui)), None)
                }
            }
            None => (None, None),
        };

        // Parse host:port; IPv6 literals are bracketed ("[::1]:8080")
        let port_sep = if host_part.starts_with('[') {
            host_part
                .find(']')
                .and_then(|end| host_part[end + 1..].starts_with(':').then_some(end + 1))
        } else {
            host_part.rfind(':')
        };
        let (host, port) = if let Some(colon_idx) = port_sep {
            let host = host_part[..colon_idx].to_string();
            let port_str = &host_part[colon_idx + 1..];
            let port: u16 = port_str
                .parse()
                .map_err(|_| ProxyError::InvalidUrl(format!("invalid port: {port_str}")))?;
            (host, port)
        } else {
            // No port specified, use default
            let default_port = match scheme {
                ProxyScheme::Socks5 => 1080,
                ProxyScheme::Http => 80,
                ProxyScheme::Https => 443,
            };
            (host_part.to_string(), default_port)
        };

        if host.is_empty() {
            return Err(ProxyError::MissingHost);
        }

        Ok(Proxy {
            scheme,
            host,
            port,
            username,
            password,
        })
    }
}

impl Proxy {
    /// The `Basic` credentials for `Proxy-Authorization`, if the proxy URL has
    /// a username (a missing password is sent as empty).
    pub fn basic_authorization(&self) -> Option<String> {
        use base64::Engine;
        let user = self.username.as_deref()?;
        let pass = self.password.as_deref().unwrap_or("");
        let encoded =
            base64::engine::general_purpose::STANDARD.encode(format!("{user}:{pass}").as_bytes());
        Some(format!("Basic {encoded}"))
    }
}

/// The scheme of an unsupported proxy URL, for error messages. Only a
/// well-formed scheme is echoed, so credentials never end up in the message.
fn describe_scheme(url: &str) -> String {
    match url.split_once("://") {
        Some((scheme, _))
            if !scheme.is_empty()
                && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
                && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c)) =>
        {
            format!("\"{scheme}\"")
        }
        _ => "missing or malformed scheme".to_string(),
    }
}

/// Decode `%XX` escapes. Invalid escapes are kept verbatim; the result is
/// interpreted as UTF-8 (lossily).
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
            if let Some(b) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn socks5h_is_an_alias_for_socks5() {
        // tunfetch always lets the proxy resolve hostnames, which is what
        // socks5h:// means in curl and most proxy tooling.
        let proxy = Proxy::from_url("socks5h://user:pass@proxy.example.com").unwrap();
        assert!(matches!(proxy.scheme, ProxyScheme::Socks5));
        assert_eq!(proxy.host, "proxy.example.com");
        assert_eq!(proxy.port, 1080);
        assert_eq!(proxy.username.as_deref(), Some("user"));
    }

    #[test]
    fn scheme_is_case_insensitive() {
        assert!(matches!(Proxy::from_url("SOCKS5://p:1").unwrap().scheme, ProxyScheme::Socks5));
        assert!(matches!(Proxy::from_url("Socks5H://p:1").unwrap().scheme, ProxyScheme::Socks5));
        assert!(matches!(Proxy::from_url("HTTP://p:1").unwrap().scheme, ProxyScheme::Http));
        assert!(matches!(Proxy::from_url("HttpS://p:1").unwrap().scheme, ProxyScheme::Https));
    }

    #[test]
    fn socks4_is_rejected() {
        let err = Proxy::from_url("socks4://p:1080").unwrap_err();
        assert!(err.to_string().contains("\"socks4\""));
    }

    // -----------------------------------------------------------------------
    // Scheme parsing
    // -----------------------------------------------------------------------

    #[test]
    fn parse_socks5_scheme() {
        let proxy = Proxy::from_url("socks5://proxy.example.com:1080").unwrap();
        assert!(matches!(proxy.scheme, ProxyScheme::Socks5));
    }

    #[test]
    fn parse_http_scheme() {
        let proxy = Proxy::from_url("http://proxy.example.com:8080").unwrap();
        assert!(matches!(proxy.scheme, ProxyScheme::Http));
    }

    #[test]
    fn parse_https_scheme() {
        let proxy = Proxy::from_url("https://proxy.example.com:8443").unwrap();
        assert!(matches!(proxy.scheme, ProxyScheme::Https));
    }

    #[test]
    fn reject_invalid_scheme() {
        let err = Proxy::from_url("ftp://proxy.example.com:1080").unwrap_err();
        assert!(matches!(err, ProxyError::InvalidScheme(_)));
    }

    #[test]
    fn reject_no_scheme() {
        let err = Proxy::from_url("proxy.example.com:1080").unwrap_err();
        assert!(matches!(err, ProxyError::InvalidScheme(_)));
    }

    // -----------------------------------------------------------------------
    // Host and port parsing
    // -----------------------------------------------------------------------

    #[test]
    fn parse_host_and_port() {
        let proxy = Proxy::from_url("socks5://proxy.example.com:1080").unwrap();
        assert_eq!(proxy.host, "proxy.example.com");
        assert_eq!(proxy.port, 1080);
    }

    #[test]
    fn default_port_socks5() {
        let proxy = Proxy::from_url("socks5://proxy.example.com").unwrap();
        assert_eq!(proxy.port, 1080);
    }

    #[test]
    fn default_port_http() {
        let proxy = Proxy::from_url("http://proxy.example.com").unwrap();
        assert_eq!(proxy.port, 80);
    }

    #[test]
    fn default_port_https() {
        let proxy = Proxy::from_url("https://proxy.example.com").unwrap();
        assert_eq!(proxy.port, 443);
    }

    #[test]
    fn reject_invalid_port() {
        let err = Proxy::from_url("socks5://proxy.example.com:notaport").unwrap_err();
        assert!(matches!(err, ProxyError::InvalidUrl(_)));
    }

    #[test]
    fn reject_empty_host() {
        let err = Proxy::from_url("socks5://:1080").unwrap_err();
        assert!(matches!(err, ProxyError::MissingHost));
    }

    // -----------------------------------------------------------------------
    // Auth parsing
    // -----------------------------------------------------------------------

    #[test]
    fn parse_username_and_password() {
        let proxy = Proxy::from_url("socks5://user:pass@proxy.example.com:1080").unwrap();
        assert_eq!(proxy.username.as_deref(), Some("user"));
        assert_eq!(proxy.password.as_deref(), Some("pass"));
    }

    #[test]
    fn parse_username_only() {
        let proxy = Proxy::from_url("http://user@proxy.example.com:8080").unwrap();
        assert_eq!(proxy.username.as_deref(), Some("user"));
        assert_eq!(proxy.password.as_deref(), None);
    }

    #[test]
    fn no_auth() {
        let proxy = Proxy::from_url("socks5://proxy.example.com:1080").unwrap();
        assert_eq!(proxy.username, None);
        assert_eq!(proxy.password, None);
    }

    #[test]
    fn password_with_colon() {
        let proxy = Proxy::from_url("socks5://user:p:a:s:s@proxy.example.com:1080").unwrap();
        assert_eq!(proxy.username.as_deref(), Some("user"));
        assert_eq!(proxy.password.as_deref(), Some("p:a:s:s"));
    }

    // -----------------------------------------------------------------------
    // Edge cases
    // -----------------------------------------------------------------------

    #[test]
    fn trim_whitespace() {
        let proxy = Proxy::from_url("  socks5://proxy.example.com:1080  ").unwrap();
        assert!(matches!(proxy.scheme, ProxyScheme::Socks5));
        assert_eq!(proxy.host, "proxy.example.com");
    }

    #[test]
    fn localhost() {
        let proxy = Proxy::from_url("http://localhost:3128").unwrap();
        assert_eq!(proxy.host, "localhost");
        assert_eq!(proxy.port, 3128);
    }

    #[test]
    fn ip_address_host() {
        let proxy = Proxy::from_url("socks5://127.0.0.1:1080").unwrap();
        assert_eq!(proxy.host, "127.0.0.1");
        assert_eq!(proxy.port, 1080);
    }

    #[test]
    fn percent_encoded_credentials_are_decoded() {
        let proxy = Proxy::from_url("http://us%40er:p%3Ass%25@proxy.example.com:8080").unwrap();
        assert_eq!(proxy.username.as_deref(), Some("us@er"));
        assert_eq!(proxy.password.as_deref(), Some("p:ss%"));
    }

    #[test]
    fn invalid_percent_encoding_is_kept_verbatim() {
        let proxy = Proxy::from_url("http://user:100%zz@proxy.example.com:8080").unwrap();
        assert_eq!(proxy.password.as_deref(), Some("100%zz"));
    }

    #[test]
    fn at_sign_in_password_uses_last_at() {
        let proxy = Proxy::from_url("socks5://user:p@ss@proxy.example.com:1080").unwrap();
        assert_eq!(proxy.username.as_deref(), Some("user"));
        assert_eq!(proxy.password.as_deref(), Some("p@ss"));
        assert_eq!(proxy.host, "proxy.example.com");
    }

    #[test]
    fn trailing_slash_is_ignored() {
        let proxy = Proxy::from_url("http://proxy.example.com:8080/").unwrap();
        assert_eq!(proxy.host, "proxy.example.com");
        assert_eq!(proxy.port, 8080);
    }

    #[test]
    fn ipv6_host_default_port() {
        let proxy = Proxy::from_url("http://[::1]").unwrap();
        assert_eq!(proxy.host, "[::1]");
        assert_eq!(proxy.port, 80);
    }

    #[test]
    fn basic_authorization_value() {
        let p = Proxy::from_url("http://user:pass@proxy.example.com:8080").unwrap();
        assert_eq!(p.basic_authorization().as_deref(), Some("Basic dXNlcjpwYXNz"));
        let p = Proxy::from_url("http://user@proxy.example.com:8080").unwrap();
        assert_eq!(p.basic_authorization().as_deref(), Some("Basic dXNlcjo="));
        let p = Proxy::from_url("http://proxy.example.com:8080").unwrap();
        assert_eq!(p.basic_authorization(), None);
    }

    #[test]
    fn unencoded_slash_question_hash_in_password() {
        for (pass, url) in [
            ("12/34", "http://alice:12/34@p.example:1080"),
            ("a?b", "socks5://alice:a?b@p.example:1080"),
            ("a#b", "http://alice:a#b@p.example:1080"),
            ("x/y?z#w", "https://alice:x/y?z#w@p.example:1080/"),
        ] {
            let proxy = Proxy::from_url(url).unwrap();
            assert_eq!(proxy.username.as_deref(), Some("alice"), "{url}");
            assert_eq!(proxy.password.as_deref(), Some(pass), "{url}");
            assert_eq!(proxy.host, "p.example", "{url}");
            assert_eq!(proxy.port, 1080, "{url}");
        }
    }

    #[test]
    fn encoded_at_sign_and_slash_in_password() {
        let proxy = Proxy::from_url("socks5://alice:p%40ss%2Fw@p.example:1080").unwrap();
        assert_eq!(proxy.password.as_deref(), Some("p@ss/w"));
        assert_eq!(proxy.host, "p.example");
    }

    #[test]
    fn path_and_query_after_host_are_ignored() {
        let proxy = Proxy::from_url("http://u:p@p.example:3128/some/path?x=1#frag").unwrap();
        assert_eq!(proxy.host, "p.example");
        assert_eq!(proxy.port, 3128);
        assert_eq!(proxy.password.as_deref(), Some("p"));
    }

    #[test]
    fn errors_never_echo_credentials() {
        for url in [
            "ftp://alice:hunter2@p.example:1080",
            "alice:hunter2@p.example:1080",
            "alice:hunter2@socks5://p.example:1080",
            "socks5://alice:hunter2@p.example:notaport",
            "socks5://alice:hunter2@:1080",
            "http://alice:hunter2@p.example:99999",
        ] {
            let message = Proxy::from_url(url).unwrap_err().to_string();
            assert!(!message.contains("hunter2"), "{url} -> {message}");
            assert!(!message.contains("alice"), "{url} -> {message}");
        }
    }

    #[test]
    fn invalid_scheme_error_names_the_scheme() {
        let message = Proxy::from_url("ftp://alice:hunter2@p.example:1080").unwrap_err().to_string();
        assert!(message.contains("ftp"), "{message}");
    }

    #[test]
    fn debug_output_redacts_password() {
        let proxy = Proxy::from_url("http://alice:hunter2@p.example:1080").unwrap();
        assert!(!format!("{proxy:?}").contains("hunter2"));
    }

    #[test]
    fn ipv6_host() {
        let proxy = Proxy::from_url("http://[::1]:8080").unwrap();
        assert_eq!(proxy.host, "[::1]");
        assert_eq!(proxy.port, 8080);
    }
}
