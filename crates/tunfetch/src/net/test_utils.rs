use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// A mock server that reads bytes from the client and writes predefined responses.
pub struct MockServer {
    read_buf: Vec<u8>,
    responses: Vec<Vec<u8>>,
}

impl MockServer {
    pub fn new(responses: Vec<Vec<u8>>) -> Self {
        Self {
            read_buf: Vec::new(),
            responses,
        }
    }

    pub async fn run<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
        &mut self,
        stream: &mut S,
    ) {
        for response in &self.responses {
            let mut buf = vec![0u8; 8192];
            let n = stream.read(&mut buf).await.expect("failed to read from stream");
            self.read_buf.extend_from_slice(&buf[..n]);

            stream.write_all(response).await.expect("failed to write to stream");
            stream.flush().await.expect("failed to flush stream");
        }
    }

    pub fn client_data(&self) -> &[u8] {
        &self.read_buf
    }
}

// ---------------------------------------------------------------------------
// In-memory HTTP/1.1 origin server + connector for fetch-core tests
// ---------------------------------------------------------------------------

use std::cell::RefCell;
use std::rc::Rc;

use super::connection::{Connection, Connector, RequestForm, Target};
use super::pool::tests::TestScope;
use super::pool::{Pool, PoolConfig, Reuse};
use super::transport::TransportOptions;

/// A request as received by the mock server.
#[derive(Debug, Clone)]
pub struct RecordedRequest {
    pub target: Target,
    /// Index of the connection (0 for the first `connect`) it arrived on.
    pub conn: usize,
    /// Raw request head (request line + headers), CRLF separated.
    pub head: String,
    /// The body (de-chunked); empty when the server does not read bodies.
    pub body: Vec<u8>,
}

impl RecordedRequest {
    pub fn request_line(&self) -> &str {
        self.head.split("\r\n").next().unwrap()
    }

    /// Header lines exactly as written on the wire ("Name: value").
    pub fn header_lines(&self) -> Vec<&str> {
        self.head.split("\r\n").skip(1).filter(|l| !l.is_empty()).collect()
    }

    /// Values of a header (case-insensitive name lookup).
    pub fn header(&self, name: &str) -> Vec<String> {
        self.header_lines()
            .into_iter()
            .filter_map(|l| l.split_once(':'))
            .filter(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.trim().to_string())
            .collect()
    }

    pub fn is_chunked(&self) -> bool {
        self.header("transfer-encoding").iter().any(|v| v.eq_ignore_ascii_case("chunked"))
    }
}

/// What the mock server does after receiving a request.
pub enum MockReply {
    /// Write these bytes, then close the write side.
    Bytes(Vec<u8>),
    /// Write these bytes and keep the connection open for the next request.
    KeepAlive(Vec<u8>),
    /// Write `first`, then wait for `rest` to resolve, write it and close.
    Delayed(Vec<u8>, futures_channel::oneshot::Receiver<Vec<u8>>),
    /// Never answer; read (and discard) until the client closes.
    Silent,
    /// Never answer and stop reading (the client's writes back up).
    Stall,
    /// Close the connection without answering.
    Close,
}

pub fn reply(raw: &str) -> MockReply {
    MockReply::Bytes(raw.as_bytes().to_vec())
}

pub fn reply_with_body(head: &str, body: &[u8]) -> MockReply {
    let mut raw = head.as_bytes().to_vec();
    raw.extend_from_slice(body);
    MockReply::Bytes(raw)
}

/// A response written on a connection that stays open.
pub fn keep_alive(raw: &str) -> MockReply {
    MockReply::KeepAlive(raw.as_bytes().to_vec())
}

type Handler = dyn Fn(&RecordedRequest) -> MockReply;

#[derive(Default)]
pub struct MockState {
    pub requests: Vec<RecordedRequest>,
    pub connects: Vec<Target>,
    /// Number of connections that have ended (normally: the client closed).
    pub closed: usize,
}

/// Connector that serves every connection with an in-memory mock server.
#[derive(Clone)]
pub struct MockConnector {
    pub state: Rc<RefCell<MockState>>,
    handler: Rc<Handler>,
    pub form: RequestForm,
    pub proxy_authorization: Option<String>,
    pub fail_with: Option<String>,
    /// When false the server reads request heads only (bodies stay unread).
    pub read_bodies: bool,
    /// Keep-alive pool and the request context calls are made in.
    reuse: Option<(Rc<Pool>, Rc<TestScope>)>,
}

impl MockConnector {
    pub fn new(handler: impl Fn(&RecordedRequest) -> MockReply + 'static) -> Self {
        MockConnector {
            state: Rc::default(),
            handler: Rc::new(handler),
            form: RequestForm::Origin,
            proxy_authorization: None,
            fail_with: None,
            read_bodies: true,
            reuse: None,
        }
    }

    /// Reuse connections (from a fresh pool), all calls in one context.
    pub fn with_pool(mut self) -> Self {
        let pool = Rc::new(Pool::new(PoolConfig::default()));
        self.reuse = Some((pool, TestScope::current()));
        self
    }

    /// The same server and pool, used from another request context (this
    /// connector's context is no longer current).
    pub fn in_new_scope(&self) -> Self {
        let mut other = self.clone();
        if let Some((pool, scope)) = &self.reuse {
            scope.0.set(false);
            other.reuse = Some((pool.clone(), TestScope::current()));
        }
        other
    }

    pub fn requests(&self) -> Vec<RecordedRequest> {
        self.state.borrow().requests.clone()
    }

    pub fn closed(&self) -> usize {
        self.state.borrow().closed
    }

    pub fn connects(&self) -> usize {
        self.state.borrow().connects.len()
    }

    /// Wait until `n` connections have ended.
    pub async fn wait_closed(&self, n: usize) {
        for _ in 0..10_000 {
            if self.closed() >= n {
                return;
            }
            tokio::task::yield_now().await;
        }
        panic!("expected {n} closed connections, saw {}", self.closed());
    }

    /// Wait until the server has received `n` requests.
    pub async fn wait_requests(&self, n: usize) {
        for _ in 0..10_000 {
            if self.requests().len() >= n {
                return;
            }
            tokio::task::yield_now().await;
        }
        panic!("expected {n} requests, saw {}", self.requests().len());
    }
}

impl Connector for MockConnector {
    fn reuse(&self, target: &Target) -> Option<Reuse> {
        let (pool, scope) = self.reuse.as_ref()?;
        // Absolute-form connections go to a (pretend) proxy.
        let proxy = (self.form == RequestForm::Absolute).then(|| crate::net::Proxy::from_url("http://proxy.test:3128").unwrap());
        let key = TransportOptions { proxy, ..TransportOptions::default() }.connection_key(target);
        Some(Reuse { pool: pool.clone(), key, scope: scope.clone() })
    }

    async fn connect(&self, target: &Target) -> Result<Connection, String> {
        if let Some(err) = &self.fail_with {
            return Err(err.clone());
        }
        let conn = {
            let mut state = self.state.borrow_mut();
            state.connects.push(target.clone());
            state.connects.len() - 1
        };
        let (client, server) = tokio::io::duplex(64 * 1024);
        let server = MockConn {
            stream: server,
            buf: Vec::new(),
            target: target.clone(),
            conn,
            state: self.state.clone(),
            handler: self.handler.clone(),
            read_bodies: self.read_bodies,
        };
        tokio::task::spawn_local(server.serve());
        Ok(Connection {
            io: Box::new(client),
            request_form: self.form,
            proxy_authorization: self.proxy_authorization.clone(),
        })
    }
}

/// The server side of one mock connection.
struct MockConn {
    stream: tokio::io::DuplexStream,
    buf: Vec<u8>,
    target: Target,
    conn: usize,
    state: Rc<RefCell<MockState>>,
    handler: Rc<Handler>,
    read_bodies: bool,
}

impl MockConn {
    async fn serve(mut self) {
        self.serve_requests().await;
        self.state.borrow_mut().closed += 1;
    }

    /// Read more bytes into `buf`; false on EOF/error.
    async fn fill(&mut self) -> bool {
        let mut tmp = [0u8; 4096];
        match self.stream.read(&mut tmp).await {
            Ok(0) | Err(_) => false,
            Ok(n) => {
                self.buf.extend_from_slice(&tmp[..n]);
                true
            }
        }
    }

    /// Take `n` bytes from the buffer, reading more as needed.
    async fn take(&mut self, n: usize) -> Option<Vec<u8>> {
        while self.buf.len() < n {
            if !self.fill().await {
                return None;
            }
        }
        Some(self.buf.drain(..n).collect())
    }

    /// Take one CRLF-terminated line (without the CRLF).
    async fn line(&mut self) -> Option<String> {
        loop {
            if let Some(pos) = self.buf.windows(2).position(|w| w == b"\r\n") {
                let line = String::from_utf8_lossy(&self.buf[..pos]).to_string();
                self.buf.drain(..pos + 2);
                return Some(line);
            }
            if !self.fill().await {
                return None;
            }
        }
    }

    async fn chunked_body(&mut self) -> Option<Vec<u8>> {
        let mut body = Vec::new();
        loop {
            let size = usize::from_str_radix(self.line().await?.split(';').next()?.trim(), 16).ok()?;
            if size == 0 {
                // trailers until an empty line
                while !self.line().await?.is_empty() {}
                return Some(body);
            }
            body.extend(self.take(size).await?);
            if !self.line().await?.is_empty() {
                return None;
            }
        }
    }

    /// Serve requests until the connection ends (or a reply ends it).
    async fn serve_requests(&mut self) {
        loop {
            let head_end = loop {
                if let Some(pos) = self.buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos + 4;
                }
                if !self.fill().await {
                    return;
                }
            };
            let head = String::from_utf8_lossy(&self.buf[..head_end - 4]).to_string();
            self.buf.drain(..head_end);
            let mut request = RecordedRequest { target: self.target.clone(), conn: self.conn, head, body: Vec::new() };
            if self.read_bodies {
                let body = if request.is_chunked() {
                    self.chunked_body().await
                } else {
                    let length = request.header("content-length").first().map(|v| v.parse::<usize>().unwrap()).unwrap_or(0);
                    self.take(length).await
                };
                match body {
                    Some(body) => request.body = body,
                    None => return, // the client went away mid-body
                }
            }
            let reply = (self.handler)(&request);
            self.state.borrow_mut().requests.push(request);

            match reply {
                MockReply::KeepAlive(raw) => {
                    if self.stream.write_all(&raw).await.is_err() {
                        return;
                    }
                }
                MockReply::Bytes(raw) => {
                    if self.stream.write_all(&raw).await.is_ok() {
                        self.finish().await;
                    }
                    return;
                }
                MockReply::Delayed(first, rest) => {
                    if self.stream.write_all(&first).await.is_err() {
                        return;
                    }
                    let mut read_buf = [0u8; 64];
                    tokio::select! {
                        rest = rest => {
                            if let Ok(rest) = rest {
                                if self.stream.write_all(&rest).await.is_ok() {
                                    self.finish().await;
                                }
                            }
                        }
                        // client went away while we were waiting
                        _ = self.stream.read(&mut read_buf) => {}
                    }
                    return;
                }
                MockReply::Silent => {
                    // Hold the connection open until the client closes it.
                    while self.fill().await {}
                    return;
                }
                MockReply::Stall => std::future::pending::<()>().await,
                MockReply::Close => return,
            }
        }
    }

    /// Close the write side and wait for the client to close its side.
    async fn finish(&mut self) {
        let _ = self.stream.shutdown().await;
        while self.fill().await {}
    }
}

// ---------------------------------------------------------------------------
// TLS test helpers (test CA + server certs generated with rcgen)
// ---------------------------------------------------------------------------

use std::sync::Arc;

use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, KeyPair};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::ServerConfig;

/// A throwaway certificate authority used to issue server certificates in tests.
pub struct TestCa {
    cert: rcgen::Certificate,
    key: KeyPair,
}

impl TestCa {
    pub fn new(name: &str) -> Self {
        let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.distinguished_name.push(DnType::CommonName, name);
        let key = KeyPair::generate().unwrap();
        let cert = params.self_signed(&key).unwrap();
        Self { cert, key }
    }

    /// PEM encoding of the CA certificate (what a user passes as `tls.ca`).
    pub fn pem(&self) -> String {
        self.cert.pem()
    }

    /// A rustls server config with a leaf certificate for `sans`, issued by this CA.
    /// The server only offers ALPN `http/1.1`.
    #[allow(deprecated)]
    pub fn server_config(&self, sans: &[&str]) -> Arc<ServerConfig> {
        let sans: Vec<String> = sans.iter().map(|s| s.to_string()).collect();
        let mut params = CertificateParams::new(sans).unwrap();
        params.distinguished_name.push(DnType::CommonName, "test server");
        let key = KeyPair::generate().unwrap();
        let leaf = params.signed_by(&key, &self.cert, &self.key).unwrap();

        let chain: Vec<CertificateDer<'static>> = vec![leaf.der().clone()];
        let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()));

        let mut config = ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(chain, key_der)
        .unwrap();
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Arc::new(config)
    }
}

/// Accept a TLS connection on `stream` with the given server config.
pub async fn tls_accept<S>(stream: S, config: Arc<ServerConfig>) -> tokio_rustls::server::TlsStream<S>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    tokio_rustls::TlsAcceptor::from(config)
        .accept(stream)
        .await
        .expect("server TLS handshake failed")
}

/// Read from `stream` until the end of an HTTP head (`\r\n\r\n`) and return it.
pub async fn read_http_head<S: tokio::io::AsyncRead + Unpin>(stream: &mut S) -> String {
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    while !buf.ends_with(b"\r\n\r\n") {
        let n = stream.read(&mut byte).await.expect("read failed");
        if n == 0 {
            break;
        }
        buf.push(byte[0]);
    }
    String::from_utf8(buf).unwrap()
}

// ---------------------------------------------------------------------------
// Emulation of `worker::Socket` write semantics
// ---------------------------------------------------------------------------

use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, DuplexStream, ReadBuf};

/// Mirrors `worker::Socket`: a write is handed to the "runtime" (a background
/// task writing in order) and `poll_write` stays `Pending` until it
/// completes; `poll_flush` completes an in-flight write; the completion
/// reports the length of the buffer the write was started with, whatever
/// buffer the completing call passes.
pub struct FakeJsSocket {
    read: tokio::io::ReadHalf<DuplexStream>,
    writes: tokio::sync::mpsc::UnboundedSender<(Vec<u8>, futures_channel::oneshot::Sender<()>)>,
    in_flight: Option<(futures_channel::oneshot::Receiver<()>, usize)>,
    /// Number of writes handed to the runtime.
    pub started: Rc<std::cell::Cell<usize>>,
}

impl FakeJsSocket {
    /// Must be created inside a tokio runtime (spawns the writer task).
    pub fn new(stream: DuplexStream) -> Self {
        let (read, mut write) = tokio::io::split(stream);
        let (tx, mut rx) =
            tokio::sync::mpsc::unbounded_channel::<(Vec<u8>, futures_channel::oneshot::Sender<()>)>();
        tokio::spawn(async move {
            while let Some((data, done)) = rx.recv().await {
                if write.write_all(&data).await.is_err() {
                    return;
                }
                let _ = done.send(());
            }
        });
        FakeJsSocket { read, writes: tx, in_flight: None, started: Rc::default() }
    }

    fn poll_in_flight(&mut self, cx: &mut Context<'_>) -> Poll<std::io::Result<usize>> {
        let (mut rx, len) = self.in_flight.take().expect("write in flight");
        match Pin::new(&mut rx).poll(cx) {
            Poll::Pending => {
                self.in_flight = Some((rx, len));
                Poll::Pending
            }
            Poll::Ready(Ok(())) => Poll::Ready(Ok(len)),
            Poll::Ready(Err(_)) => Poll::Ready(Err(std::io::ErrorKind::BrokenPipe.into())),
        }
    }
}

use std::future::Future as _;

impl AsyncRead for FakeJsSocket {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.read).poll_read(cx, buf)
    }
}

impl AsyncWrite for FakeJsSocket {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        if self.in_flight.is_none() {
            let (done, rx) = futures_channel::oneshot::channel();
            let _ = self.writes.send((buf.to_vec(), done));
            self.in_flight = Some((rx, buf.len()));
            self.started.set(self.started.get() + 1);
        }
        self.poll_in_flight(cx)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        if self.in_flight.is_some() {
            std::task::ready!(self.poll_in_flight(cx))?;
        }
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}
