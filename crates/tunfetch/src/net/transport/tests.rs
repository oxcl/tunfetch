use std::collections::HashMap;
use std::future::Future;
use std::sync::Mutex;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream};
use tokio::task::JoinHandle;

use super::*;
use crate::net::test_utils::{read_http_head, tls_accept, TestCa};

// ---------------------------------------------------------------------------
// Test harness: a dialer whose "network" is a set of in-memory servers
// ---------------------------------------------------------------------------

#[derive(Default)]
struct MockDialer {
    routes: Mutex<HashMap<(String, u16), DuplexStream>>,
    dialed: Mutex<Vec<(String, u16)>>,
}

impl MockDialer {
    /// Register a server for `host:port`; `serve` runs on the server half.
    fn route<F, Fut, T>(&self, host: &str, port: u16, serve: F) -> JoinHandle<T>
    where
        F: FnOnce(DuplexStream) -> Fut,
        Fut: Future<Output = T> + Send + 'static,
        T: Send + 'static,
    {
        let (client, server) = tokio::io::duplex(64 * 1024);
        self.routes
            .lock()
            .unwrap()
            .insert((host.to_string(), port), client);
        tokio::spawn(serve(server))
    }

    fn dialed(&self) -> Vec<(String, u16)> {
        self.dialed.lock().unwrap().clone()
    }
}

impl Dialer for MockDialer {
    async fn dial(&self, host: &str, port: u16) -> std::io::Result<BoxIo> {
        self.dialed.lock().unwrap().push((host.to_string(), port));
        match self.routes.lock().unwrap().remove(&(host.to_string(), port)) {
            Some(stream) => Ok(Box::new(stream)),
            None => Err(std::io::Error::new(
                std::io::ErrorKind::ConnectionRefused,
                "connection refused",
            )),
        }
    }
}

/// Origin server: read one request head, answer `200 ok`, close. Returns the head.
async fn serve_http<S: AsyncRead + AsyncWrite + Unpin>(mut stream: S) -> String {
    let head = read_http_head(&mut stream).await;
    stream
        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
        .await
        .unwrap();
    stream.shutdown().await.unwrap();
    head
}

/// HTTP proxy CONNECT handling: read the CONNECT head and answer `status`.
async fn accept_connect<S: AsyncRead + AsyncWrite + Unpin>(stream: &mut S, status: &str) -> String {
    let head = read_http_head(stream).await;
    stream
        .write_all(format!("HTTP/1.1 {status}\r\n\r\n").as_bytes())
        .await
        .unwrap();
    stream.flush().await.unwrap();
    head
}

/// Minimal SOCKS5 server side (no auth). Returns the CONNECT request bytes.
async fn accept_socks5<S: AsyncRead + AsyncWrite + Unpin>(stream: &mut S) -> Vec<u8> {
    let mut greeting = [0u8; 3];
    stream.read_exact(&mut greeting).await.unwrap();
    assert_eq!(greeting, [0x05, 0x01, 0x00]);
    stream.write_all(&[0x05, 0x00]).await.unwrap();

    let mut req = vec![0u8; 4];
    stream.read_exact(&mut req).await.unwrap();
    let addr_len = match req[3] {
        0x01 => 4,
        0x04 => 16,
        0x03 => {
            let mut len = [0u8; 1];
            stream.read_exact(&mut len).await.unwrap();
            req.push(len[0]);
            len[0] as usize
        }
        other => panic!("bad atyp {other}"),
    };
    let mut rest = vec![0u8; addr_len + 2];
    stream.read_exact(&mut rest).await.unwrap();
    req.extend_from_slice(&rest);

    stream
        .write_all(&[0x05, 0x00, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
        .await
        .unwrap();
    req
}

/// Client side: send a GET in the connection's request form and read the reply.
async fn roundtrip(conn: Connection, target: &Target) -> String {
    let uri = match conn.request_form {
        RequestForm::Origin => "/path".to_string(),
        RequestForm::Absolute => format!("http://{}/path", target.authority()),
    };
    let mut request = format!("GET {uri} HTTP/1.1\r\nHost: {}\r\n", target.authority());
    if let Some(auth) = &conn.proxy_authorization {
        request.push_str(&format!("Proxy-Authorization: {auth}\r\n"));
    }
    request.push_str("\r\n");

    let mut io = conn.io;
    io.write_all(request.as_bytes()).await.unwrap();
    io.flush().await.unwrap();
    let mut response = Vec::new();
    io.read_to_end(&mut response).await.unwrap();
    String::from_utf8(response).unwrap()
}

fn trusting(ca: &TestCa) -> TlsSettings {
    TlsSettings {
        ca_pems: vec![ca.pem()],
        reject_unauthorized: true,
    }
}

fn opts(proxy: Option<&str>, tls: TlsSettings, proxy_tls: TlsSettings) -> TransportOptions {
    TransportOptions {
        proxy: proxy.map(|p| Proxy::from_url(p).unwrap()),
        tls,
        proxy_tls,
    }
}

// ---------------------------------------------------------------------------
// Target
// ---------------------------------------------------------------------------

#[test]
fn target_from_http_uri_defaults_to_port_80() {
    let t = Target::from_uri(&"http://example.com/x".parse().unwrap()).unwrap();
    assert_eq!(t, Target::new(Scheme::Http, "example.com", 80));
}

#[test]
fn target_from_https_uri_defaults_to_port_443() {
    let t = Target::from_uri(&"https://example.com/x".parse().unwrap()).unwrap();
    assert_eq!(t, Target::new(Scheme::Https, "example.com", 443));
}

#[test]
fn target_from_uri_with_explicit_port() {
    let t = Target::from_uri(&"https://localhost:18443/get".parse().unwrap()).unwrap();
    assert_eq!(t.port, 18443);
    assert_eq!(t.authority(), "localhost:18443");
}

#[test]
fn target_from_ipv6_uri_strips_brackets() {
    let t = Target::from_uri(&"http://[::1]:8080/".parse().unwrap()).unwrap();
    assert_eq!(t.host, "::1");
    assert_eq!(t.port, 8080);
    assert_eq!(t.authority(), "[::1]:8080");
}

#[test]
fn target_from_uri_rejects_other_schemes() {
    let err = Target::from_uri(&"ftp://example.com/".parse().unwrap()).unwrap_err();
    assert!(matches!(err, ConnectError::UnsupportedScheme(s) if s == "ftp"));
}

#[test]
fn target_from_relative_uri_is_rejected() {
    assert!(Target::from_uri(&"/path".parse().unwrap()).is_err());
}

// ---------------------------------------------------------------------------
// Socket hostnames
// ---------------------------------------------------------------------------

#[test]
fn socket_hostname_brackets_ipv6() {
    assert_eq!(socket_hostname("::1"), "[::1]");
    assert_eq!(socket_hostname("[::1]"), "[::1]");
    assert_eq!(socket_hostname("example.com"), "example.com");
    assert_eq!(socket_hostname("127.0.0.1"), "127.0.0.1");
}

// ---------------------------------------------------------------------------
// Direct connections
// ---------------------------------------------------------------------------

#[tokio::test]
async fn direct_http() {
    let dialer = MockDialer::default();
    let target = Target::new(Scheme::Http, "example.test", 8080);
    let server = dialer.route("example.test", 8080, serve_http);

    let conn = open_connection_with(&dialer, &target, &TransportOptions::default())
        .await
        .unwrap();
    assert_eq!(conn.request_form, RequestForm::Origin);
    assert_eq!(conn.proxy_authorization, None);

    let response = roundtrip(conn, &target).await;
    assert!(response.ends_with("ok"));
    assert!(server.await.unwrap().starts_with("GET /path HTTP/1.1\r\n"));
}

#[tokio::test]
async fn direct_https_with_custom_ca() {
    let ca = TestCa::new("target ca");
    let cfg = ca.server_config(&["secure.test"]);
    let dialer = MockDialer::default();
    let target = Target::new(Scheme::Https, "secure.test", 443);
    let server = dialer.route("secure.test", 443, move |s| async move {
        let tls = tls_accept(s, cfg).await;
        assert_eq!(tls.get_ref().1.server_name(), Some("secure.test"));
        serve_http(tls).await
    });

    let conn = open_connection_with(&dialer, &target, &opts(None, trusting(&ca), Default::default()))
        .await
        .unwrap();
    assert_eq!(conn.request_form, RequestForm::Origin);
    assert!(roundtrip(conn, &target).await.ends_with("ok"));
    assert!(server.await.unwrap().starts_with("GET /path HTTP/1.1\r\n"));
}

#[tokio::test]
async fn direct_https_untrusted_cert_fails_by_default() {
    let ca = TestCa::new("target ca");
    let cfg = ca.server_config(&["secure.test"]);
    let dialer = MockDialer::default();
    let target = Target::new(Scheme::Https, "secure.test", 443);
    let _server = dialer.route("secure.test", 443, move |s| async move {
        let _ = tokio_rustls::TlsAcceptor::from(cfg).accept(s).await;
    });

    let err = open_connection_with(&dialer, &target, &TransportOptions::default())
        .await
        .unwrap_err();
    assert!(matches!(err, ConnectError::Tls(_)), "{err}");
}

#[tokio::test]
async fn direct_https_reject_unauthorized_false() {
    let ca = TestCa::new("target ca");
    let cfg = ca.server_config(&["somewhere.else"]);
    let dialer = MockDialer::default();
    let target = Target::new(Scheme::Https, "secure.test", 443);
    let _server = dialer.route("secure.test", 443, move |s| async move {
        serve_http(tls_accept(s, cfg).await).await
    });
    let insecure = TlsSettings {
        ca_pems: vec![],
        reject_unauthorized: false,
    };

    let conn = open_connection_with(&dialer, &target, &opts(None, insecure, Default::default()))
        .await
        .unwrap();
    assert!(roundtrip(conn, &target).await.ends_with("ok"));
}

#[tokio::test]
async fn direct_https_ipv6_literal() {
    let ca = TestCa::new("target ca");
    let cfg = ca.server_config(&["::1"]);
    let dialer = MockDialer::default();
    let target = Target::from_uri(&"https://[::1]:8443/".parse().unwrap()).unwrap();
    let server = dialer.route("::1", 8443, move |s| async move {
        let tls = tls_accept(s, cfg).await;
        assert_eq!(tls.get_ref().1.server_name(), None, "no SNI for IP literals");
        serve_http(tls).await
    });

    let conn = open_connection_with(&dialer, &target, &opts(None, trusting(&ca), Default::default()))
        .await
        .unwrap();
    assert!(roundtrip(conn, &target).await.ends_with("ok"));
    assert!(server.await.unwrap().contains("Host: [::1]:8443\r\n"));
}

#[tokio::test]
async fn dial_failure_is_reported_with_address() {
    let dialer = MockDialer::default();
    let target = Target::new(Scheme::Http, "nowhere.test", 81);
    let err = open_connection_with(&dialer, &target, &TransportOptions::default())
        .await
        .unwrap_err();
    assert!(matches!(err, ConnectError::Dial { .. }));
    assert_eq!(err.to_string(), "failed to connect to nowhere.test:81: connection refused");
}

// ---------------------------------------------------------------------------
// HTTP proxy
// ---------------------------------------------------------------------------

#[tokio::test]
async fn http_proxy_http_target_uses_absolute_form_without_connect() {
    let dialer = MockDialer::default();
    let target = Target::new(Scheme::Http, "example.test", 8080);
    let proxy = dialer.route("proxy.test", 3128, serve_http);

    let conn = open_connection_with(
        &dialer,
        &target,
        &opts(Some("http://user:pass@proxy.test:3128"), Default::default(), Default::default()),
    )
    .await
    .unwrap();
    assert_eq!(conn.request_form, RequestForm::Absolute);
    assert_eq!(conn.proxy_authorization.as_deref(), Some("Basic dXNlcjpwYXNz"));
    assert!(roundtrip(conn, &target).await.ends_with("ok"));

    // The first thing the proxy sees is the request itself, not a CONNECT.
    let head = proxy.await.unwrap();
    assert!(head.starts_with("GET http://example.test:8080/path HTTP/1.1\r\n"), "{head}");
    assert!(head.contains("Proxy-Authorization: Basic dXNlcjpwYXNz\r\n"));
    assert_eq!(dialer.dialed(), vec![("proxy.test".to_string(), 3128)]);
}

#[tokio::test]
async fn http_proxy_without_credentials_has_no_authorization() {
    let dialer = MockDialer::default();
    let target = Target::new(Scheme::Http, "example.test", 80);
    let _proxy = dialer.route("proxy.test", 3128, serve_http);
    let conn = open_connection_with(
        &dialer,
        &target,
        &opts(Some("http://proxy.test:3128"), Default::default(), Default::default()),
    )
    .await
    .unwrap();
    assert_eq!(conn.request_form, RequestForm::Absolute);
    assert_eq!(conn.proxy_authorization, None);
}

#[tokio::test]
async fn http_proxy_https_target_uses_connect_then_tls() {
    let ca = TestCa::new("target ca");
    let cfg = ca.server_config(&["secure.test"]);
    let dialer = MockDialer::default();
    let target = Target::new(Scheme::Https, "secure.test", 443);
    let proxy = dialer.route("proxy.test", 3128, move |mut s| async move {
        let connect = accept_connect(&mut s, "200 Connection established").await;
        let tls = tls_accept(s, cfg).await;
        assert_eq!(tls.get_ref().1.server_name(), Some("secure.test"));
        (connect, serve_http(tls).await)
    });

    let conn = open_connection_with(
        &dialer,
        &target,
        &opts(Some("http://user:pass@proxy.test:3128"), trusting(&ca), Default::default()),
    )
    .await
    .unwrap();
    assert_eq!(conn.request_form, RequestForm::Origin);
    assert_eq!(conn.proxy_authorization, None, "credentials went in the CONNECT");
    assert!(roundtrip(conn, &target).await.ends_with("ok"));

    let (connect, head) = proxy.await.unwrap();
    assert!(connect.starts_with("CONNECT secure.test:443 HTTP/1.1\r\n"));
    assert!(connect.contains("Proxy-Authorization: Basic dXNlcjpwYXNz\r\n"));
    assert!(head.starts_with("GET /path HTTP/1.1\r\n"));
}

#[tokio::test]
async fn http_proxy_connect_rejected_is_an_error() {
    let dialer = MockDialer::default();
    let target = Target::new(Scheme::Https, "secure.test", 443);
    let _proxy = dialer.route("proxy.test", 3128, |mut s| async move {
        accept_connect(&mut s, "407 Proxy Authentication Required").await;
    });

    let err = open_connection_with(
        &dialer,
        &target,
        &opts(Some("http://proxy.test:3128"), Default::default(), Default::default()),
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("407"), "{err}");
}

#[tokio::test]
async fn http_proxy_ipv6_host_is_dialed_without_brackets() {
    let dialer = MockDialer::default();
    let target = Target::new(Scheme::Http, "example.test", 80);
    let _proxy = dialer.route("::1", 3128, serve_http);
    open_connection_with(
        &dialer,
        &target,
        &opts(Some("http://[::1]:3128"), Default::default(), Default::default()),
    )
    .await
    .unwrap();
    assert_eq!(dialer.dialed(), vec![("::1".to_string(), 3128)]);
}

#[tokio::test]
async fn http_proxy_https_ipv6_target_connect_authority_is_bracketed() {
    let dialer = MockDialer::default();
    let target = Target::from_uri(&"https://[2001:db8::1]/".parse().unwrap()).unwrap();
    let proxy = dialer.route("proxy.test", 3128, |mut s| async move {
        // Reject after reading so the client stops before TLS.
        accept_connect(&mut s, "403 Forbidden").await
    });
    let _ = open_connection_with(
        &dialer,
        &target,
        &opts(Some("http://proxy.test:3128"), Default::default(), Default::default()),
    )
    .await;
    assert!(proxy
        .await
        .unwrap()
        .starts_with("CONNECT [2001:db8::1]:443 HTTP/1.1\r\n"));
}

// ---------------------------------------------------------------------------
// HTTPS proxy (TLS to the proxy)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn https_proxy_http_target_tls_to_proxy_then_absolute_form() {
    let proxy_ca = TestCa::new("proxy ca");
    let cfg = proxy_ca.server_config(&["proxy.test"]);
    let dialer = MockDialer::default();
    let target = Target::new(Scheme::Http, "example.test", 80);
    let proxy = dialer.route("proxy.test", 8443, move |s| async move {
        let tls = tls_accept(s, cfg).await;
        assert_eq!(tls.get_ref().1.server_name(), Some("proxy.test"));
        serve_http(tls).await
    });

    let conn = open_connection_with(
        &dialer,
        &target,
        &opts(Some("https://user:pass@proxy.test:8443"), Default::default(), trusting(&proxy_ca)),
    )
    .await
    .unwrap();
    assert_eq!(conn.request_form, RequestForm::Absolute);
    assert_eq!(conn.proxy_authorization.as_deref(), Some("Basic dXNlcjpwYXNz"));
    assert!(roundtrip(conn, &target).await.ends_with("ok"));
    assert!(proxy
        .await
        .unwrap()
        .starts_with("GET http://example.test:80/path HTTP/1.1\r\n"));
}

#[tokio::test]
async fn https_proxy_https_target_is_tls_in_tls() {
    let proxy_ca = TestCa::new("proxy ca");
    let target_ca = TestCa::new("target ca");
    let proxy_cfg = proxy_ca.server_config(&["proxy.test"]);
    let target_cfg = target_ca.server_config(&["secure.test"]);
    let dialer = MockDialer::default();
    let target = Target::new(Scheme::Https, "secure.test", 443);
    let proxy = dialer.route("proxy.test", 8443, move |s| async move {
        let mut outer = tls_accept(s, proxy_cfg).await;
        let connect = accept_connect(&mut outer, "200 Connection established").await;
        let inner = tls_accept(outer, target_cfg).await;
        assert_eq!(inner.get_ref().1.server_name(), Some("secure.test"));
        (connect, serve_http(inner).await)
    });

    let conn = open_connection_with(
        &dialer,
        &target,
        &opts(Some("https://user:pass@proxy.test:8443"), trusting(&target_ca), trusting(&proxy_ca)),
    )
    .await
    .unwrap();
    assert_eq!(conn.request_form, RequestForm::Origin);
    assert_eq!(conn.proxy_authorization, None);
    assert!(roundtrip(conn, &target).await.ends_with("ok"));

    let (connect, head) = proxy.await.unwrap();
    assert!(connect.starts_with("CONNECT secure.test:443 HTTP/1.1\r\n"));
    assert!(connect.contains("Proxy-Authorization: Basic dXNlcjpwYXNz\r\n"));
    assert!(head.starts_with("GET /path HTTP/1.1\r\n"));
}

#[tokio::test]
async fn https_proxy_is_verified_with_proxy_tls_not_tls() {
    let proxy_ca = TestCa::new("proxy ca");
    let cfg = proxy_ca.server_config(&["proxy.test"]);
    let dialer = MockDialer::default();
    let target = Target::new(Scheme::Http, "example.test", 80);
    let _proxy = dialer.route("proxy.test", 8443, move |s| async move {
        let _ = tokio_rustls::TlsAcceptor::from(cfg).accept(s).await;
    });

    // The proxy CA is only given for the target: the proxy must be rejected.
    let err = open_connection_with(
        &dialer,
        &target,
        &opts(Some("https://proxy.test:8443"), trusting(&proxy_ca), Default::default()),
    )
    .await
    .unwrap_err();
    assert!(matches!(err, ConnectError::Tls(_)), "{err}");
    assert!(err.to_string().contains("proxy.test"), "{err}");
}

#[tokio::test]
async fn https_proxy_reject_unauthorized_false() {
    let proxy_ca = TestCa::new("proxy ca");
    let cfg = proxy_ca.server_config(&["localhost"]);
    let dialer = MockDialer::default();
    let target = Target::new(Scheme::Http, "example.test", 80);
    let _proxy = dialer.route("proxy.test", 8443, move |s| async move {
        serve_http(tls_accept(s, cfg).await).await
    });
    let insecure = TlsSettings {
        ca_pems: vec![],
        reject_unauthorized: false,
    };

    let conn = open_connection_with(
        &dialer,
        &target,
        &opts(Some("https://proxy.test:8443"), Default::default(), insecure),
    )
    .await
    .unwrap();
    assert!(roundtrip(conn, &target).await.ends_with("ok"));
}

// ---------------------------------------------------------------------------
// SOCKS5 proxy
// ---------------------------------------------------------------------------

#[tokio::test]
async fn socks5_http_target_tunnels() {
    let dialer = MockDialer::default();
    let target = Target::new(Scheme::Http, "example.test", 80);
    let proxy = dialer.route("socks.test", 1080, |mut s| async move {
        let req = accept_socks5(&mut s).await;
        (req, serve_http(s).await)
    });

    let conn = open_connection_with(
        &dialer,
        &target,
        &opts(Some("socks5://socks.test:1080"), Default::default(), Default::default()),
    )
    .await
    .unwrap();
    assert_eq!(conn.request_form, RequestForm::Origin);
    assert_eq!(conn.proxy_authorization, None);
    assert!(roundtrip(conn, &target).await.ends_with("ok"));

    let (req, head) = proxy.await.unwrap();
    let mut expected = vec![0x05, 0x01, 0x00, 0x03, 12];
    expected.extend_from_slice(b"example.test");
    expected.extend_from_slice(&80u16.to_be_bytes());
    assert_eq!(req, expected);
    assert!(head.starts_with("GET /path HTTP/1.1\r\n"));
}

#[tokio::test]
async fn socks5_https_target_tunnels_then_tls() {
    let ca = TestCa::new("target ca");
    let cfg = ca.server_config(&["secure.test"]);
    let dialer = MockDialer::default();
    let target = Target::new(Scheme::Https, "secure.test", 443);
    let proxy = dialer.route("socks.test", 1080, move |mut s| async move {
        accept_socks5(&mut s).await;
        let tls = tls_accept(s, cfg).await;
        assert_eq!(tls.get_ref().1.server_name(), Some("secure.test"));
        serve_http(tls).await
    });

    let conn = open_connection_with(
        &dialer,
        &target,
        &opts(Some("socks5://socks.test:1080"), trusting(&ca), Default::default()),
    )
    .await
    .unwrap();
    assert_eq!(conn.request_form, RequestForm::Origin);
    assert!(roundtrip(conn, &target).await.ends_with("ok"));
    assert!(proxy.await.unwrap().starts_with("GET /path HTTP/1.1\r\n"));
}

#[tokio::test]
async fn socks5_ipv6_target_uses_ipv6_address_type() {
    let dialer = MockDialer::default();
    let target = Target::from_uri(&"http://[::1]:8080/".parse().unwrap()).unwrap();
    let proxy = dialer.route("socks.test", 1080, |mut s| async move {
        let req = accept_socks5(&mut s).await;
        serve_http(s).await;
        req
    });
    let conn = open_connection_with(
        &dialer,
        &target,
        &opts(Some("socks5://socks.test:1080"), Default::default(), Default::default()),
    )
    .await
    .unwrap();
    roundtrip(conn, &target).await;
    let req = proxy.await.unwrap();
    assert_eq!(req[3], 0x04);
    assert_eq!(&req[4..20], &"::1".parse::<std::net::Ipv6Addr>().unwrap().octets());
}

/// 8 MiB written through TLS inside TLS (https proxy, https target).
#[tokio::test]
async fn large_upload_through_tls_in_tls() {
    let proxy_ca = TestCa::new("proxy ca");
    let target_ca = TestCa::new("target ca");
    let proxy_cfg = proxy_ca.server_config(&["proxy.test"]);
    let target_cfg = target_ca.server_config(&["secure.test"]);
    const SIZE: usize = 8 << 20;
    let (client, server) = tokio::io::duplex(64 * 1024);
    let server_task = tokio::spawn(async move {
        let mut outer = tls_accept(server, proxy_cfg).await;
        accept_connect(&mut outer, "200 Connection established").await;
        let mut inner = tls_accept(outer, target_cfg).await;
        let mut buf = vec![0u8; 65536];
        let mut total = 0;
        while total < SIZE {
            let n = inner.read(&mut buf).await.unwrap();
            assert!(n > 0);
            total += n;
        }
        inner.write_all(b"done").await.unwrap();
        inner.flush().await.unwrap();
        total
    });
    let io: BoxIo = Box::new(client);
    let outer = connect_tls(io, "proxy.test", 8443, &trusting(&proxy_ca)).await.unwrap();
    let proxy = Proxy::from_url("https://proxy.test:8443").unwrap();
    let tunnel = connect_through_proxy(Box::new(outer), &proxy, "secure.test".into(), 443).await.unwrap();
    let mut inner = connect_tls(tunnel, "secure.test", 443, &trusting(&target_ca)).await.unwrap();
    let chunk = vec![7u8; 64 * 1024];
    for _ in 0..SIZE / chunk.len() {
        inner.write_all(&chunk).await.unwrap();
    }
    inner.flush().await.unwrap();
    let mut done = [0u8; 4];
    inner.read_exact(&mut done).await.unwrap();
    assert_eq!(&done, b"done");
    assert_eq!(server_task.await.unwrap(), SIZE);
}

/// Regression: over a socket whose writes complete asynchronously (like
/// `worker::Socket`), a TLS-in-TLS upload must not degrade into tiny records.
#[tokio::test]
async fn tls_in_tls_upload_over_async_socket_is_fast() {
    use crate::net::test_utils::FakeJsSocket;
    use crate::net::write_buffer::WriteBuffer;

    let proxy_ca = TestCa::new("proxy ca");
    let target_ca = TestCa::new("target ca");
    let proxy_cfg = proxy_ca.server_config(&["proxy.test"]);
    let target_cfg = target_ca.server_config(&["secure.test"]);
    const SIZE: usize = 4 << 20;
    let (client, server) = tokio::io::duplex(64 * 1024);
    let server_task = tokio::spawn(async move {
        let mut outer = tls_accept(server, proxy_cfg).await;
        accept_connect(&mut outer, "200 Connection established").await;
        let mut inner = tls_accept(outer, target_cfg).await;
        let mut buf = vec![0u8; 65536];
        let mut total = 0;
        while total < SIZE {
            let n = inner.read(&mut buf).await.unwrap();
            assert!(n > 0);
            total += n;
        }
        inner.write_all(b"done").await.unwrap();
        inner.flush().await.unwrap();
        total
    });
    let socket = FakeJsSocket::new(client);
    let started = socket.started.clone();
    let io: BoxIo = Box::new(WriteBuffer::new(socket));
    let outer = connect_tls(io, "proxy.test", 8443, &trusting(&proxy_ca)).await.unwrap();
    let proxy = Proxy::from_url("https://proxy.test:8443").unwrap();
    let tunnel = connect_through_proxy(Box::new(outer), &proxy, "secure.test".into(), 443).await.unwrap();
    let mut inner = connect_tls(tunnel, "secure.test", 443, &trusting(&target_ca)).await.unwrap();
    let chunk = vec![7u8; 1024];
    let upload = async {
        for _ in 0..SIZE / chunk.len() {
            inner.write_all(&chunk).await.unwrap();
        }
        inner.flush().await.unwrap();
        let mut done = [0u8; 4];
        inner.read_exact(&mut done).await.unwrap();
    };
    tokio::time::timeout(std::time::Duration::from_secs(20), upload).await.expect("upload stalled");
    assert_eq!(server_task.await.unwrap(), SIZE);
    // ~4.2 MB of TLS records in at most 64 KiB socket writes.
    assert!(started.get() < 1000, "{} socket writes", started.get());
}

// ---------------------------------------------------------------------------
// Connection keys (which idle connections a request may reuse)
// ---------------------------------------------------------------------------

fn key(proxy: Option<&str>, target: &str) -> ConnectionKey {
    key_with(proxy, target, TlsSettings::default(), TlsSettings::default())
}

fn key_with(proxy: Option<&str>, target: &str, tls: TlsSettings, proxy_tls: TlsSettings) -> ConnectionKey {
    let target = Target::from_uri(&target.parse().unwrap()).unwrap();
    opts(proxy, tls, proxy_tls).connection_key(&target)
}

fn insecure() -> TlsSettings {
    TlsSettings { reject_unauthorized: false, ..TlsSettings::default() }
}

#[test]
fn direct_keys_are_per_origin() {
    assert_eq!(key(None, "http://a.test/x"), key(None, "http://a.test/y"));
    assert_ne!(key(None, "http://a.test/"), key(None, "http://b.test/"));
    assert_ne!(key(None, "http://a.test/"), key(None, "http://a.test:8080/"));
    assert_ne!(key(None, "http://a.test/"), key(None, "https://a.test:80/"));
}

#[test]
fn tls_settings_are_part_of_https_keys() {
    assert_ne!(
        key_with(None, "https://a.test/", TlsSettings::default(), TlsSettings::default()),
        key_with(None, "https://a.test/", insecure(), TlsSettings::default()),
    );
}

#[test]
fn absolute_form_keys_are_per_proxy_not_per_target() {
    // A plain-http target through an http(s) proxy is sent in absolute form,
    // so one proxy connection serves every target.
    assert_eq!(key(Some("http://p.test:3128"), "http://a.test/"), key(Some("http://p.test:3128"), "http://b.test/"));
    assert_eq!(
        key(Some("https://p.test:3129"), "http://a.test/"),
        key(Some("https://p.test:3129"), "http://b.test:81/")
    );
    assert_ne!(key(Some("http://p.test:3128"), "http://a.test/"), key(Some("http://q.test:3128"), "http://a.test/"));
    assert_ne!(key(Some("http://p.test:3128"), "http://a.test/"), key(None, "http://a.test/"));
}

#[test]
fn tunnel_keys_are_per_proxy_and_target() {
    for proxy in ["http://p.test:3128", "https://p.test:3129", "socks5://p.test:1080"] {
        assert_eq!(key(Some(proxy), "https://a.test/x"), key(Some(proxy), "https://a.test/y"), "{proxy}");
        assert_ne!(key(Some(proxy), "https://a.test/"), key(Some(proxy), "https://b.test/"), "{proxy}");
    }
    assert_eq!(key(Some("socks5://p.test:1080"), "http://a.test/"), key(Some("socks5://p.test:1080"), "http://a.test/"));
    assert_ne!(key(Some("socks5://p.test:1080"), "http://a.test/"), key(Some("socks5://p.test:1080"), "http://b.test/"));
}

#[test]
fn proxy_credentials_and_proxy_tls_are_part_of_keys() {
    assert_ne!(
        key(Some("http://u:one@p.test:3128"), "https://a.test/"),
        key(Some("http://u:two@p.test:3128"), "https://a.test/")
    );
    assert_ne!(
        key(Some("http://u:one@p.test:3128"), "http://a.test/"),
        key(Some("http://u:two@p.test:3128"), "http://a.test/")
    );
    assert_ne!(
        key_with(Some("https://p.test:3129"), "http://a.test/", TlsSettings::default(), TlsSettings::default()),
        key_with(Some("https://p.test:3129"), "http://a.test/", TlsSettings::default(), insecure()),
    );
    assert_ne!(key(Some("http://p.test:3128"), "https://a.test/"), key(Some("socks5://p.test:3128"), "https://a.test/"));
}

#[test]
fn connection_key_debug_redacts_proxy_password() {
    let k = key(Some("http://user:secret@p.test:3128"), "https://a.test/");
    assert!(!format!("{k:?}").contains("secret"));
}
