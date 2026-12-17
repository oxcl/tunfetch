use super::*;
use crate::net::test_utils::MockServer;
use crate::net::proxy::Proxy;
use crate::net::connect::ConnectError;

fn http_response(status: u16) -> Vec<u8> {
    let status_line = match status {
        200 => "HTTP/1.1 200 Connection established\r\n",
        407 => "HTTP/1.1 407 Proxy Authentication Required\r\n",
        502 => "HTTP/1.1 502 Bad Gateway\r\n",
        _ => "HTTP/1.1 400 Bad Request\r\n",
    };
    format!("{status_line}\r\n").into_bytes()
}

// -----------------------------------------------------------------------
// Basic CONNECT through HTTP proxy
// -----------------------------------------------------------------------

#[tokio::test]
async fn http_connect_basic() {
    let proxy = Proxy::from_url("http://proxy.example.com:8080").unwrap();
    let (client, mut server) = tokio::io::duplex(2048);

    let mut mock = MockServer::new(vec![http_response(200)]);

    let server_task = tokio::spawn(async move {
        mock.run(&mut server).await;
        mock
    });

    let mut tunnel = HttpTunnel::new(
        client,
        &proxy,
        "target.example.com".to_string(),
        443,
    );
    tunnel.connect().await.unwrap();

    let mock = server_task.await.unwrap();
    let data = mock.client_data();
    let request = std::str::from_utf8(data).unwrap();

    // Should send CONNECT method targeting the remote host
    assert!(request.starts_with("CONNECT target.example.com:443 HTTP/1.1\r\n"));
    // Should include Host header
    assert!(request.contains("Host: target.example.com:443\r\n"));
    // Should end with double CRLF
    assert!(request.ends_with("\r\n\r\n"));
}

// -----------------------------------------------------------------------
// CONNECT with proxy auth (Basic)
// -----------------------------------------------------------------------

#[tokio::test]
async fn http_connect_with_basic_auth() {
    let proxy =
        Proxy::from_url("http://user:pass@proxy.example.com:8080").unwrap();
    let (client, mut server) = tokio::io::duplex(2048);

    let mut mock = MockServer::new(vec![http_response(200)]);

    let server_task = tokio::spawn(async move {
        mock.run(&mut server).await;
        mock
    });

    let mut tunnel = HttpTunnel::new(
        client,
        &proxy,
        "target.example.com".to_string(),
        443,
    );
    tunnel.connect().await.unwrap();

    let mock = server_task.await.unwrap();
    let data = mock.client_data();
    let request = std::str::from_utf8(data).unwrap();

    // Should include Proxy-Authorization header
    assert!(request.contains("Proxy-Authorization: Basic "));
    // Verify the base64 encoding of "user:pass"
    // user:pass = dXNlcjpwYXNz in base64
    assert!(request.contains("Proxy-Authorization: Basic dXNlcjpwYXNz\r\n"));
}

// -----------------------------------------------------------------------
// CONNECT failure (non-200 status)
// -----------------------------------------------------------------------

#[tokio::test]
async fn http_connect_failure_407() {
    let proxy = Proxy::from_url("http://proxy.example.com:8080").unwrap();
    let (client, mut server) = tokio::io::duplex(2048);

    let mut mock = MockServer::new(vec![http_response(407)]);

    let _server_task = tokio::spawn(async move {
        mock.run(&mut server).await;
        mock
    });

    let mut tunnel = HttpTunnel::new(
        client,
        &proxy,
        "target.example.com".to_string(),
        443,
    );
    let err = tunnel.connect().await.unwrap_err();
    assert!(matches!(err, ConnectError::Http(HttpTunnelError::ConnectFailed(407))));
}

#[tokio::test]
async fn http_connect_failure_502() {
    let proxy = Proxy::from_url("http://proxy.example.com:8080").unwrap();
    let (client, mut server) = tokio::io::duplex(2048);

    let mut mock = MockServer::new(vec![http_response(502)]);

    let _server_task = tokio::spawn(async move {
        mock.run(&mut server).await;
        mock
    });

    let mut tunnel = HttpTunnel::new(
        client,
        &proxy,
        "target.example.com".to_string(),
        443,
    );
    let err = tunnel.connect().await.unwrap_err();
    assert!(matches!(err, ConnectError::Http(HttpTunnelError::ConnectFailed(502))));
}

// -----------------------------------------------------------------------
// into_inner returns the stream
// -----------------------------------------------------------------------

#[tokio::test]
async fn into_inner_returns_stream() {
    let proxy = Proxy::from_url("http://proxy.example.com:8080").unwrap();
    let (client, _server) = tokio::io::duplex(1024);
    let tunnel = HttpTunnel::new(
        client,
        &proxy,
        "target.example.com".to_string(),
        443,
    );

    let _stream = tunnel.into_inner();
}

// -----------------------------------------------------------------------
// IPv6 literal targets are bracketed in the CONNECT authority
// -----------------------------------------------------------------------

async fn connect_request_for(proxy: &str, host: &str, port: u16) -> String {
    let proxy = Proxy::from_url(proxy).unwrap();
    let (client, mut server) = tokio::io::duplex(2048);
    let mut mock = MockServer::new(vec![http_response(200)]);
    let server_task = tokio::spawn(async move {
        mock.run(&mut server).await;
        mock
    });
    let mut tunnel = HttpTunnel::new(client, &proxy, host.to_string(), port);
    tunnel.connect().await.unwrap();
    let mock = server_task.await.unwrap();
    String::from_utf8(mock.client_data().to_vec()).unwrap()
}

#[tokio::test]
async fn http_connect_ipv6_target_bare() {
    let request = connect_request_for("http://proxy.example.com:8080", "::1", 443).await;
    assert!(request.starts_with("CONNECT [::1]:443 HTTP/1.1\r\n"), "{request}");
    assert!(request.contains("Host: [::1]:443\r\n"));
}

#[tokio::test]
async fn http_connect_ipv6_target_bracketed() {
    let request = connect_request_for("http://proxy.example.com:8080", "[2001:db8::1]", 8443).await;
    assert!(request.starts_with("CONNECT [2001:db8::1]:8443 HTTP/1.1\r\n"), "{request}");
}

// -----------------------------------------------------------------------
// Username without password still authenticates (empty password)
// -----------------------------------------------------------------------

#[tokio::test]
async fn http_connect_username_only_auth() {
    let request = connect_request_for("http://user@proxy.example.com:8080", "target.example.com", 443).await;
    // base64("user:") = "dXNlcjo="
    assert!(request.contains("Proxy-Authorization: Basic dXNlcjo=\r\n"), "{request}");
}

#[tokio::test]
async fn http_connect_percent_encoded_credentials_are_decoded() {
    let request = connect_request_for(
        "http://us%40er:p%3Ass@proxy.example.com:8080",
        "target.example.com",
        443,
    )
    .await;
    // base64("us@er:p:ss") = "dXNAZXI6cDpzcw=="
    assert!(request.contains("Proxy-Authorization: Basic dXNAZXI6cDpzcw==\r\n"), "{request}");
}

// -----------------------------------------------------------------------
// CONNECT response parsing limits
// -----------------------------------------------------------------------

/// Run a CONNECT handshake against a canned proxy response (the proxy closes
/// the connection after sending it).
async fn connect_with_response(response: Vec<u8>) -> Result<(), ConnectError> {
    let proxy = Proxy::from_url("http://proxy.example.com:8080").unwrap();
    let (client, mut server) = tokio::io::duplex(1 << 20);
    let mut mock = MockServer::new(vec![response]);
    let _server_task = tokio::spawn(async move {
        mock.run(&mut server).await;
        let _ = tokio::io::AsyncWriteExt::shutdown(&mut server).await;
        let mut rest = Vec::new();
        let _ = tokio::io::AsyncReadExt::read_to_end(&mut server, &mut rest).await;
    });
    let mut tunnel = HttpTunnel::new(client, &proxy, "target.example.com".to_string(), 443);
    tunnel.connect().await
}

#[tokio::test]
async fn http_connect_any_2xx_is_success() {
    for status in ["200 OK", "201 Created", "204 No Content", "299 Whatever"] {
        let response = format!("HTTP/1.1 {status}\r\nVia: proxy\r\n\r\n").into_bytes();
        connect_with_response(response).await.unwrap_or_else(|e| panic!("{status}: {e}"));
    }
    let response = b"HTTP/1.0 200\r\n\r\n".to_vec();
    connect_with_response(response).await.unwrap();
}

#[tokio::test]
async fn http_connect_non_2xx_fails() {
    for (status, code) in [("199 Odd", 199), ("300 Multiple", 300), ("407 Auth", 407)] {
        let response = format!("HTTP/1.1 {status}\r\n\r\n").into_bytes();
        let err = connect_with_response(response).await.unwrap_err();
        assert!(matches!(err, ConnectError::Http(HttpTunnelError::ConnectFailed(c)) if c == code), "{err:?}");
    }
}

#[tokio::test]
async fn http_connect_eof_before_end_of_headers_is_an_error() {
    for response in [
        &b""[..],
        b"HTTP/1.1 200 Connection established",
        b"HTTP/1.1 200 Connection established\r\n",
        b"HTTP/1.1 200 Connection established\r\nVia: proxy\r\n",
        b"HTTP/1.1 200 Connection established\r\nVia: prox",
    ] {
        let result = connect_with_response(response.to_vec()).await;
        assert!(result.is_err(), "{:?} must fail", String::from_utf8_lossy(response));
    }
}

#[tokio::test]
async fn http_connect_rejects_non_http_status_line() {
    let err = connect_with_response(b"SSH-2.0-OpenSSH 200 x\r\n\r\n".to_vec()).await.unwrap_err();
    assert!(matches!(err, ConnectError::Http(HttpTunnelError::InvalidResponse(_))), "{err:?}");
}

#[tokio::test]
async fn http_connect_rejects_overlong_lines() {
    let mut response = b"HTTP/1.1 200 OK\r\nX-Long: ".to_vec();
    response.extend(std::iter::repeat_n(b'a', 16 * 1024));
    response.extend_from_slice(b"\r\n\r\n");
    let err = connect_with_response(response).await.unwrap_err();
    assert!(matches!(err, ConnectError::Http(HttpTunnelError::ResponseTooLarge)), "{err:?}");
    // An endless status line without any newline must not be buffered forever.
    let err = connect_with_response(vec![b'H'; 16 * 1024]).await.unwrap_err();
    assert!(matches!(err, ConnectError::Http(HttpTunnelError::ResponseTooLarge)), "{err:?}");
}

#[tokio::test]
async fn http_connect_rejects_too_many_headers() {
    let mut response = b"HTTP/1.1 200 OK\r\n".to_vec();
    for i in 0..101 {
        response.extend_from_slice(format!("X-H{i}: v\r\n").as_bytes());
    }
    response.extend_from_slice(b"\r\n");
    let err = connect_with_response(response).await.unwrap_err();
    assert!(matches!(err, ConnectError::Http(HttpTunnelError::ResponseTooLarge)), "{err:?}");
    // 100 headers are fine.
    let mut response = b"HTTP/1.1 200 OK\r\n".to_vec();
    for i in 0..100 {
        response.extend_from_slice(format!("X-H{i}: v\r\n").as_bytes());
    }
    response.extend_from_slice(b"\r\n");
    connect_with_response(response).await.unwrap();
}

#[tokio::test]
async fn http_connect_does_not_consume_tunnel_bytes() {
    use tokio::io::AsyncReadExt;
    let proxy = Proxy::from_url("http://proxy.example.com:8080").unwrap();
    let (client, mut server) = tokio::io::duplex(4096);
    let mut mock = MockServer::new(vec![b"HTTP/1.1 200 OK\r\n\r\nTUNNEL".to_vec()]);
    let _server_task = tokio::spawn(async move {
        mock.run(&mut server).await;
        let mut rest = Vec::new();
        let _ = server.read_to_end(&mut rest).await;
    });
    let mut tunnel = HttpTunnel::new(client, &proxy, "t.example".to_string(), 443);
    tunnel.connect().await.unwrap();
    let mut stream = tunnel.into_inner();
    let mut buf = [0u8; 6];
    stream.read_exact(&mut buf).await.unwrap();
    assert_eq!(&buf, b"TUNNEL");
}

// -----------------------------------------------------------------------
// The CONNECT request is flushed (buffered sockets deliver only on flush)
// -----------------------------------------------------------------------

#[tokio::test]
async fn http_connect_flushes_over_buffered_stream() {
    let proxy = Proxy::from_url("http://proxy.example.com:8080").unwrap();
    let (client, mut server) = tokio::io::duplex(2048);
    let mut mock = MockServer::new(vec![http_response(200)]);
    let server_task = tokio::spawn(async move {
        mock.run(&mut server).await;
        mock
    });
    let client = tokio::io::BufStream::new(client);
    let mut tunnel = HttpTunnel::new(client, &proxy, "target.example.com".to_string(), 443);
    tokio::time::timeout(std::time::Duration::from_secs(5), tunnel.connect())
        .await
        .expect("CONNECT request never delivered")
        .unwrap();
    server_task.await.unwrap();
}
