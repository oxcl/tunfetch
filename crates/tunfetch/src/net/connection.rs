//! Types shared between the fetch core and connection establishment.
//!
//! The fetch core (`net::fetch`) never opens sockets itself: it asks a
//! [`Connector`] for a [`Connection`] to a [`Target`]. On wasm the connector is
//! backed by `cloudflare:sockets` (+ proxy tunnel / TLS), in unit tests by
//! in-memory duplex streams.
//!
//! `Target`, `Scheme`, `RequestForm` and `Connection` are defined by
//! `net::transport` (which also implements the real connector logic).

use std::future::Future;

use super::http_url::HttpUrl;
use super::pool::Reuse;

pub use super::transport::{Connection, Io, RequestForm, Scheme, Target};

impl Target {
    pub fn from_url(url: &HttpUrl) -> Self {
        Target {
            scheme: if url.is_https() { Scheme::Https } else { Scheme::Http },
            host: url.connect_host(),
            port: url.port(),
        }
    }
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

/// Opens connections for the fetch core: once per request hop (redirects
/// connect with the same proxy/TLS settings) unless an idle keep-alive
/// connection can be reused.
pub trait Connector {
    fn connect(&self, target: &Target) -> impl Future<Output = Result<Connection, String>>;

    /// Where connections to `target` may be reused from (and returned to).
    /// `None`: every hop gets a fresh connection, closed after the exchange.
    fn reuse(&self, _target: &Target) -> Option<Reuse> {
        None
    }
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
