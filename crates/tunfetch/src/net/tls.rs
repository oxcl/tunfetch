//! Userland TLS (rustls + ring) over any `AsyncRead + AsyncWrite` stream.
//!
//! Cloudflare's runtime TLS cannot be layered inside a proxy tunnel, so every TLS
//! session (to an `https://` proxy, to an `https://` target, or both nested) is
//! performed here, inside the wasm module.

use std::cell::RefCell;
use std::sync::Arc;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::client::Resumption;
use rustls::{ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_rustls::client::TlsStream;
use tokio_rustls::TlsConnector;

use super::host::strip_brackets;

/// TLS settings for one TLS hop (the `tls` or `proxyTls` option).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TlsSettings {
    /// Extra trusted CA certificates (PEM), added to the webpki root store.
    pub ca_pems: Vec<String>,
    /// When false, any server certificate is accepted (like Node's `rejectUnauthorized: false`).
    pub reject_unauthorized: bool,
}

impl Default for TlsSettings {
    fn default() -> Self {
        Self {
            ca_pems: Vec::new(),
            reject_unauthorized: true,
        }
    }
}

/// Errors from TLS configuration or handshakes.
#[derive(Debug, thiserror::Error)]
pub enum TlsError {
    #[error("invalid CA certificate: {0}")]
    InvalidCa(String),

    #[error("invalid TLS server name: {0}")]
    InvalidServerName(String),

    #[error("TLS configuration error: {0}")]
    Config(#[from] rustls::Error),

    #[error("TLS handshake with {host} failed: {source}")]
    Handshake {
        host: String,
        #[source]
        source: std::io::Error,
    },
}

/// The ALPN protocol we speak over TLS.
pub const ALPN_HTTP11: &[u8] = b"http/1.1";

/// ring's provider with its algorithms reordered for wasm, where every
/// handshake and record is paid for in CPU time:
///
/// * key exchange: X25519 first (the group that gets the ClientHello key
///   share). rustls' ring default puts P-384 first, whose generic 32-bit
///   bignum code makes a handshake ~5x more expensive on wasm.
/// * cipher suites: ChaCha20-Poly1305 first, then AES-128-GCM, then
///   AES-256-GCM. Without AES instructions ring falls back to constant-time
///   software AES and GHASH, ~6x slower per byte than ChaCha20-Poly1305
///   (servers that honour client order pick ChaCha20, others still get AES).
///
/// The sets of suites and groups are unchanged; only their order differs.
// ring is the provider that builds for wasm32-unknown-unknown; its deprecation
// note is about missing post-quantum key exchange, which we accept.
#[allow(deprecated)]
fn crypto_provider() -> Arc<CryptoProvider> {
    use rustls::crypto::ring::{cipher_suite::*, default_provider, kx_group};
    let mut provider = default_provider();
    provider.kx_groups = vec![kx_group::X25519, kx_group::SECP256R1, kx_group::SECP384R1];
    provider.cipher_suites = vec![
        TLS13_CHACHA20_POLY1305_SHA256,
        TLS13_AES_128_GCM_SHA256,
        TLS13_AES_256_GCM_SHA384,
        TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305_SHA256,
        TLS_ECDHE_RSA_WITH_CHACHA20_POLY1305_SHA256,
        TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256,
        TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256,
        TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384,
        TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384,
    ];
    Arc::new(provider)
}

/// rustls' default time provider uses `std::time::SystemTime`, which panics on
/// wasm32-unknown-unknown; use the JS clock there instead.
#[cfg(target_arch = "wasm32")]
fn time_provider() -> Arc<dyn rustls::time_provider::TimeProvider> {
    #[derive(Debug)]
    struct JsDateTimeProvider;

    impl rustls::time_provider::TimeProvider for JsDateTimeProvider {
        fn current_time(&self) -> Option<UnixTime> {
            let millis = js_sys::Date::now();
            Some(UnixTime::since_unix_epoch(std::time::Duration::from_millis(
                millis as u64,
            )))
        }
    }

    Arc::new(JsDateTimeProvider)
}

#[cfg(not(target_arch = "wasm32"))]
fn time_provider() -> Arc<dyn rustls::time_provider::TimeProvider> {
    Arc::new(rustls::time_provider::DefaultTimeProvider)
}

/// Parse every certificate in a PEM string.
fn parse_pem_certs(pem: &str) -> Result<Vec<CertificateDer<'static>>, TlsError> {
    let certs = CertificateDer::pem_slice_iter(pem.as_bytes())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| TlsError::InvalidCa(e.to_string()))?;
    if certs.is_empty() {
        return Err(TlsError::InvalidCa("no PEM certificate found".into()));
    }
    Ok(certs)
}

/// How many (settings, port) pairs keep a cached config (and session cache).
const CONFIG_CACHE_CAPACITY: usize = 32;

/// Number of servers (per config) whose TLS sessions are kept for resumption.
const SESSION_CACHE_SERVERS: usize = 64;

/// What a cached client config is specific to.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ConfigKey {
    settings: TlsSettings,
    port: u16,
}

thread_local! {
    /// Most recently used first. Per isolate on Workers (wasm has one thread);
    /// it holds only configuration and session secrets, never I/O objects.
    static CONFIG_CACHE: RefCell<Vec<(ConfigKey, Arc<ClientConfig>)>> = const { RefCell::new(Vec::new()) };
}

/// The rustls client config for TLS connections with `settings` to servers
/// on `port`, cached (least recently used entries are evicted).
///
/// Reusing the config skips rebuilding the root store and, more importantly,
/// keeps its session cache: repeat connections to a server resume their TLS
/// session (TLS 1.3 PSK / TLS 1.2 tickets), which skips certificate-chain
/// verification and, for TLS 1.2, the key exchange.
///
/// Sessions never cross settings: each distinct `TlsSettings` (CA list,
/// `rejectUnauthorized`) has its own config and session cache, so a session
/// accepted without verification, or trusted through an extra CA, is never
/// resumed by a connection with stricter settings. rustls caches sessions by
/// server name only; keying by port as well (like browsers do) keeps
/// different servers on one host from using up each other's single-use
/// TLS 1.3 tickets.
pub fn client_config(settings: &TlsSettings, port: u16) -> Result<Arc<ClientConfig>, TlsError> {
    let cached = CONFIG_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        let pos = cache
            .iter()
            .position(|(key, _)| key.port == port && key.settings == *settings)?;
        let entry = cache.remove(pos);
        let config = entry.1.clone();
        cache.insert(0, entry);
        Some(config)
    });
    if let Some(config) = cached {
        return Ok(config);
    }

    let config = build_client_config(settings)?;
    CONFIG_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        let key = ConfigKey { settings: settings.clone(), port };
        cache.insert(0, (key, config.clone()));
        cache.truncate(CONFIG_CACHE_CAPACITY);
    });
    Ok(config)
}

/// Build a rustls client config for the given settings.
fn build_client_config(settings: &TlsSettings) -> Result<Arc<ClientConfig>, TlsError> {
    let provider = crypto_provider();
    let builder = ClientConfig::builder_with_details(provider.clone(), time_provider())
        .with_safe_default_protocol_versions()?;

    let mut config = if settings.reject_unauthorized {
        let mut roots = RootCertStore {
            roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
        };
        for pem in &settings.ca_pems {
            for cert in parse_pem_certs(pem)? {
                roots
                    .add(cert)
                    .map_err(|e| TlsError::InvalidCa(e.to_string()))?;
            }
        }
        builder.with_root_certificates(roots).with_no_client_auth()
    } else {
        builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AcceptAnyServerCert { provider }))
            .with_no_client_auth()
    };

    config.alpn_protocols = vec![ALPN_HTTP11.to_vec()];
    config.resumption = Resumption::in_memory_sessions(SESSION_CACHE_SERVERS);
    Ok(Arc::new(config))
}

/// Convert a URL host into a TLS server name. IP literals (including bracketed
/// IPv6) become IP server names, for which rustls sends no SNI.
pub fn server_name(host: &str) -> Result<ServerName<'static>, TlsError> {
    let bare = strip_brackets(host);
    ServerName::try_from(bare.to_string()).map_err(|_| TlsError::InvalidServerName(host.into()))
}

/// Perform a TLS client handshake with the server `host:port` over `stream`.
pub async fn connect_tls<S>(
    stream: S,
    host: &str,
    port: u16,
    settings: &TlsSettings,
) -> Result<ClientTlsStream<S>, TlsError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let config = client_config(settings, port)?;
    let name = server_name(host)?;
    TlsConnector::from(config)
        .connect(name, stream)
        .await
        .map(|inner| ClientTlsStream { inner })
        .map_err(|source| TlsError::Handshake {
            host: host.to_string(),
            source,
        })
}

/// Client TLS stream that treats a peer closing the transport without a TLS
/// `close_notify` as a clean EOF, like browsers and curl do for HTTP/1.1.
/// HTTP framing (Content-Length / chunked) still detects truncated bodies.
pub struct ClientTlsStream<S> {
    inner: TlsStream<S>,
}

impl<S> ClientTlsStream<S> {
    pub fn get_ref(&self) -> (&S, &rustls::ClientConnection) {
        self.inner.get_ref()
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> AsyncRead for ClientTlsStream<S> {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match std::pin::Pin::new(&mut self.inner).poll_read(cx, buf) {
            std::task::Poll::Ready(Err(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                std::task::Poll::Ready(Ok(()))
            }
            other => other,
        }
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> AsyncWrite for ClientTlsStream<S> {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        std::pin::Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// Certificate verifier used for `rejectUnauthorized: false`: accepts any
/// certificate chain and name, but still checks handshake signatures so the
/// session is bound to the presented key.
#[derive(Debug)]
struct AcceptAnyServerCert {
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for AcceptAnyServerCert {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::test_utils::{tls_accept, TestCa};
    use rustls::{CipherSuite, NamedGroup};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// What the server observed about the handshake.
    #[derive(Debug)]
    struct ServerView {
        sni: Option<String>,
        alpn: Option<Vec<u8>>,
    }

    /// Run a TLS echo-ish server on one end of a duplex and a client on the
    /// other. On success the client sends "ping" and expects "pong".
    async fn handshake(
        server_config: Arc<rustls::ServerConfig>,
        host: &str,
        settings: &TlsSettings,
    ) -> (Result<Option<Vec<u8>>, TlsError>, Option<ServerView>) {
        let (client, server) = tokio::io::duplex(64 * 1024);

        let server_task = tokio::spawn(async move {
            let acceptor = tokio_rustls::TlsAcceptor::from(server_config);
            let mut tls = match acceptor.accept(server).await {
                Ok(tls) => tls,
                Err(_) => return None,
            };
            let view = ServerView {
                sni: tls.get_ref().1.server_name().map(str::to_string),
                alpn: tls.get_ref().1.alpn_protocol().map(<[u8]>::to_vec),
            };
            let mut buf = [0u8; 4];
            tls.read_exact(&mut buf).await.unwrap();
            assert_eq!(&buf, b"ping");
            tls.write_all(b"pong").await.unwrap();
            tls.flush().await.unwrap();
            Some(view)
        });

        let result = match connect_tls(client, host, 443, settings).await {
            Ok(mut tls) => {
                let alpn = tls.get_ref().1.alpn_protocol().map(<[u8]>::to_vec);
                tls.write_all(b"ping").await.unwrap();
                tls.flush().await.unwrap();
                let mut buf = [0u8; 4];
                tls.read_exact(&mut buf).await.unwrap();
                assert_eq!(&buf, b"pong");
                Ok(alpn)
            }
            Err(e) => Err(e),
        };

        (result, server_task.await.unwrap())
    }

    fn trusting(ca: &TestCa) -> TlsSettings {
        TlsSettings {
            ca_pems: vec![ca.pem()],
            reject_unauthorized: true,
        }
    }

    fn insecure() -> TlsSettings {
        TlsSettings {
            ca_pems: vec![],
            reject_unauthorized: false,
        }
    }

    // -----------------------------------------------------------------------
    // Settings
    // -----------------------------------------------------------------------

    #[test]
    fn default_settings_verify_with_no_extra_cas() {
        let s = TlsSettings::default();
        assert!(s.reject_unauthorized);
        assert!(s.ca_pems.is_empty());
    }

    #[test]
    fn default_config_builds_and_offers_http11() {
        let config = client_config(&TlsSettings::default(), 443).unwrap();
        assert_eq!(config.alpn_protocols, vec![b"http/1.1".to_vec()]);
    }

    #[test]
    fn invalid_ca_pem_is_rejected() {
        let settings = TlsSettings {
            ca_pems: vec!["not a certificate".into()],
            reject_unauthorized: true,
        };
        assert!(matches!(
            client_config(&settings, 443).unwrap_err(),
            TlsError::InvalidCa(_)
        ));
    }

    #[test]
    fn invalid_ca_pem_is_ignored_when_not_verifying() {
        let settings = TlsSettings {
            ca_pems: vec!["not a certificate".into()],
            reject_unauthorized: false,
        };
        assert!(client_config(&settings, 443).is_ok());
    }

    // -----------------------------------------------------------------------
    // Algorithm preferences (CPU cost on wasm, see crypto_provider)
    // -----------------------------------------------------------------------

    #[test]
    fn x25519_is_the_preferred_key_exchange_group() {
        // The first group gets the ClientHello key share. ring's P-384 runs
        // on generic 32-bit bignum code on wasm and is several times slower.
        let config = client_config(&TlsSettings::default(), 443).unwrap();
        let groups: Vec<_> = config.crypto_provider().kx_groups.iter().map(|g| g.name()).collect();
        assert_eq!(
            groups,
            vec![NamedGroup::X25519, NamedGroup::secp256r1, NamedGroup::secp384r1]
        );
    }

    #[test]
    fn chacha20_poly1305_is_preferred_over_aes_gcm() {
        // Without AES instructions (wasm) ring's constant-time AES-GCM is
        // ~6x slower than ChaCha20-Poly1305. Same suites as rustls' default,
        // only reordered.
        let config = client_config(&TlsSettings::default(), 443).unwrap();
        let suites: Vec<_> = config.crypto_provider().cipher_suites.iter().map(|s| s.suite()).collect();
        assert_eq!(
            suites,
            vec![
                CipherSuite::TLS13_CHACHA20_POLY1305_SHA256,
                CipherSuite::TLS13_AES_128_GCM_SHA256,
                CipherSuite::TLS13_AES_256_GCM_SHA384,
                CipherSuite::TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305_SHA256,
                CipherSuite::TLS_ECDHE_RSA_WITH_CHACHA20_POLY1305_SHA256,
                CipherSuite::TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256,
                CipherSuite::TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256,
                CipherSuite::TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384,
                CipherSuite::TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384,
            ]
        );
    }

    #[tokio::test]
    async fn handshake_negotiates_chacha20_with_a_client_order_server() {
        let ca = TestCa::new("suite ca");
        let (client, server) = tokio::io::duplex(64 * 1024);
        let config = ca.server_config(&["suite.test"]);
        let server_task = tokio::spawn(async move { tls_accept(server, config).await });
        let tls = connect_tls(client, "suite.test", 443, &trusting(&ca)).await.unwrap();
        assert_eq!(
            tls.get_ref().1.negotiated_cipher_suite().map(|s| s.suite()),
            Some(CipherSuite::TLS13_CHACHA20_POLY1305_SHA256)
        );
        drop(server_task.await.unwrap());
    }

    // -----------------------------------------------------------------------
    // Config cache and session resumption
    // -----------------------------------------------------------------------

    #[test]
    fn config_is_cached_per_settings() {
        let ca = TestCa::new("cache ca");
        let a = client_config(&trusting(&ca), 443).unwrap();
        let b = client_config(&trusting(&ca), 443).unwrap();
        assert!(Arc::ptr_eq(&a, &b), "same settings must reuse the config");

        let default = client_config(&TlsSettings::default(), 443).unwrap();
        let insecure_a = client_config(&insecure(), 443).unwrap();
        assert!(!Arc::ptr_eq(&a, &default));
        assert!(!Arc::ptr_eq(&a, &insecure_a));
        assert!(!Arc::ptr_eq(&default, &insecure_a));
        assert!(Arc::ptr_eq(&insecure_a, &client_config(&insecure(), 443).unwrap()));
    }

    #[test]
    fn config_is_cached_per_port() {
        // Sessions (single-use TLS 1.3 tickets) are cached per server name;
        // separate ports keep e.g. an https proxy and a target on the same
        // host from consuming each other's tickets.
        let a = client_config(&TlsSettings::default(), 443).unwrap();
        let b = client_config(&TlsSettings::default(), 8443).unwrap();
        assert!(!Arc::ptr_eq(&a, &b));
        assert!(Arc::ptr_eq(&b, &client_config(&TlsSettings::default(), 8443).unwrap()));
    }

    #[test]
    fn config_cache_is_bounded() {
        let first = TlsSettings { ca_pems: vec![TestCa::new("first").pem()], reject_unauthorized: true };
        let config = client_config(&first, 443).unwrap();
        for i in 0..CONFIG_CACHE_CAPACITY {
            let s = TlsSettings { ca_pems: vec![TestCa::new(&format!("ca {i}")).pem()], reject_unauthorized: true };
            client_config(&s, 443).unwrap();
        }
        CONFIG_CACHE.with(|c| assert_eq!(c.borrow().len(), CONFIG_CACHE_CAPACITY));
        // The least recently used entry was evicted: a new config is built.
        assert!(!Arc::ptr_eq(&config, &client_config(&first, 443).unwrap()));
    }

    #[test]
    fn invalid_settings_are_not_cached() {
        let settings = TlsSettings { ca_pems: vec!["not a certificate".into()], reject_unauthorized: true };
        assert!(client_config(&settings, 443).is_err());
        assert!(client_config(&settings, 443).is_err());
        CONFIG_CACHE.with(|c| assert!(c.borrow().iter().all(|(k, _)| k.settings != settings)));
    }

    /// Handshake with `server_config` and report how the session was set up.
    async fn handshake_kind(
        server_config: Arc<rustls::ServerConfig>,
        host: &str,
        settings: &TlsSettings,
    ) -> Result<rustls::HandshakeKind, TlsError> {
        handshake_kind_on_port(server_config, host, 443, settings).await
    }

    async fn handshake_kind_on_port(
        server_config: Arc<rustls::ServerConfig>,
        host: &str,
        port: u16,
        settings: &TlsSettings,
    ) -> Result<rustls::HandshakeKind, TlsError> {
        let (client, server) = tokio::io::duplex(64 * 1024);
        let server_task = tokio::spawn(async move {
            let acceptor = tokio_rustls::TlsAcceptor::from(server_config);
            if let Ok(mut tls) = acceptor.accept(server).await {
                // Send data so the client also reads the session tickets
                // that follow the handshake.
                let _ = tls.write_all(b"x").await;
                let _ = tls.shutdown().await;
            }
        });
        let result = match connect_tls(client, host, port, settings).await {
            Ok(mut tls) => {
                let mut out = Vec::new();
                tls.read_to_end(&mut out).await.unwrap();
                Ok(tls.get_ref().1.handshake_kind().unwrap())
            }
            Err(e) => Err(e),
        };
        server_task.await.unwrap();
        result
    }

    #[tokio::test]
    async fn repeat_handshake_to_the_same_host_resumes_the_session() {
        let ca = TestCa::new("resume ca");
        let server = ca.server_config(&["resume.test"]);
        let settings = trusting(&ca);
        // (Full or FullWithHelloRetryRequest: rustls servers prefer P-384.)
        let first = handshake_kind(server.clone(), "resume.test", &settings).await.unwrap();
        assert_ne!(first, rustls::HandshakeKind::Resumed);
        let second = handshake_kind(server, "resume.test", &settings).await.unwrap();
        assert_eq!(second, rustls::HandshakeKind::Resumed);
    }

    #[tokio::test]
    async fn servers_on_different_ports_of_a_host_resume_independently() {
        let ca = TestCa::new("ports ca");
        let settings = trusting(&ca);
        let a = ca.server_config(&["ports.test"]);
        let b = ca.server_config(&["ports.test"]);
        let kind = |server: &Arc<rustls::ServerConfig>, port| {
            handshake_kind_on_port(server.clone(), "ports.test", port, &settings)
        };
        assert_ne!(kind(&a, 1001).await.unwrap(), rustls::HandshakeKind::Resumed);
        assert_ne!(kind(&b, 1002).await.unwrap(), rustls::HandshakeKind::Resumed);
        assert_eq!(kind(&a, 1001).await.unwrap(), rustls::HandshakeKind::Resumed);
        assert_eq!(kind(&b, 1002).await.unwrap(), rustls::HandshakeKind::Resumed);
    }

    #[tokio::test]
    async fn session_from_an_unverified_handshake_is_not_reused_when_verifying() {
        // rejectUnauthorized:false accepted an untrusted certificate; a later
        // verifying request to the same host must not skip verification by
        // resuming that session.
        let ca = TestCa::new("untrusted ca");
        let server = ca.server_config(&["mitm.test"]);
        let kind = handshake_kind(server.clone(), "mitm.test", &insecure()).await.unwrap();
        assert_ne!(kind, rustls::HandshakeKind::Resumed);
        let err = handshake_kind(server, "mitm.test", &TlsSettings::default()).await.unwrap_err();
        assert!(err.to_string().contains("UnknownIssuer"), "{err}");
    }

    #[tokio::test]
    async fn session_trusted_via_a_custom_ca_is_not_reused_without_it() {
        let ca = TestCa::new("custom ca");
        let server = ca.server_config(&["custom.test"]);
        handshake_kind(server.clone(), "custom.test", &trusting(&ca)).await.unwrap();
        let other = TlsSettings { ca_pems: vec![TestCa::new("other").pem()], reject_unauthorized: true };
        let err = handshake_kind(server, "custom.test", &other).await.unwrap_err();
        assert!(err.to_string().contains("UnknownIssuer"), "{err}");
    }

    #[test]
    fn pem_bundle_with_multiple_certs_is_accepted() {
        let bundle = format!("{}\n{}", TestCa::new("a").pem(), TestCa::new("b").pem());
        assert_eq!(parse_pem_certs(&bundle).unwrap().len(), 2);
    }

    // -----------------------------------------------------------------------
    // Server names
    // -----------------------------------------------------------------------

    #[test]
    fn server_name_for_dns_host() {
        assert!(matches!(
            server_name("example.com").unwrap(),
            ServerName::DnsName(_)
        ));
    }

    #[test]
    fn server_name_for_ip_literals() {
        assert!(matches!(
            server_name("127.0.0.1").unwrap(),
            ServerName::IpAddress(_)
        ));
        assert!(matches!(
            server_name("[::1]").unwrap(),
            ServerName::IpAddress(_)
        ));
        assert!(matches!(
            server_name("::1").unwrap(),
            ServerName::IpAddress(_)
        ));
    }

    #[test]
    fn server_name_rejects_garbage() {
        assert!(matches!(
            server_name("bad host!").unwrap_err(),
            TlsError::InvalidServerName(_)
        ));
    }

    // -----------------------------------------------------------------------
    // Handshakes
    // -----------------------------------------------------------------------

    #[tokio::test]
    async fn handshake_succeeds_with_custom_ca() {
        let ca = TestCa::new("test ca");
        let (res, view) = handshake(ca.server_config(&["localhost"]), "localhost", &trusting(&ca)).await;
        assert_eq!(res.unwrap(), Some(b"http/1.1".to_vec()));
        let view = view.unwrap();
        assert_eq!(view.sni.as_deref(), Some("localhost"));
        assert_eq!(view.alpn.as_deref(), Some(&b"http/1.1"[..]));
    }

    #[tokio::test]
    async fn handshake_succeeds_when_ca_is_one_of_several() {
        let ca = TestCa::new("test ca");
        let settings = TlsSettings {
            ca_pems: vec![TestCa::new("other").pem(), ca.pem()],
            reject_unauthorized: true,
        };
        let (res, _) = handshake(ca.server_config(&["localhost"]), "localhost", &settings).await;
        assert!(res.is_ok());
    }

    #[tokio::test]
    async fn unknown_ca_is_rejected_by_default() {
        let ca = TestCa::new("test ca");
        let (res, view) = handshake(
            ca.server_config(&["localhost"]),
            "localhost",
            &TlsSettings::default(),
        )
        .await;
        let err = res.unwrap_err();
        assert!(matches!(err, TlsError::Handshake { .. }));
        assert!(err.to_string().contains("UnknownIssuer"), "{err}");
        assert!(view.is_none());
    }

    #[tokio::test]
    async fn hostname_mismatch_is_rejected() {
        let ca = TestCa::new("test ca");
        let (res, _) = handshake(ca.server_config(&["other.test"]), "localhost", &trusting(&ca)).await;
        let err = res.unwrap_err();
        assert!(err.to_string().contains("not valid for name"), "{err}");
    }

    #[tokio::test]
    async fn reject_unauthorized_false_accepts_unknown_ca() {
        let ca = TestCa::new("test ca");
        let (res, _) = handshake(ca.server_config(&["localhost"]), "localhost", &insecure()).await;
        assert!(res.is_ok());
    }

    #[tokio::test]
    async fn reject_unauthorized_false_accepts_hostname_mismatch() {
        let ca = TestCa::new("test ca");
        let (res, _) = handshake(ca.server_config(&["other.test"]), "localhost", &insecure()).await;
        assert!(res.is_ok());
    }

    #[tokio::test]
    async fn no_sni_for_ipv4_literal() {
        let ca = TestCa::new("test ca");
        let (res, view) = handshake(ca.server_config(&["127.0.0.1"]), "127.0.0.1", &trusting(&ca)).await;
        assert!(res.is_ok());
        assert_eq!(view.unwrap().sni, None);
    }

    #[tokio::test]
    async fn ipv6_literal_is_verified_against_ip_san_without_sni() {
        let ca = TestCa::new("test ca");
        let (res, view) = handshake(ca.server_config(&["::1"]), "[::1]", &trusting(&ca)).await;
        assert!(res.is_ok());
        assert_eq!(view.unwrap().sni, None);
    }

    #[tokio::test]
    async fn missing_close_notify_reads_as_clean_eof() {
        // Many HTTP/1.1 servers close the TCP connection without sending a TLS
        // close_notify. Browsers/curl treat that as EOF; so must we (bodies
        // delimited by connection close would otherwise fail).
        let ca = TestCa::new("eof ca");
        let config = ca.server_config(&["eof.test"]);
        let (client, server) = tokio::io::duplex(64 * 1024);
        let server_task = tokio::spawn(async move {
            let mut tls = tokio_rustls::TlsAcceptor::from(config).accept(server).await.unwrap();
            tls.write_all(b"body until close").await.unwrap();
            tls.flush().await.unwrap();
            // Drop the transport without close_notify.
            let (inner, _session) = tls.into_inner();
            drop(inner);
        });
        let mut tls = connect_tls(client, "eof.test", 443, &trusting(&ca)).await.unwrap();
        let mut out = Vec::new();
        tls.read_to_end(&mut out).await.expect("EOF without close_notify must not be an error");
        assert_eq!(out, b"body until close");
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn tls_in_tls() {
        // Outer session (e.g. to an https proxy) carrying an inner session (to the target).
        let outer_ca = TestCa::new("proxy ca");
        let inner_ca = TestCa::new("target ca");
        let outer_cfg = outer_ca.server_config(&["proxy.test"]);
        let inner_cfg = inner_ca.server_config(&["target.test"]);
        let (client, server) = tokio::io::duplex(64 * 1024);

        let server_task = tokio::spawn(async move {
            let outer = tls_accept(server, outer_cfg).await;
            let mut inner = tls_accept(outer, inner_cfg).await;
            assert_eq!(inner.get_ref().1.server_name(), Some("target.test"));
            inner.write_all(b"hello from inside").await.unwrap();
            inner.shutdown().await.unwrap();
        });

        let outer = connect_tls(client, "proxy.test", 443, &trusting(&outer_ca)).await.unwrap();
        let mut inner = connect_tls(outer, "target.test", 443, &trusting(&inner_ca)).await.unwrap();
        let mut got = Vec::new();
        inner.read_to_end(&mut got).await.unwrap();
        assert_eq!(got, b"hello from inside");
        server_task.await.unwrap();
    }
}
