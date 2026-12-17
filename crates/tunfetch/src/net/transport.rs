#![allow(async_fn_in_trait)]
//! Connection establishment: TCP, proxy handshakes and TLS, composed per
//! target scheme and proxy kind.
//!
//! | proxy          | http target                         | https target                         |
//! |----------------|-------------------------------------|--------------------------------------|
//! | none           | TCP                                 | TCP + TLS                            |
//! | `http://`      | TCP, absolute-form request          | TCP + CONNECT + TLS                  |
//! | `https://`     | TCP + TLS(proxy), absolute-form     | TCP + TLS(proxy) + CONNECT + TLS     |
//! | `socks5://`    | TCP + SOCKS5                        | TCP + SOCKS5 + TLS                   |
//!
//! For plain-http targets behind an http(s) proxy no CONNECT is issued: the
//! request is sent to the proxy in absolute-form with `Proxy-Authorization`,
//! so proxies that only allow CONNECT to port 443 still work and proxy errors
//! (e.g. 407) come back as ordinary responses.

use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use worker::Socket;

use super::connect::{connect_through_proxy, ConnectError};
use super::host::{authority, strip_brackets};
use super::proxy::{Proxy, ProxyScheme};
use super::tls::{connect_tls, TlsSettings};
use super::write_buffer::WriteBuffer;

/// Scheme of the request target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scheme {
    Http,
    Https,
}

impl Scheme {
    pub fn default_port(self) -> u16 {
        match self {
            Scheme::Http => 80,
            Scheme::Https => 443,
        }
    }
}

/// The origin a request is sent to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub scheme: Scheme,
    /// Host without IPv6 brackets (`::1`, not `[::1]`).
    pub host: String,
    pub port: u16,
}

impl Target {
    pub fn new(scheme: Scheme, host: &str, port: u16) -> Self {
        Self {
            scheme,
            host: strip_brackets(host).to_string(),
            port,
        }
    }

    /// Derive the target from an absolute request URI.
    pub fn from_uri(uri: &http::Uri) -> Result<Self, ConnectError> {
        let scheme = match uri.scheme_str() {
            Some(s) if s.eq_ignore_ascii_case("http") => Scheme::Http,
            Some(s) if s.eq_ignore_ascii_case("https") => Scheme::Https,
            Some(s) => return Err(ConnectError::UnsupportedScheme(s.to_string())),
            None => return Err(ConnectError::UnsupportedScheme(String::new())),
        };
        let host = uri.host().filter(|h| !h.is_empty()).ok_or(ConnectError::MissingHost)?;
        let port = uri.port_u16().unwrap_or(scheme.default_port());
        Ok(Self::new(scheme, host, port))
    }

    /// `host:port` with IPv6 literals bracketed.
    pub fn authority(&self) -> String {
        authority(&self.host, self.port)
    }
}

/// How the request line must address the resource on this connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestForm {
    /// `GET /path?query HTTP/1.1` (direct connections and tunnels).
    Origin,
    /// `GET http://host:port/path HTTP/1.1` (plain-http target via an http(s) proxy).
    Absolute,
}

/// Identifies the connections a request may reuse: two requests with equal
/// keys can share an idle keep-alive connection.
///
/// A plain-http target behind an http(s) proxy is sent in absolute form, so
/// the connection is to the proxy and serves any target. Otherwise (direct
/// connections and tunnels) it is specific to the target origin as well.
/// Settings that do not apply to a connection (TLS settings for a plain-http
/// hop) are left out so they do not split the key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionKey {
    /// The proxy (with credentials: a tunnel authenticates once, at CONNECT).
    proxy: Option<Proxy>,
    proxy_tls: Option<TlsSettings>,
    /// `None` for absolute-form connections to an http(s) proxy.
    target: Option<Target>,
    tls: Option<TlsSettings>,
}

impl TransportOptions {
    pub fn connection_key(&self, target: &Target) -> ConnectionKey {
        let proxy_tls = match &self.proxy {
            Some(proxy) if proxy.scheme == ProxyScheme::Https => Some(self.proxy_tls.clone()),
            _ => None,
        };
        let absolute_form = matches!(
            &self.proxy,
            Some(proxy) if matches!(proxy.scheme, ProxyScheme::Http | ProxyScheme::Https)
        ) && target.scheme == Scheme::Http;
        let tls = (target.scheme == Scheme::Https).then(|| self.tls.clone());
        ConnectionKey {
            proxy: self.proxy.clone(),
            proxy_tls,
            target: (!absolute_form).then(|| target.clone()),
            tls,
        }
    }
}

/// Everything that decides how a connection is made (`proxy`, `tls`, `proxyTls`).
#[derive(Debug, Clone, Default)]
pub struct TransportOptions {
    pub proxy: Option<Proxy>,
    /// TLS settings for the target (the `tls` option).
    pub tls: TlsSettings,
    /// TLS settings for an `https://` proxy (the `proxyTls` option).
    pub proxy_tls: TlsSettings,
}

/// A bidirectional byte stream.
pub trait Io: AsyncRead + AsyncWrite + Unpin {}
impl<T: AsyncRead + AsyncWrite + Unpin + ?Sized> Io for T {}

pub type BoxIo = Box<dyn Io>;

/// An established connection, ready for an HTTP/1.1 request.
pub struct Connection {
    pub io: BoxIo,
    pub request_form: RequestForm,
    /// `Proxy-Authorization` value the request must carry (absolute-form only).
    pub proxy_authorization: Option<String>,
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection")
            .field("request_form", &self.request_form)
            .field("proxy_authorization", &self.proxy_authorization)
            .finish_non_exhaustive()
    }
}

/// Opens raw TCP connections. `host` never has IPv6 brackets.
pub trait Dialer {
    async fn dial(&self, host: &str, port: u16) -> std::io::Result<BoxIo>;
}

async fn dial<D: Dialer>(dialer: &D, host: &str, port: u16) -> Result<BoxIo, ConnectError> {
    dialer
        .dial(host, port)
        .await
        .map_err(|source| ConnectError::Dial {
            address: authority(host, port),
            source,
        })
}

async fn tls_if_https(io: BoxIo, target: &Target, tls: &TlsSettings) -> Result<BoxIo, ConnectError> {
    match target.scheme {
        Scheme::Http => Ok(io),
        Scheme::Https => Ok(Box::new(connect_tls(io, &target.host, target.port, tls).await?)),
    }
}

/// Open a connection to `target` according to `opts`, using `dialer` for TCP.
pub async fn open_connection_with<D: Dialer>(
    dialer: &D,
    target: &Target,
    opts: &TransportOptions,
) -> Result<Connection, ConnectError> {
    let Some(proxy) = &opts.proxy else {
        let io = dial(dialer, &target.host, target.port).await?;
        return Ok(Connection {
            io: tls_if_https(io, target, &opts.tls).await?,
            request_form: RequestForm::Origin,
            proxy_authorization: None,
        });
    };

    let proxy_host = strip_brackets(&proxy.host);
    let mut io = dial(dialer, proxy_host, proxy.port).await?;

    if matches!(proxy.scheme, ProxyScheme::Https) {
        io = Box::new(connect_tls(io, proxy_host, proxy.port, &opts.proxy_tls).await?);
    }

    let http_proxy = matches!(proxy.scheme, ProxyScheme::Http | ProxyScheme::Https);
    if http_proxy && target.scheme == Scheme::Http {
        return Ok(Connection {
            io,
            request_form: RequestForm::Absolute,
            proxy_authorization: proxy.basic_authorization(),
        });
    }

    let io = connect_through_proxy(io, proxy, target.host.clone(), target.port).await?;
    Ok(Connection {
        io: tls_if_https(io, target, &opts.tls).await?,
        request_form: RequestForm::Origin,
        proxy_authorization: None,
    })
}

/// Open a connection to `target` using Cloudflare `connect()` sockets.
pub async fn open_connection(
    target: &Target,
    opts: &TransportOptions,
) -> Result<Connection, ConnectError> {
    open_connection_with(&SocketDialer, target, opts).await
}

/// Dialer backed by Cloudflare's `connect()` (`cloudflare:sockets`).
pub struct SocketDialer;

/// Hostname form passed to `connect()`: workerd joins hostname and port into
/// "host:port", so IPv6 literals must be bracketed.
pub fn socket_hostname(host: &str) -> String {
    let bare = strip_brackets(host);
    if bare.contains(':') {
        format!("[{bare}]")
    } else {
        bare.to_string()
    }
}

/// The incoming request (Workers I/O context) the calling code runs on
/// behalf of. Workers refuse I/O on an object created for another request,
/// and touching another request's socket can break it for its owner, so
/// sockets and pooled connections remember their scope.
///
/// Backed by one end of a `WebSocketPair` created in the scope: workerd
/// binds a WebSocket to the request that created it, and reading its
/// `readyState` throws synchronously in any other request, finished or not,
/// without any side effect (verified in workerd). An `AbortSignal` is no
/// substitute: its getters never throw, so a finished request's pooled
/// connection would pass for current and be used from another request.
pub struct JsScope(wasm_bindgen::JsValue);

impl JsScope {
    /// The scope of the code running now.
    pub fn current() -> std::io::Result<Self> {
        Self::create().map(JsScope).map_err(|e| {
            std::io::Error::other(format!("could not create a request scope: {}", describe(&e)))
        })
    }

    fn create() -> Result<wasm_bindgen::JsValue, wasm_bindgen::JsValue> {
        use wasm_bindgen::{JsCast, JsValue};
        let global = js_sys::global();
        let ctor: js_sys::Function = js_sys::Reflect::get(&global, &JsValue::from_str("WebSocketPair"))?.dyn_into()?;
        let pair = js_sys::Reflect::construct(&ctor, &js_sys::Array::new())?;
        js_sys::Reflect::get(&pair, &JsValue::from_str("0"))
    }
}

fn describe(e: &wasm_bindgen::JsValue) -> String {
    e.as_string().unwrap_or_else(|| format!("{e:?}"))
}

impl super::pool::Scope for JsScope {
    fn is_current(&self) -> bool {
        js_sys::Reflect::get(&self.0, &wasm_bindgen::JsValue::from_str("readyState")).is_ok()
    }
}

impl Dialer for SocketDialer {
    async fn dial(&self, host: &str, port: u16) -> std::io::Result<BoxIo> {
        let to_io = |e: worker::Error| std::io::Error::new(std::io::ErrorKind::Other, e.to_string());
        let socket = worker::Socket::builder()
            .connect(socket_hostname(host), port)
            .map_err(to_io)?;
        // Close the socket when hyper drops the io (worker sockets are not
        // closed on drop otherwise).
        let socket = CloseOnDrop(Some(socket), JsScope::current()?);
        // Surface connection failures here instead of on the first read/write.
        socket.0.as_ref().expect("socket present").opened().await.map_err(to_io)?;
        // Socket writes complete asynchronously; buffer so the layers above
        // see accepted writes instead of a "would block" per TLS record.
        Ok(Box::new(WriteBuffer::new(socket)))
    }
}

/// Closes the worker socket when dropped (from its own request; a socket
/// dropped elsewhere, e.g. an expired pooled connection of a finished
/// request, is left to the runtime).
struct CloseOnDrop(Option<Socket>, JsScope);

impl CloseOnDrop {
    fn socket(&mut self) -> Pin<&mut Socket> {
        Pin::new(self.0.as_mut().expect("socket present until drop"))
    }
}

impl Drop for CloseOnDrop {
    fn drop(&mut self) {
        use super::pool::Scope;
        let Some(mut socket) = self.0.take() else { return };
        if self.1.is_current() {
            crate::net::rt::spawn_local(async move {
                let _ = socket.close().await;
            });
        }
    }
}

impl AsyncRead for CloseOnDrop {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        self.socket().poll_read(cx, buf)
    }
}

impl AsyncWrite for CloseOnDrop {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        self.socket().poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        self.socket().poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        self.socket().poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests;
