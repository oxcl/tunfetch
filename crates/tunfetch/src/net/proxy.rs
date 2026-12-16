#[derive(Debug, Clone)]
pub enum ProxyScheme {
    Http,
    Https,
    Socks5,
}

#[derive(Debug, Clone)]
pub struct Proxy {
    pub scheme: ProxyScheme,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum ProxyError {
    #[error("invalid proxy scheme: {0}")]
    InvalidScheme(String),

    #[error("proxy URL has no host")]
    MissingHost,

    #[error("invalid proxy URL: {0}")]
    InvalidUrl(String),
}

impl Proxy {
    pub fn from_url(url: &str) -> Result<Self, ProxyError> {
        let url = url.trim();

        // Extract scheme
        let (scheme, rest) = if let Some(s) = url.strip_prefix("socks5://") {
            (ProxyScheme::Socks5, s)
        } else if let Some(s) = url.strip_prefix("https://") {
            (ProxyScheme::Https, s)
        } else if let Some(s) = url.strip_prefix("http://") {
            (ProxyScheme::Http, s)
        } else {
            return Err(ProxyError::InvalidScheme(url.to_string()));
        };

        // Ignore any path (e.g. a trailing slash)
        let rest = rest.split(['/', '?', '#']).next().unwrap_or("");

        // Split off userinfo if present (the last '@' separates it from the host)
        let (userinfo, host_part) = if let Some(at_idx) = rest.rfind('@') {
            let userinfo = &rest[..at_idx];
            let host_part = &rest[at_idx + 1..];
            (Some(userinfo), host_part)
        } else {
            (None, rest)
        };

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
    fn ipv6_host() {
        let proxy = Proxy::from_url("http://[::1]:8080").unwrap();
        assert_eq!(proxy.host, "[::1]");
        assert_eq!(proxy.port, 8080);
    }
}
