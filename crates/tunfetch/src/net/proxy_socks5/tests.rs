use super::*;
use crate::net::test_utils::MockServer;
use crate::net::proxy::Proxy;
use crate::net::connect::ConnectError;

// -----------------------------------------------------------------------
// SOCKS5 handshake with no auth (method 0x00)
// -----------------------------------------------------------------------

#[tokio::test]
async fn socks5_handshake_no_auth() {
    let proxy = Proxy::from_url("socks5://proxy.example.com:1080").unwrap();
    let (client, mut server) = tokio::io::duplex(1024);

    let mut mock = MockServer::new(vec![
        // Server response: chosen method = 0x00 (no auth)
        vec![0x05, 0x00],
        // Server response to CONNECT: success
        vec![0x05, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    ]);

    let server_task = tokio::spawn(async move {
        mock.run(&mut server).await;
        mock
    });

    let mut tunnel = Socks5Tunnel::new(
        client,
        &proxy,
        "target.example.com".to_string(),
        443,
    );
    tunnel.connect().await.unwrap();

    let mock = server_task.await.unwrap();
    let data = mock.client_data();

    // Greeting: version=0x05, nmethods=1, method=0x00
    assert_eq!(&data[0..3], &[0x05, 0x01, 0x00]);
    // Connect request: version=0x05, cmd=0x01, rsv=0x00, atyp=0x03(domain),
    // host="target.example.com", port=443
    assert_eq!(data[3], 0x05); // version
    assert_eq!(data[4], 0x01); // cmd = connect
    assert_eq!(data[5], 0x00); // reserved
    assert_eq!(data[6], 0x03); // atyp = domain
    let domain_len = data[7] as usize;
    let domain = std::str::from_utf8(&data[8..8 + domain_len]).unwrap();
    assert_eq!(domain, "target.example.com");
    let port = u16::from_be_bytes([data[8 + domain_len], data[9 + domain_len]]);
    assert_eq!(port, 443);
}

// -----------------------------------------------------------------------
// SOCKS5 handshake with username/password auth (method 0x02)
// -----------------------------------------------------------------------

#[tokio::test]
async fn socks5_handshake_with_auth() {
    let proxy =
        Proxy::from_url("socks5://user:pass@proxy.example.com:1080").unwrap();
    let (client, mut server) = tokio::io::duplex(1024);

    let mut mock = MockServer::new(vec![
        // Server response: chosen method = 0x02 (username/password)
        vec![0x05, 0x02],
        // Server response to auth: success
        vec![0x01, 0x00],
        // Server response to CONNECT: success
        vec![0x05, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    ]);

    let server_task = tokio::spawn(async move {
        mock.run(&mut server).await;
        mock
    });

    let mut tunnel = Socks5Tunnel::new(
        client,
        &proxy,
        "target.example.com".to_string(),
        443,
    );
    tunnel.connect().await.unwrap();

    let mock = server_task.await.unwrap();
    let data = mock.client_data();

    // Greeting: version=0x05, nmethods=2, methods=[0x00, 0x02]
    assert_eq!(&data[0..4], &[0x05, 0x02, 0x00, 0x02]);

    // Auth request: version=0x01, ulen=4, "user", plen=4, "pass"
    let auth_start = 4;
    assert_eq!(data[auth_start], 0x01); // auth version
    let ulen = data[auth_start + 1] as usize;
    let user = std::str::from_utf8(&data[auth_start + 2..auth_start + 2 + ulen]).unwrap();
    assert_eq!(user, "user");
    let plen = data[auth_start + 2 + ulen] as usize;
    let pass = std::str::from_utf8(
        &data[auth_start + 3 + ulen..auth_start + 3 + ulen + plen],
    )
    .unwrap();
    assert_eq!(pass, "pass");
}

// -----------------------------------------------------------------------
// SOCKS5 rejects invalid version
// -----------------------------------------------------------------------

#[tokio::test]
async fn socks5_invalid_version() {
    let proxy = Proxy::from_url("socks5://proxy.example.com:1080").unwrap();
    let (client, mut server) = tokio::io::duplex(1024);

    let mut mock = MockServer::new(vec![
        // Server sends wrong version
        vec![0x04, 0x00],
    ]);

    let _server_task = tokio::spawn(async move {
        mock.run(&mut server).await;
        mock
    });

    let mut tunnel = Socks5Tunnel::new(
        client,
        &proxy,
        "target.example.com".to_string(),
        443,
    );
    let err = tunnel.connect().await.unwrap_err();
    assert!(matches!(err, ConnectError::Socks5(Socks5Error::InvalidVersion(0x04))));
}

// -----------------------------------------------------------------------
// SOCKS5 no acceptable methods
// -----------------------------------------------------------------------

#[tokio::test]
async fn socks5_no_acceptable_methods() {
    let proxy = Proxy::from_url("socks5://proxy.example.com:1080").unwrap();
    let (client, mut server) = tokio::io::duplex(1024);

    let mut mock = MockServer::new(vec![
        // Server rejects all methods
        vec![0x05, 0xFF],
    ]);

    let _server_task = tokio::spawn(async move {
        mock.run(&mut server).await;
        mock
    });

    let mut tunnel = Socks5Tunnel::new(
        client,
        &proxy,
        "target.example.com".to_string(),
        443,
    );
    let err = tunnel.connect().await.unwrap_err();
    assert!(matches!(err, ConnectError::Socks5(Socks5Error::NoAcceptableMethods)));
}

// -----------------------------------------------------------------------
// SOCKS5 auth failure
// -----------------------------------------------------------------------

#[tokio::test]
async fn socks5_auth_failure() {
    let proxy =
        Proxy::from_url("socks5://user:pass@proxy.example.com:1080").unwrap();
    let (client, mut server) = tokio::io::duplex(1024);

    let mut mock = MockServer::new(vec![
        // Server requests auth
        vec![0x05, 0x02],
        // Server rejects auth
        vec![0x01, 0x01],
    ]);

    let _server_task = tokio::spawn(async move {
        mock.run(&mut server).await;
        mock
    });

    let mut tunnel = Socks5Tunnel::new(
        client,
        &proxy,
        "target.example.com".to_string(),
        443,
    );
    let err = tunnel.connect().await.unwrap_err();
    assert!(matches!(err, ConnectError::Socks5(Socks5Error::AuthFailed)));
}

// -----------------------------------------------------------------------
// SOCKS5 CONNECT failure
// -----------------------------------------------------------------------

#[tokio::test]
async fn socks5_connect_failure() {
    let proxy = Proxy::from_url("socks5://proxy.example.com:1080").unwrap();
    let (client, mut server) = tokio::io::duplex(1024);

    let mut mock = MockServer::new(vec![
        // Server accepts no auth
        vec![0x05, 0x00],
        // Server rejects CONNECT (connection refused)
        vec![0x05, 0x05, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    ]);

    let _server_task = tokio::spawn(async move {
        mock.run(&mut server).await;
        mock
    });

    let mut tunnel = Socks5Tunnel::new(
        client,
        &proxy,
        "target.example.com".to_string(),
        443,
    );
    let err = tunnel.connect().await.unwrap_err();
    assert!(matches!(err, ConnectError::Socks5(Socks5Error::ConnectFailed(0x05))));
}

// -----------------------------------------------------------------------
// into_inner returns the stream
// -----------------------------------------------------------------------

#[tokio::test]
async fn into_inner_returns_stream() {
    let proxy = Proxy::from_url("socks5://proxy.example.com:1080").unwrap();
    let (client, _server) = tokio::io::duplex(1024);
    let tunnel = Socks5Tunnel::new(
        client,
        &proxy,
        "target.example.com".to_string(),
        443,
    );

    // We can get the stream back without consuming it
    let _stream = tunnel.into_inner();
}

// -----------------------------------------------------------------------
// IP literal targets use the IPv4 / IPv6 address types
// -----------------------------------------------------------------------

async fn socks5_connect_request_for(host: &str, port: u16) -> Vec<u8> {
    let proxy = Proxy::from_url("socks5://proxy.example.com:1080").unwrap();
    let (client, mut server) = tokio::io::duplex(1024);
    let mut mock = MockServer::new(vec![
        vec![0x05, 0x00],
        vec![0x05, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    ]);
    let server_task = tokio::spawn(async move {
        mock.run(&mut server).await;
        mock
    });
    let mut tunnel = Socks5Tunnel::new(client, &proxy, host.to_string(), port);
    tunnel.connect().await.unwrap();
    let mock = server_task.await.unwrap();
    // Skip the 3-byte greeting
    mock.client_data()[3..].to_vec()
}

#[tokio::test]
async fn socks5_ipv4_target_uses_atyp_1() {
    let req = socks5_connect_request_for("127.0.0.1", 443).await;
    assert_eq!(req, vec![0x05, 0x01, 0x00, 0x01, 127, 0, 0, 1, 0x01, 0xBB]);
}

#[tokio::test]
async fn socks5_ipv6_target_uses_atyp_4() {
    for host in ["::1", "[::1]"] {
        let req = socks5_connect_request_for(host, 80).await;
        let mut expected = vec![0x05, 0x01, 0x00, 0x04];
        expected.extend_from_slice(&[0u8; 15]);
        expected.push(1);
        expected.extend_from_slice(&[0x00, 0x50]);
        assert_eq!(req, expected, "host {host}");
    }
}

#[tokio::test]
async fn socks5_domain_too_long_is_rejected() {
    let proxy = Proxy::from_url("socks5://proxy.example.com:1080").unwrap();
    let (client, mut server) = tokio::io::duplex(1024);
    let mut mock = MockServer::new(vec![vec![0x05, 0x00]]);
    let _server_task = tokio::spawn(async move {
        mock.run(&mut server).await;
    });
    let mut tunnel = Socks5Tunnel::new(client, &proxy, "a".repeat(256), 80);
    let err = tunnel.connect().await.unwrap_err();
    assert!(matches!(err, ConnectError::Socks5(Socks5Error::HostTooLong(_))));
}

// -----------------------------------------------------------------------
// Protocol validation
// -----------------------------------------------------------------------

/// Run a handshake against canned server responses; returns the result and
/// the bytes the client sent.
async fn socks5_handshake(proxy_url: &str, responses: Vec<Vec<u8>>) -> (Result<(), ConnectError>, Vec<u8>) {
    let proxy = Proxy::from_url(proxy_url).unwrap();
    let (client, mut server) = tokio::io::duplex(4096);
    let mut mock = MockServer::new(responses);
    let server_task = tokio::spawn(async move {
        mock.run(&mut server).await;
        // Signal EOF (so a client waiting for more replies fails instead of
        // hanging), then collect whatever else the client sends.
        let _ = tokio::io::AsyncWriteExt::shutdown(&mut server).await;
        let mut rest = Vec::new();
        let _ = tokio::io::AsyncReadExt::read_to_end(&mut server, &mut rest).await;
        let mut data = mock.client_data().to_vec();
        data.extend(rest);
        data
    });
    let mut tunnel = Socks5Tunnel::new(client, &proxy, "target.example.com".to_string(), 443);
    let result = tunnel.connect().await;
    drop(tunnel);
    (result, server_task.await.unwrap())
}

const CONNECT_OK: [u8; 10] = [0x05, 0x00, 0x00, 0x01, 0, 0, 0, 0, 0, 0];

#[tokio::test]
async fn socks5_overlong_credentials_are_rejected_before_sending() {
    let long = "u".repeat(256);
    for url in [
        format!("socks5://{long}:pass@proxy.example.com:1080"),
        format!("socks5://user:{long}@proxy.example.com:1080"),
    ] {
        let (result, sent) = socks5_handshake(&url, vec![]).await;
        let err = result.unwrap_err();
        assert!(
            matches!(err, ConnectError::Socks5(Socks5Error::CredentialsTooLong { .. })),
            "{err:?}"
        );
        assert!(sent.is_empty(), "nothing must be sent: {sent:?}");
        assert!(!err.to_string().contains(&long));
    }
}

#[tokio::test]
async fn socks5_255_byte_credentials_are_accepted() {
    let max = "p".repeat(255);
    let url = format!("socks5://{max}:{max}@proxy.example.com:1080");
    let (result, sent) =
        socks5_handshake(&url, vec![vec![0x05, 0x02], vec![0x01, 0x00], CONNECT_OK.to_vec()]).await;
    result.unwrap();
    assert_eq!(sent[4], 0x01);
    assert_eq!(sent[5], 255);
    assert_eq!(sent[5 + 1 + 255], 255);
}

#[tokio::test]
async fn socks5_method_not_offered_is_rejected() {
    // No credentials: only 0x00 was offered, the server picks user/pass.
    let (result, _) = socks5_handshake("socks5://proxy.example.com:1080", vec![vec![0x05, 0x02]]).await;
    assert!(matches!(result, Err(ConnectError::Socks5(Socks5Error::UnexpectedMethod(0x02)))), "{result:?}");
    // GSSAPI was never offered.
    let (result, _) =
        socks5_handshake("socks5://u:p@proxy.example.com:1080", vec![vec![0x05, 0x01]]).await;
    assert!(matches!(result, Err(ConnectError::Socks5(Socks5Error::UnexpectedMethod(0x01)))), "{result:?}");
}

#[tokio::test]
async fn socks5_auth_reply_version_is_checked() {
    let (result, _) = socks5_handshake(
        "socks5://u:p@proxy.example.com:1080",
        vec![vec![0x05, 0x02], vec![0x05, 0x00]],
    )
    .await;
    assert!(matches!(result, Err(ConnectError::Socks5(Socks5Error::InvalidAuthVersion(0x05)))), "{result:?}");
}

#[tokio::test]
async fn socks5_connect_reply_version_is_checked() {
    let mut reply = CONNECT_OK;
    reply[0] = 0x04;
    let (result, _) =
        socks5_handshake("socks5://proxy.example.com:1080", vec![vec![0x05, 0x00], reply.to_vec()]).await;
    assert!(matches!(result, Err(ConnectError::Socks5(Socks5Error::InvalidVersion(0x04)))), "{result:?}");
}

#[tokio::test]
async fn socks5_unknown_reply_address_type_is_a_protocol_error() {
    let mut reply = CONNECT_OK;
    reply[3] = 0x07;
    let (result, _) =
        socks5_handshake("socks5://proxy.example.com:1080", vec![vec![0x05, 0x00], reply.to_vec()]).await;
    let err = result.unwrap_err();
    assert!(matches!(err, ConnectError::Socks5(Socks5Error::InvalidAddressType(0x07))), "{err:?}");
    assert!(!err.to_string().contains("code 0"));
}

#[tokio::test]
async fn socks5_domain_and_ipv6_reply_addresses_are_consumed() {
    for reply in [
        [&[0x05, 0x00, 0x00, 0x03, 3][..], b"abc", &[0, 80]].concat(),
        [&[0x05, 0x00, 0x00, 0x04][..], &[0; 16], &[0, 80]].concat(),
    ] {
        let (result, _) =
            socks5_handshake("socks5://proxy.example.com:1080", vec![vec![0x05, 0x00], reply]).await;
        result.unwrap();
    }
}

// -----------------------------------------------------------------------
// Handshake messages are flushed (buffered sockets deliver only on flush)
// -----------------------------------------------------------------------

#[tokio::test]
async fn socks5_handshake_flushes_over_buffered_stream() {
    let proxy = Proxy::from_url("socks5://user:pass@proxy.example.com:1080").unwrap();
    let (client, mut server) = tokio::io::duplex(1024);
    let mut mock = MockServer::new(vec![
        vec![0x05, 0x02],
        vec![0x01, 0x00],
        vec![0x05, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    ]);
    let server_task = tokio::spawn(async move {
        mock.run(&mut server).await;
        mock
    });
    let client = tokio::io::BufStream::new(client);
    let mut tunnel = Socks5Tunnel::new(client, &proxy, "target.example.com".to_string(), 443);
    tokio::time::timeout(std::time::Duration::from_secs(5), tunnel.connect())
        .await
        .expect("handshake message never delivered")
        .unwrap();
    server_task.await.unwrap();
}
