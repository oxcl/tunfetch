//! Types shared between the fetch core and connection establishment.
//!
//! The fetch core (`net::fetch`) never opens sockets itself: it asks a
//! [`Connector`] for a [`Connection`] to a [`Target`]. On wasm the connector is
//! backed by `cloudflare:sockets` (+ proxy tunnel / TLS), in unit tests by
//! in-memory duplex streams.
//!
//! NOTE(merge): `Target`, `Scheme`, `RequestForm` and `Connection` mirror the
//! shapes of `net::transport` from the design brief. When the transport module
//! lands, replace the definitions here with re-exports from it.

use std::future::Future;

use tokio::io::{AsyncRead, AsyncWrite};

use super::http_url::HttpUrl;

/// Byte stream a request is written to (TCP socket, tunnel, TLS session, ...).
pub trait Io: AsyncRead + AsyncWrite + Unpin {}
impl<T: AsyncRead + AsyncWrite + Unpin> Io for T {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scheme {
    Http,
    Https,
}

/// Origin server a request is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub scheme: Scheme,
    /// Hostname or IP literal (IPv6 without brackets).
    pub host: String,
    pub port: u16,
}

impl Target {
    pub fn from_url(url: &HttpUrl) -> Self {
        Target {
            scheme: if url.is_https() { Scheme::Https } else { Scheme::Http },
            host: url.connect_host(),
            port: url.port(),
        }
    }
}

/// How the request line must address the resource.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestForm {
    /// `GET /path?query HTTP/1.1` (direct connection or tunnel).
    Origin,
    /// `GET http://host/path?query HTTP/1.1` (plain-HTTP target via an HTTP
    /// proxy, no CONNECT).
    Absolute,
}

/// An established connection, ready for an HTTP/1.1 exchange.
pub struct Connection {
    pub io: Box<dyn Io>,
    pub request_form: RequestForm,
    /// Value for a `Proxy-Authorization` header the request must carry
    /// (absolute-form requests to an authenticating HTTP proxy).
    pub proxy_authorization: Option<String>,
}

impl Connection {
    /// A direct/tunnelled connection using origin-form requests.
    pub fn origin(io: impl Io + 'static) -> Self {
        Connection {
            io: Box::new(io),
            request_form: RequestForm::Origin,
            proxy_authorization: None,
        }
    }
}

/// Opens connections for the fetch core. Called once per request hop
/// (redirects open a new connection with the same proxy/TLS settings).
pub trait Connector {
    fn connect(&self, target: &Target) -> impl Future<Output = Result<Connection, String>>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_from_http_url() {
        let url = HttpUrl::parse("http://example.com/x").unwrap();
        assert_eq!(
            Target::from_url(&url),
            Target { scheme: Scheme::Http, host: "example.com".into(), port: 80 }
        );
    }

    #[test]
    fn target_from_https_url_with_ipv6() {
        let url = HttpUrl::parse("https://[::1]:8443/").unwrap();
        assert_eq!(
            Target::from_url(&url),
            Target { scheme: Scheme::Https, host: "::1".into(), port: 8443 }
        );
    }
}
