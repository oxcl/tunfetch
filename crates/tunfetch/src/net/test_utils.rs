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

/// A request as received by the mock server.
#[derive(Debug, Clone)]
pub struct RecordedRequest {
    pub target: Target,
    /// Raw request head (request line + headers), CRLF separated.
    pub head: String,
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
}

/// What the mock server sends back for a request.
pub enum MockReply {
    /// Write these bytes, then close the write side.
    Bytes(Vec<u8>),
    /// Write `first`, then wait for `rest` to resolve, write it and close.
    Delayed(Vec<u8>, futures_channel::oneshot::Receiver<Vec<u8>>),
    /// Never answer.
    Silent,
}

pub fn reply(raw: &str) -> MockReply {
    MockReply::Bytes(raw.as_bytes().to_vec())
}

pub fn reply_with_body(head: &str, body: &[u8]) -> MockReply {
    let mut raw = head.as_bytes().to_vec();
    raw.extend_from_slice(body);
    MockReply::Bytes(raw)
}

type Handler = dyn Fn(&RecordedRequest) -> MockReply;

#[derive(Default)]
pub struct MockState {
    pub requests: Vec<RecordedRequest>,
    pub connects: Vec<Target>,
    /// Number of connections the client has closed (server saw EOF).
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
}

impl MockConnector {
    pub fn new(handler: impl Fn(&RecordedRequest) -> MockReply + 'static) -> Self {
        MockConnector {
            state: Rc::default(),
            handler: Rc::new(handler),
            form: RequestForm::Origin,
            proxy_authorization: None,
            fail_with: None,
        }
    }

    pub fn requests(&self) -> Vec<RecordedRequest> {
        self.state.borrow().requests.clone()
    }

    pub fn closed(&self) -> usize {
        self.state.borrow().closed
    }

    /// Wait until the client has closed `n` connections.
    pub async fn wait_closed(&self, n: usize) {
        for _ in 0..10_000 {
            if self.closed() >= n {
                return;
            }
            tokio::task::yield_now().await;
        }
        panic!("expected {n} closed connections, saw {}", self.closed());
    }
}

impl Connector for MockConnector {
    async fn connect(&self, target: &Target) -> Result<Connection, String> {
        if let Some(err) = &self.fail_with {
            return Err(err.clone());
        }
        self.state.borrow_mut().connects.push(target.clone());
        let (client, server) = tokio::io::duplex(64 * 1024);
        let state = self.state.clone();
        let handler = self.handler.clone();
        let target = target.clone();
        tokio::task::spawn_local(serve_one(server, target, state, handler));
        Ok(Connection {
            io: Box::new(client),
            request_form: self.form,
            proxy_authorization: self.proxy_authorization.clone(),
        })
    }
}

async fn serve_one(
    mut stream: tokio::io::DuplexStream,
    target: Target,
    state: Rc<RefCell<MockState>>,
    handler: Rc<Handler>,
) {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let head_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        match stream.read(&mut tmp).await {
            Ok(0) | Err(_) => {
                state.borrow_mut().closed += 1;
                return;
            }
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end - 4]).to_string();
    let content_length = head
        .split("\r\n")
        .filter_map(|l| l.split_once(':'))
        .find(|(n, _)| n.eq_ignore_ascii_case("content-length"))
        .map(|(_, v)| v.trim().parse::<usize>().unwrap())
        .unwrap_or(0);
    let mut body = buf[head_end..].to_vec();
    while body.len() < content_length {
        let n = stream.read(&mut tmp).await.unwrap();
        assert!(n > 0, "client closed before sending the full body");
        body.extend_from_slice(&tmp[..n]);
    }
    let request = RecordedRequest { target, head, body };
    let reply = handler(&request);
    state.borrow_mut().requests.push(request);

    let write_ok;
    match reply {
        MockReply::Bytes(raw) => {
            write_ok = stream.write_all(&raw).await.is_ok();
        }
        MockReply::Delayed(first, rest) => {
            let mut ok = stream.write_all(&first).await.is_ok();
            if ok {
                let mut read_buf = [0u8; 64];
                tokio::select! {
                    rest = rest => {
                        if let Ok(rest) = rest {
                            ok = stream.write_all(&rest).await.is_ok();
                        }
                    }
                    // client went away while we were waiting
                    _ = stream.read(&mut read_buf) => { ok = false }
                }
            }
            write_ok = ok;
        }
        MockReply::Silent => {
            // Hold the connection open until the client closes it.
            while let Ok(n) = stream.read(&mut tmp).await {
                if n == 0 {
                    break;
                }
            }
            write_ok = false;
        }
    }
    if write_ok {
        let _ = stream.shutdown().await;
        // Wait for the client to close its side.
        while let Ok(n) = stream.read(&mut tmp).await {
            if n == 0 {
                break;
            }
        }
    }
    state.borrow_mut().closed += 1;
}
